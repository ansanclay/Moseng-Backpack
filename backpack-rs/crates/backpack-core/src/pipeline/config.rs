//! A project's pipeline settings: `<project>/cache/pipeline.json`.
//!
//! Folder *roles* tell the pipeline where things are in a project laid out
//! however the user likes: which folders hold scenes (one sub-folder per
//! shot), assets, caches, renders and references. An entry with a `/` is a
//! path from the project root; a bare name matches a folder of that name
//! anywhere in the project (`render` finds `render/`, `work/Base/render/`…).
//!
//! A project without the file gets settings guessed from its folders
//! ([`PipelineConfig::detect`]); nothing is written until they are saved.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use indexmap::IndexMap;
use serde::{Deserialize, Serialize};

use crate::pyfs;
use crate::root;

/// Default role folder names, matched case-insensitively.
const SCENE_NAMES: &[&str] = &["work", "scenes", "scene", "02_Scenes", "hip"];
const ASSET_NAMES: &[&str] = &["asset", "assets", "01_Assets"];
const CACHE_NAMES: &[&str] = &["bake", "geo", "cache", "caches", "vdb", "sim", "rsProxy", "03_Caches", "06_Exports"];
/// (Not `comp`: that is usually a department, holding Nuke scenes.)
const RENDER_NAMES: &[&str] = &["render", "renders", "output", "04_Renders", "playblast", "flipbook"];
const REFERENCE_NAMES: &[&str] = &["ref", "refs", "reference", "references", "05_References"];

pub const DEFAULT_DEPARTMENTS: &[&str] = &["Layout", "Anim", "FX", "Lighting", "Comp"];

/// Where new scene versions go, relative to the entity's folder. Tokens:
/// `{project}`, `{entity}`, `{department}`, `{dcc}` (`hip`, `c4d`, …),
/// `{version}` (`v001`) and `{ext}`. The default follows the
/// `work/<shot>/0001/hip/<project>_<shot>_v001.hip` layout.
pub const DEFAULT_SCENE_PATTERN: &str = "0001/{dcc}/{project}_{entity}_{version}.{ext}";

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Roles {
    pub scenes: Vec<String>,
    pub assets: Vec<String>,
    pub caches: Vec<String>,
    pub renders: Vec<String>,
    pub references: Vec<String>,
}

/// What the pipeline knows about a shot or an asset besides its folder.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct EntityInfo {
    /// First and last frame (shots).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub range: Option<(i64, i64)>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub description: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PipelineConfig {
    pub version: u32,
    pub roles: Roles,
    pub departments: Vec<String>,
    pub scene_pattern: String,
    pub fps: f64,
    pub resolution: (u32, u32),
    /// Default frame range of a new shot.
    pub frame_range: (i64, i64),
    pub shots: IndexMap<String, EntityInfo>,
    pub assets: IndexMap<String, EntityInfo>,
}

impl Default for PipelineConfig {
    fn default() -> Self {
        let names = |n: &[&str]| n.iter().map(|s| s.to_string()).collect();
        Self {
            version: 1,
            roles: Roles {
                scenes: names(SCENE_NAMES),
                assets: names(ASSET_NAMES),
                caches: names(CACHE_NAMES),
                renders: names(RENDER_NAMES),
                references: names(REFERENCE_NAMES),
            },
            departments: names(DEFAULT_DEPARTMENTS),
            scene_pattern: DEFAULT_SCENE_PATTERN.into(),
            fps: 24.0,
            resolution: (1920, 1080),
            frame_range: (1001, 1100),
            shots: IndexMap::new(),
            assets: IndexMap::new(),
        }
    }
}

pub fn config_path(project: &Path) -> PathBuf {
    root::cache_dir(project).join(root::PIPELINE_FILE)
}

impl PipelineConfig {
    /// Defaults narrowed to the role folders this project actually has at
    /// its top level (a role with none keeps every default name, so folders
    /// made later are still found).
    pub fn detect(project: &Path) -> Self {
        let mut cfg = Self::default();
        let top: Vec<String> = pyfs::scandir(project).into_iter().filter(|e| e.is_dir).map(|e| e.name).collect();
        let narrow = |list: &mut Vec<String>| {
            let found: Vec<String> =
                list.iter().filter(|n| top.iter().any(|t| t.eq_ignore_ascii_case(n))).cloned().collect();
            if !found.is_empty() {
                // Keep the names that also match deeper folders (render/ in a shot).
                let deep: Vec<String> = list.iter().filter(|n| !found.contains(n)).cloned().collect();
                *list = found.into_iter().chain(deep).collect();
            }
        };
        narrow(&mut cfg.roles.scenes);
        narrow(&mut cfg.roles.assets);
        cfg
    }

    /// The saved settings, or [`detect`](Self::detect)ed ones.
    pub fn load(project: &Path) -> Self {
        fs::read_to_string(config_path(project))
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_else(|| Self::detect(project))
    }

    pub fn exists(project: &Path) -> bool {
        config_path(project).exists()
    }

    pub fn save(&self, project: &Path) -> io::Result<()> {
        let path = config_path(project);
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        let text = serde_json::to_string_pretty(self).map_err(io::Error::other)?;
        fs::write(path, text)
    }

    /// Scene file name pattern with every token but `{version}` filled in.
    pub fn scene_path(&self, project: &str, entity: &str, department: &str, dcc: &str, ext: &str) -> String {
        let dept = if department.is_empty() { "main" } else { department };
        self.scene_pattern
            .replace("{project}", project)
            .replace("{entity}", entity)
            .replace("{department}", dept)
            .replace("{dcc}", dcc)
            .replace("{ext}", ext.trim_start_matches('.'))
    }
}

/// A role entry: a path from the project root (`a/b`), or a folder name
/// matched anywhere.
pub fn is_path_entry(entry: &str) -> bool {
    entry.contains('/') || entry.contains('\\')
}

pub fn matches_name(entries: &[String], name: &str) -> bool {
    entries.iter().any(|e| !is_path_entry(e) && e.eq_ignore_ascii_case(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_the_projects_own_folders_and_round_trips() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path();
        for d in ["work", "asset", "render", "bake"] {
            fs::create_dir_all(p.join(d)).unwrap();
        }
        let cfg = PipelineConfig::detect(p);
        assert_eq!(cfg.roles.scenes[0], "work");
        assert_eq!(cfg.roles.assets[0], "asset");
        assert!(matches_name(&cfg.roles.renders, "RENDER"));
        assert!(!PipelineConfig::exists(p));

        let mut cfg = cfg;
        cfg.shots.insert("Shot_01".into(), EntityInfo { range: Some((1001, 1048)), description: "opening".into() });
        cfg.save(p).unwrap();
        assert!(p.join("cache").join("pipeline.json").exists());
        assert_eq!(PipelineConfig::load(p), cfg);
        assert_eq!(cfg.scene_path("Rubix", "Shot_01", "", "hip", ".hip"), "0001/hip/Rubix_Shot_01_{version}.hip");
    }
}
