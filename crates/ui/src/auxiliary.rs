//! Auxiliary tools can be embedded overlays or independent native viewports.
use eframe::egui::{self, Align2, Vec2, ViewportId, vec2};

#[derive(Default)]
pub struct AuxiliaryWindow {
    detached: bool,
    was_open: bool,
}

impl AuxiliaryWindow {
    pub fn hide(&mut self) {
        self.was_open = false;
        self.detached = false;
    }

    pub fn show(
        &mut self,
        context: &egui::Context,
        id: &str,
        title: &str,
        open: &mut bool,
        touch: bool,
        mut contents: impl FnMut(&mut egui::Ui),
    ) {
        let native_supported = !touch && !context.embed_viewports();
        let newly_opened = !self.was_open;
        self.was_open = true;
        if self.detached && native_supported {
            context.show_viewport_immediate(
                ViewportId::from_hash_of(("auxiliary", id)),
                egui::ViewportBuilder::default()
                    .with_title(title)
                    .with_inner_size([760.0, 480.0])
                    .with_min_inner_size([280.0, 240.0]),
                |ui, _class| {
                    if ui.input(|input| input.viewport().close_requested()) {
                        *open = false;
                    }
                    egui::CentralPanel::default().show(ui, |ui| {
                        if ui.button("Return to main window").clicked() {
                            self.detached = false;
                            self.was_open = false;
                        }
                        ui.separator();
                        contents(ui);
                    });
                    // Picking a frame/mode in a native tool must repaint the molecule too.
                    if ui.input(|input| !input.events.is_empty()) || !self.detached || !*open {
                        ui.ctx().request_repaint_of(ViewportId::ROOT);
                    }
                },
            );
        } else {
            let content = context.content_rect();
            let compact = compact_layout(content.size(), touch);
            let size = overlay_size(content.size(), compact);
            let mut window = egui::Window::new(title)
                .id(egui::Id::unique(("auxiliary", id, compact)))
                .open(open)
                .collapsible(false)
                .order(egui::Order::Foreground)
                .min_size(vec2(0.0, 0.0))
                .constrain_to(content);
            if compact {
                // Cover the object currently shown, rather than placing a tool beside it.
                // Fixed geometry also overrides a remembered off-screen position after resize.
                window = window
                    .fixed_pos(content.left_top() + vec2(8.0, 8.0))
                    .fixed_size(size);
            } else {
                window = window
                    .default_size(size)
                    .max_size(overlay_size(content.size(), true))
                    .pivot(Align2::RIGHT_TOP)
                    .default_pos(content.right_top() + vec2(-12.0, 60.0))
                    .resizable(true);
            }
            if let Some(response) = window.show(context, |ui| {
                if native_supported && ui.button("Separate window").clicked() {
                    self.detached = true;
                    context.request_repaint();
                }
                if native_supported {
                    ui.separator();
                }
                contents(ui);
            }) {
                if newly_opened {
                    context.move_to_top(response.response.layer_id);
                }
            }
        }
        if !*open {
            self.hide();
        }
    }
}

fn compact_layout(size: Vec2, touch: bool) -> bool {
    touch || size.x < 900.0 || size.y < 600.0
}

/// Content size; leave room for the title bar, frame and screen-edge gutters.
fn overlay_size(available: Vec2, compact: bool) -> Vec2 {
    let maximum = (available - vec2(32.0, 64.0)).max(vec2(1.0, 1.0));
    if compact {
        maximum
    } else {
        vec2((available.x * 0.55).min(760.0), 380.0).min(maximum)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::Rect;

    #[test]
    fn small_windows_and_touch_devices_use_overlays() {
        assert!(compact_layout(vec2(480.0, 800.0), false));
        assert!(compact_layout(vec2(1100.0, 420.0), false));
        assert!(compact_layout(vec2(1400.0, 900.0), true));
        assert!(!compact_layout(vec2(1100.0, 750.0), false));
        for available in [vec2(320.0, 480.0), vec2(640.0, 320.0), vec2(1100.0, 750.0)] {
            let size = overlay_size(available, true);
            assert!(size.x > 0.0 && size.y > 0.0);
            assert!(size.x + 32.0 <= available.x);
            assert!(size.y + 64.0 <= available.y);
        }
    }

    #[test]
    fn closing_a_tool_resets_it_to_embedded_for_the_next_open() {
        let mut tool = AuxiliaryWindow { detached: true, was_open: true };
        tool.hide();
        assert!(!tool.detached);
        assert!(!tool.was_open);
    }

    #[test]
    fn native_tools_share_state_and_close_without_closing_the_root() {
        // Isolate the integration's thread-local renderer from other egui unit tests.
        std::thread::spawn(|| {
            use std::{cell::Cell, rc::Rc};
            let close = Rc::new(Cell::new(false));
            let close_in_backend = close.clone();
            egui::Context::set_immediate_viewport_renderer(move |context, mut viewport| {
                assert_ne!(viewport.ids.this, ViewportId::ROOT);
                assert_eq!(viewport.ids.parent, ViewportId::ROOT);
                let mut input = egui::RawInput {
                    viewport_id: viewport.ids.this,
                    ..Default::default()
                };
                let mut info = egui::ViewportInfo::default();
                if close_in_backend.get() {
                    info.events.push(egui::ViewportEvent::Close);
                }
                input.viewports.insert(viewport.ids.this, info);
                context.run_ui(input, |ui| (viewport.viewport_ui_cb)(ui))
                    .drop_without_applying_deltas();
            });
            let context = egui::Context::default();
            context.set_embed_viewports(false);
            let mut tool = AuxiliaryWindow { detached: true, was_open: false };
            let mut open = true;
            let mut selected = 0;
            for should_close in [false, true] {
                close.set(should_close);
                context.run_ui(egui::RawInput::default(), |ui| {
                    tool.show(ui.ctx(), "plot", "Plot", &mut open, false, |ui| {
                        assert_ne!(ui.ctx().viewport_id(), ViewportId::ROOT);
                        selected = 7;
                        ui.label("Shared data");
                    });
                    assert_eq!(ui.ctx().viewport_id(), ViewportId::ROOT);
                }).drop_without_applying_deltas();
                assert_eq!(selected, 7);
                assert_eq!(open, !should_close);
            }
            assert!(!tool.detached);
        }).join().unwrap();
    }

    #[test]
    fn compact_overlay_fits_the_screen_and_is_above_the_existing_object() {
        let context = egui::Context::default();
        let screen = Rect::from_min_size(egui::Pos2::ZERO, vec2(360.0, 640.0));
        let mut tool = AuxiliaryWindow::default();
        let mut open = true;
        for _ in 0..3 {
            context.run_ui(egui::RawInput { screen_rect: Some(screen), ..Default::default() }, |ui| {
                egui::Window::new("Existing object").order(egui::Order::Foreground)
                    .fixed_pos(egui::pos2(8.0, 8.0)).show(ui.ctx(), |ui| { ui.label("Behind"); });
                tool.show(ui.ctx(), "compact", "Plot", &mut open, true, |ui| {
                    ui.allocate_exact_size(ui.available_size(), egui::Sense::hover());
                });
            }).drop_without_applying_deltas();
        }
        let id = egui::Id::unique(("auxiliary", "compact", true));
        let rect = context.memory(|memory| memory.area_rect(id)).unwrap();
        assert!(screen.contains_rect(rect), "{rect:?}");
        let top = context.layer_id_at(rect.center()).unwrap();
        assert_eq!(top.order, egui::Order::Foreground);
        assert_eq!(top.id, id);
    }

    #[test]
    fn embedded_backend_and_touch_never_require_a_native_window() {
        for touch in [false, true] {
            let context = egui::Context::default();
            let mut tool = AuxiliaryWindow { detached: true, was_open: false };
            let mut open = true;
            let mut rendered = false;
            context.run_ui(egui::RawInput::default(), |ui| {
                tool.show(ui.ctx(), "test", "Test tool", &mut open, touch, |ui| {
                    ui.label("Tool contents");
                    rendered = true;
                });
            }).drop_without_applying_deltas();
            assert!(rendered);
            assert!(open);
        }
    }
}
