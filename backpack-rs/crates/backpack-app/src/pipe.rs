//! The open project's pipeline, shared by the Project Browser, the Media
//! Player and the Houdini panel: its settings and the latest scan, made on
//! a worker thread whenever the project opens or something changes.

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};

use backpack_core::pipeline::{self, Output, PipeFilter, PipelineConfig, ProjectScan};

/// A render (or any output) picked in a Project Browser, for the Media
/// Player wired to it.
#[derive(Clone, Debug, PartialEq)]
pub struct Pick {
    pub output: Output,
    pub version: usize,
    pub layer: usize,
}

pub struct Pipeline {
    pub project: Option<PathBuf>,
    pub cfg: PipelineConfig,
    /// The settings file exists (otherwise they were guessed).
    pub saved: bool,
    pub scan: Option<Arc<ProjectScan>>,
    pub scanning: bool,
    generation: u64,
    tx: Sender<(u64, ProjectScan)>,
    rx: Receiver<(u64, ProjectScan)>,
    /// What each Project Browser has picked for its players, by its key.
    pub picks: HashMap<String, Pick>,
    /// What the Project Browsers show (the Filter panel sets it in
    /// Project mode); cleared when another project opens.
    pub filter: PipeFilter,
}

/// Now, in seconds since 1970 (as version and file times).
pub fn now() -> f64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64())
}

impl Default for Pipeline {
    fn default() -> Self {
        let (tx, rx) = channel();
        Self {
            project: None,
            cfg: PipelineConfig::default(),
            saved: false,
            scan: None,
            scanning: false,
            generation: 0,
            tx,
            rx,
            picks: HashMap::new(),
            filter: PipeFilter::default(),
        }
    }
}

impl Pipeline {
    /// Follow the open project (`None` when it closes).
    pub fn open(&mut self, project: Option<&Path>, ctx: &egui::Context) {
        self.project = project.map(Path::to_path_buf);
        self.scan = None;
        self.picks.clear();
        self.filter = PipeFilter::default();
        match project {
            Some(p) => {
                self.cfg = PipelineConfig::load(p);
                self.saved = PipelineConfig::exists(p);
                self.rescan(ctx);
            }
            None => {
                self.cfg = PipelineConfig::default();
                self.saved = false;
                self.scanning = false;
                self.generation += 1;
            }
        }
    }

    /// Read the project again (the last scan stays shown meanwhile).
    pub fn rescan(&mut self, ctx: &egui::Context) {
        let Some(project) = self.project.clone() else { return };
        self.generation += 1;
        self.scanning = true;
        let (generation, cfg, tx, ctx) = (self.generation, self.cfg.clone(), self.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let scan = pipeline::scan(&project, &cfg);
            let _ = tx.send((generation, scan));
            ctx.request_repaint();
        });
    }

    /// A scan arrived (call once per frame).
    pub fn poll(&mut self) -> bool {
        let mut got = false;
        while let Ok((generation, scan)) = self.rx.try_recv() {
            if generation == self.generation {
                self.scan = Some(Arc::new(scan));
                self.scanning = false;
                got = true;
            }
        }
        got
    }

    pub fn save_config(&mut self) -> io::Result<()> {
        let Some(p) = &self.project else { return Ok(()) };
        self.cfg.save(p)?;
        self.saved = true;
        Ok(())
    }
}
