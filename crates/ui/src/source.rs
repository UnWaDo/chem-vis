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
}

impl SourceView {
    pub fn set_page(&mut self, page: SourceLines, target: u64) {
        self.goto = target.max(1);
        self.scroll_to = Some(target);
        self.page = Some(page);
    }

    /// Returns a requested page start. The caller owns IO and errors.
    pub fn show(&mut self, ui: &mut egui::Ui) -> Option<u64> {
        let mut requested = None;
        ui.horizontal_wrapped(|ui| {
            ui.strong("Source");
            if ui.button("Molecule").clicked() {
                self.visible = false;
            }
            if let Some(page) = &self.page {
                let count = page.text.lines().count() as u64;
                if ui.add_enabled(page.first_line > 1, egui::Button::new("← Previous")).clicked() {
                    requested = Some(page.first_line.saturating_sub(PAGE_LINES as u64).max(1));
                }
                if ui.add_enabled(!page.eof, egui::Button::new("Next →")).clicked() {
                    requested = Some(page.first_line + count);
                }
                ui.weak(format!("Lines {}–{}", page.first_line, page.first_line + count.saturating_sub(1)));
            }
            ui.label("Go to line");
            ui.add(egui::DragValue::new(&mut self.goto).range(1..=u64::MAX));
            if ui.button("Go").clicked() {
                requested = Some(self.goto.max(1));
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
            scroll = scroll.vertical_scroll_offset(index as f32 * (row_height + ui.spacing().item_spacing.y));
        }
        scroll.show_rows(ui, row_height, lines.len(), |ui, range| {
            for row in range {
                let line = page.first_line + row as u64;
                let highlighted = self.selected.is_some_and(|s| line >= s.start_line && line <= s.end_line);
                let fill = if highlighted { ui.visuals().selection.bg_fill.gamma_multiply(0.35) } else { Color32::TRANSPARENT };
                let top = ui.next_widget_position();
                let rect = egui::Rect::from_min_size(top, vec2(ui.available_width(), row_height));
                ui.painter().rect_filled(rect, 0.0, fill);
                ui.horizontal(|ui| {
                    ui.add_sized([68.0, row_height], egui::Label::new(RichText::new(format!("{line:>8}")).font(font.clone()).weak()).sense(Sense::hover()));
                    ui.add(egui::Label::new(RichText::new(lines[row]).font(font.clone())).wrap_mode(egui::TextWrapMode::Extend).selectable(true));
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
    fn a_source_jump_scrolls_to_and_highlights_the_original_line() {
        let mut source = SourceView::default();
        source.selected = Some(SourceSpan { start_line: 1200, end_line: 1201 });
        source.set_page(SourceLines {
            first_line: 1000,
            text: (1000..1500).map(|i| format!("original line {i}\r\n")).collect(),
            eof: false,
        }, 1200);
        let context = egui::Context::default();
        let output = context.run_ui(egui::RawInput::default(), |ui| {
            source.show(ui);
        });
        let text: Vec<_> = output.shapes.iter().filter_map(|s| {
            if let egui::Shape::Text(t) = &s.shape { Some(t.galley.job.text.as_str()) } else { None }
        }).collect();
        assert!(text.contains(&"original line 1200"), "{text:?}");
        assert!(!text.contains(&"original line 1000"));
        assert!(source.scroll_to.is_none());
        assert_eq!(source.goto, 1200);
        output.drop_without_applying_deltas();
    }
}
