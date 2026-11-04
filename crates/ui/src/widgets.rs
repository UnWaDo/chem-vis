//! Pieces of the interface that know nothing about the app.

use eframe::egui::{self, Align2, Color32, FontId, Rect, Sense, Stroke, pos2, vec2};
use molviz_core::{FrameSetKind, KCAL_PER_HARTREE, Mode, Section};

const PLOT_COLOR: Color32 = Color32::from_rgb(90, 170, 255);
const MARKER_COLOR: Color32 = Color32::from_rgb(255, 200, 60);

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
/// Electron volts times nanometres.
const EV_NM: f64 = 1_239.841_98;
/// How close to a line, in points, a click or the pointer picks it.
const LINE_PICK_DISTANCE: f32 = 8.0;

/// The IR spectrum of a set of modes: a line for each, as high as its intensity in km/mol, and the
/// bands they make. Wavenumbers fall to the right, as spectra are drawn. Returns the mode clicked.
pub fn ir_spectrum(
    ui: &mut egui::Ui,
    modes: &[Mode],
    current: Option<usize>,
    band_width: f64,
    size: egui::Vec2,
) -> Option<usize> {
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let painter = ui.painter_at(rect);
    let visuals = ui.visuals();
    painter.rect_filled(rect, 4.0, visuals.extreme_bg_color);
    let lines: Vec<(usize, f64, f64)> = modes
        .iter()
        .enumerate()
        .filter(|(_, mode)| mode.frequency > 0.0)
        .filter_map(|(index, mode)| Some((index, mode.frequency, mode.ir_intensity?)))
        .collect();
    if lines.is_empty() {
        painter.text(
            rect.center(),
            Align2::CENTER_CENTER,
            "The file has no IR intensities for these modes",
            FontId::proportional(13.0),
            visuals.weak_text_color(),
        );
        return None;
    }

    let font = FontId::proportional(11.0);
    let plot = Rect::from_min_max(rect.min + vec2(52.0, 28.0), rect.max - vec2(10.0, 22.0));
    let highest_frequency = lines.iter().map(|l| l.1).fold(0.0, f64::max);
    let top = ((highest_frequency + 200.0) / 500.0).ceil() * 500.0;
    let x = |frequency: f64| plot.left() + plot.width() * ((top - frequency) / top) as f32;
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
    // A point a pixel, and one at each line so that narrow bands reach their tops.
    let mut samples: Vec<(f32, f64)> = (0..=plot.width() as usize)
        .map(|i| {
            let px = plot.left() + i as f32;
            let frequency = top * f64::from(1.0 - (px - plot.left()) / plot.width());
            (px, band(frequency))
        })
        .chain(lines.iter().map(|&(_, f, _)| (x(f), band(f))))
        .collect();
    samples.sort_by(|a, b| a.0.total_cmp(&b.0));
    let tallest = lines
        .iter()
        .map(|l| l.2)
        .chain(samples.iter().map(|s| s.1))
        .fold(0.0, f64::max)
        .max(1e-9)
        * 1.08;
    let y = |intensity: f64| plot.bottom() - plot.height() * (intensity / tallest) as f32;

    // Wavenumber grid and labels.
    let grid = Stroke::new(1.0, visuals.weak_text_color().gamma_multiply(0.25));
    let step = if top > 2000.0 { 500.0 } else { 250.0 };
    let mut tick = 0.0;
    while tick <= top {
        let at = x(tick);
        painter.line_segment([pos2(at, plot.top()), pos2(at, plot.bottom())], grid);
        painter.text(
            pos2(at, plot.bottom() + 3.0),
            Align2::CENTER_TOP,
            format!("{tick:.0}"),
            font.clone(),
            visuals.weak_text_color(),
        );
        tick += step;
    }
    painter.text(
        rect.right_top() + vec2(-8.0, 3.0),
        Align2::RIGHT_TOP,
        "wavenumber, cm-1",
        font.clone(),
        visuals.weak_text_color(),
    );
    painter.text(
        pos2(plot.left() - 6.0, plot.top()),
        Align2::RIGHT_CENTER,
        format!("{tallest:.0}"),
        font.clone(),
        visuals.weak_text_color(),
    );
    painter.text(
        pos2(plot.left() - 6.0, plot.bottom()),
        Align2::RIGHT_CENTER,
        "0",
        font.clone(),
        visuals.weak_text_color(),
    );
    painter.text(
        rect.left_top() + vec2(6.0, 3.0),
        Align2::LEFT_TOP,
        "IR intensity, km/mol",
        font.clone(),
        visuals.weak_text_color(),
    );

    let envelope: Vec<_> = samples.iter().map(|&(px, v)| pos2(px, y(v))).collect();
    painter.line(envelope, Stroke::new(1.5, PLOT_COLOR));
    let line_color = visuals.text_color().gamma_multiply(0.6);
    for &(index, frequency, intensity) in &lines {
        let (width, color) = if Some(index) == current {
            (2.5, MARKER_COLOR)
        } else {
            (1.0, line_color)
        };
        painter.line_segment(
            [
                pos2(x(frequency), plot.bottom()),
                pos2(x(frequency), y(intensity)),
            ],
            Stroke::new(width, color),
        );
    }

    // The line nearest the pointer, read out and picked by a click.
    let nearest = |px: f32| {
        lines
            .iter()
            .map(|&(index, frequency, intensity)| {
                ((x(frequency) - px).abs(), index, frequency, intensity)
            })
            .filter(|l| l.0 < LINE_PICK_DISTANCE)
            .min_by(|a, b| a.0.total_cmp(&b.0))
    };
    if let Some(pointer) = response.hover_pos()
        && let Some((_, _, frequency, intensity)) = nearest(pointer.x)
    {
        painter.text(
            pos2(pointer.x, plot.top() - 2.0),
            Align2::CENTER_BOTTOM,
            format!("{frequency:.1} cm-1, {intensity:.1} km/mol"),
            font,
            visuals.strong_text_color(),
        );
    }
    let click = response
        .interact_pointer_pos()
        .filter(|_| response.clicked())?;
    nearest(click.x).map(|(_, index, _, _)| index)
}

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

/// The UV-Vis spectrum of excited states against wavelength: a line for each state as high as its
/// oscillator strength, and Gaussian bands of `sigma` eV, scaled to the highest line.
pub fn uv_spectrum(
    ui: &mut egui::Ui,
    states: &[molviz_core::Excitation],
    sigma: f64,
    size: egui::Vec2,
) {
    let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
    let painter = ui.painter_at(rect);
    let visuals = ui.visuals();
    painter.rect_filled(rect, 4.0, visuals.extreme_bg_color);
    let states: Vec<_> = states.iter().filter(|s| s.energy_ev > 0.0).collect();
    if states.is_empty() {
        return;
    }
    let font = FontId::proportional(11.0);
    let plot = Rect::from_min_max(rect.min + vec2(52.0, 28.0), rect.max - vec2(10.0, 22.0));
    let (shortest, longest) = states
        .iter()
        .fold((f64::INFINITY, 0.0_f64), |(s, l), state| {
            let nm = EV_NM / state.energy_ev;
            (s.min(nm), l.max(nm))
        });
    let low = ((shortest - 50.0) / 50.0).floor().max(1.0) * 50.0;
    let high = ((longest + 80.0) / 50.0).ceil() * 50.0;
    let x = |nm: f64| plot.left() + plot.width() * ((nm - low) / (high - low)) as f32;
    let sigma = sigma.max(0.01);
    let band = |nm: f64| -> f64 {
        let energy = EV_NM / nm;
        states
            .iter()
            .map(|s| {
                s.oscillator_strength
                    * (-(energy - s.energy_ev).powi(2) / (2.0 * sigma * sigma)).exp()
            })
            .sum()
    };
    let samples: Vec<(f32, f64)> = (0..=plot.width() as usize)
        .map(|i| {
            let nm = low + (high - low) * f64::from(i as f32 / plot.width());
            (plot.left() + i as f32, band(nm))
        })
        .collect();
    let strongest = states
        .iter()
        .map(|s| s.oscillator_strength)
        .fold(0.0, f64::max)
        .max(1e-9);
    let envelope_top = samples.iter().map(|s| s.1).fold(0.0, f64::max).max(1e-9);
    let y = |value: f64| plot.bottom() - plot.height() * (value / (strongest * 1.08)) as f32;

    let grid = Stroke::new(1.0, visuals.weak_text_color().gamma_multiply(0.25));
    let step = if high - low > 400.0 { 100.0 } else { 50.0 };
    let mut tick = (low / step).ceil() * step;
    while tick <= high {
        let at = x(tick);
        painter.line_segment([pos2(at, plot.top()), pos2(at, plot.bottom())], grid);
        painter.text(
            pos2(at, plot.bottom() + 3.0),
            Align2::CENTER_TOP,
            format!("{tick:.0}"),
            font.clone(),
            visuals.weak_text_color(),
        );
        tick += step;
    }
    let weak = visuals.weak_text_color();
    painter.text(
        rect.left_top() + vec2(6.0, 3.0),
        Align2::LEFT_TOP,
        "oscillator strength",
        font.clone(),
        weak,
    );
    painter.text(
        rect.right_top() + vec2(-8.0, 3.0),
        Align2::RIGHT_TOP,
        "wavelength, nm",
        font.clone(),
        weak,
    );
    painter.text(
        pos2(plot.left() - 6.0, plot.top()),
        Align2::RIGHT_CENTER,
        format!("{:.3}", strongest * 1.08),
        font.clone(),
        weak,
    );
    painter.text(
        pos2(plot.left() - 6.0, plot.bottom()),
        Align2::RIGHT_CENTER,
        "0",
        font.clone(),
        weak,
    );

    // The bands as tall as the strongest line, to compare shapes rather than units.
    let envelope: Vec<_> = samples
        .iter()
        .map(|&(px, v)| pos2(px, y(v / envelope_top * strongest)))
        .collect();
    painter.line(envelope, Stroke::new(1.5, PLOT_COLOR));
    for state in &states {
        let at = x(EV_NM / state.energy_ev);
        painter.line_segment(
            [
                pos2(at, plot.bottom()),
                pos2(at, y(state.oscillator_strength)),
            ],
            Stroke::new(1.0, visuals.text_color().gamma_multiply(0.6)),
        );
    }
    if let Some(pointer) = response.hover_pos()
        && let Some(state) = states
            .iter()
            .map(|s| ((x(EV_NM / s.energy_ev) - pointer.x).abs(), s))
            .filter(|(d, _)| *d < LINE_PICK_DISTANCE)
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, s)| s)
    {
        painter.text(
            pos2(pointer.x, plot.top() - 2.0),
            Align2::CENTER_BOTTOM,
            format!(
                "{:.1} nm, {:.3} eV, f = {:.4}",
                EV_NM / state.energy_ev,
                state.energy_ev,
                state.oscillator_strength
            ),
            font,
            visuals.strong_text_color(),
        );
    }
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
        format!("{:.2} kcal/mol", span * KCAL_PER_HARTREE),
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

    /// Clicks the spectrum of `modes` at `frequency`, and returns what it picked.
    fn click_spectrum(modes: &[Mode], frequency: f64) -> Option<usize> {
        let context = egui::Context::default();
        let size = vec2(562.0, 200.0);
        let mut picked = None;
        // Returns where the spectrum starts.
        let mut run = |events: Vec<egui::Event>| {
            let input = egui::RawInput {
                events,
                ..Default::default()
            };
            let mut origin = pos2(0.0, 0.0);
            context
                .run_ui(input, |ui| {
                    origin = ui.next_widget_position();
                    if let Some(mode) = ir_spectrum(ui, modes, None, IR_BAND_WIDTH, size) {
                        picked = Some(mode);
                    }
                })
                .drop_without_applying_deltas();
            origin
        };
        let origin = run(Vec::new());
        // The axis runs from 4000 cm-1 down to 0 across the plot, 52 points in from the left.
        let at = origin + vec2(52.0 + 500.0 * (1.0 - (frequency / 4000.0) as f32), 150.0);
        let button = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        run(vec![egui::Event::PointerMoved(at)]);
        run(vec![button(true)]);
        run(vec![button(false)]);
        run(Vec::new());
        picked
    }

    #[test]
    fn a_click_on_a_line_picks_its_mode() {
        let mode = |frequency, ir_intensity| Mode {
            frequency,
            ir_intensity,
            ..Default::default()
        };
        let modes = [
            mode(-300.0, None),
            mode(1600.0, Some(60.0)),
            mode(3700.0, Some(5.0)),
        ];
        assert_eq!(click_spectrum(&modes, 1600.0), Some(1));
        assert_eq!(click_spectrum(&modes, 3700.0), Some(2));
        assert_eq!(click_spectrum(&modes, 2500.0), None);
        let without = [mode(1600.0, None)];
        assert_eq!(click_spectrum(&without, 1600.0), None);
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
