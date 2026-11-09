//! Time the scan phases on a library.
//!
//!     cargo run --release -p backpack-core --example scan_bench -- <BACKPACK root>

use std::path::PathBuf;
use std::time::Instant;

use backpack_core::folder_model::build_folder_tree;
use backpack_core::root::set_backpack_root;
use backpack_core::{index, scanner};

fn main() {
    let root = PathBuf::from(std::env::args().nth(1).expect("usage: scan_bench <BACKPACK root>"));
    set_backpack_root(Some(root.clone()));
    let assets = root.join("ASSETS");

    let t = Instant::now();
    let dirs = scanner::collect_material_dirs(&assets.join("Materials"));
    println!("collect_material_dirs: {} dirs in {:.3}s", dirs.len(), t.elapsed().as_secs_f64());

    let t = Instant::now();
    let tree = build_folder_tree(&root, false);
    let (m, a) = scanner::scan_folder_recursive(&tree, &root);
    println!("scan_folder_recursive: {} materials, {} assets in {:.3}s", m.len(), a.len(), t.elapsed().as_secs_f64());

    let t = Instant::now();
    let (m, a) = scanner::scan_backpack_full(&assets);
    println!("scan_backpack_full: {} materials, {} assets in {:.3}s", m.len(), a.len(), t.elapsed().as_secs_f64());

    let t = Instant::now();
    index::build_index(&root, true).unwrap();
    println!("build_index(force): {:.3}s", t.elapsed().as_secs_f64());

    let t = Instant::now();
    index::build_index(&root, false).unwrap();
    println!("build_index(incremental): {:.3}s", t.elapsed().as_secs_f64());

    let t = Instant::now();
    let (m, _) = index::load_from_index(&root).unwrap();
    println!("load_from_index: {} materials in {:.3}s", m.len(), t.elapsed().as_secs_f64());
}
