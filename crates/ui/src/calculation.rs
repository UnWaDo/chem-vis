//! Desktop xTB jobs. Completed runs use the same document, viewport and tools as opened files.
use super::*;
use molviz_app::calculation::{self, Job, Method, Options, Output, ResultView};
use std::sync::{Arc, Weak};
use std::time::Duration;

#[derive(Default)]
pub(super) struct CalculationPanel {
    pub(super) open: bool,
    options: Options,
    job: Option<Job>,
    result: Option<Arc<Output>>,
    error: Option<String>,
    exported: Option<(Weak<Output>, PathBuf)>,
    output_folder: Option<Box<dyn FnMut() -> Option<PathBuf>>>,
}

impl CalculationPanel {
    pub fn new(output_folder: Option<Box<dyn FnMut() -> Option<PathBuf>>>) -> Self {
        Self {
            output_folder,
            ..Default::default()
        }
    }

    pub fn running(&self) -> bool {
        self.job.is_some()
    }

    pub fn request(&mut self) {
        self.open = true;
    }

    fn setup(
        &mut self,
        ui: &mut egui::Ui,
        viewer: &Viewer,
        editor: Option<&editor::EditorPane>,
    ) -> bool {
        ui.spacing_mut().interact_size.y = 28.;
        ui.spacing_mut().button_padding = vec2(7., 4.);
        ui.spacing_mut().item_spacing = vec2(6., 6.);
        if let Some(job) = &mut self.job {
            let mut cancelled = false;
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(format!(
                    "{}    {:.1} s",
                    self.options.method.label(),
                    job.started.elapsed().as_secs_f32()
                ));
                if ui.add(Icon::Stop.button("Cancel")).clicked() {
                    job.cancel();
                    cancelled = true;
                }
            });
            if cancelled {
                self.job = None;
                self.error = None;
                ui.ctx().request_repaint();
            }
            return false;
        }
        let options = &mut self.options;
        let mut show_result = false;
        if let Some(output) = self.result.as_ref() {
            if ui
                .add(Icon::View.button(&format!("Last result   {:.7} Eh", output.energy)))
                .clicked()
            {
                show_result = true;
            }
            ui.separator();
        }
        let input = match editor {
            Some(editor) => editor.model.calculation_input(),
            None => match viewer.calculation_input() {
                Ok(input) => input,
                Err(e) => {
                    ui.colored_label(ui.visuals().error_fg_color, e);
                    return show_result;
                }
            },
        };
        ui.horizontal(|ui| {
            for m in [Method::Gfn2, Method::Gfn1] {
                ui.selectable_value(&mut options.method, m, m.label());
            }
            ui.weak(format!("{} atoms", input.atom_count()));
        });
        ui.horizontal(|ui| {
            ui.label("Charge");
            ui.add(
                egui::DragValue::new(&mut options.charge)
                    .speed(0.1)
                    .range(-99..=99),
            );
            ui.label("Unpaired");
            let mut automatic = options.unpaired.is_none();
            let suggested = input.lowest_spin(options.charge);
            if ui
                .checkbox(&mut automatic, "Auto")
                .on_hover_text("Lowest spin compatible with the charge")
                .changed()
            {
                options.unpaired = (!automatic).then_some(suggested);
            }
            if let Some(spin) = &mut options.unpaired {
                ui.add(egui::DragValue::new(spin).range(0..=999).speed(0.1));
            } else {
                ui.weak(suggested.to_string());
            }
        });
        ui.separator();
        ui.horizontal(|ui| {
            ui.add(
                Icon::Energy
                    .button("Energy and charges")
                    .frame(false)
                    .sense(Sense::hover()),
            );
        });
        for (flag, icon, label, tip) in [
            (
                &mut options.optimize,
                Icon::Optimize,
                "Optimize",
                "Relax the geometry first",
            ),
            (
                &mut options.orbitals,
                Icon::Orbitals,
                "Orbitals",
                "Compute molecular orbitals for the final structure",
            ),
            (
                &mut options.frequencies,
                Icon::Vibrations,
                "Frequencies",
                "Compute the Hessian, normal modes and IR intensities",
            ),
        ] {
            ui.checkbox(flag, (icon.shape(17.), label))
                .on_hover_text(tip);
        }
        if options.frequencies && !options.optimize {
            ui.weak("For stationary-point frequencies, optimize first.");
        }
        ui.horizontal(|ui| {
            ui.label("Threads");
            ui.add(
                egui::DragValue::new(&mut options.threads)
                    .speed(0.1)
                    .range(1..=calculation::available_threads()),
            );
        });
        ui.separator();
        let validation = input.spin(*options).map(|_| ());
        if let Err(message) = &validation {
            ui.colored_label(ui.visuals().error_fg_color, message);
        }
        if ui
            .add_enabled(validation.is_ok(), Icon::Play.button("Run xTB"))
            .clicked()
        {
            match Job::start(input, *options) {
                Ok(job) => {
                    self.job = Some(job);
                    self.error = None;
                    ui.ctx().request_repaint();
                }
                Err(e) => self.error = Some(e),
            }
        }
        if let Some(error) = &self.error {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
        show_result
    }
}

impl MolvizApp {
    pub(super) fn calculate_button(&mut self, ui: &mut egui::Ui, labels: bool) {
        let text = if !labels {
            ""
        } else if self.calculation.job.is_some() {
            "Running"
        } else {
            "Calculate"
        };
        if ui
            .add_enabled(
                self.viewer.num_atoms() > 0
                    || self.calculation.result.is_some()
                    || self.calculation.job.is_some(),
                Icon::Calculate
                    .button(text)
                    .selected(self.calculation.open || self.calculation.job.is_some()),
            )
            .accessible_name("Calculate")
            .on_hover_text("xTB energy, optimization, orbitals and frequencies")
            .clicked()
        {
            self.player.playing = false;
            self.calculation.request();
        }
    }

    /// Closing the small job window leaves the calculation running. Check for
    /// completion before drawing *any* document, including a different result.
    pub(super) fn poll_calculation(&mut self, ctx: &egui::Context) {
        let Some(job) = &mut self.calculation.job else {
            return;
        };
        match job.poll() {
            Ok(None) => {
                ctx.request_repaint_after(Duration::from_millis(120));
                return;
            }
            Ok(Some(output)) => {
                self.calculation.result = Some(Arc::new(output));
                self.open_last_calculation(ctx);
            }
            Err(error) => {
                self.calculation.error = Some(error);
                self.calculation.open = true;
            }
        }
        self.calculation.job = None;
        ctx.request_repaint();
    }

    fn open_last_calculation(&mut self, ctx: &egui::Context) {
        let Some(output) = self.calculation.result.as_ref() else {
            return;
        };
        self.calculation.error = None;
        self.calculation.open = false;
        if self.editor.is_none()
            && self
                .viewer
                .calculation()
                .is_some_and(|active| Arc::ptr_eq(active, output))
        {
            self.source.visible = false;
            self.side_panel = true;
        } else {
            let source = self
                .editor
                .as_ref()
                .map_or(&self.viewer, |e| e.model.display());
            match output.open_in_viewer(source) {
                Ok(next) => self.open_generated(next, false),
                Err(message) => {
                    self.calculation.error = Some(message);
                    self.calculation.open = true;
                }
            }
        }
        ctx.request_repaint();
    }

    pub(super) fn calculation_dialog(&mut self, ui: &mut egui::Ui) {
        if !self.calculation.open {
            return;
        }
        let context = ui.ctx().clone();
        let rect = context.content_rect();
        let mut open = true;
        let mut review = false;
        egui::Window::new("xTB")
            .id(egui::Id::unique("xtb calculation"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_pos(rect.center_top() + vec2(0., 75.))
            .pivot(Align2::CENTER_TOP)
            .constrain_to(rect)
            .max_height((rect.height() - 76.).max(105.))
            .vscroll(rect.height() < 580. || self.calculation.error.is_some())
            .show(&context, |ui| {
                ui.set_width((rect.width() - 42.).clamp(240., 328.));
                review = self
                    .calculation
                    .setup(ui, &self.viewer, self.editor.as_ref());
            });
        self.calculation.open = open;
        if review {
            self.open_last_calculation(&context);
        }
    }

    pub(super) fn show_calculation_view(&mut self, view: ResultView) {
        match self.viewer.set_calculation_view(view) {
            Ok(()) => {
                self.source.visible = false;
                self.player.playing = false;
                self.spectrum &= view == ResultView::Frequencies;
                self.plot_window &= view == ResultView::Optimization;
            }
            Err(message) => self.viewer.error = Some(message),
        }
    }

    pub(super) fn calculation_tabs(&mut self, ui: &mut egui::Ui, close: Icon, hint: &str) -> bool {
        let tabs = [
            (ResultView::Structure, Icon::Molecule, "Structure"),
            (ResultView::Optimization, Icon::Optimize, "Steps"),
            (ResultView::Orbitals, Icon::Orbitals, "Orbitals"),
            (ResultView::Frequencies, Icon::Vibrations, "Frequencies"),
        ];
        let visible: Vec<_> = tabs
            .into_iter()
            .filter(|(view, _, _)| self.viewer.has_calculation_view(*view))
            .collect();
        let mut closed = false;
        ui.scope(|ui| {
            ui.spacing_mut().interact_size.y = 25.;
            ui.spacing_mut().item_spacing = vec2(3., 3.);
            ui.spacing_mut().button_padding = vec2(4., 3.);
            let width = ui.available_width() - 33.;
            let cols = if width >= visible.len() as f32 * 103. {
                visible.len()
            } else {
                visible.len().min(2)
            };
            let size = (width / cols as f32 - 3.).max(40.);
            for (row, group) in visible.chunks(cols).enumerate() {
                ui.horizontal(|ui| {
                    for &(view, icon, title) in group {
                        let active = Some(view) == self.viewer.calculation_view();
                        let label = if size >= 100. { title } else { "" };
                        if ui
                            .add_sized([size, 25.], icon.tab(label, active))
                            .accessible_name(title)
                            .on_hover_text(title)
                            .clicked()
                        {
                            self.show_calculation_view(view);
                        }
                    }
                    if row == 0 {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            closed = close.action(ui, hint).clicked();
                        });
                    }
                });
            }
        });
        ui.separator();
        closed
    }

    pub(super) fn calculation_details(&mut self, ui: &mut egui::Ui) -> Picked {
        let Some(view) = self.viewer.calculation_view() else {
            return Picked::Nothing;
        };
        egui::ScrollArea::vertical()
            .id_salt(("xTB details", view as u8))
            .auto_shrink([false, true])
            .show(ui, |ui| {
                ui.spacing_mut().interact_size.y = 25.;
                self.result_details(ui, view)
            })
            .inner
    }

    fn calculation_files(&mut self, ui: &mut egui::Ui, output: &Arc<Output>) {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().button_padding = vec2(5., 3.);
            ui.spacing_mut().item_spacing.x = 4.;
            if output.optimized.is_some() {
                let label = if self.navigation.has_source_editor() { "Use geometry" } else { "Edit optimized" };
                if ui.add(Icon::Edit.button(label))
                    .on_hover_text("Apply the converged geometry to the original structure as one undoable edit")
                    .clicked() {
                    self.navigation.use_geometry();
                }
            }
            if self.viewer.has_source() && ui.add(Icon::Source.tab("Log", self.source.visible))
                    .on_hover_text("Search the full xTB output").clicked() {
                self.toggle_source();
                self.drawer = false;
            }
            if let Some(pick) = &mut self.calculation.output_folder
                && ui.add(Icon::Save.button("Save files"))
                    .on_hover_text("Export all calculation files to a new folder").clicked()
                && let Some(path) = pick()
            {
                match output.export(&path) {
                    Ok(saved) => {
                        self.calculation.exported = Some((Arc::downgrade(output), saved));
                        self.viewer.error = None;
                    }
                    Err(message) => self.viewer.error = Some(message),
                }
            }
        });
        if let Some((saved, path)) = &self.calculation.exported
            && saved.ptr_eq(&Arc::downgrade(output))
        {
            ui.label(egui::RichText::new(format!("Saved to {}", path.display())).small());
        }
    }

    fn result_details(&mut self, ui: &mut egui::Ui, view: ResultView) -> Picked {
        let Some(output) = self.viewer.calculation().cloned() else {
            return Picked::Nothing;
        };
        let opts = output.options;
        let spin = opts
            .unpaired
            .unwrap_or_else(|| output.input.lowest_spin(opts.charge));
        ui.horizontal_wrapped(|ui| {
            ui.strong(opts.method.label());
            ui.weak(format!(
                "{} atoms  ·  q {:+}  ·  UHF {spin}",
                output.input.atom_count(),
                opts.charge
            ));
        });
        let mut chosen = None;
        egui::Grid::new("xTB metrics")
            .spacing(vec2(8., 2.))
            .show(ui, |ui| {
                for (label, value) in [
                    ("Energy", Some(format!("{:.9} Eh", output.energy))),
                    ("HOMO–LUMO", output.gap.map(|v| format!("{v:.4} eV"))),
                    (
                        "Free energy",
                        output.free_energy.map(|v| format!("{v:.9} Eh")),
                    ),
                ] {
                    let Some(value) = value else { continue };
                    ui.label(label);
                    let entry = self
                        .viewer
                        .summary()
                        .first()
                        .and_then(|b| b.entries.iter().find(|e| e.label == label));
                    if let Some(entry) = entry {
                        if ui
                            .link(egui::RichText::new(value).monospace())
                            .on_hover_text("Show in xTB output")
                            .clicked()
                        {
                            chosen = Some(entry.source);
                        }
                    } else {
                        ui.monospace(value);
                    }
                    ui.end_row();
                }
            });
        if let Some(span) = chosen {
            self.reveal_source(span);
            self.drawer = false;
        }
        for warning in self.viewer.companion_notes() {
            ui.colored_label(ui.visuals().warn_fg_color, warning);
        }
        self.calculation_files(ui, &output);
        ui.separator();
        match view {
            ResultView::Orbitals => return self.volume_panel(ui),
            ResultView::Optimization => {
                let mut target = None;
                if let (Some(energies), Some(set)) =
                    (self.viewer.energies(), self.viewer.frames_in_view())
                {
                    for (step, &frame) in set.frames.iter().enumerate() {
                        let Some(e) = energies.get(frame) else {
                            continue;
                        };
                        if ui
                            .selectable_label(
                                frame == self.viewer.frame(),
                                format!("{:>3}     {e:.8} Eh", step + 1),
                            )
                            .clicked()
                        {
                            target = Some(frame);
                        }
                    }
                }
                if let Some(i) = target {
                    self.player.playing = false;
                    self.viewer.set_frame(i);
                    self.source.visible = false;
                    return Picked::Frames;
                }
            }
            ResultView::Frequencies => {
                if ui
                    .add(Icon::Vibrations.tab("IR spectrum", self.spectrum))
                    .clicked()
                {
                    self.vibrational_kind = VibrationalSpectrum::Ir;
                    self.spectrum = !self.spectrum;
                }
                let mut selected = self.viewer.mode();
                ui.selectable_value(&mut selected, None, "No vibration");
                if let Some(v) = self.viewer.vibrations() {
                    for (i, m) in v.modes.iter().enumerate() {
                        let suffix = m
                            .ir_intensity
                            .map_or(String::new(), |ir| format!("    {ir:.1} km/mol"));
                        let label = format!("{}   {}{suffix}", i + 1, mode_label(m));
                        ui.selectable_value(&mut selected, Some(i), label);
                    }
                }
                if self.viewer.mode() != selected {
                    self.viewer.set_mode(selected);
                    self.source.visible = false;
                    return Picked::Mode;
                }
            }
            ResultView::Structure => {
                if output.optimized.is_some() {
                    ui.strong("Optimized geometry");
                }
                if !self.viewer.charge_sets().is_empty() {
                    let mut mapped = matches!(self.viewer.coloring(), Coloring::Charge(_));
                    if ui.checkbox(&mut mapped, "Color by charge").changed() {
                        self.viewer.set_coloring(if mapped {
                            Coloring::Charge(0)
                        } else {
                            Coloring::Element
                        });
                    }
                    let mut show = self.viewer.labels == Labels::Charges;
                    if ui.checkbox(&mut show, "Charge labels").changed() {
                        self.viewer.labels = if show { Labels::Charges } else { Labels::None };
                    }
                    ui.separator();
                    for (i, q) in output.charges.iter().enumerate() {
                        let label = format!("{:<8} {q:+.5} e", self.viewer.atom_name(i));
                        if ui
                            .selectable_label(
                                self.viewer.selection().contains(&i),
                                egui::RichText::new(label).monospace(),
                            )
                            .clicked()
                        {
                            self.viewer.select_atom(i);
                            self.source.visible = false;
                        }
                    }
                }
            }
        }
        Picked::Nothing
    }
}
