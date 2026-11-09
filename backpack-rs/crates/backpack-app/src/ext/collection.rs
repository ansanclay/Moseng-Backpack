//! Collection: a tray for gathering assets from any folder.
//!
//! Like the Python panel it is session-scoped (not persisted) and has no
//! file operations — removing only ever affects the tray, never the disk.
//! The tray lives in the host, so every Collection panel shows the same
//! items; each keeps its own selection. "Add Selection" takes the selection
//! of the Explorers wired into it (`collect` port), else the most recent
//! selection anywhere.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use egui::{RichText, Ui, vec2};

use crate::extension::{Extension, Slot};
use crate::host::{Host, Owned};
use crate::util;
use crate::widgets::thumb_card;

fn title_of(item: &Owned) -> &str {
    match item {
        Owned::Material(m) => &m.name,
        Owned::Asset(a) => &a.filename,
    }
}

fn subtitle_of(item: &Owned) -> String {
    match item {
        Owned::Material(m) => util::plural(m.maps.len(), "map", "maps"),
        Owned::Asset(a) => a.asset_type.clone(),
    }
}

/// (thumbnail source, known preview cache)
fn thumb_of(item: &Owned) -> (Option<&Path>, Option<&Path>) {
    match item {
        Owned::Material(m) => (m.preview_path.as_deref(), m.preview_cache.as_deref()),
        Owned::Asset(a) => (Some(&a.path), a.preview_cache.as_deref()),
    }
}

#[derive(Default)]
pub struct Collection {
    selected: HashSet<PathBuf>,
}

impl Extension for Collection {
    fn kind(&self) -> &'static str {
        "collection"
    }

    fn title(&self, host: &Host, _me: &str) -> String {
        if host.tray.is_empty() { "Collection".into() } else { format!("Collection ({})", host.tray.len()) }
    }

    fn default_slot(&self) -> Slot {
        Slot::Bottom
    }

    fn ui(&mut self, ui: &mut Ui, host: &mut Host, me: &str) {
        let pal = host.palette;
        self.selected.retain(|p| host.tray.iter().any(|c| c.path() == p));
        ui.horizontal(|ui| {
            let n = host.tray.len();
            ui.label(if n == 0 { "Empty".to_string() } else { util::plural(n, "item", "items") });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add_enabled(n > 0, egui::Button::new("Clear")).clicked() {
                    host.tray.clear();
                    self.selected.clear();
                }
                if ui
                    .add_enabled(!self.selected.is_empty(), egui::Button::new("Remove"))
                    .on_hover_text("Remove the items selected in the collection")
                    .clicked()
                {
                    host.tray.retain(|c| !self.selected.contains(c.path()));
                    self.selected.clear();
                }
                if ui
                    .add_enabled(host.can_collect_for(me), egui::Button::new("Add Selection"))
                    .on_hover_text("Add the items selected in the Explorer")
                    .clicked()
                {
                    host.collect_for(me);
                }
            });
        });
        ui.separator();

        if host.tray.is_empty() {
            ui.centered_and_justified(|ui| {
                ui.label(
                    RichText::new(
                        "Your collection is empty.\n\nSelect assets in the Explorer, then click “Add Selection”\n\
                         (or right-click → Add to Collection).",
                    )
                    .color(pal.weak),
                );
            });
            return;
        }

        let gap = 8.0;
        let card = vec2(120.0, 120.0 + 34.0);
        let cols = ((ui.available_width() + gap) / (card.x + gap)).floor().max(1.0) as usize;
        let rows = host.tray.len().div_ceil(cols);
        ui.spacing_mut().item_spacing = vec2(gap, gap);
        let mods = ui.input(|i| i.modifiers);
        let mut clicked: Option<PathBuf> = None;
        let mut opened: Option<PathBuf> = None;
        egui::ScrollArea::vertical().auto_shrink([false, false]).id_salt("collection-grid").show_rows(
            ui,
            card.y,
            rows,
            |ui, range| {
                for row in range {
                    ui.horizontal(|ui| {
                        for item in host.tray.iter().skip(row * cols).take(cols) {
                            let (src, cache) = thumb_of(item);
                            let selected = self.selected.contains(item.path());
                            let r = thumb_card(
                                ui,
                                &mut host.thumbs,
                                &pal,
                                item.path(),
                                src,
                                cache,
                                title_of(item),
                                &subtitle_of(item),
                                selected,
                                card,
                            );
                            if r.clicked() {
                                clicked = Some(item.path().to_path_buf());
                            }
                            if r.double_clicked() {
                                opened = Some(item.path().to_path_buf());
                            }
                            r.on_hover_text_at_pointer(item.path().display().to_string());
                        }
                    });
                }
            },
        );
        if let Some(p) = clicked {
            if mods.command {
                if !self.selected.remove(&p) {
                    self.selected.insert(p);
                }
            } else {
                self.selected = HashSet::from([p]);
            }
        }
        if let Some(p) = opened {
            util::open_path(&p);
        }
    }
}
