//! The startup screen: the mark, the wordmark, what is loading and a thin
//! line that eases along with it. It covers the window while the library
//! loads, then fades away.

use std::time::{Duration, Instant};

use egui::emath::easing;
use egui::text::{LayoutJob, TextFormat};
use egui::{Align2, Color32, FontId, Id, LayerId, Order, Pos2, Rect, vec2};

use crate::theme::{self, Palette};

const FADE: Duration = Duration::from_millis(280);
const LINE_W: f32 = 200.0;

pub struct Splash {
    status: String,
    /// Where the line is heading, and where it is.
    target: f32,
    shown: f32,
    started: Instant,
    finished: Option<Instant>,
    icon: Option<egui::TextureHandle>,
}

impl Splash {
    pub fn new(ctx: &egui::Context) -> Self {
        let icon = image::load_from_memory(crate::ICON_PNG).ok().map(|img| {
            let img = img.resize(144, 144, image::imageops::FilterType::Lanczos3).to_rgba8();
            let size = [img.width() as usize, img.height() as usize];
            let color = egui::ColorImage::from_rgba_unmultiplied(size, img.as_raw());
            ctx.load_texture("splash-icon", color, egui::TextureOptions::LINEAR)
        });
        Self { status: "Starting…".into(), target: 0.0, shown: 0.0, started: Instant::now(), finished: None, icon }
    }

    /// What is loading, and how far along it is (0–1).
    pub fn set_status(&mut self, text: &str, progress: f32) {
        self.status = text.to_string();
        self.target = progress.clamp(0.0, 1.0);
    }

    /// Start fading out.
    pub fn finish(&mut self) {
        self.set_status("Ready", 1.0);
        self.finished.get_or_insert_with(Instant::now);
    }

    pub fn is_done(&self) -> bool {
        self.finished.is_some_and(|t| t.elapsed() >= FADE)
    }

    pub fn show(&mut self, ctx: &egui::Context, pal: &Palette) {
        let out = match self.finished {
            Some(t) => 1.0 - easing::cubic_in((t.elapsed().as_secs_f32() / FADE.as_secs_f32()).min(1.0)),
            None => 1.0,
        };
        if out <= 0.0 {
            return;
        }
        // The content settles in during the first moments.
        let arrive = easing::cubic_out((self.started.elapsed().as_secs_f32() / 0.4).min(1.0));
        let dt = ctx.input(|i| i.stable_dt).min(0.1);
        self.shown += (self.target - self.shown) * (1.0 - (-dt * 9.0).exp());

        let screen = ctx.content_rect();
        let mut painter = ctx.layer_painter(LayerId::new(Order::Foreground, Id::new("splash")));
        painter.set_opacity(out);
        painter.rect_filled(screen, 0.0, pal.bg);
        painter.set_opacity(out * arrive);

        let c = screen.center() + vec2(0.0, (1.0 - arrive) * 8.0 - 24.0);
        if let Some(icon) = &self.icon {
            let r = Rect::from_center_size(c - vec2(0.0, 58.0), vec2(72.0, 72.0));
            painter.image(icon.id(), r, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
        }
        painter.text(c + vec2(0.0, 8.0), Align2::CENTER_CENTER, "Moseng's Backpack", theme::serif(30.0), pal.text);
        let mut job = LayoutJob::default();
        let format = TextFormat {
            font_id: theme::medium(10.5),
            color: pal.muted,
            extra_letter_spacing: 2.6,
            ..Default::default()
        };
        job.append("3D ASSET LIBRARY", 0.0, format);
        let sub = ctx.fonts_mut(|f| f.layout_job(job));
        painter.galley(Pos2::new(c.x - sub.size().x / 2.0, c.y + 30.0), sub, pal.muted);

        let line = Rect::from_min_size(Pos2::new(c.x - LINE_W / 2.0, c.y + 76.0), vec2(LINE_W, 2.0));
        painter.rect_filled(line, 1.0, pal.border);
        painter.rect_filled(Rect::from_min_size(line.min, vec2(LINE_W * self.shown, 2.0)), 1.0, pal.text);
        painter.text(
            Pos2::new(c.x, line.bottom() + 12.0),
            Align2::CENTER_TOP,
            &self.status,
            FontId::proportional(12.0),
            pal.muted,
        );
        ctx.request_repaint();
    }
}
