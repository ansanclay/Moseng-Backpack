//! Colours and fonts, derived from the same settings the Python app uses
//! (`accent_color`, `secondary_color`, `bg_color`).

use std::path::PathBuf;
use std::sync::Arc;

use backpack_core::settings::AppSettings;
use egui::{Color32, FontData, FontDefinitions, FontFamily, Stroke, Visuals};

pub fn parse_hex(s: &str) -> Option<Color32> {
    let h = s.trim().trim_start_matches('#');
    if h.len() != 6 {
        return None;
    }
    let v = u32::from_str_radix(h, 16).ok()?;
    Some(Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8))
}

pub fn to_hex(c: Color32) -> String {
    format!("#{:02X}{:02X}{:02X}", c.r(), c.g(), c.b())
}

fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgb(l(a.r(), b.r()), l(a.g(), b.g()), l(a.b(), b.b()))
}

/// Python's `theme._blend`: move `a` toward `b` by `t` (0 = a, 1 = b),
/// truncating each channel like `int()`.
pub fn blend(a: Color32, b: Color32, t: f32) -> Color32 {
    let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t) as u8;
    Color32::from_rgb(l(a.r(), b.r()), l(a.g(), b.g()), l(a.b(), b.b()))
}

/// The bold variant of the UI font (Segoe UI Bold by default).
pub fn bold(size: f32) -> egui::FontId {
    egui::FontId::new(size, FontFamily::Name("bold".into()))
}

#[derive(Clone, Copy, Debug)]
pub struct Palette {
    pub accent: Color32,
    /// The "Secondary" theme colour as set (text / light elements).
    pub secondary: Color32,
    pub bg: Color32,
    pub panel: Color32,
    pub card: Color32,
    pub card_hover: Color32,
    pub card_map: Color32,
    pub thumb_bg: Color32,
    pub accent_bg: Color32,
    pub text: Color32,
    pub weak: Color32,
    pub danger: Color32,
    pub gold: Color32,
}

impl Palette {
    pub fn from_settings(s: &AppSettings) -> Self {
        let accent = parse_hex(&s.accent_color).unwrap_or(Color32::from_rgb(0xF2, 0xEE, 0xDC));
        let text = parse_hex(&s.secondary_color).unwrap_or(Color32::WHITE);
        let bg = parse_hex(&s.bg_color).unwrap_or(Color32::from_rgb(0x17, 0x1E, 0x1B));
        Self {
            accent,
            secondary: text,
            bg,
            panel: mix(bg, Color32::WHITE, 0.035),
            card: mix(bg, Color32::WHITE, 0.06),
            card_hover: mix(bg, Color32::WHITE, 0.11),
            card_map: mix(mix(bg, accent, 0.08), Color32::WHITE, 0.04),
            thumb_bg: mix(bg, Color32::BLACK, 0.35),
            accent_bg: mix(bg, accent, 0.18),
            text: mix(text, bg, 0.08),
            weak: mix(text, bg, 0.45),
            danger: Color32::from_rgb(0xE0, 0x6C, 0x5F),
            gold: Color32::from_rgb(0xF5, 0x9E, 0x0B),
        }
    }

    pub fn apply(&self, ctx: &egui::Context) {
        let mut v = Visuals::dark();
        v.panel_fill = self.bg;
        v.window_fill = self.panel;
        v.faint_bg_color = self.card;
        v.extreme_bg_color = self.thumb_bg;
        v.hyperlink_color = self.accent;
        v.override_text_color = Some(self.text);
        v.selection.bg_fill = mix(self.bg, self.accent, 0.32);
        v.selection.stroke = Stroke::new(1.0, self.accent);
        v.window_stroke = Stroke::new(1.0, mix(self.bg, Color32::WHITE, 0.12));
        v.widgets.noninteractive.bg_fill = self.panel;
        v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, mix(self.bg, Color32::WHITE, 0.10));
        v.widgets.inactive.bg_fill = self.card;
        v.widgets.inactive.weak_bg_fill = self.card;
        v.widgets.hovered.bg_fill = self.card_hover;
        v.widgets.hovered.weak_bg_fill = self.card_hover;
        v.widgets.active.bg_fill = self.accent_bg;
        v.widgets.active.weak_bg_fill = self.accent_bg;
        v.widgets.open.weak_bg_fill = self.accent_bg;
        ctx.set_visuals(v);
    }
}

/// The font choices of the Settings dialog (as in Python).
pub const FONT_FAMILIES: &[&str] = &["Segoe UI", "Inter", "Noto Sans", "Consolas", "Roboto", "Arial"];

/// Font files tried for each family, system-wide then per-user installs.
fn font_files(family: &str) -> &'static [&'static str] {
    match family {
        "Inter" => &["Inter-Regular.ttf", "Inter.ttf", "InterVariable.ttf"],
        "Noto Sans" => &["NotoSans-Regular.ttf", "NotoSans.ttf"],
        "Consolas" => &["consola.ttf"],
        "Roboto" => &["Roboto-Regular.ttf", "Roboto.ttf"],
        "Arial" => &["arial.ttf"],
        _ => &["segoeui.ttf"],
    }
}

fn bold_files(family: &str) -> &'static [&'static str] {
    match family {
        "Inter" => &["Inter-Bold.ttf"],
        "Noto Sans" => &["NotoSans-Bold.ttf"],
        "Consolas" => &["consolab.ttf"],
        "Roboto" => &["Roboto-Bold.ttf"],
        "Arial" => &["arialbd.ttf"],
        _ => &["segoeuib.ttf"],
    }
}

fn system_font(file: &str) -> Option<Vec<u8>> {
    let mut dirs = Vec::new();
    if let Ok(w) = std::env::var("WINDIR") {
        dirs.push(PathBuf::from(w).join("Fonts"));
    }
    dirs.push(PathBuf::from(r"C:\Windows\Fonts"));
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        dirs.push(PathBuf::from(local).join(r"Microsoft\Windows\Fonts"));
    }
    dirs.into_iter().find_map(|d| std::fs::read(d.join(file)).ok())
}

/// The settings' font family (Segoe UI when it isn't installed), then egui's
/// bundled fonts, then Malgun Gothic (Korean file names) and Segoe UI Symbol
/// as fallbacks. `size` is in points, like Qt's `QFont(family, size)`.
pub fn install_fonts(ctx: &egui::Context, family: &str, size: i64) {
    let mut fonts = FontDefinitions::default();
    let mut primary = Vec::new();
    let mut fallback = Vec::new();
    let chosen = font_files(family).iter().find_map(|f| system_font(f));
    if let Some(bytes) = chosen.or_else(|| system_font("segoeui.ttf")) {
        fonts.font_data.insert("ui".into(), Arc::new(FontData::from_owned(bytes)));
        primary.push("ui".to_string());
    }
    if let Some(bytes) = system_font("malgun.ttf") {
        fonts.font_data.insert("malgun".into(), Arc::new(FontData::from_owned(bytes)));
        fallback.push("malgun".to_string());
    }
    // Symbols the UI uses (✓ ⬡ ▸ …) that Segoe UI itself lacks.
    if let Some(bytes) = system_font("seguisym.ttf") {
        fonts.font_data.insert("symbols".into(), Arc::new(FontData::from_owned(bytes)));
        fallback.push("symbols".to_string());
    }
    if let Some(list) = fonts.families.get_mut(&FontFamily::Proportional) {
        for (i, name) in primary.iter().enumerate() {
            list.insert(i, name.clone());
        }
        list.extend(fallback.iter().cloned());
    }
    // "bold": the family's bold face, falling back like the regular one.
    let mut bold_list = Vec::new();
    let bold = bold_files(family).iter().find_map(|f| system_font(f)).or_else(|| system_font("segoeuib.ttf"));
    if let Some(bytes) = bold {
        fonts.font_data.insert("ui-bold".into(), Arc::new(FontData::from_owned(bytes)));
        bold_list.push("ui-bold".to_string());
    }
    if let Some(list) = fonts.families.get(&FontFamily::Proportional) {
        bold_list.extend(list.iter().cloned());
    }
    fonts.families.insert(FontFamily::Name("bold".into()), bold_list);
    if let Some(list) = fonts.families.get_mut(&FontFamily::Monospace) {
        list.extend(fallback);
    }
    ctx.set_fonts(fonts);

    // Qt points → pixels at 96 dpi (10 pt = 13.3 px).
    let body = size.clamp(8, 16) as f32 * 4.0 / 3.0;
    ctx.all_styles_mut(|style| {
        use egui::{FontId, TextStyle};
        style.text_styles = [
            (TextStyle::Small, FontId::proportional(body * 0.78)),
            (TextStyle::Body, FontId::proportional(body)),
            (TextStyle::Button, FontId::proportional(body)),
            (TextStyle::Heading, FontId::proportional(body * 1.45)),
            (TextStyle::Monospace, FontId::monospace(body * 0.9)),
        ]
        .into();
    });
}
