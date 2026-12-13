//! The Explorer: the view every other panel builds on. Each instance shows
//! its own folder's scan results (its pane in the host, filtered by the
//! Filter wired into it) as a virtualised grid of cards or a table;
//! materials expand in place to show their maps. The first instance is the
//! dock's centre.

use std::collections::HashSet;
use std::f32::consts::PI;
use std::path::{Path, PathBuf};

use backpack_core::filter::SortMode;
use backpack_core::map_detector;
use backpack_core::resolution::detect_resolution_tag;
use backpack_core::scanner::{ScannedAsset, ScannedMaterial};
use egui::emath::easing;
use egui::{
    Align2, CornerRadius, FontId, Id, Key, Modifiers, Rect, RichText, Sense, Stroke, StrokeKind, Ui, Vec2, pos2, vec2,
};

use crate::event::Event;
use crate::extension::{Extension, Slot};
use crate::host::{Host, Pane, Source};
use crate::icons::{self, Icon};
use crate::theme::{self, Palette, mix};
use crate::util;
use crate::widgets::{
    Kind, Seg, Tone, button, card_frame, card_image, divider, empty_state, fade, icon_button, menu, menu_item, modal,
    modal_title, paint_badge, search_field, segmented, slider,
};
use crate::wiring::Port;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ViewMode {
    Grid,
    List,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Cell {
    Material(usize),
    Map(usize, usize),
    Asset(usize),
}

pub struct Explorer {
    mode: ViewMode,
    card: f32,
    expanded: HashSet<PathBuf>,
    anchor: Option<usize>,
    search_buf: String,
    focus_search: bool,
    /// Image-only cards / single-line rows.
    compact: bool,
    /// Items awaiting the Delete confirmation.
    confirm_delete: Option<Vec<PathBuf>>,
    /// A folder was just opened: its items fade in when the scan arrives.
    pending_enter: bool,
    /// When the current items started fading in (egui time).
    enter_at: Option<f64>,
    /// The opened folder's items just arrived: show them from the top.
    scroll_top: bool,
    /// The last scroll came from a mouse wheel (notches), not a touchpad.
    wheel_lines: bool,
}

/// Table columns, as x offsets from the row's left edge; the narrower the
/// panel, the fewer there are.
struct Cols {
    kind: Option<f32>,
    res: Option<f32>,
    tags: Option<f32>,
    /// (x, width)
    path: Option<(f32, f32)>,
    name_end: f32,
}

fn cols(width: f32) -> Cols {
    let mut right = width - 12.0;
    let path_w = (width * 0.30).min(520.0);
    let path = (width >= 820.0).then(|| {
        right -= path_w;
        (right, path_w - 12.0)
    });
    let mut take = |min_width: f32, w: f32| {
        (width >= min_width).then(|| {
            right -= w;
            right
        })
    };
    let tags = take(640.0, 84.0);
    let res = take(520.0, 78.0);
    let kind = take(420.0, 160.0);
    Cols { kind, res, tags, path, name_end: right - 12.0 }
}

fn cell_path<'a>(mats: &'a [ScannedMaterial], assets: &'a [ScannedAsset], c: Cell) -> &'a Path {
    match c {
        Cell::Material(i) => &mats[i].path,
        Cell::Map(i, j) => &mats[i].maps[j].path,
        Cell::Asset(i) => &assets[i].path,
    }
}

/// (thumbnail source, known preview cache)
fn cell_thumb<'a>(
    mats: &'a [ScannedMaterial],
    assets: &'a [ScannedAsset],
    c: Cell,
) -> (Option<&'a Path>, Option<&'a Path>) {
    match c {
        Cell::Material(i) => (mats[i].preview_path.as_deref(), mats[i].preview_cache.as_deref()),
        Cell::Map(i, j) => (Some(&mats[i].maps[j].path), mats[i].maps[j].preview_cache.as_deref()),
        Cell::Asset(i) => (Some(&assets[i].path), assets[i].preview_cache.as_deref()),
    }
}

fn asset_subtitle(a: &ScannedAsset) -> String {
    let mut parts = Vec::new();
    if !a.sub_type.is_empty() {
        parts.push(map_detector::label_for(&a.sub_type).map(String::from).unwrap_or_else(|| a.sub_type.clone()));
    } else {
        parts.push(a.asset_type.clone());
    }
    if let Some(r) = detect_resolution_tag(&a.filename) {
        parts.push(r);
    }
    parts.join(" · ")
}

fn material_subtitle(m: &ScannedMaterial) -> String {
    let meshes = m.maps.iter().filter(|a| a.asset_type == "model").count();
    if meshes > 0 {
        format!("{} · {}", util::plural(meshes, "mesh", "meshes"), util::plural(m.maps.len(), "file", "files"))
    } else {
        format!("{} · {}", util::plural(m.maps.len(), "map", "maps"), m.source)
    }
}

/// Order of resolution tags for a material's badge (Python's `_mat_res`).
fn res_rank(r: &str) -> u8 {
    match r {
        "8K" => 4,
        "4K" => 3,
        "2K" => 2,
        "1K" => 1,
        _ => 0,
    }
}

/// "missing N R" badge text for incomplete PBR sets.
fn missing_badge(m: &ScannedMaterial) -> String {
    let codes: Vec<&str> = m
        .missing_maps
        .iter()
        .map(|s| match s.as_str() {
            "albedo" => "A",
            "normal" => "N",
            "roughness" => "R",
            other => other,
        })
        .collect();
    format!("missing {}", codes.join(" "))
}

/// What a table row says in its Type column.
fn kind_label(pane: &Pane, cell: Cell) -> String {
    match cell {
        Cell::Material(i) => {
            if pane.materials[i].maps.iter().any(|a| a.asset_type == "model") { "3D asset" } else { "Material" }.into()
        }
        Cell::Map(i, j) => asset_kind(&pane.materials[i].maps[j]),
        Cell::Asset(i) => asset_kind(&pane.assets[i]),
    }
}

fn asset_kind(a: &ScannedAsset) -> String {
    if a.sub_type.is_empty() {
        let mut c = a.asset_type.chars();
        c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
    } else {
        map_detector::label_for(&a.sub_type).map(String::from).unwrap_or_else(|| a.sub_type.clone())
    }
}

/// One step of the breadcrumb: muted, brightening under the pointer; the
/// last one (where you are) is plain text.
fn crumb(ui: &mut Ui, pal: &Palette, label: &str, last: bool) -> egui::Response {
    let font = if last { theme::medium(12.5) } else { FontId::proportional(12.5) };
    let g = ui.painter().layout_no_wrap(label.to_string(), font, egui::Color32::PLACEHOLDER);
    let sense = if last { Sense::hover() } else { Sense::click() };
    let (rect, resp) = ui.allocate_exact_size(vec2(g.size().x + 12.0, 24.0), sense);
    let h = if last { 0.0 } else { fade(ui.ctx(), resp.id.with("h"), resp.hovered()) };
    if h > 0.0 {
        ui.painter().rect_filled(rect, theme::RADIUS_SM, pal.hover.gamma_multiply(h));
    }
    let ink = if last { pal.text } else { mix(pal.muted, pal.text, h) };
    ui.painter().galley(pos2(rect.left() + 6.0, rect.center().y - g.size().y / 2.0), g, ink);
    resp
}

impl Explorer {
    /// The wheel multiplier that makes one notch scroll `per_notch` points
    /// (egui moves a fixed 40 per notch, a sixth of a card row). Touchpads
    /// report points, not notches, and keep their own speed.
    fn wheel_speed(&mut self, ui: &Ui, per_notch: f32) -> Vec2 {
        let last = ui.input(|i| {
            i.events.iter().rev().find_map(|e| match e {
                egui::Event::MouseWheel { unit, .. } => Some(*unit == egui::MouseWheelUnit::Line),
                _ => None,
            })
        });
        if let Some(lines) = last {
            self.wheel_lines = lines;
        }
        let line = ui.ctx().options(|o| o.input_options.line_scroll_speed);
        vec2(1.0, if self.wheel_lines { (per_notch / line).max(1.0) } else { 1.0 })
    }

    pub fn new(host: &Host) -> Self {
        Self {
            mode: ViewMode::Grid,
            card: (host.settings.grid_card_size as f32).clamp(120.0, 400.0),
            expanded: HashSet::new(),
            anchor: None,
            search_buf: String::new(),
            focus_search: false,
            compact: false,
            confirm_delete: None,
            pending_enter: false,
            enter_at: None,
            scroll_top: false,
            wheel_lines: true,
        }
    }

    fn cells(&self, pane: &Pane) -> Vec<Cell> {
        let mut out = Vec::with_capacity(pane.view.len());
        for &i in &pane.view.materials {
            out.push(Cell::Material(i));
            if self.expanded.contains(&pane.materials[i].path) {
                out.extend((0..pane.materials[i].maps.len()).map(|j| Cell::Map(i, j)));
            }
        }
        out.extend(pane.view.assets.iter().map(|&i| Cell::Asset(i)));
        out
    }

    /// How far the `order`-th visible item is into its entrance (0 → 1):
    /// after a folder opens, items fade in and rise a few pixels, one after
    /// the other.
    fn entrance(&self, ctx: &egui::Context, order: usize) -> f32 {
        let Some(t0) = self.enter_at else { return 1.0 };
        let since = (ctx.input(|i| i.time) - t0) as f32;
        easing::cubic_out(((since - order.min(36) as f32 * 0.012) / 0.24).clamp(0.0, 1.0))
    }

    // ── Toolbar ─────────────────────────────────────────────────────────────

    fn toolbar(&mut self, ui: &mut Ui, host: &mut Host, me: &str) {
        let pal = host.palette;
        // Where this Explorer is, and how much it shows.
        let mut go_to: Option<PathBuf> = None;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            let crumbs = host.crumbs(me);
            for (i, (label, path)) in crumbs.iter().enumerate() {
                if i > 0 {
                    let (r, _) = ui.allocate_exact_size(vec2(12.0, 24.0), Sense::hover());
                    icons::chevron(ui.painter(), r.center(), 7.0, -PI / 2.0, pal.faint);
                }
                if crumb(ui, &pal, label, i + 1 == crumbs.len()).clicked() {
                    go_to = Some(path.clone());
                }
            }
            if crumbs.is_empty() {
                crumb(ui, &pal, "Explorer", true);
            }
            let Some(pane) = host.panes.get(me) else { return };
            if pane.scanning {
                ui.add_space(6.0);
                ui.add(egui::Spinner::new().size(13.0).color(pal.muted));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_space(2.0);
                let (shown, total) = (pane.view.len(), pane.total());
                let mut text =
                    if shown == total { format!("{shown} items") } else { format!("{shown} of {total} items") };
                if !pane.selection().is_empty() {
                    text = format!("{} selected  ·  {text}", pane.selection().len());
                }
                ui.label(RichText::new(text).font(theme::mono(11.0)).color(pal.muted));
            });
        });
        if let Some(path) = go_to {
            host.navigate(me, &path);
        }

        let can_sync = host.root.is_some() && !host.job_running();
        let Some(pane) = host.panes.get_mut(me) else { return };
        let (mut rescan, mut reapply, mut refresh) = (false, false, false);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let search_id = Id::new(("explorer-search", me));
            let width = (ui.available_width() - 360.0).clamp(150.0, 320.0);
            let search = search_field(ui, &pal, search_id, &mut self.search_buf, "Search name, tag, note…", width);
            if self.focus_search {
                search.request_focus();
                self.focus_search = false;
            }
            if search.changed() {
                pane.search = self.search_buf.to_lowercase();
                reapply = true;
            }

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                ui.add_enabled_ui(can_sync, |ui| {
                    refresh = icon_button(ui, &pal, Icon::Refresh, false)
                        .on_hover_text("Refresh: sync sidecars and previews for folders that changed")
                        .clicked();
                });
                if icon_button(ui, &pal, Icon::Clock, pane.latest_only)
                    .on_hover_text("Latest only: show just the newest version of each scene file")
                    .clicked()
                {
                    pane.latest_only = !pane.latest_only;
                    reapply = true;
                }
                if pane.location.as_ref().is_some_and(|l| l.source == Source::Project)
                    && icon_button(ui, &pal, Icon::Tree, pane.include_subfolders)
                        .on_hover_text("Include the files of sub-folders")
                        .clicked()
                {
                    pane.include_subfolders = !pane.include_subfolders;
                    rescan = true;
                }
                if icon_button(ui, &pal, Icon::Rows, self.compact)
                    .on_hover_text("Compact: image-only cards, single-line rows")
                    .clicked()
                {
                    self.compact = !self.compact;
                }
                ui.add_space(2.0);
                let views = [Seg::Icon(Icon::Grid, "Grid"), Seg::Icon(Icon::List, "Table")];
                let current = if self.mode == ViewMode::Grid { 0 } else { 1 };
                match segmented(ui, &pal, ("view", me), &views, Some(current), true) {
                    Some(0) => self.mode = ViewMode::Grid,
                    Some(_) => self.mode = ViewMode::List,
                    None => {}
                }
                let sorts = [Seg::Text("Name"), Seg::Text("Size")];
                let current = if pane.sort == SortMode::Name { 0 } else { 1 };
                if let Some(i) = segmented(ui, &pal, ("sort", me), &sorts, Some(current), true) {
                    let mode = if i == 0 { SortMode::Name } else { SortMode::Size };
                    if pane.sort != mode {
                        pane.sort = mode;
                        reapply = true;
                    }
                }
                if self.mode == ViewMode::Grid && ui.available_width() > 110.0 {
                    ui.add_space(2.0);
                    slider(ui, &pal, &mut self.card, 120.0..=400.0, 96.0).on_hover_text("Card size (Ctrl + wheel)");
                }
            });
        });
        if reapply {
            host.apply_view(me);
        }
        if rescan {
            host.rescan(me);
        }
        if refresh {
            host.start_refresh();
        }
    }

    // ── Input ───────────────────────────────────────────────────────────────

    /// Shortcuts act on the Explorer the user worked in last.
    fn keyboard(&mut self, ui: &Ui, host: &mut Host, me: &str, cells: &[Cell]) {
        if host.active_explorer != me {
            return;
        }
        if ui.input(|i| i.modifiers.command && i.key_pressed(Key::F)) {
            self.focus_search = true;
        }
        if ui.ctx().egui_wants_keyboard_input() {
            return;
        }
        let (select_all, escape, enter, f5, delete) = ui.input(|i| {
            (
                i.modifiers.command && i.key_pressed(Key::A),
                i.key_pressed(Key::Escape),
                i.key_pressed(Key::Enter),
                i.key_pressed(Key::F5),
                i.key_pressed(Key::Delete),
            )
        });
        let Some(pane) = host.panes.get(me) else { return };
        if select_all {
            let all = cells.iter().map(|&c| cell_path(&pane.materials, &pane.assets, c).to_path_buf()).collect();
            host.set_selection(me, all);
        }
        if escape {
            host.set_selection(me, Vec::new());
        }
        // Only the primary item: after Ctrl+A this would launch hundreds of apps.
        if enter && let Some(p) = host.panes.get(me).and_then(|p| p.selection().first()) {
            util::open_path(p);
        }
        if f5 {
            host.rescan(me);
        }
        // Python's Delete key: delete the selection (after confirmation).
        if delete
            && let Some(pane) = host.panes.get(me)
            && !pane.selection().is_empty()
        {
            self.confirm_delete = Some(pane.selection().to_vec());
        }
    }

    fn click(&mut self, host: &mut Host, me: &str, cells: &[Cell], idx: usize, mods: Modifiers) {
        let Some(pane) = host.panes.get(me) else { return };
        let path_of = |i: usize| cell_path(&pane.materials, &pane.assets, cells[i]).to_path_buf();
        let path = path_of(idx);
        let sel = if mods.shift
            && let Some(anchor) = self.anchor.filter(|a| *a < cells.len())
        {
            let (lo, hi) = (anchor.min(idx), anchor.max(idx));
            let mut sel: Vec<PathBuf> = if mods.command { pane.selection().to_vec() } else { Vec::new() };
            for i in lo..=hi {
                let p = path_of(i);
                if !sel.contains(&p) {
                    sel.push(p);
                }
            }
            sel
        } else if mods.command {
            self.anchor = Some(idx);
            let mut sel = pane.selection().to_vec();
            match sel.iter().position(|p| *p == path) {
                Some(pos) => {
                    sel.remove(pos);
                }
                None => sel.push(path),
            }
            sel
        } else {
            self.anchor = Some(idx);
            vec![path]
        };
        host.set_selection(me, sel);
    }

    fn context_menu(&mut self, ui: &mut Ui, host: &mut Host, me: &str, cell: Cell) {
        let pal = host.palette;
        menu(ui, 208.0);
        let Some(pane) = host.panes.get(me) else { return };
        let path = cell_path(&pane.materials, &pane.assets, cell).to_path_buf();
        let selected = pane.is_selected(&path);
        if menu_item(ui, &pal, Icon::Open, "Open", false) {
            util::open_path(&path);
        }
        if menu_item(ui, &pal, Icon::Folder, "Show in File Explorer", false) {
            util::reveal(&path);
        }
        if menu_item(ui, &pal, Icon::Copy, "Copy path", false) {
            let paths = if selected && pane.selection().len() > 1 {
                pane.selection().iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join("\n")
            } else {
                path.display().to_string()
            };
            ui.ctx().copy_text(paths);
        }
        if let Cell::Material(i) = cell {
            divider(ui, &pal);
            let mat_path = pane.materials[i].path.clone();
            let open = self.expanded.contains(&mat_path);
            if menu_item(ui, &pal, Icon::Layers, if open { "Collapse maps" } else { "Expand maps" }, false) {
                self.toggle_expanded(&mat_path);
            }
        }
        divider(ui, &pal);
        if menu_item(ui, &pal, Icon::Inbox, "Add to Collection", false) {
            if !selected {
                host.set_selection(me, vec![path.clone()]);
            }
            host.collect_from(me);
            host.emit(Event::FocusExtension("collection"));
        }
        if menu_item(ui, &pal, Icon::Info, "Inspect", false) {
            if !selected {
                host.set_selection(me, vec![path.clone()]);
            }
            host.emit(Event::FocusExtension("inspector"));
        }
        divider(ui, &pal);
        let targets: Vec<PathBuf> = match host.panes.get(me) {
            Some(p) if selected => p.selection().to_vec(),
            _ => vec![path.clone()],
        };
        let label = format!("Delete ({})…", util::plural(targets.len(), "item", "items"));
        let delete = ui.add_enabled_ui(!host.job_running(), |ui| menu_item(ui, &pal, Icon::Trash, &label, true)).inner;
        if delete {
            if !selected {
                host.set_selection(me, vec![path]);
            }
            self.confirm_delete = Some(targets);
        }
    }

    /// "Delete N items?" — they go to the Recycle Bin.
    fn delete_dialog(&mut self, ui: &Ui, host: &mut Host, me: &str) {
        let Some(paths) = self.confirm_delete.clone() else { return };
        let pal = host.palette;
        let resp = modal(ui.ctx(), &pal, Id::new(("explorer-delete", me)), 400.0, |ui| {
            modal_title(ui, &pal, &format!("Delete {}?", util::plural(paths.len(), "item", "items")));
            let what = if paths.len() == 1 {
                "It is moved to the Recycle Bin, together with its metadata."
            } else {
                "They are moved to the Recycle Bin, together with their metadata."
            };
            ui.label(RichText::new(what).color(pal.text_2));
            if let [one] = paths.as_slice() {
                ui.add_space(6.0);
                ui.label(RichText::new(one.display().to_string()).font(theme::mono(10.5)).color(pal.muted));
            }
            ui.add_space(14.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if button(ui, &pal, Kind::Danger, Some(Icon::Trash), "Delete").clicked() {
                    host.start_delete(paths.clone());
                    self.confirm_delete = None;
                }
                if button(ui, &pal, Kind::Ghost, None, "Cancel").clicked() {
                    self.confirm_delete = None;
                }
            });
        });
        if resp.should_close() {
            self.confirm_delete = None;
        }
    }

    fn toggle_expanded(&mut self, path: &Path) {
        if !self.expanded.remove(path) {
            self.expanded.insert(path.to_path_buf());
        }
    }

    // ── Grid ────────────────────────────────────────────────────────────────

    fn grid(&mut self, ui: &mut Ui, host: &mut Host, me: &str, cells: &[Cell]) {
        // Ctrl + wheel resizes the cards in 20 px steps.
        if ui.ui_contains_pointer() {
            let zoom = ui.input(|i| i.zoom_delta());
            if zoom > 1.0 {
                self.card = (self.card + 20.0).min(400.0);
            } else if zoom < 1.0 {
                self.card = (self.card - 20.0).max(120.0);
            }
        }
        // As many columns as fit the chosen size, 10 px apart; they share the
        // width left over, so the grid always reaches both edges. Cards are
        // 1.15 × as tall as wide (square when compact).
        let avail = ui.available_width() - 4.0;
        let cols = (avail / (self.card + 10.0)).floor().max(1.0) as usize;
        let slot_w = if cols > 1 { (avail / cols as f32).floor() } else { self.card + 10.0 };
        let card_w = slot_w - 10.0;
        let card_h = if self.compact { card_w } else { (card_w * 1.15).floor() };
        let cell = vec2(slot_w, card_h + 10.0);
        let rows = cells.len().div_ceil(cols);
        ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
        // One wheel notch: half a row of cards.
        let mut area = egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .id_salt(("explorer-grid", me))
            .wheel_scroll_multiplier(self.wheel_speed(ui, cell.y * 0.5));
        if std::mem::take(&mut self.scroll_top) {
            area = area.vertical_scroll_offset(0.0);
        }
        let out = area.show_rows(ui, cell.y, rows, |ui, range| {
            let first = range.start * cols;
            for row in range {
                ui.horizontal(|ui| {
                    for idx in row * cols..((row + 1) * cols).min(cells.len()) {
                        self.card(ui, host, me, cells, idx, idx - first, cell);
                    }
                });
            }
        });
        // A hairline under the toolbar while cards are scrolled beneath it.
        let under = fade(ui.ctx(), Id::new(("explorer-scrolled", me)), out.state.offset.y > 1.0);
        if under > 0.0 {
            let r = out.inner_rect;
            let line = Stroke::new(1.0, host.palette.border.gamma_multiply(under));
            ui.painter().hline(r.x_range(), r.top() + 0.5, line);
        }
    }

    /// One card: image on top (cropped to fill), mono name, caption, tag dots;
    /// badges for the resolution and an incomplete PBR set.
    #[allow(clippy::too_many_arguments)]
    fn card(&mut self, ui: &mut Ui, host: &mut Host, me: &str, cells: &[Cell], idx: usize, order: usize, slot: Vec2) {
        let cell = cells[idx];
        let pal = host.palette;
        let (slot, _) = ui.allocate_exact_size(slot, Sense::hover());
        let Some(pane) = host.panes.get(me) else { return };
        let path = cell_path(&pane.materials, &pane.assets, cell).to_path_buf();
        let id = Id::new(("card", me, &path));
        let resp = ui.interact(slot.shrink(5.0), id, Sense::click());
        let ctx = ui.ctx().clone();
        let selected = pane.is_selected(&path);
        let h = fade(&ctx, id.with("h"), resp.hovered());
        let s = fade(&ctx, id.with("s"), selected);
        let enter = self.entrance(&ctx, order);
        let rect = slot.shrink(5.0).translate(vec2(0.0, (1.0 - enter) * 8.0));
        let mut painter = ui.painter_at(slot);
        painter.set_opacity(enter);
        card_frame(&painter, &pal, rect, h, s);

        let thumb_h = if self.compact { rect.height() - 2.0 } else { (rect.height() * 0.68).floor() };
        let thumb = Rect::from_min_size(rect.min + vec2(1.0, 1.0), vec2(rect.width() - 2.0, thumb_h));
        let radius = if self.compact { CornerRadius::same(7) } else { CornerRadius { nw: 7, ne: 7, sw: 0, se: 0 } };
        let (src, cache) = cell_thumb(&pane.materials, &pane.assets, cell);
        let placeholder = match cell {
            Cell::Material(i) if pane.materials[i].preview_path.is_none() => "SET".to_string(),
            _ => util::ext_label(&path),
        };
        card_image(&painter, &pal, &mut host.thumbs, thumb, radius, src, cache, &placeholder);

        let (name, subtitle, favorite, tags, res) = match cell {
            Cell::Material(i) => {
                let m = &pane.materials[i];
                let best = m
                    .maps
                    .iter()
                    .filter_map(|a| detect_resolution_tag(&a.filename))
                    .filter(|r| res_rank(r) > 0)
                    .max_by_key(|r| res_rank(r));
                (m.name.clone(), material_subtitle(m), m.meta.favorite, m.meta.tags.clone(), best)
            }
            Cell::Map(i, j) => {
                let a = &pane.materials[i].maps[j];
                (
                    a.filename.clone(),
                    asset_subtitle(a),
                    a.meta.favorite,
                    a.meta.tags.clone(),
                    detect_resolution_tag(&a.filename),
                )
            }
            Cell::Asset(i) => {
                let a = &pane.assets[i];
                (
                    a.filename.clone(),
                    asset_subtitle(a),
                    a.meta.favorite,
                    a.meta.tags.clone(),
                    detect_resolution_tag(&a.filename),
                )
            }
        };

        // Over the image: resolution (bottom-left), incomplete set (top-left).
        if let Some(res) = &res {
            paint_badge(&painter, &pal, pos2(rect.left() + 7.0, thumb.bottom() - 25.0), None, res, Tone::Neutral, true);
        }
        let mut tip = path.display().to_string();
        if let Cell::Material(i) = cell
            && !pane.materials[i].is_complete
        {
            let missing = missing_badge(&pane.materials[i]);
            let codes = missing.trim_start_matches("missing ");
            paint_badge(&painter, &pal, rect.min + vec2(7.0, 7.0), Some(Icon::Alert), codes, Tone::Warn, true);
            tip = format!("{} — incomplete PBR set, {missing}\n{tip}", pane.materials[i].name);
        }
        // Materials unfold into their maps (top-right).
        let mut toggled = false;
        let mut top_right = rect.right() - 7.0;
        if let Cell::Material(i) = cell {
            let open = self.expanded.contains(&pane.materials[i].path);
            let r = Rect::from_min_size(pos2(top_right - 22.0, rect.top() + 7.0), vec2(22.0, 22.0));
            let t = ui.interact(r, id.with("expand"), Sense::click()).on_hover_text(if open {
                "Hide the maps"
            } else {
                "Show the maps"
            });
            let th = fade(&ctx, id.with("expand-h"), t.hovered());
            let turn = fade(&ctx, id.with("expand-o"), open);
            painter.rect_filled(r, 6.0, pal.inset.gamma_multiply(0.88));
            painter.rect_stroke(r, 6.0, Stroke::new(1.0, mix(pal.border_strong, pal.muted, th)), StrokeKind::Inside);
            icons::chevron(&painter, r.center(), 8.0, turn * PI, mix(pal.text_2, pal.text, th));
            if t.clicked() {
                self.toggle_expanded(&path);
                toggled = true;
            }
            top_right -= 28.0;
        }
        if favorite {
            painter.text(
                pos2(top_right, rect.top() + 8.0),
                Align2::RIGHT_TOP,
                "★",
                FontId::proportional(14.0),
                pal.gold,
            );
        }
        // A map of an unfolded material: a bar down its left edge.
        if matches!(cell, Cell::Map(..)) {
            let bar = Rect::from_min_size(pos2(rect.left() + 1.0, rect.top() + 12.0), vec2(2.0, rect.height() - 24.0));
            painter.rect_filled(bar, 1.0, pal.muted);
        }

        if self.compact {
            // Image only: tag colours in the bottom-right corner.
            let mut x = rect.right() - 7.0 - 9.0;
            for t in tags.iter().take(6).rev() {
                if x < rect.left() + 7.0 {
                    break;
                }
                let sq = Rect::from_min_size(pos2(x, rect.bottom() - 7.0 - 9.0), vec2(9.0, 9.0));
                painter.rect_filled(sq, 2.5, host.tag_color(t));
                x -= 12.0;
            }
        } else {
            let (tx, tw) = (rect.left() + 10.0, rect.width() - 20.0);
            let ink = mix(pal.text_2, pal.text, h.max(s));
            let name_g = util::truncated(&painter, &name, theme::mono((self.card / 16.0).clamp(11.0, 13.0)), ink, tw);
            let y = thumb.bottom() + 8.0;
            let name_h = name_g.size().y;
            painter.galley(pos2(tx, y), name_g, ink);
            painter.galley(
                pos2(tx, y + name_h + 2.0),
                util::truncated(&painter, &subtitle, FontId::proportional(11.0), pal.muted, tw),
                pal.muted,
            );
            if self.card >= 150.0 && !tags.is_empty() {
                let y = rect.bottom() - 10.0;
                let mut x = tx;
                for t in tags.iter().take(7) {
                    if x + 6.0 > rect.right() - 10.0 {
                        break;
                    }
                    painter.circle_filled(pos2(x + 3.0, y), 3.0, host.tag_color(t));
                    x += 10.0;
                }
                if tags.len() > 7 {
                    let more = format!("+{}", tags.len() - 7);
                    painter.text(pos2(x + 1.0, y), Align2::LEFT_CENTER, more, FontId::proportional(9.5), pal.muted);
                }
            }
        }

        if !toggled && resp.clicked() {
            let mods = ui.input(|i| i.modifiers);
            self.click(host, me, cells, idx, mods);
        }
        if resp.double_clicked() {
            util::open_path(&path);
        }
        resp.on_hover_text_at_pointer(tip).context_menu(|ui| self.context_menu(ui, host, me, cell));
    }

    // ── Table ───────────────────────────────────────────────────────────────

    fn list(&mut self, ui: &mut Ui, host: &mut Host, me: &str, cells: &[Cell]) {
        let pal = host.palette;
        let row_h = if self.compact { 30.0 } else { 46.0 };
        let width = ui.available_width();
        let c = cols(width);
        // Column headers over a hairline.
        let (head, _) = ui.allocate_exact_size(vec2(width, 28.0), Sense::hover());
        let label = |x: f32, text: &str| {
            let pos = pos2(head.left() + x, head.center().y);
            ui.painter().text(pos, Align2::LEFT_CENTER, text, theme::medium(11.5), pal.muted);
        };
        label(8.0 + 18.0, "Name");
        if let Some(x) = c.kind {
            label(x, "Type");
        }
        if let Some(x) = c.res {
            label(x, "Resolution");
        }
        if let Some(x) = c.tags {
            label(x, "Tags");
        }
        if let Some((x, _)) = c.path {
            label(x, "Location");
        }
        ui.painter().hline(head.x_range(), head.bottom() - 0.5, Stroke::new(1.0, pal.border));

        ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
        // One wheel notch: three rows.
        let mut area = egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .id_salt(("explorer-list", me))
            .wheel_scroll_multiplier(self.wheel_speed(ui, row_h * 3.0));
        if std::mem::take(&mut self.scroll_top) {
            area = area.vertical_scroll_offset(0.0);
        }
        area.show_rows(ui, row_h, cells.len(), |ui, range| {
            let first = range.start;
            for idx in range {
                self.row(ui, host, me, cells, idx, idx - first, row_h, &c);
            }
        });
    }

    /// One table row: `⌄ [image] name / caption | type | resolution | tags | location`.
    #[allow(clippy::too_many_arguments)]
    fn row(
        &mut self,
        ui: &mut Ui,
        host: &mut Host,
        me: &str,
        cells: &[Cell],
        idx: usize,
        order: usize,
        row_h: f32,
        c: &Cols,
    ) {
        let cell = cells[idx];
        let pal = host.palette;
        let (slot, _) = ui.allocate_exact_size(vec2(ui.available_width(), row_h), Sense::hover());
        let Some(pane) = host.panes.get(me) else { return };
        let path = cell_path(&pane.materials, &pane.assets, cell).to_path_buf();
        let id = Id::new(("row", me, &path));
        let resp = ui.interact(slot, id, Sense::click());
        let ctx = ui.ctx().clone();
        let selected = pane.is_selected(&path);
        let h = fade(&ctx, id.with("h"), resp.hovered());
        let s = fade(&ctx, id.with("s"), selected);
        let enter = self.entrance(&ctx, order);
        let rect = slot.translate(vec2(0.0, (1.0 - enter) * 6.0));
        let mut painter = ui.painter_at(slot);
        painter.set_opacity(enter);
        let fill = rect.shrink2(vec2(0.0, 1.0));
        if h > 0.0 && s < 1.0 {
            painter.rect_filled(fill, theme::RADIUS_SM, pal.hover.gamma_multiply(h * (1.0 - s)));
        }
        if s > 0.0 {
            painter.rect_filled(fill, theme::RADIUS_SM, pal.selected.gamma_multiply(s));
        }
        painter.hline((rect.left() + 8.0)..=(rect.right() - 8.0), rect.bottom() - 0.5, Stroke::new(1.0, pal.divider));

        let cy = rect.center().y;
        let is_map = matches!(cell, Cell::Map(..));
        let mut x = rect.left() + 8.0 + if is_map { 16.0 } else { 0.0 };
        // Materials unfold into their maps.
        let mut toggled = false;
        if matches!(cell, Cell::Material(_)) {
            let r = Rect::from_center_size(pos2(x + 7.0, cy), vec2(18.0, row_h.min(24.0)));
            let t = ui.interact(r, id.with("expand"), Sense::click());
            let th = fade(&ctx, id.with("expand-h"), t.hovered());
            let turn = fade(&ctx, id.with("expand-o"), self.expanded.contains(&path));
            icons::chevron(&painter, r.center(), 7.5, (turn - 1.0) * PI / 2.0, mix(pal.muted, pal.text, th));
            if t.clicked() {
                self.toggle_expanded(&path);
                toggled = true;
            }
        }
        x += 18.0;
        let side = row_h - 12.0;
        let thumb = Rect::from_min_size(pos2(x, cy - side / 2.0), vec2(side, side));
        let (src, cache) = cell_thumb(&pane.materials, &pane.assets, cell);
        let placeholder = if self.compact { String::new() } else { util::ext_label(&path) };
        card_image(&painter, &pal, &mut host.thumbs, thumb, CornerRadius::same(5), src, cache, &placeholder);
        painter.rect_stroke(thumb, 5.0, Stroke::new(1.0, pal.border), StrokeKind::Inside);
        x += side + 10.0;

        let (name, subtitle, detail, favorite, tags, res, incomplete) = match cell {
            Cell::Material(i) => {
                let m = &pane.materials[i];
                let best = m
                    .maps
                    .iter()
                    .filter_map(|a| detect_resolution_tag(&a.filename))
                    .filter(|r| res_rank(r) > 0)
                    .max_by_key(|r| res_rank(r));
                (&m.name, material_subtitle(m), &m.rel_path, m.meta.favorite, &m.meta.tags, best, !m.is_complete)
            }
            Cell::Map(i, j) => {
                let a = &pane.materials[i].maps[j];
                let res = detect_resolution_tag(&a.filename);
                (&a.filename, asset_subtitle(a), &a.rel_path, a.meta.favorite, &a.meta.tags, res, false)
            }
            Cell::Asset(i) => {
                let a = &pane.assets[i];
                let res = detect_resolution_tag(&a.filename);
                (&a.filename, asset_subtitle(a), &a.rel_path, a.meta.favorite, &a.meta.tags, res, false)
            }
        };
        let name_w = (rect.left() + c.name_end - x - if favorite || incomplete { 20.0 } else { 0.0 }).max(40.0);
        let ink = mix(pal.text_2, pal.text, h.max(s));
        let name_g = util::truncated(&painter, name, theme::mono(12.0), ink, name_w);
        let name_size = name_g.size();
        let name_y = if self.compact { cy - name_size.y / 2.0 } else { cy - name_size.y + 1.0 };
        painter.galley(pos2(x, name_y), name_g, ink);
        if !self.compact {
            painter.galley(
                pos2(x, cy + 3.0),
                util::truncated(&painter, &subtitle, FontId::proportional(11.0), pal.muted, name_w),
                pal.muted,
            );
        }
        let mark = pos2(x + name_size.x + 11.0, name_y + name_size.y / 2.0);
        if incomplete {
            icons::paint(&painter, Icon::Alert, mark, 12.0, pal.warn);
        } else if favorite {
            painter.text(mark, Align2::CENTER_CENTER, "★", FontId::proportional(12.0), pal.gold);
        }

        if let Some(cx) = c.kind {
            let text = kind_label(pane, cell);
            painter.galley(
                pos2(rect.left() + cx, cy - 7.0),
                util::truncated(&painter, &text, FontId::proportional(12.0), pal.text_2, 148.0),
                pal.text_2,
            );
        }
        if let (Some(cx), Some(res)) = (c.res, &res) {
            paint_badge(&painter, &pal, pos2(rect.left() + cx, cy - 9.0), None, res, Tone::Neutral, false);
        }
        if let Some(cx) = c.tags {
            for (k, t) in tags.iter().take(6).enumerate() {
                painter.circle_filled(pos2(rect.left() + cx + 4.0 + k as f32 * 11.0, cy), 3.5, host.tag_color(t));
            }
        }
        if let Some((cx, w)) = c.path {
            painter.galley(
                pos2(rect.left() + cx, cy - 7.0),
                util::truncated(&painter, detail, theme::mono(11.0), pal.muted, w),
                pal.muted,
            );
        }

        if !toggled && resp.clicked() {
            let mods = ui.input(|i| i.modifiers);
            self.click(host, me, cells, idx, mods);
        }
        if resp.double_clicked() {
            util::open_path(&path);
        }
        resp.context_menu(|ui| self.context_menu(ui, host, me, cell));
    }
}

impl Extension for Explorer {
    fn kind(&self) -> &'static str {
        "explorer"
    }

    fn title(&self, _host: &Host, _me: &str) -> String {
        "Explorer".into()
    }

    fn default_slot(&self) -> Slot {
        Slot::Center
    }

    fn card_size(&self) -> Option<f32> {
        Some(self.card)
    }

    fn on_event(&mut self, event: &Event, host: &mut Host, me: &str) {
        match event {
            Event::FolderOpened(k) if k == me => {
                self.search_buf.clear();
                self.anchor = None;
                self.expanded.clear();
                self.pending_enter = true;
            }
            // The opened folder's items arrived: let them fade in, from the top.
            Event::ScanFinished(k) if k == me && self.pending_enter => {
                self.pending_enter = false;
                self.enter_at = Some(host.ctx.input(|i| i.time));
                self.scroll_top = true;
            }
            _ => {}
        }
    }

    fn ui(&mut self, ui: &mut Ui, host: &mut Host, me: &str) {
        if ui.ui_contains_pointer() && ui.input(|i| i.pointer.any_pressed()) {
            host.active_explorer = me.to_string();
        }
        if let Some(t0) = self.enter_at {
            if ui.input(|i| i.time) - t0 > 0.8 {
                self.enter_at = None;
            } else {
                ui.ctx().request_repaint();
            }
        }
        self.delete_dialog(ui, host, me);
        self.toolbar(ui, host, me);
        ui.add_space(6.0);
        let pal = host.palette;
        let Some(pane) = host.panes.get(me) else { return };
        if pane.location.is_none() {
            if host.root.is_none() {
                empty_state(
                    ui,
                    &pal,
                    Icon::Archive,
                    "No library yet",
                    "Choose the drive that holds your BACKPACK folder.",
                );
                ui.vertical_centered(|ui| {
                    ui.add_space(10.0);
                    if button(ui, &pal, Kind::Primary, None, "Choose the library drive").clicked() {
                        host.request_settings = true;
                    }
                });
            } else if host.source_of(me, Port::Address).is_some() {
                empty_state(ui, &pal, Icon::Folder, "Nothing open", "Pick a folder in Library or Projects.");
            } else {
                empty_state(
                    ui,
                    &pal,
                    Icon::Link,
                    "No folder source",
                    "Press Tab and wire a Library or Projects panel into this Explorer.",
                );
            }
            return;
        }
        let cells = self.cells(pane);
        self.keyboard(ui, host, me, &cells);
        if cells.is_empty() {
            let Some(pane) = host.panes.get(me) else { return };
            if pane.scanning {
                ui.centered_and_justified(|ui| ui.add(egui::Spinner::new().size(18.0).color(pal.muted)));
            } else if pane.total() == 0 {
                empty_state(
                    ui,
                    &pal,
                    Icon::Folder,
                    "This folder is empty",
                    "Drop files on the window to import them here.",
                );
            } else {
                empty_state(ui, &pal, Icon::Search, "No matches", "Nothing here fits the search and filters.");
            }
            return;
        }
        match self.mode {
            ViewMode::Grid => self.grid(ui, host, me, &cells),
            ViewMode::List => self.list(ui, host, me, &cells),
        }
    }
}
