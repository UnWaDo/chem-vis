//! Plots with axes and tables of values, for windows that have the room.

use eframe::egui::{self, Align2, Color32, FontId, Rect, Sense, Stroke, pos2, vec2};
use molviz_core::{Excitation, Mode};

use crate::units::{IrAxis, UvAxis, nice_ticks, tick_label};

pub const PLOT_COLOR: Color32 = Color32::from_rgb(90, 170, 255);
pub const MARKER_COLOR: Color32 = Color32::from_rgb(255, 200, 60);
/// How close to a line, in points, a click or the pointer picks it.
const LINE_PICK_DISTANCE: f32 = 8.0;

/// Where values go on screen, inside the axes.
#[derive(Clone, Copy)]
pub struct PlotArea {
    pub rect: Rect,
    x: (f64, f64),
    y: (f64, f64),
}

impl PlotArea {
    /// `x.0` is at the left, so a range from high to low runs to the right.
    pub fn x(&self, value: f64) -> f32 {
        let t = (value - self.x.0) / (self.x.1 - self.x.0);
        self.rect.left() + self.rect.width() * t as f32
    }

    pub fn y(&self, value: f64) -> f32 {
        let t = (value - self.y.0) / (self.y.1 - self.y.0);
        self.rect.bottom() - self.rect.height() * t as f32
    }

    /// The value at a point of the x axis.
    pub fn x_value(&self, px: f32) -> f64 {
        let t = f64::from((px - self.rect.left()) / self.rect.width());
        self.x.0 + t * (self.x.1 - self.x.0)
    }
}

/// Draws a background, axes with round ticks and their titles; returns where to plot. The x
/// range runs from `x.0` at the left to `x.1` at the right, which may be the smaller.
pub fn axes(
    ui: &mut egui::Ui,
    size: egui::Vec2,
    x: (f64, f64),
    y: (f64, f64),
    x_title: &str,
    y_title: &str,
    sense: Sense,
) -> (egui::Response, PlotArea) {
    let (rect, response) = ui.allocate_exact_size(size, sense);
    let painter = ui.painter_at(rect);
    let visuals = ui.visuals();
    let weak = visuals.weak_text_color();
    let font = FontId::proportional(11.0);
    painter.rect_filled(rect, 4.0, visuals.extreme_bg_color);

    let y_ticks = nice_ticks(y.0, y.1, ((size.y / 40.0) as usize).max(2));
    let y_labels: Vec<String> = y_ticks.iter().map(|&t| tick_label(t, &y_ticks)).collect();
    let label_width = y_labels
        .iter()
        .map(|label| {
            ui.fonts_mut(|fonts| {
                fonts
                    .layout_no_wrap(label.clone(), font.clone(), weak)
                    .size()
                    .x
            })
        })
        .fold(0.0, f32::max);
    let plot = Rect::from_min_max(
        rect.min + vec2(label_width + 12.0, 22.0),
        rect.max - vec2(12.0, 20.0),
    );
    let area = PlotArea { rect: plot, x, y };
    let grid = Stroke::new(1.0, weak.gamma_multiply(0.25));
    for (tick, label) in y_ticks.iter().zip(&y_labels) {
        let at = area.y(*tick);
        painter.line_segment([pos2(plot.left(), at), pos2(plot.right(), at)], grid);
        painter.text(
            pos2(plot.left() - 5.0, at),
            Align2::RIGHT_CENTER,
            label,
            font.clone(),
            weak,
        );
    }
    let x_ticks = nice_ticks(x.0, x.1, ((size.x / 80.0) as usize).max(2));
    for tick in &x_ticks {
        let at = area.x(*tick);
        painter.line_segment([pos2(at, plot.top()), pos2(at, plot.bottom())], grid);
        painter.text(
            pos2(at, plot.bottom() + 3.0),
            Align2::CENTER_TOP,
            tick_label(*tick, &x_ticks),
            font.clone(),
            weak,
        );
    }
    painter.text(
        rect.left_top() + vec2(6.0, 3.0),
        Align2::LEFT_TOP,
        y_title,
        font.clone(),
        weak,
    );
    painter.text(
        rect.right_top() + vec2(-8.0, 3.0),
        Align2::RIGHT_TOP,
        x_title,
        font,
        weak,
    );
    (response, area)
}

/// A readout over the plot, by the pointer.
fn readout(ui: &egui::Ui, area: &PlotArea, x: f32, text: String) {
    ui.painter().text(
        pos2(
            x.clamp(area.rect.left() + 60.0, area.rect.right() - 60.0),
            area.rect.top() - 2.0,
        ),
        Align2::CENTER_BOTTOM,
        text,
        FontId::proportional(11.0),
        ui.visuals().strong_text_color(),
    );
}

/// Values against `x`, with axes; gaps where a value is not finite. The point `current` is
/// marked. Returns the point nearest to where the plot was clicked or dragged.
pub fn line_plot(
    ui: &mut egui::Ui,
    points: &[(f64, f64)],
    current: Option<usize>,
    size: egui::Vec2,
    x_title: &str,
    y_title: &str,
) -> Option<usize> {
    let finite = || points.iter().filter(|p| p.0.is_finite() && p.1.is_finite());
    let range = |values: &mut dyn Iterator<Item = f64>| {
        values.fold((f64::INFINITY, f64::NEG_INFINITY), |(l, h), v| {
            (l.min(v), h.max(v))
        })
    };
    // Missing energies still have a real frame index on the horizontal axis.
    let (x_low, x_high) = range(&mut points.iter().map(|p| p.0).filter(|x| x.is_finite()));
    let (y_low, y_high) = range(&mut finite().map(|p| p.1));
    if !x_low.is_finite() || !y_low.is_finite() {
        ui.allocate_exact_size(size, Sense::hover());
        return None;
    }
    let pad = |low: f64, high: f64, fraction: f64| {
        let span = (high - low).max(1e-9 * high.abs().max(1.0));
        (low - span * fraction, high + span * fraction)
    };
    let (response, area) = axes(
        ui,
        size,
        pad(x_low, x_high, 0.02),
        pad(y_low, y_high, 0.08),
        x_title,
        y_title,
        Sense::click_and_drag(),
    );
    let painter = ui.painter_at(area.rect.expand(4.0));
    let stroke = Stroke::new(1.5, PLOT_COLOR);
    // A point a pixel at most, so that long runs draw fast.
    let step = (points.len() / area.rect.width().max(1.0) as usize).max(1);
    let mut run = Vec::new();
    let flush = |run: &mut Vec<egui::Pos2>| {
        if run.len() == 1 {
            painter.circle_filled(run[0], 2.0, PLOT_COLOR);
        } else if !run.is_empty() {
            painter.line(std::mem::take(run), stroke);
        }
        run.clear();
    };
    for (i, &(x, y)) in points.iter().enumerate() {
        if x.is_finite() && y.is_finite() {
            // Downsample within contiguous runs only. Never bridge a gap.
            if run.is_empty()
                || i % step == 0
                || points
                    .get(i + 1)
                    .is_none_or(|p| !p.0.is_finite() || !p.1.is_finite())
            {
                run.push(pos2(area.x(x), area.y(y)));
            }
        } else if !run.is_empty() {
            flush(&mut run);
        }
    }
    if points.len() < 200 {
        for &(x, y) in finite() {
            painter.circle_filled(pos2(area.x(x), area.y(y)), 2.0, PLOT_COLOR);
        }
    }
    flush(&mut run);
    if let Some(&(x, y)) = current.and_then(|c| points.get(c)) {
        let at = area.x(x);
        painter.line_segment(
            [pos2(at, area.rect.top()), pos2(at, area.rect.bottom())],
            Stroke::new(1.0, MARKER_COLOR),
        );
        if y.is_finite() {
            painter.circle_filled(pos2(at, area.y(y)), 4.0, MARKER_COLOR);
        }
    }
    let nearest = |px: f32| {
        let value = area.x_value(px);
        points
            .iter()
            .enumerate()
            .filter(|(_, p)| p.0.is_finite())
            .min_by(|a, b| (a.1.0 - value).abs().total_cmp(&(b.1.0 - value).abs()))
            .map(|(i, _)| i)
    };
    if let Some(pointer) = response.hover_pos()
        && let Some(index) = nearest(pointer.x)
    {
        let (x, y) = points[index];
        readout(ui, &area, pointer.x, format!("{}: {}", short(x), short(y)));
    }
    let pointer = response.interact_pointer_pos()?;
    nearest(pointer.x).filter(|&i| Some(i) != current)
}

/// A number with about six significant digits.
pub fn short(value: f64) -> String {
    let digits = (5 - value.abs().max(1e-12).log10().floor() as i32).clamp(0, 8) as usize;
    format!("{value:.digits$}")
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum VibrationalSpectrum {
    #[default]
    Ir,
    Raman,
}

impl VibrationalSpectrum {
    pub fn label(self) -> &'static str {
        match self { Self::Ir => "IR", Self::Raman => "Raman (КР)" }
    }

    pub fn unit(self) -> &'static str {
        match self { Self::Ir => "km/mol", Self::Raman => "Å⁴/amu" }
    }

    pub fn intensity(self, mode: &Mode) -> Option<f64> {
        match self { Self::Ir => mode.ir_intensity, Self::Raman => mode.raman_activity }
    }

    pub fn has_lines(self, modes: &[Mode]) -> bool {
        modes.iter().any(|mode| {
            mode.frequency > 0.
                && mode.frequency.is_finite()
                && self
                    .intensity(mode)
                    .is_some_and(|v| v.is_finite() && v >= 0.)
        })
    }
}

/// Stick intensities/activities and Lorentzian bands, with the selected mode marked above
/// its peak. Raman uses the reported activities, not temperature/laser-dependent intensities.
pub fn vibrational_spectrum(
    ui: &mut egui::Ui,
    modes: &[Mode],
    kind: VibrationalSpectrum,
    current: Option<usize>,
    band_width: f64,
    axis: IrAxis,
    size: egui::Vec2,
) -> Option<usize> {
    let lines: Vec<(usize, f64, f64)> = modes
        .iter()
        .enumerate()
        .filter(|(_, mode)| mode.frequency > 0.0)
        .filter_map(|(index, mode)| Some((index, mode.frequency, kind.intensity(mode)?)))
        .filter(|(_, frequency, intensity)| frequency.is_finite() && intensity.is_finite() && *intensity >= 0.0)
        .collect();
    if lines.is_empty() {
        let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
        ui.painter().text(
            rect.center(),
            Align2::CENTER_CENTER,
            format!("The file has no {} {} for these modes", kind.label(), if kind == VibrationalSpectrum::Ir { "intensities" } else { "activities" }),
            FontId::proportional(13.0),
            ui.visuals().weak_text_color(),
        );
        return None;
    }
    let highest = lines.iter().map(|l| l.1).fold(0.0, f64::max);
    let lowest = lines.iter().map(|l| l.1).fold(f64::INFINITY, f64::min);
    let top = ((highest + 200.0) / 500.0).ceil() * 500.0;
    let x_range = match axis {
        IrAxis::Wavenumber => (top, 0.0),
        // Wavelengths grow without bound toward zero wavenumber: stop past the lowest mode.
        IrAxis::Wavelength => (axis.convert(top), axis.convert(lowest * 0.9).min(100.0)),
    };
    let half_width = band_width.max(1.0) / 2.0;
    let band = |frequency: f64| -> f64 {
        lines
            .iter()
            .map(|&(_, at, intensity)| {
                let d = frequency - at;
                intensity * half_width * half_width / (d * d + half_width * half_width)
            })
            .sum()
    };
    let tallest = lines.iter().map(|l| l.2).fold(0.0, f64::max).max(1e-9);
    let (response, area) = axes(
        ui,
        size,
        x_range,
        (0.0, tallest * 1.16),
        axis.label(),
        &format!("{}, {}", if kind == VibrationalSpectrum::Ir { "IR intensity" } else { "Raman activity" }, kind.unit()),
        Sense::click(),
    );
    let plot = area.rect;
    let painter = ui.painter_at(plot.expand(2.0));
    let wavenumber_at = |px: f32| axis.convert(area.x_value(px));
    // A point a pixel, and one at each line so that narrow bands reach their tops.
    let mut samples: Vec<(f32, f64)> = (0..=plot.width() as usize)
        .map(|i| plot.left() + i as f32)
        .map(|px| (px, band(wavenumber_at(px))))
        .chain(
            lines
                .iter()
                .map(|&(_, f, _)| (area.x(axis.convert(f)), band(f))),
        )
        .filter(|s| s.1.is_finite() && (plot.left()..=plot.right()).contains(&s.0))
        .collect();
    samples.sort_by(|a, b| a.0.total_cmp(&b.0));
    // The bands may add up over the tallest line; keep them inside.
    let envelope_top = samples.iter().map(|s| s.1).fold(tallest, f64::max);
    let scale = tallest / envelope_top;
    let envelope: Vec<_> = samples
        .iter()
        .map(|&(px, v)| pos2(px, area.y(v * scale)))
        .collect();
    painter.line(envelope, Stroke::new(1.5, PLOT_COLOR));
    let line_color = ui.visuals().text_color().gamma_multiply(0.6);
    for &(index, frequency, intensity) in &lines {
        let (width, color) = if Some(index) == current {
            (2.5, MARKER_COLOR)
        } else {
            (1.0, line_color)
        };
        let at = area.x(axis.convert(frequency));
        painter.line_segment(
            [pos2(at, plot.bottom()), pos2(at, area.y(intensity))],
            Stroke::new(width, color),
        );
    }

    if let Some(&(_, frequency, intensity)) = lines.iter().find(|l| Some(l.0) == current) {
        let at = pos2(area.x(axis.convert(frequency)), area.y(intensity.max(band(frequency) * scale)) - 7.0);
        painter.circle_filled(at, 6.0, ui.visuals().extreme_bg_color);
        painter.circle_filled(at, 4.0, MARKER_COLOR);
        readout(ui, &area, at.x, format!("Selected: {:.1} {}", axis.convert(frequency), axis.unit()));
    }

    // The line nearest the pointer, read out and picked by a click.
    let nearest = |px: f32| {
        lines
            .iter()
            .map(|&(index, frequency, intensity)| {
                let distance = (area.x(axis.convert(frequency)) - px).abs();
                (distance, index, frequency, intensity)
            })
            .filter(|l| l.0 < LINE_PICK_DISTANCE)
            .min_by(|a, b| a.0.total_cmp(&b.0))
    };
    if let Some(pointer) = response.hover_pos()
        && let Some((_, _, frequency, intensity)) = nearest(pointer.x)
    {
        let decimals = axis.decimals();
        readout(
            ui,
            &area,
            pointer.x,
            format!(
                "{:.decimals$} {}, {intensity:.2} {}",
                axis.convert(frequency),
                axis.unit(),
                kind.unit()
            ),
        );
    }
    let click = response
        .interact_pointer_pos()
        .filter(|_| response.clicked())?;
    nearest(click.x).map(|(_, index, _, _)| index)
}

/// The UV-Vis spectrum of excited states: a line for each state as high as its oscillator
/// strength, and Gaussian bands of `sigma` eV, scaled to the highest line. Returns the state
/// clicked.
pub fn uv_spectrum(
    ui: &mut egui::Ui,
    states: &[Excitation],
    sigma: f64,
    axis: UvAxis,
    current: Option<usize>,
    size: egui::Vec2,
) -> Option<usize> {
    let states: Vec<(usize, &Excitation)> = states
        .iter()
        .enumerate()
        .filter(|(_, s)| s.energy_ev > 0.0)
        .collect();
    if states.is_empty() {
        ui.allocate_exact_size(size, Sense::hover());
        return None;
    }
    let sigma = sigma.max(0.01);
    let (low_ev, high_ev) = states.iter().fold((f64::INFINITY, 0.0_f64), |(l, h), s| {
        (l.min(s.1.energy_ev), h.max(s.1.energy_ev))
    });
    // Room for the bands on both sides, but no wavelengths at zero energy.
    let (low_ev, high_ev) = (
        (low_ev - 3.0 * sigma).max(low_ev * 0.5),
        high_ev + 3.0 * sigma,
    );
    let (a, b) = (axis.of_ev(low_ev), axis.of_ev(high_ev));
    let x_range = (a.min(b), a.max(b));
    let strongest = states
        .iter()
        .map(|s| s.1.oscillator_strength)
        .fold(0.0, f64::max)
        .max(1e-9);
    let (response, area) = axes(
        ui,
        size,
        x_range,
        (0.0, strongest * 1.08),
        axis.label(),
        "oscillator strength",
        Sense::click(),
    );
    let plot = area.rect;
    let painter = ui.painter_at(plot.expand(2.0));
    let band = |ev: f64| -> f64 {
        states
            .iter()
            .map(|(_, s)| {
                s.oscillator_strength * (-(ev - s.energy_ev).powi(2) / (2.0 * sigma * sigma)).exp()
            })
            .sum()
    };
    let samples: Vec<(f32, f64)> = (0..=plot.width() as usize)
        .map(|i| {
            let px = plot.left() + i as f32;
            (px, band(axis.to_ev(area.x_value(px))))
        })
        .collect();
    let envelope_top = samples.iter().map(|s| s.1).fold(0.0, f64::max).max(1e-9);
    // The bands as tall as the strongest line, to compare shapes rather than units.
    let envelope: Vec<_> = samples
        .iter()
        .map(|&(px, v)| pos2(px, area.y(v / envelope_top * strongest)))
        .collect();
    painter.line(envelope, Stroke::new(1.5, PLOT_COLOR));
    let line_color = ui.visuals().text_color().gamma_multiply(0.6);
    for &(index, state) in &states {
        let at = area.x(axis.of_ev(state.energy_ev));
        let (width, color) = if Some(index) == current {
            (2.5, MARKER_COLOR)
        } else {
            (1.0, line_color)
        };
        painter.line_segment(
            [
                pos2(at, plot.bottom()),
                pos2(at, area.y(state.oscillator_strength)),
            ],
            Stroke::new(width, color),
        );
    }
    let nearest = |px: f32| {
        states
            .iter()
            .map(|&(i, s)| ((area.x(axis.of_ev(s.energy_ev)) - px).abs(), i, s))
            .filter(|(d, _, _)| *d < LINE_PICK_DISTANCE)
            .min_by(|a, b| a.0.total_cmp(&b.0))
    };
    if let Some(pointer) = response.hover_pos()
        && let Some((_, _, state)) = nearest(pointer.x)
    {
        readout(
            ui,
            &area,
            pointer.x,
            format!(
                "{:.1} nm, {:.3} eV, f = {:.4}",
                UvAxis::Wavelength.of_ev(state.energy_ev),
                state.energy_ev,
                state.oscillator_strength
            ),
        );
    }
    let click = response
        .interact_pointer_pos()
        .filter(|_| response.clicked())?;
    nearest(click.x).map(|(_, index, _)| index)
}

/// A table of `rows` rows under `headers`, drawn a screenful at a time so that long ones stay
/// fast. The row `selected` is highlighted, and scrolled to when it changes. Returns the row
/// clicked.
pub fn table(
    ui: &mut egui::Ui,
    id: &str,
    headers: &[&str],
    rows: usize,
    cell: impl Fn(usize, usize) -> String,
    selected: Option<usize>,
) -> Option<usize> {
    let memory = ui.scope_id().with((id, "followed"));
    let followed = ui.data(|data| data.get_temp::<Option<usize>>(memory));
    let follow = followed != Some(selected);
    ui.data_mut(|data| data.insert_temp(memory, selected));
    let columns = headers.len();
    let width = ui.available_width() - 8.0 - ui.spacing().item_spacing.x * columns as f32;
    // Columns as wide as their text, by the header and some of the rows.
    let sample: Vec<usize> = (0..rows.min(40))
        .chain(rows.saturating_sub(5)..rows)
        .collect();
    let weights: Vec<f32> = (0..columns)
        .map(|col| {
            let longest = sample
                .iter()
                .map(|&row| cell(row, col).chars().count())
                .chain([headers[col].chars().count()])
                .max()
                .unwrap_or(1);
            longest.max(2) as f32 + 1.0
        })
        .collect();
    let total: f32 = weights.iter().sum();
    let widths: Vec<f32> = weights.iter().map(|w| width * w / total).collect();
    let height = ui.text_style_height(&egui::TextStyle::Body) + 4.0;
    let strong = ui.visuals().strong_text_color();
    ui.horizontal(|ui| {
        for (header, &column) in headers.iter().zip(&widths) {
            ui.add_sized(
                [column, height],
                egui::Label::new(egui::RichText::new(*header).color(strong)).truncate(),
            );
        }
    });
    ui.separator();
    let mut clicked = None;
    let mut area = egui::ScrollArea::vertical()
        .id_salt(id)
        .min_scrolled_height(0.0)
        .auto_shrink([false, false]);
    if let (true, Some(row)) = (follow, selected) {
        let spacing = ui.spacing().item_spacing.y;
        area =
            area.vertical_scroll_offset(((height + spacing) * row as f32 - 3.0 * height).max(0.0));
    }
    area.show_rows(ui, height, rows, |ui, range| {
        for row in range {
            let response = ui
                .horizontal(|ui| {
                    for (col, &column) in widths.iter().enumerate() {
                        ui.add_sized(
                            [column, height],
                            egui::Label::new(cell(row, col))
                                .truncate()
                                .selectable(false),
                        );
                    }
                })
                .response;
            let response =
                ui.interact(response.rect, ui.scope_id().with((id, row)), Sense::click());
            if Some(row) == selected {
                ui.painter().rect_filled(
                    response.rect,
                    2.0,
                    ui.visuals().selection.bg_fill.gamma_multiply(0.35),
                );
            } else if response.hovered() {
                ui.painter().rect_filled(
                    response.rect,
                    2.0,
                    ui.visuals()
                        .widgets
                        .hovered
                        .weak_bg_fill
                        .gamma_multiply(0.5),
                );
            }
            if response.clicked() {
                clicked = Some(row);
            }
        }
    });
    clicked
}

/// Lays out a plot and a table beside it in a wide window, or under it in a narrow one; returns
/// what each returned.
pub fn plot_and_table<A, B>(
    ui: &mut egui::Ui,
    plot: impl FnOnce(&mut egui::Ui, egui::Vec2) -> A,
    table: impl FnOnce(&mut egui::Ui) -> B,
) -> (A, B) {
    let available = ui.available_size();
    if available.x >= 640.0 {
        let table_width = (available.x * 0.36).clamp(240.0, 420.0);
        ui.horizontal_top(|ui| {
            let size = vec2(available.x - table_width - 12.0, available.y);
            let a = plot(ui, size);
            let b = ui
                .vertical(|ui| {
                    ui.set_width(table_width);
                    ui.set_height(available.y);
                    table(ui)
                })
                .inner;
            (a, b)
        })
        .inner
    } else {
        // Share the actual height on a phone/short window; old fixed minima pushed
        // the table and its controls beyond the bottom of an overlay.
        let plot_height = (available.y * 0.55)
            .max(80.0)
            .min((available.y - 64.0).max(50.0));
        let a = plot(ui, vec2(available.x, plot_height));
        ui.add_space(4.0);
        let b = table(ui);
        (a, b)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs `add` in a fresh frame with `events`, after a frame that only lays it out.
    fn run(context: &egui::Context, events: Vec<egui::Event>, add: &mut dyn FnMut(&mut egui::Ui)) {
        let input = egui::RawInput {
            events,
            ..Default::default()
        };
        context.run_ui(input, add).drop_without_applying_deltas();
    }

    /// Clicks the spectrum of `modes` where `frequency` is, and returns what it picked.
    fn click_spectrum(modes: &[Mode], frequency: f64, axis: IrAxis) -> Option<usize> {
        let context = egui::Context::default();
        let size = vec2(562.0, 200.0);
        let area = std::cell::Cell::new(None);
        let picked = std::cell::Cell::new(None);
        let mut frame = |ui: &mut egui::Ui| {
            let origin = ui.next_widget_position();
            if let Some(mode) = vibrational_spectrum(ui, modes, VibrationalSpectrum::Ir, None, 20.0, axis, size) {
                picked.set(Some(mode));
            }
            // Where the axes put the values, by drawing them again in the same place.
            let mut probe =
                ui.new_child(egui::UiBuilder::new().max_rect(Rect::from_min_size(origin, size)));
            let tallest = modes
                .iter()
                .filter_map(|m| m.ir_intensity)
                .fold(0.0, f64::max);
            let x = match axis {
                IrAxis::Wavenumber => (4000.0, 0.0),
                IrAxis::Wavelength => (2.5, 100.0),
            };
            let (_, plot) = axes(
                &mut probe,
                size,
                x,
                (0.0, tallest * 1.08),
                "",
                "",
                Sense::hover(),
            );
            area.set(Some(plot));
        };
        run(&context, Vec::new(), &mut frame);
        let plot: PlotArea = area.get().unwrap();
        let at = pos2(plot.x(axis.convert(frequency)), plot.rect.center().y);
        let button = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        run(&context, vec![egui::Event::PointerMoved(at)], &mut frame);
        run(&context, vec![button(true)], &mut frame);
        run(&context, vec![button(false)], &mut frame);
        run(&context, Vec::new(), &mut frame);
        picked.get()
    }

    fn mode(frequency: f64, ir_intensity: Option<f64>) -> Mode {
        Mode {
            frequency,
            ir_intensity,
            ..Default::default()
        }
    }

    #[test]
    fn a_click_on_a_line_picks_its_mode() {
        let modes = [
            mode(-300.0, None),
            mode(1600.0, Some(60.0)),
            mode(3700.0, Some(5.0)),
        ];
        assert_eq!(click_spectrum(&modes, 1600.0, IrAxis::Wavenumber), Some(1));
        assert_eq!(click_spectrum(&modes, 3700.0, IrAxis::Wavenumber), Some(2));
        assert_eq!(click_spectrum(&modes, 2500.0, IrAxis::Wavenumber), None);
        let without = [mode(1600.0, None)];
        assert_eq!(click_spectrum(&without, 1600.0, IrAxis::Wavenumber), None);
    }

    #[test]
    fn selected_modes_get_a_dot_for_ir_and_raman_in_both_axes() {
        let modes = [Mode {
            frequency: 1600.0,
            ir_intensity: Some(60.0),
            raman_activity: Some(20.0),
            ..Default::default()
        }];
        for kind in [VibrationalSpectrum::Ir, VibrationalSpectrum::Raman] {
            for axis in IrAxis::ALL {
                let context = egui::Context::default();
                let output = context.run_ui(egui::RawInput::default(), |ui| {
                    vibrational_spectrum(ui, &modes, kind, Some(0), 20.0, axis, vec2(562.0, 240.0));
                });
                let dots: Vec<_> = output.shapes.iter().filter_map(|s| match &s.shape {
                    egui::Shape::Circle(c) if c.fill == MARKER_COLOR => Some(c),
                    _ => None,
                }).collect();
                assert_eq!(dots.len(), 1, "{kind:?} {axis:?}");
                assert_eq!(dots[0].radius, 4.0);
                assert!(dots[0].center.is_finite());
                output.drop_without_applying_deltas();
            }
        }
    }

    #[test]
    fn a_plot_with_a_long_table_stays_inside_a_short_narrow_overlay() {
        let context = egui::Context::default();
        context.run_ui(egui::RawInput::default(), |ui| {
            let bounds = Rect::from_min_size(ui.next_widget_position(), vec2(320.0, 210.0));
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(bounds));
            plot_and_table(
                &mut child,
                |ui, size| line_plot(ui, &[(1.0, 0.0), (2.0, 1.0)], None, size, "step", "energy"),
                |ui| table(ui, "compact table", &["Step", "Value"], 100, |r, c| format!("{}", r + c), None),
            );
            assert!(child.min_rect().bottom() <= bounds.bottom() + 1.0, "{:?}", child.min_rect());
            assert!(child.min_rect().right() <= bounds.right() + 1.0);
        }).drop_without_applying_deltas();
    }

    #[test]
    fn a_line_plot_picks_the_nearest_point() {
        let context = egui::Context::default();
        let points: Vec<(f64, f64)> = (1..=5).map(|i| (f64::from(i), f64::from(i * i))).collect();
        let size = vec2(400.0, 200.0);
        let area = std::cell::Cell::new(None);
        let picked = std::cell::Cell::new(None);
        let mut frame = |ui: &mut egui::Ui| {
            let origin = ui.next_widget_position();
            if let Some(i) = line_plot(ui, &points, Some(0), size, "step", "E") {
                picked.set(Some(i));
            }
            let mut probe =
                ui.new_child(egui::UiBuilder::new().max_rect(Rect::from_min_size(origin, size)));
            let (_, plot) = axes(
                &mut probe,
                size,
                (0.92, 5.08),
                (-0.92, 26.92),
                "",
                "",
                Sense::hover(),
            );
            area.set(Some(plot));
        };
        run(&context, Vec::new(), &mut frame);
        let plot: PlotArea = area.get().unwrap();
        let at = pos2(plot.x(3.9), plot.rect.center().y);
        let button = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        run(&context, vec![egui::Event::PointerMoved(at)], &mut frame);
        run(&context, vec![button(true)], &mut frame);
        run(&context, vec![button(false)], &mut frame);
        assert_eq!(picked.get(), Some(3));
    }
}
