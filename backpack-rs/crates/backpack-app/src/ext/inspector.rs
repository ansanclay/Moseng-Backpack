//! Inspector: large preview, file facts, map list and the metadata editor
//! (favorite, rating, tags, notes) for the Explorer selection. Edits are
//! written to the JSON sidecars immediately.

use std::fs;
use std::path::{Path, PathBuf};

use backpack_core::downscale;
use backpack_core::geo::{self, GeoInfo, SequenceInfo};
use backpack_core::map_detector;
use backpack_core::meta::{AssetMeta, MaterialMeta};
use backpack_core::resolution::detect_resolution_tag;
use backpack_core::{preview, pyfs};
use egui::{Align2, Color32, FontId, Rect, RichText, Sense, Ui, vec2};

use crate::event::Event;
use crate::extension::{Extension, Slot};
use crate::host::{Host, Item};
use crate::thumbs::{LARGE_PX, Thumb};
use crate::util;
use crate::widgets::{primary_button, section_title, stars, tag_pill};

/// Python's preview well and inspector label colours.
const PREVIEW_BG: Color32 = Color32::from_rgb(0x09, 0x09, 0x0F);
const LABEL: Color32 = Color32::from_rgb(0x9E, 0xA0, 0xA8);
const LABEL_DIM: Color32 = Color32::from_rgb(0x4C, 0x4E, 0x58);

/// Owned snapshot of the inspected item (so the host can be mutated while drawing).
struct Summary {
    is_material: bool,
    name: String,
    path: PathBuf,
    rel_path: String,
    kind: String,
    sub_type: String,
    source: String,
    preview: Option<PathBuf>,
    cache: Option<PathBuf>,
    maps: Vec<(String, String, PathBuf)>,
    missing: Option<Vec<String>>,
    favorite: bool,
    rating: i64,
    tags: Vec<String>,
    has_json: bool,
}

struct Facts {
    size: u64,
    dims: Option<(u32, u32)>,
    geo: Option<(GeoInfo, Option<SequenceInfo>)>,
}

enum Change {
    Favorite(bool),
    Rating(i64),
    AddTags(Vec<String>),
    RemoveTag(String),
    Notes(String),
    Surface(String),
}

trait CommonMeta {
    fn fields(&mut self) -> (&mut Vec<String>, &mut i64, &mut String, &mut bool);
}

impl CommonMeta for AssetMeta {
    fn fields(&mut self) -> (&mut Vec<String>, &mut i64, &mut String, &mut bool) {
        (&mut self.tags, &mut self.rating, &mut self.notes, &mut self.favorite)
    }
}

impl CommonMeta for MaterialMeta {
    fn fields(&mut self) -> (&mut Vec<String>, &mut i64, &mut String, &mut bool) {
        (&mut self.tags, &mut self.rating, &mut self.notes, &mut self.favorite)
    }
}

fn apply_change(m: &mut impl CommonMeta, change: &Change) {
    let (tags, rating, notes, favorite) = m.fields();
    match change {
        Change::Favorite(v) => *favorite = *v,
        Change::Rating(v) => *rating = *v,
        Change::AddTags(new) => {
            for t in new {
                if !tags.contains(t) {
                    tags.push(t.clone());
                }
            }
        }
        Change::RemoveTag(t) => tags.retain(|x| x != t),
        Change::Notes(v) => *notes = v.clone(),
        Change::Surface(_) => {}
    }
}

fn split_tags(s: &str) -> Vec<String> {
    s.split(',').map(|t| t.trim().to_string()).filter(|t| !t.is_empty()).collect()
}

#[derive(Default)]
pub struct Inspector {
    key: Option<PathBuf>,
    notes: String,
    surface: String,
    new_tag: String,
    bulk_tag: String,
    facts: Option<Facts>,
    message: Option<String>,
    /// Resolution variants of the inspected material (smallest first).
    resolutions: Vec<String>,
    res_index: usize,
    /// The Explorer wired into this Inspector (`select` port).
    exp: Option<String>,
}

fn selection<'a>(host: &'a Host, exp: &Option<String>) -> &'a [PathBuf] {
    exp.as_deref().and_then(|e| host.pane(e)).map(|p| p.selection()).unwrap_or(&[])
}

fn item<'a>(host: &'a Host, exp: &Option<String>, path: &Path) -> Option<Item<'a>> {
    host.pane(exp.as_deref()?)?.item(path)
}

enum TagAction {
    Remove(String),
    SetHead(String),
}

impl Inspector {
    fn load(&mut self, host: &Host) {
        let key = selection(host, &self.exp).first().cloned();
        if key != self.key {
            self.new_tag.clear();
            self.message = None;
            self.res_index = usize::MAX;
        }
        self.key = key.clone();
        self.facts = None;
        let Some(key) = key else { return };
        let file_size = |p: &PathBuf| fs::metadata(p).map(|m| m.len()).unwrap_or(0);
        let dims = |p: &PathBuf| preview::is_previewable_image(p).then(|| image::image_dimensions(p).ok()).flatten();
        match item(host, &self.exp, &key) {
            Some(Item::Material(m)) => {
                self.notes = m.meta.notes.clone();
                self.surface = m.meta.surface_type.clone();
                self.resolutions = downscale::get_available_resolutions(&m.path);
                if self.res_index >= self.resolutions.len() {
                    self.res_index = self.resolutions.len().saturating_sub(1); // highest
                }
                self.facts = Some(Facts {
                    size: m.maps.iter().map(|a| file_size(&a.path)).sum(),
                    dims: m.preview_path.as_ref().and_then(dims),
                    geo: None,
                });
            }
            Some(Item::Asset(a)) => {
                self.notes = a.meta.notes.clone();
                self.surface.clear();
                self.resolutions.clear();
                let is_geo = geo::is_geo_cache(&a.filename);
                self.facts = Some(Facts {
                    size: file_size(&a.path),
                    dims: dims(&a.path),
                    geo: is_geo.then(|| (geo::probe(&a.path), geo::detect_sequence(&a.path))),
                });
            }
            None => {}
        }
    }

    fn summary(host: &Host, exp: &Option<String>, key: &Path) -> Option<Summary> {
        Some(match item(host, exp, key)? {
            Item::Material(m) => Summary {
                is_material: true,
                name: m.name.clone(),
                path: m.path.clone(),
                rel_path: m.rel_path.clone(),
                kind: if m.maps.iter().any(|a| a.asset_type == "model") { "3D asset folder" } else { "Material" }
                    .into(),
                sub_type: String::new(),
                source: m.source.clone(),
                preview: m.preview_path.clone(),
                cache: m.preview_cache.clone(),
                maps: m
                    .maps
                    .iter()
                    .map(|a| {
                        let label = if a.asset_type == "model" {
                            a.sub_type.to_uppercase()
                        } else {
                            map_detector::label_for(&a.sub_type)
                                .unwrap_or(if a.sub_type.is_empty() { "—" } else { &a.sub_type })
                                .to_string()
                        };
                        (label, a.filename.clone(), a.path.clone())
                    })
                    .collect(),
                missing: (!m.is_complete).then(|| m.missing_maps.clone()),
                favorite: m.meta.favorite,
                rating: m.meta.rating,
                tags: m.meta.tags.clone(),
                has_json: m.has_json,
            },
            Item::Asset(a) => Summary {
                is_material: false,
                name: a.filename.clone(),
                path: a.path.clone(),
                rel_path: a.rel_path.clone(),
                kind: a.asset_type.clone(),
                sub_type: a.sub_type.clone(),
                source: a.material_folder.clone().unwrap_or_default(),
                preview: Some(a.path.clone()),
                cache: a.preview_cache.clone(),
                maps: Vec::new(),
                missing: None,
                favorite: a.meta.favorite,
                rating: a.meta.rating,
                tags: a.meta.tags.clone(),
                has_json: a.has_json,
            },
        })
    }

    fn commit(&mut self, host: &mut Host, s: &Summary, change: Change) {
        let result = if s.is_material {
            host.edit_material_meta(&s.path, |m| match &change {
                Change::Surface(v) => m.surface_type = v.clone(),
                other => apply_change(m, other),
            })
        } else {
            host.edit_asset_meta(&s.path, |m| apply_change(m, &change))
        };
        self.message = result.err();
    }

    fn preview_box(ui: &mut Ui, host: &mut Host, s: &Summary) {
        let pal = host.palette;
        let w = ui.available_width().clamp(120.0, 560.0);
        let (rect, _) = ui.allocate_exact_size(vec2(w, w * 0.78), Sense::hover());
        let painter = ui.painter();
        painter.rect_filled(rect, 10.0, PREVIEW_BG);
        let thumb = match &s.preview {
            Some(src) => host.thumbs.get(src, s.cache.as_deref(), LARGE_PX),
            None => Thumb::Unavailable,
        };
        match thumb {
            Thumb::Ready(id, size) => {
                let r = util::fit_rect(size, rect.shrink(4.0));
                painter.image(id, r, Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::WHITE);
            }
            Thumb::Pending => {
                painter.text(rect.center(), Align2::CENTER_CENTER, "Loading…", FontId::proportional(14.0), pal.weak);
            }
            Thumb::Unavailable => {
                painter.text(
                    rect.center(),
                    Align2::CENTER_CENTER,
                    util::ext_label(&s.path),
                    FontId::proportional(30.0),
                    pal.weak,
                );
            }
        }
    }

    fn single(&mut self, ui: &mut Ui, host: &mut Host, s: Summary) {
        let pal = host.palette;
        Self::preview_box(ui, host, &s);
        ui.add_space(6.0);
        ui.label(RichText::new(&s.name).font(crate::theme::bold(14.0)).color(pal.text));
        ui.label(RichText::new(&s.rel_path).font(crate::theme::mono(10.0)).color(LABEL_DIM));
        ui.horizontal(|ui| {
            if ui.button("Open").clicked() {
                util::open_path(&s.path);
            }
            if ui.button("Show in Explorer").clicked() {
                util::reveal(&s.path);
            }
            if ui.button("Copy path").clicked() {
                ui.ctx().copy_text(s.path.display().to_string());
            }
            if s.is_material
                && primary_button(ui, &pal, "3D View").on_hover_text("Show the material on a lit sphere").clicked()
            {
                host.emit(Event::FocusExtension("viewer3d"));
            }
        });

        ui.add_space(6.0);
        egui::Grid::new("inspector-facts").num_columns(2).spacing([12.0, 3.0]).show(ui, |ui| {
            // Python's info rows: label #9ea0a8 semi-bold, value #4c4e58.
            let mut row = |k: &str, v: String| {
                ui.label(RichText::new(k).font(crate::theme::bold(11.0)).color(LABEL));
                ui.label(RichText::new(v).size(11.0).color(pal.text_mid));
                ui.end_row();
            };
            row("Type", s.kind.clone());
            if !s.sub_type.is_empty() {
                row(
                    "Map",
                    map_detector::label_for(&s.sub_type).map(String::from).unwrap_or_else(|| s.sub_type.clone()),
                );
            }
            if !s.source.is_empty() {
                row(if s.is_material { "Source" } else { "Material" }, s.source.clone());
            }
            if let Some(f) = &self.facts {
                row("Size", util::human_size(f.size));
                if let Some((w, h)) = f.dims {
                    row("Pixels", format!("{w} × {h}"));
                }
            }
            if let Some(r) = detect_resolution_tag(&pyfs::file_name(&s.path)) {
                row("Resolution", r);
            }
            row("Sidecar", if s.has_json { "yes".into() } else { "not yet (Refresh creates it)".into() });
        });

        if let Some((info, seq)) = self.facts.as_ref().and_then(|f| f.geo.as_ref()) {
            ui.add_space(6.0);
            ui.label(RichText::new(info.kind).strong());
            if let Some(seq) = seq {
                ui.label(format!("Sequence {}", seq.summary()));
            }
            if let Some(n) = info.point_count {
                ui.label(format!("{n} points{}", info.prim_count.map(|p| format!(" · {p} prims")).unwrap_or_default()));
            }
            if let Some(v) = info.voxel_count {
                ui.label(format!("{v} voxels"));
            }
            if !info.grid_names.is_empty() {
                ui.label(format!("Grids: {}", info.grid_names.join(", ")));
            }
            if let Some(lib) = &info.vdb_lib_version {
                ui.label(format!("OpenVDB {lib} (file v{})", info.vdb_file_version.unwrap_or(0)));
            }
            if !info.note.is_empty() {
                ui.label(RichText::new(&info.note).color(pal.weak));
            }
        }

        if s.is_material {
            ui.add_space(6.0);
            match &s.missing {
                Some(missing) => {
                    ui.colored_label(pal.danger, format!("Incomplete PBR set — missing {}", missing.join(", ")));
                }
                None if s.kind == "Material" => {
                    ui.label(RichText::new("PBR set complete").color(pal.weak));
                }
                None => {}
            }
            egui::CollapsingHeader::new(format!("Files ({})", s.maps.len())).default_open(true).show(ui, |ui| {
                for (label, filename, path) in &s.maps {
                    ui.horizontal(|ui| {
                        ui.add_sized([90.0, 16.0], egui::Label::new(RichText::new(label).color(pal.weak)).truncate());
                        if ui.add(egui::Label::new(filename.as_str()).truncate().sense(Sense::click())).clicked()
                            && let Some(e) = &self.exp
                        {
                            host.set_selection(e, vec![path.clone()]);
                        }
                    });
                }
            });
            if !self.resolutions.is_empty() {
                ui.add_space(4.0);
                section_title(ui, &pal, "Resolution");
                ui.horizontal(|ui| {
                    let idx = self.res_index.min(self.resolutions.len() - 1);
                    egui::ComboBox::from_id_salt("inspector-res")
                        .selected_text(&self.resolutions[idx])
                        .width(60.0)
                        .show_ui(ui, |ui| {
                            for (i, r) in self.resolutions.iter().enumerate() {
                                ui.selectable_value(&mut self.res_index, i, r);
                            }
                        });
                    let current = self.resolutions[self.res_index.min(self.resolutions.len() - 1)].clone();
                    let half = downscale::half_resolution(&current);
                    let label = match half {
                        Some(t) => format!("Copy as {t}  ({current} → {t})"),
                        None => "Copy as Half Resolution".to_string(),
                    };
                    let r = ui
                        .add_enabled(half.is_some() && !host.job_running(), egui::Button::new(label))
                        .on_hover_text("Write half-resolution copies of the maps next to the originals");
                    if r.clicked()
                        && let Some(t) = half
                    {
                        host.start_downscale(s.path.clone(), t);
                    }
                });
            }
        }

        ui.separator();
        ui.horizontal(|ui| {
            let fav = s.favorite;
            let text = RichText::new(if fav { "★ Favorite" } else { "☆ Favorite" }).color(if fav {
                pal.gold
            } else {
                pal.text
            });
            if ui.add(egui::Button::new(text)).clicked() {
                self.commit(host, &s, Change::Favorite(!fav));
            }
            ui.add_space(8.0);
            if let Some(r) = stars(ui, s.rating, pal.gold, pal.weak.linear_multiply(0.5)) {
                self.commit(host, &s, Change::Rating(r));
            }
        });

        ui.add_space(6.0);
        section_title(ui, &pal, "Tags");
        let mut action: Option<TagAction> = None;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(5.0, 5.0);
            for t in &s.tags {
                let color = host.tag_color(t);
                let r = tag_pill(ui, &pal, t, color).on_hover_text("Click to remove · right-click for more");
                if r.clicked() {
                    action = Some(TagAction::Remove(t.clone()));
                }
                r.context_menu(|ui| {
                    if ui.button("Remove tag").clicked() {
                        action = Some(TagAction::Remove(t.clone()));
                        ui.close();
                    }
                    let can_head = s.preview.is_some() && !host.job_running();
                    if ui
                        .add_enabled(can_head, egui::Button::new("Set as tag head"))
                        .on_hover_text("Make this item the tag's representative image")
                        .clicked()
                    {
                        action = Some(TagAction::SetHead(t.clone()));
                        ui.close();
                    }
                });
            }
        });
        match action {
            Some(TagAction::Remove(t)) => self.commit(host, &s, Change::RemoveTag(t)),
            Some(TagAction::SetHead(t)) => {
                if let Some(head) = s.preview.clone() {
                    host.set_tag_head(&t, head);
                }
            }
            None => {}
        }
        ui.horizontal(|ui| {
            let r = ui.add(
                egui::TextEdit::singleline(&mut self.new_tag)
                    .hint_text("Add tags (comma separated)")
                    .desired_width(200.0),
            );
            let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if (enter || ui.button("Add").clicked()) && !self.new_tag.trim().is_empty() {
                let tags = split_tags(&self.new_tag);
                self.new_tag.clear();
                self.commit(host, &s, Change::AddTags(tags));
            }
        });

        if s.is_material {
            ui.add_space(4.0);
            ui.label(RichText::new("Surface type").strong());
            let r = ui.add(
                egui::TextEdit::singleline(&mut self.surface)
                    .hint_text("e.g. Concrete, Bark")
                    .desired_width(f32::INFINITY),
            );
            if r.lost_focus()
                && item(host, &self.exp, &s.path)
                    .is_some_and(|i| matches!(i, Item::Material(m) if m.meta.surface_type != self.surface))
            {
                let v = self.surface.clone();
                self.commit(host, &s, Change::Surface(v));
            }
        }

        ui.add_space(4.0);
        section_title(ui, &pal, "Notes");
        let r = ui.add(egui::TextEdit::multiline(&mut self.notes).desired_rows(3).desired_width(f32::INFINITY));
        let saved_notes = match item(host, &self.exp, &s.path) {
            Some(Item::Material(m)) => m.meta.notes.clone(),
            Some(Item::Asset(a)) => a.meta.notes.clone(),
            None => String::new(),
        };
        if r.lost_focus() && saved_notes != self.notes {
            let v = self.notes.clone();
            self.commit(host, &s, Change::Notes(v));
        }

        if let Some(m) = &self.message {
            ui.colored_label(pal.danger, m);
        }
    }

    fn multi(&mut self, ui: &mut Ui, host: &mut Host) {
        let pal = host.palette;
        let paths = selection(host, &self.exp).to_vec();
        ui.label(RichText::new(format!("{} items selected", paths.len())).heading());
        ui.add_space(6.0);
        ui.label(RichText::new("Add tags to all").strong());
        let mut apply: Option<Change> = None;
        ui.horizontal(|ui| {
            let r = ui.add(egui::TextEdit::singleline(&mut self.bulk_tag).hint_text("tag, tag…").desired_width(180.0));
            let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if (enter || ui.button("Add").clicked()) && !self.bulk_tag.trim().is_empty() {
                apply = Some(Change::AddTags(split_tags(&self.bulk_tag)));
                self.bulk_tag.clear();
            }
        });
        ui.horizontal(|ui| {
            if ui.button("★ Favorite all").clicked() {
                apply = Some(Change::Favorite(true));
            }
            if ui.button("☆ Unfavorite all").clicked() {
                apply = Some(Change::Favorite(false));
            }
        });
        if let Some(change) = apply {
            let mut errors = 0;
            for p in &paths {
                let Some(s) = Self::summary(host, &self.exp, p) else { continue };
                self.commit(
                    host,
                    &s,
                    match &change {
                        Change::AddTags(t) => Change::AddTags(t.clone()),
                        Change::Favorite(v) => Change::Favorite(*v),
                        _ => continue,
                    },
                );
                errors += self.message.is_some() as usize;
            }
            self.message = (errors > 0).then(|| format!("{errors} item(s) could not be saved"));
        }
        ui.add_space(6.0);
        for p in paths.iter().take(30) {
            ui.label(RichText::new(pyfs::file_name(p)).color(pal.weak).small());
        }
        if paths.len() > 30 {
            ui.label(RichText::new(format!("… and {} more", paths.len() - 30)).color(pal.weak).small());
        }
        if let Some(m) = &self.message {
            ui.colored_label(pal.danger, m);
        }
    }
}

impl Extension for Inspector {
    fn kind(&self) -> &'static str {
        "inspector"
    }

    fn title(&self, _host: &Host, _me: &str) -> String {
        "Inspector".into()
    }

    fn default_slot(&self) -> Slot {
        Slot::Right
    }

    fn on_event(&mut self, event: &Event, host: &mut Host, me: &str) {
        self.exp = host.explorer_for(me).map(str::to_string);
        let mine = |e: &String| self.exp.as_ref() == Some(e);
        let reload = match event {
            Event::SelectionChanged(e) | Event::ScanFinished(e) => mine(e),
            Event::MetadataEdited(_) | Event::TagsChanged | Event::WiringChanged => true,
            _ => false,
        };
        if reload {
            self.load(host);
        }
    }

    fn ui(&mut self, ui: &mut Ui, host: &mut Host, me: &str) {
        self.exp = host.explorer_for(me).map(str::to_string);
        if self.exp.is_none() {
            ui.label(
                RichText::new("Not wired to an Explorer — press Tab and connect an Explorer to this Inspector.")
                    .color(host.palette.weak),
            );
            return;
        }
        match selection(host, &self.exp).len() {
            0 => {
                ui.label(RichText::new("Select an item in the Explorer.").color(host.palette.weak));
            }
            1 => {
                let key = selection(host, &self.exp)[0].clone();
                match Self::summary(host, &self.exp, &key) {
                    Some(s) => self.single(ui, host, s),
                    None => {
                        ui.label(
                            RichText::new("The selected item is no longer in this folder.").color(host.palette.weak),
                        );
                    }
                }
            }
            _ => self.multi(ui, host),
        }
    }
}
