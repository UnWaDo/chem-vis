use eframe::egui::{self, Color32, Rect, Sense, pos2, vec2};
use molviz_app::{AutoFit, MapStyle, SurfaceValues};

pub fn palette(ui: &mut egui::Ui, style: &mut MapStyle) {
    let mut middle = style.middle_color();
    ui.horizontal_wrapped(|ui| {
        ui.color_edit_button_srgb(&mut style.low)
            .on_hover_text("Low color");
        ui.label("Low");
        if ui
            .color_edit_button_srgb(&mut middle)
            .on_hover_text("Middle color")
            .changed()
        {
            style.middle = Some(middle);
        }
        ui.label("Middle");
        ui.color_edit_button_srgb(&mut style.high)
            .on_hover_text("High color");
        ui.label("High");
    });
}

pub fn show(ui: &mut egui::Ui, style: &mut MapStyle, values: SurfaceValues) {
    let scale = style.scale(values);
    let (rect, _) =
        ui.allocate_exact_size(vec2(ui.available_width().min(300.), 10.), Sense::hover());
    for i in 0..64 {
        let [r, g, b] = scale.legend_color(f64::from(i) / 63.);
        let x = rect.left() + rect.width() * i as f32 / 64.;
        ui.painter().rect_filled(
            Rect::from_min_size(
                pos2(x, rect.top()),
                vec2(rect.width() / 64. + 0.5, rect.height()),
            ),
            0.,
            Color32::from_rgb(r, g, b),
        );
    }
    let tick = rect.left() + rect.width() * scale.middle_fraction() as f32;
    ui.painter().vline(
        tick,
        rect.bottom() - 4.0..=rect.bottom(),
        (1., ui.visuals().strong_text_color()),
    );
    let [lo, mid, hi] = scale.stops;
    ui.horizontal_wrapped(|ui| {
        ui.label(format!("Min {lo:.3e}"));
        ui.label(format!("Mid {mid:.3e}"));
        ui.label(format!("Max {hi:.3e}"));
    });

    ui.collapsing("Scale limits", |ui| {
        let draft_id = ui.make_persistent_id("custom stops draft");
        let mut auto = style.custom.is_none();
        let mut mode = auto.then_some(style.auto_fit);
        if ui.checkbox(&mut auto, "Fit to surface values").changed() {
            mode = auto.then_some(style.auto_fit);
        }
        let name = |v| match v {
            Some(AutoFit::Even) => "Even fit",
            Some(AutoFit::Log) => "Log fit",
            None => "Custom",
        };
        egui::ComboBox::from_label("Scale mode")
            .selected_text(name(mode))
            .show_ui(ui, |ui| {
                for choice in [Some(AutoFit::Even), Some(AutoFit::Log), None] {
                    ui.selectable_value(&mut mode, choice, name(choice));
                }
            });
        if let Some(fit) = mode {
            style.auto_fit = fit;
            style.custom = None;
            ui.data_mut(|d| d.remove::<[f64; 3]>(draft_id));
        } else {
            let applied = style.custom.get_or_insert_with(|| {
                if lo == hi {
                    let radius = if lo == 0. { 1. } else { lo.abs() * 0.01 };
                    [lo - radius, lo, lo + radius]
                } else if lo == mid || mid == hi {
                    [lo, 0.5 * (lo + hi), hi]
                } else {
                    [lo, mid, hi]
                }
            });
            let mut draft = ui
                .data(|d| d.get_temp::<[f64; 3]>(draft_id))
                .unwrap_or(*applied);
            let speed = (applied[2] - applied[0]) * 0.005;
            egui::Grid::new("scale values")
                .num_columns(2)
                .show(ui, |ui| {
                    for (label, value) in ["Min", "Middle", "Max"].into_iter().zip(&mut draft) {
                        ui.label(label);
                        ui.add(
                            egui::DragValue::new(value)
                                .speed(speed)
                                .update_while_editing(false)
                                .range(f64::from(f32::MIN)..=f64::from(f32::MAX))
                                .custom_formatter(|v, _| format!("{v:.5e}"))
                                .custom_parser(|s| {
                                    s.trim().parse::<f64>().ok().filter(|v| v.is_finite())
                                }),
                        );
                        ui.end_row();
                    }
                });
            if draft[0] < draft[1] && draft[1] < draft[2] {
                *applied = draft;
                ui.data_mut(|d| d.remove::<[f64; 3]>(draft_id));
            } else {
                ui.data_mut(|d| d.insert_temp(draft_id, draft));
                ui.label("Enter Min < Middle < Max to apply.");
            }
        }
    });
}
