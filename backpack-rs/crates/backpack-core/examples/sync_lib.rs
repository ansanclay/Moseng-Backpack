//! Run the Refresh pipeline (sidecars → previews → orphan cleanup) on a
//! library, for cross-checking against the Python app (`tools/xcheck_sync.py`).
//!
//!     cargo run --release -p backpack-core --example sync_lib -- <BACKPACK root>

use std::path::PathBuf;

use backpack_core::root::set_backpack_root;
use backpack_core::{preview, scanner};

fn main() {
    let root = PathBuf::from(std::env::args().nth(1).expect("usage: sync_lib <BACKPACK root>"));
    set_backpack_root(Some(root.clone()));
    let (created, removed) = scanner::sync_json_files(&root, None, &mut |_, _, _| {});
    let previews = preview::sync_previews(&root, None, &|_, _, _| {});
    let orphans = preview::clean_orphaned_previews(&root);
    println!("{created} {removed} {previews} {orphans}");
}
