//! The design system: colour tokens, type, egui visuals and the dock style.
//!
//! The look is a warm, neutral dark UI: one page colour, hairline borders,
//! rounded cards, a darker "inset" for wells and inputs, a lighter pill for
//! what is selected, near-white primary buttons, mono for file names and a
//! serif for the few headings.
//!
//! Every surface is derived from three inputs — page background, text and
//! primary — by mixing the background toward the text colour, so the same
//! rules give a coherent theme for any trio. [`ThemeMode::Default`] uses the
//! built-in trio; [`ThemeMode::Custom`] takes the three colours of the
//! settings shared with the Python app (`bg_color`, `secondary_color`,
//! `accent_color`).

use std::path::PathBuf;
use std::sync::Arc;

use backpack_core::settings::AppSettings;
use egui::{Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Margin, Shadow, Stroke, Visuals};
use serde::{Deserialize, Serialize};

/// Where the theme's three base colours come from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ThemeMode {
    /// The built-in warm-grey palette.
    #[default]
    Default,
    /// Primary / Secondary / Background from the shared settings.
    Custom,
}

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

/// `a` moved toward `b` by `t` (0 = a, 1 = b), per channel.
pub fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgb(l(a.r(), b.r()), l(a.g(), b.g()), l(a.b(), b.b()))
}

fn luminance(c: Color32) -> f32 {
    (0.2126 * c.r() as f32 + 0.7152 * c.g() as f32 + 0.0722 * c.b() as f32) / 255.0
}

/// Medium weight (labels, buttons, tab titles).
pub fn medium(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("medium".into()))
}

/// Mono, for file names, paths and numbers.
pub fn mono(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("mono".into()))
}

/// Serif, for the wordmark, dialog titles and empty states.
pub fn serif(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("serif".into()))
}

/// Motion: hover / press feedback.
pub const FAST: f32 = 0.12;
/// Motion: things entering, moving or resizing.
pub const BASE: f32 = 0.18;
/// Corner radius of cards and panels.
pub const RADIUS: u8 = 10;
/// Corner radius of rows, buttons and inputs.
pub const RADIUS_SM: u8 = 6;

#[derive(Clone, Copy, Debug)]
pub struct Palette {
    /// The page.
    pub bg: Color32,
    /// Panels and cards — a touch lighter than the page.
    pub card: Color32,
    /// Menus, dialogs, toasts.
    pub raised: Color32,
    /// Wells: inputs, image backgrounds, the selected rail item.
    pub inset: Color32,
    /// A row under the pointer.
    pub hover: Color32,
    /// The pill behind what is selected.
    pub selected: Color32,
    /// Barely-there separators (table rows, sections).
    pub divider: Color32,
    /// Card and input outlines.
    pub border: Color32,
    /// Outlines under the pointer / in focus.
    pub border_strong: Color32,
    pub text: Color32,
    /// Secondary text.
    pub text_2: Color32,
    /// Labels, captions, column headers.
    pub muted: Color32,
    /// Hints, disabled.
    pub faint: Color32,
    /// Primary buttons.
    pub primary: Color32,
    /// Text on primary buttons.
    pub on_primary: Color32,
    pub ok: Color32,
    pub warn: Color32,
    pub danger: Color32,
    pub info: Color32,
    pub gold: Color32,
}

impl Palette {
    pub fn new(mode: ThemeMode, s: &AppSettings) -> Self {
        let default = (
            Color32::from_rgb(0x26, 0x26, 0x24),
            Color32::from_rgb(0xED, 0xEB, 0xE9),
            Color32::from_rgb(0xFE, 0xFC, 0xFD),
        );
        let (bg, text, primary) = match mode {
            ThemeMode::Default => default,
            ThemeMode::Custom => (
                parse_hex(&s.bg_color).unwrap_or(default.0),
                parse_hex(&s.secondary_color).unwrap_or(default.1),
                parse_hex(&s.accent_color).unwrap_or(default.2),
            ),
        };
        let toward = |t: f32| mix(bg, text, t);
        let on_primary =
            if luminance(primary) > 0.5 { mix(bg, Color32::BLACK, 0.45) } else { Color32::from_rgb(0xFA, 0xFA, 0xF8) };
        Self {
            bg,
            card: toward(0.022),
            raised: toward(0.045),
            inset: mix(bg, Color32::BLACK, 0.28),
            hover: toward(0.06),
            selected: toward(0.13),
            divider: toward(0.05),
            border: toward(0.105),
            border_strong: toward(0.19),
            text,
            text_2: mix(text, bg, 0.17),
            muted: mix(text, bg, 0.40),
            faint: mix(text, bg, 0.68),
            primary,
            on_primary,
            ok: Color32::from_rgb(0x74, 0xB5, 0x7C),
            warn: Color32::from_rgb(0xE3, 0xB3, 0x58),
            danger: Color32::from_rgb(0xE2, 0x6D, 0x60),
            info: Color32::from_rgb(0x6C, 0xA9, 0xE8),
            gold: Color32::from_rgb(0xE8, 0xB6, 0x4C),
        }
    }

    /// The stock egui widgets, in this system's terms.
    pub fn apply(&self, ctx: &egui::Context) {
        let mut v = Visuals::dark();
        v.override_text_color = None;
        v.panel_fill = self.bg;
        v.window_fill = self.raised;
        v.window_stroke = Stroke::new(1.0, self.border);
        v.window_corner_radius = CornerRadius::same(12);
        v.menu_corner_radius = CornerRadius::same(8);
        v.window_shadow = Shadow { offset: [0, 10], blur: 32, spread: 0, color: Color32::from_black_alpha(120) };
        v.popup_shadow = Shadow { offset: [0, 6], blur: 18, spread: 0, color: Color32::from_black_alpha(96) };
        v.faint_bg_color = self.card;
        v.extreme_bg_color = self.inset;
        v.text_edit_bg_color = Some(self.inset);
        v.code_bg_color = self.inset;
        v.hyperlink_color = self.info;
        v.warn_fg_color = self.warn;
        v.error_fg_color = self.danger;
        v.selection.bg_fill = self.selected;
        v.selection.stroke = Stroke::new(1.0, self.border_strong);
        v.slider_trailing_fill = true;
        v.handle_shape = egui::style::HandleShape::Circle;
        v.indent_has_left_vline = false;
        v.collapsing_header_frame = false;

        let radius = CornerRadius::same(RADIUS_SM);
        let w = &mut v.widgets;
        // Labels, separators, group frames.
        w.noninteractive.bg_fill = self.bg;
        w.noninteractive.weak_bg_fill = self.bg;
        w.noninteractive.bg_stroke = Stroke::new(1.0, self.border);
        w.noninteractive.fg_stroke = Stroke::new(1.0, self.text_2);
        w.noninteractive.corner_radius = radius;
        // Buttons are outlined: transparent with a hairline.
        w.inactive.weak_bg_fill = Color32::TRANSPARENT;
        w.inactive.bg_fill = mix(self.bg, self.text, 0.14);
        w.inactive.bg_stroke = Stroke::new(1.0, self.border);
        w.inactive.fg_stroke = Stroke::new(1.0, self.text_2);
        w.inactive.corner_radius = radius;
        w.inactive.expansion = 0.0;
        w.hovered.weak_bg_fill = self.hover;
        w.hovered.bg_fill = mix(self.bg, self.text, 0.22);
        w.hovered.bg_stroke = Stroke::new(1.0, self.border_strong);
        w.hovered.fg_stroke = Stroke::new(1.0, self.text);
        w.hovered.corner_radius = radius;
        w.hovered.expansion = 0.0;
        w.active.weak_bg_fill = self.selected;
        w.active.bg_fill = self.text_2;
        w.active.bg_stroke = Stroke::new(1.0, self.border_strong);
        w.active.fg_stroke = Stroke::new(1.0, self.text);
        w.active.corner_radius = radius;
        w.active.expansion = 0.0;
        w.open.weak_bg_fill = self.hover;
        w.open.bg_fill = self.hover;
        w.open.bg_stroke = Stroke::new(1.0, self.border_strong);
        w.open.fg_stroke = Stroke::new(1.0, self.text);
        w.open.corner_radius = radius;
        ctx.set_visuals(v);

        ctx.all_styles_mut(|style| {
            style.animation_time = BASE;
            let s = &mut style.spacing;
            s.item_spacing = egui::vec2(6.0, 6.0);
            s.button_padding = egui::vec2(10.0, 5.0);
            s.interact_size.y = 26.0;
            s.menu_margin = Margin::same(5);
            s.window_margin = Margin::same(16);
            s.scroll = egui::style::ScrollStyle {
                bar_width: 5.0,
                floating_width: 3.0,
                floating_allocated_width: 0.0,
                handle_min_length: 24.0,
                bar_inner_margin: 2.0,
                bar_outer_margin: 1.0,
                ..egui::style::ScrollStyle::floating()
            };
        });
    }

    /// The dock: panels are cards (the app paints their outline and the gaps
    /// between them), tabs are pills.
    pub fn dock_style(&self, egui_style: &egui::Style) -> egui_dock::Style {
        let mut s = egui_dock::Style::from_egui(egui_style);
        let r = RADIUS;
        s.main_surface_border_stroke = Stroke::NONE;
        s.main_surface_border_rounding = CornerRadius::ZERO;
        // The gap between cards; the handle is painted by the app.
        s.separator.width = GAP;
        s.separator.extra_interact_width = 2.0;
        s.separator.extra = 120.0;
        s.separator.color_idle = self.bg;
        s.separator.color_hovered = self.bg;
        s.separator.color_dragged = self.bg;
        s.tab_bar.bg_fill = self.card;
        s.tab_bar.height = TAB_BAR;
        s.tab_bar.inner_margin = Margin { left: 6, right: 6, top: 6, bottom: 6 };
        s.tab_bar.corner_radius = CornerRadius { nw: r, ne: r, sw: 0, se: 0 };
        s.tab_bar.hline_color = Color32::TRANSPARENT;
        s.tab.spacing = 2.0;
        s.tab.hline_below_active_tab_name = true;
        let pill = |bg: Color32, text: Color32| egui_dock::TabInteractionStyle {
            outline_color: Color32::TRANSPARENT,
            corner_radius: CornerRadius::same(RADIUS_SM),
            bg_fill: bg,
            text_color: text,
        };
        s.tab.inactive = pill(self.card, self.muted);
        s.tab.inactive_with_kb_focus = pill(self.card, self.muted);
        s.tab.hovered = pill(mix(self.card, self.text, 0.04), self.text_2);
        s.tab.active = pill(mix(self.card, self.text, 0.07), self.text_2);
        s.tab.active_with_kb_focus = s.tab.active.clone();
        s.tab.focused = pill(self.selected, self.text);
        s.tab.focused_with_kb_focus = s.tab.focused.clone();
        s.tab.tab_body.bg_fill = self.card;
        s.tab.tab_body.stroke = Stroke::NONE;
        s.tab.tab_body.corner_radius = CornerRadius { nw: 0, ne: 0, sw: r, se: r };
        s.tab.tab_body.inner_margin = Margin::same(10);
        // The app paints a tab's ✕ (front tab, tab under the pointer); the
        // dock only lights it up while the pointer is on it.
        s.buttons.close_tab_color = Color32::TRANSPARENT;
        s.buttons.close_tab_active_color = self.text;
        s.buttons.close_tab_bg_fill = mix(self.card, self.text, 0.16);
        s.buttons.add_tab_color = self.faint;
        s.buttons.add_tab_active_color = self.text;
        s.buttons.add_tab_bg_fill = Color32::TRANSPARENT;
        s.buttons.add_tab_border_color = Color32::TRANSPARENT;
        s.overlay.selection_color = self.text.gamma_multiply(0.10);
        s.overlay.button_color = self.raised;
        s.overlay.button_border_stroke = Stroke::new(1.0, self.border_strong);
        s
    }
}

/// Space between the dock's cards (and around them).
pub const GAP: f32 = 8.0;
/// Height of a card's tab bar.
pub const TAB_BAR: f32 = 36.0;

/// The font choices of the Settings dialog (as in Python).
pub const FONT_FAMILIES: &[&str] = &["Segoe UI", "Inter", "Noto Sans", "Consolas", "Roboto", "Arial"];

/// Font files for a family: regular, medium.
type Faces = (&'static [&'static str], &'static [&'static str]);

fn font_files(family: &str) -> Faces {
    match family {
        // The default: the design's own stack.
        // (Linux has no Segoe UI: Noto Sans, then DejaVu Sans.)
        "Segoe UI" => (
            &[
                "Inter-Regular.ttf",
                "InterVariable.ttf",
                "SegUIVar.ttf",
                "segoeui.ttf",
                "NotoSans-Regular.ttf",
                "DejaVuSans.ttf",
            ],
            &["Inter-Medium.ttf", "seguisb.ttf", "NotoSans-Medium.ttf"],
        ),
        "Inter" => (&["Inter-Regular.ttf", "Inter.ttf", "InterVariable.ttf"], &["Inter-Medium.ttf"]),
        "Noto Sans" => (&["NotoSans-Regular.ttf", "NotoSans.ttf"], &["NotoSans-Medium.ttf"]),
        "Consolas" => (&["consola.ttf", "DejaVuSansMono.ttf"], &["consola.ttf", "DejaVuSansMono.ttf"]),
        "Roboto" => (&["Roboto-Regular.ttf", "Roboto.ttf"], &["Roboto-Medium.ttf"]),
        "Arial" => (&["arial.ttf", "LiberationSans-Regular.ttf"], &["arial.ttf", "LiberationSans-Regular.ttf"]),
        _ => (&["segoeui.ttf", "NotoSans-Regular.ttf"], &["seguisb.ttf", "NotoSans-Medium.ttf"]),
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
    dirs.into_iter().find_map(|d| std::fs::read(d.join(file)).ok()).or_else(|| {
        #[cfg(unix)]
        return unix_fonts().get(file).and_then(|p| std::fs::read(p).ok());
        #[cfg(not(unix))]
        None
    })
}

/// Font files by name in the fontconfig folders (`/usr/share/fonts/**`, the
/// user's `~/.local/share/fonts/**`), listed once.
#[cfg(unix)]
fn unix_fonts() -> &'static std::collections::HashMap<String, PathBuf> {
    static FONTS: std::sync::OnceLock<std::collections::HashMap<String, PathBuf>> = std::sync::OnceLock::new();
    FONTS.get_or_init(|| {
        let mut dirs = vec![PathBuf::from("/usr/share/fonts"), PathBuf::from("/usr/local/share/fonts")];
        if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
            dirs.push(home.join(".local/share/fonts"));
            dirs.push(home.join(".fonts"));
        }
        let mut found = std::collections::HashMap::new();
        while let Some(dir) = dirs.pop() {
            let Ok(entries) = std::fs::read_dir(&dir) else { continue };
            for e in entries.flatten() {
                let path = e.path();
                if path.is_dir() {
                    dirs.push(path);
                } else if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                    found.entry(name.to_string()).or_insert(path);
                }
            }
        }
        found
    })
}

fn first_font(files: &[&str]) -> Option<Vec<u8>> {
    files.iter().find_map(|f| system_font(f))
}

/// Install the UI fonts. The default family ("Segoe UI") means the design's
/// stack — Inter, then Segoe UI Variable / Segoe UI; any other family from
/// Settings is used as chosen. Besides the regular face there are medium,
/// mono (Cascadia Mono → Consolas) and serif (Georgia) families;
/// Malgun Gothic (Korean names) and Segoe UI Symbol are fallbacks. `size` is
/// the Settings font size: 10 pt is the design's 13 px body.
pub fn install_fonts(ctx: &egui::Context, family: &str, size: i64) {
    let mut fonts = FontDefinitions::default();
    let (regular, medium_files) = font_files(family);
    let mut fallback = Vec::new();
    // Linux: Noto Sans CJK / Nanum for Korean, Noto Symbols / DejaVu for symbols.
    let korean: &[&str] = &["malgun.ttf", "NotoSansCJK-Regular.ttc", "NotoSansKR-Regular.otf", "NanumGothic.ttf"];
    let symbols: &[&str] = &["seguisym.ttf", "NotoSansSymbols2-Regular.ttf", "DejaVuSans.ttf"];
    for (name, files) in [("malgun", korean), ("symbols", symbols)] {
        if let Some(bytes) = first_font(files) {
            fonts.font_data.insert(name.into(), Arc::new(FontData::from_owned(bytes)));
            fallback.push(name.to_string());
        }
    }
    let mut add = |name: &str, bytes: Option<Vec<u8>>| -> Vec<String> {
        match bytes {
            Some(b) => {
                fonts.font_data.insert(name.into(), Arc::new(FontData::from_owned(b)));
                vec![name.to_string()]
            }
            None => Vec::new(),
        }
    };
    let ui = add("ui", first_font(regular).or_else(|| system_font("segoeui.ttf")));
    let ui_medium = add("ui-medium", first_font(medium_files));
    let ui_mono = add(
        "ui-mono",
        first_font(&["CascadiaMono.ttf", "JetBrainsMono-Regular.ttf", "consola.ttf", "DejaVuSansMono.ttf"]),
    );
    let ui_serif = add(
        "ui-serif",
        first_font(&["georgia.ttf", "constan.ttf", "times.ttf", "NotoSerif-Regular.ttf", "DejaVuSerif.ttf"]),
    );

    let defaults = fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    let defaults_mono = fonts.families.get(&FontFamily::Monospace).cloned().unwrap_or_default();
    let chain = |head: &[String], base: &[String]| -> Vec<String> {
        head.iter().chain(base).chain(&fallback).cloned().collect::<Vec<_>>()
    };
    let proportional = chain(&ui, &defaults);
    fonts.families.insert(FontFamily::Name("medium".into()), chain(&ui_medium, &proportional));
    fonts.families.insert(FontFamily::Name("serif".into()), chain(&ui_serif, &proportional));
    fonts.families.insert(FontFamily::Name("mono".into()), chain(&ui_mono, &defaults_mono));
    fonts.families.insert(FontFamily::Monospace, chain(&ui_mono, &defaults_mono));
    fonts.families.insert(FontFamily::Proportional, proportional);
    ctx.set_fonts(fonts);

    let body = size.clamp(8, 16) as f32 * 1.3;
    ctx.all_styles_mut(|style| {
        use egui::TextStyle;
        style.text_styles = [
            (TextStyle::Small, FontId::proportional(body * 0.88)),
            (TextStyle::Body, FontId::proportional(body)),
            (TextStyle::Button, medium(body * 0.96)),
            (TextStyle::Heading, serif(body * 1.4)),
            (TextStyle::Monospace, mono(body * 0.92)),
        ]
        .into();
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_palette_is_the_reference_trio() {
        let p = Palette::new(ThemeMode::Default, &AppSettings::default());
        assert_eq!(to_hex(p.bg), "#262624");
        assert_eq!(to_hex(p.selected), "#40403E");
        assert_eq!(to_hex(p.border), "#3B3B39");
        assert_eq!(to_hex(p.inset), "#1B1B1A");
        // A light primary gets dark text.
        assert!(luminance(p.on_primary) < 0.2);
    }

    #[test]
    fn custom_palette_follows_the_settings() {
        let s = AppSettings {
            bg_color: "#101010".into(),
            secondary_color: "#FFFFFF".into(),
            accent_color: "#204080".into(),
            ..Default::default()
        };
        let p = Palette::new(ThemeMode::Custom, &s);
        assert_eq!(to_hex(p.bg), "#101010");
        assert_eq!(to_hex(p.primary), "#204080");
        // A dark primary gets light text.
        assert!(luminance(p.on_primary) > 0.8);
        // Bad values fall back to the built-in colours.
        let bad = AppSettings { bg_color: "nope".into(), ..s };
        assert_eq!(to_hex(Palette::new(ThemeMode::Custom, &bad).bg), "#262624");
    }
}
