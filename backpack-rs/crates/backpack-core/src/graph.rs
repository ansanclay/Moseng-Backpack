//! Synapse graph construction — the data half of the Python `SynapseView`
//! (`_rebuild`): nodes, links, caps and display categories. Layout physics
//! and drawing live in the app.
//!
//! Every item is a node. Folder links (structure) tie each item to its
//! folder and folders up to the common ancestor of all items; tag links tie
//! items to one hub per tag (plus a virtual "Favorites" hub).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use crate::pyfs;
use crate::scanner::{ScannedAsset, ScannedMaterial};

/// Item-leaf cap (most-connected items are kept).
pub const MAX_ITEMS: usize = 140;
/// Item-leaf ceiling with "Show all connections".
pub const SHOW_ALL_MAX: usize = 300;
/// Folder-node ceiling (folders come from ALL items).
pub const FOLDER_MAX: usize = 300;
pub const MAX_FOLDER_DEPTH: usize = 24;

/// Cache extensions, matched against the end of the file name.
pub const CACHE_EXTS: &[&str] = &["bgeo.sc", "bgeo.gz", "vdb.sc", "bgeo", "vdb", "sim", "geo", "pc", "sc"];
/// Legend order of display categories.
pub const TYPE_ORDER: &[&str] = &["material", "texture", "model", "scene", "cache", "hdri", "gobo", "backup", "other"];
/// Folder nodes and structural links.
pub const FOLDER_COLOR: &str = "#7C8794";

pub fn type_color(category: &str) -> &'static str {
    match category {
        "material" => "#5BC0A8",
        "texture" => "#5FB4E6",
        "hdri" => "#B98AE6",
        "gobo" => "#E6C24A",
        "model" => "#7FCB6B",
        "scene" => "#E8883A",
        "cache" => "#E87DB0",
        "backup" => "#7E848C",
        _ => "#9AA0A6",
    }
}

pub fn type_label(category: &str) -> &'static str {
    match category {
        "material" => "Materials",
        "texture" => "Images",
        "hdri" => "HDRI",
        "gobo" => "Gobos",
        "model" => "Models",
        "scene" => "Scene files",
        "cache" => "Caches",
        "backup" => "Backups",
        _ => "Other",
    }
}

/// Display category: a `*backup*` folder wins, then a cache extension,
/// otherwise the item's own type.
pub fn category(base_type: &str, path: &Path, is_folder: bool) -> String {
    let folder = if is_folder { Some(path) } else { path.parent() };
    if folder.is_some_and(|f| f.components().any(|c| c.as_os_str().to_string_lossy().to_lowercase().contains("backup")))
    {
        return "backup".into();
    }
    if !is_folder {
        let low = pyfs::file_name(path).to_lowercase();
        if CACHE_EXTS.iter().any(|e| low.ends_with(&format!(".{e}"))) {
            return "cache".into();
        }
    }
    base_type.to_string()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NodeKind {
    Tag,
    Folder,
    Material,
    Asset,
}

impl NodeKind {
    pub fn as_str(self) -> &'static str {
        match self {
            NodeKind::Tag => "tag",
            NodeKind::Folder => "folder",
            NodeKind::Material => "material",
            NodeKind::Asset => "asset",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct GraphNode {
    pub label: String,
    pub kind: NodeKind,
    /// Folder path (folders) or item path (materials/assets); None for tags.
    pub path: Option<PathBuf>,
    /// Display category for items ("" for tags and folders).
    pub category: String,
    pub degree: usize,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Graph {
    pub nodes: Vec<GraphNode>,
    /// (a, b, structural)
    pub edges: Vec<(usize, usize, bool)>,
    /// Items in the folder / items graphed.
    pub total: usize,
    pub shown: usize,
    pub folder_count: usize,
    /// Categories of the graphed items.
    pub present: HashSet<String>,
}

/// `os.path.commonpath` (Windows: case-insensitive, result keeps the first
/// path's case); None for mixed drives / mixed absolute-relative paths.
fn common_path(paths: &[PathBuf]) -> Option<PathBuf> {
    use std::path::Component;
    let split = |p: &Path| -> (String, Vec<String>) {
        let mut head = String::new();
        let mut rest = Vec::new();
        for c in p.components() {
            match c {
                Component::Prefix(_) | Component::RootDir => head.push_str(&c.as_os_str().to_string_lossy()),
                Component::CurDir => {}
                other => rest.push(other.as_os_str().to_string_lossy().into_owned()),
            }
        }
        (head, rest)
    };
    let first = paths.first()?;
    let (head0, rest0) = split(first);
    let lowered: Vec<(String, Vec<String>)> = paths
        .iter()
        .map(|p| {
            let (h, r) = split(p);
            (pyfs::normcase(&h), r.iter().map(|s| pyfs::normcase(s)).collect())
        })
        .collect();
    if lowered.iter().any(|(h, _)| *h != lowered[0].0) {
        return None;
    }
    let mut n = rest0.len();
    for (_, r) in &lowered {
        n = n.min(r.iter().zip(&lowered[0].1).take_while(|(a, b)| a == b).count());
    }
    let mut out = PathBuf::from(head0);
    for c in &rest0[..n] {
        out.push(c);
    }
    Some(out)
}

struct Raw<'a> {
    kind: NodeKind,
    label: &'a str,
    tags: &'a [String],
    favorite: bool,
    category: String,
    path: &'a Path,
}

/// Build the graph of a folder's scan results.
pub fn build_graph(materials: &[ScannedMaterial], assets: &[ScannedAsset], show_all: bool) -> Graph {
    let mut raw: Vec<Raw> = materials
        .iter()
        .map(|m| Raw {
            kind: NodeKind::Material,
            label: &m.name,
            tags: &m.meta.tags,
            favorite: m.meta.favorite,
            category: category("material", &m.path, true),
            path: &m.path,
        })
        .collect();
    raw.extend(assets.iter().map(|a| Raw {
        kind: NodeKind::Asset,
        label: &a.filename,
        tags: &a.meta.tags,
        favorite: a.meta.favorite,
        category: category(if a.asset_type.is_empty() { "other" } else { &a.asset_type }, &a.path, false),
        path: &a.path,
    }));
    let total = raw.len();

    let mut g = Graph { total, ..Default::default() };
    let mut edge_set: HashSet<(usize, usize, bool)> = HashSet::new();
    let mut tag_idx: HashMap<String, usize> = HashMap::new();
    let mut folder_idx: HashMap<PathBuf, usize> = HashMap::new();

    fn link(g: &mut Graph, set: &mut HashSet<(usize, usize, bool)>, a: usize, b: usize, structural: bool) {
        if set.insert((a, b, structural)) {
            g.edges.push((a, b, structural));
            g.nodes[a].degree += 1;
            g.nodes[b].degree += 1;
        }
    }
    fn folder_node(g: &mut Graph, idx: &mut HashMap<PathBuf, usize>, path: &Path) -> Option<usize> {
        if let Some(&i) = idx.get(path) {
            return Some(i);
        }
        if idx.len() >= FOLDER_MAX {
            return None;
        }
        let i = g.nodes.len();
        idx.insert(path.to_path_buf(), i);
        let name = match pyfs::file_name(path) {
            n if n.is_empty() => path.to_string_lossy().into_owned(),
            n => n,
        };
        g.nodes.push(GraphNode {
            label: name.replace('_', " "),
            kind: NodeKind::Folder,
            path: Some(path.to_path_buf()),
            category: String::new(),
            degree: 0,
        });
        Some(i)
    }
    let parent_of = |p: &Path| p.parent().map(Path::to_path_buf).unwrap_or_else(|| PathBuf::from("."));

    // Folder backbone stops at the common ancestor of ALL item folders.
    let parents: Vec<PathBuf> = raw.iter().map(|t| parent_of(t.path)).collect();
    let common = common_path(&parents);

    // 1) The full folder structure from ALL items (independent of the cap).
    for parent in &parents {
        folder_node(&mut g, &mut folder_idx, parent);
        let mut cur = parent.clone();
        let mut steps = 0;
        while let Some(common) = &common {
            if cur == *common || steps >= MAX_FOLDER_DEPTH {
                break;
            }
            let Some(up) = cur.parent().map(Path::to_path_buf) else { break };
            let pi = folder_node(&mut g, &mut folder_idx, &up);
            let ci = folder_idx.get(&cur).copied();
            if let (Some(pi), Some(ci)) = (pi, ci) {
                link(&mut g, &mut edge_set, ci, pi, true);
            }
            cur = up;
            steps += 1;
        }
    }
    g.folder_count = folder_idx.len();

    // 2) Item leaves are capped (they dominate the O(n²) layout cost).
    let cap = if show_all { SHOW_ALL_MAX } else { MAX_ITEMS };
    let mut order: Vec<usize> = (0..raw.len()).collect();
    if total > cap {
        let weight = |t: &Raw| t.tags.len() + t.favorite as usize;
        order.sort_by(|&a, &b| weight(&raw[b]).cmp(&weight(&raw[a])));
        order.truncate(cap);
    }
    g.shown = order.len();

    // 3) Items + tag hubs, linked to their folder nodes.
    for i in order {
        let t = &raw[i];
        g.present.insert(t.category.clone());
        let idx = g.nodes.len();
        g.nodes.push(GraphNode {
            label: t.label.to_string(),
            kind: t.kind,
            path: Some(t.path.to_path_buf()),
            category: t.category.clone(),
            degree: 0,
        });
        let fav = t.favorite.then(|| crate::filter::FAVORITES_TAG.to_string());
        for tag in t.tags.iter().cloned().chain(fav) {
            let ti = match tag_idx.get(&tag) {
                Some(&ti) => ti,
                None => {
                    let ti = g.nodes.len();
                    g.nodes.push(GraphNode {
                        label: tag.clone(),
                        kind: NodeKind::Tag,
                        path: None,
                        category: String::new(),
                        degree: 0,
                    });
                    tag_idx.insert(tag, ti);
                    ti
                }
            };
            link(&mut g, &mut edge_set, idx, ti, false);
        }
        if let Some(fi) = folder_node(&mut g, &mut folder_idx, &parent_of(t.path)) {
            link(&mut g, &mut edge_set, idx, fi, true);
        }
    }
    g
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn categories() {
        assert_eq!(category("scene", Path::new("D:/p/backup/shot_v001.hip"), false), "backup");
        assert_eq!(category("texture", Path::new("D:/p/cache/fire.1001.bgeo.sc"), false), "cache");
        assert_eq!(category("texture", Path::new("D:/p/a.png"), false), "texture");
        assert_eq!(category("material", Path::new("D:/p/Old_Backups/Rock"), true), "backup");
    }

    #[test]
    fn common_path_like_ntpath() {
        let p = |s: &str| PathBuf::from(s);
        if cfg!(windows) {
            assert_eq!(common_path(&[p("D:/a/b/c"), p("D:/a/b/d"), p("d:/A/b")]), Some(p("D:/a/b")));
            assert_eq!(common_path(&[p("D:/a"), p("E:/a")]), None);
        } else {
            // posixpath: case counts.
            assert_eq!(common_path(&[p("/m/a/b/c"), p("/m/a/b/d"), p("/m/a/b")]), Some(p("/m/a/b")));
            assert_eq!(common_path(&[p("/m/a/b"), p("/m/A/b")]), Some(p("/m")));
        }
    }
}
