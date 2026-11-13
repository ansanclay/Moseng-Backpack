//! The panel-wiring overlay (Tab).
//!
//! Every visible dock tab becomes a node — a labelled chip over its tab —
//! drawn over the dimmed, still running layout: inputs on the chip's top
//! edge (an Explorer has `address` at 30 % and `filter` at 70 %), the output
//! on its bottom edge. Left-drag from an output towards a compatible input
//! to connect (the wire snaps to ports within 48 px); right-drag across
//! wires to cut them, or right-click a wire. Tab / Esc closes.

use egui::emath::easing;
use egui::epaint::CubicBezierShape;
use egui::{Color32, CornerRadius, FontId, Id, Order, PointerButton, Pos2, Rect, Sense, Stroke, StrokeKind};

use crate::host::Host;
use crate::theme::{self, Palette};
use crate::wiring::{self, Port};

const PORT_R: f32 = 5.5;
const HIT: f32 = 18.0;
const MAGNET_R: f32 = 48.0;

#[derive(Default)]
pub struct NodeOverlay {
    open: bool,
    /// Wire being dragged: (source instance, its output port).
    wire_from: Option<(String, Pos2)>,
    cursor: Pos2,
    /// Input the dragged wire snapped to: (target instance, port, position).
    hover_target: Option<(String, Port, Pos2)>,
    /// Right-drag cut stroke.
    cut: Vec<Pos2>,
}

fn out_port(r: Rect) -> Pos2 {
    Pos2::new(r.center().x, r.bottom())
}

fn in_ports(key: &str, r: Rect) -> Vec<(Port, Pos2)> {
    let ports = wiring::inputs(wiring::kind_of(key));
    let n = ports.len();
    ports
        .into_iter()
        .enumerate()
        .map(|(i, p)| {
            let f = match n {
                1 => 0.5,
                2 => [0.30, 0.70][i],
                _ => (i as f32 + 1.0) / (n as f32 + 1.0),
            };
            (p, Pos2::new(r.left() + r.width() * f, r.top()))
        })
        .collect()
}

fn in_port(key: &str, r: Rect, port: Port) -> Option<Pos2> {
    in_ports(key, r).into_iter().find(|(p, _)| *p == port).map(|(_, pt)| pt)
}

/// "Inspector", "Explorer 2" …
fn node_label(key: &str) -> String {
    let title = crate::extension::kind_title(wiring::kind_of(key));
    match wiring::instance_no(key) {
        n if n > 1 => format!("{title} {n}"),
        _ => title.to_string(),
    }
}

fn manhattan(a: Pos2, b: Pos2) -> f32 {
    (a.x - b.x).abs() + (a.y - b.y).abs()
}

/// S-curve control points: leave the output downward, enter the input from
/// above; the bend depth is capped so it stays on screen.
fn controls(a: Pos2, b: Pos2) -> [Pos2; 4] {
    let lift = (45.0 + (b.x - a.x).abs() * 0.06).min(85.0);
    [a, Pos2::new(a.x, a.y + lift), Pos2::new(b.x, b.y - lift), b]
}

fn sample(a: Pos2, b: Pos2) -> Vec<Pos2> {
    let [p0, p1, p2, p3] = controls(a, b);
    (0..=24)
        .map(|i| {
            let t = i as f32 / 24.0;
            let mt = 1.0 - t;
            let w = [mt * mt * mt, 3.0 * mt * mt * t, 3.0 * mt * t * t, t * t * t];
            Pos2::new(
                w[0] * p0.x + w[1] * p1.x + w[2] * p2.x + w[3] * p3.x,
                w[0] * p0.y + w[1] * p1.y + w[2] * p2.y + w[3] * p3.y,
            )
        })
        .collect()
}

fn ccw(a: Pos2, b: Pos2, c: Pos2) -> bool {
    (c.y - a.y) * (b.x - a.x) > (b.y - a.y) * (c.x - a.x)
}

fn segments_cross(a: Pos2, b: Pos2, c: Pos2, d: Pos2) -> bool {
    ccw(a, c, d) != ccw(b, c, d) && ccw(a, b, c) != ccw(a, b, d)
}

fn seg_dist(a: Pos2, b: Pos2, p: Pos2) -> f32 {
    let d = b - a;
    let len2 = d.length_sq();
    if len2 == 0.0 {
        return (p - a).length();
    }
    let t = ((p - a).dot(d) / len2).clamp(0.0, 1.0);
    (p - (a + d * t)).length()
}

fn stroke_crosses(stroke: &[Pos2], curve: &[Pos2]) -> bool {
    stroke.windows(2).any(|s| curve.windows(2).any(|c| segments_cross(s[0], s[1], c[0], c[1])))
}

impl NodeOverlay {
    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn toggle(&mut self) {
        if self.open {
            self.close();
        } else {
            *self = Self { open: true, ..Default::default() };
        }
    }

    pub fn close(&mut self) {
        self.open = false;
        self.wire_from = None;
        self.hover_target = None;
        self.cut.clear();
    }

    /// Every wire currently drawable: (edge, from, to).
    fn wires(host: &Host, nodes: &[(String, Rect)]) -> Vec<((String, String, Port), Pos2, Pos2)> {
        let rect_of = |k: &str| nodes.iter().find(|(n, _)| n == k).map(|(_, r)| *r);
        host.edges()
            .into_iter()
            .filter_map(|e| {
                let a = out_port(rect_of(&e.0)?);
                let b = in_port(&e.1, rect_of(&e.1)?, e.2)?;
                Some((e, a, b))
            })
            .collect()
    }

    /// Nearest compatible input within the magnet radius of `pos`.
    fn magnet_target(&self, nodes: &[(String, Rect)], pos: Pos2) -> Option<(String, Port, Pos2)> {
        let (src, _) = self.wire_from.as_ref()?;
        let mut best: Option<(String, Port, Pos2)> = None;
        let mut best_d = MAGNET_R;
        for (key, rect) in nodes {
            let Some(port) = wiring::link_port(src, key) else { continue };
            let Some(pt) = in_port(key, *rect, port) else { continue };
            let d = manhattan(pt, pos);
            if d < best_d {
                best_d = d;
                best = Some((key.clone(), port, pt));
            }
        }
        best
    }

    fn interact(&mut self, ctx: &egui::Context, resp: &egui::Response, host: &mut Host, nodes: &[(String, Rect)]) {
        let pointer = resp.interact_pointer_pos().or_else(|| resp.hover_pos());
        // Left: only ever starts a wire, from an output port.
        if resp.drag_started_by(PointerButton::Primary)
            && let Some(origin) = ctx.input(|i| i.pointer.press_origin())
        {
            self.wire_from = nodes
                .iter()
                .filter(|(k, _)| wiring::has_output(wiring::kind_of(k)))
                .map(|(k, r)| (k.clone(), out_port(*r)))
                .find(|(_, pt)| manhattan(*pt, origin) < HIT);
        }
        if self.wire_from.is_some()
            && resp.dragged_by(PointerButton::Primary)
            && let Some(p) = pointer
        {
            self.cursor = p;
            self.hover_target = self.magnet_target(nodes, p);
        }
        if resp.drag_stopped_by(PointerButton::Primary) {
            if let (Some((src, _)), Some((dst, port, _))) = (self.wire_from.take(), self.hover_target.take()) {
                host.set_edge(&src, &dst, port, true);
            }
            self.wire_from = None;
            self.hover_target = None;
        }
        // Right: a click removes the wire under the cursor; a drag cuts every
        // wire the stroke crosses (Houdini-style).
        if resp.secondary_clicked()
            && let Some(p) = pointer
        {
            let hit = Self::wires(host, nodes)
                .into_iter()
                .find(|(_, a, b)| sample(*a, *b).windows(2).any(|s| seg_dist(s[0], s[1], p) < 7.0));
            if let Some(((s, d, port), _, _)) = hit {
                host.set_edge(&s, &d, port, false);
            }
        }
        if resp.drag_started_by(PointerButton::Secondary) {
            self.cut = ctx.input(|i| i.pointer.press_origin()).into_iter().collect();
        }
        if resp.dragged_by(PointerButton::Secondary)
            && let Some(p) = pointer
        {
            self.cut.push(p);
        }
        if resp.drag_stopped_by(PointerButton::Secondary) {
            let stroke = std::mem::take(&mut self.cut);
            for ((s, d, port), a, b) in Self::wires(host, nodes) {
                if stroke_crosses(&stroke, &sample(a, b)) {
                    host.set_edge(&s, &d, port, false);
                }
            }
        }
    }

    /// Draw (and run) the overlay over `area`; `nodes` are the visible tabs'
    /// header rectangles by instance key.
    pub fn show(&mut self, ctx: &egui::Context, host: &mut Host, nodes: &[(String, Rect)], area: Rect, pal: &Palette) {
        let t =
            ctx.animate_bool_with_time_and_easing(Id::new("node-overlay-t"), self.open, theme::BASE, easing::cubic_out);
        if t <= 0.0 {
            return;
        }
        // A node is a chip a little larger than its tab; the ports sit on
        // its top and bottom edges.
        let nodes: Vec<(String, Rect)> = nodes.iter().map(|(k, r)| (k.clone(), r.expand(3.0))).collect();
        let nodes = nodes.as_slice();
        let grow = ctx.animate_bool_with_time_and_easing(
            Id::new("node-overlay-grow"),
            self.hover_target.is_some(),
            theme::FAST,
            easing::back_out,
        );
        egui::Area::new(Id::new("node-overlay")).order(Order::Foreground).fixed_pos(area.min).show(ctx, |ui| {
            let (rect, resp) = ui.allocate_exact_size(area.size(), Sense::click_and_drag());
            if self.open {
                self.interact(ctx, &resp, host, nodes);
            }
            // The whole window dims (wires may arc past the dock's edges);
            // nodes and wires fade in over it.
            let mut painter = ctx.layer_painter(ui.layer_id());
            painter.rect_filled(ctx.content_rect(), 0.0, pal.bg.gamma_multiply(0.78 * t));
            painter.set_opacity(t);

            let edges = host.edges();
            for (_, a, b) in Self::wires(host, nodes) {
                painter.add(CubicBezierShape::from_points_stroke(
                    controls(a, b),
                    false,
                    Color32::TRANSPARENT,
                    Stroke::new(1.8, pal.text_2),
                ));
            }
            if let Some((_, from)) = &self.wire_from {
                let end = self.hover_target.as_ref().map_or(self.cursor, |(_, _, p)| *p);
                painter.add(CubicBezierShape::from_points_stroke(
                    controls(*from, end),
                    false,
                    Color32::TRANSPARENT,
                    Stroke::new(1.5, pal.muted),
                ));
                if let Some((_, _, pt)) = &self.hover_target {
                    let g = grow.max(0.0);
                    painter.circle_filled(*pt, PORT_R + 8.0 * g, pal.text.gamma_multiply(0.16 * g.min(1.0)));
                    painter.circle(*pt, PORT_R + 2.0 * g, pal.text, Stroke::new(1.5, pal.text));
                }
            }
            if self.cut.len() > 1 {
                painter.add(egui::Shape::line(self.cut.clone(), Stroke::new(2.0, pal.danger)));
            }

            let hover = resp.hover_pos();
            for (key, r) in nodes {
                // The node: a chip over the tab, with the panel's name.
                painter.rect_filled(*r, CornerRadius::same(9), pal.raised);
                painter.rect_stroke(*r, CornerRadius::same(9), Stroke::new(1.0, pal.border_strong), StrokeKind::Inside);
                painter.text(r.center(), egui::Align2::CENTER_CENTER, node_label(key), theme::medium(12.5), pal.text);
                let port = |pt: Pos2, filled: bool| {
                    let near = hover.is_some_and(|h| manhattan(h, pt) < HIT);
                    let fill = if filled { pal.text } else { pal.card };
                    painter.circle(pt, PORT_R + if near { 1.0 } else { 0.0 }, fill, Stroke::new(1.5, pal.text_2));
                };
                if wiring::has_output(wiring::kind_of(key)) {
                    port(out_port(*r), edges.iter().any(|(s, _, _)| s == key));
                }
                for (p, pt) in in_ports(key, *r) {
                    port(pt, edges.iter().any(|(_, d, q)| d == key && *q == p));
                    if hover.is_some_and(|h| manhattan(h, pt) < HIT) {
                        let label = painter.layout_no_wrap(p.label().to_string(), theme::medium(11.0), pal.text);
                        let chip = Rect::from_center_size(
                            pt - egui::vec2(0.0, PORT_R + 14.0),
                            label.size() + egui::vec2(14.0, 8.0),
                        );
                        painter.rect_filled(chip, 6.0, pal.raised);
                        painter.rect_stroke(chip, 6.0, Stroke::new(1.0, pal.border), StrokeKind::Inside);
                        painter.galley(chip.center() - label.size() / 2.0, label, pal.text);
                    }
                }
            }
            // How it works, in a chip at the bottom (clear of the ports).
            let hint = "Drag from a panel's lower port to another's upper port to wire them   ·   \
                        right-drag across wires to cut   ·   Tab or Esc to close";
            let galley = painter.layout_no_wrap(hint.to_string(), FontId::proportional(12.0), pal.text_2);
            let chip = Rect::from_center_size(
                rect.center_bottom() - egui::vec2(0.0, 30.0),
                galley.size() + egui::vec2(28.0, 14.0),
            );
            painter.rect_filled(chip, 8.0, pal.raised);
            painter.rect_stroke(chip, 8.0, Stroke::new(1.0, pal.border), StrokeKind::Inside);
            painter.galley(chip.center() - galley.size() / 2.0, galley, pal.text_2);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cut_stroke_crosses_the_wire_it_passes_through() {
        let (a, b) = (Pos2::new(100.0, 100.0), Pos2::new(300.0, 300.0));
        let curve = sample(a, b);
        assert_eq!(curve.first(), Some(&a));
        assert_eq!(curve.last(), Some(&b));
        let across = [Pos2::new(150.0, 200.0), Pos2::new(250.0, 200.0)];
        assert!(stroke_crosses(&across, &curve));
        let beside = [Pos2::new(400.0, 0.0), Pos2::new(400.0, 400.0)];
        assert!(!stroke_crosses(&beside, &curve));
        assert!(seg_dist(Pos2::new(0.0, 0.0), Pos2::new(10.0, 0.0), Pos2::new(5.0, 3.0)) - 3.0 < 1e-4);
    }

    #[test]
    fn explorer_inputs_sit_at_30_and_70_percent() {
        let r = Rect::from_min_size(Pos2::new(0.0, 10.0), egui::vec2(100.0, 24.0));
        let near = |ports: Vec<(Port, Pos2)>, want: &[(Port, f32)]| {
            ports.len() == want.len()
                && ports.iter().zip(want).all(|((p, pt), (wp, x))| p == wp && (pt.x - x).abs() < 1e-3 && pt.y == 10.0)
        };
        assert!(near(in_ports("explorer#2", r), &[(Port::Address, 30.0), (Port::Filter, 70.0)]));
        assert!(near(in_ports("inspector", r), &[(Port::Select, 50.0)]));
        assert!(in_ports("library", r).is_empty());
    }
}
