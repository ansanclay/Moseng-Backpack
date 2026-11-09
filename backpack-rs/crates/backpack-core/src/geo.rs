//! Lightweight probes + preview cards for geometry caches (.bgeo / .vdb / …)
//! — port of `backpack/core/geo_probe.py`.
//!
//! Never loads a full cache: probes read bounded byte ranges only. `.vdb`
//! headers and ASCII `.geo` counts are parsed best-effort; small ASCII `.geo`
//! files get a real point-cloud render, everything else an info card.
//! Sequences (`name.1001.ext`) get one thumbnail, for the middle frame.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, OnceLock};

use ab_glyph::{Font, FontVec, GlyphId, PxScale, ScaleFont, point};
use image::{Rgb, RgbImage};
use regex::Regex;
use serde_json::Value;

use crate::preview::save_jpeg;
use crate::pyfs;

/// Longest-match-first: "fire.1001.bgeo.sc" must strip ".bgeo.sc", not ".sc".
pub const GEO_CACHE_SUFFIXES: &[&str] = &[".bgeo.sc", ".bgeo.gz", ".vdb.sc", ".bgeo", ".vdb", ".geo", ".sc"];

const VDB_MAGIC: &[u8; 8] = b"\x20BDV\x00\x00\x00\x00";
const BJSON_MAGIC: &[u8; 6] = b"\x7fbJSON";
const MAX_CLOUD_POINTS: usize = 50_000;
const GEO_FULL_PARSE_LIMIT: u64 = 32 * 1024 * 1024;
const CARD: u32 = 512;

pub fn cache_suffix(name: &str) -> &'static str {
    let low = name.to_lowercase();
    GEO_CACHE_SUFFIXES.iter().find(|s| low.ends_with(*s)).copied().unwrap_or("")
}

pub fn is_geo_cache(name: &str) -> bool {
    !cache_suffix(name).is_empty()
}

pub fn geo_kind(name: &str) -> &'static str {
    match cache_suffix(name) {
        ".vdb" => "OpenVDB volume",
        ".vdb.sc" => "OpenVDB volume (compressed)",
        ".geo" => "Houdini geometry (ASCII)",
        ".bgeo" => "Houdini geometry (binary)",
        ".bgeo.sc" => "Houdini geometry (blosc)",
        ".bgeo.gz" => "Houdini geometry (gzip)",
        ".sc" => "Compressed cache",
        _ => "Geometry cache",
    }
}

// ── Sequence detection ──────────────────────────────────────────────────────

static SEQ_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(?P<base>.+?)[._](?P<frame>[0-9]{3,6})$").unwrap());

#[derive(Clone, Debug, PartialEq)]
pub struct SequenceInfo {
    pub base: String,
    pub suffix: &'static str,
    pub start: i64,
    pub end: i64,
    pub count: usize,
    /// Middle frame — the only thumbnail target.
    pub representative: PathBuf,
}

impl SequenceInfo {
    pub fn summary(&self) -> String {
        format!("{}-{} ({} frames)", self.start, self.end, self.count)
    }
}

/// 'fire.1001.bgeo.sc' → ('fire', 1001, '.bgeo.sc'); None if not a frame.
fn split_frame(name: &str) -> Option<(String, i64, &'static str)> {
    let suffix = cache_suffix(name);
    if suffix.is_empty() {
        return None;
    }
    let keep = name.chars().count().checked_sub(suffix.chars().count())?;
    let head: String = name.chars().take(keep).collect();
    let caps = SEQ_RE.captures(&head)?;
    Some((caps["base"].to_string(), caps["frame"].parse().ok()?, suffix))
}

/// If `path` is one frame of a cache sequence, describe the sequence.
pub fn detect_sequence(path: &Path) -> Option<SequenceInfo> {
    let (base, _, suffix) = split_frame(&pyfs::file_name(path))?;
    let parent = match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
        _ => PathBuf::from("."),
    };
    let mut frames: Vec<(i64, String)> = fs::read_dir(&parent)
        .ok()?
        .flatten()
        .filter_map(|e| {
            let n = e.file_name().to_string_lossy().into_owned();
            let (b, f, s) = split_frame(&n)?;
            (b == base && s == suffix).then_some((f, n))
        })
        .collect();
    if frames.len() < 2 {
        return None;
    }
    frames.sort();
    let mid = frames[frames.len() / 2].1.clone();
    Some(SequenceInfo {
        base,
        suffix,
        start: frames[0].0,
        end: frames[frames.len() - 1].0,
        count: frames.len(),
        representative: parent.join(mid),
    })
}

// ── Probing ─────────────────────────────────────────────────────────────────

#[derive(Clone, Debug, Default)]
pub struct GeoInfo {
    pub path: PathBuf,
    pub kind: &'static str,
    pub size: u64,
    pub point_count: Option<u64>,
    pub prim_count: Option<u64>,
    pub vdb_file_version: Option<u32>,
    pub vdb_lib_version: Option<String>,
    pub grid_names: Vec<String>,
    pub voxel_count: Option<i64>,
    pub note: String,
}

fn read_up_to(f: &mut impl Read, n: u64) -> Vec<u8> {
    let mut buf = Vec::new();
    let _ = f.by_ref().take(n).read_to_end(&mut buf);
    buf
}

/// Bounded-read probe of a cache file. Never fails; problems are logged and
/// reflected in `note` while keeping whatever was parsed.
pub fn probe(path: &Path) -> GeoInfo {
    let name = pyfs::file_name(path);
    let mut info = GeoInfo { path: path.to_path_buf(), kind: geo_kind(&name), ..Default::default() };
    if let Ok(m) = fs::metadata(path) {
        info.size = m.len();
    }
    let low = name.to_lowercase();
    match File::open(path) {
        Ok(mut f) => {
            let head = read_up_to(&mut f, 8);
            if head.starts_with(&VDB_MAGIC[..4]) && low.ends_with(".vdb") {
                if f.seek(SeekFrom::Start(0)).is_ok() {
                    probe_vdb(&mut f, &mut info);
                }
            } else if head.starts_with(BJSON_MAGIC) {
                info.note = "binary stream (counts not parsed)".into();
            } else if low.ends_with(".geo") && f.seek(SeekFrom::Start(0)).is_ok() {
                probe_geo_text(&read_up_to(&mut f, 65536), &mut info);
            }
        }
        Err(e) => {
            log::warn!("geo probe failed for {}: {e}", path.display());
            info.note = "unreadable".into();
        }
    }
    info
}

static POINTCOUNT_RE: LazyLock<regex::bytes::Regex> =
    LazyLock::new(|| regex::bytes::Regex::new(r#"(?-u)"pointcount"\s*,\s*(\d+)"#).unwrap());
static PRIMCOUNT_RE: LazyLock<regex::bytes::Regex> =
    LazyLock::new(|| regex::bytes::Regex::new(r#"(?-u)"primitivecount"\s*,\s*(\d+)"#).unwrap());

fn capture_u64(re: &regex::bytes::Regex, head: &[u8]) -> Option<u64> {
    let m = re.captures(head)?.get(1)?;
    std::str::from_utf8(m.as_bytes()).ok()?.parse().ok()
}

/// Sniff point/prim counts from the head of an ASCII Houdini `.geo` file.
fn probe_geo_text(head: &[u8], info: &mut GeoInfo) {
    if let Some(n) = capture_u64(&POINTCOUNT_RE, head) {
        info.point_count = Some(n);
    }
    if let Some(n) = capture_u64(&PRIMCOUNT_RE, head) {
        info.prim_count = Some(n);
    }
}

/// Abort of VDB header parsing (validation surprise).
struct Stop(String);

fn stop<T>(msg: impl Into<String>) -> Result<T, Stop> {
    Err(Stop(msg.into()))
}

fn exact(f: &mut File, n: u64, what: &str) -> Result<Vec<u8>, Stop> {
    let b = read_up_to(f, n);
    if b.len() as u64 != n { stop(what) } else { Ok(b) }
}

fn rd_u32(f: &mut File) -> Result<u32, Stop> {
    let b = exact(f, 4, "truncated u32")?;
    Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

fn rd_u64(f: &mut File) -> Result<u64, Stop> {
    let b = exact(f, 8, "truncated u64")?;
    Ok(u64::from_le_bytes(b.try_into().unwrap_or([0; 8])))
}

fn rd_str(f: &mut File, max_len: u32) -> Result<String, Stop> {
    let n = rd_u32(f)?;
    if n > max_len {
        return stop(format!("string len {n}"));
    }
    let b = exact(f, n as u64, "truncated string")?;
    Ok(String::from_utf8_lossy(&b).into_owned())
}

/// Best-effort OpenVDB header / grid-descriptor parse (bounded, validated).
fn probe_vdb(f: &mut File, info: &mut GeoInfo) {
    if let Err(Stop(msg)) = parse_vdb(f, info) {
        log::info!("vdb header partially parsed for {} ({msg})", pyfs::file_name(&info.path));
        if info.note.is_empty() {
            info.note = "partial header".into();
        }
    }
}

fn parse_vdb(f: &mut File, info: &mut GeoInfo) -> Result<(), Stop> {
    if exact(f, 8, "bad magic")?.as_slice() != VDB_MAGIC {
        return stop("bad magic");
    }
    let file_version = rd_u32(f)?;
    if !(100..=2000).contains(&file_version) {
        return stop(format!("implausible file version {file_version}"));
    }
    info.vdb_file_version = Some(file_version);
    if file_version >= 211 {
        let (major, minor) = (rd_u32(f)?, rd_u32(f)?);
        if major > 100 || minor > 1000 {
            return stop("implausible library version");
        }
        info.vdb_lib_version = Some(format!("{major}.{minor}"));
    }
    let has_offsets = exact(f, 1, "truncated")?[0] != 0;
    if file_version >= 220 {
        exact(f, 1, "truncated compression byte")?; // per-file compression flag
    }
    if file_version >= 224 {
        let uuid = read_up_to(f, 36);
        if uuid.len() != 36 || !uuid.iter().all(|c| c.is_ascii_hexdigit() || *c == b'-') {
            return stop("unexpected uuid layout");
        }
    }
    // File-level metadata map: count, then (name, type, size+bytes) entries.
    let meta_count = rd_u32(f)?;
    if meta_count > 64 {
        return stop(format!("implausible metadata count {meta_count}"));
    }
    for _ in 0..meta_count {
        rd_str(f, 256)?;
        rd_str(f, 64)?;
        let nbytes = rd_u32(f)?;
        if nbytes > 1_000_000 {
            return stop("oversized metadata value");
        }
        f.seek(SeekFrom::Current(nbytes as i64)).map_err(|e| Stop(e.to_string()))?;
    }
    let grid_count = rd_u32(f)?;
    if grid_count > 4096 {
        return stop(format!("implausible grid count {grid_count}"));
    }
    let mut total_voxels: i64 = 0;
    let mut voxels_seen = false;
    for _ in 0..grid_count.min(32) {
        let name = rd_str(f, 512)?;
        rd_str(f, 256)?; // grid type
        info.grid_names.push(name.split('\u{1e}').next().unwrap_or("").to_string());
        if file_version >= 216 {
            rd_str(f, 512)?; // instance parent
        }
        let mut end_pos = None;
        if has_offsets {
            rd_u64(f)?; // grid byte offset
            rd_u64(f)?; // block/tree offset
            end_pos = Some(rd_u64(f)?);
        }
        let gmeta_count = rd_u32(f)?;
        if gmeta_count > 256 {
            return stop("implausible grid metadata count");
        }
        for _ in 0..gmeta_count {
            let mname = rd_str(f, 256)?;
            let mtype = rd_str(f, 64)?;
            let nbytes = rd_u32(f)?;
            if nbytes > 1_000_000 {
                return stop("oversized grid metadata value");
            }
            let val = exact(f, nbytes as u64, "truncated grid metadata value")?;
            if mname == "file_voxel_count" && mtype == "int64" && nbytes == 8 {
                total_voxels = total_voxels.saturating_add(i64::from_le_bytes(val.try_into().unwrap_or([0; 8])));
                voxels_seen = true;
            }
        }
        match end_pos {
            Some(end) => {
                if !(end > 0 && end <= info.size) {
                    return stop("bad grid end offset");
                }
                f.seek(SeekFrom::Start(end)).map_err(|e| Stop(e.to_string()))?;
            }
            None => break, // can't skip tree data safely
        }
    }
    if voxels_seen {
        info.voxel_count = Some(total_voxels);
    }
    if grid_count as usize > info.grid_names.len() {
        info.note = format!("+{} more grids", grid_count as usize - info.grid_names.len());
    }
    Ok(())
}

// ── ASCII .geo point extraction (small files only) ──────────────────────────

pub type Bbox = ([f64; 3], [f64; 3]);
/// Sampled point positions and the bbox of all points.
pub type PointCloud = (Vec<[f64; 3]>, Bbox);

/// Houdini JSON uses flat `[key, value, key, value, …]` arrays.
fn pairs(v: &Value) -> Result<HashMap<&str, &Value>, String> {
    let a = v.as_array().filter(|a| a.len() % 2 == 0).ok_or("not a pair list")?;
    Ok(a.chunks(2).filter_map(|kv| kv[0].as_str().map(|k| (k, &kv[1]))).collect())
}

/// Python `float(x)` for JSON values.
fn py_float(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        Value::Bool(b) => Some(*b as u8 as f64),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

/// Point positions + bbox from a small ASCII `.geo` (simple `tuples` /
/// flat `rawpagedata` encodings only); None for anything else.
pub fn load_geo_points(path: &Path, max_points: usize) -> Option<PointCloud> {
    match load_geo_points_inner(path, max_points) {
        Ok(r) => r,
        Err(msg) => {
            log::info!("geo point parse skipped for {} ({msg})", pyfs::file_name(path));
            None
        }
    }
}

fn load_geo_points_inner(path: &Path, max_points: usize) -> Result<Option<PointCloud>, String> {
    if fs::metadata(path).map_err(|e| e.to_string())?.len() > GEO_FULL_PARSE_LIMIT {
        return Ok(None);
    }
    let text = String::from_utf8(fs::read(path).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    let root: Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    let empty = Value::Array(Vec::new());
    let top = pairs(&root)?;
    let attrs = pairs(top.get("attributes").copied().unwrap_or(&empty))?;
    let Some(pt_attrs) = attrs.get("pointattributes").copied().unwrap_or(&empty).as_array() else {
        return Ok(None);
    };
    let mut values = None;
    for attr in pt_attrs {
        let Some(a) = attr.as_array().filter(|a| a.len() == 2) else { continue };
        if pairs(&a[0])?.get("name").and_then(|v| v.as_str()) == Some("P") {
            values = pairs(&a[1])?.get("values").copied();
            break;
        }
    }
    let Some(values) = values else { return Ok(None) };
    let vals = pairs(values)?;
    let mut pts: Vec<[f64; 3]> = Vec::new();
    let coord = |t: &Value, i: usize| t.get(i).and_then(py_float).ok_or_else(|| "bad coordinate".to_string());
    if let Some(tuples) = vals.get("tuples") {
        for t in tuples.as_array().ok_or("tuples not a list")? {
            pts.push([coord(t, 0)?, coord(t, 1)?, coord(t, 2)?]);
        }
    } else if let Some(raw) = vals.get("rawpagedata") {
        let packing_ok = match vals.get("packing") {
            None | Some(Value::Null) => true,
            Some(Value::Array(p)) => p.len() == 1 && py_float(&p[0]) == Some(3.0),
            _ => false,
        };
        if !packing_ok {
            return Ok(None);
        }
        let flat = raw.as_array().ok_or("rawpagedata not a list")?;
        if flat.len() >= 3 {
            for i in (0..flat.len() - 2).step_by(3) {
                let c = |j: usize| py_float(&flat[i + j]).ok_or_else(|| "bad value".to_string());
                pts.push([c(0)?, c(1)?, c(2)?]);
            }
        }
    } else {
        return Ok(None);
    }
    if pts.is_empty() {
        return Ok(None);
    }
    let mut lo = pts[0];
    let mut hi = pts[0];
    for p in &pts {
        for k in 0..3 {
            lo[k] = lo[k].min(p[k]);
            hi[k] = hi[k].max(p[k]);
        }
    }
    if pts.len() > max_points {
        let step = pts.len() / max_points + 1;
        pts = pts.into_iter().step_by(step).collect();
    }
    Ok(Some((pts, (lo, hi))))
}

// ── Rendering ───────────────────────────────────────────────────────────────

const BG: [u8; 3] = [16, 20, 18];
const ACCENT: [u8; 3] = [232, 125, 176]; // the Synapse "cache" pink
const TEXT: [u8; 3] = [222, 225, 218];
const DIM: [u8; 3] = [140, 146, 138];

static FONT: OnceLock<Option<FontVec>> = OnceLock::new();

fn ui_font() -> Option<&'static FontVec> {
    FONT.get_or_init(|| {
        let mut dirs = Vec::new();
        if let Ok(w) = std::env::var("WINDIR") {
            dirs.push(PathBuf::from(w).join("Fonts"));
        }
        dirs.push(PathBuf::from(r"C:\Windows\Fonts"));
        dirs.into_iter()
            .find_map(|d| fs::read(d.join("segoeui.ttf")).ok())
            .and_then(|bytes| FontVec::try_from_vec(bytes).ok())
    })
    .as_ref()
}

/// Draw `text` with its top-left at (x, y); `px` is the em size like PIL's
/// `truetype(size=px)`. Without a system font the text is skipped.
fn draw_text(img: &mut RgbImage, x: f32, y: f32, px: f32, text: &str, color: [u8; 3]) {
    let Some(font) = ui_font() else { return };
    let upem = font.units_per_em().unwrap_or(2048.0);
    let scale = PxScale::from(px * font.height_unscaled() / upem);
    let sf = font.as_scaled(scale);
    let (w, h) = (img.width() as i32, img.height() as i32);
    let mut caret = point(x, y + sf.ascent());
    let mut prev: Option<GlyphId> = None;
    for ch in text.chars() {
        let id = font.glyph_id(ch);
        if let Some(p) = prev {
            caret.x += sf.kern(p, id);
        }
        let glyph = id.with_scale_and_position(scale, caret);
        caret.x += sf.h_advance(id);
        prev = Some(id);
        let Some(og) = font.outline_glyph(glyph) else { continue };
        let b = og.px_bounds();
        og.draw(|gx, gy, cov| {
            let (px_, py_) = (b.min.x as i32 + gx as i32, b.min.y as i32 + gy as i32);
            if px_ >= 0 && py_ >= 0 && px_ < w && py_ < h {
                let p = img.get_pixel_mut(px_ as u32, py_ as u32);
                let a = cov.clamp(0.0, 1.0);
                for c in 0..3 {
                    p[c] = (p[c] as f32 * (1.0 - a) + color[c] as f32 * a).round() as u8;
                }
            }
        });
    }
}

fn fill_rect(img: &mut RgbImage, x0: u32, y0: u32, x1: u32, y1: u32, color: [u8; 3]) {
    for y in y0..=y1.min(img.height() - 1) {
        for x in x0..=x1.min(img.width() - 1) {
            img.put_pixel(x, y, Rgb(color));
        }
    }
}

fn draw_line(img: &mut RgbImage, (x0, y0): (f64, f64), (x1, y1): (f64, f64), color: [u8; 3]) {
    let (mut x, mut y) = (x0.round() as i64, y0.round() as i64);
    let (xe, ye) = (x1.round() as i64, y1.round() as i64);
    let (dx, dy) = ((xe - x).abs(), -(ye - y).abs());
    let (sx, sy) = (if x < xe { 1 } else { -1 }, if y < ye { 1 } else { -1 });
    let mut err = dx + dy;
    loop {
        if x >= 0 && y >= 0 && (x as u32) < img.width() && (y as u32) < img.height() {
            img.put_pixel(x as u32, y as u32, Rgb(color));
        }
        if x == xe && y == ye {
            break;
        }
        let e2 = 2 * err;
        if e2 >= dy {
            err += dy;
            x += sx;
        }
        if e2 <= dx {
            err += dx;
            y += sy;
        }
    }
}

/// `f"{n:,}"`
fn thousands(n: i128) -> String {
    let digits = n.unsigned_abs().to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    if n < 0 { format!("-{out}") } else { out }
}

fn human_size(n: u64) -> String {
    let mut v = n as f64;
    for (i, unit) in ["B", "KB", "MB", "GB", "TB"].iter().enumerate() {
        if v < 1024.0 || *unit == "TB" {
            return if i == 0 { format!("{v:.0} {unit}") } else { format!("{v:.1} {unit}") };
        }
        v /= 1024.0;
    }
    format!("{n} B")
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max { s.to_string() } else { s.chars().take(max - 1).chain(['…']).collect() }
}

/// Text info card (used when no point cloud is renderable).
pub fn render_card(info: &GeoInfo, seq: Option<&SequenceInfo>, out_path: &Path) -> bool {
    let mut img = RgbImage::from_pixel(CARD, CARD, Rgb(BG));
    fill_rect(&mut img, 0, 0, CARD, 6, ACCENT);
    let name = pyfs::file_name(&info.path);
    let ext = match cache_suffix(&name).trim_start_matches('.').to_uppercase() {
        e if e.is_empty() => "CACHE".to_string(),
        e => e,
    };
    draw_text(&mut img, 32.0, 60.0, 44.0, &ext, ACCENT);
    draw_text(&mut img, 32.0, 128.0, 22.0, info.kind, TEXT);

    let mut lines = vec![truncate(&name, 40)];
    if let Some(s) = seq {
        lines.push(format!("Sequence  {}", s.summary()));
    }
    if let Some(pc) = info.point_count {
        let prims = match info.prim_count {
            Some(p) if p > 0 => format!(" · {} prims", thousands(p as i128)),
            _ => String::new(),
        };
        lines.push(format!("{} points{prims}", thousands(pc as i128)));
    }
    if let Some(v) = info.voxel_count {
        lines.push(format!("{} voxels", thousands(v as i128)));
    }
    if !info.grid_names.is_empty() {
        let shown = info.grid_names.iter().take(4).cloned().collect::<Vec<_>>().join(", ");
        lines.push(format!("Grids: {shown}{}", if info.grid_names.len() > 4 { " …" } else { "" }));
    }
    if let Some(lib) = &info.vdb_lib_version {
        lines.push(format!("OpenVDB {lib} (file v{})", info.vdb_file_version.unwrap_or(0)));
    }
    if info.size > 0 {
        lines.push(human_size(info.size));
    }
    if !info.note.is_empty() {
        lines.push(info.note.clone());
    }
    let mut y = 190.0;
    for line in &lines {
        draw_text(&mut img, 32.0, y, 17.0, line, if y > 220.0 { DIM } else { TEXT });
        y += 30.0;
    }
    save_jpeg(&img, out_path)
}

/// Orthographic bbox wireframe + point cloud.
pub fn render_point_cloud(
    points: &[[f64; 3]],
    bbox: &Bbox,
    info: &GeoInfo,
    seq: Option<&SequenceInfo>,
    out_path: &Path,
) -> bool {
    let (w, h) = (CARD as f64, CARD as f64);
    let mut img = RgbImage::from_pixel(CARD, CARD, Rgb(BG));
    let ([x0, y0, z0], [x1, y1, z1]) = *bbox;
    let (cx, cy, cz) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0, (z0 + z1) / 2.0);
    let span = (x1 - x0).max(y1 - y0).max(z1 - z0);
    let span = if span == 0.0 { 1.0 } else { span };
    let (az, el) = ((-35.0f64).to_radians(), 22.0f64.to_radians());
    let (ca, sa, ce, se) = (az.cos(), az.sin(), el.cos(), el.sin());
    let scale = (w.min(h) * 0.72) / span;
    let proj = |p: [f64; 3]| -> (f64, f64) {
        let (x, y, z) = (p[0] - cx, p[1] - cy, p[2] - cz);
        let u = x * ca - z * sa;
        let wv = x * sa + z * ca;
        let v = y * ce - wv * se;
        (w / 2.0 + u * scale, h / 2.0 + 30.0 - v * scale)
    };
    let mut corners = Vec::with_capacity(8);
    for xx in [x0, x1] {
        for yy in [y0, y1] {
            for zz in [z0, z1] {
                corners.push([xx, yy, zz]);
            }
        }
    }
    for i in 0..corners.len() {
        for j in i + 1..corners.len() {
            let diff = (0..3).filter(|&k| corners[i][k] != corners[j][k]).count();
            if diff == 1 {
                draw_line(&mut img, proj(corners[i]), proj(corners[j]), [70, 78, 72]);
            }
        }
    }
    for p in points {
        let (u, v) = proj(*p);
        if (0.0..w).contains(&u) && (0.0..h).contains(&v) {
            img.put_pixel(u as u32, v as u32, Rgb([200, 220, 235]));
        }
    }
    fill_rect(&mut img, 0, 0, CARD, 6, ACCENT);
    let mut label = pyfs::file_name(&info.path);
    if let Some(s) = seq {
        label.push_str(&format!("   ·   {}", s.summary()));
    }
    draw_text(&mut img, 16.0, h as f32 - 58.0, 17.0, &truncate(&label, 52), TEXT);
    let sub = match info.point_count {
        Some(pc) if pc > 0 => format!("{} points", thousands(pc as i128)),
        _ => format!("{} pts (sampled)", thousands(points.len() as i128)),
    };
    draw_text(&mut img, 16.0, h as f32 - 32.0, 17.0, &sub, DIM);
    save_jpeg(&img, out_path)
}

/// 512 px thumbnail for a cache file: point cloud when the format allows a
/// cheap parse (ASCII `.geo`), info card otherwise.
pub fn generate_geo_preview(path: &Path, out_path: &Path, seq: Option<&SequenceInfo>) -> bool {
    let info = probe(path);
    if pyfs::file_name(path).to_lowercase().ends_with(".geo")
        && let Some((pts, bbox)) = load_geo_points(path, MAX_CLOUD_POINTS)
    {
        return render_point_cloud(&pts, &bbox, &info, seq, out_path);
    }
    render_card(&info, seq, out_path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn number_formatting_matches_python() {
        assert_eq!(thousands(1234567), "1,234,567");
        assert_eq!(thousands(999), "999");
        assert_eq!(human_size(64), "64 B");
        assert_eq!(human_size(1536), "1.5 KB");
        assert_eq!(truncate("abcdef", 4), "abc…");
    }
}
