//! Filesystem scanner — port of `backpack/core/scanner.py`.
//!
//! Folder-walking rules, file ordering, preview selection and sidecar
//! lookups are reproduced exactly; per-folder work runs in parallel with
//! rayon, with results kept in the same order as the sequential Python scan.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use rayon::prelude::*;
use regex::Regex;

use crate::folder_model::{FolderNode, ScanMode, build_folder_tree};
use crate::index;
use crate::map_detector;
use crate::meta::{self, AssetMeta, MaterialMeta};
use crate::patterns;
use crate::preview;
use crate::pyfs::{self, Entry};
use crate::resolution::strip_resolution_suffix;
use crate::root::{self, ASSETS_DIR_NAME, JSON_DIR_NAME, PREVIEWS_DIR_NAME};

pub const TEXTURE_EXTS: &[&str] = &[".png", ".jpg", ".jpeg", ".tif", ".tiff", ".tga", ".bmp", ".exr", ".tx"];
pub const HDRI_EXTS: &[&str] = &[".hdr", ".exr"];
pub const GOBO_EXTS: &[&str] = &[".ies"];
pub const MODEL_EXTS: &[&str] = &[".obj", ".fbx", ".abc", ".usd", ".usda", ".usdc", ".usdz", ".bgeo"];
pub const SCENE_EXTS: &[&str] = &[".hip", ".hipnc", ".hiplc", ".blend", ".ma", ".mb"];
pub const SKIP_EXTS: &[&str] = &[".json", ".db", ".db-wal", ".db-shm", ".rat"];

/// Never treated as asset folders (cache/metadata mirrors, OS junk).
pub const SCAN_SKIP_DIRS: &[&str] = &[
    PREVIEWS_DIR_NAME,
    JSON_DIR_NAME,
    ".thumbs",
    "__MACOSX",
    ".preview",
    ".json",
    ".index",
    "previews",
    "Previews",
    "thumbs",
    "Thumbs",
];

/// Maps a PBR texture set must carry to count as "complete".
pub const REQUIRED_PBR_SUBTYPES: &[&str] = &["albedo", "normal", "roughness"];

/// Quixel `<hash>/{1K,2K,4K,8K,512}/` resolution sub-folders.
static RES_DIR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^(\d+K|512)$").unwrap());

/// Variation sub-folders of a Quixel 3D plant (`Var1`, `Var12`…).
static VAR_DIR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^var\d+$").unwrap());

/// True for a `Var<N>` folder holding meshes.
pub fn is_variation_dir(e: &Entry) -> bool {
    e.is_dir
        && VAR_DIR.is_match(&e.name)
        && pyfs::scandir(&e.path).iter().any(|s| s.is_file && is_model_or_scene(&s.ext_lower()))
}

fn has(set: &[&str], ext: &str) -> bool {
    set.contains(&ext)
}

fn is_all_image(ext: &str) -> bool {
    has(TEXTURE_EXTS, ext) || has(HDRI_EXTS, ext)
}

fn is_model_or_scene(ext: &str) -> bool {
    has(MODEL_EXTS, ext) || has(SCENE_EXTS, ext)
}

fn is_skip_dir(name: &str) -> bool {
    SCAN_SKIP_DIRS.contains(&name)
}

fn hidden_or_skipped(name: &str) -> bool {
    name.starts_with('.') || is_skip_dir(name)
}

/// A single file found on disk.
#[derive(Clone, Debug, PartialEq)]
pub struct ScannedAsset {
    pub path: PathBuf,
    pub filename: String,
    /// Relative to the scan root, `/`-separated.
    pub rel_path: String,
    /// texture, hdri, gobo, model, scene, other
    pub asset_type: String,
    /// albedo, normal, … (models: the extension without dot)
    pub sub_type: String,
    pub meta: AssetMeta,
    pub has_json: bool,
    /// Parent material name for material/model-folder maps.
    pub material_folder: Option<String>,
    /// Existing preview cache, if any.
    pub preview_cache: Option<PathBuf>,
}

/// A material (PBR texture set) or 3-D asset folder.
#[derive(Clone, Debug, PartialEq)]
pub struct ScannedMaterial {
    pub path: PathBuf,
    pub name: String,
    pub rel_path: String,
    pub source: String,
    pub preview_path: Option<PathBuf>,
    pub maps: Vec<ScannedAsset>,
    pub meta: MaterialMeta,
    pub has_json: bool,
    pub preview_cache: Option<PathBuf>,
    /// PBR set completeness; texture sets with no recognised map and model
    /// folders always count as complete.
    pub is_complete: bool,
    pub missing_maps: Vec<String>,
}

pub type ScanResult = (Vec<ScannedMaterial>, Vec<ScannedAsset>);

/// PBR sub-type from a stem/name: `map_detector` first, then the legacy
/// regex table.
pub fn detect_sub_type(stem: &str) -> &'static str {
    match map_detector::detect_sub_type(stem) {
        "" => patterns::legacy_sub_type(stem),
        s => s,
    }
}

fn apply_completeness(mat: &mut ScannedMaterial) {
    let present: HashSet<&str> = mat.maps.iter().map(|a| a.sub_type.as_str()).filter(|s| !s.is_empty()).collect();
    if present.is_empty() {
        mat.is_complete = true;
        mat.missing_maps.clear();
        return;
    }
    mat.missing_maps = REQUIRED_PBR_SUBTYPES.iter().filter(|s| !present.contains(*s)).map(|s| s.to_string()).collect();
    mat.is_complete = mat.missing_maps.is_empty();
}

// ── Leaf detection + walkers ────────────────────────────────────────────────

/// True if a folder (given its OS-order entries) is a leaf material folder.
pub fn is_material_dir(entries: &[Entry]) -> bool {
    let visible: Vec<&Entry> = entries.iter().filter(|e| e.is_dir && !hidden_or_skipped(&e.name)).collect();
    // Quixel <hash>/{1K,2K,4K}/ layout.
    if !visible.is_empty() && visible.iter().all(|d| RES_DIR.is_match(&d.name)) {
        return true;
    }
    let mut has_direct_images = false;
    for e in entries {
        if hidden_or_skipped(&e.name) {
            continue;
        }
        if e.is_file && is_all_image(&e.ext_lower()) {
            has_direct_images = true;
        } else if e.is_dir {
            if !detect_sub_type(&e.name).is_empty() {
                return true; // PBR-keyword subfolder → structured material
            }
            // A non-PBR subdir holding images makes this folder a container.
            if pyfs::scandir(&e.path).iter().any(|s| s.is_file && is_all_image(&s.ext_lower())) {
                return false;
            }
        }
    }
    has_direct_images
}

/// True if a folder (given its OS-order entries) is a leaf 3-D asset folder.
///
/// Rust-only (README "Intentional differences"): a folder with `Var<N>`
/// mesh sub-folders — a Quixel 3D plant — is one asset, not a container of
/// its variations.
pub fn is_model_asset_dir(entries: &[Entry]) -> bool {
    if entries.iter().any(is_variation_dir) {
        return true;
    }
    let mut has_direct_image = false;
    for e in entries {
        if hidden_or_skipped(&e.name) || !e.is_file {
            continue;
        }
        let ext = e.ext_lower();
        if is_model_or_scene(&ext) {
            return true; // definitive: bundled Textures/ etc. don't make it a container
        }
        if is_all_image(&ext) {
            has_direct_image = true;
        }
    }
    for e in entries {
        if hidden_or_skipped(&e.name) || !e.is_dir {
            continue;
        }
        let sub_has_assets = pyfs::scandir(&e.path).iter().any(|s| {
            let x = s.ext_lower();
            s.is_file && (is_all_image(&x) || is_model_or_scene(&x))
        });
        if sub_has_assets {
            return false;
        }
    }
    has_direct_image
}

/// Leaf folders below `folder` in sorted depth-first order (sibling
/// subtrees are walked in parallel; the result order is unchanged).
fn walk_leaves(folder: &Path, depth: usize, is_leaf: fn(&[Entry]) -> bool) -> Vec<PathBuf> {
    let mut entries = pyfs::scandir(folder);
    if is_leaf(&entries) {
        return vec![folder.to_path_buf()];
    }
    if depth >= pyfs::MAX_WALK_DEPTH {
        return Vec::new();
    }
    pyfs::sort_normcase(&mut entries);
    entries
        .par_iter()
        .filter(|e| e.is_dir && !hidden_or_skipped(&e.name))
        .map(|e| walk_leaves(&e.path, depth + 1, is_leaf))
        .collect::<Vec<_>>()
        .concat()
}

/// All leaf material folders inside `search_root`, at any depth.
pub fn collect_material_dirs(search_root: &Path) -> Vec<PathBuf> {
    walk_leaves(search_root, 0, is_material_dir)
}

/// All leaf 3-D asset folders inside `search_root`, at any depth.
pub fn collect_model_asset_dirs(search_root: &Path) -> Vec<PathBuf> {
    walk_leaves(search_root, 0, is_model_asset_dir)
}

// ── Leaf folder scans ───────────────────────────────────────────────────────

/// JSON/ and PREVIEWS/ listings for one asset folder, read once.
struct FolderCaches {
    json_names: HashSet<String>,
    prev_names: HashSet<String>,
    json_dir: PathBuf,
    prev_dir: PathBuf,
}

/// The sidecar and preview folders mirroring `folder`: in the library's or
/// the open project's `cache/` (`scan_root` is the library root, or the
/// project root for project scans).
fn folder_caches(folder: &Path, scan_root: &Path) -> FolderCaches {
    let project = root::project_root();
    let (base, data) = root::store_for(folder, Some(scan_root), project.as_deref())
        .unwrap_or_else(|| (scan_root.join(ASSETS_DIR_NAME), scan_root.to_path_buf()));
    let rel = pyfs::strip_prefix_ci(folder, &base).unwrap_or_else(|| PathBuf::from(pyfs::file_name(folder)));
    let json_dir = root::json_root(&data).join(&rel);
    let prev_dir = root::previews_root(&data).join(&rel);
    FolderCaches {
        json_names: pyfs::read_dir_names(&json_dir),
        prev_names: pyfs::read_dir_names(&prev_dir),
        json_dir,
        prev_dir,
    }
}

struct ScanFile {
    path: PathBuf,
    name: String,
    stem: String,
    ext: String,
    /// Name of the sub-folder the file sits in ("" = directly in the leaf).
    hint: String,
}

impl ScanFile {
    fn new(path: PathBuf, name: String, hint: &str) -> Self {
        let stem = pyfs::stem_of(&name).to_string();
        let ext = pyfs::suffix_of(&name).to_lowercase();
        Self { path, name, stem, ext, hint: hint.to_string() }
    }
}

/// Files directly in `folder` plus one sub-folder level (with the sub-folder
/// name as hint), in sorted order; also each sub-folder's PREVIEWS listing.
fn gather_files(folder: &Path, prev_dir: &Path) -> (Vec<ScanFile>, HashMap<String, HashSet<String>>) {
    let mut files = Vec::new();
    let mut subdir_prev = HashMap::new();
    let mut entries = pyfs::scandir(folder);
    pyfs::sort_normcase(&mut entries);
    for e in entries {
        if hidden_or_skipped(&e.name) {
            continue;
        }
        if e.is_file {
            files.push(ScanFile::new(e.path, e.name, ""));
        } else if e.is_dir {
            subdir_prev.insert(e.name.clone(), pyfs::read_dir_names(&prev_dir.join(&e.name)));
            let mut subs = pyfs::scandir(&e.path);
            pyfs::sort_normcase(&mut subs);
            for s in subs {
                if s.is_file && !s.name.starts_with('.') {
                    files.push(ScanFile::new(s.path, s.name, &e.name));
                }
            }
        }
    }
    (files, subdir_prev)
}

fn cached_preview(
    stem: &str,
    hint: &str,
    fc: &FolderCaches,
    subdir_prev: &HashMap<String, HashSet<String>>,
) -> Option<PathBuf> {
    let prev_name = format!("{stem}.jpeg");
    if hint.is_empty() {
        fc.prev_names.contains(&prev_name).then(|| fc.prev_dir.join(&prev_name))
    } else {
        subdir_prev.get(hint).filter(|s| s.contains(&prev_name)).map(|_| fc.prev_dir.join(hint).join(&prev_name))
    }
}

fn hint_of(path: &Path, folder: &Path) -> String {
    match path.parent() {
        Some(p) if p == folder => String::new(),
        Some(p) => pyfs::file_name(p),
        None => String::new(),
    }
}

#[derive(Clone, Copy, PartialEq)]
enum LeafKind {
    Material,
    Model,
}

fn scan_leaf(folder: &Path, source: &str, backpack_root: &Path, kind: LeafKind) -> ScannedMaterial {
    let fc = folder_caches(folder, backpack_root);
    let folder_name = pyfs::file_name(folder);
    let mat_json = format!("{folder_name}.json");
    let has_json = fc.json_names.contains(&mat_json);
    let meta = if has_json { meta::load_material_json(&fc.json_dir.join(&mat_json)) } else { MaterialMeta::default() };
    let mut mat = ScannedMaterial {
        path: folder.to_path_buf(),
        name: strip_resolution_suffix(&folder_name),
        rel_path: pyfs::rel_str(folder, backpack_root),
        source: source.to_string(),
        preview_path: None,
        maps: Vec::new(),
        meta,
        has_json,
        preview_cache: None,
        is_complete: true,
        missing_maps: Vec::new(),
    };

    let (files, subdir_prev) = gather_files(folder, &fc.prev_dir);
    let folder_lower = folder_name.to_lowercase();
    // quixel_preview (pattern match, first wins) > name_preview (stem == folder, last wins)
    let mut quixel_preview: Option<PathBuf> = None;
    let mut name_preview: Option<PathBuf> = None;

    for f in files {
        if has(SKIP_EXTS, &f.ext) {
            continue;
        }
        let is_quixel = patterns::is_quixel_preview_name(&f.stem)
            || (!f.hint.is_empty() && patterns::is_quixel_preview_name(&f.hint));
        let is_name = !is_quixel && f.hint.is_empty() && f.stem.to_lowercase() == folder_lower;
        if has(TEXTURE_EXTS, &f.ext) && is_quixel {
            quixel_preview.get_or_insert(f.path);
            continue;
        }
        if has(TEXTURE_EXTS, &f.ext) && is_name {
            name_preview = Some(f.path);
            continue;
        }
        let is_mesh = kind == LeafKind::Model && is_model_or_scene(&f.ext);
        if !is_mesh && !is_all_image(&f.ext) {
            continue;
        }
        let file_json = format!("{}.json", f.stem);
        let f_has_json = fc.json_names.contains(&file_json);
        let asset_meta =
            if f_has_json { meta::load_asset_json(&fc.json_dir.join(&file_json)) } else { AssetMeta::default() };
        let (asset_type, sub_type) = if is_mesh {
            ("model", f.ext.trim_start_matches('.').to_string())
        } else {
            let mut sub = detect_sub_type(&f.stem);
            if sub.is_empty() && !f.hint.is_empty() {
                sub = detect_sub_type(&f.hint);
            }
            ("texture", sub.to_string())
        };
        mat.maps.push(ScannedAsset {
            preview_cache: cached_preview(&f.stem, &f.hint, &fc, &subdir_prev),
            rel_path: pyfs::rel_str(&f.path, backpack_root),
            path: f.path,
            filename: f.name,
            asset_type: asset_type.to_string(),
            sub_type,
            meta: asset_meta,
            has_json: f_has_json,
            material_folder: Some(folder_name.clone()),
        });
    }

    let preview = quixel_preview.or(name_preview);
    if let Some(p) = &preview {
        mat.meta.preview_file = pyfs::file_name(p);
    }
    mat.preview_path = preview.or_else(|| match kind {
        LeafKind::Material => mat
            .maps
            .iter()
            .find(|a| a.sub_type == "albedo" || a.sub_type == "diffuse")
            .or(mat.maps.first())
            .map(|a| a.path.clone()),
        LeafKind::Model => mat
            .maps
            .iter()
            .find(|a| a.asset_type == "texture" && a.sub_type == "albedo")
            .or_else(|| mat.maps.iter().find(|a| a.asset_type == "texture"))
            .map(|a| a.path.clone()),
    });
    if let Some(p) = &mat.preview_path {
        mat.preview_cache = cached_preview(&pyfs::stem(p), &hint_of(p, folder), &fc, &subdir_prev);
    }
    if kind == LeafKind::Material {
        apply_completeness(&mut mat);
    }
    mat
}

/// Scan one leaf PBR material folder.
pub fn scan_material_folder(folder: &Path, source: &str, backpack_root: &Path) -> ScannedMaterial {
    scan_leaf(folder, source, backpack_root, LeafKind::Material)
}

/// Scan one 3-D asset folder (meshes become `asset_type="model"` maps).
pub fn scan_model_asset_folder(folder: &Path, source: &str, backpack_root: &Path) -> ScannedMaterial {
    scan_leaf(folder, source, backpack_root, LeafKind::Model)
}

/// Scan a single loose file (sidecar/preview via the configured root).
pub fn scan_single_file(filepath: &Path, default_type: &str, backpack_root: &Path) -> Option<ScannedAsset> {
    let filename = pyfs::file_name(filepath);
    let ext = pyfs::ext_lower(filepath);
    if has(SKIP_EXTS, &ext) || filename.starts_with('.') {
        return None;
    }
    let stem = pyfs::stem(filepath);
    let asset_type = if has(HDRI_EXTS, &ext) && (ext == ".hdr" || patterns::is_hdri_name(&stem)) {
        "hdri"
    } else if has(GOBO_EXTS, &ext) {
        "gobo"
    } else if has(MODEL_EXTS, &ext) {
        "model"
    } else if has(SCENE_EXTS, &ext) {
        "scene"
    } else {
        default_type
    };
    // PBR classification only makes sense for image files.
    let sub_type = if is_all_image(&ext) { detect_sub_type(&stem) } else { "" };
    let meta = meta::read_asset_meta(filepath);
    let pcache = preview::preview_path_for(filepath);
    Some(ScannedAsset {
        path: filepath.to_path_buf(),
        filename,
        rel_path: pyfs::rel_str(filepath, backpack_root),
        asset_type: asset_type.to_string(),
        sub_type: sub_type.to_string(),
        meta,
        has_json: meta::json_path_for_file(filepath).exists(),
        material_folder: None,
        preview_cache: pcache.exists().then_some(pcache),
    })
}

// ── Node scans ──────────────────────────────────────────────────────────────

fn scan_leaves(dirs: Vec<PathBuf>, source: &str, root: &Path, kind: LeafKind) -> Vec<ScannedMaterial> {
    dirs.par_iter()
        .map(|d| scan_leaf(d, source, root, kind))
        .collect::<Vec<_>>()
        .into_iter()
        .filter(|m| !m.maps.is_empty())
        .collect()
}

fn scan_files(files: Vec<PathBuf>, default_type: &str, root: &Path) -> Vec<ScannedAsset> {
    files.par_iter().filter_map(|f| scan_single_file(f, default_type, root)).collect()
}

/// Scan one folder node (non-recursive over the node tree).
pub fn scan_folder_node(node: &FolderNode, backpack_root: &Path) -> ScanResult {
    let folder = &node.disk_path;
    if node.scan_mode == ScanMode::None || !folder.exists() {
        return (Vec::new(), Vec::new());
    }
    let source = pyfs::file_name(folder).to_lowercase();
    match node.scan_mode {
        ScanMode::Materials => {
            (scan_leaves(collect_material_dirs(folder), &source, backpack_root, LeafKind::Material), Vec::new())
        }
        ScanMode::ModelFolder => {
            (scan_leaves(collect_model_asset_dirs(folder), &source, backpack_root, LeafKind::Model), Vec::new())
        }
        ScanMode::Files => {
            // Generic project folder: DIRECT files only, typed by extension.
            let mut entries: Vec<Entry> = pyfs::scandir(folder).into_iter().filter(|e| e.is_file).collect();
            pyfs::sort_normcase(&mut entries);
            let files = entries
                .into_iter()
                .filter(|e| !has(SKIP_EXTS, &e.ext_lower()) && !e.name.starts_with('.'))
                .map(|e| e.path)
                .collect();
            (Vec::new(), scan_files(files, "texture", backpack_root))
        }
        mode => {
            let files = pyfs::rglob_files(folder)
                .into_iter()
                .filter(|f| {
                    !has(SKIP_EXTS, &pyfs::ext_lower(f))
                        && !pyfs::file_name(f).starts_with('.')
                        && !pyfs::has_part(f, ".preview")
                        && !pyfs::has_part(f, ".json")
                })
                .collect();
            (Vec::new(), scan_files(files, mode.default_asset_type(), backpack_root))
        }
    }
}

/// Scan a node and all its descendants (category nodes aggregate children).
pub fn scan_folder_recursive(node: &FolderNode, backpack_root: &Path) -> ScanResult {
    let (mut mats, mut assets) =
        if node.scan_mode != ScanMode::None { scan_folder_node(node, backpack_root) } else { (Vec::new(), Vec::new()) };
    for child in &node.children {
        let (m, a) = scan_folder_recursive(child, backpack_root);
        mats.extend(m);
        assets.extend(a);
    }
    (mats, assets)
}

/// Whole-tree scan (`Materials/<source>/**` + `Textures`/`Gobo`/`Other`
/// loose files under `scan_root`), via the SQLite index when possible.
pub fn scan_backpack(scan_root: &Path) -> ScanResult {
    match index::scan_backpack_indexed(scan_root) {
        Ok(r) => r,
        Err(e) => {
            log::error!("scan index unavailable — falling back to full scan: {e}");
            scan_backpack_full(scan_root)
        }
    }
}

/// Index-free whole-tree scan (parallel per source / section; output order
/// is identical to a sequential scan).
pub fn scan_backpack_full(backpack_root: &Path) -> ScanResult {
    if !backpack_root.exists() {
        return (Vec::new(), Vec::new());
    }
    let mat_root = backpack_root.join("Materials");
    let mut sources: Vec<Entry> =
        pyfs::scandir(&mat_root).into_iter().filter(|e| e.is_dir && !e.name.starts_with('.')).collect();
    pyfs::sort_normcase(&mut sources);

    let (mats, loose) = rayon::join(
        || {
            sources
                .par_iter()
                .map(|s| {
                    scan_leaves(
                        collect_material_dirs(&s.path),
                        &s.name.to_lowercase(),
                        backpack_root,
                        LeafKind::Material,
                    )
                })
                .collect::<Vec<_>>()
                .concat()
        },
        || {
            [("Textures", "texture"), ("Gobo", "gobo"), ("Other", "other")]
                .par_iter()
                .map(|(section, kind)| scan_loose_section(&backpack_root.join(section), kind, backpack_root))
                .collect::<Vec<_>>()
                .concat()
        },
    );
    (mats, loose)
}

/// Loose files of one `Textures`/`Gobo`/`Other` section (shared with the index).
pub fn scan_loose_section(section_root: &Path, kind: &str, backpack_root: &Path) -> Vec<ScannedAsset> {
    let files = pyfs::rglob_files(section_root)
        .into_iter()
        .filter(|f| !has(SKIP_EXTS, &pyfs::ext_lower(f)) && !pyfs::has_part(f, ".preview"))
        .collect();
    scan_files(files, kind, backpack_root)
}

// ── Sidecar sync (Refresh) ──────────────────────────────────────────────────

const SYNC_SKIP: &[&str] = &[PREVIEWS_DIR_NAME, JSON_DIR_NAME, ".preview", ".json", ".thumbs", "__MACOSX"];

enum SyncKind {
    Material,
    Model,
    Flat(ScanMode),
}

fn collect_sync_items(node: &FolderNode, out: &mut Vec<(SyncKind, PathBuf)>) {
    let folder = &node.disk_path;
    if node.scan_mode != ScanMode::None && folder.exists() {
        match node.scan_mode {
            ScanMode::Materials => {
                out.extend(collect_material_dirs(folder).into_iter().map(|d| (SyncKind::Material, d)))
            }
            ScanMode::ModelFolder => {
                out.extend(collect_model_asset_dirs(folder).into_iter().map(|d| (SyncKind::Model, d)))
            }
            mode => out.push((SyncKind::Flat(mode), folder.clone())),
        }
    }
    for c in &node.children {
        collect_sync_items(c, out);
    }
}

/// Direct files + one sub-folder level, OS order (sync's own listing).
fn leaf_file_hints(folder: &Path) -> Vec<(PathBuf, String)> {
    let mut out = Vec::new();
    for e in pyfs::scandir(folder) {
        if e.name.starts_with('.') || SYNC_SKIP.contains(&e.name.as_str()) {
            continue;
        }
        if e.is_file {
            out.push((e.path, String::new()));
        } else if e.is_dir {
            for s in pyfs::scandir(&e.path) {
                if s.is_file && !s.name.starts_with('.') {
                    out.push((s.path, e.name.clone()));
                }
            }
        }
    }
    out
}

fn sub_with_hint(stem: &str, hint: &str) -> String {
    match detect_sub_type(stem) {
        "" if !hint.is_empty() => detect_sub_type(hint).to_string(),
        s => s.to_string(),
    }
}

/// Create missing sidecars and remove orphaned ones across the library.
/// `since` (unix time) skips folders not modified after it.
/// `on_progress(current, total, label)` runs before each leaf folder.
/// Returns (created, removed).
pub fn sync_json_files(
    backpack_root: &Path,
    since: Option<f64>,
    on_progress: &mut dyn FnMut(usize, usize, &str),
) -> (usize, usize) {
    let (mut created, mut removed) = (0, 0);
    if !backpack_root.exists() {
        return (created, removed);
    }
    let tree = build_folder_tree(backpack_root, true);
    let folder_changed = |folder: &Path| match (since, pyfs::stat_mtime(folder)) {
        (Some(s), Some(mt)) => mt > s,
        _ => true,
    };
    let mut items = Vec::new();
    collect_sync_items(&tree, &mut items);
    let total = items.len();

    for (idx, (kind, folder)) in items.iter().enumerate() {
        on_progress(idx, total, &pyfs::file_name(folder));
        if !folder_changed(folder) {
            continue;
        }
        let write_asset = |f: &Path, asset_type: &str, sub_type: String| -> usize {
            if meta::json_path_for_file(f).exists() {
                return 0;
            }
            let m = AssetMeta { asset_type: asset_type.into(), sub_type, ..Default::default() };
            usize::from(meta::write_asset_meta(f, &m).is_ok())
        };
        match kind {
            SyncKind::Material | SyncKind::Model => {
                if !meta::json_path_for_material(folder).exists()
                    && meta::write_material_meta(folder, &MaterialMeta::default()).is_ok()
                {
                    created += 1;
                }
                for (f, hint) in leaf_file_hints(folder) {
                    let ext = pyfs::ext_lower(&f);
                    if has(SKIP_EXTS, &ext) || pyfs::has_part(&f, ".preview") || pyfs::has_part(&f, ".json") {
                        continue;
                    }
                    created += if matches!(kind, SyncKind::Model) && is_model_or_scene(&ext) {
                        write_asset(&f, "model", ext.trim_start_matches('.').to_string())
                    } else {
                        write_asset(&f, "texture", sub_with_hint(&pyfs::stem(&f), &hint))
                    };
                }
            }
            SyncKind::Flat(mode) => {
                let dtype = match mode {
                    ScanMode::Texture | ScanMode::Gobo | ScanMode::Model | ScanMode::Hdri => mode.as_str(),
                    _ => "texture",
                };
                for f in pyfs::rglob_files_unsorted(folder) {
                    let name = pyfs::file_name(&f);
                    if has(SKIP_EXTS, &pyfs::ext_lower(&f))
                        || name.starts_with('.')
                        || pyfs::has_part(&f, ".preview")
                        || pyfs::has_part(&f, ".json")
                    {
                        continue;
                    }
                    created += write_asset(&f, dtype, detect_sub_type(&pyfs::stem(&f)).to_string());
                }
            }
        }
        removed += remove_orphaned_sidecars(backpack_root, folder);
    }
    on_progress(total, total, "");
    (created, removed)
}

/// Delete `JSON/<rel>/*.json` sidecars whose file no longer exists directly
/// in `folder`.
fn remove_orphaned_sidecars(backpack_root: &Path, folder: &Path) -> usize {
    let assets_root = backpack_root.join(ASSETS_DIR_NAME);
    let rel = pyfs::strip_prefix_ci(folder, &assets_root).unwrap_or_else(|| PathBuf::from(pyfs::file_name(folder)));
    let json_dir = root::json_root(backpack_root).join(rel);
    if !json_dir.exists() {
        return 0;
    }
    let folder_name = pyfs::file_name(folder);
    let siblings: Vec<Entry> = pyfs::scandir(folder).into_iter().filter(|e| e.is_file).collect();
    let mut removed = 0;
    for jp in pyfs::scandir(&json_dir) {
        if !jp.is_file || jp.ext_lower() != ".json" {
            continue;
        }
        let stem = pyfs::stem_of(&jp.name);
        let orphan = if stem == folder_name {
            !folder.exists()
        } else {
            !siblings.iter().any(|m| pyfs::stem_of(&m.name) == stem && m.ext_lower() != ".json")
        };
        if orphan && fs::remove_file(&jp.path).is_ok() {
            removed += 1;
        }
    }
    removed
}
