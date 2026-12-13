//! Auto-reload: watches the folders open in the Explorer and reports when
//! something changed on disk, debounced like the Python app's single-shot
//! 700 ms timer (every new change restarts the wait).
//!
//! Python watched the folder and its direct sub-folders; here each folder is
//! watched recursively (one OS handle on Windows), because library folders
//! are scanned recursively. The app's own bookkeeping — anything in a
//! library's or project's `cache/` (sidecars, previews, the index, version
//! notes) and hidden entries such as the legacy `.preview/` / `.json/` —
//! never triggers a reload.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use backpack_core::pyfs;
use notify::{EventKind, RecursiveMode, Watcher};

pub const DEBOUNCE: Duration = Duration::from_millis(700);

pub struct FolderWatcher {
    watcher: Option<notify::RecommendedWatcher>,
    rx: Receiver<notify::Result<notify::Event>>,
    watched: Vec<PathBuf>,
    ignored: Vec<PathBuf>,
    deadline: Option<Instant>,
}

/// A change below `path` that the Explorer should pick up.
fn relevant(path: &Path, watched: &[PathBuf], ignored: &[PathBuf]) -> bool {
    if ignored.iter().any(|i| pyfs::strip_prefix_ci(path, i).is_some()) || backpack_core::root::is_app_data(path) {
        return false;
    }
    let Some(rel) = watched.iter().find_map(|w| pyfs::strip_prefix_ci(path, w)) else { return false };
    !rel.components().any(|c| c.as_os_str().to_string_lossy().starts_with('.'))
}

impl FolderWatcher {
    pub fn new(ctx: &egui::Context) -> Self {
        let (tx, rx) = channel();
        let ctx = ctx.clone();
        let watcher = notify::recommended_watcher(move |res| {
            if tx.send(res).is_ok() {
                ctx.request_repaint();
            }
        })
        .map_err(|e| log::warn!("filesystem watcher unavailable: {e}"))
        .ok();
        Self { watcher, rx, watched: Vec::new(), ignored: Vec::new(), deadline: None }
    }

    /// Folders whose changes never count (e.g. `BACKPACK/JSON`, `BACKPACK/PREVIEWS`).
    pub fn set_ignored(&mut self, ignored: Vec<PathBuf>) {
        self.ignored = ignored;
    }

    /// Watch exactly `folders` (already-watched ones are kept as they are).
    pub fn watch(&mut self, folders: &[PathBuf]) {
        let Some(w) = self.watcher.as_mut() else { return };
        for old in self.watched.iter().filter(|p| !folders.contains(p)) {
            let _ = w.unwatch(old);
        }
        let mut now: Vec<PathBuf> = Vec::new();
        for f in folders {
            if now.contains(f) {
                continue;
            }
            if self.watched.contains(f) {
                now.push(f.clone());
                continue;
            }
            match w.watch(f, RecursiveMode::Recursive) {
                Ok(()) => now.push(f.clone()),
                Err(e) => log::warn!("cannot watch {}: {e}", f.display()),
            }
        }
        self.watched = now;
        self.deadline = None;
    }

    /// Drain watcher events; `true` once changes have settled for [`DEBOUNCE`].
    pub fn poll(&mut self, ctx: &egui::Context) -> bool {
        while let Ok(res) = self.rx.try_recv() {
            let Ok(event) = res else { continue };
            if matches!(event.kind, EventKind::Access(_)) {
                continue;
            }
            if event.paths.iter().any(|p| relevant(p, &self.watched, &self.ignored)) {
                self.deadline = Some(Instant::now() + DEBOUNCE);
            }
        }
        match self.deadline {
            Some(at) if Instant::now() >= at => {
                self.deadline = None;
                true
            }
            Some(at) => {
                ctx.request_repaint_after(at - Instant::now());
                false
            }
            None => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bookkeeping_and_hidden_entries_are_ignored() {
        // `D:\x` as is on Windows, `/D/x` elsewhere.
        let p = |s: &str| {
            if cfg!(windows) {
                PathBuf::from(s)
            } else {
                PathBuf::from(format!("/{}", s.replacen(':', "", 1).replace('\\', "/")))
            }
        };
        let watched = vec![p(r"D:\BACKPACK")];
        let ignored = vec![p(r"D:\BACKPACK\cache")];
        let ok = |s: &str| relevant(&p(s), &watched, &ignored);
        assert!(ok(r"D:\BACKPACK\ASSETS\Materials\Rock\rock_albedo.png"));
        // Windows paths ignore case; Linux ones don't.
        assert_eq!(ok(r"d:\backpack\assets\new folder"), cfg!(windows));
        assert!(!ok(r"D:\BACKPACK\cache\JSON\Materials\Rock\Rock.json"));
        assert!(!ok(r"D:\BACKPACK\cache\PREVIEWS\Materials\a.jpeg"));
        assert!(!ok(r"D:\BACKPACK\.backpack_tags.json"));
        // Some other cache/ (a project's): the app's entries only.
        assert!(!ok(r"D:\BACKPACK\ASSETS\cache\PREVIEWS\a.jpeg"));
        assert!(ok(r"D:\BACKPACK\ASSETS\cache\sim.0001.bgeo.sc"));
        assert!(!ok(r"D:\BACKPACK\ASSETS\Rock\.preview\rock_preview.jpg"));
        assert!(!ok(r"D:\BACKPACK\cache\.index\library.db-journal"));
        assert!(!ok(r"E:\Elsewhere\file.png"));
    }

    /// Poll for up to `limit`; the time until `poll` reported a change.
    fn wait_for_change(w: &mut FolderWatcher, ctx: &egui::Context, limit: Duration) -> Option<Duration> {
        let start = Instant::now();
        while start.elapsed() < limit {
            if w.poll(ctx) {
                return Some(start.elapsed());
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        None
    }

    #[test]
    fn real_changes_are_reported_once_settled() {
        let tmp = tempfile::TempDir::new().unwrap();
        let dir = tmp.path().to_path_buf();
        std::fs::create_dir(dir.join("Rock")).unwrap();
        let ctx = egui::Context::default();
        let mut w = FolderWatcher::new(&ctx);
        w.watch(std::slice::from_ref(&dir));

        // Hidden bookkeeping (a legacy `.preview/` cache) is not a change.
        std::fs::create_dir(dir.join(".preview")).unwrap();
        std::fs::write(dir.join(".preview").join("a_preview.jpg"), b"x").unwrap();
        assert_eq!(wait_for_change(&mut w, &ctx, Duration::from_millis(1200)), None);

        // A new file two levels down is, after the debounce.
        std::fs::write(dir.join("Rock").join("rock_albedo.png"), b"x").unwrap();
        let after = wait_for_change(&mut w, &ctx, Duration::from_secs(5)).expect("change reported");
        assert!(after >= DEBOUNCE, "reported after {after:?}, before the debounce");
        // …and only once.
        assert_eq!(wait_for_change(&mut w, &ctx, Duration::from_millis(900)), None);

        // Unwatched folders are quiet.
        w.watch(&[]);
        std::fs::write(dir.join("Rock").join("rock_normal.png"), b"x").unwrap();
        assert_eq!(wait_for_change(&mut w, &ctx, Duration::from_millis(1000)), None);
    }
}
