//! Startup loading screen — port of `backpack/ui/splash.py`: a rounded card
//! with the icon, "Moseng Backpack", "3D ASSET LIBRARY", the current step and
//! an accent progress strip. Python showed it in its own window before the
//! main one; here it covers the window while the library loads, then fades.

use std::time::{Duration, Instant};

use egui::text::{LayoutJob, TextFormat};
use egui::{Align2, Color32, CornerRadius, FontId, Id, LayerId, Order, Pos2, Rect, Stroke, StrokeKind, vec2};

use crate::theme::{self, Palette};

const CARD: egui::Vec2 = egui::Vec2::new(480.0, 300.0);
const FADE: Duration = Duration::from_millis(260);

pub struct Splash {
    status: String,
    progress: f32,
    finished: Option<Instant>,
    icon: Option<egui::TextureHandle>,
}

impl Splash {
    pub fn new(ctx: &egui::Context) -> Self {
        let icon = image::load_from_memory(crate::ICON_PNG).ok().map(|img| {
            let img = img.resize(128, 128, image::imageops::FilterType::Lanczos3).to_rgba8();
            let size = [img.width() as usize, img.height() as usize];
            let color = egui::ColorImage::from_rgba_unmultiplied(size, img.as_raw());
            ctx.load_texture("splash-icon", color, egui::TextureOptions::LINEAR)
        });
        Self { status: "Starting…".into(), progress: 0.0, finished: None, icon }
    }

    /// The description line and the strip (Python's `set_status`).
    pub fn set_status(&mut self, text: &str, progress: f32) {
        self.status = text.to_string();
        self.progress = progress.clamp(0.0, 1.0);
    }

    /// Start fading out.
    pub fn finish(&mut self) {
        self.set_status("Ready", 1.0);
        self.finished.get_or_insert_with(Instant::now);
    }

    pub fn is_done(&self) -> bool {
        self.finished.is_some_and(|t| t.elapsed() >= FADE)
    }

    pub fn show(&self, ctx: &egui::Context, pal: &Palette) {
        let alpha = match self.finished {
            Some(t) => 1.0 - (t.elapsed().as_secs_f32() / FADE.as_secs_f32()).min(1.0),
            None => 1.0,
        };
        if alpha <= 0.0 {
            return;
        }
        let fade = |c: Color32| c.gamma_multiply(alpha);
        let screen = ctx.content_rect();
        let painter = ctx.layer_painter(LayerId::new(Order::Foreground, Id::new("splash")));
        painter.rect_filled(screen, 0.0, fade(pal.bg));

        let card = Rect::from_center_size(screen.center(), CARD);
        let radius = CornerRadius::same(14);
        // Slight elevation over the background, accent hairline (alpha 130).
        painter.rect_filled(card, radius, fade(theme::blend(pal.bg, Color32::WHITE, 0.04)));
        painter.rect_stroke(
            card.shrink(0.5),
            radius,
            Stroke::new(1.0, fade(pal.accent.gamma_multiply(130.0 / 255.0))),
            StrokeKind::Inside,
        );

        let muted = theme::blend(pal.secondary, pal.bg, 0.45);
        let mut y = card.top() + 46.0;
        if let Some(icon) = &self.icon {
            let r = Rect::from_center_size(Pos2::new(card.center().x, y + 32.0), vec2(64.0, 64.0));
            painter.image(icon.id(), r, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), fade(Color32::WHITE));
            y += 64.0 + 18.0;
        }
        let spaced = |text: &str, font: FontId, color: Color32, spacing: f32| {
            let mut job = LayoutJob::default();
            job.append(
                text,
                0.0,
                TextFormat { font_id: font, color, extra_letter_spacing: spacing, ..Default::default() },
            );
            ctx.fonts_mut(|f| f.layout_job(job))
        };
        let title = spaced("Moseng Backpack", theme::bold(22.0), fade(pal.secondary), 0.5);
        painter.galley(Pos2::new(card.center().x - title.size().x / 2.0, y), title.clone(), fade(pal.secondary));
        y += title.size().y + 2.0;
        let subtitle = spaced("3D ASSET LIBRARY", FontId::proportional(10.0), fade(muted), 3.0);
        painter.galley(Pos2::new(card.center().x - subtitle.size().x / 2.0, y), subtitle, fade(muted));

        // Status line above the strip, strip 30 px above the bottom edge.
        let track_y = card.bottom() - 30.0;
        painter.text(
            Pos2::new(card.center().x, track_y - 14.0),
            Align2::CENTER_BOTTOM,
            &self.status,
            FontId::proportional(11.0),
            fade(muted),
        );
        let track = Rect::from_min_size(Pos2::new(card.left() + 40.0, track_y), vec2(CARD.x - 80.0, 3.0));
        painter.rect_filled(track, 1.5, fade(Color32::from_white_alpha(28)));
        if self.progress > 0.0 {
            let fill = Rect::from_min_size(track.min, vec2(track.width() * self.progress, 3.0));
            painter.rect_filled(fill, 1.5, fade(pal.accent));
        }
        if self.finished.is_some() {
            ctx.request_repaint();
        }
    }
}
