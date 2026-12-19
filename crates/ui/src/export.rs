//! One export dialog for a viewer frame, a trajectory range or an unsaved draft.
use super::*;
use molviz_app::export::{self, Format, Options, SavedTemplate, Structure};

pub(super) struct ExportPanel {
    data: Structure,
    #[cfg(feature = "plugins")]
    plugin: Option<molviz_app::extensions::Manifest>,
    options: Options,
    base: String,
    extension: String,
    template_name: String,
    message: Option<Result<String, String>>,
    confirm_delete: bool,
    frames: usize,
    held_phase: Option<f64>,
    range: bool,
    first: usize,
    last: usize,
    stride: usize,
    preview: Result<String, String>,
}

impl MolvizApp {
    pub(super) fn open_export(&mut self) {
        self.player.playing = false;
        #[cfg(feature = "editor")]
        let draft = self.editor.as_mut().map(|editor| {
            editor.prepare_to_leave();
            (editor.model.export_structure(), 1)
        });
        #[cfg(not(feature = "editor"))]
        let draft = None;
        let (data, frames) = if let Some(draft) = draft {
            draft
        } else {
            let Ok(snapshot) = self.viewer.export_structure() else {
                return;
            };
            (snapshot, self.viewer.num_frames())
        };
        if data.elements.is_empty() {
            return;
        }
        let base = data
            .name
            .rsplit_once('.')
            .map_or(data.name.as_str(), |(stem, _)| stem);
        let base = if base.is_empty() || base == "Draft" {
            "structure"
        } else {
            base
        };
        let options = Options::default();
        self.export = Some(ExportPanel {
            base: base.to_owned(),
            #[cfg(feature = "plugins")]
            plugin: None,
            extension: "txt".into(),
            template_name: String::new(),
            message: None,
            confirm_delete: false,
            frames,
            held_phase: if self.editing() {
                None
            } else {
                self.viewer.paused_phase()
            },
            range: false,
            first: 1,
            last: frames,
            stride: 1,
            preview: data.write(&options),
            data,
            options,
        });
    }

    pub(super) fn export_dialog(&mut self, ctx: &egui::Context) {
        let Some(panel) = &mut self.export else {
            return;
        };
        let mut close = false;
        let size = ctx.content_rect().size();
        let body_height = (size.y - 150.).clamp(95., 620.);
        let form_height =
            if panel.options.format == Format::Custom && panel.plugin_format().is_none() {
                body_height
            } else {
                body_height.min(395.)
            };
        let response =
            widgets::form_modal(egui::Id::unique("structure export"), size.y, form_height).show(
                ctx,
                |ui| {
                    ui.set_width((size.x - 44.).clamp(210., 670.));
                    ui.horizontal(|ui| {
                        ui.heading("Export structure");
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            close |= Icon::Close.action(ui, "Close export").clicked();
                        });
                    });
                    ui.separator();
                    egui::ScrollArea::vertical()
                        .id_salt("export options")
                        .max_height(body_height)
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            ui.set_min_width(ui.available_width());
                            panel.controls(ui, &mut self.viewer);
                        });
                    ui.separator();
                    let filename = panel.filename();
                    let valid = filename.is_ok() && panel.preview.is_ok();
                    if let Err(message) = &filename {
                        ui.colored_label(ui.visuals().error_fg_color, message);
                    }
                    ui.horizontal_wrapped(|ui| {
                        if ui.button("Cancel").clicked() {
                            close = true;
                        }
                        let copy = ui.add_enabled(valid, egui::Button::new("Copy")).clicked();
                        let save = ui
                            .add_enabled(
                                valid && self.save_file.is_some(),
                                Icon::Save.button("Save file…"),
                            )
                            .clicked();
                        if copy || save {
                            let result = if panel.multi() {
                                self.viewer.export_frames(
                                    &panel.options,
                                    panel.first - 1,
                                    panel.last - 1,
                                    panel.stride,
                                )
                            } else {
                                panel.preview.clone()
                            };
                            match result {
                                Err(e) => panel.message = Some(Err(e)),
                                Ok(text) if copy => {
                                    ctx.copy_text(text);
                                    panel.message = Some(Ok("Copied".into()));
                                }
                                Ok(text) => {
                                    if let Some(save) = &mut self.save_file {
                                        save(&filename.unwrap(), &text);
                                    }
                                }
                            }
                        }
                    });
                    if let Some(status) = &panel.message {
                        match status {
                            Ok(message) => {
                                ui.weak(message);
                            }
                            Err(e) => {
                                ui.colored_label(ui.visuals().error_fg_color, e);
                            }
                        }
                    }
                },
            );
        if close || response.should_close() {
            self.export = None;
        }
    }
}

impl ExportPanel {
    fn plugin_format(&self) -> Option<(&str, &str)> {
        #[cfg(feature = "plugins")]
        {
            self.plugin
                .as_ref()
                .map(|m| (m.name.as_str(), m.extension.as_str()))
        }
        #[cfg(not(feature = "plugins"))]
        {
            None
        }
    }

    fn multi(&self) -> bool {
        self.plugin_format().is_none()
            && self.range
            && self.options.format.multiple()
            && self.frames > 1
    }

    fn filename(&self) -> Result<String, String> {
        export::filename(
            &self.base,
            if let Some((_, ext)) = self.plugin_format() {
                ext
            } else if self.options.format == Format::Custom {
                &self.extension
            } else {
                self.options.format.extension()
            },
        )
    }

    fn controls(&mut self, ui: &mut egui::Ui, viewer: &mut Viewer) {
        let previous = (self.options.clone(), self.multi(), self.first);
        #[cfg(feature = "plugins")]
        let previous_plugin = self.plugin.clone();
        let using_plugin = self.plugin_format().is_some();
        ui.horizontal_wrapped(|ui| {
            ui.label("Format");
            egui::ComboBox::from_id_salt("export format")
                .height(330.)
                .selected_text(
                    self.plugin_format()
                        .map_or_else(|| self.options.format.label(), |p| p.0)
                        .to_owned(),
                )
                .width(150.)
                .show_ui(ui, |ui| {
                    for f in Format::ALL {
                        if !match f {
                            Format::Orca => viewer.module_enabled(Builtin::Orca),
                            Format::Gaussian => viewer.module_enabled(Builtin::Gaussian),
                            Format::Pdb => viewer.module_enabled(Builtin::Md),
                            Format::Mol2 | Format::Mol | Format::Sdf => {
                                viewer.module_enabled(Builtin::Structures)
                            }
                            _ => true,
                        } {
                            continue;
                        }
                        if ui
                            .selectable_label(!using_plugin && self.options.format == f, f.label())
                            .clicked()
                        {
                            self.options.format = f;
                            #[cfg(feature = "plugins")]
                            {
                                self.plugin = None;
                            }
                        }
                    }
                    #[cfg(feature = "plugins")]
                    {
                        let modules =
                            viewer.active_extensions(molviz_app::extensions::Kind::Export);
                        if !modules.is_empty() {
                            ui.separator();
                            ui.weak("User modules");
                        }
                        for m in modules {
                            if ui
                                .selectable_label(self.plugin.as_ref() == Some(&m), &m.name)
                                .on_hover_text(&m.id)
                                .clicked()
                            {
                                self.plugin = Some(m);
                            }
                        }
                    }
                });
            ui.weak(format!(
                "{} atoms · {} bonds",
                self.data.elements.len(),
                self.data.bonds.len()
            ));
        });
        let format = self.options.format;
        if let Some(phase) = self.held_phase {
            if self.multi() {
                ui.weak("Frame range uses the original trajectory.");
            } else {
                ui.strong(format!("Paused vibration · phase {phase:.1}°"));
            }
        }
        let filename_width = (ui.available_width() - 169.).max(80.);
        ui.horizontal_wrapped(|ui| {
            ui.label("File name");
            ui.add(
                egui::TextEdit::singleline(&mut self.base)
                    .char_limit(120)
                    .desired_width(filename_width),
            );
            if let Some((_, ext)) = self.plugin_format() {
                ui.weak(format!(".{ext}"));
            } else if format == Format::Custom {
                ui.label(".");
                ui.add(
                    egui::TextEdit::singleline(&mut self.extension)
                        .char_limit(16)
                        .desired_width(52.),
                );
            } else {
                ui.weak(format!(".{}", format.extension()));
            }
        });
        #[cfg(feature = "plugins")]
        {
            if let Some(m) = &self.plugin {
                if self.plugin != previous_plugin {
                    self.message = None;
                    self.preview = viewer.run_extension(m, &self.data);
                }
                self.show_preview(ui);
                return;
            }
            if previous_plugin.is_some() {
                self.preview = if self.multi() {
                    viewer.export_frames(&self.options, self.first - 1, self.first - 1, 1)
                } else {
                    self.data.write(&self.options)
                };
            }
        }
        if self.frames > 1 {
            ui.horizontal_wrapped(|ui| {
                ui.label(format!("Frame {} of {}", self.data.frame + 1, self.frames));
                if format.multiple() {
                    ui.checkbox(&mut self.range, "Frame range");
                }
                if self.multi() {
                    ui.add(
                        egui::DragValue::new(&mut self.first)
                            .range(1..=self.frames)
                            .prefix("From "),
                    );
                    self.last = self.last.max(self.first);
                    ui.add(
                        egui::DragValue::new(&mut self.last)
                            .range(self.first..=self.frames)
                            .prefix("To "),
                    );
                    ui.add(
                        egui::DragValue::new(&mut self.stride)
                            .range(1..=self.frames)
                            .prefix("Step "),
                    );
                }
            });
        }
        if matches!(format, Format::Orca | Format::Gaussian | Format::Custom) {
            ui.horizontal_wrapped(|ui| {
                ui.label("Charge");
                ui.add(egui::DragValue::new(&mut self.options.charge).range(-999..=999));
                ui.label("Multiplicity");
                ui.add(egui::DragValue::new(&mut self.options.multiplicity).range(1..=999));
            });
        }
        ui.horizontal_wrapped(|ui| {
            if matches!(
                format,
                Format::Xyz | Format::Mol2 | Format::Orca | Format::Gaussian | Format::Custom
            ) {
                ui.add(
                    egui::DragValue::new(&mut self.options.precision)
                        .range(0..=12)
                        .prefix("Decimals "),
                );
            }
            if format == Format::Custom {
                ui.checkbox(&mut self.options.bohr, "Coordinates in bohr");
            }
            if matches!(
                format,
                Format::Sdf | Format::Mol | Format::Mol2 | Format::Gaussian | Format::Custom
            ) {
                if self.data.bond_orders.is_some() {
                    ui.weak("Using stored bond orders");
                    return;
                }
                ui.checkbox(&mut self.options.infer_orders, "Estimate bond orders")
                    .on_hover_text(
                        "Estimate from geometry and valence. Turn off to write single bonds.",
                    );
            }
        });
        if format == Format::Custom {
            self.custom(ui, viewer);
        } else if matches!(format, Format::Orca | Format::Gaussian)
            && ui.button("Edit as template").clicked()
        {
            self.options.template = if format == Format::Orca {
                export::ORCA
            } else {
                export::GAUSSIAN
            }
            .into();
            self.extension = format.extension().into();
            self.template_name.clear();
            self.options.bohr = false;
            self.options.format = Format::Custom;
        }
        if previous != (self.options.clone(), self.multi(), self.first) {
            self.message = None;
            self.preview = if self.multi() {
                viewer.export_frames(&self.options, self.first - 1, self.first - 1, 1)
            } else {
                self.data.write(&self.options)
            };
        }
        self.show_preview(ui);
    }

    fn show_preview(&self, ui: &mut egui::Ui) {
        ui.separator();
        ui.strong(if self.multi() {
            "Preview · first exported frame"
        } else {
            "Preview"
        });
        match &self.preview {
            Ok(text) => {
                let end = text.floor_char_boundary(12_000.min(text.len()));
                egui::ScrollArea::both()
                    .id_salt("export preview")
                    .max_height(190.)
                    .show(ui, |ui| {
                        ui.add(
                            egui::Label::new(egui::RichText::new(&text[..end]).monospace())
                                .extend()
                                .selectable(true),
                        );
                    });
                if end < text.len() {
                    ui.weak("Preview shortened. The file includes all rows.");
                }
            }
            Err(e) => {
                ui.colored_label(ui.visuals().error_fg_color, e);
            }
        }
    }

    fn custom(&mut self, ui: &mut egui::Ui, viewer: &mut Viewer) {
        ui.separator();
        ui.horizontal_wrapped(|ui| {
            egui::ComboBox::from_id_salt("load template")
                .selected_text("Load template")
                .show_ui(ui, |ui| {
                    for (title, source, ext, module) in [
                        ("Atoms and bonds", export::EXAMPLE, "txt", None),
                        ("ORCA", export::ORCA, "inp", Some(Builtin::Orca)),
                        ("Gaussian", export::GAUSSIAN, "gjf", Some(Builtin::Gaussian)),
                    ] {
                        if module.is_some_and(|m| !viewer.module_enabled(m)) {
                            continue;
                        }
                        if ui.selectable_label(false, title).clicked() {
                            self.options.template = source.into();
                            if module.is_some() {
                                self.options.bohr = false;
                            }
                            self.extension = ext.into();
                            self.template_name.clear();
                            self.confirm_delete = false;
                            self.message = None;
                        }
                    }
                    if !viewer.export_templates().is_empty() {
                        ui.separator();
                    }
                    for (name, t) in viewer.export_templates() {
                        if ui
                            .selectable_label(self.template_name == *name, name)
                            .clicked()
                        {
                            self.template_name = name.clone();
                            self.extension = t.extension.clone();
                            self.options = t.options();
                            self.confirm_delete = false;
                            self.message = None;
                        }
                    }
                });
            if ui
                .add(
                    egui::TextEdit::singleline(&mut self.template_name)
                        .id_salt("export template name")
                        .char_limit(64)
                        .hint_text("Template name")
                        .desired_width(144.),
                )
                .changed()
            {
                self.confirm_delete = false;
                self.message = None;
            }
            let name = self.template_name.trim();
            let saved = viewer.export_templates().contains_key(name);
            if ui
                .add_enabled(
                    !name.is_empty(),
                    egui::Button::new(if saved {
                        "Update template"
                    } else {
                        "Save template"
                    }),
                )
                .clicked()
            {
                let value = SavedTemplate::from_options(&self.extension, &self.options);
                self.message = Some(
                    viewer
                        .store_template(name, Some(value))
                        .map(|_| "Template saved".into()),
                );
                self.confirm_delete = false;
            }
            if saved && Icon::Delete.action(ui, "Delete template").clicked() {
                self.confirm_delete = true;
            }
        });
        if self.confirm_delete {
            ui.horizontal_wrapped(|ui| {
                if ui.button("Delete template").clicked() {
                    self.message = Some(
                        viewer
                            .store_template(&self.template_name, None)
                            .map(|_| "Template deleted".into()),
                    );
                    self.template_name.clear();
                    self.confirm_delete = false;
                }
                if ui.button("Keep template").clicked() {
                    self.confirm_delete = false;
                }
            });
        }
        egui::ScrollArea::vertical()
            .id_salt("template editor")
            .max_height(200.)
            .show(ui, |ui| {
                if ui
                    .add(
                        egui::TextEdit::multiline(&mut self.options.template)
                            .id_salt("export template source")
                            .font(egui::TextStyle::Monospace)
                            .char_limit(65536)
                            .desired_width(f32::INFINITY)
                            .desired_rows(7),
                    )
                    .changed()
                {
                    self.message = None;
                }
            });
        ui.collapsing("Template fields",|ui| {
            ui.label("Use {{name}}, {{comment}}, {{frame}}, {{frame0}}, {{atom_count}}, {{bond_count}}, {{charge}}, {{multiplicity}}, {{energy}} (Eh) or {{units}} anywhere. Place {{connectivity}} outside blocks.");
            ui.label("{{#atoms}} … {{/atoms}} repeats i, i0, id, type, atom_name, sybyl_type, symbol, atomic_number, mass, q, formal_charge, x, y, z.");
            ui.label("{{#bonds}} … {{/bonds}} repeats i, a, b, a_id, b_id, a_symbol, b_symbol, order, mdl_order, mol2_order and length. Use i0, a0, b0 for indices starting at zero.");
            ui.label("{{#cell}} … {{/cell}} repeats i, x, y, z for each cell vector.");
            ui.label("Examples  {{x:12.6}}   {{y:.4e}}   {{symbol:<3}}. Line breaks and spaces are preserved.");
        });
    }
}
