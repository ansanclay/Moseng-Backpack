//! The configured library root (`DRIVE:/BACKPACK`).
//!
//! Mirrors Python's module-level `set_backpack_root()` in `metadata.py` and
//! `preview.py` (always set together at startup). While unset, sidecar and
//! preview paths fall back to the legacy in-folder `.json/` / `.preview/`
//! layout — the regression harness relies on that.

use std::path::PathBuf;
use std::sync::RwLock;

pub const ASSETS_DIR_NAME: &str = "ASSETS";
pub const JSON_DIR_NAME: &str = "JSON";
pub const PREVIEWS_DIR_NAME: &str = "PREVIEWS";

static ROOT: RwLock<Option<PathBuf>> = RwLock::new(None);

pub fn set_backpack_root(root: Option<PathBuf>) {
    *ROOT.write().unwrap_or_else(|e| e.into_inner()) = root;
}

pub fn backpack_root() -> Option<PathBuf> {
    ROOT.read().unwrap_or_else(|e| e.into_inner()).clone()
}
