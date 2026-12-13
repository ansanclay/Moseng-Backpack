//! Project Browser (after Prism Pipeline's): the open project as shots and
//! assets, the versions of their scene files, and the products (caches)
//! and media (renders) the scenes write.
//!
//! * **Scenes** — shots and assets on the left; on the right every scene
//!   file of the one picked, grouped by file with all its versions (comment,
//!   who, when, formats). Double-click opens a version; *Save next version*
//!   copies the latest to `v+1` with a comment.
//! * **Products** — caches and exports by name, with their versions (and
//!   a wedge's values); *Clean up* moves all but the latest versions to the
//!   Recycle Bin.
//! * **Media** — renders and movies; picking one sends it to the Media
//!   Player wired to this panel (`media` port).
//!
//! The project is read by `host.pipe` on a worker thread; this panel only
//! draws the last scan and asks for a new one after changing the disk.

use std::path::{Path, PathBuf};

use backpack_core::houdini::{self, Context};
use backpack_core::pipeline::{
    self, EntityInfo, EntityKind, Output, OutputKind, OutputVersion, SceneGroup, VersionInfo, scenes,
};
use backpack_core::pyfs;
use egui::{Align2, CornerRadius, FontId, Id, Rect, RichText, Sense, Stroke, Ui, UiBuilder, pos2, vec2};

use crate::event::Event;
use crate::extension::{Extension, Slot};
use crate::host::Host;
use crate::hou::{After, Dcc};
use crate::icons::{self, Icon};
use crate::pipe::Pick;
use crate::platform;
use crate::theme::{self, mix};
use crate::util;
use crate::widgets::{
    Kind, Row, Seg, Tone, badge, button, caption, card_image, divider, empty_state, fact_row, fade, list_row, menu,
    menu_item, modal, modal_title, search_field, section, segmented, text_field,
};

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Tab {
    #[default]
    Scenes,
    Products,
    Media,
}

/// What a comment dialog is for.
#[derive(Clone)]
enum CommentFor {
    /// Copy `from` to the group's next version.
    NextVersion { dir: PathBuf, group: String, from: String },
    /// Change a version's comment.
    Edit { dir: PathBuf, group: String, label: String },
}

enum Dialog {
    Comment {
        title: String,
        text: String,
        for_: CommentFor,
    },
    NewEntity {
        kind: EntityKind,
        name: String,
        start: i64,
        end: i64,
        description: String,
    },
    Settings(Draft),
    /// Old versions of the picked product (or of every product) to the
    /// Recycle Bin, the latest `keep` left.
    Cleanup {
        all: bool,
        keep: usize,
    },
}

/// The versions Clean up removes from `products`: all but the latest
/// `keep` with a version label (unversioned files are never touched).
fn old_versions<'a>(products: &[&'a Output], keep: usize) -> Vec<(&'a Output, Vec<&'a OutputVersion>)> {
    products
        .iter()
        .map(|o| (*o, o.versions.iter().filter(|v| !v.label.is_empty()).skip(keep.max(1)).collect::<Vec<_>>()))
        .filter(|(_, old)| !old.is_empty())
        .collect()
}

/// `size 3, seed 11`
fn wedge_summary(v: &OutputVersion) -> Option<String> {
    let w = v.wedge.as_ref().filter(|w| !w.values.is_empty())?;
    Some(w.values.iter().map(|(k, v)| format!("{k} {v}")).collect::<Vec<_>>().join(", "))
}

/// The pipeline settings as edited in the dialog.
#[derive(Clone, Default)]
struct Draft {
    scenes: String,
    assets: String,
    caches: String,
    renders: String,
    references: String,
    departments: String,
    pattern: String,
    fps: f64,
    width: u32,
    height: u32,
    start: i64,
    end: i64,
}

fn join(list: &[String]) -> String {
    list.join(", ")
}

fn split(text: &str) -> Vec<String> {
    text.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect()
}

#[derive(Default)]
pub struct ProjectBrowser {
    tab: Tab,
    search: String,
    entity: Option<(EntityKind, String)>,
    /// (scene folder, group, version label)
    version: Option<(PathBuf, String, String)>,
    /// (kind, location, name)
    output: Option<(OutputKind, String, String)>,
    output_version: usize,
    dialog: Option<Dialog>,
}

fn dcc_icon(dcc: &str) -> Icon {
    match dcc {
        "houdini" | "blender" => Icon::Cube,
        "nuke" | "aftereffects" => Icon::Layers,
        _ => Icon::File,
    }
}

fn when(info: Option<&VersionInfo>, modified: f64) -> String {
    platform::local_datetime(info.map_or(modified, |i| if i.time > 0.0 { i.time } else { modified }))
}

impl ProjectBrowser {
    fn matches(&self, text: &str) -> bool {
        let q = self.search.trim().to_lowercase();
        q.is_empty() || text.to_lowercase().contains(&q)
    }

    // ── Scenes ──────────────────────────────────────────────────────────────

    fn entities(&mut self, ui: &mut Ui, host: &mut Host, me: &str) {
        let pal = host.palette;
        let Some(scan) = host.pipe.scan.clone() else { return };
        let (filter, now) = (host.pipe.filter.clone(), crate::pipe::now());
        let filtering = filter.active() > 0;
        ui.spacing_mut().item_spacing.y = 0.0;
        for (kind, title, icon) in [(EntityKind::Shot, "Shots", Icon::Film), (EntityKind::Asset, "Assets", Icon::Cube)]
        {
            let shown = |name: &str| scan.scenes_of(kind, name).filter(|g| filter.group(g, now)).count();
            let list: Vec<_> = scan
                .entities
                .iter()
                .filter(|e| e.kind == kind && self.matches(&e.name) && (!filtering || shown(&e.name) > 0))
                .collect();
            section(ui, &pal, (me, title), icon, title, Some(list.len()), true, |ui| {
                for e in &list {
                    let n = shown(&e.name);
                    let count = n.to_string();
                    let on = self.entity.as_ref() == Some(&(kind, e.name.clone()));
                    let row = Row {
                        label: &e.name,
                        trailing: (n > 0).then_some(count.as_str()),
                        selected: on,
                        indent: 22.0,
                        tint: (!e.exists).then_some(pal.faint),
                        ..Default::default()
                    };
                    let r = list_row(ui, &pal, (title, &e.name), row);
                    let r =
                        if e.exists { r } else { r.on_hover_text("Only in the pipeline settings — no folder yet") };
                    if r.clicked() {
                        self.entity = Some((kind, e.name.clone()));
                        self.version = None;
                    }
                    let dir = e.dir.clone();
                    r.context_menu(|ui| {
                        menu(ui, 180.0);
                        if menu_item(ui, &pal, Icon::Folder, "Show in File Explorer", false) {
                            util::reveal(&dir);
                        }
                    });
                }
                ui.add_space(2.0);
                ui.horizontal(|ui| {
                    ui.add_space(18.0);
                    let label = if kind == EntityKind::Shot { "New shot" } else { "New asset" };
                    if button(ui, &pal, Kind::Ghost, Some(Icon::Plus), label).clicked() {
                        let (start, end) = host.pipe.cfg.frame_range;
                        self.dialog = Some(Dialog::NewEntity {
                            kind,
                            name: String::new(),
                            start,
                            end,
                            description: String::new(),
                        });
                    }
                });
                ui.add_space(6.0);
            });
            divider(ui, &pal);
        }
    }

    fn scene_groups(&mut self, ui: &mut Ui, host: &mut Host, me: &str) {
        let pal = host.palette;
        let Some(scan) = host.pipe.scan.clone() else { return };
        let Some((kind, name)) = self.entity.clone() else {
            empty_state(
                ui,
                &pal,
                Icon::Film,
                "Pick a shot or an asset",
                "Its scene files and their versions show here.",
            );
            return;
        };
        let Some(entity) = scan.entities.iter().find(|e| e.kind == kind && e.name == name) else {
            // Just made, and the new scan is not in yet.
            if !host.pipe.scanning {
                self.entity = None;
            }
            return;
        };
        // Header: what it is, and where.
        ui.horizontal(|ui| {
            ui.label(RichText::new(&entity.name).font(theme::serif(18.0)).color(pal.text));
            ui.add_space(4.0);
            let what = if kind == EntityKind::Shot { "Shot" } else { "Asset" };
            badge(ui, &pal, None, what, Tone::Neutral);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                if button(ui, &pal, Kind::Ghost, Some(Icon::Folder), "Open folder").clicked() {
                    util::reveal(&entity.dir);
                }
                if button(ui, &pal, Kind::Outline, Some(Icon::Plus), "New scene from file…")
                    .on_hover_text("Copy a scene file in as the first version of a new scene here")
                    .clicked()
                {
                    self.new_scene_from_file(host, &scan.name, &entity.dir, &entity.name);
                }
            });
        });
        let mut facts = Vec::new();
        if let Some((a, b)) = entity.info.range {
            facts.push(format!("{a}–{b}  ({} frames)", b - a + 1));
        }
        facts.push(format!("{} fps", host.pipe.cfg.fps));
        let rel = pyfs::strip_prefix_ci(&entity.dir, &scan.root).map(|r| pyfs::norm_str(&r)).unwrap_or_default();
        facts.push(rel);
        ui.label(RichText::new(facts.join("   ·   ")).font(theme::mono(11.0)).color(pal.muted));
        if !entity.info.description.is_empty() {
            ui.label(RichText::new(&entity.info.description).color(pal.text_2));
        }
        ui.add_space(8.0);

        let (filter, now) = (host.pipe.filter.clone(), crate::pipe::now());
        let groups: Vec<&SceneGroup> =
            scan.scenes_of(kind, &name).filter(|g| self.matches(&g.title()) && filter.group(g, now)).collect();
        if groups.is_empty() && filter.active() > 0 {
            empty_state(
                ui,
                &pal,
                Icon::Search,
                "Nothing matches the filter",
                "Change or clear it in the Filter panel.",
            );
            return;
        }
        if groups.is_empty() {
            empty_state(
                ui,
                &pal,
                Icon::File,
                "No scene files yet",
                "Save one from your app into this folder, or bring one in with “New scene from file…”.",
            );
            return;
        }
        ui.spacing_mut().item_spacing.y = 0.0;
        for g in groups {
            let title = g.title();
            section(ui, &pal, (me, &g.dir, &g.group), dcc_icon(g.dcc), &title, Some(g.versions.len()), true, |ui| {
                ui.horizontal(|ui| {
                    ui.add_space(30.0);
                    let mut where_ = vec![scenes::dcc_name(g.dcc).to_string()];
                    if !g.task.is_empty() {
                        where_.push(g.task.clone());
                    }
                    if !g.department.is_empty() {
                        where_.push(g.department.clone());
                    }
                    ui.label(RichText::new(where_.join("  ·  ")).size(11.5).color(pal.muted));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if button(ui, &pal, Kind::Ghost, Some(Icon::Plus), "Save next version…")
                            .on_hover_text("Copy the latest version to the next one, with a comment")
                            .clicked()
                        {
                            self.dialog = Some(Dialog::Comment {
                                title: format!(
                                    "{} → {}",
                                    g.latest().label,
                                    scenes::version_label_of(&g.next_version_path())
                                ),
                                text: String::new(),
                                for_: CommentFor::NextVersion {
                                    dir: g.dir.clone(),
                                    group: g.group.clone(),
                                    from: g.latest().label.clone(),
                                },
                            });
                        }
                    });
                });
                ui.add_space(2.0);
                for (i, v) in g.versions.iter().enumerate().filter(|(_, v)| filter.version(v, now)) {
                    self.version_row(ui, host, g, v, i == 0);
                }
                ui.add_space(8.0);
            });
            divider(ui, &pal);
        }
    }

    fn version_row(&mut self, ui: &mut Ui, host: &mut Host, g: &SceneGroup, v: &pipeline::SceneVersion, latest: bool) {
        let pal = host.palette;
        let key = (g.dir.clone(), g.group.clone(), v.label.clone());
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 44.0), Sense::hover());
        let id = Id::new(("scene-version", &key));
        let resp = ui.interact(rect, id, Sense::click());
        let ctx = ui.ctx().clone();
        let selected = self.version.as_ref() == Some(&key);
        let h = fade(&ctx, id.with("h"), resp.hovered());
        let s = fade(&ctx, id.with("s"), selected);
        let painter = ui.painter_at(rect);
        let fill = rect.shrink2(vec2(0.0, 1.0));
        if h > 0.0 && s < 1.0 {
            painter.rect_filled(fill, theme::RADIUS_SM, pal.hover.gamma_multiply(h * (1.0 - s)));
        }
        if s > 0.0 {
            painter.rect_filled(fill, theme::RADIUS_SM, pal.selected.gamma_multiply(s));
        }
        // The version, as a chip.
        let label = if v.label.is_empty() { "—".to_string() } else { v.label.clone() };
        let chip_g = painter.layout_no_wrap(label, theme::mono(11.5), pal.text);
        let chip = Rect::from_min_size(pos2(rect.left() + 30.0, rect.top() + 7.0), chip_g.size() + vec2(12.0, 6.0));
        painter.rect_filled(chip, 5.0, if latest { mix(pal.card, pal.ok, 0.18) } else { pal.inset });
        painter.rect_stroke(
            chip,
            5.0,
            Stroke::new(1.0, if latest { mix(pal.card, pal.ok, 0.5) } else { pal.border }),
            egui::StrokeKind::Inside,
        );
        painter.galley(chip.min + vec2(6.0, 3.0), chip_g, pal.text);
        let x = chip.right() + 10.0;
        let right = rect.right() - 10.0;
        let info = v.info.as_ref();
        let comment = info.map(|i| i.comment.as_str()).filter(|c| !c.is_empty()).unwrap_or("No comment");
        let ink =
            if info.is_some_and(|i| !i.comment.is_empty()) { mix(pal.text_2, pal.text, h.max(s)) } else { pal.faint };
        painter.galley(
            pos2(x, rect.top() + 8.0),
            util::truncated(&painter, comment, FontId::proportional(13.0), ink, (right - x).max(0.0)),
            ink,
        );
        let exts: Vec<String> = v.files.iter().map(|f| pyfs::ext_lower(f)).collect();
        let mut meta = Vec::new();
        if let Some(u) = info.map(|i| i.user.as_str()).filter(|u| !u.is_empty()) {
            meta.push(u.to_string());
        }
        meta.push(when(info, v.modified));
        meta.push(exts.join(" "));
        meta.push(util::human_size(v.size));
        if let Some(f) = info.map(|i| i.from.as_str()).filter(|f| !f.is_empty()) {
            meta.push(format!("from {f}"));
        }
        let meta = meta.join("  ·  ");
        painter.galley(
            pos2(x, rect.top() + 26.0),
            util::truncated(&painter, &meta, FontId::proportional(11.0), pal.muted, (right - x).max(0.0)),
            pal.muted,
        );

        if resp.clicked() {
            self.version = Some(key.clone());
        }
        if resp.double_clicked() {
            util::open_path(v.path());
        }
        let path = v.path().to_path_buf();
        let files = v.files.clone();
        let resp = resp.on_hover_text(path.display().to_string());
        resp.context_menu(|ui| {
            menu(ui, 220.0);
            if menu_item(ui, &pal, Icon::Open, "Open", false) {
                util::open_path(&path);
            }
            for dcc in [Dcc::Houdini, Dcc::Blender] {
                if g.dcc == dcc.kind()
                    && host.link(dcc).online()
                    && menu_item(ui, &pal, Icon::Send, &format!("Open in {}", dcc.label()), false)
                {
                    let payload = houdini::open_scene_payload(&houdini::houdini_path(&path));
                    host.link_mut(dcc).send(
                        format!("Opening {}", pyfs::file_name(&path)),
                        payload,
                        After::Nothing,
                        &ui.ctx().clone(),
                    );
                }
            }
            for other in files.iter().skip(1) {
                if menu_item(ui, &pal, Icon::Open, &format!("Open the {} file", pyfs::ext_lower(other)), false) {
                    util::open_path(other);
                }
            }
            divider(ui, &pal);
            if menu_item(ui, &pal, Icon::Plus, "Copy as next version…", false) {
                self.dialog = Some(Dialog::Comment {
                    title: format!("{} → {}", key.2, scenes::version_label_of(&g.next_version_path())),
                    text: String::new(),
                    for_: CommentFor::NextVersion { dir: key.0.clone(), group: key.1.clone(), from: key.2.clone() },
                });
            }
            if menu_item(ui, &pal, Icon::Note, "Edit comment…", false) {
                self.dialog = Some(Dialog::Comment {
                    title: format!("Comment for {}", if key.2.is_empty() { "this file" } else { &key.2 }),
                    text: v.info.as_ref().map(|i| i.comment.clone()).unwrap_or_default(),
                    for_: CommentFor::Edit { dir: key.0.clone(), group: key.1.clone(), label: key.2.clone() },
                });
            }
            divider(ui, &pal);
            if menu_item(ui, &pal, Icon::Folder, "Show in File Explorer", false) {
                util::reveal(&path);
            }
            if menu_item(ui, &pal, Icon::Copy, "Copy path", false) {
                ui.ctx().copy_text(path.display().to_string());
            }
        });
    }

    /// Bring a scene file in as `v001` of a new scene of `entity`.
    fn new_scene_from_file(&mut self, host: &mut Host, project_name: &str, entity_dir: &Path, entity: &str) {
        let Some(src) = rfd::FileDialog::new().set_title("Scene file to bring in").pick_file() else { return };
        let ext = pipeline::names::full_ext(&pyfs::file_name(&src));
        let Some(dcc) = scenes::dcc_of(&ext) else {
            host.notify(format!("{} is not a scene file this pipeline knows", pyfs::file_name(&src)));
            return;
        };
        let Some(dest) = scenes::new_scene_path(&host.pipe.cfg, project_name, entity_dir, entity, "", dcc) else {
            return;
        };
        let dest = dest.with_file_name(format!("{}{ext}", pyfs::stem_of(&pyfs::file_name(&dest))));
        let dest = if dest.exists() {
            // A scene of that name exists: take the next free version.
            let mut d = dest;
            while d.exists() {
                let name = pyfs::file_name(&d);
                let e = pipeline::names::full_ext(&name);
                let next = pipeline::names::parse_version(&name[..name.len() - e.len()]).map(|v| v.next_stem());
                let Some(next) = next else { break };
                d = d.with_file_name(format!("{next}{e}"));
            }
            d
        } else {
            dest
        };
        let result =
            std::fs::create_dir_all(dest.parent().unwrap_or(entity_dir)).and_then(|_| std::fs::copy(&src, &dest));
        match result {
            Ok(_) => {
                let info = VersionInfo {
                    comment: format!("Brought in from {}", pyfs::file_name(&src)),
                    user: scenes::user_name(),
                    time: scenes::now(),
                    from: String::new(),
                };
                if let (Some(project), Some(dir)) = (host.pipe.project.clone(), dest.parent()) {
                    let _ = scenes::save_info(
                        &project,
                        dir,
                        &scenes::group_of(&dest),
                        &scenes::version_label_of(&dest),
                        info,
                    );
                }
                host.notify(format!("Created {}", pyfs::file_name(&dest)));
                host.pipe.rescan(&host.ctx.clone());
            }
            Err(e) => host.notify(format!("Could not copy the scene: {e}")),
        }
    }

    // ── Products & media ────────────────────────────────────────────────────

    fn outputs_list(&mut self, ui: &mut Ui, host: &mut Host, me: &str, kind: OutputKind) {
        let pal = host.palette;
        let Some(scan) = host.pipe.scan.clone() else { return };
        let list: &[Output] = if kind == OutputKind::Product { &scan.products } else { &scan.media };
        let (filter, now) = (host.pipe.filter.clone(), crate::pipe::now());
        let shown: Vec<&Output> = list
            .iter()
            .filter(|o| (self.matches(&o.name) || self.matches(&o.location)) && filter.output(o, now))
            .collect();
        if shown.is_empty() && filter.within_days.is_some() {
            empty_state(
                ui,
                &pal,
                Icon::Search,
                "Nothing changed lately",
                "Change or clear the time in the Filter panel.",
            );
            return;
        }
        if shown.is_empty() {
            let (title, body) = if kind == OutputKind::Product {
                (
                    "No caches found",
                    "Caches and exports are read from the folders given the “caches” role in Pipeline settings.",
                )
            } else {
                (
                    "No renders found",
                    "Renders and movies are read from the folders given the “renders” role in Pipeline settings.",
                )
            };
            empty_state(ui, &pal, Icon::Search, title, body);
            return;
        }
        ui.spacing_mut().item_spacing.y = 0.0;
        let row_h = if kind == OutputKind::Media { 56.0 } else { 44.0 };
        for o in shown {
            let key = (kind, o.location.clone(), o.name.clone());
            let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), row_h), Sense::hover());
            let id = Id::new(("output", me, &key));
            let resp = ui.interact(rect, id, Sense::click());
            let selected = self.output.as_ref() == Some(&key);
            let h = fade(ui.ctx(), id.with("h"), resp.hovered());
            let s = fade(ui.ctx(), id.with("s"), selected);
            let painter = ui.painter_at(rect);
            let fill = rect.shrink2(vec2(0.0, 1.0));
            if h > 0.0 && s < 1.0 {
                painter.rect_filled(fill, theme::RADIUS_SM, pal.hover.gamma_multiply(h * (1.0 - s)));
            }
            if s > 0.0 {
                painter.rect_filled(fill, theme::RADIUS_SM, pal.selected.gamma_multiply(s));
            }
            let latest = o.latest();
            let set = &latest.layers[0].1;
            let mut x = rect.left() + 8.0;
            if kind == OutputKind::Media {
                let thumb = Rect::from_min_size(pos2(x, rect.top() + 6.0), vec2(78.0, row_h - 12.0));
                let frame = set.frames.get(set.frames.len() / 2).map_or_else(|| set.first(), |f| set.path_of(*f));
                let movie = outputs_is_video(&set.ext);
                let src = (!movie).then_some(frame.as_path());
                card_image(
                    &painter,
                    &pal,
                    &mut host.thumbs,
                    thumb,
                    CornerRadius::same(5),
                    src,
                    None,
                    if movie { "MOVIE" } else { "" },
                );
                x = thumb.right() + 10.0;
            } else {
                icons::paint(&painter, Icon::Layers, pos2(x + 7.0, rect.center().y), 14.0, pal.muted);
                x += 22.0;
            }
            let right = rect.right() - 8.0;
            let ink = mix(pal.text_2, pal.text, h.max(s));
            painter.galley(
                pos2(x, rect.center().y - 16.0),
                util::truncated(&painter, &o.name, theme::mono(12.0), ink, (right - x - 60.0).max(0.0)),
                ink,
            );
            let mut meta = vec![o.format()];
            if let Some((a, b)) = set.range() {
                meta.push(format!("{a}–{b}"));
            }
            meta.extend(wedge_summary(latest));
            meta.push(o.location.clone());
            let room = if o.versions.len() > 1 { 70.0 } else { 0.0 };
            painter.galley(
                pos2(x, rect.center().y + 3.0),
                util::truncated(
                    &painter,
                    &meta.join("  ·  "),
                    FontId::proportional(11.0),
                    pal.muted,
                    (right - x - room).max(0.0),
                ),
                pal.muted,
            );
            if !latest.label.is_empty() {
                painter.text(
                    pos2(right, rect.center().y - 9.0),
                    Align2::RIGHT_CENTER,
                    &latest.label,
                    theme::mono(11.0),
                    pal.text_2,
                );
            }
            if o.versions.len() > 1 {
                let n = util::plural(o.versions.len(), "version", "versions");
                painter.text(
                    pos2(right, rect.center().y + 9.0),
                    Align2::RIGHT_CENTER,
                    n,
                    FontId::proportional(10.5),
                    pal.faint,
                );
            }
            if resp.clicked() || resp.double_clicked() {
                self.output = Some(key.clone());
                self.output_version = 0;
                if kind == OutputKind::Media {
                    self.pick(host, me, o, 0, resp.double_clicked());
                }
            }
            let dir = set.dir.clone();
            let versioned = o.versions.iter().filter(|v| !v.label.is_empty()).count();
            resp.on_hover_text(set.first().display().to_string()).context_menu(|ui| {
                menu(ui, 200.0);
                if menu_item(ui, &pal, Icon::Folder, "Show in File Explorer", false) {
                    util::reveal(&dir);
                }
                if kind == OutputKind::Product
                    && versioned > 1
                    && menu_item(ui, &pal, Icon::Trash, "Clean up old versions…", false)
                {
                    self.output = Some(key.clone());
                    self.output_version = 0;
                    self.dialog = Some(Dialog::Cleanup { all: false, keep: 2 });
                }
            });
        }
    }

    /// Send a render version to the players wired to this browser.
    fn pick(&mut self, host: &mut Host, me: &str, output: &Output, version: usize, focus: bool) {
        host.pipe.picks.insert(me.to_string(), Pick { output: output.clone(), version, layer: 0 });
        host.emit(Event::MediaPicked(me.to_string()));
        if focus {
            host.emit(Event::FocusExtension("player"));
        }
    }

    fn output_details(&mut self, ui: &mut Ui, host: &mut Host, me: &str, kind: OutputKind) {
        let pal = host.palette;
        let Some(scan) = host.pipe.scan.clone() else { return };
        let list: &[Output] = if kind == OutputKind::Product { &scan.products } else { &scan.media };
        let Some((_, loc, name)) = self.output.clone().filter(|o| o.0 == kind) else {
            let hint = if kind == OutputKind::Product {
                "Pick a cache to see its versions."
            } else {
                "Pick a render to see its versions and layers."
            };
            empty_state(ui, &pal, Icon::Info, "Nothing picked", hint);
            return;
        };
        let Some(o) = list.iter().find(|o| o.location == loc && o.name == name) else {
            if !host.pipe.scanning {
                self.output = None;
            }
            return;
        };
        ui.label(RichText::new(&o.name).font(theme::mono(15.0)).color(pal.text));
        ui.label(RichText::new(&o.location).font(theme::mono(10.5)).color(pal.faint));
        if kind == OutputKind::Product {
            let total: u64 = o.versions.iter().map(|v| v.size).sum();
            let n = util::plural(o.versions.len(), "version", "versions");
            ui.label(RichText::new(format!("{n}  ·  {}", util::human_size(total))).size(11.5).color(pal.muted));
        }
        ui.add_space(6.0);
        self.output_version = self.output_version.min(o.versions.len() - 1);
        let v = &o.versions[self.output_version];
        let set = &v.layers[0].1;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(5.0, 5.0);
            if kind == OutputKind::Media && button(ui, &pal, Kind::Primary, Some(Icon::Play), "Play").clicked() {
                self.pick(host, me, o, self.output_version, true);
            }
            if button(ui, &pal, Kind::Outline, Some(Icon::Folder), "Reveal").clicked() {
                util::reveal(&set.first());
            }
            if button(ui, &pal, Kind::Outline, Some(Icon::Copy), "Copy path")
                .on_hover_text("The path with the frame number as $F4, as Houdini reads it")
                .clicked()
            {
                ui.ctx().copy_text(pyfs::norm_str(&set.houdini_pattern()));
                host.notify("Path copied".to_string());
            }
            if kind == OutputKind::Product {
                for (dcc, label, context, tip) in [
                    (Dcc::Houdini, "Houdini", Context::Obj, "Import into /obj (File / Alembic / USD Import SOP)"),
                    (
                        Dcc::Houdini,
                        "Solaris",
                        Context::Stage,
                        "Import into /stage (Reference / Volume / SOP Create LOP)",
                    ),
                    (
                        Dcc::Blender,
                        "Blender",
                        Context::Obj,
                        "Import into a new collection (Alembic, USD, VDB, OBJ, PLY, STL, FBX, glTF)",
                    ),
                ] {
                    let link = host.link(dcc);
                    let online = link.online() && link.session().is_some_and(|s| s.protocol >= 2);
                    let r =
                        ui.add_enabled_ui(online, |ui| button(ui, &pal, Kind::Outline, Some(Icon::Send), label)).inner;
                    let r = if online {
                        r.on_hover_text(tip)
                    } else if dcc == Dcc::Blender {
                        r.on_disabled_hover_text("Start Moseng's Hassan in Blender")
                    } else {
                        r.on_disabled_hover_text("Start Moseng's Hassan (protocol 2)")
                    };
                    if r.clicked() {
                        let path = pyfs::norm_str(&set.houdini_pattern());
                        let payload =
                            houdini::import_cache_payload(&path, &o.name, set.ext.trim_start_matches('.'), context);
                        let ctx = host.ctx.clone();
                        host.link_mut(dcc).send(format!("Importing {}", o.name), payload, After::Nothing, &ctx);
                    }
                }
                if o.versions.iter().filter(|v| !v.label.is_empty()).count() > 1
                    && button(ui, &pal, Kind::Ghost, Some(Icon::Trash), "Clean up…")
                        .on_hover_text("Move all but the latest versions to the Recycle Bin")
                        .clicked()
                {
                    self.dialog = Some(Dialog::Cleanup { all: false, keep: 2 });
                }
            }
        });
        ui.add_space(8.0);
        ui.spacing_mut().item_spacing.y = 0.0;
        caption(ui, &pal, "Versions");
        ui.add_space(4.0);
        for (i, ver) in o.versions.iter().enumerate() {
            let frames: usize = ver.layers.iter().map(|l| l.1.frames.len().max(1)).sum();
            let label = if ver.label.is_empty() { "—".to_string() } else { ver.label.clone() };
            let info = format!(
                "{}  ·  {}  ·  {}",
                util::plural(frames, "file", "files"),
                util::human_size(ver.size),
                platform::local_datetime(ver.modified)
            );
            let row = Row {
                icon: Some(Icon::Clock),
                label: &label,
                trailing: Some(&info),
                selected: i == self.output_version,
                ..Default::default()
            };
            let r = list_row(ui, &pal, ("out-version", i), row);
            if r.clicked() {
                self.output_version = i;
                if kind == OutputKind::Media {
                    self.pick(host, me, o, i, false);
                }
            }
            if r.double_clicked() && kind == OutputKind::Media {
                self.pick(host, me, o, i, true);
            }
        }
        if let Some(w) = &v.wedge {
            ui.add_space(10.0);
            let title = if w.count > 0 {
                format!("Wedge w{:02} of {}", w.index, w.count)
            } else {
                format!("Wedge w{:02}", w.index)
            };
            caption(ui, &pal, &title);
            ui.add_space(4.0);
            for (name, value) in &w.values {
                fact_row(ui, &pal, name, value);
            }
        }
        ui.add_space(10.0);
        caption(ui, &pal, if kind == OutputKind::Media { "Layers" } else { "Files" });
        ui.add_space(4.0);
        for (layer, set) in &v.layers {
            fact_row(ui, &pal, layer, &set.pattern());
            if let Some((a, b)) = set.range() {
                fact_row(ui, &pal, "", &format!("{a}–{b}  ·  {} frames", set.frames.len()));
            }
        }
    }

    // ── Dialogs ─────────────────────────────────────────────────────────────

    fn dialogs(&mut self, ui: &Ui, host: &mut Host) {
        let Some(dialog) = &mut self.dialog else { return };
        let pal = host.palette;
        let ctx = ui.ctx().clone();
        let mut close = false;
        let mut done: Option<Result<String, String>> = None;
        let picked = self.output.clone();
        match dialog {
            Dialog::Cleanup { all, keep } => {
                let scan = host.pipe.scan.clone();
                let products: Vec<&Output> = scan.as_deref().map_or_else(Vec::new, |s| {
                    s.products
                        .iter()
                        .filter(|o| {
                            *all || picked
                                .as_ref()
                                .is_some_and(|(k, l, n)| *k == OutputKind::Product && *l == o.location && *n == o.name)
                        })
                        .collect()
                });
                let old = old_versions(&products, *keep);
                let count: usize = old.iter().map(|(_, v)| v.len()).sum();
                let size: u64 = old.iter().flat_map(|(_, v)| v.iter().map(|v| v.size)).sum();
                let r = modal(&ctx, &pal, Id::new("pipeline-cleanup"), 460.0, |ui| {
                    modal_title(ui, &pal, "Clean up old versions");
                    let this = picked.as_ref().map_or("This cache", |(_, _, n)| n.as_str());
                    let scopes = [Seg::Text(this), Seg::Text("All caches")];
                    if let Some(i) = segmented(ui, &pal, "cleanup-scope", &scopes, Some(usize::from(*all)), true) {
                        *all = i == 1;
                    }
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Keep the latest").color(pal.text_2));
                        ui.add(egui::DragValue::new(keep).range(1..=50));
                        ui.label(RichText::new(if *keep == 1 { "version" } else { "versions" }).color(pal.text_2));
                    });
                    ui.add_space(10.0);
                    if old.is_empty() {
                        ui.label(RichText::new("Nothing older to remove.").color(pal.muted));
                    } else {
                        egui::ScrollArea::vertical().max_height(200.0).auto_shrink([false, true]).show(ui, |ui| {
                            ui.spacing_mut().item_spacing.y = 0.0;
                            for (o, versions) in &old {
                                let labels: Vec<&str> = versions.iter().rev().map(|v| v.label.as_str()).collect();
                                let bytes: u64 = versions.iter().map(|v| v.size).sum();
                                fact_row(
                                    ui,
                                    &pal,
                                    &o.name,
                                    &format!("{}  ·  {}", labels.join(", "), util::human_size(bytes)),
                                );
                            }
                        });
                        ui.add_space(8.0);
                        ui.label(
                            RichText::new(
                                "They go to the Recycle Bin. A scene that reads one of them by its number will \
                                 not find it any more.",
                            )
                            .size(11.5)
                            .color(pal.muted),
                        );
                    }
                    ui.add_space(14.0);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let label = format!(
                            "Move {} ({}) to the Recycle Bin",
                            util::plural(count, "version", "versions"),
                            util::human_size(size)
                        );
                        let ok = count > 0 && !host.job_running();
                        let go =
                            ui.add_enabled_ui(ok, |ui| button(ui, &pal, Kind::Danger, Some(Icon::Trash), &label)).inner;
                        if go.clicked() {
                            let versions: Vec<OutputVersion> =
                                old.iter().flat_map(|(_, v)| v.iter().map(|v| (*v).clone())).collect();
                            host.start_clean_versions(versions);
                            self.output_version = 0;
                            close = true;
                        }
                        if button(ui, &pal, Kind::Ghost, None, "Cancel").clicked() {
                            close = true;
                        }
                    });
                });
                close |= r.should_close();
            }
            Dialog::Comment { title, text, for_ } => {
                let r = modal(&ctx, &pal, Id::new("pipeline-comment"), 420.0, |ui| {
                    modal_title(ui, &pal, title);
                    caption(ui, &pal, "What changed?");
                    ui.add_space(4.0);
                    let edit = text_field(ui, text, "Comment", f32::INFINITY);
                    if ui.memory(|m| m.focused().is_none()) {
                        edit.request_focus();
                    }
                    // Enter saves (the dialog is modal, so it is meant for it).
                    let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
                    ui.add_space(14.0);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if button(ui, &pal, Kind::Primary, None, "Save").clicked() || enter {
                            done = Some(apply_comment(host, for_, text));
                        }
                        if button(ui, &pal, Kind::Ghost, None, "Cancel").clicked() {
                            close = true;
                        }
                    });
                });
                close |= r.should_close();
            }
            Dialog::NewEntity { kind, name, start, end, description } => {
                let what = if *kind == EntityKind::Shot { "shot" } else { "asset" };
                let r = modal(&ctx, &pal, Id::new("pipeline-entity"), 400.0, |ui| {
                    modal_title(ui, &pal, &format!("New {what}"));
                    caption(ui, &pal, "Name");
                    ui.add_space(4.0);
                    let edit = text_field(
                        ui,
                        name,
                        if *kind == EntityKind::Shot { "Shot_010" } else { "Rock" },
                        f32::INFINITY,
                    );
                    if ui.memory(|m| m.focused().is_none()) {
                        edit.request_focus();
                    }
                    let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
                    if *kind == EntityKind::Shot {
                        ui.add_space(10.0);
                        caption(ui, &pal, "Frame range");
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.add(egui::DragValue::new(start).range(-100_000..=1_000_000));
                            ui.label(RichText::new("–").color(pal.muted));
                            ui.add(egui::DragValue::new(end).range(-100_000..=1_000_000));
                        });
                    }
                    ui.add_space(10.0);
                    caption(ui, &pal, "Description");
                    ui.add_space(4.0);
                    text_field(ui, description, "Optional", f32::INFINITY);
                    ui.add_space(6.0);
                    let folder = host
                        .pipe
                        .scan
                        .as_ref()
                        .and_then(|s| s.entity_root(*kind).map(Path::to_path_buf))
                        .map(|p| p.join(name.trim()).display().to_string())
                        .unwrap_or_default();
                    ui.label(RichText::new(format!("→ {folder}")).font(theme::mono(10.5)).color(pal.faint));
                    ui.add_space(14.0);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let ok = !name.trim().is_empty();
                        let create = ui
                            .add_enabled_ui(ok, |ui| button(ui, &pal, Kind::Primary, Some(Icon::Plus), "Create"))
                            .inner;
                        if create.clicked() || (ok && enter) {
                            let range = (*kind == EntityKind::Shot).then_some((*start, (*end).max(*start)));
                            let info = EntityInfo { range, description: description.trim().to_string() };
                            done = Some(create_entity(host, *kind, name, info));
                            if done.as_ref().is_some_and(Result::is_ok) {
                                self.entity = Some((*kind, name.trim().to_string()));
                            }
                        }
                        if button(ui, &pal, Kind::Ghost, None, "Cancel").clicked() {
                            close = true;
                        }
                    });
                });
                close |= r.should_close();
            }
            Dialog::Settings(d) => {
                let r = modal(&ctx, &pal, Id::new("pipeline-settings"), 520.0, |ui| {
                    modal_title(ui, &pal, "Pipeline settings");
                    ui.label(
                        RichText::new(
                            "Folder roles: names match folders anywhere in the project; entries with “/” are paths from \
                             the project folder. Shots are the folders inside the scenes folders, assets those inside the \
                             assets folders.",
                        )
                        .size(11.5)
                        .color(pal.muted),
                    );
                    ui.add_space(8.0);
                    egui::Grid::new("pipeline-settings-grid").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
                        let w = 360.0;
                        for (label, value, hint) in [
                            ("Scenes", &mut d.scenes, "work, scenes"),
                            ("Assets", &mut d.assets, "asset"),
                            ("Caches", &mut d.caches, "bake, geo, cache"),
                            ("Renders", &mut d.renders, "render, output"),
                            ("References", &mut d.references, "ref"),
                            ("Departments", &mut d.departments, "FX, Lighting, Comp"),
                            ("New scene path", &mut d.pattern, "0001/{dcc}/{project}_{entity}_{version}.{ext}"),
                        ] {
                            ui.label(RichText::new(label).color(pal.text_2));
                            text_field(ui, value, hint, w);
                            ui.end_row();
                        }
                        ui.label(RichText::new("Frame rate").color(pal.text_2));
                        ui.add(egui::DragValue::new(&mut d.fps).range(1.0..=240.0).speed(0.1).suffix(" fps"));
                        ui.end_row();
                        ui.label(RichText::new("Resolution").color(pal.text_2));
                        ui.horizontal(|ui| {
                            ui.add(egui::DragValue::new(&mut d.width).range(16..=16384));
                            ui.label(RichText::new("×").color(pal.muted));
                            ui.add(egui::DragValue::new(&mut d.height).range(16..=16384));
                        });
                        ui.end_row();
                        ui.label(RichText::new("New shot range").color(pal.text_2));
                        ui.horizontal(|ui| {
                            ui.add(egui::DragValue::new(&mut d.start).range(-100_000..=1_000_000));
                            ui.label(RichText::new("–").color(pal.muted));
                            ui.add(egui::DragValue::new(&mut d.end).range(-100_000..=1_000_000));
                        });
                        ui.end_row();
                    });
                    ui.add_space(6.0);
                    let file =
                        host.pipe.project.as_deref().map(|p| pipeline::config::config_path(p).display().to_string());
                    ui.label(
                        RichText::new(format!("Saved in {}", file.unwrap_or_default()))
                            .font(theme::mono(10.5))
                            .color(pal.faint),
                    );
                    ui.add_space(14.0);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if button(ui, &pal, Kind::Primary, None, "Save").clicked() {
                            done = Some(save_settings(host, d));
                        }
                        if button(ui, &pal, Kind::Ghost, None, "Cancel").clicked() {
                            close = true;
                        }
                    });
                });
                close |= r.should_close();
            }
        }
        match done {
            Some(Ok(msg)) => {
                if !msg.is_empty() {
                    host.notify(msg);
                }
                host.pipe.rescan(&host.ctx.clone());
                self.dialog = None;
            }
            Some(Err(e)) => host.notify(e),
            None if close => self.dialog = None,
            None => {}
        }
    }
}

fn outputs_is_video(ext: &str) -> bool {
    pipeline::outputs::VIDEO_EXTS.contains(&ext)
}

fn find_group<'a>(host: &'a Host, dir: &Path, group: &str) -> Option<&'a SceneGroup> {
    host.pipe.scan.as_ref()?.scenes.iter().find(|g| g.dir == dir && g.group == group)
}

fn apply_comment(host: &mut Host, for_: &CommentFor, text: &str) -> Result<String, String> {
    let project = host.pipe.project.clone().ok_or("No project is open")?;
    match for_ {
        CommentFor::NextVersion { dir, group, from } => {
            let g = find_group(host, dir, group).ok_or("That scene is gone — refresh")?.clone();
            let v = g.versions.iter().find(|v| v.label == *from).ok_or("That version is gone — refresh")?;
            let to = scenes::copy_as_next_version(&project, &g, v, text.trim()).map_err(|e| e.to_string())?;
            Ok(format!("Saved {}", pyfs::file_name(&to)))
        }
        CommentFor::Edit { dir, group, label } => {
            let g = find_group(host, dir, group).ok_or("That scene is gone — refresh")?;
            let v = g.versions.iter().find(|v| v.label == *label).ok_or("That version is gone — refresh")?;
            let mut info = v.info.clone().unwrap_or_else(|| VersionInfo {
                user: scenes::user_name(),
                time: v.modified,
                ..Default::default()
            });
            info.comment = text.trim().to_string();
            scenes::save_info(&project, dir, group, label, info).map_err(|e| e.to_string())?;
            Ok(String::new())
        }
    }
}

fn create_entity(host: &mut Host, kind: EntityKind, name: &str, info: EntityInfo) -> Result<String, String> {
    let project = host.pipe.project.clone().ok_or("No project is open")?;
    let dir = pipeline::create_entity(&project, &mut host.pipe.cfg, kind, name, info).map_err(|e| e.to_string())?;
    host.pipe.saved = true;
    host.reload_project_tree();
    Ok(format!("Created {}", dir.display()))
}

fn save_settings(host: &mut Host, d: &Draft) -> Result<String, String> {
    let cfg = &mut host.pipe.cfg;
    cfg.roles.scenes = split(&d.scenes);
    cfg.roles.assets = split(&d.assets);
    cfg.roles.caches = split(&d.caches);
    cfg.roles.renders = split(&d.renders);
    cfg.roles.references = split(&d.references);
    cfg.departments = split(&d.departments);
    if !d.pattern.trim().is_empty() {
        cfg.scene_pattern = d.pattern.trim().to_string();
    }
    cfg.fps = d.fps;
    cfg.resolution = (d.width, d.height);
    cfg.frame_range = (d.start, d.end.max(d.start));
    host.pipe.save_config().map_err(|e| format!("Saving the pipeline settings failed: {e}"))?;
    Ok("Pipeline settings saved".into())
}

impl Extension for ProjectBrowser {
    fn kind(&self) -> &'static str {
        "pipeline"
    }

    fn title(&self, _host: &Host, _me: &str) -> String {
        "Project Browser".into()
    }

    fn default_slot(&self) -> Slot {
        Slot::Center
    }

    fn on_event(&mut self, event: &Event, _host: &mut Host, _me: &str) {
        if *event == Event::ProjectChanged {
            self.entity = None;
            self.version = None;
            self.output = None;
            self.dialog = None;
        }
    }

    fn ui(&mut self, ui: &mut Ui, host: &mut Host, me: &str) {
        let pal = host.palette;
        host.hou.ensure_started(ui.ctx());
        host.blend.ensure_started(ui.ctx());
        self.dialogs(ui, host);
        let Some(project) = host.pipe.project.clone() else {
            empty_state(
                ui,
                &pal,
                Icon::Folder,
                "No project open",
                "Open a project folder to see its shots, scene versions, caches and renders.",
            );
            ui.vertical_centered(|ui| {
                ui.add_space(10.0);
                if button(ui, &pal, Kind::Primary, Some(Icon::Folder), "Open project…").clicked()
                    && let Some(dir) = rfd::FileDialog::new().set_title("Open Project Folder").pick_folder()
                {
                    host.open_project(dir);
                }
            });
            return;
        };

        // Header: the project, what to show, search, refresh and settings.
        ui.horizontal(|ui| {
            ui.label(RichText::new(pyfs::file_name(&project)).font(theme::serif(17.0)).color(pal.text));
            if host.pipe.scanning {
                ui.add(egui::Spinner::new().size(13.0).color(pal.muted));
            }
            let n = host.pipe.filter.active();
            if n > 0
                && button(ui, &pal, Kind::Ghost, Some(Icon::X), &crate::util::plural(n, "filter", "filters"))
                    .on_hover_text("Set in the Filter panel. Click to clear.")
                    .clicked()
            {
                host.pipe.filter = Default::default();
            }
            if !host.pipe.saved {
                badge(ui, &pal, None, "guessed roles", Tone::Warn).on_hover_text(
                    "The folder roles were guessed from the project's folders. Open Pipeline settings to check and save them.",
                );
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                if button(ui, &pal, Kind::Ghost, Some(Icon::Sliders), "Pipeline settings").clicked() {
                    let c = &host.pipe.cfg;
                    self.dialog = Some(Dialog::Settings(Draft {
                        scenes: join(&c.roles.scenes),
                        assets: join(&c.roles.assets),
                        caches: join(&c.roles.caches),
                        renders: join(&c.roles.renders),
                        references: join(&c.roles.references),
                        departments: join(&c.departments),
                        pattern: c.scene_pattern.clone(),
                        fps: c.fps,
                        width: c.resolution.0,
                        height: c.resolution.1,
                        start: c.frame_range.0,
                        end: c.frame_range.1,
                    }));
                }
                if button(ui, &pal, Kind::Ghost, Some(Icon::Refresh), "").on_hover_text("Read the project again").clicked() {
                    host.pipe.rescan(&host.ctx.clone());
                }
            });
        });
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            let (scenes_n, products_n, media_n) =
                host.pipe.scan.as_ref().map_or((0, 0, 0), |s| (s.scenes.len(), s.products.len(), s.media.len()));
            let labels =
                [format!("Scenes  {scenes_n}"), format!("Products  {products_n}"), format!("Media  {media_n}")];
            let tabs = [Seg::Text(&labels[0]), Seg::Text(&labels[1]), Seg::Text(&labels[2])];
            let current = match self.tab {
                Tab::Scenes => 0,
                Tab::Products => 1,
                Tab::Media => 2,
            };
            if let Some(i) = segmented(ui, &pal, (me, "tabs"), &tabs, Some(current), true) {
                self.tab = [Tab::Scenes, Tab::Products, Tab::Media][i];
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let w = (ui.available_width() - 8.0).clamp(120.0, 260.0);
                search_field(ui, &pal, Id::new(("pipeline-search", me)), &mut self.search, "Filter by name…", w);
            });
        });
        ui.add_space(8.0);

        if host.pipe.scan.is_none() {
            ui.centered_and_justified(|ui| ui.add(egui::Spinner::new().size(18.0).color(pal.muted)));
            return;
        }

        // Two columns: the list, and what is picked in it.
        let area = ui.available_rect_before_wrap();
        let left_w = (area.width() * 0.34).clamp(190.0, 340.0);
        let left = Rect::from_min_size(area.min, vec2(left_w, area.height()));
        let right = Rect::from_min_max(pos2(left.right() + 12.0, area.top()), area.max);
        ui.painter().vline(left.right() + 6.0, area.y_range(), Stroke::new(1.0, pal.divider));
        let tab = self.tab;
        ui.scope_builder(UiBuilder::new().max_rect(left), |ui| {
            egui::ScrollArea::vertical().id_salt((me, "left", tab as u8)).auto_shrink([false, false]).show(ui, |ui| {
                match tab {
                    Tab::Scenes => self.entities(ui, host, me),
                    Tab::Products => self.outputs_list(ui, host, me, OutputKind::Product),
                    Tab::Media => self.outputs_list(ui, host, me, OutputKind::Media),
                }
            });
        });
        ui.scope_builder(UiBuilder::new().max_rect(right), |ui| {
            egui::ScrollArea::vertical().id_salt((me, "right", tab as u8)).auto_shrink([false, false]).show(ui, |ui| {
                match tab {
                    Tab::Scenes => self.scene_groups(ui, host, me),
                    Tab::Products => self.output_details(ui, host, me, OutputKind::Product),
                    Tab::Media => self.output_details(ui, host, me, OutputKind::Media),
                }
            });
        });
        ui.allocate_rect(area, Sense::hover());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use backpack_core::pipeline::outputs::{FileSet, Wedge};

    fn version(label: &str, size: u64) -> OutputVersion {
        let set = FileSet {
            dir: PathBuf::from(format!("D:/p/bake/fire/{label}")),
            prefix: "fire.".into(),
            ext: ".bgeo.sc".into(),
            frames: vec![1, 2],
            pad: 4,
            size,
            modified: 0.0,
        };
        OutputVersion {
            label: label.into(),
            key: label.trim_start_matches('v').parse().unwrap_or(0),
            layers: vec![("fire".into(), set)],
            modified: 0.0,
            size,
            wedge: None,
        }
    }

    fn output(name: &str, labels: &[&str]) -> Output {
        Output {
            kind: OutputKind::Product,
            name: name.into(),
            location: format!("bake/{name}"),
            versions: labels.iter().map(|l| version(l, 10)).collect(),
        }
    }

    #[test]
    fn clean_up_keeps_the_latest_and_never_unversioned_files() {
        let fire = output("fire", &["v004", "v003", "v002", "v001"]);
        let smoke = output("smoke", &["v002", "v001", ""]);
        let one = output("one", &["v001"]);
        let all = [&fire, &smoke, &one];
        let plan = old_versions(&all, 2);
        let names: Vec<(&str, Vec<&str>)> =
            plan.iter().map(|(o, v)| (o.name.as_str(), v.iter().map(|v| v.label.as_str()).collect())).collect();
        assert_eq!(names, vec![("fire", vec!["v002", "v001"])]);
        let plan = old_versions(&all, 1);
        assert_eq!(plan.iter().map(|(_, v)| v.len()).sum::<usize>(), 4, "fire v003–v001 and smoke v001");
        // Keep 0 still keeps one.
        assert_eq!(old_versions(&[&fire], 0)[0].1.len(), 3);
    }

    #[test]
    fn wedge_values_read_as_one_line() {
        let mut v = version("v003", 1);
        assert_eq!(wedge_summary(&v), None);
        v.wedge =
            Some(Wedge { index: 2, count: 4, values: vec![("size".into(), "3".into()), ("seed".into(), "11".into())] });
        assert_eq!(wedge_summary(&v).as_deref(), Some("size 3, seed 11"));
    }
}
