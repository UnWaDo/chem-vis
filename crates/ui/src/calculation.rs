//! Desktop xTB jobs. Completed runs use the same document, viewport and tools as opened files.
use super::*;
use molviz_app::calculation::{self, Job, Method, Options, Output};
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
        input: impl FnOnce() -> Result<calculation::Input, String>,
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
        let input = match input() {
            Ok(input) => input,
            Err(e) => {
                ui.colored_label(ui.visuals().error_fg_color, e);
                return show_result;
            }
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
        if !self.editing()
            && self
                .viewer
                .calculation()
                .is_some_and(|active| Arc::ptr_eq(active, output))
        {
            self.source.visible = false;
            self.side_panel = true;
        } else {
            #[cfg(not(feature = "editor"))]
            let source = &self.viewer;
            #[cfg(feature = "editor")]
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
                review = self.calculation.setup(ui, || {
                    #[cfg(feature = "editor")]
                    if let Some(editor) = &self.editor {
                        return Ok(editor.model.calculation_input());
                    }
                    self.viewer.calculation_input()
                });
            });
        self.calculation.open = open;
        if review {
            self.open_last_calculation(&context);
        }
    }

    fn calculation_files(&mut self, ui: &mut egui::Ui, output: &Arc<Output>) {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().button_padding = vec2(5., 3.);
            ui.spacing_mut().item_spacing.x = 4.;
            #[cfg(feature = "editor")]
            if self.viewer.module_enabled(Builtin::Editor) && output.optimized.is_some() {
                let label = if self.navigation.has_source_editor() { "Use geometry" } else { "Edit optimized" };
                if ui.add(Icon::Edit.button(label))
                    .on_hover_text("Apply the converged geometry to the original structure as one undoable edit")
                    .clicked() {
                    self.navigation.use_geometry();
                }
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

    pub(super) fn calculation_summary(&mut self, ui: &mut egui::Ui) {
        let Some(output) = self.viewer.calculation().cloned() else {
            return;
        };
        let opts = output.options;
        let spin = opts
            .unpaired
            .unwrap_or_else(|| output.input.lowest_spin(opts.charge));
        ui.label(format!("Charge {:+} · UHF {spin}", opts.charge));
        self.calculation_files(ui, &output);
        if !self.viewer.charge_sets().is_empty() {
            ui.collapsing("Atomic charges", |ui| {
                let mut mapped = matches!(self.viewer.coloring(), Coloring::Charge(_));
                if ui.checkbox(&mut mapped, "Color by charge").changed() {
                    self.viewer.set_coloring(if mapped {
                        Coloring::Charge(0)
                    } else {
                        Coloring::Element
                    });
                }
                let mut labels = self.viewer.labels == Labels::Charges;
                if ui.checkbox(&mut labels, "Charge labels").changed() {
                    self.viewer.labels = if labels {
                        Labels::Charges
                    } else {
                        Labels::None
                    };
                }
                egui::ScrollArea::vertical()
                    .id_salt("atomic charges")
                    .max_height(190.)
                    .show_rows(
                        ui,
                        ui.spacing().interact_size.y,
                        output.charges.len(),
                        |ui, range| {
                            for i in range {
                                let text = format!(
                                    "{:<8} {:+.5} e",
                                    self.viewer.atom_name(i),
                                    output.charges[i]
                                );
                                if ui
                                    .selectable_label(
                                        self.viewer.selection().contains(&i),
                                        egui::RichText::new(text).monospace(),
                                    )
                                    .clicked()
                                {
                                    self.viewer.select_atom(i);
                                    self.source.visible = false;
                                }
                            }
                        },
                    );
            });
        }
        ui.separator();
    }
}
