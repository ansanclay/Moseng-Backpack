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
use crate::thumbs::{GRID_PX, Thumb};
use crate::util;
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
            card: (host.settings.grid_card_size as f32).clamp(110.0, 360.0),
            expanded: HashSet::new(),
            anchor: None,
            search_buf: String::new(),
            focus_search: false,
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
        let weak = host.palette.weak;
        let mut go_to: Option<PathBuf> = None;
        ui.horizontal(|ui| {
            let crumbs = host.crumbs(me);
            if crumbs.is_empty() {
                ui.label(RichText::new("Explorer").strong());
                return;
            }
            for (i, (label, path)) in crumbs.iter().enumerate() {
                if i > 0 {
                    ui.label(RichText::new("›").color(weak));
                }
                let last = i + 1 == crumbs.len();
                let text = if last { RichText::new(label).strong() } else { RichText::new(label) };
                if ui.add(egui::Button::new(text).frame(false)).clicked() && !last {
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

        let Some(pane) = host.panes.get_mut(me) else { return };
        let (mut rescan, mut reapply) = (false, false);
        ui.horizontal(|ui| {
            let search = ui.add(
                egui::TextEdit::singleline(&mut self.search_buf)
                    .hint_text("Search name, tag, note…  (Ctrl+F)")
                    .desired_width(240.0),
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
            if ui.add_visible(!self.search_buf.is_empty(), egui::Button::new("✕").small()).clicked() {
                self.search_buf.clear();
                pane.search.clear();
                reapply = true;
            }

            ui.separator();
            let before = pane.sort;
            egui::ComboBox::from_id_salt(("explorer-sort", me))
                .selected_text(match pane.sort {
                    SortMode::Name => "Name",
                    SortMode::Size => "Size",
                })
                .width(70.0)
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut pane.sort, SortMode::Name, "Name");
                    ui.selectable_value(&mut pane.sort, SortMode::Size, "Size");
                });
            reapply |= pane.sort != before;
            reapply |= ui
                .toggle_value(&mut pane.latest_only, "Latest")
                .on_hover_text("Show only the newest version/backup of each scene file")
                .changed();
            if pane.location.as_ref().is_some_and(|l| l.source == Source::Project) {
                rescan |= ui
                    .toggle_value(&mut pane.include_subfolders, "Subfolders")
                    .on_hover_text("Also list files of sub-folders")
                    .changed();
            }

            ui.separator();
            ui.selectable_value(&mut self.mode, ViewMode::Grid, "Grid");
            ui.selectable_value(&mut self.mode, ViewMode::List, "List");
            if self.mode == ViewMode::Grid {
                ui.add(egui::Slider::new(&mut self.card, 110.0..=360.0).show_value(false)).on_hover_text("Card size");
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let total = pane.total();
                let shown = pane.view.len();
                let text = if shown == total { format!("{shown} items") } else { format!("{shown} / {total} items") };
                ui.label(RichText::new(text).color(weak));
                if !pane.selection().is_empty() {
                    ui.label(RichText::new(format!("{} selected ·", pane.selection().len())).color(weak));
                }
            });
        });
        if reapply {
            host.apply_view(me);
        }
        if rescan {
            host.rescan(me);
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
        let (select_all, escape, enter, f5) = ui.input(|i| {
            (
                i.modifiers.command && i.key_pressed(Key::A),
                i.key_pressed(Key::Escape),
                i.key_pressed(Key::Enter),
                i.key_pressed(Key::F5),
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
                host.set_selection(me, vec![path]);
            }
            host.emit(Event::FocusExtension("inspector"));
            ui.close();
        }
    }

    fn toggle_expanded(&mut self, path: &Path) {
        if !self.expanded.remove(path) {
            self.expanded.insert(path.to_path_buf());
        }
    }

    // ── Grid ────────────────────────────────────────────────────────────────

    fn grid(&mut self, ui: &mut Ui, host: &mut Host, me: &str, cells: &[Cell]) {
        let gap = 10.0;
        let avail = ui.available_width() - 4.0;
        let cols = ((avail + gap) / (self.card + gap)).floor().max(1.0) as usize;
        // Stretch the cards so the columns fill the width.
        let card_w = ((avail + gap) / cols as f32 - gap).max(80.0);
        let card_h = card_w + 40.0;
        let rows = cells.len().div_ceil(cols);
        ui.spacing_mut().item_spacing = vec2(gap, gap);
        egui::ScrollArea::vertical().auto_shrink([false, false]).id_salt(("explorer-grid", me)).show_rows(
            ui,
            card_h,
            rows,
            |ui, range| {
                for row in range {
                    ui.horizontal(|ui| {
                        for idx in row * cols..((row + 1) * cols).min(cells.len()) {
                            self.card(ui, host, me, cells, idx, vec2(card_w, card_h));
                        }
                    });
                }
            },
        );
    }

    fn card(&mut self, ui: &mut Ui, host: &mut Host, me: &str, cells: &[Cell], idx: usize, size: Vec2) {
        let cell = cells[idx];
        let pal = host.palette;
        let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
        let Some(pane) = host.panes.get(me) else { return };
        let path = cell_path(&pane.materials, &pane.assets, cell).to_path_buf();
        let resp = ui.interact(rect, Id::new(("card", me, &path)), Sense::click());
        let selected = pane.is_selected(&path);
        let painter = ui.painter().clone();

        let bg = if selected {
            pal.accent_bg
        } else if resp.hovered() {
            pal.card_hover
        } else if matches!(cell, Cell::Map(..)) {
            pal.card_map
        } else {
            pal.card
        };
        painter.rect_filled(rect, 6.0, bg);
        if selected {
            painter.rect_stroke(rect, 6.0, Stroke::new(1.5, pal.accent), StrokeKind::Inside);
        }

        let pad = 6.0;
        let thumb_rect = Rect::from_min_size(rect.min + vec2(pad, pad), vec2(size.x - 2.0 * pad, size.x - 2.0 * pad));
        painter.rect_filled(thumb_rect, 4.0, pal.thumb_bg);
        let (src, cache) = cell_thumb(&pane.materials, &pane.assets, cell);
        let thumb = match src {
            Some(src) => host.thumbs.get(src, cache, GRID_PX),
            None => Thumb::Unavailable,
        };
        match thumb {
            Thumb::Ready(id, tex_size) => {
                let r = util::fit_rect(tex_size, thumb_rect.shrink(2.0));
                painter.image(id, r, Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::WHITE);
            }
            Thumb::Pending => {
                painter.text(thumb_rect.center(), Align2::CENTER_CENTER, "…", FontId::proportional(18.0), pal.weak);
            }
            Thumb::Unavailable => {
                let label = match cell {
                    Cell::Material(i) if pane.materials[i].preview_path.is_none() => "SET".to_string(),
                    _ => util::ext_label(&path),
                };
                painter.text(thumb_rect.center(), Align2::CENTER_CENTER, label, FontId::proportional(22.0), pal.weak);
            }
        }

        // Badges.
        let (name, subtitle, favorite, missing) = match cell {
            Cell::Material(i) => {
                let m = &pane.materials[i];
                (m.name.clone(), material_subtitle(m), m.meta.favorite, (!m.is_complete).then(|| missing_badge(m)))
            }
            Cell::Map(i, j) => {
                let a = &pane.materials[i].maps[j];
                (a.filename.clone(), asset_subtitle(a), a.meta.favorite, None)
            }
            Cell::Asset(i) => {
                let a = &pane.assets[i];
                (a.filename.clone(), asset_subtitle(a), a.meta.favorite, None)
            }
        };
        if let Some(text) = missing {
            let galley = painter.layout_no_wrap(text, FontId::proportional(11.0), Color32::WHITE);
            let badge = Rect::from_min_size(thumb_rect.min + vec2(4.0, 4.0), galley.size() + vec2(10.0, 4.0));
            painter.rect_filled(badge, 4.0, pal.danger);
            painter.galley(badge.min + vec2(5.0, 2.0), galley, Color32::WHITE);
        }
        if favorite {
            painter.text(
                thumb_rect.right_top() + vec2(-6.0, 4.0),
                Align2::RIGHT_TOP,
                "★",
                FontId::proportional(15.0),
                pal.gold,
            );
        }

        let text_w = size.x - 2.0 * pad;
        let name_pos = egui::pos2(rect.min.x + pad, thumb_rect.max.y + 5.0);
        painter.galley(
            name_pos,
            util::truncated(&painter, &name, FontId::proportional(13.0), pal.text, text_w),
            pal.text,
        );
        let sub_pos = name_pos + vec2(0.0, 18.0);
        painter.galley(
            sub_pos,
            util::truncated(&painter, &subtitle, FontId::proportional(11.0), pal.weak, text_w - 30.0),
            pal.weak,
        );

        // Expand toggle for materials.
        let mut toggled = false;
        if let Cell::Material(i) = cell {
            let open = self.expanded.contains(&pane.materials[i].path);
            let r = Rect::from_min_size(egui::pos2(rect.max.x - pad - 28.0, sub_pos.y - 2.0), vec2(28.0, 16.0));
            let t = ui.interact(r, Id::new(("expand", me, &path)), Sense::click()).on_hover_text(if open {
                "Collapse maps"
            } else {
                "Show maps"
            });
            let color = if t.hovered() { pal.accent } else { pal.weak };
            util::chevron(&painter, r.center(), open, 9.0, color);
            if t.clicked() {
                self.toggle_expanded(&path);
                toggled = true;
            }
        }

        if !toggled && resp.clicked() {
            let mods = ui.input(|i| i.modifiers);
            self.click(host, me, cells, idx, mods);
        }
        if resp.double_clicked() {
            util::open_path(&path);
        }
        resp.on_hover_text_at_pointer(path.display().to_string())
            .context_menu(|ui| self.context_menu(ui, host, me, cell));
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
