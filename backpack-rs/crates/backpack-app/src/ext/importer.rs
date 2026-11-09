//! Importer: drop files/folders on the window (or pick them), review the
//! detected type and PBR groups, choose a destination folder (defaults to
//! the Explorer's open folder) and copy them in.

use std::path::PathBuf;

use backpack_core::folder_model::ScanMode;
use backpack_core::import::{self, ImportKind, ImportPlan};
use backpack_core::{map_detector, pyfs};
use egui::{RichText, Ui};

use crate::event::Event;
use crate::extension::{Extension, Slot};
use crate::host::Host;

#[derive(Default)]
pub struct Importer {
    plan: Option<ImportPlan>,
    kind: Option<ImportKind>,
    dest: Option<PathBuf>,
    subfolder: String,
}

/// A sensible destination: the folder open in the Explorer wired into this
/// Importer (`target` port) if it can hold files, else the first library
/// folder whose scan mode matches the detected kind.
fn default_dest(host: &Host, me: &str, kind: ImportKind) -> Option<PathBuf> {
    let open = host.pane_for(me).and_then(|p| p.location.as_ref());
    if let Some(loc) = open.filter(|l| l.node.scan_mode != ScanMode::None) {
        return Some(loc.node.disk_path.clone());
    }
    let want = match kind {
        ImportKind::Material => ScanMode::Materials,
        ImportKind::Texture => ScanMode::Texture,
        ImportKind::Gobo => ScanMode::Gobo,
        ImportKind::Other => ScanMode::Texture,
    };
    host.import_targets().into_iter().find(|(_, _, m)| *m == want).map(|(p, _, _)| p)
}

impl Importer {
    fn set_sources(&mut self, paths: Vec<PathBuf>, host: &Host, me: &str) {
        let mut sources = self.plan.take().map(|p| p.sources).unwrap_or_default();
        for p in paths {
            if !sources.contains(&p) {
                sources.push(p);
            }
        }
        let plan = import::plan_import(&sources);
        let kind = plan.auto_kind;
        if self.dest.is_none() {
            self.dest = default_dest(host, me, kind);
        }
        self.kind = Some(kind);
        self.plan = Some(plan);
    }

    fn clear(&mut self) {
        self.plan = None;
        self.kind = None;
    }
}

impl Extension for Importer {
    fn kind(&self) -> &'static str {
        "importer"
    }

    fn title(&self, _host: &Host, _me: &str) -> String {
        match &self.plan {
            Some(p) => format!("Import ({})", p.files.len()),
            None => "Import".into(),
        }
    }

    fn default_slot(&self) -> Slot {
        Slot::Right
    }

    fn on_event(&mut self, event: &Event, host: &mut Host, me: &str) {
        match event {
            // Window drops go to the first Importer (it always exists).
            Event::ImportRequested(paths) if me == "importer" => {
                self.set_sources(paths.clone(), host, me);
                host.emit(Event::FocusExtension("importer"));
            }
            Event::FolderOpened(e) if self.plan.is_none() && host.explorer_for(me) == Some(e.as_str()) => {
                self.dest = None;
            }
            Event::WiringChanged if self.plan.is_none() => {
                self.dest = None;
            }
            _ => {}
        }
    }

    fn ui(&mut self, ui: &mut Ui, host: &mut Host, me: &str) {
        let pal = host.palette;
        ui.horizontal(|ui| {
            if ui.button("Add files…").clicked()
                && let Some(files) = rfd::FileDialog::new().set_title("Select files to import").pick_files()
            {
                self.set_sources(files, host, me);
            }
            if ui.button("Add folder…").clicked()
                && let Some(dir) = rfd::FileDialog::new().set_title("Select a folder to import").pick_folder()
            {
                self.set_sources(vec![dir], host, me);
            }
            if self.plan.is_some() && ui.button("Clear").clicked() {
                self.clear();
            }
        });
        let Some(plan) = &self.plan else {
            ui.add_space(12.0);
            ui.label(RichText::new("Drop files or folders anywhere on the window to import them.").color(pal.weak));
            return;
        };

        ui.add_space(4.0);
        ui.label(format!("{} file(s) from {} source(s)", plan.files.len(), plan.sources.len()));
        for f in plan.files.iter().take(6) {
            ui.label(RichText::new(pyfs::file_name(f)).small().color(pal.weak));
        }
        if plan.files.len() > 6 {
            ui.label(RichText::new(format!("… {} more", plan.files.len() - 6)).small().color(pal.weak));
        }

        ui.add_space(6.0);
        ui.label(RichText::new("Import as").strong());
        let mut kind = self.kind.unwrap_or(plan.auto_kind);
        ui.horizontal_wrapped(|ui| {
            for k in [ImportKind::Material, ImportKind::Texture, ImportKind::Gobo, ImportKind::Other] {
                let label =
                    if k == plan.auto_kind { format!("{} (detected)", k.label()) } else { k.label().to_string() };
                ui.radio_value(&mut kind, k, label);
            }
        });
        self.kind = Some(kind);

        if kind == ImportKind::Material {
            if plan.groups.is_empty() {
                ui.label(RichText::new("No PBR groups detected — each source becomes one material.").color(pal.weak));
            } else {
                egui::CollapsingHeader::new(format!("{} material(s)", plan.groups.len())).default_open(true).show(
                    ui,
                    |ui| {
                        for (name, maps) in &plan.groups {
                            let known = import::known_maps(maps);
                            let subs: Vec<&str> = map_detector::sort_maps(maps)
                                .iter()
                                .map(|(k, _)| map_detector::label_for(k).unwrap_or("other"))
                                .collect();
                            let mark = if known >= 2 { "✓" } else { "⚠" };
                            ui.label(format!("{mark} {name}"));
                            ui.label(RichText::new(subs.join(", ")).small().color(pal.weak));
                        }
                    },
                );
            }
        }

        ui.add_space(6.0);
        ui.label(RichText::new("Destination").strong());
        let targets = host.import_targets();
        let current_label = self
            .dest
            .as_ref()
            .and_then(|d| targets.iter().find(|(p, _, _)| pyfs::same_path(p, d)).map(|(_, l, _)| l.clone()))
            .or_else(|| self.dest.as_ref().map(|d| d.display().to_string()))
            .unwrap_or_else(|| "Choose a folder…".into());
        egui::ComboBox::from_id_salt("import-dest")
            .selected_text(current_label)
            .width(ui.available_width().min(320.0))
            .show_ui(ui, |ui| {
                for (path, label, _) in &targets {
                    let selected = self.dest.as_ref().is_some_and(|d| pyfs::same_path(d, path));
                    if ui.selectable_label(selected, label).clicked() {
                        self.dest = Some(path.clone());
                    }
                }
            });
        ui.horizontal(|ui| {
            ui.label("Sub-folder");
            ui.add(
                egui::TextEdit::singleline(&mut self.subfolder)
                    .hint_text("optional, e.g. SOURCE_Poliigon")
                    .desired_width(180.0),
            );
        });
        let final_dest = self.dest.as_ref().map(|d| {
            let sub = self.subfolder.trim().trim_matches(|c| c == '/' || c == '\\');
            if sub.is_empty() { d.clone() } else { d.join(sub) }
        });
        if let Some(d) = &final_dest {
            ui.label(RichText::new(format!("→ {}", d.display())).small().color(pal.weak));
        }

        ui.add_space(8.0);
        let can = final_dest.is_some() && !host.job_running() && !plan.files.is_empty();
        let label = format!("Import {} file(s)", plan.files.len());
        if ui.add_enabled(can, egui::Button::new(RichText::new(label).strong())).clicked()
            && let (Some(plan), Some(dest)) = (self.plan.take(), final_dest)
        {
            host.start_import(plan, kind, dest);
            self.kind = None;
        }
        if host.job_running() {
            ui.label(RichText::new("A background job is running…").small().color(pal.weak));
        }
    }
}
