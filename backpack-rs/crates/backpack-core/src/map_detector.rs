//! PBR map sub-type detection and material grouping — port of
//! `backpack/core/map_detector.py`. Keyword table order, regexes and the
//! dict-ordering semantics of `group_into_materials` are reproduced exactly.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::LazyLock;

use indexmap::IndexMap;
use regex::Regex;

use crate::pyfs;

/// Keyword → sub_type, in the Python dict's insertion order (the compound
/// fallback depends on it as a stable-sort tiebreaker).
const KW: &[(&str, &str)] = &[
    // Albedo / Base Color
    ("albedo", "albedo"),
    ("diffuse", "albedo"),
    ("diff", "albedo"),
    ("basecolor", "albedo"),
    ("base_color", "albedo"),
    ("base", "albedo"),
    ("color", "albedo"),
    ("colour", "albedo"),
    ("col", "albedo"),
    ("col1", "albedo"),
    ("bc", "albedo"),
    ("d", "albedo"),
    // Normal
    ("normal", "normal"),
    ("nrm", "normal"),
    ("nor", "normal"),
    ("nml", "normal"),
    ("norm", "normal"),
    ("normalgl", "normal"),
    ("normaldx", "normal"),
    ("normalmap", "normal"),
    ("n", "normal"),
    // Roughness
    ("roughness", "roughness"),
    ("rough", "roughness"),
    ("rgh", "roughness"),
    ("r", "roughness"),
    // Metallic
    ("metallic", "metallic"),
    ("metalness", "metallic"),
    ("metal", "metallic"),
    ("met", "metallic"),
    ("mtl", "metallic"),
    ("m", "metallic"),
    // Specular
    ("specular", "specular"),
    ("spec", "specular"),
    ("spc", "specular"),
    // Reflection (inverted specular)
    ("refl", "reflection"),
    ("reflection", "reflection"),
    ("reflect", "reflection"),
    ("reflectivity", "reflection"),
    // Displacement / Height
    ("displacement", "displacement"),
    ("displace", "displacement"),
    ("disp", "displacement"),
    ("dis", "displacement"),
    ("height", "displacement"),
    ("hgt", "displacement"),
    ("h", "displacement"),
    // Bump
    ("bump", "bump"),
    ("bmp", "bump"),
    // Ambient Occlusion
    ("ao", "ao"),
    ("ambientocclusion", "ao"),
    ("ambient_occlusion", "ao"),
    ("occlusion", "ao"),
    ("occ", "ao"),
    // Emissive
    ("emissive", "emissive"),
    ("emission", "emissive"),
    ("emit", "emissive"),
    ("glow", "emissive"),
    ("emm", "emissive"),
    // Opacity / Alpha
    ("opacity", "opacity"),
    ("alpha", "opacity"),
    ("transparency", "opacity"),
    ("transparent", "opacity"),
    ("trans", "opacity"),
    ("mask", "opacity"),
    // Gloss
    ("gloss", "gloss"),
    ("glossiness", "gloss"),
    ("gls", "gloss"),
    // Translucency / SSS
    ("translucency", "translucency"),
    ("translucent", "translucency"),
    ("sss", "translucency"),
    ("subsurface", "translucency"),
    // Cavity / Curvature / Fuzz
    ("cavity", "cavity"),
    ("curvature", "curvature"),
    ("curv", "curvature"),
    ("fuzz", "fuzz"),
    ("fuzziness", "fuzz"),
];

/// Human-readable labels (also the set of "known" sub-types).
pub const SUB_TYPE_LABEL: &[(&str, &str)] = &[
    ("albedo", "Albedo / Base Color"),
    ("normal", "Normal Map"),
    ("roughness", "Roughness"),
    ("metallic", "Metallic"),
    ("specular", "Specular"),
    ("reflection", "Reflection (inv. Specular)"),
    ("displacement", "Displacement / Height"),
    ("bump", "Bump"),
    ("ao", "Ambient Occlusion"),
    ("emissive", "Emissive"),
    ("opacity", "Opacity / Alpha"),
    ("gloss", "Gloss"),
    ("translucency", "Translucency / SSS"),
    ("cavity", "Cavity"),
    ("curvature", "Curvature"),
    ("fuzz", "Fuzz"),
];

/// Preferred display order in UI.
pub const PREFERRED_ORDER: &[&str] = &[
    "albedo",
    "normal",
    "roughness",
    "metallic",
    "specular",
    "reflection",
    "ao",
    "displacement",
    "bump",
    "emissive",
    "opacity",
    "translucency",
    "gloss",
    "cavity",
    "curvature",
    "fuzz",
];

static KW_MAP: LazyLock<HashMap<&'static str, &'static str>> = LazyLock::new(|| KW.iter().copied().collect());

/// `sorted(_KW.items(), key=lambda x: -len(x[0]))` — Python's sort is stable.
static KW_BY_LEN_DESC: LazyLock<Vec<(&'static str, &'static str)>> = LazyLock::new(|| {
    let mut v: Vec<_> = KW.to_vec();
    v.sort_by_key(|(k, _)| std::cmp::Reverse(k.chars().count()));
    v
});

static RESOLUTION_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?:[_\-\s]\d+[KkMm])+$").unwrap());
// NOTE: `[Aa]` is required — "_V1" does NOT match (the Python comment says it
// does; the regex is the source of truth).
static VARIANT_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[_\-\s][Vv][Aa][Rr]?\d+$").unwrap());
static LOD_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[_\-\s][Ll][Oo][Dd]\d+$").unwrap());
static SPLIT_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[_\-\s]+").unwrap());

pub fn label_for(sub: &str) -> Option<&'static str> {
    SUB_TYPE_LABEL.iter().find(|(k, _)| *k == sub).map(|(_, v)| *v)
}

pub fn is_known_sub_type(key: &str) -> bool {
    SUB_TYPE_LABEL.iter().any(|(k, _)| *k == key)
}

/// Strip LOD, variant and resolution suffixes (in that order).
pub fn clean_stem(stem: &str) -> String {
    let s = LOD_RE.replace_all(stem, "");
    let s = VARIANT_RE.replace_all(&s, "");
    RESOLUTION_RE.replace_all(&s, "").into_owned()
}

fn split_parts(stem: &str) -> Vec<&str> {
    SPLIT_RE.split(stem).filter(|p| !p.is_empty()).collect()
}

/// Index (last→first) of the sub-type keyword part; single-letter codes only
/// count as the final part.
fn keyword_index(parts: &[&str]) -> Option<(usize, &'static str)> {
    let last = parts.len().checked_sub(1)?;
    for i in (0..=last).rev() {
        let word = parts[i].to_lowercase();
        if let Some(sub) = KW_MAP.get(word.as_str()) {
            if word.chars().count() == 1 && i != last {
                continue;
            }
            return Some((i, sub));
        }
    }
    None
}

/// PBR sub-type from a filename or stem, or "" when unknown.
pub fn detect_sub_type(filename_or_stem: &str) -> &'static str {
    let stem = if filename_or_stem.contains('.') {
        pyfs::stem_of(pyfs::last_component(filename_or_stem))
    } else {
        filename_or_stem
    };
    let clean = clean_stem(stem);
    let parts = split_parts(&clean);
    if parts.is_empty() {
        return "";
    }
    if let Some((_, sub)) = keyword_index(&parts) {
        return sub;
    }
    // Compound-keyword fallback ("basecolor", "normalgl", "ambientocclusion")
    let lower = clean.to_lowercase();
    for (kw, sub) in KW_BY_LEN_DESC.iter() {
        if kw.chars().count() <= 1 {
            continue;
        }
        if lower.contains(kw) {
            return sub;
        }
    }
    ""
}

/// Strip the sub-type keyword + trailing suffixes; return the base name.
pub fn extract_base_name(stem: &str) -> String {
    let clean = clean_stem(stem);
    let parts = split_parts(&clean);
    if parts.is_empty() {
        return stem.to_string();
    }
    match keyword_index(&parts) {
        Some((idx, _)) if idx > 0 => {
            let base = reconstruct_prefix(stem, &parts, idx);
            if base.is_empty() { stem.to_string() } else { base }
        }
        _ => clean.clone(),
    }
}

/// Re-join the first `up_to` parts using the separator from `original`.
/// Indices are code points, exactly like the Python slicing.
fn reconstruct_prefix(original: &str, parts: &[&str], up_to: usize) -> String {
    let prefix = &parts[..up_to];
    if prefix.is_empty() {
        return String::new();
    }
    let lo = original.to_lowercase();
    let tl = parts[up_to].to_lowercase();
    if let Some(byte_idx) = lo.find(&tl) {
        let char_idx = lo[..byte_idx].chars().count();
        if char_idx > 0 {
            let head: String = original.chars().take(char_idx).collect();
            return head.trim_end_matches(['_', '-', '.', ' ']).to_string();
        }
    }
    prefix.join("_")
}

pub type MaterialGroups = IndexMap<String, IndexMap<String, PathBuf>>;

pub const GROUP_IMAGE_EXTS: &[&str] =
    &[".png", ".jpg", ".jpeg", ".tif", ".tiff", ".tga", ".bmp", ".exr", ".hdr", ".tx"];

/// Group a flat list of image paths into `{base: {sub_type: path}}`.
/// Unrecognised files are keyed by their stem; files named like the group
/// (or like their parent folder) become `"preview"`.
pub fn group_into_materials(files: &[PathBuf]) -> MaterialGroups {
    let mut groups: MaterialGroups = IndexMap::new();
    for f in files {
        let ext = pyfs::ext_lower(f);
        if !GROUP_IMAGE_EXTS.contains(&ext.as_str()) {
            continue;
        }
        let stem = pyfs::stem(f);
        let sub = detect_sub_type(&stem);
        let mut base = if !sub.is_empty() { extract_base_name(&stem) } else { clean_stem(&stem) };
        if base.is_empty() {
            base = stem.clone();
        }
        let key = if sub.is_empty() { stem.clone() } else { sub.to_string() };
        groups.entry(base).or_default().insert(key, f.clone());
    }

    // Post-pass: a file whose clean stem equals the group name is a preview.
    for (base_name, maps) in groups.iter_mut() {
        let keys: Vec<String> = maps.keys().cloned().collect();
        for key in keys {
            if is_known_sub_type(&key) {
                continue;
            }
            let Some(path) = maps.get(&key) else { continue };
            if clean_stem(&pyfs::stem(path)).to_lowercase() == base_name.to_lowercase() {
                let v = maps.shift_remove(&key).unwrap();
                maps.insert("preview".to_string(), v);
            }
        }
    }

    // Also: MaterialFolder/MaterialFolder.jpg → preview (first match only).
    for (_, maps) in groups.iter_mut() {
        let keys: Vec<String> = maps.keys().cloned().collect();
        for key in keys {
            if key == "preview" {
                continue;
            }
            let Some(path) = maps.get(&key) else { continue };
            let parent_name = path.parent().map(pyfs::file_name).unwrap_or_default();
            if !parent_name.is_empty() && clean_stem(&pyfs::stem(path)).to_lowercase() == parent_name.to_lowercase() {
                let v = maps.shift_remove(&key).unwrap();
                maps.insert("preview".to_string(), v);
                break;
            }
        }
    }
    groups
}

/// Known sub-types in PREFERRED_ORDER, then the rest sorted by key.
pub fn sort_maps(maps: &IndexMap<String, PathBuf>) -> Vec<(String, PathBuf)> {
    let mut out: Vec<(String, PathBuf)> =
        PREFERRED_ORDER.iter().filter_map(|k| maps.get(*k).map(|p| (k.to_string(), p.clone()))).collect();
    let mut extras: Vec<(String, PathBuf)> = maps
        .iter()
        .filter(|(k, _)| !PREFERRED_ORDER.contains(&k.as_str()))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    extras.sort();
    out.extend(extras);
    out
}
