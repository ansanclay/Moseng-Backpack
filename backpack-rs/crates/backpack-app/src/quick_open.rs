//! Quick-Open (Ctrl+K): a command palette that jumps to any folder of the
//! library or the open project by typing part of its path. Substring
//! matches rank first (by position, then length), then subsequence
//! ("fuzzy") matches; ↑/↓ move, Enter jumps, Esc closes.

use std::path::PathBuf;

use egui::{Align2, Color32, Id, Key, Modal, RichText, Sense, Stroke, vec2};

use crate::host::Host;
use crate::icons::{self, Icon};
use crate::theme;
use crate::widgets::{Row, appear, list_row};

const MAX_RESULTS: usize = 200;

/// (breadcrumb label, folder)
type Entry = (String, PathBuf);
/// (0 = substring | 1 = subsequence, match position, label length) — lower ranks first.
type Rank = (u8, usize, usize);

#[derive(Default)]
pub struct QuickOpen {
    open: bool,
    query: String,
    selected: usize,
    entries: Vec<(String, PathBuf)>,
    focus: bool,
}

/// Every char of `q` appears in `s` in order.
fn subsequence(q: &str, s: &str) -> bool {
    let mut it = s.chars();
    q.chars().all(|c| it.any(|x| x == c))
}

/// (breadcrumb label, folder) for every folder of the library (without the
/// BACKPACK root itself, as in Python) and of the open project, by label.
fn folder_entries(host: &Host) -> Vec<(String, PathBuf)> {
    let mut out = Vec::new();
    for (tree, include_root) in [(host.library.as_ref(), false), (host.project.as_ref(), true)] {
        let Some(tree) = tree else { continue };
        tree.walk(&mut |n| {
            if include_root || !std::ptr::eq(n, tree) {
                out.push((tree.breadcrumb_display(&n.disk_path), n.disk_path.clone()));
            }
        });
    }
    out.sort_by_cached_key(|(label, _)| label.to_lowercase());
    out
}

impl QuickOpen {
    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn toggle(&mut self, host: &Host) {
        if self.open {
            self.open = false;
            return;
        }
        self.entries = folder_entries(host);
        self.query.clear();
        self.selected = 0;
        self.focus = true;
        self.open = true;
    }

    fn results(&self) -> Vec<&(String, PathBuf)> {
        let q = self.query.trim().to_lowercase();
        if q.is_empty() {
            return self.entries.iter().take(MAX_RESULTS).collect();
        }
        let mut scored: Vec<(Rank, &Entry)> = self
            .entries
            .iter()
            .filter_map(|e| {
                let label = e.0.to_lowercase();
                match label.find(&q) {
                    Some(pos) => Some(((0, label[..pos].chars().count(), e.0.chars().count()), e)),
                    None => subsequence(&q, &label).then_some(((1, 0, e.0.chars().count()), e)),
                }
            })
            .collect();
        scored.sort_by_key(|(k, _)| *k);
        scored.into_iter().take(MAX_RESULTS).map(|(_, e)| e).collect()
    }

    /// Draw the palette if open; navigates the active Explorer on a pick.
    pub fn show(&mut self, ctx: &egui::Context, host: &mut Host) {
        if !self.open {
            return;
        }
        let results: Vec<(String, PathBuf)> = self.results().into_iter().cloned().collect();
        self.selected = self.selected.min(results.len().saturating_sub(1));
        let (up, down, enter) = ctx.input_mut(|i| {
            (
                i.consume_key(egui::Modifiers::NONE, Key::ArrowUp),
                i.consume_key(egui::Modifiers::NONE, Key::ArrowDown),
                i.consume_key(egui::Modifiers::NONE, Key::Enter),
            )
        });
        if up {
            self.selected = self.selected.saturating_sub(1);
        }
        if down && self.selected + 1 < results.len() {
            self.selected += 1;
        }
        let mut chosen: Option<PathBuf> = enter.then(|| results.get(self.selected).map(|(_, p)| p.clone())).flatten();

        let pal = host.palette;
        let id = Id::new("quick-open");
        // The palette drops in from just above its place.
        let t = appear(ctx, id.with("appear"), theme::BASE);
        let area = Modal::default_area(id).anchor(Align2::CENTER_TOP, vec2(0.0, 96.0 - (1.0 - t) * 10.0));
        let frame = egui::Frame::new()
            .fill(pal.raised)
            .stroke(Stroke::new(1.0, pal.border))
            .corner_radius(12)
            .inner_margin(0)
            .shadow(egui::Shadow { offset: [0, 14], blur: 40, spread: 0, color: Color32::from_black_alpha(140) });
        let modal =
            Modal::new(id).area(area).frame(frame).backdrop_color(Color32::from_black_alpha(130)).show(ctx, |ui| {
                ui.set_width(580.0);
                ui.spacing_mut().item_spacing.y = 0.0;
                // The query: a bare field with a magnifier.
                let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 48.0), Sense::hover());
                icons::paint(
                    ui.painter(),
                    Icon::Search,
                    egui::pos2(row.left() + 22.0, row.center().y),
                    15.0,
                    pal.muted,
                );
                let field =
                    egui::Rect::from_min_max(egui::pos2(row.left() + 42.0, row.top()), row.max - vec2(14.0, 0.0));
                let layout = egui::Layout::left_to_right(egui::Align::Center);
                let mut child = ui.new_child(egui::UiBuilder::new().max_rect(field).layout(layout));
                let edit = child.add(
                    egui::TextEdit::singleline(&mut self.query)
                        .frame(egui::Frame::NONE)
                        .hint_text(RichText::new("Jump to a folder…").color(pal.faint))
                        .font(egui::FontId::proportional(15.0))
                        .text_color(pal.text)
                        .desired_width(field.width()),
                );
                if self.focus {
                    edit.request_focus();
                    self.focus = false;
                }
                if edit.changed() {
                    self.selected = 0;
                }
                ui.painter().hline(row.x_range(), row.bottom() - 0.5, Stroke::new(1.0, pal.border));

                egui::Frame::new().inner_margin(egui::Margin::symmetric(6, 6)).show(ui, |ui| {
                    if results.is_empty() {
                        ui.add_space(14.0);
                        ui.vertical_centered(|ui| ui.label(RichText::new("No folder matches.").color(pal.muted)));
                        ui.add_space(14.0);
                    }
                    egui::ScrollArea::vertical().max_height(372.0).auto_shrink([false, true]).show(ui, |ui| {
                        for (i, (label, path)) in results.iter().enumerate() {
                            let on = i == self.selected;
                            let row = Row { icon: Some(Icon::Folder), label, selected: on, ..Default::default() };
                            let r = list_row(ui, &pal, i, row);
                            if on && (up || down) {
                                r.scroll_to_me(None);
                            }
                            if r.clicked() {
                                chosen = Some(path.clone());
                            }
                        }
                    });
                });

                // What the keys do.
                let (foot, _) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::hover());
                ui.painter().hline(foot.x_range(), foot.top() + 0.5, Stroke::new(1.0, pal.border));
                let hint = format!("↑ ↓  move      Enter  open      Esc  close      {} folders", self.entries.len());
                ui.painter().text(
                    egui::pos2(foot.left() + 16.0, foot.center().y),
                    Align2::LEFT_CENTER,
                    hint,
                    egui::FontId::proportional(11.0),
                    pal.faint,
                );
            });
        if let Some(path) = chosen {
            // In the Explorer the user worked in last.
            let exp = host.active_explorer.clone();
            host.navigate(&exp, &path);
            self.open = false;
        } else if modal.should_close() {
            self.open = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn substring_before_fuzzy_then_position_then_length() {
        let p = PathBuf::new;
        let qo = QuickOpen {
            query: "tex".into(),
            entries: vec![
                ("BACKPACK  ›  Images  ›  Textures".into(), p()),
                ("Texture Lab".into(), p()),
                ("Tex".into(), p()),
                ("The Exit".into(), p()),
                ("Models".into(), p()),
            ],
            ..Default::default()
        };
        let labels: Vec<&str> = qo.results().iter().map(|(l, _)| l.as_str()).collect();
        assert_eq!(labels, vec!["Tex", "Texture Lab", "BACKPACK  ›  Images  ›  Textures", "The Exit"]);
    }
}
