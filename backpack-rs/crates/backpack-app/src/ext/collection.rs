//! Collection: a tray for gathering assets from any folder.
//!
//! Like the Python panel it is session-scoped (not persisted) and has no
//! file operations — removing only ever affects the tray, never the disk.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use backpack_core::scanner::{ScannedAsset, ScannedMaterial};
use egui::{RichText, Ui, vec2};

use crate::event::Event;
use crate::extension::{Extension, Slot};
use crate::host::{Host, Item};
use crate::util;
use crate::widgets::thumb_card;

#[derive(Clone)]
enum Collected {
    Material(ScannedMaterial),
    Asset(ScannedAsset),
}

impl Collected {
    fn path(&self) -> &Path {
        match self {
            Collected::Material(m) => &m.path,
            Collected::Asset(a) => &a.path,
        }
    }

    fn is_material(&self) -> bool {
        matches!(self, Collected::Material(_))
    }

    fn title(&self) -> &str {
        match self {
            Collected::Material(m) => &m.name,
            Collected::Asset(a) => &a.filename,
        }
    }

    fn subtitle(&self) -> String {
        match self {
            Collected::Material(m) => util::plural(m.maps.len(), "map", "maps"),
            Collected::Asset(a) => a.asset_type.clone(),
        }
    }

    /// (thumbnail source, known preview cache)
    fn thumb(&self) -> (Option<&Path>, Option<&Path>) {
        match self {
            Collected::Material(m) => (m.preview_path.as_deref(), m.preview_cache.as_deref()),
            Collected::Asset(a) => (Some(&a.path), a.preview_cache.as_deref()),
        }
    }
}

#[derive(Default)]
pub struct Collection {
    items: Vec<Collected>,
    selected: HashSet<PathBuf>,
}

impl Collection {
    /// Add the Explorer selection (duplicates are skipped).
    fn add_selection(&mut self, host: &mut Host) {
        let mut added = 0;
        for p in host.selection().to_vec() {
            let item = match host.item(&p) {
                Some(Item::Material(m)) => Collected::Material(m.clone()),
                Some(Item::Asset(a)) => Collected::Asset(a.clone()),
                None => continue,
            };
            let dup = self.items.iter().any(|c| c.is_material() == item.is_material() && c.path() == item.path());
            if !dup {
                self.items.push(item);
                added += 1;
            }
        }
        if added > 0 {
            host.status = format!("Added {} to the collection", util::plural(added, "item", "items"));
        }
    }
}

impl Extension for Collection {
    fn id(&self) -> &'static str {
        "collection"
    }

    fn title(&self, _host: &Host) -> String {
        if self.items.is_empty() { "Collection".into() } else { format!("Collection ({})", self.items.len()) }
    }

    fn default_slot(&self) -> Slot {
        Slot::Bottom
    }

    fn on_event(&mut self, event: &Event, host: &mut Host) {
        if *event == Event::CollectSelection {
            self.add_selection(host);
        }
    }

    fn ui(&mut self, ui: &mut Ui, host: &mut Host) {
        let pal = host.palette;
        ui.horizontal(|ui| {
            let n = self.items.len();
            ui.label(if n == 0 { "Empty".to_string() } else { util::plural(n, "item", "items") });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add_enabled(n > 0, egui::Button::new("Clear")).clicked() {
                    self.items.clear();
                    self.selected.clear();
                }
                if ui
                    .add_enabled(!self.selected.is_empty(), egui::Button::new("Remove"))
                    .on_hover_text("Remove the items selected in the collection")
                    .clicked()
                {
                    self.items.retain(|c| !self.selected.contains(c.path()));
                    self.selected.clear();
                }
                if ui
                    .add_enabled(!host.selection().is_empty(), egui::Button::new("Add Selection"))
                    .on_hover_text("Add the items selected in the Explorer")
                    .clicked()
                {
                    self.add_selection(host);
                }
            });
        });
        ui.separator();

        if self.items.is_empty() {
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
        let rows = self.items.len().div_ceil(cols);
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
                        for item in self.items.iter().skip(row * cols).take(cols) {
                            let (src, cache) = item.thumb();
                            let selected = self.selected.contains(item.path());
                            let r = thumb_card(
                                ui,
                                &mut host.thumbs,
                                &pal,
                                item.path(),
                                src,
                                cache,
                                item.title(),
                                &item.subtitle(),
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
