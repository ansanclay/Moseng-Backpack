//! Media Player (after Prism's media viewer): plays an image sequence —
//! a render picked in a Project Browser (`media` port), or the sequence of
//! an image selected in an Explorer (`select` port).
//!
//! Frames are decoded on worker threads (EXR / HDR tone-mapped) at up to
//! 1280 px and kept as textures around the playhead; playback waits for a
//! frame rather than skipping it, so the first pass may run slower than
//! the frame rate and later loops run at it. The timeline shows what is
//! decoded. Two versions of a render can be compared side by side.
//!
//! Keys while the pointer is over the player: Space plays / pauses, ← / →
//! step a frame, Home / End jump to the ends.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex};

use backpack_core::pipeline::outputs::{self, FileSet, OutputVersion, VIDEO_EXTS};
use backpack_core::{preview, pyfs};
use egui::{
    Align2, Color32, ColorImage, FontId, Key, Rect, RichText, Sense, Stroke, TextureHandle, TextureOptions, Ui, pos2,
    vec2,
};

use crate::event::Event;
use crate::extension::{Extension, Slot};
use crate::host::Host;
use crate::icons::Icon;
use crate::theme::{self, Palette, mix};
use crate::util;
use crate::widgets::{Kind, button, empty_state, icon_button};
use crate::wiring::Port;

/// Longest side a frame is decoded at.
const FRAME_PX: u32 = 1280;
/// Frames kept as textures.
const CAPACITY: usize = 200;
/// Frames decoded ahead of the playhead.
const AHEAD: usize = 36;
const UPLOADS_PER_FRAME: usize = 6;

type Queue = Arc<(Mutex<Vec<PathBuf>>, Condvar)>;

/// Decoded frames by file, decoded on a few worker threads, newest request first.
struct Frames {
    queue: Queue,
    rx: Receiver<(PathBuf, Option<ColorImage>)>,
    /// file → (texture, last frame counter it was wanted)
    textures: HashMap<PathBuf, (TextureHandle, u64)>,
    pending: HashMap<PathBuf, u64>,
    failed: HashMap<PathBuf, ()>,
    tick: u64,
}

fn decode(path: &Path) -> Option<ColorImage> {
    let ext = pyfs::ext_lower(path);
    let img = if ext == ".exr" || ext == ".hdr" {
        preview::decode_hdr_tonemapped(path)?
    } else {
        preview::decode_rgb8(path)?
    };
    let img = preview::thumbnail(img, FRAME_PX);
    Some(ColorImage::from_rgb([img.width() as usize, img.height() as usize], img.as_raw()))
}

impl Frames {
    fn new(ctx: &egui::Context) -> Self {
        let queue: Queue = Arc::new((Mutex::new(Vec::new()), Condvar::new()));
        let (tx, rx): (Sender<(PathBuf, Option<ColorImage>)>, _) = channel();
        let workers = std::thread::available_parallelism().map(|n| n.get() / 2).unwrap_or(2).clamp(2, 6);
        for _ in 0..workers {
            let (queue, tx, ctx) = (queue.clone(), tx.clone(), ctx.clone());
            std::thread::spawn(move || {
                loop {
                    let path = {
                        let (lock, cv) = &*queue;
                        let mut q = lock.lock().unwrap_or_else(|e| e.into_inner());
                        while q.is_empty() {
                            q = cv.wait(q).unwrap_or_else(|e| e.into_inner());
                        }
                        q.pop()
                    };
                    let Some(path) = path else { continue };
                    let img = decode(&path);
                    if tx.send((path, img)).is_err() {
                        return;
                    }
                    ctx.request_repaint();
                }
            });
        }
        Self { queue, rx, textures: HashMap::new(), pending: HashMap::new(), failed: HashMap::new(), tick: 0 }
    }

    /// Start a new round of requests (the wanted set is rebuilt each frame).
    fn begin(&mut self, ctx: &egui::Context) {
        self.tick += 1;
        for _ in 0..UPLOADS_PER_FRAME {
            let Ok((path, img)) = self.rx.try_recv() else { break };
            self.pending.remove(&path);
            match img {
                Some(img) => {
                    let name = pyfs::file_name(&path);
                    let tex = ctx.load_texture(name, img, TextureOptions::LINEAR);
                    self.textures.insert(path, (tex, self.tick));
                }
                None => {
                    self.failed.insert(path, ());
                }
            }
        }
        // Drop the frames wanted longest ago.
        if self.textures.len() > CAPACITY {
            let mut by_age: Vec<(u64, PathBuf)> = self.textures.iter().map(|(p, (_, t))| (*t, p.clone())).collect();
            by_age.sort();
            for (_, p) in by_age.into_iter().take(self.textures.len() - CAPACITY) {
                self.textures.remove(&p);
            }
        }
    }

    /// The frame's texture, if decoded; asks for it otherwise. `urgent`
    /// requests jump the queue.
    fn get(&mut self, path: &Path, urgent: bool) -> Option<&TextureHandle> {
        if let Some((_, t)) = self.textures.get_mut(path) {
            *t = self.tick;
            return self.textures.get(path).map(|(tex, _)| tex);
        }
        if self.failed.contains_key(path) {
            return None;
        }
        let (lock, cv) = &*self.queue;
        let mut q = lock.lock().unwrap_or_else(|e| e.into_inner());
        if self.pending.contains_key(path) {
            if urgent && let Some(i) = q.iter().position(|p| p == path) {
                let p = q.remove(i);
                q.push(p);
            }
            return None;
        }
        self.pending.insert(path.to_path_buf(), self.tick);
        if urgent {
            q.push(path.to_path_buf());
        } else {
            q.insert(0, path.to_path_buf());
        }
        cv.notify_one();
        None
    }

    fn ready(&self, path: &Path) -> bool {
        self.textures.contains_key(path)
    }

    fn failed(&self, path: &Path) -> bool {
        self.failed.contains_key(path)
    }

    /// Forget queued requests (a new sequence was loaded).
    fn cancel(&mut self) {
        let (lock, _) = &*self.queue;
        lock.lock().unwrap_or_else(|e| e.into_inner()).clear();
        self.pending.clear();
    }
}

pub struct Player {
    frames: Option<Frames>,
    title: String,
    /// Every version (latest first) and the picked one.
    versions: Vec<OutputVersion>,
    version: usize,
    layer: usize,
    /// Version shown on the right, when comparing.
    compare: Option<usize>,
    /// Index into the current layer's frames.
    index: usize,
    playing: bool,
    looping: bool,
    fps: f64,
    /// Time owed to the next frame (seconds).
    clock: f64,
    /// What is loaded, to notice a new pick / selection.
    loaded: Option<String>,
}

impl Default for Player {
    fn default() -> Self {
        Self {
            frames: None,
            title: String::new(),
            versions: Vec::new(),
            version: 0,
            layer: 0,
            compare: None,
            index: 0,
            playing: false,
            looping: true,
            fps: 24.0,
            clock: 0.0,
            loaded: None,
        }
    }
}

impl Player {
    fn load(&mut self, title: String, versions: Vec<OutputVersion>, version: usize, key: String) {
        if let Some(f) = &mut self.frames {
            f.cancel();
        }
        self.title = title;
        self.version = version.min(versions.len().saturating_sub(1));
        self.versions = versions;
        self.layer = 0;
        self.compare = None;
        self.index = 0;
        self.playing = false;
        self.clock = 0.0;
        self.loaded = Some(key);
    }

    fn set(&self, version: usize) -> Option<&FileSet> {
        let v = self.versions.get(version)?;
        let layer = v.layers.get(self.layer).or_else(|| v.layers.first())?;
        Some(&layer.1)
    }

    fn current(&self) -> Option<&FileSet> {
        self.set(self.version)
    }

    /// The file showing at `index` in `set` (the same frame number when
    /// comparing sequences of different lengths).
    fn path_at(set: &FileSet, frame: Option<i64>, index: usize) -> PathBuf {
        if !set.is_sequence() {
            return set.first();
        }
        match frame {
            Some(f) if set.frames.binary_search(&f).is_ok() => set.path_of(f),
            _ => set.path_of(set.frames[index.min(set.frames.len() - 1)]),
        }
    }

    fn load_pick(&mut self, host: &Host, me: &str) {
        let Some(src) = host.source_of(me, Port::Media) else { return };
        let Some(pick) = host.pipe.picks.get(src) else { return };
        let key = format!("pick:{}:{}:{}", pick.output.location, pick.output.name, pick.version);
        if self.loaded.as_deref() == Some(key.as_str()) {
            return;
        }
        self.fps = host.pipe.cfg.fps;
        self.load(pick.output.name.clone(), pick.output.versions.clone(), pick.version, key);
        self.layer = pick.layer;
    }

    fn load_selection(&mut self, host: &Host, me: &str) {
        let Some(exp) = host.source_of(me, Port::Select) else { return };
        let Some(path) = host.pane(exp).and_then(|p| p.selection().first()).cloned() else { return };
        let ext = pyfs::ext_lower(&path);
        let playable = outputs::IMAGE_EXTS.contains(&ext.as_str()) || VIDEO_EXTS.contains(&ext.as_str());
        if !playable {
            return;
        }
        let Some(set) = outputs::sequence_of(&path) else { return };
        let key = format!("file:{}", set.pattern());
        if self.loaded.as_deref() == Some(key.as_str()) {
            return;
        }
        let version = OutputVersion {
            label: String::new(),
            key: 0,
            modified: set.modified,
            size: set.size,
            layers: vec![(set.name(), set.clone())],
            wedge: None,
        };
        let start = set.frames.iter().position(|f| set.path_of(*f) == path).unwrap_or(0);
        self.load(set.pattern(), vec![version], 0, key);
        self.index = start;
    }

    fn step(&mut self, by: i64) {
        let Some(n) = self.current().map(|s| s.frames.len()) else { return };
        if n == 0 {
            return;
        }
        let i = self.index as i64 + by;
        self.index = if self.looping { i.rem_euclid(n as i64) as usize } else { i.clamp(0, n as i64 - 1) as usize };
    }

    fn header(&mut self, ui: &mut Ui, pal: &Palette) {
        ui.horizontal(|ui| {
            ui.label(RichText::new(&self.title).font(theme::mono(13.0)).color(pal.text));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let labels: Vec<String> = self
                    .versions
                    .iter()
                    .map(|v| if v.label.is_empty() { "—".into() } else { v.label.clone() })
                    .collect();
                if self.versions.len() > 1 {
                    let on = self.compare.is_some();
                    if icon_button(ui, pal, Icon::Compare, on)
                        .on_hover_text("Compare two versions side by side")
                        .clicked()
                    {
                        self.compare = if on { None } else { Some((self.version + 1) % self.versions.len()) };
                    }
                    if let Some(b) = &mut self.compare {
                        egui::ComboBox::from_id_salt("player-version-b")
                            .selected_text(&labels[*b])
                            .width(70.0)
                            .show_ui(ui, |ui| {
                                for (i, l) in labels.iter().enumerate() {
                                    ui.selectable_value(b, i, l);
                                }
                            });
                        ui.label(RichText::new("vs").color(pal.muted));
                    }
                    let mut v = self.version;
                    egui::ComboBox::from_id_salt("player-version").selected_text(&labels[v]).width(70.0).show_ui(
                        ui,
                        |ui| {
                            for (i, l) in labels.iter().enumerate() {
                                ui.selectable_value(&mut v, i, l);
                            }
                        },
                    );
                    if v != self.version {
                        self.version = v;
                        self.index = 0;
                    }
                }
                let layers: Vec<String> = self
                    .versions
                    .get(self.version)
                    .map(|v| v.layers.iter().map(|l| l.0.clone()).collect())
                    .unwrap_or_default();
                if layers.len() > 1 {
                    let current = layers.get(self.layer).cloned().unwrap_or_default();
                    egui::ComboBox::from_id_salt("player-layer").selected_text(current).width(140.0).show_ui(
                        ui,
                        |ui| {
                            for (i, l) in layers.iter().enumerate() {
                                ui.selectable_value(&mut self.layer, i, l);
                            }
                        },
                    );
                }
            });
        });
    }

    fn view(&mut self, ui: &mut Ui, pal: &Palette, rect: Rect) {
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 8.0, pal.inset);
        let Some(set) = self.current().cloned() else { return };
        let frame = set.frames.get(self.index).copied();
        let mut panes = vec![(rect, set.clone(), self.versions.get(self.version).map(|v| v.label.clone()))];
        if let Some(b) = self.compare.and_then(|b| self.set(b).cloned().map(|s| (b, s))) {
            let half = (rect.width() - 6.0) / 2.0;
            panes = vec![
                (
                    Rect::from_min_size(rect.min, vec2(half, rect.height())),
                    set,
                    self.versions.get(self.version).map(|v| v.label.clone()),
                ),
                (
                    Rect::from_min_size(pos2(rect.left() + half + 6.0, rect.top()), vec2(half, rect.height())),
                    b.1,
                    self.versions.get(b.0).map(|v| v.label.clone()),
                ),
            ];
        }
        let frames = self.frames.as_mut().expect("created in ui()");
        for (area, s, label) in &panes {
            let path = Self::path_at(s, frame, self.index);
            let inner = area.shrink(6.0);
            let tex = frames.get(&path, true).map(|t| (t.id(), t.size_vec2()));
            match tex {
                Some((id, size)) => {
                    let r = util::fit_rect(size, inner);
                    painter.image(id, r, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
                }
                None if frames.failed(&path) => {
                    let why = if path.exists() { "Can't read this frame" } else { "Missing frame" };
                    painter.text(inner.center(), Align2::CENTER_CENTER, why, FontId::proportional(13.0), pal.danger);
                }
                None => {
                    painter.text(
                        inner.center(),
                        Align2::CENTER_CENTER,
                        "Loading…",
                        FontId::proportional(13.0),
                        pal.muted,
                    );
                }
            }
            if panes.len() > 1
                && let Some(l) = label
            {
                let g = painter.layout_no_wrap(
                    if l.is_empty() { "—".into() } else { l.clone() },
                    theme::mono(11.0),
                    pal.text,
                );
                let chip = Rect::from_min_size(area.min + vec2(10.0, 10.0), g.size() + vec2(12.0, 6.0));
                painter.rect_filled(chip, 5.0, pal.raised.gamma_multiply(0.9));
                painter.galley(chip.min + vec2(6.0, 3.0), g, pal.text);
            }
        }
        // Decode ahead of the playhead.
        if panes[0].1.is_sequence() {
            for (_, s, _) in &panes {
                let n = s.frames.len();
                for k in 1..=AHEAD.min(n.saturating_sub(1)) {
                    let i = if self.looping { (self.index + k) % n } else { (self.index + k).min(n - 1) };
                    let p = s.path_of(s.frames[i]);
                    let _ = frames.get(&p, false);
                }
            }
        }
    }

    /// The scrub bar: decoded frames shaded, the playhead, the range.
    fn timeline(&mut self, ui: &mut Ui, pal: &Palette) {
        let Some(set) = self.current().cloned() else { return };
        let n = set.frames.len();
        let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 26.0), Sense::click_and_drag());
        let painter = ui.painter_at(rect);
        let bar =
            Rect::from_min_max(pos2(rect.left(), rect.center().y - 3.0), pos2(rect.right(), rect.center().y + 3.0));
        painter.rect_filled(bar, 3.0, pal.inset);
        if n == 0 {
            return;
        }
        let x_of = |i: usize| bar.left() + bar.width() * (i as f32 + 0.5) / n as f32;
        if let Some(frames) = &self.frames {
            // Runs of decoded frames.
            let mut i = 0;
            while i < n {
                if frames.ready(&set.path_of(set.frames[i])) {
                    let start = i;
                    while i < n && frames.ready(&set.path_of(set.frames[i])) {
                        i += 1;
                    }
                    let r = Rect::from_min_max(
                        pos2(bar.left() + bar.width() * start as f32 / n as f32, bar.top()),
                        pos2(bar.left() + bar.width() * i as f32 / n as f32, bar.bottom()),
                    );
                    painter.rect_filled(r, 2.0, mix(pal.inset, pal.ok, 0.35));
                } else {
                    i += 1;
                }
            }
        }
        let x = x_of(self.index);
        painter.vline(x, rect.y_range(), Stroke::new(2.0, pal.text));
        if let Some(p) = resp.interact_pointer_pos() {
            let i = (((p.x - bar.left()) / bar.width()) * n as f32).floor().clamp(0.0, n as f32 - 1.0) as usize;
            self.index = i;
            self.playing = false;
        }
        resp.on_hover_text("Click or drag to scrub");
    }

    fn controls(&mut self, ui: &mut Ui, pal: &Palette) {
        let Some(set) = self.current().cloned() else { return };
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            if icon_button(ui, pal, Icon::StepBack, false).on_hover_text("Previous frame (←)").clicked() {
                self.playing = false;
                self.step(-1);
            }
            let icon = if self.playing { Icon::Pause } else { Icon::Play };
            if icon_button(ui, pal, icon, self.playing).on_hover_text("Play / pause (Space)").clicked() {
                self.playing = !self.playing;
            }
            if icon_button(ui, pal, Icon::StepForward, false).on_hover_text("Next frame (→)").clicked() {
                self.playing = false;
                self.step(1);
            }
            ui.add_space(8.0);
            let frame = set.frames.get(self.index).map_or("—".into(), |f| f.to_string());
            let range = set.range().map_or(String::new(), |(a, b)| format!("  /  {a}–{b}"));
            ui.label(RichText::new(format!("{frame}{range}")).font(theme::mono(12.0)).color(pal.text_2));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                if button(ui, pal, Kind::Ghost, Some(Icon::Folder), "").on_hover_text("Show in File Explorer").clicked()
                {
                    util::reveal(&set.first());
                }
                if icon_button(ui, pal, Icon::Refresh, self.looping).on_hover_text("Loop").clicked() {
                    self.looping = !self.looping;
                }
                ui.add(egui::DragValue::new(&mut self.fps).range(1.0..=120.0).speed(0.1).suffix(" fps"));
            });
        });
    }
}

impl Extension for Player {
    fn kind(&self) -> &'static str {
        "player"
    }

    fn title(&self, _host: &Host, _me: &str) -> String {
        "Media Player".into()
    }

    fn default_slot(&self) -> Slot {
        Slot::Center
    }

    fn on_event(&mut self, event: &Event, host: &mut Host, me: &str) {
        match event {
            Event::MediaPicked(src) if host.source_of(me, Port::Media) == Some(src.as_str()) => {
                self.load_pick(host, me)
            }
            Event::SelectionChanged(exp) if host.source_of(me, Port::Select) == Some(exp.as_str()) => {
                self.load_selection(host, me)
            }
            Event::ProjectChanged if self.loaded.as_ref().is_some_and(|k| k.starts_with("pick:")) => {
                *self = Self { frames: self.frames.take(), ..Default::default() };
            }
            _ => {}
        }
    }

    fn ui(&mut self, ui: &mut Ui, host: &mut Host, _me: &str) {
        let pal = host.palette;
        if self.frames.is_none() {
            self.frames = Some(Frames::new(ui.ctx()));
        }
        if let Some(f) = &mut self.frames {
            f.begin(ui.ctx());
        }
        let Some(set) = self.current().cloned() else {
            empty_state(
                ui,
                &pal,
                Icon::Play,
                "Nothing to play",
                "Pick a render in the Project Browser's Media tab, or select an image of a sequence in an Explorer.",
            );
            return;
        };
        self.header(ui, &pal);
        ui.add_space(6.0);
        if VIDEO_EXTS.contains(&set.ext.as_str()) {
            empty_state(ui, &pal, Icon::Film, "A movie file", "Movies open in your default player.");
            ui.vertical_centered(|ui| {
                if button(ui, &pal, Kind::Primary, Some(Icon::Play), "Open").clicked() {
                    util::open_path(&set.first());
                }
            });
            return;
        }

        // Playback: move on only once the next frame is decoded.
        let dt = ui.input(|i| i.stable_dt).min(0.1) as f64;
        if self.playing && set.frames.len() > 1 {
            self.clock += dt;
            let period = 1.0 / self.fps.max(1.0);
            while self.clock >= period {
                let n = set.frames.len();
                let next = if self.looping { (self.index + 1) % n } else { (self.index + 1).min(n - 1) };
                let ready = self.frames.as_ref().is_some_and(|f| {
                    f.ready(&set.path_of(set.frames[next])) || f.failed(&set.path_of(set.frames[next]))
                });
                if !ready {
                    self.clock = 0.0;
                    break;
                }
                self.clock -= period;
                if !self.looping && next == self.index {
                    self.playing = false;
                    break;
                }
                self.index = next;
            }
            ui.ctx().request_repaint();
        }
        // Keys, while the pointer is over the player.
        if ui.ui_contains_pointer() && !ui.ctx().egui_wants_keyboard_input() {
            let (space, left, right, home, end) = ui.input(|i| {
                (
                    i.key_pressed(Key::Space),
                    i.key_pressed(Key::ArrowLeft),
                    i.key_pressed(Key::ArrowRight),
                    i.key_pressed(Key::Home),
                    i.key_pressed(Key::End),
                )
            });
            if space {
                self.playing = !self.playing;
            }
            if left || right {
                self.playing = false;
                self.step(if left { -1 } else { 1 });
            }
            if home {
                self.index = 0;
            }
            if end {
                self.index = set.frames.len().saturating_sub(1);
            }
        }

        let controls_h = 26.0 + 34.0 + 8.0;
        let area = ui.available_rect_before_wrap();
        let view =
            Rect::from_min_max(area.min, pos2(area.right(), (area.bottom() - controls_h).max(area.top() + 40.0)));
        self.view(ui, &pal, view);
        ui.allocate_rect(view, Sense::hover());
        ui.add_space(6.0);
        if set.is_sequence() {
            self.timeline(ui, &pal);
        }
        self.controls(ui, &pal);
        if self.frames.as_ref().is_some_and(|f| !f.pending.is_empty()) {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(30));
        }
    }
}
