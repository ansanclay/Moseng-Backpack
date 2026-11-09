//! Dump scan results of a library as JSON, for cross-checking against the
//! Python scanner (`tests/xcheck_scan.py`).
//!
//!     cargo run --release -p backpack-core --example dump_scan -- <BACKPACK root>

use std::path::{Path, PathBuf};

use backpack_core::folder_model::build_folder_tree;
use backpack_core::pyfs::norm_str;
use backpack_core::root::set_backpack_root;
use backpack_core::scanner::{self, ScannedAsset, ScannedMaterial};
use serde_json::{Value, json};

fn p(path: &Option<PathBuf>) -> Value {
    path.as_deref().map(|x| Value::String(norm_str(x))).unwrap_or(Value::Null)
}

fn asset(a: &ScannedAsset) -> Value {
    json!({
        "path": norm_str(&a.path), "filename": a.filename, "rel_path": a.rel_path,
        "asset_type": a.asset_type, "sub_type": a.sub_type, "meta": a.meta,
        "has_json": a.has_json, "material_folder": a.material_folder,
        "preview_cache": p(&a.preview_cache),
    })
}

fn material(m: &ScannedMaterial) -> Value {
    json!({
        "path": norm_str(&m.path), "name": m.name, "rel_path": m.rel_path, "source": m.source,
        "preview_path": p(&m.preview_path), "maps": m.maps.iter().map(asset).collect::<Vec<_>>(),
        "meta": m.meta, "has_json": m.has_json, "preview_cache": p(&m.preview_cache),
        "is_complete": m.is_complete, "missing_maps": m.missing_maps,
    })
}

fn main() {
    let root = PathBuf::from(std::env::args().nth(1).expect("usage: dump_scan <BACKPACK root>"));
    set_backpack_root(Some(root.clone()));
    let tree = build_folder_tree(&root, true);
    let (tm, ta) = scanner::scan_folder_recursive(&tree, &root);
    let (fm, fa) = scanner::scan_backpack_full(&root.join("ASSETS"));
    let out = json!({
        "tree": {"materials": tm.iter().map(material).collect::<Vec<_>>(), "assets": ta.iter().map(asset).collect::<Vec<_>>()},
        "full": {"materials": fm.iter().map(material).collect::<Vec<_>>(), "assets": fa.iter().map(asset).collect::<Vec<_>>()},
    });
    println!("{}", serde_json::to_string_pretty(&out).unwrap());
    let _ = Path::new("");
}
