//! Set the source of energies for the open Multiple XYZ list.
use super::*;
use molviz_app::xyz_energy::XyzEnergyRule;

pub(super) struct EnergyDialog {
    rule: XyzEnergyRule,
    automatic: bool,
    name: String,
    confirm_delete: bool,
    preview: Option<Result<Preview, String>>,
    error: Option<String>,
}

struct Preview {
    values: Vec<f64>,
    matched: usize,
}

impl EnergyDialog {
    fn new(viewer: &Viewer) -> Self {
        let rule = viewer
            .xyz_energy_rule()
            .cloned()
            .unwrap_or_else(|| XyzEnergyRule {
                pattern: String::new(),
                unit: EnergyUnit::Hartree,
            });
        let name = viewer
            .xyz_energy_rules()
            .iter()
            .find(|(_, value)| *value == &rule)
            .map(|(key, _)| key.clone())
            .unwrap_or_default();
        let mut d = Self {
            rule,
            automatic: false,
            name,
            confirm_delete: false,
            preview: None,
            error: None,
        };
        if !d.rule.pattern.is_empty() {
            d.update(viewer);
        }
        d
    }

    fn update(&mut self, viewer: &Viewer) {
        self.preview = Some(
            viewer
                .preview_xyz_energies((!self.automatic).then_some(&self.rule))
                .map(|values| {
                    let matched = values.iter().filter(|v| v.is_finite()).count();
                    Preview { values, matched }
                }),
        );
    }

    fn library(&mut self, ui: &mut egui::Ui, viewer: &mut Viewer) -> bool {
        let mut loaded = false;
        ui.horizontal_wrapped(|ui| {
            egui::ComboBox::from_id_salt("xyz rule library")
                .selected_text("Load rule")
                .show_ui(ui, |ui| {
                    if viewer.xyz_energy_rules().is_empty() {
                        ui.weak("No saved rules");
                    }
                    for (name, rule) in viewer.xyz_energy_rules() {
                        if ui
                            .selectable_label(self.name == *name && self.rule == *rule, name)
                            .on_hover_text(format!("{} · {}", rule.unit.label(), rule.pattern))
                            .clicked()
                        {
                            self.rule = rule.clone();
                            self.name = name.clone();
                            loaded = true;
                        }
                    }
                });
            if ui
                .add(
                    egui::TextEdit::singleline(&mut self.name)
                        .char_limit(64)
                        .hint_text("Rule name")
                        .desired_width(140.),
                )
                .changed()
            {
                self.confirm_delete = false;
                self.error = None;
            }
            let name = self.name.trim();
            let existing = viewer.xyz_energy_rules().get(name);
            let saved = existing == Some(&self.rule);
            let label = if saved {
                "Saved"
            } else if existing.is_some() {
                "Update rule"
            } else {
                "Save rule"
            };
            if ui
                .add_enabled(
                    !saved && !name.is_empty() && !self.rule.pattern.is_empty(),
                    egui::Button::new(label),
                )
                .clicked()
            {
                self.error = viewer
                    .store_xyz_energy_rule(name, Some(self.rule.clone()))
                    .err();
                self.confirm_delete = false;
            }
            if viewer.xyz_energy_rules().contains_key(name)
                && ui
                    .button(if self.confirm_delete {
                        "Confirm deletion"
                    } else {
                        "Delete…"
                    })
                    .clicked()
            {
                if self.confirm_delete {
                    self.error = viewer.store_xyz_energy_rule(name, None).err();
                    if self.error.is_none() {
                        self.name.clear();
                    }
                    self.confirm_delete = false;
                } else {
                    self.confirm_delete = true;
                }
            }
        });
        loaded
    }

    fn fields(&mut self, ui: &mut egui::Ui, viewer: &mut Viewer) {
        let old = (self.automatic, self.rule.unit);
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(&mut self.automatic, false, "Regular expression");
            ui.selectable_value(&mut self.automatic, true, "Automatic");
        });
        let mut changed = false;
        let mut refresh = false;
        if !self.automatic {
            if self.library(ui, viewer) {
                changed = true;
                refresh = true;
            }
            ui.label("Match each XYZ comment. Use the group named energy, the first group, or the whole match if there are no groups.");
            changed |= ui
                .add(
                    egui::TextEdit::singleline(&mut self.rule.pattern)
                        .font(egui::TextStyle::Monospace)
                        .desired_width(f32::INFINITY)
                        .hint_text(r"E=(\S+)")
                        .char_limit(4096),
                )
                .changed();
            ui.horizontal_wrapped(|ui| {
                ui.label("Input unit");
                choice(
                    ui,
                    "xyz input energy unit",
                    &mut self.rule.unit,
                    &EnergyUnit::ALL,
                    |u| u.label(),
                );
                if ui
                    .button("Example")
                    .on_hover_text("Match E or energy followed by a number")
                    .clicked()
                {
                    self.rule.pattern = XyzEnergyRule::default().pattern;
                    self.name.clear();
                    changed = true;
                    refresh = true;
                }
                refresh |= ui.button("Preview").clicked();
            });
        } else {
            ui.label("Use the built-in XYZ energy reader for this file. Values are in Eh.");
        }
        changed |= old != (self.automatic, self.rule.unit);
        if changed {
            self.preview = None;
            self.error = None;
            self.confirm_delete = false;
        }
        if refresh || changed && (self.automatic || viewer.num_frames() <= 5000) {
            self.update(viewer);
        }
        ui.separator();
        match &self.preview {
            Some(Ok(p)) => p.show(ui, viewer),
            Some(Err(message)) => {
                ui.colored_label(ui.visuals().error_fg_color, message);
            }
            None => {
                ui.weak("Enter a pattern and preview the extracted energies before applying.");
            }
        }
        if let Some(message) = &self.error {
            ui.colored_label(ui.visuals().error_fg_color, message);
        }
    }
}

impl Preview {
    fn show(&self, ui: &mut egui::Ui, viewer: &Viewer) {
        let total = self.values.len();
        ui.strong(format!(
            "{} of {total} matched · {} missing",
            self.matched,
            total - self.matched
        ));
        ui.weak("Comment line · Energy (Eh) · Original comment");
        let height = ui.spacing().interact_size.y;
        egui::ScrollArea::vertical()
            .id_salt("xyz regex matches")
            .max_height(207.)
            .auto_shrink([false, true])
            .show_rows(ui, height, total, |ui, rows| {
                for i in rows {
                    let Some((line, comment)) = viewer.record_info(i) else {
                        continue;
                    };
                    let value = self.values[i];
                    let energy = if value.is_finite() {
                        format!("{value:.9}")
                    } else {
                        "missing".to_owned()
                    };
                    let text = format!(
                        "{} · {energy} · {}",
                        line + 1,
                        comment.chars().take(512).collect::<String>()
                    );
                    let mut label = egui::RichText::new(&text).monospace();
                    if !value.is_finite() {
                        label = label.weak();
                    }
                    ui.add_sized(
                        [ui.available_width(), height],
                        egui::Label::new(label).halign(egui::Align::Min).truncate(),
                    )
                    .on_hover_text(text);
                }
            });
    }
}

impl MolvizApp {
    pub(super) fn energy_pattern_button(&mut self, ui: &mut egui::Ui) {
        let rule = self.viewer.xyz_energy_rule();
        ui.horizontal(|ui| {
            if ui
                .button("Energy regex…")
                .on_hover_text("Extract energies from XYZ comments")
                .clicked()
            {
                self.player.playing = false;
                self.xyz_energy = Some(EnergyDialog::new(&self.viewer));
            }
            if let Some(rule) = rule {
                ui.label(rule.unit.label()).on_hover_text(&rule.pattern);
            }
        });
    }

    pub(super) fn energy_pattern_dialog(&mut self, ctx: &egui::Context) {
        let Some(d) = &mut self.xyz_energy else {
            return;
        };
        let size = ctx.content_rect().size();
        let rows = self.viewer.num_frames().min(7) as f32;
        let body = (size.y - 145.).clamp(90., 284. + 28. * rows);
        let mut close = false;
        let response =
            widgets::form_modal(egui::Id::unique("xyz energy"), size.y, body).show(ctx, |ui| {
                ui.set_width((size.x - 42.).clamp(210., 610.));
                ui.heading("Multiple XYZ · Energy");
                egui::ScrollArea::vertical()
                    .max_height(body)
                    .auto_shrink([false, false])
                    .show(ui, |ui| d.fields(ui, &mut self.viewer));
                ui.separator();
                ui.horizontal_wrapped(|ui| {
                    let ready = matches!(&d.preview, Some(Ok(p)) if d.automatic || p.matched > 0);
                    if ui.add_enabled(ready, egui::Button::new("Apply")).clicked() {
                        let rule = (!d.automatic).then(|| d.rule.clone());
                        match self.viewer.apply_xyz_energies(rule) {
                            Ok(()) => close = true,
                            Err(e) => d.error = Some(e),
                        }
                    }
                    close |= ui.button("Cancel").clicked();
                });
            });
        if close || response.should_close() {
            self.xyz_energy = None;
        }
    }
}
