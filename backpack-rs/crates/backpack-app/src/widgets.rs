//! Widgets shared by several extensions.

use std::path::Path;

use backpack_core::folder_model::FolderNode;
use backpack_core::pyfs;
use egui::{Color32, CornerRadius, FontId, RichText, Sense, Stroke, StrokeKind, Ui, vec2};

/// What happened in a folder tree this frame.
#[derive(Default)]
pub struct TreeAction {
    pub opened: Option<FolderNode>,
    pub reveal: Option<std::path::PathBuf>,
    /// Category disk name chosen for "New sub-folder…".
    pub new_subfolder: Option<String>,
}

/// Collapsible folder tree; `current` is highlighted.
pub fn folder_tree(
    ui: &mut Ui,
    root: &FolderNode,
    current: Option<&Path>,
    id_salt: &str,
    allow_new: bool,
) -> TreeAction {
    let mut action = TreeAction::default();
    node(ui, root, current, id_salt, allow_new, 0, &mut action);
    action
}

fn node(
    ui: &mut Ui,
    n: &FolderNode,
    current: Option<&Path>,
    id_salt: &str,
    allow_new: bool,
    depth: usize,
    action: &mut TreeAction,
) {
    let selected = current.is_some_and(|c| pyfs::same_path(c, &n.disk_path));
    let label = if n.is_category { RichText::new(&n.display_name).strong() } else { RichText::new(&n.display_name) };
    let mut header = |ui: &mut Ui| {
        let r = ui.selectable_label(selected, label.clone());
        if r.clicked() {
            action.opened = Some(n.clone());
        }
        r.context_menu(|ui| {
            if ui.button("Show in File Explorer").clicked() {
                action.reveal = Some(n.disk_path.clone());
                ui.close();
            }
            if allow_new && n.is_category && !n.is_quixel && depth == 1 && ui.button("New sub-folder…").clicked() {
                action.new_subfolder = Some(n.disk_name.clone());
                ui.close();
            }
        });
    };
    if n.children.is_empty() {
        ui.horizontal(|ui| {
            ui.add_space(18.0);
            header(ui);
        });
        return;
    }
    let id = ui.make_persistent_id((id_salt, &n.disk_path));
    egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, depth < 2)
        .show_header(ui, |ui| header(ui))
        .body(|ui| {
            for c in &n.children {
                node(ui, c, current, id_salt, allow_new, depth + 1, action);
            }
        });
}

/// A rounded tag chip with a colour dot. Returns the click response.
pub fn chip(ui: &mut Ui, text: &str, color: Color32, active: bool, text_color: Color32) -> egui::Response {
    let font = FontId::proportional(12.0);
    let galley = ui.painter().layout_no_wrap(text.to_string(), font, if active { Color32::BLACK } else { text_color });
    let size = vec2(galley.size().x + 26.0, 22.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let p = ui.painter();
    let radius = CornerRadius::same(11);
    if active {
        p.rect_filled(rect, radius, color);
    } else {
        let fill = if resp.hovered() { color.linear_multiply(0.22) } else { color.linear_multiply(0.10) };
        p.rect_filled(rect, radius, fill);
        p.rect_stroke(rect, radius, Stroke::new(1.0, color.linear_multiply(0.6)), StrokeKind::Inside);
        p.circle_filled(rect.left_center() + vec2(11.0, 0.0), 4.0, color);
    }
    let text_x = if active { rect.min.x + 13.0 } else { rect.min.x + 19.0 };
    p.galley(egui::pos2(text_x, rect.center().y - galley.size().y / 2.0), galley, text_color);
    resp
}

/// Five clickable stars; returns the new rating if one was clicked
/// (clicking the current rating clears it).
pub fn stars(ui: &mut Ui, rating: i64, color: Color32, off: Color32) -> Option<i64> {
    let mut out = None;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        for i in 1..=5 {
            let on = rating >= i;
            let r = ui
                .add(egui::Button::new(RichText::new("★").size(18.0).color(if on { color } else { off })).frame(false));
            if r.clicked() {
                out = Some(if rating == i { 0 } else { i });
            }
        }
    });
    out
}
