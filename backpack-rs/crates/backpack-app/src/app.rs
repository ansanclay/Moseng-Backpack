//! The app shell: menu, status bar, the dock (Explorer + extension tabs),
//! the Settings window and the per-frame event dispatch.

use std::path::PathBuf;

use backpack_core::settings::AppSettings;
use egui::{Color32, RichText, Ui};
use egui_dock::{DockArea, DockState, NodeIndex, SurfaceIndex, TabViewer};
use serde::{Deserialize, Serialize};

use crate::event::Event;
use crate::explorer::Explorer;
use crate::extension::{self, Extension, Slot};
use crate::host::Host;
use crate::quick_open::QuickOpen;
use crate::theme::{self, Palette};

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Tab {
    Explorer,
    Extension(String),
}

const DOCK_KEY: &str = "dock_layout_v1";
/// Extension ids present when the layout was last saved — anything newer is
/// added at its default slot; panels the user closed stay closed.
const KNOWN_KEY: &str = "known_extensions_v1";

struct SettingsDraft {
    drive: String,
    quixel: bool,
    accent: Color32,
    template: String,
    /// Drive letters present when the window opened (probing A:–Z: every
    /// frame would stall on disconnected network drives).
    drives: Vec<String>,
}

pub struct BackpackApp {
    host: Host,
    explorer: Explorer,
    extensions: Vec<Box<dyn Extension>>,
    dock: DockState<Tab>,
    draft: Option<SettingsDraft>,
    window_size: Option<egui::Vec2>,
    quick_open: QuickOpen,
}

fn default_layout(exts: &[Box<dyn Extension>]) -> DockState<Tab> {
    let tabs = |slot: Slot| -> Vec<Tab> {
        exts.iter().filter(|e| e.default_slot() == slot).map(|e| Tab::Extension(e.id().into())).collect()
    };
    let mut dock = DockState::new(vec![Tab::Explorer]);
    let surface = dock.main_surface_mut();
    let mut center = NodeIndex::root();
    let (left, left_bottom) = (tabs(Slot::Left), tabs(Slot::LeftBottom));
    let (right, right_bottom, bottom) = (tabs(Slot::Right), tabs(Slot::RightBottom), tabs(Slot::Bottom));
    if !left.is_empty() {
        let [c, l] = surface.split_left(center, 0.8, left);
        center = c;
        if !left_bottom.is_empty() {
            surface.split_below(l, 0.58, left_bottom);
        }
    } else if !left_bottom.is_empty() {
        center = surface.split_left(center, 0.8, left_bottom)[0];
    }
    if !right.is_empty() {
        let [c, r] = surface.split_right(center, 0.72, right);
        center = c;
        if !right_bottom.is_empty() {
            surface.split_below(r, 0.72, right_bottom);
        }
    } else if !right_bottom.is_empty() {
        center = surface.split_right(center, 0.72, right_bottom)[0];
    }
    if !bottom.is_empty() {
        surface.split_below(center, 0.64, bottom);
    }
    dock
}

/// Put an extension's tab where its default slot is in an existing layout:
/// beside a tab sharing the slot, else under its natural neighbour, else in
/// a new column.
fn place_tab(dock: &mut DockState<Tab>, exts: &[Box<dyn Extension>], id: &str) {
    let tab = Tab::Extension(id.to_string());
    let Some(slot) = exts.iter().find(|e| e.id() == id).map(|e| e.default_slot()) else { return };
    let find_slot = |dock: &DockState<Tab>, s: Slot| {
        exts.iter()
            .filter(|e| e.default_slot() == s && e.id() != id)
            .find_map(|e| dock.find_tab(&Tab::Extension(e.id().into())))
    };
    if let Some(path) = find_slot(dock, slot) {
        let node = &mut dock[path.node_path()];
        match node.get_leaf_mut() {
            // append_tab focuses the new tab; keep the one the user had in front.
            Some(leaf) => {
                let active = leaf.active;
                leaf.append_tab(tab);
                leaf.active = active;
            }
            None => node.append_tab(tab),
        }
        return;
    }
    let anchor = match slot {
        Slot::RightBottom => find_slot(dock, Slot::Right),
        Slot::LeftBottom => find_slot(dock, Slot::Left),
        Slot::Bottom => dock.find_tab(&Tab::Explorer),
        Slot::Left | Slot::Right => None,
    }
    .filter(|p| p.surface == SurfaceIndex::main());
    let surface = dock.main_surface_mut();
    match (anchor, slot) {
        (Some(p), Slot::Bottom) => {
            surface.split_below(p.node, 0.64, vec![tab]);
        }
        (Some(p), _) => {
            surface.split_below(p.node, 0.7, vec![tab]);
        }
        (None, Slot::Left | Slot::LeftBottom) => {
            surface.split_left(NodeIndex::root(), 0.8, vec![tab]);
        }
        (None, _) => {
            surface.split_right(NodeIndex::root(), 0.75, vec![tab]);
        }
    }
}

/// A restored layout is used only if it still matches the registry.
fn layout_is_valid(dock: &DockState<Tab>, exts: &[Box<dyn Extension>]) -> bool {
    let mut has_explorer = false;
    for (_, tab) in dock.iter_all_tabs() {
        match tab {
            Tab::Explorer => has_explorer = true,
            Tab::Extension(id) => {
                if !exts.iter().any(|e| e.id() == id) {
                    return false;
                }
            }
        }
    }
    has_explorer
}

struct Viewer<'a> {
    host: &'a mut Host,
    explorer: &'a mut Explorer,
    extensions: &'a mut [Box<dyn Extension>],
}

impl TabViewer for Viewer<'_> {
    type Tab = Tab;

    fn id(&mut self, tab: &mut Tab) -> egui::Id {
        egui::Id::new(("dock-tab", &*tab))
    }

    fn title(&mut self, tab: &mut Tab) -> egui::WidgetText {
        match tab {
            Tab::Explorer => "Explorer".into(),
            Tab::Extension(id) => {
                let host = &*self.host;
                self.extensions
                    .iter()
                    .find(|e| e.id() == id)
                    .map(|e| e.title(host))
                    .unwrap_or_else(|| id.clone())
                    .into()
            }
        }
    }

    fn ui(&mut self, ui: &mut Ui, tab: &mut Tab) {
        match tab {
            Tab::Explorer => self.explorer.ui(ui, self.host),
            Tab::Extension(id) => {
                if let Some(ext) = self.extensions.iter_mut().find(|e| e.id() == id) {
                    ext.ui(ui, self.host);
                }
            }
        }
    }

    fn is_closeable(&self, tab: &Tab) -> bool {
        !matches!(tab, Tab::Explorer)
    }

    fn scroll_bars(&self, tab: &Tab) -> [bool; 2] {
        match tab {
            Tab::Explorer => [false, false],
            Tab::Extension(_) => [false, true],
        }
    }
}

impl BackpackApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let settings = AppSettings::load();
        theme::install_fonts(&cc.egui_ctx);
        let host = Host::new(&cc.egui_ctx, settings);
        host.palette.apply(&cc.egui_ctx);
        let extensions = extension::builtin();
        let restored = cc
            .storage
            .and_then(|s| eframe::get_value::<DockState<Tab>>(s, DOCK_KEY))
            .filter(|d| layout_is_valid(d, &extensions));
        let dock = match restored {
            Some(mut dock) => {
                // Layouts saved before the known-list existed: everything in them is known.
                let known: Vec<String> =
                    cc.storage.and_then(|s| eframe::get_value(s, KNOWN_KEY)).unwrap_or_else(|| {
                        dock.iter_all_tabs()
                            .filter_map(|(_, t)| match t {
                                Tab::Extension(id) => Some(id.clone()),
                                Tab::Explorer => None,
                            })
                            .collect()
                    });
                for ext in &extensions {
                    let id = ext.id();
                    if !known.iter().any(|k| k == id) && dock.find_tab(&Tab::Extension(id.into())).is_none() {
                        place_tab(&mut dock, &extensions, id);
                    }
                }
                dock
            }
            None => default_layout(&extensions),
        };
        let explorer = Explorer::new(&host);
        let mut app =
            Self { host, explorer, extensions, dock, draft: None, window_size: None, quick_open: QuickOpen::default() };
        app.host.init_library();
        if app.host.root.is_none() {
            app.open_settings();
        }
        app
    }

    fn open_settings(&mut self) {
        let s = &self.host.settings;
        self.draft = Some(SettingsDraft {
            drive: s.drive_letter.clone(),
            quixel: s.quixel_enabled,
            accent: theme::parse_hex(&s.accent_color).unwrap_or(self.host.palette.accent),
            template: s.project_template.join("\n"),
            drives: ('A'..='Z')
                .filter(|c| std::path::Path::new(&format!("{c}:\\")).exists())
                .map(|c| c.to_string())
                .collect(),
        });
    }

    fn focus_extension(&mut self, id: &str) {
        let tab = Tab::Extension(id.to_string());
        if self.dock.find_tab(&tab).is_none() {
            place_tab(&mut self.dock, &self.extensions, id);
        }
        if let Some(path) = self.dock.find_tab(&tab) {
            let _ = self.dock.set_active_tab(path);
        }
    }

    fn close_extension(&mut self, id: &str) {
        if let Some(path) = self.dock.find_tab(&Tab::Extension(id.to_string())) {
            self.dock.remove_tab(path);
        }
    }

    /// Deliver queued events to the Explorer and every extension (events
    /// emitted while handling are delivered in the next round).
    fn dispatch(&mut self) {
        for _ in 0..8 {
            let events = self.host.take_events();
            if events.is_empty() {
                break;
            }
            for e in &events {
                if let Event::FocusExtension(id) = e {
                    self.focus_extension(id);
                }
                self.explorer.on_event(e, &mut self.host);
                for ext in self.extensions.iter_mut() {
                    ext.on_event(e, &mut self.host);
                }
            }
        }
    }

    fn menu_bar(&mut self, ui: &mut Ui) {
        egui::MenuBar::new().ui(ui, |ui| {
            ui.menu_button("File", |ui| {
                if ui.button("Settings…").clicked() {
                    self.open_settings();
                    ui.close();
                }
                ui.separator();
                if ui.button("Open project…").clicked() {
                    ui.close();
                    if let Some(dir) = rfd::FileDialog::new().set_title("Open Project Folder").pick_folder() {
                        self.host.open_project(dir);
                    }
                }
                if ui.button("Import files…").clicked() {
                    ui.close();
                    if let Some(files) = rfd::FileDialog::new().set_title("Select files to import").pick_files() {
                        self.host.emit(Event::ImportRequested(files));
                    }
                }
                ui.separator();
                let can_sync = self.host.root.is_some() && !self.host.job_running();
                if ui
                    .add_enabled(can_sync, egui::Button::new("Refresh library"))
                    .on_hover_text("Create missing sidecars, generate previews, remove stale previews")
                    .clicked()
                {
                    self.host.start_refresh();
                    ui.close();
                }
                if ui.button("Rescan folder    F5").clicked() {
                    self.host.rescan();
                    ui.close();
                }
                ui.separator();
                if ui.button("Quit").clicked() {
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                }
            });
            ui.menu_button("View", |ui| {
                if ui.button("Go to folder…    Ctrl+K").clicked() {
                    self.quick_open.toggle(&self.host);
                    ui.close();
                }
                ui.separator();
                let entries: Vec<(&'static str, String)> =
                    self.extensions.iter().map(|e| (e.id(), e.title(&self.host))).collect();
                for (id, title) in entries {
                    let open = self.dock.find_tab(&Tab::Extension(id.into())).is_some();
                    if ui.selectable_label(open, title).clicked() {
                        if open {
                            self.close_extension(id);
                        } else {
                            self.focus_extension(id);
                        }
                        ui.close();
                    }
                }
                ui.separator();
                if ui.button("Reset layout").clicked() {
                    self.dock = default_layout(&self.extensions);
                    ui.close();
                }
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let can_sync = self.host.root.is_some() && !self.host.job_running();
                if ui
                    .add_enabled(can_sync, egui::Button::new("⟳ Refresh"))
                    .on_hover_text("Sync previews and sidecars for folders changed since the last refresh")
                    .clicked()
                {
                    self.host.start_refresh();
                }
            });
        });
    }

    fn status_bar(&mut self, ui: &mut Ui) {
        let weak = self.host.palette.weak;
        ui.horizontal(|ui| {
            match self.host.current_notice() {
                Some(notice) => ui.label(RichText::new(notice).color(self.host.palette.accent)),
                None => ui.label(RichText::new(&self.host.status).color(weak)),
            };
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if let Some(job) = &self.host.job {
                    let p = job.progress.lock().map(|p| p.clone()).unwrap_or_default();
                    let frac = if p.total > 0 { p.done as f32 / p.total as f32 } else { 0.0 };
                    ui.add(egui::ProgressBar::new(frac).desired_width(160.0).show_percentage());
                    ui.label(RichText::new(format!("{} {}", job.title, p.phase)).color(weak));
                } else {
                    let pending = self.host.thumbs.pending();
                    if pending > 0 {
                        ui.label(RichText::new(format!("{pending} thumbnail(s) queued")).color(weak));
                    }
                }
            });
        });
    }

    fn settings_window(&mut self, ctx: &egui::Context) {
        let Some(draft) = &mut self.draft else { return };
        let mut open = true;
        let mut apply = false;
        egui::Window::new("Settings").collapsible(false).resizable(false).open(&mut open).show(ctx, |ui| {
            egui::Grid::new("settings-grid").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
                ui.label("Library drive");
                egui::ComboBox::from_id_salt("drive")
                    .selected_text(if draft.drive.is_empty() {
                        "—".to_string()
                    } else {
                        format!("{}:\\BACKPACK", draft.drive)
                    })
                    .show_ui(ui, |ui| {
                        for letter in &draft.drives {
                            ui.selectable_value(&mut draft.drive, letter.clone(), format!("{letter}:"));
                        }
                    });
                ui.end_row();
                ui.label("Quixel folders");
                ui.checkbox(&mut draft.quixel, "Show Quixel/Downloaded");
                ui.end_row();
                ui.label("Accent colour");
                egui::color_picker::color_edit_button_srgba(ui, &mut draft.accent, egui::color_picker::Alpha::Opaque);
                ui.end_row();
                ui.label("Project template");
                ui.add(
                    egui::TextEdit::multiline(&mut draft.template)
                        .desired_rows(6)
                        .hint_text("one folder per line, '/' nests"),
                );
                ui.end_row();
            });
            ui.add_space(6.0);
            ui.label(
                RichText::new("Shared with the Python app: ~/.moseng_backpack/settings.json")
                    .small()
                    .color(Color32::GRAY),
            );
            ui.horizontal(|ui| {
                if ui.button("Save").clicked() {
                    apply = true;
                }
            });
        });
        if apply {
            let reload = {
                let s = &mut self.host.settings;
                let reload = s.drive_letter != draft.drive || s.quixel_enabled != draft.quixel;
                s.drive_letter = draft.drive.clone();
                s.quixel_enabled = draft.quixel;
                s.accent_color = theme::to_hex(draft.accent);
                s.project_template =
                    draft.template.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect();
                reload
            };
            let _ = self.host.settings.save();
            self.host.palette = Palette::from_settings(&self.host.settings);
            self.host.palette.apply(ctx);
            if reload {
                self.host.init_library();
            }
            self.draft = None;
        } else if !open {
            self.draft = None;
        }
    }

    fn drop_overlay(&self, ctx: &egui::Context) {
        let hovering = ctx.input(|i| !i.raw.hovered_files.is_empty());
        if !hovering {
            return;
        }
        let screen = ctx.content_rect();
        let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::new("drop-overlay")));
        painter.rect_filled(screen, 0.0, Color32::from_black_alpha(150));
        painter.text(
            screen.center(),
            egui::Align2::CENTER_CENTER,
            "Drop to import",
            egui::FontId::proportional(28.0),
            self.host.palette.accent,
        );
    }
}

impl eframe::App for BackpackApp {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.host.begin_frame();
        if let Some(r) = ctx.input(|i| i.viewport().inner_rect) {
            self.window_size = Some(r.size());
        }
        let dropped: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).collect());
        if !dropped.is_empty() {
            self.host.emit(Event::ImportRequested(dropped));
        }
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::K)) {
            self.quick_open.toggle(&self.host);
        }

        egui::Panel::top("menu").show(ui, |ui| self.menu_bar(ui));
        egui::Panel::bottom("status").show(ui, |ui| self.status_bar(ui));
        egui::CentralPanel::no_frame().show(ui, |ui| {
            let mut style = egui_dock::Style::from_egui(ui.style());
            style.tab.tab_body.inner_margin = egui::Margin::same(8);
            let mut viewer =
                Viewer { host: &mut self.host, explorer: &mut self.explorer, extensions: &mut self.extensions };
            DockArea::new(&mut self.dock)
                .style(style)
                .show_leaf_collapse_buttons(false)
                .show_leaf_close_all_buttons(false)
                .show_inside(ui, &mut viewer);
        });

        self.quick_open.show(&ctx, &mut self.host);
        self.drop_overlay(&ctx);
        self.settings_window(&ctx);
        if self.host.request_settings {
            self.host.request_settings = false;
            self.open_settings();
        }
        self.dispatch();
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        eframe::set_value(storage, DOCK_KEY, &self.dock);
        let known: Vec<&str> = self.extensions.iter().map(|e| e.id()).collect();
        eframe::set_value(storage, KNOWN_KEY, &known);
        let s = &mut self.host.settings;
        s.grid_card_size = self.explorer.card_size() as i64;
        if let Some(size) = self.window_size {
            s.window_width = size.x as i64;
            s.window_height = size.y as i64;
        }
        if let Err(e) = s.save() {
            log::warn!("saving settings failed: {e}");
        }
    }
}
