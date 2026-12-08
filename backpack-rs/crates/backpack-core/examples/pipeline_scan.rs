//! Print what the pipeline finds in a project (read-only):
//! `cargo run --release -p backpack-core --example pipeline_scan -- J:\PROJECTS\Rubix`
use std::path::Path;
use std::time::Instant;

use backpack_core::pipeline::{self, PipelineConfig};

fn main() {
    let arg = std::env::args().nth(1).expect("project folder");
    let project = Path::new(&arg);
    let cfg = PipelineConfig::load(project);
    let t = Instant::now();
    let scan = pipeline::scan(project, &cfg);
    println!("{} — {:.0} ms", scan.name, t.elapsed().as_secs_f64() * 1000.0);
    for (role, p) in &scan.roles {
        println!("  role {role:8} {}", p.display());
    }
    for e in &scan.entities {
        let n = scan.scenes_of(e.kind, &e.name).count();
        println!("  {:?} {} ({n} scene groups)", e.kind, e.name);
    }
    for g in &scan.scenes {
        let labels: Vec<&str> = g.versions.iter().map(|v| v.label.as_str()).collect();
        println!("    scene [{}] {} / {} / {}  {:?}", g.dcc, g.entity, g.task, g.title(), labels);
    }
    for o in scan.products.iter().chain(&scan.media) {
        let v = o.latest();
        let frames: usize = v.layers.iter().map(|l| l.1.frames.len().max(1)).sum();
        println!(
            "    {:?} {} @ {}  versions {}  latest {:?}  layers {}  files {frames}  {}",
            o.kind,
            o.name,
            o.location,
            o.versions.len(),
            v.label,
            v.layers.len(),
            o.format()
        );
        if let Some(w) = &v.wedge {
            println!("      wedge {} of {}: {:?}", w.index, w.count, w.values);
        }
    }
}
