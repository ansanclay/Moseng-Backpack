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
    if let Some(parent) = path.parent() {
        open_path(parent);
    }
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

/// Expand/collapse triangle, painted (the UI fonts lack ▸/▾).
pub fn chevron(painter: &egui::Painter, center: egui::Pos2, open: bool, size: f32, color: Color32) {
    let s = size / 2.0;
    let pts = if open {
        vec![center + egui::vec2(-s, -s * 0.5), center + egui::vec2(s, -s * 0.5), center + egui::vec2(0.0, s * 0.6)]
    } else {
        vec![center + egui::vec2(-s * 0.5, -s), center + egui::vec2(-s * 0.5, s), center + egui::vec2(s * 0.6, 0.0)]
    };
    painter.add(egui::Shape::convex_polygon(pts, color, egui::Stroke::NONE));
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
