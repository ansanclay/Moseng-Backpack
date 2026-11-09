//! The host: shared state and services every panel works with — library and
//! project trees, the open folder and its scan results, filter/search/sort,
//! selection, the tag registry, thumbnails, background jobs and the event
//! queue. Extensions only talk to each other through this.

use std::collections::{HashMap, HashSet};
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
use backpack_core::settings::AppSettings;
use backpack_core::tags::{self, TagRegistry};
use backpack_core::{preview, pyfs, root};

use crate::event::Event;
use crate::theme::Palette;
use crate::thumbs::ThumbCache;
use crate::watcher::FolderWatcher;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Library,
    Project,
}

/// The folder open in the Explorer.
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
}

pub struct Job {
    pub title: String,
    pub progress: Arc<Mutex<JobProgress>>,
    handle: JoinHandle<JobOutcome>,
}

const NOTICE_TTL: Duration = Duration::from_secs(6);
const IMAGE_HEAD_EXTS: &[&str] = &[".png", ".jpg", ".jpeg", ".bmp", ".tga", ".tif", ".tiff", ".exr", ".hdr"];

pub fn now_secs() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

pub struct Host {
    pub ctx: egui::Context,
    pub settings: AppSettings,
    pub palette: Palette,
    /// `DRIVE:\BACKPACK`
    pub root: Option<PathBuf>,
    pub library: Option<FolderNode>,
    pub project_root: Option<PathBuf>,
    pub project: Option<FolderNode>,
    pub location: Option<Location>,
    pub materials: Vec<ScannedMaterial>,
    pub assets: Vec<ScannedAsset>,
    /// Filtered + sorted indices into `materials` / `assets`.
    pub view: View,
    pub filter: FilterState,
    /// Lower-cased search query.
    pub search: String,
    pub sort: SortMode,
    pub latest_only: bool,
    /// Project folders: also show files of sub-folders.
    pub include_subfolders: bool,
    pub tags: TagRegistry,
    pub thumbs: ThumbCache,
    /// Auto-reload when the open folder changes on disk.
    watcher: FolderWatcher,
    pub status: String,
    /// A job result shown over `status` for a few seconds.
    notice: Option<(String, Instant)>,
    pub scanning: bool,
    pub job: Option<Job>,
    /// Set by panels that want the Settings window opened.
    pub request_settings: bool,
    selection: Vec<PathBuf>,
    selected: HashSet<PathBuf>,
    events: Vec<Event>,
    lookup: HashMap<PathBuf, ItemRef>,
    size_cache: HashMap<PathBuf, u64>,
    scan_gen: u64,
    scan_tx: Sender<(u64, ScanResult)>,
    scan_rx: Receiver<(u64, ScanResult)>,
}

impl Host {
    pub fn new(ctx: &egui::Context, settings: AppSettings) -> Self {
        let (scan_tx, scan_rx) = channel();
        Self {
            ctx: ctx.clone(),
            palette: Palette::from_settings(&settings),
            settings,
            root: None,
            library: None,
            project_root: None,
            project: None,
            location: None,
            materials: Vec::new(),
            assets: Vec::new(),
            view: View::default(),
            filter: FilterState::default(),
            search: String::new(),
            sort: SortMode::Name,
            latest_only: false,
            include_subfolders: false,
            tags: TagRegistry::new(),
            thumbs: ThumbCache::new(ctx),
            watcher: FolderWatcher::new(ctx),
            status: String::new(),
            notice: None,
            scanning: false,
            job: None,
            request_settings: false,
            selection: Vec::new(),
            selected: HashSet::new(),
            events: Vec::new(),
            lookup: HashMap::new(),
            size_cache: HashMap::new(),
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

    // ── Library / project ───────────────────────────────────────────────────

    /// (Re)open the library on the configured drive, restore the project and
    /// the last folder.
    pub fn init_library(&mut self) {
        self.clear_results();
        self.location = None;
        let letter = self.settings.drive_letter.trim().trim_end_matches(':').to_string();
        if letter.is_empty() {
            self.set_root(None);
            self.status = "Choose the library drive in Settings.".into();
            self.emit(Event::LibraryLoaded);
            return;
        }
        let root_path = PathBuf::from(format!("{letter}:\\BACKPACK"));
        if let Err(e) = fs::create_dir_all(&root_path) {
            self.set_root(None);
            self.status = format!("Cannot open {}: {e}", root_path.display());
            self.emit(Event::LibraryLoaded);
            return;
        }
        self.set_root(Some(root_path.clone()));
        self.tags = tags::load_tag_registry(&root_path);
        self.library = Some(folder_model::build_folder_tree(&root_path, self.settings.quixel_enabled));

        let project = PathBuf::from(&self.settings.project_root);
        if !self.settings.project_root.is_empty() && project.exists() {
            self.project = Some(folder_model::build_project_tree(&project));
            self.project_root = Some(project);
        }

        let last = PathBuf::from(&self.settings.last_folder_path);
        let library = self.library.as_ref().expect("library tree just built");
        let node = library.find(&last).unwrap_or(library).clone();
        self.status = format!("BACKPACK: {}", root_path.display());
        self.open_location(node, Source::Library);
        self.emit(Event::LibraryLoaded);
    }

    fn set_root(&mut self, root_path: Option<PathBuf>) {
        root::set_backpack_root(root_path.clone());
        self.thumbs.set_library_root(root_path.as_deref());
        self.thumbs.clear();
        self.watcher.watch(&[]);
        self.watcher.set_ignored(
            root_path.iter().flat_map(|r| [r.join(root::JSON_DIR_NAME), r.join(root::PREVIEWS_DIR_NAME)]).collect(),
        );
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
        self.rescan();
        self.emit(Event::LibraryChanged);
    }

    pub fn open_project(&mut self, path: PathBuf) {
        self.project = Some(folder_model::build_project_tree(&path));
        self.settings.project_root = path.to_string_lossy().into_owned();
        self.project_root = Some(path);
        let _ = self.settings.save();
        self.status = format!("Project: {}", self.settings.project_root);
        self.emit(Event::ProjectChanged);
    }

    pub fn new_project(&mut self, parent: &Path, name: &str) -> Result<(), String> {
        let path = folder_model::scaffold_project(parent, name, &self.settings.project_template)
            .map_err(|e| format!("Could not create project: {e}"))?;
        self.open_project(path);
        Ok(())
    }

    pub fn close_project(&mut self) {
        self.project = None;
        self.project_root = None;
        self.settings.project_root.clear();
        let _ = self.settings.save();
        if self.location.as_ref().is_some_and(|l| l.source == Source::Project) {
            self.location = None;
            self.watcher.watch(&[]);
            self.clear_results();
            self.emit(Event::ScanFinished);
        }
        self.emit(Event::ProjectChanged);
    }

    /// The tree a location belongs to.
    pub fn tree_of(&self, source: Source) -> Option<&FolderNode> {
        match source {
            Source::Library => self.library.as_ref(),
            Source::Project => self.project.as_ref(),
        }
    }

    /// Path of the open folder as (label, folder) pairs: the tree nodes down
    /// to it, plus plain sub-folders when it is an ad-hoc folder below a node.
    pub fn crumbs(&self) -> Vec<(String, PathBuf)> {
        let Some(loc) = &self.location else { return Vec::new() };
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

    pub fn breadcrumb(&self) -> String {
        self.crumbs().into_iter().map(|(label, _)| label).collect::<Vec<_>>().join("  ›  ")
    }

    // ── Navigation / scanning ───────────────────────────────────────────────

    pub fn open_location(&mut self, node: FolderNode, source: Source) {
        let scan_root = match source {
            Source::Library => self.root.clone(),
            Source::Project => self.project_root.clone(),
        };
        let Some(scan_root) = scan_root else { return };
        if source == Source::Library {
            self.settings.last_folder_path = node.disk_path.to_string_lossy().into_owned();
        }
        self.search.clear();
        self.set_selection(Vec::new());
        self.watcher.watch(std::slice::from_ref(&node.disk_path));
        self.location = Some(Location { node, scan_root, source });
        self.start_scan();
        self.emit(Event::FolderOpened);
    }

    /// Open any folder in the Explorer: its tree node if it has one,
    /// otherwise an ad-hoc node scanned like its nearest tree ancestor (e.g.
    /// a `SOURCE_*` container inside PBR Materials). Python's Synapse fell
    /// back to the library root for such folders.
    pub fn open_folder_path(&mut self, path: &Path) {
        let mut target: Option<(FolderNode, Source)> = None;
        for source in [Source::Library, Source::Project] {
            let Some(tree) = self.tree_of(source) else { continue };
            if let Some(node) = tree.find(path) {
                target = Some((node.clone(), source));
                break;
            }
            let Some(anchor) = deepest_node_containing(tree, path) else { continue };
            let mode = match anchor.scan_mode {
                ScanMode::None if ["Materials", "Images", "Models"].contains(&anchor.disk_name.as_str()) => {
                    folder_model::infer_scan_mode(&anchor.disk_name)
                }
                ScanMode::None => {
                    target = Some((anchor.clone(), source));
                    break;
                }
                mode => mode,
            };
            let name = pyfs::file_name(path);
            target = Some((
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
            break;
        }
        if let Some((node, source)) = target {
            self.open_location(node, source);
        }
    }

    /// Re-scan the open folder (selection is kept where items still exist).
    pub fn rescan(&mut self) {
        self.start_scan();
    }

    fn start_scan(&mut self) {
        let Some(loc) = &self.location else { return };
        self.scan_gen += 1;
        let generation = self.scan_gen;
        let node = loc.node.clone();
        let scan_root = loc.scan_root.clone();
        // The asset library is always recursive; projects follow the toggle.
        let recursive = loc.source == Source::Library || self.include_subfolders;
        self.scanning = true;
        self.status = format!("Scanning {}…", node.display_name);
        let tx = self.scan_tx.clone();
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            let result = if recursive {
                scanner::scan_folder_recursive(&node, &scan_root)
            } else {
                scanner::scan_folder_node(&node, &scan_root)
            };
            let _ = tx.send((generation, result));
            ctx.request_repaint();
        });
    }

    fn clear_results(&mut self) {
        self.materials.clear();
        self.assets.clear();
        self.lookup.clear();
        self.view = View::default();
        self.size_cache.clear();
        self.set_selection(Vec::new());
    }

    /// Poll workers. Call once at the start of every frame.
    pub fn begin_frame(&mut self) {
        self.thumbs.begin_frame(&self.ctx);
        // Python's `_on_dir_changed` → 700 ms timer → `_reload_current_folder`.
        if self.watcher.poll(&self.ctx) && self.location.is_some() {
            self.rescan();
        }
        while let Ok((generation, (mats, assets))) = self.scan_rx.try_recv() {
            if generation != self.scan_gen {
                continue; // stale scan of a folder we already left
            }
            self.materials = mats;
            self.assets = assets;
            self.scanning = false;
            self.size_cache.clear();
            self.rebuild_lookup();
            let keep: Vec<PathBuf> = self.selection.iter().filter(|p| self.lookup.contains_key(*p)).cloned().collect();
            self.set_selection(keep);
            self.sync_tag_registry();
            self.recompute_view();
            self.status = format!("{}  —  {} item(s)", self.breadcrumb(), self.view.len());
            self.emit(Event::ScanFinished);
        }
        if self.job.as_ref().is_some_and(|j| j.handle.is_finished()) {
            let job = self.job.take().expect("checked above");
            match job.handle.join() {
                Ok(outcome) => self.finish_job(outcome),
                Err(_) => self.notify(format!("{} failed (worker panicked)", job.title)),
            }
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

    /// Register tags seen in the scan (deterministic colours, tag heads),
    /// like the Python session's `_sync_tag_registry`.
    fn sync_tag_registry(&mut self) {
        let Some(root_path) = self.root.clone() else { return };
        let mut changed = false;
        for m in &self.materials {
            for t in &m.meta.tags {
                if !self.tags.contains_key(t) {
                    changed |= tags::get_or_create_tag(&root_path, &mut self.tags, t, m.preview_path.as_deref());
                }
            }
        }
        for a in &self.assets {
            for t in &a.meta.tags {
                if !self.tags.contains_key(t) {
                    let head = IMAGE_HEAD_EXTS.contains(&pyfs::ext_lower(&a.path).as_str()).then_some(a.path.as_path());
                    changed |= tags::get_or_create_tag(&root_path, &mut self.tags, t, head);
                }
            }
        }
        if let Some(loc) = &self.location {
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

    fn recompute_view(&mut self) {
        let cache = &mut self.size_cache;
        let mut size_of = |p: &Path| -> u64 {
            *cache.entry(p.to_path_buf()).or_insert_with(|| fs::metadata(p).map(|m| m.len()).unwrap_or(0))
        };
        self.view = filter::apply(
            &self.materials,
            &self.assets,
            &self.filter,
            &self.search,
            self.sort,
            self.latest_only,
            &mut size_of,
        );
    }

    /// Re-apply filters/search/sort to the current scan results.
    pub fn apply_view(&mut self) {
        self.recompute_view();
        self.emit(Event::ViewChanged);
    }

    // ── Items / selection ───────────────────────────────────────────────────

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

    pub fn selection(&self) -> &[PathBuf] {
        &self.selection
    }

    pub fn is_selected(&self, path: &Path) -> bool {
        self.selected.contains(path)
    }

    pub fn set_selection(&mut self, paths: Vec<PathBuf>) {
        if paths == self.selection {
            return;
        }
        self.selected = paths.iter().cloned().collect();
        self.selection = paths;
        self.emit(Event::SelectionChanged);
    }

    // ── Metadata editing ────────────────────────────────────────────────────

    /// Edit an asset's sidecar (loose file or map inside a material).
    pub fn edit_asset_meta(&mut self, path: &Path, edit: impl FnOnce(&mut AssetMeta)) -> Result<(), String> {
        let asset = match self.item_ref(path) {
            Some(ItemRef::Map(i, j)) => &mut self.materials[i].maps[j],
            Some(ItemRef::Asset(i)) => &mut self.assets[i],
            _ => return Err("not an asset of the current folder".into()),
        };
        edit(&mut asset.meta);
        meta::write_asset_meta(path, &asset.meta).map_err(|e| format!("Saving metadata failed: {e}"))?;
        asset.has_json = true;
        let tags = asset.meta.tags.clone();
        self.after_meta_edit(path, &tags, IMAGE_HEAD_EXTS.contains(&pyfs::ext_lower(path).as_str()).then_some(path));
        Ok(())
    }

    /// Edit a material / model folder's sidecar.
    pub fn edit_material_meta(&mut self, path: &Path, edit: impl FnOnce(&mut MaterialMeta)) -> Result<(), String> {
        let Some(ItemRef::Material(i)) = self.item_ref(path) else {
            return Err("not a material of the current folder".into());
        };
        let mat = &mut self.materials[i];
        edit(&mut mat.meta);
        meta::write_material_meta(path, &mat.meta).map_err(|e| format!("Saving metadata failed: {e}"))?;
        mat.has_json = true;
        let tags = mat.meta.tags.clone();
        let head = mat.preview_path.clone();
        self.after_meta_edit(path, &tags, head.as_deref());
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
        self.apply_view();
        self.emit(Event::MetadataEdited(path.to_path_buf()));
    }

    /// Show `msg` in the status bar for a few seconds, over scan/progress text.
    pub fn notify(&mut self, msg: impl Into<String>) {
        let msg = msg.into();
        self.status = msg.clone();
        self.notice = Some((msg, Instant::now()));
        self.ctx.request_repaint_after(NOTICE_TTL);
    }

    pub fn current_notice(&self) -> Option<&str> {
        self.notice.as_ref().filter(|(_, at)| at.elapsed() < NOTICE_TTL).map(|(m, _)| m.as_str())
    }

    pub fn tag_color(&self, tag: &str) -> egui::Color32 {
        let hex = self
            .tags
            .get(tag)
            .map(|t| t.color.clone())
            .filter(|c| !c.is_empty())
            .unwrap_or_else(|| backpack_core::patterns::tag_color_for_name(tag));
        crate::theme::parse_hex(&hex).unwrap_or(self.palette.weak)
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
            let stamp = root_path.join(".backpack_last_sync");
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
        self.reload_library_tree();
        self.reload_project_tree();
        self.rescan();
        self.emit(Event::LibraryChanged);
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

    /// Remove `tag` from every material/asset of the open folder and from
    /// the registry (the Python app's "Delete tag" did the same).
    pub fn delete_tag(&mut self, tag: &str) {
        let mut failed = 0;
        let mut changed = 0;
        for m in &mut self.materials {
            if let Some(pos) = m.meta.tags.iter().position(|t| t == tag) {
                m.meta.tags.remove(pos);
                changed += 1;
                failed += usize::from(meta::write_material_meta(&m.path, &m.meta).is_err());
            }
        }
        for a in &mut self.assets {
            if let Some(pos) = a.meta.tags.iter().position(|t| t == tag) {
                a.meta.tags.remove(pos);
                changed += 1;
                failed += usize::from(meta::write_asset_meta(&a.path, &a.meta).is_err());
            }
        }
        if let Some(root_path) = self.root.clone()
            && self.tags.shift_remove(tag).is_some()
        {
            let _ = tags::save_tag_registry(&root_path, &self.tags);
        }
        self.filter.tags.retain(|t| t != tag);
        self.status = if failed > 0 {
            format!("Removed “{tag}” from {changed} item(s); {failed} sidecar(s) could not be written")
        } else {
            format!("Removed “{tag}” from {changed} item(s)")
        };
        let msg = self.status.clone();
        self.notify(msg);
        self.apply_view();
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
