//! Filter: tag chips (AND, with a virtual "Favorites" tag), resolution
//! chips and a "complete PBR sets only" switch. Each instance has its own
//! state and filters the Explorers it is wired into; its chips list what the
//! (first) of those Explorers contains.

use std::collections::HashMap;

use backpack_core::filter::FAVORITES_TAG;
use backpack_core::resolution::{RESOLUTION_ORDER, detect_resolution_tag};
use egui::{RichText, Ui};

use crate::event::Event;
use crate::extension::{Extension, Slot};
use crate::host::Host;
use crate::theme;
use crate::widgets::{filter_row, section_title};
use crate::wiring::Port;

#[derive(Default)]
pub struct Filter {
    tags: Vec<(String, usize)>,
    favorites: usize,
    resolutions: Vec<(String, usize)>,
    incomplete: usize,
    /// Tag awaiting delete confirmation.
    confirm_delete: Option<String>,
    /// Tag list order: by name instead of by count.
    sort_az: bool,
    search: String,
}

/// Hover card for a tag chip: its head image (if one was set) and usage.
fn tag_tooltip(ui: &mut Ui, host: &mut Host, tag: &str, count: usize) {
    ui.label(RichText::new(tag).strong());
    ui.label(RichText::new(crate::util::plural(count, "item", "items")).color(host.palette.weak));
    let head = host.tags.get(tag).filter(|i| !i.head_path.is_empty()).cloned();
    let (Some(info), Some(root)) = (head, host.root.clone()) else {
        ui.label(
            RichText::new("No tag head — in the Inspector, right-click a tag → Set as tag head.")
                .small()
                .color(host.palette.weak),
        );
        return;
    };
    let source = root.join(&info.head_path);
    let cache = (!info.head_preview.is_empty()).then(|| root.join(&info.head_preview));
    let (rect, _) = ui.allocate_exact_size(egui::vec2(160.0, 160.0), egui::Sense::hover());
    ui.painter().rect_filled(rect, 4.0, host.palette.thumb_bg);
    match host.thumbs.get(&source, cache.as_deref(), crate::thumbs::GRID_PX) {
        crate::thumbs::Thumb::Ready(id, size) => {
            let r = crate::util::fit_rect(size, rect.shrink(3.0));
            ui.painter().image(
                id,
                r,
                egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                egui::Color32::WHITE,
            );
        }
        _ => {
            ui.painter().text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                "…",
                egui::FontId::proportional(16.0),
                host.palette.weak,
            );
        }
    }
    ui.label(RichText::new(backpack_core::pyfs::file_name(&source)).small().color(host.palette.weak));
}

/// The Explorer whose content this Filter's chips describe.
fn fed_explorer(host: &Host, me: &str) -> Option<String> {
    host.targets_of(me, Port::Filter).into_iter().find(|e| host.pane(e).is_some())
}

impl Filter {
    fn recompute(&mut self, host: &Host, me: &str) {
        let mut tags: HashMap<&str, usize> = HashMap::new();
        let mut res: HashMap<String, usize> = HashMap::new();
        self.favorites = 0;
        self.incomplete = 0;
        let empty = crate::host::Pane::default();
        let exp = fed_explorer(host, me);
        let pane = exp.as_deref().and_then(|e| host.pane(e)).unwrap_or(&empty);
        for m in &pane.materials {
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
        for a in &pane.assets {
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
        // Largest first, as Python's `_RES_ORDER` (8K, 4K, 2K, 1K).
        resolutions.sort_by_key(|(r, _)| std::cmp::Reverse(RESOLUTION_ORDER.iter().position(|o| o == r)));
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
    fn kind(&self) -> &'static str {
        "filter"
    }

    fn title(&self, host: &Host, me: &str) -> String {
        let n = host.filter_state(me).map_or(0, |f| f.tags.len() + f.resolutions.len() + f.complete_only as usize);
        if n > 0 { format!("Filter ({n})") } else { "Filter".into() }
    }

    fn default_slot(&self) -> Slot {
        Slot::LeftBottom
    }

    fn on_event(&mut self, event: &Event, host: &mut Host, me: &str) {
        let refresh = match event {
            Event::ScanFinished(e) => fed_explorer(host, me).as_ref() == Some(e),
            Event::MetadataEdited(_) | Event::LibraryLoaded | Event::TagsChanged | Event::WiringChanged => true,
            _ => false,
        };
        if refresh {
            self.recompute(host, me);
        }
    }

    fn ui(&mut self, ui: &mut Ui, host: &mut Host, me: &str) {
        let pal = host.palette;
        let Some(mut state) = host.filter_state(me).cloned() else { return };
        let mut changed = false;
        if fed_explorer(host, me).is_none() {
            ui.label(
                RichText::new("Not wired to an Explorer — press Tab and connect this Filter to one.")
                    .small()
                    .color(pal.weak),
            );
            ui.add_space(4.0);
        }

        // ── RESOLUTION ──
        ui.add_space(4.0);
        section_title(ui, &pal, "Resolution");
        ui.add_space(2.0);
        for (r, n) in &self.resolutions {
            if filter_row(ui, &pal, &format!("{r}  {n}"), None, state.resolutions.contains(r)).clicked() {
                toggle(&mut state.resolutions, r);
                changed = true;
            }
        }
        if self.resolutions.is_empty() {
            ui.label(RichText::new("No resolution tags in file names.").size(10.5).color(pal.text_low));
        }
        ui.add_space(2.0);
        changed |= ui
            .checkbox(&mut state.complete_only, RichText::new("Complete sets only").size(11.0).color(pal.text_low))
            .on_hover_text(format!(
                "Hide material folders missing albedo, normal or roughness ({} incomplete here)",
                self.incomplete
            ))
            .changed();

        // ── TAGS ──
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            section_title(ui, &pal, "Tags");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let label = if self.sort_az { "A–Z" } else { "Top" };
                let sort = egui::Button::new(RichText::new(label).font(theme::bold(9.0)).color(pal.text_low))
                    .fill(egui::Color32::TRANSPARENT)
                    .stroke(egui::Stroke::new(1.0, pal.border))
                    .corner_radius(4);
                if ui.add(sort).on_hover_text("Sort tags by count or name").clicked() {
                    self.sort_az = !self.sort_az;
                }
            });
        });
        ui.add(egui::TextEdit::singleline(&mut self.search).hint_text("Filter tags…").desired_width(f32::INFINITY));
        let n_active = state.tags.len() + state.resolutions.len() + usize::from(state.complete_only);
        if n_active > 0 {
            ui.horizontal(|ui| {
                let text = format!("{n_active} filter{} active", if n_active > 1 { "s" } else { "" });
                ui.label(RichText::new(text).font(theme::bold(10.0)).color(pal.text_mid));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let clear = egui::Button::new(RichText::new("Clear").font(theme::bold(10.0)).color(pal.accent))
                        .frame(false);
                    if ui.add(clear).clicked() {
                        state = Default::default();
                        changed = true;
                    }
                });
            });
        }
        ui.add_space(2.0);
        let q = self.search.trim().to_lowercase();
        let wanted = |t: &str| q.is_empty() || t.to_lowercase().contains(&q);
        // Python lists the virtual "Favorites" tag only when something is a favorite.
        let favorites_on = state.tags.iter().any(|t| t == FAVORITES_TAG);
        if (self.favorites > 0 || favorites_on) && wanted(FAVORITES_TAG) {
            let r = filter_row(ui, &pal, &format!("★ Favorites  {}", self.favorites), Some(pal.gold), favorites_on);
            if r.clicked() {
                toggle(&mut state.tags, FAVORITES_TAG);
                changed = true;
            }
        }
        let mut rows: Vec<&(String, usize)> = self.tags.iter().filter(|(t, _)| wanted(t)).collect();
        if self.sort_az {
            rows.sort_by_key(|(t, _)| t.to_lowercase());
        }
        for (tag, n) in rows {
            let active = state.tags.contains(tag);
            let color = host.tag_color(tag);
            let r = filter_row(ui, &pal, &format!("{tag}  {n}"), Some(color), active);
            if r.clicked() {
                toggle(&mut state.tags, tag);
                changed = true;
            }
            r.context_menu(|ui| {
                if ui.button(format!("Delete tag “{tag}”…")).clicked() {
                    self.confirm_delete = Some(tag.clone());
                    ui.close();
                }
            });
            r.on_hover_ui(|ui| tag_tooltip(ui, host, tag, *n));
        }
        // Active tags not present in this folder stay removable.
        for tag in state.tags.clone() {
            if tag != FAVORITES_TAG && !self.tags.iter().any(|(t, _)| *t == tag) {
                let color = host.tag_color(&tag);
                if filter_row(ui, &pal, &format!("{tag}  0"), Some(color), true).clicked() {
                    toggle(&mut state.tags, &tag);
                    changed = true;
                }
            }
        }
        if self.tags.is_empty() {
            ui.label(
                RichText::new("No tags in this folder yet — add them in the Inspector.").size(10.5).color(pal.text_low),
            );
        } else if !q.is_empty() && !self.tags.iter().any(|(t, _)| wanted(t)) {
            ui.label(RichText::new("No tags match your filter.").size(10.5).color(pal.text_low));
        }

        if changed {
            if let Some(f) = host.filter_state_mut(me) {
                *f = state;
            }
            host.apply_filter(me);
        }

        if let Some(tag) = self.confirm_delete.clone() {
            let modal = egui::Modal::new(egui::Id::new(("delete-tag", me))).show(ui.ctx(), |ui| {
                ui.set_width(380.0);
                ui.label(RichText::new("Delete tag").strong());
                ui.add_space(4.0);
                ui.label(format!(
                    "Remove “{tag}” from every item in the open folders and from the tag list?\n\nThis cannot be undone."
                ));
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button(RichText::new("Delete").color(pal.danger)).clicked() {
                        host.delete_tag(&tag);
                        self.confirm_delete = None;
                    }
                    if ui.button("Cancel").clicked() {
                        self.confirm_delete = None;
                    }
                });
            });
            if modal.should_close() {
                self.confirm_delete = None;
            }
        }
    }
}
