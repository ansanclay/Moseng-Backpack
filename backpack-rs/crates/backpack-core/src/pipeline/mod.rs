//! The project pipeline (inspired by Prism Pipeline): a project's shots and
//! assets, the versions of their scene files, and the products (caches) and
//! media (renders) they write — read from the project's own folders, which
//! [`config::Roles`] maps to those roles.
//!
//! [`scan`] walks a project once and returns everything; it reads the disk,
//! so callers run it off the UI thread. Scenes found in a role folder of
//! scenes or assets belong to the shot / asset folder they are in; with no
//! such folder, scenes anywhere in the project are listed under their
//! top-level folder.

pub mod config;
pub mod filter;
pub mod names;
pub mod outputs;
pub mod scenes;

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

pub use config::{EntityInfo, PipelineConfig};
pub use filter::PipeFilter;
pub use outputs::{FileSet, Output, OutputKind, OutputVersion};
pub use scenes::{EntityKind, SceneGroup, SceneVersion, VersionInfo};

use crate::pyfs;
use crate::root;

/// Folders a scene search never enters.
const SKIP_DIRS: &[&str] = &["backup", "backups", "__pycache__", ".git", "$RECYCLE.BIN", "System Volume Information"];
const MAX_DEPTH: usize = 8;

/// A shot or an asset: a folder in a scenes / assets role folder, or one
/// only listed in the settings so far.
#[derive(Clone, Debug, PartialEq)]
pub struct Entity {
    pub kind: EntityKind,
    pub name: String,
    pub dir: PathBuf,
    pub info: EntityInfo,
    pub exists: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ProjectScan {
    pub root: PathBuf,
    pub name: String,
    pub entities: Vec<Entity>,
    pub scenes: Vec<SceneGroup>,
    pub products: Vec<Output>,
    pub media: Vec<Output>,
    /// The role folders found: (role, folder).
    pub roles: Vec<(&'static str, PathBuf)>,
}

impl ProjectScan {
    pub fn scenes_of<'a>(&'a self, kind: EntityKind, entity: &'a str) -> impl Iterator<Item = &'a SceneGroup> + 'a {
        self.scenes.iter().filter(move |g| g.kind == kind && g.entity == entity)
    }

    /// The folder new shots (or assets) go in.
    pub fn entity_root(&self, kind: EntityKind) -> Option<&Path> {
        let role = match kind {
            EntityKind::Shot => "scenes",
            EntityKind::Asset => "assets",
        };
        self.roles.iter().find(|(r, _)| *r == role).map(|(_, p)| p.as_path())
    }
}

/// Resolve `entries` of a role: paths from the project root, and top-level
/// folders matching a name (`deep` lets names match at any depth).
fn role_dirs(project: &Path, entries: &[String], deep: bool) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    for e in entries.iter().filter(|e| config::is_path_entry(e)) {
        let p = project.join(e.replace('\\', "/"));
        if p.is_dir() {
            out.push(p);
        }
    }
    let mut stack = vec![(project.to_path_buf(), 0usize)];
    while let Some((dir, depth)) = stack.pop() {
        for e in pyfs::scandir(&dir) {
            if !e.is_dir || e.name.starts_with('.') || SKIP_DIRS.iter().any(|s| s.eq_ignore_ascii_case(&e.name)) {
                continue;
            }
            if root::is_app_cache_dir(&e.path) {
                continue;
            }
            if config::matches_name(entries, &e.name) {
                if !out.iter().any(|o| pyfs::same_path(o, &e.path)) {
                    out.push(e.path.clone());
                }
                continue; // nested matches belong to this one
            }
            if deep && depth + 1 < MAX_DEPTH {
                stack.push((e.path, depth + 1));
            }
        }
    }
    out.sort();
    out
}

/// Scene files under `dir` (outputs folders and backups skipped).
fn scene_files(dir: &Path, skip: &[PathBuf], out: &mut Vec<PathBuf>, depth: usize) {
    if depth > MAX_DEPTH {
        return;
    }
    for e in pyfs::scandir(dir) {
        if e.name.starts_with('.') {
            continue;
        }
        if e.is_dir {
            let skipped = SKIP_DIRS.iter().any(|s| s.eq_ignore_ascii_case(&e.name))
                || skip.iter().any(|s| pyfs::same_path(s, &e.path))
                || root::is_app_cache_dir(&e.path);
            if !skipped {
                scene_files(&e.path, skip, out, depth + 1);
            }
        } else if e.is_file && scenes::dcc_of(&outputs_ext(&e.name)).is_some() {
            out.push(e.path);
        }
    }
}

fn outputs_ext(name: &str) -> String {
    names::full_ext(name)
}

/// Read a project: entities, scene versions, products and media.
pub fn scan(project: &Path, cfg: &PipelineConfig) -> ProjectScan {
    let name = pyfs::file_name(project);
    let scene_roots = role_dirs(project, &cfg.roles.scenes, false);
    let asset_roots = role_dirs(project, &cfg.roles.assets, false);
    let cache_roots = role_dirs(project, &cfg.roles.caches, true);
    let render_roots = role_dirs(project, &cfg.roles.renders, true);
    let outputs_dirs: Vec<PathBuf> = cache_roots.iter().chain(&render_roots).cloned().collect();

    let mut entities: Vec<Entity> = Vec::new();
    let mut files: Vec<scenes::SceneFile> = Vec::new();
    let mut add_root = |root_dir: &Path, kind: EntityKind, entities: &mut Vec<Entity>| {
        for e in pyfs::scandir(root_dir) {
            if e.is_dir
                && !e.name.starts_with('.')
                && !root::is_app_cache_dir(&e.path)
                && !outputs_dirs.iter().any(|o| pyfs::same_path(o, &e.path))
            {
                let info = match kind {
                    EntityKind::Shot => cfg.shots.get(&e.name),
                    EntityKind::Asset => cfg.assets.get(&e.name),
                };
                entities.push(Entity {
                    kind,
                    name: e.name.clone(),
                    dir: e.path.clone(),
                    info: info.cloned().unwrap_or_default(),
                    exists: true,
                });
            }
        }
        let mut found = Vec::new();
        scene_files(root_dir, &outputs_dirs, &mut found, 0);
        for path in found {
            let rel = pyfs::strip_prefix_ci(&path, root_dir).unwrap_or_default();
            let parts: Vec<String> = rel.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
            let (entity, task) = if parts.len() > 1 {
                (parts[0].clone(), parts[1..parts.len() - 1].join("/"))
            } else {
                (pyfs::file_name(root_dir), String::new())
            };
            files.push(scenes::SceneFile { path, kind, entity, task });
        }
    };
    for r in &scene_roots {
        add_root(r, EntityKind::Shot, &mut entities);
    }
    for r in &asset_roots {
        add_root(r, EntityKind::Asset, &mut entities);
    }
    if scene_roots.is_empty() && asset_roots.is_empty() {
        // No role folders: scenes anywhere, grouped by top-level folder.
        let mut found = Vec::new();
        scene_files(project, &outputs_dirs, &mut found, 0);
        for path in found {
            let rel = pyfs::strip_prefix_ci(&path, project).unwrap_or_default();
            let parts: Vec<String> = rel.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
            let (entity, task) = if parts.len() > 1 {
                (parts[0].clone(), parts[1..parts.len() - 1].join("/"))
            } else {
                (name.clone(), String::new())
            };
            if !entities.iter().any(|e| e.name == entity) {
                let dir = if parts.len() > 1 { project.join(&parts[0]) } else { project.to_path_buf() };
                entities.push(Entity {
                    kind: EntityKind::Shot,
                    name: entity.clone(),
                    dir,
                    info: EntityInfo::default(),
                    exists: true,
                });
            }
            files.push(scenes::SceneFile { path, kind: EntityKind::Shot, entity, task });
        }
    }
    // Shots and assets only in the settings (made elsewhere, folder gone…).
    for (kind, list, roots) in
        [(EntityKind::Shot, &cfg.shots, &scene_roots), (EntityKind::Asset, &cfg.assets, &asset_roots)]
    {
        for (n, info) in list {
            if !entities.iter().any(|e| e.kind == kind && e.name == *n) {
                let dir = roots.first().map(|r| r.join(n)).unwrap_or_else(|| project.join(n));
                entities.push(Entity { kind, name: n.clone(), dir, info: info.clone(), exists: false });
            }
        }
    }
    entities.sort_by_key(|a| (a.kind, a.name.to_lowercase()));
    entities.dedup_by(|a, b| a.kind == b.kind && a.name == b.name);

    let scenes = scenes::group_scenes(project, cfg, files);
    let mut products: Vec<Output> =
        cache_roots.iter().flat_map(|r| outputs::collect(project, r, OutputKind::Product)).collect();
    let mut media: Vec<Output> =
        render_roots.iter().flat_map(|r| outputs::collect(project, r, OutputKind::Media)).collect();
    products.sort_by(|a, b| {
        (a.location.to_lowercase(), a.name.to_lowercase()).cmp(&(b.location.to_lowercase(), b.name.to_lowercase()))
    });
    media.sort_by(|a, b| b.latest().modified.total_cmp(&a.latest().modified));

    let mut roles: Vec<(&'static str, PathBuf)> = Vec::new();
    roles.extend(scene_roots.into_iter().map(|p| ("scenes", p)));
    roles.extend(asset_roots.into_iter().map(|p| ("assets", p)));
    roles.extend(cache_roots.into_iter().map(|p| ("caches", p)));
    roles.extend(render_roots.into_iter().map(|p| ("renders", p)));
    ProjectScan { root: project.to_path_buf(), name, entities, scenes, products, media, roles }
}

/// Make a shot or asset: its folder (in the first scenes / assets role
/// folder, created if need be) and its entry in the settings.
pub fn create_entity(
    project: &Path,
    cfg: &mut PipelineConfig,
    kind: EntityKind,
    name: &str,
    info: EntityInfo,
) -> io::Result<PathBuf> {
    let name = name.trim();
    if name.is_empty() || name.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|']) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, format!("“{name}” is not a valid folder name")));
    }
    let entries = match kind {
        EntityKind::Shot => &cfg.roles.scenes,
        EntityKind::Asset => &cfg.roles.assets,
    };
    let parent = role_dirs(project, entries, false)
        .into_iter()
        .next()
        .unwrap_or_else(|| project.join(entries.first().map(String::as_str).unwrap_or("work")));
    let dir = parent.join(name);
    fs::create_dir_all(&dir)?;
    match kind {
        EntityKind::Shot => cfg.shots.insert(name.to_string(), info),
        EntityKind::Asset => cfg.assets.insert(name.to_string(), info),
    };
    cfg.save(project)?;
    Ok(dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn touch(p: &Path) {
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, b"x").unwrap();
    }

    #[test]
    fn a_project_like_the_users() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join("BirdStrike");
        touch(&p.join("work/Base/0001/hip/BirdStrike_Base_v001.hip"));
        touch(&p.join("work/Base/0001/hip/BirdStrike_Base_v002.hiplc"));
        touch(&p.join("work/Base/0001/hip/backup/BirdStrike_Base_v001_bak1.hiplc"));
        touch(&p.join("work/Base/0001/hip/render/flip.0001.exr"));
        touch(&p.join("work/Base/0001/hip/render/flip.0002.exr"));
        touch(&p.join("work/Shot_02/Shot_02_v001.blend"));
        fs::create_dir_all(p.join("work/Shot_03")).unwrap();
        touch(&p.join("asset/Rock/Rock_v001.c4d"));
        touch(&p.join("bake/fire.0001.bgeo.sc"));
        touch(&p.join("bake/fire.0002.bgeo.sc"));
        // The project's own app data is not part of it.
        touch(&p.join("cache/JSON/work/x.json"));

        let cfg = PipelineConfig::detect(&p);
        let scan = scan(&p, &cfg);
        let names: Vec<(EntityKind, &str)> = scan.entities.iter().map(|e| (e.kind, e.name.as_str())).collect();
        assert_eq!(
            names,
            vec![
                (EntityKind::Shot, "Base"),
                (EntityKind::Shot, "Shot_02"),
                (EntityKind::Shot, "Shot_03"),
                (EntityKind::Asset, "Rock")
            ]
        );
        let base: Vec<&SceneGroup> = scan.scenes_of(EntityKind::Shot, "Base").collect();
        assert_eq!(base.len(), 1);
        assert_eq!(base[0].versions.len(), 2, "backups are not versions");
        assert_eq!(scan.scenes_of(EntityKind::Asset, "Rock").count(), 1);
        assert_eq!(scan.products.len(), 1);
        assert_eq!(scan.products[0].name, "fire");
        assert_eq!(scan.media.len(), 1, "a render folder inside a shot is found");
        assert_eq!(scan.media[0].latest().layers[0].1.frames, vec![1, 2]);
        assert!(scan.entity_root(EntityKind::Shot).unwrap().ends_with("work"));

        // A new shot gets a folder and an entry in the settings.
        let mut cfg = cfg;
        let info = EntityInfo { range: Some((1001, 1050)), description: String::new() };
        let dir = create_entity(&p, &mut cfg, EntityKind::Shot, "Shot_04", info).unwrap();
        assert!(dir.is_dir() && dir.ends_with("work/Shot_04"));
        assert_eq!(PipelineConfig::load(&p).shots["Shot_04"].range, Some((1001, 1050)));
        assert!(create_entity(&p, &mut cfg, EntityKind::Shot, "a/b", EntityInfo::default()).is_err());
    }

    #[test]
    fn without_role_folders_scenes_are_found_anywhere() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join("Ta-Teng");
        touch(&p.join("Shot_01_Grass/Tateng_Shot01_Grass.blend"));
        touch(&p.join("Tateng_RND_FlipTornado.hiplc"));
        let cfg = PipelineConfig::detect(&p);
        let scan = scan(&p, &cfg);
        assert_eq!(scan.scenes.len(), 2);
        assert!(scan.entities.iter().any(|e| e.name == "Shot_01_Grass"));
        assert!(scan.scenes.iter().any(|g| g.entity == "Ta-Teng"));
    }
}
