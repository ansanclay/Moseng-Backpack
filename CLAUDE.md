# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## Running the app

```bash
pip install -r requirements.txt
python main.py
```

Settings are stored in `~/.moseng_backpack/settings.json` (drive letter, accent color, window size, last folder).

## Architecture

Moseng Backpack is a PySide6 desktop app for browsing a structured asset library on a designated drive (`DRIVE:/BACKPACK/`).

### Data flow

1. **`FolderNode` tree** (`core/folder_model.py`) — describes the BACKPACK folder structure. Each node has a `scan_mode` that controls how its directory is interpreted. Modes: `"materials"`, `"model_folder"`, `"texture"`, `"gobo"`, `"hdri"`, `"model"` (loose files), `"none"` (category container).

2. **Scanner** (`core/scanner.py`) — reads the filesystem and returns `ScannedMaterial` and `ScannedAsset` objects. The main entry point per-navigation is `scan_folder_recursive(node, backpack_root)` → `scan_folder_node()`. `scan_backpack()` handles the full-tree case.
   - `"materials"` / `"model_folder"` modes: use `_collect_material_dirs()` / `_collect_model_asset_dirs()` which recursively walk any depth, skipping SOURCE_* containers, and return only leaf asset folders.
   - `_is_material_dir()` / `_is_model_asset_dir()` — the heuristics that decide whether a folder is a leaf or container. Key rule for models: a direct `.fbx`/`.obj`/etc. file is always definitive regardless of subdirectories.

3. **`MainWindow`** (`ui/main_window.py`) — runs a `_ScanWorker` background thread on folder navigation, receives `(materials, assets)`, applies filters, passes to `AssetBrowser.display_items()`.

4. **`AssetBrowser`** (`ui/asset_browser.py`) — `QListView` in IconMode. Calls `_rebuild_model()` to populate a flat `QStandardItemModel`. Materials can expand in-place to show child map items (spacer items pad children to row boundaries). Immediately pre-fetches thumbnails for the first visible page via `delegate.prefetch()`.

5. **`ThumbnailDelegate`** (`ui/delegates/thumbnail_delegate.py`) — custom paint-only delegate. `paintEvent` never does I/O. All decoding is on a `QThreadPool` (up to `min(8, idealThreadCount())` threads). Jobs use an ever-increasing priority so the most recently visible item always runs first. Results come back as `QImage` → converted to `QPixmap` on the main thread → stored in `QPixmapCache`.

### Metadata system

Everything the app writes lives under a `cache/` folder (`core/layout.py`, Rust `root.rs`): library sidecars at `BACKPACK/cache/JSON/<rel-from-ASSETS>/<stem>.json` (`AssetMeta`; a material folder's is `<rel>/<folder_name>.json`, `MaterialMeta`), previews at `BACKPACK/cache/PREVIEWS/…`, plus `cache/.index/`, `cache/.backpack_tags.json`, `cache/.user_folders.json`, `cache/.backpack_last_sync`. Items of the open project use `<project>/cache/JSON|PREVIEWS/<rel-from-project>/…` the same way (`layout.set_project_root()`). Anything else falls back to the legacy in-folder `<parent>/.json/<stem>_backpack.json`, which is auto-migrated on first read. A library in the old layout (`BACKPACK/JSON`, `BACKPACK/PREVIEWS`, …) is moved into `cache/` by `migrate_library_layout()` when either app opens it. Write/read via `core/metadata.py`.

### Scan index

`core/index.py` — SQLite cache (`BACKPACK/cache/.index/library.db`, stdlib `sqlite3`) that makes repeat full-tree scans near-instant. `scan_backpack()` uses it automatically: first run does a full scan and stores it; later runs `os.stat` every recorded folder and re-walk only subtrees whose directory mtime changed (unchanged folders are never re-entered). Metadata writes in `core/metadata.py` mirror into the index's `metadata` table so tag/rating/notes edits stay current without re-reading sidecars. **The sidecars remain the source of truth — deleting `BACKPACK/cache/.index/` is always safe** (rebuilt on next scan). Limitation: in-place file edits inside an unchanged folder aren't detected by the incremental pass; `build_index(root, force=True)` does a full rebuild. Note: per-navigation scans (`scan_folder_recursive`) do not use the index.

### Preview cache

`core/preview.py` generates 512×512 JPEG thumbnails at `<source_folder>/.preview/<stem>_preview.jpg` using Pillow (EXR/HDR via imageio + Reinhard tone-mapping). `sync_previews()` / `clean_orphaned_previews()` are triggered by the Refresh button. Thumbnail loading is fast only when preview files exist; falling back to full-size originals is slow.

### PBR map detection

`core/map_detector.py` — the authoritative PBR keyword detector. `detect_sub_type(stem)` splits on `[_\-\s]+`, checks parts last→first, single-letter codes (`D`, `N`, `R`, `M`, `H`) only match as the final part. Resolution/variant/LOD suffixes (`_4K`, `_VAR1`, `_LOD0`) are stripped first. `group_into_materials()` groups flat file lists into `{base_name: {sub_type: Path}}` dicts.

`constants.py` has a legacy `SUB_TYPE_PATTERNS` list (regex-based) used as fallback in `scanner._detect_sub_type()`.

### Folder structure on disk

```
DRIVE:/BACKPACK/
  Materials/
    <SOURCE>/          ← container, any depth
      <MaterialName>/  ← leaf: direct images → ScannedMaterial
  Models/
    3D_Assets/
      <SOURCE>/
        <AssetName>/   ← leaf: direct .fbx/.obj/etc. → ScannedMaterial (model_folder)
    Foliages/
  Images/
    Textures/  Photos/  Gobos/  HDRI/   ← loose file scans
  Quixel/Downloaded/{surface,3d,3dplant,atlas,brush,smartmaterial}/
```

Hidden dirs: `.preview/` (thumbnail cache), `.json/` (metadata sidecars), `.thumbs/`, `__MACOSX` — all skipped during scanning (`_SCAN_SKIP_DIRS`).

### Key design constraints

- `paintEvent` must never do disk I/O — decode only via `QThreadPool`.
- `ScannedMaterial` is reused for both PBR texture sets and 3D asset folders (`model_folder` mode). Maps list contains `ScannedAsset` entries with `asset_type="model"` (for mesh files) or `asset_type="texture"` (for bundled textures).
- The `sync_json_files()` / `sync_previews()` functions mirror the folder-walking logic of the scanner exactly — when adding a new scan mode, update all three.
- Tag colors are deterministic from the tag name (`constants.tag_color_for_name()`), not random.

## Rust port (`backpack-rs/`)

Cargo workspace (egui/eframe + egui_dock), developed on branch `rust-rewrite`; the Python app is the reference until parity. Details in `backpack-rs/README.md`.

```bash
cd backpack-rs
cargo run --release -p backpack-app
cargo test -p backpack-core                          # incl. tests/harness.rs = port of tests/test_harness.py
cargo test -p backpack-core --test harness <name>    # single test
python tools/xcheck_scan.py [D:/BACKPACK]            # Python vs Rust scan diff (synthetic or a real library)
python tools/xcheck_sync.py                          # Python vs Rust Refresh diff (sidecars byte-for-byte)
python tools/xcheck_graph.py [D:/BACKPACK [folder]]  # Python SynapseView vs Rust graph (nodes/edges/caps)
python tools/xcheck_downscale.py                     # Python vs Rust "copy as half resolution"
```

- `crates/backpack-core` must stay data-compatible with `backpack/core`: same paths, sidecar bytes (`pyjson.rs` reproduces `json.dumps(indent=2)` + CRLF text mode), index schema, and scan results (`pyfs.rs` reproduces `pathlib`/`normcase` ordering). Any scanner change must keep both xcheck scripts at IDENTICAL, or be a deliberate, documented difference (README "Intentional differences").
- `crates/backpack-app`: `Host` (shared state: one `Pane` per Explorer instance, wiring edges, filter states) + `Extension` trait panels (Explorer included) created by kind in `extension::create()`. Every kind can have several instances keyed `kind` / `kind#n`; data flows along wires (`wiring.rs` `LINKS`, edited in the Tab overlay `node_overlay.rs`), so a panel finds its Explorer with `host.explorer_for(me)` / `host.pane_for(me)`. Panels communicate only through `Host` and `Event`s (Explorer events carry the instance key). The title bar's Assets / Project switch is `host.mode` (+ `host.project_files`): in Project mode the first Library tab draws the `projects` instance and the first Explorer tab the `pipeline` instance (`app.rs` `drawn`); opening a folder in the first Explorer sets the mode (`Host::open_location`).
- UI (redesign on branch `rust-ui-redesign`): colours come only from `theme::Palette` tokens (derived from page / text / primary; `ThemeMode::Default` = built-in trio, `Custom` = the settings' three colours — the mode lives in eframe storage, never in `settings.json`), and panels are built from the `widgets.rs` kit (`list_row`, `section`, `segmented`, `button`, `badge`, `text_field`, `menu` / `menu_item`, `modal`, `empty_state`, …) with line icons from `icons.rs`. Motion uses `widgets::fade` (0.12 s feedback) and `widgets::appear` / `theme::BASE` (0.18 s entrances). A popup has no width of its own: call `widgets::menu(ui, width)` before adding rows.
- Project pipeline (Rust-only, branch `rust-pipeline`): `backpack-core/src/pipeline/` reads a project by folder roles from `<project>/cache/pipeline.json` (`config.rs`; guessed when absent) — shots/assets, scene version groups and notes in `cache/versions/` (`scenes.rs`), products/media as versioned frame sequences (`outputs.rs`), name parsing (`names.rs`); `pipeline::scan` walks once and runs off the UI thread via `host.pipe`. `cargo run --release -p backpack-core --example pipeline_scan -- <project>` prints what a project contains. Houdini protocol 2 (ping with the open scene, save_scene, open_scene, import_cache, Solaris context) is in `backpack-core/src/houdini.rs` + `backpack-app/src/hou.rs` (shared link, follow-ups in `Host::finish_houdini`); the Houdini side is the separate repo `D:\GIT\Moseng_Hassan` (plugin Moseng's Hassan, package `hassan_hou`) (`pipeline_ops.py`). The same protocol on port 29701 is Moseng's Hassan for Blender (its own repo `ansanclay/Hassan-Blender`, checked out next to this one; the repo root is a Blender 4.2+ extension; `host.blend`, `hou::Dcc`); the Drop panel (`ext/houdini.rs`, kind still `houdini` so saved layouts keep it) switches between the two; its test is `blender -b --factory-startup --python tests/test_hassan_blender.py` in that repo.
- Deadline Telegram bot: `backpack-core/src/deadline.rs` (deadlinecommand answers → frames left / estimates; the messages are word for word those of Hassan's `tools/deadline_telegram.py`, keep the two in sync) + `backpack-app/src/deadline_bot.rs` (one background thread for the app's lifetime, `host.bot`, started in `BackpackApp::new` so tests never start it; *Settings → Deadline*). Its settings are `~/.moseng_hassan/telegram.json`, shared with the script; `BACKPACK_TELEGRAM_API` points it at a stand-in server.
- Drawing never does disk I/O — thumbnails decode on worker threads (`thumbs.rs`).
- `target/` is gitignored (several GB).
