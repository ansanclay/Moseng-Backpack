//! The Settings window — the Python dialog's four tabs: General (drive,
//! Quixel, keep panels), Project (active project, new-project template),
//! Appearance (primary / secondary / background colours, font) and
//! Advanced (Reset Metadata, debug logging).

use backpack_core::meta;
use backpack_core::settings::{AppSettings, DEFAULT_PROJECT_TEMPLATE};
use egui::{Color32, Id, Modal, RichText, Ui};

use crate::host::Host;
use crate::platform::{self, DriveInfo};
use crate::theme::{self, FONT_FAMILIES};
use crate::widgets::primary_button;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    General,
    Project,
    Appearance,
    Advanced,
}

pub enum Outcome {
    Open,
    Cancelled,
    Saved,
    /// "Reset Metadata" was confirmed (the window stays open).
    ResetMetadata,
}

pub struct SettingsWindow {
    page: Page,
    drive: String,
    /// Probed once when the window opens (probing every frame would stall on
    /// disconnected network drives).
    drives: Vec<DriveInfo>,
    quixel: bool,
    keep_panels: bool,
    template: String,
    primary: Color32,
    secondary: Color32,
    background: Color32,
    font_family: String,
    font_size: i64,
    debug: bool,
    /// Asking to confirm "Reset Metadata": the number of sidecars it deletes.
    confirm_reset: Option<usize>,
}

fn color(hex: &str, fallback: Color32) -> Color32 {
    theme::parse_hex(hex).unwrap_or(fallback)
}

/// A titled box, the egui stand-in for a QGroupBox.
fn group(ui: &mut Ui, title: &str, add: impl FnOnce(&mut Ui)) {
    ui.label(RichText::new(title).strong());
    egui::Frame::group(ui.style()).show(ui, |ui| {
        ui.set_width(ui.available_width());
        add(ui);
    });
    ui.add_space(10.0);
}

impl SettingsWindow {
    pub fn new(s: &AppSettings) -> Self {
        Self {
            page: Page::General,
            drive: s.drive_letter.trim().trim_end_matches(':').to_string(),
            drives: platform::available_drives(),
            quixel: s.quixel_enabled,
            keep_panels: s.keep_panels,
            template: s.project_template.join("\n"),
            primary: color(&s.accent_color, Color32::from_rgb(0xF2, 0xEE, 0xDC)),
            secondary: color(&s.secondary_color, Color32::WHITE),
            background: color(&s.bg_color, Color32::from_rgb(0x17, 0x1E, 0x1B)),
            font_family: s.font_family.clone(),
            font_size: s.font_size.clamp(8, 16),
            debug: s.debug_mode,
            confirm_reset: None,
        }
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

    pub fn show(&mut self, ctx: &egui::Context, host: &Host) -> Outcome {
        let mut outcome = Outcome::Open;
        let pal = host.palette;
        // QDialog: $surface_low with the menu border.
        let frame = egui::Frame::new()
            .fill(pal.bg)
            .stroke(egui::Stroke::new(1.0, pal.border_hover))
            .corner_radius(8)
            .inner_margin(16);
        let modal = Modal::new(Id::new("settings")).frame(frame).show(ctx, |ui| {
            ui.set_width(460.0);
            ui.heading("Settings");
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                for (page, label) in [
                    (Page::General, "General"),
                    (Page::Project, "Project"),
                    (Page::Appearance, "Appearance"),
                    (Page::Advanced, "Advanced"),
                ] {
                    ui.selectable_value(&mut self.page, page, label);
                }
            });
            ui.separator();
            ui.add_space(4.0);
            egui::ScrollArea::vertical().max_height(420.0).auto_shrink([false, true]).show(ui, |ui| match self.page {
                Page::General => self.general(ui),
                Page::Project => self.project(ui, host),
                Page::Appearance => self.appearance(ui),
                Page::Advanced => self.advanced(ui, host),
            });
            ui.add_space(6.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if primary_button(ui, &pal, "Save").clicked() {
                    outcome = Outcome::Saved;
                }
                if ui.button("Cancel").clicked() {
                    outcome = Outcome::Cancelled;
                }
            });
        });
        if let Some(total) = self.confirm_reset {
            let confirm = Modal::new(Id::new("settings-reset")).show(ctx, |ui| {
                ui.set_width(380.0);
                ui.heading("Reset Metadata");
                ui.add_space(6.0);
                ui.label(format!(
                    "이 작업은 BACKPACK 내 모든 메타데이터 JSON 파일 {total}개를 삭제합니다.\n\n\
                     태그, 별점, 노트, 즐겨찾기가 모두 초기화됩니다.\n\n계속하시겠습니까?"
                ));
                ui.add_space(8.0);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("Cancel").clicked() {
                        self.confirm_reset = None;
                    }
                    if ui.button(RichText::new("Yes").color(host.palette.danger)).clicked() {
                        self.confirm_reset = None;
                        outcome = Outcome::ResetMetadata;
                    }
                });
            });
            if confirm.should_close() {
                self.confirm_reset = None;
            }
        } else if modal.should_close() && matches!(outcome, Outcome::Open) {
            outcome = Outcome::Cancelled;
        }
        outcome
    }

    fn general(&mut self, ui: &mut Ui) {
        group(ui, "Storage Drive", |ui| {
            ui.horizontal(|ui| {
                ui.label("BACKPACK drive:");
                let current = self
                    .drives
                    .iter()
                    .find(|d| d.letter == self.drive)
                    .map(DriveInfo::display_name)
                    .unwrap_or_else(|| if self.drive.is_empty() { "—".into() } else { format!("{}:", self.drive) });
                egui::ComboBox::from_id_salt("settings-drive")
                    .selected_text(current)
                    .width(ui.available_width())
                    .show_ui(ui, |ui| {
                        for d in &self.drives {
                            ui.selectable_value(&mut self.drive, d.letter.clone(), d.display_name());
                        }
                    });
            });
        });
        group(ui, "Integrations", |ui| {
            ui.checkbox(&mut self.quixel, "Enable Quixel / Megascans folder")
                .on_hover_text("Creates BACKPACK/Quixel/Downloaded/ on disk and shows it in the folder tree.");
        });
        group(ui, "Layout", |ui| {
            ui.checkbox(&mut self.keep_panels, "Keep panels after close").on_hover_text(
                "Remember the panel arrangement and restore it next launch.\n\
                 When off, the app opens with the default layout each time.",
            );
        });
    }

    fn project(&mut self, ui: &mut Ui, host: &Host) {
        let weak = host.palette.weak;
        group(ui, "Active Project", |ui| {
            let root = &host.settings.project_root;
            let text = if root.is_empty() { "(none — use Open / New in the Project panel)" } else { root };
            ui.label(RichText::new(text).monospace().color(weak));
        });
        group(ui, "New-Project Folder Template", |ui| {
            ui.label(
                RichText::new(
                    "One folder per line. Use “/” to nest, e.g. 01_Assets/Textures.\n\
                     These folders are created on disk when you make a New Project.",
                )
                .small()
                .color(weak),
            );
            ui.add(
                egui::TextEdit::multiline(&mut self.template)
                    .font(egui::TextStyle::Monospace)
                    .desired_rows(8)
                    .desired_width(f32::INFINITY),
            );
            if ui.button("Reset to default").clicked() {
                self.template = DEFAULT_PROJECT_TEMPLATE.join("\n");
            }
        });
    }

    fn appearance(&mut self, ui: &mut Ui) {
        group(ui, "Theme Colors", |ui| {
            egui::Grid::new("settings-colors").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
                for (label, c) in [
                    ("Primary:", &mut self.primary),
                    ("Secondary:", &mut self.secondary),
                    ("Background:", &mut self.background),
                ] {
                    ui.label(label);
                    egui::color_picker::color_edit_button_srgba(ui, c, egui::color_picker::Alpha::Opaque);
                    ui.end_row();
                }
            });
        });
        group(ui, "Font", |ui| {
            egui::Grid::new("settings-font").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
                ui.label("Family:");
                egui::ComboBox::from_id_salt("settings-font-family").selected_text(&self.font_family).show_ui(
                    ui,
                    |ui| {
                        for f in FONT_FAMILIES {
                            ui.selectable_value(&mut self.font_family, f.to_string(), *f);
                        }
                    },
                );
                ui.end_row();
                ui.label("Size:");
                ui.add(egui::DragValue::new(&mut self.font_size).range(8..=16));
                ui.end_row();
            });
        });
    }

    fn advanced(&mut self, ui: &mut Ui, host: &Host) {
        group(ui, "Data", |ui| {
            ui.label("Delete all .json metadata (tags, ratings, notes, favorites).");
            let can = host.root.is_some() && !host.job_running();
            if ui
                .add_enabled(can, egui::Button::new("Reset Metadata…"))
                .on_hover_text("Delete all .json metadata files in BACKPACK/JSON/")
                .clicked()
                && let Some(root) = &host.root
            {
                self.confirm_reset = Some(meta::count_metadata_files(root));
            }
        });
        group(ui, "Developer", |ui| {
            ui.checkbox(&mut self.debug, "Debug mode")
                .on_hover_text("Enable verbose logging to console and ~/.moseng_backpack/debug.log");
        });
    }
}
