//! Pieces of the interface that know nothing about the app.

use eframe::egui::{self, Align2, FontId, Rect, Sense, Stroke, pos2, vec2};
use molviz_core::{FrameSetKind, Mode, Section};

use crate::plots::{MARKER_COLOR, PLOT_COLOR};
use crate::units::EnergyUnit;

/// Anchor a form by its header. A centred variable-height area moves the input
/// fields under the pointer while a preview, message or tab changes size.
pub fn form_modal(id: egui::Id, height: f32, body_height: f32) -> egui::Modal {
    let top = ((height - body_height - 120.) * 0.5).max(0.);
    let area = egui::Modal::default_area(id).anchor(Align2::CENTER_TOP, vec2(0., top));
    egui::Modal::new(id).area(area)
}

#[cfg(not(target_arch = "wasm32"))]
pub fn repository_link(ui: &mut egui::Ui, icon_id: egui::TextureId, size: f32) {
    let icon = egui::Image::new((icon_id, vec2(20.0, 20.0)));
    let button = egui::Button::image(icon)
        .image_tint_follows_text_color(true)
        .min_size(vec2(size, size));
    if ui
        .add(button)
        .accessible_name("Molviz on GitHub")
        .on_hover_text("Molviz on GitHub")
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
    {
        ui.ctx()
            .open_url(egui::OpenUrl::new_tab("https://github.com/UnWaDo/chem-vis"));
    }
}

/// A row of widgets centred in the width there is. egui places widgets as it goes, so the row is
/// measured in one pass and centred in the next, and a change of width discards the pass.
pub fn centered<R>(ui: &mut egui::Ui, salt: &str, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let id = ui.scope_id().with(("centered", salt));
    let width = ui.data(|data| data.get_temp::<f32>(id));
    let indent = width.map_or(0.0, |w| ((ui.available_width() - w) / 2.0).max(0.0));
    let (inner, used) = ui
        .horizontal(|ui| {
            ui.add_space(indent);
            let row = ui.horizontal(add);
            (row.inner, row.response.rect.width())
        })
        .inner;
    if width.is_none_or(|w| (w - used).abs() > 0.5) {
        ui.data_mut(|data| data.insert_temp(id, used));
        ui.ctx().request_discard("centring a row");
    }
    inner
}

/// A button with a drawn play or pause sign; the default fonts have neither.
pub fn play_button(ui: &mut egui::Ui, playing: bool) -> egui::Response {
    let side = ui.spacing().interact_size.y;
    let response = ui.add(egui::Button::new("").min_size(vec2(side * 1.3, side)));
    let color = ui.style().interact(&response).fg_stroke.color;
    let center = response.rect.center();
    let r = side * 0.24;
    if playing {
        for dx in [-0.45 * r, 0.45 * r] {
            let bar = Rect::from_center_size(center + vec2(dx, 0.0), vec2(0.5 * r, 2.0 * r));
            ui.painter().rect_filled(bar, 1.0, color);
        }
    } else {
        let points = vec![
            center + vec2(-0.8 * r, -r),
            center + vec2(r, 0.0),
            center + vec2(-0.8 * r, r),
        ];
        ui.painter()
            .add(egui::Shape::convex_polygon(points, color, Stroke::NONE));
    }
    response
}

/// "1638.5 cm-1"; imaginary frequencies are negative. Intensities are in the spectrum.
pub fn mode_label(mode: &Mode) -> String {
    format!("{:.1} cm-1", mode.frequency)
}

/// Names for the sections, numbered within their kind where there is more than one.
pub fn section_labels(sections: &[Section]) -> Vec<String> {
    let name = |section: &Section| match section {
        Section::Frames(set) => match set.kind {
            FrameSetKind::Trajectory => "Frames",
            FrameSetKind::Optimization => "Optimization",
            FrameSetKind::Scan => "Scan",
            FrameSetKind::Geometries => "Geometries",
        },
        Section::Vibrations(_) => "Frequencies",
    };
    let mut seen = Vec::new();
    sections
        .iter()
        .map(|section| {
            let kind = name(section);
            let total = sections.iter().filter(|s| name(s) == kind).count();
            seen.push(kind);
            let number = seen.iter().filter(|&&k| k == kind).count();
            let title = if total > 1 {
                format!("{kind} {number}")
            } else {
                kind.to_owned()
            };
            match section {
                Section::Frames(set) => {
                    let unit = match set.kind {
                        FrameSetKind::Optimization => "step",
                        FrameSetKind::Scan => "point",
                        _ => "frame",
                    };
                    format!("{title} · {}", count(set.frames.len(), unit))
                }
                Section::Vibrations(vibrations) => {
                    let title = match vibrations.frame {
                        Some(frame) if total > 1 => format!("Frequencies at frame {}", frame + 1),
                        _ => title,
                    };
                    let modes = count(vibrations.modes.len(), "mode");
                    let imaginary = vibrations
                        .modes
                        .iter()
                        .filter(|m| m.frequency < 0.0)
                        .count();
                    match imaginary {
                        0 => format!("{title} · {modes}"),
                        n => format!("{title} · {modes}, {n} imaginary"),
                    }
                }
            }
        })
        .collect()
}

/// Full width at half maximum of the IR bands, in cm-1, unless the user sets it.
pub const IR_BAND_WIDTH: f64 = 20.0;
/// Standard deviation of the UV-Vis bands, in eV, unless the user sets it.
pub const UV_BAND_WIDTH: f64 = 0.2;
/// A logged quantity against steps or time, with a marker where the frame shown is. Returns the
/// value on the axis that was clicked or dragged to.
pub fn series_plot(
    ui: &mut egui::Ui,
    series: &molviz_core::Series,
    current: Option<f64>,
    height: f32,
) -> Option<f64> {
    let (rect, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click_and_drag());
    let painter = ui.painter_at(rect);
    let visuals = ui.visuals();
    painter.rect_filled(rect, 4.0, visuals.extreme_bg_color);
    let points: Vec<(f64, f64)> = series
        .x
        .iter()
        .zip(&series.y)
        .map(|(&x, &y)| (x, y))
        .filter(|(x, y)| x.is_finite() && y.is_finite())
        .collect();
    let &(first, _) = points.first()?;
    let last = points.last().map_or(first, |p| p.0);
    let (low, high) = points
        .iter()
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(l, h), p| {
            (l.min(p.1), h.max(p.1))
        });
    let plot = rect.shrink2(vec2(8.0, 12.0));
    let span_x = (last - first).max(1e-12);
    let span_y = (high - low).max(1e-12);
    let x = |value: f64| plot.left() + plot.width() * ((value - first) / span_x) as f32;
    let y = |value: f64| plot.bottom() - plot.height() * ((value - low) / span_y) as f32;
    // A point a pixel at most, so that long runs draw fast.
    let step = (points.len() / plot.width().max(1.0) as usize).max(1);
    let line: Vec<_> = points
        .iter()
        .step_by(step)
        .map(|&(px, py)| pos2(x(px), y(py)))
        .collect();
    painter.line(line, Stroke::new(1.5, PLOT_COLOR));
    if let Some(current) = current.filter(|c| (first..=last).contains(c)) {
        let at = x(current);
        painter.line_segment(
            [pos2(at, rect.top()), pos2(at, rect.bottom())],
            Stroke::new(1.0, MARKER_COLOR),
        );
    }
    let font = FontId::proportional(11.0);
    let unit = if series.unit.is_empty() {
        String::new()
    } else {
        format!(", {}", series.unit)
    };
    painter.text(
        rect.left_top() + vec2(6.0, 2.0),
        Align2::LEFT_TOP,
        format!("{}{unit}: {} … {}", series.name, short(low), short(high)),
        font,
        visuals.weak_text_color(),
    );
    let pointer = response.interact_pointer_pos()?;
    let fraction = f64::from(((pointer.x - plot.left()) / plot.width()).clamp(0.0, 1.0));
    Some(first + fraction * span_x)
}

/// A number with four significant digits.
fn short(value: f64) -> String {
    let digits = (3 - value.abs().max(1e-12).log10().floor() as i32).clamp(0, 6) as usize;
    format!("{value:.digits$}")
}

/// "1 mode", "3 modes".
fn count(n: usize, unit: &str) -> String {
    if n == 1 {
        format!("1 {unit}")
    } else {
        format!("{n} {unit}s")
    }
}

/// Energy against frame, relative to the lowest. Returns the frame clicked or dragged to.
pub fn energy_plot(
    ui: &mut egui::Ui,
    energies: &[f64],
    current: Option<usize>,
    unit: EnergyUnit,
    height: f32,
) -> Option<usize> {
    let (rect, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click_and_drag());
    let painter = ui.painter_at(rect);
    let visuals = ui.visuals();
    painter.rect_filled(rect, 4.0, visuals.extreme_bg_color);

    let finite = energies.iter().copied().filter(|e| e.is_finite());
    let lowest = finite.clone().fold(f64::INFINITY, f64::min);
    let highest = finite.fold(f64::NEG_INFINITY, f64::max);
    let span = (highest - lowest).max(1e-9);
    let plot = rect.shrink2(vec2(8.0, 10.0));
    let last = energies.len().saturating_sub(1).max(1) as f32;
    let x = |frame: usize| plot.left() + plot.width() * frame as f32 / last;
    let y = |energy: f64| plot.bottom() - plot.height() * ((energy - lowest) / span) as f32;

    // Gaps where a frame has no energy break the line.
    let mut run = Vec::new();
    let stroke = Stroke::new(1.5, PLOT_COLOR);
    for (frame, &energy) in energies.iter().enumerate() {
        if energy.is_finite() {
            run.push(pos2(x(frame), y(energy)));
        } else if !run.is_empty() {
            if run.len() == 1 {
                painter.circle_filled(run[0], 2.5, PLOT_COLOR);
            }
            painter.line(std::mem::take(&mut run), stroke);
        }
    }
    if run.len() == 1 {
        painter.circle_filled(run[0], 2.5, PLOT_COLOR);
    }
    painter.line(run, stroke);

    if let Some(current) = current {
        let marker = x(current);
        painter.line_segment(
            [pos2(marker, rect.top()), pos2(marker, rect.bottom())],
            Stroke::new(1.0, MARKER_COLOR),
        );
        if let Some(&energy) = energies.get(current)
            && energy.is_finite()
        {
            painter.circle_filled(pos2(marker, y(energy)), 4.0, MARKER_COLOR);
        }
    }
    // On the side away from the marker.
    let marker_right = current.is_some_and(|c| x(c) > rect.center().x);
    let (corner, align) = if marker_right {
        (rect.left_top() + vec2(6.0, 3.0), Align2::LEFT_TOP)
    } else {
        (rect.right_top() + vec2(-6.0, 3.0), Align2::RIGHT_TOP)
    };
    painter.text(
        corner,
        align,
        unit.format(span),
        FontId::proportional(11.0),
        visuals.weak_text_color(),
    );

    let pointer = response.interact_pointer_pos()?;
    let fraction = ((pointer.x - plot.left()) / plot.width()).clamp(0.0, 1.0);
    let frame = ((fraction * last).round() as usize).min(energies.len() - 1);
    (Some(frame) != current).then_some(frame)
}

#[cfg(test)]
mod tests {
    use molviz_core::{FrameSet, Vibrations};

    use super::*;

    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn repository_button_requests_the_project_url() {
        let ctx = egui::Context::default();
        let pos = pos2(20.0, 20.0);
        let mut events = vec![egui::Event::PointerMoved(pos)];
        for pressed in [true, false] {
            events.push(egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            });
        }
        let draw = |ui: &mut egui::Ui| repository_link(ui, egui::TextureId::default(), 48.0);
        ctx.run_ui(Default::default(), draw)
            .drop_without_applying_deltas();
        let output = ctx.run_ui(
            egui::RawInput {
                events,
                ..Default::default()
            },
            draw,
        );
        assert!(output.platform_output.commands.iter().any(|command| matches!(
            command, egui::OutputCommand::OpenUrl(url) if url.url == "https://github.com/UnWaDo/chem-vis"
        )));
        output.drop_without_applying_deltas();
    }

    #[test]
    fn mode_labels() {
        let mut mode = Mode {
            frequency: -412.07,
            ..Default::default()
        };
        assert_eq!(mode_label(&mode), "-412.1 cm-1");
        mode.frequency = 1638.48;
        mode.ir_intensity = Some(62.4);
        assert_eq!(mode_label(&mode), "1638.5 cm-1");
    }

    #[test]
    fn sections_are_numbered_within_their_kind() {
        let modes = |frequency| {
            Section::Vibrations(Vibrations {
                modes: vec![Mode {
                    frequency,
                    ..Default::default()
                }],
                ..Default::default()
            })
        };
        let sections = [
            Section::Frames(FrameSet {
                kind: FrameSetKind::Optimization,
                frames: vec![0, 1, 2],
            }),
            modes(-300.0),
            modes(100.0),
        ];
        assert_eq!(
            section_labels(&sections),
            [
                "Optimization · 3 steps",
                "Frequencies 1 · 1 mode, 1 imaginary",
                "Frequencies 2 · 1 mode"
            ]
        );
    }
}
