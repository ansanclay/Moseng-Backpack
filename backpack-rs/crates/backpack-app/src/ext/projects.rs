//! Projects: open or scaffold a project folder and browse it in the Explorer.

use egui::{RichText, Ui};

use crate::event::Event;
use crate::extension::{Extension, Slot};
use crate::host::{Host, Source};
use crate::util;
use crate::widgets::folder_tree;

#[derive(Default)]
pub struct Projects {
    new_name: String,
    error: Option<String>,
}

impl Extension for Projects {
    fn id(&self) -> &'static str {
        "projects"
    }

    fn title(&self, _host: &Host) -> String {
        "Projects".into()
    }

    fn default_slot(&self) -> Slot {
        Slot::Left
    }

    fn on_event(&mut self, event: &Event, _host: &mut Host) {
        if *event == Event::ProjectChanged {
            self.error = None;
        }
    }

    fn ui(&mut self, ui: &mut Ui, host: &mut Host) {
        let weak = host.palette.weak;
        let Some(project_root) = host.project_root.clone() else {
            ui.label(RichText::new("No project open.").color(weak));
            ui.add_space(4.0);
            if ui.button("Open project folder…").clicked()
                && let Some(dir) = rfd::FileDialog::new().set_title("Open Project Folder").pick_folder()
            {
                host.open_project(dir);
            }
            ui.add_space(8.0);
            ui.label(RichText::new("New project").strong());
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut self.new_name).hint_text("Project name").desired_width(150.0));
                let ok = !self.new_name.trim().is_empty();
                if ui.add_enabled(ok, egui::Button::new("Create in…")).clicked()
                    && let Some(parent) =
                        rfd::FileDialog::new().set_title("Choose location for the new project").pick_folder()
                {
                    match host.new_project(&parent, self.new_name.trim()) {
                        Ok(()) => self.new_name.clear(),
                        Err(e) => self.error = Some(e),
                    }
                }
            });
            if let Some(e) = &self.error {
                ui.colored_label(host.palette.danger, e);
            }
            ui.add_space(4.0);
            ui.label(RichText::new("Template folders:").color(weak));
            for t in &host.settings.project_template {
                ui.label(RichText::new(format!("  {t}")).color(weak).small());
            }
            return;
        };

        ui.horizontal(|ui| {
            ui.label(RichText::new(backpack_core::pyfs::file_name(&project_root)).strong());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.small_button("Close").clicked() {
                    host.close_project();
                }
                if ui.small_button("Reload").clicked() {
                    host.reload_project_tree();
                }
                if ui.small_button("Reveal").clicked() {
                    util::open_path(&project_root);
                }
            });
        });
        ui.label(RichText::new(project_root.display().to_string()).color(weak).small());
        if ui.checkbox(&mut host.include_subfolders, "Include sub-folders").changed()
            && host.location.as_ref().is_some_and(|l| l.source == Source::Project)
        {
            host.rescan();
        }
        ui.separator();
        let Some(tree) = host.project.as_ref() else { return };
        let current = host.location.as_ref().filter(|l| l.source == Source::Project).map(|l| l.node.disk_path.clone());
        let action = folder_tree(ui, tree, current.as_deref(), "project", false);
        if let Some(path) = action.reveal {
            util::open_path(&path);
        }
        if let Some(node) = action.opened {
            host.open_location(node, Source::Project);
        }
    }
}
