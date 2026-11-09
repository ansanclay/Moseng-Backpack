//! The Python app's look: its colour tokens (`backpack/ui/theme.py`), the
//! rules of `style.qss` mapped onto egui's visuals and egui_dock's style,
//! and its fonts (the stylesheet's DM Sans → Inter → Segoe UI stack, a mono
//! face for paths and file names).
//!
//! Three colours from the shared settings drive everything, as in Python:
//! `accent_color` (primary), `secondary_color` (text) and `bg_color`.

use std::path::PathBuf;
use std::sync::Arc;

use backpack_core::settings::AppSettings;
use egui::{Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Margin, Shadow, Stroke, Visuals};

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

/// Python's `theme._blend`: move `a` toward `b` by `t` (0 = a, 1 = b),
/// truncating each channel like `int()`.
pub fn blend(a: Color32, b: Color32, t: f32) -> Color32 {
    let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t) as u8;
    Color32::from_rgb(l(a.r(), b.r()), l(a.g(), b.g()), l(a.b(), b.b()))
}

/// The stylesheet's translucent cream (`rgba(242,238,220,a)`) flattened over `bg`.
pub fn cream(bg: Color32, alpha: u8) -> Color32 {
    blend(bg, CREAM, alpha as f32 / 255.0)
}

/// `rgba(255,255,255,a)` flattened over `bg`.
pub fn white(bg: Color32, alpha: u8) -> Color32 {
    blend(bg, Color32::WHITE, alpha as f32 / 255.0)
}

const CREAM: Color32 = Color32::from_rgb(242, 238, 220);

/// The bold (semi-bold) UI face.
pub fn bold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("bold".into()))
}

/// The mono face (DM Mono → JetBrains Mono → Consolas) for paths and file names.
pub fn mono(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("mono".into()))
}

#[derive(Clone, Copy, Debug)]
pub struct Palette {
    // ── theme.as_dict tokens ──
    /// `$primary`
    pub accent: Color32,
    pub primary_hover: Color32,
    pub primary_pressed: Color32,
    /// `$primary_bg`
    pub accent_bg: Color32,
    /// `$secondary` / `$text`
    pub secondary: Color32,
    pub text: Color32,
    pub text_mid: Color32,
    pub text_low: Color32,
    /// `$surface` (= `$surface_low`: the exact background the user picked)
    pub bg: Color32,
    pub surface_mid: Color32,
    pub surface_high: Color32,
    pub surface_focus: Color32,
    pub pressed_bg: Color32,
    pub border: Color32,
    pub border_hover: Color32,
    // ── derived / fixed colours of the Python widgets ──
    /// Hint text (`$text_low`).
    pub weak: Color32,
    /// Cards: `rgba(242,238,220,6)` fill / 15 border, hover 12 / 28.
    pub card: Color32,
    pub card_hover: Color32,
    pub card_border: Color32,
    pub card_border_hover: Color32,
    pub card_map: Color32,
    /// Thumbnail placeholder (`#141A18`).
    pub thumb_bg: Color32,
    /// Card / tree text (`#B8B4A0`, `#7A7868` in the delegates).
    pub ink_mid: Color32,
    pub ink_low: Color32,
    /// Title-bar path and secondary labels (`#6f7280`).
    pub slate: Color32,
    pub danger: Color32,
    pub gold: Color32,
}

impl Palette {
    pub fn from_settings(s: &AppSettings) -> Self {
        let primary = parse_hex(&s.accent_color).unwrap_or(Color32::from_rgb(0xF2, 0xEE, 0xDC));
        let text = parse_hex(&s.secondary_color).unwrap_or(Color32::WHITE);
        let bg = parse_hex(&s.bg_color).unwrap_or(Color32::from_rgb(0x17, 0x1E, 0x1B));
        let (white_c, black) = (Color32::WHITE, Color32::BLACK);
        let accent_bg = blend(primary, black, 0.86);
        Self {
            accent: primary,
            primary_hover: blend(primary, white_c, 0.12),
            primary_pressed: blend(primary, black, 0.20),
            accent_bg,
            secondary: text,
            text,
            text_mid: blend(text, black, 0.30),
            text_low: blend(text, black, 0.52),
            bg,
            surface_mid: blend(bg, white_c, 0.05),
            surface_high: blend(bg, white_c, 0.10),
            surface_focus: blend(bg, primary, 0.15),
            pressed_bg: blend(bg, black, 0.12),
            border: blend(bg, white_c, 0.08),
            border_hover: blend(bg, white_c, 0.15),
            weak: blend(text, black, 0.52),
            card: cream(bg, 6),
            card_hover: cream(bg, 12),
            card_border: cream(bg, 15),
            card_border_hover: cream(bg, 28),
            card_map: cream(bg, 6),
            thumb_bg: Color32::from_rgb(0x14, 0x1A, 0x18),
            ink_mid: Color32::from_rgb(0xB8, 0xB4, 0xA0),
            ink_low: Color32::from_rgb(0x7A, 0x78, 0x68),
            slate: Color32::from_rgb(0x6F, 0x72, 0x80),
            danger: Color32::from_rgb(0xE0, 0x6C, 0x5F),
            gold: Color32::from_rgb(0xF5, 0x9E, 0x0B),
        }
    }

    /// `style.qss` in egui terms.
    pub fn apply(&self, ctx: &egui::Context) {
        let mut v = Visuals::dark();
        v.override_text_color = None;
        v.panel_fill = self.bg;
        // Menus, tooltips and popups (QMenu / QToolTip: $surface_high, $border_hover).
        v.window_fill = self.surface_high;
        v.window_stroke = Stroke::new(1.0, self.border_hover);
        v.window_corner_radius = CornerRadius::same(8);
        v.menu_corner_radius = CornerRadius::same(8);
        v.window_shadow = Shadow { offset: [0, 6], blur: 18, spread: 0, color: Color32::from_black_alpha(90) };
        v.popup_shadow = Shadow { offset: [0, 4], blur: 12, spread: 0, color: Color32::from_black_alpha(80) };
        v.faint_bg_color = self.surface_mid;
        v.extreme_bg_color = cream(self.bg, 6); // QLineEdit / QTextEdit
        v.text_edit_bg_color = Some(cream(self.bg, 6));
        v.code_bg_color = self.surface_mid;
        v.hyperlink_color = self.accent;
        v.selection.bg_fill = self.accent_bg;
        v.selection.stroke = Stroke::new(1.0, self.primary_hover);
        v.slider_trailing_fill = true;

        let radius = CornerRadius::same(6);
        let w = &mut v.widgets;
        // Labels, separators, frames.
        w.noninteractive.bg_fill = self.bg;
        w.noninteractive.weak_bg_fill = self.bg;
        w.noninteractive.bg_stroke = Stroke::new(1.0, self.border);
        w.noninteractive.fg_stroke = Stroke::new(1.0, self.text);
        w.noninteractive.corner_radius = radius;
        // QPushButton: rgba(cream, 8), $border, $text_mid.
        w.inactive.weak_bg_fill = cream(self.bg, 8);
        w.inactive.bg_fill = self.surface_high; // check boxes, slider rails, scroll handles
        w.inactive.bg_stroke = Stroke::new(1.0, self.border);
        w.inactive.fg_stroke = Stroke::new(1.0, self.text_mid);
        w.inactive.corner_radius = radius;
        w.inactive.expansion = 0.0;
        // :hover — rgba(cream, 14), $border_hover, $text.
        w.hovered.weak_bg_fill = cream(self.bg, 14);
        w.hovered.bg_fill = self.border_hover;
        w.hovered.bg_stroke = Stroke::new(1.0, self.border_hover);
        w.hovered.fg_stroke = Stroke::new(1.0, self.text);
        w.hovered.corner_radius = radius;
        w.hovered.expansion = 0.0;
        // :pressed — $pressed_bg.
        w.active.weak_bg_fill = self.pressed_bg;
        w.active.bg_fill = self.accent;
        w.active.bg_stroke = Stroke::new(1.0, self.accent);
        w.active.fg_stroke = Stroke::new(1.0, self.text);
        w.active.corner_radius = radius;
        w.active.expansion = 0.0;
        // Open combo box.
        w.open.weak_bg_fill = self.surface_high;
        w.open.bg_fill = self.surface_high;
        w.open.bg_stroke = Stroke::new(1.0, self.accent);
        w.open.fg_stroke = Stroke::new(1.0, self.text);
        w.open.corner_radius = radius;
        ctx.set_visuals(v);

        ctx.all_styles_mut(|style| {
            let s = &mut style.spacing;
            s.button_padding = egui::vec2(10.0, 4.0);
            s.interact_size.y = 24.0;
            s.item_spacing = egui::vec2(6.0, 5.0);
            s.menu_margin = Margin::same(4);
            s.window_margin = Margin::same(14);
            // QScrollBar: 3 px, cream handle (alpha 18, hover 38).
            s.scroll = egui::style::ScrollStyle {
                bar_width: 4.0,
                floating_width: 3.0,
                floating_allocated_width: 0.0,
                handle_min_length: 24.0,
                bar_inner_margin: 2.0,
                bar_outer_margin: 1.0,
                ..egui::style::ScrollStyle::floating()
            };
        });
    }

    /// egui_dock's look: the QtAds rules of `style.qss`.
    pub fn dock_style(&self, egui_style: &egui::Style) -> egui_dock::Style {
        let mut s = egui_dock::Style::from_egui(egui_style);
        s.main_surface_border_stroke = Stroke::new(1.0, self.border);
        s.main_surface_border_rounding = CornerRadius::ZERO;
        s.separator.width = 1.0;
        s.separator.extra_interact_width = 4.0;
        s.separator.color_idle = self.border;
        s.separator.color_hovered = self.accent;
        s.separator.color_dragged = self.accent;
        s.tab_bar.bg_fill = self.bg;
        s.tab_bar.height = 24.0;
        s.tab_bar.hline_color = self.border;
        s.tab_bar.corner_radius = CornerRadius::ZERO;
        s.tab.spacing = 0.0;
        s.tab.hline_below_active_tab_name = false;
        let tab = |bg: Color32, text: Color32| egui_dock::TabInteractionStyle {
            outline_color: Color32::TRANSPARENT,
            corner_radius: CornerRadius::ZERO,
            bg_fill: bg,
            text_color: text,
        };
        s.tab.inactive = tab(self.bg, self.text_low);
        s.tab.inactive_with_kb_focus = tab(self.bg, self.text_low);
        s.tab.hovered = tab(self.surface_mid, self.text_mid);
        s.tab.active = tab(self.accent_bg, self.primary_hover);
        s.tab.active_with_kb_focus = tab(self.accent_bg, self.primary_hover);
        s.tab.focused = tab(self.surface_focus, self.secondary);
        s.tab.focused_with_kb_focus = tab(self.surface_focus, self.secondary);
        s.tab.tab_body.bg_fill = self.bg;
        s.tab.tab_body.stroke = Stroke::new(1.0, self.border);
        s.tab.tab_body.corner_radius = CornerRadius::ZERO;
        s.tab.tab_body.inner_margin = Margin::same(8);
        // The ✕ only shows while hovered (Python's `_TabHoverFx` fades it in).
        s.buttons.close_tab_color = Color32::TRANSPARENT;
        s.buttons.close_tab_active_color = self.text;
        s.buttons.close_tab_bg_fill = self.surface_high;
        s.buttons.add_tab_color = self.text_mid;
        s.buttons.add_tab_active_color = self.primary_hover;
        s.buttons.add_tab_bg_fill = self.accent_bg;
        s.buttons.add_tab_border_color = Color32::TRANSPARENT;
        // Drop preview: the theme's light tone (`_theme_drop_overlays`).
        s.overlay.selection_color = self.secondary.gamma_multiply(0.25);
        s.overlay.button_color = self.surface_low();
        s.overlay.button_border_stroke = Stroke::new(1.0, self.border_hover);
        s
    }

    fn surface_low(&self) -> Color32 {
        self.bg
    }
}

/// The font choices of the Settings dialog (as in Python).
pub const FONT_FAMILIES: &[&str] = &["Segoe UI", "Inter", "Noto Sans", "Consolas", "Roboto", "Arial"];

/// Font files for a family: regular, then semi-bold / bold.
fn font_files(family: &str) -> (&'static [&'static str], &'static [&'static str]) {
    match family {
        // The stylesheet's stack ("DM Sans", "Inter", "Segoe UI Variable", "Segoe UI").
        "Segoe UI" => (
            &[
                "DMSans-Regular.ttf",
                "DMSans.ttf",
                "Inter-Regular.ttf",
                "InterVariable.ttf",
                "SegUIVar.ttf",
                "segoeui.ttf",
            ],
            &["DMSans-SemiBold.ttf", "DMSans-Bold.ttf", "Inter-SemiBold.ttf", "seguisb.ttf", "segoeuib.ttf"],
        ),
        "Inter" => {
            (&["Inter-Regular.ttf", "Inter.ttf", "InterVariable.ttf"], &["Inter-SemiBold.ttf", "Inter-Bold.ttf"])
        }
        "Noto Sans" => (&["NotoSans-Regular.ttf", "NotoSans.ttf"], &["NotoSans-SemiBold.ttf", "NotoSans-Bold.ttf"]),
        "Consolas" => (&["consola.ttf"], &["consolab.ttf"]),
        "Roboto" => (&["Roboto-Regular.ttf", "Roboto.ttf"], &["Roboto-Medium.ttf", "Roboto-Bold.ttf"]),
        "Arial" => (&["arial.ttf"], &["arialbd.ttf"]),
        _ => (&["segoeui.ttf"], &["seguisb.ttf", "segoeuib.ttf"]),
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

fn first_font(files: &[&str]) -> Option<Vec<u8>> {
    files.iter().find_map(|f| system_font(f))
}

/// The UI fonts. Python's stylesheet sets every widget to "DM Sans", "Inter",
/// "Segoe UI" at 12 px, which in practice overrides the Settings font; here
/// the default family ("Segoe UI") means that same stack, another family is
/// used as chosen, and the size scales the stylesheet's 12 px (10 pt = 12 px).
/// Malgun Gothic (Korean names) and Segoe UI Symbol are fallbacks.
pub fn install_fonts(ctx: &egui::Context, family: &str, size: i64) {
    let mut fonts = FontDefinitions::default();
    let (regular, semibold) = font_files(family);
    let mut fallback = Vec::new();
    for (name, file) in [("malgun", "malgun.ttf"), ("symbols", "seguisym.ttf")] {
        if let Some(bytes) = system_font(file) {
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
    let ui_bold = add("ui-bold", first_font(semibold).or_else(|| system_font("segoeuib.ttf")));
    let ui_mono = add("ui-mono", first_font(&["DMMono-Regular.ttf", "JetBrainsMono-Regular.ttf", "consola.ttf"]));

    let defaults = fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    let defaults_mono = fonts.families.get(&FontFamily::Monospace).cloned().unwrap_or_default();
    let chain = |head: &[String], base: &[String]| -> Vec<String> {
        head.iter().chain(base).chain(&fallback).cloned().collect::<Vec<_>>()
    };
    let proportional = chain(&ui, &defaults);
    fonts.families.insert(FontFamily::Name("bold".into()), chain(&ui_bold, &proportional));
    fonts.families.insert(FontFamily::Name("mono".into()), chain(&ui_mono, &defaults_mono));
    fonts.families.insert(FontFamily::Monospace, chain(&ui_mono, &defaults_mono));
    fonts.families.insert(FontFamily::Proportional, proportional);
    ctx.set_fonts(fonts);

    // The stylesheet's 12 px base for the default 10 pt.
    let body = size.clamp(8, 16) as f32 * 1.2;
    ctx.all_styles_mut(|style| {
        use egui::TextStyle;
        style.text_styles = [
            (TextStyle::Small, FontId::proportional(body * 0.85)),
            (TextStyle::Body, FontId::proportional(body)),
            (TextStyle::Button, FontId::proportional(body * 0.96)),
            (TextStyle::Heading, bold(body * 1.25)),
            (TextStyle::Monospace, mono(body * 0.92)),
        ]
        .into();
    });
}
