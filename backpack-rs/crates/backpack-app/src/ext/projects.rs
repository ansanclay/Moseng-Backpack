//! Projects: open or scaffold a project folder and browse it in the Explorer.
//! In Project mode the first Library shows this panel (see `app.rs`).

use std::path::{Path, PathBuf};

use egui::{RichText, Ui};

use crate::event::Event;
use crate::extension::{Extension, Slot};
use crate::host::{Host, Mode, Source};
use crate::icons::Icon;
use crate::theme;
use crate::util;
use crate::widgets::{Kind, Row, button, caption, empty_state, folder_tree, list_row, menu, text_field};

#[derive(Default)]
pub struct Projects {
    /// The "New" name form is open.
    creating: bool,
    new_name: String,
    error: Option<String>,
    /// A recent project whose folder is gone.
    missing: Option<String>,
}

/// The recent projects other than the open one, as list rows; the one
/// clicked.
fn recent_rows(ui: &mut Ui, host: &Host, me: &str) -> Option<PathBuf> {
    let pal = host.palette;
    let mut picked = None;
    for path in host.recent_projects.iter().filter(|p| Some(*p) != host.project_root.as_ref()) {
        let name = backpack_core::pyfs::file_name(path);
        let row = Row { icon: Some(Icon::Folder), label: &name, ..Default::default() };
        if list_row(ui, &pal, (me, "recent", path), row).on_hover_text(path.display().to_string()).clicked() {
            picked = Some(path.clone());
        }
    }
    picked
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
            self.missing = None;
        }
    }

    fn ui(&mut self, ui: &mut Ui, host: &mut Host, me: &str) {
        let pal = host.palette;
        let mut reopen: Option<PathBuf> = None;
        // The open project, and the actions on it.
        if let Some(root) = host.project_root.clone() {
            ui.label(RichText::new(backpack_core::pyfs::file_name(&root)).font(theme::medium(13.5)).color(pal.text));
            ui.add(
                egui::Label::new(RichText::new(root.display().to_string()).font(theme::mono(10.5)).color(pal.faint))
                    .truncate(),
            );
        }
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            if button(ui, &pal, Kind::Outline, Some(Icon::Folder), "Open")
                .on_hover_text("Open an existing project folder")
                .clicked()
                && let Some(dir) = rfd::FileDialog::new().set_title("Open Project Folder").pick_folder()
            {
                host.open_project(dir);
            }
            if button(ui, &pal, Kind::Outline, Some(Icon::Plus), "New")
                .on_hover_text("Create a new project from your template")
                .clicked()
            {
                self.creating = !self.creating;
                self.error = None;
            }
            let others = host.recent_projects.iter().any(|p| Some(p) != host.project_root.as_ref());
            if host.project_root.is_some() && others {
                let recent = button(ui, &pal, Kind::Ghost, Some(Icon::Clock), "Recent")
                    .on_hover_text("Switch to a project opened lately");
                egui::Popup::menu(&recent).show(|ui| {
                    menu(ui, 240.0);
                    if let Some(path) = recent_rows(ui, host, me) {
                        reopen = Some(path);
                        ui.close();
                    }
                });
            }
            if let Some(root) = host.project_root.clone() {
                if button(ui, &pal, Kind::Ghost, None, "Reveal").clicked() {
                    util::open_path(&root);
                }
                if button(ui, &pal, Kind::Ghost, None, "Reload").clicked() {
                    host.reload_project_tree();
                }
                if button(ui, &pal, Kind::Ghost, None, "Close").clicked() {
                    host.close_project();
                }
            }
        });
        if let Some(m) = &self.missing {
            ui.label(RichText::new(m).size(11.5).color(pal.warn));
        }
        if self.creating {
            ui.add_space(4.0);
            caption(ui, &pal, "New project");
            ui.horizontal(|ui| {
                text_field(ui, &mut self.new_name, "Project name", 170.0);
                let named = !self.new_name.trim().is_empty();
                let create = ui.add_enabled_ui(named, |ui| button(ui, &pal, Kind::Primary, None, "Create in…")).inner;
                if create.clicked()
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
                ui.label(RichText::new(e).color(pal.danger));
            }
            ui.label(RichText::new("Template folders").size(11.5).color(pal.muted));
            for t in &host.settings.project_template {
                ui.label(RichText::new(format!("  {t}")).font(theme::mono(10.5)).color(pal.faint));
            }
        }
        ui.add_space(6.0);
        let Some(tree) = host.project.as_ref() else {
            if host.recent_projects.is_empty() {
                empty_state(
                    ui,
                    &pal,
                    Icon::Folder,
                    "No project open",
                    "Open a project folder, or create one from your template.",
                );
            } else {
                caption(ui, &pal, "Recent projects");
                ui.add_space(2.0);
                reopen = recent_rows(ui, host, me);
            }
            self.open_recent(host, reopen);
            return;
        };
        // The Project Browser (in the Explorer, Project mode), then the folders
        // whose files the Explorer shows instead.
        let browsing = host.mode == Mode::Project && !host.project_files;
        let row = Row { icon: Some(Icon::Film), label: "Project Browser", selected: browsing, ..Default::default() };
        let to_browser = list_row(ui, &pal, (me, "browser"), row)
            .on_hover_text("Shots, scene versions, caches and renders")
            .clicked();
        ui.add_space(2.0);
        let current = if browsing { None } else { host.source_selection(me).map(Path::to_path_buf) };
        let action = folder_tree(ui, &pal, tree, current.as_deref(), me, false);
        if to_browser {
            host.set_mode(Mode::Project);
        }
        if let Some(path) = action.reveal {
            util::open_path(&path);
        }
        if let Some(node) = action.opened {
            host.select_source(me, node, Source::Project);
        }
        self.open_recent(host, reopen);
    }
}

impl Projects {
    /// Open a project picked from the recent list (forgotten if its folder
    /// is gone).
    fn open_recent(&mut self, host: &mut Host, path: Option<PathBuf>) {
        let Some(path) = path else { return };
        if path.is_dir() {
            host.open_project(path);
        } else {
            self.missing = Some(format!("Not found, removed from the list: {}", path.display()));
            host.forget_project(&path);
        }
    }
}
