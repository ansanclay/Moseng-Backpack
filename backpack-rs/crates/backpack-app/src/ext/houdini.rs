//! Drop: send to Houdini or Blender, switched at the top (remembered).
//! Houdini is "Moseng's Hassan" on TCP 29700:
//!
//! * **Scene** — what Houdini has open and, when it is a scene of the open
//!   project, which shot and version; *Save next version…* has Houdini save
//!   it as the next version (with a comment, recorded like any version).
//!   An unsaved or outside scene can be saved into a shot as its first
//!   version.
//! * **Send** — the material (full RS network) or texture selected in the
//!   wired Explorer, into `/mat`, or — in Solaris — into the Material
//!   Library LOP active in Houdini, for Redshift, Karma, MaterialX or Arnold.
//!   A Quixel 3D plant becomes a Hassan Plant LOP; 3D assets (one or several
//!   model folders with meshes of their own: Quixel rocks, props) a Hassan
//!   Asset LOP, or more assets of the one selected in Houdini.
//!
//! Blender is Moseng's Hassan for Blender (TCP 29701): scenes as above; a
//! material becomes a Principled BSDF material on the selected objects, a
//! texture an Image Texture in the active object's material, a plant
//! collections of its variations.
//!
//! The kind stays `houdini` (the panel's former name), so saved layouts keep
//! the tab.
//!
//! Connection, requests and follow-ups live in `host.hou` / `host.blend`
//! (shared with the Project Browser); nothing here waits on the socket.

use std::path::{Path, PathBuf};

use backpack_core::houdini::{self, Context, Renderer};
use backpack_core::pipeline::{EntityKind, SceneGroup, VersionInfo, scenes};
use backpack_core::plant;
use backpack_core::pyfs;
use egui::{Id, RichText, Ui};

use crate::extension::{Extension, Slot};
use crate::host::{Host, Item, Pane};
use crate::hou::{After, Dcc};
use crate::icons::Icon;
use crate::theme;
use crate::util;
use crate::widgets::{Kind, Seg, Tone, badge, button, caption, divider, modal, modal_title, segmented, text_field};

fn offline_help(dcc: Dcc) -> &'static str {
    match dcc {
        Dcc::Houdini => {
            "Moseng's Hassan is not running.\n\
             In Houdini, open the Moseng's Hassan shelf and press Start Hassan."
        }
        Dcc::Blender => {
            "Moseng's Hassan for Blender is not running.\n\
             Install it from github.com/ansanclay/Hassan-Blender (Download ZIP, then in Blender \
             Preferences → Get Extensions → Install from Disk), then press Start Hassan in the 3D View's Hassan tab."
        }
    }
}

/// Saving the open scene as a version: where to, and its comment.
struct SaveDialog {
    path: PathBuf,
    title: String,
    comment: String,
    from: String,
}

#[derive(Default)]
pub struct Houdini {
    /// Where things are sent (the switch at the top).
    dcc: Dcc,
    save: Option<SaveDialog>,
    /// The shot an unsaved / outside scene is saved into.
    shot: Option<String>,
    /// LOD a Quixel plant is built at.
    plant_lod: u32,
    /// LOD 3D assets are loaded at.
    asset_lod: u32,
}

/// The selected 3D assets (folder, name, highest LOD) when every selected
/// item is one: a model folder with meshes of its own, not a plant.
fn selected_assets(pane: &Pane) -> Option<Vec<(PathBuf, String, u32)>> {
    let selected = pane.selection();
    if selected.is_empty() {
        return None;
    }
    selected
        .iter()
        .map(|p| match pane.item(p)? {
            Item::Material(m) if plant::variations(m).is_empty() => {
                Some((m.path.clone(), m.name.clone(), *plant::asset_lods(m).last()?))
            }
            _ => None,
        })
        .collect()
}

/// The scene group (and version label) of the open Houdini scene, if it is
/// one of the project's.
fn scene_of<'a>(host: &'a Host, hip: &str) -> Option<(&'a SceneGroup, String)> {
    let scan = host.pipe.scan.as_ref()?;
    let hip = Path::new(hip);
    scan.scenes.iter().find_map(|g| {
        g.versions.iter().find(|v| v.files.iter().any(|f| pyfs::same_path(f, hip))).map(|v| (g, v.label.clone()))
    })
}

/// `next` with the open scene's extension (Houdini Indie saves .hiplc).
fn with_ext_of(next: &Path, hip: &str) -> PathBuf {
    let ext = pyfs::ext_lower(Path::new(hip));
    let name = pyfs::file_name(next);
    let stem = pyfs::stem_of(&name);
    if ext.is_empty() { next.to_path_buf() } else { next.with_file_name(format!("{stem}{ext}")) }
}

impl Houdini {
    fn scene_section(&mut self, ui: &mut Ui, host: &mut Host) {
        let pal = host.palette;
        let app = self.dcc.label();
        let Some(session) = host.link(self.dcc).session().filter(|s| s.protocol >= 2) else {
            ui.label(
                RichText::new("Update Moseng's Hassan to save scene versions from here (protocol 2).")
                    .size(11.5)
                    .color(pal.muted),
            );
            return;
        };
        caption(ui, &pal, &format!("Open in {app}"));
        ui.add_space(2.0);
        let untitled = if self.dcc == Dcc::Blender { "untitled.blend" } else { "untitled.hip" };
        let name = if session.has_file() { pyfs::file_name(Path::new(&session.hip)) } else { untitled.into() };
        ui.horizontal(|ui| {
            ui.add(egui::Label::new(RichText::new(&name).font(theme::mono(12.5)).color(pal.text)).truncate());
            if session.unsaved {
                badge(ui, &pal, None, "unsaved", Tone::Warn);
            }
        });
        let Some(project) = host.pipe.project.clone() else {
            ui.label(RichText::new("Open a project to save versions into it.").size(11.5).color(pal.muted));
            return;
        };
        match scene_of(host, &session.hip) {
            Some((g, label)) => {
                let what = format!(
                    "{} · {}{}",
                    g.entity,
                    g.title(),
                    if label.is_empty() { String::new() } else { format!(" · {label}") }
                );
                ui.label(RichText::new(what).size(11.5).color(pal.muted));
                let latest = g.latest().label.clone();
                if label != latest {
                    ui.label(RichText::new(format!("Not the latest — that is {latest}")).size(11.5).color(pal.warn));
                }
                ui.add_space(6.0);
                let next = with_ext_of(&g.next_version_path(), &session.hip);
                let text = format!("Save as {}…", scenes::version_label_of(&next));
                let r = ui
                    .add_enabled_ui(!host.link(self.dcc).busy(), |ui| {
                        button(ui, &pal, Kind::Primary, Some(Icon::Plus), &text)
                    })
                    .inner;
                if r.on_hover_text(next.display().to_string()).clicked() {
                    self.save = Some(SaveDialog {
                        title: format!(
                            "{} → {}",
                            if label.is_empty() { "—" } else { &label },
                            scenes::version_label_of(&next)
                        ),
                        path: next,
                        comment: String::new(),
                        from: label,
                    });
                }
            }
            None => {
                let scan = host.pipe.scan.clone();
                let shots: Vec<_> = scan
                    .as_ref()
                    .map(|s| s.entities.iter().filter(|e| e.kind == EntityKind::Shot).cloned().collect())
                    .unwrap_or_default();
                ui.label(RichText::new("Not a scene of this project yet.").size(11.5).color(pal.muted));
                if shots.is_empty() {
                    return;
                }
                ui.add_space(6.0);
                if self.shot.as_ref().is_none_or(|s| !shots.iter().any(|e| &e.name == s)) {
                    self.shot = Some(shots[0].name.clone());
                }
                let current = self.shot.clone().unwrap_or_default();
                ui.horizontal(|ui| {
                    egui::ComboBox::from_id_salt((self.dcc.kind(), "shot"))
                        .selected_text(&current)
                        .width(140.0)
                        .show_ui(ui, |ui| {
                            for e in &shots {
                                ui.selectable_value(&mut self.shot, Some(e.name.clone()), &e.name);
                            }
                        });
                    let Some(entity) = shots.iter().find(|e| e.name == current) else { return };
                    let project_name = scan.as_ref().map(|s| s.name.clone()).unwrap_or_default();
                    let Some(mut path) = scenes::new_scene_path(
                        &host.pipe.cfg,
                        &project_name,
                        &entity.dir,
                        &entity.name,
                        "",
                        self.dcc.kind(),
                    ) else {
                        return;
                    };
                    // Taken (a scene of that name exists): the next free version.
                    while path.exists() {
                        let name = pyfs::file_name(&path);
                        let ext = backpack_core::pipeline::names::full_ext(&name);
                        match backpack_core::pipeline::names::parse_version(&name[..name.len() - ext.len()]) {
                            Some(v) => path = path.with_file_name(format!("{}{ext}", v.next_stem())),
                            None => break,
                        }
                    }
                    let r = ui
                        .add_enabled_ui(!host.link(self.dcc).busy(), |ui| {
                            button(ui, &pal, Kind::Outline, Some(Icon::Plus), "Save into shot…")
                        })
                        .inner;
                    if r.on_hover_text(path.display().to_string()).clicked() {
                        self.save = Some(SaveDialog {
                            title: format!("{} → {}", entity.name, scenes::version_label_of(&path)),
                            path,
                            comment: String::new(),
                            from: String::new(),
                        });
                    }
                });
            }
        }
        self.save_dialog(ui, host, &project);
    }

    fn save_dialog(&mut self, ui: &Ui, host: &mut Host, project: &Path) {
        let Some(d) = &mut self.save else { return };
        let pal = host.palette;
        let mut close = false;
        let mut go = false;
        let app = self.dcc.label();
        let r = modal(ui.ctx(), &pal, Id::new((self.dcc.kind(), "save")), 420.0, |ui| {
            modal_title(ui, &pal, &d.title);
            ui.label(RichText::new(d.path.display().to_string()).font(theme::mono(10.5)).color(pal.faint));
            ui.add_space(8.0);
            caption(ui, &pal, "What changed?");
            ui.add_space(4.0);
            let edit = text_field(ui, &mut d.comment, "Comment", f32::INFINITY);
            if ui.memory(|m| m.focused().is_none()) {
                edit.request_focus();
            }
            go |= ui.input(|i| i.key_pressed(egui::Key::Enter));
            ui.add_space(14.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                go |= button(ui, &pal, Kind::Primary, None, &format!("Save in {app}")).clicked();
                close |= button(ui, &pal, Kind::Ghost, None, "Cancel").clicked();
            });
        });
        close |= r.should_close();
        if go {
            let info = VersionInfo {
                comment: d.comment.trim().to_string(),
                user: scenes::user_name(),
                time: scenes::now(),
                from: d.from.clone(),
            };
            let payload = houdini::save_scene_payload(&houdini::houdini_path(&d.path));
            let ctx = host.ctx.clone();
            host.link_mut(self.dcc).send(
                format!("Saving in {app}"),
                payload,
                After::RecordVersion { project: project.to_path_buf(), info },
                &ctx,
            );
            self.save = None;
        } else if close {
            self.save = None;
        }
    }

    fn send_section(&mut self, ui: &mut Ui, host: &mut Host, me: &str) {
        let pal = host.palette;
        let dcc = self.dcc;
        let online = host.link(dcc).online();
        caption(ui, &pal, &format!("Send to {}", dcc.label()));
        ui.add_space(4.0);
        // What would be sent: a material, or a single texture, selected in
        // the Explorer wired into this panel.
        let pane = host.pane_for(me);
        if dcc == Dcc::Houdini
            && let Some(assets) = pane.and_then(selected_assets)
        {
            self.asset_section(ui, host, me, assets);
            return;
        }
        let selected: &[PathBuf] = pane.map(|p| p.selection()).unwrap_or(&[]);
        let item = match selected {
            [one] => pane.and_then(|p| p.item(one)),
            _ => None,
        };
        if let Some(Item::Material(m)) = item {
            let vars = plant::variations(m);
            if let Some(max) = plant::max_lod(&vars) {
                let (path, name, count) = (m.path.clone(), m.name.clone(), vars.len());
                self.plant_section(ui, host, me, &path, &name, count, max);
                return;
            }
        }
        let (payload, name, detail, action) = match item {
            Some(Item::Material(m)) => {
                let action = match dcc {
                    Dcc::Blender => "Build material",
                    Dcc::Houdini if host.hou.context == Context::Stage => "Build in Solaris",
                    Dcc::Houdini => "Build RS Material",
                };
                (
                    Some(houdini::material_from_scan(m)),
                    m.name.clone(),
                    util::plural(m.maps.len(), "map", "maps"),
                    action,
                )
            }
            Some(Item::Asset(a)) if a.asset_type == "texture" => {
                let sub = if a.sub_type.is_empty() { "albedo" } else { a.sub_type.as_str() };
                let action = if dcc == Dcc::Blender { "Add to active material" } else { "Add to RS Builder" };
                (Some(houdini::image_from_scan(a)), a.filename.clone(), sub.to_string(), action)
            }
            _ => (None, String::new(), String::new(), ""),
        };
        let Some(payload) = payload else {
            ui.label(RichText::new("Select one material or texture in the Explorer.").color(pal.muted));
            return;
        };
        ui.add(egui::Label::new(RichText::new(&name).font(theme::mono(12.5)).color(pal.text)).truncate());
        ui.label(RichText::new(&detail).size(11.5).color(pal.muted));
        ui.add_space(6.0);
        let is_material = matches!(item, Some(Item::Material(_)));
        // Solaris and its renderers are Houdini's.
        let houdini_material = is_material && dcc == Dcc::Houdini;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let r = ui
                .add_enabled_ui(online && !host.link(dcc).busy(), |ui| {
                    button(ui, &pal, Kind::Primary, Some(Icon::Send), action)
                })
                .inner;
            let r = if online { r } else { r.on_disabled_hover_text(offline_help(dcc)) };
            if r.clicked() {
                let payload = houdini::with_library(payload, host.root.as_deref());
                let payload = if houdini_material {
                    houdini::with_context(payload, host.hou.context, host.hou.renderer)
                } else {
                    payload
                };
                let ctx = host.ctx.clone();
                host.link_mut(dcc).send(name.clone(), payload, After::Nothing, &ctx);
            }
            if houdini_material {
                let targets = [Seg::Text("/mat"), Seg::Text("Solaris")];
                let current = usize::from(host.hou.context == Context::Stage);
                if let Some(i) = segmented(ui, &pal, "houdini-context", &targets, Some(current), true) {
                    host.hou.context = if i == 1 { Context::Stage } else { Context::Obj };
                }
            }
        });
        if houdini_material && host.hou.context == Context::Stage {
            ui.add_space(6.0);
            let renderers = Renderer::ALL.map(|r| Seg::Text(r.label()));
            let current = Renderer::ALL.iter().position(|r| *r == host.hou.renderer);
            if let Some(i) = segmented(ui, &pal, "houdini-renderer", &renderers, current, true) {
                host.hou.renderer = Renderer::ALL[i];
            }
            ui.label(
                RichText::new(
                    "Built in the Material Library LOP active in Houdini (selected, or the one you are inside).",
                )
                .size(11.0)
                .color(pal.muted),
            );
        }
    }
}

impl Houdini {
    /// A Quixel 3D plant: every variation at the chosen LOD, with its
    /// materials and a Point Instancer, as one subnet in /stage.
    #[allow(clippy::too_many_arguments)]
    fn plant_section(
        &mut self,
        ui: &mut Ui,
        host: &mut Host,
        me: &str,
        path: &Path,
        name: &str,
        count: usize,
        max: u32,
    ) {
        let pal = host.palette;
        let dcc = self.dcc;
        let online = host.link(dcc).online();
        ui.add(egui::Label::new(RichText::new(name).font(theme::mono(12.5)).color(pal.text)).truncate());
        ui.label(
            RichText::new(format!("3D plant · {} · LOD 0–{max}", util::plural(count, "variation", "variations")))
                .size(11.5)
                .color(pal.muted),
        );
        ui.add_space(6.0);
        self.plant_lod = self.plant_lod.min(max);
        let labels: Vec<String> = (0..=max).map(|l| format!("LOD{l}")).collect();
        let segs: Vec<Seg> = labels.iter().map(|l| Seg::Text(l)).collect();
        if let Some(i) =
            segmented(ui, &pal, format!("{}-plant-lod", dcc.kind()), &segs, Some(self.plant_lod as usize), true)
        {
            self.plant_lod = i as u32;
        }
        ui.add_space(6.0);
        if dcc == Dcc::Houdini {
            let renderers = Renderer::ALL.map(|r| Seg::Text(r.label()));
            let current = Renderer::ALL.iter().position(|r| *r == host.hou.renderer);
            if let Some(i) = segmented(ui, &pal, "houdini-renderer", &renderers, current, true) {
                host.hou.renderer = Renderer::ALL[i];
            }
            ui.add_space(6.0);
        }
        let action = if dcc == Dcc::Blender { "Import plant" } else { "Build plant in Solaris" };
        let r = ui
            .add_enabled_ui(online && !host.link(dcc).busy(), |ui| {
                button(ui, &pal, Kind::Primary, Some(Icon::Send), action)
            })
            .inner;
        let r = if online { r } else { r.on_disabled_hover_text(offline_help(dcc)) };
        if r.clicked() {
            // Reads the texture folders: only on the click, never per frame.
            let payload = match host.pane_for(me).and_then(|p| p.item(path)) {
                Some(Item::Material(m)) => houdini::plant_payload(m, self.plant_lod, host.hou.renderer),
                _ => None,
            };
            if let Some(payload) = payload {
                let payload = houdini::with_library(payload, host.root.as_deref());
                let ctx = host.ctx.clone();
                host.link_mut(dcc).send(name.to_string(), payload, After::Nothing, &ctx);
            }
        }
        if dcc == Dcc::Blender {
            ui.label(
                RichText::new(
                    "Makes a <plant> collection with one collection per variation (at the nearest LOD it has), \
                     using the Atlas material — ready for a Collection Info node.",
                )
                .size(11.0)
                .color(pal.muted),
            );
            return;
        }
        ui.label(
            RichText::new(
                "Makes /stage/<plant>: a Hassan Plant LOP with every variation as a prototype (its LOD \
                 changeable there) and its materials, and a Point Instancer picking prototypes by the point \
                 attribute s@variant.",
            )
            .size(11.0)
            .color(pal.muted),
        );
    }
}

impl Houdini {
    /// 3D assets: one Hassan Asset LOP in /stage (each asset a variation, with
    /// its materials) and a Point Instancer, or more assets of the Hassan Asset
    /// selected in Houdini.
    fn asset_section(&mut self, ui: &mut Ui, host: &mut Host, me: &str, assets: Vec<(PathBuf, String, u32)>) {
        let pal = host.palette;
        let online = host.link(Dcc::Houdini).online();
        let max = assets.iter().map(|a| a.2).max().unwrap_or(0);
        let title = match assets.as_slice() {
            [one] => one.1.clone(),
            many => format!("{} 3D assets", many.len()),
        };
        ui.add(egui::Label::new(RichText::new(&title).font(theme::mono(12.5)).color(pal.text)).truncate());
        let lods = if max == 0 { "LOD 0".to_string() } else { format!("LOD 0–{max}") };
        let detail =
            if assets.len() == 1 { format!("3D asset · {lods}") } else { format!("each a variation · {lods}") };
        ui.label(RichText::new(detail).size(11.5).color(pal.muted));
        ui.add_space(6.0);
        self.asset_lod = self.asset_lod.min(max);
        if max > 0 {
            let labels: Vec<String> = (0..=max).map(|l| format!("LOD{l}")).collect();
            let segs: Vec<Seg> = labels.iter().map(|l| Seg::Text(l)).collect();
            if let Some(i) = segmented(ui, &pal, "houdini-asset-lod", &segs, Some(self.asset_lod as usize), true) {
                self.asset_lod = i as u32;
            }
            ui.add_space(6.0);
        }
        let renderers = Renderer::ALL.map(|r| Seg::Text(r.label()));
        let current = Renderer::ALL.iter().position(|r| *r == host.hou.renderer);
        if let Some(i) = segmented(ui, &pal, "houdini-renderer", &renderers, current, true) {
            host.hou.renderer = Renderer::ALL[i];
        }
        ui.add_space(6.0);
        let r = ui
            .add_enabled_ui(online && !host.link(Dcc::Houdini).busy(), |ui| {
                button(ui, &pal, Kind::Primary, Some(Icon::Send), "Build in Solaris")
            })
            .inner;
        let r = if online { r } else { r.on_disabled_hover_text(offline_help(Dcc::Houdini)) };
        if r.clicked() {
            // Reads the Quixel JSON for the name: only on the click, never per frame.
            let payload = host.pane_for(me).map(|pane| {
                let mats: Vec<_> = assets
                    .iter()
                    .filter_map(|(path, _, _)| match pane.item(path) {
                        Some(Item::Material(m)) => Some(m),
                        _ => None,
                    })
                    .collect();
                houdini::asset_payload(&mats, self.asset_lod, host.hou.renderer)
            });
            if let Some(payload) = payload {
                let payload = houdini::with_library(payload, host.root.as_deref());
                let ctx = host.ctx.clone();
                host.link_mut(Dcc::Houdini).send(title, payload, After::Nothing, &ctx);
            }
        }
        ui.label(
            RichText::new(
                "Makes /stage/<asset>: a Hassan Asset LOP with each asset as a prototype and its materials \
                 (a LOD's own maps swapped in), and a Point Instancer picking them by s@variant. \
                 With a Hassan Asset selected in Houdini, the assets are added to it.",
            )
            .size(11.0)
            .color(pal.muted),
        );
    }
}

impl Extension for Houdini {
    fn kind(&self) -> &'static str {
        "houdini"
    }

    fn title(&self, _host: &Host, _me: &str) -> String {
        "Drop".into()
    }

    fn default_slot(&self) -> Slot {
        Slot::RightBottom
    }

    fn ui(&mut self, ui: &mut Ui, host: &mut Host, me: &str) {
        // Both are probed, so switching shows the state at once.
        host.hou.ensure_started(ui.ctx());
        host.blend.ensure_started(ui.ctx());
        let pal = host.palette;
        let target = Id::new((me, "drop-target"));
        let mut blender = ui.data_mut(|d| *d.get_persisted_mut_or_default::<bool>(target));
        ui.horizontal(|ui| {
            let targets = [Seg::Text(Dcc::Houdini.label()), Seg::Text(Dcc::Blender.label())];
            if let Some(i) =
                segmented(ui, &pal, format!("{me}-drop-target"), &targets, Some(usize::from(blender)), true)
            {
                blender = i == 1;
                ui.data_mut(|d| d.insert_persisted(target, blender));
            }
        });
        self.dcc = if blender { Dcc::Blender } else { Dcc::Houdini };
        ui.add_space(6.0);
        let dcc = self.dcc;
        let link = host.link(dcc);
        let online = link.online();
        ui.horizontal(|ui| {
            if online {
                badge(ui, &pal, Some(Icon::Check), "Connected", Tone::Ok);
                if let Some(v) = link.session().map(|s| s.version).filter(|v| !v.is_empty()) {
                    ui.label(RichText::new(format!("{} {v}", dcc.label())).size(11.5).color(pal.muted));
                }
            } else {
                badge(ui, &pal, None, "Offline", Tone::Neutral);
            }
            if link.busy() {
                ui.add(egui::Spinner::new().size(12.0).color(pal.muted));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let address = dcc.address().to_string();
                ui.label(RichText::new(address).font(theme::mono(10.5)).color(pal.faint));
            });
        });
        ui.add_space(6.0);
        if !online {
            ui.label(RichText::new(offline_help(dcc)).size(11.5).color(pal.muted));
            ui.add_space(8.0);
        } else {
            self.scene_section(ui, host);
            divider(ui, &pal);
        }
        self.send_section(ui, host, me);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use backpack_core::settings::AppSettings;

    use crate::theme::ThemeMode;

    #[test]
    fn drop_sends_to_the_remembered_target() {
        let ctx = egui::Context::default();
        let settings = AppSettings::default();
        crate::theme::install_fonts(&ctx, &settings.font_family, settings.font_size);
        let mut host = Host::new(&ctx, settings, ThemeMode::Default);
        let mut panel = Houdini::default();
        assert_eq!((panel.kind(), panel.title(&host, "houdini").as_str()), ("houdini", "Drop"));
        let frame = |panel: &mut Houdini, host: &mut Host| {
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| panel.ui(ui, host, "houdini"));
            out.textures_delta.clear(); // nothing is rendered here
        };
        frame(&mut panel, &mut host);
        assert_eq!(panel.dcc, Dcc::Houdini, "Houdini by default");
        ctx.data_mut(|d| d.insert_persisted(Id::new(("houdini", "drop-target")), true));
        frame(&mut panel, &mut host);
        assert_eq!(panel.dcc, Dcc::Blender, "the switch is remembered");
    }

    fn model(path: &str, files: &[&str]) -> backpack_core::scanner::ScannedMaterial {
        let path = PathBuf::from(path);
        let maps = files
            .iter()
            .map(|f| backpack_core::scanner::ScannedAsset {
                path: path.join(f),
                filename: pyfs::file_name(&path.join(f)),
                rel_path: String::new(),
                asset_type: if f.ends_with(".jpg") { "texture" } else { "model" }.into(),
                sub_type: String::new(),
                meta: Default::default(),
                has_json: false,
                material_folder: None,
                preview_cache: None,
            })
            .collect();
        backpack_core::scanner::ScannedMaterial {
            name: pyfs::file_name(&path),
            path,
            rel_path: String::new(),
            source: "quixel".into(),
            preview_path: None,
            maps,
            meta: Default::default(),
            has_json: false,
            preview_cache: None,
            is_complete: true,
            missing_maps: Vec::new(),
        }
    }

    #[test]
    fn selected_3d_assets_go_to_hassan_asset() {
        let rock = model("Q/3d/rock", &["wd3efe3_LOD0.fbx", "wd3efe3_LOD5.fbx", "wd3efe3_4K_Albedo.jpg"]);
        let prop = model("Q/3d/prop", &["prop.obj"]);
        let plant = model("Q/3dplant/fern", &["Var1/Var1_LOD0.fbx"]);
        let paths = |ms: &[&backpack_core::scanner::ScannedMaterial]| ms.iter().map(|m| m.path.clone()).collect();
        let all = vec![rock.clone(), prop.clone(), plant.clone()];
        let both = selected_assets(&Pane::showing(all.clone(), paths(&[&rock, &prop]))).unwrap();
        assert_eq!(both.iter().map(|a| (a.1.as_str(), a.2)).collect::<Vec<_>>(), [("rock", 5), ("prop", 0)]);
        assert!(selected_assets(&Pane::showing(all.clone(), paths(&[&rock, &plant]))).is_none(), "a plant is not");
        assert!(selected_assets(&Pane::showing(all.clone(), vec![rock.maps[2].path.clone()])).is_none(), "nor a map");
        assert!(selected_assets(&Pane::showing(all.clone(), Vec::new())).is_none());

        // The Drop panel shows the asset section (its LOD is kept within the assets').
        let ctx = egui::Context::default();
        let settings = AppSettings::default();
        crate::theme::install_fonts(&ctx, &settings.font_family, settings.font_size);
        let mut host = Host::new(&ctx, settings, ThemeMode::Default);
        host.register_panel("explorer");
        host.register_panel("houdini");
        host.panes.insert("explorer".into(), Pane::showing(all, paths(&[&rock, &prop])));
        let mut panel = Houdini { asset_lod: 9, ..Default::default() };
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| panel.ui(ui, &mut host, "houdini"));
        out.textures_delta.clear();
        assert_eq!(panel.asset_lod, 5);
    }
}
