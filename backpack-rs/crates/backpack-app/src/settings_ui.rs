//! The Settings dialog — General (drive, Quixel, keep panels), Project
//! (active project, new-project template), Appearance (theme, the three
//! colours, font), Updates (`update.rs`) and Advanced (Reset Metadata, debug
//! logging).

use backpack_core::meta;
use backpack_core::settings::{AppSettings, DEFAULT_PROJECT_TEMPLATE};
use egui::{Color32, Id, RichText, Stroke, Ui};

use crate::host::Host;
use crate::icons::Icon;
use crate::platform::{self, DriveInfo};
use crate::theme::{self, FONT_FAMILIES, Palette, ThemeMode};
use crate::update::{UpdateConfig, Updater};
use crate::widgets::{Kind, Seg, button, caption, check_row, modal, modal_title, radio_row, segmented};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    General,
    Project,
    Appearance,
    Updates,
    Advanced,
}

const PAGES: [(Page, &str); 5] = [
    (Page::General, "General"),
    (Page::Project, "Project"),
    (Page::Appearance, "Appearance"),
    (Page::Updates, "Updates"),
    (Page::Advanced, "Advanced"),
];

pub enum Outcome {
    Open,
    Cancelled,
    Saved,
    /// "Reset Metadata" was confirmed (the dialog stays open).
    ResetMetadata,
}

pub struct SettingsWindow {
    page: Page,
    drive: String,
    /// Probed once when the dialog opens (probing every frame would stall on
    /// disconnected network drives).
    drives: Vec<DriveInfo>,
    quixel: bool,
    keep_panels: bool,
    template: String,
    theme: ThemeMode,
    primary: Color32,
    secondary: Color32,
    background: Color32,
    font_family: String,
    font_size: i64,
    debug: bool,
    /// Asking to confirm "Reset Metadata": the number of sidecars it deletes.
    confirm_reset: Option<usize>,
    /// The update settings being edited (taken from the updater when shown).
    updates: Option<UpdateConfig>,
    /// "Check now" was pressed on the Updates page.
    check_now: bool,
}

fn color(hex: &str, fallback: Color32) -> Color32 {
    theme::parse_hex(hex).unwrap_or(fallback)
}

/// A titled card of related settings.
fn group(ui: &mut Ui, pal: &Palette, title: &str, add: impl FnOnce(&mut Ui)) {
    caption(ui, pal, title);
    ui.add_space(4.0);
    egui::Frame::new()
        .fill(pal.card)
        .stroke(Stroke::new(1.0, pal.border))
        .corner_radius(8)
        .inner_margin(egui::Margin::symmetric(12, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui);
        });
    ui.add_space(12.0);
}

impl SettingsWindow {
    pub fn new(s: &AppSettings, theme: ThemeMode) -> Self {
        Self {
            page: Page::General,
            drive: s.drive_letter.trim().trim_end_matches(':').to_string(),
            drives: platform::available_drives(),
            quixel: s.quixel_enabled,
            keep_panels: s.keep_panels,
            template: s.project_template.join("\n"),
            theme,
            primary: color(&s.accent_color, Color32::from_rgb(0xF2, 0xEE, 0xDC)),
            secondary: color(&s.secondary_color, Color32::WHITE),
            background: color(&s.bg_color, Color32::from_rgb(0x17, 0x1E, 0x1B)),
            font_family: s.font_family.clone(),
            font_size: s.font_size.clamp(8, 16),
            debug: s.debug_mode,
            confirm_reset: None,
            updates: None,
            check_now: false,
        }
    }

    pub fn show_updates_page(&mut self) {
        self.page = Page::Updates;
    }

    /// The edited update settings (`None` until the dialog was drawn).
    pub fn update_config(&self) -> Option<&UpdateConfig> {
        self.updates.as_ref()
    }

    pub fn take_check_now(&mut self) -> bool {
        std::mem::take(&mut self.check_now)
    }

    /// The theme chosen in the dialog (kept in the app's own state).
    pub fn theme(&self) -> ThemeMode {
        self.theme
    }

    /// Write the edited values into `s` (Python's `_save`).
    pub fn apply_to(&self, s: &mut AppSettings) {
        s.drive_letter = self.drive.clone();
        s.accent_color = theme::to_hex(self.primary);
        s.secondary_color = theme::to_hex(self.secondary);
        s.bg_color = theme::to_hex(self.background);
        s.font_family = self.font_family.clone();
        s.font_size = self.font_size;
        s.quixel_enabled = self.quixel;
        s.keep_panels = self.keep_panels;
        s.debug_mode = self.debug;
        s.project_template = self.template.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect();
    }

    pub fn show(&mut self, ctx: &egui::Context, host: &Host, updater: &Updater) -> Outcome {
        let pal = host.palette;
        self.updates.get_or_insert_with(|| updater.config.clone());
        let mut outcome = Outcome::Open;
        let dialog = modal(ctx, &pal, Id::new("settings"), 480.0, |ui| {
            modal_title(ui, &pal, "Settings");
            let tabs: Vec<Seg> = PAGES.iter().map(|(_, label)| Seg::Text(label)).collect();
            let current = PAGES.iter().position(|(p, _)| *p == self.page);
            if let Some(i) = segmented(ui, &pal, "settings-tabs", &tabs, current, true) {
                self.page = PAGES[i].0;
            }
            ui.add_space(12.0);
            egui::ScrollArea::vertical().max_height(440.0).auto_shrink([false, true]).show(ui, |ui| match self.page {
                Page::General => self.general(ui, &pal),
                Page::Project => self.project(ui, &pal, host),
                Page::Appearance => self.appearance(ui, &pal),
                Page::Updates => {
                    if let Some(cfg) = &mut self.updates {
                        self.check_now |= crate::update::settings_page(ui, &pal, cfg, updater);
                    }
                }
                Page::Advanced => self.advanced(ui, &pal, host),
            });
            ui.add_space(4.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                if button(ui, &pal, Kind::Primary, None, "Save").clicked() {
                    outcome = Outcome::Saved;
                }
                if button(ui, &pal, Kind::Ghost, None, "Cancel").clicked() {
                    outcome = Outcome::Cancelled;
                }
            });
        });
        if let Some(total) = self.confirm_reset {
            let confirm = modal(ctx, &pal, Id::new("settings-reset"), 400.0, |ui| {
                modal_title(ui, &pal, "Reset Metadata");
                ui.label(
                    RichText::new(format!(
                        "이 작업은 BACKPACK 내 모든 메타데이터 JSON 파일 {total}개를 삭제합니다.\n\n\
                         태그, 별점, 노트, 즐겨찾기가 모두 초기화됩니다.\n\n계속하시겠습니까?"
                    ))
                    .color(pal.text_2),
                );
                ui.add_space(14.0);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    if button(ui, &pal, Kind::Danger, Some(Icon::Trash), "Yes, reset").clicked() {
                        self.confirm_reset = None;
                        outcome = Outcome::ResetMetadata;
                    }
                    if button(ui, &pal, Kind::Ghost, None, "Cancel").clicked() {
                        self.confirm_reset = None;
                    }
                });
            });
            if confirm.should_close() {
                self.confirm_reset = None;
            }
        } else if dialog.should_close() && matches!(outcome, Outcome::Open) {
            outcome = Outcome::Cancelled;
        }
        outcome
    }

    fn general(&mut self, ui: &mut Ui, pal: &Palette) {
        group(ui, pal, "Storage drive", |ui| {
            let current =
                self.drives.iter().find(|d| d.letter == self.drive).map(DriveInfo::display_name).unwrap_or_else(|| {
                    if self.drive.is_empty() { "Choose a drive…".into() } else { format!("{}:", self.drive) }
                });
            egui::ComboBox::from_id_salt("settings-drive").selected_text(current).width(ui.available_width()).show_ui(
                ui,
                |ui| {
                    for d in &self.drives {
                        ui.selectable_value(&mut self.drive, d.letter.clone(), d.display_name());
                    }
                },
            );
            ui.add_space(2.0);
            ui.label(RichText::new("The library lives in DRIVE:\\BACKPACK.").size(11.5).color(pal.muted));
        });
        group(ui, pal, "Integrations", |ui| {
            check_row(ui, pal, "quixel", "Enable Quixel / Megascans folder", &mut self.quixel)
                .on_hover_text("Creates BACKPACK/Quixel/Downloaded/ on disk and shows it in the folder tree.");
        });
        group(ui, pal, "Layout", |ui| {
            check_row(ui, pal, "keep", "Keep panels after close", &mut self.keep_panels).on_hover_text(
                "Remember the panel arrangement and wiring, and restore them next launch.\n\
                 When off, the app opens with the default layout each time.",
            );
        });
    }

    fn project(&mut self, ui: &mut Ui, pal: &Palette, host: &Host) {
        group(ui, pal, "Active project", |ui| {
            let root = &host.settings.project_root;
            let text = if root.is_empty() { "None — use Open / New in the Projects panel" } else { root };
            ui.label(RichText::new(text).font(theme::mono(11.5)).color(pal.text_2));
        });
        group(ui, pal, "New-project folder template", |ui| {
            ui.label(
                RichText::new(
                    "One folder per line. Use “/” to nest, e.g. 01_Assets/Textures.\n\
                     These folders are created on disk when you make a new project.",
                )
                .size(11.5)
                .color(pal.muted),
            );
            ui.add_space(6.0);
            ui.add(
                egui::TextEdit::multiline(&mut self.template)
                    .font(egui::TextStyle::Monospace)
                    .desired_rows(8)
                    .desired_width(f32::INFINITY)
                    .margin(egui::Margin::symmetric(8, 6)),
            );
            ui.add_space(6.0);
            if button(ui, pal, Kind::Outline, None, "Reset to default").clicked() {
                self.template = DEFAULT_PROJECT_TEMPLATE.join("\n");
            }
        });
    }

    fn appearance(&mut self, ui: &mut Ui, pal: &Palette) {
        group(ui, pal, "Theme", |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            if radio_row(ui, pal, "default", "Default", Some("warm grey"), self.theme == ThemeMode::Default).clicked() {
                self.theme = ThemeMode::Default;
            }
            if radio_row(
                ui,
                pal,
                "custom",
                "Custom colours",
                Some("shared with the Python app"),
                self.theme == ThemeMode::Custom,
            )
            .clicked()
            {
                self.theme = ThemeMode::Custom;
            }
            ui.add_space(8.0);
            ui.add_enabled_ui(self.theme == ThemeMode::Custom, |ui| {
                egui::Grid::new("settings-colors").num_columns(2).spacing([14.0, 8.0]).show(ui, |ui| {
                    for (label, c) in [
                        ("Primary", &mut self.primary),
                        ("Secondary", &mut self.secondary),
                        ("Background", &mut self.background),
                    ] {
                        ui.label(RichText::new(label).color(pal.text_2));
                        egui::color_picker::color_edit_button_srgba(ui, c, egui::color_picker::Alpha::Opaque);
                        ui.end_row();
                    }
                });
            });
        });
        group(ui, pal, "Font", |ui| {
            egui::Grid::new("settings-font").num_columns(2).spacing([14.0, 8.0]).show(ui, |ui| {
                ui.label(RichText::new("Family").color(pal.text_2));
                egui::ComboBox::from_id_salt("settings-font-family").selected_text(&self.font_family).show_ui(
                    ui,
                    |ui| {
                        for f in FONT_FAMILIES {
                            ui.selectable_value(&mut self.font_family, f.to_string(), *f);
                        }
                    },
                );
                ui.end_row();
                ui.label(RichText::new("Size").color(pal.text_2));
                ui.add(egui::DragValue::new(&mut self.font_size).range(8..=16));
                ui.end_row();
            });
        });
    }

    fn advanced(&mut self, ui: &mut Ui, pal: &Palette, host: &Host) {
        group(ui, pal, "Data", |ui| {
            ui.label(RichText::new("Delete all .json metadata — tags, ratings, notes, favorites.").color(pal.text_2));
            ui.add_space(6.0);
            let can = host.root.is_some() && !host.job_running();
            let r = ui
                .add_enabled_ui(can, |ui| button(ui, pal, Kind::Outline, Some(Icon::Trash), "Reset Metadata…"))
                .inner
                .on_hover_text("Delete all .json metadata files in BACKPACK/JSON/");
            if r.clicked()
                && let Some(root) = &host.root
            {
                self.confirm_reset = Some(meta::count_metadata_files(root));
            }
        });
        group(ui, pal, "Developer", |ui| {
            check_row(ui, pal, "debug", "Debug mode", &mut self.debug)
                .on_hover_text("Enable verbose logging to console and ~/.moseng_backpack/debug.log");
        });
    }
}
