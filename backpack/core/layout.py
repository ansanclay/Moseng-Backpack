"""Where the app keeps its own data — shared with the Rust app (`root.rs`).

The library keeps everything the app writes under ``BACKPACK/cache/``::

    BACKPACK/
      ASSETS/  Quixel/
      cache/
        JSON/<rel>/<stem>.json       sidecars (mirroring ASSETS/)
        PREVIEWS/<rel>/<stem>.jpeg   previews
        .index/library.db            scan index (safe to delete)
        .backpack_tags.json  .user_folders.json  .backpack_last_sync

An open project does the same under ``<project>/cache/`` instead of the old
``.json/`` / ``.preview/`` folders next to every file. Files outside both
keep the legacy in-folder layout.
"""

import logging
import os
from pathlib import Path
from typing import Optional

ASSETS_DIR_NAME = "ASSETS"
CACHE_DIR_NAME = "cache"
JSON_DIR_NAME = "JSON"
PREVIEWS_DIR_NAME = "PREVIEWS"
INDEX_DIR_NAME = ".index"
TAGS_FILE = ".backpack_tags.json"
USER_FOLDERS_FILE = ".user_folders.json"
LAST_SYNC_FILE = ".backpack_last_sync"
PIPELINE_FILE = "pipeline.json"
VERSIONS_DIR_NAME = "versions"

# What may live directly inside a cache/ folder.
CACHE_ENTRIES = (JSON_DIR_NAME, PREVIEWS_DIR_NAME, INDEX_DIR_NAME, TAGS_FILE,
                 USER_FOLDERS_FILE, LAST_SYNC_FILE, PIPELINE_FILE, VERSIONS_DIR_NAME)

_log = logging.getLogger(__name__)

# The open project — set by the session when a project opens / closes.
_project_root: Optional[Path] = None


def set_project_root(root: Optional[Path]) -> None:
    global _project_root
    _project_root = root


def project_root() -> Optional[Path]:
    return _project_root


def cache_dir(root: Path) -> Path:
    return root / CACHE_DIR_NAME


def json_root(root: Path) -> Path:
    return cache_dir(root) / JSON_DIR_NAME


def previews_root(root: Path) -> Path:
    return cache_dir(root) / PREVIEWS_DIR_NAME


def _rel(path: Path, base: Path) -> Optional[Path]:
    """`path` relative to `base`, case-insensitively on Windows."""
    try:
        return Path(os.path.relpath(path, base)) if _is_within(path, base) else None
    except ValueError:  # different drives
        return None


def _is_within(path: Path, base: Path) -> bool:
    p, b = os.path.normcase(str(path)), os.path.normcase(str(base)).rstrip("\\/")
    return p == b or p.startswith(b + os.sep)


def store_for(path: Path, library: Optional[Path], project: Optional[Path]):
    """(base the relative path is measured from, root whose cache/ holds the
    data) for a library or project item, else None."""
    if library is not None:
        assets = library / ASSETS_DIR_NAME
        if _is_within(path, assets):
            return assets, library
    if project is None or not _is_within(path, project):
        return None
    rel = _rel(path, project)
    if rel is not None and rel.parts and rel.parts[0].lower() == CACHE_DIR_NAME:
        return None
    return project, project


def store_rel(path: Path, library: Optional[Path]):
    """(data root, path relative to its store) using the open project, else None."""
    found = store_for(path, library, _project_root)
    if found is None:
        return None
    base, data = found
    rel = _rel(path, base)
    if rel is None:
        return None
    if str(rel) == ".":
        rel = Path()
    return data, rel


def is_app_cache_dir(d: Path) -> bool:
    """A cache/ folder holding nothing but the app's data (hidden in trees)."""
    if d.name.lower() != CACHE_DIR_NAME:
        return False
    try:
        names = [e.name.lower() for e in d.iterdir()]
    except OSError:
        return False
    allowed = {e.lower() for e in CACHE_ENTRIES}
    return all(n in allowed for n in names)


def migrate_library_layout(root: Path) -> list[str]:
    """Move a library laid out the old way (BACKPACK/JSON, BACKPACK/PREVIEWS,
    BACKPACK/.backpack_tags.json, …) into BACKPACK/cache/ — renames only;
    anything already in cache/ is left alone. The old scan index is deleted
    (its rows point at the old preview paths; it is rebuilt on the next
    scan). Returns what was moved."""
    import shutil
    moved: list[str] = []
    legacy = [root / n for n in (JSON_DIR_NAME, PREVIEWS_DIR_NAME, TAGS_FILE,
                                 USER_FOLDERS_FILE, LAST_SYNC_FILE)]
    legacy = [p for p in legacy if p.exists()]
    old_index = root / INDEX_DIR_NAME
    if not legacy and not old_index.exists():
        return moved
    cache = cache_dir(root)
    try:
        cache.mkdir(parents=True, exist_ok=True)
    except OSError:
        return moved
    for src in legacy:
        dst = cache / src.name
        if dst.exists():
            _log.warning("layout migration: %s already exists, %s left in place", dst, src)
            continue
        try:
            src.rename(dst)
            moved.append(src.name)
        except OSError as exc:
            _log.warning("layout migration: moving %s failed: %s", src, exc)
    if old_index.exists():
        shutil.rmtree(old_index, ignore_errors=True)
        if not old_index.exists():
            moved.append(INDEX_DIR_NAME)
    # Tag heads record their preview relative to the library root.
    if PREVIEWS_DIR_NAME in moved:
        tags = cache / TAGS_FILE
        try:
            text = tags.read_text(encoding="utf-8")
            old = '"head_preview": "%s/' % PREVIEWS_DIR_NAME
            new = '"head_preview": "%s/%s/' % (CACHE_DIR_NAME, PREVIEWS_DIR_NAME)
            if old in text:
                tags.write_text(text.replace(old, new), encoding="utf-8")
        except OSError:
            pass
    return moved
