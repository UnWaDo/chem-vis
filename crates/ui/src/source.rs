//! A bounded, read-only page of the original file. Large logs never become one egui text job.
use eframe::egui::{self, Color32, FontId, RichText, Sense, vec2};
use molviz_core::{SourceLines, SourceSpan};

pub const PAGE_LINES: usize = 500;

#[derive(Default)]
pub struct SourceView {
    pub visible: bool,
    pub page: Option<SourceLines>,
    pub selected: Option<SourceSpan>,
    scroll_to: Option<u64>,
    goto: u64,
    query: String,
    search: Search,
}
#[derive(Default)]
struct Search {
    // Index matching lines and their cumulative occurrence counts, not the file text.
    rows: Vec<(u64, usize)>,
    scan_from: Option<u64>,
    current: Option<usize>,
    submitted: bool,
}
impl Search {
    fn total(&self) -> usize {
        self.rows.last().map_or(0, |r| r.1)
    }
    fn hit(&self) -> Option<(u64, usize)> {
        let index = self.current?;
        let at = self.rows.partition_point(|r| r.1 <= index);
        let line = self.rows.get(at)?.0;
        Some((line, index - if at == 0 { 0 } else { self.rows[at - 1].1 }))
    }
    fn advance(&mut self, back: bool) {
        let n = self.total();
        if n > 0 {
            let i = self.current.unwrap_or(0);
            self.current = Some(if back { (i + n - 1) % n } else { (i + 1) % n });
        }
    }
    fn scan(&mut self, page: &SourceLines, query: &str) {
        let mut total = self.total();
        let mut next = page.first_line;
        for line in page.text.lines() {
            let count = line.match_indices(query).count();
            if count > 0 {
                total += count;
                self.rows.push((next, total));
            }
            next += 1;
        }
        self.scan_from = (!page.eof && next > page.first_line).then_some(next);
    }
}

impl SourceView {
    pub fn target_page(line: u64) -> (u64, u64) {
        let first = 1 + line.saturating_sub(1) / PAGE_LINES as u64 * PAGE_LINES as u64;
        (first, line)
    }
    pub fn set_page(&mut self, page: SourceLines, target: u64) {
        self.goto = target.max(1);
        self.scroll_to = Some(target);
        self.page = Some(page);
    }

    pub fn scan_page(
        &mut self,
        mut read: impl FnMut(u64, usize) -> Option<SourceLines>,
    ) -> Option<u64> {
        let first = self.search.scan_from?;
        let Some(page) = read(first, PAGE_LINES * 4) else {
            self.search.scan_from = None;
            return None;
        };
        self.search.scan(&page, &self.query);
        if self.search.current.is_none() && self.search.total() > 0 {
            self.search.current = Some(0);
            return self.search.hit().map(|h| h.0);
        }
        None
    }
    pub fn searching(&self) -> bool {
        self.search.scan_from.is_some()
    }
    /// Returns the page start and line to reveal.
    pub fn show(&mut self, ui: &mut egui::Ui) -> Option<(u64, u64)> {
        let mut requested = None;
        ui.horizontal_wrapped(|ui| {
            if ui.add(super::Icon::OpenViewer.button("Molecule")).on_hover_text("Return to molecule").clicked() {
                self.visible = false;
            }
            if let Some(page) = &self.page {
                let count = page.text.lines().count() as u64;
                if ui
                    .add_enabled(page.first_line > 1, egui::Button::new("Previous"))
                    .clicked()
                {
                    let first = page.first_line.saturating_sub(PAGE_LINES as u64).max(1);
                    requested = Some((first, first));
                }
                if ui
                    .add_enabled(!page.eof, egui::Button::new("Next"))
                    .clicked()
                {
                    let first = page.first_line + count;
                    requested = Some((first, first));
                }
                ui.weak(format!(
                    "Lines {}–{}",
                    page.first_line,
                    page.first_line + count.saturating_sub(1)
                ));
            }
            ui.label("Go to line");
            ui.add(egui::DragValue::new(&mut self.goto).range(1..=u64::MAX));
            if ui.button("Go").clicked() {
                requested = Some(Self::target_page(self.goto.max(1)));
            }
        });
        ui.horizontal_wrapped(|ui| {
            let edit = ui.add(
                egui::TextEdit::singleline(&mut self.query)
                    .hint_text("Find text in file")
                    .desired_width(190.0),
            );
            if ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::F)) {
                edit.request_focus();
            }
            if edit.changed() {
                self.search = Search::default();
            }
            let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            let start = ui
                .add_enabled(!self.query.is_empty(), egui::Button::new("Find"))
                .on_hover_text("Search the entire file (case-sensitive)")
                .clicked();
            if start || enter && !self.search.submitted {
                if !self.query.is_empty() {
                    self.search = Search {
                        scan_from: Some(1),
                        submitted: true,
                        ..Default::default()
                    };
                }
            } else {
                let enabled = self.search.total() > 0;
                let back = ui
                    .add_enabled(enabled, egui::Button::new("Previous match"))
                    .clicked();
                let next = ui
                    .add_enabled(enabled, egui::Button::new("Next match"))
                    .clicked();
                if enabled && (back || next || enter) {
                    self.search
                        .advance(back || enter && ui.input(|i| i.modifiers.shift));
                    requested = self.search.hit().map(|h| Self::target_page(h.0));
                }
            }
            if enter {
                edit.request_focus();
            }
            if self.search.submitted {
                let total = self.search.total();
                if total > 0 {
                    ui.weak(format!(
                        "{} of {total}",
                        self.search.current.unwrap_or(0) + 1
                    ));
                }
                if self.searching() {
                    ui.weak("Searching…");
                } else if total == 0 {
                    ui.weak("No matches");
                }
            }
        });
        ui.separator();
        let Some(page) = &self.page else {
            ui.weak("No source text loaded.");
            return requested;
        };
        let lines: Vec<&str> = page.text.lines().collect();
        let font = FontId::monospace(13.0);
        let row_height = ui.fonts_mut(|f| f.row_height(&font)).ceil();
        let mut scroll = egui::ScrollArea::both()
            .id_salt("original source")
            .auto_shrink([false, false]);
        if let Some(line) = self.scroll_to.take() {
            let index = line.saturating_sub(page.first_line);
            scroll = scroll
                .vertical_scroll_offset(index as f32 * (row_height + ui.spacing().item_spacing.y));
        }
        scroll.show_rows(ui, row_height, lines.len(), |ui, range| {
            for row in range {
                let line = page.first_line + row as u64;
                let highlighted = self
                    .selected
                    .is_some_and(|s| line >= s.start_line && line <= s.end_line);
                let fill = if highlighted {
                    ui.visuals().selection.bg_fill.gamma_multiply(0.35)
                } else {
                    Color32::TRANSPARENT
                };
                let top = ui.next_widget_position();
                let rect = egui::Rect::from_min_size(top, vec2(ui.available_width(), row_height));
                ui.painter().rect_filled(rect, 0.0, fill);
                ui.horizontal(|ui| {
                    ui.add_sized(
                        [68.0, row_height],
                        egui::Label::new(
                            RichText::new(format!("{line:>8}"))
                                .font(font.clone())
                                .weak(),
                        )
                        .sense(Sense::hover()),
                    );
                    let mut job = egui::text::LayoutJob::default();
                    let normal = egui::TextFormat {
                        font_id: font.clone(),
                        color: ui.visuals().text_color(),
                        ..Default::default()
                    };
                    let mut start = 0;
                    if self.search.submitted && !self.query.is_empty() {
                        for (ordinal, (at, word)) in
                            lines[row].match_indices(&self.query).enumerate()
                        {
                            job.append(&lines[row][start..at], 0., normal.clone());
                            let active = self.search.hit() == Some((line, ordinal));
                            job.append(
                                word,
                                0.,
                                egui::TextFormat {
                                    color: Color32::BLACK,
                                    background: if active {
                                        Color32::GOLD
                                    } else {
                                        Color32::LIGHT_YELLOW
                                    },
                                    ..normal.clone()
                                },
                            );
                            start = at + word.len();
                        }
                    }
                    job.append(&lines[row][start..], 0., normal);
                    ui.add(
                        egui::Label::new(job)
                            .wrap_mode(egui::TextWrapMode::Extend)
                            .selectable(true),
                    );
                });
            }
        });
        requested
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_counts_each_occurrence_across_pages_and_wraps() {
        let mut search = Search::default();
        search.scan(
            &SourceLines {
                first_line: 500,
                text: "α foo foo\r\nnone\n".into(),
                eof: false,
            },
            "foo",
        );
        assert_eq!(search.scan_from, Some(502));
        search.scan(
            &SourceLines {
                first_line: 502,
                text: "new foo".into(),
                eof: true,
            },
            "foo",
        );
        assert_eq!(search.total(), 3);
        search.current = Some(0);
        assert_eq!(search.hit(), Some((500, 0)));
        search.advance(false);
        assert_eq!(search.hit(), Some((500, 1)));
        search.advance(false);
        assert_eq!(search.hit(), Some((502, 0)));
        search.advance(false);
        assert_eq!(search.hit(), Some((500, 0)));
        search.advance(true);
        assert_eq!(search.hit(), Some((502, 0)));
        assert_eq!(search.scan_from, None);
    }
    #[test]
    fn a_source_jump_scrolls_to_and_highlights_the_original_line() {
        let mut source = SourceView::default();
        source.selected = Some(SourceSpan {
            start_line: 1200,
            end_line: 1201,
        });
        source.set_page(
            SourceLines {
                first_line: 1000,
                text: (1000..1500)
                    .map(|i| format!("original line {i}\r\n"))
                    .collect(),
                eof: false,
            },
            1200,
        );
        let context = egui::Context::default();
        let output = context.run_ui(egui::RawInput::default(), |ui| {
            source.show(ui);
        });
        let text: Vec<_> = output
            .shapes
            .iter()
            .filter_map(|s| {
                if let egui::Shape::Text(t) = &s.shape {
                    Some(t.galley.job.text.as_str())
                } else {
                    None
                }
            })
            .collect();
        assert!(text.contains(&"original line 1200"), "{text:?}");
        assert!(!text.contains(&"original line 1000"));
        assert!(source.scroll_to.is_none());
        assert_eq!(source.goto, 1200);
        output.drop_without_applying_deltas();
    }
}
