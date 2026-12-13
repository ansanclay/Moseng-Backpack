//! Small OS / formatting helpers.

use std::path::Path;
use std::sync::Arc;

use egui::text::{LayoutJob, TextFormat, TextWrapping};
use egui::{Color32, FontId, Galley};

/// Open a file or folder with its default application.
pub fn open_path(path: &Path) {
    if let Err(e) = open::that_detached(path) {
        log::warn!("open {} failed: {e}", path.display());
    }
}

/// Show the file selected in the OS file manager.
pub fn reveal(path: &Path) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let arg = format!("/select,\"{}\"", path.display());
        if std::process::Command::new("explorer.exe").raw_arg(arg).spawn().is_ok() {
            return;
        }
    }
    // Linux: the file manager's D-Bus interface (Dolphin, Nautilus, Nemo…)
    // opens the folder with the file selected.
    #[cfg(target_os = "linux")]
    {
        let uri = file_uri(&std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf()));
        let shown = std::process::Command::new("dbus-send")
            .args([
                "--session",
                "--print-reply",
                "--dest=org.freedesktop.FileManager1",
                "--type=method_call",
                "/org/freedesktop/FileManager1",
                "org.freedesktop.FileManager1.ShowItems",
            ])
            .arg(format!("array:string:{uri}"))
            .arg("string:")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        if shown {
            return;
        }
    }
    if let Some(parent) = path.parent() {
        open_path(parent);
    }
}

/// `file:///…` with the path's bytes percent-encoded (and `,`, which
/// dbus-send would split an array on).
#[cfg(target_os = "linux")]
fn file_uri(path: &Path) -> String {
    use std::os::unix::ffi::OsStrExt;
    let mut uri = String::from("file://");
    for &b in path.as_os_str().as_bytes() {
        if b.is_ascii_alphanumeric() || b"/-._~".contains(&b) {
            uri.push(b as char);
        } else {
            uri.push_str(&format!("%{b:02X}"));
        }
    }
    uri
}

pub fn human_size(n: u64) -> String {
    let mut v = n as f64;
    for unit in ["B", "KB", "MB", "GB"] {
        if v < 1024.0 {
            return if unit == "B" { format!("{n} B") } else { format!("{v:.1} {unit}") };
        }
        v /= 1024.0;
    }
    format!("{v:.1} TB")
}

/// One line of text cut with "…" to fit `width`.
pub fn truncated(painter: &egui::Painter, text: &str, font: FontId, color: Color32, width: f32) -> Arc<Galley> {
    let mut job = LayoutJob::single_section(text.to_owned(), TextFormat::simple(font, color));
    job.wrap =
        TextWrapping { max_width: width.max(1.0), max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
    painter.layout_job(job)
}

pub fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// Fit a `size` image into `rect`, keeping its aspect ratio (centred).
pub fn fit_rect(size: egui::Vec2, rect: egui::Rect) -> egui::Rect {
    if size.x <= 0.0 || size.y <= 0.0 {
        return rect;
    }
    let scale = (rect.width() / size.x).min(rect.height() / size.y);
    egui::Rect::from_center_size(rect.center(), size * scale)
}

/// Short type label shown on cards without a thumbnail ("FBX", "HIP" …).
pub fn ext_label(path: &Path) -> String {
    let name = backpack_core::pyfs::file_name(path);
    let suffix = backpack_core::geo::cache_suffix(&name);
    let ext = if suffix.is_empty() { backpack_core::pyfs::suffix_of(&name) } else { suffix };
    match ext.trim_start_matches('.').to_uppercase() {
        e if e.is_empty() => "FILE".into(),
        e => e,
    }
}
