//! 512 px JPEG preview cache — port of `backpack/core/preview.py`.
//!
//! Library items:  `BACKPACK/cache/PREVIEWS/<rel-from-ASSETS>/<stem>.jpeg`
//! Project items:  `<project>/cache/PREVIEWS/<rel-from-project>/<stem>.jpeg`
//! Anything else:  `<parent>/.preview/<stem>_preview.jpg` (legacy)

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use image::codecs::jpeg::JpegEncoder;
use image::imageops::{self, FilterType};
use image::{DynamicImage, ExtendedColorType, ImageEncoder, ImageReader, Limits, RgbImage};
use rayon::prelude::*;

use crate::folder_model::{FolderNode, ScanMode, build_folder_tree};
use crate::geo;
use crate::pyfs;
use crate::root::{self, ASSETS_DIR_NAME, PREVIEWS_DIR_NAME};
use crate::scanner;

pub const PREVIEW_SIZE: u32 = 512;
pub const IMAGE_EXTS: &[&str] = &[".png", ".jpg", ".jpeg", ".tif", ".tiff", ".tga", ".bmp", ".exr", ".hdr"];

pub fn is_previewable_image(path: &Path) -> bool {
    IMAGE_EXTS.contains(&pyfs::ext_lower(path).as_str())
}

/// `(store data root, path relative to the store)`; see [`root::store_for`].
fn store_rel(root: Option<&Path>, path: &Path) -> Option<(PathBuf, PathBuf)> {
    let project = root::project_root();
    let (base, data) = root::store_for(path, root, project.as_deref())?;
    Some((data, pyfs::strip_prefix_ci(path, &base)?))
}

/// `<store>/cache/PREVIEWS/<rel>`, or the legacy in-folder `.preview/`.
pub fn preview_dir_for_in(root: Option<&Path>, folder: &Path) -> PathBuf {
    if let Some((data, rel)) = store_rel(root, folder) {
        return root::previews_root(&data).join(rel);
    }
    folder.join(".preview")
}

/// `<store>/cache/PREVIEWS/<rel dir>/<stem>.jpeg`, or the legacy in-folder path.
pub fn preview_path_for_in(root: Option<&Path>, filepath: &Path) -> PathBuf {
    if let Some((data, rel)) = store_rel(root, filepath) {
        let parent = rel.parent().map(Path::to_path_buf).unwrap_or_default();
        return root::previews_root(&data).join(parent).join(format!("{}.jpeg", pyfs::stem(filepath)));
    }
    let parent = filepath.parent().unwrap_or(Path::new(""));
    parent.join(".preview").join(format!("{}_preview.jpg", pyfs::stem(filepath)))
}

/// PREVIEWS directory mirroring an asset folder.
pub fn preview_dir_for(folder: &Path) -> PathBuf {
    preview_dir_for_in(root::backpack_root().as_deref(), folder)
}

/// Cached preview path for an image (or geometry-cache) file.
pub fn preview_path_for(filepath: &Path) -> PathBuf {
    preview_path_for_in(root::backpack_root().as_deref(), filepath)
}

/// Preview exists and is not older than its source.
fn is_fresh(ppath: &Path, src: &Path) -> bool {
    let Ok(pm) = fs::metadata(ppath) else { return false };
    match fs::metadata(src) {
        Ok(sm) => pyfs::mtime_f64(&pm) >= pyfs::mtime_f64(&sm),
        Err(_) => true,
    }
}

/// Generate (if missing or stale) the preview for an image or geometry cache.
/// Returns the preview path, or None if the file can't be previewed.
pub fn ensure_preview(filepath: &Path, force: bool) -> Option<PathBuf> {
    if geo::is_geo_cache(&pyfs::file_name(filepath)) {
        return ensure_geo_preview(filepath, force);
    }
    let ext = pyfs::ext_lower(filepath);
    if !IMAGE_EXTS.contains(&ext.as_str()) {
        return None;
    }
    let ppath = preview_path_for(filepath);
    if !force && is_fresh(&ppath, filepath) {
        return Some(ppath);
    }
    let img = if ext == ".exr" || ext == ".hdr" { decode_hdr_tonemapped(filepath)? } else { decode_rgb8(filepath)? };
    save_jpeg(&thumbnail(img, PREVIEW_SIZE), &ppath).then_some(ppath)
}

/// Sequences resolve to the representative (middle) frame's single preview.
fn ensure_geo_preview(filepath: &Path, force: bool) -> Option<PathBuf> {
    let seq = geo::detect_sequence(filepath);
    let target = seq.as_ref().map(|s| s.representative.clone()).unwrap_or_else(|| filepath.to_path_buf());
    let ppath = preview_path_for(&target);
    if !force && ppath.exists() && is_fresh(&ppath, &target) {
        return Some(ppath);
    }
    geo::generate_geo_preview(&target, &ppath, seq.as_ref()).then_some(ppath)
}

// ── Decoding ────────────────────────────────────────────────────────────────

/// Decode any supported image (format sniffed from content, then extension).
pub fn open_image(path: &Path) -> Option<DynamicImage> {
    let mut reader = ImageReader::open(path).ok()?.with_guessed_format().ok()?;
    let mut limits = Limits::default();
    limits.max_alloc = Some(4u64 << 30); // 8K 16-bit RGBA textures exceed the 512 MiB default
    reader.limits(limits);
    reader.decode().ok()
}

/// RGB, with alpha premultiplied (transparent pixels go black instead of
/// showing whatever colour they hold — e.g. Quixel preview PNGs).
pub fn decode_rgb8(path: &Path) -> Option<RgbImage> {
    let img = open_image(path)?;
    if !img.color().has_alpha() {
        return Some(img.into_rgb8());
    }
    Some(premultiplied(&img.into_rgba8()))
}

fn premultiplied(rgba: &image::RgbaImage) -> RgbImage {
    RgbImage::from_fn(rgba.width(), rgba.height(), |x, y| {
        let [r, g, b, a] = rgba.get_pixel(x, y).0;
        let m = |c: u8| ((c as u16 * a as u16 + 127) / 255) as u8;
        image::Rgb([m(r), m(g), m(b)])
    })
}

/// Reinhard tone-map + gamma 2.2, as `image_utils._generate_hdr_thumbnail`.
fn tonemap(x: f32) -> u8 {
    let x = if x.is_nan() || x == f32::NEG_INFINITY {
        0.0
    } else if x == f32::INFINITY {
        1.0
    } else {
        x
    };
    let v = x / (1.0 + x);
    let v = if v.is_nan() { 0.0 } else { v.clamp(0.0, 1.0) };
    (v.powf(1.0 / 2.2) * 255.0) as u8
}

pub fn decode_hdr_tonemapped(path: &Path) -> Option<RgbImage> {
    let f = open_image(path)?.into_rgb32f();
    let (w, h) = f.dimensions();
    let mut out = RgbImage::new(w, h);
    for (o, i) in out.pixels_mut().zip(f.pixels()) {
        for c in 0..3 {
            o[c] = tonemap(i[c]);
        }
    }
    Some(out)
}

// ── Resizing / encoding ─────────────────────────────────────────────────────

/// PIL `Image.thumbnail((max, max))` target size (aspect-preserving, never
/// upscales); None when no resize is needed.
pub fn thumb_size(w: u32, h: u32, max: u32) -> Option<(u32, u32)> {
    if w == 0 || h == 0 {
        return None;
    }
    let (x, y) = (max as f64, max as f64);
    if x >= w as f64 && y >= h as f64 {
        return None;
    }
    // max(min(floor, ceil, key=key), 1) — min() keeps floor on ties.
    let round_aspect = |number: f64, key: &dyn Fn(f64) -> f64| -> u32 {
        let (f, c) = (number.floor(), number.ceil());
        let pick = if key(c) < key(f) { c } else { f };
        pick.max(1.0) as u32
    };
    let aspect = w as f64 / h as f64;
    if x / y >= aspect {
        Some((round_aspect(y * aspect, &|n| (aspect - n / y).abs()), max))
    } else {
        Some((max, round_aspect(x / aspect, &|n| if n == 0.0 { 0.0 } else { (aspect - x / n).abs() })))
    }
}

/// Fit within `max`×`max`: integer box-reduce first (PIL's `reducing_gap=2`),
/// then Lanczos.
pub fn thumbnail(img: RgbImage, max: u32) -> RgbImage {
    let (w, h) = img.dimensions();
    let Some((tw, th)) = thumb_size(w, h, max) else { return img };
    let fx = ((w as f64 / tw as f64) / 2.0).floor().max(1.0) as u32;
    let fy = ((h as f64 / th as f64) / 2.0).floor().max(1.0) as u32;
    let img = if fx > 1 || fy > 1 { imageops::thumbnail(&img, w.div_ceil(fx), h.div_ceil(fy)) } else { img };
    imageops::resize(&img, tw, th, FilterType::Lanczos3)
}

/// JPEG quality 85, like the Python app's previews.
/// `img` as JPEG bytes (quality 85, what `save_jpeg` writes).
pub fn encode_jpeg(img: &RgbImage) -> Option<Vec<u8>> {
    let mut buf = Vec::new();
    let enc = JpegEncoder::new_with_quality(&mut buf, 85);
    enc.write_image(img.as_raw(), img.width(), img.height(), ExtendedColorType::Rgb8).ok()?;
    Some(buf)
}

pub fn save_jpeg(img: &RgbImage, path: &Path) -> bool {
    let Some(buf) = encode_jpeg(img) else { return false };
    if let Some(dir) = path.parent()
        && fs::create_dir_all(dir).is_err()
    {
        return false;
    }
    fs::write(path, &buf).is_ok()
}

// ── Bulk operations ─────────────────────────────────────────────────────────

/// Previews for every image directly in `folder`; skipped entirely when the
/// folder hasn't changed since `since`. Returns how many succeeded.
pub fn generate_previews_for_folder(folder: &Path, since: Option<f64>) -> usize {
    if let (Some(since), Some(mt)) = (since, pyfs::stat_mtime(folder))
        && mt <= since
    {
        return 0;
    }
    let files: Vec<PathBuf> = pyfs::scandir(folder)
        .into_iter()
        .filter(|e| e.is_file && IMAGE_EXTS.contains(&e.ext_lower().as_str()))
        .map(|e| e.path)
        .collect();
    files.par_iter().filter(|f| ensure_preview(f, false).is_some()).count()
}

const SYNC_SKIP: &[&str] = &[PREVIEWS_DIR_NAME, "JSON", ".preview", ".json", ".thumbs", "__MACOSX"];

fn collect_leaf_images(folder: &Path, out: &mut Vec<PathBuf>) {
    for e in pyfs::scandir(folder) {
        if e.name.starts_with('.') || SYNC_SKIP.contains(&e.name.as_str()) {
            continue;
        }
        if e.is_file {
            if IMAGE_EXTS.contains(&e.ext_lower().as_str()) {
                out.push(e.path);
            }
        } else if e.is_dir {
            for sub in pyfs::scandir(&e.path) {
                if sub.is_file && IMAGE_EXTS.contains(&sub.ext_lower().as_str()) {
                    out.push(sub.path);
                }
            }
        }
    }
}

fn collect_preview_targets(node: &FolderNode, since: Option<f64>, out: &mut Vec<PathBuf>) {
    let folder = &node.disk_path;
    if node.scan_mode != ScanMode::None && folder.exists() {
        match node.scan_mode {
            ScanMode::Materials => {
                for d in scanner::collect_material_dirs(folder) {
                    collect_leaf_images(&d, out);
                }
            }
            ScanMode::ModelFolder => {
                for d in scanner::collect_model_asset_dirs(folder) {
                    collect_leaf_images(&d, out);
                }
            }
            _ => {
                let unchanged = matches!((since, pyfs::stat_mtime(folder)), (Some(s), Some(mt)) if mt <= s);
                if !unchanged {
                    out.extend(
                        pyfs::rglob_files_unsorted(folder)
                            .into_iter()
                            .filter(|f| is_previewable_image(f) && !SYNC_SKIP.iter().any(|s| pyfs::has_part(f, s))),
                    );
                }
            }
        }
    }
    for c in &node.children {
        collect_preview_targets(c, since, out);
    }
}

/// Generate preview caches for the whole library (Refresh). Runs in
/// parallel; `on_progress(done, total, name)` may be called from any thread.
pub fn sync_previews(
    backpack_root: &Path,
    since: Option<f64>,
    on_progress: &(dyn Fn(usize, usize, &str) + Sync),
) -> usize {
    if !backpack_root.exists() {
        return 0;
    }
    let tree = build_folder_tree(backpack_root, true);
    let mut files = Vec::new();
    collect_preview_targets(&tree, since, &mut files);
    let total = files.len();
    let done = AtomicUsize::new(0);
    let generated = files
        .par_iter()
        .filter(|f| {
            let ok = ensure_preview(f, false).is_some();
            let n = done.fetch_add(1, Ordering::Relaxed) + 1;
            on_progress(n, total, &pyfs::file_name(f));
            ok
        })
        .count();
    on_progress(total, total, "");
    generated
}

/// Remove PREVIEWS/ files whose source no longer exists, then empty dirs.
///
/// Unlike the Python version, a preview whose source is a geometry cache
/// (`fire.1003.bgeo.sc` → `fire.1003.bgeo.jpeg`) counts as live; Python
/// deleted those on every Refresh because `.sc`/`.vdb` aren't image types.
pub fn clean_orphaned_previews(backpack_root: &Path) -> usize {
    let previews_root = root::previews_root(backpack_root);
    let assets_root = backpack_root.join(ASSETS_DIR_NAME);
    if !previews_root.exists() {
        return 0;
    }
    let mut removed = 0;
    for pf in pyfs::rglob_files_unsorted(&previews_root) {
        if pyfs::ext_lower(&pf) != ".jpeg" {
            continue;
        }
        let Some(rel) = pyfs::strip_prefix_ci(&pf, &previews_root) else { continue };
        let asset_dir = assets_root.join(rel.parent().unwrap_or(Path::new("")));
        let stem = pyfs::stem(&pf);
        let live = asset_dir.exists()
            && pyfs::scandir(&asset_dir).iter().any(|e| {
                e.is_file
                    && pyfs::stem_of(&e.name) == stem
                    && (IMAGE_EXTS.contains(&e.ext_lower().as_str()) || geo::is_geo_cache(&e.name))
            });
        if !live && fs::remove_file(&pf).is_ok() {
            removed += 1;
        }
    }
    let mut dirs = pyfs::walk_subdirs(&previews_root, &|_| false);
    dirs.sort_by_cached_key(|d| std::cmp::Reverse(pyfs::path_key(d)));
    for d in dirs {
        if fs::read_dir(&d).map(|mut it| it.next().is_none()).unwrap_or(false) {
            let _ = fs::remove_dir(&d);
        }
    }
    removed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alpha_is_premultiplied() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.png");
        let mut img = image::RgbaImage::new(3, 1);
        img.put_pixel(0, 0, image::Rgba([200, 100, 50, 255]));
        img.put_pixel(1, 0, image::Rgba([200, 100, 50, 0]));
        img.put_pixel(2, 0, image::Rgba([200, 100, 50, 128]));
        img.save(&path).unwrap();
        let rgb = decode_rgb8(&path).unwrap();
        assert_eq!(rgb.get_pixel(0, 0).0, [200, 100, 50]);
        assert_eq!(rgb.get_pixel(1, 0).0, [0, 0, 0]);
        assert_eq!(rgb.get_pixel(2, 0).0, [100, 50, 25]);
    }

    #[test]
    fn thumbnail_size_matches_pil() {
        // PIL: Image.new("RGB", (w, h)).thumbnail((512, 512)) → .size
        assert_eq!(thumb_size(4096, 4096, 512), Some((512, 512)));
        assert_eq!(thumb_size(4096, 2048, 512), Some((512, 256)));
        assert_eq!(thumb_size(1000, 3000, 512), Some((171, 512)));
        assert_eq!(thumb_size(3000, 1000, 512), Some((512, 171)));
        assert_eq!(thumb_size(64, 64, 512), None);
        assert_eq!(thumb_size(600, 100, 512), Some((512, 85)));
        assert_eq!(thumb_size(513, 7, 512), Some((512, 7)));
        assert_eq!(thumb_size(7, 513, 512), Some((7, 512)));
        assert_eq!(thumb_size(1023, 1025, 512), Some((511, 512)));
    }
}
