use super::*;
use molviz_app::{SavedFragment, molecule_library};

const SAVED: &str = "My fragments";
const SMALL: &str = "Small molecules";

pub(super) struct Choice {
    pub name: String,
    category: String,
    pub fragment: SavedFragment,
    pub anchor: Option<usize>,
}

pub(super) struct Dialog {
    save: bool,
    selection: bool,
    anchor: usize,
    category: String,
    name: String,
    fragment: Option<SavedFragment>,
    confirm: bool,
    error: Option<String>,
}

impl EditorPane {
    pub(super) fn library_buttons(&mut self, ui: &mut egui::Ui) {
        let active = self.tool == Tool::Library;
        let label = self.placing.as_ref().filter(|_| active).map(|p| {
            let action = if p.anchor.is_some() {
                "Attach"
            } else {
                "Place"
            };
            format!("{action} · {}", p.name)
        });
        let title = label.as_deref().unwrap_or("Library");
        let button = Icon::Molecule.button(title).selected(active).truncate();
        let width = if active { 154. } else { 92. };
        if ui
            .add_sized([width, ui.spacing().interact_size.y], button)
            .accessible_name("Molecule library")
            .on_hover_text(
                label
                    .as_deref()
                    .unwrap_or("Small molecules, rings, cages and your saved fragments"),
            )
            .clicked()
        {
            self.finish();
            self.library_dialog = Some(Dialog::browse(self.placing.as_ref()));
        }
        let compact = ui.max_rect().width() < 790.;
        if ui
            .add_enabled(
                !self.model.is_empty(),
                Icon::Save.button(if compact { "" } else { "Save fragment" }),
            )
            .accessible_name("Save fragment")
            .on_hover_text("Save the selection or the whole structure as a fragment")
            .clicked()
        {
            self.finish();
            self.library_dialog = Some(Dialog::new_fragment(&self.model));
        }
    }

    pub(super) fn library_modal(&mut self, ctx: &egui::Context, viewer: &mut Viewer) {
        let Some(mut dialog) = self.library_dialog.take() else {
            return;
        };
        let size = ctx.content_rect().size();
        let max_height = (size.y - 115.).clamp(90., 570.);
        let height = max_height.min(if dialog.save { 175. } else { 430. });
        let mut close = false;
        let response = widgets::form_modal(
            egui::Id::unique("fragment library").with(dialog.save),
            size.y,
            height,
        )
        .show(ctx, |ui| {
            ui.set_width((size.x - 42.).clamp(210., 508.));
            ui.horizontal(|ui| {
                ui.heading(if dialog.save {
                    "Save fragment"
                } else {
                    "Molecule library"
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    close |= Icon::Close.action(ui, "Close library").clicked();
                });
            });
            ui.separator();
            egui::ScrollArea::vertical()
                .id_salt(("library options", dialog.save))
                .max_height(height)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    if dialog.save {
                        dialog.save_controls(ui, viewer, &self.model);
                    } else {
                        dialog.browse_controls(ui, viewer, self, height);
                    }
                    if let Some(message) = &dialog.error {
                        ui.colored_label(ui.visuals().error_fg_color, message);
                    }
                });
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                close |= ui.button("Cancel").clicked();
                if dialog.save {
                    let exists = viewer
                        .fragment_names()
                        .any(|name| name == dialog.name.trim());
                    let label = if exists && dialog.confirm {
                        "Confirm replacement"
                    } else if exists {
                        "Replace fragment"
                    } else {
                        "Save"
                    };
                    if ui
                        .add_enabled(!dialog.name.trim().is_empty(), Icon::Save.button(label))
                        .clicked()
                    {
                        if exists && !dialog.confirm {
                            dialog.confirm = true;
                        } else if let Err(message) = dialog.store(viewer, &self.model) {
                            dialog.error = Some(message);
                        }
                    }
                } else if let Some(fragment) = &dialog.fragment {
                    let separate = ui
                        .button("Place separately")
                        .on_hover_text("Click empty space in the editor")
                        .clicked();
                    let attach = ui
                        .add_enabled(!self.model.is_empty(), egui::Button::new("Attach to atom"))
                        .on_hover_text("Click a host atom or a terminal H to replace it")
                        .clicked();
                    if separate || attach {
                        self.placing = Some(Choice {
                            name: dialog.name.clone(),
                            category: dialog.category.clone(),
                            fragment: fragment.clone(),
                            anchor: attach.then_some(dialog.anchor),
                        });
                        self.choose(Tool::Library);
                        close = true;
                    }
                }
            });
        });
        if !close && !response.should_close() {
            self.library_dialog = Some(dialog);
        }
    }
}

impl Dialog {
    fn browse(choice: Option<&Choice>) -> Self {
        Self {
            save: false,
            selection: false,
            anchor: choice.map_or(0, |p| p.anchor.unwrap_or_else(|| p.fragment.anchor())),
            category: choice.map_or_else(|| SMALL.into(), |p| p.category.clone()),
            name: choice.map_or_else(String::new, |p| p.name.clone()),
            fragment: choice.map(|p| p.fragment.clone()),
            confirm: false,
            error: None,
        }
    }

    fn new_fragment(model: &StructureEditor) -> Self {
        Self {
            save: true,
            selection: !model.selection().is_empty(),
            anchor: model.selected().unwrap_or(0),
            ..Self::browse(None)
        }
    }

    fn store(&mut self, viewer: &mut Viewer, model: &StructureEditor) -> Result<(), String> {
        let fragment = model.capture_fragment(self.selection, self.anchor)?;
        self.name = self.name.trim().to_owned();
        viewer.store_fragment(&self.name, Some(&fragment))?;
        self.anchor = fragment.anchor();
        self.fragment = Some(fragment);
        self.save = false;
        self.category = SAVED.into();
        self.confirm = false;
        self.error = None;
        Ok(())
    }

    fn save_controls(&mut self, ui: &mut egui::Ui, viewer: &Viewer, model: &StructureEditor) {
        if ui
            .add(
                egui::TextEdit::singleline(&mut self.name)
                    .hint_text("Fragment name")
                    .desired_width(ui.available_width()),
            )
            .changed()
        {
            self.confirm = false;
            self.error = None;
        }
        ui.horizontal_wrapped(|ui| {
            let n = model.selection().len();
            ui.add_enabled_ui(n != 0, |ui| {
                ui.selectable_value(&mut self.selection, true, format!("Selection ({n})"));
            });
            ui.selectable_value(
                &mut self.selection,
                false,
                format!("Whole structure ({})", model.atom_count()),
            );
        });
        if self.selection && !model.selection().contains(&self.anchor) {
            self.anchor = model.selected().unwrap_or(0);
        }
        let n = if self.selection {
            model.selection().len()
        } else {
            model.atom_count()
        };
        atom_picker(
            ui,
            &mut self.anchor,
            n,
            |i| {
                if self.selection {
                    model.selection()[i]
                } else {
                    i
                }
            },
            |i| model.element(i),
        );
        ui.weak("The default attachment atom can be changed when placing the fragment.");
        if viewer.fragment_names().any(|name| name == self.name.trim()) {
            ui.colored_label(
                ui.visuals().warn_fg_color,
                "A fragment with this name already exists.",
            );
        }
    }

    fn browse_controls(
        &mut self,
        ui: &mut egui::Ui,
        viewer: &mut Viewer,
        pane: &mut EditorPane,
        height: f32,
    ) {
        ui.horizontal_wrapped(|ui| {
            for group in [SMALL, "Rings", "Bicyclic", "Polycyclic", SAVED] {
                if ui.selectable_label(group == self.category, group).clicked() {
                    self.category = group.into();
                    self.name.clear();
                    self.fragment = None;
                    self.confirm = false;
                    self.error = None;
                }
            }
        });
        let custom = self.category == SAVED;
        let names: Vec<_> = if custom {
            viewer.fragment_names().collect()
        } else {
            molecule_library()[&self.category]
                .keys()
                .map(String::as_str)
                .collect()
        };
        if names.is_empty() {
            ui.weak("Select atoms in the editor or save an entire structure.");
            if ui
                .add_enabled(
                    !pane.model.is_empty(),
                    Icon::Save.button("Save current fragment"),
                )
                .clicked()
            {
                *self = Self::new_fragment(&pane.model);
            }
            return;
        }
        let mut name = if names.contains(&self.name.as_str()) {
            self.name.as_str()
        } else {
            names[0]
        };
        egui::ScrollArea::vertical()
            .id_salt(("fragment list", &self.category))
            .max_height((height * 0.32).clamp(78., 170.))
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    for &key in &names {
                        if ui.selectable_label(name == key, key).clicked() {
                            name = key;
                        }
                    }
                });
            });
        if self.name != name || self.fragment.is_none() {
            let result = if custom {
                viewer.saved_fragment(name)
            } else {
                Ok(molecule_library()[&self.category][name].clone())
            };
            self.name = name.to_owned();
            self.confirm = false;
            self.error = None;
            self.fragment = match result {
                Ok(f) => {
                    self.anchor = f.anchor();
                    Some(f)
                }
                Err(message) => {
                    self.error = Some(message);
                    None
                }
            };
        }
        ui.separator();
        if let Some(f) = &self.fragment {
            ui.horizontal_wrapped(|ui| {
                ui.strong(&self.name);
                ui.weak(format!(
                    "{} atoms · {} bonds",
                    f.atom_count(),
                    f.bond_count()
                ));
            });
            if height > 270. {
                thumbnail(ui, f, &mut self.anchor, (height * 0.31).min(145.));
            }
            atom_picker(
                ui,
                &mut self.anchor,
                f.atom_count(),
                |i| i,
                |i| f.element(i),
            );
            ui.weak("Attach replaces a terminal H selected on either side. Other atoms form an additional single bond.");
        }
        if custom
            && ui
                .small_button(if self.confirm {
                    "Confirm deletion"
                } else {
                    "Delete fragment"
                })
                .clicked()
        {
            if !self.confirm {
                self.confirm = true;
            } else if let Err(message) = viewer.store_fragment(&self.name, None) {
                self.error = Some(message);
            } else {
                if pane
                    .placing
                    .as_ref()
                    .is_some_and(|p| p.category == SAVED && p.name == self.name)
                {
                    pane.placing = None;
                    pane.build_tool = Tool::AddAtom;
                    if pane.tool == Tool::Library {
                        pane.choose(Tool::AddAtom);
                    }
                }
                self.name.clear();
                self.fragment = None;
                self.confirm = false;
                self.error = None;
            }
        }
    }
}

fn atom_picker(
    ui: &mut egui::Ui,
    anchor: &mut usize,
    n: usize,
    id: impl Fn(usize) -> usize,
    element: impl Fn(usize) -> Element,
) {
    let label = |i| format!("{} · {}", i + 1, element(i).symbol());
    ui.horizontal_wrapped(|ui| {
        ui.label("Attachment atom");
        egui::ComboBox::from_id_salt("fragment atom")
            .selected_text(label(*anchor))
            .show_ui(ui, |ui| {
                egui::ScrollArea::vertical().max_height(190.).show_rows(
                    ui,
                    ui.spacing().interact_size.y,
                    n,
                    |ui, rows| {
                        for row in rows {
                            let i = id(row);
                            ui.selectable_value(anchor, i, label(i));
                        }
                    },
                );
            });
    });
}

fn thumbnail(ui: &mut egui::Ui, fragment: &SavedFragment, anchor: &mut usize, height: f32) {
    let (rect, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 5., ui.visuals().extreme_bg_color);
    let rotation = glam::Quat::from_rotation_y(0.48) * glam::Quat::from_rotation_x(0.32);
    let mut bounds = Rect::NOTHING;
    let points: Vec<_> = fragment
        .positions()
        .iter()
        .map(|&p| {
            let p = rotation * Vec3::from(p);
            let xy = pos2(p.x, -p.y);
            bounds.extend_with(xy);
            xy
        })
        .collect();
    let scale = ((rect.width() - 34.) / bounds.width().max(1.))
        .min((height - 34.) / bounds.height().max(1.));
    let point = |i: usize| rect.center() + (points[i] - bounds.center()) * scale;
    if response.clicked()
        && let Some(p) = response.interact_pointer_pos()
    {
        let distance = |i| point(i).distance_sq(p);
        if let Some(i) = (0..points.len()).min_by(|&a, &b| distance(a).total_cmp(&distance(b)))
            && distance(i) < 225.
        {
            *anchor = i;
        }
    }
    for [a, b] in fragment.bonds() {
        painter.line_segment([point(a), point(b)], (2., ui.visuals().weak_text_color()));
    }
    for i in 0..points.len() {
        let e = fragment.element(i);
        let [r, g, b] = e.color();
        let radius = if e == Element(1) { 4. } else { 6. };
        painter.circle(
            point(i),
            radius,
            Color32::from_rgb(r, g, b),
            (1., Color32::from_gray(110)),
        );
    }
    painter.circle_stroke(
        point(*anchor),
        10.,
        (2., ui.visuals().selection.stroke.color),
    );
    response.on_hover_text("Click an atom to use as the attachment point");
}
