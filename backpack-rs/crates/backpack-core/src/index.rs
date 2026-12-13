//! SQLite scan-result index (`BACKPACK/.index/library.db`) — port of
//! `backpack/core/index.py`, same schema and payload format, so either app
//! can refresh an index the other built. Deleting `.index/` is always safe.
//!
//! Incremental refresh: `stat` every recorded folder; only subtrees whose
//! directory mtime changed (or that vanished) are purged and re-scanned.
//! In-place edits inside an unchanged folder are not detected (`force`).

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use rayon::prelude::*;
use rusqlite::{Connection, params};
use serde_json::{Value, json};

use crate::meta::{AssetMeta, MaterialMeta};
use crate::pyfs::{self, norm_str};
use crate::scanner::{self, SCAN_SKIP_DIRS, ScanResult, ScannedAsset, ScannedMaterial};

pub use crate::root::INDEX_DIR_NAME;
pub const DB_NAME: &str = "library.db";
const SCHEMA_VERSION: &str = "1";
const LOOSE_SECTIONS: &[(&str, &str)] = &[("Textures", "texture"), ("Gobo", "gobo"), ("Other", "other")];

const SCHEMA: &str = "
    CREATE TABLE IF NOT EXISTS meta_info(
        key   TEXT PRIMARY KEY,
        value TEXT NOT NULL
    );
    CREATE TABLE IF NOT EXISTS folders(
        path  TEXT PRIMARY KEY,
        mtime REAL NOT NULL,
        kind  TEXT NOT NULL DEFAULT 'container'
    );
    CREATE TABLE IF NOT EXISTS assets(
        path            TEXT PRIMARY KEY,
        kind            TEXT NOT NULL,
        parent_material TEXT,
        mtime           REAL NOT NULL DEFAULT 0,
        size            INTEGER NOT NULL DEFAULT 0,
        ord             INTEGER NOT NULL DEFAULT 0,
        payload         TEXT
    );
    CREATE INDEX IF NOT EXISTS idx_assets_parent ON assets(parent_material);
    CREATE TABLE IF NOT EXISTS metadata(
        path       TEXT PRIMARY KEY,
        tags       TEXT NOT NULL DEFAULT '[]',
        rating     INTEGER NOT NULL DEFAULT 0,
        notes      TEXT NOT NULL DEFAULT '',
        updated_at REAL NOT NULL DEFAULT 0
    );
";

#[derive(Debug)]
pub enum IndexError {
    Sql(rusqlite::Error),
    Io(std::io::Error),
}

impl fmt::Display for IndexError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            IndexError::Sql(e) => write!(f, "sqlite: {e}"),
            IndexError::Io(e) => write!(f, "io: {e}"),
        }
    }
}

impl std::error::Error for IndexError {}

impl From<rusqlite::Error> for IndexError {
    fn from(e: rusqlite::Error) -> Self {
        IndexError::Sql(e)
    }
}

impl From<std::io::Error> for IndexError {
    fn from(e: std::io::Error) -> Self {
        IndexError::Io(e)
    }
}

pub type IndexResult<T> = Result<T, IndexError>;

/// The folder that directly contains `Materials/` — `ASSETS/` in the app's
/// layout, or the root itself for the legacy flat layout.
fn assets_root(backpack_root: &Path) -> PathBuf {
    let a = backpack_root.join("ASSETS");
    if a.is_dir() { a } else { backpack_root.to_path_buf() }
}

pub fn index_db_path(backpack_root: &Path) -> PathBuf {
    crate::root::cache_dir(backpack_root).join(INDEX_DIR_NAME).join(DB_NAME)
}

pub fn has_index(backpack_root: &Path) -> bool {
    index_db_path(backpack_root).exists()
}

fn connect(backpack_root: &Path) -> IndexResult<Connection> {
    let db = index_db_path(backpack_root);
    if let Some(dir) = db.parent() {
        fs::create_dir_all(dir)?;
    }
    let con = Connection::open(&db)?;
    let _mode: String = con.query_row("PRAGMA journal_mode=WAL", [], |r| r.get(0))?;
    con.execute_batch(SCHEMA)?;
    con.execute("INSERT OR REPLACE INTO meta_info(key, value) VALUES('schema_version', ?1)", [SCHEMA_VERSION])?;
    Ok(con)
}

fn now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

// ── (de)serialisation ───────────────────────────────────────────────────────

fn asset_payload(a: &ScannedAsset) -> String {
    json!({
        "path": norm_str(&a.path),
        "filename": a.filename,
        "rel_path": a.rel_path,
        "asset_type": a.asset_type,
        "sub_type": a.sub_type,
        "meta": a.meta,
        "has_json": a.has_json,
        "material_folder": a.material_folder,
        "preview_cache": a.preview_cache.as_deref().map(norm_str),
    })
    .to_string()
}

fn mat_payload(m: &ScannedMaterial) -> String {
    json!({
        "path": norm_str(&m.path),
        "name": m.name,
        "rel_path": m.rel_path,
        "source": m.source,
        "preview_path": m.preview_path.as_deref().map(norm_str),
        "meta": m.meta,
        "has_json": m.has_json,
        "preview_cache": m.preview_cache.as_deref().map(norm_str),
        "is_complete": m.is_complete,
        "missing_maps": m.missing_maps,
    })
    .to_string()
}

fn opt_path(d: &Value, key: &str) -> Option<PathBuf> {
    d.get(key).and_then(Value::as_str).filter(|s| !s.is_empty()).map(pyfs::from_norm)
}

fn req_str(d: &Value, key: &str) -> Option<String> {
    d.get(key).and_then(Value::as_str).map(String::from)
}

fn asset_from_payload(payload: &str) -> Option<ScannedAsset> {
    let d: Value = serde_json::from_str(payload).ok()?;
    Some(ScannedAsset {
        path: pyfs::from_norm(d.get("path")?.as_str()?),
        filename: req_str(&d, "filename")?,
        rel_path: req_str(&d, "rel_path")?,
        asset_type: req_str(&d, "asset_type")?,
        sub_type: req_str(&d, "sub_type").unwrap_or_default(),
        meta: AssetMeta::from_value(d.get("meta").unwrap_or(&Value::Null)),
        has_json: d.get("has_json").and_then(Value::as_bool).unwrap_or(false),
        material_folder: req_str(&d, "material_folder"),
        preview_cache: opt_path(&d, "preview_cache"),
    })
}

fn mat_from_payload(payload: &str) -> Option<ScannedMaterial> {
    let d: Value = serde_json::from_str(payload).ok()?;
    Some(ScannedMaterial {
        path: pyfs::from_norm(d.get("path")?.as_str()?),
        name: req_str(&d, "name")?,
        rel_path: req_str(&d, "rel_path")?,
        source: req_str(&d, "source").unwrap_or_else(|| "other".into()),
        preview_path: opt_path(&d, "preview_path"),
        maps: Vec::new(),
        meta: MaterialMeta::from_value(d.get("meta").unwrap_or(&Value::Null)),
        has_json: d.get("has_json").and_then(Value::as_bool).unwrap_or(false),
        preview_cache: opt_path(&d, "preview_cache"),
        is_complete: d.get("is_complete").and_then(Value::as_bool).unwrap_or(true),
        missing_maps: d
            .get("missing_maps")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(|v| v.as_str().map(String::from)).collect())
            .unwrap_or_default(),
    })
}

fn stat_mtime_size(p: &Path) -> (f64, i64) {
    match fs::metadata(p) {
        Ok(m) => (pyfs::mtime_f64(&m), m.len() as i64),
        Err(_) => (0.0, 0),
    }
}

// ── Row writers ─────────────────────────────────────────────────────────────

const INSERT_ASSET: &str = "INSERT OR REPLACE INTO assets(path, kind, parent_material, mtime, size, ord, payload) \
                            VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7)";
const INSERT_FOLDER: &str = "INSERT OR REPLACE INTO folders(path, mtime, kind) VALUES(?1, ?2, ?3)";

/// Material + per-map stats, gathered in parallel (a Windows `stat` costs
/// ~100 µs; sequentially that dominated the whole index build).
fn stat_materials(materials: &[&ScannedMaterial]) -> Vec<(f64, Vec<(f64, i64)>)> {
    materials
        .par_iter()
        .map(|m| (pyfs::stat_mtime(&m.path).unwrap_or(0.0), m.maps.iter().map(|a| stat_mtime_size(&a.path)).collect()))
        .collect()
}

fn insert_materials(con: &Connection, materials: &[&ScannedMaterial]) -> rusqlite::Result<()> {
    let stats = stat_materials(materials);
    let mut stmt = con.prepare_cached(INSERT_ASSET)?;
    for (m, (mtime, map_stats)) in materials.iter().zip(stats) {
        let key = norm_str(&m.path);
        stmt.execute(params![key, "material", None::<String>, mtime, 0i64, 0i64, mat_payload(m)])?;
        for (i, (a, (mt, size))) in m.maps.iter().zip(map_stats).enumerate() {
            stmt.execute(params![norm_str(&a.path), a.asset_type, key, mt, size, i as i64, asset_payload(a)])?;
        }
    }
    Ok(())
}

fn insert_loose(con: &Connection, loose: &[ScannedAsset]) -> rusqlite::Result<()> {
    let stats: Vec<(f64, i64)> = loose.par_iter().map(|a| stat_mtime_size(&a.path)).collect();
    let mut stmt = con.prepare_cached(INSERT_ASSET)?;
    for (a, (mt, size)) in loose.iter().zip(stats) {
        stmt.execute(params![norm_str(&a.path), a.asset_type, None::<String>, mt, size, 0i64, asset_payload(a)])?;
    }
    Ok(())
}

fn insert_folder(con: &Connection, path: &Path, mtime: f64, kind: &str) -> rusqlite::Result<()> {
    con.prepare_cached(INSERT_FOLDER)?.execute(params![norm_str(path), mtime, kind])?;
    Ok(())
}

/// Record (path, mtime) for `root` and every non-skipped directory below it.
fn record_folder_tree(con: &Connection, root: &Path, material_dirs: &HashSet<String>) -> rusqlite::Result<()> {
    let Some(mt) = pyfs::stat_mtime(root) else { return Ok(()) };
    let kind_of = |p: &Path| if material_dirs.contains(&norm_str(p)) { "material" } else { "container" };
    insert_folder(con, root, mt, kind_of(root))?;
    let subs = pyfs::par_walk_subdirs(root, &|name| name.starts_with('.') || SCAN_SKIP_DIRS.contains(&name));
    let stats: Vec<Option<f64>> = subs.par_iter().map(|s| pyfs::stat_mtime(s)).collect();
    for (sub, smt) in subs.iter().zip(stats) {
        if let Some(smt) = smt {
            insert_folder(con, sub, smt, kind_of(sub))?;
        }
    }
    Ok(())
}

/// Delete every folder/asset row at or below `prefix`.
fn purge_prefix(con: &Connection, prefix: &str) -> rusqlite::Result<()> {
    let n = prefix.chars().count() as i64 + 1;
    let sub = format!("{prefix}/");
    con.execute("DELETE FROM folders WHERE path = ?1 OR substr(path, 1, ?2) = ?3", params![prefix, n, sub])?;
    con.execute(
        "DELETE FROM assets WHERE path = ?1 OR substr(path, 1, ?2) = ?3 \
         OR parent_material = ?1 OR substr(parent_material, 1, ?2) = ?3",
        params![prefix, n, sub],
    )?;
    Ok(())
}

// ── Scanning helpers (mirror scan_backpack's coverage) ──────────────────────

/// Re-scan one dirty subtree: `Materials/<source>/**` materials and
/// `Textures`/`Gobo`/`Other` loose files; other sections only get their
/// folder mtimes recorded.
fn scan_subtree(con: &Connection, assets_root: &Path, subtree: &Path) -> rusqlite::Result<()> {
    let rel_parts: Vec<String> = pyfs::strip_prefix_ci(subtree, assets_root)
        .map(|r| r.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect())
        .unwrap_or_default();

    if rel_parts.is_empty() {
        for e in pyfs::scandir(assets_root) {
            if e.is_dir && !e.name.starts_with('.') {
                scan_subtree(con, assets_root, &e.path)?;
            }
        }
        if let Some(mt) = pyfs::stat_mtime(assets_root) {
            insert_folder(con, assets_root, mt, "container")?;
        }
        return Ok(());
    }

    let mut material_dirs = HashSet::new();
    let top = rel_parts[0].as_str();
    if top == "Materials" {
        if rel_parts.len() == 1 {
            for src in pyfs::scandir(subtree) {
                if src.is_dir && !src.name.starts_with('.') {
                    scan_subtree(con, assets_root, &src.path)?;
                }
            }
            if let Some(mt) = pyfs::stat_mtime(subtree) {
                insert_folder(con, subtree, mt, "container")?;
            }
            return Ok(());
        }
        let source = rel_parts[1].to_lowercase();
        let mats: Vec<ScannedMaterial> = scanner::collect_material_dirs(subtree)
            .par_iter()
            .map(|d| scanner::scan_material_folder(d, &source, assets_root))
            .collect();
        let kept: Vec<&ScannedMaterial> = mats.iter().filter(|m| !m.maps.is_empty()).collect();
        insert_materials(con, &kept)?;
        material_dirs.extend(kept.iter().map(|m| norm_str(&m.path)));
    } else if let Some((_, kind)) = LOOSE_SECTIONS.iter().find(|(s, _)| *s == top) {
        insert_loose(con, &scanner::scan_loose_section(subtree, kind, assets_root))?;
    }
    record_folder_tree(con, subtree, &material_dirs)
}

fn store_scan(
    con: &Connection,
    assets_root: &Path,
    materials: &[ScannedMaterial],
    loose: &[ScannedAsset],
) -> rusqlite::Result<()> {
    let material_dirs: HashSet<String> = materials.iter().map(|m| norm_str(&m.path)).collect();
    insert_materials(con, &materials.iter().collect::<Vec<_>>())?;
    insert_loose(con, loose)?;
    record_folder_tree(con, assets_root, &material_dirs)?;
    con.execute("INSERT OR REPLACE INTO meta_info(key, value) VALUES('built_at', ?1)", [now().to_string()])?;
    Ok(())
}

fn full_rebuild(con: &Connection, assets_root: &Path) -> rusqlite::Result<()> {
    con.execute("DELETE FROM assets", [])?;
    con.execute("DELETE FROM folders", [])?;
    let (materials, loose) = scanner::scan_backpack_full(assets_root);
    store_scan(con, assets_root, &materials, &loose)
}

fn incremental_refresh(con: &Connection, assets_root: &Path) -> rusqlite::Result<()> {
    let known: Vec<(String, f64)> = con
        .prepare("SELECT path, mtime FROM folders")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;

    // stat() every known folder (in parallel) — nothing is listed or re-entered.
    let current: Vec<Option<f64>> = known.par_iter().map(|(p, _)| pyfs::stat_mtime(&pyfs::from_norm(p))).collect();
    let mut deleted = Vec::new();
    let mut dirty = Vec::new();
    for ((p, recorded), now) in known.into_iter().zip(current) {
        match now {
            None => deleted.push(p),
            Some(mt) if mt != recorded => dirty.push(p),
            _ => {}
        }
    }
    for p in &deleted {
        purge_prefix(con, p)?;
    }
    // Collapse dirty dirs nested inside another dirty dir.
    dirty.sort();
    let mut roots: Vec<String> = Vec::new();
    for p in dirty {
        if !roots.iter().any(|r| p == *r || p.starts_with(&format!("{r}/"))) {
            roots.push(p);
        }
    }
    for r in roots {
        purge_prefix(con, &r)?;
        scan_subtree(con, assets_root, &pyfs::from_norm(&r))?;
    }
    Ok(())
}

// ── Public API ──────────────────────────────────────────────────────────────

/// Create (first run / `force`) or incrementally refresh the index.
///
/// The index records absolute paths, so a library opened under another path
/// (another drive letter, or a drive shared between Windows and Linux) is
/// rebuilt: the incremental pass would find none of its folders. Its metadata
/// mirror goes too, the rebuild having read the sidecars.
pub fn build_index(backpack_root: &Path, force: bool) -> IndexResult<()> {
    let assets_root = assets_root(backpack_root);
    let mut con = connect(backpack_root)?;
    let tx = con.transaction()?;
    let have_rows = tx.query_row("SELECT EXISTS(SELECT 1 FROM folders)", [], |r| r.get::<_, bool>(0))?;
    let moved = have_rows
        && !tx.query_row("SELECT EXISTS(SELECT 1 FROM folders WHERE path = ?1)", [norm_str(&assets_root)], |r| {
            r.get::<_, bool>(0)
        })?;
    if moved {
        log::info!("index was built under another path: rebuilding it for {}", assets_root.display());
        tx.execute("DELETE FROM metadata", [])?;
    }
    if force || !have_rows || moved {
        full_rebuild(&tx, &assets_root)?;
    } else {
        incremental_refresh(&tx, &assets_root)?;
    }
    tx.commit()?;
    Ok(())
}

/// Reconstruct (materials, loose assets) from the index, with the metadata
/// table overlaid so in-app tag/rating/notes edits are always current.
pub fn load_from_index(backpack_root: &Path) -> IndexResult<ScanResult> {
    let con = connect(backpack_root)?;
    let overlay: HashMap<String, (String, i64, String)> = con
        .prepare("SELECT path, tags, rating, notes FROM metadata")?
        .query_map([], |r| Ok((r.get::<_, String>(0)?, (r.get(1)?, r.get(2)?, r.get(3)?))))?
        .collect::<rusqlite::Result<_>>()?;
    let apply = |key: &str, tags: &mut Vec<String>, rating: &mut i64, notes: &mut String| {
        if let Some((t, r, n)) = overlay.get(key) {
            if let Ok(parsed) = serde_json::from_str::<Vec<String>>(t) {
                *tags = parsed;
            }
            *rating = *r;
            *notes = n.clone();
        }
    };

    let mut materials = Vec::new();
    let mut maps_stmt = con.prepare("SELECT payload, path FROM assets WHERE parent_material = ?1 ORDER BY ord")?;
    let mat_rows: Vec<(String, String)> = con
        .prepare("SELECT payload, path FROM assets WHERE kind='material'")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    for (payload, key) in mat_rows {
        let Some(mut m) = mat_from_payload(&payload) else { continue };
        apply(&key, &mut m.meta.tags, &mut m.meta.rating, &mut m.meta.notes);
        let rows: Vec<(String, String)> =
            maps_stmt.query_map([&key], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?;
        for (ap, apath) in rows {
            if let Some(mut a) = asset_from_payload(&ap) {
                apply(&apath, &mut a.meta.tags, &mut a.meta.rating, &mut a.meta.notes);
                m.maps.push(a);
            }
        }
        materials.push(m);
    }

    let mut loose = Vec::new();
    let loose_rows: Vec<(String, String)> = con
        .prepare("SELECT payload, path FROM assets WHERE kind != 'material' AND parent_material IS NULL")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    for (payload, key) in loose_rows {
        if let Some(mut a) = asset_from_payload(&payload) {
            apply(&key, &mut a.meta.tags, &mut a.meta.rating, &mut a.meta.notes);
            loose.push(a);
        }
    }
    Ok((materials, loose))
}

/// Mirror a sidecar write into the index (no-op if no index exists yet).
pub fn update_metadata(
    backpack_root: &Path,
    target: &Path,
    tags: &[String],
    rating: i64,
    notes: &str,
) -> IndexResult<()> {
    if !has_index(backpack_root) {
        return Ok(());
    }
    let con = connect(backpack_root)?;
    con.execute(
        "INSERT OR REPLACE INTO metadata(path, tags, rating, notes, updated_at) VALUES(?1, ?2, ?3, ?4, ?5)",
        params![norm_str(target), serde_json::to_string(tags).unwrap_or_else(|_| "[]".into()), rating, notes, now()],
    )?;
    Ok(())
}

/// Index-backed `scan_backpack(scan_root)`; `scan_root` contains
/// `Materials/` (ASSETS in the app layout), the DB lives in its BACKPACK
/// parent. A failed index *build* still returns the scan results.
pub fn scan_backpack_indexed(scan_root: &Path) -> IndexResult<ScanResult> {
    let backpack_root = match scan_root.parent() {
        Some(p) if pyfs::file_name(scan_root) == "ASSETS" => p.to_path_buf(),
        _ => scan_root.to_path_buf(),
    };
    if has_index(&backpack_root) {
        build_index(&backpack_root, false)?;
        return load_from_index(&backpack_root);
    }
    let (materials, loose) = scanner::scan_backpack_full(scan_root);
    let stored = connect(&backpack_root).and_then(|mut con| {
        let tx = con.transaction()?;
        store_scan(&tx, scan_root, &materials, &loose)?;
        tx.commit()?;
        Ok(())
    });
    if let Err(e) = stored {
        log::error!("index build failed for {} (scan results still returned): {e}", backpack_root.display());
    }
    Ok((materials, loose))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_library_opened_under_another_path_is_rebuilt() {
        let tmp = tempfile::tempdir().unwrap();
        let first = tmp.path().join("D").join("BACKPACK");
        let rock = first.join("ASSETS").join("Materials").join("Substance").join("Rock");
        fs::create_dir_all(&rock).unwrap();
        for map in ["albedo", "normal"] {
            image::RgbImage::new(4, 4).save(rock.join(format!("Rock_{map}.png"))).unwrap();
        }
        build_index(&first, false).unwrap();
        assert_eq!(load_from_index(&first).unwrap().0.len(), 1);
        // The same drive, mounted elsewhere (`D:` on Windows, `/mnt/D` on Linux).
        let second = tmp.path().join("mnt").join("D").join("BACKPACK");
        fs::create_dir_all(second.parent().unwrap()).unwrap();
        fs::rename(&first, &second).unwrap();
        build_index(&second, false).unwrap();
        let (materials, _) = load_from_index(&second).unwrap();
        assert_eq!(materials.len(), 1);
        assert!(materials[0].path.starts_with(&second));
    }
}
