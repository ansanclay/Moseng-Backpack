//! The Deadline Telegram bot, run by Backpack in the background: while
//! Backpack is open and the bot is on (Settings → Deadline) it answers
//! /start, /status and /every in Telegram, tells as soon as a job completes
//! (with its last frame) or fails, and sends the summary every few minutes
//! while something renders. The words and the settings file
//! (`~/.moseng_hassan/telegram.json`) are those of Moseng's Hassan's
//! `tools/deadline_telegram.py`; only one of the two may run a bot at a time.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use backpack_core::deadline::{self, BotConfig, DeadlineCommand, Farm};
use backpack_core::preview;
use serde_json::{Value, json};

const API: &str = "https://api.telegram.org";
/// How often Deadline's job list is read.
const LOOK_EVERY: Duration = Duration::from_secs(30);
/// How long a getUpdates waits for a message (also how soon a Settings
/// change reaches the thread).
const POLL_SECONDS: u64 = 5;
/// The longest side of a finished render's picture.
const PHOTO_SIZE: u32 = 1280;

const HELP: &str = "Moseng's Hassan: Deadline 알림\n\
                    /status  지금 잡 상황 (남은 프레임, 예상 시간)\n\
                    /every 분  렌더 중일 때 그 간격으로 요약 (0이면 끔)\n\
                    완료되거나 실패한 잡은 바로 알려 드립니다.";

#[derive(Clone, Debug, Default, PartialEq)]
pub enum State {
    /// Not switched on in Settings.
    #[default]
    Off,
    NoToken,
    Connecting,
    Running,
    /// Telegram refused or could not be reached (retried every minute).
    Failed(String),
}

/// What Settings → Deadline shows.
#[derive(Clone, Debug, Default)]
pub struct Status {
    pub state: State,
    /// The bot's @name.
    pub bot: String,
    pub chats: usize,
    /// Active and pending jobs at the last look.
    pub jobs: usize,
    /// Local time of the last look at Deadline.
    pub looked: String,
    /// Why the last look at Deadline or the last Telegram call failed.
    pub problem: Option<String>,
}

enum Cmd {
    Reload,
    SendNow,
}

/// The bot's thread, for the app's lifetime.
pub struct Bot {
    tx: Sender<Cmd>,
    status: Arc<Mutex<Status>>,
}

impl Bot {
    /// The real bot: Deadline through deadlinecommand, Telegram's API
    /// (`BACKPACK_TELEGRAM_API` points it elsewhere, for tests).
    pub fn start(ctx: &egui::Context) -> Self {
        let api = std::env::var("BACKPACK_TELEGRAM_API").unwrap_or_else(|_| API.to_string());
        let ctx = ctx.clone();
        let farm = Box::new(DeadlineCommand);
        Self::spawn(deadline::bot_config_path(), api, farm, crate::platform::local_civil, LOOK_EVERY, move || {
            ctx.request_repaint()
        })
    }

    fn spawn(
        path: PathBuf,
        api: String,
        farm: Box<dyn Farm + Send>,
        now: fn() -> i64,
        look_every: Duration,
        changed: impl Fn() + Send + 'static,
    ) -> Self {
        let (tx, rx) = mpsc::channel();
        let status = Arc::new(Mutex::new(Status::default()));
        let worker =
            Worker { path, api, farm, now, look_every, rx, status: status.clone(), changed: Box::new(changed) };
        std::thread::Builder::new()
            .name("deadline-bot".into())
            .spawn(move || worker.run())
            .expect("spawn the Deadline bot thread");
        Self { tx, status }
    }

    /// Read the settings file again (after Settings saved it).
    pub fn reload(&self) {
        let _ = self.tx.send(Cmd::Reload);
    }

    /// Send the summary to the registered chats now.
    pub fn send_now(&self) {
        let _ = self.tx.send(Cmd::SendNow);
    }

    pub fn status(&self) -> Status {
        self.status.lock().map(|s| s.clone()).unwrap_or_default()
    }
}

// ── Telegram ────────────────────────────────────────────────────────────────

enum TgError {
    /// Another program polls the same bot (HTTP 409).
    Conflict,
    Other(String),
}

impl TgError {
    fn text(&self) -> String {
        match self {
            TgError::Conflict => {
                "Another program is reading this bot's messages (Hassan's deadline_telegram.py?). Stop it.".into()
            }
            TgError::Other(e) => e.clone(),
        }
    }
}

struct Telegram {
    agent: ureq::Agent,
    url: String,
    token: String,
}

impl Telegram {
    fn new(api: &str, token: &str) -> Self {
        let agent = ureq::Agent::config_builder().http_status_as_error(false).build().into();
        Self { agent, url: format!("{}/bot{token}/", api.trim_end_matches('/')), token: token.to_string() }
    }

    fn call(&self, method: &str, params: &Value, wait: u64) -> Result<Value, TgError> {
        let body = serde_json::to_vec(params).unwrap_or_default();
        self.answer(method, self.post(method, wait).content_type("application/json").send(body))
    }

    fn post(&self, method: &str, wait: u64) -> ureq::RequestBuilder<ureq::typestate::WithBody> {
        self.agent
            .post(format!("{}{method}", self.url))
            .config()
            .timeout_global(Some(Duration::from_secs(wait)))
            .build()
    }

    fn answer(
        &self,
        method: &str,
        sent: Result<ureq::http::Response<ureq::Body>, ureq::Error>,
    ) -> Result<Value, TgError> {
        // Never show the token (it is in the URL some errors repeat).
        let clean = |e: String| TgError::Other(e.replace(&self.token, "…"));
        let mut resp = sent.map_err(|e| clean(format!("Telegram: {e}")))?;
        if resp.status().as_u16() == 409 {
            return Err(TgError::Conflict);
        }
        let bytes = resp.body_mut().read_to_vec().map_err(|e| clean(format!("Telegram: {e}")))?;
        let reply: Value =
            serde_json::from_slice(&bytes).map_err(|_| clean(format!("Telegram {method}: HTTP {}", resp.status())))?;
        if reply["ok"].as_bool() != Some(true) {
            let why = reply["description"].as_str().unwrap_or("refused");
            return Err(clean(format!("Telegram {method}: {why}")));
        }
        Ok(reply["result"].clone())
    }

    fn updates(&self, offset: i64) -> Result<Vec<Value>, TgError> {
        let got = self.call("getUpdates", &json!({"offset": offset, "timeout": POLL_SECONDS}), POLL_SECONDS + 15)?;
        Ok(got.as_array().cloned().unwrap_or_default())
    }

    fn send(&self, chat: i64, text: &str) -> Result<(), TgError> {
        let params = json!({"chat_id": chat, "text": text, "parse_mode": "HTML", "disable_web_page_preview": true});
        self.call("sendMessage", &params, 30).map(drop)
    }

    fn send_photo(&self, chat: i64, jpeg: &[u8], caption: &str) -> Result<(), TgError> {
        let nanos = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        let boundary = format!("backpack-{nanos:x}");
        let mut body = Vec::with_capacity(jpeg.len() + 512);
        for (name, value) in
            [("chat_id", chat.to_string()), ("caption", caption.to_string()), ("parse_mode", "HTML".into())]
        {
            let mut part = String::new();
            let _ = write!(part, "--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n");
            body.extend_from_slice(part.as_bytes());
        }
        let head = format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"photo\"; filename=\"frame.jpg\"\r\n\
             Content-Type: image/jpeg\r\n\r\n"
        );
        body.extend_from_slice(head.as_bytes());
        body.extend_from_slice(jpeg);
        body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
        let sent =
            self.post("sendPhoto", 60).content_type(format!("multipart/form-data; boundary={boundary}")).send(body);
        self.answer("sendPhoto", sent).map(drop)
    }
}

/// A finished render's last frame as a JPEG for Telegram.
fn picture(outputs: &[PathBuf]) -> Option<Vec<u8>> {
    let frame = deadline::last_frame(outputs)?;
    let hdr = frame.extension().is_some_and(|e| ["exr", "hdr"].contains(&e.to_string_lossy().to_lowercase().as_str()));
    let img = if hdr { preview::decode_hdr_tonemapped(&frame) } else { preview::decode_rgb8(&frame) }?;
    preview::encode_jpeg(&preview::thumbnail(img, PHOTO_SIZE))
}

// ── The thread ──────────────────────────────────────────────────────────────

struct Worker {
    path: PathBuf,
    api: String,
    farm: Box<dyn Farm + Send>,
    now: fn() -> i64,
    look_every: Duration,
    rx: Receiver<Cmd>,
    status: Arc<Mutex<Status>>,
    changed: Box<dyn Fn() + Send>,
}

/// Why the session with Telegram ended.
enum End {
    Reload,
    Quit,
}

impl Worker {
    fn set(&self, change: impl FnOnce(&mut Status)) {
        if let Ok(mut s) = self.status.lock() {
            change(&mut s);
        }
        (self.changed)();
    }

    /// Wait for the next command (true) or the app to close (false).
    fn wait(&self, at_most: Option<Duration>) -> bool {
        match at_most {
            None => self.rx.recv().is_ok(),
            Some(d) => !matches!(self.rx.recv_timeout(d), Err(RecvTimeoutError::Disconnected)),
        }
    }

    fn run(self) {
        loop {
            let cfg = BotConfig::load(&self.path);
            let ended = if cfg.backpack && !cfg.token.is_empty() {
                self.session(cfg)
            } else {
                let state = if cfg.backpack { State::NoToken } else { State::Off };
                self.set(|s| *s = Status { state, ..Status::default() });
                if self.wait(None) { End::Reload } else { End::Quit }
            };
            if let End::Quit = ended {
                return;
            }
        }
    }

    /// Talk to Telegram with these settings until they change.
    fn session(&self, cfg: BotConfig) -> End {
        let tg = Telegram::new(&self.api, &cfg.token);
        self.set(|s| *s = Status { state: State::Connecting, chats: cfg.chats.len(), ..Status::default() });
        let me = match tg.call("getMe", &json!({}), 20) {
            Ok(me) => me,
            Err(e) => {
                let why = e.text();
                self.set(|s| s.state = State::Failed(why));
                return if self.wait(Some(Duration::from_secs(60))) { End::Reload } else { End::Quit };
            }
        };
        let name = me["username"].as_str().unwrap_or("").to_string();
        self.set(|s| {
            s.state = State::Running;
            s.bot = name;
        });
        let mut s = Session { w: self, tg, cfg, offset: 0, seen: None, next_summary: Instant::now() };
        s.next_summary = Instant::now() + s.every();
        let mut next_look = Instant::now();
        loop {
            match self.rx.try_recv() {
                Ok(Cmd::Reload) => return End::Reload,
                Ok(Cmd::SendNow) => {
                    let text = s.report().0;
                    s.broadcast(&text);
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => return End::Quit,
            }
            if Instant::now() >= next_look {
                next_look = Instant::now() + self.look_every;
                s.look();
            }
            match s.tg.updates(s.offset) {
                Ok(updates) => {
                    self.set(|st| {
                        if st.state != State::Running {
                            st.state = State::Running;
                            st.problem = None;
                        }
                    });
                    for u in updates {
                        s.offset = s.offset.max(u["update_id"].as_i64().unwrap_or(0) + 1);
                        s.handle(&u);
                    }
                }
                Err(e) => {
                    let pause = if matches!(e, TgError::Conflict) { 30 } else { 5 };
                    let why = e.text();
                    self.set(|st| st.state = State::Failed(why));
                    match self.rx.recv_timeout(Duration::from_secs(pause)) {
                        Ok(Cmd::Reload) => return End::Reload,
                        Ok(Cmd::SendNow) | Err(RecvTimeoutError::Timeout) => {}
                        Err(RecvTimeoutError::Disconnected) => return End::Quit,
                    }
                }
            }
        }
    }
}

/// One run of the bot (as `Bot` in deadline_telegram.py).
struct Session<'a> {
    w: &'a Worker,
    tg: Telegram,
    cfg: BotConfig,
    offset: i64,
    /// The watched jobs at the last look (None before the first).
    seen: Option<BTreeSet<String>>,
    next_summary: Instant,
}

impl Session<'_> {
    fn every(&self) -> Duration {
        Duration::from_secs(self.cfg.every_minutes * 60)
    }

    fn send(&self, chat: i64, text: &str) {
        if let Err(e) = self.tg.send(chat, text) {
            let why = e.text();
            self.w.set(|s| s.problem = Some(why));
        }
    }

    fn broadcast(&self, text: &str) {
        for &chat in &self.cfg.chats {
            self.send(chat, text);
        }
    }

    fn report(&self) -> (String, bool) {
        deadline::report(self.w.farm.as_ref(), (self.w.now)()).unwrap_or_else(|e| {
            (format!("⚠️ Deadline에 물어보지 못했습니다: {}", deadline::escape(&e.to_string())), false)
        })
    }

    /// Store this run's own changes in the file, keeping the rest of it
    /// (the token and the switch belong to Settings).
    fn save(&self) {
        let (chats, every) = (self.cfg.chats.clone(), self.cfg.every_minutes);
        if let Err(e) = BotConfig::update(&self.w.path, |c| {
            c.chats = chats;
            c.every_minutes = every;
        }) {
            let why = format!("{}: {e}", self.w.path.display());
            self.w.set(|s| s.problem = Some(why));
        }
        let n = self.cfg.chats.len();
        self.w.set(|s| s.chats = n);
    }

    fn handle(&mut self, update: &Value) {
        let msg = &update["message"];
        let (Some(chat), Some(text)) = (msg["chat"]["id"].as_i64(), msg["text"].as_str()) else { return };
        let text = text.trim();
        if !text.starts_with('/') {
            return;
        }
        let (command, arg) = text.split_once(' ').unwrap_or((text, ""));
        let command = command.split('@').next().unwrap_or("").to_lowercase();
        if !self.cfg.chats.contains(&chat) {
            if command == "/start" && self.cfg.chats.is_empty() {
                self.cfg.chats.push(chat);
                self.save();
                self.send(chat, &format!("이 채팅을 등록했습니다.\n{HELP}"));
            }
            return;
        }
        match command.as_str() {
            "/status" => {
                let text = self.report().0;
                self.send(chat, &text);
            }
            "/every" => {
                let Ok(minutes) = arg.trim().parse::<i64>() else {
                    self.send(chat, "예: /every 30  (0이면 끔)");
                    return;
                };
                self.cfg.every_minutes = minutes.max(0) as u64;
                self.save();
                self.next_summary = Instant::now() + self.every();
                let reply = match self.cfg.every_minutes {
                    0 => "주기 요약을 껐습니다.".to_string(),
                    m => format!("렌더 중일 때 {m}분마다 요약합니다."),
                };
                self.send(chat, &reply);
            }
            _ => self.send(chat, HELP),
        }
    }

    /// Tell about the jobs that finished or failed since the last look; the
    /// periodic summary while something renders.
    fn look(&mut self) {
        let farm = self.w.farm.as_ref();
        let now: BTreeSet<String> = match deadline::jobs(farm) {
            Ok(jobs) => jobs.iter().filter_map(|j| j.get("ID").cloned()).collect(),
            Err(e) => {
                let why = format!("Deadline: {e}");
                self.w.set(|s| s.problem = Some(why));
                return;
            }
        };
        let gone: Vec<String> =
            self.seen.as_ref().map(|seen| seen.difference(&now).cloned().collect()).unwrap_or_default();
        let done = match deadline::finished(farm, &gone) {
            Ok(done) => done,
            Err(e) => {
                let why = format!("Deadline: {e}");
                self.w.set(|s| s.problem = Some(why));
                return;
            }
        };
        let count = now.len();
        self.w.set(|s| {
            s.jobs = count;
            s.looked = crate::platform::local_hms();
            if s.problem.as_deref().is_some_and(|p| p.starts_with("Deadline")) {
                s.problem = None;
            }
        });
        self.seen = Some(now);
        for f in done {
            match f.completed.then(|| picture(&f.outputs)).flatten() {
                Some(jpeg) => {
                    for &chat in &self.cfg.chats {
                        if self.tg.send_photo(chat, &jpeg, &f.text).is_err() {
                            self.send(chat, &f.text);
                        }
                    }
                }
                None => self.broadcast(&f.text),
            }
        }
        if !self.every().is_zero() && count > 0 && Instant::now() >= self.next_summary {
            self.next_summary = Instant::now() + self.every();
            let (text, rendering) = self.report();
            if rendering {
                self.broadcast(&text);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicBool, Ordering};

    type Calls = Arc<Mutex<Vec<(String, Vec<u8>)>>>;

    /// A Telegram stand-in: answers getMe, hands out queued updates once,
    /// and records every method called with its body.
    struct FakeTelegram {
        url: String,
        calls: Calls,
        updates: Arc<Mutex<Vec<Value>>>,
    }

    impl FakeTelegram {
        fn start() -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!("http://{}", listener.local_addr().unwrap());
            let calls = Arc::new(Mutex::new(Vec::new()));
            let updates = Arc::new(Mutex::new(Vec::<Value>::new()));
            let (c, u) = (calls.clone(), updates.clone());
            std::thread::spawn(move || {
                for stream in listener.incoming().flatten() {
                    let (c, u) = (c.clone(), u.clone());
                    std::thread::spawn(move || serve(stream, &c, &u));
                }
            });
            Self { url, calls, updates }
        }

        fn methods(&self) -> Vec<String> {
            self.calls.lock().unwrap().iter().map(|(m, _)| m.clone()).collect()
        }

        fn bodies(&self, method: &str) -> Vec<String> {
            let calls = self.calls.lock().unwrap();
            calls.iter().filter(|(m, _)| m == method).map(|(_, b)| String::from_utf8_lossy(b).into_owned()).collect()
        }
    }

    fn serve(stream: std::net::TcpStream, calls: &Mutex<Vec<(String, Vec<u8>)>>, updates: &Mutex<Vec<Value>>) {
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut stream = stream;
        loop {
            let mut line = String::new();
            if reader.read_line(&mut line).unwrap_or(0) == 0 {
                return;
            }
            let path = line.split_whitespace().nth(1).unwrap_or("").to_string();
            let mut length = 0;
            loop {
                let mut h = String::new();
                reader.read_line(&mut h).unwrap();
                if h.trim().is_empty() {
                    break;
                }
                if let Some((k, v)) = h.split_once(':')
                    && k.eq_ignore_ascii_case("content-length")
                {
                    length = v.trim().parse().unwrap();
                }
            }
            let mut body = vec![0; length];
            reader.read_exact(&mut body).unwrap();
            let method = path.rsplit('/').next().unwrap_or("").to_string();
            let result = match method.as_str() {
                "getMe" => json!({"username": "fake_bot"}),
                "getUpdates" => {
                    let queued: Vec<Value> = std::mem::take(&mut *updates.lock().unwrap());
                    if queued.is_empty() {
                        std::thread::sleep(Duration::from_millis(100));
                    }
                    Value::Array(queued)
                }
                _ => json!(true),
            };
            calls.lock().unwrap().push((method, body));
            let reply = json!({"ok": true, "result": result}).to_string();
            let head =
                format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n", reply.len());
            if stream.write_all(head.as_bytes()).and_then(|_| stream.write_all(reply.as_bytes())).is_err() {
                return;
            }
        }
    }

    /// Job A renders until `done`, then has completed (its output folder
    /// holds a frame).
    struct FakeFarm {
        done: Arc<AtomicBool>,
        output: PathBuf,
    }

    impl Farm for FakeFarm {
        fn call(&self, args: &[&str]) -> std::io::Result<String> {
            let rendering = !self.done.load(Ordering::SeqCst);
            Ok(match args[0] {
                "-GetJobsFilter" if args[1] == "Status=Active" && rendering => "ID=A
Name=shot v1
BatchName=SH010
Status=Active
"
                .into(),
                "-GetJobTasks" => "TaskId=0
Status=Rendering
TaskFrameList=1-2
"
                .into(),
                "-GetJob" => format!(
                    "ID=A
Name=shot v1
BatchName=SH010
Status=Completed
OutputDirectories={}
",
                    self.output.display()
                ),
                _ => String::new(),
            })
        }
    }

    fn wait_for(what: &str, mut ok: impl FnMut() -> bool) {
        let until = Instant::now() + Duration::from_secs(20);
        while !ok() {
            assert!(Instant::now() < until, "timed out waiting for {what}");
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    #[test]
    fn the_bot_registers_answers_and_tells_about_finished_jobs() {
        let tmp = tempfile::TempDir::new().unwrap();
        let cfg_path = tmp.path().join("telegram.json");
        let output = tmp.path().join("render");
        std::fs::create_dir_all(&output).unwrap();
        image::RgbImage::from_pixel(64, 32, image::Rgb([200, 100, 50])).save(output.join("beauty.0002.png")).unwrap();
        std::fs::write(&cfg_path, r#"{"token": "123:abc", "chats": [], "every_minutes": 0, "mine": "kept"}"#).unwrap();

        let tg = FakeTelegram::start();
        let done = Arc::new(AtomicBool::new(false));
        let farm = Box::new(FakeFarm { done: done.clone(), output });
        let now = || deadline::civil(2026, 12, 9, 20, 0, 0);
        let bot = Bot::spawn(cfg_path.clone(), tg.url.clone(), farm, now, Duration::from_millis(100), || {});

        // Off until Settings switches it on.
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(bot.status().state, State::Off);
        assert!(tg.methods().is_empty());
        BotConfig::update(&cfg_path, |c| c.backpack = true).unwrap();
        bot.reload();
        wait_for("running", || bot.status().state == State::Running);
        assert_eq!(bot.status().bot, "fake_bot");

        // The first chat to say /start is registered; others are ignored.
        let msg =
            |id: i64, chat: i64, text: &str| json!({"update_id": id, "message": {"chat": {"id": chat}, "text": text}});
        let said =
            [msg(1, 77, "/start"), msg(2, 88, "/start"), msg(3, 77, "/every@fake_bot 15"), msg(4, 77, "/status")];
        tg.updates.lock().unwrap().extend(said);
        wait_for("replies", || tg.bodies("sendMessage").len() >= 3);
        let sent = tg.bodies("sendMessage");
        assert!(sent[0].contains("\"chat_id\":77") && sent[0].contains("이 채팅을 등록했습니다"), "{}", sent[0]);
        assert!(sent[1].contains("15분마다 요약합니다"), "{}", sent[1]);
        assert!(sent[2].contains("shot v1") && sent[2].contains("남은 프레임 2 / 2"), "{}", sent[2]);
        assert!(sent.iter().all(|b| !b.contains("\"chat_id\":88")));
        let saved = BotConfig::load(&cfg_path);
        assert_eq!((saved.chats, saved.every_minutes, saved.backpack), (vec![77], 15, true));
        let raw: Value = serde_json::from_str(&std::fs::read_to_string(&cfg_path).unwrap()).unwrap();
        assert_eq!(raw["mine"], "kept");
        assert_eq!(bot.status().jobs, 1);

        // Job A completes: the next look sends its last frame.
        done.store(true, Ordering::SeqCst);
        wait_for("the finished render's picture", || !tg.bodies("sendPhoto").is_empty());
        let photo = tg.calls.lock().unwrap().iter().find(|(m, _)| m == "sendPhoto").map(|(_, b)| b.clone()).unwrap();
        let text = String::from_utf8_lossy(&photo);
        assert!(text.contains("name=\"chat_id\"\r\n\r\n77\r\n"), "{text}");
        assert!(text.contains("name=\"caption\"\r\n\r\n✅ 완료: <b>shot v1</b> (SH010)\r\n"), "{text}");
        let jpeg = picture(&[tmp.path().join("render")]).expect("a picture of the last frame");
        assert_eq!(&jpeg[..2], &[0xFF, 0xD8]);
        assert!(photo.windows(jpeg.len()).any(|w| w == jpeg.as_slice()));

        // "Send summary now" from Settings.
        bot.send_now();
        wait_for("summary", || tg.bodies("sendMessage").len() >= 4);
        assert!(tg.bodies("sendMessage")[3].contains("진행 중인 잡이 없습니다"));

        // Switched off: back to Off.
        BotConfig::update(&cfg_path, |c| c.backpack = false).unwrap();
        bot.reload();
        wait_for("off", || bot.status().state == State::Off);
    }
}
