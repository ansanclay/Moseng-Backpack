//! Quick-Open (Ctrl+K): jump to any folder of the library or the open
//! project by typing part of its path — port of the Python palette.
//! Substring matches rank first (by position, then length), then
//! subsequence ("fuzzy") matches; ↑/↓ move, Enter jumps, Esc closes.

use std::path::PathBuf;

use egui::{Align2, Id, Key, Modal, RichText, vec2};

use crate::host::Host;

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
        let area = Modal::default_area(Id::new("quick-open")).anchor(Align2::CENTER_TOP, vec2(0.0, 80.0));
        // Python's #quickOpen: $surface_mid card, primary border, 10 px radius.
        let frame = egui::Frame::new()
            .fill(pal.surface_mid)
            .stroke(egui::Stroke::new(1.0, pal.accent))
            .corner_radius(10)
            .inner_margin(12);
        let modal = Modal::new(Id::new("quick-open")).area(area).frame(frame).show(ctx, |ui| {
            ui.set_width(560.0);
            let edit = ui.add(
                egui::TextEdit::singleline(&mut self.query)
                    .hint_text("Jump to folder…")
                    .font(egui::FontId::proportional(14.0))
                    .background_color(pal.bg)
                    .margin(egui::Margin::symmetric(10, 7))
                    .desired_width(f32::INFINITY),
            );
            if self.focus {
                edit.request_focus();
                self.focus = false;
            }
            if edit.changed() {
                self.selected = 0;
            }
            ui.add_space(6.0);
            if results.is_empty() {
                ui.label(RichText::new("No matching folder.").color(host.palette.weak));
            }
            egui::ScrollArea::vertical().max_height(380.0).auto_shrink([false, true]).show(ui, |ui| {
                // Full-width, left-aligned, one-line rows (QListWidget items).
                ui.with_layout(egui::Layout::top_down_justified(egui::Align::LEFT), |ui| {
                    for (i, (label, path)) in results.iter().enumerate() {
                        let on = i == self.selected;
                        let text =
                            RichText::new(label).size(12.0).color(if on { pal.primary_hover } else { pal.text_mid });
                        let row = egui::Button::selectable(on, text)
                            .wrap_mode(egui::TextWrapMode::Truncate)
                            .min_size(vec2(0.0, 26.0));
                        let r = ui.add(row);
                        if i == self.selected && (up || down) {
                            r.scroll_to_me(None);
                        }
                        if r.clicked() {
                            chosen = Some(path.clone());
                        }
                    }
                });
            });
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
