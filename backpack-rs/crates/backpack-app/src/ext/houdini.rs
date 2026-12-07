//! Houdini: the bridge to a running "Backpack for Houdini" (TCP 29700).
//!
//! * **Scene** — what Houdini has open and, when it is a scene of the open
//!   project, which shot and version; *Save next version…* has Houdini save
//!   it as the next version (with a comment, recorded like any version).
//!   An unsaved or outside scene can be saved into a shot as its first
//!   version.
//! * **Send** — the material (full RS network) or texture selected in the
//!   wired Explorer, into `/mat`, or — in Solaris — into the Material
//!   Library LOP active in Houdini, for Redshift, Karma, MaterialX or Arnold.
//!
//! Connection, requests and follow-ups live in `host.hou` (shared with the
//! Project Browser); nothing here waits on the socket.

use std::path::{Path, PathBuf};

use backpack_core::houdini::{self, Context, Renderer};
use backpack_core::pipeline::{EntityKind, SceneGroup, VersionInfo, scenes};
use backpack_core::plant;
use backpack_core::pyfs;
use egui::{Id, RichText, Ui};

use crate::extension::{Extension, Slot};
use crate::host::{Host, Item};
use crate::hou::After;
use crate::icons::Icon;
use crate::theme;
use crate::util;
use crate::widgets::{Kind, Seg, Tone, badge, button, caption, divider, modal, modal_title, segmented, text_field};

const OFFLINE_HELP: &str = "Backpack for Houdini is not running.\n\
                            In Houdini, open the Backpack shelf and press Start Backpack.";

/// Saving the open scene as a version: where to, and its comment.
struct SaveDialog {
    path: PathBuf,
    title: String,
    comment: String,
    from: String,
}

#[derive(Default)]
pub struct Houdini {
    save: Option<SaveDialog>,
    /// The shot an unsaved / outside scene is saved into.
    shot: Option<String>,
    /// LOD a Quixel plant is built at.
    plant_lod: u32,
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
        let Some(session) = host.hou.session().filter(|s| s.protocol >= 2) else {
            ui.label(
                RichText::new("Update Backpack for Houdini to save scene versions from here (protocol 2).")
                    .size(11.5)
                    .color(pal.muted),
            );
            return;
        };
        caption(ui, &pal, "Open in Houdini");
        ui.add_space(2.0);
        let name = if session.has_file() { pyfs::file_name(Path::new(&session.hip)) } else { "untitled.hip".into() };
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
                    .add_enabled_ui(!host.hou.busy(), |ui| button(ui, &pal, Kind::Primary, Some(Icon::Plus), &text))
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
                    egui::ComboBox::from_id_salt("houdini-shot").selected_text(&current).width(140.0).show_ui(
                        ui,
                        |ui| {
                            for e in &shots {
                                ui.selectable_value(&mut self.shot, Some(e.name.clone()), &e.name);
                            }
                        },
                    );
                    let Some(entity) = shots.iter().find(|e| e.name == current) else { return };
                    let project_name = scan.as_ref().map(|s| s.name.clone()).unwrap_or_default();
                    let Some(mut path) =
                        scenes::new_scene_path(&host.pipe.cfg, &project_name, &entity.dir, &entity.name, "", "houdini")
                    else {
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
                        .add_enabled_ui(!host.hou.busy(), |ui| {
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
        let r = modal(ui.ctx(), &pal, Id::new("houdini-save"), 420.0, |ui| {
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
                go |= button(ui, &pal, Kind::Primary, None, "Save in Houdini").clicked();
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
            host.hou.send(
                "Saving in Houdini",
                payload,
                After::RecordVersion { project: project.to_path_buf(), info },
                &host.ctx.clone(),
            );
            self.save = None;
        } else if close {
            self.save = None;
        }
    }

    fn send_section(&mut self, ui: &mut Ui, host: &mut Host, me: &str) {
        let pal = host.palette;
        let online = host.hou.online();
        caption(ui, &pal, "Send to Houdini");
        ui.add_space(4.0);
        // What would be sent: a material, or a single texture, selected in
        // the Explorer wired into this panel.
        let pane = host.pane_for(me);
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
                let action = if host.hou.context == Context::Stage { "Build in Solaris" } else { "Build RS Material" };
                (
                    Some(houdini::material_from_scan(m)),
                    m.name.clone(),
                    util::plural(m.maps.len(), "map", "maps"),
                    action,
                )
            }
            Some(Item::Asset(a)) if a.asset_type == "texture" => {
                let sub = if a.sub_type.is_empty() { "albedo" } else { a.sub_type.as_str() };
                (Some(houdini::image_from_scan(a)), a.filename.clone(), sub.to_string(), "Add to RS Builder")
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
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let r = ui
                .add_enabled_ui(online && !host.hou.busy(), |ui| {
                    button(ui, &pal, Kind::Primary, Some(Icon::Send), action)
                })
                .inner;
            let r = if online { r } else { r.on_disabled_hover_text(OFFLINE_HELP) };
            if r.clicked() {
                let payload = houdini::with_library(payload, host.root.as_deref());
                let payload = if is_material {
                    houdini::with_context(payload, host.hou.context, host.hou.renderer)
                } else {
                    payload
                };
                host.hou.send(name.clone(), payload, After::Nothing, &host.ctx.clone());
            }
            if is_material {
                let targets = [Seg::Text("/mat"), Seg::Text("Solaris")];
                let current = usize::from(host.hou.context == Context::Stage);
                if let Some(i) = segmented(ui, &pal, "houdini-context", &targets, Some(current), true) {
                    host.hou.context = if i == 1 { Context::Stage } else { Context::Obj };
                }
            }
        });
        if is_material && host.hou.context == Context::Stage {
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
        let online = host.hou.online();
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
        if let Some(i) = segmented(ui, &pal, "houdini-plant-lod", &segs, Some(self.plant_lod as usize), true) {
            self.plant_lod = i as u32;
        }
        ui.add_space(6.0);
        let renderers = Renderer::ALL.map(|r| Seg::Text(r.label()));
        let current = Renderer::ALL.iter().position(|r| *r == host.hou.renderer);
        if let Some(i) = segmented(ui, &pal, "houdini-renderer", &renderers, current, true) {
            host.hou.renderer = Renderer::ALL[i];
        }
        ui.add_space(6.0);
        let r = ui
            .add_enabled_ui(online && !host.hou.busy(), |ui| {
                button(ui, &pal, Kind::Primary, Some(Icon::Send), "Build plant in Solaris")
            })
            .inner;
        let r = if online { r } else { r.on_disabled_hover_text(OFFLINE_HELP) };
        if r.clicked() {
            // Reads the texture folders: only on the click, never per frame.
            let payload = match host.pane_for(me).and_then(|p| p.item(path)) {
                Some(Item::Material(m)) => houdini::plant_payload(m, self.plant_lod, host.hou.renderer),
                _ => None,
            };
            if let Some(payload) = payload {
                let payload = houdini::with_library(payload, host.root.as_deref());
                host.hou.send(name.to_string(), payload, After::Nothing, &host.ctx.clone());
            }
        }
        ui.label(
            RichText::new(
                "Makes /stage/<plant>: every variation as a prototype (LOD changeable on the subnet),                  its materials, and a Point Instancer picking prototypes by the point attribute s@variant.",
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
        "Houdini".into()
    }

    fn default_slot(&self) -> Slot {
        Slot::RightBottom
    }

    fn ui(&mut self, ui: &mut Ui, host: &mut Host, me: &str) {
        host.hou.ensure_started(ui.ctx());
        let pal = host.palette;
        let online = host.hou.online();
        ui.horizontal(|ui| {
            if online {
                badge(ui, &pal, Some(Icon::Check), "Connected", Tone::Ok);
                if let Some(v) = host.hou.session().map(|s| s.houdini).filter(|v| !v.is_empty()) {
                    ui.label(RichText::new(format!("Houdini {v}")).size(11.5).color(pal.muted));
                }
            } else {
                badge(ui, &pal, None, "Offline", Tone::Neutral);
            }
            if host.hou.busy() {
                ui.add(egui::Spinner::new().size(12.0).color(pal.muted));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let address = format!("127.0.0.1:{}", houdini::PORT);
                ui.label(RichText::new(address).font(theme::mono(10.5)).color(pal.faint));
            });
        });
        ui.add_space(6.0);
        if !online {
            ui.label(RichText::new(OFFLINE_HELP).size(11.5).color(pal.muted));
            ui.add_space(8.0);
        } else {
            self.scene_section(ui, host);
            divider(ui, &pal);
        }
        self.send_section(ui, host, me);
    }
}
