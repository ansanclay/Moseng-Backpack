//! File import — the copy logic of the Python `ImportDialog`, retargeted.
//!
//! Python copied into `BACKPACK/Materials|Textures|Gobo|Other`, which are
//! outside `ASSETS/` and therefore never appeared in the folder tree. Here
//! the caller chooses the destination (the Explorer's current folder).

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::map_detector::{self, MaterialGroups};
use crate::patterns::IMAGE_EXTENSIONS;
use crate::pyfs;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImportKind {
    /// PBR sets: one sub-folder per detected material.
    Material,
    Texture,
    Gobo,
    Other,
}

impl ImportKind {
    pub fn label(self) -> &'static str {
        match self {
            ImportKind::Material => "Material (PBR set)",
            ImportKind::Texture => "Texture",
            ImportKind::Gobo => "Gobo (IES)",
            ImportKind::Other => "Other",
        }
    }
}

/// `file_utils.collect_files` — a file, or every file below a directory
/// (`os.walk`), sorted.
pub fn collect_files(path: &Path, recursive: bool) -> Vec<PathBuf> {
    if path.is_file() {
        return vec![path.to_path_buf()];
    }
    if !path.is_dir() {
        return Vec::new();
    }
    let mut files = if recursive {
        pyfs::walk_files(path)
    } else {
        pyfs::scandir(path).into_iter().filter(|e| e.is_file).map(|e| e.path).collect()
    };
    files.sort_by_cached_key(|p| pyfs::path_key(p));
    files
}

#[derive(Clone, Debug)]
pub struct ImportPlan {
    pub sources: Vec<PathBuf>,
    pub files: Vec<PathBuf>,
    pub groups: MaterialGroups,
    pub auto_kind: ImportKind,
}

/// Count of recognised PBR maps in a group.
pub fn known_maps(maps: &indexmap::IndexMap<String, PathBuf>) -> usize {
    maps.keys().filter(|k| map_detector::is_known_sub_type(k)).count()
}

pub fn plan_import(sources: &[PathBuf]) -> ImportPlan {
    let files: Vec<PathBuf> = sources.iter().flat_map(|p| collect_files(p, true)).collect();
    let groups = map_detector::group_into_materials(&files);
    let auto_kind = detect_kind(&files, &groups);
    ImportPlan { sources: sources.to_vec(), files, groups, auto_kind }
}

/// `.ies` → gobo; any group with ≥ 2 recognised PBR maps → material; any
/// image → texture; else other.
pub fn detect_kind(files: &[PathBuf], groups: &MaterialGroups) -> ImportKind {
    if files.is_empty() {
        return ImportKind::Other;
    }
    let exts: Vec<String> = files.iter().map(|f| pyfs::ext_lower(f)).collect();
    if exts.iter().any(|e| e == ".ies") {
        return ImportKind::Gobo;
    }
    if groups.values().any(|maps| known_maps(maps) >= 2) {
        return ImportKind::Material;
    }
    if exts.iter().any(|e| IMAGE_EXTENSIONS.contains(&e.as_str())) {
        return ImportKind::Texture;
    }
    ImportKind::Other
}

#[derive(Clone, Debug, Default)]
pub struct ImportReport {
    pub copied: Vec<PathBuf>,
    pub skipped_existing: usize,
    /// Material folders created/used (material imports).
    pub folders: Vec<PathBuf>,
}

/// Copy PBR groups into `dest/<material>/<file>` (existing files are kept).
/// Without detected groups every source becomes one material.
pub fn import_as_materials(plan: &ImportPlan, dest: &Path) -> io::Result<ImportReport> {
    let mut groups: Vec<(String, Vec<PathBuf>)> =
        plan.groups.iter().map(|(name, maps)| (name.clone(), maps.values().cloned().collect())).collect();
    if groups.is_empty() {
        for p in &plan.sources {
            if p.is_dir() {
                groups.push((pyfs::file_name(p), collect_files(p, false)));
            } else {
                groups.push((pyfs::stem(p), vec![p.clone()]));
            }
        }
    }
    let mut report = ImportReport::default();
    for (name, files) in groups {
        let dir = dest.join(&name);
        fs::create_dir_all(&dir)?;
        report.folders.push(dir.clone());
        for src in files {
            let target = dir.join(pyfs::file_name(&src));
            if target.exists() {
                report.skipped_existing += 1;
            } else {
                fs::copy(&src, &target)?;
                report.copied.push(target);
            }
        }
    }
    Ok(report)
}

/// Copy files flat into `dest`, renaming clashes to `stem_1.ext`, `stem_2.ext`…
pub fn import_flat(files: &[PathBuf], dest: &Path) -> io::Result<ImportReport> {
    fs::create_dir_all(dest)?;
    let mut report = ImportReport::default();
    for f in files {
        let name = pyfs::file_name(f);
        let mut target = dest.join(&name);
        if target.exists() {
            let (stem, ext) = (pyfs::stem_of(&name), pyfs::suffix_of(&name));
            let mut n = 1;
            while target.exists() {
                target = dest.join(format!("{stem}_{n}{ext}"));
                n += 1;
            }
        }
        fs::copy(f, &target)?;
        report.copied.push(target);
    }
    Ok(report)
}
