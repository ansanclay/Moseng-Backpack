//! Downscale a material folder (cross-check helper for `tools/xcheck_downscale.py`).
//!
//!     cargo run --release -p backpack-core --example downscale_dir -- <folder> <2K|1K|512…>

use std::path::PathBuf;

use backpack_core::downscale::downscale_material;
use backpack_core::pyfs::file_name;

fn main() {
    let mut args = std::env::args().skip(1);
    let folder = PathBuf::from(args.next().expect("usage: downscale_dir <folder> <target>"));
    let target = args.next().expect("usage: downscale_dir <folder> <target>");
    let report = downscale_material(&folder, &target);
    let created: Vec<String> = report.created.iter().map(|p| file_name(p)).collect();
    println!("{}", serde_json::json!({"created": created, "errors": report.errors.len()}));
}
