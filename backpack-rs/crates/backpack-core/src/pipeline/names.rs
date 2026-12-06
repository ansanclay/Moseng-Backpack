//! Parsing the names pipelines give files: version tokens (`_v001`,
//! `_v02_20`) and frame numbers (`fire.1001.bgeo.sc`, `beauty_0042.exr`).

use std::sync::LazyLock;

use regex::Regex;

use crate::geo;

/// The last `v<digits>` token of a stem, with an optional `_<digits>` minor.
static VERSION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^(?P<pre>.*?)(?P<sep>[._\-]?)v(?P<major>\d{1,5})(?:(?P<msep>[._\-])(?P<minor>\d{1,4}))?(?P<post>(?:[._\-\s].*)?)$")
        .unwrap()
});
/// A whole path component that is a version (`v001`, `V2`).
static VERSION_DIR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^v(\d{1,5})$").unwrap());
static BACKUP: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)[._\-]bak\d+$").unwrap());

/// `Balance_Shot_01_Base_v001` → base `Balance_Shot_01_Base`, version 1.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Versioned {
    /// Everything before the version token (separator excluded).
    pub pre: String,
    /// The separator before the `v` (`_`, `.`, `-` or nothing).
    pub sep: String,
    pub major: u32,
    /// Digits as written, for padding (`001` → 3).
    pub width: usize,
    pub minor: Option<(String, u32, usize)>,
    /// Anything after the version (`_E_Props`).
    pub post: String,
}

impl Versioned {
    /// `v001`, `v02_20`
    pub fn label(&self) -> String {
        let mut s = format!("v{:0w$}", self.major, w = self.width);
        if let Some((sep, n, w)) = &self.minor {
            s.push_str(&format!("{sep}{n:0w$}"));
        }
        s
    }

    /// What versions of the same file share (`Shot{v}_E_Props`).
    pub fn group(&self) -> String {
        format!("{}{}{{v}}{}", self.pre, self.sep, self.post)
    }

    /// The stem of the version after this one (the minor if there is one,
    /// else the major, keeps its padding).
    pub fn next_stem(&self) -> String {
        let mut next = self.clone();
        match &mut next.minor {
            Some((_, n, _)) => *n += 1,
            None => next.major += 1,
        }
        next.stem()
    }

    pub fn stem(&self) -> String {
        format!("{}{}{}{}", self.pre, self.sep, self.label(), self.post)
    }

    /// For ordering: (major, minor).
    pub fn key(&self) -> (u32, u32) {
        (self.major, self.minor.as_ref().map_or(0, |m| m.1))
    }
}

pub fn parse_version(stem: &str) -> Option<Versioned> {
    let c = VERSION.captures(stem)?;
    let major = &c["major"];
    // `v` must start the token: `Rev2` or `nv3` are words, not versions.
    let pre = &c["pre"];
    let sep = &c["sep"];
    if sep.is_empty() && pre.chars().last().is_some_and(|ch| ch.is_alphanumeric()) {
        return None;
    }
    Some(Versioned {
        pre: pre.to_string(),
        sep: sep.to_string(),
        major: major.parse().ok()?,
        width: major.len(),
        minor: c.name("minor").and_then(|m| Some((c["msep"].to_string(), m.as_str().parse().ok()?, m.as_str().len()))),
        post: c["post"].to_string(),
    })
}

/// `v003` as a folder name → 3.
pub fn version_dir(name: &str) -> Option<u32> {
    VERSION_DIR.captures(name)?[1].parse().ok()
}

/// A backup copy such as `Shot_v001_bak12`.
pub fn is_backup(stem: &str) -> bool {
    BACKUP.is_match(stem)
}

/// The extension a file is known by, compound ones included (`.bgeo.sc`).
pub fn full_ext(name: &str) -> String {
    let geo = geo::cache_suffix(name);
    if !geo.is_empty() {
        return geo.to_string();
    }
    name.rfind('.').map(|i| name[i..].to_lowercase()).unwrap_or_default()
}

/// `fire.1001.bgeo.sc` → (`fire.`, `1001`, `.bgeo.sc`): the prefix (its
/// separator kept), the frame digits and the extension. `None` without a
/// frame number of 2+ digits right before the extension, or when the name
/// is nothing but a number and an extension.
pub fn split_frame(name: &str) -> Option<(String, String, String)> {
    let ext = full_ext(name);
    let head = &name[..name.len() - ext.len()];
    let digits = head.chars().rev().take_while(char::is_ascii_digit).count();
    if digits < 2 {
        return None;
    }
    let (prefix, frame) = head.split_at(head.len() - digits);
    // `shot_v003.hip` is a version, not a frame.
    if prefix.to_lowercase().ends_with('v') && parse_version(head).is_some() {
        return None;
    }
    Some((prefix.to_string(), frame.to_string(), ext))
}

/// A frame prefix as a name: separators and a trailing version token gone
/// (`beauty_v002.` → `beauty`).
pub fn clean_name(prefix: &str) -> String {
    let t = prefix.trim_end_matches(['.', '_', '-', ' ']);
    let t = match parse_version(t) {
        Some(v) if v.post.is_empty() => v.pre,
        _ => t.to_string(),
    };
    let t = t.trim_matches(['.', '_', '-', ' ']).to_string();
    if t.is_empty() { "untitled".into() } else { t }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_as_people_write_them() {
        let v = parse_version("Balance_Shot_01_Base_v001").unwrap();
        assert_eq!(
            (v.pre.as_str(), v.major, v.label(), v.group()),
            ("Balance_Shot_01_Base", 1, "v001".into(), "Balance_Shot_01_Base_{v}".into())
        );
        assert_eq!(v.next_stem(), "Balance_Shot_01_Base_v002");
        let v = parse_version("FaultDestruction_Base_v10").unwrap();
        assert_eq!(v.next_stem(), "FaultDestruction_Base_v11");
        let v = parse_version("26Q4_MagicCastle_Quilt_v02_20_E_Props").unwrap();
        assert_eq!((v.key(), v.label(), v.post.as_str()), ((2, 20), "v02_20".into(), "_E_Props"));
        assert_eq!(v.next_stem(), "26Q4_MagicCastle_Quilt_v02_21_E_Props");
        assert!(parse_version("Tateng_Shot01_Grass").is_none());
        assert!(parse_version("Ta-teng_Shot01_RND").is_none());
        assert_eq!(version_dir("v003"), Some(3));
        assert!(is_backup("Fluid_and_Foam_Base_v001_bak12"));
    }

    #[test]
    fn frames_and_names() {
        assert_eq!(split_frame("fire.1001.bgeo.sc"), Some(("fire.".into(), "1001".into(), ".bgeo.sc".into())));
        assert_eq!(split_frame("beauty_v002_0042.exr"), Some(("beauty_v002_".into(), "0042".into(), ".exr".into())));
        assert_eq!(split_frame("shot_v003.hip"), None);
        assert_eq!(split_frame("mesh.abc"), None);
        assert_eq!(clean_name("beauty_v002_"), "beauty");
        assert_eq!(clean_name("fire."), "fire");
        assert_eq!(full_ext("x.VDB"), ".vdb");
    }
}
