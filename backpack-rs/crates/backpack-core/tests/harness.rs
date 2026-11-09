//! Port of `tests/test_harness.py` — the regression harness of the Python
//! app, test for test (31 cases: the 11 parametrized sub-type cases become
//! 11 functions). Run: `cargo test -p backpack-core --test harness`.
//!
//! As in the Python harness the library root stays unset, so sidecars and
//! previews use the legacy in-folder `.json/` / `.preview/` layout.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

use backpack_core::folder_model::build_folder_tree;
use backpack_core::meta::{self, MaterialMeta};
use backpack_core::{geo, index, map_detector, preview, pyfs, scanner};
use image::{Rgb, RgbImage};
use tempfile::TempDir;

// ---------------------------------------------------------------------------
// Fixtures: synthetic BACKPACK library
// ---------------------------------------------------------------------------

fn make_png(path: &Path, size: (u32, u32), color: [u8; 3]) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    RgbImage::from_pixel(size.0, size.1, Rgb(color)).save(path).unwrap();
}

fn png(path: &Path) {
    make_png(path, (64, 64), [120, 80, 200]);
}

/// Materials/Substance/Rock_Mossy/{albedo,normal,roughness}.png
/// Materials/Substance/Rock_Cracked/{albedo,normal}.png   ← roughness missing
/// Models/3D_Assets/Kitbash/Barrel_01/barrel.fbx
/// Images/Textures/noise_pattern_4K.png
fn small_library() -> (TempDir, PathBuf) {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("BACKPACK");
    let assets = root.join("ASSETS");

    let complete = assets.join("Materials").join("Substance").join("Rock_Mossy");
    png(&complete.join("Rock_Mossy_albedo.png"));
    png(&complete.join("Rock_Mossy_normal.png"));
    png(&complete.join("Rock_Mossy_roughness.png"));

    let incomplete = assets.join("Materials").join("Substance").join("Rock_Cracked");
    png(&incomplete.join("Rock_Cracked_albedo.png"));
    png(&incomplete.join("Rock_Cracked_normal.png"));

    let model_dir = assets.join("Models").join("3D_Assets").join("Kitbash").join("Barrel_01");
    fs::create_dir_all(&model_dir).unwrap();
    fs::write(model_dir.join("barrel.fbx"), b"FAKEFBX").unwrap();

    png(&assets.join("Images").join("Textures").join("noise_pattern_4K.png"));
    (tmp, root)
}

/// N material folders × 3 maps (BACKPACK_BENCH_N, default 800).
fn big_library() -> (TempDir, PathBuf, usize) {
    let n: usize = std::env::var("BACKPACK_BENCH_N").ok().and_then(|v| v.parse().ok()).unwrap_or(800);
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("BACKPACK");
    let bench = root.join("ASSETS").join("Materials").join("Bench");
    let mut seed: u64 = 42;
    for i in 0..n {
        let suffix: String = (0..5)
            .map(|_| {
                seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                (b'a' + ((seed >> 33) % 26) as u8) as char
            })
            .collect();
        let name = format!("Mat_{i:05}_{suffix}");
        let dir = bench.join(&name);
        for map in ["albedo", "normal", "roughness"] {
            make_png(&dir.join(format!("{name}_{map}.png")), (8, 8), [120, 80, 200]);
        }
    }
    (tmp, root, n)
}

fn names(mats: &[scanner::ScannedMaterial]) -> HashSet<String> {
    mats.iter().map(|m| m.name.clone()).collect()
}

// ---------------------------------------------------------------------------
// 1. map_detector — PBR sub-type detection
// ---------------------------------------------------------------------------

macro_rules! subtype_cases {
    ($($name:ident: $stem:expr => $expected:expr,)*) => {$(
        #[test]
        fn $name() {
            let result = map_detector::detect_sub_type($stem);
            assert_eq!(result, $expected, "{:?} -> {:?}, expected {:?}", $stem, result, $expected);
        }
    )*};
}

subtype_cases! {
    test_map_detector_subtype_albedo: "Rock_Mossy_albedo" => "albedo",
    test_map_detector_subtype_normal: "Rock_Mossy_Normal" => "normal",
    test_map_detector_subtype_roughness_upper: "Rock_Mossy_ROUGHNESS" => "roughness",
    test_map_detector_subtype_d: "Rock_Mossy_D" => "albedo",
    test_map_detector_subtype_n: "Rock_Mossy_N" => "normal",
    test_map_detector_subtype_r: "Rock_Mossy_R" => "roughness",
    test_map_detector_subtype_m: "Rock_Mossy_M" => "metallic",
    test_map_detector_subtype_h: "Rock_Mossy_H" => "displacement",
    test_map_detector_subtype_res_suffix: "Rock_Mossy_albedo_4K" => "albedo",
    test_map_detector_subtype_variant: "Rock_Mossy_normal_VAR1" => "normal",
    test_map_detector_subtype_lod: "Rock_Mossy_albedo_LOD0" => "albedo",
}

#[test]
fn test_map_detector_single_letter_only_matches_final_part() {
    // 'Nathan_albedo' must not be misread as 'N' (normal).
    assert_eq!(map_detector::detect_sub_type("Nathan_albedo"), "albedo");
}

#[test]
fn test_group_into_materials() {
    let (_tmp, root) = small_library();
    let mat_dir = root.join("ASSETS").join("Materials").join("Substance").join("Rock_Mossy");
    let files: Vec<PathBuf> =
        fs::read_dir(&mat_dir).unwrap().flatten().map(|e| e.path()).filter(|p| pyfs::ext_lower(p) == ".png").collect();
    let grouped = map_detector::group_into_materials(&files);
    let maps = grouped.get("Rock_Mossy").expect("Rock_Mossy group");
    for sub in ["albedo", "normal", "roughness"] {
        assert!(maps.contains_key(sub), "missing {sub}");
    }
}

// ---------------------------------------------------------------------------
// 2. scanner
// ---------------------------------------------------------------------------

#[test]
fn test_scan_finds_complete_material() {
    let (_tmp, root) = small_library();
    let (materials, _) = scanner::scan_backpack(&root.join("ASSETS"));
    assert!(names(&materials).contains("Rock_Mossy"));
}

#[test]
fn test_scan_finds_incomplete_material() {
    // An incomplete PBR set (no roughness) is still an asset.
    let (_tmp, root) = small_library();
    let (materials, _) = scanner::scan_backpack(&root.join("ASSETS"));
    assert!(names(&materials).contains("Rock_Cracked"));
}

#[test]
fn test_scan_finds_model_folder() {
    // scan_backpack doesn't cover Models/; the app path is
    // build_folder_tree + scan_folder_recursive.
    let (_tmp, root) = small_library();
    let tree = build_folder_tree(&root, false);
    let node = tree.find_by_name("3D_Assets").expect("3D_Assets node in tree");
    let (materials, _) = scanner::scan_folder_recursive(node, &root);
    assert!(names(&materials).contains("Barrel_01"));
}

#[test]
fn test_scan_skips_hidden_dirs() {
    let (_tmp, root) = small_library();
    png(&root.join("ASSETS").join("Materials").join("Substance").join(".preview").join("ghost_albedo.png"));
    let (materials, _) = scanner::scan_backpack(&root.join("ASSETS"));
    let found = names(&materials);
    assert!(!found.contains("ghost"));
    assert!(!found.contains(".preview"));
}

// ---------------------------------------------------------------------------
// 3. metadata — sidecar round trip
// ---------------------------------------------------------------------------

#[test]
fn test_metadata_roundtrip_material() {
    let (_tmp, root) = small_library();
    let mat_dir = root.join("ASSETS").join("Materials").join("Substance").join("Rock_Mossy");
    let written = MaterialMeta {
        tags: vec!["stone".into(), "outdoor".into()],
        rating: 4,
        notes: "test note".into(),
        ..Default::default()
    };
    meta::write_material_meta(&mat_dir, &written).unwrap();
    let loaded = meta::read_material_meta(&mat_dir);
    assert_eq!(loaded.tags, vec!["stone", "outdoor"]);
    assert_eq!(loaded.rating, 4);
    assert_eq!(loaded.notes, "test note");

    // Legacy location while no library root is set.
    let sidecar = mat_dir.join(".json").join("Rock_Mossy_backpack.json");
    assert!(sidecar.exists());
    let data: serde_json::Value = serde_json::from_str(&fs::read_to_string(&sidecar).unwrap()).unwrap();
    assert_eq!(data["rating"], 4);
}

#[test]
fn test_metadata_missing_returns_default() {
    let (_tmp, root) = small_library();
    let mat_dir = root.join("ASSETS").join("Materials").join("Substance").join("Rock_Cracked");
    let loaded = meta::read_material_meta(&mat_dir);
    assert_eq!(loaded.rating, 0);
    assert!(loaded.tags.is_empty());
}

// ---------------------------------------------------------------------------
// 4. index consistency
// ---------------------------------------------------------------------------

#[test]
fn test_index_matches_full_scan() {
    let (_tmp, root) = small_library();
    let (full, _) = scanner::scan_backpack(&root.join("ASSETS"));
    index::build_index(&root, false).unwrap();
    let (indexed, _) = index::load_from_index(&root).unwrap();
    let mut a: Vec<_> = full.iter().map(|m| m.name.clone()).collect();
    let mut b: Vec<_> = indexed.iter().map(|m| m.name.clone()).collect();
    a.sort();
    b.sort();
    assert_eq!(a, b);
}

#[test]
fn test_index_incremental_skips_unchanged() {
    // The second run must not re-enter unchanged folders (directory
    // listings are counted per thread, like the harness' scandir patch).
    let (_tmp, root) = small_library();
    index::build_index(&root, false).unwrap();
    let before = pyfs::scandir_calls();
    index::build_index(&root, false).unwrap(); // no changes
    let calls = pyfs::scandir_calls() - before;
    assert!(calls < 5, "incremental scan listed {calls} directories");
}

// ---------------------------------------------------------------------------
// 5. benchmarks (`cargo test --test harness benchmark -- --nocapture`)
// ---------------------------------------------------------------------------

#[test]
fn test_benchmark_full_scan_baseline() {
    let (_tmp, root, n) = big_library();
    let start = Instant::now();
    let (materials, _) = scanner::scan_backpack(&root.join("ASSETS"));
    let elapsed = start.elapsed().as_secs_f64();
    println!(
        "\n[benchmark] full scan: {n} materials in {elapsed:.3}s ({:.3} ms/asset)",
        elapsed / n.max(1) as f64 * 1000.0
    );
    assert_eq!(materials.len(), n);
}

#[test]
fn test_benchmark_second_scan_is_faster() {
    let (_tmp, root, _n) = big_library();
    let t0 = Instant::now();
    index::build_index(&root, false).unwrap();
    let first = t0.elapsed().as_secs_f64();
    let t0 = Instant::now();
    index::build_index(&root, false).unwrap(); // unchanged → incremental
    let second = t0.elapsed().as_secs_f64();
    println!("\n[benchmark] first={first:.3}s second={second:.3}s speedup={:.1}x", first / second.max(1e-6));
    assert!(second < first * 0.3, "incremental scan not fast enough");
}

// ---------------------------------------------------------------------------
// 6. PBR completeness
// ---------------------------------------------------------------------------

#[test]
fn test_material_completeness_flag() {
    let (_tmp, root) = small_library();
    let (materials, _) = scanner::scan_backpack(&root.join("ASSETS"));
    let get = |mats: &[scanner::ScannedMaterial], n: &str| mats.iter().find(|m| m.name == n).cloned().unwrap();
    assert!(get(&materials, "Rock_Mossy").is_complete);
    let cracked = get(&materials, "Rock_Cracked");
    assert!(!cracked.is_complete);
    assert!(cracked.missing_maps.contains(&"roughness".to_string()));

    // The flag survives the index payload round trip.
    let (indexed, _) = index::load_from_index(&root).unwrap();
    let cracked2 = get(&indexed, "Rock_Cracked");
    assert!(!cracked2.is_complete);
    assert!(cracked2.missing_maps.contains(&"roughness".to_string()));
}

#[test]
fn test_model_folders_never_flagged_incomplete() {
    let (_tmp, root) = small_library();
    let tree = build_folder_tree(&root, false);
    let node = tree.find_by_name("3D_Assets").unwrap();
    let (materials, _) = scanner::scan_folder_recursive(node, &root);
    let barrel = materials.iter().find(|m| m.name == "Barrel_01").unwrap();
    assert!(barrel.is_complete);
    assert!(barrel.missing_maps.is_empty());
}

// ---------------------------------------------------------------------------
// 7. geometry caches
// ---------------------------------------------------------------------------

#[test]
fn test_geo_cache_detection() {
    assert!(geo::is_geo_cache("fire.1001.bgeo.sc"));
    assert!(geo::is_geo_cache("smoke.vdb"));
    assert!(geo::is_geo_cache("points.bgeo"));
    assert!(geo::is_geo_cache("mesh.geo"));
    assert!(!geo::is_geo_cache("albedo.png"));
    assert!(!geo::is_geo_cache("scene.hip"));
    // Double extensions: longest match first.
    assert_eq!(geo::cache_suffix("fire.1001.bgeo.sc"), ".bgeo.sc");
    assert_eq!(geo::cache_suffix("smoke.vdb"), ".vdb");
}

#[test]
fn test_geo_sequence_detection() {
    let tmp = TempDir::new().unwrap();
    for f in 1001..1011 {
        fs::write(tmp.path().join(format!("fire.{f}.bgeo.sc")), b"x").unwrap();
    }
    fs::write(tmp.path().join("unrelated.bgeo.sc"), b"x").unwrap();

    let seq = geo::detect_sequence(&tmp.path().join("fire.1003.bgeo.sc")).expect("sequence");
    assert_eq!((seq.start, seq.end, seq.count), (1001, 1010, 10));
    assert_eq!(seq.summary(), "1001-1010 (10 frames)");
    assert_eq!(pyfs::file_name(&seq.representative), "fire.1006.bgeo.sc");
    assert!(geo::detect_sequence(&tmp.path().join("unrelated.bgeo.sc")).is_none());
}

#[test]
fn test_geo_text_probe_counts() {
    let tmp = TempDir::new().unwrap();
    let geo_path = tmp.path().join("box.geo");
    fs::write(&geo_path, r#"["fileversion","20.5.b","pointcount",8,"primitivecount",6,"attributes",[]]"#).unwrap();
    let info = geo::probe(&geo_path);
    assert_eq!(info.point_count, Some(8));
    assert_eq!(info.prim_count, Some(6));
}

#[test]
fn test_vdb_probe_graceful() {
    let tmp = TempDir::new().unwrap();
    // magic + file version (222) + library version (8.1), then truncated:
    // parsing must stop cleanly and keep the fields it got.
    let vdb = tmp.path().join("smoke.vdb");
    let mut bytes = b"\x20BDV\x00\x00\x00\x00".to_vec();
    for v in [222u32, 8, 1] {
        bytes.extend_from_slice(&v.to_le_bytes());
    }
    fs::write(&vdb, bytes).unwrap();
    let info = geo::probe(&vdb);
    assert_eq!(info.vdb_file_version, Some(222));
    assert_eq!(info.vdb_lib_version.as_deref(), Some("8.1"));
    // Junk file → no panic, only basic info.
    let junk = tmp.path().join("junk.vdb");
    fs::write(&junk, b"NOT A VDB FILE").unwrap();
    assert_eq!(geo::probe(&junk).vdb_file_version, None);
}

#[test]
fn test_geo_preview_card_and_sequence_representative() {
    // 512 px JPEG card; every sequence member resolves to the single
    // representative-frame preview (no card per frame).
    let tmp = TempDir::new().unwrap();
    for f in 1001..1006 {
        fs::write(tmp.path().join(format!("fire.{f}.bgeo.sc")), vec![b'x'; 64]).unwrap();
    }
    let p1 = preview::ensure_preview(&tmp.path().join("fire.1001.bgeo.sc"), false).expect("preview");
    let p2 = preview::ensure_preview(&tmp.path().join("fire.1005.bgeo.sc"), false).expect("preview");
    assert!(p1.exists());
    assert_eq!(p1, p2, "sequence members must share the representative preview");
    assert!(pyfs::file_name(&p1).contains("1003"), "middle frame must be the thumbnail target");

    let img = image::open(&p1).unwrap();
    assert_eq!((img.width(), img.height()), (512, 512));

    let cards: Vec<_> = fs::read_dir(tmp.path().join(".preview"))
        .unwrap()
        .flatten()
        .filter(|e| pyfs::ext_lower(&e.path()) == ".jpg")
        .collect();
    assert_eq!(cards.len(), 1);
}

#[test]
fn test_geo_pointcloud_render() {
    let tmp = TempDir::new().unwrap();
    let pts: Vec<[f64; 3]> = (0..200).map(|x| [x as f64 * 0.1, (x % 7) as f64 * 0.2, (x % 3) as f64 * 0.3]).collect();
    let doc = serde_json::json!([
        "fileversion",
        "20.5",
        "pointcount",
        pts.len(),
        "attributes",
        [
            "pointattributes",
            [[
                ["scope", "public", "type", "numeric", "name", "P"],
                ["size", 3, "storage", "fpreal32", "values", ["size", 3, "storage", "fpreal32", "tuples", pts]]
            ],]
        ],
    ]);
    let geo_path = tmp.path().join("cloud.geo");
    fs::write(&geo_path, doc.to_string()).unwrap();

    let (points, _bbox) = geo::load_geo_points(&geo_path, 50_000).expect("points");
    assert_eq!(points.len(), 200);

    let out = tmp.path().join("cloud_preview.jpg");
    assert!(geo::generate_geo_preview(&geo_path, &out, None));
    assert!(out.exists());
}
