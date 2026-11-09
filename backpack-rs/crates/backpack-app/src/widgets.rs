//! Widgets shared by several panels, drawn the way the Python app's
//! stylesheet and delegates draw them.

use std::path::Path;

use backpack_core::folder_model::FolderNode;
use backpack_core::pyfs;
use egui::text::{LayoutJob, TextFormat};
use egui::{Align2, Color32, CornerRadius, FontId, Rect, RichText, Sense, Stroke, StrokeKind, Ui, Vec2, vec2};

use crate::theme::{self, Palette};
use crate::thumbs::{GRID_PX, Thumb, ThumbCache};
use crate::util;

/// `#sidebarTitle`: 9 px bold capitals, 1.8 px letter spacing, `$text_low`.
pub fn section_title(ui: &mut Ui, pal: &Palette, text: &str) -> egui::Response {
    let mut job = LayoutJob::default();
    job.append(
        &text.to_uppercase(),
        0.0,
        TextFormat { font_id: theme::bold(9.0), color: pal.text_low, extra_letter_spacing: 1.8, ..Default::default() },
    );
    ui.label(job)
}

/// `#primaryBtn`: `$primary` fill, dark bold text, 7 px radius.
pub fn primary_button(ui: &mut Ui, pal: &Palette, text: &str) -> egui::Response {
    let text = RichText::new(text).font(theme::bold(11.5)).color(Color32::from_rgb(0x1C, 0x24, 0x20));
    let id = ui.next_auto_id();
    let prev = ui.ctx().read_response(id);
    let fill = match prev {
        Some(r) if r.is_pointer_button_down_on() => pal.primary_pressed,
        Some(r) if r.hovered() => pal.primary_hover,
        _ => pal.accent,
    };
    ui.add(egui::Button::new(text).fill(fill).stroke(Stroke::NONE).corner_radius(7))
}

/// `#subToolbarBtn`: flat, `rgba(255,255,255,10)` on hover; when on,
/// `$primary_bg` with a 1 px `$primary` border and `$primary_hover` text.
pub fn tool_toggle(ui: &mut Ui, pal: &Palette, text: &str, on: bool) -> egui::Response {
    let id = ui.next_auto_id();
    let hovered = ui.ctx().read_response(id).is_some_and(|r| r.hovered());
    let color = if on {
        pal.primary_hover
    } else if hovered {
        pal.text
    } else {
        pal.text_low
    };
    let mut b =
        egui::Button::new(RichText::new(text).size(11.0).color(color)).corner_radius(4).min_size(vec2(0.0, 22.0));
    b = if on {
        b.fill(pal.accent_bg).stroke(Stroke::new(1.0, pal.accent))
    } else if hovered {
        b.fill(theme::white(pal.bg, 10)).stroke(Stroke::NONE)
    } else {
        b.fill(Color32::TRANSPARENT).stroke(Stroke::NONE)
    };
    ui.add(b)
}

/// The cream separator bar of the Explorer toolbar (`|`).
pub fn bar_separator(ui: &mut Ui) {
    ui.label(RichText::new("|").size(13.0).color(Color32::from_rgb(0x2A, 0x2D, 0x3A)));
}

/// A card as the Python thumbnail delegate paints it: 10 px radius,
/// translucent cream fill and hairline (stronger on hover, `$primary_bg` +
/// primary border when selected), the image filling the top 68 %, the name
/// in mono below.
#[allow(clippy::too_many_arguments)]
pub fn thumb_card(
    ui: &mut Ui,
    thumbs: &mut ThumbCache,
    pal: &Palette,
    key: &Path,
    source: Option<&Path>,
    cache: Option<&Path>,
    title: &str,
    subtitle: &str,
    selected: bool,
    size: Vec2,
) -> egui::Response {
    let (cell, _) = ui.allocate_exact_size(size, Sense::hover());
    let rect = cell.shrink(3.0);
    // Relative to the panel's id: several Collection panels show the same items.
    let resp = ui.interact(rect, ui.id().with(("thumb-card", key)), Sense::click());
    let painter = ui.painter_at(cell);
    let thumb_h = (rect.height() * 0.68).round();
    card_frame(&painter, pal, rect, selected, resp.hovered());
    let thumb_rect = Rect::from_min_size(rect.min + vec2(1.0, 1.0), vec2(rect.width() - 2.0, thumb_h));
    card_image(&painter, pal, thumbs, thumb_rect, source, cache, &util::ext_label(key));
    let tx = rect.min.x + 9.0;
    let tw = rect.width() - 18.0;
    let name_color = if selected { pal.primary_hover } else { pal.ink_mid };
    painter.galley(
        egui::pos2(tx, thumb_rect.max.y + 6.0),
        util::truncated(&painter, title, theme::mono(10.5), name_color, tw),
        name_color,
    );
    painter.galley(
        egui::pos2(tx, thumb_rect.max.y + 21.0),
        util::truncated(&painter, subtitle, FontId::proportional(10.0), pal.ink_low, tw),
        pal.ink_low,
    );
    resp
}

/// The card body (fill + hairline) of the Python delegate.
pub fn card_frame(painter: &egui::Painter, pal: &Palette, rect: Rect, selected: bool, hovered: bool) {
    let radius = CornerRadius::same(10);
    let (fill, stroke) = if selected {
        (pal.accent_bg, pal.accent.gamma_multiply(90.0 / 255.0))
    } else if hovered {
        (pal.card_hover, pal.card_border_hover)
    } else {
        (pal.card, pal.card_border)
    };
    painter.rect_filled(rect, radius, fill);
    painter.rect_stroke(rect, radius, Stroke::new(1.0, stroke), StrokeKind::Inside);
}

/// The image of a card, cropped to fill `rect` with the card's top corners
/// rounded; a placeholder (`#141A18` + type label) while loading.
pub fn card_image(
    painter: &egui::Painter,
    pal: &Palette,
    thumbs: &mut ThumbCache,
    rect: Rect,
    source: Option<&Path>,
    cache: Option<&Path>,
    placeholder: &str,
) {
    let radius = CornerRadius { nw: 9, ne: 9, sw: 0, se: 0 };
    match source.map(|s| thumbs.get(s, cache, GRID_PX)) {
        Some(Thumb::Ready(id, tex)) => {
            painter.add(
                egui::epaint::RectShape::filled(rect, radius, Color32::WHITE)
                    .with_texture(id, cover_uv(tex, rect.size())),
            );
        }
        other => {
            painter.rect_filled(rect, radius, pal.thumb_bg);
            let label = if matches!(other, Some(Thumb::Pending)) { "…" } else { placeholder };
            painter.text(rect.center(), Align2::CENTER_CENTER, label, FontId::proportional(18.0), pal.ink_low);
        }
    }
}

/// UV rectangle that crops a `tex`-sized image to cover `target` (centred).
pub fn cover_uv(tex: Vec2, target: Vec2) -> Rect {
    if tex.x <= 0.0 || tex.y <= 0.0 || target.x <= 0.0 || target.y <= 0.0 {
        return Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
    }
    let (ta, ia) = (target.x / target.y, tex.x / tex.y);
    if ia > ta {
        let w = ta / ia;
        Rect::from_min_max(egui::pos2(0.5 - w / 2.0, 0.0), egui::pos2(0.5 + w / 2.0, 1.0))
    } else {
        let h = ia / ta;
        Rect::from_min_max(egui::pos2(0.0, 0.5 - h / 2.0), egui::pos2(1.0, 0.5 + h / 2.0))
    }
}

/// What happened in a folder tree this frame.
#[derive(Default)]
pub struct TreeAction {
    pub opened: Option<FolderNode>,
    pub reveal: Option<std::path::PathBuf>,
    /// Category disk name chosen for "New sub-folder…".
    pub new_subfolder: Option<String>,
}

/// The folder tree as Python's `_FolderItemDelegate` paints it: every node
/// expanded, 28 px rows indented 14 px per level, one rounded bar for hover
/// (`rgba(255,255,255,20)`) and selection (`$primary` with the background
/// colour as text); categories semi-bold and dimmed, Quixel nodes in the
/// accent colour.
pub fn folder_tree(
    ui: &mut Ui,
    pal: &Palette,
    root: &FolderNode,
    current: Option<&Path>,
    allow_new: bool,
) -> TreeAction {
    let mut action = TreeAction::default();
    node(ui, pal, root, current, allow_new, 0, &mut action);
    action
}

fn node(
    ui: &mut Ui,
    pal: &Palette,
    n: &FolderNode,
    current: Option<&Path>,
    allow_new: bool,
    depth: usize,
    action: &mut TreeAction,
) {
    let selected = current.is_some_and(|c| pyfs::same_path(c, &n.disk_path));
    let width = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(vec2(width, 28.0), Sense::click());
    let bar = Rect::from_min_max(rect.min + vec2(3.0, 1.0), rect.max - vec2(6.0, 1.0));
    let painter = ui.painter();
    if selected {
        painter.rect_filled(bar, 5.0, pal.accent);
    } else if resp.hovered() {
        painter.rect_filled(bar, 5.0, theme::white(pal.bg, 20));
    }
    let strong = n.is_category || depth == 0;
    let color = if selected {
        pal.bg
    } else if n.is_category {
        pal.ink_low
    } else if n.is_quixel {
        pal.accent
    } else if resp.hovered() {
        Color32::from_rgb(0xF2, 0xEE, 0xDC)
    } else {
        pal.ink_mid
    };
    let font = if strong { theme::bold(13.0) } else { FontId::proportional(13.0) };
    let tx = rect.min.x + 12.0 + depth as f32 * 14.0;
    let galley = util::truncated(painter, &n.display_name, font, color, (bar.max.x - tx - 6.0).max(0.0));
    painter.galley(egui::pos2(tx, rect.center().y - galley.size().y / 2.0), galley, color);
    if resp.clicked() {
        action.opened = Some(n.clone());
    }
    resp.context_menu(|ui| {
        if ui.button("Show in File Explorer").clicked() {
            action.reveal = Some(n.disk_path.clone());
            ui.close();
        }
        if allow_new && n.is_category && !n.is_quixel && depth == 1 && ui.button("New sub-folder…").clicked() {
            action.new_subfolder = Some(n.disk_name.clone());
            ui.close();
        }
    });
    for c in &n.children {
        node(ui, pal, c, current, allow_new, depth + 1, action);
    }
}

/// A filter row as Python's `TagChip` / `#resChip`: left-aligned label with an
/// optional 8 px colour square, flat until hovered; when on, tinted with the
/// tag colour (14 % fill, 28 % border) or `$primary_bg` + primary border.
pub fn filter_row(ui: &mut Ui, pal: &Palette, text: &str, dot: Option<Color32>, active: bool) -> egui::Response {
    let width = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(vec2(width, 26.0), Sense::click());
    let painter = ui.painter();
    let radius = CornerRadius::same(5);
    let tint = dot.unwrap_or(pal.accent);
    if active {
        let (fill, stroke) = match dot {
            Some(c) => (theme::blend(pal.bg, c, 36.0 / 255.0), theme::blend(pal.bg, c, 71.0 / 255.0)),
            None => (pal.accent_bg, pal.accent),
        };
        painter.rect_filled(rect, radius, fill);
        painter.rect_stroke(rect, radius, Stroke::new(1.0, stroke), StrokeKind::Inside);
    } else if resp.hovered() {
        painter.rect_filled(rect, radius, theme::white(pal.bg, 10));
    }
    let mut x = rect.min.x + 12.0;
    if let Some(c) = dot {
        let sq = Rect::from_center_size(egui::pos2(x + 4.0, rect.center().y), vec2(8.0, 8.0));
        painter.rect_filled(sq, 2.0, c);
        x += 14.0;
    }
    let color = match (active, dot.is_some(), resp.hovered()) {
        (true, true, _) => tint,
        (true, false, _) => pal.primary_hover,
        (false, true, true) => Color32::from_rgb(0xCD, 0xD0, 0xDF),
        (false, true, false) => pal.slate,
        (false, false, true) => pal.text,
        (false, false, false) => pal.text_low,
    };
    let galley = util::truncated(painter, text, FontId::proportional(11.5), color, rect.max.x - x - 8.0);
    painter.galley(egui::pos2(x, rect.center().y - galley.size().y / 2.0), galley, color);
    resp
}

/// The Inspector's tag pill (Python `TagLabel`): 24 px, tag colour at
/// 48 / 96 alpha, `#cdd0df` 11 px text; the "×" appears on hover.
pub fn tag_pill(ui: &mut Ui, pal: &Palette, text: &str, color: Color32) -> egui::Response {
    let font = FontId::proportional(11.0);
    let ink = Color32::from_rgb(0xCD, 0xD0, 0xDF);
    let galley = ui.painter().layout_no_wrap(text.to_string(), font, ink);
    let size = vec2(galley.size().x + 8.0 + 4.0 + 19.0, 24.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let p = ui.painter();
    let radius = CornerRadius::same(12);
    p.rect_filled(rect, radius, theme::blend(pal.bg, color, 48.0 / 255.0));
    p.rect_stroke(rect, radius, Stroke::new(1.0, theme::blend(pal.bg, color, 96.0 / 255.0)), StrokeKind::Inside);
    p.galley(egui::pos2(rect.min.x + 8.0, rect.center().y - galley.size().y / 2.0), galley, ink);
    if resp.hovered() {
        let c = egui::pos2(rect.max.x - 12.0, rect.center().y);
        p.circle_filled(c, 8.0, Color32::from_black_alpha(if resp.is_pointer_button_down_on() { 120 } else { 40 }));
        p.text(c, Align2::CENTER_CENTER, "×", theme::bold(13.0), Color32::WHITE);
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cover_crop_keeps_the_centre() {
        // A wide image in a square: crop the sides equally.
        let uv = cover_uv(vec2(200.0, 100.0), vec2(50.0, 50.0));
        assert!((uv.min.x - 0.25).abs() < 1e-6 && (uv.max.x - 0.75).abs() < 1e-6);
        assert_eq!((uv.min.y, uv.max.y), (0.0, 1.0));
        // A tall image in a wide slot: crop top and bottom.
        let uv = cover_uv(vec2(100.0, 400.0), vec2(100.0, 50.0));
        assert!((uv.min.y - 0.4375).abs() < 1e-6 && (uv.max.y - 0.5625).abs() < 1e-6);
    }
}
