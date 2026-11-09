//! Filter: tag chips (AND, with a virtual "Favorites" tag), resolution
//! chips and a "complete PBR sets only" switch over the open folder.

use std::collections::HashMap;

use backpack_core::filter::FAVORITES_TAG;
use backpack_core::resolution::{RESOLUTION_ORDER, detect_resolution_tag};
use egui::{RichText, Ui};

use crate::event::Event;
use crate::extension::{Extension, Slot};
use crate::host::Host;
use crate::widgets::chip;

#[derive(Default)]
pub struct Filter {
    tags: Vec<(String, usize)>,
    favorites: usize,
    resolutions: Vec<(String, usize)>,
    incomplete: usize,
}

impl Filter {
    fn recompute(&mut self, host: &Host) {
        let mut tags: HashMap<&str, usize> = HashMap::new();
        let mut res: HashMap<String, usize> = HashMap::new();
        self.favorites = 0;
        self.incomplete = 0;
        for m in &host.materials {
            for t in &m.meta.tags {
                *tags.entry(t).or_default() += 1;
            }
            self.favorites += m.meta.favorite as usize;
            self.incomplete += !m.is_complete as usize;
            let mut seen: Vec<String> = m.maps.iter().filter_map(|a| detect_resolution_tag(&a.filename)).collect();
            seen.sort();
            seen.dedup();
            for r in seen {
                *res.entry(r).or_default() += 1;
            }
        }
        for a in &host.assets {
            for t in &a.meta.tags {
                *tags.entry(t).or_default() += 1;
            }
            self.favorites += a.meta.favorite as usize;
            if let Some(r) = detect_resolution_tag(&a.filename) {
                *res.entry(r).or_default() += 1;
            }
        }
        let mut tags: Vec<(String, usize)> = tags.into_iter().map(|(t, n)| (t.to_string(), n)).collect();
        tags.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.to_lowercase().cmp(&b.0.to_lowercase())));
        self.tags = tags;
        let mut resolutions: Vec<(String, usize)> = res.into_iter().collect();
        resolutions.sort_by_key(|(r, _)| RESOLUTION_ORDER.iter().position(|o| o == r).unwrap_or(usize::MAX));
        self.resolutions = resolutions;
    }
}

fn toggle(list: &mut Vec<String>, value: &str) {
    match list.iter().position(|v| v == value) {
        Some(i) => {
            list.remove(i);
        }
        None => list.push(value.to_string()),
    }
}

impl Extension for Filter {
    fn id(&self) -> &'static str {
        "filter"
    }

    fn title(&self, host: &Host) -> String {
        let n = host.filter.tags.len() + host.filter.resolutions.len() + host.filter.complete_only as usize;
        if n > 0 { format!("Filter ({n})") } else { "Filter".into() }
    }

    fn default_slot(&self) -> Slot {
        Slot::LeftBottom
    }

    fn on_event(&mut self, event: &Event, host: &mut Host) {
        if matches!(event, Event::ScanFinished | Event::MetadataEdited(_) | Event::LibraryLoaded) {
            self.recompute(host);
        }
    }

    fn ui(&mut self, ui: &mut Ui, host: &mut Host) {
        let pal = host.palette;
        let mut changed = false;
        ui.horizontal(|ui| {
            ui.label(RichText::new("Tags").strong());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if !host.filter.is_empty() && ui.small_button("Clear all").clicked() {
                    host.filter = Default::default();
                    changed = true;
                }
            });
        });
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(5.0, 5.0);
            let active = host.filter.tags.iter().any(|t| t == FAVORITES_TAG);
            if chip(ui, &format!("★ Favorites  {}", self.favorites), pal.gold, active, pal.text).clicked() {
                toggle(&mut host.filter.tags, FAVORITES_TAG);
                changed = true;
            }
            for (tag, n) in &self.tags {
                let active = host.filter.tags.contains(tag);
                let color = host.tag_color(tag);
                if chip(ui, &format!("{tag}  {n}"), color, active, pal.text).clicked() {
                    toggle(&mut host.filter.tags, tag);
                    changed = true;
                }
            }
            // Active tags not present in this folder stay removable.
            for tag in host.filter.tags.clone() {
                if tag != FAVORITES_TAG && !self.tags.iter().any(|(t, _)| *t == tag) {
                    let color = host.tag_color(&tag);
                    if chip(ui, &format!("{tag}  0"), color, true, pal.text).clicked() {
                        toggle(&mut host.filter.tags, &tag);
                        changed = true;
                    }
                }
            }
        });
        if self.tags.is_empty() {
            ui.label(RichText::new("No tags in this folder yet — add them in the Inspector.").color(pal.weak).small());
        }

        ui.add_space(8.0);
        ui.label(RichText::new("Resolution").strong());
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(5.0, 5.0);
            for (r, n) in &self.resolutions {
                let active = host.filter.resolutions.contains(r);
                if chip(ui, &format!("{r}  {n}"), pal.accent, active, pal.text).clicked() {
                    toggle(&mut host.filter.resolutions, r);
                    changed = true;
                }
            }
            if self.resolutions.is_empty() {
                ui.label(RichText::new("No resolution tags in file names.").color(pal.weak).small());
            }
        });

        ui.add_space(8.0);
        ui.label(RichText::new("PBR sets").strong());
        let label = format!("Complete sets only ({} incomplete)", self.incomplete);
        changed |= ui
            .checkbox(&mut host.filter.complete_only, label)
            .on_hover_text("Hide material folders missing albedo, normal or roughness")
            .changed();

        if changed {
            host.apply_view();
        }
    }
}
