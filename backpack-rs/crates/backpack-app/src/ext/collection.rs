//! Collection: a tray for gathering assets from any folder.
//!
//! It is session-scoped (not persisted) and has no file operations —
//! removing only ever affects the tray, never the disk. The tray lives in
//! the host, so every Collection panel shows the same items; each keeps its
//! own selection. "Add selection" takes the selection of the Explorers wired
//! into it (`collect` port), else the most recent selection anywhere.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use egui::{RichText, Ui, vec2};

use crate::extension::{Extension, Slot};
use crate::host::{Host, Owned};
use crate::icons::Icon;
use crate::theme;
use crate::util;
use crate::widgets::{Kind, button, empty_state, thumb_card};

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
            let text = if n == 0 { "Empty".to_string() } else { util::plural(n, "item", "items") };
            ui.label(RichText::new(text).font(theme::mono(11.0)).color(pal.muted));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                let clear = ui.add_enabled_ui(n > 0, |ui| button(ui, &pal, Kind::Ghost, None, "Clear")).inner;
                if clear.clicked() {
                    host.tray.clear();
                    self.selected.clear();
                }
                let remove = ui
                    .add_enabled_ui(!self.selected.is_empty(), |ui| button(ui, &pal, Kind::Ghost, None, "Remove"))
                    .inner
                    .on_hover_text("Take the selected items out of the collection (files are not touched)");
                if remove.clicked() {
                    host.tray.retain(|c| !self.selected.contains(c.path()));
                    self.selected.clear();
                }
                let add = ui
                    .add_enabled_ui(host.can_collect_for(me), |ui| {
                        button(ui, &pal, Kind::Outline, Some(Icon::Plus), "Add selection")
                    })
                    .inner
                    .on_hover_text("Add the items selected in the Explorer");
                if add.clicked() {
                    host.collect_for(me);
                }
            });
        });
        ui.add_space(4.0);

        if host.tray.is_empty() {
            empty_state(
                ui,
                &pal,
                Icon::Inbox,
                "Your collection is empty",
                "Select assets in an Explorer, then “Add selection” — or right-click an item → Add to Collection.",
            );
            return;
        }

        let card = vec2(132.0, 164.0);
        let cols = (ui.available_width() / card.x).floor().max(1.0) as usize;
        let rows = host.tray.len().div_ceil(cols);
        ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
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
