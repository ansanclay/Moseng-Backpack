//! Filter: resolution, PBR-set and tag filters (tags AND together, with a
//! virtual "Favorites" tag). Each instance has its own state and filters
//! the Explorers it is wired into; its lists describe what the (first) of
//! those Explorers contains. Wired into the first Explorer while it shows
//! the Project Browser (Project mode), it filters that instead: by when,
//! department and user (`host.pipe.filter`).

use std::collections::HashMap;

use backpack_core::filter::FAVORITES_TAG;
use backpack_core::pipeline::filter::choices;
use backpack_core::resolution::{RESOLUTION_ORDER, detect_resolution_tag};
use egui::collapsing_header::CollapsingState;
use egui::{Id, RichText, Ui};

use crate::event::Event;
use crate::extension::{Extension, Slot};
use crate::host::{Host, Mode, PRIMARY};
use crate::icons::Icon;
use crate::theme;
use crate::widgets::{
    Kind, Row, Seg, button, card_image, divider, list_row, menu, menu_item, modal, modal_title, radio_row,
    search_field, section, segmented,
};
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
    /// The count the active-filters bar shows (kept while it slides shut).
    active_shown: usize,
}

/// Hover card for a tag: its head image (if one was set) and usage.
fn tag_tooltip(ui: &mut Ui, host: &mut Host, tag: &str, count: usize) {
    let pal = host.palette;
    ui.label(RichText::new(tag).font(theme::medium(13.0)).color(pal.text));
    ui.label(RichText::new(crate::util::plural(count, "item", "items")).size(11.5).color(pal.muted));
    let head = host.tags.get(tag).filter(|i| !i.head_path.is_empty()).cloned();
    let (Some(info), Some(root)) = (head, host.root.clone()) else {
        ui.label(
            RichText::new("No tag head — in the Inspector, right-click a tag → Set as tag head.")
                .size(11.5)
                .color(pal.muted),
        );
        return;
    };
    let source = root.join(&info.head_path);
    let cache = (!info.head_preview.is_empty()).then(|| root.join(&info.head_preview));
    let (rect, _) = ui.allocate_exact_size(egui::vec2(168.0, 168.0), egui::Sense::hover());
    card_image(
        ui.painter(),
        &pal,
        &mut host.thumbs,
        rect,
        egui::CornerRadius::same(7),
        Some(&source),
        cache.as_deref(),
        "",
    );
    ui.label(RichText::new(backpack_core::pyfs::file_name(&source)).font(theme::mono(10.5)).color(pal.muted));
}

/// The Explorer whose content this Filter's lists describe.
fn fed_explorer(host: &Host, me: &str) -> Option<String> {
    host.targets_of(me, Port::Filter).into_iter().find(|e| host.pane(e).is_some())
}

impl Filter {
    /// Project mode: what the Project Browser shows.
    fn pipeline_ui(&mut self, ui: &mut Ui, host: &mut Host, me: &str) {
        let pal = host.palette;
        let Some(scan) = host.pipe.scan.clone() else {
            ui.label(RichText::new("No project open.").size(11.5).color(pal.muted));
            return;
        };
        let (users, departments) = choices(&scan);
        let mut f = host.pipe.filter.clone();
        ui.spacing_mut().item_spacing.y = 0.0;
        let n_active = f.active();
        if n_active > 0 {
            self.active_shown = n_active;
        }
        let mut bar = CollapsingState::load_with_default_open(ui.ctx(), ui.id().with("pipe-active-bar"), false);
        bar.set_open(n_active > 0);
        bar.show_body_unindented(ui, |ui| {
            ui.horizontal(|ui| {
                ui.add_space(8.0);
                let n = self.active_shown;
                let text = format!("{n} filter{} active", if n > 1 { "s" } else { "" });
                ui.label(RichText::new(text).font(theme::medium(12.0)).color(pal.text_2));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if button(ui, &pal, Kind::Ghost, Some(Icon::X), "Clear").clicked() {
                        f = Default::default();
                    }
                });
            });
            divider(ui, &pal);
        });

        section(ui, &pal, (me, "pipe-when"), Icon::Clock, "Changed", None, true, |ui| {
            for (days, label) in
                [(None, "Any time"), (Some(1), "Last 24 hours"), (Some(7), "Last 7 days"), (Some(30), "Last 30 days")]
            {
                if radio_row(ui, &pal, ("when", label), label, None, f.within_days == days).clicked() {
                    f.within_days = days;
                }
            }
            ui.add_space(4.0);
        });
        divider(ui, &pal);

        for (salt, icon, title, list, picked, none) in [
            (
                "pipe-dept",
                Icon::Layers,
                "Department",
                &departments,
                &mut f.departments,
                "None yet: name a scene's folder after a department (Pipeline settings).",
            ),
            ("pipe-user", Icon::Info, "User", &users, &mut f.users, "No versions with a recorded user yet."),
        ] {
            section(ui, &pal, (me, salt), icon, title, Some(list.len()), true, |ui| {
                for (name, n) in list {
                    let on = picked.contains(name);
                    let count = n.to_string();
                    let row = Row {
                        label: name,
                        trailing: Some(&count),
                        selected: on,
                        check: Some(on),
                        indent: 22.0,
                        ..Default::default()
                    };
                    if list_row(ui, &pal, (salt, name), row).clicked() && !picked.remove(name) {
                        picked.insert(name.clone());
                    }
                }
                if list.is_empty() {
                    ui.horizontal(|ui| {
                        ui.add_space(22.0);
                        ui.add(egui::Label::new(RichText::new(none).size(11.5).color(pal.muted)).wrap());
                    });
                }
                ui.add_space(4.0);
            });
            divider(ui, &pal);
        }
        ui.add_space(6.0);
        ui.label(
            RichText::new("Department and user filter scene versions; the time also filters caches and renders.")
                .size(11.5)
                .color(pal.muted),
        );
        if f != host.pipe.filter {
            host.pipe.filter = f;
        }
    }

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
        // Largest first (8K, 4K, 2K, 1K, …).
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
        if host.mode == Mode::Project && !host.project_files && fed_explorer(host, me).as_deref() == Some(PRIMARY) {
            self.pipeline_ui(ui, host, me);
            return;
        }
        let Some(mut state) = host.filter_state(me).cloned() else { return };
        let mut changed = false;
        ui.spacing_mut().item_spacing.y = 0.0;
        if fed_explorer(host, me).is_none() {
            ui.label(
                RichText::new("Not wired to an Explorer — press Tab and connect this Filter to one.")
                    .size(11.5)
                    .color(pal.muted),
            );
            ui.add_space(6.0);
        }
        // What is filtering, with a way out: slides open while anything is.
        let n_active = state.tags.len() + state.resolutions.len() + usize::from(state.complete_only);
        if n_active > 0 {
            self.active_shown = n_active;
        }
        let mut bar = CollapsingState::load_with_default_open(ui.ctx(), ui.id().with("active-bar"), false);
        bar.set_open(n_active > 0);
        bar.show_body_unindented(ui, |ui| {
            ui.horizontal(|ui| {
                ui.add_space(8.0);
                let n = self.active_shown;
                let text = format!("{n} filter{} active", if n > 1 { "s" } else { "" });
                ui.label(RichText::new(text).font(theme::medium(12.0)).color(pal.text_2));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if button(ui, &pal, Kind::Ghost, Some(Icon::X), "Clear").clicked() {
                        state = Default::default();
                        changed = true;
                    }
                });
            });
            divider(ui, &pal);
        });

        section(ui, &pal, (me, "res"), Icon::Frame, "Resolution", Some(self.resolutions.len()), true, |ui| {
            for (r, n) in &self.resolutions {
                let on = state.resolutions.contains(r);
                let count = n.to_string();
                let row = Row {
                    label: r,
                    trailing: Some(&count),
                    selected: on,
                    check: Some(on),
                    indent: 22.0,
                    ..Default::default()
                };
                if list_row(ui, &pal, ("res", r), row).clicked() {
                    toggle(&mut state.resolutions, r);
                    changed = true;
                }
            }
            if self.resolutions.is_empty() {
                ui.label(RichText::new("       No resolution tags in file names.").size(11.5).color(pal.muted));
            }
            ui.add_space(4.0);
        });
        divider(ui, &pal);

        section(ui, &pal, (me, "pbr"), Icon::Layers, "PBR sets", None, true, |ui| {
            if radio_row(ui, &pal, "all", "All", None, !state.complete_only).clicked() && state.complete_only {
                state.complete_only = false;
                changed = true;
            }
            let hidden = format!("{} incomplete", self.incomplete);
            if radio_row(ui, &pal, "complete", "Complete sets only", Some(&hidden), state.complete_only)
                .on_hover_text("Hide material folders missing albedo, normal or roughness")
                .clicked()
                && !state.complete_only
            {
                state.complete_only = true;
                changed = true;
            }
            ui.add_space(4.0);
        });
        divider(ui, &pal);

        section(ui, &pal, (me, "tags"), Icon::Tag, "Tags", Some(self.tags.len()), true, |ui| {
            ui.add_space(2.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let sorts = [Seg::Text("Top"), Seg::Text("A–Z")];
                let width = (ui.available_width() - 104.0).max(60.0);
                search_field(ui, &pal, Id::new(("filter-tags", me)), &mut self.search, "Find a tag…", width);
                if let Some(i) = segmented(ui, &pal, ("tag-sort", me), &sorts, Some(usize::from(self.sort_az)), true) {
                    self.sort_az = i == 1;
                }
            });
            ui.add_space(6.0);
            let q = self.search.trim().to_lowercase();
            let wanted = |t: &str| q.is_empty() || t.to_lowercase().contains(&q);
            // The virtual "Favorites" tag, when something is a favorite.
            let favorites_on = state.tags.iter().any(|t| t == FAVORITES_TAG);
            if (self.favorites > 0 || favorites_on) && wanted(FAVORITES_TAG) {
                let count = self.favorites.to_string();
                let row = Row {
                    dot: Some(pal.gold),
                    label: "Favorites",
                    trailing: Some(&count),
                    selected: favorites_on,
                    check: Some(favorites_on),
                    indent: 2.0,
                    ..Default::default()
                };
                if list_row(ui, &pal, "favorites", row).clicked() {
                    toggle(&mut state.tags, FAVORITES_TAG);
                    changed = true;
                }
            }
            let mut rows: Vec<&(String, usize)> = self.tags.iter().filter(|(t, _)| wanted(t)).collect();
            if self.sort_az {
                rows.sort_by_key(|(t, _)| t.to_lowercase());
            }
            for (tag, n) in rows {
                let on = state.tags.contains(tag);
                let count = n.to_string();
                let row = Row {
                    dot: Some(host.tag_color(tag)),
                    label: tag,
                    trailing: Some(&count),
                    selected: on,
                    check: Some(on),
                    indent: 2.0,
                    ..Default::default()
                };
                let r = list_row(ui, &pal, ("tag", tag), row);
                if r.clicked() {
                    toggle(&mut state.tags, tag);
                    changed = true;
                }
                r.context_menu(|ui| {
                    menu(ui, 220.0);
                    if menu_item(ui, &pal, Icon::Trash, &format!("Delete tag “{tag}”…"), true) {
                        self.confirm_delete = Some(tag.clone());
                    }
                });
                r.on_hover_ui(|ui| tag_tooltip(ui, host, tag, *n));
            }
            // Active tags not present in this folder stay removable.
            for tag in state.tags.clone() {
                if tag != FAVORITES_TAG && !self.tags.iter().any(|(t, _)| *t == tag) {
                    let row = Row {
                        dot: Some(host.tag_color(&tag)),
                        label: &tag,
                        trailing: Some("0"),
                        selected: true,
                        check: Some(true),
                        indent: 2.0,
                        ..Default::default()
                    };
                    if list_row(ui, &pal, ("gone", &tag), row).clicked() {
                        toggle(&mut state.tags, &tag);
                        changed = true;
                    }
                }
            }
            let hint = if self.tags.is_empty() {
                "No tags in this folder yet — add them in the Inspector."
            } else if !q.is_empty() && !self.tags.iter().any(|(t, _)| wanted(t)) {
                "No tag matches."
            } else {
                ""
            };
            if !hint.is_empty() {
                ui.add_space(4.0);
                ui.label(RichText::new(hint).size(11.5).color(pal.muted));
            }
        });

        if changed {
            if let Some(f) = host.filter_state_mut(me) {
                *f = state;
            }
            host.apply_filter(me);
        }

        if let Some(tag) = self.confirm_delete.clone() {
            let resp = modal(ui.ctx(), &pal, Id::new(("delete-tag", me)), 400.0, |ui| {
                modal_title(ui, &pal, &format!("Delete tag “{tag}”?"));
                ui.label(
                    RichText::new(
                        "It is removed from every item in the open folders and from the tag list. This cannot be undone.",
                    )
                    .color(pal.text_2),
                );
                ui.add_space(14.0);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if button(ui, &pal, Kind::Danger, Some(Icon::Trash), "Delete tag").clicked() {
                        host.delete_tag(&tag);
                        self.confirm_delete = None;
                    }
                    if button(ui, &pal, Kind::Ghost, None, "Cancel").clicked() {
                        self.confirm_delete = None;
                    }
                });
            });
            if resp.should_close() {
                self.confirm_delete = None;
            }
        }
    }
}
