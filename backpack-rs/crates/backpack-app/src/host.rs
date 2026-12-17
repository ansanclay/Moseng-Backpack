//! The host: shared state and services every panel works with — library and
//! project trees, the Explorer instances (each with its own open folder,
//! scan results, search/sort and selection), the wiring between panel
//! instances, filter states, the tag registry, thumbnails, background jobs,
//! the Collection tray and the event queue. Panels only talk to each other
//! through this.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use backpack_core::downscale::{self, DownscaleReport};
use backpack_core::filter::{self, FilterState, SortMode, View};
use backpack_core::folder_model::{self, FolderNode, ScanMode};
use backpack_core::import::{self, ImportKind, ImportPlan, ImportReport};
use backpack_core::meta::{self, AssetMeta, MaterialMeta};
use backpack_core::scanner::{self, ScanResult, ScannedAsset, ScannedMaterial};
use backpack_core::seqname;
use backpack_core::settings::AppSettings;
use backpack_core::tags::{self, TagRegistry};
use backpack_core::{preview, pyfs, root};

use crate::event::Event;
use crate::theme::{Palette, ThemeMode};
use crate::thumbs::ThumbCache;
use crate::watcher::FolderWatcher;
use crate::wiring::{self, Edge, Port};

/// The first Explorer — the dock's centre, always present.
pub const PRIMARY: &str = "explorer";

/// What the first Library and the first Explorer show (the title bar's
/// switch): the BACKPACK library, or the open project — its tree in the
/// Library, the Project Browser in the Explorer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Mode {
    #[default]
    Assets,
    Project,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Library,
    Project,
}

/// The folder open in an Explorer.
#[derive(Clone, Debug)]
pub struct Location {
    pub node: FolderNode,
    /// Root that `rel_path`s are computed against (BACKPACK or the project).
    pub scan_root: PathBuf,
    pub source: Source,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ItemRef {
    Material(usize),
    /// A map/mesh inside a material (material index, map index).
    Map(usize, usize),
    Asset(usize),
}

pub enum Item<'a> {
    Material(&'a ScannedMaterial),
    Asset(&'a ScannedAsset),
}

/// An item gathered in the Collection tray.
#[derive(Clone)]
pub enum Owned {
    Material(ScannedMaterial),
    Asset(ScannedAsset),
}

impl Owned {
    pub fn path(&self) -> &Path {
        match self {
            Owned::Material(m) => &m.path,
            Owned::Asset(a) => &a.path,
        }
    }

    pub fn is_material(&self) -> bool {
        matches!(self, Owned::Material(_))
    }
}

/// One Explorer instance: the folder it shows and how.
#[derive(Default)]
pub struct Pane {
    pub location: Option<Location>,
    pub materials: Vec<ScannedMaterial>,
    pub assets: Vec<ScannedAsset>,
    /// Filtered + sorted indices into `materials` / `assets`.
    pub view: View,
    /// Lower-cased search query.
    pub search: String,
    pub sort: SortMode,
    pub latest_only: bool,
    /// Project folders: also show files of sub-folders.
    pub include_subfolders: bool,
    pub scanning: bool,
    selection: Vec<PathBuf>,
    selected: HashSet<PathBuf>,
    lookup: HashMap<PathBuf, ItemRef>,
    size_cache: HashMap<PathBuf, u64>,
    scan_gen: u64,
}

impl Pane {
    pub fn item_ref(&self, path: &Path) -> Option<ItemRef> {
        self.lookup.get(path).copied()
    }

    pub fn item(&self, path: &Path) -> Option<Item<'_>> {
        Some(match self.item_ref(path)? {
            ItemRef::Material(i) => Item::Material(&self.materials[i]),
            ItemRef::Map(i, j) => Item::Asset(&self.materials[i].maps[j]),
            ItemRef::Asset(i) => Item::Asset(&self.assets[i]),
        })
    }

    fn owned(&self, path: &Path) -> Option<Owned> {
        Some(match self.item(path)? {
            Item::Material(m) => Owned::Material(m.clone()),
            Item::Asset(a) => Owned::Asset(a.clone()),
        })
    }

    pub fn selection(&self) -> &[PathBuf] {
        &self.selection
    }

    /// A pane showing `materials` with `selection` selected (tests).
    #[cfg(test)]
    pub fn showing(materials: Vec<ScannedMaterial>, selection: Vec<PathBuf>) -> Pane {
        let mut pane = Pane { materials, ..Default::default() };
        pane.rebuild_lookup();
        pane.selected = selection.iter().cloned().collect();
        pane.selection = selection;
        pane
    }

    pub fn is_selected(&self, path: &Path) -> bool {
        self.selected.contains(path)
    }

    pub fn total(&self) -> usize {
        self.materials.len() + self.assets.len()
    }

    fn asset_mut(&mut self, path: &Path) -> Option<&mut ScannedAsset> {
        match self.item_ref(path)? {
            ItemRef::Map(i, j) => Some(&mut self.materials[i].maps[j]),
            ItemRef::Asset(i) => Some(&mut self.assets[i]),
            ItemRef::Material(_) => None,
        }
    }

    fn material_mut(&mut self, path: &Path) -> Option<&mut ScannedMaterial> {
        match self.item_ref(path)? {
            ItemRef::Material(i) => Some(&mut self.materials[i]),
            _ => None,
        }
    }

    fn rebuild_lookup(&mut self) {
        self.lookup.clear();
        for (i, m) in self.materials.iter().enumerate() {
            self.lookup.insert(m.path.clone(), ItemRef::Material(i));
            for (j, a) in m.maps.iter().enumerate() {
                self.lookup.insert(a.path.clone(), ItemRef::Map(i, j));
            }
        }
        for (i, a) in self.assets.iter().enumerate() {
            self.lookup.insert(a.path.clone(), ItemRef::Asset(i));
        }
    }

    fn clear_results(&mut self) {
        self.materials.clear();
        self.assets.clear();
        self.lookup.clear();
        self.view = View::default();
        self.size_cache.clear();
        self.scanning = false;
    }
}

#[derive(Clone, Debug, Default)]
pub struct JobProgress {
    pub phase: String,
    pub done: usize,
    pub total: usize,
    pub detail: String,
}

enum JobOutcome {
    Refresh {
        created: usize,
        removed: usize,
        previews: usize,
        orphans: usize,
    },
    Import(Result<ImportReport, String>),
    /// Sequence Namer: how many files and folders were renamed.
    Rename(Result<usize, String>),
    Downscale {
        target: String,
        report: DownscaleReport,
    },
    /// Preview generated for a new tag head; registry updated on the UI thread.
    TagHead {
        tag: String,
        head: PathBuf,
    },
    ResetMetadata {
        removed: usize,
    },
    /// Items moved to the Recycle Bin.
    Delete {
        count: usize,
        result: Result<(), String>,
    },
    /// Old product versions moved to the Recycle Bin.
    CleanVersions {
        count: usize,
        size: u64,
        result: Result<(), String>,
    },
}

pub struct Job {
    pub title: String,
    pub progress: Arc<Mutex<JobProgress>>,
    handle: JoinHandle<JobOutcome>,
}

const NOTICE_TTL: Duration = Duration::from_secs(6);
/// How many projects the recent list keeps.
const RECENT_PROJECTS: usize = 8;
const IMAGE_HEAD_EXTS: &[&str] = &[".png", ".jpg", ".jpeg", ".bmp", ".tga", ".tif", ".tiff", ".exr", ".hdr"];

pub fn now_secs() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

type ScanMsg = (String, u64, ScanResult);

pub struct Host {
    pub ctx: egui::Context,
    pub settings: AppSettings,
    pub palette: Palette,
    /// Built-in palette or the settings' three colours (kept in the app's
    /// own state, not in the settings shared with the Python app).
    pub theme: ThemeMode,
    /// `DRIVE:\BACKPACK`
    pub root: Option<PathBuf>,
    pub library: Option<FolderNode>,
    pub project_root: Option<PathBuf>,
    pub project: Option<FolderNode>,
    /// Projects opened lately, the latest first (kept in the app's own
    /// state, like the layout).
    pub recent_projects: Vec<PathBuf>,
    /// Explorer instances by key (public so an Explorer can read its pane
    /// while drawing thumbnails from `thumbs`).
    pub panes: BTreeMap<String, Pane>,
    /// The Explorer the user worked in last — keyboard shortcuts and
    /// Quick-Open act on it.
    pub active_explorer: String,
    /// Assets or Project. Follows the first Explorer: opening a library
    /// folder in it is Assets, a project folder Project.
    pub mode: Mode,
    /// Project mode: the first Explorer shows a project folder's files
    /// (picked in the tree) instead of the Project Browser.
    pub project_files: bool,
    /// Filter instances' state by key.
    filters: HashMap<String, FilterState>,
    /// The folder last picked in each Library / Projects instance.
    sources: HashMap<String, (FolderNode, Source)>,
    /// Every registered panel instance, in creation order.
    panels: Vec<String>,
    edges: BTreeSet<Edge>,
    /// The Collection tray, shared by every Collection panel (session only).
    pub tray: Vec<Owned>,
    /// The Explorer whose selection was most recently non-empty.
    last_selection: Option<String>,
    pub tags: TagRegistry,
    pub thumbs: ThumbCache,
    /// Auto-reload when an open folder changes on disk.
    watcher: FolderWatcher,
    pub status: String,
    /// A job result shown over `status` for a few seconds.
    notice: Option<(String, Instant)>,
    pub job: Option<Job>,
    /// Set by panels that want the Settings window opened.
    pub request_settings: bool,
    /// The open project's pipeline (shots, scene versions, outputs).
    pub pipe: crate::pipe::Pipeline,
    /// A running Moseng's Hassan.
    pub hou: crate::hou::HoudiniLink,
    /// A running Moseng's Hassan for Blender.
    pub blend: crate::hou::HoudiniLink,
    /// The Deadline Telegram bot (started by the app, not in tests).
    pub bot: Option<crate::deadline_bot::Bot>,
    events: Vec<Event>,
    scan_gen: u64,
    scan_tx: Sender<ScanMsg>,
    scan_rx: Receiver<ScanMsg>,
}

impl Host {
    pub fn new(ctx: &egui::Context, settings: AppSettings, theme: ThemeMode) -> Self {
        let (scan_tx, scan_rx) = channel();
        Self {
            ctx: ctx.clone(),
            palette: Palette::new(theme, &settings),
            theme,
            settings,
            root: None,
            library: None,
            project_root: None,
            project: None,
            recent_projects: Vec::new(),
            panes: BTreeMap::new(),
            active_explorer: PRIMARY.to_string(),
            mode: Mode::Assets,
            project_files: false,
            filters: HashMap::new(),
            sources: HashMap::new(),
            panels: Vec::new(),
            edges: BTreeSet::new(),
            tray: Vec::new(),
            last_selection: None,
            tags: TagRegistry::new(),
            thumbs: ThumbCache::new(ctx),
            watcher: FolderWatcher::new(ctx),
            status: String::new(),
            notice: None,
            job: None,
            request_settings: false,
            pipe: crate::pipe::Pipeline::default(),
            hou: crate::hou::HoudiniLink::default(),
            blend: crate::hou::HoudiniLink::new(crate::hou::Dcc::Blender),
            bot: None,
            events: Vec::new(),
            scan_gen: 0,
            scan_tx,
            scan_rx,
        }
    }

    // ── Events ──────────────────────────────────────────────────────────────

    pub fn emit(&mut self, event: Event) {
        if !self.events.contains(&event) {
            self.events.push(event);
        }
        self.ctx.request_repaint();
    }

    pub fn take_events(&mut self) -> Vec<Event> {
        std::mem::take(&mut self.events)
    }

    // ── Panel instances & wiring ────────────────────────────────────────────

    /// A panel instance was created. The first instance of each kind is wired
    /// to the first instances of the kinds it links with (so the app works
    /// out of the box); duplicates start unwired, i.e. independent — as in
    /// Python's `_add_default_edges_for`.
    pub fn register_panel(&mut self, key: &str) {
        if self.panels.iter().any(|k| k == key) {
            return;
        }
        self.panels.push(key.to_string());
        let kind = wiring::kind_of(key);
        match kind {
            "explorer" => {
                self.panes.insert(key.to_string(), Pane::default());
            }
            "filter" => {
                self.filters.insert(key.to_string(), FilterState::default());
            }
            _ => {}
        }
        if self.panels.iter().filter(|k| wiring::kind_of(k) == kind).count() == 1 {
            for &(s, t, port) in wiring::LINKS {
                let first = |k: &str| self.first_of(k).filter(|o| *o != key).map(str::to_string);
                let dst = if s == kind { first(t) } else { None };
                let src = if t == kind { first(s) } else { None };
                if let Some(dst) = dst {
                    self.edges.insert((key.to_string(), dst, port));
                }
                if let Some(src) = src {
                    self.edges.insert((src, key.to_string(), port));
                }
            }
        }
        if kind == "explorer" {
            // Python's `_seed_explorer`: show what a wired source has picked.
            let seed = self
                .edges
                .iter()
                .filter(|(_, d, p)| d == key && *p == Port::Address)
                .find_map(|(s, _, _)| self.sources.get(s).cloned());
            if let Some((node, source)) = seed {
                self.open_location(key, node, source);
            }
        }
        self.emit(Event::WiringChanged);
    }

    /// A duplicate panel was closed: forget its state and wiring.
    pub fn unregister_panel(&mut self, key: &str) {
        self.panels.retain(|k| k != key);
        self.panes.remove(key);
        self.filters.remove(key);
        self.sources.remove(key);
        self.edges.retain(|(s, d, _)| s != key && d != key);
        if self.last_selection.as_deref() == Some(key) {
            self.last_selection = None;
        }
        if self.active_explorer == key {
            self.active_explorer = PRIMARY.to_string();
        }
        self.update_watch();
        self.recompute_all_views();
        self.emit(Event::WiringChanged);
    }

    /// The first registered instance of `kind`.
    pub fn first_of(&self, kind: &str) -> Option<&str> {
        self.panels.iter().find(|k| wiring::kind_of(k) == kind).map(String::as_str)
    }

    pub fn edges(&self) -> Vec<Edge> {
        self.edges.iter().cloned().collect()
    }

    #[cfg(test)]
    pub fn has_edge(&self, src: &str, dst: &str, port: Port) -> bool {
        self.edges.iter().any(|(s, d, p)| s == src && d == dst && *p == port)
    }

    /// Replace the wiring with a saved set; edges between instances that no
    /// longer exist (or kinds that don't link) are dropped.
    pub fn set_edges(&mut self, edges: Vec<Edge>) {
        let known = |k: &str| self.panels.iter().any(|p| p == k);
        self.edges =
            edges.into_iter().filter(|(s, d, p)| known(s) && known(d) && wiring::link_port(s, d) == Some(*p)).collect();
        self.recompute_all_views();
        self.emit(Event::WiringChanged);
    }

    /// Connect / disconnect, with the data-flow side effects of Python's
    /// `set_edge`: a new address source opens its folder, losing the last
    /// one empties the Explorer, a filter change re-filters.
    pub fn set_edge(&mut self, src: &str, dst: &str, port: Port, on: bool) {
        let edge = (src.to_string(), dst.to_string(), port);
        let changed = if on { self.edges.insert(edge) } else { self.edges.remove(&edge) };
        if !changed {
            return;
        }
        match port {
            Port::Address if self.panes.contains_key(dst) => {
                if on {
                    if let Some((node, source)) = self.sources.get(src).cloned() {
                        self.open_location(dst, node, source);
                    }
                } else if self.source_of(dst, Port::Address).is_none() {
                    self.clear_explorer(dst);
                }
            }
            Port::Filter => self.apply_view(dst),
            _ => {}
        }
        self.emit(Event::WiringChanged);
    }

    /// The (first) instance wired into `dst`'s `port`.
    pub fn source_of(&self, dst: &str, port: Port) -> Option<&str> {
        self.edges.iter().find(|(_, d, p)| d == dst && *p == port).map(|(s, _, _)| s.as_str())
    }

    pub fn targets_of(&self, src: &str, port: Port) -> Vec<String> {
        self.edges.iter().filter(|(s, _, p)| s == src && *p == port).map(|(_, d, _)| d.clone()).collect()
    }

    /// The Explorer feeding a consumer panel (Inspector, Synapse, …).
    pub fn explorer_for(&self, panel: &str) -> Option<&str> {
        let port = *wiring::inputs(wiring::kind_of(panel)).first()?;
        self.edges
            .iter()
            .find(|(s, d, p)| d == panel && *p == port && self.panes.contains_key(s))
            .map(|(s, _, _)| s.as_str())
    }

    pub fn pane(&self, exp: &str) -> Option<&Pane> {
        self.panes.get(exp)
    }

    /// The pane of the Explorer feeding `panel`.
    pub fn pane_for(&self, panel: &str) -> Option<&Pane> {
        self.explorer_for(panel).and_then(|e| self.panes.get(e))
    }

    /// The folder last picked in a Library / Projects instance.
    pub fn source_selection(&self, src: &str) -> Option<&Path> {
        self.sources.get(src).map(|(n, _)| n.disk_path.as_path())
    }

    // ── Library / project ───────────────────────────────────────────────────

    /// (Re)open the library on the configured drive, restore the project and
    /// the last folder — Python's `init_drive`. The startup screen runs the
    /// same steps one frame apart so it can describe each.
    pub fn init_library(&mut self) {
        if self.begin_library() {
            self.load_tags();
            self.build_tree();
            self.restore_project();
            self.open_last_folder();
        }
    }

    /// Step 1: empty every Explorer and open `DRIVE:\BACKPACK` (Linux:
    /// `<mount>/BACKPACK`), created if missing; `false` when there is no
    /// usable drive.
    pub fn begin_library(&mut self) -> bool {
        for pane in self.panes.values_mut() {
            pane.location = None;
            pane.clear_results();
            pane.selection.clear();
            pane.selected.clear();
        }
        self.sources.clear();
        let letter = crate::platform::normalize_drive(&self.settings.drive_letter);
        if letter.is_empty() {
            self.set_root(None);
            self.status = "Choose the library drive in Settings.".into();
            self.emit(Event::LibraryLoaded);
            return false;
        }
        let root_path = crate::platform::library_root(&letter);
        if let Err(e) = fs::create_dir_all(&root_path) {
            self.set_root(None);
            self.status = format!("Cannot open {}: {e}", root_path.display());
            self.emit(Event::LibraryLoaded);
            return false;
        }
        self.status = format!("BACKPACK: {}", root_path.display());
        // Libraries laid out the old way move their data into `cache/`.
        let moved = root::migrate_library_layout(&root_path);
        if !moved.is_empty() {
            log::info!("moved {} into {}", moved.join(", "), root::cache_dir(&root_path).display());
            self.notify(format!("Library data moved into {}", root::cache_dir(&root_path).display()));
        }
        self.set_root(Some(root_path));
        true
    }

    /// Step 2: the tag registry.
    pub fn load_tags(&mut self) {
        if let Some(r) = &self.root {
            self.tags = tags::load_tag_registry(r);
        }
    }

    /// Step 3: the library folder tree.
    pub fn build_tree(&mut self) {
        self.reload_library_tree();
    }

    /// A project from the settings that still exists.
    pub fn has_project_to_restore(&self) -> bool {
        !self.settings.project_root.is_empty() && Path::new(&self.settings.project_root).exists()
    }

    /// Step 4: the active project.
    pub fn restore_project(&mut self) {
        if self.has_project_to_restore() {
            let project = PathBuf::from(&self.settings.project_root);
            self.remember_project(&project);
            self.project = Some(folder_model::build_project_tree(&project));
            root::set_project_root(Some(project.clone()));
            self.pipe.open(Some(&project), &self.ctx);
            self.project_root = Some(project);
        }
    }

    /// Step 5: the last folder, through the first Library panel (Python's
    /// `_navigate_to_path(last)`).
    pub fn open_last_folder(&mut self) {
        self.open_last_library_folder();
        self.emit(Event::LibraryLoaded);
    }

    fn open_last_library_folder(&mut self) {
        let Some(library) = self.library.as_ref() else { return };
        let last = PathBuf::from(&self.settings.last_folder_path);
        let node = library.find(&last).unwrap_or(library).clone();
        match self.first_of("library").map(str::to_string) {
            Some(lib) => self.select_source(&lib, node, Source::Library),
            None => self.open_location(PRIMARY, node, Source::Library),
        }
    }

    /// Switch modes. Project (also when already in it) shows the Project
    /// Browser; Assets takes the first Explorer back to the last library
    /// folder if it shows a project folder.
    pub fn set_mode(&mut self, mode: Mode) {
        self.project_files = false;
        self.mode = mode;
        let in_library =
            self.panes.get(PRIMARY).and_then(|p| p.location.as_ref()).is_some_and(|l| l.source == Source::Library);
        if mode == Mode::Assets && !in_library {
            self.open_last_library_folder();
        }
    }

    /// Any Explorer still scanning.
    pub fn any_scanning(&self) -> bool {
        self.panes.values().any(|p| p.scanning)
    }

    fn set_root(&mut self, root_path: Option<PathBuf>) {
        root::set_backpack_root(root_path.clone());
        self.thumbs.set_library_root(root_path.as_deref());
        self.thumbs.clear();
        self.watcher.watch(&[]);
        self.watcher.set_ignored(root_path.iter().map(|r| root::cache_dir(r)).collect());
        if root_path.is_none() {
            self.library = None;
            self.tags.clear();
        }
        self.root = root_path;
    }

    pub fn reload_library_tree(&mut self) {
        if let Some(r) = &self.root {
            self.library = Some(folder_model::build_folder_tree(r, self.settings.quixel_enabled));
        }
    }

    pub fn reload_project_tree(&mut self) {
        if let Some(p) = &self.project_root {
            self.project = Some(folder_model::build_project_tree(p));
        }
    }

    /// Rebuild the folder trees and re-scan (Python's `_full_refresh`).
    pub fn full_refresh(&mut self) {
        self.reload_library_tree();
        self.reload_project_tree();
        self.rescan_all();
        self.emit(Event::LibraryChanged);
    }

    pub fn open_project(&mut self, path: PathBuf) {
        self.remember_project(&path);
        self.project = Some(folder_model::build_project_tree(&path));
        self.settings.project_root = path.to_string_lossy().into_owned();
        root::set_project_root(Some(path.clone()));
        self.pipe.open(Some(&path), &self.ctx);
        self.project_root = Some(path);
        let _ = self.settings.save();
        self.status = format!("Project: {}", self.settings.project_root);
        // A project just opened: show it in the Project Browser.
        self.set_mode(Mode::Project);
        self.emit(Event::ProjectChanged);
    }

    /// Put a project first in the recent list.
    pub fn remember_project(&mut self, path: &Path) {
        let key = |p: &Path| pyfs::normcase(&p.to_string_lossy());
        let path_key = key(path);
        self.recent_projects.retain(|p| key(p) != path_key);
        self.recent_projects.insert(0, path.to_path_buf());
        self.recent_projects.truncate(RECENT_PROJECTS);
    }

    /// Forget a recent project (its folder is gone).
    pub fn forget_project(&mut self, path: &Path) {
        self.recent_projects.retain(|p| p != path);
    }

    pub fn new_project(&mut self, parent: &Path, name: &str) -> Result<(), String> {
        let path = folder_model::scaffold_project(parent, name, &self.settings.project_template)
            .map_err(|e| format!("Could not create project: {e}"))?;
        self.open_project(path);
        Ok(())
    }

    pub fn close_project(&mut self) {
        self.project = None;
        root::set_project_root(None);
        self.pipe.open(None, &self.ctx);
        self.project_root = None;
        self.settings.project_root.clear();
        let _ = self.settings.save();
        self.sources.retain(|_, (_, source)| *source != Source::Project);
        let showing: Vec<String> = self
            .panes
            .iter()
            .filter(|(_, p)| p.location.as_ref().is_some_and(|l| l.source == Source::Project))
            .map(|(k, _)| k.clone())
            .collect();
        for exp in showing {
            self.clear_explorer(&exp);
        }
        self.project_files = false;
        self.emit(Event::ProjectChanged);
    }

    /// The tree a location belongs to.
    pub fn tree_of(&self, source: Source) -> Option<&FolderNode> {
        match source {
            Source::Library => self.library.as_ref(),
            Source::Project => self.project.as_ref(),
        }
    }

    /// Path of an Explorer's folder as (label, folder) pairs: the tree nodes
    /// down to it, plus plain sub-folders when it is an ad-hoc folder below a node.
    pub fn crumbs(&self, exp: &str) -> Vec<(String, PathBuf)> {
        let Some(loc) = self.panes.get(exp).and_then(|p| p.location.as_ref()) else { return Vec::new() };
        let path = &loc.node.disk_path;
        let fallback = vec![(loc.node.display_name.clone(), path.clone())];
        let Some(tree) = self.tree_of(loc.source) else { return fallback };
        let node_crumbs =
            |chain: Vec<&FolderNode>| chain.iter().map(|n| (n.display_name.clone(), n.disk_path.clone())).collect();
        if let Some(chain) = tree.chain_to(path) {
            return node_crumbs(chain);
        }
        let Some(anchor) = deepest_node_containing(tree, path) else { return fallback };
        let mut out: Vec<(String, PathBuf)> = tree.chain_to(&anchor.disk_path).map(node_crumbs).unwrap_or_default();
        let mut cur = anchor.disk_path.clone();
        for c in pyfs::strip_prefix_ci(path, &anchor.disk_path).unwrap_or_default().components() {
            cur.push(c);
            out.push((folder_model::disk_to_display(&c.as_os_str().to_string_lossy()), cur.clone()));
        }
        out
    }

    pub fn breadcrumb(&self, exp: &str) -> String {
        self.crumbs(exp).into_iter().map(|(label, _)| label).collect::<Vec<_>>().join("  ›  ")
    }

    // ── Navigation / scanning ───────────────────────────────────────────────

    /// A folder was picked in a Library / Projects instance: remember it and
    /// open it in every Explorer wired to that source (Python's
    /// `_on_source_selected`).
    pub fn select_source(&mut self, src: &str, node: FolderNode, source: Source) {
        self.sources.insert(src.to_string(), (node.clone(), source));
        for exp in self.targets_of(src, Port::Address) {
            if self.panes.contains_key(&exp) {
                self.open_location(&exp, node.clone(), source);
            }
        }
    }

    /// Open `path` from Explorer `exp` (breadcrumbs, Synapse, Quick-Open):
    /// through its address source when one of the right kind is wired — so
    /// the tree highlight and every Explorer on that source follow, as with
    /// Python's address bar — otherwise in `exp` alone.
    pub fn navigate(&mut self, exp: &str, path: &Path) {
        let Some((node, source)) = self.resolve_folder(path) else { return };
        let want = match source {
            Source::Library => "library",
            Source::Project => "projects",
        };
        let src = self
            .edges
            .iter()
            .find(|(s, d, p)| d == exp && *p == Port::Address && wiring::kind_of(s) == want)
            .map(|(s, _, _)| s.clone());
        match src {
            Some(src) => self.select_source(&src, node, source),
            None => self.open_location(exp, node, source),
        }
    }

    pub fn open_location(&mut self, exp: &str, node: FolderNode, source: Source) {
        let scan_root = match source {
            Source::Library => self.root.clone(),
            Source::Project => self.project_root.clone(),
        };
        let Some(scan_root) = scan_root else { return };
        if !self.panes.contains_key(exp) {
            return;
        }
        if source == Source::Library {
            self.settings.last_folder_path = node.disk_path.to_string_lossy().into_owned();
        }
        // The mode follows the first Explorer.
        if exp == PRIMARY {
            self.mode = if source == Source::Library { Mode::Assets } else { Mode::Project };
            self.project_files = source == Source::Project;
        }
        if let Some(pane) = self.panes.get_mut(exp) {
            pane.search.clear();
            pane.location = Some(Location { node, scan_root, source });
        }
        self.set_selection(exp, Vec::new());
        self.start_scan(exp);
        self.update_watch();
        self.emit(Event::FolderOpened(exp.to_string()));
    }

    /// The tree node for `path`, or an ad-hoc node scanned like its nearest
    /// tree ancestor (e.g. a `SOURCE_*` container inside PBR Materials).
    /// Python's Synapse fell back to the library root for such folders.
    fn resolve_folder(&self, path: &Path) -> Option<(FolderNode, Source)> {
        for source in [Source::Library, Source::Project] {
            let Some(tree) = self.tree_of(source) else { continue };
            if let Some(node) = tree.find(path) {
                return Some((node.clone(), source));
            }
            let Some(anchor) = deepest_node_containing(tree, path) else { continue };
            let mode = match anchor.scan_mode {
                ScanMode::None if ["Materials", "Images", "Models"].contains(&anchor.disk_name.as_str()) => {
                    folder_model::infer_scan_mode(&anchor.disk_name)
                }
                ScanMode::None => return Some((anchor.clone(), source)),
                mode => mode,
            };
            let name = pyfs::file_name(path);
            return Some((
                FolderNode {
                    display_name: folder_model::disk_to_display(&name),
                    disk_name: name,
                    disk_path: path.to_path_buf(),
                    scan_mode: mode,
                    default_tags: Vec::new(),
                    children: Vec::new(),
                    user_added: false,
                    is_category: false,
                    is_quixel: anchor.is_quixel,
                },
                source,
            ));
        }
        None
    }

    fn clear_explorer(&mut self, exp: &str) {
        if let Some(pane) = self.panes.get_mut(exp) {
            pane.location = None;
            pane.clear_results();
        }
        self.set_selection(exp, Vec::new());
        self.update_watch();
        self.emit(Event::ScanFinished(exp.to_string()));
    }

    /// Re-scan an Explorer's folder (selection is kept where items still exist).
    pub fn rescan(&mut self, exp: &str) {
        self.start_scan(exp);
    }

    /// Re-scan every Explorer (import, refresh, auto-reload).
    pub fn rescan_all(&mut self) {
        let keys: Vec<String> = self.panes.keys().cloned().collect();
        for exp in keys {
            self.start_scan(&exp);
        }
    }

    fn start_scan(&mut self, exp: &str) {
        let Some(pane) = self.panes.get_mut(exp) else { return };
        let Some(loc) = &pane.location else { return };
        self.scan_gen += 1;
        let generation = self.scan_gen;
        pane.scan_gen = generation;
        pane.scanning = true;
        let node = loc.node.clone();
        let scan_root = loc.scan_root.clone();
        // The asset library is always recursive; projects follow the toggle.
        let recursive = loc.source == Source::Library || pane.include_subfolders;
        self.status = format!("Scanning {}…", node.display_name);
        let tx = self.scan_tx.clone();
        let ctx = self.ctx.clone();
        let key = exp.to_string();
        std::thread::spawn(move || {
            let result = if recursive {
                scanner::scan_folder_recursive(&node, &scan_root)
            } else {
                scanner::scan_folder_node(&node, &scan_root)
            };
            let _ = tx.send((key, generation, result));
            ctx.request_repaint();
        });
    }

    fn update_watch(&mut self) {
        let mut folders: Vec<PathBuf> =
            self.panes.values().filter_map(|p| p.location.as_ref().map(|l| l.node.disk_path.clone())).collect();
        folders.sort();
        folders.dedup();
        self.watcher.watch(&folders);
    }

    /// Poll workers. Call once at the start of every frame.
    pub fn begin_frame(&mut self) {
        self.thumbs.begin_frame(&self.ctx);
        // Python's `_on_dir_changed` → 700 ms timer → `_reload_current_folder`.
        if self.watcher.poll(&self.ctx) {
            self.rescan_all();
        }
        while let Ok((exp, generation, (mats, assets))) = self.scan_rx.try_recv() {
            let Some(pane) = self.panes.get_mut(&exp) else { continue };
            if generation != pane.scan_gen {
                continue; // stale scan of a folder this Explorer already left
            }
            pane.materials = mats;
            pane.assets = assets;
            pane.scanning = false;
            pane.size_cache.clear();
            pane.rebuild_lookup();
            let keep: Vec<PathBuf> = pane.selection.iter().filter(|p| pane.lookup.contains_key(*p)).cloned().collect();
            self.set_selection(&exp, keep);
            self.sync_tag_registry(&exp);
            self.recompute_view(&exp);
            let shown = self.panes.get(&exp).map_or(0, |p| p.view.len());
            self.status = format!("{}  —  {shown} item(s)", self.breadcrumb(&exp));
            self.emit(Event::ScanFinished(exp));
        }
        if self.pipe.poll() {
            self.emit(Event::PipelineScanned);
        }
        for done in self.hou.poll() {
            self.finish_houdini(crate::hou::Dcc::Houdini, done);
        }
        for done in self.blend.poll() {
            self.finish_houdini(crate::hou::Dcc::Blender, done);
        }
        if self.job.as_ref().is_some_and(|j| j.handle.is_finished()) {
            let job = self.job.take().expect("checked above");
            match job.handle.join() {
                Ok(outcome) => self.finish_job(outcome),
                Err(_) => self.notify(format!("{} failed (worker panicked)", job.title)),
            }
        }
    }

    /// Register tags seen in a scan (deterministic colours, tag heads), like
    /// the Python session's `_sync_tag_registry`.
    fn sync_tag_registry(&mut self, exp: &str) {
        let Some(root_path) = self.root.clone() else { return };
        let Some(pane) = self.panes.get(exp) else { return };
        let mut changed = false;
        for m in &pane.materials {
            for t in &m.meta.tags {
                if !self.tags.contains_key(t) {
                    changed |= tags::get_or_create_tag(&root_path, &mut self.tags, t, m.preview_path.as_deref());
                }
            }
        }
        for a in &pane.assets {
            for t in &a.meta.tags {
                if !self.tags.contains_key(t) {
                    let head = IMAGE_HEAD_EXTS.contains(&pyfs::ext_lower(&a.path).as_str()).then_some(a.path.as_path());
                    changed |= tags::get_or_create_tag(&root_path, &mut self.tags, t, head);
                }
            }
        }
        if let Some(loc) = &pane.location {
            for t in &loc.node.default_tags {
                if !self.tags.contains_key(t) {
                    changed |= tags::get_or_create_tag(&root_path, &mut self.tags, t, None);
                }
            }
        }
        if changed && let Err(e) = tags::save_tag_registry(&root_path, &self.tags) {
            log::warn!("saving tag registry failed: {e}");
        }
    }

    // ── View (filter / search / sort) ───────────────────────────────────────

    /// The filter state wired into an Explorer, if any.
    pub fn filter_for(&self, exp: &str) -> Option<&FilterState> {
        self.edges.iter().filter(|(_, d, p)| d == exp && *p == Port::Filter).find_map(|(s, _, _)| self.filters.get(s))
    }

    pub fn filter_state(&self, filter: &str) -> Option<&FilterState> {
        self.filters.get(filter)
    }

    pub fn filter_state_mut(&mut self, filter: &str) -> Option<&mut FilterState> {
        self.filters.get_mut(filter)
    }

    /// A Filter instance changed: re-filter the Explorers it feeds.
    pub fn apply_filter(&mut self, filter: &str) {
        for exp in self.targets_of(filter, Port::Filter) {
            self.apply_view(&exp);
        }
    }

    fn recompute_view(&mut self, exp: &str) {
        let filter = self.filter_for(exp).cloned().unwrap_or_default();
        let Some(pane) = self.panes.get_mut(exp) else { return };
        let cache = &mut pane.size_cache;
        let mut size_of = |p: &Path| -> u64 {
            *cache.entry(p.to_path_buf()).or_insert_with(|| fs::metadata(p).map(|m| m.len()).unwrap_or(0))
        };
        pane.view = filter::apply(
            &pane.materials,
            &pane.assets,
            &filter,
            &pane.search,
            pane.sort,
            pane.latest_only,
            &mut size_of,
        );
    }

    /// Re-apply filters/search/sort to an Explorer's scan results.
    pub fn apply_view(&mut self, exp: &str) {
        if self.panes.contains_key(exp) {
            self.recompute_view(exp);
            self.emit(Event::ViewChanged(exp.to_string()));
        }
    }

    fn recompute_all_views(&mut self) {
        let keys: Vec<String> = self.panes.keys().cloned().collect();
        for exp in keys {
            self.apply_view(&exp);
        }
    }

    // ── Selection ───────────────────────────────────────────────────────────

    pub fn set_selection(&mut self, exp: &str, paths: Vec<PathBuf>) {
        let Some(pane) = self.panes.get_mut(exp) else { return };
        if paths == pane.selection {
            return;
        }
        pane.selected = paths.iter().cloned().collect();
        pane.selection = paths;
        if !pane.selection.is_empty() {
            self.last_selection = Some(exp.to_string());
        }
        self.emit(Event::SelectionChanged(exp.to_string()));
    }

    // ── Collection tray ─────────────────────────────────────────────────────

    fn add_to_tray(&mut self, items: Vec<Owned>) {
        let mut added = 0;
        for item in items {
            let dup = self.tray.iter().any(|c| c.is_material() == item.is_material() && c.path() == item.path());
            if !dup {
                self.tray.push(item);
                added += 1;
            }
        }
        if added > 0 {
            self.notify(format!("Added {} to the collection", crate::util::plural(added, "item", "items")));
        }
    }

    fn selected_items(&self, exp: &str) -> Vec<Owned> {
        self.panes.get(exp).map(|p| p.selection.iter().filter_map(|s| p.owned(s)).collect()).unwrap_or_default()
    }

    /// Explorer context menu → Add to Collection.
    pub fn collect_from(&mut self, exp: &str) {
        let items = self.selected_items(exp);
        self.add_to_tray(items);
    }

    /// A Collection panel's "Add Selection": the selection of the Explorers
    /// wired into it, else the most recent selection anywhere (Python's
    /// `_add_selection_to_collection`).
    pub fn collect_for(&mut self, panel: &str) {
        let wired: Vec<String> = self
            .edges
            .iter()
            .filter(|(_, d, p)| d == panel && *p == Port::Collect)
            .map(|(s, _, _)| s.clone())
            .collect();
        let mut items: Vec<Owned> = wired.iter().flat_map(|e| self.selected_items(e)).collect();
        if items.is_empty()
            && let Some(last) = self.last_selection.clone()
        {
            items = self.selected_items(&last);
        }
        self.add_to_tray(items);
    }

    /// Something to add with "Add Selection".
    pub fn can_collect_for(&self, panel: &str) -> bool {
        let wired_has = self.edges.iter().any(|(s, d, p)| {
            d == panel && *p == Port::Collect && self.panes.get(s).is_some_and(|p| !p.selection.is_empty())
        });
        wired_has
            || self.last_selection.as_ref().and_then(|e| self.panes.get(e)).is_some_and(|p| !p.selection.is_empty())
    }

    // ── Metadata editing ────────────────────────────────────────────────────

    /// Edit an asset's sidecar (loose file or map inside a material); every
    /// Explorer showing the file gets the new metadata.
    pub fn edit_asset_meta(&mut self, path: &Path, edit: impl FnOnce(&mut AssetMeta)) -> Result<(), String> {
        let exp = self
            .panes
            .iter()
            .find(|(_, p)| matches!(p.item_ref(path), Some(ItemRef::Map(..) | ItemRef::Asset(_))))
            .map(|(k, _)| k.clone())
            .ok_or("not an asset of an open folder")?;
        let asset = self.panes.get_mut(&exp).and_then(|p| p.asset_mut(path)).expect("found above");
        edit(&mut asset.meta);
        meta::write_asset_meta(path, &asset.meta).map_err(|e| format!("Saving metadata failed: {e}"))?;
        asset.has_json = true;
        let updated = asset.meta.clone();
        for pane in self.panes.values_mut() {
            if let Some(a) = pane.asset_mut(path) {
                a.meta = updated.clone();
                a.has_json = true;
            }
        }
        let head = IMAGE_HEAD_EXTS.contains(&pyfs::ext_lower(path).as_str()).then_some(path);
        self.after_meta_edit(path, &updated.tags, head);
        Ok(())
    }

    /// Edit a material / model folder's sidecar.
    pub fn edit_material_meta(&mut self, path: &Path, edit: impl FnOnce(&mut MaterialMeta)) -> Result<(), String> {
        let exp = self
            .panes
            .iter()
            .find(|(_, p)| matches!(p.item_ref(path), Some(ItemRef::Material(_))))
            .map(|(k, _)| k.clone())
            .ok_or("not a material of an open folder")?;
        let mat = self.panes.get_mut(&exp).and_then(|p| p.material_mut(path)).expect("found above");
        edit(&mut mat.meta);
        meta::write_material_meta(path, &mat.meta).map_err(|e| format!("Saving metadata failed: {e}"))?;
        mat.has_json = true;
        let updated = mat.meta.clone();
        let head = mat.preview_path.clone();
        for pane in self.panes.values_mut() {
            if let Some(m) = pane.material_mut(path) {
                m.meta = updated.clone();
                m.has_json = true;
            }
        }
        self.after_meta_edit(path, &updated.tags, head.as_deref());
        Ok(())
    }

    fn after_meta_edit(&mut self, path: &Path, item_tags: &[String], head: Option<&Path>) {
        if let Some(root_path) = self.root.clone() {
            let mut changed = false;
            for t in item_tags {
                changed |= tags::get_or_create_tag(&root_path, &mut self.tags, t, head);
            }
            if changed {
                let _ = tags::save_tag_registry(&root_path, &self.tags);
            }
        }
        self.recompute_all_views();
        self.emit(Event::MetadataEdited(path.to_path_buf()));
    }

    /// Show `msg` in the status bar for a few seconds, over scan/progress text.
    pub fn notify(&mut self, msg: impl Into<String>) {
        let msg = msg.into();
        self.status = msg.clone();
        self.notice = Some((msg, Instant::now()));
        self.ctx.request_repaint_after(NOTICE_TTL);
    }

    /// The current notice with its age and lifetime in seconds (the toast).
    pub fn notice_age(&self) -> Option<(&str, f32, f32)> {
        self.notice
            .as_ref()
            .filter(|(_, at)| at.elapsed() < NOTICE_TTL)
            .map(|(m, at)| (m.as_str(), at.elapsed().as_secs_f32(), NOTICE_TTL.as_secs_f32()))
    }

    pub fn tag_color(&self, tag: &str) -> egui::Color32 {
        let hex = self
            .tags
            .get(tag)
            .map(|t| t.color.clone())
            .filter(|c| !c.is_empty())
            .unwrap_or_else(|| backpack_core::patterns::tag_color_for_name(tag));
        crate::theme::parse_hex(&hex).unwrap_or(self.palette.muted)
    }

    // ── Background jobs ─────────────────────────────────────────────────────

    pub fn job_running(&self) -> bool {
        self.job.is_some()
    }

    fn spawn_job(&mut self, title: &str, work: impl FnOnce(Arc<Mutex<JobProgress>>) -> JobOutcome + Send + 'static) {
        let progress = Arc::new(Mutex::new(JobProgress::default()));
        let p = progress.clone();
        let ctx = self.ctx.clone();
        let handle = std::thread::spawn(move || {
            let out = work(p);
            ctx.request_repaint();
            out
        });
        self.status = format!("{title}…");
        self.job = Some(Job { title: title.to_string(), progress, handle });
    }

    /// Refresh: create missing sidecars, generate previews, drop orphaned
    /// previews (only folders changed since the last sync are visited).
    pub fn start_refresh(&mut self) {
        let Some(root_path) = self.root.clone() else { return };
        if self.job_running() {
            return;
        }
        let ctx = self.ctx.clone();
        self.spawn_job("Syncing library", move |progress| {
            let stamp = root::cache_dir(&root_path).join(root::LAST_SYNC_FILE);
            let _ = fs::create_dir_all(root::cache_dir(&root_path));
            let since = fs::read_to_string(&stamp).ok().and_then(|s| s.trim().parse::<f64>().ok());
            let report = |phase: &str, done: usize, total: usize, detail: &str| {
                if let Ok(mut p) = progress.lock() {
                    p.phase = phase.to_string();
                    p.done = done;
                    p.total = total;
                    p.detail = detail.to_string();
                }
                ctx.request_repaint();
            };
            let (created, removed) =
                scanner::sync_json_files(&root_path, since, &mut |d, t, l| report("JSON", d, t, l));
            let previews = preview::sync_previews(&root_path, since, &|d, t, l| report("Previews", d, t, l));
            let orphans = preview::clean_orphaned_previews(&root_path);
            let _ = fs::write(&stamp, now_secs().to_string());
            JobOutcome::Refresh { created, removed, previews, orphans }
        });
    }

    /// Copy files into `dest`, then create sidecars/previews for them.
    pub fn start_import(&mut self, plan: ImportPlan, kind: ImportKind, dest: PathBuf) {
        if self.job_running() {
            return;
        }
        let library_root = self.root.clone();
        self.spawn_job("Importing", move |progress| {
            let started = now_secs();
            if let Ok(mut p) = progress.lock() {
                p.phase = "Copying".into();
                p.total = plan.files.len();
            }
            let result = match kind {
                ImportKind::Material => import::import_as_materials(&plan, &dest),
                _ => import::import_flat(&plan.files, &dest),
            };
            let report = match result {
                Ok(r) => r,
                Err(e) => return JobOutcome::Import(Err(e.to_string())),
            };
            if let Some(root_path) = library_root.filter(|r| pyfs::strip_prefix_ci(&dest, r).is_some()) {
                if let Ok(mut p) = progress.lock() {
                    p.phase = "Sidecars".into();
                }
                scanner::sync_json_files(&root_path, Some(started - 1.0), &mut |_, _, _| {});
                if let Ok(mut p) = progress.lock() {
                    p.phase = "Previews".into();
                }
                generate_previews(&report.copied);
            }
            JobOutcome::Import(Ok(report))
        });
    }

    fn finish_job(&mut self, outcome: JobOutcome) {
        match outcome {
            JobOutcome::Refresh { created, removed, previews, orphans } => {
                self.status = format!(
                    "Sync complete — {previews} preview(s) cached, {orphans} stale removed, {created} sidecar(s) created, {removed} orphaned removed"
                );
                self.thumbs.clear();
            }
            JobOutcome::Import(Ok(report)) => {
                self.status = format!(
                    "Imported {} file(s){}",
                    report.copied.len(),
                    if report.skipped_existing > 0 {
                        format!(", {} already present", report.skipped_existing)
                    } else {
                        String::new()
                    }
                );
            }
            JobOutcome::Import(Err(e)) => {
                self.status = format!("Import failed: {e}");
            }
            JobOutcome::Rename(result) => {
                self.status = match result {
                    Ok(n) => format!("Renamed {}", crate::util::plural(n, "item", "items")),
                    Err(e) => format!("Rename failed: {e}"),
                };
            }
            JobOutcome::Downscale { target, report } => {
                self.status = match (report.created.len(), report.errors.len()) {
                    (0, 0) => format!("{target} textures already exist or the sources are too small"),
                    (n, 0) => format!("Created {n} {target} texture(s)"),
                    (n, e) => format!("Created {n} {target} texture(s); {e} failed: {}", report.errors.join("; ")),
                };
            }
            JobOutcome::ResetMetadata { removed } => {
                self.status = format!("Reset complete — {removed} metadata file(s) deleted");
            }
            JobOutcome::Delete { count, result } => {
                self.status = match result {
                    Ok(()) => format!("Moved {} to the Recycle Bin", crate::util::plural(count, "item", "items")),
                    Err(e) => format!("Delete failed: {e}"),
                };
            }
            JobOutcome::CleanVersions { count, size, result } => {
                self.notify(match result {
                    Ok(()) => format!(
                        "Moved {} ({}) to the Recycle Bin",
                        crate::util::plural(count, "version", "versions"),
                        crate::util::human_size(size)
                    ),
                    Err(e) => format!("Clean up failed: {e}"),
                });
                self.pipe.rescan(&self.ctx.clone());
                return;
            }
            JobOutcome::TagHead { tag, head } => {
                if let Some(root_path) = self.root.clone() {
                    tags::set_tag_head(&root_path, &mut self.tags, &tag, &head);
                    if let Err(e) = tags::save_tag_registry(&root_path, &self.tags) {
                        log::warn!("saving tag registry failed: {e}");
                    }
                    self.notify(format!("“{}” is now the head of tag “{tag}”", pyfs::file_name(&head)));
                    self.emit(Event::TagsChanged);
                }
                return;
            }
        }
        let msg = self.status.clone();
        self.notify(msg);
        self.full_refresh();
    }

    /// Sequence Namer → Rename: carry out a plan that has no problems.
    pub fn start_rename(&mut self, plan: seqname::Plan) {
        if self.job_running() || !plan.can_apply() {
            return;
        }
        self.spawn_job("Renaming", move |progress| {
            JobOutcome::Rename(seqname::apply(&plan, &mut |done, total| {
                if let Ok(mut p) = progress.lock() {
                    (p.done, p.total) = (done, total);
                }
            }))
        });
    }

    /// The link to Houdini or Blender.
    pub fn link(&self, dcc: crate::hou::Dcc) -> &crate::hou::HoudiniLink {
        match dcc {
            crate::hou::Dcc::Houdini => &self.hou,
            crate::hou::Dcc::Blender => &self.blend,
        }
    }

    pub fn link_mut(&mut self, dcc: crate::hou::Dcc) -> &mut crate::hou::HoudiniLink {
        match dcc {
            crate::hou::Dcc::Houdini => &mut self.hou,
            crate::hou::Dcc::Blender => &mut self.blend,
        }
    }

    /// A Houdini / Blender request finished: say how it went, and record a
    /// saved scene version's note.
    fn finish_houdini(&mut self, dcc: crate::hou::Dcc, (what, result, after): crate::hou::Done) {
        use backpack_core::pipeline::scenes;
        let app = dcc.label();
        let reply = match result {
            Ok(v) => v,
            Err(e) => {
                self.notify(format!("{what}: {app} did not answer ({e})"));
                return;
            }
        };
        let status = reply.get("status").and_then(serde_json::Value::as_str).unwrap_or("");
        let message = reply.get("message").and_then(serde_json::Value::as_str).unwrap_or("");
        if status == "error" {
            self.notify(format!("{what} failed: {message}"));
            return;
        }
        match after {
            crate::hou::After::RecordVersion { project, info } => {
                let saved = reply.get("path").and_then(serde_json::Value::as_str).map(PathBuf::from);
                if let Some(path) = saved {
                    let dir = path.parent().map(Path::to_path_buf).unwrap_or_default();
                    let label = scenes::version_label_of(&path);
                    if let Err(e) = scenes::save_info(&project, &dir, &scenes::group_of(&path), &label, info) {
                        log::warn!("recording the version note failed: {e}");
                    }
                    self.notify(format!("{app} saved {}", pyfs::file_name(&path)));
                }
                self.pipe.rescan(&self.ctx.clone());
            }
            crate::hou::After::Nothing => {
                self.notify(if message.is_empty() { what } else { message.to_string() });
            }
        }
    }

    /// "Copy as half resolution": write `target` copies of a material's maps.
    pub fn start_downscale(&mut self, folder: PathBuf, target: &str) {
        if self.job_running() {
            return;
        }
        let target = target.to_string();
        self.spawn_job("Downscaling", move |progress| {
            if let Ok(mut p) = progress.lock() {
                p.phase = format!("to {target}");
            }
            let report = downscale::downscale_material(&folder, &target);
            for f in &report.created {
                let _ = preview::ensure_preview(f, false);
            }
            JobOutcome::Downscale { target, report }
        });
    }

    /// Explorer → Delete (after confirmation): move the items and their
    /// sidecars to the Recycle Bin, then re-scan. Python deleted the files
    /// for good; the Recycle Bin keeps it undoable.
    pub fn start_delete(&mut self, paths: Vec<PathBuf>) {
        if paths.is_empty() || self.job_running() {
            return;
        }
        let targets = delete_targets(&paths, self.root.as_deref());
        let count = paths.len();
        for pane in self.panes.values_mut() {
            pane.selection.retain(|p| !paths.contains(p));
            pane.selected.retain(|p| !paths.contains(p));
        }
        self.spawn_job("Deleting", move |_| JobOutcome::Delete { count, result: crate::platform::recycle(&targets) });
    }

    /// Project Browser → Clean up (after confirmation): old product versions
    /// to the Recycle Bin, then read the project again.
    pub fn start_clean_versions(&mut self, versions: Vec<backpack_core::pipeline::OutputVersion>) {
        if versions.is_empty() || self.job_running() {
            return;
        }
        let count = versions.len();
        let size = versions.iter().map(|v| v.size).sum();
        self.spawn_job("Cleaning up", move |_| {
            let targets: Vec<PathBuf> = versions.iter().flat_map(|v| v.removal_targets()).collect();
            let result = crate::platform::recycle(&targets);
            // Version folders emptied file by file.
            for v in &versions {
                for (_, set) in &v.layers {
                    let _ = std::fs::remove_dir(&set.dir);
                }
            }
            JobOutcome::CleanVersions { count, size, result }
        });
    }

    /// Settings → Advanced → Reset Metadata (after confirmation): delete all
    /// sidecars, then reload everything, as Python's `_reset_metadata`.
    pub fn start_reset_metadata(&mut self) {
        let Some(root_path) = self.root.clone() else { return };
        if self.job_running() {
            return;
        }
        self.spawn_job("Resetting metadata", move |_| JobOutcome::ResetMetadata {
            removed: meta::reset_all_metadata(&root_path),
        });
    }

    /// Make `head` (a material preview or asset file) the head of `tag`; its
    /// preview is generated first, off the UI thread.
    pub fn set_tag_head(&mut self, tag: &str, head: PathBuf) {
        if self.root.is_none() || self.job_running() {
            return;
        }
        let tag = tag.to_string();
        self.spawn_job("Setting tag head", move |_| {
            let _ = preview::ensure_preview(&head, false);
            JobOutcome::TagHead { tag, head }
        });
    }

    /// Remove `tag` from every item open in any Explorer and from the
    /// registry (the Python app's "Delete tag" did the same for its view).
    pub fn delete_tag(&mut self, tag: &str) {
        let mut written: HashSet<PathBuf> = HashSet::new();
        let mut failed = 0;
        for pane in self.panes.values_mut() {
            for m in &mut pane.materials {
                if let Some(pos) = m.meta.tags.iter().position(|t| t == tag) {
                    m.meta.tags.remove(pos);
                    if written.insert(m.path.clone()) {
                        failed += usize::from(meta::write_material_meta(&m.path, &m.meta).is_err());
                    }
                }
            }
            for a in &mut pane.assets {
                if let Some(pos) = a.meta.tags.iter().position(|t| t == tag) {
                    a.meta.tags.remove(pos);
                    if written.insert(a.path.clone()) {
                        failed += usize::from(meta::write_asset_meta(&a.path, &a.meta).is_err());
                    }
                }
            }
        }
        if let Some(root_path) = self.root.clone()
            && self.tags.shift_remove(tag).is_some()
        {
            let _ = tags::save_tag_registry(&root_path, &self.tags);
        }
        for f in self.filters.values_mut() {
            f.tags.retain(|t| t != tag);
        }
        let changed = written.len();
        self.status = if failed > 0 {
            format!("Removed “{tag}” from {changed} item(s); {failed} sidecar(s) could not be written")
        } else {
            format!("Removed “{tag}” from {changed} item(s)")
        };
        let msg = self.status.clone();
        self.notify(msg);
        self.recompute_all_views();
        self.emit(Event::TagsChanged);
    }

    /// Nodes that can receive files (everything but category containers).
    pub fn import_targets(&self) -> Vec<(PathBuf, String, ScanMode)> {
        let mut out = Vec::new();
        for (tree, prefix) in [(self.library.as_ref(), ""), (self.project.as_ref(), "Project  ›  ")] {
            let Some(tree) = tree else { continue };
            tree.walk(&mut |n| {
                if n.scan_mode != ScanMode::None {
                    out.push((
                        n.disk_path.clone(),
                        format!("{prefix}{}", tree.breadcrumb_display(&n.disk_path)),
                        n.scan_mode,
                    ));
                }
            });
        }
        out
    }
}

/// What deleting `paths` removes: each item plus its sidecar (a material
/// folder's or a file's JSON), so restoring from the Recycle Bin brings the
/// metadata back too. Previews are left for Refresh to clean up.
fn delete_targets(paths: &[PathBuf], root: Option<&Path>) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for p in paths {
        let sidecar =
            if p.is_dir() { meta::json_path_for_material_in(root, p) } else { meta::json_path_for_file_in(root, p) };
        out.push(p.clone());
        if sidecar.is_file() && !out.contains(&sidecar) {
            out.push(sidecar);
        }
    }
    out
}

/// The deepest tree node whose folder contains `path`.
fn deepest_node_containing<'a>(tree: &'a FolderNode, path: &Path) -> Option<&'a FolderNode> {
    let mut best: Option<&FolderNode> = None;
    tree.walk(&mut |n| {
        let inside = pyfs::strip_prefix_ci(path, &n.disk_path).is_some();
        if inside && best.is_none_or(|b| n.disk_path.components().count() > b.disk_path.components().count()) {
            best = Some(n);
        }
    });
    best
}

/// Previews for freshly imported files, on up to 8 threads.
fn generate_previews(files: &[PathBuf]) {
    let chunk = files.len().div_ceil(8).max(1);
    std::thread::scope(|s| {
        for part in files.chunks(chunk) {
            s.spawn(move || {
                for f in part {
                    let _ = preview::ensure_preview(f, false);
                }
            });
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn host() -> Host {
        Host::new(&egui::Context::default(), AppSettings::default(), ThemeMode::Default)
    }

    #[test]
    fn first_instances_are_wired_and_duplicates_are_not() {
        let mut h = host();
        for k in ["library", "projects", "filter", "explorer", "inspector", "synapse", "collection"] {
            h.register_panel(k);
        }
        assert!(h.has_edge("library", "explorer", Port::Address));
        assert!(h.has_edge("projects", "explorer", Port::Address));
        assert!(h.has_edge("filter", "explorer", Port::Filter));
        assert!(h.has_edge("explorer", "inspector", Port::Select));
        assert!(h.has_edge("explorer", "synapse", Port::Items));
        assert!(h.has_edge("explorer", "collection", Port::Collect));
        assert_eq!(h.explorer_for("inspector"), Some("explorer"));

        h.register_panel("explorer#2");
        h.register_panel("inspector#2");
        assert!(h.pane("explorer#2").is_some());
        assert!(!h.edges().iter().any(|(s, d, _)| s.contains('#') || d.contains('#')));
        assert_eq!(h.explorer_for("inspector#2"), None);

        h.set_edge("explorer#2", "inspector#2", Port::Select, true);
        assert_eq!(h.explorer_for("inspector#2"), Some("explorer#2"));
        h.unregister_panel("explorer#2");
        assert!(h.pane("explorer#2").is_none());
        assert_eq!(h.explorer_for("inspector#2"), None);
    }

    #[test]
    fn deleting_takes_the_sidecars_along() {
        let tmp = tempfile::TempDir::new().unwrap();
        let root_dir = tmp.path().join("BACKPACK");
        let mat = root_dir.join("ASSETS").join("Materials").join("Rock");
        let json = root_dir.join("cache").join("JSON").join("Materials").join("Rock");
        fs::create_dir_all(&mat).unwrap();
        fs::create_dir_all(&json).unwrap();
        let tex = mat.join("rock_albedo.png");
        fs::write(&tex, b"x").unwrap();
        fs::write(json.join("rock_albedo.json"), b"{}").unwrap();
        fs::write(json.join("Rock.json"), b"{}").unwrap();
        let root = Some(root_dir.as_path());
        assert_eq!(delete_targets(std::slice::from_ref(&tex), root), vec![tex.clone(), json.join("rock_albedo.json")]);
        assert_eq!(delete_targets(std::slice::from_ref(&mat), root), vec![mat.clone(), json.join("Rock.json")]);
        let bare = mat.join("rock_normal.png");
        fs::write(&bare, b"x").unwrap();
        assert_eq!(delete_targets(std::slice::from_ref(&bare), root), vec![bare]);
    }

    #[test]
    fn restored_edges_are_validated() {
        let mut h = host();
        for k in ["library", "explorer", "inspector"] {
            h.register_panel(k);
        }
        h.set_edges(vec![
            ("library".into(), "explorer".into(), Port::Address),
            ("explorer".into(), "inspector".into(), Port::Select),
            ("explorer".into(), "inspector".into(), Port::Items), // wrong port for the kinds
            ("library".into(), "explorer#9".into(), Port::Address), // instance gone
        ]);
        assert_eq!(h.edges().len(), 2);
    }

    #[test]
    fn source_selection_drives_only_wired_explorers() {
        let mut h = host();
        let tmp = tempfile::TempDir::new().unwrap();
        h.root = Some(tmp.path().to_path_buf());
        for k in ["library", "explorer", "explorer#2"] {
            h.register_panel(k);
        }
        let node = folder_model::build_folder_tree(tmp.path(), false);
        h.select_source("library", node.clone(), Source::Library);
        assert!(h.pane("explorer").unwrap().location.is_some());
        assert!(h.pane("explorer#2").unwrap().location.is_none());
        // Wiring the duplicate shows the source's current folder at once.
        h.set_edge("library", "explorer#2", Port::Address, true);
        assert!(h.pane("explorer#2").unwrap().location.is_some());
        // …and unwiring its only source empties it.
        h.set_edge("library", "explorer#2", Port::Address, false);
        assert!(h.pane("explorer#2").unwrap().location.is_none());
    }

    #[test]
    fn recent_projects_latest_first_without_repeats() {
        let mut h = host();
        for p in ["J:/P/a", "J:/P/b", "j:/p/A", "J:/P/c"] {
            h.remember_project(Path::new(p));
        }
        // One folder whatever its case on Windows; two on Linux.
        if cfg!(windows) {
            assert_eq!(h.recent_projects, ["J:/P/c", "j:/p/A", "J:/P/b"].map(PathBuf::from));
        } else {
            assert_eq!(h.recent_projects, ["J:/P/c", "j:/p/A", "J:/P/b", "J:/P/a"].map(PathBuf::from));
        }
        for i in 0..20 {
            h.remember_project(&PathBuf::from(format!("J:/P/{i}")));
        }
        assert_eq!(h.recent_projects.len(), RECENT_PROJECTS);
        assert_eq!(h.recent_projects[0], PathBuf::from("J:/P/19"));
        h.forget_project(Path::new("J:/P/19"));
        assert_eq!(h.recent_projects[0], PathBuf::from("J:/P/18"));
    }

    #[test]
    fn the_mode_follows_the_first_explorer() {
        let mut h = host();
        let (lib, proj) = (tempfile::TempDir::new().unwrap(), tempfile::TempDir::new().unwrap());
        h.root = Some(lib.path().to_path_buf());
        h.library = Some(folder_model::build_folder_tree(lib.path(), false));
        h.project_root = Some(proj.path().to_path_buf());
        h.project = Some(folder_model::build_project_tree(proj.path()));
        for k in ["library", "projects", "explorer", "explorer#2"] {
            h.register_panel(k);
        }
        let source = |h: &Host, exp: &str| h.pane(exp).and_then(|p| p.location.as_ref()).map(|l| l.source);
        h.open_last_folder();
        assert_eq!((h.mode, h.project_files), (Mode::Assets, false));

        // Project shows the Project Browser; a folder picked in the project's
        // tree shows its files; Project again goes back to the Browser.
        h.set_mode(Mode::Project);
        assert_eq!((h.mode, h.project_files), (Mode::Project, false));
        assert_eq!(source(&h, PRIMARY), Some(Source::Library), "the Explorer keeps its folder meanwhile");
        let project = h.project.clone().unwrap();
        h.select_source("projects", project.clone(), Source::Project);
        assert_eq!((h.mode, h.project_files), (Mode::Project, true));
        h.set_mode(Mode::Project);
        assert!(!h.project_files);

        // Assets takes the Explorer back to the library.
        h.set_mode(Mode::Assets);
        assert_eq!(source(&h, PRIMARY), Some(Source::Library));
        assert_eq!(h.mode, Mode::Assets);

        // Only the first Explorer sets the mode.
        h.open_location("explorer#2", project, Source::Project);
        assert_eq!(h.mode, Mode::Assets);
        // A library folder opened in the first Explorer (Quick-Open, Synapse) is Assets.
        h.set_mode(Mode::Project);
        let root = h.library.clone().unwrap();
        h.open_location(PRIMARY, root, Source::Library);
        assert_eq!(h.mode, Mode::Assets);
    }
}
