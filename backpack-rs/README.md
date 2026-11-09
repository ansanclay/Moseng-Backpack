# Moseng Backpack — Rust edition (`backpack-rs`)

**EN** | [한국어](#한국어)

A Rust rebuild of Moseng Backpack, restructured around one idea: **the
Explorer is the host, and every other panel is an extension plugged into it.**
It reads and writes exactly the same library files as the Python app, so both
can be used on the same `BACKPACK` drive.

> Status: phase 1 on branch `rust-rewrite`. The Python app stays the reference
> until the Rust app reaches feature parity (see [Not ported yet](#not-ported-yet)).

---

## Build & run

Requirements: Rust stable (rustup; edition 2024, tested with 1.99) and, on
Windows, the MSVC build tools.

```bash
cargo run --release -p backpack-app        # the app
cargo test -p backpack-core                # unit tests + the 31-case regression harness
cargo clippy --workspace --all-targets     # lints (kept at zero warnings)
```

The app opens the library from the drive set in Settings (`DRIVE:\BACKPACK`),
restores the last folder and project, and remembers the panel layout.

## What's in the workspace

| Path | What it is |
|---|---|
| `crates/backpack-core` | Headless library layer — a data-compatible port of `backpack/core`: scanner, PBR map detection, JSON sidecars, preview cache, SQLite index, geometry-cache probes, tag registry, settings, folder trees, filtering, import. No UI code. |
| `crates/backpack-app` | The desktop app (egui / eframe + egui_dock). |
| `tools/xcheck_scan.py` | Scans one library with both cores and diffs every field. |
| `tools/xcheck_sync.py` | Runs Refresh (sidecars → previews → cleanup) with both cores on twin libraries and diffs the results byte-for-byte. |

## Architecture: an Explorer host with extensions

```
            ┌────────────── Host (shared state & services) ──────────────┐
            │ library/project trees · open folder · scan results         │
            │ filter/search/sort · selection · tags · thumbnails · jobs   │
            └───────▲───────────────────────▲──────────────────▲──────────┘
                    │ read / write           │                  │
   ┌────────────────┴───┐   events   ┌───────┴──────┐   ┌───────┴──────┐
   │ Explorer (center,  │◀──────────▶│  Library     │   │  Inspector   │  …
   │ always present)    │            │  Projects    │   │  Importer    │
   └────────────────────┘            │  Filter      │   │              │
                                     └──────────────┘   └──────────────┘
```

* **Host** (`host.rs`) owns everything shared: the trees, the open folder and
  its scan results, the filtered view, selection, tag registry, the async
  thumbnail cache and background jobs (Refresh, Import).
* **Explorer** (`explorer.rs`) shows the open folder as a virtualised grid or
  list; materials expand in place to show their maps.
* **Extensions** (`ext/*.rs`) are dock tabs. They read/write the host and
  react to **events** (`event.rs`): `FolderOpened`, `ScanFinished`,
  `ViewChanged`, `SelectionChanged`, `MetadataEdited`, `ImportRequested`,
  `LibraryChanged`, … Panels never call each other directly.

### Adding an extension

1. Implement the trait in a new file under `src/ext/`:

   ```rust
   pub trait Extension {
       fn id(&self) -> &'static str;                     // stable: layout + View menu
       fn title(&self, host: &Host) -> String;            // tab title
       fn default_slot(&self) -> Slot;                    // Left / LeftBottom / Right
       fn ui(&mut self, ui: &mut egui::Ui, host: &mut Host);
       fn on_event(&mut self, event: &Event, host: &mut Host) {}
   }
   ```

2. Add it to `extension::builtin()`. That's all — it gets a tab in the default
   layout, an entry in the **View** menu, and every event.

Built-in extensions: **Library** (BACKPACK folder tree, user sub-folders),
**Projects** (open / scaffold a project from the template), **Filter** (tag
chips with a virtual *Favorites* tag, resolution chips, complete-PBR-sets
switch), **Inspector** (preview, file facts, geometry-cache info, map list,
favorite / rating / tags / notes editing), **Importer** (drop files anywhere,
detected type and PBR groups, destination folder).

## Data compatibility with the Python app

Shared files — same paths, same format:

* `~/.moseng_backpack/settings.json` (unknown keys are preserved)
* `BACKPACK/JSON/**/<stem>.json` sidecars (legacy `.json/` sidecars are migrated on read)
* `BACKPACK/PREVIEWS/**/<stem>.jpeg` previews (512 px, JPEG q85)
* `BACKPACK/.backpack_tags.json`, `.user_folders.json`, `.backpack_last_sync`
* `BACKPACK/.index/library.db` (same schema and payloads)

How this was verified:

* the Python regression harness ported test-for-test → **31/31 pass**;
* `xcheck_scan.py` on a real 22k-file library → **1,610 materials, 9,805 maps,
  1,570 loose files identical field for field**, plus a synthetic library of
  edge cases (unicode, mixed case, Quixel resolution folders, hidden dirs…);
* `xcheck_sync.py` → **sidecars byte-identical**, same preview files, same counts;
* `settings.json` written by the Rust app is byte-identical to what Python writes.

Speed: scanning that whole library is ≈ 3× faster than Python (0.6 s vs 1.7 s);
on the harness benchmark (800 materials) the first index build is 3.8× faster
and the incremental refresh 1.7×.

## Intentional differences from the Python app

1. **Importer target** — files go to the folder you choose (default: the
   Explorer's open folder). Python copied into `BACKPACK/Materials|Textures|Gobo|Other`,
   which lie outside `ASSETS/` and never appeared in the folder tree.
2. **Previews on first view** — library images without a preview get one when
   first shown (Python only made them on Refresh). Project folders are left
   untouched, except HDR/EXR/geometry caches, as in Python.
3. **16-bit PNG/TIFF previews** work (Python's JPEG save failed on them).
4. **Refresh keeps geometry-cache previews** — Python's orphan cleanup deleted
   `.bgeo.sc`/`.vdb` previews every time because those aren't image types.
5. Scans, previews and stats run in parallel; output order is unchanged.
6. Recursive walks stop at depth 64 (guards against junction/symlink cycles);
   junctions are not descended by `rglob`/`os.walk`-style walks.

Kept for parity on purpose: the scanner's folder heuristics, including a quirk
where a container is mistaken for a material when a child folder name happens
to contain a PBR keyword (e.g. `rock_vdgbbcxa` contains "bc" → albedo), which
hides that container's materials. Changing it would change what both apps show.

## Not ported yet

Synapse graph, Collections, Quick-Open, the Houdini bridge (TCP 29700),
custom title bar & themes, resolution downscale tools, the filesystem watcher
(auto-reload), splash screen, multiple Explorer instances with panel wiring,
"Reset metadata".

---

## 한국어

Moseng Backpack을 Rust로 다시 만든 버전입니다. **Explorer가 호스트이고,
나머지 패널(Library·Projects·Filter·Inspector·Importer)은 모두 Explorer에
붙는 익스텐션**이라는 구조로 재구성했습니다. Python 앱과 같은 라이브러리
파일(설정·사이드카·프리뷰·태그·인덱스)을 그대로 읽고 쓰므로 두 앱을 같은
`BACKPACK` 드라이브에서 함께 쓸 수 있습니다.

* 실행: `cargo run --release -p backpack-app` · 테스트: `cargo test -p backpack-core`
* 익스텐션 추가: `src/ext/`에 `Extension` 트레이트를 구현하고 `extension::builtin()`에 등록하면
  기본 레이아웃 탭·View 메뉴·이벤트 수신이 자동으로 붙습니다.
* 검증: Python 회귀 하네스 31개 전부 통과, 실제 라이브러리(파일 22,479개) 스캔 결과가 Python과
  필드 단위로 동일, Refresh 결과 사이드카가 바이트 단위로 동일.
* Python과 의도적으로 다른 점과 아직 이식하지 않은 기능은 위 영문 섹션에 정리되어 있습니다.
