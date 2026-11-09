//! Resolution tags in names (`_4K`, `-2k`, ` 512`) — the string helpers of
//! `backpack/core/downscale.py`. The patterns use look-around, hence
//! fancy-regex.

use std::sync::LazyLock;

use fancy_regex::Regex;

static RES: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)(?:^|(?<=[_\-\s]))(\d+K|512)(?=[_\-\s.]|$)").unwrap());
static RES_STRIP: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)[_\-\s](\d+K|512)(?=[_\-\s.]|$)").unwrap());

/// Display order of resolution tags (smallest first).
pub const RESOLUTION_ORDER: &[&str] = &["512", "1K", "2K", "4K", "8K"];

/// `Rock_Mossy_4K` → `Rock_Mossy`; `vbjblgkcg_4K_surface_ms` → `vbjblgkcg_surface_ms`.
pub fn strip_resolution_suffix(name: &str) -> String {
    RES_STRIP.replace_all(name, "").trim_matches(|c| c == '_' || c == '-' || c == ' ').to_string()
}

/// The resolution tag (upper-cased, e.g. `4K`) in a filename, if any.
pub fn detect_resolution_tag(filename: &str) -> Option<String> {
    let caps = RES.captures(filename).ok().flatten()?;
    Some(caps.get(1)?.as_str().to_uppercase())
}

/// Byte range of the resolution tag in `filename` (what `detect_resolution_tag` reads).
pub fn resolution_tag_span(filename: &str) -> Option<std::ops::Range<usize>> {
    let caps = RES.captures(filename).ok().flatten()?;
    caps.get(1).map(|m| m.range())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_and_detect() {
        assert_eq!(strip_resolution_suffix("Rock_Mossy_4K"), "Rock_Mossy");
        assert_eq!(strip_resolution_suffix("vbjblgkcg_4K_surface_ms"), "vbjblgkcg_surface_ms");
        assert_eq!(strip_resolution_suffix("Asphalt 01 [8K]"), "Asphalt 01 [8K]");
        assert_eq!(detect_resolution_tag("acg_4k_Albedo.jpg").as_deref(), Some("4K"));
        assert_eq!(detect_resolution_tag("4K_surface_ms").as_deref(), Some("4K"));
        assert_eq!(detect_resolution_tag("noise_pattern_4K.png").as_deref(), Some("4K"));
        assert_eq!(detect_resolution_tag("rock_512.png").as_deref(), Some("512"));
        assert_eq!(detect_resolution_tag("rock.png"), None);
        assert_eq!(detect_resolution_tag("x4K.png"), None);
    }
}
