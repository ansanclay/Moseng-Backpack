//! Synapse: a force-directed graph of the open folder (port of the Python
//! `SynapseView`). Items link to their folders (structure, steel) and to tag
//! hubs (relationships, coloured by file type). The graph itself comes from
//! `backpack_core::graph`; this panel only lays it out and draws it.
//!
//! Hover spotlights a node's links; drag nodes, drag the background to pan,
//! scroll to zoom. Click an item to select it in the Explorer, double-click
//! to open it; double-click a folder to open that folder in the Explorer.
//! The simulation only runs while the panel is visible and stops once the
//! layout settles.

use std::f32::consts::TAU;

use backpack_core::graph::{self, FOLDER_COLOR, Graph, NodeKind, TYPE_ORDER};
use backpack_core::patterns::tag_color_for_name;
use egui::{Align2, Color32, FontId, Pos2, Rect, RichText, Sense, Stroke, StrokeKind, Ui, Vec2, pos2, vec2};

use crate::event::Event;
use crate::extension::{Extension, Slot};
use crate::host::Host;
use crate::theme::parse_hex;
use crate::util;

const K_REP: f32 = 5200.0;
const K_ATTR: f32 = 0.02;
const REST: f32 = 60.0;
const K_CENTER: f32 = 0.012;
const DAMP: f32 = 0.86;
const MAX_SPEED: f32 = 28.0;
const SETTLE: f32 = 0.04;
const ITEM_LABEL: Color32 = Color32::from_rgb(170, 174, 166);

struct Body {
    pos: Vec2,
    vel: Vec2,
    r: f32,
    color: Color32,
}

pub struct Synapse {
    graph: Graph,
    bodies: Vec<Body>,
    adj: Vec<Vec<usize>>,
    show_all: bool,
    dirty: bool,
    settled: bool,
    zoom: f32,
    /// Screen offset of the world origin from the panel's top-left.
    pan: Option<Vec2>,
    hover: Option<usize>,
    drag: Option<usize>,
    /// The Explorer wired into this Synapse (`items` port).
    source: Option<String>,
}

impl Default for Synapse {
    fn default() -> Self {
        Self {
            graph: Graph::default(),
            bodies: Vec::new(),
            adj: Vec::new(),
            show_all: false,
            dirty: true,
            settled: true,
            zoom: 1.0,
            pan: None,
            hover: None,
            drag: None,
            source: None,
        }
    }
}

fn hex(s: &str) -> Color32 {
    parse_hex(s).unwrap_or(Color32::GRAY)
}

fn with_alpha(c: Color32, a: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), a)
}

/// Small deterministic PRNG for the initial layout.
struct Lcg(u64);

impl Lcg {
    fn uniform(&mut self, lo: f32, hi: f32) -> f32 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        lo + (hi - lo) * ((self.0 >> 40) as f32 / (1u64 << 24) as f32)
    }
}

impl Synapse {
    /// Rebuild from the Explorer wired into this Synapse (`items` port);
    /// an unwired Synapse shows nothing, as in Python.
    fn rebuild(&mut self, host: &Host, me: &str) {
        let g = match host.pane_for(me) {
            Some(p) => graph::build_graph(&p.materials, &p.assets, self.show_all),
            None => graph::build_graph(&[], &[], self.show_all),
        };
        self.set_graph(g);
        self.dirty = false;
    }

    fn set_graph(&mut self, g: Graph) {
        self.graph = g;
        let n = self.graph.nodes.len();
        let mut rng = Lcg(1234);
        self.bodies = self
            .graph
            .nodes
            .iter()
            .enumerate()
            .map(|(i, node)| {
                let ang = i as f32 / n.max(1) as f32 * TAU;
                let rad = 40.0 + rng.uniform(0.0, 240.0);
                let pos = vec2(ang.cos() * rad + rng.uniform(-20.0, 20.0), ang.sin() * rad + rng.uniform(-20.0, 20.0));
                let deg = (node.degree as f32).sqrt();
                let (r, color) = match node.kind {
                    NodeKind::Tag => (6.0 + deg * 2.2, hex(&tag_color_for_name(&node.label))),
                    NodeKind::Folder => (6.0 + deg * 1.8, hex(FOLDER_COLOR)),
                    _ => (5.0, hex(graph::type_color(&node.category))),
                };
                Body { pos, vel: Vec2::ZERO, r, color }
            })
            .collect();
        self.adj = vec![Vec::new(); n];
        for &(a, b, _) in &self.graph.edges {
            self.adj[a].push(b);
            self.adj[b].push(a);
        }
        self.hover = None;
        self.drag = None;
        self.settled = n == 0;
        self.dirty = false;
    }

    fn step(&mut self) {
        let n = self.bodies.len();
        if n == 0 {
            self.settled = true;
            return;
        }
        let mut force = vec![Vec2::ZERO; n];
        for i in 0..n {
            let a = self.bodies[i].pos;
            for j in i + 1..n {
                let mut d = a - self.bodies[j].pos;
                let mut d2 = d.length_sq();
                if d2 < 0.01 {
                    d = vec2((i as f32 - j as f32) * 0.1 + 0.1, 0.1);
                    d2 = d.length_sq();
                }
                let f = d / d2.sqrt() * (K_REP / d2);
                force[i] += f;
                force[j] -= f;
            }
        }
        for &(a, b, _) in &self.graph.edges {
            let d = self.bodies[b].pos - self.bodies[a].pos;
            let dist = d.length() + 1e-6;
            let u = d / dist * (K_ATTR * (dist - REST));
            force[a] += u;
            force[b] -= u;
        }
        let mut ke = 0.0;
        for (i, body) in self.bodies.iter_mut().enumerate() {
            if Some(i) == self.drag {
                body.vel = Vec2::ZERO;
                continue;
            }
            let mut v = (body.vel + force[i] - body.pos * K_CENTER) * DAMP;
            let sp = v.length();
            if sp > MAX_SPEED {
                v *= MAX_SPEED / sp;
            }
            body.vel = v;
            body.pos += v;
            ke += v.length_sq();
        }
        self.settled = ke / n as f32 <= SETTLE;
    }

    /// Nearest node within its radius (+5) of a world point.
    fn node_at(&self, w: Vec2) -> Option<usize> {
        self.bodies
            .iter()
            .enumerate()
            .map(|(i, b)| (i, (b.pos - w).length_sq(), b.r))
            .filter(|(_, d, r)| *d <= (r + 5.0) * (r + 5.0))
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(i, _, _)| i)
    }

    fn legend(&self, painter: &egui::Painter, rect: Rect) {
        let mut y = rect.min.y + 16.0;
        let x = rect.min.x + 16.0;
        let font = FontId::proportional(11.0);
        let text = Color32::from_rgb(190, 194, 186);
        for cat in TYPE_ORDER.iter().filter(|c| self.graph.present.contains(**c as &str)) {
            painter.circle_filled(pos2(x, y), 5.0, hex(graph::type_color(cat)));
            painter.text(pos2(x + 12.0, y), Align2::LEFT_CENTER, graph::type_label(cat), font.clone(), text);
            y += 18.0;
        }
        if self.graph.folder_count > 0 {
            painter.rect_filled(Rect::from_center_size(pos2(x, y), vec2(10.0, 10.0)), 2.0, hex(FOLDER_COLOR));
            painter.text(pos2(x + 12.0, y), Align2::LEFT_CENTER, "Folders", font, text);
        }
    }

    fn paint(&self, painter: &egui::Painter, rect: Rect, origin: Vec2, host: &Host) {
        let pal = host.palette;
        let to_screen = |p: Vec2| (origin + p * self.zoom).to_pos2();
        let folder = hex(FOLDER_COLOR);
        let hover_adj = self.hover.map(|h| &self.adj[h]);

        for &(a, b, structural) in &self.graph.edges {
            let active = self.hover.is_some_and(|h| h == a || h == b);
            let base = if structural { folder } else { self.bodies[a].color };
            let stroke = if active {
                Stroke::new(1.8, with_alpha(pal.accent, 220))
            } else if self.hover.is_some() {
                Stroke::new(1.0, with_alpha(base, 20))
            } else if structural {
                Stroke::new(1.4, with_alpha(base, 110))
            } else {
                Stroke::new(1.1, with_alpha(base, 85))
            };
            painter.line_segment([to_screen(self.bodies[a].pos), to_screen(self.bodies[b].pos)], stroke);
        }

        let label_font = FontId::proportional(11.0);
        let folder_edge = Color32::from_rgb(83, 90, 99);
        for (i, (node, body)) in self.graph.nodes.iter().zip(&self.bodies).enumerate() {
            let ps = to_screen(body.pos);
            let r = body.r * self.zoom;
            if !rect.expand(r + 200.0).contains(ps) {
                continue;
            }
            let hovered = self.hover == Some(i);
            let adjacent = hover_adj.is_some_and(|adj| adj.contains(&i));
            let dim = self.hover.is_some() && !hovered && !adjacent;
            let fill = if dim { with_alpha(body.color, 70) } else { body.color };
            let stroke = if hovered {
                Stroke::new(2.0, pal.accent)
            } else if node.kind == NodeKind::Folder {
                Stroke::new(1.0, folder_edge)
            } else {
                Stroke::new(1.0, Color32::from_black_alpha(120))
            };
            if node.kind == NodeKind::Folder {
                let sq = Rect::from_center_size(ps, vec2(r * 2.0, r * 2.0));
                painter.rect_filled(sq, 3.0, fill);
                painter.rect_stroke(sq, 3.0, stroke, StrokeKind::Middle);
            } else {
                painter.circle_filled(ps, r, fill);
                painter.circle_stroke(ps, r, stroke);
            }
            let structural = matches!(node.kind, NodeKind::Tag | NodeKind::Folder);
            let show = (structural && self.zoom > 0.5) || hovered || adjacent || self.zoom > 1.6;
            if show && !dim {
                let label: String = if node.label.chars().count() <= 22 {
                    node.label.clone()
                } else {
                    node.label.chars().take(21).chain(['…']).collect()
                };
                let color = if structural { pal.text } else { ITEM_LABEL };
                painter.text(ps + vec2(r + 4.0, 0.0), Align2::LEFT_CENTER, label, label_font.clone(), color);
            }
        }

        self.legend(painter, rect);
        if self.graph.total > self.graph.shown {
            let mut note = format!("Showing {} of {} items", self.graph.shown, self.graph.total);
            if !self.show_all {
                note.push_str("  ·  ‘Show all connections’ to graph them all");
            }
            painter.text(
                pos2(rect.min.x + 10.0, rect.max.y - 10.0),
                Align2::LEFT_BOTTOM,
                note,
                FontId::proportional(12.0),
                Color32::from_rgb(150, 154, 146),
            );
        }
    }
}

impl Extension for Synapse {
    fn kind(&self) -> &'static str {
        "synapse"
    }

    fn title(&self, _host: &Host, _me: &str) -> String {
        "Synapse".into()
    }

    fn default_slot(&self) -> Slot {
        Slot::Bottom
    }

    fn on_event(&mut self, event: &Event, host: &mut Host, me: &str) {
        let source = host.explorer_for(me);
        if self.source.as_deref() != source {
            self.source = source.map(str::to_string);
            self.dirty = true;
        }
        match event {
            Event::ScanFinished(e) if self.source.as_ref() == Some(e) => self.dirty = true,
            Event::LibraryLoaded | Event::WiringChanged => self.dirty = true,
            _ => {}
        }
    }

    fn ui(&mut self, ui: &mut Ui, host: &mut Host, me: &str) {
        if self.dirty {
            self.rebuild(host, me);
        }
        ui.horizontal(|ui| {
            let g = &self.graph;
            let folders = g.nodes.iter().filter(|n| n.kind == NodeKind::Folder).count();
            let tags = g.nodes.iter().filter(|n| n.kind == NodeKind::Tag).count();
            ui.label(
                RichText::new(format!(
                    "{} · {} · {}",
                    util::plural(g.shown, "item", "items"),
                    util::plural(folders, "folder", "folders"),
                    util::plural(tags, "tag", "tags")
                ))
                .color(host.palette.weak),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                // Python's #synapseShowAll pill.
                let pal = host.palette;
                let on = self.show_all;
                let text = RichText::new("Show all connections").font(crate::theme::bold(10.0)).color(if on {
                    pal.primary_hover
                } else {
                    pal.text_mid
                });
                let pill = egui::Button::new(text)
                    .fill(if on { pal.accent_bg } else { pal.surface_mid })
                    .stroke(egui::Stroke::new(1.0, if on { pal.accent } else { pal.border }))
                    .corner_radius(11);
                if ui
                    .add(pill)
                    .on_hover_text("Graph every item in the folder (lift the most-connected display cap)")
                    .clicked()
                {
                    self.show_all = !self.show_all;
                    self.dirty = true;
                }
                if ui.button("Re-center").clicked() {
                    self.zoom = 1.0;
                    self.pan = None;
                }
            });
        });

        let (rect, resp) = ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, host.palette.bg);
        if self.graph.nodes.is_empty() {
            painter.text(
                rect.center(),
                Align2::CENTER_CENTER,
                "Nothing to graph — open a folder in the Explorer.",
                FontId::proportional(13.0),
                Color32::from_rgb(150, 154, 146),
            );
            return;
        }
        let pan = *self.pan.get_or_insert(rect.size() / 2.0);
        let origin = rect.min.to_vec2() + pan;
        let to_world = |p: Pos2, origin: Vec2, zoom: f32| (p.to_vec2() - origin) / zoom;

        // Zoom around the pointer.
        if let Some(p) = resp.hover_pos() {
            let dy = ui.input(|i| i.smooth_scroll_delta.y);
            if dy != 0.0 {
                let before = to_world(p, origin, self.zoom);
                self.zoom = (self.zoom * (dy * 0.0036).exp()).clamp(0.2, 4.0);
                self.pan = Some(p.to_vec2() - rect.min.to_vec2() - before * self.zoom);
            }
        }
        let origin = rect.min.to_vec2() + self.pan.unwrap_or(pan);

        if resp.drag_started() {
            self.drag = resp.interact_pointer_pos().and_then(|p| self.node_at(to_world(p, origin, self.zoom)));
        }
        if resp.dragged() {
            match (self.drag, resp.interact_pointer_pos()) {
                (Some(i), Some(p)) => {
                    self.bodies[i].pos = to_world(p, origin, self.zoom);
                    self.bodies[i].vel = Vec2::ZERO;
                    self.settled = false;
                }
                _ => self.pan = Some(self.pan.unwrap_or(pan) + resp.drag_delta()),
            }
        }
        if resp.drag_stopped() {
            self.drag = None;
        }
        if self.drag.is_none() {
            let h = resp.hover_pos().and_then(|p| self.node_at(to_world(p, origin, self.zoom)));
            if h != self.hover {
                self.hover = h;
            }
        }

        let target = resp.interact_pointer_pos().and_then(|p| self.node_at(to_world(p, origin, self.zoom)));
        if let Some(i) = target {
            let node = &self.graph.nodes[i];
            if let Some(path) = node.path.clone() {
                if resp.double_clicked() {
                    match node.kind {
                        NodeKind::Folder => {
                            if let Some(exp) = self.source.clone() {
                                host.navigate(&exp, &path);
                            }
                        }
                        _ => util::open_path(&path),
                    }
                } else if resp.clicked()
                    && matches!(node.kind, NodeKind::Material | NodeKind::Asset)
                    && let Some(exp) = self.source.clone()
                {
                    host.set_selection(&exp, vec![path]);
                }
            }
        }
        if let Some(i) = self.hover {
            let node = &self.graph.nodes[i];
            let tip = match &node.path {
                Some(p) => format!("{}\n{}", node.label, p.display()),
                None => format!("Tag: {}  ({})", node.label, util::plural(node.degree, "item", "items")),
            };
            resp.on_hover_text_at_pointer(tip);
        }

        if !self.settled {
            self.step();
            ui.ctx().request_repaint();
        }
        self.paint(&painter, rect, origin, host);
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use backpack_core::meta::MaterialMeta;
    use backpack_core::scanner::ScannedMaterial;

    use super::*;

    fn material(dir: &str, name: &str, tags: &[&str]) -> ScannedMaterial {
        let path = PathBuf::from(format!("D:/BACKPACK/ASSETS/Materials/{dir}/{name}"));
        ScannedMaterial {
            name: name.into(),
            rel_path: String::new(),
            source: "pbr".into(),
            preview_path: None,
            maps: Vec::new(),
            meta: MaterialMeta { tags: tags.iter().map(|t| t.to_string()).collect(), ..Default::default() },
            has_json: false,
            preview_cache: None,
            is_complete: true,
            missing_maps: Vec::new(),
            path,
        }
    }

    /// The layout must come to rest (the panel stops repainting then).
    #[test]
    fn simulation_settles() {
        let mut mats: Vec<ScannedMaterial> = (0..140).map(|i| material("SOURCE_A", &format!("M{i}"), &[])).collect();
        mats.extend((0..40).map(|i| material("SOURCE_B/Sub", &format!("T{i}"), &["stone", "outdoor"])));
        for show_all in [false, true] {
            let mut s = Synapse::default();
            s.set_graph(graph::build_graph(&mats, &[], show_all));
            let mut steps = 0;
            while !s.settled {
                s.step();
                steps += 1;
                assert!(steps < 5000, "layout did not settle (show_all={show_all})");
            }
            println!("show_all={show_all}: settled after {steps} steps");
            assert!(s.bodies.iter().all(|b| b.pos.x.is_finite() && b.pos.y.is_finite()));
        }
    }
}
