//! Updates of Moseng's Backpack and Moseng's Hassan from GitHub Releases
//! (`backpack_core::update` fetches, verifies and swaps).
//!
//! Shortly after start and every four hours (Settings → Updates, kept in
//! `~/.moseng_backpack/update.json`) the app asks for the latest release of
//! both repos. A newer one shows as a button in the title bar (and once as a
//! toast); its dialog installs it on the user's OK:
//!
//! * Backpack downloads its exe beside the running one, verifies it, swaps
//!   it in and restarts (`--after-update <pid>`: the new process waits for
//!   the old one to quit, so its state is saved first). An installed copy
//!   (Program Files, its uninstaller beside it) downloads and verifies the
//!   release's setup instead and runs it silently: Windows asks for
//!   permission, Backpack closes, and the setup installs and starts it again
//!   (`installer/MosengBackpack.iss`). A development build (an exe inside a
//!   cargo target folder) is only told.
//! * Hassan is unpacked into the folder set in Settings (the one Houdini's
//!   package file points to), and a running Houdini is told. A git checkout
//!   is only told.
//!
//! `BACKPACK_UPDATE_API` points the checks at another server with GitHub's
//! routes (tests); nothing else is ever fetched from.

use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use backpack_core::houdini;
use backpack_core::settings::settings_dir;
use backpack_core::update::{self as up, HassanFolder, Release, Source, Version};
use egui::{Id, Rect, RichText, Stroke, Ui, vec2};
use serde::{Deserialize, Serialize};

use crate::icons::Icon;
use crate::theme::{self, Palette};
use crate::widgets::{Kind, Tone, badge, button, caption, check_row, modal, modal_title, text_field};

/// The argument a restarted exe gets, with the old process's id.
pub const AFTER_UPDATE: &str = "--after-update";
const FIRST_CHECK: Duration = Duration::from_secs(5);
const EVERY: Duration = Duration::from_secs(4 * 3600);
/// How an installed copy runs a newer setup (`installer/MosengBackpack.iss`).
const SETUP_ARGS: [&str; 5] = ["/SILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/CLOSEAPPLICATIONS", "/RELAUNCH=1"];
/// Longest release notes shown.
const MAX_NOTES: usize = 4000;

static JUST_UPDATED: OnceLock<()> = OnceLock::new();

/// Take `--after-update <pid>` out of the launch arguments and wait for that
/// process (the one that swapped this exe in) to quit.
pub fn take_after_update(args: &mut Vec<OsString>) {
    let Some(i) = args.iter().position(|a| a == AFTER_UPDATE) else { return };
    let pid = args.get(i + 1).and_then(|p| p.to_str()?.parse::<u32>().ok());
    let end = (i + 2).min(args.len());
    args.drain(i..end);
    if let Some(pid) = pid {
        wait_for_exit(pid, Duration::from_secs(30));
    }
    let _ = JUST_UPDATED.set(());
}

#[cfg(windows)]
fn wait_for_exit(pid: u32, timeout: Duration) {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject};
    // SAFETY: a handle opened, waited on and closed here; a null handle (the
    // process is already gone) is not used.
    unsafe {
        let handle = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
        if !handle.is_null() {
            WaitForSingleObject(handle, timeout.as_millis() as u32);
            CloseHandle(handle);
        }
    }
}

#[cfg(target_os = "linux")]
fn wait_for_exit(pid: u32, timeout: Duration) {
    let proc = std::path::PathBuf::from(format!("/proc/{pid}"));
    let start = std::time::Instant::now();
    while proc.exists() && start.elapsed() < timeout {
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
fn wait_for_exit(_pid: u32, timeout: Duration) {
    std::thread::sleep(timeout.min(Duration::from_secs(2)));
}

// ── Settings ────────────────────────────────────────────────────────────────

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UpdateConfig {
    /// Check at start and every few hours.
    pub auto_check: bool,
    /// `owner/name` of the repos whose releases are followed.
    pub backpack_repo: String,
    pub hassan_repo: String,
    /// Moseng's Hassan's folder: where Houdini's `MosengsHassan.json` points.
    pub hassan_folder: String,
    /// Versions the user chose to skip.
    pub skip_backpack: String,
    pub skip_hassan: String,
}

impl Default for UpdateConfig {
    fn default() -> Self {
        Self {
            auto_check: true,
            backpack_repo: up::BACKPACK_REPO.into(),
            hassan_repo: up::HASSAN_REPO.into(),
            hassan_folder: String::new(),
            skip_backpack: String::new(),
            skip_hassan: String::new(),
        }
    }
}

impl UpdateConfig {
    pub fn file() -> PathBuf {
        settings_dir().join("update.json")
    }

    pub fn load(path: &Path) -> Self {
        fs::read_to_string(path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        fs::write(path, serde_json::to_string_pretty(self).map_err(io::Error::other)? + "\n")
    }
}

// ── State ───────────────────────────────────────────────────────────────────

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Backpack,
    Hassan,
}

/// What the last check found for one repo.
#[derive(Clone, Debug, Default)]
pub struct Found {
    pub latest: Option<Release>,
    pub error: Option<String>,
}

struct Checked {
    backpack: Found,
    hassan: Found,
    folder: HassanFolder,
}

struct Job {
    target: Target,
    done: Arc<AtomicU64>,
    total: Arc<AtomicU64>,
    /// What to say, and (Hassan) the folder as it is now.
    handle: JoinHandle<Result<(String, Option<HassanFolder>), String>>,
}

pub struct Updater {
    pub config: UpdateConfig,
    config_path: PathBuf,
    api: String,
    exe: Option<PathBuf>,
    /// Running from a cargo target folder: told about releases, never swapped.
    pub dev: bool,
    /// Installed by the system package manager (`/usr/bin`): told, never swapped.
    pub packaged: bool,
    pub current: Version,
    pub backpack: Found,
    pub hassan: Found,
    pub folder: HassanFolder,
    check: Option<JoinHandle<Checked>>,
    /// When the next automatic check is due.
    next_check: Option<Instant>,
    /// A check was asked for (Check now, new settings).
    requested: bool,
    /// When the last check finished.
    pub checked: Option<Instant>,
    job: Option<Job>,
    /// The last install's failure, shown in the dialog.
    pub failed: Option<(Target, String)>,
    /// The dialog is open.
    pub open: bool,
    notices: Vec<String>,
    /// Versions already announced with a toast this session.
    announced: Vec<String>,
    restart: bool,
    /// Installed by the setup: updated by a newer setup.
    pub installed: bool,
}

pub fn running_version() -> Version {
    Version::parse(env!("CARGO_PKG_VERSION")).expect("the crate version is a version")
}

impl Updater {
    pub fn new() -> Self {
        let config_path = UpdateConfig::file();
        let exe = std::env::current_exe().ok();
        let mut u = Self::with(UpdateConfig::load(&config_path), config_path, exe);
        if JUST_UPDATED.get().is_some() {
            u.notices.push(format!("Updated to Moseng's Backpack {}", u.current));
            if let Some(exe) = u.exe.clone() {
                std::thread::spawn(move || {
                    up::clean_after_update(&exe);
                    clean_setups();
                });
            }
        }
        u
    }

    fn with(config: UpdateConfig, config_path: PathBuf, exe: Option<PathBuf>) -> Self {
        let api = std::env::var("BACKPACK_UPDATE_API").ok().filter(|s| !s.trim().is_empty());
        Self {
            dev: exe.as_deref().is_none_or(up::is_dev_build),
            packaged: exe.as_deref().is_some_and(up::is_system_package),
            installed: exe.as_deref().is_some_and(up::is_installed),
            exe,
            config,
            config_path,
            api: api.unwrap_or_else(|| up::API.into()),
            current: running_version(),
            backpack: Found::default(),
            hassan: Found::default(),
            folder: HassanFolder::Unset,
            check: None,
            next_check: Some(Instant::now() + FIRST_CHECK),
            requested: false,
            checked: None,
            job: None,
            failed: None,
            open: false,
            notices: Vec::new(),
            announced: Vec::new(),
            restart: false,
        }
    }

    pub fn checking(&self) -> bool {
        self.check.is_some()
    }

    pub fn busy(&self) -> Option<Target> {
        self.job.as_ref().map(|j| j.target)
    }

    /// The running job's progress, 0..1 (`None`: size unknown yet).
    pub fn progress(&self) -> Option<f32> {
        let j = self.job.as_ref()?;
        let total = j.total.load(Ordering::Relaxed);
        (total > 0).then(|| j.done.load(Ordering::Relaxed) as f32 / total as f32)
    }

    /// A newer Backpack than this one, not skipped.
    pub fn backpack_update(&self) -> Option<&Release> {
        let r = self.backpack.latest.as_ref()?;
        (r.version > self.current && r.version.to_string() != self.config.skip_backpack).then_some(r)
    }

    /// A newer Hassan than the one in the folder (or one to install there),
    /// not skipped.
    pub fn hassan_update(&self) -> Option<&Release> {
        let r = self.hassan.latest.as_ref()?;
        let newer = match &self.folder {
            HassanFolder::Installed(Some(v)) | HassanFolder::Git(Some(v)) => r.version > *v,
            HassanFolder::Installed(None) | HassanFolder::Missing => true,
            HassanFolder::Git(None) | HassanFolder::Unset | HassanFolder::Foreign => false,
        };
        (newer && r.version.to_string() != self.config.skip_hassan).then_some(r)
    }

    pub fn take_notices(&mut self) -> Vec<String> {
        std::mem::take(&mut self.notices)
    }

    /// New settings (saved to `update.json`); a check follows when what is
    /// checked changed.
    pub fn set_config(&mut self, config: UpdateConfig) {
        if config == self.config {
            return;
        }
        let recheck = config.backpack_repo != self.config.backpack_repo
            || config.hassan_repo != self.config.hassan_repo
            || config.hassan_folder != self.config.hassan_folder
            || (config.auto_check && !self.config.auto_check);
        self.config = config;
        self.save();
        self.requested |= recheck;
    }

    fn save(&mut self) {
        if let Err(e) = self.config.save(&self.config_path) {
            self.notices.push(format!("Saving the update settings failed: {e}"));
        }
    }

    pub fn skip(&mut self, target: Target) {
        let mut config = self.config.clone();
        match target {
            Target::Backpack => {
                config.skip_backpack = self.backpack.latest.as_ref().map(|r| r.version.to_string()).unwrap_or_default()
            }
            Target::Hassan => {
                config.skip_hassan = self.hassan.latest.as_ref().map(|r| r.version.to_string()).unwrap_or_default()
            }
        }
        self.config = config;
        self.save();
    }

    pub fn check_now(&mut self) {
        self.requested = true;
    }

    fn source(&self, target: Target) -> Source {
        let repo = match target {
            Target::Backpack => &self.config.backpack_repo,
            Target::Hassan => &self.config.hassan_repo,
        };
        Source::new(&self.api, repo)
    }

    fn start_check(&mut self, ctx: &egui::Context) {
        let (backpack, hassan) = (self.source(Target::Backpack), self.source(Target::Hassan));
        let folder = PathBuf::from(self.config.hassan_folder.trim());
        let ctx = ctx.clone();
        self.check = Some(std::thread::spawn(move || {
            let found = |src: &Source| match up::latest(src) {
                Ok(r) => Found { latest: Some(r), error: None },
                Err(e) => Found { latest: None, error: Some(e) },
            };
            let folder = up::probe_hassan(&folder);
            // Hassan's repo is asked only when there is a folder to update.
            let hassan = if folder == HassanFolder::Unset { Found::default() } else { found(&hassan) };
            let checked = Checked { backpack: found(&backpack), hassan, folder };
            ctx.request_repaint();
            checked
        }));
    }

    /// Once a frame: start due checks, collect finished ones and installs.
    pub fn poll(&mut self, ctx: &egui::Context) {
        if self.check.as_ref().is_some_and(JoinHandle::is_finished)
            && let Some(Ok(c)) = self.check.take().map(JoinHandle::join)
        {
            self.backpack = c.backpack;
            self.hassan = c.hassan;
            self.folder = c.folder;
            self.checked = Some(Instant::now());
            self.announce();
        }
        let due = self.config.auto_check && self.next_check.is_some_and(|t| Instant::now() >= t);
        if (due || self.requested) && self.check.is_none() && self.job.is_none() {
            self.requested = false;
            self.next_check = Some(Instant::now() + EVERY);
            self.start_check(ctx);
        }
        if self.config.auto_check
            && let Some(t) = self.next_check
        {
            ctx.request_repaint_after(t.saturating_duration_since(Instant::now()));
        }
        if self.job.as_ref().is_some_and(|j| j.handle.is_finished())
            && let Some(job) = self.job.take()
        {
            let result = job.handle.join().unwrap_or_else(|_| Err("the update stopped".into()));
            match (job.target, result) {
                (Target::Backpack, Ok((text, _))) => {
                    self.notices.push(text);
                    self.restart = true;
                }
                (Target::Hassan, Ok((text, folder))) => {
                    self.notices.push(text);
                    if let Some(f) = folder {
                        self.folder = f;
                    }
                }
                (target, Err(e)) => {
                    self.notices.push(format!("Update failed: {e}"));
                    self.failed = Some((target, e));
                }
            }
        }
        if std::mem::take(&mut self.restart) {
            self.relaunch(ctx);
        }
    }

    /// A toast for each newly found update (once per version and session).
    fn announce(&mut self) {
        let mut found = Vec::new();
        if let Some(r) = self.backpack_update() {
            found.push(("Moseng's Backpack", r.version.to_string()));
        }
        if let Some(r) = self.hassan_update() {
            found.push(("Moseng's Hassan", r.version.to_string()));
        }
        for (name, version) in found {
            let key = format!("{name} {version}");
            if !self.announced.contains(&key) {
                self.notices.push(format!("{key} is available — Update in the title bar"));
                self.announced.push(key);
            }
        }
    }

    /// Download, verify and install `target`'s latest release.
    pub fn install(&mut self, target: Target, ctx: &egui::Context) {
        if self.job.is_some() {
            return;
        }
        let release = match target {
            Target::Backpack => self.backpack.latest.clone(),
            Target::Hassan => self.hassan.latest.clone(),
        };
        let Some(release) = release else { return };
        let src = self.source(target);
        let (done, total) = (Arc::new(AtomicU64::new(0)), Arc::new(AtomicU64::new(0)));
        let (d, t, repaint) = (done.clone(), total.clone(), ctx.clone());
        let progress = move |now: u64, all: u64| {
            d.store(now, Ordering::Relaxed);
            t.store(all, Ordering::Relaxed);
            repaint.request_repaint();
        };
        let exe = self.exe.clone();
        let dev = self.dev || self.packaged;
        let folder = PathBuf::from(self.config.hassan_folder.trim());
        let ctx = ctx.clone();
        self.failed = None;
        let handle = std::thread::spawn(move || {
            let r = match target {
                Target::Backpack => install_backpack(&src, &release, exe.filter(|_| !dev), &progress),
                Target::Hassan => install_hassan(&src, &release, &folder, &progress),
            };
            ctx.request_repaint();
            r
        });
        self.job = Some(Job { target, done, total, handle });
    }

    /// Start the new exe (it waits for this one to quit) and close; an
    /// installed copy just closes (its setup is running and starts it again).
    fn relaunch(&mut self, ctx: &egui::Context) {
        let Some(exe) = &self.exe else { return };
        if self.installed {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        match std::process::Command::new(exe).arg(AFTER_UPDATE).arg(std::process::id().to_string()).spawn() {
            Ok(_) => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            Err(e) => self.notices.push(format!("Installed — restart Moseng's Backpack to use it ({e})")),
        }
    }

    /// A release page of the configured repo, in the browser.
    fn open_page(&self, target: Target, release: &Release) {
        let src = self.source(target);
        let web = if src.api == up::API { "https://github.com" } else { src.api.as_str() };
        if release.page.starts_with(&format!("{web}/{}/", src.repo)) {
            let _ = open::that_detached(&release.page);
        }
    }
}

fn install_backpack(
    src: &Source,
    release: &Release,
    exe: Option<PathBuf>,
    progress: &dyn Fn(u64, u64),
) -> Result<(String, Option<HassanFolder>), String> {
    let exe = exe.ok_or("a development build is not replaced — build it from the repo")?;
    if up::is_installed(&exe) {
        return run_setup(src, release, progress);
    }
    let name = up::backpack_asset(&release.version).ok_or("the releases have no build for this platform")?;
    let staged = up::staged_exe(&exe);
    up::fetch_verified(src, release, &name, &staged, progress)?;
    up::swap_exe(&exe, &staged).map_err(|e| {
        let _ = fs::remove_file(&staged);
        format!("replacing {}: {e}", exe.display())
    })?;
    Ok((format!("Moseng's Backpack {} installed — restarting", release.version), None))
}

/// An installed Backpack's update: the release's setup, downloaded to the
/// temp folder and verified like the exe, started silently. It asks Windows
/// for permission, closes this app, installs and starts the new one.
fn run_setup(
    src: &Source,
    release: &Release,
    progress: &dyn Fn(u64, u64),
) -> Result<(String, Option<HassanFolder>), String> {
    let name = up::setup_asset(&release.version).ok_or("the releases have no installer for this platform")?;
    let setup = std::env::temp_dir().join(format!("{}-{name}", std::process::id()));
    up::fetch_verified(src, release, &name, &setup, progress)?;
    std::process::Command::new(&setup).args(SETUP_ARGS).spawn().map_err(|e| {
        let _ = fs::remove_file(&setup);
        format!("starting {name}: {e}")
    })?;
    Ok((format!("Installing Moseng's Backpack {} — Windows asks for permission", release.version), None))
}

/// Remove the setups updates left in the temp folder (`<pid>-MosengBackpack-…-setup.exe`).
fn clean_setups() {
    let Ok(entries) = fs::read_dir(std::env::temp_dir()) else { return };
    for e in entries.flatten() {
        let n = e.file_name().to_string_lossy().into_owned();
        if let Some((pid, rest)) = n.split_once('-')
            && pid.chars().all(|c| c.is_ascii_digit())
            && rest.starts_with("MosengBackpack-")
            && rest.ends_with("-setup.exe")
        {
            let _ = fs::remove_file(e.path());
        }
    }
}

fn install_hassan(
    src: &Source,
    release: &Release,
    folder: &Path,
    progress: &dyn Fn(u64, u64),
) -> Result<(String, Option<HassanFolder>), String> {
    let name = up::hassan_asset(&release.version);
    let zip = std::env::temp_dir().join(format!("{}-{name}", std::process::id()));
    let result = up::fetch_verified(src, release, &name, &zip, progress)
        .and_then(|_| up::install_hassan(&zip, folder, &release.version));
    let _ = fs::remove_file(&zip);
    result?;
    // A running Houdini with Hassan hears of it (and asks for a restart).
    let told = houdini::send_to(houdini::address(), &up::hassan_updated_payload(&release.version, folder))
        .is_ok_and(|reply| reply["status"] == "ok");
    let text = format!(
        "Moseng's Hassan {} installed in {}{}",
        release.version,
        folder.display(),
        if told { " — Houdini was told" } else { "" }
    );
    Ok((text, Some(up::probe_hassan(folder))))
}

// ── UI ──────────────────────────────────────────────────────────────────────

/// The title bar's button while an update is available or installing;
/// `true` when clicked.
pub fn title_button(ui: &mut Ui, pal: &Palette, u: &Updater) -> bool {
    let label = match (u.busy(), u.backpack_update(), u.hassan_update()) {
        (Some(_), ..) => match u.progress() {
            Some(p) => format!("Updating {:.0}%", p * 100.0),
            None => "Updating…".into(),
        },
        (None, Some(_), Some(_)) => "2 updates".into(),
        (None, Some(r), None) => format!("Update {}", r.version),
        (None, None, Some(r)) => format!("Hassan {}", r.version),
        (None, None, None) => return false,
    };
    button(ui, pal, Kind::Outline, Some(Icon::Download), &label)
        .on_hover_text("A new version is out: see what changed and install it")
        .clicked()
}

/// What the dialog asks of the app.
pub enum DialogAction {
    None,
    /// Open Settings on the Updates page (no Hassan folder yet).
    OpenSettings,
}

/// A bordered card with a title, like the Settings groups.
fn card(ui: &mut Ui, pal: &Palette, title: &str, add: impl FnOnce(&mut Ui)) {
    caption(ui, pal, title);
    ui.add_space(4.0);
    egui::Frame::new()
        .fill(pal.card)
        .stroke(Stroke::new(1.0, pal.border))
        .corner_radius(8)
        .inner_margin(egui::Margin::symmetric(12, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui);
        });
    ui.add_space(12.0);
}

fn line(ui: &mut Ui, text: impl Into<String>, color: egui::Color32) {
    ui.label(RichText::new(text.into()).size(12.0).color(color));
}

fn notes(ui: &mut Ui, pal: &Palette, id: &str, release: &Release) {
    let text: String = release.notes.trim().chars().take(MAX_NOTES).collect();
    if text.is_empty() {
        return;
    }
    ui.add_space(6.0);
    egui::Frame::new().fill(pal.inset).corner_radius(6).inner_margin(egui::Margin::symmetric(10, 8)).show(ui, |ui| {
        egui::ScrollArea::vertical().id_salt(id).max_height(120.0).auto_shrink([false, true]).show(ui, |ui| {
            ui.label(RichText::new(text).size(11.5).color(pal.text_2));
        });
    });
}

/// A thin bar for the running download.
fn progress_bar(ui: &mut Ui, pal: &Palette, fraction: Option<f32>) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 4.0), egui::Sense::hover());
    ui.painter().rect_filled(rect, 2.0, pal.inset);
    let f = fraction.unwrap_or(0.0).clamp(0.0, 1.0);
    let fill = Rect::from_min_size(rect.min, vec2(rect.width() * f, rect.height()));
    ui.painter().rect_filled(fill, 2.0, pal.primary);
    ui.ctx().request_repaint_after(Duration::from_millis(100));
}

fn status_of(u: &Updater, found: &Found, pal: &Palette) -> Option<(String, egui::Color32)> {
    if u.checking() && found.latest.is_none() {
        Some(("Checking…".into(), pal.muted))
    } else {
        found.error.as_ref().map(|e| (format!("Couldn't check: {e}"), pal.danger))
    }
}

/// The Updates dialog.
pub fn dialog(ctx: &egui::Context, pal: &Palette, u: &mut Updater) -> DialogAction {
    let mut action = DialogAction::None;
    let mut install = None;
    let mut skip = None;
    let mut page = None;
    let mut close = false;
    let busy = u.busy();
    let response = modal(ctx, pal, Id::new("updates"), 460.0, |ui| {
        modal_title(ui, pal, "Updates");
        card(ui, pal, "Moseng's Backpack", |ui| {
            ui.horizontal(|ui| {
                line(ui, format!("This is {}", u.current), pal.text);
                if u.dev {
                    badge(ui, pal, None, "development build", Tone::Warn);
                } else if u.packaged {
                    badge(ui, pal, None, "system package", Tone::Warn);
                }
            });
            if let Some(r) = u.backpack_update() {
                line(ui, format!("{} is out", r.version), pal.ok);
                notes(ui, pal, "backpack-notes", r);
                ui.add_space(8.0);
                if u.dev {
                    line(
                        ui,
                        "A build from a cargo target folder isn't replaced: pull and build, or use the release.",
                        pal.muted,
                    );
                    ui.add_space(4.0);
                } else if u.packaged {
                    line(
                        ui,
                        "Installed by the package manager: build the new package (installer/linux/arch) and install it.",
                        pal.muted,
                    );
                    ui.add_space(4.0);
                } else if u.installed {
                    line(
                        ui,
                        "Its setup installs it: Windows asks for permission, then Backpack closes and starts again.",
                        pal.muted,
                    );
                    ui.add_space(4.0);
                }
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    if !u.dev
                        && !u.packaged
                        && ui
                            .add_enabled_ui(busy.is_none(), |ui| {
                                button(ui, pal, Kind::Primary, Some(Icon::Download), "Install and restart")
                            })
                            .inner
                            .clicked()
                    {
                        install = Some(Target::Backpack);
                    }
                    if button(ui, pal, Kind::Ghost, None, "Skip this version").clicked() {
                        skip = Some(Target::Backpack);
                    }
                    if button(ui, pal, Kind::Ghost, Some(Icon::Open), "Release page").clicked() {
                        page = Some((Target::Backpack, r.clone()));
                    }
                });
            } else if let Some((text, color)) = status_of(u, &u.backpack, pal) {
                line(ui, text, color);
            } else if u.checked.is_some() {
                line(ui, "Up to date", pal.muted);
            }
        });
        card(ui, pal, "Moseng's Hassan", |ui| {
            let folder = u.config.hassan_folder.trim();
            if !folder.is_empty() {
                ui.label(RichText::new(folder).font(theme::mono(11.5)).color(pal.text_2));
            }
            match &u.folder {
                HassanFolder::Unset => {
                    line(ui, "Set Hassan's folder (where Houdini's package file points) to update it here.", pal.muted);
                    ui.add_space(4.0);
                    if button(ui, pal, Kind::Outline, Some(Icon::Sliders), "Settings…").clicked() {
                        action = DialogAction::OpenSettings;
                    }
                    return;
                }
                HassanFolder::Foreign => {
                    line(ui, "This folder isn't a Moseng's Hassan install — nothing is written there.", pal.danger);
                    return;
                }
                HassanFolder::Missing => line(ui, "Not installed there yet", pal.muted),
                HassanFolder::Installed(v) | HassanFolder::Git(v) => {
                    let v = v.as_ref().map(Version::to_string).unwrap_or_else(|| "?".into());
                    line(ui, format!("Installed: {v}"), pal.text);
                }
            }
            let git = matches!(u.folder, HassanFolder::Git(_));
            if let Some(r) = u.hassan_update() {
                line(ui, format!("{} is out", r.version), pal.ok);
                notes(ui, pal, "hassan-notes", r);
                ui.add_space(8.0);
                if git {
                    line(ui, "This folder is a git checkout: pull it to update.", pal.muted);
                    ui.add_space(4.0);
                }
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    let label = if u.folder == HassanFolder::Missing { "Install Hassan" } else { "Update Hassan" };
                    if !git
                        && ui
                            .add_enabled_ui(busy.is_none(), |ui| {
                                button(ui, pal, Kind::Primary, Some(Icon::Download), label)
                            })
                            .inner
                            .clicked()
                    {
                        install = Some(Target::Hassan);
                    }
                    if button(ui, pal, Kind::Ghost, None, "Skip this version").clicked() {
                        skip = Some(Target::Hassan);
                    }
                    if button(ui, pal, Kind::Ghost, Some(Icon::Open), "Release page").clicked() {
                        page = Some((Target::Hassan, r.clone()));
                    }
                });
            } else if let Some((text, color)) = status_of(u, &u.hassan, pal) {
                line(ui, text, color);
            } else if u.checked.is_some() {
                line(ui, "Up to date", pal.muted);
            }
        });
        if busy.is_some() {
            line(ui, "Downloading and checking…", pal.text_2);
            ui.add_space(4.0);
            progress_bar(ui, pal, u.progress());
            ui.add_space(8.0);
        } else if let Some((_, e)) = &u.failed {
            line(ui, format!("Update failed: {e}"), pal.danger);
            ui.add_space(8.0);
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            if button(ui, pal, Kind::Ghost, None, "Close").clicked() {
                close = true;
            }
            let can = !u.checking() && busy.is_none();
            if ui
                .add_enabled_ui(can, |ui| button(ui, pal, Kind::Outline, Some(Icon::Refresh), "Check again"))
                .inner
                .clicked()
            {
                u.check_now();
            }
        });
    });
    if let Some(target) = install {
        u.install(target, ctx);
    }
    if let Some(target) = skip {
        u.skip(target);
    }
    if let Some((target, release)) = page {
        u.open_page(target, &release);
    }
    if close || (response.should_close() && busy.is_none()) || matches!(action, DialogAction::OpenSettings) {
        u.open = false;
    }
    action
}

/// Settings → Updates. Edits `cfg` (applied on Save); `true` when "Check
/// now" was pressed (the edits apply right away then).
pub fn settings_page(ui: &mut Ui, pal: &Palette, cfg: &mut UpdateConfig, u: &Updater) -> bool {
    let mut check = false;
    card(ui, pal, "Moseng's Backpack", |ui| {
        ui.horizontal(|ui| {
            line(ui, format!("Version {}", u.current), pal.text);
            if u.dev {
                badge(ui, pal, None, "development build", Tone::Warn)
                    .on_hover_text("Running from a cargo target folder: told about releases, never replaced");
            } else if u.packaged {
                badge(ui, pal, None, "system package", Tone::Warn)
                    .on_hover_text("Installed by the package manager: told about releases, never replaced");
            }
        });
        let state = if let Some(r) = u.backpack_update() {
            (format!("{} is out — Update in the title bar", r.version), pal.ok)
        } else if let Some(s) = status_of(u, &u.backpack, pal) {
            s
        } else if u.checked.is_some() {
            ("Up to date".into(), pal.muted)
        } else {
            ("Not checked yet".into(), pal.muted)
        };
        line(ui, state.0, state.1);
        ui.add_space(6.0);
        check_row(ui, pal, "update-auto", "Check for updates automatically", &mut cfg.auto_check)
            .on_hover_text("At start and every four hours");
        ui.add_space(4.0);
        repo_row(ui, pal, "Releases from", &mut cfg.backpack_repo);
    });
    card(ui, pal, "Moseng's Hassan", |ui| {
        line(
            ui,
            "The folder Houdini loads Hassan from — where packages/MosengsHassan.json's \"path\" points.",
            pal.muted,
        );
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            text_field(ui, &mut cfg.hassan_folder, "e.g. J:/HOU/Moseng_Hassan", ui.available_width() - 84.0);
            if button(ui, pal, Kind::Outline, Some(Icon::Folder), "Browse").clicked()
                && let Some(dir) = rfd::FileDialog::new().set_title("Moseng's Hassan folder").pick_folder()
            {
                cfg.hassan_folder = dir.to_string_lossy().replace('\\', "/");
            }
        });
        ui.add_space(4.0);
        if cfg.hassan_folder.trim() == u.config.hassan_folder.trim() {
            let (text, color) = match &u.folder {
                HassanFolder::Unset => ("Not set".to_string(), pal.muted),
                HassanFolder::Missing => ("Empty — the update installs Hassan there".into(), pal.muted),
                HassanFolder::Foreign => ("Not a Moseng's Hassan folder — nothing is written there".into(), pal.danger),
                HassanFolder::Git(v) => (
                    format!(
                        "A git checkout ({}) — only told about releases",
                        v.as_ref().map(Version::to_string).unwrap_or_else(|| "?".into())
                    ),
                    pal.warn,
                ),
                HassanFolder::Installed(v) => (
                    format!("Installed: {}", v.as_ref().map(Version::to_string).unwrap_or_else(|| "?".into())),
                    pal.text_2,
                ),
            };
            let shown = if u.checked.is_none() && !matches!(u.folder, HassanFolder::Unset) {
                ("Not checked yet".into(), pal.muted)
            } else {
                (text, color)
            };
            line(ui, shown.0, shown.1);
            if let Some(r) = u.hassan_update() {
                line(ui, format!("{} is out — Update in the title bar", r.version), pal.ok);
            } else if let Some((text, color)) = status_of(u, &u.hassan, pal) {
                line(ui, text, color);
            }
        } else {
            line(ui, "Changed — checked on Save or Check now", pal.muted);
        }
        ui.add_space(4.0);
        repo_row(ui, pal, "Releases from", &mut cfg.hassan_repo);
    });
    ui.horizontal(|ui| {
        let can = !u.checking() && u.busy().is_none();
        if ui.add_enabled_ui(can, |ui| button(ui, pal, Kind::Outline, Some(Icon::Refresh), "Check now")).inner.clicked()
        {
            check = true;
        }
        if u.checking() {
            line(ui, "Checking…", pal.muted);
        }
    });
    check
}

fn repo_row(ui: &mut Ui, pal: &Palette, label: &str, repo: &mut String) {
    ui.horizontal(|ui| {
        line(ui, label, pal.text_2);
        text_field(ui, repo, "owner/name", ui.available_width());
    });
    if !up::valid_repo(repo.trim()) {
        line(ui, "Write it as owner/name (github.com/owner/name)", pal.danger);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release(tag: &str) -> Release {
        Release {
            tag: tag.into(),
            version: Version::parse(tag).unwrap(),
            name: String::new(),
            notes: String::new(),
            page: String::new(),
            assets: Vec::new(),
        }
    }

    fn updater(config: UpdateConfig) -> (tempfile::TempDir, Updater) {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("update.json");
        let u = Updater::with(config, path, Some(tmp.path().join("app").join("backpack.exe")));
        (tmp, u)
    }

    #[test]
    fn after_update_arguments_are_taken_out() {
        let mut args: Vec<OsString> = ["--after-update", "4294967295", "C:/drop.png"].map(OsString::from).into();
        take_after_update(&mut args); // no such process: no wait
        assert_eq!(args, vec![OsString::from("C:/drop.png")]);
        let mut none: Vec<OsString> = vec!["C:/a.png".into()];
        take_after_update(&mut none);
        assert_eq!(none.len(), 1);
    }

    #[test]
    fn config_round_trips_and_keeps_defaults() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("sub").join("update.json");
        assert_eq!(UpdateConfig::load(&path), UpdateConfig::default());
        let c = UpdateConfig { hassan_folder: "J:/HOU/Moseng_Hassan".into(), ..Default::default() };
        c.save(&path).unwrap();
        assert_eq!(UpdateConfig::load(&path), c);
        fs::write(&path, r#"{"auto_check": false}"#).unwrap();
        let partial = UpdateConfig::load(&path);
        assert!(!partial.auto_check);
        assert_eq!(partial.backpack_repo, up::BACKPACK_REPO);
    }

    #[test]
    fn what_counts_as_an_update() {
        let (_tmp, mut u) = updater(UpdateConfig::default());
        assert!(!u.dev);
        u.current = Version::parse("0.2.0").unwrap();
        u.backpack.latest = Some(release("v0.2.0"));
        assert!(u.backpack_update().is_none(), "same version");
        u.backpack.latest = Some(release("v0.3.0"));
        assert_eq!(u.backpack_update().unwrap().tag, "v0.3.0");
        u.skip(Target::Backpack);
        assert!(u.backpack_update().is_none(), "skipped");
        assert_eq!(UpdateConfig::load(&u.config_path).skip_backpack, "0.3.0");
        u.backpack.latest = Some(release("v0.3.1"));
        assert!(u.backpack_update().is_some(), "a later one shows again");

        u.hassan.latest = Some(release("v0.2.0"));
        u.folder = HassanFolder::Unset;
        assert!(u.hassan_update().is_none());
        u.folder = HassanFolder::Foreign;
        assert!(u.hassan_update().is_none());
        u.folder = HassanFolder::Missing;
        assert!(u.hassan_update().is_some(), "installs into an empty folder");
        u.folder = HassanFolder::Installed(Version::parse("0.2.0"));
        assert!(u.hassan_update().is_none());
        u.folder = HassanFolder::Installed(Version::parse("0.1.0"));
        assert!(u.hassan_update().is_some());
        u.folder = HassanFolder::Git(Version::parse("0.1.0"));
        assert!(u.hassan_update().is_some(), "a git checkout is told");
    }

    #[test]
    fn new_settings_are_saved_and_rechecked() {
        let (_tmp, mut u) = updater(UpdateConfig::default());
        let mut c = u.config.clone();
        c.skip_hassan = "0.2.0".into();
        u.set_config(c.clone());
        assert!(!u.requested, "nothing checked changed");
        c.hassan_folder = "J:/HOU/Moseng_Hassan".into();
        u.set_config(c.clone());
        assert_eq!(UpdateConfig::load(&u.config_path), c);
        assert!(u.requested, "the folder changed: check again");
    }
}
