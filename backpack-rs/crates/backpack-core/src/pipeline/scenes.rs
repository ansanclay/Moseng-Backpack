//! Scene files and their versions.
//!
//! A scene *group* is every version of one file in one folder
//! (`Rubix_Base_v001.hip`, `…_v002.hiplc`, … — a version may exist in
//! several formats of the same app). Groups belong to an *entity*: the
//! shot or asset folder directly inside a scenes / assets role folder
//! (`work/<Shot>/…`, `asset/<Asset>/…`). Between the entity and the file
//! lies the *task* path (`0001/hip`), whose first folder named like a
//! department gives the group's department.
//!
//! What a version is for — comment, who saved it, when — is kept in
//! `<project>/cache/versions/<scene folder>/<group>.json`.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use indexmap::IndexMap;
use serde::{Deserialize, Serialize};

use super::config::PipelineConfig;
use super::names::{self, Versioned};
use crate::pyfs;
use crate::root;

/// The applications scenes belong to: (id, display name, folder token for
/// new scenes, extensions — the first is the one new scenes get).
pub const DCCS: &[(&str, &str, &str, &[&str])] = &[
    ("houdini", "Houdini", "hip", &[".hip", ".hiplc", ".hipnc"]),
    ("blender", "Blender", "blend", &[".blend"]),
    ("c4d", "Cinema 4D", "c4d", &[".c4d"]),
    ("maya", "Maya", "maya", &[".ma", ".mb"]),
    ("nuke", "Nuke", "nuke", &[".nk", ".nknc"]),
    ("max", "3ds Max", "max", &[".max"]),
    ("aftereffects", "After Effects", "aep", &[".aep"]),
    ("substance", "Substance", "spp", &[".spp", ".sbs"]),
];

pub fn dcc_of(ext: &str) -> Option<&'static str> {
    DCCS.iter().find(|(_, _, _, exts)| exts.contains(&ext)).map(|(id, ..)| *id)
}

pub fn dcc_name(id: &str) -> &'static str {
    DCCS.iter().find(|d| d.0 == id).map_or("Other", |d| d.1)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum EntityKind {
    Shot,
    Asset,
}

/// What a version is for.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct VersionInfo {
    pub comment: String,
    pub user: String,
    /// Seconds since 1970 (UTC).
    pub time: f64,
    /// The version this one was made from, if any.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub from: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SceneVersion {
    /// `v001`, or empty for a file without a version.
    pub label: String,
    pub key: (u32, u32),
    /// Every file of this version (one per format), newest first.
    pub files: Vec<PathBuf>,
    pub modified: f64,
    pub size: u64,
    pub info: Option<VersionInfo>,
}

impl SceneVersion {
    /// The file to open: the newest of its formats.
    pub fn path(&self) -> &Path {
        &self.files[0]
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct SceneGroup {
    pub kind: EntityKind,
    pub entity: String,
    /// Between the entity folder and the file (`0001/hip`), `/`-separated.
    pub task: String,
    pub department: String,
    pub dcc: &'static str,
    pub dir: PathBuf,
    /// The version-less name (`Rubix_Base_{v}`).
    pub group: String,
    /// Latest first.
    pub versions: Vec<SceneVersion>,
}

impl SceneGroup {
    pub fn latest(&self) -> &SceneVersion {
        &self.versions[0]
    }

    /// `Rubix_Base` — the group without its version placeholder.
    pub fn title(&self) -> String {
        // `Quilt_{v}_E_Props` → `Quilt_E_Props`: one separator where the version was.
        let (before, after) = self.group.split_once("{v}").unwrap_or((&self.group, ""));
        let sep = ['_', '.', '-', ' '];
        let t = if after.starts_with(sep) && before.ends_with(sep) {
            format!("{}{}", before.trim_end_matches(sep), after)
        } else {
            format!("{before}{after}")
        };
        let t = t.trim_matches(sep);
        if t.is_empty() { self.group.clone() } else { t.to_string() }
    }

    /// Where the version after the latest goes (same folder, same format).
    pub fn next_version_path(&self) -> PathBuf {
        let latest = self.latest().path();
        let name = pyfs::file_name(latest);
        let ext = names::full_ext(&name);
        let stem = &name[..name.len() - ext.len()];
        let next = match names::parse_version(stem) {
            Some(v) => v.next_stem(),
            None => format!("{stem}_v001"),
        };
        self.dir.join(format!("{next}{ext}"))
    }
}

/// `<project>/cache/versions/<rel dir>/<group>.json`
pub fn info_path(project: &Path, dir: &Path, group: &str) -> PathBuf {
    let rel = pyfs::strip_prefix_ci(dir, project).unwrap_or_default();
    let safe: String = group.chars().map(|c| if c == '{' || c == '}' { '#' } else { c }).collect();
    root::cache_dir(project).join(root::VERSIONS_DIR_NAME).join(rel).join(format!("{safe}.json"))
}

pub fn load_infos(project: &Path, dir: &Path, group: &str) -> IndexMap<String, VersionInfo> {
    fs::read_to_string(info_path(project, dir, group))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

/// Record what `label` of a group is for.
pub fn save_info(project: &Path, dir: &Path, group: &str, label: &str, info: VersionInfo) -> io::Result<()> {
    let path = info_path(project, dir, group);
    let mut all = load_infos(project, dir, group);
    all.insert(label.to_string(), info);
    if let Some(d) = path.parent() {
        fs::create_dir_all(d)?;
    }
    fs::write(&path, serde_json::to_string_pretty(&all).map_err(io::Error::other)?)
}

pub fn now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

/// The name versions are recorded under (Windows user name).
pub fn user_name() -> String {
    std::env::var("USERNAME").or_else(|_| std::env::var("USER")).unwrap_or_else(|_| "user".into())
}

fn mtime(p: &Path) -> f64 {
    pyfs::stat_mtime(p).unwrap_or(0.0)
}

/// One scene file found by the project walk.
pub struct SceneFile {
    pub path: PathBuf,
    pub kind: EntityKind,
    pub entity: String,
    pub task: String,
}

/// Group scene files into scene groups, newest version first, groups in
/// entity / task / name order.
pub fn group_scenes(project: &Path, cfg: &PipelineConfig, files: Vec<SceneFile>) -> Vec<SceneGroup> {
    type Key = (EntityKind, String, String, PathBuf, String, &'static str);
    /// (major, minor, label) → the version's files
    type Versions = BTreeMap<(u32, u32, String), Vec<PathBuf>>;
    let mut groups: BTreeMap<Key, Versions> = BTreeMap::new();
    for f in files {
        let name = pyfs::file_name(&f.path);
        let ext = names::full_ext(&name);
        let Some(dcc) = dcc_of(&ext) else { continue };
        let stem = &name[..name.len() - ext.len()];
        if names::is_backup(stem) {
            continue;
        }
        let (group, key, label) = match names::parse_version(stem) {
            Some(v) => (v.group(), v.key(), v.label()),
            None => (stem.to_string(), (0, 0), String::new()),
        };
        let dir = f.path.parent().map(Path::to_path_buf).unwrap_or_default();
        groups
            .entry((f.kind, f.entity, f.task, dir, group, dcc))
            .or_default()
            .entry((key.0, key.1, label))
            .or_default()
            .push(f.path);
    }
    groups
        .into_iter()
        .map(|((kind, entity, task, dir, group, dcc), versions)| {
            let infos = load_infos(project, &dir, &group);
            let department = task
                .split('/')
                .find_map(|part| cfg.departments.iter().find(|d| d.eq_ignore_ascii_case(part)).cloned())
                .unwrap_or_default();
            let mut versions: Vec<SceneVersion> = versions
                .into_iter()
                .map(|((a, b, label), mut files)| {
                    files.sort_by(|x, y| mtime(y).total_cmp(&mtime(x)));
                    let modified = mtime(&files[0]);
                    let size = fs::metadata(&files[0]).map(|m| m.len()).unwrap_or(0);
                    let info = infos.get(&label).cloned();
                    SceneVersion { label, key: (a, b), files, modified, size, info }
                })
                .collect();
            versions.reverse();
            SceneGroup { kind, entity, task, department, dcc, dir, group, versions }
        })
        .collect()
}

/// Copy `from` (a version of `group`) to the group's next version and
/// record what it is for. Returns the new file.
pub fn copy_as_next_version(
    project: &Path,
    group: &SceneGroup,
    from: &SceneVersion,
    comment: &str,
) -> io::Result<PathBuf> {
    let to = group.next_version_path();
    if to.exists() {
        return Err(io::Error::new(io::ErrorKind::AlreadyExists, format!("{} already exists", to.display())));
    }
    fs::copy(from.path(), &to)?;
    let label = version_label_of(&to);
    let info = VersionInfo { comment: comment.to_string(), user: user_name(), time: now(), from: from.label.clone() };
    save_info(project, &group.dir, &group.group, &label, info)?;
    Ok(to)
}

/// `v002` for `…_v002.hip`, empty without a version.
pub fn version_label_of(path: &Path) -> String {
    let name = pyfs::file_name(path);
    let ext = names::full_ext(&name);
    names::parse_version(&name[..name.len() - ext.len()]).map(|v: Versioned| v.label()).unwrap_or_default()
}

/// The version group of a file (`Rubix_Base_{v}`), for recording notes.
pub fn group_of(path: &Path) -> String {
    let name = pyfs::file_name(path);
    let ext = names::full_ext(&name);
    let stem = &name[..name.len() - ext.len()];
    names::parse_version(stem).map(|v| v.group()).unwrap_or_else(|| stem.to_string())
}

/// Where the first version of a new scene goes: the entity folder plus the
/// configured pattern (`0001/hip/Rubix_Shot_01_v001.hip`).
pub fn new_scene_path(
    cfg: &PipelineConfig,
    project_name: &str,
    entity_dir: &Path,
    entity: &str,
    department: &str,
    dcc: &str,
) -> Option<PathBuf> {
    let (_, _, token, exts) = DCCS.iter().find(|d| d.0 == dcc)?;
    let rel = cfg.scene_path(project_name, entity, department, token, exts[0]).replace("{version}", "v001");
    Some(entity_dir.join(rel))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn touch(p: &Path) {
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, b"x").unwrap();
    }

    fn files(project: &Path, rels: &[&str]) -> Vec<SceneFile> {
        rels.iter()
            .map(|r| {
                let p = project.join(r);
                touch(&p);
                let parts: Vec<&str> = r.split('/').collect();
                SceneFile {
                    path: p,
                    kind: EntityKind::Shot,
                    entity: parts[1].to_string(),
                    task: parts[2..parts.len() - 1].join("/"),
                }
            })
            .collect()
    }

    #[test]
    fn groups_versions_formats_and_departments() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path();
        let found = files(
            p,
            &[
                "work/Base/0001/hip/BirdStrike_Base_v001.hip",
                "work/Base/0001/hip/BirdStrike_Base_v001.hiplc",
                "work/Base/0001/hip/BirdStrike_Base_v002.hip",
                "work/Base/0001/hip/notes.txt",
                "work/Shot_02/FX/sim_v3.hip",
                "work/Shot_02/FX/sim_v3_bak2.hip",
                "work/Shot_02/Comp/Grass.blend",
            ],
        );
        let cfg = PipelineConfig::default();
        let groups = group_scenes(p, &cfg, found);
        assert_eq!(groups.len(), 3);
        let base = &groups[0];
        assert_eq!(
            (base.entity.as_str(), base.task.as_str(), base.title()),
            ("Base", "0001/hip", "BirdStrike_Base".into())
        );
        assert_eq!(base.versions.iter().map(|v| v.label.as_str()).collect::<Vec<_>>(), vec!["v002", "v001"]);
        assert_eq!(base.versions[1].files.len(), 2);
        assert!(base.next_version_path().ends_with("BirdStrike_Base_v003.hip"));
        let blend = groups.iter().find(|g| g.dcc == "blender").unwrap();
        assert_eq!((blend.department.as_str(), blend.versions[0].label.as_str()), ("Comp", ""));
        assert!(blend.next_version_path().ends_with("Grass_v001.blend"));
        let quilt = SceneGroup { group: "Quilt_{v}_E_Props".into(), ..base.clone() };
        assert_eq!(quilt.title(), "Quilt_E_Props");
        let sim = groups.iter().find(|g| g.task == "FX").unwrap();
        assert_eq!((sim.department.as_str(), sim.versions.len()), ("FX", 1));
    }

    #[test]
    fn copying_a_version_records_why() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path();
        let found = files(p, &["work/Base/0001/hip/Rubix_Base_v001.hip"]);
        let cfg = PipelineConfig::default();
        let groups = group_scenes(p, &cfg, found);
        let to = copy_as_next_version(p, &groups[0], &groups[0].versions[0], "fix the foam").unwrap();
        assert!(to.ends_with("Rubix_Base_v002.hip"));
        assert!(p.join("cache/versions/work/Base/0001/hip/Rubix_Base_#v#.json").exists());

        let again = group_scenes(p, &cfg, files(p, &["work/Base/0001/hip/Rubix_Base_v002.hip"]));
        let info = again[0].versions[0].info.as_ref().unwrap();
        assert_eq!((info.comment.as_str(), info.from.as_str()), ("fix the foam", "v001"));
        assert!(copy_as_next_version(p, &groups[0], &groups[0].versions[0], "").is_err(), "v002 exists");

        let path = new_scene_path(&cfg, "Rubix", &p.join("work").join("Shot_03"), "Shot_03", "", "houdini").unwrap();
        assert!(path.ends_with("work/Shot_03/0001/hip/Rubix_Shot_03_v001.hip"));
        assert_eq!(version_label_of(&path), "v001");
        assert_eq!(group_of(&path), "Rubix_Shot_03_{v}");
    }
}
