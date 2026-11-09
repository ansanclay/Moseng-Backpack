//! Logging, as Python's `configure_logging`: warnings to the console
//! normally; with Settings → Advanced → Debug mode, everything from DEBUG up
//! to the console *and* `~/.moseng_backpack/debug.log`.

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::sync::Mutex;

use backpack_core::settings;

use crate::platform;

struct AppLogger {
    file: Mutex<Option<File>>,
}

static LOGGER: AppLogger = AppLogger { file: Mutex::new(None) };

impl log::Log for AppLogger {
    fn enabled(&self, metadata: &log::Metadata) -> bool {
        // Debug output only from our crates — the GPU/windowing stack would
        // otherwise log every frame.
        let ours = metadata.target().starts_with("backpack");
        metadata.level() <= if ours { log::max_level() } else { log::LevelFilter::Warn }
    }

    fn log(&self, record: &log::Record) {
        if !self.enabled(record.metadata()) {
            return;
        }
        // Python: "%(asctime)s  %(levelname)-8s  %(name)s  %(message)s"
        let level = match record.level() {
            log::Level::Warn => "WARNING",
            l => l.as_str(),
        };
        let line = format!("{}  {level:<8}  {}  {}", platform::local_hms(), record.target(), record.args());
        eprintln!("{line}");
        if let Ok(mut f) = self.file.lock()
            && let Some(f) = f.as_mut()
        {
            let _ = writeln!(f, "{line}");
        }
    }

    fn flush(&self) {
        if let Ok(mut f) = self.file.lock()
            && let Some(f) = f.as_mut()
        {
            let _ = f.flush();
        }
    }
}

/// Install the logger (once) and set the level; call again when Debug mode
/// is switched in Settings.
pub fn configure(debug: bool) {
    let _ = log::set_logger(&LOGGER);
    let file = debug
        .then(|| {
            let dir = settings::settings_dir();
            fs::create_dir_all(&dir).ok()?;
            OpenOptions::new().create(true).append(true).open(dir.join("debug.log")).ok()
        })
        .flatten();
    if let Ok(mut f) = LOGGER.file.lock() {
        *f = file;
    }
    log::set_max_level(if debug { log::LevelFilter::Debug } else { log::LevelFilter::Warn });
}
