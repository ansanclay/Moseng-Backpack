//! Products (caches and exports) and media (renders, playblasts): what a
//! project's scenes write out, grouped into versioned items.
//!
//! Files in a role folder are first grouped into frame sequences
//! (`fire.1001.bgeo.sc` … `fire.1240.bgeo.sc`) or single files. A version
//! comes from the nearest `v###` folder (`bake/fire/v003/…`) or else from a
//! version token in the name (`fire_v003.1001.bgeo.sc`).
//!
//! * A **product** is one name in one place: every version of
//!   `bake/fire/fire.####.bgeo.sc`.
//! * A **media** item is a render: with version folders, everything inside
//!   one version folder is that version's layers (AOVs:
//!   `render/shot/v002/beauty/…`, `…/v002/depth/…`); without them, each
//!   image sequence or movie is its own item.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use super::names;
use crate::pyfs;

pub const PRODUCT_EXTS: &[&str] = &[
    ".bgeo.sc", ".bgeo.gz", ".bgeo", ".geo", ".vdb", ".vdb.sc", ".sc", ".abc", ".usd", ".usda", ".usdc", ".usdz",
    ".fbx", ".obj", ".rs", ".ass", ".ply", ".drc", ".gltf", ".glb",
];
pub const IMAGE_EXTS: &[&str] = &[".exr", ".png", ".jpg", ".jpeg", ".tif", ".tiff", ".dpx", ".hdr", ".tga", ".bmp"];
pub const VIDEO_EXTS: &[&str] = &[".mp4", ".mov", ".avi", ".mkv", ".webm", ".gif"];

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum OutputKind {
    Product,
    Media,
}

/// A frame sequence, or a single file (`frames` empty).
#[derive(Clone, Debug, PartialEq)]
pub struct FileSet {
    pub dir: PathBuf,
    /// Up to the frame number, separator included (`fire.`); for a single
    /// file, its whole stem.
    pub prefix: String,
    pub ext: String,
    /// Frame numbers, ascending, and their digits' width.
    pub frames: Vec<i64>,
    pub pad: usize,
    pub size: u64,
    pub modified: f64,
}

impl FileSet {
    pub fn is_sequence(&self) -> bool {
        !self.frames.is_empty()
    }

    pub fn path_of(&self, frame: i64) -> PathBuf {
        self.dir.join(format!("{}{:0pad$}{}", self.prefix, frame, self.ext, pad = self.pad))
    }

    /// The first frame, or the file.
    pub fn first(&self) -> PathBuf {
        match self.frames.first() {
            Some(f) => self.path_of(*f),
            None => self.dir.join(format!("{}{}", self.prefix, self.ext)),
        }
    }

    /// `fire.$F4.bgeo.sc` — what Houdini expects in a File SOP.
    pub fn houdini_pattern(&self) -> PathBuf {
        if !self.is_sequence() {
            return self.first();
        }
        let f = if self.pad > 1 { format!("$F{}", self.pad) } else { "$F".into() };
        self.dir.join(format!("{}{f}{}", self.prefix, self.ext))
    }

    /// `fire.####.bgeo.sc`
    pub fn pattern(&self) -> String {
        if self.is_sequence() {
            format!("{}{}{}", self.prefix, "#".repeat(self.pad.max(1)), self.ext)
        } else {
            format!("{}{}", self.prefix, self.ext)
        }
    }

    /// `1001–1240`
    pub fn range(&self) -> Option<(i64, i64)> {
        Some((*self.frames.first()?, *self.frames.last()?))
    }

    pub fn name(&self) -> String {
        names::clean_name(&self.prefix)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct OutputVersion {
    /// `v003`, or empty without a version.
    pub label: String,
    pub key: u32,
    /// (layer name, files); a product has one layer.
    pub layers: Vec<(String, FileSet)>,
    pub modified: f64,
    pub size: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Output {
    pub kind: OutputKind,
    pub name: String,
    /// Where it is, relative to the project (`/`-separated), version
    /// folders left out.
    pub location: String,
    /// Latest first.
    pub versions: Vec<OutputVersion>,
}

impl Output {
    pub fn latest(&self) -> &OutputVersion {
        &self.versions[0]
    }

    /// The file format(s) (`bgeo.sc`, `exr`).
    pub fn format(&self) -> String {
        let mut exts: Vec<String> =
            self.versions[0].layers.iter().map(|(_, s)| s.ext.trim_start_matches('.').to_string()).collect();
        exts.sort();
        exts.dedup();
        exts.join(", ")
    }
}

/// Group the files directly in `dir` into sequences and single files with
/// the given extensions.
fn file_sets(dir: &Path, exts: &[&str]) -> Vec<FileSet> {
    /// (prefix, ext) → ((frame, digits) per file, total size, newest mtime)
    type Frames = (Vec<(i64, usize)>, u64, f64);
    let mut seqs: BTreeMap<(String, String), Frames> = BTreeMap::new();
    let mut singles = Vec::new();
    for e in pyfs::scandir(dir) {
        if !e.is_file || e.name.starts_with('.') {
            continue;
        }
        let ext = names::full_ext(&e.name);
        if !exts.contains(&ext.as_str()) {
            continue;
        }
        let meta = fs::metadata(&e.path).ok();
        let size = meta.as_ref().map_or(0, |m| m.len());
        let modified = meta.as_ref().map_or(0.0, pyfs::mtime_f64);
        match names::split_frame(&e.name) {
            Some((prefix, digits, ext)) => {
                let entry = seqs.entry((prefix, ext)).or_default();
                entry.0.push((digits.parse().unwrap_or(0), digits.len()));
                entry.1 += size;
                entry.2 = entry.2.max(modified);
            }
            None => {
                let prefix = e.name[..e.name.len() - ext.len()].to_string();
                singles.push(FileSet {
                    dir: dir.to_path_buf(),
                    prefix,
                    ext,
                    frames: Vec::new(),
                    pad: 0,
                    size,
                    modified,
                });
            }
        }
    }
    let mut out: Vec<FileSet> = seqs
        .into_iter()
        .map(|((prefix, ext), (mut frames, size, modified))| {
            frames.sort();
            let pad = frames.iter().map(|f| f.1).min().unwrap_or(1);
            let frames = frames.into_iter().map(|f| f.0).collect();
            FileSet { dir: dir.to_path_buf(), prefix, ext, frames, pad, size, modified }
        })
        .collect();
    out.extend(singles);
    out
}

/// The image sequence (or single image / movie) `file` belongs to.
pub fn sequence_of(file: &Path) -> Option<FileSet> {
    let dir = file.parent()?;
    let name = pyfs::file_name(file);
    let exts: Vec<&str> = IMAGE_EXTS.iter().chain(VIDEO_EXTS).copied().collect();
    let sets = file_sets(dir, &exts);
    match names::split_frame(&name) {
        Some((prefix, _, ext)) => sets.into_iter().find(|s| s.is_sequence() && s.prefix == prefix && s.ext == ext),
        None => sets.into_iter().find(|s| !s.is_sequence() && pyfs::same_path(&s.first(), file)),
    }
}

/// Every folder under `root` (itself included), hidden ones and the app's
/// cache left out.
fn folders(root: &Path) -> Vec<PathBuf> {
    let mut out = vec![root.to_path_buf()];
    let mut i = 0;
    while i < out.len() {
        let dir = out[i].clone();
        i += 1;
        if out.len() > 20_000 {
            break;
        }
        let mut subs: Vec<PathBuf> = pyfs::scandir(&dir)
            .into_iter()
            .filter(|e| e.is_dir && !e.name.starts_with('.') && !crate::root::is_app_cache_dir(&e.path))
            .map(|e| e.path)
            .collect();
        subs.sort();
        out.extend(subs);
    }
    out
}

/// The outputs of one role folder (`root`) of `project`.
pub fn collect(project: &Path, root: &Path, kind: OutputKind) -> Vec<Output> {
    let exts: Vec<&str> = match kind {
        OutputKind::Product => PRODUCT_EXTS.to_vec(),
        OutputKind::Media => IMAGE_EXTS.iter().chain(VIDEO_EXTS).copied().collect(),
    };
    // (location, name) → version label → version
    let mut items: BTreeMap<(String, String), BTreeMap<(u32, String), OutputVersion>> = BTreeMap::new();
    for dir in folders(root) {
        let sets = file_sets(&dir, &exts);
        if sets.is_empty() {
            continue;
        }
        let rel: Vec<String> = pyfs::strip_prefix_ci(&dir, project)
            .unwrap_or_default()
            .components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect();
        // The last version folder splits the path: where / version / layer.
        let vpos = rel.iter().rposition(|c| names::version_dir(c).is_some());
        for set in sets {
            let name = set.name();
            let file_version =
                names::parse_version(set.prefix.trim_end_matches(['.', '_', '-'])).filter(|v| v.post.is_empty());
            let (location, item, label, key, layer) = match vpos {
                Some(i) => {
                    let label = rel[i].to_lowercase();
                    let key = names::version_dir(&rel[i]).unwrap_or(0);
                    let mut layer: Vec<&str> = rel[i + 1..].iter().map(String::as_str).collect();
                    let where_ = rel[..i].join("/");
                    match kind {
                        OutputKind::Product => (where_, name.clone(), label, key, name.clone()),
                        OutputKind::Media => {
                            // `beauty/beauty.####.exr` is just "beauty".
                            if !layer.last().is_some_and(|l| l.eq_ignore_ascii_case(&name)) {
                                layer.push(&name);
                            }
                            (where_, String::new(), label, key, layer.join("/"))
                        }
                    }
                }
                None => {
                    let (label, key) = file_version.as_ref().map_or((String::new(), 0), |v| (v.label(), v.major));
                    (rel.join("/"), name.clone(), label, key, name.clone())
                }
            };
            let version = items
                .entry((location, item))
                .or_default()
                .entry((key, label.clone()))
                .or_insert_with(|| OutputVersion { label, key, layers: Vec::new(), modified: 0.0, size: 0 });
            version.modified = version.modified.max(set.modified);
            version.size += set.size;
            version.layers.push((layer, set));
        }
    }
    items
        .into_iter()
        .map(|((location, name), versions)| {
            let name = if name.is_empty() {
                location.rsplit('/').next().filter(|s| !s.is_empty()).unwrap_or("render").to_string()
            } else {
                name
            };
            let mut versions: Vec<OutputVersion> = versions.into_values().collect();
            versions.reverse();
            for v in &mut versions {
                v.layers.sort_by(|a, b| a.0.cmp(&b.0));
            }
            Output { kind, name, location, versions }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn touch(p: &Path) {
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, b"xx").unwrap();
    }

    #[test]
    fn products_by_name_and_version() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path();
        for f in 1001..=1003 {
            touch(&p.join(format!("bake/fire/v001/fire.{f}.bgeo.sc")));
            touch(&p.join(format!("bake/fire/v002/fire.{f}.bgeo.sc")));
        }
        touch(&p.join("bake/mesh/rock_v003.abc"));
        touch(&p.join("bake/mesh/rock_v004.abc"));
        touch(&p.join("bake/mesh/readme.txt"));
        let out = collect(p, &p.join("bake"), OutputKind::Product);
        assert_eq!(out.len(), 2);
        let fire = &out[0];
        assert_eq!(
            (fire.name.as_str(), fire.location.as_str(), fire.format()),
            ("fire", "bake/fire", "bgeo.sc".into())
        );
        assert_eq!(fire.versions.iter().map(|v| v.label.as_str()).collect::<Vec<_>>(), vec!["v002", "v001"]);
        let seq = &fire.latest().layers[0].1;
        assert_eq!((seq.range(), seq.pattern()), (Some((1001, 1003)), "fire.####.bgeo.sc".into()));
        assert!(seq.houdini_pattern().ends_with("fire.$F4.bgeo.sc"));
        let rock = &out[1];
        assert_eq!((rock.name.as_str(), rock.versions[0].label.as_str()), ("rock", "v004"));
    }

    #[test]
    fn media_layers_and_loose_renders() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path();
        for f in 1..=3 {
            touch(&p.join(format!("render/Shot01/v002/beauty/beauty.{f:04}.exr")));
            touch(&p.join(format!("render/Shot01/v002/depth/depth.{f:04}.exr")));
            touch(&p.join(format!("render/Shot01/v001/beauty/beauty.{f:04}.exr")));
            touch(&p.join(format!("render/finalrender/shot_{f:03}.png")));
        }
        touch(&p.join("render/finalrender/edit.mp4"));
        let out = collect(p, &p.join("render"), OutputKind::Media);
        let shot = out.iter().find(|o| o.name == "Shot01").unwrap();
        assert_eq!(shot.versions.len(), 2);
        let layers: Vec<&str> = shot.latest().layers.iter().map(|l| l.0.as_str()).collect();
        assert_eq!(layers, vec!["beauty", "depth"]);
        assert!(out.iter().any(|o| o.name == "shot" && o.latest().layers[0].1.frames.len() == 3));
        assert!(out.iter().any(|o| o.name == "edit" && !o.latest().layers[0].1.is_sequence()));
        let seq = sequence_of(&p.join("render/finalrender/shot_002.png")).unwrap();
        assert_eq!((seq.frames.len(), seq.pad), (3, 3));
        assert!(!sequence_of(&p.join("render/finalrender/edit.mp4")).unwrap().is_sequence());
    }
}
