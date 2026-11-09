//! Importer behaviour (Rust-side; the destination is chosen by the caller).

use std::fs;
use std::path::{Path, PathBuf};

use backpack_core::import::{self, ImportKind};
use image::{Rgb, RgbImage};
use tempfile::TempDir;

fn png(path: &Path) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    RgbImage::from_pixel(4, 4, Rgb([10, 20, 30])).save(path).unwrap();
}

#[test]
fn detects_pbr_set_and_copies_one_folder_per_material() {
    let tmp = TempDir::new().unwrap();
    let src = tmp.path().join("download");
    for m in ["albedo", "normal", "roughness"] {
        png(&src.join(format!("Rock_Wall_{m}.png")));
    }
    fs::write(src.join("readme.txt"), b"hi").unwrap();

    let plan = import::plan_import(std::slice::from_ref(&src));
    assert_eq!(plan.auto_kind, ImportKind::Material);
    assert_eq!(plan.files.len(), 4);
    let maps = plan.groups.get("Rock_Wall").expect("Rock_Wall group");
    assert_eq!(import::known_maps(maps), 3);

    let dest = tmp.path().join("lib").join("PBR_Materials");
    let report = import::import_as_materials(&plan, &dest).unwrap();
    assert_eq!(report.copied.len(), 3, "only grouped images are copied");
    assert_eq!(report.folders, vec![dest.join("Rock_Wall")]);
    assert!(dest.join("Rock_Wall").join("Rock_Wall_normal.png").exists());

    // Re-importing keeps existing files.
    let again = import::import_as_materials(&plan, &dest).unwrap();
    assert!(again.copied.is_empty());
    assert_eq!(again.skipped_existing, 3);
}

#[test]
fn flat_import_renames_clashes() {
    let tmp = TempDir::new().unwrap();
    let a = tmp.path().join("a").join("noise.png");
    let b = tmp.path().join("b").join("noise.png");
    png(&a);
    png(&b);
    let plan = import::plan_import(&[a.clone(), b.clone()]);
    assert_eq!(plan.auto_kind, ImportKind::Texture);

    let dest = tmp.path().join("Textures");
    let report = import::import_flat(&plan.files, &dest).unwrap();
    let names: Vec<String> =
        report.copied.iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
    assert_eq!(names, vec!["noise.png", "noise_1.png"]);
}

#[test]
fn kind_detection_order() {
    let tmp = TempDir::new().unwrap();
    let ies = tmp.path().join("window.ies");
    fs::write(&ies, b"IESNA").unwrap();
    let tex = tmp.path().join("photo.jpg");
    png(&tex.with_extension("png"));
    assert_eq!(import::plan_import(&[ies.clone(), tex.with_extension("png")]).auto_kind, ImportKind::Gobo);
    let other: PathBuf = tmp.path().join("notes.txt");
    fs::write(&other, b"x").unwrap();
    assert_eq!(import::plan_import(&[other]).auto_kind, ImportKind::Other);
    assert_eq!(import::plan_import(&[]).auto_kind, ImportKind::Other);
}
