//! Folder tree of the library and of project folders — port of
//! `backpack/core/folder_model.py`.
//!
//! ```text
//! BACKPACK/
//!   ASSETS/     ← all content (Materials/, Images/, Models/, Quixel/)
//!   JSON/       ← metadata mirror of ASSETS ({stem}.json)
//!   PREVIEWS/   ← 512 px preview mirror of ASSETS ({stem}.jpeg)
//! ```

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::pyfs;
use crate::pyjson;
use crate::root::ASSETS_DIR_NAME;

/// How a folder's contents are interpreted by the scanner.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ScanMode {
    /// Category container (aggregates its children).
    None,
    /// Leaf PBR material folders at any depth.
    Materials,
    /// Leaf 3-D asset folders at any depth.
    ModelFolder,
    /// Loose files, recursive.
    Texture,
    Gobo,
    Model,
    Hdri,
    /// Generic project folder: direct files only.
    Files,
}

impl ScanMode {
    pub fn as_str(self) -> &'static str {
        match self {
            ScanMode::None => "none",
            ScanMode::Materials => "materials",
            ScanMode::ModelFolder => "model_folder",
            ScanMode::Texture => "texture",
            ScanMode::Gobo => "gobo",
            ScanMode::Model => "model",
            ScanMode::Hdri => "hdri",
            ScanMode::Files => "files",
        }
    }

    /// Asset type given to loose files scanned in this mode.
    pub fn default_asset_type(self) -> &'static str {
        match self {
            ScanMode::Gobo => "gobo",
            ScanMode::Model => "model",
            ScanMode::Hdri => "hdri",
            _ => "texture",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct FolderNode {
    pub disk_name: String,
    pub display_name: String,
    pub disk_path: PathBuf,
    pub scan_mode: ScanMode,
    pub default_tags: Vec<String>,
    pub children: Vec<FolderNode>,
    pub user_added: bool,
    pub is_category: bool,
    pub is_quixel: bool,
}

impl FolderNode {
    fn new(disk_name: &str, display_name: &str, disk_path: PathBuf, scan_mode: ScanMode) -> Self {
        Self {
            disk_name: disk_name.to_string(),
            display_name: display_name.to_string(),
            disk_path,
            scan_mode,
            default_tags: Vec::new(),
            children: Vec::new(),
            user_added: false,
            is_category: false,
            is_quixel: false,
        }
    }

    /// Chain of nodes from `self` down to the node at `disk_path` (inclusive).
    pub fn chain_to(&self, disk_path: &Path) -> Option<Vec<&FolderNode>> {
        if pyfs::same_path(&self.disk_path, disk_path) {
            return Some(vec![self]);
        }
        for c in &self.children {
            if let Some(mut chain) = c.chain_to(disk_path) {
                chain.insert(0, self);
                return Some(chain);
            }
        }
        None
    }

    pub fn find(&self, disk_path: &Path) -> Option<&FolderNode> {
        self.chain_to(disk_path).and_then(|c| c.last().copied())
    }

    pub fn find_by_name(&self, disk_name: &str) -> Option<&FolderNode> {
        if self.disk_name == disk_name {
            return Some(self);
        }
        self.children.iter().find_map(|c| c.find_by_name(disk_name))
    }

    /// `"BACKPACK  ›  Materials  ›  PBR Materials"`
    pub fn breadcrumb_display(&self, disk_path: &Path) -> String {
        self.chain_to(disk_path)
            .map(|c| c.iter().map(|n| n.display_name.as_str()).collect::<Vec<_>>().join("  ›  "))
            .unwrap_or_default()
    }

    /// Depth-first visit of this node and all descendants.
    pub fn walk<'a>(&'a self, f: &mut dyn FnMut(&'a FolderNode)) {
        f(self);
        for c in &self.children {
            c.walk(f);
        }
    }
}

/// Disk folder name → display name (underscores become spaces).
pub fn disk_to_display(name: &str) -> String {
    name.replace('_', " ")
}

const QUIXEL_SUBDIRS: &[(&str, &str, ScanMode)] = &[
    ("surface", "Materials", ScanMode::Materials),
    ("3d", "Models", ScanMode::ModelFolder),
    ("3dplant", "Foliages", ScanMode::ModelFolder),
    ("atlas", "Decals", ScanMode::Materials),
    ("brush", "Brushes", ScanMode::Texture),
    ("smartmaterial", "Smart Materials", ScanMode::Materials),
];

type DefaultChild = (&'static str, ScanMode, &'static [&'static str]);

const DEFAULT_TREE: &[(&str, &str, &[DefaultChild])] = &[
    ("Materials", "Materials", &[("PBR_Materials", ScanMode::Materials, &[])]),
    (
        "Images",
        "Images",
        &[
            ("Textures", ScanMode::Texture, &["Surface_Imperfections", "Displacements", "Decals"]),
            ("Photos", ScanMode::Texture, &[]),
            ("Gobos", ScanMode::Gobo, &[]),
            ("HDRI", ScanMode::Hdri, &[]),
        ],
    ),
    ("Models", "Models", &[("3D_Assets", ScanMode::ModelFolder, &[]), ("Foliages", ScanMode::ModelFolder, &[])]),
];

fn user_folders_path(backpack_root: &Path) -> PathBuf {
    crate::root::cache_dir(backpack_root).join(crate::root::USER_FOLDERS_FILE)
}

fn assets_root(backpack_root: &Path) -> PathBuf {
    backpack_root.join(ASSETS_DIR_NAME)
}

/// Create the default folder structure on disk if missing.
pub fn ensure_default_folders(backpack_root: &Path) {
    let assets = assets_root(backpack_root);
    for (cat, _, children) in DEFAULT_TREE {
        let _ = fs::create_dir_all(assets.join(cat));
        for (child, _, _) in children.iter() {
            let _ = fs::create_dir_all(assets.join(cat).join(child));
        }
    }
}

/// Create the Quixel `Downloaded/` structure on disk.
pub fn ensure_quixel_folders(backpack_root: &Path) {
    let dl = assets_root(backpack_root).join("Quixel").join("Downloaded");
    for (disk, _, _) in QUIXEL_SUBDIRS {
        let _ = fs::create_dir_all(dl.join(disk));
    }
}

/// `{category_disk_name: [subfolder, ...]}` from `.user_folders.json`.
pub fn load_user_folders(backpack_root: &Path) -> IndexMap<String, Vec<String>> {
    let mut out = IndexMap::new();
    let Ok(text) = fs::read_to_string(user_folders_path(backpack_root)) else { return out };
    let Ok(Value::Object(map)) = serde_json::from_str::<Value>(&text) else { return out };
    for (cat, names) in map {
        let names = names
            .as_array()
            .map(|a| a.iter().filter_map(|n| n.as_str().map(String::from)).collect())
            .unwrap_or_default();
        out.insert(cat, names);
    }
    out
}

fn save_user_folders(backpack_root: &Path, data: &IndexMap<String, Vec<String>>) -> io::Result<()> {
    let path = user_folders_path(backpack_root);
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    pyjson::write_text(&path, &pyjson::dumps(data, true))
}

/// Best-guess scan mode for a user-added folder based on its category.
pub fn infer_scan_mode(category: &str) -> ScanMode {
    match category {
        "Materials" => ScanMode::Materials,
        "Images" => ScanMode::Texture,
        "Models" => ScanMode::ModelFolder,
        _ => ScanMode::Texture,
    }
}

/// The full library tree rooted at BACKPACK (creates missing default dirs).
pub fn build_folder_tree(backpack_root: &Path, quixel_enabled: bool) -> FolderNode {
    ensure_default_folders(backpack_root);
    let user_folders = load_user_folders(backpack_root);
    let assets = assets_root(backpack_root);

    let mut root = FolderNode::new("BACKPACK", "BACKPACK", backpack_root.to_path_buf(), ScanMode::None);
    root.is_category = true;

    for (cat_disk, cat_display, defaults) in DEFAULT_TREE {
        let cat_path = assets.join(cat_disk);
        let mut cat = FolderNode::new(cat_disk, cat_display, cat_path.clone(), ScanMode::None);
        cat.is_category = true;
        for (child, mode, tags) in defaults.iter() {
            let mut node = FolderNode::new(child, &disk_to_display(child), cat_path.join(child), *mode);
            node.default_tags = tags.iter().map(|t| t.to_string()).collect();
            cat.children.push(node);
        }
        for user_name in user_folders.get(*cat_disk).into_iter().flatten() {
            let user_path = cat_path.join(user_name);
            let _ = fs::create_dir_all(&user_path);
            let mut node =
                FolderNode::new(user_name, &disk_to_display(user_name), user_path, infer_scan_mode(cat_disk));
            node.user_added = true;
            cat.children.push(node);
        }
        root.children.push(cat);
    }

    if quixel_enabled {
        ensure_quixel_folders(backpack_root);
        let dl = assets.join("Quixel").join("Downloaded");
        let mut q = FolderNode::new("Quixel", "Quixel", dl.clone(), ScanMode::None);
        q.is_category = true;
        q.is_quixel = true;
        for (disk, display, mode) in QUIXEL_SUBDIRS {
            let mut node = FolderNode::new(disk, display, dl.join(disk), *mode);
            node.is_quixel = true;
            q.children.push(node);
        }
        root.children.push(q);
    }
    root
}

const PROJECT_SKIP_DIRS: &[&str] = &[
    ".git",
    ".svn",
    "__pycache__",
    "node_modules",
    "$RECYCLE.BIN",
    "System Volume Information",
    ".preview",
    ".json",
    ".thumbs",
    "__MACOSX",
];
const PROJECT_MAX_DEPTH: usize = 8;

/// A tree mirroring an arbitrary project directory (every folder scannable).
pub fn build_project_tree(project_root: &Path) -> FolderNode {
    let name = match pyfs::file_name(project_root) {
        n if n.is_empty() => project_root.to_string_lossy().into_owned(),
        n => n,
    };
    let mut root = FolderNode::new(&name, &name, project_root.to_path_buf(), ScanMode::Files);
    if project_root.exists() {
        walk_project_dir(project_root, &mut root, 0);
    }
    root
}

fn walk_project_dir(folder: &Path, parent: &mut FolderNode, depth: usize) {
    if depth >= PROJECT_MAX_DEPTH {
        return;
    }
    let mut dirs: Vec<_> = pyfs::scandir(folder).into_iter().filter(|e| e.is_dir).collect();
    pyfs::sort_normcase(&mut dirs);
    for e in dirs {
        // The project's own `cache/` of app data is not part of the project.
        if e.name.starts_with('.')
            || PROJECT_SKIP_DIRS.contains(&e.name.as_str())
            || crate::root::is_app_cache_dir(&e.path)
        {
            continue;
        }
        let mut node = FolderNode::new(&e.name, &disk_to_display(&e.name), e.path.clone(), ScanMode::Files);
        walk_project_dir(&e.path, &mut node, depth + 1);
        parent.children.push(node);
    }
}

fn template_paths(template: &[String]) -> impl Iterator<Item = &str> {
    template.iter().map(|r| r.trim().trim_matches(|c| c == '/' || c == '\\')).filter(|r| !r.is_empty())
}

/// Create `<parent_dir>/<name>` and the template subfolders inside it.
pub fn scaffold_project(parent_dir: &Path, name: &str, template: &[String]) -> io::Result<PathBuf> {
    let project = parent_dir.join(name);
    fs::create_dir_all(&project)?;
    for rel in template_paths(template) {
        fs::create_dir_all(project.join(rel))?;
    }
    Ok(project)
}

/// Create any missing template subfolders inside an existing project.
pub fn ensure_template_folders(project_root: &Path, template: &[String]) -> io::Result<()> {
    for rel in template_paths(template) {
        fs::create_dir_all(project_root.join(rel))?;
    }
    Ok(())
}

pub fn add_user_folder(backpack_root: &Path, category: &str, folder_name: &str) -> io::Result<()> {
    let mut data = load_user_folders(backpack_root);
    let names = data.entry(category.to_string()).or_default();
    if !names.iter().any(|n| n == folder_name) {
        names.push(folder_name.to_string());
    }
    fs::create_dir_all(assets_root(backpack_root).join(category).join(folder_name))?;
    save_user_folders(backpack_root, &data)
}

/// Remove a user folder from persistence (does NOT delete it from disk).
pub fn remove_user_folder(backpack_root: &Path, category: &str, folder_name: &str) -> io::Result<()> {
    let mut data = load_user_folders(backpack_root);
    if let Some(names) = data.get_mut(category) {
        names.retain(|n| n != folder_name);
    }
    save_user_folders(backpack_root, &data)
}
