//! Inspector: large preview, facts, files and the metadata editor (favorite,
//! rating, tags, notes) for the selection of the Explorer wired into it.
//! Edits are written to the JSON sidecars immediately.

use std::fs;
use std::path::{Path, PathBuf};

use backpack_core::downscale;
use backpack_core::geo::{self, GeoInfo, SequenceInfo};
use backpack_core::map_detector;
use backpack_core::meta::{AssetMeta, MaterialMeta};
use backpack_core::resolution::detect_resolution_tag;
use backpack_core::{preview, pyfs};
use egui::epaint::RectShape;
use egui::{Align2, Color32, CornerRadius, Rect, RichText, Sense, Stroke, StrokeKind, Ui, pos2, vec2};

use crate::event::Event;
use crate::extension::{Extension, Slot};
use crate::host::{Host, Item};
use crate::icons::Icon;
use crate::theme;
use crate::thumbs::{LARGE_PX, Thumb};
use crate::util;
use crate::widgets::{
    Kind, Row, Tone, badge, button, caption, divider, empty_state, fact_row, list_row, menu, menu_item, section,
    skeleton, stars, tag_pill, text_field,
};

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
    Add(Vec<String>),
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

    /// The large preview: the image fitted (not cropped) into a rounded well
    /// as wide as the panel.
    fn preview_box(ui: &mut Ui, host: &mut Host, s: &Summary) {
        let pal = host.palette;
        let w = ui.available_width().max(120.0);
        let (rect, _) = ui.allocate_exact_size(vec2(w, (w * 0.78).round().min(420.0)), Sense::hover());
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 8.0, pal.inset);
        let thumb = match &s.preview {
            Some(src) => host.thumbs.get(src, s.cache.as_deref(), LARGE_PX),
            None => Thumb::Unavailable,
        };
        match thumb {
            Thumb::Ready(id, size, age) => {
                let a = egui::emath::easing::cubic_out((age / theme::BASE).clamp(0.0, 1.0));
                if a < 1.0 {
                    ui.ctx().request_repaint();
                }
                let r = util::fit_rect(size, rect.shrink(6.0));
                let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
                painter.add(RectShape::filled(r, 4.0, Color32::WHITE.gamma_multiply(a)).with_texture(id, uv));
            }
            Thumb::Pending => skeleton(&painter, &pal, rect, CornerRadius::same(8)),
            Thumb::Unavailable => {
                painter.text(
                    rect.center(),
                    Align2::CENTER_CENTER,
                    util::ext_label(&s.path),
                    theme::mono(26.0),
                    pal.faint,
                );
            }
        }
        painter.rect_stroke(rect, 8.0, Stroke::new(1.0, pal.border), StrokeKind::Inside);
    }

    fn single(&mut self, ui: &mut Ui, host: &mut Host, s: Summary) {
        let pal = host.palette;
        Self::preview_box(ui, host, &s);
        ui.add_space(8.0);
        ui.add(egui::Label::new(RichText::new(&s.name).font(theme::mono(14.0)).color(pal.text)).wrap());
        ui.add(egui::Label::new(RichText::new(&s.rel_path).font(theme::mono(10.5)).color(pal.faint)).truncate());
        ui.add_space(4.0);

        // What it is, at a glance.
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(5.0, 5.0);
            badge(ui, &pal, None, &s.kind, Tone::Neutral);
            if let Some(r) = detect_resolution_tag(&pyfs::file_name(&s.path)) {
                badge(ui, &pal, None, &r, Tone::Neutral);
            }
            match &s.missing {
                Some(missing) => {
                    badge(ui, &pal, Some(Icon::Alert), &format!("Missing {}", missing.join(", ")), Tone::Warn)
                        .on_hover_text("Incomplete PBR set");
                }
                None if s.kind == "Material" => {
                    badge(ui, &pal, Some(Icon::Check), "PBR set complete", Tone::Ok);
                }
                None => {}
            }
        });
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(5.0, 5.0);
            if button(ui, &pal, Kind::Primary, Some(Icon::Open), "Open").clicked() {
                util::open_path(&s.path);
            }
            if button(ui, &pal, Kind::Outline, Some(Icon::Folder), "Reveal")
                .on_hover_text("Show in File Explorer")
                .clicked()
            {
                util::reveal(&s.path);
            }
            if button(ui, &pal, Kind::Outline, Some(Icon::Copy), "Copy path").clicked() {
                ui.ctx().copy_text(s.path.display().to_string());
            }
            if s.is_material
                && button(ui, &pal, Kind::Outline, Some(Icon::Globe), "3D View")
                    .on_hover_text("Show the material on a lit sphere")
                    .clicked()
            {
                host.emit(Event::FocusExtension("viewer3d"));
            }
        });
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            let fav = s.favorite;
            if button(ui, &pal, Kind::Ghost, None, if fav { "★  Favorite" } else { "☆  Favorite" }).clicked() {
                self.commit(host, &s, Change::Favorite(!fav));
            }
            ui.add_space(4.0);
            if let Some(r) = stars(ui, &pal, s.rating) {
                self.commit(host, &s, Change::Rating(r));
            }
        });
        ui.spacing_mut().item_spacing.y = 0.0;
        divider(ui, &pal);

        section(ui, &pal, "details", Icon::Info, "Details", None, true, |ui| {
            fact_row(ui, &pal, "Type", &s.kind);
            if !s.sub_type.is_empty() {
                let map = map_detector::label_for(&s.sub_type).map(String::from).unwrap_or_else(|| s.sub_type.clone());
                fact_row(ui, &pal, "Map", &map);
            }
            if !s.source.is_empty() {
                fact_row(ui, &pal, if s.is_material { "Source" } else { "Material" }, &s.source);
            }
            if let Some(f) = &self.facts {
                fact_row(ui, &pal, "Size", &util::human_size(f.size));
                if let Some((w, h)) = f.dims {
                    fact_row(ui, &pal, "Pixels", &format!("{w} × {h}"));
                }
            }
            fact_row(ui, &pal, "Sidecar", if s.has_json { "yes" } else { "not yet — Refresh creates it" });
            if let Some((info, seq)) = self.facts.as_ref().and_then(|f| f.geo.as_ref()) {
                fact_row(ui, &pal, "Cache", info.kind);
                if let Some(seq) = seq {
                    fact_row(ui, &pal, "Sequence", &seq.summary());
                }
                if let Some(n) = info.point_count {
                    let prims = info.prim_count.map(|p| format!(" · {p} prims")).unwrap_or_default();
                    fact_row(ui, &pal, "Points", &format!("{n}{prims}"));
                }
                if let Some(v) = info.voxel_count {
                    fact_row(ui, &pal, "Voxels", &v.to_string());
                }
                if !info.grid_names.is_empty() {
                    fact_row(ui, &pal, "Grids", &info.grid_names.join(", "));
                }
                if let Some(lib) = &info.vdb_lib_version {
                    fact_row(ui, &pal, "OpenVDB", &format!("{lib} (file v{})", info.vdb_file_version.unwrap_or(0)));
                }
                if !info.note.is_empty() {
                    ui.add_space(4.0);
                    ui.label(RichText::new(&info.note).size(11.5).color(pal.muted));
                }
            }
            ui.add_space(6.0);
        });

        if s.is_material {
            divider(ui, &pal);
            section(ui, &pal, "files", Icon::File, "Files", Some(s.maps.len()), true, |ui| {
                for (label, filename, path) in &s.maps {
                    let row = Row { label: filename, trailing: Some(label), indent: 22.0, ..Default::default() };
                    if list_row(ui, &pal, ("file", path), row).on_hover_text("Select this file").clicked()
                        && let Some(e) = &self.exp
                    {
                        host.set_selection(e, vec![path.clone()]);
                    }
                }
                ui.add_space(4.0);
            });
            if !self.resolutions.is_empty() {
                divider(ui, &pal);
                section(ui, &pal, "copies", Icon::Frame, "Resolution", None, true, |ui| {
                    ui.add_space(2.0);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        ui.add_space(8.0);
                        let idx = self.res_index.min(self.resolutions.len() - 1);
                        egui::ComboBox::from_id_salt("inspector-res")
                            .selected_text(&self.resolutions[idx])
                            .width(64.0)
                            .show_ui(ui, |ui| {
                                for (i, r) in self.resolutions.iter().enumerate() {
                                    ui.selectable_value(&mut self.res_index, i, r);
                                }
                            });
                        let current = self.resolutions[self.res_index.min(self.resolutions.len() - 1)].clone();
                        let half = downscale::half_resolution(&current);
                        let label = match half {
                            Some(t) => format!("Copy as {t}  ({current} → {t})"),
                            None => "Copy as half resolution".to_string(),
                        };
                        let can = half.is_some() && !host.job_running();
                        let r = ui
                            .add_enabled_ui(can, |ui| button(ui, &pal, Kind::Outline, Some(Icon::Copy), &label))
                            .inner
                            .on_hover_text("Write half-resolution copies of the maps next to the originals");
                        if r.clicked()
                            && let Some(t) = half
                        {
                            host.start_downscale(s.path.clone(), t);
                        }
                    });
                    ui.add_space(8.0);
                });
            }
        }
        divider(ui, &pal);

        let mut action: Option<TagAction> = None;
        section(ui, &pal, "tags", Icon::Tag, "Tags", Some(s.tags.len()), true, |ui| {
            ui.add_space(2.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(5.0, 5.0);
                for t in &s.tags {
                    let r = tag_pill(ui, &pal, t, host.tag_color(t))
                        .on_hover_text("Click to remove · right-click for more");
                    if r.clicked() {
                        action = Some(TagAction::Remove(t.clone()));
                    }
                    r.context_menu(|ui| {
                        menu(ui, 180.0);
                        if menu_item(ui, &pal, Icon::X, "Remove tag", false) {
                            action = Some(TagAction::Remove(t.clone()));
                        }
                        // The item becomes the tag's representative image.
                        let can_head = s.preview.is_some() && !host.job_running();
                        let head = ui
                            .add_enabled_ui(can_head, |ui| menu_item(ui, &pal, Icon::Image, "Set as tag head", false));
                        if head.inner {
                            action = Some(TagAction::SetHead(t.clone()));
                        }
                    });
                }
            });
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let width = (ui.available_width() - 64.0).max(80.0);
                let r = text_field(ui, &mut self.new_tag, "Add tags, comma separated", width);
                let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                let add = button(ui, &pal, Kind::Outline, None, "Add").clicked();
                if (enter || add) && !self.new_tag.trim().is_empty() {
                    action = Some(TagAction::Add(split_tags(&self.new_tag)));
                    self.new_tag.clear();
                }
            });
            ui.add_space(8.0);
        });
        match action {
            Some(TagAction::Remove(t)) => self.commit(host, &s, Change::RemoveTag(t)),
            Some(TagAction::Add(tags)) => self.commit(host, &s, Change::AddTags(tags)),
            Some(TagAction::SetHead(t)) => {
                if let Some(head) = s.preview.clone() {
                    host.set_tag_head(&t, head);
                }
            }
            None => {}
        }
        divider(ui, &pal);

        let mut edit: Option<Change> = None;
        section(ui, &pal, "notes", Icon::Note, "Notes", None, true, |ui| {
            ui.add_space(2.0);
            if s.is_material {
                caption(ui, &pal, "Surface type");
                ui.add_space(3.0);
                let r = text_field(ui, &mut self.surface, "e.g. Concrete, Bark", f32::INFINITY);
                if r.lost_focus()
                    && item(host, &self.exp, &s.path)
                        .is_some_and(|i| matches!(i, Item::Material(m) if m.meta.surface_type != self.surface))
                {
                    edit = Some(Change::Surface(self.surface.clone()));
                }
                ui.add_space(8.0);
            }
            let r = ui.add(
                egui::TextEdit::multiline(&mut self.notes)
                    .hint_text("Anything worth remembering about this item")
                    .desired_rows(3)
                    .desired_width(f32::INFINITY)
                    .margin(egui::Margin::symmetric(8, 6)),
            );
            let saved = match item(host, &self.exp, &s.path) {
                Some(Item::Material(m)) => m.meta.notes.clone(),
                Some(Item::Asset(a)) => a.meta.notes.clone(),
                None => String::new(),
            };
            if r.lost_focus() && saved != self.notes {
                edit = Some(Change::Notes(self.notes.clone()));
            }
            ui.add_space(6.0);
        });
        if let Some(change) = edit {
            self.commit(host, &s, change);
        }

        if let Some(m) = &self.message {
            ui.add_space(6.0);
            ui.label(RichText::new(m).color(pal.danger));
        }
    }

    fn multi(&mut self, ui: &mut Ui, host: &mut Host) {
        let pal = host.palette;
        let paths = selection(host, &self.exp).to_vec();
        ui.label(RichText::new(format!("{} items selected", paths.len())).font(theme::serif(18.0)).color(pal.text));
        ui.add_space(8.0);
        caption(ui, &pal, "Add tags to all");
        ui.add_space(3.0);
        let mut apply: Option<Change> = None;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let width = (ui.available_width() - 64.0).max(80.0);
            let r = text_field(ui, &mut self.bulk_tag, "tag, tag…", width);
            let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            let add = button(ui, &pal, Kind::Outline, None, "Add").clicked();
            if (enter || add) && !self.bulk_tag.trim().is_empty() {
                apply = Some(Change::AddTags(split_tags(&self.bulk_tag)));
                self.bulk_tag.clear();
            }
        });
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 5.0;
            if button(ui, &pal, Kind::Outline, None, "★  Favorite all").clicked() {
                apply = Some(Change::Favorite(true));
            }
            if button(ui, &pal, Kind::Ghost, None, "☆  Unfavorite all").clicked() {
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
        divider(ui, &pal);
        for p in paths.iter().take(30) {
            ui.add(
                egui::Label::new(RichText::new(pyfs::file_name(p)).font(theme::mono(11.0)).color(pal.muted)).truncate(),
            );
        }
        if paths.len() > 30 {
            ui.label(RichText::new(format!("… and {} more", paths.len() - 30)).size(11.5).color(pal.faint));
        }
        if let Some(m) = &self.message {
            ui.add_space(6.0);
            ui.label(RichText::new(m).color(pal.danger));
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
        let pal = host.palette;
        self.exp = host.explorer_for(me).map(str::to_string);
        if self.exp.is_none() {
            empty_state(ui, &pal, Icon::Link, "Not connected", "Press Tab and wire an Explorer into this Inspector.");
            return;
        }
        match selection(host, &self.exp).len() {
            0 => empty_state(ui, &pal, Icon::Info, "Nothing selected", "Select an item in the Explorer to inspect it."),
            1 => {
                let key = selection(host, &self.exp)[0].clone();
                match Self::summary(host, &self.exp, &key) {
                    Some(s) => self.single(ui, host, s),
                    None => empty_state(ui, &pal, Icon::Info, "Gone", "The selected item is no longer in this folder."),
                }
            }
            _ => self.multi(ui, host),
        }
    }
}
