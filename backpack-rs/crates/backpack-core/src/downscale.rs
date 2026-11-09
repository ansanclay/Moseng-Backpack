//! Resolution downscale — create 2K/1K/512 copies of higher-resolution
//! texture sets. Port of the image half of `backpack/core/downscale.py`
//! (the name helpers live in `resolution.rs`).
//!
//! `name_4K_Albedo.jpg` → `name_2K_Albedo.jpg`; files without a resolution
//! tag, previews/thumbnails and files already at or below the target are
//! skipped, existing targets are never overwritten.

use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use image::{DynamicImage, ImageFormat};
use regex::Regex;

use crate::preview::open_image;
use crate::pyfs;
use crate::resolution::{RESOLUTION_ORDER, detect_resolution_tag, resolution_tag_span};

/// Resolution tag → longest side in pixels.
pub const RESOLUTION_MAP: &[(&str, u32)] = &[("8K", 8192), ("4K", 4096), ("2K", 2048), ("1K", 1024), ("512", 512)];
const IMAGE_EXTS: &[&str] = &[".png", ".jpg", ".jpeg", ".tif", ".tiff", ".tga", ".bmp", ".exr"];

static PREVIEW_OR_THUMB: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)(preview|thumb)").unwrap());

/// The next-smaller tag for "Copy as half resolution" (None below 1K).
pub fn half_resolution(res: &str) -> Option<&'static str> {
    match res.to_uppercase().as_str() {
        "8K" => Some("4K"),
        "4K" => Some("2K"),
        "2K" => Some("1K"),
        "1K" => Some("512"),
        _ => None,
    }
}

fn target_px(res: &str) -> Option<u32> {
    RESOLUTION_MAP.iter().find(|(r, _)| r.eq_ignore_ascii_case(res)).map(|(_, px)| *px)
}

/// Pixel count of a tag for comparisons (`4K` → 4096, `512` → 512).
fn res_px(tag: &str) -> u64 {
    let t = tag.to_uppercase();
    match t.strip_suffix('K') {
        Some(n) => n.parse::<u64>().unwrap_or(0) * 1024,
        None => t.parse().unwrap_or(0),
    }
}

fn has_image_ext(path: &Path) -> bool {
    IMAGE_EXTS.contains(&pyfs::ext_lower(path).as_str())
}

fn image_files(folder: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> =
        pyfs::scandir(folder).into_iter().filter(|e| e.is_file && has_image_ext(&e.path)).map(|e| e.path).collect();
    files.sort_by_cached_key(|p| pyfs::path_key(p));
    files
}

/// Resolution from the actual pixel size (≥7680 → 8K … ≥960 → 1K).
pub fn detect_resolution_from_image(path: &Path) -> Option<&'static str> {
    let (w, h) = image::image_dimensions(path).ok()?;
    match w.max(h) {
        n if n >= 7680 => Some("8K"),
        n if n >= 3840 => Some("4K"),
        n if n >= 1920 => Some("2K"),
        n if n >= 960 => Some("1K"),
        _ => None,
    }
}

/// Resolution variants present in a material folder, smallest first; from
/// file names, else from the first image's pixel size.
pub fn get_available_resolutions(folder: &Path) -> Vec<String> {
    let files = image_files(folder);
    let mut found: Vec<String> = files.iter().filter_map(|f| detect_resolution_tag(&pyfs::file_name(f))).collect();
    if found.is_empty() {
        found.extend(files.first().and_then(|f| detect_resolution_from_image(f)).map(String::from));
    }
    RESOLUTION_ORDER.iter().filter(|r| found.iter().any(|f| f == *r)).map(|r| r.to_string()).collect()
}

/// `sdxkdfwa_4K_Albedo.jpg` + `2K` → `sdxkdfwa_2K_Albedo.jpg`; without a tag
/// the target is inserted before the extension.
pub fn downscale_target_name(filename: &str, target_res: &str) -> String {
    match resolution_tag_span(filename) {
        Some(r) => format!("{}{target_res}{}", &filename[..r.start], &filename[r.end..]),
        None => format!("{}_{target_res}{}", pyfs::stem_of(filename), pyfs::suffix_of(filename)),
    }
}

/// Resize `src` so its longest side is `target`, save next to it as `dst`.
/// Ok(None) when the image is already that small; Ok(Some(path)) with the
/// path actually written (TGA/BMP/EXR are written as PNG).
fn downscale_file(src: &Path, dst: &Path, target: u32) -> Result<Option<PathBuf>, String> {
    let img = open_image(src).ok_or_else(|| "cannot decode image".to_string())?;
    let (w, h) = (img.width(), img.height());
    let scale = target as f64 / w.max(h) as f64;
    if scale >= 1.0 {
        return Ok(None);
    }
    let (nw, nh) = (((w as f64) * scale) as u32, ((h as f64) * scale) as u32);
    let resized = img.resize_exact(nw.max(1), nh.max(1), FilterType::Lanczos3);
    let mut out = dst.to_path_buf();
    let result = match pyfs::ext_lower(dst).as_str() {
        ".jpg" | ".jpeg" => {
            let file = std::fs::File::create(&out).map_err(|e| e.to_string())?;
            let enc = JpegEncoder::new_with_quality(std::io::BufWriter::new(file), 90);
            let gray = matches!(
                resized,
                DynamicImage::ImageLuma8(_)
                    | DynamicImage::ImageLumaA8(_)
                    | DynamicImage::ImageLuma16(_)
                    | DynamicImage::ImageLumaA16(_)
            );
            if gray { resized.to_luma8().write_with_encoder(enc) } else { resized.to_rgb8().write_with_encoder(enc) }
        }
        ".png" => resized.save_with_format(&out, ImageFormat::Png),
        ".tif" | ".tiff" => resized.save_with_format(&out, ImageFormat::Tiff),
        _ => {
            out = out.with_extension("png");
            let png = match resized {
                DynamicImage::ImageRgb32F(_) | DynamicImage::ImageRgba32F(_) => {
                    DynamicImage::ImageRgba16(resized.to_rgba16())
                }
                other => other,
            };
            png.save_with_format(&out, ImageFormat::Png)
        }
    };
    result.map(|_| Some(out)).map_err(|e| e.to_string())
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct DownscaleReport {
    pub created: Vec<PathBuf>,
    pub errors: Vec<String>,
}

/// Downscale every tagged texture in a material folder to `target_res`.
pub fn downscale_material(folder: &Path, target_res: &str) -> DownscaleReport {
    let mut report = DownscaleReport::default();
    let Some(target) = target_px(target_res) else {
        report.errors.push(format!("Unknown resolution: {target_res}"));
        return report;
    };
    for f in image_files(folder) {
        let name = pyfs::file_name(&f);
        if PREVIEW_OR_THUMB.is_match(pyfs::stem_of(&name)) {
            continue;
        }
        let Some(src_tag) = detect_resolution_tag(&name) else { continue };
        if res_px(&src_tag) <= res_px(target_res) {
            continue;
        }
        let dst = folder.join(downscale_target_name(&name, target_res));
        if dst.exists() {
            continue;
        }
        match downscale_file(&f, &dst, target) {
            Ok(Some(path)) => report.created.push(path),
            Ok(None) => {}
            Err(e) => report.errors.push(format!("{name}: {e}")),
        }
    }
    report
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_steps() {
        assert_eq!(downscale_target_name("sdxkdfwa_4K_Albedo.jpg", "2K"), "sdxkdfwa_2K_Albedo.jpg");
        assert_eq!(downscale_target_name("Rock_4k.png", "1K"), "Rock_1K.png");
        assert_eq!(downscale_target_name("plain.png", "2K"), "plain_2K.png");
        assert_eq!(half_resolution("4k"), Some("2K"));
        assert_eq!(half_resolution("512"), None);
        assert!(res_px("8K") > res_px("4K") && res_px("1K") > res_px("512"));
    }

    #[test]
    fn downscales_a_tagged_set() {
        let tmp = tempfile::TempDir::new().unwrap();
        let dir = tmp.path();
        image::RgbImage::from_pixel(2048, 1024, image::Rgb([200, 10, 10]))
            .save(dir.join("Rock_2K_Albedo.jpg"))
            .unwrap();
        image::RgbImage::from_pixel(2048, 2048, image::Rgb([128, 128, 255]))
            .save(dir.join("Rock_2K_Normal.png"))
            .unwrap();
        image::RgbImage::from_pixel(64, 64, image::Rgb([0, 0, 0])).save(dir.join("Rock_Preview.png")).unwrap();
        assert_eq!(get_available_resolutions(dir), vec!["2K"]);

        let report = downscale_material(dir, "1K");
        assert!(report.errors.is_empty(), "{:?}", report.errors);
        assert_eq!(report.created.len(), 2);
        assert_eq!(image::image_dimensions(dir.join("Rock_1K_Albedo.jpg")).unwrap(), (1024, 512));
        assert_eq!(image::image_dimensions(dir.join("Rock_1K_Normal.png")).unwrap(), (1024, 1024));
        assert_eq!(get_available_resolutions(dir), vec!["1K", "2K"]);
        // Existing targets are kept, nothing below the target is touched.
        assert!(downscale_material(dir, "1K").created.is_empty());
    }
}
