//! Houdini: send the selected material (full RS material network in /mat)
//! or texture (a node in the active RS Material Builder) to a running
//! "Backpack for Houdini" session over TCP 29700.
//!
//! The connection probe runs every 3 s on its own thread and sending runs on
//! a worker, so the UI never blocks on the socket (the Python panel sent on
//! the UI thread with a 4 s timeout).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use backpack_core::houdini;
use egui::{RichText, Ui};
use serde_json::Value;

use crate::extension::{Extension, Slot};
use crate::host::{Host, Item};
use crate::icons::Icon;
use crate::theme;
use crate::util;
use crate::widgets::{Kind, Tone, badge, button};

const OFFLINE_HELP: &str = "Backpack for Houdini is not running.\n\
                            In Houdini, open the Backpack shelf and press Start Backpack.";

#[derive(Clone, Copy, PartialEq)]
enum SendKind {
    Material,
    Image,
}

struct Sending {
    kind: SendKind,
    handle: JoinHandle<Result<Value, String>>,
}

#[derive(Default)]
pub struct Houdini {
    online: Arc<AtomicBool>,
    poller: bool,
    sending: Option<Sending>,
    /// (message, success, shown at)
    result: Option<(String, bool, Instant)>,
}

impl Houdini {
    fn start_poller(&mut self, ctx: &egui::Context) {
        self.poller = true;
        let online = self.online.clone();
        let ctx = ctx.clone();
        let _ = std::thread::Builder::new().name("houdini-probe".into()).spawn(move || {
            loop {
                let now = houdini::is_available();
                if online.swap(now, Ordering::Relaxed) != now {
                    ctx.request_repaint();
                }
                std::thread::sleep(Duration::from_secs(3));
            }
        });
    }

    fn finish_send(&mut self) {
        let Some(s) = self.sending.take_if(|s| s.handle.is_finished()) else { return };
        let msg = match s.handle.join() {
            Ok(Ok(resp)) => {
                let text = match s.kind {
                    SendKind::Material => {
                        let node = resp.get("node").and_then(Value::as_str).unwrap_or("");
                        if node.is_empty() { "Building".to_string() } else { format!("Building · {node}") }
                    }
                    SendKind::Image => match resp.get("message").and_then(Value::as_str) {
                        Some(m) if !m.is_empty() => m.to_string(),
                        _ => "Added to Builder".to_string(),
                    },
                };
                (text, true)
            }
            Ok(Err(_)) | Err(_) => {
                self.online.store(false, Ordering::Relaxed);
                (OFFLINE_HELP.to_string(), false)
            }
        };
        self.result = Some((msg.0, msg.1, Instant::now()));
    }

    fn send(&mut self, kind: SendKind, payload: Value, ctx: &egui::Context) {
        let ctx = ctx.clone();
        let handle = std::thread::spawn(move || {
            let r = houdini::send_to(houdini::address(), &payload).map_err(|e| e.to_string());
            ctx.request_repaint();
            r
        });
        self.result = None;
        self.sending = Some(Sending { kind, handle });
    }
}

impl Extension for Houdini {
    fn kind(&self) -> &'static str {
        "houdini"
    }

    fn title(&self, _host: &Host, _me: &str) -> String {
        "Houdini".into()
    }

    fn default_slot(&self) -> Slot {
        Slot::RightBottom
    }

    fn ui(&mut self, ui: &mut Ui, host: &mut Host, me: &str) {
        if !self.poller {
            self.start_poller(ui.ctx());
        }
        self.finish_send();
        let pal = host.palette;
        let online = self.online.load(Ordering::Relaxed);

        ui.horizontal(|ui| {
            if online {
                badge(ui, &pal, Some(Icon::Check), "Connected", Tone::Ok);
            } else {
                badge(ui, &pal, None, "Offline", Tone::Neutral);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let address = format!("127.0.0.1:{}", houdini::PORT);
                ui.label(RichText::new(address).font(theme::mono(10.5)).color(pal.faint));
            });
        });

        // What would be sent: a material, or a single texture, selected in
        // the Explorer wired into this panel.
        let pane = host.pane_for(me);
        let selected: &[std::path::PathBuf] = pane.map(|p| p.selection()).unwrap_or(&[]);
        let target = match selected {
            [one] => match pane.and_then(|p| p.item(one)) {
                Some(Item::Material(m)) => Some((
                    SendKind::Material,
                    m.name.clone(),
                    util::plural(m.maps.len(), "map", "maps"),
                    "Build RS Material",
                )),
                Some(Item::Asset(a)) if a.asset_type == "texture" => {
                    let sub = if a.sub_type.is_empty() { "albedo" } else { a.sub_type.as_str() };
                    Some((SendKind::Image, a.filename.clone(), sub.to_string(), "Add to RS Builder"))
                }
                _ => None,
            },
            _ => None,
        };
        ui.add_space(6.0);
        match &target {
            Some((_, name, detail, _)) => {
                ui.add(egui::Label::new(RichText::new(name).font(theme::mono(12.5)).color(pal.text)).truncate());
                ui.label(RichText::new(detail).size(11.5).color(pal.muted));
            }
            None => {
                ui.label(RichText::new("Select one material or texture in the Explorer.").color(pal.muted));
            }
        }

        let busy = self.sending.is_some();
        if let Some((kind, _, _, action)) = target {
            ui.add_space(6.0);
            let text = if busy { "Sending…" } else { action };
            let r =
                ui.add_enabled_ui(online && !busy, |ui| button(ui, &pal, Kind::Primary, Some(Icon::Send), text)).inner;
            let r = if online { r } else { r.on_disabled_hover_text(OFFLINE_HELP) };
            if r.clicked() {
                let payload = match pane.and_then(|p| p.item(&selected[0])) {
                    Some(Item::Material(m)) => houdini::material_from_scan(m),
                    Some(Item::Asset(a)) => houdini::image_from_scan(a),
                    None => return,
                };
                self.send(kind, payload, ui.ctx());
            }
        }

        if let Some((msg, ok, at)) = &self.result {
            let age = at.elapsed();
            if *ok && age > Duration::from_secs(4) {
                self.result = None;
            } else {
                ui.add_space(6.0);
                if *ok {
                    badge(ui, &pal, Some(Icon::Check), msg, Tone::Ok);
                    ui.ctx().request_repaint_after(Duration::from_secs(4).saturating_sub(age));
                } else {
                    ui.label(RichText::new(msg).size(11.5).color(pal.danger));
                }
            }
        }
        if !online && self.result.is_none() {
            ui.add_space(6.0);
            ui.label(RichText::new(OFFLINE_HELP).size(11.5).color(pal.muted));
        }
    }
}
