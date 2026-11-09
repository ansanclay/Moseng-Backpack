//! Explorer filtering / sorting — the pure logic of `LibrarySession`'s
//! `_apply_explorer` (tags AND-match with a virtual "Favorites" tag,
//! resolution chips, PBR completeness, search, natural/size sort and the
//! "latest scene version only" collapse).

use std::cmp::Ordering;
use std::collections::HashMap;
use std::path::Path;
use std::sync::LazyLock;

use regex::Regex;

use crate::pyfs;
use crate::resolution::detect_resolution_tag;
use crate::scanner::{ScannedAsset, ScannedMaterial};

pub const FAVORITES_TAG: &str = "Favorites";

#[derive(Clone, Debug, Default, PartialEq)]
pub struct FilterState {
    pub tags: Vec<String>,
    pub resolutions: Vec<String>,
    pub complete_only: bool,
}

impl FilterState {
    pub fn is_empty(&self) -> bool {
        self.tags.is_empty() && self.resolutions.is_empty() && !self.complete_only
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SortMode {
    #[default]
    Name,
    /// Largest first (materials: sum of their maps).
    Size,
}

pub fn match_tags(item_tags: &[String], is_fav: bool, active: &[String]) -> bool {
    active.iter().all(|t| if t == FAVORITES_TAG { is_fav } else { item_tags.contains(t) })
}

/// `query` must already be lower-cased (the session stores it that way).
pub fn match_search(query: &str, name: &str, tags: &[String], notes: &str, extra: &str) -> bool {
    query.is_empty()
        || name.to_lowercase().contains(query)
        || notes.to_lowercase().contains(query)
        || extra.to_lowercase().contains(query)
        || tags.iter().any(|t| t.to_lowercase().contains(query))
}

pub fn match_resolution_mat(mat: &ScannedMaterial, active: &[String]) -> bool {
    active.is_empty()
        || mat.maps.iter().any(|a| detect_resolution_tag(&a.filename).is_some_and(|t| active.contains(&t)))
}

pub fn match_resolution_asset(asset: &ScannedAsset, active: &[String]) -> bool {
    active.is_empty() || detect_resolution_tag(&asset.filename).is_some_and(|t| active.contains(&t))
}

/// A run of decimal digits compared by numeric value (no overflow).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Num(String);

impl Num {
    fn new(digits: &str) -> Self {
        let t = digits.trim_start_matches('0');
        Num(if t.is_empty() { "0".into() } else { t.into() })
    }
}

impl Ord for Num {
    fn cmp(&self, other: &Self) -> Ordering {
        self.0.len().cmp(&other.0.len()).then_with(|| self.0.cmp(&other.0))
    }
}

impl PartialOrd for Num {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum NatPart {
    Text(String),
    Num(Num),
}

/// `tuple(int(t) if t.isdigit() else t.lower() for t in re.split(r"(\d+)", s))`
/// — always text, num, text, …, text.
pub fn natural_key(s: &str) -> Vec<NatPart> {
    let mut out = Vec::new();
    let mut text = String::new();
    let mut chars = s.chars().peekable();
    while let Some(&c) = chars.peek() {
        if c.is_ascii_digit() {
            out.push(NatPart::Text(std::mem::take(&mut text).to_lowercase()));
            let mut digits = String::new();
            while let Some(&d) = chars.peek().filter(|d| d.is_ascii_digit()) {
                digits.push(d);
                chars.next();
            }
            out.push(NatPart::Num(Num::new(&digits)));
        } else {
            text.push(c);
            chars.next();
        }
    }
    out.push(NatPart::Text(text.to_lowercase()));
    out
}

static VER_TOKEN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)[._\-]?v\d+").unwrap());
static BAK_TOKEN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)[._\-]?bak\d+").unwrap());
static DIGITS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[0-9]+").unwrap());

/// Group key for "latest" collapsing: `Shot_v001_bak3` → `shot`.
pub fn scene_group_key(stem: &str) -> String {
    let s = VER_TOKEN.replace_all(stem, "");
    let s = BAK_TOKEN.replace_all(&s, "");
    s.trim_matches(|c| "._- ".contains(c)).to_lowercase()
}

/// Keep only the latest version/backup of each scene file (newest mtime,
/// version/backup numbers break ties); other assets pass through. Returns
/// indices into `assets` from `candidates`, in result order.
pub fn collapse_latest(assets: &[ScannedAsset], candidates: &[usize]) -> Vec<usize> {
    /// (parent folder, scene group key)
    type Group = (String, String);
    /// (mtime, version/backup numbers) — higher wins.
    type Rank = (f64, Vec<Num>);
    let mut result = Vec::new();
    let mut order: Vec<Group> = Vec::new();
    let mut best: HashMap<Group, (Rank, usize)> = HashMap::new();
    for &i in candidates {
        let a = &assets[i];
        if a.asset_type != "scene" {
            result.push(i);
            continue;
        }
        let stem = pyfs::stem(&a.path);
        let parent = a.path.parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
        let key = (parent, scene_group_key(&stem));
        let mtime = pyfs::stat_mtime(&a.path).unwrap_or(0.0);
        let nums: Vec<Num> = DIGITS.find_iter(&stem).map(|m| Num::new(m.as_str())).collect();
        let rank = (mtime, nums);
        let replace = match best.get(&key) {
            None => {
                order.push(key.clone());
                true
            }
            Some((cur, _)) => rank.partial_cmp(cur) == Some(Ordering::Greater),
        };
        if replace {
            best.insert(key, (rank, i));
        }
    }
    result.extend(order.iter().map(|k| best[k].1));
    result
}

/// Indices of the items that pass the filters, in display order.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct View {
    pub materials: Vec<usize>,
    pub assets: Vec<usize>,
}

impl View {
    pub fn len(&self) -> usize {
        self.materials.len() + self.assets.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// Filter + sort an Explorer's scan results. `size_of` supplies (cached)
/// file sizes for the size sort.
pub fn apply(
    mats: &[ScannedMaterial],
    assets: &[ScannedAsset],
    filter: &FilterState,
    search_lower: &str,
    sort: SortMode,
    latest_only: bool,
    size_of: &mut dyn FnMut(&Path) -> u64,
) -> View {
    let mut vm: Vec<usize> = (0..mats.len())
        .filter(|&i| {
            let m = &mats[i];
            match_tags(&m.meta.tags, m.meta.favorite, &filter.tags)
                && match_resolution_mat(m, &filter.resolutions)
                && (!filter.complete_only || m.is_complete)
                && match_search(search_lower, &m.name, &m.meta.tags, &m.meta.notes, &m.meta.surface_type)
        })
        .collect();
    let mut va: Vec<usize> = (0..assets.len())
        .filter(|&i| {
            let a = &assets[i];
            match_tags(&a.meta.tags, a.meta.favorite, &filter.tags)
                && match_resolution_asset(a, &filter.resolutions)
                && match_search(search_lower, &a.filename, &a.meta.tags, &a.meta.notes, &a.sub_type)
        })
        .collect();
    if latest_only {
        va = collapse_latest(assets, &va);
    }
    match sort {
        SortMode::Size => {
            let msize: HashMap<usize, u64> =
                vm.iter().map(|&i| (i, mats[i].maps.iter().map(|m| size_of(&m.path)).sum())).collect();
            vm.sort_by(|a, b| msize[b].cmp(&msize[a]));
            let asize: HashMap<usize, u64> = va.iter().map(|&i| (i, size_of(&assets[i].path))).collect();
            va.sort_by(|a, b| asize[b].cmp(&asize[a]));
        }
        SortMode::Name => {
            vm.sort_by_cached_key(|&i| natural_key(&mats[i].name));
            va.sort_by_cached_key(|&i| natural_key(&assets[i].filename));
        }
    }
    View { materials: vm, assets: va }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn natural_order() {
        let mut v = vec!["bak10", "bak2", "Bak1", "a007", "a7b"];
        v.sort_by_cached_key(|s| natural_key(s));
        assert_eq!(v, vec!["a007", "a7b", "Bak1", "bak2", "bak10"]);
    }

    #[test]
    fn scene_keys() {
        assert_eq!(scene_group_key("Balance_Shot_v001_bak1"), "balance_shot");
        assert_eq!(scene_group_key("Shot_v003"), "shot");
    }

    #[test]
    fn tags_and_favorites() {
        let tags = vec!["stone".to_string()];
        assert!(match_tags(&tags, false, &[]));
        assert!(match_tags(&tags, true, &["stone".into(), FAVORITES_TAG.into()]));
        assert!(!match_tags(&tags, false, &[FAVORITES_TAG.into()]));
        assert!(!match_tags(&tags, true, &["wood".into()]));
    }
}
