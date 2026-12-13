//! Where the app keeps its own data, and the roots that data hangs off.
//!
//! The library (`DRIVE:/BACKPACK`) keeps everything the app writes under one
//! folder, `BACKPACK/cache/`:
//!
//! ```text
//! BACKPACK/
//!   ASSETS/  Quixel/            ← the assets themselves
//!   cache/
//!     JSON/<rel>/<stem>.json    ← sidecars (mirroring ASSETS/)
//!     PREVIEWS/<rel>/<stem>.jpeg
//!     .index/library.db         ← scan index (safe to delete)
//!     .backpack_tags.json  .user_folders.json  .backpack_last_sync
//! ```
//!
//! An open project does the same under `<project>/cache/` (sidecars,
//! previews, the pipeline config and scene-version notes), instead of the
//! old `.json/` / `.preview/` folders next to every file.
//!
//! The two roots are set at startup / when a project opens (Python's
//! `set_backpack_root()` / `set_project_root()` in `metadata.py` and
//! `preview.py`). While neither applies, sidecar and preview paths fall back
//! to the legacy in-folder `.json/` / `.preview/` layout — the regression
//! harness relies on that.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::RwLock;

use crate::pyfs;

pub const ASSETS_DIR_NAME: &str = "ASSETS";
/// The parent of everything the app writes, in the library and in projects.
pub const CACHE_DIR_NAME: &str = "cache";
pub const JSON_DIR_NAME: &str = "JSON";
pub const PREVIEWS_DIR_NAME: &str = "PREVIEWS";
pub const INDEX_DIR_NAME: &str = ".index";
pub const TAGS_FILE: &str = ".backpack_tags.json";
pub const USER_FOLDERS_FILE: &str = ".user_folders.json";
pub const LAST_SYNC_FILE: &str = ".backpack_last_sync";
/// A project's pipeline settings (roles, departments, shots…).
pub const PIPELINE_FILE: &str = "pipeline.json";
/// A project's scene-version notes (comment, user, date).
pub const VERSIONS_DIR_NAME: &str = "versions";

/// What may live directly inside a `cache/` folder.
pub const CACHE_ENTRIES: &[&str] = &[
    JSON_DIR_NAME,
    PREVIEWS_DIR_NAME,
    INDEX_DIR_NAME,
    TAGS_FILE,
    USER_FOLDERS_FILE,
    LAST_SYNC_FILE,
    PIPELINE_FILE,
    VERSIONS_DIR_NAME,
];

static ROOT: RwLock<Option<PathBuf>> = RwLock::new(None);
static PROJECT: RwLock<Option<PathBuf>> = RwLock::new(None);

pub fn set_backpack_root(root: Option<PathBuf>) {
    *ROOT.write().unwrap_or_else(|e| e.into_inner()) = root;
}

pub fn backpack_root() -> Option<PathBuf> {
    ROOT.read().unwrap_or_else(|e| e.into_inner()).clone()
}

/// The open project (its items keep their data in `<project>/cache/`).
pub fn set_project_root(root: Option<PathBuf>) {
    *PROJECT.write().unwrap_or_else(|e| e.into_inner()) = root;
}

pub fn project_root() -> Option<PathBuf> {
    PROJECT.read().unwrap_or_else(|e| e.into_inner()).clone()
}

/// `<root>/cache`
pub fn cache_dir(root: &Path) -> PathBuf {
    root.join(CACHE_DIR_NAME)
}

/// `<root>/cache/JSON`
pub fn json_root(root: &Path) -> PathBuf {
    cache_dir(root).join(JSON_DIR_NAME)
}

/// `<root>/cache/PREVIEWS`
pub fn previews_root(root: &Path) -> PathBuf {
    cache_dir(root).join(PREVIEWS_DIR_NAME)
}

/// For a file or folder: the folder its relative path is measured from and
/// the root whose `cache/` holds its data — the library (`BACKPACK/ASSETS`,
/// `BACKPACK`) or the open project (`<project>`, `<project>`). `None` for
/// anything outside both (and for the cache folders themselves).
pub fn store_for(path: &Path, library: Option<&Path>, project: Option<&Path>) -> Option<(PathBuf, PathBuf)> {
    if let Some(lib) = library {
        let assets = lib.join(ASSETS_DIR_NAME);
        if pyfs::strip_prefix_ci(path, &assets).is_some() {
            return Some((assets, lib.to_path_buf()));
        }
    }
    let project = project?;
    let rel = pyfs::strip_prefix_ci(path, project)?;
    let first = rel.components().next().map(|c| c.as_os_str().to_string_lossy().to_lowercase());
    if first.as_deref() == Some(CACHE_DIR_NAME) {
        return None;
    }
    Some((project.to_path_buf(), project.to_path_buf()))
}

/// [`store_for`] with the configured roots.
pub fn store(path: &Path) -> Option<(PathBuf, PathBuf)> {
    store_for(path, backpack_root().as_deref(), project_root().as_deref())
}

/// The app's own bookkeeping inside some `cache/` folder (a watcher must
/// not react to it): a `cache` component followed by one of
/// [`CACHE_ENTRIES`].
pub fn is_app_data(path: &Path) -> bool {
    let parts: Vec<String> = path.components().map(|c| c.as_os_str().to_string_lossy().to_lowercase()).collect();
    parts.windows(2).any(|w| w[0] == CACHE_DIR_NAME && CACHE_ENTRIES.iter().any(|e| e.to_lowercase() == w[1]))
}

/// A `cache` folder holding nothing but the app's data (hidden in folder
/// trees, so a project's own `cache/` of simulation caches still shows).
pub fn is_app_cache_dir(dir: &Path) -> bool {
    if pyfs::file_name(dir).to_lowercase() != CACHE_DIR_NAME {
        return false;
    }
    let Ok(entries) = fs::read_dir(dir) else { return false };
    entries.flatten().all(|e| {
        let name = e.file_name().to_string_lossy().to_lowercase();
        CACHE_ENTRIES.iter().any(|c| c.to_lowercase() == name)
    })
}

/// Move a library laid out the old way (`BACKPACK/JSON`, `BACKPACK/PREVIEWS`,
/// `BACKPACK/.backpack_tags.json`, …) into `BACKPACK/cache/`. Renames only
/// (same volume, nothing copied); an item already present in `cache/` is
/// left where it was. The old scan index is deleted instead of moved — its
/// rows point at the old preview paths, and it is rebuilt on the next scan.
/// Returns what was moved, for the log.
pub fn migrate_library_layout(root: &Path) -> Vec<String> {
    let mut moved = Vec::new();
    let legacy: Vec<PathBuf> = [JSON_DIR_NAME, PREVIEWS_DIR_NAME, TAGS_FILE, USER_FOLDERS_FILE, LAST_SYNC_FILE]
        .iter()
        .map(|n| root.join(n))
        .filter(|p| p.exists())
        .collect();
    let old_index = root.join(INDEX_DIR_NAME);
    if legacy.is_empty() && !old_index.exists() {
        return moved;
    }
    let cache = cache_dir(root);
    if fs::create_dir_all(&cache).is_err() {
        return moved;
    }
    for from in legacy {
        let to = cache.join(pyfs::file_name(&from));
        if to.exists() {
            log::warn!("layout migration: {} already exists, {} left in place", to.display(), from.display());
            continue;
        }
        match fs::rename(&from, &to) {
            Ok(()) => moved.push(pyfs::file_name(&from)),
            Err(e) => log::warn!("layout migration: moving {} failed: {e}", from.display()),
        }
    }
    if old_index.exists() && fs::remove_dir_all(&old_index).is_ok() {
        moved.push(INDEX_DIR_NAME.to_string());
    }
    // Tag heads record their preview relative to the library root.
    if moved.iter().any(|m| m == PREVIEWS_DIR_NAME) {
        let tags = cache.join(TAGS_FILE);
        if let Ok(text) = fs::read_to_string(&tags) {
            let old = format!("\"head_preview\": \"{PREVIEWS_DIR_NAME}/");
            let new = format!("\"head_preview\": \"{CACHE_DIR_NAME}/{PREVIEWS_DIR_NAME}/");
            if text.contains(&old) {
                let _ = fs::write(&tags, text.replace(&old, &new));
            }
        }
    }
    moved
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn library_and_project_items_find_their_cache() {
        // `M:\x` as is on Windows, `/M/x` elsewhere.
        let p = |s: &str| {
            if cfg!(windows) {
                PathBuf::from(s)
            } else {
                PathBuf::from(format!("/{}", s.replacen(':', "", 1).replace('\\', "/")))
            }
        };
        let (lib, proj) = (p(r"M:\BACKPACK"), p(r"J:\PROJECTS\Rubix"));
        let (lib, proj) = (lib.as_path(), proj.as_path());
        let (base, root) = store_for(&p(r"M:\BACKPACK\ASSETS\Images\a.png"), Some(lib), Some(proj)).unwrap();
        assert_eq!((base, root.as_path()), (p(r"M:\BACKPACK\ASSETS"), lib));
        let (base, root) = store_for(&p(r"J:\PROJECTS\Rubix\render\a.exr"), Some(lib), Some(proj)).unwrap();
        assert_eq!((base.as_path(), root.as_path()), (proj, proj));
        // Nothing for the cache itself, or for files elsewhere.
        assert!(store_for(&p(r"J:\PROJECTS\Rubix\cache\JSON\a.json"), Some(lib), Some(proj)).is_none());
        assert!(store_for(&p(r"D:\elsewhere\a.png"), Some(lib), Some(proj)).is_none());
        assert!(store_for(&p(r"J:\PROJECTS\Rubix\a.png"), Some(lib), None).is_none());

        assert!(is_app_data(&p(r"J:\PROJECTS\Rubix\cache\PREVIEWS\render\a.jpeg")));
        assert!(is_app_data(&p(r"M:\BACKPACK\cache\.backpack_tags.json")));
        assert!(!is_app_data(&p(r"J:\PROJECTS\Ta-Teng\cache\flip.0001.bgeo.sc")));
    }

    #[test]
    fn an_old_library_moves_into_cache() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        fs::create_dir_all(root.join("JSON").join("Images")).unwrap();
        fs::write(root.join("JSON").join("Images").join("a.json"), "{}").unwrap();
        fs::create_dir_all(root.join("PREVIEWS")).unwrap();
        fs::create_dir_all(root.join(".index")).unwrap();
        fs::write(root.join(".index").join("library.db"), "x").unwrap();
        let tags = "{\r\n  \"tags\": {\r\n    \"Rock\": {\r\n      \"head_preview\": \"PREVIEWS/Images/a.jpeg\"\r\n    }\r\n  }\r\n}";
        fs::write(root.join(".backpack_tags.json"), tags).unwrap();
        fs::create_dir_all(root.join("ASSETS")).unwrap();

        let mut moved = migrate_library_layout(root);
        moved.sort();
        assert_eq!(moved, vec![".backpack_tags.json", ".index", "JSON", "PREVIEWS"]);
        assert!(root.join("cache").join("JSON").join("Images").join("a.json").exists());
        let tags = fs::read_to_string(root.join("cache").join(".backpack_tags.json")).unwrap();
        assert!(tags.contains("\"head_preview\": \"cache/PREVIEWS/Images/a.jpeg\""), "{tags}");
        assert!(!root.join(".index").exists() && !root.join("cache").join(".index").exists());
        assert!(root.join("ASSETS").exists());
        assert!(is_app_cache_dir(&root.join("cache")));
        // Done once; a second run has nothing to do.
        assert!(migrate_library_layout(root).is_empty());

        // An item already in cache/ is not overwritten.
        fs::write(root.join(".backpack_tags.json"), "old").unwrap();
        assert!(migrate_library_layout(root).is_empty());
        assert!(fs::read_to_string(root.join("cache").join(".backpack_tags.json")).unwrap().contains("Rock"));
    }
}
