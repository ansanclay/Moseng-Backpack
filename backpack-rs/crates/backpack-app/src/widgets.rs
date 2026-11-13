//! The component kit. Every panel is built from these, so rows, pills,
//! buttons, badges and cards look — and move — the same everywhere.
//!
//! Motion follows two rules: feedback (hover, press, selection) fades over
//! [`FAST`]; anything that enters, moves or resizes eases over [`BASE`].

use std::f32::consts::PI;
use std::path::{Path, PathBuf};
use std::time::Duration;

use backpack_core::folder_model::FolderNode;
use backpack_core::pyfs;
use egui::collapsing_header::CollapsingState;
use egui::emath::easing;
use egui::epaint::RectShape;
use egui::{
    Align, Align2, Color32, CornerRadius, FontId, Id, Layout, Pos2, Rect, Response, RichText, Sense, Stroke,
    StrokeKind, Ui, UiBuilder, Vec2, pos2, vec2,
};

use crate::icons::{self, Icon};
use crate::theme::{self, BASE, FAST, Palette, RADIUS_SM, mix};
use crate::thumbs::{GRID_PX, Thumb, ThumbCache};
use crate::util;

// ── Motion ──────────────────────────────────────────────────────────────────

/// 0 → 1 while `on`, easing back when it stops (hover, selection, focus).
pub fn fade(ctx: &egui::Context, id: Id, on: bool) -> f32 {
    ctx.animate_bool_with_time_and_easing(id, on, FAST, easing::cubic_out)
}

/// 0 → 1 over `secs` from the moment `id` shows up; starts over once it has
/// been away for a frame (dialogs, toasts, drop targets).
pub fn appear(ctx: &egui::Context, id: Id, secs: f32) -> f32 {
    let now = ctx.input(|i| i.time);
    let frame = ctx.cumulative_frame_nr();
    let start = ctx.data_mut(|d| {
        let seen: &mut (f64, u64) = d.get_temp_mut_or_insert_with(id, || (now, frame));
        if frame > seen.1 + 1 {
            seen.0 = now;
        }
        seen.1 = frame;
        seen.0
    });
    let t = ((now - start) as f32 / secs).clamp(0.0, 1.0);
    if t < 1.0 {
        ctx.request_repaint();
    }
    easing::cubic_out(t)
}

/// The fill of a row / pill: hover fades in under the pointer, the selected
/// tone replaces it.
fn row_bg(painter: &egui::Painter, pal: &Palette, rect: Rect, hover: f32, selected: f32) {
    if hover > 0.0 && selected < 1.0 {
        painter.rect_filled(rect, RADIUS_SM, pal.hover.gamma_multiply(hover * (1.0 - selected)));
    }
    if selected > 0.0 {
        painter.rect_filled(rect, RADIUS_SM, pal.selected.gamma_multiply(selected));
    }
}

// ── Rows & sections ─────────────────────────────────────────────────────────

pub const ROW_H: f32 = 30.0;

/// A list row: `[icon | swatch] label …… trailing [✓]`.
#[derive(Default)]
pub struct Row<'a> {
    pub icon: Option<Icon>,
    /// A colour swatch in place of the icon (tags).
    pub dot: Option<Color32>,
    pub label: &'a str,
    /// Right-aligned caption (counts).
    pub trailing: Option<&'a str>,
    pub selected: bool,
    /// `Some` reserves the ✓ slot of a pickable option; `Some(true)` shows it.
    pub check: Option<bool>,
    pub indent: f32,
    /// Medium weight.
    pub strong: bool,
    /// Colour of the icon and label (destructive entries).
    pub tint: Option<Color32>,
}

pub fn list_row(ui: &mut Ui, pal: &Palette, salt: impl egui::AsIdSalt, row: Row<'_>) -> Response {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::hover());
    let id = ui.id().with(("row", salt));
    let resp = ui.interact(rect, id, Sense::click());
    let ctx = ui.ctx().clone();
    let h = fade(&ctx, id.with("h"), resp.hovered());
    let s = fade(&ctx, id.with("s"), row.selected);
    let painter = ui.painter();
    row_bg(painter, pal, rect.shrink2(vec2(0.0, 1.0)), h, s);
    let cy = rect.center().y;
    let mut x = rect.left() + 8.0 + row.indent;
    if let Some(color) = row.dot {
        painter.rect_filled(Rect::from_center_size(pos2(x + 6.0, cy), vec2(8.0, 8.0)), 2.5, color);
        x += 20.0;
    } else if let Some(icon) = row.icon {
        let tint = row.tint.unwrap_or_else(|| mix(pal.muted, pal.text, s.max(h * 0.6)));
        icons::paint(painter, icon, pos2(x + 7.0, cy), 14.0, tint);
        x += 22.0;
    }
    let mut right = rect.right() - 8.0;
    if let Some(on) = row.check {
        let c = fade(&ctx, id.with("c"), on);
        if c > 0.0 {
            icons::paint(painter, Icon::Check, pos2(right - 6.0, cy), 9.0 + 4.0 * c, pal.ok.gamma_multiply(c));
        }
        right -= 20.0;
    }
    if let Some(t) = row.trailing {
        let g = painter.layout_no_wrap(t.to_string(), theme::mono(11.0), pal.muted);
        right -= g.size().x;
        painter.galley(pos2(right, cy - g.size().y / 2.0), g, pal.muted);
        right -= 8.0;
    }
    let ink = row.tint.unwrap_or_else(|| mix(pal.text_2, pal.text, s.max(h)));
    let font = if row.strong { theme::medium(13.0) } else { FontId::proportional(13.0) };
    let g = util::truncated(painter, row.label, font, ink, (right - x).max(0.0));
    painter.galley(pos2(x, cy - g.size().y / 2.0), g, ink);
    resp
}

/// Set up a popup menu's content: `width` wide (a popup has no width of its
/// own for rows to fill), its rows touching.
pub fn menu(ui: &mut Ui, width: f32) {
    ui.set_width(width);
    ui.spacing_mut().item_spacing.y = 0.0;
}

/// A menu entry: `true` when it is chosen, which also closes the menu.
/// `danger` marks a destructive entry.
pub fn menu_item(ui: &mut Ui, pal: &Palette, icon: Icon, label: &str, danger: bool) -> bool {
    let row = Row { icon: Some(icon), label, tint: danger.then_some(pal.danger), ..Default::default() };
    let chosen = list_row(ui, pal, label, row).clicked();
    if chosen {
        ui.close();
    }
    chosen
}

/// A collapsible section: `icon  Title (n) …… ⌃`. The chevron turns and the
/// body slides open; the state is remembered per `salt`.
#[allow(clippy::too_many_arguments)]
pub fn section<R>(
    ui: &mut Ui,
    pal: &Palette,
    salt: impl egui::AsIdSalt,
    icon: Icon,
    title: &str,
    count: Option<usize>,
    default_open: bool,
    body: impl FnOnce(&mut Ui) -> R,
) -> Option<R> {
    let id = ui.make_persistent_id(("section", salt));
    let mut state = CollapsingState::load_with_default_open(ui.ctx(), id, default_open);
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::click());
    if resp.clicked() {
        state.toggle(ui);
    }
    let open = state.openness(ui.ctx());
    let h = fade(ui.ctx(), id.with("h"), resp.hovered());
    let painter = ui.painter();
    let cy = rect.center().y;
    icons::paint(painter, icon, pos2(rect.left() + 15.0, cy), 14.0, mix(pal.muted, pal.text_2, h));
    let title_g = painter.layout_no_wrap(title.to_string(), theme::medium(13.0), pal.text);
    let tx = rect.left() + 30.0;
    let tw = title_g.size().x;
    painter.galley(pos2(tx, cy - title_g.size().y / 2.0), title_g, pal.text);
    if let Some(n) = count {
        painter.text(
            pos2(tx + tw + 5.0, cy),
            Align2::LEFT_CENTER,
            format!("({n})"),
            FontId::proportional(13.0),
            pal.muted,
        );
    }
    // Down when closed, up when open.
    icons::chevron(painter, pos2(rect.right() - 14.0, cy), 9.0, open * PI, mix(pal.muted, pal.text, h));
    state.show_body_unindented(ui, body).map(|r| r.inner)
}

/// A hairline between sections, with room around it.
pub fn divider(ui: &mut Ui, pal: &Palette) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 13.0), Sense::hover());
    ui.painter().hline(rect.x_range(), rect.center().y, Stroke::new(1.0, pal.divider));
}

/// A small caption above a group of controls.
pub fn caption(ui: &mut Ui, pal: &Palette, text: &str) -> Response {
    ui.label(RichText::new(text).font(theme::medium(11.5)).color(pal.muted))
}

// ── Pills ───────────────────────────────────────────────────────────────────

pub enum Seg<'a> {
    Text(&'a str),
    /// An icon with its tooltip.
    Icon(Icon, &'a str),
}

const SEG_H: f32 = 26.0;

fn seg_widths(ui: &Ui, items: &[Seg<'_>]) -> Vec<f32> {
    items
        .iter()
        .map(|it| match it {
            Seg::Text(t) => {
                ui.painter().layout_no_wrap(t.to_string(), theme::medium(12.5), Color32::PLACEHOLDER).size().x + 22.0
            }
            Seg::Icon(..) => 30.0,
        })
        .collect()
}

/// Width [`segmented`] will take (to centre it).
pub fn segmented_width(ui: &Ui, items: &[Seg<'_>], boxed: bool) -> f32 {
    let w = seg_widths(ui, items);
    let gaps = if boxed { 0.0 } else { 2.0 * w.len().saturating_sub(1) as f32 };
    w.iter().sum::<f32>() + gaps + if boxed { 4.0 } else { 0.0 }
}

/// Pill tabs: one of `items` is picked and its pill slides to the new choice.
/// `boxed` puts them in an inset well (toolbar toggles); bare pills are for
/// navigation. Returns the item clicked.
pub fn segmented(
    ui: &mut Ui,
    pal: &Palette,
    salt: impl egui::AsIdSalt,
    items: &[Seg<'_>],
    selected: Option<usize>,
    boxed: bool,
) -> Option<usize> {
    let widths = seg_widths(ui, items);
    let pad = if boxed { 2.0 } else { 0.0 };
    let gap = if boxed { 0.0 } else { 2.0 };
    let total = segmented_width(ui, items, boxed);
    let (rect, _) = ui.allocate_exact_size(vec2(total, SEG_H + 2.0 * pad), Sense::hover());
    let id = ui.id().with(("seg", salt));
    let ctx = ui.ctx().clone();
    let painter = ui.painter().clone();
    if boxed {
        painter.rect_filled(rect, 8.0, pal.inset);
        painter.rect_stroke(rect, 8.0, Stroke::new(1.0, pal.border), StrokeKind::Inside);
    }
    let mut rects = Vec::with_capacity(items.len());
    let mut x = rect.left() + pad;
    for w in &widths {
        rects.push(Rect::from_min_size(pos2(x, rect.top() + pad), vec2(*w, SEG_H)));
        x += w + gap;
    }
    let on = fade(&ctx, id.with("on"), selected.is_some());
    if let Some(target) = selected.and_then(|i| rects.get(i)) {
        let ax = ctx.animate_value_with_time(id.with("x"), target.left() - rect.left(), BASE);
        let aw = ctx.animate_value_with_time(id.with("w"), target.width(), BASE);
        let pill = Rect::from_min_size(pos2(rect.left() + ax, target.top()), vec2(aw, SEG_H));
        painter.rect_filled(pill, RADIUS_SM, pal.selected.gamma_multiply(on));
    }
    let mut clicked = None;
    for (i, item) in items.iter().enumerate() {
        let mut r = ui.interact(rects[i], id.with(i), Sense::click());
        let active = selected == Some(i);
        let h = fade(&ctx, id.with(("h", i)), r.hovered());
        if !active && h > 0.0 {
            painter.rect_filled(rects[i], RADIUS_SM, pal.hover.gamma_multiply(h));
        }
        let ink = if active { pal.text } else { mix(pal.muted, pal.text, h) };
        match item {
            Seg::Text(t) => {
                painter.text(rects[i].center(), Align2::CENTER_CENTER, t, theme::medium(12.5), ink);
            }
            Seg::Icon(icon, tip) => {
                icons::paint(&painter, *icon, rects[i].center(), 14.0, ink);
                r = r.on_hover_text(*tip);
            }
        }
        if r.clicked() {
            clicked = Some(i);
        }
    }
    clicked
}

// ── Buttons ─────────────────────────────────────────────────────────────────

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// The one main action of a view: near-white fill.
    Primary,
    /// Secondary actions: hairline outline.
    Outline,
    /// Tertiary: bare until hovered.
    Ghost,
    /// Destructive.
    Danger,
}

/// A 28 px button with an optional leading icon (or only an icon, with
/// empty `text`).
pub fn button(ui: &mut Ui, pal: &Palette, kind: Kind, icon: Option<Icon>, text: &str) -> Response {
    let galley = ui.painter().layout_no_wrap(text.to_string(), theme::medium(12.5), Color32::PLACEHOLDER);
    let (pad, icon_w) = match (icon.is_some(), text.is_empty()) {
        (true, true) => (7.0, 14.0),
        (true, false) => (11.0, 20.0),
        (false, _) => (13.0, 0.0),
    };
    let (rect, resp) = ui.allocate_exact_size(vec2(galley.size().x + icon_w + 2.0 * pad, 28.0), Sense::click());
    let h = fade(ui.ctx(), resp.id.with("h"), resp.hovered());
    let down = if resp.is_pointer_button_down_on() { 1.0 } else { 0.0 };
    let painter = ui.painter();
    let radius = 7.0;
    let ink = match kind {
        Kind::Primary => {
            painter.rect_filled(rect, radius, mix(pal.primary, pal.bg, 0.10 * h + 0.10 * down));
            pal.on_primary
        }
        Kind::Danger => {
            painter.rect_filled(rect, radius, mix(pal.danger, pal.bg, 0.12 * h + 0.12 * down));
            Color32::WHITE
        }
        Kind::Outline => {
            painter.rect_filled(rect, radius, mix(pal.hover, pal.selected, down).gamma_multiply(h));
            painter.rect_stroke(
                rect,
                radius,
                Stroke::new(1.0, mix(pal.border, pal.border_strong, h)),
                StrokeKind::Inside,
            );
            mix(pal.text_2, pal.text, h)
        }
        Kind::Ghost => {
            painter.rect_filled(rect, radius, mix(pal.hover, pal.selected, down).gamma_multiply(h));
            mix(pal.muted, pal.text, h)
        }
    };
    let mut x = rect.left() + pad;
    if let Some(icon) = icon {
        icons::paint(painter, icon, pos2(x + 7.0, rect.center().y), 14.0, ink);
        x += icon_w;
    }
    painter.galley(pos2(x, rect.center().y - galley.size().y / 2.0), galley, ink);
    resp
}

/// A 26 px icon toggle: bare, lit while `on`.
pub fn icon_button(ui: &mut Ui, pal: &Palette, icon: Icon, on: bool) -> Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(28.0, 26.0), Sense::click());
    let ctx = ui.ctx().clone();
    let h = fade(&ctx, resp.id.with("h"), resp.hovered());
    let s = fade(&ctx, resp.id.with("s"), on);
    row_bg(ui.painter(), pal, rect, h, s);
    icons::paint(ui.painter(), icon, rect.center(), 14.0, mix(pal.muted, pal.text, h.max(s)));
    resp
}

// ── Badges ──────────────────────────────────────────────────────────────────

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Neutral,
    Ok,
    Warn,
}

const BADGE_H: f32 = 18.0;

fn badge_width(painter: &egui::Painter, icon: bool, text: &str) -> f32 {
    painter.layout_no_wrap(text.to_string(), theme::medium(10.5), Color32::PLACEHOLDER).size().x
        + if icon { 14.0 } else { 0.0 }
        + 12.0
}

/// Paint an outlined badge with its left-top at `pos`; `solid` backs it for
/// use over an image. Returns its rectangle.
#[allow(clippy::too_many_arguments)]
pub fn paint_badge(
    painter: &egui::Painter,
    pal: &Palette,
    pos: Pos2,
    icon: Option<Icon>,
    text: &str,
    tone: Tone,
    solid: bool,
) -> Rect {
    let ink = match tone {
        Tone::Neutral => pal.text_2,
        Tone::Ok => pal.ok,
        Tone::Warn => pal.warn,
    };
    let rect = Rect::from_min_size(pos, vec2(badge_width(painter, icon.is_some(), text), BADGE_H));
    if solid {
        painter.rect_filled(rect, 5.0, pal.inset.gamma_multiply(0.88));
    }
    let outline = if tone == Tone::Neutral { pal.border_strong } else { mix(pal.card, ink, 0.45) };
    painter.rect_stroke(rect, 5.0, Stroke::new(1.0, outline), StrokeKind::Inside);
    let mut x = rect.left() + 6.0;
    if let Some(icon) = icon {
        icons::paint(painter, icon, pos2(x + 5.0, rect.center().y), 11.0, ink);
        x += 14.0;
    }
    let g = painter.layout_no_wrap(text.to_string(), theme::medium(10.5), ink);
    painter.galley(pos2(x, rect.center().y - g.size().y / 2.0), g, ink);
    rect
}

pub fn badge(ui: &mut Ui, pal: &Palette, icon: Option<Icon>, text: &str, tone: Tone) -> Response {
    let w = badge_width(ui.painter(), icon.is_some(), text);
    let (rect, resp) = ui.allocate_exact_size(vec2(w, BADGE_H), Sense::hover());
    paint_badge(ui.painter(), pal, rect.min, icon, text, tone, false);
    resp
}

/// A tag: tinted outline pill with the tag's colour; the × shows on hover.
pub fn tag_pill(ui: &mut Ui, pal: &Palette, text: &str, color: Color32) -> Response {
    let g = ui.painter().layout_no_wrap(text.to_string(), FontId::proportional(11.5), pal.text_2);
    let (rect, resp) = ui.allocate_exact_size(vec2(g.size().x + 20.0 + 22.0, 24.0), Sense::click());
    let h = fade(ui.ctx(), resp.id.with("h"), resp.hovered());
    let p = ui.painter();
    let radius = CornerRadius::same(12);
    p.rect_filled(rect, radius, mix(pal.card, color, 0.10 + 0.06 * h));
    p.rect_stroke(rect, radius, Stroke::new(1.0, mix(pal.card, color, 0.40)), StrokeKind::Inside);
    p.circle_filled(pos2(rect.left() + 11.0, rect.center().y), 3.5, color);
    p.galley(pos2(rect.left() + 20.0, rect.center().y - g.size().y / 2.0), g, mix(pal.text_2, pal.text, h));
    if h > 0.0 {
        icons::paint(p, Icon::X, pos2(rect.right() - 12.0, rect.center().y), 10.0, pal.text.gamma_multiply(h));
    }
    resp
}

// ── Inputs ──────────────────────────────────────────────────────────────────

/// A search box: inset well, magnifier, clear button. `id` is the text
/// field's id (focus it with `ctx.memory_mut(|m| m.request_focus(id))`).
pub fn search_field(ui: &mut Ui, pal: &Palette, id: Id, text: &mut String, hint: &str, width: f32) -> Response {
    let (rect, _) = ui.allocate_exact_size(vec2(width, 28.0), Sense::hover());
    let ctx = ui.ctx().clone();
    let f = fade(&ctx, id.with("focus"), ui.memory(|m| m.has_focus(id)));
    let painter = ui.painter().clone();
    painter.rect_filled(rect, 7.0, pal.inset);
    painter.rect_stroke(rect, 7.0, Stroke::new(1.0, mix(pal.border, pal.muted, f)), StrokeKind::Inside);
    let cy = rect.center().y;
    icons::paint(&painter, Icon::Search, pos2(rect.left() + 14.0, cy), 13.0, mix(pal.muted, pal.text_2, f));
    let inner = Rect::from_min_max(pos2(rect.left() + 27.0, rect.top()), pos2(rect.right() - 24.0, rect.bottom()));
    let mut child = ui.new_child(UiBuilder::new().max_rect(inner).layout(Layout::left_to_right(Align::Center)));
    let mut resp = child.add(
        egui::TextEdit::singleline(text)
            .id(id)
            .frame(egui::Frame::NONE)
            .hint_text(RichText::new(hint).color(pal.faint))
            .text_color(pal.text)
            .desired_width(inner.width()),
    );
    if !text.is_empty() {
        let x_rect = Rect::from_center_size(pos2(rect.right() - 13.0, cy), vec2(20.0, 20.0));
        let x = ui.interact(x_rect, id.with("clear"), Sense::click());
        let h = fade(&ctx, id.with("clear-h"), x.hovered());
        icons::paint(&painter, Icon::X, x_rect.center(), 10.0, mix(pal.muted, pal.text, h));
        if x.clicked() {
            text.clear();
            resp.mark_changed();
        }
    }
    resp
}

/// A single-line text input: the same 28 px inset well as the search box.
pub fn text_field(ui: &mut Ui, text: &mut String, hint: &str, width: f32) -> Response {
    ui.add(egui::TextEdit::singleline(text).hint_text(hint).desired_width(width).margin(egui::Margin::symmetric(8, 6)))
}

/// A checkbox option: box, a ✓ that pops in when ticked, label. Clicking the
/// row flips `on`.
pub fn check_row(ui: &mut Ui, pal: &Palette, salt: impl egui::AsIdSalt, label: &str, on: &mut bool) -> Response {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::hover());
    let id = ui.id().with(("check", salt));
    let mut resp = ui.interact(rect, id, Sense::click());
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    let ctx = ui.ctx().clone();
    let h = fade(&ctx, id.with("h"), resp.hovered());
    let s = fade(&ctx, id.with("s"), *on);
    let painter = ui.painter();
    row_bg(painter, pal, rect.shrink2(vec2(0.0, 1.0)), h, 0.0);
    let cy = rect.center().y;
    let b = Rect::from_center_size(pos2(rect.left() + 15.0, cy), vec2(15.0, 15.0));
    painter.rect_filled(b, 4.0, pal.inset);
    painter.rect_stroke(
        b,
        4.0,
        Stroke::new(1.2, mix(pal.border_strong, pal.text_2, s.max(h * 0.5))),
        StrokeKind::Inside,
    );
    if s > 0.0 {
        icons::paint(painter, Icon::Check, b.center(), 6.0 + 5.0 * s, pal.ok.gamma_multiply(s));
    }
    let ink = mix(pal.text_2, pal.text, s.max(h));
    let g =
        util::truncated(painter, label, FontId::proportional(13.0), ink, (rect.right() - rect.left() - 38.0).max(0.0));
    painter.galley(pos2(rect.left() + 30.0, cy - g.size().y / 2.0), g, ink);
    resp
}

/// A radio option: ring, a dot that grows in when chosen, label, caption.
pub fn radio_row(
    ui: &mut Ui,
    pal: &Palette,
    salt: impl egui::AsIdSalt,
    label: &str,
    trailing: Option<&str>,
    selected: bool,
) -> Response {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::hover());
    let id = ui.id().with(("radio", salt));
    let resp = ui.interact(rect, id, Sense::click());
    let ctx = ui.ctx().clone();
    let h = fade(&ctx, id.with("h"), resp.hovered());
    let s = fade(&ctx, id.with("s"), selected);
    let painter = ui.painter();
    row_bg(painter, pal, rect.shrink2(vec2(0.0, 1.0)), h, 0.0);
    let cy = rect.center().y;
    let c = pos2(rect.left() + 15.0, cy);
    painter.circle(c, 6.5, pal.inset, Stroke::new(1.2, mix(pal.border_strong, pal.text_2, s.max(h * 0.5))));
    if s > 0.0 {
        painter.circle_filled(c, 3.2 * s, pal.text_2);
    }
    let mut right = rect.right() - 8.0;
    if let Some(t) = trailing {
        let g = painter.layout_no_wrap(t.to_string(), theme::mono(11.0), pal.muted);
        right -= g.size().x;
        painter.galley(pos2(right, cy - g.size().y / 2.0), g, pal.muted);
        right -= 8.0;
    }
    let ink = mix(pal.text_2, pal.text, s.max(h));
    let g = util::truncated(painter, label, FontId::proportional(13.0), ink, (right - rect.left() - 30.0).max(0.0));
    painter.galley(pos2(rect.left() + 30.0, cy - g.size().y / 2.0), g, ink);
    resp
}

/// A thin slider with a ring thumb.
pub fn slider(
    ui: &mut Ui,
    pal: &Palette,
    value: &mut f32,
    range: std::ops::RangeInclusive<f32>,
    width: f32,
) -> Response {
    let (rect, mut resp) = ui.allocate_exact_size(vec2(width, 22.0), Sense::click_and_drag());
    let (lo, hi) = (*range.start(), *range.end());
    let (x0, x1) = (rect.left() + 7.0, rect.right() - 7.0);
    if let Some(p) = resp.interact_pointer_pos() {
        let t = ((p.x - x0) / (x1 - x0)).clamp(0.0, 1.0);
        let v = lo + (hi - lo) * t;
        if v != *value {
            *value = v;
            resp.mark_changed();
        }
    }
    let h = fade(ui.ctx(), resp.id.with("h"), resp.hovered() || resp.dragged());
    let t = ((*value - lo) / (hi - lo)).clamp(0.0, 1.0);
    let cy = rect.center().y;
    let x = x0 + (x1 - x0) * t;
    let painter = ui.painter();
    painter.rect_filled(Rect::from_min_max(pos2(x0, cy - 1.5), pos2(x1, cy + 1.5)), 1.5, pal.border);
    painter.rect_filled(Rect::from_min_max(pos2(x0, cy - 1.5), pos2(x, cy + 1.5)), 1.5, mix(pal.muted, pal.text_2, h));
    painter.circle(pos2(x, cy), 6.0 + h, pal.inset, Stroke::new(1.5, mix(pal.text_2, pal.text, h)));
    resp
}

/// Five clickable stars; returns the new rating if one was clicked
/// (clicking the current rating clears it).
pub fn stars(ui: &mut Ui, pal: &Palette, rating: i64) -> Option<i64> {
    let mut out = None;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 1.0;
        for i in 1..=5 {
            let (rect, resp) = ui.allocate_exact_size(vec2(20.0, 22.0), Sense::click());
            let h = fade(ui.ctx(), resp.id.with("h"), resp.hovered());
            let color = if rating >= i { pal.gold } else { mix(pal.border_strong, pal.muted, h) };
            ui.painter().text(rect.center(), Align2::CENTER_CENTER, "★", FontId::proportional(16.0 + h), color);
            if resp.clicked() {
                out = Some(if rating == i { 0 } else { i });
            }
        }
    });
    out
}

/// `key …… value` with a hairline below — the Inspector's fact table.
pub fn fact_row(ui: &mut Ui, pal: &Palette, key: &str, value: &str) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 26.0), Sense::hover());
    let p = ui.painter();
    let cy = rect.center().y;
    p.hline(rect.x_range(), rect.bottom() - 0.5, Stroke::new(1.0, pal.divider));
    p.text(pos2(rect.left() + 2.0, cy), Align2::LEFT_CENTER, key, FontId::proportional(12.0), pal.muted);
    let x = rect.left() + 96.0;
    let g = util::truncated(p, value, theme::mono(11.5), pal.text_2, (rect.right() - x - 2.0).max(0.0));
    p.galley(pos2(x, cy - g.size().y / 2.0), g, pal.text_2);
}

// ── Cards ───────────────────────────────────────────────────────────────────

/// An item card's body: a touch lighter than its panel, hairline outline;
/// brighter under the pointer, a bright outline when selected.
pub fn card_frame(painter: &egui::Painter, pal: &Palette, rect: Rect, hover: f32, selected: f32) {
    let radius = CornerRadius::same(8);
    let base = mix(pal.card, pal.text, 0.03);
    let fill = mix(mix(base, mix(pal.card, pal.text, 0.07), hover), pal.selected, selected);
    let outline = mix(mix(pal.border, pal.border_strong, hover), pal.text_2, selected);
    painter.rect_filled(rect, radius, fill);
    painter.rect_stroke(rect, radius, Stroke::new(1.0, outline), StrokeKind::Inside);
}

/// A pulsing placeholder for content that is still loading.
pub fn skeleton(painter: &egui::Painter, pal: &Palette, rect: Rect, radius: CornerRadius) {
    let ctx = painter.ctx();
    let t = ctx.input(|i| i.time) as f32;
    painter.rect_filled(rect, radius, mix(pal.inset, pal.hover, 0.5 + 0.5 * (t * 3.2).sin()));
    ctx.request_repaint_after(Duration::from_millis(33));
}

/// An image cropped to cover `rect` (its corners rounded by `radius`): a
/// skeleton while it loads, then a short fade-in; a type label when there
/// is nothing to show.
#[allow(clippy::too_many_arguments)]
pub fn card_image(
    painter: &egui::Painter,
    pal: &Palette,
    thumbs: &mut ThumbCache,
    rect: Rect,
    radius: CornerRadius,
    source: Option<&Path>,
    cache: Option<&Path>,
    placeholder: &str,
) {
    match source.map(|s| thumbs.get(s, cache, GRID_PX)) {
        Some(Thumb::Ready(id, tex, age)) => {
            let a = easing::cubic_out((age / BASE).clamp(0.0, 1.0));
            if a < 1.0 {
                painter.rect_filled(rect, radius, pal.inset);
                painter.ctx().request_repaint();
            }
            let tint = Color32::WHITE.gamma_multiply(a);
            painter.add(RectShape::filled(rect, radius, tint).with_texture(id, cover_uv(tex, rect.size())));
        }
        Some(Thumb::Pending) => skeleton(painter, pal, rect, radius),
        _ => {
            painter.rect_filled(rect, radius, pal.inset);
            painter.text(rect.center(), Align2::CENTER_CENTER, placeholder, theme::mono(13.0), pal.faint);
        }
    }
}

/// UV rectangle that crops a `tex`-sized image to cover `target` (centred).
pub fn cover_uv(tex: Vec2, target: Vec2) -> Rect {
    if tex.x <= 0.0 || tex.y <= 0.0 || target.x <= 0.0 || target.y <= 0.0 {
        return Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
    }
    let (ta, ia) = (target.x / target.y, tex.x / tex.y);
    if ia > ta {
        let w = ta / ia;
        Rect::from_min_max(pos2(0.5 - w / 2.0, 0.0), pos2(0.5 + w / 2.0, 1.0))
    } else {
        let h = ia / ta;
        Rect::from_min_max(pos2(0.0, 0.5 - h / 2.0), pos2(1.0, 0.5 + h / 2.0))
    }
}

/// A compact card: image, mono name, caption (the Collection's items).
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
) -> Response {
    let (cell, _) = ui.allocate_exact_size(size, Sense::hover());
    let rect = cell.shrink(3.0);
    // Relative to the panel's id: several Collection panels show the same items.
    let id = ui.id().with(("thumb-card", key));
    let resp = ui.interact(rect, id, Sense::click());
    let ctx = ui.ctx().clone();
    let h = fade(&ctx, id.with("h"), resp.hovered());
    let s = fade(&ctx, id.with("s"), selected);
    let painter = ui.painter_at(cell);
    card_frame(&painter, pal, rect, h, s);
    let thumb =
        Rect::from_min_size(rect.min + vec2(1.0, 1.0), vec2(rect.width() - 2.0, (rect.height() * 0.66).round()));
    let radius = CornerRadius { nw: 7, ne: 7, sw: 0, se: 0 };
    card_image(&painter, pal, thumbs, thumb, radius, source, cache, &util::ext_label(key));
    let (tx, tw) = (rect.left() + 9.0, rect.width() - 18.0);
    let ink = mix(pal.text_2, pal.text, h.max(s));
    painter.galley(pos2(tx, thumb.bottom() + 6.0), util::truncated(&painter, title, theme::mono(11.0), ink, tw), ink);
    painter.galley(
        pos2(tx, thumb.bottom() + 21.0),
        util::truncated(&painter, subtitle, FontId::proportional(10.5), pal.muted, tw),
        pal.muted,
    );
    resp
}

// ── Messages & dialogs ──────────────────────────────────────────────────────

/// A centred message for an empty view: icon in a well, serif title, hint.
pub fn empty_state(ui: &mut Ui, pal: &Palette, icon: Icon, title: &str, body: &str) {
    let h = ui.available_height();
    ui.vertical_centered(|ui| {
        ui.add_space(((h - 130.0) / 2.0).max(8.0));
        let (r, _) = ui.allocate_exact_size(vec2(44.0, 44.0), Sense::hover());
        ui.painter().circle(r.center(), 22.0, pal.inset, Stroke::new(1.0, pal.border));
        icons::paint(ui.painter(), icon, r.center(), 18.0, pal.muted);
        ui.add_space(8.0);
        ui.label(RichText::new(title).font(theme::serif(17.0)).color(pal.text));
        if !body.is_empty() {
            ui.add_space(2.0);
            ui.scope(|ui| {
                ui.set_max_width(ui.available_width().min(340.0));
                ui.label(RichText::new(body).size(12.5).color(pal.muted));
            });
        }
    });
}

pub fn modal_frame(pal: &Palette) -> egui::Frame {
    egui::Frame::new()
        .fill(pal.raised)
        .stroke(Stroke::new(1.0, pal.border))
        .corner_radius(12)
        .inner_margin(18)
        .shadow(egui::Shadow { offset: [0, 14], blur: 40, spread: 0, color: Color32::from_black_alpha(140) })
}

/// A dialog: dimmed backdrop, raised card that fades in and rises into place.
pub fn modal<R>(
    ctx: &egui::Context,
    pal: &Palette,
    id: Id,
    width: f32,
    add: impl FnOnce(&mut Ui) -> R,
) -> egui::containers::ModalResponse<R> {
    let t = appear(ctx, id.with("appear"), BASE);
    let area = egui::Modal::default_area(id).anchor(Align2::CENTER_CENTER, vec2(0.0, (1.0 - t) * 12.0));
    egui::Modal::new(id).area(area).frame(modal_frame(pal)).backdrop_color(Color32::from_black_alpha(150)).show(
        ctx,
        |ui| {
            ui.set_width(width);
            add(ui)
        },
    )
}

/// A dialog title in the serif face.
pub fn modal_title(ui: &mut Ui, pal: &Palette, text: &str) {
    ui.label(RichText::new(text).font(theme::serif(19.0)).color(pal.text));
    ui.add_space(6.0);
}

// ── Folder tree ─────────────────────────────────────────────────────────────

/// What happened in a folder tree this frame.
#[derive(Default)]
pub struct TreeAction {
    pub opened: Option<FolderNode>,
    pub reveal: Option<PathBuf>,
    /// Category disk name chosen for "New sub-folder…".
    pub new_subfolder: Option<String>,
}

/// A folder tree of list rows: icon, name, `(n)` for folders with children
/// and a chevron that folds them away; the open folder carries the ✓.
pub fn folder_tree(
    ui: &mut Ui,
    pal: &Palette,
    root: &FolderNode,
    current: Option<&Path>,
    salt: &str,
    allow_new: bool,
) -> TreeAction {
    let mut action = TreeAction::default();
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        tree_node(ui, pal, root, current, salt, allow_new, 0, &mut action);
    });
    action
}

#[allow(clippy::too_many_arguments)]
fn tree_node(
    ui: &mut Ui,
    pal: &Palette,
    n: &FolderNode,
    current: Option<&Path>,
    salt: &str,
    allow_new: bool,
    depth: usize,
    action: &mut TreeAction,
) {
    let selected = current.is_some_and(|c| pyfs::same_path(c, &n.disk_path));
    let foldable = depth > 0 && !n.children.is_empty();
    let id = ui.make_persistent_id((salt, "tree", &n.disk_path));
    let mut state = foldable.then(|| CollapsingState::load_with_default_open(ui.ctx(), id, depth < 2));

    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::hover());
    let resp = ui.interact(rect, id.with("row"), Sense::click());
    let cy = rect.center().y;
    let chev_rect = Rect::from_center_size(pos2(rect.right() - 14.0, cy), vec2(24.0, 24.0));
    let chev = foldable.then(|| ui.interact(chev_rect, id.with("chev"), Sense::click()));
    let ctx = ui.ctx().clone();
    let h = fade(&ctx, id.with("h"), resp.hovered() || chev.as_ref().is_some_and(|c| c.hovered()));
    let s = fade(&ctx, id.with("s"), selected);
    let painter = ui.painter();
    row_bg(painter, pal, rect.shrink2(vec2(0.0, 1.0)), h, s);
    let mut x = rect.left() + 8.0 + depth as f32 * 14.0;
    icons::paint(
        painter,
        icons::for_folder(&n.disk_name, depth),
        pos2(x + 7.0, cy),
        14.0,
        mix(pal.muted, pal.text, s.max(h * 0.6)),
    );
    x += 22.0;
    let mut right = rect.right() - 8.0;
    if let Some(st) = &state {
        let open = st.openness(&ctx);
        let ch = fade(&ctx, id.with("ch"), chev.as_ref().is_some_and(|c| c.hovered()));
        icons::chevron(painter, chev_rect.center(), 8.0, open * PI, mix(pal.faint, pal.text, ch));
        right -= 22.0;
    }
    if s > 0.0 {
        icons::paint(painter, Icon::Check, pos2(right - 6.0, cy), 9.0 + 4.0 * s, pal.ok.gamma_multiply(s));
        right -= 18.0;
    }
    let strong = depth == 0 || n.is_category;
    let ink = mix(pal.text_2, pal.text, s.max(h));
    let font = if strong { theme::medium(13.0) } else { FontId::proportional(13.0) };
    let g = util::truncated(painter, &n.display_name, font, ink, (right - x).max(0.0));
    let name_w = g.size().x;
    painter.galley(pos2(x, cy - g.size().y / 2.0), g, ink);
    if !n.children.is_empty() && depth > 0 && x + name_w + 30.0 < right {
        let count = format!("({})", n.children.len());
        painter.text(pos2(x + name_w + 5.0, cy), Align2::LEFT_CENTER, count, FontId::proportional(12.0), pal.faint);
    }

    if let (Some(c), Some(st)) = (&chev, &mut state)
        && c.clicked()
    {
        st.toggle(ui);
    } else if resp.clicked() {
        action.opened = Some(n.clone());
    }
    resp.context_menu(|ui| {
        menu(ui, 190.0);
        if menu_item(ui, pal, Icon::Open, "Show in File Explorer", false) {
            action.reveal = Some(n.disk_path.clone());
        }
        if allow_new
            && n.is_category
            && !n.is_quixel
            && depth == 1
            && menu_item(ui, pal, Icon::Plus, "New sub-folder…", false)
        {
            action.new_subfolder = Some(n.disk_name.clone());
        }
    });

    let mut children = |ui: &mut Ui| {
        for c in &n.children {
            tree_node(ui, pal, c, current, salt, allow_new, depth + 1, action);
        }
    };
    match &mut state {
        Some(st) => {
            st.show_body_unindented(ui, children);
        }
        None => children(ui),
    }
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

    #[test]
    fn appear_runs_once_and_restarts_after_an_absence() {
        let ctx = egui::Context::default();
        let id = Id::new("appear-test");
        let frame = |show: bool, time: f64| {
            let mut t = None;
            let input = egui::RawInput { time: Some(time), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| {
                if show {
                    t = Some(appear(ui.ctx(), id, 0.2));
                }
            });
            out.textures_delta.clear(); // nothing is rendered here
            t
        };
        assert_eq!(frame(true, 0.0), Some(0.0));
        assert!(frame(true, 0.1).unwrap() > 0.5);
        assert_eq!(frame(true, 0.3), Some(1.0));
        // Gone for a frame, then back: it starts over.
        assert_eq!(frame(false, 0.4), None);
        assert_eq!(frame(true, 0.5), Some(0.0));
    }
}
