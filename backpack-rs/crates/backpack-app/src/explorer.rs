//! The Explorer: the view every other panel builds on. Each instance shows
//! its own folder's scan results (its pane in the host, filtered by the
//! Filter wired into it) in a virtualised grid or list; materials expand in
//! place to show their maps. The first instance is the dock's centre.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use backpack_core::filter::SortMode;
use backpack_core::map_detector;
use backpack_core::resolution::detect_resolution_tag;
use backpack_core::scanner::{ScannedAsset, ScannedMaterial};
use egui::{Align2, Color32, FontId, Id, Key, Modifiers, Rect, RichText, Sense, Stroke, StrokeKind, Ui, Vec2, vec2};

use crate::event::Event;
use crate::extension::{Extension, Slot};
use crate::host::{Host, Pane, Source};
use crate::theme;
use crate::thumbs::{GRID_PX, Thumb};
use crate::util;
use crate::widgets::{bar_separator, card_frame, card_image, tool_toggle};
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
    /// Python's compact mode: image-only cards / slim rows.
    compact: bool,
    /// Items awaiting the Delete confirmation.
    confirm_delete: Option<Vec<PathBuf>>,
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

impl Explorer {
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

    // ── Toolbar ─────────────────────────────────────────────────────────────

    fn toolbar(&mut self, ui: &mut Ui, host: &mut Host, me: &str) {
        let pal = host.palette;
        // Breadcrumb (Rust: each Explorer navigates on its own).
        let mut go_to: Option<PathBuf> = None;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            let crumbs = host.crumbs(me);
            for (i, (label, path)) in crumbs.iter().enumerate() {
                if i > 0 {
                    ui.label(RichText::new("›").size(11.0).color(pal.text_low));
                }
                let last = i + 1 == crumbs.len();
                let text = if last {
                    RichText::new(label).font(theme::bold(11.0)).color(pal.text_mid)
                } else {
                    RichText::new(label).size(11.0).color(pal.text_low)
                };
                if ui.add(egui::Button::new(text).frame_when_inactive(false)).clicked() && !last {
                    go_to = Some(path.clone());
                }
            }
            if host.panes.get(me).is_some_and(|p| p.scanning) {
                ui.spinner();
            }
        });
        if let Some(path) = go_to {
            host.navigate(me, &path);
        }

        // Python's sub-toolbar: count · search … Name Size | ⊞ ☰ ≣ ⤵ Latest | ↻
        let can_sync = host.root.is_some() && !host.job_running();
        let Some(pane) = host.panes.get_mut(me) else { return };
        let (mut rescan, mut reapply, mut refresh) = (false, false, false);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            let shown = pane.view.len();
            let mut count = format!("{shown} item{}", if shown == 1 { "" } else { "s" });
            if !pane.selection().is_empty() {
                count.push_str(&format!(" · {} selected", pane.selection().len()));
            }
            ui.label(RichText::new(count).size(11.0).color(Color32::from_rgb(0x4A, 0x4F, 0x66)));
            ui.add_space(8.0);
            let search_w = (ui.available_width() - 330.0).clamp(110.0, 360.0);
            let search = ui.add_sized(
                [search_w, 26.0],
                egui::TextEdit::singleline(&mut self.search_buf)
                    .hint_text("Search…")
                    .vertical_align(egui::Align::Center),
            );
            if self.focus_search {
                search.request_focus();
                self.focus_search = false;
            }
            if search.changed() {
                pane.search = self.search_buf.to_lowercase();
                reapply = true;
            }
            // add_visible keeps the slot when hidden, so the toolbar doesn't shift.
            if ui.add_visible(!self.search_buf.is_empty(), egui::Button::new("✕").small().frame(false)).clicked() {
                self.search_buf.clear();
                pane.search.clear();
                reapply = true;
            }

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                ui.add_space(4.0);
                refresh = tool_toggle(ui, &pal, "↻", false).on_hover_text("Refresh & sync").clicked() && can_sync;
                bar_separator(ui);
                if tool_toggle(ui, &pal, "Latest", pane.latest_only)
                    .on_hover_text("Show only the latest version of scene files (v003 over v001/v002)")
                    .clicked()
                {
                    pane.latest_only = !pane.latest_only;
                    reapply = true;
                }
                if pane.location.as_ref().is_some_and(|l| l.source == Source::Project)
                    && tool_toggle(ui, &pal, "⤵", pane.include_subfolders)
                        .on_hover_text("Include items from subfolders (show all below)")
                        .clicked()
                {
                    pane.include_subfolders = !pane.include_subfolders;
                    rescan = true;
                }
                if tool_toggle(ui, &pal, "≣", self.compact).on_hover_text("Compact (toggle)").clicked() {
                    self.compact = !self.compact;
                }
                if tool_toggle(ui, &pal, "☰", self.mode == ViewMode::List).on_hover_text("List view").clicked() {
                    self.mode = ViewMode::List;
                }
                if tool_toggle(ui, &pal, "⊞", self.mode == ViewMode::Grid).on_hover_text("Grid view").clicked() {
                    self.mode = ViewMode::Grid;
                }
                bar_separator(ui);
                for (mode, label) in [(SortMode::Size, "Size"), (SortMode::Name, "Name")] {
                    if tool_toggle(ui, &pal, label, pane.sort == mode).clicked() && pane.sort != mode {
                        pane.sort = mode;
                        reapply = true;
                    }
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
        let Some(pane) = host.panes.get(me) else { return };
        let path = cell_path(&pane.materials, &pane.assets, cell).to_path_buf();
        let selected = pane.is_selected(&path);
        if ui.button("Open").clicked() {
            util::open_path(&path);
            ui.close();
        }
        if ui.button("Show in File Explorer").clicked() {
            util::reveal(&path);
            ui.close();
        }
        if ui.button("Copy path").clicked() {
            let paths = if selected && pane.selection().len() > 1 {
                pane.selection().iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join("\n")
            } else {
                path.display().to_string()
            };
            ui.ctx().copy_text(paths);
            ui.close();
        }
        if let Cell::Material(i) = cell {
            ui.separator();
            let mat_path = pane.materials[i].path.clone();
            let open = self.expanded.contains(&mat_path);
            if ui.button(if open { "Collapse maps" } else { "Expand maps" }).clicked() {
                self.toggle_expanded(&mat_path);
                ui.close();
            }
        }
        ui.separator();
        if ui.button("Add to Collection").clicked() {
            if !selected {
                host.set_selection(me, vec![path.clone()]);
            }
            host.collect_from(me);
            host.emit(Event::FocusExtension("collection"));
            ui.close();
        }
        if ui.button("Inspect").clicked() {
            if !selected {
                host.set_selection(me, vec![path.clone()]);
            }
            host.emit(Event::FocusExtension("inspector"));
            ui.close();
        }
        ui.separator();
        let targets: Vec<PathBuf> = match host.panes.get(me) {
            Some(p) if selected => p.selection().to_vec(),
            _ => vec![path.clone()],
        };
        let label = format!("Delete ({})…", util::plural(targets.len(), "item", "items"));
        if ui
            .add_enabled(!host.job_running(), egui::Button::new(RichText::new(label).color(host.palette.danger)))
            .clicked()
        {
            if !selected {
                host.set_selection(me, vec![path]);
            }
            self.confirm_delete = Some(targets);
            ui.close();
        }
    }

    /// "Delete N items?" — Python's confirmation, with the Recycle Bin.
    fn delete_dialog(&mut self, ui: &Ui, host: &mut Host, me: &str) {
        let Some(paths) = self.confirm_delete.clone() else { return };
        let pal = host.palette;
        let frame = egui::Frame::new()
            .fill(pal.bg)
            .stroke(Stroke::new(1.0, pal.border_hover))
            .corner_radius(8)
            .inner_margin(16);
        let modal = egui::Modal::new(Id::new(("explorer-delete", me))).frame(frame).show(ui.ctx(), |ui| {
            ui.set_width(380.0);
            ui.label(RichText::new("Delete").font(theme::bold(13.0)).color(pal.text));
            ui.add_space(6.0);
            ui.label(format!(
                "Delete {} from disk?\n\nThey are moved to the Recycle Bin, together with their metadata.",
                util::plural(paths.len(), "item", "items")
            ));
            if let [one] = paths.as_slice() {
                ui.add_space(4.0);
                ui.label(RichText::new(one.display().to_string()).font(theme::mono(10.0)).color(pal.slate));
            }
            ui.add_space(10.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Cancel").clicked() {
                    self.confirm_delete = None;
                }
                let delete = egui::Button::new(RichText::new("Delete").font(theme::bold(11.5)).color(Color32::WHITE))
                    .fill(pal.danger)
                    .corner_radius(7);
                if ui.add(delete).clicked() {
                    host.start_delete(paths.clone());
                    self.confirm_delete = None;
                }
            });
        });
        if modal.should_close() {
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
        // Ctrl + wheel resizes the cards in 20 px steps (Python's wheelEvent).
        if ui.ui_contains_pointer() {
            let zoom = ui.input(|i| i.zoom_delta());
            if zoom > 1.0 {
                self.card = (self.card + 20.0).min(400.0);
            } else if zoom < 1.0 {
                self.card = (self.card - 20.0).max(120.0);
            }
        }
        // Fixed grid cells of card + 4 px, cards 1.15 × as tall (square when compact).
        let card_h = if self.compact { self.card } else { (self.card * 1.15).floor() };
        let cell = vec2(self.card + 4.0, card_h + 4.0);
        let cols = ((ui.available_width() - 4.0) / cell.x).floor().max(1.0) as usize;
        let rows = cells.len().div_ceil(cols);
        ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
        egui::ScrollArea::vertical().auto_shrink([false, false]).id_salt(("explorer-grid", me)).show_rows(
            ui,
            cell.y,
            rows,
            |ui, range| {
                for row in range {
                    ui.horizontal(|ui| {
                        for idx in row * cols..((row + 1) * cols).min(cells.len()) {
                            self.card(ui, host, me, cells, idx, cell);
                        }
                    });
                }
            },
        );
    }

    /// One card as Python's `ThumbnailDelegate.paint` draws it.
    fn card(&mut self, ui: &mut Ui, host: &mut Host, me: &str, cells: &[Cell], idx: usize, cell_size: Vec2) {
        let cell = cells[idx];
        let pal = host.palette;
        let (slot, _) = ui.allocate_exact_size(cell_size, Sense::hover());
        let rect = Rect::from_min_max(slot.min + vec2(8.0, 8.0), slot.max - vec2(8.0, 8.0));
        let Some(pane) = host.panes.get(me) else { return };
        let path = cell_path(&pane.materials, &pane.assets, cell).to_path_buf();
        let resp = ui.interact(rect, Id::new(("card", me, &path)), Sense::click());
        let selected = pane.is_selected(&path);
        let painter = ui.painter_at(slot);
        card_frame(&painter, &pal, rect, selected, resp.hovered());

        let thumb_h = if self.compact { rect.height() - 2.0 } else { (rect.height() * 0.68).floor() };
        let thumb_rect = Rect::from_min_size(rect.min + vec2(1.0, 1.0), vec2(rect.width() - 2.0, thumb_h));
        let (src, cache) = cell_thumb(&pane.materials, &pane.assets, cell);
        let placeholder = match cell {
            Cell::Material(i) if pane.materials[i].preview_path.is_none() => "SET".to_string(),
            _ => util::ext_label(&path),
        };
        card_image(&painter, &pal, &mut host.thumbs, thumb_rect, src, cache, &placeholder);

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

        // Resolution badge (bottom-left of the image): accent-tinted pill.
        if let Some(res) = res {
            let galley = painter.layout_no_wrap(res, theme::mono(9.0), pal.primary_hover);
            let badge = Rect::from_min_size(
                egui::pos2(rect.min.x + 5.0, rect.min.y + thumb_h - 15.0 - 5.0),
                vec2(galley.size().x + 8.0, 15.0),
            );
            painter.rect_filled(badge, 3.0, pal.accent_bg);
            painter.rect_stroke(
                badge,
                3.0,
                Stroke::new(0.8, pal.accent.gamma_multiply(70.0 / 255.0)),
                StrokeKind::Inside,
            );
            painter.galley(badge.center() - galley.size() / 2.0, galley, pal.primary_hover);
        }
        // Incomplete PBR set: amber "!" (top-left), the missing maps on hover.
        let mut tip = path.display().to_string();
        if let Cell::Material(i) = cell
            && !pane.materials[i].is_complete
        {
            let c = rect.min + vec2(5.0 + 8.0, 6.0 + 8.0);
            painter.circle(
                c,
                8.0,
                Color32::from_rgba_unmultiplied(230, 178, 50, 235),
                Stroke::new(0.8, Color32::from_rgb(120, 90, 10)),
            );
            painter.text(c, Align2::CENTER_CENTER, "!", theme::bold(11.0), Color32::from_rgb(30, 24, 6));
            tip = format!("{} — {}\n{tip}", pane.materials[i].name, missing_badge(&pane.materials[i]));
        }
        // Expand / collapse box (top-right) for materials.
        let mut toggled = false;
        if let Cell::Material(i) = cell {
            let open = self.expanded.contains(&pane.materials[i].path);
            let r = Rect::from_min_size(egui::pos2(rect.max.x - 20.0 - 5.0, rect.min.y + 6.0), vec2(20.0, 20.0));
            let t = ui.interact(r, Id::new(("expand", me, &path)), Sense::click()).on_hover_text(if open {
                "Collapse maps"
            } else {
                "Show maps"
            });
            painter.rect_filled(r, 4.0, Color32::from_rgba_unmultiplied(20, 26, 24, 210));
            painter.rect_stroke(r, 4.0, Stroke::new(0.8, theme::cream(pal.bg, 20)), StrokeKind::Inside);
            util::chevron(&painter, r.center(), open, 8.0, if t.hovered() { pal.text } else { pal.ink_low });
            if t.clicked() {
                self.toggle_expanded(&path);
                toggled = true;
            }
        }
        if favorite {
            let x = if matches!(cell, Cell::Material(_)) { rect.max.x - 30.0 } else { rect.max.x - 6.0 };
            painter.text(egui::pos2(x, rect.min.y + 6.0), Align2::RIGHT_TOP, "★", FontId::proportional(14.0), pal.gold);
        }
        // Maps of an expanded material: accent bar on the left edge.
        if matches!(cell, Cell::Map(..)) {
            painter.rect_filled(
                Rect::from_min_size(egui::pos2(rect.min.x, rect.min.y + 10.0), vec2(2.0, rect.height() - 20.0)),
                0.0,
                pal.accent,
            );
        }

        if self.compact {
            // Image only: tag colour squares in the bottom-right corner.
            let mut x = rect.max.x - 5.0 - 9.0;
            for t in tags.iter().take(6).rev() {
                if x < rect.min.x + 5.0 {
                    break;
                }
                let sq = Rect::from_min_size(egui::pos2(x, rect.max.y - 5.0 - 9.0), vec2(9.0, 9.0));
                painter.rect_filled(sq, 2.0, host.tag_color(t).gamma_multiply(220.0 / 255.0));
                x -= 12.0;
            }
        } else {
            // Mono file name, sub-line, tag dots.
            let tx = rect.min.x + 9.0;
            let tw = rect.width() - 18.0;
            let name_px = (self.card / 22.0).max(8.0) * 4.0 / 3.0;
            let name_color = if selected { pal.primary_hover } else { pal.ink_mid };
            let name_g = util::truncated(&painter, &name, theme::mono(name_px), name_color, tw);
            let name_y = thumb_rect.max.y + 6.0;
            let name_h = name_g.size().y;
            painter.galley(egui::pos2(tx, name_y), name_g, name_color);
            let sub_px = (self.card / 26.0).max(7.0) * 4.0 / 3.0;
            painter.galley(
                egui::pos2(tx, name_y + name_h + 2.0),
                util::truncated(&painter, &subtitle, FontId::proportional(sub_px), pal.ink_low, tw),
                pal.ink_low,
            );
            if self.card >= 120.0 && !tags.is_empty() {
                let y = rect.max.y - 3.0 - 5.0;
                let mut x = tx;
                for t in tags.iter().take(7) {
                    if x + 6.0 > rect.max.x - 9.0 {
                        break;
                    }
                    painter.circle_filled(egui::pos2(x + 3.0, y), 3.0, host.tag_color(t).gamma_multiply(190.0 / 255.0));
                    x += 10.0;
                }
                if tags.len() > 7 {
                    painter.text(
                        egui::pos2(x, y),
                        Align2::LEFT_CENTER,
                        format!("+{}", tags.len() - 7),
                        FontId::proportional(9.0),
                        pal.ink_low,
                    );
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

    // ── List ────────────────────────────────────────────────────────────────

    fn list(&mut self, ui: &mut Ui, host: &mut Host, me: &str, cells: &[Cell]) {
        let row_h = 34.0;
        ui.spacing_mut().item_spacing = vec2(0.0, 2.0);
        egui::ScrollArea::vertical().auto_shrink([false, false]).id_salt(("explorer-list", me)).show_rows(
            ui,
            row_h,
            cells.len(),
            |ui, range| {
                for idx in range {
                    self.row(ui, host, me, cells, idx, row_h);
                }
            },
        );
    }

    fn row(&mut self, ui: &mut Ui, host: &mut Host, me: &str, cells: &[Cell], idx: usize, row_h: f32) {
        let cell = cells[idx];
        let pal = host.palette;
        let width = ui.available_width();
        let (rect, _) = ui.allocate_exact_size(vec2(width, row_h), Sense::hover());
        let Some(pane) = host.panes.get(me) else { return };
        let path = cell_path(&pane.materials, &pane.assets, cell).to_path_buf();
        let resp = ui.interact(rect, Id::new(("row", me, &path)), Sense::click());
        let selected = pane.is_selected(&path);
        let painter = ui.painter().clone();
        if selected {
            painter.rect_filled(rect, 4.0, pal.accent_bg);
        } else if resp.hovered() {
            painter.rect_filled(rect, 4.0, pal.card_hover);
        } else if matches!(cell, Cell::Map(..)) {
            painter.rect_filled(rect, 4.0, pal.card_map);
        }
        let indent = if matches!(cell, Cell::Map(..)) { 22.0 } else { 4.0 };
        let thumb_rect = Rect::from_min_size(rect.min + vec2(indent, 3.0), vec2(row_h - 6.0, row_h - 6.0));
        painter.rect_filled(thumb_rect, 3.0, pal.thumb_bg);
        let (src, cache) = cell_thumb(&pane.materials, &pane.assets, cell);
        if let Some(Thumb::Ready(id, tex_size)) = src.map(|s| host.thumbs.get(s, cache, GRID_PX)) {
            let r = util::fit_rect(tex_size, thumb_rect);
            painter.image(id, r, Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::WHITE);
        }

        let (name, kind, detail) = match cell {
            Cell::Material(i) => {
                let m = &pane.materials[i];
                (m.name.clone(), material_subtitle(m), m.rel_path.clone())
            }
            Cell::Map(i, j) => {
                let a = &pane.materials[i].maps[j];
                (a.filename.clone(), asset_subtitle(a), a.rel_path.clone())
            }
            Cell::Asset(i) => {
                let a = &pane.assets[i];
                (a.filename.clone(), asset_subtitle(a), a.rel_path.clone())
            }
        };
        let mut x0 = thumb_rect.max.x + 8.0;
        if matches!(cell, Cell::Material(_)) {
            let open = self.expanded.contains(&path);
            util::chevron(&painter, egui::pos2(x0 + 5.0, rect.center().y), open, 9.0, pal.weak);
            x0 += 16.0;
        }
        let name_w = (width * 0.42).max(120.0);
        let y = rect.center().y - 8.0;
        painter.galley(
            egui::pos2(x0, y),
            util::truncated(&painter, &name, FontId::proportional(13.0), pal.text, name_w),
            pal.text,
        );
        painter.galley(
            egui::pos2(x0 + name_w + 10.0, y + 1.0),
            util::truncated(&painter, &kind, FontId::proportional(12.0), pal.weak, 170.0),
            pal.weak,
        );
        let rest = (rect.max.x - (x0 + name_w + 190.0)).max(0.0);
        painter.galley(
            egui::pos2(x0 + name_w + 190.0, y + 1.0),
            util::truncated(&painter, &detail, FontId::proportional(12.0), pal.weak, rest),
            pal.weak,
        );

        if resp.clicked() {
            let in_toggle = matches!(cell, Cell::Material(_))
                && resp.interact_pointer_pos().is_some_and(|p| p.x < x0 && p.x > x0 - 18.0);
            if in_toggle {
                self.toggle_expanded(&path);
            } else {
                let mods = ui.input(|i| i.modifiers);
                self.click(host, me, cells, idx, mods);
            }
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

    fn on_event(&mut self, event: &Event, _host: &mut Host, me: &str) {
        if matches!(event, Event::FolderOpened(k) if k == me) {
            self.search_buf.clear();
            self.anchor = None;
            self.expanded.clear();
        }
    }

    fn ui(&mut self, ui: &mut Ui, host: &mut Host, me: &str) {
        if ui.ui_contains_pointer() && ui.input(|i| i.pointer.any_pressed()) {
            host.active_explorer = me.to_string();
        }
        self.delete_dialog(ui, host, me);
        self.toolbar(ui, host, me);
        ui.add_space(4.0);
        let weak = host.palette.weak;
        let Some(pane) = host.panes.get(me) else { return };
        if pane.location.is_none() {
            let wired = host.source_of(me, Port::Address).is_some();
            ui.centered_and_justified(|ui| {
                if host.root.is_none() {
                    if ui.button("Choose the library drive…").clicked() {
                        host.request_settings = true;
                    }
                } else if wired {
                    ui.label(RichText::new("Pick a folder in Library or Projects.").color(weak));
                } else {
                    ui.label(
                        RichText::new(
                            "This Explorer has no folder source.\n\
                             Press Tab and wire a Library or Projects panel into it.",
                        )
                        .color(weak),
                    );
                }
            });
            return;
        }
        let cells = self.cells(pane);
        self.keyboard(ui, host, me, &cells);
        if cells.is_empty() {
            let Some(pane) = host.panes.get(me) else { return };
            ui.centered_and_justified(|ui| {
                if pane.scanning {
                    ui.spinner();
                } else {
                    let msg = if pane.total() == 0 {
                        "This folder is empty."
                    } else {
                        "No items match the current search / filters."
                    };
                    ui.label(RichText::new(msg).color(weak));
                }
            });
            return;
        }
        match self.mode {
            ViewMode::Grid => self.grid(ui, host, me, &cells),
            ViewMode::List => self.list(ui, host, me, &cells),
        }
    }
}
