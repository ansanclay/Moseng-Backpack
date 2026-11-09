//! Projects: open or scaffold a project folder and browse it in the Explorer.

use egui::{RichText, Ui};

use crate::event::Event;
use crate::extension::{Extension, Slot};
use crate::host::{Host, Source};
use crate::theme;
use crate::util;
use crate::widgets::{folder_tree, primary_button, section_title};

#[derive(Default)]
pub struct Projects {
    /// The "+ New" name form is open.
    creating: bool,
    new_name: String,
    error: Option<String>,
}

impl Extension for Projects {
    fn kind(&self) -> &'static str {
        "projects"
    }

    fn title(&self, _host: &Host, _me: &str) -> String {
        "Projects".into()
    }

    fn default_slot(&self) -> Slot {
        Slot::Left
    }

    fn on_event(&mut self, event: &Event, _host: &mut Host, _me: &str) {
        if *event == Event::ProjectChanged {
            self.error = None;
        }
    }

    fn ui(&mut self, ui: &mut Ui, host: &mut Host, me: &str) {
        let pal = host.palette;
        // Python's header row: "PROJECT" + Open + "+ New".
        ui.horizontal(|ui| {
            ui.add_space(8.0);
            section_title(ui, &pal, "Project");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if primary_button(ui, &pal, "+ New").on_hover_text("Create a new project from your template").clicked()
                {
                    self.creating = !self.creating;
                    self.error = None;
                }
                let open =
                    egui::Button::new(RichText::new("Open").size(11.0).color(pal.text_low)).frame_when_inactive(false);
                if ui.add(open).on_hover_text("Open an existing project folder").clicked()
                    && let Some(dir) = rfd::FileDialog::new().set_title("Open Project Folder").pick_folder()
                {
                    host.open_project(dir);
                }
            });
        });
        // Project name / hint line.
        let name = host
            .project_root
            .as_ref()
            .map(|p| backpack_core::pyfs::file_name(p))
            .unwrap_or_else(|| "No project open".into());
        ui.horizontal(|ui| {
            ui.add_space(8.0);
            ui.label(RichText::new(name).font(theme::mono(11.0)).color(pal.slate));
            if let Some(root) = host.project_root.clone() {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let small = |t: &str| {
                        egui::Button::new(RichText::new(t).size(10.5).color(pal.text_low)).frame_when_inactive(false)
                    };
                    if ui.add(small("Close")).clicked() {
                        host.close_project();
                    }
                    if ui.add(small("Reload")).clicked() {
                        host.reload_project_tree();
                    }
                    if ui.add(small("Reveal")).on_hover_text(root.display().to_string()).clicked() {
                        util::open_path(&root);
                    }
                });
            }
        });
        if self.creating {
            ui.horizontal(|ui| {
                ui.add_space(8.0);
                ui.add(egui::TextEdit::singleline(&mut self.new_name).hint_text("Project name").desired_width(150.0));
                let ok = !self.new_name.trim().is_empty();
                if ui.add_enabled(ok, egui::Button::new("Create in…")).clicked()
                    && let Some(parent) =
                        rfd::FileDialog::new().set_title("Choose location for the new project").pick_folder()
                {
                    match host.new_project(&parent, self.new_name.trim()) {
                        Ok(()) => {
                            self.new_name.clear();
                            self.creating = false;
                        }
                        Err(e) => self.error = Some(e),
                    }
                }
            });
            if let Some(e) = &self.error {
                ui.colored_label(pal.danger, e);
            }
        }
        ui.add_space(4.0);
        let Some(tree) = host.project.as_ref() else {
            ui.add_space(8.0);
            ui.label(RichText::new("Template folders:").small().color(pal.text_low));
            for t in &host.settings.project_template {
                ui.label(RichText::new(format!("  {t}")).font(theme::mono(10.5)).color(pal.slate));
            }
            return;
        };
        let current = host.source_selection(me).map(|p| p.to_path_buf());
        let action = folder_tree(ui, &pal, tree, current.as_deref(), false);
        if let Some(path) = action.reveal {
            util::open_path(&path);
        }
        if let Some(node) = action.opened {
            host.select_source(me, node, Source::Project);
        }
    }
}
