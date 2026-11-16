//! Sequence Namer: batch-rename PNG / EXR frame sequences — and the folders
//! they are in — by striking parts out of the name
//! (`261109_Sequence_in_fin_00123` → `Sequence_in_00123`) or replacing text.
//!
//! Pick a folder (or take the one open in the Explorer wired into this
//! panel); its sequences are listed, the parts of their names become chips,
//! and the preview shows exactly what would be renamed before anything is.
//! Listing and planning read the disk, so both run on a worker thread; the
//! renaming itself is a host job.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};

use backpack_core::seqname::{self, Plan, Rule, Sequence};
use egui::{Align2, CornerRadius, FontId, RichText, Sense, Stroke, StrokeKind, Ui, vec2};

use crate::event::Event;
use crate::extension::{Extension, Slot};
use crate::host::Host;
use crate::icons::{self, Icon};
use crate::theme::{self, Palette, mix};
use crate::util;
use crate::widgets::{
    Kind, Row, button, caption, check_row, divider, empty_state, fade, list_row, section, text_field,
};

enum Msg {
    Scanned(u64, Vec<Sequence>),
    Planned(u64, Plan),
}

pub struct SeqNamer {
    folder: Option<PathBuf>,
    subfolders: bool,
    sequences: Vec<Sequence>,
    /// Which sequences the rule applies to (parallel to `sequences`).
    checked: Vec<bool>,
    rule: Rule,
    rename_folders: bool,
    plan: Plan,
    scanning: bool,
    /// Newest request of each kind; older answers are dropped.
    scan_gen: u64,
    plan_gen: u64,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    /// Where `folder` will be once the running rename has renamed it.
    moved_to: Option<PathBuf>,
    /// A rename started here is running: start afresh when it is done.
    renaming: bool,
}

impl Default for SeqNamer {
    fn default() -> Self {
        let (tx, rx) = channel();
        Self {
            folder: None,
            subfolders: true,
            sequences: Vec::new(),
            checked: Vec::new(),
            rule: Rule::default(),
            rename_folders: true,
            plan: Plan::default(),
            scanning: false,
            scan_gen: 0,
            plan_gen: 0,
            tx,
            rx,
            moved_to: None,
            renaming: false,
        }
    }
}

/// A name part: click to strike it out of every name.
fn chip(ui: &mut Ui, pal: &Palette, text: &str, removed: bool) -> egui::Response {
    let g = ui.painter().layout_no_wrap(text.to_string(), theme::mono(12.0), egui::Color32::PLACEHOLDER);
    let (rect, resp) = ui.allocate_exact_size(vec2(g.size().x + 18.0, 26.0), Sense::click());
    let h = fade(ui.ctx(), resp.id.with("h"), resp.hovered());
    let r = fade(ui.ctx(), resp.id.with("r"), removed);
    let p = ui.painter();
    let radius = CornerRadius::same(7);
    p.rect_filled(rect, radius, mix(mix(pal.inset, pal.hover, h), mix(pal.card, pal.danger, 0.14), r));
    let outline = mix(mix(pal.border, pal.border_strong, h), mix(pal.card, pal.danger, 0.55), r);
    p.rect_stroke(rect, radius, Stroke::new(1.0, outline), StrokeKind::Inside);
    let ink = mix(mix(pal.text_2, pal.text, h), pal.danger, r);
    let pos = rect.center() - g.size() / 2.0;
    let width = g.size().x;
    p.galley(pos, g, ink);
    if r > 0.0 {
        let y = rect.center().y + 0.5;
        p.hline((pos.x - 2.0)..=(pos.x - 2.0 + (width + 4.0) * r), y, Stroke::new(1.2, pal.danger));
    }
    resp
}

/// `old  →  new` in mono, the old name muted.
fn rename_row(ui: &mut Ui, pal: &Palette, icon: Icon, from: &str, to: &str) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 42.0), Sense::hover());
    let p = ui.painter_at(rect);
    icons::paint(&p, icon, egui::pos2(rect.left() + 15.0, rect.center().y), 14.0, pal.muted);
    let (x, w) = (rect.left() + 30.0, rect.width() - 38.0);
    let old = util::truncated(&p, from, theme::mono(11.0), pal.muted, w);
    p.galley(egui::pos2(x, rect.top() + 5.0), old, pal.muted);
    let new = util::truncated(&p, to, theme::mono(12.0), pal.text, w - 16.0);
    p.text(egui::pos2(x, rect.top() + 29.0), Align2::LEFT_CENTER, "→", FontId::proportional(12.0), pal.ok);
    p.galley(egui::pos2(x + 16.0, rect.top() + 21.0), new, pal.text);
    p.hline(rect.x_range(), rect.bottom() - 0.5, Stroke::new(1.0, pal.divider));
}

impl SeqNamer {
    fn open(&mut self, folder: PathBuf, host: &Host) {
        self.folder = Some(folder);
        self.rule = Rule::default();
        self.rescan(host);
    }

    /// List the folder's sequences again (off the UI thread).
    fn rescan(&mut self, host: &Host) {
        let Some(folder) = self.folder.clone() else { return };
        self.scan_gen += 1;
        self.scanning = true;
        let (generation, subfolders, tx, ctx) = (self.scan_gen, self.subfolders, self.tx.clone(), host.ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(Msg::Scanned(generation, seqname::find_sequences(&folder, subfolders)));
            ctx.request_repaint();
        });
    }

    fn selected(&self) -> Vec<&Sequence> {
        self.sequences.iter().zip(&self.checked).filter(|(_, on)| **on).map(|(s, _)| s).collect()
    }

    /// Work out again what the rule would rename (off the UI thread).
    fn replan(&mut self, host: &Host) {
        self.plan_gen += 1;
        self.plan = Plan::default();
        if self.rule.is_noop() {
            return;
        }
        let sequences: Vec<Sequence> = self.selected().into_iter().cloned().collect();
        let (generation, rule, folders) = (self.plan_gen, self.rule.clone(), self.rename_folders);
        let (tx, ctx) = (self.tx.clone(), host.ctx.clone());
        std::thread::spawn(move || {
            let plan = seqname::plan(&sequences.iter().collect::<Vec<_>>(), &rule, folders);
            let _ = tx.send(Msg::Planned(generation, plan));
            ctx.request_repaint();
        });
    }

    /// Returns whether the plan must be worked out again.
    fn poll(&mut self) -> bool {
        let mut replan = false;
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                Msg::Scanned(generation, sequences) if generation == self.scan_gen => {
                    self.checked = vec![true; sequences.len()];
                    self.sequences = sequences;
                    self.scanning = false;
                    replan = true;
                }
                Msg::Planned(generation, plan) if generation == self.plan_gen => self.plan = plan,
                _ => {}
            }
        }
        replan
    }

    /// The parts the selected names are made of, in order of appearance.
    fn parts(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for seq in self.selected() {
            let folder = seq.dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let names = [seq.prefix.as_str(), if self.rename_folders { folder.as_str() } else { "" }];
            for (text, _) in names.iter().flat_map(|n| seqname::tokens(n)) {
                if !text.is_empty() && !out.contains(&text) {
                    out.push(text);
                }
            }
        }
        out
    }
}

impl Extension for SeqNamer {
    fn kind(&self) -> &'static str {
        "seqnamer"
    }

    fn title(&self, _host: &Host, _me: &str) -> String {
        "Sequence Namer".into()
    }

    fn default_slot(&self) -> Slot {
        Slot::Right
    }

    fn on_event(&mut self, event: &Event, host: &mut Host, _me: &str) {
        // A rename (or anything else that changed the disk) finished.
        if *event == Event::LibraryChanged && self.folder.is_some() {
            if std::mem::take(&mut self.renaming) {
                self.rule = Rule::default();
            }
            if let Some(to) = self.moved_to.take().filter(|p| p.is_dir()) {
                self.folder = Some(to);
            }
            self.rescan(host);
        }
    }

    fn ui(&mut self, ui: &mut Ui, host: &mut Host, me: &str) {
        let pal = host.palette;
        let mut replan = self.poll();
        let explorer_folder = host.pane_for(me).and_then(|p| p.location.as_ref()).map(|l| l.node.disk_path.clone());

        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            if button(ui, &pal, Kind::Outline, Some(Icon::Folder), "Choose folder…").clicked()
                && let Some(dir) = rfd::FileDialog::new().set_title("Folder with image sequences").pick_folder()
            {
                self.open(dir, host);
            }
            let from_explorer = ui
                .add_enabled_ui(explorer_folder.is_some(), |ui| {
                    button(ui, &pal, Kind::Ghost, None, "Explorer's folder")
                })
                .inner
                .on_hover_text("Use the folder open in the Explorer wired into this panel");
            if from_explorer.clicked()
                && let Some(dir) = explorer_folder
            {
                self.open(dir, host);
            }
        });
        let Some(folder) = self.folder.clone() else {
            empty_state(
                ui,
                &pal,
                Icon::Layers,
                "Rename image sequences",
                "Choose a folder of PNG or EXR frames, then strike out the parts of the name you don't want.",
            );
            return;
        };
        ui.add(
            egui::Label::new(RichText::new(folder.display().to_string()).font(theme::mono(10.5)).color(pal.faint))
                .truncate(),
        );
        ui.spacing_mut().item_spacing.y = 0.0;
        if check_row(ui, &pal, "sub", "Include sub-folders", &mut self.subfolders).changed() {
            self.rescan(host);
        }
        divider(ui, &pal);

        if self.sequences.is_empty() {
            let (title, body) = if self.scanning {
                ("Looking for sequences…", "")
            } else {
                (
                    "No sequences here",
                    "A sequence is two or more PNG or EXR files that differ only in their frame number.",
                )
            };
            empty_state(ui, &pal, Icon::Search, title, body);
            return;
        }

        section(ui, &pal, (me, "seqs"), Icon::Layers, "Sequences", Some(self.sequences.len()), true, |ui| {
            for i in 0..self.sequences.len() {
                let seq = &self.sequences[i];
                let label = seq.pattern();
                let info = format!("{} · {}", seq.range(), util::plural(seq.frames.len(), "frame", "frames"));
                let on = self.checked[i];
                let row = Row {
                    label: &label,
                    trailing: Some(&info),
                    selected: on,
                    check: Some(on),
                    indent: 22.0,
                    ..Default::default()
                };
                let dir = seq.dir.display().to_string();
                if list_row(ui, &pal, ("seq", i), row).on_hover_text(dir).clicked() {
                    self.checked[i] = !on;
                    replan = true;
                }
            }
            ui.add_space(4.0);
        });
        divider(ui, &pal);

        section(ui, &pal, (me, "parts"), Icon::Tag, "Remove parts", None, true, |ui| {
            ui.add_space(2.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(5.0, 5.0);
                ui.add_space(3.0);
                for part in self.parts() {
                    let removed = self.rule.remove.contains(&part);
                    if chip(ui, &pal, &part, removed)
                        .on_hover_text("Click to strike this part out of every name")
                        .clicked()
                    {
                        if removed {
                            self.rule.remove.retain(|p| *p != part);
                        } else {
                            self.rule.remove.push(part);
                        }
                        replan = true;
                    }
                }
            });
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                ui.add_space(8.0);
                caption(ui, &pal, "Or replace text");
            });
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                ui.add_space(8.0);
                let w = ((ui.available_width() - 40.0) / 2.0).clamp(60.0, 220.0);
                replan |= text_field(ui, &mut self.rule.find, "Find", w).changed();
                ui.label(RichText::new("→").color(pal.muted));
                replan |= text_field(ui, &mut self.rule.replace, "Replace with", w).changed();
            });
            ui.add_space(6.0);
            replan |= check_row(ui, &pal, "folders", "Rename the folders too", &mut self.rename_folders).changed();
            ui.add_space(4.0);
        });
        divider(ui, &pal);
        if replan {
            self.replan(host);
        }

        let changes = self.plan.files.len() + self.plan.folders.len();
        section(ui, &pal, (me, "preview"), Icon::Info, "Preview", None, true, |ui| {
            if self.rule.is_noop() {
                ui.label(
                    RichText::new("       Nothing to rename yet — strike out a part above.")
                        .size(11.5)
                        .color(pal.muted),
                );
            } else if self.plan.is_empty() && self.plan.problems.is_empty() {
                ui.label(RichText::new("       No name changes.").size(11.5).color(pal.muted));
            }
            for seq in self.selected() {
                let new_prefix = self.rule.apply(&seq.prefix);
                if new_prefix != seq.prefix {
                    let renamed = Sequence { prefix: new_prefix, ..seq.clone() };
                    rename_row(ui, &pal, Icon::Image, &seq.pattern(), &renamed.pattern());
                }
            }
            let name = |p: &Path| p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            for (from, to) in &self.plan.folders {
                rename_row(ui, &pal, Icon::Folder, &name(from), &name(to));
            }
            for problem in &self.plan.problems {
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.add_space(8.0);
                    ui.label(RichText::new(problem).size(12.0).color(pal.danger));
                });
            }
            ui.add_space(8.0);
        });

        ui.add_space(4.0);
        let text = match (self.plan.files.len(), self.plan.folders.len()) {
            (0, 0) => "Rename".to_string(),
            (f, 0) => format!("Rename {}", util::plural(f, "file", "files")),
            (0, d) => format!("Rename {}", util::plural(d, "folder", "folders")),
            (f, d) => {
                format!("Rename {} and {}", util::plural(f, "file", "files"), util::plural(d, "folder", "folders"))
            }
        };
        let ready = changes > 0 && self.plan.can_apply() && !host.job_running();
        if ui.add_enabled_ui(ready, |ui| button(ui, &pal, Kind::Primary, Some(Icon::Check), &text)).inner.clicked() {
            // If the chosen folder itself is renamed, follow it afterwards.
            self.moved_to = self.plan.folders.iter().find(|(from, _)| *from == folder).map(|(_, to)| to.clone());
            self.renaming = true;
            host.start_rename(std::mem::take(&mut self.plan));
        }
    }
}
