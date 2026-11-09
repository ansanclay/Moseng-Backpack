//! Dump the Synapse graph of a folder as JSON, for cross-checking against
//! the Python `SynapseView` (`tools/xcheck_graph.py`).
//!
//!     cargo run --release -p backpack-core --example dump_graph -- <BACKPACK root> [folder]

use std::path::PathBuf;

use backpack_core::folder_model::build_folder_tree;
use backpack_core::graph::{Graph, build_graph};
use backpack_core::pyfs::norm_str;
use backpack_core::root::set_backpack_root;
use backpack_core::scanner;
use serde_json::{Value, json};

fn dump(g: &Graph) -> Value {
    let mut present: Vec<&String> = g.present.iter().collect();
    present.sort();
    json!({
        "nodes": g.nodes.iter().map(|n| json!([n.label, n.kind.as_str(), n.path.as_deref().map(norm_str)])).collect::<Vec<_>>(),
        "edges": g.edges.iter().map(|(a, b, s)| json!([a, b, s])).collect::<Vec<_>>(),
        "total": g.total,
        "shown": g.shown,
        "folder_count": g.folder_count,
        "present": present,
    })
}

fn main() {
    let mut args = std::env::args().skip(1);
    let root = PathBuf::from(args.next().expect("usage: dump_graph <BACKPACK root> [folder]"));
    set_backpack_root(Some(root.clone()));
    let tree = build_folder_tree(&root, true);
    let node = match args.next() {
        Some(folder) => tree.find(&PathBuf::from(folder)).expect("folder is not a library tree node").clone(),
        None => tree,
    };
    let (mats, assets) = scanner::scan_folder_recursive(&node, &root);
    let out =
        json!({"capped": dump(&build_graph(&mats, &assets, false)), "all": dump(&build_graph(&mats, &assets, true))});
    println!("{out}");
}
