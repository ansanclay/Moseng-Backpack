# Moseng's Backpack — Rust edition (`backpack-rs`)

**EN** | [한국어](#한국어)

A Rust rebuild of Moseng's Backpack, restructured around one idea: **the
Explorer is the host, and every other panel is an extension plugged into it.**
It reads and writes exactly the same library files as the Python app, so both
can be used on the same `BACKPACK` drive.

> Status: on branch `rust-rewrite`; the redesigned interface described under
> [Look](#look) is on `rust-ui-redesign`. The Python app stays the reference
> for behaviour and data (see [Not ported yet](#not-ported-yet)).

---

## Build & run

Requirements: Rust stable (rustup; edition 2024, tested with 1.99) and, on
Windows, the MSVC build tools. Linux (x86-64; Wayland or X11) builds with the
same commands, no system libraries needed beyond a desktop session.

```bash
cargo run --release -p backpack-app        # the app
cargo test -p backpack-core                # unit tests + the 31-case regression harness
cargo clippy --workspace --all-targets     # lints (kept at zero warnings)
```

The app opens the library from the drive set in Settings (`DRIVE:\BACKPACK`),
restores the last folder and project, and remembers the panel layout.

**Linux.** The "drive" is a folder: Settings lists the mounted volumes
(`/`, `/home`, `/mnt/*`, `/run/media/*`, `/media/*`, network shares) and has
*Other folder…*; the library is `<that folder>/BACKPACK`, and Settings keeps the
path in `drive_letter`. Delete moves items to the desktop's Trash
(freedesktop.org), *Show in folder* asks the file manager over D-Bus
(`org.freedesktop.FileManager1`) to select the file, and the UI fonts fall back
to Noto Sans / DejaVu, with Noto Sans CJK or Nanum for Korean. Paths are
case-sensitive and sidecars are written with LF line ends (Windows: CRLF), as
Python does on each system; both read either. A library on a drive shared with
Windows works from both, though the SQLite index is rebuilt when the path it
was built under changes. The Python app remains Windows-only.

## Releases and updates

Moseng's Backpack is released in the GitHub Releases of
`ansanclay/Moseng-Backpack` as a setup and as a portable exe
(`MosengBackpack-<version>-setup.exe`, `MosengBackpack-<version>-windows-x64.exe`),
for Linux as a tarball and a bare binary
(`MosengBackpack-<version>-linux-x64.tar.gz`, `MosengBackpack-<version>-linux-x64`),
with `SHA256SUMS.txt`:

* **Setup** (`installer/MosengBackpack.iss`, Inno Setup): installs
  `MosengBackpack.exe` into `C:\Program Files\Moseng Backpack\` (asks for
  administrator rights; another folder can be picked), with a Start menu
  shortcut, an optional desktop shortcut and an uninstaller (Settings → Apps).
* **Portable**: put the exe in a folder of its own, e.g.
  `C:\Tools\MosengBackpack\`.
* **Linux**: unpack the tarball and run `./install.sh` (no root): the app goes
  to `~/.local/bin/moseng-backpack`, with an app-menu entry and its icon in
  `~/.local/share` (`installer/linux/`); `./install.sh --uninstall` removes
  them. It updates itself like the portable exe (from the bare binary, which
  is made executable when it is swapped in).

Settings, the layout (`app.ron`), sidecars and previews are stored elsewhere,
so installing, updating or uninstalling never touches them.

* **Checking.** 5 s after start and then every 4 h the app asks GitHub for the
  repo's latest release (drafts and pre-releases don't count). When it is newer
  than the running version, the title bar shows an *Update* button and a toast;
  the button opens the *Updates* dialog with the release notes. Settings →
  *Updates* has *Check for updates automatically*, the repos, the Hassan folder
  and *Check now*. These live in `~/.moseng_backpack/update.json`, not in
  `settings.json` (the Python app drops keys it doesn't know).
* **Installing.** Nothing is downloaded before *Install and restart*. The exe
  and `SHA256SUMS.txt` come only from
  `https://github.com/<repo>/releases/download/<tag>/` of the configured repo;
  the exe must match its line in `SHA256SUMS.txt` and GitHub's own asset
  digest, otherwise it is deleted and nothing changes. The running exe is
  renamed to `<exe>.old`, the new one takes its name (if that fails the old one
  is put back), and the app restarts with `--after-update <pid>`: the new
  process waits for the old one to exit and deletes the `.old` file.
* **Installed copies** (the setup's uninstaller beside the exe) can't replace
  their exe in Program Files: they download the release's setup instead
  (verified the same way, into the temp folder) and run it with `/SILENT`.
  Windows asks for permission, the setup closes Backpack, installs, and starts
  it again (`--after-update 0`); the downloaded setup is deleted then.
* **Dev builds** (an exe inside a cargo `target` folder) only show the notice
  and never replace themselves.
* **Moseng's Hassan.** With *Hassan folder* set (the folder Houdini loads
  Hassan from: where `packages/MosengsHassan.json`'s `"path"` points), Backpack
  also offers releases of `ansanclay/Backpack-for-Houdini`
  (`MosengsHassan-<version>.zip`, verified the same way). *Update Hassan*
  unpacks the zip beside the folder, checks it (its `package.json` version,
  `python3.11libs/hassan_hou`), and swaps it in by renaming; the previous
  version stays as `.<folder>.old` until the next update. A folder that isn't
  Hassan is never written to, and a git checkout (`.git`) only gets the notice.
  After an install Backpack tells a running Houdini (`hassan_updated` on port
  29700), which shows a popup asking for a restart. Hassan also checks for
  releases on its own in Houdini; its *Update with Moseng's Backpack* button
  opens this dialog (port 29711).

**Making a release:**

1. bump `version` in `crates/backpack-app/Cargo.toml` and commit;
2. `git tag -a v<version> -m "Moseng's Backpack <version>"`, then push the
   branch and the tag.

That's all: the tag starts the *Release* workflow
(`.github/workflows/release.yml`), which builds Windows (exe + setup, Inno
Setup) and Linux (binary + tarball, on Ubuntu 22.04 so it runs on older
distributions too) with `release.py`, writes one `SHA256SUMS.txt` for all of
them and creates the GitHub release. It fails if the tag isn't
`v<Cargo.toml version>`. Follow it on the repo's *Actions* tab. The Arch
package for this machine is built locally (`installer/linux/arch/PKGBUILD`).

By hand, without Actions:

3. `python backpack-rs/tools/release.py --publish`. It builds into
   `target/dist-build` (a Backpack running from `target/release` doesn't block
   it), compiles the setup with Inno Setup 6 (`winget install
   JRSoftware.InnoSetup`; `INNO_ISCC` if it isn't in its usual folder), writes
   `backpack-rs/dist/v<version>/`, and runs `gh release create`.
   It needs the GitHub CLI (`gh auth login`), refuses unless the tag exists
   locally and on origin and points at HEAD, and never pushes. Without
   `--publish` it only writes the files.
4. on Linux, check out the same tag and run the same command: it builds the
   Linux binary and tarball instead (no Inno Setup) and, the release existing,
   adds them to it (`gh release upload --clobber`). `SHA256SUMS.txt` lists
   every release file in `dist/v<version>/` and is uploaded again, so keep the
   Windows files in that folder (a shared drive, or download them from the
   release first) — otherwise the Windows lines drop out of it.

Hassan is released from its own repo with its `tools/release.py`.

**Trying it without GitHub:** `tools/fake_github.py` serves a folder as a repo's
latest release, and `BACKPACK_UPDATE_API` (Backpack) / `HASSAN_UPDATE_API`
(Houdini) point the apps at it for that run; downloads then come from that
address too.

```bash
python backpack-rs/tools/release.py              # → backpack-rs/dist/v<version>/
python backpack-rs/tools/fake_github.py --port 8765 ansanclay/Moseng-Backpack=backpack-rs/dist/v<version>
set BACKPACK_UPDATE_API=http://127.0.0.1:8765    # then start an older installed exe
```

`cargo test -p backpack-core update` covers version order, asset choice,
checksum verification and both swaps (the exe swap while that exe is running).

## What's in the workspace

| Path | What it is |
|---|---|
| `crates/backpack-core` | Headless library layer — a data-compatible port of `backpack/core`: scanner, PBR map detection, JSON sidecars, preview cache, SQLite index, geometry-cache probes, tag registry, settings, folder trees, filtering, import, resolution downscale, the Synapse graph model and the Houdini bridge protocol. No UI code. |
| `crates/backpack-app` | The desktop app (egui / eframe + egui_dock). |
| `tools/xcheck_scan.py` | Scans one library with both cores and diffs every field. |
| `tools/xcheck_sync.py` | Runs Refresh (sidecars → previews → cleanup) with both cores on twin libraries and diffs the results byte-for-byte. |
| `tools/xcheck_graph.py` | Builds the Synapse graph with the Python `SynapseView` (headless Qt) and the Rust port and diffs nodes, edges and caps. |
| `tools/xcheck_downscale.py` | Runs "copy as half resolution" with both cores on twin folders and diffs the files created and their pixel sizes. |
| `tools/release.py` | Builds a release: the portable exe, the setup (Inno Setup 6, `installer/MosengBackpack.iss`) and their `SHA256SUMS.txt` in `dist/v<version>/`; `--publish` uploads them with the GitHub CLI. See [Releases and updates](#releases-and-updates). |
| `installer/MosengBackpack.iss` | The setup: Program Files, shortcuts, uninstaller; silent updates for installed copies. |
| `installer/linux/` | The Linux tarball's `install.sh` (per-user install into `~/.local`) and `moseng-backpack.desktop`; `arch/PKGBUILD` builds the Arch / CachyOS package (`/usr/bin`, updated by rebuilding it). |
| `../.github/workflows/release.yml` | On a `v*` tag: builds Windows and Linux with `release.py` and publishes one GitHub release. |
| `tools/fake_github.py` | A local stand-in for GitHub's release routes, to try both updaters without publishing anything. |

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
   └────────────────────┘            │  Filter      │   │  Drop        │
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
tab bar, or **Window → New panel**. The first instance of a kind has the kind as
its key (`inspector`), duplicates are `inspector#2`, … and show as
"Inspector 2". As in the Python app, data flows along **wires** between
instances (`wiring.rs`):

| From | Into | Port | Meaning |
|---|---|---|---|
| Library, Projects | Explorer | `address` | which folder the Explorer shows |
| Filter | Explorer | `filter` | tag / resolution / complete-set filter |
| Explorer | Inspector, 3D View, Drop | `select` | the selection they follow |
| Explorer | Synapse | `items` | what the graph shows |
| Explorer | Collection | `collect` | what *Add Selection* takes |
| Explorer | Importer | `target` | the default destination |
| Explorer | Sequence Namer | `target` | the folder *Explorer's folder* takes |
| Explorer | Media Player | `select` | plays the sequence of the selected image |
| Project Browser | Media Player | `media` | plays the render picked in its Media tab |

The first instances are wired together, so one of each works out of the box;
duplicates start unwired and independent. Press **Tab** (or Window → Panel
wiring…) to see the panels as nodes — labelled chips over the dimmed, still
running layout: left-drag from a panel's output (bottom of its chip) to
another's input (top) to connect — the wire snaps to ports nearby —
right-drag across wires to cut them, or right-click one. Tab / Esc closes. Panels, layout and wiring are restored on
the next launch when *Keep panels after close* is on; closing a duplicate's
tab discards it.

### Adding an extension

1. Implement the trait in a new file under `src/ext/`:

   ```rust
   pub trait Extension {
       fn kind(&self) -> &'static str;                    // stable: layout, Window menu, instance keys
       fn title(&self, host: &Host, me: &str) -> String;  // tab title
       fn default_slot(&self) -> Slot;                    // Center / Left / LeftBottom / Right / RightBottom / Bottom
       fn ui(&mut self, ui: &mut egui::Ui, host: &mut Host, me: &str);
       fn on_event(&mut self, event: &Event, host: &mut Host, me: &str) {}
   }
   ```

   `me` is the instance key; `host.explorer_for(me)` / `host.pane_for(me)`
   give the Explorer wired into it.

2. Add it to `extension::create()`, `KINDS`, `kind_title()` and
   `kind_icon()` (and, if it takes input, a row to `wiring::LINKS`). That's
   all — it gets a tab in the default layout (and is added to existing saved
   layouts the first time it appears), Window menu entries, the **+** popup,
   and every event. Build its UI from the components in `widgets.rs` so it
   looks and moves like the rest.

The title bar (or Ctrl+1 / Ctrl+2) switches the app between two **modes**. *Assets*: the Library
is the BACKPACK tree and the Explorer its folders. *Project*: the first
Library tab draws the Projects panel (with a *Project Browser* row above the
project's folders) and the first Explorer tab draws the Project Browser, or
the files of a folder picked in the project's tree. The tabs keep their
names; duplicates (`explorer#2` …) are not affected. Opening a library or
project folder in the first Explorer (Quick-Open, Synapse) sets the mode,
and the mode is kept in the app's own state. Projects and the Project
Browser are no longer in the default layout (the Window menu still has them).
Each mode keeps its own **layout** (tabs, splits, sizes): the first switch
starts the other mode from the current arrangement, and from then on they
are changed separately; *Window → Reset layout* resets the one shown and
the other starts again from it.

Built-in extensions:

* **Library** — the BACKPACK folder tree, user sub-folders.
* **Projects** — open / scaffold a project from the template; the last 8
  projects opened are listed when none is open and under *Recent* otherwise.
* **Filter** — resolution rows, *All / Complete sets only*, and tag rows
  (✓ = on) with a virtual *Favorites* tag, a tag search and *Top / A–Z*
  order; what is filtering is summed up at the top with *Clear*. Hovering a
  tag shows its head image; right-click → *Delete tag…* removes it from the
  open folder's items and the registry.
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
* **Sequence Namer** — batch-renames PNG / EXR frame sequences (a few
  frames to thousands) and the folders they are in. Choose a folder (or take
  the Explorer's); its sequences are listed, the parts of their names become
  chips, and clicking a chip strikes that part out of every name —
  `261109_Sequence_in_fin_00123` → `Sequence_in_00123` — with a *Find →
  Replace* for anything else. Frame numbers and extensions are never
  touched. The preview shows every change first; a name that is already
  taken blocks the rename, and a rename that fails half-way is undone.
* **Project Browser** — the open project as a pipeline (see
  [Project pipeline](#project-pipeline)): shots and assets, the versions of
  their scene files, caches and renders.
* **Media Player** — plays image sequences (EXR / PNG / JPG …): a render
  picked in the Project Browser or the sequence of an image selected in an
  Explorer; layers (AOVs), versions side by side, scrubbing.
* **Drop** — sends to Houdini or Blender (a switch at the top, remembered).
  *Houdini*: the open Houdini scene (*Save as v007…*, or into a shot), and
  sending the selected material (full RS network into `/mat`, or in Solaris a
  Redshift / Karma / MaterialX / Arnold material in the Material Library LOP
  active in Houdini) or texture (node in the active RS Material Builder) to
  *Moseng's Hassan* on TCP 29700. *Blender*: the same through *Moseng's
  Hassan for Blender* (the Blender extension `ansanclay/Hassan-Blender`) on
  TCP 29701: scene versions, a material as a Principled
  BSDF material on the selected objects, a texture into the active material,
  a Quixel plant as collections. The Project Browser opens `.blend` versions
  in Blender and imports caches (Alembic, USD, VDB, OBJ, …) into it.

The shell adds **Quick-Open** (Ctrl+K or Window → Go to folder…): type part
of a folder's path to jump there — substring matches first, then fuzzy ones —
in the Explorer you used last.

A **loading screen** (icon, wordmark, the current step and a thin progress
line) covers the window while the library loads, then fades.

**Dropping files on the app's icon imports them.** Files dropped on the
executable, a shortcut or a pinned taskbar button start the program with
those paths; if Backpack is already running, that second launch hands the
paths to the open window (loopback port 29711) and exits, so they appear in
its Importer and the window comes to the front. On Windows 11, dragging
files onto the *running* app's taskbar button raises the window after a
moment — drop them on it. Nothing is copied until *Import* is pressed.
*Moseng's Hassan* uses the same port to say a cook finished
(`{"notice": "…"}`): the line shows as a notice and the open project is
read again, so new caches appear in the Project Browser.

**Delete** (the Delete key or the Explorer's context menu, after a
confirmation) moves the selected items and their sidecars to the Recycle Bin.

Open folders **reload by themselves** when files are added, removed or
renamed in it (700 ms after the last change, like Python's watcher); the
app's own sidecar / preview writes never trigger it.

**Settings** has the Python dialog's tabs: *General* (drive, Quixel, keep
panels), *Project* (active project, new-project template), *Appearance*
(theme, the primary / secondary / background colours, font family and size),
*Deadline* (the Telegram bot, below; not in the Python app), *Updates* (see
[Releases and updates](#releases-and-updates)) and
*Advanced* (*Reset Metadata…* — deletes every sidecar under `BACKPACK/cache/JSON`
after confirmation — and *Debug mode*, which logs to the console and
`~/.moseng_backpack/debug.log`).

## Project pipeline

Inspired by Prism Pipeline, but built on the project's own folders: no
fixed layout is required. `<project>/cache/pipeline.json` gives folders
*roles* (scenes, assets, caches, renders, references — a name matches a
folder anywhere, `a/b` is a path); until it is saved, roles are guessed from
the project (the Project Browser shows "guessed roles"). Read by
`backpack-core/src/pipeline/` on a worker thread whenever the project opens
or changes (`host.pipe`).

* **Shots and assets** are the folders inside the scenes / assets role
  folders (`work/<Shot>`, `asset/<Asset>`); *New shot* makes the folder and
  records a frame range and description. Without such folders, scenes
  anywhere in the project are listed under their top-level folder.
* **Scene versions** — every `.hip`/`.hiplc`/`.hipnc`, `.blend`, `.c4d`,
  `.ma`/`.mb`, `.nk`, `.max`, `.aep`, `.spp` file, grouped by name with all
  its versions (`_v001`, `_v02_20`; one version may exist in several
  formats); backups (`backup/`, `_bak12`) are left out. The folders between
  the shot and the file are its *task* (`0001/hip`); a folder named like a
  department gives its department. Each version's comment, user, time and
  source version live in `<project>/cache/versions/…`. *Save next version…*
  copies the latest to `v+1`; *New scene from file…* brings a file in as
  `v001` at the configured path pattern
  (`0001/{dcc}/{project}_{entity}_{version}.{ext}` by default).
* **Products** — caches and exports (`.bgeo.sc`, `.vdb`, `.abc`, `.usd*`,
  `.fbx`, `.obj`, `.rs`, `.ass`…) in the caches role folders, as frame
  sequences or single files, versioned by `v###` folders or name tokens.
  A Hassan Cache (TOPs) wedge version's `wedge.json` (written beside its
  files) shows as the values it was cooked with. *Clean up…* moves all but
  the latest N versions of a cache — or of every cache — to the Recycle
  Bin (a version folder whole when it holds nothing else; unversioned
  files are never touched).
* **Media** — renders and movies in the renders role folders; with version
  folders, each version's sub-folders are its layers (AOVs).
* **Filter** — the Filter panel wired into the first Explorer shows, while
  that Explorer is the Project Browser, what to show there instead of the
  asset filters: changed in the last 24 hours / 7 / 30 days, departments
  and users (`pipeline/filter.rs`). Departments and users filter scene
  versions (a shot or asset with none left is hidden); the time also filters
  caches and renders. The Browser's header shows how many filters are set,
  and clears them; opening another project clears them too.

**Houdini (protocol 2)** — with *Moseng's Hassan* (branch `pipeline`)
running, the Houdini panel shows the scene Houdini has open; if it is a
version of the project, *Save as v007…* has Houdini save it as the next
version (the note is recorded when Houdini confirms); otherwise it can be
saved into a shot as a first version. The Project Browser opens a version in
Houdini, and imports a cache into `/obj` (File / Alembic / USD Import SOP)
or **Solaris** `/stage` (Reference LOP for USD, Alembic and bgeo, Volume LOP
for VDB, SOP Create LOP otherwise), appended after the display node.
In Solaris mode a material is built for the chosen renderer — Redshift,
Karma (Karma Material Builder), MaterialX (MaterialX Builder), Arnold
(Arnold Material Builder) or Arnold MaterialX (USD MaterialX Builder
(Arnold), as HtoA's tool makes it) — inside the Material Library LOP the user has
active (the one open in the Network Editor, else the selected one, else the
only one in `/stage`); no library is created, and Houdini answers with an
error when none is active or the renderer is not installed. Material and
texture sends carry the library root, so files inside it are linked as
`$BACKPACK/…` (a scene variable saved with the hip file).

**Quixel 3D plants** (`plant.rs`; one card per plant, see difference 26):
selecting one shows its variations and LODs in the Houdini panel; *Build
plant in Solaris* sends every `Var<N>` at the chosen LOD. Houdini makes
`/stage/<Plant>` — a subnet whose `lod` parameter switches every variation
(the billboard LOD gets the `Textures/Billboard` material), a SOP Create
with one prototype prim per variation at `/<Plant>/protos/Var<N>` (FBX cm →
m), a Material Library with the Atlas material for the chosen renderer
(translucency as thin-walled subsurface) — followed by a Point Instancer
whose prototypes are picked by the point attribute `s@variant` (`"Var3"`),
with example points in its internal SOP.

**3D assets** (`plant::asset_lods`): when everything selected is a model
folder with meshes of its own (a Quixel `3d` download: `<id>_LOD<k>.fbx`
with its maps; not a plant), the Houdini side of the Drop panel shows their
LODs and *Build in Solaris* sends the folders (`import_asset`). Moseng's
Hassan makes one **Hassan Asset** LOP — every folder a prototype with its
material, a LOD's own maps swapped in — and the same Point Instancer; with a
Hassan Asset selected in Houdini it adds the folders it lacks to that one.
Hassan reads the folders itself; Backpack only lists the LODs (no disk
access) and reads the Quixel JSON for the name when sending.

**Deadline on Telegram** (`deadline_bot.rs`, `backpack-core/src/deadline.rs`)
— while Backpack is open, a background thread runs the Deadline Telegram bot
of Moseng's Hassan (`tools/deadline_telegram.py`, same words, same settings
file `~/.moseng_hassan/telegram.json`): `/status` gives each active job's
frames left and estimated time by batch, `/every <min>` the summary interval
while something renders, and a job that completes is announced with its last
frame (newest image in its output folder, or one level down for AOV layers,
≤1280 px JPEG), one that fails with a pointer to the Monitor. *Settings →
Deadline* switches it on, takes the @BotFather token (masked) and the
interval, shows its state (bot name, registered chats, last look at Deadline)
and can send the summary now; the first chat to send `/start` gets the
messages. Deadline is asked through `deadlinecommand` (`DEADLINE_PATH`) every
30 s; Telegram is long-polled with `ureq`. Only one program can read a bot's
messages, so the file's `"backpack": true` makes Hassan's script refuse to
start (a 409 from Telegram shows as "another program is reading this bot").
`BACKPACK_TELEGRAM_API` points the bot at a stand-in server for tests.

## Look

A warm, neutral dark interface (`theme.rs`, `widgets.rs`, `icons.rs`): one
page colour, hairline borders, panels as rounded cards with a gap between
them, a darker inset for inputs and image wells, a lighter pill behind
whatever is selected, near-white primary buttons, mono for file names and
numbers, a serif for the few headings.

* **Colours** — every surface is derived from three inputs (page, text,
  primary) by mixing the page colour toward the text colour, so borders,
  hovers and selections stay consistent for any trio. *Settings → Appearance
  → Theme* picks the trio: **Default** (the built-in warm grey — `#262624`,
  `#EDEBE9`, `#FEFCFD`) or **Custom colours** (Background / Secondary /
  Primary from the settings shared with the Python app).
* **Type** — Inter (falling back to Segoe UI Variable / Segoe UI) at 13 px,
  medium weight for labels and buttons; Cascadia Mono (→ JetBrains Mono →
  Consolas) for file names, paths and counts; Georgia for the wordmark,
  dialog titles and empty states. Icons are drawn as lines (no icon font).
* **Window** — frameless: wordmark, the **Window** menu and **Settings** on
  the left; the library's top-level sections (All · Materials · Images ·
  Models · Quixel · Project) as pill tabs in the middle — one click takes
  the Explorer used last there; **Import** and the window buttons on the
  right. Drag the bar to move, double-click to maximise, drag the edges to
  resize. The status line shows what the app is doing, the open folder's
  path (click to copy) and a thin progress line while a job runs; results
  appear as a toast in the corner.
* **Dock** — each tab group is a card; tabs are pills (brightest for the
  front tab of the card in use); the ✕ shows on the front tab and on the tab
  under the pointer; drag the gap between cards to resize them.
* **Explorer** — breadcrumb, search, *Name / Size*, grid or table, compact,
  *Latest only*, Refresh and a card-size slider (or Ctrl + wheel). Cards
  share the row's width, crop their image to fill, and carry the resolution
  and an amber badge for an incomplete PBR set; the table adds Type,
  Resolution, Tags and Location columns.
* **Components** (`widgets.rs`) — list rows with an icon and a green ✓ for
  what is on, collapsible sections (icon, title, count, chevron), pill
  segments, radio and checkbox rows, outlined badges, tag pills, text and
  search fields, cards, empty states, dialogs and menus. Every panel is built
  from these.
* **Motion** — hover, press and selection fade over 0.12 s; whatever enters
  or moves eases over 0.18 s: the selection pill slides between segments,
  sections and the active-filter bar slide open, the ✓ pops in, the cards and
  rows of a newly opened folder fade in one after another, thumbnails fade in
  over a pulsing placeholder, dialogs and toasts rise into place, the drop
  target and the wiring overlay fade in over the dimmed window.

## Data compatibility with the Python app

Shared files — same paths, same format:

* `~/.moseng_backpack/settings.json` (unknown keys are preserved)
* `BACKPACK/cache/JSON/**/<stem>.json` sidecars (legacy `.json/` sidecars are migrated on read)
* `BACKPACK/cache/PREVIEWS/**/<stem>.jpeg` previews (512 px, JPEG q85)
* `BACKPACK/cache/.backpack_tags.json`, `.user_folders.json`, `.backpack_last_sync`
* `BACKPACK/cache/.index/library.db` (same schema and payloads)
* the open project's `<project>/cache/JSON/**` and `cache/PREVIEWS/**`, laid
  out the same way relative to the project folder

Everything the apps write is under a `cache/` folder. A library in the
older layout (`BACKPACK/JSON`, `BACKPACK/PREVIEWS`, `BACKPACK/.index`, …) is
moved into `BACKPACK/cache/` by whichever app opens it first (renames only;
the scan index is rebuilt). Project files that still have in-folder `.json/`
sidecars are moved into the project's `cache/` as they are read; old
`.preview/` folders in projects are left alone and no longer used.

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
  checked against a mock *Moseng's Hassan* server;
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
13. Job results (Refresh, Import, downscale, tag edits) appear as a toast
    for a few seconds instead of in message boxes.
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
    saved layout); first instances come back from the Window menu.
19. The loading screen is drawn inside the main window (Python opened a
    separate splash window first) and waits up to 3 s for the first folder
    scan before fading out.
20. **Font** — Python's stylesheet sets every widget to DM Sans → Inter →
    Segoe UI at 12 px, which in practice overrides *Settings → Font*. Here
    the default family ("Segoe UI") means the design's stack (Inter → Segoe
    UI Variable → Segoe UI), any other family is used as chosen, and the size
    scales the 13 px base (10 pt = 13 px). File names and paths use Cascadia
    Mono → JetBrains Mono → Consolas; headings use Georgia.
21. Each Explorer keeps a breadcrumb row (needed with several Explorers);
    the status line shows the path of the Explorer used last. Resolution
    rows other than 8K / 4K / 2K / 1K (e.g. 512) are listed after them —
    Python showed only those four.
22. **Delete goes to the Recycle Bin**, with the item's sidecar, so it can be
    undone; Python removed the files for good (and left a material's
    sidecar behind). The app runs as a **single instance**: a second launch
    with files hands them over instead of opening another window (Python
    ignored launch arguments).
23. **The look is its own.** The Python app's design was ported first
    (`rust-rewrite`) and then replaced by the one under [Look](#look). The
    three colour settings shared with Python apply only in the *Custom
    colours* theme; the theme choice — like the panel layout — is kept in
    the app's own state, so `settings.json` stays exactly as Python writes
    it. Not in Python: the Assets / Project switch and Import button in the title bar,
    toasts, the table view's columns, a new folder's items always starting
    from the top.
24. **Sequence Namer** has no Python counterpart (`backpack-core/seqname.rs`).
    It renames files only: sidecars and previews of renamed library items
    are not carried over (Refresh creates new ones and removes the orphans),
    so tags and notes on such items are lost — it is meant for render
    output, not for tagged library assets.
25. **The project pipeline is Rust-only** (Project Browser, Media Player,
    Houdini protocol 2). Its files — `<project>/cache/pipeline.json` and
    `cache/versions/` — are ignored by the Python app; the project folders
    themselves are only written by the actions that say so (new shot, save /
    copy a version, new scene from file).
26. **A folder with `Var<N>` mesh sub-folders is one 3-D asset** (a Quixel
    3D plant: `scanner::is_variation_dir`), not a container of one asset
    per variation plus `Textures/Atlas` and `Textures/Billboard` sets. The
    Python app still lists those separately (a real library's Quixel
    `3dplant` folder scans differently; the synthetic xcheck data has no
    such folder).
27. **The index follows a library to another path** — opened under another
    drive letter or mount point (a drive shared by Windows and Linux), the
    SQLite index is rebuilt and its metadata mirror cleared (`index.rs`
    `build_index`). Python's incremental pass found none of the recorded
    folders and returned an empty library once.
28. **Linux** — the Rust app runs on Linux (see [Build & run](#build--run));
    the Python app is Windows-only.

Kept for parity on purpose: the scanner's folder heuristics, including a quirk
where a container is mistaken for a material when a child folder name happens
to contain a PBR keyword (e.g. `rock_vdgbbcxa` contains "bc" → albedo), which
hides that container's materials. Changing it would change what both apps show.

## Not ported yet

* Motion details of the Python dock: its wheel-scrolling curve, the tab
  hover nudge, magnetic splitter snapping and the fading tab-drop indicators.

---

## 한국어

Moseng's Backpack을 Rust로 다시 만든 버전입니다. **Explorer가 호스트이고,
나머지 패널(Library·Projects·Filter·Inspector·Importer·Synapse·Collection·Houdini)은
모두 Explorer에 붙는 익스텐션**이라는 구조로 재구성했습니다. Python 앱과 같은 라이브러리
파일(설정·사이드카·프리뷰·태그·인덱스)을 그대로 읽고 쓰므로 두 앱을 같은
`BACKPACK` 드라이브에서 함께 쓸 수 있습니다.

* 실행: `cargo run --release -p backpack-app` · 테스트: `cargo test -p backpack-core`
* **리눅스**: 같은 명령으로 빌드·실행됩니다(x86-64, Wayland/X11). 드라이브 문자 대신 폴더를 고릅니다:
  설정에 마운트된 볼륨(`/`, `/home`, `/mnt/*`, `/run/media/*`, `/media/*`, 네트워크 공유)이 나오고
  *Other folder…*로 아무 폴더나 지정할 수 있으며, 라이브러리는 `<그 폴더>/BACKPACK`입니다. 삭제는 데스크톱
  휴지통으로, *폴더에서 보기*는 파일 관리자(D-Bus)로, 폰트는 Noto Sans·DejaVu(한글은 Noto Sans CJK·나눔)로
  대체합니다. Windows와 같이 쓰는 드라이브의 라이브러리도 양쪽에서 열립니다(경로가 바뀌면 SQLite 인덱스만
  다시 만듭니다). Python 앱은 Windows 전용입니다.
* 익스텐션 추가: `src/ext/`에 `Extension` 트레이트를 구현하고 `extension::create()`·`KINDS`에 등록하면
  기본 레이아웃 탭·Window 메뉴·이벤트 수신이 자동으로 붙습니다. UI는 `widgets.rs`의 컴포넌트로 만듭니다.
* 검증: Python 회귀 하네스 31개 전부 통과, 실제 라이브러리(파일 22,479개) 스캔 결과가 Python과
  필드 단위로 동일, Refresh 결과 사이드카가 바이트 단위로 동일, Synapse 그래프가 노드·엣지 단위로 동일,
  Houdini 전송 페이로드가 동일, 해상도 다운스케일 결과(파일·픽셀 크기)가 동일, 태그 대표 이미지 기록이 동일.
* Ctrl+K로 폴더 바로가기(Quick-Open), 3D View 패널에서 머티리얼을 구체로 확인할 수 있습니다.
* **프로젝트 파이프라인(Prism 참고)**: **Project Browser** 패널이 열린 프로젝트를 샷·에셋, 씬 파일의 모든
  버전(코멘트·작성자·시간·원본 버전), 캐시(Products), 렌더(Media)로 보여 줍니다. 폴더 구조는 바꾸지 않고
  `<프로젝트>/cache/pipeline.json`에서 폴더 역할(씬·에셋·캐시·렌더·레퍼런스)을 지정합니다(저장 전에는
  프로젝트 폴더에서 추측). *다음 버전으로 저장*, 새 샷/에셋, 파일에서 새 씬 만들기를 지원합니다.
  Hassan Cache (TOPs) 웨지 버전은 구운 값(`wedge.json`)을 버전 옆에 보여 주고, *Clean up…*으로 캐시 하나
  또는 모든 캐시의 최신 N개만 남기고 나머지 버전을 휴지통으로 보냅니다. Houdini에서 쿡이 끝나면 알림이 뜨고
  프로젝트를 다시 읽습니다. Project 모드에서는 Filter 패널이 최근 수정(24시간·7일·30일)·부서·작업자로 Project
  Browser를 거릅니다(부서·작업자는 씬 버전에, 시간은 캐시·렌더에도 적용).
* **모드(Assets / Project)**: 상단 바 또는 Ctrl+1 / Ctrl+2로 전환합니다. Assets는 Library가 BACKPACK 폴더 트리, Explorer가 그
  폴더를 보여 주고, Project는 Library 탭이 프로젝트(맨 위 *Project Browser* 줄 + 프로젝트 폴더 트리)를,
  Explorer 탭이 Project Browser를(트리에서 폴더를 고르면 그 폴더의 파일을) 보여 줍니다. 탭 이름은 그대로입니다.
  모드마다 패널 배치(탭·분할·크기)를 따로 기억합니다(처음 전환할 때 현재 배치에서 시작, *Window → Reset layout*은
  보이는 모드를 초기화하고 다른 모드는 그 배치에서 다시 시작).
  최근에 연 프로젝트 8개는 프로젝트가 닫혀 있을 때 목록으로, 열려 있을 때 *Recent* 버튼으로 바로 열 수 있습니다.
* **Media Player**: EXR·PNG 시퀀스 재생(레이어/AOV, 버전 나란히 비교, 스크러빙, Space·←·→).
* **Houdini 연동(프로토콜 2, Moseng's Hassan의 `pipeline` 브랜치)**: Houdini에 열린 씬을 인식해 다음
  버전으로 저장하고, 버전을 Houdini에서 열고, 캐시를 `/obj` 또는 **Solaris `/stage`**(Reference·Volume·
  SOP Create LOP)로 가져오며, 머티리얼을 Houdini에서 활성화된 Material Library LOP에
  렌더러별(Redshift·Karma·MaterialX·Arnold·Arnold MaterialX)로 만들 수 있습니다. 라이브러리 텍스처 경로는 `$BACKPACK/…`로
  연결됩니다(hip 파일에 저장되는 씬 변수).
* **Quixel 3D 식물**: 식물 폴더 하나가 카드 하나입니다. Houdini 패널에서 LOD를 고르고 *Build plant in
  Solaris*를 누르면 `/stage/<식물>` 서브넷(모든 Var 프로토타입, `lod` 파라미터로 전체 LOD 변경, 빌보드 LOD는
  Billboard 머티리얼)과 `s@variant`로 프로토타입을 고르는 Point Instancer가 만들어집니다.
* **Deadline 텔레그램 알림**: Backpack이 켜져 있는 동안 백그라운드에서 Moseng's Hassan의 Deadline 봇
  (`tools/deadline_telegram.py`와 같은 메시지, 같은 설정 파일 `~/.moseng_hassan/telegram.json`)을 돌립니다.
  `/status`는 진행 중인 잡의 남은 프레임과 예상 시간을, `/every <분>`은 렌더 중 요약 간격을 바꾸고, 잡이
  끝나면 마지막 프레임 사진과 함께, 실패하면 바로 알려 줍니다. *Settings → Deadline*에서 켜고 @BotFather
  토큰(가려서 표시)과 간격을 넣으며, 상태(봇 이름, 등록된 채팅, 마지막 Deadline 확인 시각)를 보고 요약을
  바로 보낼 수 있습니다. 봇에게 처음 `/start`를 보낸 채팅이 메시지를 받습니다. 텔레그램은 한 봇의 메시지를
  한 프로그램만 읽을 수 있으므로, Backpack이 돌리는 동안(`"backpack": true`) Hassan 스크립트는 시작을
  거부합니다.
* **Sequence Namer**: PNG·EXR 시퀀스(몇 장~수천 장)와 그 폴더의 이름을 한 번에 바꿉니다. 폴더를 고르면
  이름 조각이 칩으로 나오고, 칩을 눌러 지우면 모든 프레임에서 그 부분이 빠집니다
  (`261109_Sequence_in_fin_00123` → `Sequence_in_00123`). 찾기 → 바꾸기도 됩니다. 프레임 번호와 확장자는
  건드리지 않고, 미리보기로 확인한 뒤 실행하며, 이름이 겹치면 실행되지 않고 중간에 실패하면 되돌립니다.
* 모든 패널은 여러 개 열 수 있습니다(탭 바의 **+** 또는 Window → New panel). **Tab** 키를 누르면 패널이
  이름표가 붙은 노드로 표시되고, 출력 포트(노드 아래)에서 입력 포트(노드 위)로 드래그해 연결하거나 오른쪽
  드래그로 끊어 어떤 Library/Filter가 어떤 Explorer를, 어떤 Explorer가 어떤 Inspector·Synapse 등을
  구동할지 정합니다.
* 시작 시 로딩 화면(아이콘·워드마크·단계 설명·얇은 진행선)이 표시됩니다.
* 디자인(브랜치 `rust-ui-redesign`): 따뜻한 중성 톤의 다크 UI입니다. 페이지 한 가지 색 위에 헤어라인
  테두리의 둥근 카드 패널, 선택 항목 뒤의 밝은 필(pill), 흰색에 가까운 기본 버튼, 파일명·숫자는 모노,
  제목은 세리프. 타이틀바 가운데에는 라이브러리 섹션(All·Materials·Images·Models·Quixel·Project)이
  필 탭으로 있고 오른쪽에 Import 버튼이 있습니다. 작업 결과는 구석의 토스트로 알려 줍니다.
  *Settings → Appearance → Theme*에서 **Default**(기본 웜 그레이) 또는 **Custom colours**(Python
  앱과 공유하는 3색)를 고릅니다. 이 선택은 앱 자체 상태에만 저장되어 `settings.json`은 그대로입니다.
* 애니메이션: 호버·선택은 0.12초 페이드, 등장·이동은 0.18초 이징 — 선택 필이 미끄러지고, 섹션이
  접히고 펼쳐지며, 폴더를 열면 카드가 차례로 떠오르고, 썸네일·대화상자·토스트·드롭 영역이 부드럽게
  나타납니다.
* 파일을 앱 아이콘(실행 파일·바로가기·작업표시줄 고정 아이콘)에 끌어다 놓으면 임포터로 들어옵니다.
  앱이 이미 실행 중이면 새 창을 띄우지 않고 열려 있는 창으로 넘깁니다. Windows 11에서는 실행 중인 앱의
  작업표시줄 버튼 위로 끌고 가면 창이 앞으로 나오므로 그 창에 놓으면 됩니다.
* Explorer에서 Delete 키 또는 우클릭 → Delete로 선택 항목을 휴지통으로 보냅니다(확인 후, 사이드카 포함).
* 열린 폴더의 파일이 바뀌면 0.7초 뒤 자동으로 다시 읽습니다. 설정 창은 Python과 같은 4개 탭
  (General·Project·Appearance·Advanced)에 Deadline 탭(텔레그램 봇)과 *Updates* 탭이 더해진 6개 탭이며,
  Advanced 탭의 *Reset Metadata…*는 확인 후
  `BACKPACK/cache/JSON`의 사이드카를 모두 삭제합니다.
* **설치**: 앱은 `ansanclay/Moseng-Backpack`의 GitHub Releases에 설치 파일
  (`MosengBackpack-<버전>-setup.exe`)과 포터블 exe로 배포됩니다. 설치 파일은 `C:\Program Files\Moseng Backpack\`에
  설치하고(관리자 권한 필요, 다른 폴더 선택 가능) 시작 메뉴·바탕화면 바로가기와 제거 프로그램(설정 → 앱)을 만듭니다.
  포터블 exe는 전용 폴더(예: `C:\Tools\MosengBackpack\`)에 두고 실행하세요. 설치 파일은
  `tools/release.py`가 Inno Setup 6(`installer/MosengBackpack.iss`)으로 만듭니다.
  리눅스는 `MosengBackpack-<버전>-linux-x64.tar.gz`를 풀고 `./install.sh`를 실행하면(root 불필요)
  `~/.local/bin/moseng-backpack`과 앱 메뉴 항목·아이콘이 설치되고, `./install.sh --uninstall`로 지웁니다.
  리눅스 설치본은 포터블 exe처럼 스스로 업데이트합니다(`MosengBackpack-<버전>-linux-x64` 바이너리로 교체).
* **업데이트**: 시작 5초 뒤와 4시간마다 최신 릴리스를
  확인하고, 새 버전이 있으면 타이틀 바의 *Update* 버튼과 토스트로 알립니다. *Install and restart*를 눌러야만
  내려받으며, 설정한 저장소의 `releases/download/<tag>/`에서만 받고 `SHA256SUMS.txt`와 GitHub의 digest가
  모두 맞아야 설치합니다. 실행 중인 exe는 `<exe>.old`로 옮기고 새 exe로 바꾼 뒤 다시 시작합니다.
  설치본(Program Files)은 exe를 직접 바꿀 수 없으므로 새 설치 파일을 같은 방식으로 검증해 조용히 실행합니다.
  Windows가 권한을 묻고, 설치 파일이 Backpack을 닫고 설치한 뒤 다시 실행합니다.
  설정(`settings.json`)·레이아웃(`app.ron`)·사이드카·프리뷰는 건드리지 않습니다. cargo `target` 폴더의
  개발 빌드는 알림만 합니다. 업데이트 설정은 `~/.moseng_backpack/update.json`에 저장됩니다.
* **Hassan 업데이트**: Settings → *Updates*의 *Hassan folder*에 후디니가 Hassan을 읽는 폴더
  (`packages/MosengsHassan.json`의 `"path"`)를 지정하면 `ansanclay/Backpack-for-Houdini`의 릴리스
  zip으로 그 폴더를 업데이트합니다(같은 방식으로 검증, 이전 버전은 `.<폴더>.old`로 보관). Hassan 폴더가 아니면
  쓰지 않고, git 체크아웃이면 알림만 합니다. 설치 후 실행 중인 후디니에 알리면 후디니가 재시작 안내 팝업을
  띄웁니다. 후디니 안의 Hassan도 스스로 새 버전을 확인해 팝업으로 알리고, *Update with Moseng's Backpack*을
  누르면 이 업데이트 창이 열립니다.
* **릴리스 만들기**: `crates/backpack-app/Cargo.toml`의 version을 올려 커밋 → `git tag -a v<버전>` 후 브랜치와
  태그 push. 그러면 GitHub Actions의 *Release* 워크플로(`.github/workflows/release.yml`)가 Windows(exe·설치 파일)와
  리눅스(바이너리·tar.gz, 오래된 배포판에서도 돌도록 Ubuntu 22.04에서 빌드)를 함께 빌드하고, `SHA256SUMS.txt` 하나로
  묶어 GitHub 릴리스를 만듭니다(태그가 `v<Cargo.toml 버전>`이 아니면 실패). 진행 상황은 저장소의 *Actions* 탭에서
  봅니다. 이 PC용 pacman 패키지는 `installer/linux/arch/PKGBUILD`로 직접 만듭니다.
  Actions 없이 직접 하려면 `python backpack-rs/tools/release.py --publish`(GitHub CLI 필요, push는 하지 않음).
  리눅스에서 같은 태그로 같은 명령을 실행하면 리눅스 파일을 만들어 기존 릴리스에 추가합니다
  (`SHA256SUMS.txt`는 `dist/v<버전>/`에 있는 모든 릴리스 파일로 다시 만들므로 Windows 파일을 그 폴더에 두세요).
  GitHub 없이 시험하려면 `tools/fake_github.py`와 `BACKPACK_UPDATE_API` / `HASSAN_UPDATE_API`를
  씁니다(위 영문 섹션 참고).
* Python과 의도적으로 다른 점과 아직 이식하지 않은 기능은 위 영문 섹션에 정리되어 있습니다.
