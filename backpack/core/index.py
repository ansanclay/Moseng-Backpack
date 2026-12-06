"""SQLite scan-result index — makes repeat scans of a large library near-instant.

DB location: BACKPACK/cache/.index/library.db   (delete = safe; rebuilt on next scan)

Tables
------
folders(path, mtime, kind)
    Every directory seen during the last build, with its mtime. This is what
    drives the incremental refresh: an unchanged folder is never re-entered.
assets(path, kind, parent_material, mtime, size, ord, payload)
    One row per scanned thing. kind='material' rows are material folders
    (payload = ScannedMaterial fields sans maps); their maps are rows with
    parent_material set; loose files have parent_material NULL.
metadata(path, tags, rating, notes, updated_at)
    Mirror of the JSON sidecars, updated on every in-app metadata write
    (metadata.py calls update_metadata()). Overlaid onto payloads at load
    time so tag/rating/notes edits are visible without re-reading sidecars.

Incremental refresh strategy (build_index on an existing DB):
    1. os.stat() every folder recorded in `folders` (no scandir, no recursion).
       - missing        -> folder deleted: purge its rows
       - mtime changed  -> dirty
    2. Only dirty subtrees are re-walked and re-scanned; everything else is
       untouched. Directory mtime changes when direct children are added,
       removed or renamed — in-place file edits inside an *unchanged* folder
       are NOT detected (use force=True, i.e. the app's Refresh, for that).

The JSON sidecars remain the durable source of truth; the index is a cache.
Sidecar reading stays fully supported — deleting BACKPACK/.index loses nothing.
"""

from __future__ import annotations

import json
import logging
import os
import sqlite3
import time
from dataclasses import asdict
from pathlib import Path
from typing import Optional

from backpack.core import scanner as _scanner
from backpack.core.metadata import AssetMeta, MaterialMeta
from backpack.core.scanner import ScannedAsset, ScannedMaterial

log = logging.getLogger(__name__)

INDEX_DIR_NAME = ".index"
DB_NAME = "library.db"
_SCHEMA_VERSION = "1"

# Loose-file sections scanned by scan_backpack, and the asset kind they yield.
_LOOSE_SECTIONS = {"Textures": "texture", "Gobo": "gobo", "Other": "other"}


# ── paths / connection ────────────────────────────────────────────────────────

def _assets_root(backpack_root: Path) -> Path:
    """The folder that directly contains Materials/ — ASSETS/ under the app's
    layout, or the given root itself for the legacy flat layout."""
    a = backpack_root / "ASSETS"
    return a if a.is_dir() else backpack_root


def index_db_path(backpack_root: Path) -> Path:
    from backpack.core import layout
    return layout.cache_dir(backpack_root) / INDEX_DIR_NAME / DB_NAME


def has_index(backpack_root: Path) -> bool:
    return index_db_path(backpack_root).exists()


def _connect(backpack_root: Path) -> sqlite3.Connection:
    db = index_db_path(backpack_root)
    db.parent.mkdir(parents=True, exist_ok=True)
    con = sqlite3.connect(str(db))
    con.execute("PRAGMA journal_mode=WAL")
    con.executescript("""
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
    """)
    con.execute(
        "INSERT OR REPLACE INTO meta_info(key, value) VALUES('schema_version', ?)",
        (_SCHEMA_VERSION,),
    )
    return con


def _norm(p: Path | str) -> str:
    """Canonical path key used everywhere in the DB."""
    return str(Path(p)).replace("\\", "/")


# ── (de)serialisation ─────────────────────────────────────────────────────────

def _asset_payload(a: ScannedAsset) -> str:
    return json.dumps({
        "path": _norm(a.path),
        "filename": a.filename,
        "rel_path": a.rel_path,
        "asset_type": a.asset_type,
        "sub_type": a.sub_type,
        "meta": asdict(a.meta),
        "has_json": a.has_json,
        "material_folder": a.material_folder,
        "preview_cache": _norm(a.preview_cache) if a.preview_cache else None,
    }, ensure_ascii=False)


def _mat_payload(m: ScannedMaterial) -> str:
    return json.dumps({
        "path": _norm(m.path),
        "name": m.name,
        "rel_path": m.rel_path,
        "source": m.source,
        "preview_path": _norm(m.preview_path) if m.preview_path else None,
        "meta": asdict(m.meta),
        "has_json": m.has_json,
        "preview_cache": _norm(m.preview_cache) if m.preview_cache else None,
        "is_complete": m.is_complete,
        "missing_maps": list(m.missing_maps),
    }, ensure_ascii=False)


def _asset_from_payload(payload: str) -> ScannedAsset:
    d = json.loads(payload)
    return ScannedAsset(
        path=Path(d["path"]),
        filename=d["filename"],
        rel_path=d["rel_path"],
        asset_type=d["asset_type"],
        sub_type=d.get("sub_type", ""),
        meta=AssetMeta(**{k: v for k, v in d.get("meta", {}).items()
                          if k in AssetMeta.__dataclass_fields__}),
        has_json=d.get("has_json", False),
        material_folder=d.get("material_folder"),
        preview_cache=Path(d["preview_cache"]) if d.get("preview_cache") else None,
    )


def _mat_from_payload(payload: str) -> ScannedMaterial:
    d = json.loads(payload)
    return ScannedMaterial(
        path=Path(d["path"]),
        name=d["name"],
        rel_path=d["rel_path"],
        source=d.get("source", "other"),
        preview_path=Path(d["preview_path"]) if d.get("preview_path") else None,
        meta=MaterialMeta(**{k: v for k, v in d.get("meta", {}).items()
                             if k in MaterialMeta.__dataclass_fields__}),
        has_json=d.get("has_json", False),
        preview_cache=Path(d["preview_cache"]) if d.get("preview_cache") else None,
        is_complete=d.get("is_complete", True),
        missing_maps=list(d.get("missing_maps", [])),
    )


def _stat_or_none(path: Path):
    try:
        return os.stat(path)
    except OSError:
        return None


# ── row writers ───────────────────────────────────────────────────────────────

def _insert_material(con: sqlite3.Connection, m: ScannedMaterial) -> None:
    st = _stat_or_none(m.path)
    con.execute(
        "INSERT OR REPLACE INTO assets(path, kind, parent_material, mtime, size, ord, payload) "
        "VALUES(?, 'material', NULL, ?, 0, 0, ?)",
        (_norm(m.path), st.st_mtime if st else 0.0, _mat_payload(m)),
    )
    for i, a in enumerate(m.maps):
        ast = _stat_or_none(a.path)
        con.execute(
            "INSERT OR REPLACE INTO assets(path, kind, parent_material, mtime, size, ord, payload) "
            "VALUES(?, ?, ?, ?, ?, ?, ?)",
            (_norm(a.path), a.asset_type, _norm(m.path),
             ast.st_mtime if ast else 0.0, ast.st_size if ast else 0,
             i, _asset_payload(a)),
        )


def _insert_loose(con: sqlite3.Connection, a: ScannedAsset) -> None:
    st = _stat_or_none(a.path)
    con.execute(
        "INSERT OR REPLACE INTO assets(path, kind, parent_material, mtime, size, ord, payload) "
        "VALUES(?, ?, NULL, ?, ?, 0, ?)",
        (_norm(a.path), a.asset_type,
         st.st_mtime if st else 0.0, st.st_size if st else 0,
         _asset_payload(a)),
    )


def _record_folder_tree(con: sqlite3.Connection, root: Path,
                        material_dirs: set[str]) -> None:
    """Record (path, mtime) for *root* and every non-skipped directory below it."""
    st = _stat_or_none(root)
    if st is None:
        return
    kind = "material" if _norm(root) in material_dirs else "container"
    con.execute("INSERT OR REPLACE INTO folders(path, mtime, kind) VALUES(?, ?, ?)",
                (_norm(root), st.st_mtime, kind))
    for dirpath, dirnames, _files in os.walk(root):
        dirnames[:] = [d for d in dirnames
                       if not d.startswith(".") and d not in _scanner._SCAN_SKIP_DIRS]
        for d in dirnames:
            sub = Path(dirpath) / d
            sst = _stat_or_none(sub)
            if sst is None:
                continue
            k = "material" if _norm(sub) in material_dirs else "container"
            con.execute("INSERT OR REPLACE INTO folders(path, mtime, kind) VALUES(?, ?, ?)",
                        (_norm(sub), sst.st_mtime, k))


def _purge_prefix(con: sqlite3.Connection, prefix: str) -> None:
    """Delete every folder/asset row at or below *prefix*."""
    n = len(prefix)
    con.execute("DELETE FROM folders WHERE path = ? OR substr(path, 1, ?) = ?",
                (prefix, n + 1, prefix + "/"))
    con.execute("DELETE FROM assets WHERE path = ? OR substr(path, 1, ?) = ? "
                "OR parent_material = ? OR substr(parent_material, 1, ?) = ?",
                (prefix, n + 1, prefix + "/", prefix, n + 1, prefix + "/"))


# ── scanning helpers (mirror scan_backpack's coverage) ────────────────────────

def _scan_subtree(con: sqlite3.Connection, assets_root: Path, subtree: Path) -> None:
    """Re-scan one dirty subtree and re-insert its rows. Coverage mirrors
    scan_backpack: Materials/<source>/** materials + Textures/Gobo/Other loose
    files. Other sections (e.g. Models) only get their folder mtimes recorded."""
    try:
        rel_parts = subtree.relative_to(assets_root).parts
    except ValueError:
        rel_parts = ()

    material_dirs: set[str] = set()

    if not rel_parts:
        # assets_root itself is dirty (top-level category added/removed):
        # rescan every known section.
        for entry in _scanner._scandir_entries(assets_root):
            if _scanner._entry_is_dir(entry) and not entry.name.startswith("."):
                _scan_subtree(con, assets_root, Path(entry.path))
        st = _stat_or_none(assets_root)
        if st:
            con.execute("INSERT OR REPLACE INTO folders(path, mtime, kind) "
                        "VALUES(?, ?, 'container')", (_norm(assets_root), st.st_mtime))
        return

    top = rel_parts[0]

    if top == "Materials":
        if len(rel_parts) == 1:
            # whole Materials section: iterate sources like scan_backpack
            for src in _scanner._scandir_entries(subtree):
                if _scanner._entry_is_dir(src) and not src.name.startswith("."):
                    _scan_subtree(con, assets_root, Path(src.path))
            st = _stat_or_none(subtree)
            if st:
                con.execute("INSERT OR REPLACE INTO folders(path, mtime, kind) "
                            "VALUES(?, ?, 'container')", (_norm(subtree), st.st_mtime))
            return
        source_name = rel_parts[1].lower()
        for mat_dir in _scanner._collect_material_dirs(subtree):
            mat = _scanner._scan_material_folder(mat_dir, source_name, assets_root)
            if mat and mat.maps:
                _insert_material(con, mat)
                material_dirs.add(_norm(mat.path))
    elif top in _LOOSE_SECTIONS:
        kind = _LOOSE_SECTIONS[top]
        for f in sorted(subtree.rglob("*")):
            if (f.is_file() and f.suffix.lower() not in _scanner._SKIP_EXTS
                    and ".preview" not in f.parts):
                asset = _scanner._scan_single_file(f, kind, assets_root)
                if asset:
                    _insert_loose(con, asset)
    # other sections (Models, Images, ...) are outside scan_backpack's coverage:
    # record folder mtimes only, so we don't re-walk them every refresh.

    _record_folder_tree(con, subtree, material_dirs)


# ── public API ────────────────────────────────────────────────────────────────

def build_index(backpack_root: Path, force: bool = False) -> None:
    """Create or incrementally refresh the index for *backpack_root*.

    First run (or force=True): full scan_backpack + full folder-mtime record.
    Subsequent runs: stat every known folder; only changed/new/deleted
    subtrees are re-walked. Unchanged folders are never re-entered.
    """
    backpack_root = Path(backpack_root)
    assets_root = _assets_root(backpack_root)
    con = _connect(backpack_root)
    try:
        have_rows = con.execute("SELECT 1 FROM folders LIMIT 1").fetchone()
        if force or not have_rows:
            _full_rebuild(con, assets_root)
        else:
            _incremental_refresh(con, assets_root)
        con.commit()
    finally:
        con.close()


def _full_rebuild(con: sqlite3.Connection, assets_root: Path) -> None:
    con.execute("DELETE FROM assets")
    con.execute("DELETE FROM folders")
    materials, loose = _scanner._scan_backpack_full(assets_root)
    _store_scan(con, assets_root, materials, loose)


def _store_scan(con: sqlite3.Connection, assets_root: Path,
                materials: list, loose: list) -> None:
    material_dirs = {_norm(m.path) for m in materials}
    for m in materials:
        _insert_material(con, m)
    for a in loose:
        _insert_loose(con, a)
    _record_folder_tree(con, assets_root, material_dirs)
    con.execute("INSERT OR REPLACE INTO meta_info(key, value) VALUES('built_at', ?)",
                (str(time.time()),))


def _incremental_refresh(con: sqlite3.Connection, assets_root: Path) -> None:
    rows = con.execute("SELECT path, mtime FROM folders").fetchall()
    known = {p: m for p, m in rows}

    deleted: list[str] = []
    dirty: list[str] = []
    for p, recorded in known.items():
        st = _stat_or_none(Path(p))
        if st is None:
            deleted.append(p)
        elif st.st_mtime != recorded:
            dirty.append(p)

    for p in deleted:
        _purge_prefix(con, p)

    # Collapse dirty dirs that are nested inside another dirty dir.
    dirty.sort()
    roots: list[str] = []
    for p in dirty:
        if not any(p == r or p.startswith(r + "/") for r in roots):
            roots.append(p)

    for r in roots:
        _purge_prefix(con, r)
        _scan_subtree(con, assets_root, Path(r))


def load_from_index(backpack_root: Path) -> tuple[list[ScannedMaterial], list[ScannedAsset]]:
    """Reconstruct (materials, loose_assets) from the index, with the metadata
    table overlaid so in-app tag/rating/notes edits are always current."""
    backpack_root = Path(backpack_root)
    con = _connect(backpack_root)
    try:
        meta_rows = con.execute(
            "SELECT path, tags, rating, notes FROM metadata").fetchall()
        overlay = {p: (t, r, n) for p, t, r, n in meta_rows}

        def _apply_overlay(path_key: str, meta) -> None:
            ov = overlay.get(path_key)
            if ov is not None:
                try:
                    meta.tags = json.loads(ov[0])
                except (json.JSONDecodeError, TypeError):
                    pass
                meta.rating = ov[1]
                meta.notes = ov[2]

        materials: list[ScannedMaterial] = []
        for (payload, path_key) in con.execute(
                "SELECT payload, path FROM assets WHERE kind='material'"):
            m = _mat_from_payload(payload)
            _apply_overlay(path_key, m.meta)
            maps = con.execute(
                "SELECT payload, path FROM assets WHERE parent_material = ? ORDER BY ord",
                (path_key,)).fetchall()
            for ap, apath in maps:
                a = _asset_from_payload(ap)
                _apply_overlay(apath, a.meta)
                m.maps.append(a)
            materials.append(m)

        loose: list[ScannedAsset] = []
        for (payload, path_key) in con.execute(
                "SELECT payload, path FROM assets "
                "WHERE kind != 'material' AND parent_material IS NULL"):
            a = _asset_from_payload(payload)
            _apply_overlay(path_key, a.meta)
            loose.append(a)

        return materials, loose
    finally:
        con.close()


def update_metadata(backpack_root: Path, target: Path,
                    tags: list, rating: int, notes: str) -> None:
    """Mirror a sidecar write into the index (no-op if no index exists yet)."""
    if not has_index(backpack_root):
        return
    try:
        con = _connect(backpack_root)
        try:
            con.execute(
                "INSERT OR REPLACE INTO metadata(path, tags, rating, notes, updated_at) "
                "VALUES(?, ?, ?, ?, ?)",
                (_norm(target), json.dumps(list(tags), ensure_ascii=False),
                 int(rating or 0), notes or "", time.time()),
            )
            con.commit()
        finally:
            con.close()
    except sqlite3.Error:
        log.exception("index metadata update failed for %s", target)


def scan_backpack_indexed(scan_root: Path) -> tuple[list[ScannedMaterial], list[ScannedAsset]]:
    """Index-backed equivalent of scan_backpack(scan_root).

    scan_root is the folder containing Materials/ (ASSETS under the app's
    layout). The DB lives at its BACKPACK parent. Existing index -> refresh
    incrementally and load; no index -> full scan, store, return.
    """
    scan_root = Path(scan_root)
    backpack_root = scan_root.parent if scan_root.name == "ASSETS" else scan_root

    if has_index(backpack_root):
        build_index(backpack_root)          # incremental refresh
        return load_from_index(backpack_root)

    materials, loose = _scanner._scan_backpack_full(scan_root)
    try:
        con = _connect(backpack_root)
        try:
            _store_scan(con, scan_root, materials, loose)
            con.commit()
        finally:
            con.close()
    except sqlite3.Error:
        log.exception("index build failed for %s (scan results still returned)",
                      backpack_root)
    return materials, loose
