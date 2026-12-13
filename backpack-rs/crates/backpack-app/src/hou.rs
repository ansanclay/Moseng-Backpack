//! The link to a running "Moseng's Hassan", shared by the Houdini
//! panel and the Project Browser — one for Houdini (`host.hou`, port 29700)
//! and one for Blender (`host.blend`, 29701), which speak the same protocol.
//!
//! A probe thread pings every 2 s and learns what Houdini has open
//! (protocol 2). Requests run on worker threads, so the UI never waits on
//! the socket; when one finishes, `Host::begin_frame` reports it as a toast
//! and does what was asked to follow (record the version a save made).

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use backpack_core::houdini::{self, Context, Renderer, Session};
use backpack_core::pipeline::VersionInfo;
use serde_json::Value;

/// Which application a link talks to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Dcc {
    #[default]
    Houdini,
    Blender,
}

impl Dcc {
    pub fn label(self) -> &'static str {
        match self {
            Dcc::Houdini => "Houdini",
            Dcc::Blender => "Blender",
        }
    }

    /// Its panel kind, and its name in the pipeline's scene groups (`dcc`).
    pub fn kind(self) -> &'static str {
        match self {
            Dcc::Houdini => "houdini",
            Dcc::Blender => "blender",
        }
    }

    pub fn address(self) -> SocketAddr {
        match self {
            Dcc::Houdini => houdini::address(),
            Dcc::Blender => houdini::blender_address(),
        }
    }
}

/// What to do once a request succeeded.
pub enum After {
    Nothing,
    /// Note what the saved scene version is for (the label and group come
    /// from the path Houdini answers with).
    RecordVersion {
        project: PathBuf,
        info: VersionInfo,
    },
}

struct Pending {
    what: String,
    after: After,
    handle: JoinHandle<Result<Value, String>>,
}

pub struct HoudiniLink {
    pub dcc: Dcc,
    online: Arc<AtomicBool>,
    session: Arc<Mutex<Option<Session>>>,
    started: bool,
    pending: Vec<Pending>,
    /// Where materials go: `/mat`, or a Solaris Material Library.
    pub context: Context,
    /// Which renderer a Solaris material is built for.
    pub renderer: Renderer,
}

impl Default for HoudiniLink {
    fn default() -> Self {
        Self::new(Dcc::Houdini)
    }
}

impl HoudiniLink {
    pub fn new(dcc: Dcc) -> Self {
        Self {
            dcc,
            online: Arc::new(AtomicBool::new(false)),
            session: Arc::new(Mutex::new(None)),
            started: false,
            pending: Vec::new(),
            context: Context::Obj,
            renderer: Renderer::default(),
        }
    }
}

/// A finished request: (what it was, the application's answer, the follow-up).
pub type Done = (String, Result<Value, String>, After);

impl HoudiniLink {
    /// Start probing (once; panels call this when they are shown).
    pub fn ensure_started(&mut self, ctx: &egui::Context) {
        if self.started {
            return;
        }
        self.started = true;
        let (online, session, ctx) = (self.online.clone(), self.session.clone(), ctx.clone());
        let addr = self.dcc.address();
        let _ = std::thread::Builder::new().name(format!("{}-probe", self.dcc.kind())).spawn(move || {
            loop {
                let (now, info) = match houdini::ping_at(addr, Duration::from_millis(1500)) {
                    Err(_) => (false, None),
                    // Busy (cooking): still there, what is open unchanged.
                    Ok(None) => (true, session.lock().ok().and_then(|s| s.clone())),
                    Ok(Some(s)) => (true, Some(s)),
                };
                let changed = online.swap(now, Ordering::Relaxed) != now;
                let mut current = session.lock().unwrap_or_else(|e| e.into_inner());
                if changed || *current != info {
                    *current = info;
                    ctx.request_repaint();
                }
                drop(current);
                std::thread::sleep(Duration::from_secs(2));
            }
        });
    }

    pub fn online(&self) -> bool {
        self.online.load(Ordering::Relaxed)
    }

    pub fn session(&self) -> Option<Session> {
        self.session.lock().ok().and_then(|s| s.clone())
    }

    pub fn busy(&self) -> bool {
        !self.pending.is_empty()
    }

    pub fn send(&mut self, what: impl Into<String>, payload: Value, after: After, ctx: &egui::Context) {
        let (ctx, addr) = (ctx.clone(), self.dcc.address());
        let handle = std::thread::spawn(move || {
            let r = houdini::send_to(addr, &payload).map_err(|e| e.to_string());
            ctx.request_repaint();
            r
        });
        self.pending.push(Pending { what: what.into(), after, handle });
    }

    /// Requests that finished since the last call.
    pub fn poll(&mut self) -> Vec<Done> {
        let mut done = Vec::new();
        let mut i = 0;
        while i < self.pending.len() {
            if self.pending[i].handle.is_finished() {
                let p = self.pending.remove(i);
                let result = p.handle.join().unwrap_or_else(|_| Err("the request failed".into()));
                if result.is_err() {
                    self.online.store(false, Ordering::Relaxed);
                }
                done.push((p.what, result, p.after));
            } else {
                i += 1;
            }
        }
        done
    }
}
