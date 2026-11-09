//! The app shell: menu, status bar, the dock of panel instances (the first
//! Explorer at its centre), the wiring overlay (Tab), the Settings window,
//! the startup screen and the per-frame event dispatch.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use backpack_core::settings::AppSettings;
use egui::{Color32, Rect, RichText, Ui};
use egui_dock::tab_viewer::OnCloseResponse;
use egui_dock::{DockArea, DockState, NodeIndex, NodePath, SurfaceIndex, TabViewer};
use serde::{Deserialize, Serialize};

use crate::event::Event;
use crate::extension::{self, Extension, KINDS, Slot};
use crate::host::{Host, PRIMARY};
use crate::logging;
use crate::node_overlay::NodeOverlay;
use crate::quick_open::QuickOpen;
use crate::settings_ui::{Outcome, SettingsWindow};
use crate::splash::Splash;
use crate::theme::{self, Palette};
use crate::wiring::{self, Edge};

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Tab {
    /// The first Explorer — the dock's centre, not closeable.
    Explorer,
    /// Any other panel instance, by key (`"inspector"`, `"explorer#2"`, …).
    Extension(String),
}

impl Tab {
    fn key(&self) -> &str {
        match self {
            Tab::Explorer => PRIMARY,
            Tab::Extension(k) => k,
        }
    }

    fn of(key: &str) -> Tab {
        if key == PRIMARY { Tab::Explorer } else { Tab::Extension(key.to_string()) }
    }
}

const DOCK_KEY: &str = "dock_layout_v1";
/// Panel kinds present when the layout was last saved — anything newer is
/// added at its default slot; panels the user closed stay closed.
const KNOWN_KEY: &str = "known_extensions_v1";
/// Every panel instance (duplicates are recreated before the layout loads).
const PANELS_KEY: &str = "panel_instances_v1";
/// The wiring between instances.
const WIRING_KEY: &str = "panel_wiring_v1";

struct Panel {
    key: String,
    ext: Box<dyn Extension>,
}

/// Startup steps, one per frame so the loading screen can describe each
/// (the phases of Python's `app._run` / `init_drive`).
#[derive(Clone, Copy)]
enum Stage {
    Begin,
    Panels,
    Library,
    Tags,
    Tree,
    Project,
    LastFolder,
    Scan(Instant),
    Done,
}

pub struct BackpackApp {
    host: Host,
    panels: Vec<Panel>,
    dock: DockState<Tab>,
    settings_window: Option<SettingsWindow>,
    window_size: Option<egui::Vec2>,
    quick_open: QuickOpen,
    overlay: NodeOverlay,
    /// Visible tab headers this frame — the overlay's nodes.
    tab_rects: Vec<(String, Rect)>,
    dock_rect: Rect,
    splash: Option<Splash>,
    stage: Stage,
}

fn slot_of(panels: &[Panel], key: &str) -> Slot {
    let kind = wiring::kind_of(key);
    panels.iter().find(|p| wiring::kind_of(&p.key) == kind).map(|p| p.ext.default_slot()).unwrap_or(Slot::Right)
}

/// First instances at their default slots around the Explorer.
fn default_layout(panels: &[Panel]) -> DockState<Tab> {
    let tabs = |slot: Slot| -> Vec<Tab> {
        panels
            .iter()
            .filter(|p| !p.key.contains('#') && p.key != PRIMARY && p.ext.default_slot() == slot)
            .map(|p| Tab::of(&p.key))
            .collect()
    };
    let mut center_tabs = vec![Tab::Explorer];
    center_tabs.extend(tabs(Slot::Center));
    let mut dock = DockState::new(center_tabs);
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

/// Put an instance's tab into an existing layout: beside another instance
/// of its kind, else beside a panel sharing its slot, else under its natural
/// neighbour, else in a new column. `focus` brings it to the front.
fn place_tab(dock: &mut DockState<Tab>, panels: &[Panel], key: &str, focus: bool) {
    let tab = Tab::of(key);
    let kind = wiring::kind_of(key);
    let slot = slot_of(panels, key);
    let beside = dock.find_tab_from(|t| t.key() != key && wiring::kind_of(t.key()) == kind).or_else(|| {
        panels
            .iter()
            .filter(|p| p.key != key && p.ext.default_slot() == slot)
            .find_map(|p| dock.find_tab(&Tab::of(&p.key)))
    });
    if let Some(path) = beside
        && let Ok(leaf) = dock.leaf_mut(path.node_path())
    {
        // append_tab focuses the new tab; keep the one the user had in front.
        let active = leaf.active;
        leaf.append_tab(tab);
        if !focus {
            leaf.active = active;
        }
        return;
    }
    let find_slot = |dock: &DockState<Tab>, s: Slot| {
        panels
            .iter()
            .filter(|p| p.key != key && p.ext.default_slot() == s)
            .find_map(|p| dock.find_tab(&Tab::of(&p.key)))
    };
    let anchor = match slot {
        Slot::RightBottom => find_slot(dock, Slot::Right),
        Slot::LeftBottom => find_slot(dock, Slot::Left),
        Slot::Bottom => dock.find_tab(&Tab::Explorer),
        Slot::Left | Slot::Right | Slot::Center => None,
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

/// A restored layout is used only if every tab is a live instance.
fn layout_is_valid(dock: &DockState<Tab>, panels: &[Panel]) -> bool {
    let mut has_explorer = false;
    for (_, tab) in dock.iter_all_tabs() {
        match tab {
            Tab::Explorer => has_explorer = true,
            Tab::Extension(key) => {
                if !panels.iter().any(|p| p.key == *key) {
                    return false;
                }
            }
        }
    }
    has_explorer
}

/// "Collection (3)" + instance 2 → "Collection 2 (3)".
fn numbered(title: String, key: &str) -> String {
    let n = wiring::instance_no(key);
    if n < 2 {
        return title;
    }
    match title.find(" (") {
        Some(i) => format!("{} {n}{}", &title[..i], &title[i..]),
        None => format!("{title} {n}"),
    }
}

struct Viewer<'a> {
    host: &'a mut Host,
    panels: &'a mut [Panel],
    tab_rects: &'a mut Vec<(String, Rect)>,
    closed: &'a mut Vec<String>,
    added: &'a mut Vec<(NodePath, &'static str)>,
}

impl TabViewer for Viewer<'_> {
    type Tab = Tab;

    fn id(&mut self, tab: &mut Tab) -> egui::Id {
        egui::Id::new(("dock-tab", tab.key()))
    }

    fn title(&mut self, tab: &mut Tab) -> egui::WidgetText {
        let key = tab.key();
        let host = &*self.host;
        let title = self.panels.iter().find(|p| p.key == key).map(|p| p.ext.title(host, key));
        numbered(title.unwrap_or_else(|| key.to_string()), key).into()
    }

    fn ui(&mut self, ui: &mut Ui, tab: &mut Tab) {
        let key = tab.key().to_string();
        if let Some(p) = self.panels.iter_mut().find(|p| p.key == key) {
            p.ext.ui(ui, self.host, &key);
        }
    }

    fn on_tab_button(&mut self, tab: &mut Tab, response: &egui::Response) {
        self.tab_rects.push((tab.key().to_string(), response.rect));
    }

    fn is_closeable(&self, tab: &Tab) -> bool {
        !matches!(tab, Tab::Explorer)
    }

    fn on_close(&mut self, tab: &mut Tab) -> OnCloseResponse {
        // Duplicates are discarded; first instances keep their state and
        // come back from the View menu.
        if tab.key().contains('#') {
            self.closed.push(tab.key().to_string());
        }
        OnCloseResponse::Close
    }

    fn add_popup(&mut self, ui: &mut Ui, path: NodePath) {
        ui.set_min_width(140.0);
        ui.label(RichText::new("Add panel here").small().weak());
        for kind in KINDS {
            if ui.button(extension::kind_title(kind)).clicked() {
                self.added.push((path, kind));
                ui.close();
            }
        }
    }

    fn scroll_bars(&self, tab: &Tab) -> [bool; 2] {
        if wiring::kind_of(tab.key()) == "explorer" { [false, false] } else { [false, true] }
    }
}

impl BackpackApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let settings = AppSettings::load();
        theme::install_fonts(&cc.egui_ctx, &settings.font_family, settings.font_size);
        let host = Host::new(&cc.egui_ctx, settings);
        host.palette.apply(&cc.egui_ctx);
        let mut splash = Splash::new(&cc.egui_ctx);
        splash.set_status("Preparing workspace…", 0.15);
        Self {
            host,
            panels: Vec::new(),
            dock: DockState::new(Vec::new()),
            settings_window: None,
            window_size: None,
            quick_open: QuickOpen::default(),
            overlay: NodeOverlay::default(),
            tab_rects: Vec::new(),
            dock_rect: Rect::NOTHING,
            splash: Some(splash),
            stage: Stage::Begin,
        }
    }

    // ── Startup ─────────────────────────────────────────────────────────────

    /// One startup step per frame; the step's work runs while the previous
    /// frame (showing its description) is on screen.
    fn startup(&mut self, storage: Option<&dyn eframe::Storage>) {
        match self.stage {
            Stage::Begin => self.next(Stage::Panels, "Building panels…", 0.40),
            Stage::Panels => {
                self.build_panels(storage);
                self.next(Stage::Library, "Loading asset library…", 0.55);
            }
            Stage::Library => {
                if self.host.begin_library() {
                    self.next(Stage::Tags, "Loading tag library…", 0.65);
                } else {
                    self.finish_startup();
                    self.open_settings();
                }
            }
            Stage::Tags => {
                self.host.load_tags();
                self.next(Stage::Tree, "Building folder tree…", 0.75);
            }
            Stage::Tree => {
                self.host.build_tree();
                if self.host.has_project_to_restore() {
                    self.next(Stage::Project, "Restoring project…", 0.85);
                } else {
                    self.next(Stage::LastFolder, "Opening last folder…", 0.85);
                }
            }
            Stage::Project => {
                self.host.restore_project();
                self.next(Stage::LastFolder, "Opening last folder…", 0.93);
            }
            Stage::LastFolder => {
                self.host.open_last_folder();
                self.stage = Stage::Scan(Instant::now());
            }
            Stage::Scan(started) => {
                if !self.host.any_scanning() || started.elapsed() > Duration::from_secs(3) {
                    self.finish_startup();
                }
            }
            Stage::Done => {}
        }
    }

    fn next(&mut self, stage: Stage, text: &str, progress: f32) {
        self.stage = stage;
        if let Some(s) = &mut self.splash {
            s.set_status(text, progress);
        }
    }

    fn finish_startup(&mut self) {
        self.stage = Stage::Done;
        if let Some(s) = &mut self.splash {
            s.finish();
        }
    }

    /// First instances of every kind, last session's duplicates, the saved
    /// layout and wiring ("Keep panels after close" off → defaults).
    fn build_panels(&mut self, storage: Option<&dyn eframe::Storage>) {
        let storage = storage.filter(|_| self.host.settings.keep_panels);
        for kind in KINDS {
            self.add_panel(kind.to_string());
        }
        let saved: Vec<String> = storage.and_then(|s| eframe::get_value(s, PANELS_KEY)).unwrap_or_default();
        for key in saved.into_iter().filter(|k| k.contains('#') && KINDS.contains(&wiring::kind_of(k))) {
            self.add_panel(key);
        }
        let restored = storage
            .and_then(|s| eframe::get_value::<DockState<Tab>>(s, DOCK_KEY))
            .filter(|d| layout_is_valid(d, &self.panels));
        self.dock = match restored {
            Some(mut dock) => {
                // Layouts saved before the known-list existed: everything in them is known.
                let known: Vec<String> = storage.and_then(|s| eframe::get_value(s, KNOWN_KEY)).unwrap_or_else(|| {
                    dock.iter_all_tabs().map(|(_, t)| wiring::kind_of(t.key()).to_string()).collect()
                });
                for kind in KINDS {
                    if !known.iter().any(|k| k == kind) && dock.find_tab(&Tab::of(kind)).is_none() {
                        place_tab(&mut dock, &self.panels, kind, false);
                    }
                }
                dock
            }
            None => default_layout(&self.panels),
        };
        // Instances without a tab (e.g. a stale saved list) are dropped.
        let in_dock: Vec<String> = self.dock.iter_all_tabs().map(|(_, t)| t.key().to_string()).collect();
        let orphans: Vec<String> = self
            .panels
            .iter()
            .filter(|p| p.key.contains('#') && !in_dock.contains(&p.key))
            .map(|p| p.key.clone())
            .collect();
        for key in orphans {
            self.remove_panel(&key);
        }
        if let Some(edges) = storage.and_then(|s| eframe::get_value::<Vec<Edge>>(s, WIRING_KEY)) {
            self.host.set_edges(edges);
        }
    }

    // ── Panel instances ─────────────────────────────────────────────────────

    fn add_panel(&mut self, key: String) {
        if self.panels.iter().any(|p| p.key == key) {
            return;
        }
        let Some(ext) = extension::create(wiring::kind_of(&key), &self.host) else { return };
        self.host.register_panel(&key);
        self.panels.push(Panel { key, ext });
    }

    fn remove_panel(&mut self, key: &str) {
        self.panels.retain(|p| p.key != key);
        self.host.unregister_panel(key);
    }

    /// A new, unwired instance of `kind` (Python's per-kind `#n` names).
    fn new_instance(&mut self, kind: &str) -> String {
        let key = (2..)
            .map(|n| format!("{kind}#{n}"))
            .find(|k| !self.panels.iter().any(|p| p.key == *k))
            .expect("a free instance number");
        self.add_panel(key.clone());
        key
    }

    fn open_settings(&mut self) {
        self.settings_window = Some(SettingsWindow::new(&self.host.settings));
    }

    /// Bring a kind's first instance to the front, re-opening its tab.
    fn focus_kind(&mut self, kind: &str) {
        let tab = Tab::of(kind);
        if self.dock.find_tab(&tab).is_none() {
            place_tab(&mut self.dock, &self.panels, kind, true);
        }
        if let Some(path) = self.dock.find_tab(&tab) {
            let _ = self.dock.set_active_tab(path);
        }
    }

    fn close_tab(&mut self, key: &str) {
        if let Some(path) = self.dock.find_tab(&Tab::of(key)) {
            self.dock.remove_tab(path);
        }
        if key.contains('#') {
            self.remove_panel(key);
        }
    }

    /// Default layout; duplicates are discarded.
    fn reset_layout(&mut self) {
        let dups: Vec<String> = self.panels.iter().filter(|p| p.key.contains('#')).map(|p| p.key.clone()).collect();
        for key in dups {
            self.remove_panel(&key);
        }
        self.dock = default_layout(&self.panels);
    }

    /// Deliver queued events to every panel instance (events emitted while
    /// handling are delivered in the next round).
    fn dispatch(&mut self) {
        for _ in 0..8 {
            let events = self.host.take_events();
            if events.is_empty() {
                break;
            }
            for e in &events {
                if let Event::FocusExtension(kind) = e {
                    self.focus_kind(kind);
                }
                for p in self.panels.iter_mut() {
                    p.ext.on_event(e, &mut self.host, &p.key);
                }
            }
        }
    }

    // ── Chrome ──────────────────────────────────────────────────────────────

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
                if ui.button("Rescan folders    F5").clicked() {
                    self.host.rescan_all();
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
                if ui.button("Panel wiring…    Tab").clicked() {
                    self.overlay.toggle();
                    ui.close();
                }
                ui.separator();
                for kind in KINDS.iter().filter(|k| **k != PRIMARY) {
                    let open = self.dock.find_tab(&Tab::of(kind)).is_some();
                    if ui.selectable_label(open, extension::kind_title(kind)).clicked() {
                        if open {
                            self.close_tab(kind);
                        } else {
                            self.focus_kind(kind);
                        }
                        ui.close();
                    }
                }
                ui.separator();
                ui.menu_button("New panel", |ui| {
                    for kind in KINDS {
                        if ui.button(extension::kind_title(kind)).clicked() {
                            let key = self.new_instance(kind);
                            place_tab(&mut self.dock, &self.panels, &key, true);
                            ui.close();
                        }
                    }
                });
                if ui.button("Reset layout").clicked() {
                    self.reset_layout();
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
        let Some(win) = &mut self.settings_window else { return };
        match win.show(ctx, &self.host) {
            Outcome::Open => {}
            Outcome::Cancelled => self.settings_window = None,
            Outcome::ResetMetadata => self.host.start_reset_metadata(),
            Outcome::Saved => {
                let old_drive = self.host.settings.drive_letter.clone();
                win.apply_to(&mut self.host.settings);
                self.settings_window = None;
                if let Err(e) = self.host.settings.save() {
                    self.host.notify(format!("Saving settings failed: {e}"));
                }
                // Python's `_apply_settings`: logging, stylesheet, fonts, then
                // reopen the library (new drive) or refresh it (same drive).
                let s = &self.host.settings;
                logging::configure(s.debug_mode);
                theme::install_fonts(ctx, &s.font_family, s.font_size);
                self.host.palette = Palette::from_settings(s);
                self.host.palette.apply(ctx);
                if self.host.settings.drive_letter != old_drive || self.host.root.is_none() {
                    self.host.init_library();
                } else {
                    self.host.full_refresh();
                }
            }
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

    fn dock_area(&mut self, ui: &mut Ui) {
        egui::CentralPanel::no_frame().show(ui, |ui| {
            self.dock_rect = ui.max_rect();
            let mut style = egui_dock::Style::from_egui(ui.style());
            style.tab.tab_body.inner_margin = egui::Margin::same(8);
            let (mut closed, mut added) = (Vec::new(), Vec::new());
            self.tab_rects.clear();
            let mut viewer = Viewer {
                host: &mut self.host,
                panels: &mut self.panels,
                tab_rects: &mut self.tab_rects,
                closed: &mut closed,
                added: &mut added,
            };
            DockArea::new(&mut self.dock)
                .style(style)
                .show_leaf_collapse_buttons(false)
                .show_leaf_close_all_buttons(false)
                .show_add_buttons(true)
                .show_add_popup(true)
                .show_inside(ui, &mut viewer);
            for key in closed {
                self.remove_panel(&key);
            }
            for (path, kind) in added {
                let key = self.new_instance(kind);
                match self.dock.leaf_mut(path) {
                    Ok(leaf) => leaf.append_tab(Tab::of(&key)),
                    Err(_) => place_tab(&mut self.dock, &self.panels, &key, true),
                }
            }
        });
    }
}

impl eframe::App for BackpackApp {
    /// Tab (outside text fields) toggles the wiring overlay; it is taken out
    /// of the input before egui uses it to move keyboard focus.
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        let blocked = ctx.text_edit_focused()
            || self.splash.is_some()
            || self.settings_window.is_some()
            || self.quick_open.is_open();
        if blocked {
            return;
        }
        let mut toggle = false;
        raw_input.events.retain(|e| match e {
            egui::Event::Key { key: egui::Key::Tab, pressed, repeat, modifiers, .. } if modifiers.is_none() => {
                toggle |= *pressed && !*repeat;
                false
            }
            _ => true,
        });
        if toggle {
            self.overlay.toggle();
        }
    }

    fn ui(&mut self, ui: &mut Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if self.splash.is_some() {
            self.startup(frame.storage());
            ctx.request_repaint();
        }
        self.host.begin_frame();
        if let Some(r) = ctx.input(|i| i.viewport().inner_rect) {
            self.window_size = Some(r.size());
        }
        if !self.panels.is_empty() {
            let dropped: Vec<PathBuf> =
                ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).collect());
            if !dropped.is_empty() {
                self.host.emit(Event::ImportRequested(dropped));
            }
            if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::K)) {
                self.quick_open.toggle(&self.host);
            }
            if self.overlay.is_open() && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
                self.overlay.close();
            }

            egui::Panel::top("menu").show(ui, |ui| self.menu_bar(ui));
            egui::Panel::bottom("status").show(ui, |ui| self.status_bar(ui));
            self.dock_area(ui);

            let pal = self.host.palette;
            self.overlay.show(&ctx, &mut self.host, &self.tab_rects, self.dock_rect, &pal);
            self.quick_open.show(&ctx, &mut self.host);
            self.drop_overlay(&ctx);
            self.settings_window(&ctx);
            if self.host.request_settings {
                self.host.request_settings = false;
                self.open_settings();
            }
            self.dispatch();
        }
        if let Some(s) = &self.splash {
            s.show(&ctx, &self.host.palette);
            if s.is_done() {
                self.splash = None;
            }
        }
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        if !self.panels.is_empty() {
            eframe::set_value(storage, DOCK_KEY, &self.dock);
            eframe::set_value(storage, KNOWN_KEY, &KINDS);
            let keys: Vec<&str> = self.panels.iter().map(|p| p.key.as_str()).collect();
            eframe::set_value(storage, PANELS_KEY, &keys);
            eframe::set_value(storage, WIRING_KEY, &self.host.edges());
            if let Some(card) = self.panels.iter().find(|p| p.key == PRIMARY).and_then(|p| p.ext.card_size()) {
                self.host.settings.grid_card_size = card as i64;
            }
        }
        let s = &mut self.host.settings;
        if let Some(size) = self.window_size {
            s.window_width = size.x as i64;
            s.window_height = size.y as i64;
        }
        if let Err(e) = s.save() {
            log::warn!("saving settings failed: {e}");
        }
    }
}
