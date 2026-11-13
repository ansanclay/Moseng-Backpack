//! Asynchronous thumbnail cache.
//!
//! Drawing never touches the disk: `get` returns what is ready and queues
//! the rest. Worker threads decode (newest request first, like the Python
//! delegate's ever-increasing priority) and the main thread uploads at most
//! a few textures per frame. Least-recently-drawn textures are evicted.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex};

use backpack_core::{geo, preview, pyfs};
use egui::{ColorImage, Context, TextureHandle, TextureOptions};

/// Card thumbnails.
pub const GRID_PX: u32 = 256;
/// Inspector preview.
pub const LARGE_PX: u32 = 512;

const MAX_TEXTURES: usize = 900;
const MAX_QUEUE: usize = 800;
const UPLOADS_PER_FRAME: usize = 24;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Key {
    path: PathBuf,
    px: u32,
}

struct Job {
    key: Key,
    cache: Option<PathBuf>,
    /// May write a preview into the library's PREVIEWS/ mirror.
    allow_generate: bool,
}

enum Slot {
    Pending,
    Ready(TextureHandle),
    Failed,
}

struct Entry {
    slot: Slot,
    last_used: u64,
    /// When the texture was uploaded (for the fade-in).
    ready_at: f64,
}

pub enum Thumb {
    /// Texture, its size, and seconds since it became ready.
    Ready(egui::TextureId, egui::Vec2, f32),
    Pending,
    Unavailable,
}

type Queue = Arc<(Mutex<Vec<Job>>, Condvar)>;

pub struct ThumbCache {
    entries: HashMap<Key, Entry>,
    queue: Queue,
    done_rx: Receiver<(Key, Option<ColorImage>)>,
    ready: VecDeque<(Key, Option<ColorImage>)>,
    frame: u64,
    /// The frame's time (egui's clock).
    now: f64,
    /// `BACKPACK/ASSETS` — previews are generated on view only below it.
    library_assets: Option<PathBuf>,
}

fn load_scaled(path: &Path, px: u32) -> Option<ColorImage> {
    let img = preview::thumbnail(preview::decode_rgb8(path)?, px);
    Some(ColorImage::from_rgb([img.width() as usize, img.height() as usize], img.as_raw()))
}

fn decode(job: &Job) -> Option<ColorImage> {
    let src = &job.key.path;
    let px = job.key.px;
    if let Some(img) = job.cache.as_deref().filter(|c| c.exists()).and_then(|c| load_scaled(c, px)) {
        return Some(img);
    }
    let ext = pyfs::ext_lower(src);
    let is_geo = geo::is_geo_cache(&pyfs::file_name(src));
    let is_hdr = ext == ".exr" || ext == ".hdr";
    // HDR/EXR and geometry caches always go through the preview cache (tone
    // mapping / card rendering is too slow to repeat), as in the Python app.
    if is_geo || is_hdr || (job.allow_generate && preview::is_previewable_image(src)) {
        if let Some(img) = preview::ensure_preview(src, false).and_then(|p| load_scaled(&p, px)) {
            return Some(img);
        }
        if is_geo {
            return None;
        }
        if is_hdr {
            let img = preview::thumbnail(preview::decode_hdr_tonemapped(src)?, px);
            return Some(ColorImage::from_rgb([img.width() as usize, img.height() as usize], img.as_raw()));
        }
    }
    if preview::is_previewable_image(src) { load_scaled(src, px) } else { None }
}

impl ThumbCache {
    pub fn new(ctx: &Context) -> Self {
        let queue: Queue = Arc::new((Mutex::new(Vec::new()), Condvar::new()));
        let (done_tx, done_rx) = channel();
        let workers = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).clamp(2, 8);
        for i in 0..workers {
            let queue = queue.clone();
            let done_tx: Sender<(Key, Option<ColorImage>)> = done_tx.clone();
            let ctx = ctx.clone();
            std::thread::Builder::new()
                .name(format!("thumb-{i}"))
                .spawn(move || {
                    loop {
                        let job = {
                            let (lock, cv) = &*queue;
                            let mut q = lock.lock().unwrap_or_else(|e| e.into_inner());
                            loop {
                                if let Some(job) = q.pop() {
                                    break job;
                                }
                                q = cv.wait(q).unwrap_or_else(|e| e.into_inner());
                            }
                        };
                        let img = decode(&job);
                        if done_tx.send((job.key, img)).is_err() {
                            return;
                        }
                        ctx.request_repaint();
                    }
                })
                .expect("spawn thumbnail worker");
        }
        Self {
            entries: HashMap::new(),
            queue,
            done_rx,
            ready: VecDeque::new(),
            frame: 0,
            now: 0.0,
            library_assets: None,
        }
    }

    pub fn set_library_root(&mut self, root: Option<&Path>) {
        self.library_assets = root.map(|r| r.join(backpack_core::root::ASSETS_DIR_NAME));
    }

    /// Upload finished decodes and evict stale textures. Call once per frame.
    pub fn begin_frame(&mut self, ctx: &Context) {
        self.frame += 1;
        self.now = ctx.input(|i| i.time);
        while let Ok(done) = self.done_rx.try_recv() {
            self.ready.push_back(done);
        }
        for _ in 0..UPLOADS_PER_FRAME {
            let Some((key, img)) = self.ready.pop_front() else { break };
            let Some(entry) = self.entries.get_mut(&key) else { continue }; // cleared meanwhile
            entry.ready_at = self.now;
            entry.slot = match img {
                Some(img) => Slot::Ready(ctx.load_texture(key.path.to_string_lossy(), img, TextureOptions::LINEAR)),
                None => Slot::Failed,
            };
        }
        if !self.ready.is_empty() {
            ctx.request_repaint();
        }
        if self.entries.len() > MAX_TEXTURES && self.frame.is_multiple_of(30) {
            let mut by_age: Vec<(u64, Key)> = self
                .entries
                .iter()
                .filter(|(_, e)| !matches!(e.slot, Slot::Pending))
                .map(|(k, e)| (e.last_used, k.clone()))
                .collect();
            by_age.sort_by_key(|(t, _)| *t);
            let excess = self.entries.len() - MAX_TEXTURES;
            for (t, k) in by_age.into_iter().take(excess) {
                if t + 2 < self.frame {
                    self.entries.remove(&k);
                }
            }
        }
    }

    /// The thumbnail of `source` at `px`, queueing a decode if needed.
    /// `cache` is the scanner's known preview file, if any.
    pub fn get(&mut self, source: &Path, cache: Option<&Path>, px: u32) -> Thumb {
        let key = Key { path: source.to_path_buf(), px };
        let frame = self.frame;
        if let Some(e) = self.entries.get_mut(&key) {
            e.last_used = frame;
            return match &e.slot {
                Slot::Ready(t) => Thumb::Ready(t.id(), t.size_vec2(), (self.now - e.ready_at) as f32),
                Slot::Pending => Thumb::Pending,
                Slot::Failed => Thumb::Unavailable,
            };
        }
        let allow_generate = self.library_assets.as_deref().is_some_and(|a| pyfs::strip_prefix_ci(source, a).is_some());
        self.entries.insert(key.clone(), Entry { slot: Slot::Pending, last_used: frame, ready_at: 0.0 });
        let (lock, cv) = &*self.queue;
        let mut q = lock.lock().unwrap_or_else(|e| e.into_inner());
        q.push(Job { key, cache: cache.map(Path::to_path_buf), allow_generate });
        if q.len() > MAX_QUEUE {
            // Oldest requests are long scrolled away — forget them so they
            // are re-queued if they become visible again.
            let excess = q.len() - MAX_QUEUE;
            let stale: Vec<Job> = q.drain(..excess).collect();
            drop(q);
            for j in stale {
                self.entries.remove(&j.key);
            }
        } else {
            drop(q);
        }
        cv.notify_one();
        Thumb::Pending
    }

    /// Drop everything (after a Refresh regenerated previews).
    pub fn clear(&mut self) {
        self.entries.clear();
        self.ready.clear();
        self.queue.0.lock().unwrap_or_else(|e| e.into_inner()).clear();
    }

    pub fn pending(&self) -> usize {
        self.queue.0.lock().map(|q| q.len()).unwrap_or(0)
    }
}
