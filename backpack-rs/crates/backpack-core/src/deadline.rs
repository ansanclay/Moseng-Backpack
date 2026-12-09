//! Thinkbox Deadline through `deadlinecommand`: the active jobs with their
//! frames left and estimated time, and the jobs that finished. This is what
//! the Deadline Telegram bot says (Backpack's `deadline_bot.rs`, and Moseng's
//! Hassan's `tools/deadline_telegram.py` word for word), plus where the bot's
//! token and chats live (`~/.moseng_hassan/telegram.json`, shared by both).
//!
//! Times: Deadline prints local wall-clock times (`Dec 08/26  19:51:45`);
//! they are compared as "local seconds" (`civil`), so `now` must be the
//! local wall clock on the same scale.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::LazyLock;
use std::time::{Duration, Instant, SystemTime};

use regex::Regex;
use serde_json::{Map, Value};

/// One job or task: deadlinecommand's `key=value` lines.
pub type Record = BTreeMap<String, String>;

/// Job statuses the summary shows.
pub const WATCHED: [&str; 2] = ["Active", "Pending"];

/// How long one deadlinecommand call may take.
const CALL_TIMEOUT: Duration = Duration::from_secs(120);

// ── Asking Deadline ─────────────────────────────────────────────────────────

/// Where the answers come from: deadlinecommand, or canned ones in tests.
pub trait Farm {
    fn call(&self, args: &[&str]) -> io::Result<String>;
}

/// The Deadline Client's `deadlinecommand` (`DEADLINE_PATH`, else `PATH`).
pub struct DeadlineCommand;

impl DeadlineCommand {
    pub fn exe() -> Option<PathBuf> {
        let name = if cfg!(windows) { "deadlinecommand.exe" } else { "deadlinecommand" };
        if let Some(dir) = std::env::var_os("DEADLINE_PATH") {
            let p = Path::new(&dir).join(name);
            if p.is_file() {
                return Some(p);
            }
        }
        std::env::split_paths(&std::env::var_os("PATH")?).map(|d| d.join(name)).find(|p| p.is_file())
    }
}

impl Farm for DeadlineCommand {
    fn call(&self, args: &[&str]) -> io::Result<String> {
        let exe = Self::exe().ok_or_else(|| {
            io::Error::new(io::ErrorKind::NotFound, "deadlinecommand not found: install the Deadline Client")
        })?;
        let mut cmd = Command::new(exe);
        cmd.args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        let mut child = cmd.spawn()?;
        // Read on a thread: a big answer would fill the pipe and stall the child.
        let mut out = child.stdout.take().expect("piped stdout");
        let reader = std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = out.read_to_end(&mut buf);
            buf
        });
        let started = Instant::now();
        while child.try_wait()?.is_none() {
            if started.elapsed() > CALL_TIMEOUT {
                let _ = child.kill();
                let _ = child.wait();
                return Err(io::Error::new(io::ErrorKind::TimedOut, "deadlinecommand did not answer"));
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let buf = reader.join().unwrap_or_default();
        Ok(String::from_utf8_lossy(&buf).into_owned())
    }
}

/// deadlinecommand's `key=value` lines as records; a key seen twice starts
/// the next record.
pub fn records(text: &str) -> Vec<Record> {
    let mut out = Vec::new();
    let mut cur = Record::new();
    for line in text.lines() {
        let Some((key, value)) = line.split_once('=') else { continue };
        let key = key.trim();
        if key.is_empty() || key.contains(' ') {
            continue;
        }
        if cur.contains_key(key) {
            out.push(std::mem::take(&mut cur));
        }
        cur.insert(key.to_string(), value.trim().to_string());
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

fn get<'a>(r: &'a Record, key: &str) -> &'a str {
    r.get(key).map(String::as_str).unwrap_or("")
}

/// The jobs whose status is Active or Pending.
pub fn jobs(farm: &dyn Farm) -> io::Result<Vec<Record>> {
    let mut found = Vec::new();
    for status in WATCHED {
        let text = farm.call(&["-GetJobsFilter", &format!("Status={status}")])?;
        found.extend(records(&text).into_iter().filter(|j| !get(j, "ID").is_empty()));
    }
    Ok(found)
}

/// The jobs Deadline still has of `ids`, in its order.
pub fn job(farm: &dyn Farm, ids: &[String]) -> io::Result<Vec<Record>> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let text = farm.call(&["-GetJob", &ids.join(","), "false"])?;
    Ok(records(&text).into_iter().filter(|j| ids.iter().any(|i| i == get(j, "ID"))).collect())
}

pub fn tasks(farm: &dyn Farm, job_id: &str) -> io::Result<Vec<Record>> {
    let text = farm.call(&["-GetJobTasks", job_id])?;
    Ok(records(&text).into_iter().filter(|t| t.contains_key("TaskId") || t.contains_key("TaskID")).collect())
}

// ── Reading the answers ─────────────────────────────────────────────────────

static FRAMES: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(-?\d+)(?:-(-?\d+)(?:[x:](\d+))?)?$").expect("frame pattern"));
static SPAN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(?:(\d+)\.)?(\d+):(\d+):(\d+)(?:\.(\d+))?$").expect("span pattern"));
static PERCENT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*(\d+(?:\.\d+)?)").expect("percent pattern"));

/// `1001-1010`, `1,2,3`, `1-20x2` … → how many frames.
pub fn count_frames(text: &str) -> u64 {
    let mut n = 0;
    for part in text.split(|c: char| c == ',' || c.is_whitespace()).filter(|p| !p.is_empty()) {
        let Some(c) = FRAMES.captures(part) else { continue };
        match (c.get(2), c[1].parse::<i64>()) {
            (None, _) => n += 1,
            (Some(b), Ok(a)) => {
                let b: i64 = b.as_str().parse().unwrap_or(a);
                let step: i64 = c.get(3).and_then(|s| s.as_str().parse().ok()).unwrap_or(1);
                n += ((b - a).unsigned_abs() / step.max(1) as u64) + 1;
            }
            _ => {}
        }
    }
    n
}

/// .NET TimeSpan text (`[d.]hh:mm:ss[.fffffff]`) → seconds.
pub fn seconds(span: &str) -> f64 {
    let Some(c) = SPAN.captures(span.trim()) else { return 0.0 };
    let num = |i: usize| c.get(i).and_then(|m| m.as_str().parse::<f64>().ok()).unwrap_or(0.0);
    let frac = c.get(5).map_or(0.0, |m| format!("0.{}", m.as_str()).parse().unwrap_or(0.0));
    num(1) * 86400.0 + num(2) * 3600.0 + num(3) * 60.0 + num(4) + frac
}

/// A local wall-clock time as seconds on one scale (days since 1970 × 86400
/// + the time of day), so two of them can be subtracted.
pub fn civil(year: i64, month: u32, day: u32, h: u32, m: u32, s: u32) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (month as i64 + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    days * 86400 + h as i64 * 3600 + m as i64 * 60 + s as i64
}

/// Deadline's `Dec 08/26  19:51:45` → `civil` seconds.
pub fn moment(text: &str) -> Option<i64> {
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let mut parts = text.split_whitespace();
    let (mon, date, time) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some() {
        return None;
    }
    let month = MONTHS.iter().position(|m| *m == mon)? as u32 + 1;
    let (d, y) = date.split_once('/')?;
    let (day, yy): (u32, i64) = (d.parse().ok()?, y.parse().ok()?);
    let mut t = time.split(':').map(|v| v.parse::<u32>().ok());
    let (h, m, s) = (t.next()??, t.next()??, t.next()??);
    if t.next().is_some() || !(1..=31).contains(&day) || h > 23 || m > 59 || s > 61 || y.len() != 2 {
        return None;
    }
    let year = if yy < 69 { 2000 + yy } else { 1900 + yy };
    Some(civil(year, month, day, h, m, s))
}

/// `civil` seconds → `HH:MM`.
pub fn hhmm(t: i64) -> String {
    let s = t.rem_euclid(86400);
    format!("{:02}:{:02}", s / 3600, s / 60 % 60)
}

/// Frames left and the estimated time of a job.
#[derive(Clone, Debug, PartialEq)]
pub struct Progress {
    pub frames: u64,
    pub left: u64,
    pub rendering: usize,
    pub workers: usize,
    pub failed: usize,
    /// Seconds a task takes.
    pub average: Option<f64>,
    /// Seconds until the job is done.
    pub eta: Option<f64>,
}

/// From a job's tasks: a task takes the average of the finished ones
/// (before the first one finishes: what the rendering ones' progress
/// suggests); the work left is the queued tasks plus the rest of the
/// rendering ones, shared by the Workers rendering now.
pub fn progress(tasks: &[Record], now: i64) -> Progress {
    let (mut frames, mut left, mut failed, mut queued) = (0u64, 0u64, 0usize, 0usize);
    let mut took = Vec::new();
    let mut rendering: Vec<(f64, f64)> = Vec::new();
    let mut workers = BTreeSet::new();
    for t in tasks {
        let list = if get(t, "TaskFrameList").is_empty() { get(t, "FrameString") } else { get(t, "TaskFrameList") };
        let n = count_frames(list).max(1);
        frames += n;
        let status = get(t, "Status");
        if status == "Completed" {
            took.push(seconds(get(t, "RenderTime")));
            continue;
        }
        left += n;
        match status {
            "Rendering" => {
                let elapsed = moment(get(t, "RenderStartTime")).map_or(0.0, |s| ((now - s) as f64).max(0.0));
                let pct = PERCENT.captures(get(t, "Progress")).and_then(|c| c[1].parse::<f64>().ok()).unwrap_or(0.0);
                rendering.push((elapsed, pct / 100.0));
                let w = get(t, "SlaveName");
                workers.insert(if w.is_empty() { workers.len().to_string() } else { w.to_string() });
            }
            "Queued" | "Pending" => queued += 1,
            "Failed" => failed += 1,
            _ => {}
        }
    }
    let mean = |v: &[f64]| (!v.is_empty()).then(|| v.iter().sum::<f64>() / v.len() as f64);
    let average = mean(&took).or_else(|| {
        let guesses: Vec<f64> = rendering.iter().filter(|(_, p)| *p > 0.02).map(|(e, p)| e / p).collect();
        mean(&guesses)
    });
    let eta = average.map(|avg| {
        let mut work = queued as f64 * avg;
        for (e, p) in &rendering {
            work += if *p > 0.02 { e * (1.0 - p) / p } else { (avg - e).max(0.0) };
        }
        work / workers.len().max(1) as f64
    });
    Progress { frames, left, rendering: rendering.len(), workers: workers.len(), failed, average, eta }
}

// ── Messages (Telegram HTML) ────────────────────────────────────────────────

/// Python's `html.escape`.
pub fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&#x27;")
}

/// `42초`, `2분`, `3시간 7분`.
pub fn duration(s: f64) -> String {
    let s = s.round_ties_even() as i64;
    if s < 60 {
        return format!("{s}초");
    }
    let (h, m) = (s / 60 / 60, s / 60 % 60);
    if h > 0 { format!("{h}시간 {m}분") } else { format!("{m}분") }
}

/// `▓▓▓░░░░░░░`
pub fn bar(fraction: f64) -> String {
    let full = (fraction.clamp(0.0, 1.0) * 10.0).round_ties_even() as usize;
    "▓".repeat(full) + &"░".repeat(10 - full)
}

fn name(j: &Record) -> String {
    let n = get(j, "Name");
    escape(if !n.is_empty() {
        n
    } else if j.contains_key("ID") {
        get(j, "ID")
    } else {
        "?"
    })
}

/// (message, rendering): every active / pending job by batch with its
/// frames left and estimate; whether any task renders now.
pub fn report(farm: &dyn Farm, now: i64) -> io::Result<(String, bool)> {
    let found = jobs(farm)?;
    if found.is_empty() {
        return Ok(("🟢 <b>Deadline</b>: 진행 중인 잡이 없습니다.".into(), false));
    }
    let mut batches: BTreeMap<&str, Vec<&Record>> = BTreeMap::new();
    for j in &found {
        batches.entry(get(j, "BatchName")).or_default().push(j);
    }
    let (mut busy, mut lines) = (0, Vec::new());
    for (batch, mut members) in batches {
        if !batch.is_empty() {
            lines.push(format!("\n📦 <b>{}</b>", escape(batch)));
        }
        members.sort_by(|a, b| get(a, "SubmitDateTime").cmp(get(b, "SubmitDateTime")));
        for j in members {
            if get(j, "Status") == "Pending" {
                lines.push(format!("⏸ {}: 다른 잡을 기다리는 중", name(j)));
                continue;
            }
            let p = progress(&tasks(farm, get(j, "ID"))?, now);
            busy += usize::from(p.rendering > 0);
            let done = if p.frames > 0 { (p.frames - p.left) as f64 / p.frames as f64 } else { 0.0 };
            lines.push(format!("🎬 {}  {} {}%", name(j), bar(done), (done * 100.0).round_ties_even() as i64));
            let mut info = format!("   남은 프레임 {} / {}", p.left, p.frames);
            if p.rendering > 0 {
                info += &format!(" · 렌더 중 {} (Worker {}대)", p.rendering, p.workers);
            }
            if p.failed > 0 {
                info += &format!(" · 실패 태스크 {}", p.failed);
            }
            lines.push(info);
            lines.push(match p.eta {
                None => "   예상 시간: 첫 태스크가 끝나면 계산됩니다".into(),
                Some(eta) if p.rendering > 0 => {
                    let end = (now as f64 + eta).floor() as i64;
                    format!("   예상 남은 시간 {} ({} 완료 예상)", duration(eta), hhmm(end))
                }
                Some(eta) => format!("   남은 작업 약 {} (Worker 1대 기준, 렌더 대기 중)", duration(eta)),
            });
        }
    }
    let head = format!("🎬 <b>Deadline</b>: 잡 {}개 (렌더 중 {busy})", found.len());
    Ok((format!("{head}\n{}", lines.join("\n").trim_start_matches('\n')), busy > 0))
}

/// A job that left the watched statuses.
#[derive(Clone, Debug, PartialEq)]
pub struct Finished {
    pub text: String,
    pub completed: bool,
    /// Its output folders (where its last frame is).
    pub outputs: Vec<PathBuf>,
}

/// Messages for jobs that completed or failed (deleted and suspended ones
/// say nothing).
pub fn finished(farm: &dyn Farm, ids: &[String]) -> io::Result<Vec<Finished>> {
    let mut out = Vec::new();
    for j in job(farm, ids)? {
        let batch = get(&j, "BatchName");
        let place = if batch.is_empty() { String::new() } else { format!(" ({})", escape(batch)) };
        let outputs = get(&j, "OutputDirectories")
            .split(',')
            .map(str::trim)
            .filter(|d| !d.is_empty())
            .map(PathBuf::from)
            .collect();
        match get(&j, "Status") {
            "Completed" => {
                let took = match (moment(get(&j, "StartedDateTime")), moment(get(&j, "CompletedDateTime"))) {
                    (Some(a), Some(b)) => format!(" · {} 걸림", duration((b - a) as f64)),
                    _ => String::new(),
                };
                let text = format!("✅ 완료: <b>{}</b>{place}{took}", name(&j));
                out.push(Finished { text, completed: true, outputs });
            }
            "Failed" => {
                let text =
                    format!("❌ 실패: <b>{}</b>{place}\nDeadline Monitor에서 오류 보고서를 확인하세요.", name(&j));
                out.push(Finished { text, completed: false, outputs });
            }
            _ => {}
        }
    }
    Ok(out)
}

/// The newest image in the folders (or, when a folder has none, in its
/// sub-folders: AOV layers): a finished render's last frame.
pub fn last_frame(dirs: &[PathBuf]) -> Option<PathBuf> {
    const EXTS: [&str; 6] = ["exr", "png", "jpg", "jpeg", "tif", "tiff"];
    fn newest(dir: &Path) -> Option<(SystemTime, PathBuf)> {
        fs::read_dir(dir)
            .ok()?
            .flatten()
            .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
            .filter(|e| {
                let p = e.path();
                p.extension().is_some_and(|x| EXTS.contains(&x.to_string_lossy().to_lowercase().as_str()))
            })
            .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
            .max()
    }
    dirs.iter()
        .filter_map(|d| {
            newest(d).or_else(|| {
                fs::read_dir(d)
                    .ok()?
                    .flatten()
                    .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
                    .filter_map(|e| newest(&e.path()))
                    .max()
            })
        })
        .max()
        .map(|(_, p)| p)
}

// ── The bot's settings ──────────────────────────────────────────────────────

/// `~/.moseng_hassan/telegram.json`
pub fn bot_config_path() -> PathBuf {
    dirs::home_dir().unwrap_or_default().join(".moseng_hassan").join("telegram.json")
}

/// The Telegram bot's settings, shared by Backpack and Hassan's script.
#[derive(Clone, Debug, PartialEq)]
pub struct BotConfig {
    /// From @BotFather.
    pub token: String,
    /// The chats it talks to (the first that sent /start).
    pub chats: Vec<i64>,
    /// A summary every this many minutes while jobs render (0: off).
    pub every_minutes: u64,
    /// Backpack runs the bot (Hassan's script then refuses to).
    pub backpack: bool,
}

impl Default for BotConfig {
    fn default() -> Self {
        Self { token: String::new(), chats: Vec::new(), every_minutes: 30, backpack: false }
    }
}

impl BotConfig {
    pub fn load(path: &Path) -> Self {
        let v: Value = fs::read_to_string(path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        let d = Self::default();
        Self {
            token: v["token"].as_str().unwrap_or("").trim().to_string(),
            chats: v["chats"].as_array().map(|a| a.iter().filter_map(Value::as_i64).collect()).unwrap_or_default(),
            every_minutes: v["every_minutes"].as_u64().unwrap_or(d.every_minutes),
            backpack: v["backpack"].as_bool().unwrap_or(d.backpack),
        }
    }

    /// Write these settings, keeping anything else in the file.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        let mut map: Map<String, Value> = fs::read_to_string(path)
            .ok()
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
            .and_then(|v| v.as_object().cloned())
            .unwrap_or_default();
        map.insert("token".into(), self.token.clone().into());
        map.insert("chats".into(), self.chats.clone().into());
        map.insert("every_minutes".into(), self.every_minutes.into());
        map.insert("backpack".into(), self.backpack.into());
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        fs::write(path, serde_json::to_string_pretty(&Value::Object(map)).map_err(io::Error::other)?)
    }

    /// Change the file's settings in place (the bot thread and the Settings
    /// dialog each change only their own fields).
    pub fn update(path: &Path, change: impl FnOnce(&mut Self)) -> io::Result<Self> {
        let mut cfg = Self::load(path);
        change(&mut cfg);
        cfg.save(path)?;
        Ok(cfg)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn task(i: u32, status: &str, frames: &str, took: &str, start: &str, pct: &str, worker: &str) -> String {
        format!(
            "TaskId={i}\nStatus={status}\nTaskFrameList={frames}\nRenderTime={took}\nRenderStartTime={start}\n\
             Progress={pct}\nSlaveName={worker}\n"
        )
    }

    /// The fake farm of Hassan's `deadline_telegram.py` test.
    struct Fake {
        gone: Vec<&'static str>,
    }

    impl Fake {
        fn jobs() -> Vec<(&'static str, &'static str, &'static str, &'static str, Vec<String>)> {
            vec![
                (
                    "A",
                    "Active",
                    "shot_render v003",
                    "SH010",
                    vec![
                        task(0, "Completed", "1001-1010", "00:10:00", "", "0 %", ""),
                        task(1, "Completed", "1011-1020", "00:12:00", "", "0 %", ""),
                        task(2, "Rendering", "1021-1030", "", "Dec 09/26  19:55:00", "0 %", "w1"),
                        task(3, "Rendering", "1031-1040", "", "Dec 09/26  19:58:00", "0 %", "w2"),
                        task(4, "Queued", "1041-1050", "", "", "0 %", ""),
                        task(5, "Queued", "1051-1060", "", "", "0 %", ""),
                    ],
                ),
                (
                    "B",
                    "Active",
                    "fx_cache v2",
                    "",
                    vec![
                        task(0, "Rendering", "1-5", "", "Dec 09/26  19:50:00", "25 %", "w3"),
                        task(1, "Queued", "6-10", "", "", "0 %", ""),
                        task(2, "Failed", "11-15", "", "", "0 %", ""),
                    ],
                ),
                ("C", "Pending", "comp v1", "SH010", vec![]),
                ("D", "Active", "waiting", "", vec![task(0, "Queued", "1-10", "", "", "0 %", "")]),
            ]
        }
    }

    impl Farm for Fake {
        fn call(&self, args: &[&str]) -> io::Result<String> {
            let all = Self::jobs();
            match args[0] {
                "-GetJobsFilter" => {
                    let st = args[1].trim_start_matches("Status=");
                    Ok(all
                        .iter()
                        .enumerate()
                        .filter(|(_, j)| j.1 == st && !self.gone.contains(&j.0))
                        .map(|(i, j)| {
                            format!(
                                "ID={}\nName={}\nBatchName={}\nStatus={}\nSubmitDateTime=Dec 09/26  19:00:0{i}\n\n",
                                j.0, j.2, j.3, j.1
                            )
                        })
                        .collect())
                }
                "-GetJobTasks" => Ok(all.iter().find(|j| j.0 == args[1]).map(|j| j.4.join("\n")).unwrap_or_default()),
                "-GetJob" => Ok(args[1]
                    .split(',')
                    .map(|k| match k {
                        "A" => "ID=A\nName=shot_render v003\nBatchName=SH010\nStatus=Completed\n\
                                StartedDateTime=Dec 09/26  18:00:00\nCompletedDateTime=Dec 09/26  20:05:30\n\
                                OutputDirectories=J:/p/render/SH010/v003\n"
                            .to_string(),
                        "B" => "ID=B\nName=fx_cache v2\nBatchName=\nStatus=Failed\n".to_string(),
                        _ => String::new(),
                    })
                    .collect()),
                other => Err(io::Error::other(format!("unexpected {other}"))),
            }
        }
    }

    const NOW: (i64, u32, u32, u32, u32, u32) = (2026, 12, 9, 20, 0, 0);

    fn now() -> i64 {
        civil(NOW.0, NOW.1, NOW.2, NOW.3, NOW.4, NOW.5)
    }

    #[test]
    fn frames_spans_and_times() {
        assert_eq!(count_frames("1001-1010"), 10);
        assert_eq!(count_frames("1,2,3"), 3);
        assert_eq!(count_frames("1-20x2"), 10);
        assert_eq!(count_frames("0"), 1);
        assert_eq!(count_frames(""), 0);
        assert_eq!(seconds("1.02:03:04.5"), 86400.0 + 7384.5);
        assert_eq!(seconds("00:00:07.5800000"), 7.58);
        assert_eq!(moment("Dec 09/26  19:55:00"), Some(now() - 300));
        assert_eq!(moment("Jan 01/27  00:00:00").unwrap() - moment("Dec 31/26  23:59:59").unwrap(), 1);
        assert_eq!(moment("Mar 01/24  00:00:00").unwrap() - moment("Feb 28/24  00:00:00").unwrap(), 2 * 86400);
        assert_eq!(moment("nonsense"), None);
        assert_eq!(civil(1970, 1, 1, 0, 0, 0), 0);
        assert_eq!(hhmm(now() + 18 * 60 + 30), "20:18");
        assert_eq!(
            (duration(42.0), duration(125.0), duration(3.0 * 3600.0 + 7.0 * 60.0)),
            ("42초".into(), "2분".into(), "3시간 7분".into())
        );
        assert_eq!(bar(0.25), "▓▓░░░░░░░░", "ties round to even, as in Python");
    }

    #[test]
    fn progress_and_estimate() {
        let tasks = |id: &str| records(&Fake::jobs().into_iter().find(|j| j.0 == id).unwrap().4.join("\n"));
        // A: tasks take 11 min; 6 + 9 min left of the rendering two, 2 × 11 queued, 2 Workers.
        let a = progress(&tasks("A"), now());
        assert_eq!((a.frames, a.left, a.workers), (60, 40, 2));
        assert!((a.eta.unwrap() - 18.5 * 60.0).abs() < 1e-6);
        // B: 10 min at 25 % → 40 min a task; 30 + 40 min; a failed task.
        let b = progress(&tasks("B"), now());
        assert!((b.eta.unwrap() - 70.0 * 60.0).abs() < 1e-6);
        assert_eq!((b.failed, b.left), (1, 15));
        let d = progress(&tasks("D"), now());
        assert_eq!((d.eta, d.left), (None, 10));
    }

    #[test]
    fn the_report_says_what_the_python_bot_says() {
        let (text, rendering) = report(&Fake { gone: vec![] }, now()).unwrap();
        // What deadline_telegram.report() prints for the same farm.
        let python = [
            "🎬 <b>Deadline</b>: 잡 4개 (렌더 중 2)",
            "🎬 fx_cache v2  ░░░░░░░░░░ 0%",
            "   남은 프레임 15 / 15 · 렌더 중 1 (Worker 1대) · 실패 태스크 1",
            "   예상 남은 시간 1시간 10분 (21:10 완료 예상)",
            "🎬 waiting  ░░░░░░░░░░ 0%",
            "   남은 프레임 10 / 10",
            "   예상 시간: 첫 태스크가 끝나면 계산됩니다",
            "",
            "📦 <b>SH010</b>",
            "🎬 shot_render v003  ▓▓▓░░░░░░░ 33%",
            "   남은 프레임 40 / 60 · 렌더 중 2 (Worker 2대)",
            "   예상 남은 시간 18분 (20:18 완료 예상)",
            "⏸ comp v1: 다른 잡을 기다리는 중",
        ];
        assert_eq!(text, python.join("\n"));
        assert!(rendering);
        let none = Fake { gone: vec!["A", "B", "C", "D"] };
        assert_eq!(report(&none, now()).unwrap(), ("🟢 <b>Deadline</b>: 진행 중인 잡이 없습니다.".into(), false));
    }

    #[test]
    fn finished_jobs() {
        let f = finished(&Fake { gone: vec![] }, &["A".into(), "B".into(), "Z".into()]).unwrap();
        assert_eq!(f.len(), 2);
        assert_eq!(f[0].text, "✅ 완료: <b>shot_render v003</b> (SH010) · 2시간 5분 걸림");
        assert!(f[0].completed);
        assert_eq!(f[0].outputs, vec![PathBuf::from("J:/p/render/SH010/v003")]);
        assert_eq!(f[1].text, "❌ 실패: <b>fx_cache v2</b>\nDeadline Monitor에서 오류 보고서를 확인하세요.");
        assert!(finished(&Fake { gone: vec![] }, &[]).unwrap().is_empty());
        assert_eq!(escape("<a & 'b'>"), "&lt;a &amp; &#x27;b&#x27;&gt;");
    }

    #[test]
    fn records_split_on_a_repeated_key() {
        let r = records("ID=1\nName=a=b\nnot a pair\nKey With Space=x\n\nID=2\nName=c\n");
        assert_eq!(r.len(), 2);
        assert_eq!(r[0]["Name"], "a=b");
        assert!(!r[0].contains_key("Key With Space"));
        assert_eq!(r[1]["ID"], "2");
    }

    #[test]
    fn last_frame_is_the_newest_image() {
        let tmp = tempfile::TempDir::new().unwrap();
        let flat = tmp.path().join("v001");
        fs::create_dir_all(&flat).unwrap();
        for f in ["beauty.1001.exr", "beauty.1002.exr", "notes.txt"] {
            fs::write(flat.join(f), b"x").unwrap();
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(last_frame(std::slice::from_ref(&flat)), Some(flat.join("beauty.1002.exr")));
        let layered = tmp.path().join("v002");
        fs::create_dir_all(layered.join("diffuse")).unwrap();
        fs::write(layered.join("diffuse").join("d.1001.png"), b"x").unwrap();
        assert_eq!(last_frame(std::slice::from_ref(&layered)), Some(layered.join("diffuse").join("d.1001.png")));
        assert_eq!(last_frame(&[tmp.path().join("missing")]), None);
    }

    #[test]
    fn the_config_keeps_other_keys() {
        let tmp = tempfile::TempDir::new().unwrap();
        let path = tmp.path().join("h").join("telegram.json");
        assert_eq!(BotConfig::load(&path), BotConfig::default());
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, r#"{"token": "1:x", "chats": [5], "every_minutes": 10, "other": 1}"#).unwrap();
        let cfg = BotConfig::update(&path, |c| c.backpack = true).unwrap();
        assert_eq!(cfg, BotConfig { token: "1:x".into(), chats: vec![5], every_minutes: 10, backpack: true });
        let v: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(v["other"], 1);
        assert_eq!(BotConfig::load(&path), cfg);
    }
}
