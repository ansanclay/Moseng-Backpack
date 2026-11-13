//! Library: the BACKPACK folder tree. Picking a folder opens it in every
//! Explorer wired to this instance (its `address` output).

use std::path::Path;

use backpack_core::folder_model;
use egui::{RichText, Ui};

use crate::extension::{Extension, Slot};
use crate::host::{Host, Source};
use crate::icons::Icon;
use crate::util;
use crate::widgets::{Kind, button, caption, empty_state, folder_tree, text_field};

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
        let Some(tree) = host.library.as_ref() else {
            empty_state(ui, &pal, Icon::Archive, "No library yet", "Choose the drive that holds your BACKPACK folder.");
            ui.vertical_centered(|ui| {
                ui.add_space(10.0);
                if button(ui, &pal, Kind::Outline, Some(Icon::Sliders), "Open Settings").clicked() {
                    host.request_settings = true;
                }
            });
            return;
        };
        let current = host.source_selection(me).map(Path::to_path_buf);
        let action = folder_tree(ui, &pal, tree, current.as_deref(), me, true);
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
            ui.add_space(8.0);
            caption(ui, &pal, &format!("New folder in {cat}"));
            ui.add_space(3.0);
            let r = text_field(ui, name, "Folder name", f32::INFINITY);
            let mut submit = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            let mut cancel = false;
            ui.horizontal(|ui| {
                submit |= button(ui, &pal, Kind::Outline, Some(Icon::Plus), "Create").clicked();
                cancel = button(ui, &pal, Kind::Ghost, None, "Cancel").clicked();
            });
            if let Some(e) = &self.error {
                ui.label(RichText::new(e).color(pal.danger));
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
