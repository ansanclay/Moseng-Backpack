//! Library: the BACKPACK folder tree. Picking a folder opens it in every
//! Explorer wired to this instance (its `address` output).

use backpack_core::folder_model;
use egui::{RichText, Ui};

use crate::event::Event;
use crate::extension::{Extension, Slot};
use crate::host::{Host, Source};
use crate::util;
use crate::widgets::{folder_tree, primary_button, section_title};

#[derive(Default)]
pub struct Library {
    /// (category disk name, new folder name) while the "New sub-folder" form is open.
    new_folder: Option<(String, String)>,
    error: Option<String>,
}

impl Extension for Library {
    fn kind(&self) -> &'static str {
        "library"
    }

    fn title(&self, _host: &Host, _me: &str) -> String {
        "Library".into()
    }

    fn default_slot(&self) -> Slot {
        Slot::Left
    }

    fn ui(&mut self, ui: &mut Ui, host: &mut Host, me: &str) {
        let pal = host.palette;
        // Python's header row: "ASSETS" + "+ Import".
        ui.horizontal(|ui| {
            ui.add_space(8.0);
            section_title(ui, &pal, "Assets");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if primary_button(ui, &pal, "+ Import").on_hover_text("Import files into the library").clicked()
                    && let Some(files) = rfd::FileDialog::new().set_title("Select files to import").pick_files()
                {
                    host.emit(Event::ImportRequested(files));
                }
            });
        });
        ui.add_space(4.0);
        let Some(tree) = host.library.as_ref() else {
            ui.label(RichText::new("No library drive selected.").color(host.palette.weak));
            if ui.button("Settings…").clicked() {
                host.request_settings = true;
            }
            return;
        };
        let current = host.source_selection(me).map(|p| p.to_path_buf());
        let action = folder_tree(ui, &pal, tree, current.as_deref(), true);
        if let Some(path) = action.reveal {
            util::open_path(&path);
        }
        if let Some(cat) = action.new_subfolder {
            self.new_folder = Some((cat, String::new()));
            self.error = None;
        }
        if let Some(node) = action.opened {
            host.select_source(me, node, Source::Library);
        }

        if let Some((cat, name)) = &mut self.new_folder {
            ui.separator();
            ui.label(format!("New folder in {cat}:"));
            let mut submit = false;
            let mut cancel = false;
            ui.horizontal(|ui| {
                let r = ui.text_edit_singleline(name);
                submit = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                submit |= ui.button("Create").clicked();
                cancel = ui.button("Cancel").clicked();
            });
            if let Some(e) = &self.error {
                ui.colored_label(host.palette.danger, e);
            }
            let name = name.trim().to_string();
            if submit && !name.is_empty() {
                let cat = cat.clone();
                match host.root.clone().map(|r| folder_model::add_user_folder(&r, &cat, &name)) {
                    Some(Ok(())) => {
                        self.new_folder = None;
                        host.reload_library_tree();
                    }
                    Some(Err(e)) => self.error = Some(e.to_string()),
                    None => self.new_folder = None,
                }
            } else if cancel {
                self.new_folder = None;
            }
        }
    }
}
