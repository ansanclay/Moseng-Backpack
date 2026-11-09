//! Regex tables and small helpers ported from `backpack/constants.py`.

use std::sync::LazyLock;

use regex::Regex;

/// `constants.IMAGE_EXTENSIONS`
pub const IMAGE_EXTENSIONS: &[&str] = &[".png", ".jpg", ".jpeg", ".tif", ".tiff", ".tga", ".bmp", ".exr", ".hdr"];

/// Legacy `SUB_TYPE_PATTERNS` (first match wins) — the scanner's fallback
/// after `map_detector`.
static LEGACY_SUB_TYPE: LazyLock<Vec<(Regex, &'static str)>> = LazyLock::new(|| {
    [
        (r"(diffuse|diff|albedo|base_?color|col)", "albedo"),
        (r"(normal|nrm|nor|nml|norm)", "normal"),
        (r"(rough|roughness|rgh)", "roughness"),
        (r"(metal|metallic|metalness|met)", "metallic"),
        (r"(spec|specular)", "specular"),
        (r"(refl|reflection|reflect|reflectivity)", "reflection"),
        (r"(disp|displacement|height)", "displacement"),
        (r"(bump)", "bump"),
        (r"(ao|ambient_?occ|occlusion)", "ao"),
        (r"(emissive|emission|glow)", "emissive"),
        (r"(opacity|alpha|mask|transparency)", "opacity"),
        (r"(gloss|glossiness)", "gloss"),
        (r"(cavity)", "cavity"),
        (r"(curvature|curv)", "curvature"),
        (r"(translucen|sss|subsurface)", "translucency"),
        (r"(fuzz|fuzziness)", "fuzz"),
        (r"(preview|thumb|thumbnail)", "preview"),
    ]
    .iter()
    .map(|(p, sub)| (Regex::new(&format!(r"(?i){p}(?:[_\-\s]|$)")).unwrap(), *sub))
    .collect()
});

/// `QUIXEL_PREVIEW_PATTERNS` (all case-insensitive, `.search`).
static QUIXEL_PREVIEW: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    [r"(?i)preview", r"(?i)_Preview\.", r"(?i)Thumb"].iter().map(|p| Regex::new(p).unwrap()).collect()
});

static HDRI_NAME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)(hdri|hdr|env|sky|panorama|pano|dome)").unwrap());

pub fn legacy_sub_type(stem: &str) -> &'static str {
    LEGACY_SUB_TYPE.iter().find(|(re, _)| re.is_match(stem)).map(|(_, sub)| *sub).unwrap_or("")
}

pub fn is_quixel_preview_name(s: &str) -> bool {
    QUIXEL_PREVIEW.iter().any(|re| re.is_match(s))
}

/// `scanner._is_hdri_name`
pub fn is_hdri_name(stem: &str) -> bool {
    HDRI_NAME.is_match(stem)
}

/// Deterministic hue 0–359 from a tag name (`constants.tag_hue`).
pub fn tag_hue(name: &str) -> u32 {
    name.chars().fold(0u64, |h, ch| (h * 31 + ch as u64) % 360) as u32
}

/// `colorsys.hls_to_rgb`
fn hls_to_rgb(h: f64, l: f64, s: f64) -> (f64, f64, f64) {
    const ONE_THIRD: f64 = 1.0 / 3.0;
    const ONE_SIXTH: f64 = 1.0 / 6.0;
    const TWO_THIRD: f64 = 2.0 / 3.0;
    fn v(m1: f64, m2: f64, hue: f64) -> f64 {
        let hue = hue.rem_euclid(1.0);
        if hue < ONE_SIXTH {
            return m1 + (m2 - m1) * hue * 6.0;
        }
        if hue < 0.5 {
            return m2;
        }
        if hue < TWO_THIRD {
            return m1 + (m2 - m1) * (TWO_THIRD - hue) * 6.0;
        }
        m1
    }
    if s == 0.0 {
        return (l, l, l);
    }
    let m2 = if l <= 0.5 { l * (1.0 + s) } else { l + s - (l * s) };
    let m1 = 2.0 * l - m2;
    (v(m1, m2, h + ONE_THIRD), v(m1, m2, h), v(m1, m2, h - ONE_THIRD))
}

/// Muted tag colour derived from the name (`constants.tag_color_for_name`).
pub fn tag_color_for_name(name: &str) -> String {
    let (r, g, b) = hls_to_rgb(tag_hue(name) as f64 / 360.0, 0.68, 0.25);
    format!("#{:02x}{:02x}{:02x}", (r * 255.0) as i64, (g * 255.0) as i64, (b * 255.0) as i64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tag_colors_match_python() {
        // Reference values computed with backpack.constants (Python).
        assert_eq!(tag_hue("Wood"), 229);
        assert_eq!(tag_color_for_name("Wood"), "#99a0c1");
        assert_eq!(tag_color_for_name("Metal"), "#b4c199");
        assert_eq!(tag_color_for_name("Stone"), "#a5c199");
        assert_eq!(tag_hue("Favorites"), 47);
        assert_eq!(tag_color_for_name("Favorites"), "#c1b899");
    }

    #[test]
    fn legacy_patterns_first_match_wins() {
        assert_eq!(legacy_sub_type("rock_col"), "albedo");
        assert_eq!(legacy_sub_type("x_preview"), "preview");
        assert_eq!(legacy_sub_type("nothing"), "");
    }
}
