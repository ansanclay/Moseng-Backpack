//! Quixel 3D plants: one folder with `Var<N>/Var<N>_LOD<k>.fbx` variations,
//! `Textures/Atlas` maps and, when the last LOD is a billboard,
//! `Textures/Billboard` maps.
//!
//! The scanner makes such a folder one asset (`scanner::is_variation_dir`);
//! its meshes are the asset's maps, so `variations()` needs no disk access.
//! `textures()` lists a texture set (called when sending, not when drawing).
//!
//! Quixel 3D assets (rocks, props: `<id>_LOD<k>.fbx` with their maps beside
//! them, or any model folder with meshes of its own) are read by Moseng's
//! Hassan itself; `asset_lods()` only tells the Drop panel which LODs there are.

use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use indexmap::IndexMap;
use regex::Regex;

use crate::pyfs;
use crate::scanner::{self, ScannedMaterial};

static VAR_NAME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^var(\d+)$").unwrap());
/// `<prefix>_LOD<k>.<ext>`
static LOD_FILE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^(.*_LOD)(\d+)(\.[^.]+)$").unwrap());
/// `<prefix>_LOD<k>` / `<prefix>lod<k>` stems (Hassan's `asset_folder.LOD_STEM`).
static LOD_STEM: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^(.*?)(_?lod)(\d+)$").unwrap());
static RES_TOKEN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)(?:^|_)(\d+)K(?:_|$)").unwrap());

/// Mesh formats in order of preference (Houdini's File SOP reads all).
const MESH_EXTS: &[&str] = &[".fbx", ".abc", ".obj"];

/// One variation: its LOD files follow `template` (`{lod}` = the LOD number).
#[derive(Clone, Debug, PartialEq)]
pub struct Variation {
    pub name: String,
    pub template: PathBuf,
    pub lods: Vec<u32>,
}

impl Variation {
    pub fn path(&self, lod: u32) -> PathBuf {
        PathBuf::from(self.template.to_string_lossy().replace("{lod}", &lod.to_string()))
    }
}

/// The variations of a scanned plant, sorted by number (empty when the
/// asset is not a plant).
pub fn variations(mat: &ScannedMaterial) -> Vec<Variation> {
    // var name → ext → (template, lods)
    let mut found: IndexMap<String, IndexMap<String, (PathBuf, Vec<u32>)>> = IndexMap::new();
    for a in mat.maps.iter().filter(|a| a.asset_type == "model") {
        let Some(dir) = a.path.parent() else { continue };
        let var = pyfs::file_name(dir);
        if !VAR_NAME.is_match(&var) {
            continue;
        }
        let Some(c) = LOD_FILE.captures(&a.filename) else { continue };
        let ext = c[3].to_lowercase();
        if !MESH_EXTS.contains(&ext.as_str()) {
            continue;
        }
        let Ok(lod) = c[2].parse::<u32>() else { continue };
        let template = dir.join(format!("{}{{lod}}{}", &c[1], &c[3]));
        let entry = found.entry(var).or_default().entry(ext).or_insert((template, Vec::new()));
        entry.1.push(lod);
    }
    let mut out: Vec<Variation> = found
        .into_iter()
        .filter_map(|(name, by_ext)| {
            // The format with the most LODs; ties go to the preferred one.
            let rank = |e: &str| MESH_EXTS.iter().position(|x| *x == e).unwrap_or(usize::MAX);
            let (_, (template, mut lods)) =
                by_ext.into_iter().min_by_key(|(ext, (_, lods))| (std::cmp::Reverse(lods.len()), rank(ext)))?;
            lods.sort_unstable();
            lods.dedup();
            Some(Variation { name, template, lods })
        })
        .collect();
    out.sort_by_key(|v| VAR_NAME.captures(&v.name).and_then(|c| c[1].parse::<u32>().ok()).unwrap_or(u32::MAX));
    out
}

/// Highest LOD any variation has.
pub fn max_lod(vars: &[Variation]) -> Option<u32> {
    vars.iter().filter_map(|v| v.lods.last().copied()).max()
}

/// The mesh LODs of a 3D asset folder, as Moseng's Hassan reads them
/// (`asset_folder.meshes`): the file name and format with the most LODs (ties:
/// .fbx, .abc, .obj); a mesh without a LOD number is LOD 0. Empty without a
/// mesh directly in the folder (a plant's are in `Var<N>/`). No disk access.
pub fn asset_lods(mat: &ScannedMaterial) -> Vec<u32> {
    let mut by: IndexMap<(String, usize), Vec<u32>> = IndexMap::new();
    let mut loose = false;
    for a in mat.maps.iter().filter(|a| a.asset_type == "model" && a.path.parent() == Some(mat.path.as_path())) {
        let ext = pyfs::ext_lower(&a.path);
        let Some(rank) = MESH_EXTS.iter().position(|e| *e == ext) else { continue };
        match LOD_STEM.captures(pyfs::stem_of(&a.filename)) {
            Some(c) => {
                if let Ok(lod) = c[3].parse::<u32>() {
                    by.entry((format!("{}{}", &c[1], &c[2]), rank)).or_default().push(lod);
                }
            }
            None => loose = true,
        }
    }
    for lods in by.values_mut() {
        lods.sort_unstable();
        lods.dedup();
    }
    let best = by.into_iter().min_by(|((pa, ra), la), ((pb, rb), lb)| {
        lb.len().cmp(&la.len()).then(ra.cmp(rb)).then(pa.to_lowercase().cmp(&pb.to_lowercase()))
    });
    match best {
        Some((_, lods)) => lods,
        None if loose => vec![0],
        None => Vec::new(),
    }
}

/// "Broom Creeper xfqicgrqx": the name and id from the Quixel JSON in the
/// folder (`<id>.json`), or `None` without one.
pub fn quixel_name(plant: &Path) -> Option<String> {
    let mut entries = pyfs::scandir(plant);
    pyfs::sort_normcase(&mut entries);
    entries.into_iter().filter(|e| e.is_file && e.ext_lower() == ".json").find_map(|e| {
        let v: serde_json::Value = serde_json::from_slice(&std::fs::read(&e.path).ok()?).ok()?;
        let id = v.get("id")?.as_str()?;
        let name = v.pointer("/semanticTags/name").or_else(|| v.get("name"))?.as_str()?;
        Some(format!("{name} {id}"))
    })
}

/// The best file per map type in `Textures/<set>` (`Atlas` falls back to
/// `Textures/`): highest resolution, JPG/PNG before EXR. Displacement is
/// left out — plants are not displaced.
pub fn textures(plant: &Path, set: &str) -> IndexMap<String, PathBuf> {
    let mut dir = plant.join("Textures").join(set);
    if !dir.is_dir() && set == "Atlas" {
        dir = plant.join("Textures");
    }
    let mut entries = pyfs::scandir(&dir);
    pyfs::sort_normcase(&mut entries);
    let ext_rank = |e: &str| match e {
        ".jpg" | ".jpeg" | ".png" => 0,
        ".tif" | ".tiff" | ".tga" => 1,
        ".exr" => 2,
        _ => 3,
    };
    let mut best: IndexMap<String, (u32, u32, PathBuf)> = IndexMap::new();
    for e in entries.into_iter().filter(|e| e.is_file) {
        let ext = e.ext_lower();
        if ext_rank(&ext) > 2 {
            continue;
        }
        let stem = pyfs::stem_of(&e.name).to_string();
        let sub = scanner::detect_sub_type(&stem);
        if sub.is_empty() || sub == "displacement" {
            continue;
        }
        let res = RES_TOKEN.captures(&stem).and_then(|c| c[1].parse::<u32>().ok()).unwrap_or(0);
        let better = |(r, x, _): &(u32, u32, PathBuf)| res > *r || (res == *r && ext_rank(&ext) < *x);
        if best.get(sub).is_none_or(better) {
            best.insert(sub.to_string(), (res, ext_rank(&ext), e.path));
        }
    }
    best.into_iter().map(|(k, (_, _, p))| (k, p)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scanner::ScannedAsset;

    fn asset(path: &str) -> ScannedAsset {
        let p = PathBuf::from(path);
        ScannedAsset {
            filename: pyfs::file_name(&p),
            rel_path: String::new(),
            path: p,
            asset_type: "model".into(),
            sub_type: "fbx".into(),
            meta: Default::default(),
            has_json: false,
            material_folder: None,
            preview_cache: None,
        }
    }

    #[test]
    fn variations_from_lod_files() {
        let mut mat = ScannedMaterial {
            path: "P".into(),
            name: "P".into(),
            rel_path: String::new(),
            source: "quixel".into(),
            preview_path: None,
            maps: Vec::new(),
            meta: Default::default(),
            has_json: false,
            preview_cache: None,
            is_complete: true,
            missing_maps: Vec::new(),
        };
        for f in [
            "P/Var10/Var10_LOD0.fbx",
            "P/Var2/Var2_LOD1.fbx",
            "P/Var2/Var2_LOD0.fbx",
            "P/Var2/Var2_LOD0.abc",
            "P/Var1/Var1_LOD0.fbx",
            "P/Other/x_LOD0.fbx",
        ] {
            mat.maps.push(asset(f));
        }
        let v = variations(&mat);
        assert_eq!(v.iter().map(|v| v.name.as_str()).collect::<Vec<_>>(), ["Var1", "Var2", "Var10"]);
        assert_eq!(v[1].lods, [0, 1]);
        assert_eq!(v[1].path(1), Path::new("P/Var2").join("Var2_LOD1.fbx"));
        assert_eq!(max_lod(&v), Some(1));
    }

    #[test]
    fn asset_lods_from_mesh_files() {
        let mat = |files: &[&str]| {
            let mut m = ScannedMaterial {
                path: "R".into(),
                name: "R".into(),
                rel_path: String::new(),
                source: "quixel".into(),
                preview_path: None,
                maps: Vec::new(),
                meta: Default::default(),
                has_json: false,
                preview_cache: None,
                is_complete: true,
                missing_maps: Vec::new(),
            };
            m.maps.extend(files.iter().map(|f| asset(f)));
            m
        };
        // The Quixel layout: one LOD per file, maps beside them.
        let rock = mat(&["R/wd3efe3_LOD0.fbx", "R/wd3efe3_LOD2.fbx", "R/wd3efe3_LOD1.fbx", "R/wd3efe3_LOD1.FBX"]);
        assert_eq!(asset_lods(&rock), [0, 1, 2]);
        // The format with the most LODs wins; a loose mesh is LOD 0.
        assert_eq!(asset_lods(&mat(&["R/x_LOD0.obj", "R/x_LOD1.obj", "R/x_LOD0.abc"])), [0, 1]);
        assert_eq!(asset_lods(&mat(&["R/statue.obj"])), [0]);
        assert_eq!(asset_lods(&mat(&["R/statuelod3.fbx"])), [3]);
        // A plant's meshes are in Var<N>/, other formats are not meshes Hassan reads.
        assert!(asset_lods(&mat(&["R/Var1/Var1_LOD0.fbx", "R/scene.blend"])).is_empty());
    }

    #[test]
    fn best_texture_per_type() {
        let dir = tempfile::tempdir().unwrap();
        let atlas = dir.path().join("Textures").join("Atlas");
        std::fs::create_dir_all(&atlas).unwrap();
        for f in ["x_2K_Albedo.jpg", "x_4K_Albedo.exr", "x_4K_Albedo.jpg", "x_4K_Displacement.exr", "x_4K_Opacity.jpg"]
        {
            std::fs::write(atlas.join(f), b"").unwrap();
        }
        let t = textures(dir.path(), "Atlas");
        assert_eq!(t["albedo"], atlas.join("x_4K_Albedo.jpg"));
        assert!(t.contains_key("opacity") && !t.contains_key("displacement"));
        assert!(textures(dir.path(), "Billboard").is_empty());
        assert_eq!(quixel_name(dir.path()), None);
        std::fs::write(
            dir.path().join("abc.json"),
            br#"{"id": "abc", "name": "Fern", "semanticTags": {"name": "Lady Fern"}}"#,
        )
        .unwrap();
        assert_eq!(quixel_name(dir.path()).as_deref(), Some("Lady Fern abc"));
    }
}
