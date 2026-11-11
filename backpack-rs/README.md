# Moseng Backpack — Rust edition (`backpack-rs`)

**EN** | [한국어](#한국어)

A Rust rebuild of Moseng Backpack, restructured around one idea: **the
Explorer is the host, and every other panel is an extension plugged into it.**
It reads and writes exactly the same library files as the Python app, so both
can be used on the same `BACKPACK` drive.

> Status: on branch `rust-rewrite`. The Python app stays the reference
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
| `crates/backpack-core` | Headless library layer — a data-compatible port of `backpack/core`: scanner, PBR map detection, JSON sidecars, preview cache, SQLite index, geometry-cache probes, tag registry, settings, folder trees, filtering, import, resolution downscale, the Synapse graph model and the Houdini bridge protocol. No UI code. |
| `crates/backpack-app` | The desktop app (egui / eframe + egui_dock). |
| `tools/xcheck_scan.py` | Scans one library with both cores and diffs every field. |
| `tools/xcheck_sync.py` | Runs Refresh (sidecars → previews → cleanup) with both cores on twin libraries and diffs the results byte-for-byte. |
| `tools/xcheck_graph.py` | Builds the Synapse graph with the Python `SynapseView` (headless Qt) and the Rust port and diffs nodes, edges and caps. |
| `tools/xcheck_downscale.py` | Runs "copy as half resolution" with both cores on twin folders and diffs the files created and their pixel sizes. |

## Architecture: an Explorer host with extensions

```
            ┌────────────── Host (shared state & services) ──────────────┐
            │ trees · Explorer panes (folder, scan, view, selection)     │
            │ wiring · filter states · tags · thumbnails · jobs · tray    │
            └───────▲───────────────────────▲──────────────────▲──────────┘
                    │ read / write           │                  │
   ┌────────────────┴───┐   events   ┌───────┴──────┐   ┌───────┴──────┐
   │ Explorer (center,  │◀──────────▶│  Library     │   │  Inspector   │
   │ always present)    │            │  Projects    │   │  Importer    │
   └────────────────────┘            │  Filter      │   │  Houdini     │
     Synapse · Collection (below)    └──────────────┘   └──────────────┘
```

* **Host** (`host.rs`) owns everything shared: the trees, one **pane** per
  Explorer instance (its folder, scan results, filtered view, search/sort and
  selection), the **wiring** between panel instances, each Filter's state,
  the tag registry, the Collection tray, the async thumbnail cache and
  background jobs (Refresh, Import, …).
* **Explorer** (`explorer.rs`) shows its folder as a virtualised grid or
  list; materials expand in place to show their maps. The first Explorer is
  the dock's centre and can't be closed.
* **Extensions** (`ext/*.rs`) are dock tabs. They read/write the host and
  react to **events** (`event.rs`): `FolderOpened(explorer)`,
  `ScanFinished(explorer)`, `SelectionChanged(explorer)`, `MetadataEdited`,
  `WiringChanged`, … Panels never call each other directly.

### Panel instances and wiring

Every panel kind can be opened more than once — the **+** at the end of each
tab bar, or **View → New panel**. The first instance of a kind has the kind as
its key (`inspector`), duplicates are `inspector#2`, … and show as
"Inspector 2". As in the Python app, data flows along **wires** between
instances (`wiring.rs`):

| From | Into | Port | Meaning |
|---|---|---|---|
| Library, Projects | Explorer | `address` | which folder the Explorer shows |
| Filter | Explorer | `filter` | tag / resolution / complete-set filter |
| Explorer | Inspector, 3D View, Houdini | `select` | the selection they follow |
| Explorer | Synapse | `items` | what the graph shows |
| Explorer | Collection | `collect` | what *Add Selection* takes |
| Explorer | Importer | `target` | the default destination |

The first instances are wired together, so one of each works out of the box;
duplicates start unwired and independent. Press **Tab** (or View → Panel
wiring…) to see the panels as nodes over the live layout: left-drag from a
panel's output (bottom of its tab) to another's input (top) to connect — the
wire snaps to ports nearby — right-drag across wires to cut them, or
right-click one. Tab / Esc closes. Panels, layout and wiring are restored on
the next launch when *Keep panels after close* is on; closing a duplicate's
tab discards it.

### Adding an extension

1. Implement the trait in a new file under `src/ext/`:

   ```rust
   pub trait Extension {
       fn kind(&self) -> &'static str;                    // stable: layout, View menu, instance keys
       fn title(&self, host: &Host, me: &str) -> String;  // tab title
       fn default_slot(&self) -> Slot;                    // Center / Left / LeftBottom / Right / RightBottom / Bottom
       fn ui(&mut self, ui: &mut egui::Ui, host: &mut Host, me: &str);
       fn on_event(&mut self, event: &Event, host: &mut Host, me: &str) {}
   }
   ```

   `me` is the instance key; `host.explorer_for(me)` / `host.pane_for(me)`
   give the Explorer wired into it.

2. Add it to `extension::create()` and `KINDS` (and, if it takes input,
   a row to `wiring::LINKS`). That's all — it gets a tab in the default layout
   (and is added to existing saved layouts the first time it appears), View
   menu entries, the **+** popup, and every event.

Built-in extensions:

* **Library** — the BACKPACK folder tree, user sub-folders.
* **Projects** — open / scaffold a project from the template.
* **Filter** — tag chips with a virtual *Favorites* tag, resolution chips,
  complete-PBR-sets switch. Hovering a tag shows its head image; right-click
  → *Delete tag…* removes it from the open folder's items and the registry.
* **Inspector** — preview, file facts, geometry-cache info, map list,
  favorite / rating / tags / notes editing; *Copy as 2K (4K → 2K)*-style
  half-resolution copies of a material; right-click a tag → *Set as tag
  head*; *3D View* opens the material in the 3D viewer.
* **3D View** — the selected material on a lit sphere (albedo + normal map,
  key/fill lights, specular highlight); drag to orbit, scroll to zoom.
* **Importer** — drop files anywhere on the window, or on the app's icon
  (see below); detected type and PBR groups, destination folder.
* **Synapse** — force-directed graph of the open folder: items link to their
  folders (structure) and to tag hubs (relationships), coloured by type
  (caches pink, `*backup*` folders grey, …). Hover spotlights links; click an
  item to select it, double-click to open it; double-click a folder to open
  it in the Explorer. "Show all connections" lifts the 140-item cap to 300.
* **Collection** — a session tray: right-click → *Add to Collection* (or
  *Add Selection*) gathers items from any folder; never touches the disk.
* **Houdini** — sends the selected material (full RS material network) or
  texture (node in the active RS Material Builder) to *Backpack for Houdini*
  on TCP 29700; connection status is polled every 3 s.

The shell adds **Quick-Open** (Ctrl+K or View → Go to folder…): type part of
a folder's path to jump there — substring matches first, then fuzzy ones —
in the Explorer you used last.

A **loading screen** (Python's splash: icon, title, the current step and an
accent progress strip) covers the window while the library loads, then fades.

**Dropping files on the app's icon imports them.** Files dropped on the
executable, a shortcut or a pinned taskbar button start the program with
those paths; if Backpack is already running, that second launch hands the
paths to the open window (loopback port 29711) and exits, so they appear in
its Importer and the window comes to the front. On Windows 11, dragging
files onto the *running* app's taskbar button raises the window after a
moment — drop them on it. Nothing is copied until *Import* is pressed.

**Delete** (the Delete key or the Explorer's context menu, after a
confirmation) moves the selected items and their sidecars to the Recycle Bin.

Open folders **reload by themselves** when files are added, removed or
renamed in it (700 ms after the last change, like Python's watcher); the
app's own sidecar / preview writes never trigger it.

**Settings** has the Python dialog's tabs: *General* (drive, Quixel, keep
panels), *Project* (active project, new-project template), *Appearance*
(primary / secondary / background colours, font family and size) and
*Advanced* (*Reset Metadata…* — deletes every sidecar under `BACKPACK/JSON`
after confirmation — and *Debug mode*, which logs to the console and
`~/.moseng_backpack/debug.log`).

## Look

The app wears the Python app's design (`theme.rs`, `widgets.rs`):

* **Colours** — the same three settings drive the same tokens as
  `backpack/ui/theme.py` (`$primary`, `$primary_bg`, `$text_mid`,
  `$surface_high`, `$border`, …), and `style.qss`'s rules are mapped onto
  egui: 6 px buttons with a translucent cream fill, cream-tinted inputs,
  `$surface_high` menus and tooltips with 8 px corners, 3 px scroll bars.
* **Window** — frameless, with Python's 34 px title bar: icon, *Moseng
  Backpack*, the **Window** menu, **Settings**, the open folder's path
  (click to copy) and 44 px minimise / maximise / close buttons (close turns
  red). Drag the bar to move, double-click to maximise, drag the edges to
  resize. The status bar is the 10 px mono line with the 3 px sync strip.
* **Dock** — slim tabs in `$text_low`; the active tab in `$primary_bg`, the
  focused one in `$surface_focus`; the ✕ shows on hover; `$border`
  separators that light up in the accent colour.
* **Panels** — the folder tree's rounded selection bar (accent fill,
  background-coloured text), `ASSETS` / `PROJECT` headers with **+ Import** /
  **+ New**, the Explorer toolbar (`N items`, search, Name/Size, ⊞ ☰ ≣,
  Latest, ↻), cards with the delegate's 10 px corners, cover-cropped images,
  mono file names, resolution badges, the amber "!" for incomplete sets and
  tag dots (Ctrl + wheel resizes them, ≣ toggles compact cards), the
  Filter's RESOLUTION / TAGS lists, the Inspector's section titles and tag
  pills, Quick-Open's accent-framed palette.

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
* `xcheck_graph.py` → Synapse graphs **identical node for node and edge for
  edge**, including the caps (140 / 300 of 3,180 items, 300 folders) on the
  real library;
* Houdini payloads for the same material are identical (key order included),
  checked against a mock *Backpack for Houdini* server;
* `xcheck_downscale.py` → the same files are created with the same pixel
  sizes (TGA written as PNG, previews / untagged / too-small files skipped);
* setting a tag head writes a registry byte-identical to Python's `set_tag_head`;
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
7. **Synapse folder navigation** — double-clicking a folder that isn't a
   library tree node (e.g. `SOURCE_Texturescom`) opens that folder, scanned
   like its nearest tree ancestor; Python fell back to the library root.
   Clicking an item node also selects it (Python only supported double-click).
8. **Houdini sends run in the background** — Python sent on the UI thread and
   could freeze it for up to the 4 s timeout.
9. The Collection is added to from the Explorer's context menu as well as
   from its own *Add Selection* button.
10. **3D View** ray-casts the sphere on the CPU instead of drawing an OpenGL
    mesh (same lights and shading; exact sphere, no GPU dependency) and reads
    maps at ≤ 1024 px; Python uploaded the full-resolution maps.
11. **Tag heads are shown** — hovering a tag in the Filter shows its head
    image. Python stored heads but never displayed them.
12. **Quick-Open** also lists the open project's folders, not only the library's.
13. Job results (Refresh, Import, downscale, tag edits) appear in the status
    bar for a few seconds instead of in message boxes.
14. **Auto-reload watches the open folder recursively** (changes at any
    depth); Python watched the folder and its direct sub-folders only.
    Changes under `JSON/`, `PREVIEWS/` and hidden entries are ignored.
15. **Reset Metadata** runs in the background; the drive list marks drives
    that have a `BACKPACK` folder with "(DB)" (Python looked for a legacy
    `DATABASE` folder). Debug mode logs DEBUG lines from the app's own code
    only — the GPU/window stack would otherwise log every frame. The unused
    Python settings *debug overlay colour / line thickness* are kept in
    `settings.json` but not shown.
16. **Wiring covers the Rust-only panels** too (3D View and Houdini follow an
    Explorer's selection, the Importer its folder). Layout, instances and
    wiring live in the app's own state file; the Python layout keys in
    `settings.json` (`dock_state`, `panel_objects`, `node_edges` — QtAds data)
    are left untouched for the Python app.
17. **Navigation follows the wiring**: each Explorer has its own breadcrumb;
    breadcrumbs and Synapse folder double-clicks go through that Explorer's
    address source (Python routed its single address bar and Synapse through
    the first Assets panel). Quick-Open and keyboard shortcuts act on the
    Explorer used last. A metadata edit updates every Explorer showing the item.
18. Closing a duplicate panel discards it (Python hid it and kept it in the
    saved layout); first instances come back from the View menu.
19. The loading screen is drawn inside the main window (Python opened a
    separate splash window first) and waits up to 3 s for the first folder
    scan before fading out.
20. **Font** — Python's stylesheet sets every widget to DM Sans → Inter →
    Segoe UI at 12 px, which in practice overrides *Settings → Font*. Here
    the default family ("Segoe UI") means that same stack, any other family
    is used as chosen, and the size scales the 12 px base (10 pt = 12 px).
    File names and paths use DM Mono → JetBrains Mono → Consolas (Python
    asked for DM Mono and got Qt's fallback where it isn't installed).
21. Each Explorer keeps a slim breadcrumb row (needed with several
    Explorers); the title bar shows the path of the Explorer used last.
    Resolution rows other than 8K / 4K / 2K / 1K (e.g. 512) are listed after
    them — Python showed only those four. The tab ✕ appears when the pointer
    is on it (Python faded it in when the tab was hovered).
22. **Delete goes to the Recycle Bin**, with the item's sidecar, so it can be
    undone; Python removed the files for good (and left a material's
    sidecar behind). The app runs as a **single instance**: a second launch
    with files hands them over instead of opening another window (Python
    ignored launch arguments).

Kept for parity on purpose: the scanner's folder heuristics, including a quirk
where a container is mistaken for a material when a child folder name happens
to contain a PBR keyword (e.g. `rock_vdgbbcxa` contains "bc" → albedo), which
hides that container's materials. Changing it would change what both apps show.

## Not ported yet

* Motion details: card entrance animation, smooth wheel scrolling, the tab
  hover nudge, magnetic splitter snapping and the fading drop indicators.

---

## 한국어

Moseng Backpack을 Rust로 다시 만든 버전입니다. **Explorer가 호스트이고,
나머지 패널(Library·Projects·Filter·Inspector·Importer·Synapse·Collection·Houdini)은
모두 Explorer에 붙는 익스텐션**이라는 구조로 재구성했습니다. Python 앱과 같은 라이브러리
파일(설정·사이드카·프리뷰·태그·인덱스)을 그대로 읽고 쓰므로 두 앱을 같은
`BACKPACK` 드라이브에서 함께 쓸 수 있습니다.

* 실행: `cargo run --release -p backpack-app` · 테스트: `cargo test -p backpack-core`
* 익스텐션 추가: `src/ext/`에 `Extension` 트레이트를 구현하고 `extension::builtin()`에 등록하면
  기본 레이아웃 탭·View 메뉴·이벤트 수신이 자동으로 붙습니다.
* 검증: Python 회귀 하네스 31개 전부 통과, 실제 라이브러리(파일 22,479개) 스캔 결과가 Python과
  필드 단위로 동일, Refresh 결과 사이드카가 바이트 단위로 동일, Synapse 그래프가 노드·엣지 단위로 동일,
  Houdini 전송 페이로드가 동일, 해상도 다운스케일 결과(파일·픽셀 크기)가 동일, 태그 대표 이미지 기록이 동일.
* Ctrl+K로 폴더 바로가기(Quick-Open), 3D View 패널에서 머티리얼을 구체로 확인할 수 있습니다.
* 모든 패널은 여러 개 열 수 있습니다(탭 바의 **+** 또는 View → New panel). **Tab** 키를 누르면 패널이
  노드로 표시되고, 출력 포트(탭 아래)에서 입력 포트(탭 위)로 드래그해 연결하거나 오른쪽 드래그로 끊어
  어떤 Library/Filter가 어떤 Explorer를, 어떤 Explorer가 어떤 Inspector·Synapse 등을 구동할지 정합니다.
* 시작 시 Python과 같은 로딩 화면(아이콘·단계 설명·진행 막대)이 표시됩니다.
* 디자인도 Python 앱과 같습니다: 같은 색 토큰과 스타일시트 규칙, 프레임 없는 창과 34px 타이틀바
  (Window 메뉴·Settings·경로·창 버튼), 탭·폴더 트리·Explorer 툴바와 카드·필터 목록·Inspector·
  Quick-Open 모양. 아직 옮기지 않은 것: 일부 애니메이션 효과.
* 파일을 앱 아이콘(실행 파일·바로가기·작업표시줄 고정 아이콘)에 끌어다 놓으면 임포터로 들어옵니다.
  앱이 이미 실행 중이면 새 창을 띄우지 않고 열려 있는 창으로 넘깁니다. Windows 11에서는 실행 중인 앱의
  작업표시줄 버튼 위로 끌고 가면 창이 앞으로 나오므로 그 창에 놓으면 됩니다.
* Explorer에서 Delete 키 또는 우클릭 → Delete로 선택 항목을 휴지통으로 보냅니다(확인 후, 사이드카 포함).
* 열린 폴더의 파일이 바뀌면 0.7초 뒤 자동으로 다시 읽습니다. 설정 창은 Python과 같은 4개 탭
  (General·Project·Appearance·Advanced)이며, Advanced 탭의 *Reset Metadata…*는 확인 후
  `BACKPACK/JSON`의 사이드카를 모두 삭제합니다.
* Python과 의도적으로 다른 점과 아직 이식하지 않은 기능은 위 영문 섹션에 정리되어 있습니다.
