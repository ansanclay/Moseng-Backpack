//! 3D View: the selected material on a lit sphere — port of the Python
//! `MaterialViewer3D` (albedo + tangent-space normal map, warm key light,
//! cool fill, Blinn-Phong highlight, hemisphere ambient, gamma 2.2).
//!
//! Instead of an OpenGL mesh the sphere is ray-cast per pixel on the CPU
//! (rayon), which is exact for a sphere and needs no GPU plumbing; a frame
//! is only re-rendered when the view, the textures or the panel size change.
//! Drag to orbit, scroll to zoom.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};

use backpack_core::preview;
use egui::{Color32, ColorImage, RichText, Sense, Stroke, StrokeKind, TextureHandle, TextureOptions, Ui, Vec2};
use rayon::prelude::*;

use crate::event::Event;
use crate::extension::{Extension, Slot};
use crate::host::{Host, Item};
use crate::theme;
use crate::widgets::{Kind, button};

/// Textures are decoded at most this size (8K maps would cost seconds).
const MAX_TEX: u32 = 1024;
const MAX_RENDER: f32 = 900.0;
const RADIUS: f32 = 0.55;
const FOV_Y: f32 = 45.0;
const BG: [u8; 3] = [0x1B, 0x1B, 0x1A];

type V3 = [f32; 3];

fn add(a: V3, b: V3) -> V3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn mul(a: V3, s: f32) -> V3 {
    [a[0] * s, a[1] * s, a[2] * s]
}
fn dot(a: V3, b: V3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn norm(a: V3) -> V3 {
    let l = dot(a, a).sqrt();
    if l > 0.0 { mul(a, 1.0 / l) } else { a }
}

/// A decoded map: albedo in linear RGB, or a normal map as [-1, 1] vectors.
struct Texture {
    w: usize,
    h: usize,
    texels: Vec<V3>,
}

impl Texture {
    fn load(path: &Path, normal: bool) -> Option<Texture> {
        let img = preview::thumbnail(preview::decode_rgb8(path)?, MAX_TEX);
        let (w, h) = (img.width() as usize, img.height() as usize);
        let lut: Vec<f32> = (0..256).map(|i| (i as f32 / 255.0).powf(2.2)).collect();
        let texels = img
            .pixels()
            .map(|p| {
                if normal {
                    [p[0] as f32 / 127.5 - 1.0, p[1] as f32 / 127.5 - 1.0, p[2] as f32 / 127.5 - 1.0]
                } else {
                    [lut[p[0] as usize], lut[p[1] as usize], lut[p[2] as usize]]
                }
            })
            .collect();
        Some(Texture { w, h, texels })
    }

    /// Bilinear sample; u wraps around the sphere, v is clamped at the poles.
    fn sample(&self, u: f32, v: f32) -> V3 {
        let x = u * self.w as f32 - 0.5;
        let y = (v * self.h as f32 - 0.5).clamp(0.0, (self.h - 1) as f32);
        let (x0, y0) = (x.floor(), y.floor());
        let (fx, fy) = (x - x0, y - y0);
        let wrap = |i: f32| (i as i64).rem_euclid(self.w as i64) as usize;
        let (xa, xb) = (wrap(x0), wrap(x0 + 1.0));
        let (ya, yb) = (y0 as usize, (y0 as usize + 1).min(self.h - 1));
        let t = |x: usize, y: usize| self.texels[y * self.w + x];
        let top = add(mul(t(xa, ya), 1.0 - fx), mul(t(xb, ya), fx));
        let bottom = add(mul(t(xa, yb), 1.0 - fx), mul(t(xb, yb), fx));
        add(mul(top, 1.0 - fy), mul(bottom, fy))
    }
}

struct Loaded {
    material: PathBuf,
    albedo: Option<Texture>,
    normal: Option<Texture>,
    roles: Vec<&'static str>,
}

/// Python's `_ROLE_MAP`: which maps feed which slot.
fn role(sub_type: &str) -> Option<&'static str> {
    match sub_type {
        "albedo" | "diffuse" | "diff" | "basecolor" | "base_color" | "col" => Some("albedo"),
        "normal" | "nrm" | "norm" | "bump" => Some("normal"),
        "roughness" | "rough" | "rgh" => Some("roughness"),
        "metallic" | "metal" | "specular" => Some("specular"),
        _ => None,
    }
}

/// Linear [0,1] → sRGB-ish byte (gamma 2.2), via a table.
struct Gamma(Vec<u8>);

impl Gamma {
    fn new() -> Self {
        Gamma((0..=4096).map(|i| ((i as f32 / 4096.0).powf(1.0 / 2.2) * 255.0 + 0.5) as u8).collect())
    }
    fn encode(&self, x: f32) -> u8 {
        self.0[(x.clamp(0.0, 1.0) * 4096.0) as usize]
    }
}

#[derive(Clone, Copy, PartialEq)]
struct Camera {
    yaw: f32,
    pitch: f32,
    dist: f32,
}

impl Default for Camera {
    fn default() -> Self {
        Camera { yaw: 30.0, pitch: 20.0, dist: 2.2 }
    }
}

/// Shade the sphere into an RGB image of `w`×`h` pixels.
fn render(
    w: usize,
    h: usize,
    cam: Camera,
    albedo: Option<&Texture>,
    normal: Option<&Texture>,
    gamma: &Gamma,
) -> Vec<u8> {
    let (yaw, pitch) = (cam.yaw.to_radians(), cam.pitch.to_radians());
    let eye = [cam.dist * pitch.cos() * yaw.sin(), cam.dist * pitch.sin(), cam.dist * pitch.cos() * yaw.cos()];
    let fwd = norm(mul(eye, -1.0));
    let right = norm(cross(fwd, [0.0, 1.0, 0.0]));
    let up = cross(right, fwd);
    let tan = (FOV_Y.to_radians() / 2.0).tan();
    let aspect = w as f32 / h as f32;
    let key = norm([1.2, 2.0, 1.5]);
    let fill = norm([-2.5, -0.3, -1.0]);
    let key_col = [1.6, 0.97 * 1.6, 0.88 * 1.6];
    let fill_col = [0.25, 0.31, 0.45];
    let c = dot(eye, eye) - RADIUS * RADIUS;

    let mut out = vec![0u8; w * h * 3];
    out.par_chunks_mut(w * 3).enumerate().for_each(|(py, row)| {
        let sy = (1.0 - 2.0 * (py as f32 + 0.5) / h as f32) * tan;
        for px in 0..w {
            let sx = (2.0 * (px as f32 + 0.5) / w as f32 - 1.0) * tan * aspect;
            let dir = norm(add(fwd, add(mul(right, sx), mul(up, sy))));
            let b = dot(eye, dir);
            let disc = b * b - c;
            let pix = &mut row[px * 3..px * 3 + 3];
            if disc < 0.0 {
                pix.copy_from_slice(&BG);
                continue;
            }
            let p = add(eye, mul(dir, -b - disc.sqrt()));
            let n0 = mul(p, 1.0 / RADIUS);
            let theta = n0[2].atan2(n0[0]).rem_euclid(std::f32::consts::TAU);
            let (u, v) = (theta / std::f32::consts::TAU, n0[1].clamp(-1.0, 1.0).acos() / std::f32::consts::PI);
            let n = match normal {
                Some(tex) => {
                    let t = norm([-n0[2], 0.0, n0[0]]);
                    let t = if dot(t, t) > 0.5 { t } else { [1.0, 0.0, 0.0] };
                    let bt = cross(n0, t);
                    let m = tex.sample(u, v);
                    norm(add(add(mul(t, m[0]), mul(bt, m[1])), mul(n0, m[2])))
                }
                None => n0,
            };
            let base = albedo.map(|a| a.sample(u, v)).unwrap_or([0.72; 3]);
            let diff_k = dot(n, key).max(0.0);
            let diff_f = dot(n, fill).max(0.0);
            let view = norm(sub(eye, p));
            let half = norm(add(key, view));
            let s = dot(n, half).max(0.0);
            let s16 = {
                let s2 = s * s;
                let s4 = s2 * s2;
                let s8 = s4 * s4;
                s8 * s8
            };
            let spec = s16 * s16 * s16 * 0.4; // s^48
            let hemi = 0.5 + 0.5 * n[1];
            for k in 0..3 {
                let amb_lo = [0.04, 0.05, 0.08][k];
                let amb_hi = [0.18, 0.20, 0.22][k];
                let amb = (amb_lo + (amb_hi - amb_lo) * hemi) * base[k];
                let lit = amb + base[k] * (diff_k * key_col[k] + diff_f * fill_col[k]) + spec;
                pix[k] = gamma.encode(lit);
            }
        }
    });
    out
}

pub struct Viewer3D {
    shown: Option<PathBuf>,
    loading: Option<(PathBuf, Receiver<Loaded>)>,
    albedo: Option<Arc<Texture>>,
    normal: Option<Arc<Texture>>,
    roles: Vec<&'static str>,
    cam: Camera,
    image: Option<TextureHandle>,
    rendered: Option<(Camera, [usize; 2])>,
    gamma: Gamma,
}

impl Default for Viewer3D {
    fn default() -> Self {
        Self {
            shown: None,
            loading: None,
            albedo: None,
            normal: None,
            roles: Vec::new(),
            cam: Camera::default(),
            image: None,
            rendered: None,
            gamma: Gamma::new(),
        }
    }
}

impl Viewer3D {
    /// The single material selected in the Explorer wired into `me`, if any.
    fn selected_material(host: &Host, me: &str) -> Option<PathBuf> {
        let pane = host.pane_for(me)?;
        match pane.selection() {
            [one] => matches!(pane.item(one), Some(Item::Material(_))).then(|| one.clone()),
            _ => None,
        }
    }

    fn start_loading(&mut self, host: &Host, me: &str, material: PathBuf, ctx: &egui::Context) {
        let Some(Item::Material(m)) = host.pane_for(me).and_then(|p| p.item(&material)) else { return };
        let mut found: Vec<(&'static str, PathBuf)> = Vec::new();
        for a in &m.maps {
            if let Some(r) = role(&a.sub_type)
                && !found.iter().any(|(x, _)| *x == r)
                && a.path.exists()
            {
                found.push((r, a.path.clone()));
            }
        }
        let (tx, rx) = channel();
        let ctx = ctx.clone();
        let target = material.clone();
        std::thread::spawn(move || {
            let path_of = |r: &str| found.iter().find(|(x, _)| *x == r).map(|(_, p)| p.clone());
            let loaded = Loaded {
                albedo: path_of("albedo").and_then(|p| Texture::load(&p, false)),
                normal: path_of("normal").and_then(|p| Texture::load(&p, true)),
                roles: found.iter().map(|(r, _)| *r).collect(),
                material: target,
            };
            let _ = tx.send(loaded);
            ctx.request_repaint();
        });
        self.loading = Some((material, rx));
    }

    fn poll_loading(&mut self) {
        let Some((_, rx)) = &self.loading else { return };
        if let Ok(l) = rx.try_recv() {
            self.albedo = l.albedo.map(Arc::new);
            self.normal = l.normal.map(Arc::new);
            self.roles = l.roles;
            self.shown = Some(l.material);
            self.rendered = None;
            self.loading = None;
        }
    }
}

impl Extension for Viewer3D {
    fn kind(&self) -> &'static str {
        "viewer3d"
    }

    fn title(&self, _host: &Host, _me: &str) -> String {
        "3D View".into()
    }

    fn default_slot(&self) -> Slot {
        Slot::Right
    }

    fn on_event(&mut self, event: &Event, _host: &mut Host, _me: &str) {
        if *event == Event::LibraryLoaded {
            self.shown = None;
            self.image = None;
        }
    }

    fn ui(&mut self, ui: &mut Ui, host: &mut Host, me: &str) {
        let pal = host.palette;
        self.poll_loading();
        let wanted = Self::selected_material(host, me);
        let pending = self.loading.as_ref().map(|(p, _)| p.clone());
        if let Some(w) = &wanted
            && self.shown.as_ref() != Some(w)
            && pending.as_ref() != Some(w)
        {
            self.start_loading(host, me, w.clone(), ui.ctx());
        }

        ui.horizontal(|ui| {
            let name = wanted.as_ref().map(|p| backpack_core::pyfs::file_name(p)).unwrap_or_default();
            if wanted.is_none() {
                ui.label(RichText::new("Select one material in the Explorer.").color(pal.muted));
            } else if self.loading.is_some() {
                ui.label(RichText::new(format!("Loading {name}…")).color(pal.muted));
                ui.add(egui::Spinner::new().size(13.0).color(pal.muted));
            } else {
                let maps = if self.roles.is_empty() { "no maps".to_string() } else { self.roles.join(", ") };
                ui.label(RichText::new(name).font(theme::mono(12.0)).color(pal.text_2));
                ui.label(RichText::new(maps).size(11.5).color(pal.muted));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if button(ui, &pal, Kind::Ghost, None, "Reset view").clicked() {
                    self.cam = Camera::default();
                }
            });
        });
        ui.add_space(2.0);

        let (rect, resp) = ui.allocate_exact_size(ui.available_size(), Sense::drag());
        let well = Color32::from_rgb(BG[0], BG[1], BG[2]);
        ui.painter().rect_filled(rect, 8.0, well);
        ui.painter().rect_stroke(rect, 8.0, Stroke::new(1.0, pal.border), StrokeKind::Inside);
        if self.shown.is_none() || wanted.is_none() {
            return;
        }
        if resp.dragged() {
            let d = resp.drag_delta();
            self.cam.yaw += d.x * 0.5;
            self.cam.pitch = (self.cam.pitch - d.y * 0.5).clamp(-89.0, 89.0);
        }
        if resp.hovered() {
            let dy = ui.input(|i| i.smooth_scroll_delta.y);
            if dy != 0.0 {
                self.cam.dist = (self.cam.dist - dy * 0.0072).clamp(1.0, 6.0);
            }
        }

        // Render at physical resolution (capped), only when something changed.
        let ppp = ui.ctx().pixels_per_point();
        let scale = (MAX_RENDER / (rect.width().max(rect.height()) * ppp)).min(1.0) * ppp;
        let size = [(rect.width() * scale).max(16.0) as usize, (rect.height() * scale).max(16.0) as usize];
        if self.rendered != Some((self.cam, size)) {
            let rgb = render(size[0], size[1], self.cam, self.albedo.as_deref(), self.normal.as_deref(), &self.gamma);
            let img = ColorImage::from_rgb(size, &rgb);
            match &mut self.image {
                Some(t) => t.set(img, TextureOptions::LINEAR),
                None => self.image = Some(ui.ctx().load_texture("viewer3d", img, TextureOptions::LINEAR)),
            }
            self.rendered = Some((self.cam, size));
        }
        if let Some(t) = &self.image {
            let uv = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
            ui.painter().add(egui::epaint::RectShape::filled(rect, 8.0, Color32::WHITE).with_texture(t.id(), uv));
            ui.painter().rect_stroke(rect, 8.0, Stroke::new(1.0, pal.border), StrokeKind::Inside);
        }
        if self.roles.is_empty() {
            ui.painter().text(
                rect.center_bottom() - Vec2::new(0.0, 16.0),
                egui::Align2::CENTER_BOTTOM,
                "No albedo/normal map — showing a plain sphere",
                egui::FontId::proportional(12.0),
                pal.muted,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flat(w: usize, h: usize, v: V3) -> Texture {
        Texture { w, h, texels: vec![v; w * h] }
    }

    #[test]
    fn sphere_is_centered_and_lit() {
        let g = Gamma::new();
        let img = render(64, 64, Camera::default(), None, None, &g);
        let px = |x: usize, y: usize| [img[(y * 64 + x) * 3], img[(y * 64 + x) * 3 + 1], img[(y * 64 + x) * 3 + 2]];
        assert_eq!(px(0, 0), BG, "corner must be background");
        assert_ne!(px(32, 32), BG, "centre must hit the sphere");
        assert!(px(32, 32).iter().any(|c| *c > 60), "front of the sphere must be lit");
    }

    /// A flat tangent-space normal map must shade exactly like no normal map.
    #[test]
    fn flat_normal_map_matches_geometric_normal() {
        let g = Gamma::new();
        let normal = flat(8, 4, [0.0, 0.0, 1.0]);
        let cam = Camera { yaw: 70.0, pitch: -30.0, dist: 1.8 };
        let plain = render(48, 48, cam, None, None, &g);
        let mapped = render(48, 48, cam, None, Some(&normal), &g);
        let max_diff = plain.iter().zip(&mapped).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
        assert!(max_diff <= 2, "flat normal map changed shading by {max_diff}");
    }

    #[test]
    fn albedo_tints_the_sphere() {
        let g = Gamma::new();
        let red = flat(4, 4, [0.8, 0.0, 0.0]);
        let img = render(32, 32, Camera::default(), Some(&red), None, &g);
        let c = &img[(16 * 32 + 16) * 3..(16 * 32 + 16) * 3 + 3];
        assert!(c[0] > c[1] + 40 && c[0] > c[2] + 40, "expected a red sphere, got {c:?}");
    }
}
