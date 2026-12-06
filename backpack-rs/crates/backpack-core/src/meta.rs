//! JSON sidecar metadata — port of `backpack/core/metadata.py`.
//!
//! Library items:  `BACKPACK/cache/JSON/<rel-from-ASSETS>/<stem>.json`
//! Project items:  `<project>/cache/JSON/<rel-from-project>/<stem>.json`
//! Anything else:  `<parent>/.json/<stem>_backpack.json` (legacy)
//! Legacy in-folder sidecars are moved to the new location on first read.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::index;
use crate::pyfs;
use crate::pyjson;
use crate::root::{self, LAST_SYNC_FILE};

/// Metadata for a single asset file (field order = Python dataclass order).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AssetMeta {
    pub tags: Vec<String>,
    pub rating: i64,
    pub notes: String,
    pub favorite: bool,
    pub asset_type: String,
    pub sub_type: String,
    pub source: String,
}

impl Default for AssetMeta {
    fn default() -> Self {
        Self {
            tags: Vec::new(),
            rating: 0,
            notes: String::new(),
            favorite: false,
            asset_type: "texture".into(),
            sub_type: String::new(),
            source: "other".into(),
        }
    }
}

/// Metadata for a material folder (field order = Python dataclass order).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MaterialMeta {
    pub tags: Vec<String>,
    pub rating: i64,
    pub notes: String,
    pub favorite: bool,
    pub source: String,
    pub surface_type: String,
    pub preview_file: String,
}

impl Default for MaterialMeta {
    fn default() -> Self {
        Self {
            tags: Vec::new(),
            rating: 0,
            notes: String::new(),
            favorite: false,
            source: "other".into(),
            surface_type: String::new(),
            preview_file: String::new(),
        }
    }
}

fn str_list(v: &Value) -> Option<Vec<String>> {
    v.as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect())
}

fn as_int(v: &Value) -> Option<i64> {
    v.as_i64().or_else(|| v.as_f64().map(|f| f as i64)).or_else(|| v.as_bool().map(i64::from))
}

fn get_str(o: &serde_json::Map<String, Value>, k: &str) -> Option<String> {
    o.get(k).and_then(Value::as_str).map(String::from)
}

impl AssetMeta {
    /// `AssetMeta(**{k: v for k, v in data.items() if k in fields})`, but
    /// per-field lenient: a wrongly typed value keeps that field's default.
    pub fn from_value(v: &Value) -> Self {
        let mut m = Self::default();
        let Some(o) = v.as_object() else { return m };
        if let Some(x) = o.get("tags").and_then(str_list) {
            m.tags = x;
        }
        if let Some(x) = o.get("rating").and_then(as_int) {
            m.rating = x;
        }
        if let Some(x) = get_str(o, "notes") {
            m.notes = x;
        }
        if let Some(x) = o.get("favorite").and_then(Value::as_bool) {
            m.favorite = x;
        }
        if let Some(x) = get_str(o, "asset_type") {
            m.asset_type = x;
        }
        if let Some(x) = get_str(o, "sub_type") {
            m.sub_type = x;
        }
        if let Some(x) = get_str(o, "source") {
            m.source = x;
        }
        m
    }
}

impl MaterialMeta {
    pub fn from_value(v: &Value) -> Self {
        let mut m = Self::default();
        let Some(o) = v.as_object() else { return m };
        if let Some(x) = o.get("tags").and_then(str_list) {
            m.tags = x;
        }
        if let Some(x) = o.get("rating").and_then(as_int) {
            m.rating = x;
        }
        if let Some(x) = get_str(o, "notes") {
            m.notes = x;
        }
        if let Some(x) = o.get("favorite").and_then(Value::as_bool) {
            m.favorite = x;
        }
        if let Some(x) = get_str(o, "source") {
            m.source = x;
        }
        if let Some(x) = get_str(o, "surface_type") {
            m.surface_type = x;
        }
        if let Some(x) = get_str(o, "preview_file") {
            m.preview_file = x;
        }
        m
    }
}

fn read_json(path: &Path) -> Option<Value> {
    let text = fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

/// Read a sidecar the scanner already knows exists (`_load_meta_json`).
pub fn load_asset_json(path: &Path) -> AssetMeta {
    read_json(path).map(|v| AssetMeta::from_value(&v)).unwrap_or_default()
}

pub fn load_material_json(path: &Path) -> MaterialMeta {
    read_json(path).map(|v| MaterialMeta::from_value(&v)).unwrap_or_default()
}

// ── Path helpers ─────────────────────────────────────────────────────────────

fn legacy_json_for_file(filepath: &Path) -> PathBuf {
    let parent = filepath.parent().unwrap_or(Path::new(""));
    parent.join(".json").join(format!("{}_backpack.json", pyfs::stem(filepath)))
}

fn legacy_json_for_material(folder: &Path) -> PathBuf {
    folder.join(".json").join(format!("{}_backpack.json", pyfs::file_name(folder)))
}

/// `(store data root, path relative to the store)` for library and project
/// items; see [`root::store_for`].
fn store_rel(root: Option<&Path>, path: &Path) -> Option<(PathBuf, PathBuf)> {
    let project = root::project_root();
    let (base, data) = root::store_for(path, root, project.as_deref())?;
    Some((data, pyfs::strip_prefix_ci(path, &base)?))
}

/// `<store>/cache/JSON/<rel dir>/<stem>.json`, or the legacy in-folder path.
pub fn json_path_for_file_in(root: Option<&Path>, filepath: &Path) -> PathBuf {
    if let Some((data, rel)) = store_rel(root, filepath) {
        let parent = rel.parent().map(Path::to_path_buf).unwrap_or_default();
        return root::json_root(&data).join(parent).join(format!("{}.json", pyfs::stem(filepath)));
    }
    legacy_json_for_file(filepath)
}

/// `<store>/cache/JSON/<rel>/<folder name>.json`, or the legacy in-folder path.
pub fn json_path_for_material_in(root: Option<&Path>, folder: &Path) -> PathBuf {
    if let Some((data, rel)) = store_rel(root, folder) {
        return root::json_root(&data).join(rel).join(format!("{}.json", pyfs::file_name(folder)));
    }
    legacy_json_for_material(folder)
}

/// Sidecar path for an asset file (uses the configured library root).
pub fn json_path_for_file(filepath: &Path) -> PathBuf {
    json_path_for_file_in(root::backpack_root().as_deref(), filepath)
}

/// Sidecar path for a material folder (uses the configured library root).
pub fn json_path_for_material(folder: &Path) -> PathBuf {
    json_path_for_material_in(root::backpack_root().as_deref(), folder)
}

// ── Read / write ─────────────────────────────────────────────────────────────

pub fn read_asset_meta(filepath: &Path) -> AssetMeta {
    let jp = json_path_for_file(filepath);
    if !jp.exists() {
        let old = legacy_json_for_file(filepath);
        if old.exists()
            && let Some(v) = read_json(&old).filter(Value::is_object)
        {
            let meta = AssetMeta::from_value(&v);
            if write_asset_meta(filepath, &meta).is_ok() {
                let _ = fs::remove_file(&old);
            }
            return meta;
        }
        return AssetMeta::default();
    }
    load_asset_json(&jp)
}

pub fn read_material_meta(folder: &Path) -> MaterialMeta {
    let jp = json_path_for_material(folder);
    if !jp.exists() {
        let old = legacy_json_for_material(folder);
        if old.exists()
            && let Some(v) = read_json(&old).filter(Value::is_object)
        {
            let meta = MaterialMeta::from_value(&v);
            if write_material_meta(folder, &meta).is_ok() {
                let _ = fs::remove_file(&old);
            }
            return meta;
        }
        return MaterialMeta::default();
    }
    load_material_json(&jp)
}

fn write_sidecar<T: Serialize>(jp: &Path, meta: &T) -> io::Result<()> {
    if let Some(dir) = jp.parent() {
        fs::create_dir_all(dir)?;
    }
    pyjson::write_text(jp, &pyjson::dumps(meta, false))
}

/// Keep the SQLite index in step with a sidecar write (the sidecar stays the
/// source of truth; failures are only logged).
fn mirror_to_index(target: &Path, tags: &[String], rating: i64, notes: &str) {
    if let Some(root) = root::backpack_root()
        && let Err(e) = index::update_metadata(&root, target, tags, rating, notes)
    {
        log::warn!("index metadata mirror failed for {}: {e}", target.display());
    }
}

pub fn write_asset_meta(filepath: &Path, meta: &AssetMeta) -> io::Result<()> {
    write_sidecar(&json_path_for_file(filepath), meta)?;
    mirror_to_index(filepath, &meta.tags, meta.rating, &meta.notes);
    Ok(())
}

pub fn write_material_meta(folder: &Path, meta: &MaterialMeta) -> io::Result<()> {
    write_sidecar(&json_path_for_material(folder), meta)?;
    mirror_to_index(folder, &meta.tags, meta.rating, &meta.notes);
    Ok(())
}

pub fn delete_asset_meta(filepath: &Path) {
    let jp = json_path_for_file(filepath);
    if jp.exists() {
        let _ = fs::remove_file(jp);
    }
}

pub fn delete_material_meta(folder: &Path) {
    let jp = json_path_for_material(folder);
    if jp.exists() {
        let _ = fs::remove_file(jp);
    }
}

/// How many sidecars "Reset Metadata" would delete
/// (Python: `sum(1 for _ in json_root.rglob("*.json"))`).
pub fn count_metadata_files(backpack_root: &Path) -> usize {
    pyfs::rglob_files_unsorted(&root::json_root(backpack_root))
        .iter()
        .filter(|p| pyfs::file_name(p).to_lowercase().ends_with(".json"))
        .count()
}

/// "Reset Metadata" (Settings → Advanced), as in the Python app: delete the
/// whole `BACKPACK/cache/JSON` tree and the last-sync stamp, so tags, ratings,
/// notes and favorites start over (the tag registry is kept). Returns the
/// number of sidecars that were deleted.
pub fn reset_all_metadata(backpack_root: &Path) -> usize {
    let total = count_metadata_files(backpack_root);
    let _ = fs::remove_dir_all(root::json_root(backpack_root));
    let _ = fs::remove_file(root::cache_dir(backpack_root).join(LAST_SYNC_FILE));
    total
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_layout_paths() {
        let root = Path::new("D:/BACKPACK");
        let f = root.join("ASSETS").join("Images").join("Textures").join("noise_4K.png");
        assert_eq!(
            pyfs::norm_str(&json_path_for_file_in(Some(root), &f)),
            "D:/BACKPACK/cache/JSON/Images/Textures/noise_4K.json"
        );
        let m = root.join("ASSETS").join("Materials").join("PBR").join("Rock");
        assert_eq!(
            pyfs::norm_str(&json_path_for_material_in(Some(root), &m)),
            "D:/BACKPACK/cache/JSON/Materials/PBR/Rock/Rock.json"
        );
        // Outside ASSETS (and with no project open) → legacy in-folder layout.
        let p = Path::new("E:/proj/tex/a.png");
        assert_eq!(pyfs::norm_str(&json_path_for_file_in(Some(root), p)), "E:/proj/tex/.json/a_backpack.json");
    }

    #[test]
    fn sidecar_text_matches_python() {
        let meta = MaterialMeta { tags: vec!["stone".into()], rating: 4, ..Default::default() };
        assert_eq!(
            pyjson::dumps(&meta, false),
            "{\n  \"tags\": [\n    \"stone\"\n  ],\n  \"rating\": 4,\n  \"notes\": \"\",\n  \"favorite\": false,\n  \"source\": \"other\",\n  \"surface_type\": \"\",\n  \"preview_file\": \"\"\n}"
        );
    }

    #[test]
    fn reset_deletes_sidecars_and_sync_stamp_but_keeps_tags() {
        let tmp = tempfile::TempDir::new().unwrap();
        let lib = tmp.path();
        let root = lib.join("cache");
        let deep = root.join("JSON").join("Materials").join("Rock");
        fs::create_dir_all(&deep).unwrap();
        fs::write(deep.join("Rock.json"), "{}").unwrap();
        fs::write(root.join("JSON").join("noise_4K.JSON"), "{}").unwrap();
        fs::write(root.join("JSON").join("readme.txt"), "").unwrap();
        fs::write(root.join(".backpack_last_sync"), "1.0").unwrap();
        fs::write(root.join(".backpack_tags.json"), "{}").unwrap();
        assert_eq!(count_metadata_files(lib), 2);
        assert_eq!(reset_all_metadata(lib), 2);
        assert!(!root.join("JSON").exists());
        assert!(!root.join(".backpack_last_sync").exists());
        assert!(root.join(".backpack_tags.json").exists());
        assert_eq!(reset_all_metadata(lib), 0);
    }

    #[test]
    fn lenient_field_parsing() {
        let v: Value = serde_json::from_str(r#"{"tags": "oops", "rating": 3.0, "extra": 1}"#).unwrap();
        let m = AssetMeta::from_value(&v);
        assert!(m.tags.is_empty());
        assert_eq!(m.rating, 3);
    }
}
