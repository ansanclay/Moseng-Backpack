//! The app shell: title bar, status line, the dock of panel instances as
//! cards (the first Explorer at its centre), toasts, the wiring overlay
//! (Tab), the Settings window, the startup screen and the per-frame event
//! dispatch.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use backpack_core::deadline::{self, BotConfig};
use backpack_core::settings::AppSettings;
use egui::{Color32, Rect, RichText, Stroke, Ui};
use egui_dock::tab_viewer::OnCloseResponse;
use egui_dock::{DockArea, DockState, NodeIndex, NodePath, SurfaceIndex, TabViewer};
use serde::{Deserialize, Serialize};

use crate::event::Event;
use crate::extension::{self, Extension, KINDS, Slot};
use crate::host::{Host, Mode, PRIMARY};
use crate::icons::{self, Icon};
use crate::instance;
use crate::logging;
use crate::node_overlay::NodeOverlay;
use crate::quick_open::QuickOpen;
use crate::settings_ui::{Outcome, SettingsWindow};
use crate::splash::Splash;
use crate::theme::{self, Palette, ThemeMode, mix};
use crate::widgets::{
    Kind, Row, Seg, button, caption, divider, empty_state, fade, list_row, menu, menu_item, segmented, segmented_width,
};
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
/// The layout of the mode not shown at exit.
const OTHER_DOCK_KEY: &str = "dock_layout_other_v1";
/// Panel kinds present when the layout was last saved — anything newer is
/// added at its default slot; panels the user closed stay closed.
const KNOWN_KEY: &str = "known_extensions_v1";
/// Every panel instance (duplicates are recreated before the layout loads).
const PANELS_KEY: &str = "panel_instances_v1";
/// The wiring between instances.
const WIRING_KEY: &str = "panel_wiring_v1";
/// Built-in palette or the settings' colours.
const THEME_KEY: &str = "theme_v1";
/// Assets or Project mode.
const MODE_KEY: &str = "app_mode_v1";
const RECENT_KEY: &str = "recent_projects_v1";
/// Panels the first Library / Explorer show in Project mode — not in the
/// default layout (still in the Window menu, e.g. beside Assets mode).
const MODE_PANELS: [&str; 2] = ["projects", "pipeline"];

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
    /// Each mode keeps its own layout: this is the one of the mode not
    /// shown (None until the first switch, which starts it as a copy).
    other_dock: Option<DockState<Tab>>,
    /// The mode `dock` is arranged for.
    dock_mode: Mode,
    settings_window: Option<SettingsWindow>,
    window_size: Option<egui::Vec2>,
    quick_open: QuickOpen,
    overlay: NodeOverlay,
    /// Visible tab headers this frame — the overlay's nodes.
    tab_rects: Vec<(String, Rect)>,
    dock_rect: Rect,
    splash: Option<Splash>,
    stage: Stage,
    /// The app icon for the title bar.
    icon: Option<egui::TextureHandle>,
    /// When the status-bar path was copied (green flash).
    path_copied: Option<Instant>,
    /// The status bar's progress line, eased toward the job's progress.
    progress: f32,
    job_was_running: bool,
    /// Files to offer the Importer once the library is up (launch arguments,
    /// hand-offs from later launches).
    pending_import: Vec<PathBuf>,
    /// Hand-offs from launches with files, and notices from Houdini (see
    /// `instance.rs`).
    inbox: Option<std::sync::mpsc::Receiver<instance::Message>>,
    /// Last session's mode, restored once the last folder is open.
    saved_mode: Mode,
    /// New releases of Backpack and Hassan (title-bar button, dialog).
    updates: crate::update::Updater,
}

#[derive(Clone, Copy)]
enum WindowGlyph {
    Minimize,
    Maximize,
    Restore,
    Close,
}

/// Height of the title bar and of the status bar.
const TITLE_H: f32 = 40.0;
const STATUS_H: f32 = 24.0;

/// A window button: bare glyph, a fill that fades in under the pointer
/// (red for Close).
fn window_button(ui: &mut Ui, pal: &Palette, glyph: WindowGlyph, tip: &str) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(46.0, TITLE_H), egui::Sense::click());
    let close = matches!(glyph, WindowGlyph::Close);
    let h = fade(ui.ctx(), resp.id.with("h"), resp.hovered());
    let down = resp.is_pointer_button_down_on();
    let fill = if close {
        Color32::from_rgb(0xC4, 0x2B, 0x1C)
    } else if down {
        pal.selected
    } else {
        pal.hover
    };
    let painter = ui.painter();
    if h > 0.0 {
        painter.rect_filled(rect, 0.0, fill.gamma_multiply(h));
    }
    let color = if close { mix(pal.muted, Color32::WHITE, h) } else { mix(pal.muted, pal.text, h) };
    let stroke = Stroke::new(1.0, color);
    let c = rect.center();
    match glyph {
        WindowGlyph::Minimize => {
            painter.hline((c.x - 5.0)..=(c.x + 5.0), c.y, stroke);
        }
        WindowGlyph::Maximize => {
            painter.rect_stroke(Rect::from_center_size(c, egui::vec2(9.0, 9.0)), 1.5, stroke, egui::StrokeKind::Inside);
        }
        WindowGlyph::Restore => {
            let back = Rect::from_center_size(c + egui::vec2(2.0, -2.0), egui::vec2(8.0, 8.0));
            let front = Rect::from_center_size(c + egui::vec2(-1.0, 1.0), egui::vec2(8.0, 8.0));
            painter.rect_stroke(back, 1.5, stroke, egui::StrokeKind::Inside);
            painter.rect_filled(front, 1.5, mix(pal.bg, fill, h));
            painter.rect_stroke(front, 1.5, stroke, egui::StrokeKind::Inside);
        }
        WindowGlyph::Close => {
            let d = 4.5;
            painter.line_segment([c + egui::vec2(-d, -d), c + egui::vec2(d, d)], stroke);
            painter.line_segment([c + egui::vec2(-d, d), c + egui::vec2(d, -d)], stroke);
        }
    }
    resp.on_hover_text(tip)
}

/// A rounded rectangle's outline as a closed polyline (for dashed strokes).
fn rounded_outline(rect: Rect, r: f32) -> Vec<egui::Pos2> {
    let corners = [
        (egui::pos2(rect.right() - r, rect.top() + r), -90.0),
        (egui::pos2(rect.right() - r, rect.bottom() - r), 0.0),
        (egui::pos2(rect.left() + r, rect.bottom() - r), 90.0),
        (egui::pos2(rect.left() + r, rect.top() + r), 180.0),
    ];
    let mut pts = Vec::with_capacity(4 * 9 + 1);
    for (c, start) in corners {
        for i in 0..=8 {
            let a = (start + 90.0 * i as f32 / 8.0_f32).to_radians();
            pts.push(c + egui::vec2(a.cos(), a.sin()) * r);
        }
    }
    pts.push(pts[0]);
    pts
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
            .filter(|p| !p.key.contains('#') && p.key != PRIMARY && !MODE_PANELS.contains(&p.key.as_str()))
            .filter(|p| p.ext.default_slot() == slot)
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

/// The instance a tab draws: in Project mode the first Library shows
/// Projects, and the first Explorer the Project Browser (or, once a folder
/// is picked in the project's tree, that folder's files). Their titles stay.
fn drawn<'a>(host: &Host, key: &'a str, library_open: bool) -> &'a str {
    match (host.mode, key) {
        (Mode::Project, "library") if library_open => "projects",
        (Mode::Project, PRIMARY) if !host.project_files => "pipeline",
        _ => key,
    }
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
    /// The tab in front in each card.
    front: &'a [String],
    /// The first Library has a tab (it shows Projects in Project mode).
    library_open: bool,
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
        let key = tab.key();
        // A Projects / Project Browser tab whose instance the Library /
        // Explorer draws now.
        let home = match key {
            "projects" if drawn(self.host, "library", self.library_open) != "library" => Some("Library"),
            "pipeline" if drawn(self.host, PRIMARY, self.library_open) != PRIMARY => Some("Explorer"),
            _ => None,
        };
        if let Some(home) = home {
            let pal = self.host.palette;
            let icon = extension::kind_icon(key);
            empty_state(ui, &pal, icon, &format!("In the {home}"), "Project mode shows this panel there.");
            return;
        }
        let key = drawn(self.host, key, self.library_open).to_string();
        if let Some(p) = self.panels.iter_mut().find(|p| p.key == key) {
            p.ext.ui(ui, self.host, &key);
        }
    }

    fn on_tab_button(&mut self, tab: &mut Tab, response: &egui::Response) {
        self.tab_rects.push((tab.key().to_string(), response.rect));
        if !self.is_closeable(tab) {
            return;
        }
        // The ✕ fades in on the front tab and on the tab under the pointer
        // (where the dock's own, brighter one takes over).
        let close = Rect::from_center_size(
            egui::pos2(response.rect.right() - 12.0, response.rect.center().y),
            egui::vec2(24.0, 24.0),
        );
        let over = response.contains_pointer();
        let front = self.front.iter().any(|k| k == tab.key());
        let t = fade(&response.ctx, response.id.with("close-x"), front || over);
        let on_it = response.ctx.pointer_hover_pos().is_some_and(|p| close.contains(p));
        if t > 0.0 && !(over && on_it) {
            let pal = self.host.palette;
            let x = Rect::from_center_size(close.center(), egui::vec2(9.0, 9.0));
            let stroke = Stroke::new(1.0, if over { pal.muted } else { pal.faint }.gamma_multiply(t));
            let painter = response.ctx.layer_painter(response.layer_id).with_clip_rect(response.interact_rect);
            painter.line_segment([x.left_top(), x.right_bottom()], stroke);
            painter.line_segment([x.right_top(), x.left_bottom()], stroke);
        }
    }

    fn is_closeable(&self, tab: &Tab) -> bool {
        !matches!(tab, Tab::Explorer)
    }

    fn on_close(&mut self, tab: &mut Tab) -> OnCloseResponse {
        // Duplicates are discarded; first instances keep their state and
        // come back from the Window menu.
        if tab.key().contains('#') {
            self.closed.push(tab.key().to_string());
        }
        OnCloseResponse::Close
    }

    fn add_popup(&mut self, ui: &mut Ui, path: NodePath) {
        let pal = self.host.palette;
        menu(ui, 180.0);
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.add_space(8.0);
            caption(ui, &pal, "Add a panel here");
        });
        ui.add_space(4.0);
        for kind in KINDS {
            if menu_item(ui, &pal, extension::kind_icon(kind), extension::kind_title(kind), false) {
                self.added.push((path, kind));
            }
        }
    }

    fn scroll_bars(&self, tab: &Tab) -> [bool; 2] {
        // These lay out (and scroll) their own columns / image.
        if matches!(wiring::kind_of(tab.key()), "explorer" | "pipeline" | "player") {
            [false, false]
        } else {
            [false, true]
        }
    }
}

impl BackpackApp {
    pub fn new(cc: &eframe::CreationContext<'_>, launch: Vec<PathBuf>) -> Self {
        let settings = AppSettings::load();
        theme::install_fonts(&cc.egui_ctx, &settings.font_family, settings.font_size);
        let mode: ThemeMode = cc.storage.and_then(|s| eframe::get_value(s, THEME_KEY)).unwrap_or_default();
        let saved_mode: Mode = cc.storage.and_then(|s| eframe::get_value(s, MODE_KEY)).unwrap_or_default();
        let mut host = Host::new(&cc.egui_ctx, settings, mode);
        host.palette.apply(&cc.egui_ctx);
        host.bot = Some(crate::deadline_bot::Bot::start(&cc.egui_ctx));
        host.recent_projects = cc.storage.and_then(|s| eframe::get_value(s, RECENT_KEY)).unwrap_or_default();
        let mut splash = Splash::new(&cc.egui_ctx);
        splash.set_status("Preparing workspace…", 0.15);
        Self {
            host,
            panels: Vec::new(),
            dock: DockState::new(Vec::new()),
            other_dock: None,
            dock_mode: saved_mode,
            settings_window: None,
            window_size: None,
            quick_open: QuickOpen::default(),
            overlay: NodeOverlay::default(),
            tab_rects: Vec::new(),
            dock_rect: Rect::NOTHING,
            splash: Some(splash),
            stage: Stage::Begin,
            icon: image::load_from_memory(crate::ICON_PNG).ok().map(|img| {
                let img = img.resize(48, 48, image::imageops::FilterType::Lanczos3).to_rgba8();
                let size = [img.width() as usize, img.height() as usize];
                let color = egui::ColorImage::from_rgba_unmultiplied(size, img.as_raw());
                cc.egui_ctx.load_texture("title-icon", color, egui::TextureOptions::LINEAR)
            }),
            path_copied: None,
            progress: 0.0,
            job_was_running: false,
            pending_import: launch,
            inbox: instance::listen(instance::PORT, cc.egui_ctx.clone()),
            saved_mode,
            updates: crate::update::Updater::new(),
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
                self.host.set_mode(self.saved_mode);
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
        let restore = |key: &str| {
            storage
                .and_then(|s| eframe::get_value::<DockState<Tab>>(s, key))
                .filter(|d| layout_is_valid(d, &self.panels))
        };
        let (restored, mut other) = (restore(DOCK_KEY), restore(OTHER_DOCK_KEY));
        // A kind added since the layouts were saved gets a tab in both.
        let add_new_kinds = |dock: &mut DockState<Tab>, panels: &[Panel]| {
            // Layouts saved before the known-list existed: everything in them is known.
            let known: Vec<String> = storage
                .and_then(|s| eframe::get_value(s, KNOWN_KEY))
                .unwrap_or_else(|| dock.iter_all_tabs().map(|(_, t)| wiring::kind_of(t.key()).to_string()).collect());
            for kind in KINDS {
                if !known.iter().any(|k| k == kind) && dock.find_tab(&Tab::of(kind)).is_none() {
                    place_tab(dock, panels, kind, false);
                }
            }
        };
        if let Some(dock) = &mut other {
            add_new_kinds(dock, &self.panels);
        }
        self.other_dock = other;
        self.dock = match restored {
            Some(mut dock) => {
                add_new_kinds(&mut dock, &self.panels);
                // First launch with modes: Projects and the Project Browser
                // now live in the Library and the Explorer (Project mode).
                if storage.and_then(|s| s.get_string(MODE_KEY)).is_none() {
                    for kind in MODE_PANELS {
                        if let Some(path) = dock.find_tab(&Tab::of(kind)) {
                            dock.remove_tab(path);
                        }
                    }
                }
                dock
            }
            None => default_layout(&self.panels),
        };
        // Instances without a tab in either layout (e.g. a stale saved list) are dropped.
        let in_dock: Vec<String> =
            (self.dock.iter_all_tabs().chain(self.other_dock.iter().flat_map(|d| d.iter_all_tabs())))
                .map(|(_, t)| t.key().to_string())
                .collect();
        let orphans: Vec<String> = self
            .panels
            .iter()
            .filter(|p| p.key.contains('#') && !in_dock.contains(&p.key))
            .map(|p| p.key.clone())
            .collect();
        for key in orphans {
            self.remove_panel(&key);
        }
        if let Some(mut edges) = storage.and_then(|s| eframe::get_value::<Vec<Edge>>(s, WIRING_KEY)) {
            // A kind added since the wiring was saved keeps its default wires.
            if let Some(known) = storage.and_then(|s| eframe::get_value::<Vec<String>>(s, KNOWN_KEY)) {
                let is_new = |key: &String| !known.iter().any(|k| k == wiring::kind_of(key));
                edges.extend(self.host.edges().into_iter().filter(|(s, d, _)| is_new(s) || is_new(d)));
            }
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
        if let Some(dock) = &mut self.other_dock
            && let Some(path) = dock.find_tab(&Tab::of(key))
        {
            dock.remove_tab(path);
        }
    }

    /// Show the current mode's layout (the first switch starts the other
    /// mode from the current arrangement).
    fn follow_mode(&mut self) {
        if self.host.mode == self.dock_mode || !matches!(self.stage, Stage::Done) {
            return;
        }
        let shown = self.other_dock.take().unwrap_or_else(|| self.dock.clone());
        self.other_dock = Some(std::mem::replace(&mut self.dock, shown));
        self.dock_mode = self.host.mode;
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
        self.settings_window = Some(SettingsWindow::new(&self.host.settings, self.host.theme));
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
        // The other mode starts again from this one.
        self.other_dock = None;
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

    /// The Window menu: navigation tools, the panels (✓ = open), new panels.
    fn window_menu(&mut self, ui: &mut Ui) {
        let pal = self.host.palette;
        menu(ui, 232.0);
        let tool = |icon, label, key| Row { icon: Some(icon), label, trailing: Some(key), ..Default::default() };
        if list_row(ui, &pal, "goto", tool(Icon::Search, "Go to folder…", "Ctrl K")).clicked() {
            self.quick_open.toggle(&self.host);
        }
        if list_row(ui, &pal, "wiring", tool(Icon::Link, "Panel wiring…", "Tab")).clicked() {
            self.overlay.toggle();
        }
        divider(ui, &pal);
        for kind in KINDS.iter().filter(|k| **k != PRIMARY) {
            let open = self.dock.find_tab(&Tab::of(kind)).is_some();
            let row = Row {
                icon: Some(extension::kind_icon(kind)),
                label: extension::kind_title(kind),
                check: Some(open),
                ..Default::default()
            };
            if list_row(ui, &pal, kind, row).clicked() {
                if open {
                    self.close_tab(kind);
                } else {
                    self.focus_kind(kind);
                }
            }
        }
        divider(ui, &pal);
        // Another instance of a kind (the same list as a tab bar's +).
        let new = Row { icon: Some(Icon::Plus), label: "New panel", ..Default::default() };
        let new = list_row(ui, &pal, "new", new);
        icons::chevron(
            ui.painter(),
            new.rect.right_center() - egui::vec2(14.0, 0.0),
            8.0,
            -std::f32::consts::FRAC_PI_2,
            pal.muted,
        );
        egui::containers::menu::SubMenu::new().show(ui, &new, |ui| {
            menu(ui, 170.0);
            for kind in KINDS {
                if menu_item(ui, &pal, extension::kind_icon(kind), extension::kind_title(kind), false) {
                    let key = self.new_instance(kind);
                    place_tab(&mut self.dock, &self.panels, &key, true);
                }
            }
        });
        if menu_item(ui, &pal, Icon::Refresh, "Reset layout", false) {
            self.reset_layout();
        }
    }

    /// The frameless window's title bar: wordmark, Window / Settings, the
    /// Assets / Project switch in the middle, the Import action and the
    /// window buttons. Dragging an empty area moves the window,
    /// double-click maximises.
    fn title_bar(&mut self, ui: &mut Ui) {
        let pal = self.host.palette;
        let ctx = ui.ctx().clone();
        let bar = ui.max_rect();
        let drag = ui.interact(bar, egui::Id::new("title-drag"), egui::Sense::click_and_drag());
        let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
        if drag.drag_started_by(egui::PointerButton::Primary) {
            ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
        }
        if drag.double_clicked() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized));
        }

        let (mut left_end, mut right_start) = (bar.left(), bar.right());
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            if window_button(ui, &pal, WindowGlyph::Close, "Close").clicked() {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            let (glyph, tip) =
                if maximized { (WindowGlyph::Restore, "Restore") } else { (WindowGlyph::Maximize, "Maximize") };
            if window_button(ui, &pal, glyph, tip).clicked() {
                ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized));
            }
            if window_button(ui, &pal, WindowGlyph::Minimize, "Minimize").clicked() {
                ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
            }
            ui.add_space(10.0);
            if button(ui, &pal, Kind::Primary, Some(Icon::Plus), "Import")
                .on_hover_text("Import files into the library — or drop them on the window")
                .clicked()
                && let Some(files) = rfd::FileDialog::new().set_title("Select files to import").pick_files()
            {
                self.host.emit(Event::ImportRequested(files));
            }
            ui.add_space(6.0);
            if crate::update::title_button(ui, &pal, &self.updates) {
                self.updates.open = true;
            }
            right_start = ui.min_rect().left();
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                ui.add_space(12.0);
                if let Some(icon) = &self.icon {
                    ui.add(egui::Image::new((icon.id(), egui::vec2(18.0, 18.0))));
                    ui.add_space(7.0);
                }
                ui.label(RichText::new("Moseng's Backpack").font(theme::serif(16.5)).color(pal.text));
                ui.add_space(14.0);
                let window = button(ui, &pal, Kind::Ghost, Some(Icon::Panel), "Window");
                egui::Popup::menu(&window).show(|ui| self.window_menu(ui));
                if button(ui, &pal, Kind::Ghost, Some(Icon::Sliders), "Settings").clicked() {
                    self.open_settings();
                }
                left_end = ui.min_rect().right();
            });
        });
        self.mode_switch(ui, bar, left_end, right_start);
    }

    /// The two modes, centred in the title bar. Assets: the Library is the
    /// BACKPACK tree and the Explorer its folders. Project: the Library is
    /// the open project and the Explorer its Project Browser.
    fn mode_switch(&mut self, ui: &mut Ui, bar: Rect, left_end: f32, right_start: f32) {
        let pal = self.host.palette;
        let segs = [Seg::Text("Assets"), Seg::Text("Project")];
        let rect = Rect::from_center_size(bar.center(), egui::vec2(segmented_width(ui, &segs, true), 30.0));
        if rect.left() < left_end + 16.0 || rect.right() > right_start - 16.0 {
            return; // no room
        }
        let selected = if self.host.mode == Mode::Assets { 0 } else { 1 };
        let layout = egui::Layout::left_to_right(egui::Align::Center);
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(layout));
        if let Some(i) = segmented(&mut child, &pal, "mode", &segs, Some(selected), true) {
            self.host.set_mode(if i == 0 { Mode::Assets } else { Mode::Project });
        }
    }

    /// Resize from the frameless window's edges (a 6 px band).
    fn edge_resize(&self, ctx: &egui::Context) {
        if ctx.input(|i| i.viewport().maximized.unwrap_or(false)) {
            return;
        }
        let Some(pos) = ctx.input(|i| i.pointer.hover_pos()) else { return };
        let r = ctx.content_rect();
        let m = 6.0;
        let (l, rt, t, b) =
            (pos.x - r.left() <= m, r.right() - pos.x <= m, pos.y - r.top() <= m, r.bottom() - pos.y <= m);
        use egui::viewport::ResizeDirection as D;
        let dir = match (l, rt, t, b) {
            (true, _, true, _) => D::NorthWest,
            (_, true, true, _) => D::NorthEast,
            (true, _, _, true) => D::SouthWest,
            (_, true, _, true) => D::SouthEast,
            (true, ..) => D::West,
            (_, true, ..) => D::East,
            (_, _, true, _) => D::North,
            (_, _, _, true) => D::South,
            _ => return,
        };
        ctx.set_cursor_icon(match dir {
            D::NorthWest | D::SouthEast => egui::CursorIcon::ResizeNwSe,
            D::NorthEast | D::SouthWest => egui::CursorIcon::ResizeNeSw,
            D::West | D::East => egui::CursorIcon::ResizeHorizontal,
            D::North | D::South => egui::CursorIcon::ResizeVertical,
        });
        if ctx.input(|i| i.pointer.primary_pressed()) {
            ctx.send_viewport_cmd(egui::ViewportCommand::BeginResize(dir));
        }
    }

    /// The status line: what the app is doing on the left, the open folder's
    /// path (click copies it) on the right, and a thin progress line that
    /// eases along while a job runs.
    fn status_bar(&mut self, ui: &mut Ui) {
        let pal = self.host.palette;
        let ctx = ui.ctx().clone();
        let bar = ui.max_rect();
        let progress = self.host.job.as_ref().and_then(|j| j.progress.lock().ok().map(|p| p.clone()));
        ui.horizontal_centered(|ui| {
            ui.add_space(14.0);
            let text = match &progress {
                Some(p) if p.total > 0 && !p.detail.is_empty() => {
                    format!("{}  {}/{} — {}", p.phase, p.done, p.total, p.detail)
                }
                _ => self.host.status.clone(),
            };
            ui.add(egui::Label::new(RichText::new(text).size(11.5).color(pal.muted)).truncate());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_space(14.0);
                let exp = self.host.active_explorer.clone();
                let browsing = exp == PRIMARY && drawn(&self.host, PRIMARY, true) != PRIMARY;
                let path = if browsing {
                    self.host.project_root.clone()
                } else {
                    self.host.pane(&exp).and_then(|p| p.location.as_ref()).map(|l| l.node.disk_path.clone())
                };
                let path = path.map(|p| p.to_string_lossy().replace('\\', "/")).unwrap_or_default();
                let copied = self.path_copied.is_some_and(|t| t.elapsed() < Duration::from_millis(900));
                let flash = fade(&ctx, egui::Id::new("path-copied"), copied);
                let color = mix(pal.faint, pal.ok, flash);
                let r = ui
                    .add(
                        egui::Label::new(RichText::new(&path).font(theme::mono(10.5)).color(color))
                            .truncate()
                            .sense(egui::Sense::click()),
                    )
                    .on_hover_text("Click to copy the path");
                if r.clicked() && !path.is_empty() {
                    ctx.copy_text(path);
                    self.path_copied = Some(Instant::now());
                    ctx.request_repaint_after(Duration::from_millis(920));
                }
                let note = match (&self.host.job, &progress) {
                    (Some(job), Some(p)) if p.total > 0 => format!("{} {}  {}/{}", job.title, p.phase, p.done, p.total),
                    (Some(job), Some(p)) => format!("{} {}", job.title, p.phase),
                    _ => match self.host.thumbs.pending() {
                        0 => String::new(),
                        n => format!("{n} thumbnails queued"),
                    },
                };
                if !note.is_empty() {
                    ui.add_space(12.0);
                    ui.label(RichText::new(note).size(11.5).color(pal.muted));
                }
            });
        });

        // Refresh fills the first half with sidecars, the second with previews.
        let target = match &progress {
            Some(p) if p.total > 0 => {
                let f = p.done as f32 / p.total as f32;
                match p.phase.as_str() {
                    "JSON" => f * 0.5,
                    "Previews" => 0.5 + f * 0.5,
                    _ => f,
                }
            }
            Some(_) => 0.0,
            None => 1.0,
        };
        let running = self.host.job.is_some();
        if running && !self.job_was_running {
            self.progress = 0.0;
        }
        self.job_was_running = running;
        let dt = ctx.input(|i| i.stable_dt).min(0.1);
        self.progress += (target - self.progress) * (1.0 - (-dt * 10.0).exp());
        let on = fade(&ctx, egui::Id::new("job-line"), running);
        if on > 0.0 {
            let line = Rect::from_min_size(bar.min, egui::vec2(bar.width(), 2.0));
            let done = Rect::from_min_size(bar.min, egui::vec2(bar.width() * self.progress, 2.0));
            ui.painter().rect_filled(line, 0.0, pal.divider.gamma_multiply(on));
            ui.painter().rect_filled(done, 1.0, pal.text_2.gamma_multiply(on));
            if (target - self.progress).abs() > 0.002 {
                ctx.request_repaint();
            }
        }
    }

    fn settings_window(&mut self, ctx: &egui::Context) {
        let Some(win) = &mut self.settings_window else { return };
        let outcome = win.show(ctx, &self.host, &self.updates);
        if win.take_check_now()
            && let Some(config) = win.update_config()
        {
            self.updates.set_config(config.clone());
            self.updates.check_now();
        }
        match outcome {
            Outcome::Open => {}
            Outcome::Cancelled => self.settings_window = None,
            Outcome::ResetMetadata => self.host.start_reset_metadata(),
            Outcome::Saved => {
                if let Some((on, token, every)) = win.edited_bot() {
                    let saved = BotConfig::update(&deadline::bot_config_path(), |c| {
                        c.backpack = on;
                        c.token = token;
                        c.every_minutes = every;
                    });
                    match saved {
                        Ok(_) => self.host.bot.iter().for_each(|b| b.reload()),
                        Err(e) => self.host.notify(format!("Saving the Deadline bot settings failed: {e}")),
                    }
                }
                if let Some(config) = win.update_config() {
                    self.updates.set_config(config.clone());
                }
                let old_drive = self.host.settings.drive_letter.clone();
                win.apply_to(&mut self.host.settings);
                self.host.theme = win.theme();
                self.settings_window = None;
                if let Err(e) = self.host.settings.save() {
                    self.host.notify(format!("Saving settings failed: {e}"));
                }
                // Logging, fonts and colours, then reopen the library (new
                // drive) or refresh it (same drive), as Python's `_apply_settings`.
                let s = &self.host.settings;
                logging::configure(s.debug_mode);
                theme::install_fonts(ctx, &s.font_family, s.font_size);
                self.host.palette = Palette::new(self.host.theme, s);
                self.host.palette.apply(ctx);
                if self.host.settings.drive_letter != old_drive || self.host.root.is_none() {
                    self.host.init_library();
                } else {
                    self.host.full_refresh();
                }
            }
        }
    }

    /// Files held over the window: the page dims and a dashed drop target
    /// fades in.
    fn drop_overlay(&self, ctx: &egui::Context) {
        let count = ctx.input(|i| i.raw.hovered_files.len());
        let t = fade(ctx, egui::Id::new("drop-overlay"), count > 0);
        if t <= 0.0 {
            return;
        }
        let pal = self.host.palette;
        let screen = ctx.content_rect();
        let mut painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::new("drop-overlay")));
        painter.set_opacity(t);
        painter.rect_filled(screen, 0.0, pal.bg.gamma_multiply(0.88));
        let zone = screen.shrink(20.0 + (1.0 - t) * 10.0);
        painter.rect_filled(zone, 16.0, pal.card.gamma_multiply(0.6));
        painter.extend(egui::Shape::dashed_line(
            &rounded_outline(zone, 16.0),
            Stroke::new(1.5, pal.border_strong),
            9.0,
            7.0,
        ));
        let c = screen.center();
        painter.circle(c - egui::vec2(0.0, 44.0), 26.0, pal.inset, Stroke::new(1.0, pal.border));
        icons::paint(&painter, Icon::Download, c - egui::vec2(0.0, 44.0), 22.0, pal.text);
        painter.text(c, egui::Align2::CENTER_CENTER, "Drop to import", theme::serif(24.0), pal.text);
        let hint =
            if count > 1 { format!("{count} items go to the Importer") } else { "It goes to the Importer".into() };
        painter.text(
            c + egui::vec2(0.0, 28.0),
            egui::Align2::CENTER_CENTER,
            hint,
            egui::FontId::proportional(13.0),
            pal.muted,
        );
    }

    /// The latest notice as a toast in the corner: it rises in, stays a few
    /// seconds and fades.
    fn toast(&self, ctx: &egui::Context) {
        let Some((msg, age, ttl)) = self.host.notice_age() else { return };
        let pal = self.host.palette;
        let enter = egui::emath::easing::cubic_out((age / theme::BASE).clamp(0.0, 1.0));
        let exit = ((ttl - age) / 0.3).clamp(0.0, 1.0);
        let screen = ctx.content_rect();
        let mut painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, egui::Id::new("toast")));
        let galley = painter.layout(msg.to_string(), egui::FontId::proportional(12.5), pal.text, 400.0);
        let size = galley.size() + egui::vec2(36.0 + 16.0, 22.0);
        let rect = Rect::from_min_size(
            egui::pos2(
                screen.right() - size.x - 16.0,
                screen.bottom() - STATUS_H - size.y - 12.0 + (1.0 - enter) * 14.0,
            ),
            size,
        );
        painter.set_opacity(enter.min(exit));
        let shadow = egui::Shadow { offset: [0, 8], blur: 24, spread: 0, color: Color32::from_black_alpha(110) };
        painter.add(shadow.as_shape(rect, 10));
        painter.rect_filled(rect, 10.0, pal.raised);
        painter.rect_stroke(rect, 10.0, Stroke::new(1.0, pal.border), egui::StrokeKind::Inside);
        let failed = msg.to_lowercase().contains("fail") || msg.to_lowercase().contains("could not");
        let (icon, tint) = if failed { (Icon::Alert, pal.danger) } else { (Icon::Check, pal.ok) };
        icons::paint(&painter, icon, egui::pos2(rect.left() + 19.0, rect.top() + 11.0 + 8.0), 14.0, tint);
        painter.galley(rect.min + egui::vec2(36.0, 11.0), galley, pal.text);
        if age < theme::BASE || ttl - age < 0.3 {
            ctx.request_repaint();
        } else {
            ctx.request_repaint_after(Duration::from_secs_f32(ttl - 0.3 - age));
        }
    }

    /// The dock: every panel a card on the page, a gap between them.
    fn dock_area(&mut self, ui: &mut Ui) {
        let pal = self.host.palette;
        let gap = theme::GAP as i8;
        let frame =
            egui::Frame::NONE.fill(pal.bg).inner_margin(egui::Margin { left: gap, right: gap, top: 2, bottom: 4 });
        egui::CentralPanel::default().frame(frame).show(ui, |ui| {
            self.dock_rect = ui.max_rect();
            let style = pal.dock_style(ui.style());
            let (mut closed, mut added) = (Vec::new(), Vec::new());
            self.tab_rects.clear();
            let front: Vec<String> = self
                .dock
                .iter_leaves()
                .filter_map(|(_, leaf)| leaf.tabs.get(leaf.active.0))
                .map(|t| t.key().to_string())
                .collect();
            let library_open = self.dock.find_tab(&Tab::of("library")).is_some();
            let mut viewer = Viewer {
                host: &mut self.host,
                panels: &mut self.panels,
                tab_rects: &mut self.tab_rects,
                front: &front,
                library_open,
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
            self.card_chrome(ui, &pal);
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

    /// What egui_dock can't draw: each card's outline (a little brighter
    /// for the focused one) with the hairline under its tabs, and a grip
    /// that fades in on the gap being hovered or dragged.
    fn card_chrome(&self, ui: &Ui, pal: &Palette) {
        let ctx = ui.ctx();
        let painter = ui.painter();
        let focused = self.dock.focused_leaf();
        for (path, leaf) in self.dock.iter_leaves() {
            let r = leaf.rect;
            if path.surface != SurfaceIndex::main() || !r.is_positive() {
                continue;
            }
            let f = fade(ctx, egui::Id::new(("card-focus", path.node.0)), focused == Some(path));
            let y = r.top() + theme::TAB_BAR - 0.5;
            painter.hline((r.left() + 1.0)..=(r.right() - 1.0), y, Stroke::new(1.0, pal.divider));
            let outline = Stroke::new(1.0, mix(pal.border, pal.border_strong, f));
            painter.rect_stroke(r, theme::RADIUS, outline, egui::StrokeKind::Inside);
        }
        let (hover, origin, down) =
            ctx.input(|i| (i.pointer.hover_pos(), i.pointer.press_origin(), i.pointer.primary_down()));
        let half = theme::GAP / 2.0;
        for (path, node) in self.dock.iter_all_nodes() {
            if path.surface != SurfaceIndex::main() {
                continue;
            }
            let (gap, grip) = match node {
                egui_dock::Node::Horizontal(s) => {
                    let x = s.rect.left() + s.rect.width() * s.fraction;
                    (Rect::from_x_y_ranges((x - half)..=(x + half), s.rect.y_range()), egui::vec2(3.0, 44.0))
                }
                egui_dock::Node::Vertical(s) => {
                    let y = s.rect.top() + s.rect.height() * s.fraction;
                    (Rect::from_x_y_ranges(s.rect.x_range(), (y - half)..=(y + half)), egui::vec2(44.0, 3.0))
                }
                _ => continue,
            };
            let active =
                if down { origin.is_some_and(|o| gap.contains(o)) } else { hover.is_some_and(|p| gap.contains(p)) };
            let t = fade(ctx, egui::Id::new(("card-gap", path.node.0)), active);
            if t > 0.0 {
                let pill = Rect::from_center_size(gap.center(), grip);
                painter.rect_filled(
                    pill,
                    1.5,
                    mix(pal.muted, pal.text, if down { 1.0 } else { 0.0 }).gamma_multiply(t),
                );
            }
        }
    }
}

impl eframe::App for BackpackApp {
    /// Tab (outside text fields) toggles the wiring overlay; it is taken out
    /// of the input before egui uses it to move keyboard focus.
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        let blocked = ctx.text_edit_focused()
            || self.splash.is_some()
            || self.settings_window.is_some()
            || self.updates.open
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
        self.updates.poll(&ctx);
        for notice in self.updates.take_notices() {
            self.host.notify(notice);
        }
        // Files dropped on the app's icon while it runs: bring the window up.
        // A notice (a Houdini cook finished): show it, read the project again.
        if let Some(rx) = &self.inbox {
            let before = self.pending_import.len();
            while let Ok(message) = rx.try_recv() {
                match message {
                    instance::Message::Paths(paths) => self.pending_import.extend(paths),
                    instance::Message::Notice(text) => {
                        self.host.notify(text);
                        self.host.pipe.rescan(&ctx);
                    }
                    instance::Message::Updates => {
                        self.updates.open = true;
                        self.updates.check_now();
                        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                    }
                }
            }
            if self.pending_import.len() > before {
                ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            }
        }
        if matches!(self.stage, Stage::Done) && !self.panels.is_empty() && !self.pending_import.is_empty() {
            let paths = std::mem::take(&mut self.pending_import);
            self.host.emit(Event::ImportRequested(paths));
        }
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
            for (key, mode) in [(egui::Key::Num1, Mode::Assets), (egui::Key::Num2, Mode::Project)] {
                if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, key)) && self.host.mode != mode {
                    self.host.set_mode(mode);
                }
            }
            if self.overlay.is_open() && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
                self.overlay.close();
            }

            let pal = self.host.palette;
            self.edge_resize(&ctx);
            egui::Panel::top("title-bar")
                .exact_size(TITLE_H)
                .show_separator_line(false)
                .frame(egui::Frame::NONE.fill(pal.bg))
                .show(ui, |ui| self.title_bar(ui));
            egui::Panel::bottom("status")
                .exact_size(STATUS_H)
                .show_separator_line(false)
                .frame(egui::Frame::NONE.fill(pal.bg))
                .show(ui, |ui| self.status_bar(ui));
            self.follow_mode();
            self.dock_area(ui);

            let pal = self.host.palette;
            self.overlay.show(&ctx, &mut self.host, &self.tab_rects, self.dock_rect, &pal);
            self.quick_open.show(&ctx, &mut self.host);
            self.drop_overlay(&ctx);
            self.toast(&ctx);
            self.settings_window(&ctx);
            if self.updates.open
                && self.settings_window.is_none()
                && let crate::update::DialogAction::OpenSettings = crate::update::dialog(&ctx, &pal, &mut self.updates)
            {
                self.open_settings();
                if let Some(win) = &mut self.settings_window {
                    win.show_updates_page();
                }
            }
            if self.host.request_settings {
                self.host.request_settings = false;
                self.open_settings();
            }
            self.dispatch();
        }
        if let Some(s) = &mut self.splash {
            s.show(&ctx, &self.host.palette);
            if s.is_done() {
                self.splash = None;
            }
        }
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        // The mode may have changed after this frame's layout was shown.
        self.follow_mode();
        if !self.panels.is_empty() {
            eframe::set_value(storage, DOCK_KEY, &self.dock);
            match &self.other_dock {
                Some(other) => eframe::set_value(storage, OTHER_DOCK_KEY, other),
                None => storage.set_string(OTHER_DOCK_KEY, String::new()),
            }
            eframe::set_value(storage, KNOWN_KEY, &KINDS);
            let keys: Vec<&str> = self.panels.iter().map(|p| p.key.as_str()).collect();
            eframe::set_value(storage, PANELS_KEY, &keys);
            eframe::set_value(storage, WIRING_KEY, &self.host.edges());
            eframe::set_value(storage, THEME_KEY, &self.host.theme);
            eframe::set_value(storage, MODE_KEY, &self.host.mode);
            eframe::set_value(storage, RECENT_KEY, &self.host.recent_projects);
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
