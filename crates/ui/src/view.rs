//! Live view controls. On narrow screens the controls dock below the viewport.
use super::*;
use glam::Quat;
use molviz_app::{Appearance, ViewPreset};
use molviz_render::Lighting;

use molviz_app::view::{BUILTIN_VIEWS as EXAMPLES, builtin_view};

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash)]
enum Tab {
    #[default]
    Style,
    Colors,
    Saved,
}

struct CameraTurn {
    from: Quat,
    to: Quat,
    last: Quat,
    since: f64,
    fit: bool,
}

#[derive(PartialEq, Eq)]
enum ViewSource {
    Builtin,
    Saved,
    #[cfg(feature = "plugins")]
    Extension(String),
}

#[derive(Default)]
pub(super) struct ViewPanel {
    pub open: bool,
    pub toolbar_selector: bool,
    tab: Tab,
    active: Option<(ViewSource, String, ViewPreset)>,
    startup_checked: bool,
    all_elements: bool,
    element_search: String,
    selected_element: Option<Element>,
    name: String,
    with_camera: bool,
    delete: Option<String>,
    error: Option<String>,
    saved: bool,
    pasted: String,
    turn: Option<CameraTurn>,
    pub import: Option<ImportView>,
    pub export: Option<ExportView>,
}

impl ViewPanel {
    /// The toolbar and the narrow/attached panel share a single selector.
    pub fn selector(
        &mut self,
        ui: &mut egui::Ui,
        viewer: &mut Viewer,
        library: Option<&Viewer>,
        width: f32,
    ) {
        let store = library.unwrap_or(viewer);
        if !self.startup_checked && self.active.is_none() {
            self.active = store
                .default_builtin_view()
                .and_then(|n| {
                    builtin_view(n)
                        .ok()
                        .map(|p| (ViewSource::Builtin, n.to_owned(), p))
                })
                .or_else(|| {
                    store.default_view().and_then(|n| {
                        store
                            .view_preset(n)
                            .ok()
                            .map(|p| (ViewSource::Saved, n.to_owned(), p))
                    })
                });
            self.startup_checked = true;
        }
        let active = self
            .active
            .as_ref()
            .filter(|(_, _, view)| view.matches_appearance(viewer))
            .map(|(source, name, _)| (source, name.as_str()));
        let mut load = None;
        let mut model = None;
        egui::ComboBox::from_id_salt("view selector")
            .width(width)
            .height(360.)
            .truncate()
            .selected_text(active.map_or(viewer.style().label(), |(_, label)| label))
            .show_ui(ui, |ui| {
                ui.weak("Model");
                for style in AtomStyle::ALL {
                    if ui
                        .selectable_label(
                            active.is_none() && style == viewer.style(),
                            style.label(),
                        )
                        .clicked()
                    {
                        model = Some(style);
                    }
                }
                ui.separator();
                ui.weak("Built-in views");
                for (title, _, tip) in EXAMPLES {
                    if ui
                        .selectable_label(active == Some((&ViewSource::Builtin, title)), title)
                        .on_hover_text(tip)
                        .clicked()
                    {
                        load = Some((title.to_owned(), builtin_view(title), ViewSource::Builtin));
                    }
                }
                #[cfg(feature = "plugins")]
                {
                    let views = store.active_extensions(molviz_app::extensions::Kind::View);
                    if !views.is_empty() {
                        ui.separator();
                        ui.weak("User modules");
                    }
                    for m in views {
                        let selected =
                            matches!(active, Some((ViewSource::Extension(id), _)) if *id == m.id);
                        if ui
                            .add_enabled(
                                viewer.num_atoms() > 0,
                                egui::Button::selectable(selected, &m.name),
                            )
                            .on_hover_text(&m.id)
                            .clicked()
                        {
                            let preset = viewer
                                .export_structure()
                                .and_then(|s| store.run_extension(&m, &s))
                                .and_then(|text| ViewPreset::from_toml(&text));
                            load = Some((m.name, preset, ViewSource::Extension(m.id)));
                        }
                    }
                }
                let names = store.view_names();
                if !names.is_empty() {
                    ui.separator();
                    ui.weak("Saved views");
                }
                for name in names {
                    if ui
                        .selectable_label(
                            active == Some((&ViewSource::Saved, name.as_str())),
                            &name,
                        )
                        .clicked()
                    {
                        let preset = store.view_preset(&name);
                        load = Some((name, preset, ViewSource::Saved));
                    }
                }
            })
            .response
            .on_hover_text("Model, built-in and saved views");
        if let Some(style) = model {
            viewer.set_style(style);
            self.active = None;
        }
        if let Some((name, result, source)) = load {
            match result {
                Ok(view) => {
                    self.turn = None;
                    self.with_camera = view.includes_camera();
                    self.name = if source == ViewSource::Saved {
                        name.clone()
                    } else {
                        String::new()
                    };
                    self.saved = false;
                    self.error = None;
                    self.delete = None;
                    viewer.apply_view(&view);
                    self.active = Some((source, name, view));
                }
                Err(e) => viewer.error = Some(e),
            }
        }
    }

    fn element_choices(&mut self, ui: &mut egui::Ui, viewer: &Viewer) -> Vec<Element> {
        let present = present_elements(viewer);
        ui.horizontal_wrapped(|ui| {
            if !present.is_empty() {
                ui.selectable_value(&mut self.all_elements, false, "In structure");
                ui.selectable_value(&mut self.all_elements, true, "All 118 + X");
            }
            if self.all_elements || present.is_empty() {
                ui.add(
                    egui::TextEdit::singleline(&mut self.element_search)
                        .hint_text("Symbol or atomic number")
                        .desired_width(ui.available_width().max(145.)),
                );
            }
        });
        if !self.all_elements && !present.is_empty() {
            return present;
        }
        let elements = matching_elements(&self.element_search);
        if elements.is_empty() {
            ui.weak("No matching element");
        }
        elements
    }

    pub fn from_startup(import: Option<ImportView>, export: Option<ExportView>) -> Self {
        Self {
            import,
            export,
            ..Default::default()
        }
    }

    pub fn new_document(&mut self) {
        self.turn = None;
        self.name.clear();
        self.pasted.clear();
        self.delete = None;
        self.error = None;
        self.saved = false;
        self.element_search.clear();
    }

    pub fn turning(&self) -> bool {
        self.turn.is_some()
    }

    fn destination(&self, viewer: &Viewer) -> Quat {
        self.turn.as_ref().map_or(viewer.camera.rotation, |t| t.to)
    }

    fn start_turn(&mut self, ui: &egui::Ui, viewer: &Viewer, to: Quat, fit: bool) {
        let from = viewer.camera.rotation;
        self.turn = Some(CameraTurn {
            from,
            to,
            last: from,
            since: ui.input(|i| i.time),
            fit,
        });
        ui.ctx().request_repaint();
    }

    fn advance_turn(&mut self, viewer: &mut Viewer, now: f64) -> bool {
        let Some(mut turn) = self.turn.take() else {
            return false;
        };
        // A direct mouse or touch gesture always has priority.
        if turn.last != viewer.camera.rotation {
            return false;
        }
        let t = ((now - turn.since) / 0.22).clamp(0., 1.) as f32;
        if turn.fit {
            viewer.reset_view();
        }
        if t >= 1. {
            viewer.camera.rotation = turn.to;
            return false;
        }
        let eased = t * t * (3. - 2. * t);
        turn.last = turn.from.slerp(turn.to, eased).normalize();
        viewer.camera.rotation = turn.last;
        self.turn = Some(turn);
        true
    }

    pub fn show(&mut self, ui: &mut egui::Ui, viewer: &mut Viewer) {
        self.panel(ui, viewer, None);
    }

    /// Drafts and results own their cameras but save into the main viewer's library.
    #[cfg(feature = "editor")]
    pub fn show_attached(
        &mut self,
        ui: &mut egui::Ui,
        viewer: &mut Viewer,
        library: &mut Viewer,
        open: &mut bool,
    ) {
        std::mem::swap(open, &mut self.open);
        self.panel(ui, viewer, Some(library));
        std::mem::swap(open, &mut self.open);
    }

    fn panel(&mut self, ui: &mut egui::Ui, viewer: &mut Viewer, library: Option<&mut Viewer>) {
        if self.turning() && self.advance_turn(viewer, ui.input(|i| i.time)) {
            ui.ctx().request_repaint();
        }
        if !self.open {
            return;
        }
        let w = ui.available_width();
        let h = ui.available_height();
        if w >= 700. || (w >= 560. && h < 450.) {
            egui::Panel::right("view controls")
                .resizable(false)
                .exact_size(286.)
                .show(ui, |ui| self.contents(ui, viewer, library));
        } else {
            egui::Panel::bottom("view tray")
                .resizable(true)
                .default_size((h * 0.42).min(325.))
                .size_range((h * 0.3).min(130.)..=(h * 0.62).min(500.))
                .show(ui, |ui| self.contents(ui, viewer, library));
        }
    }

    fn contents(&mut self, ui: &mut egui::Ui, viewer: &mut Viewer, library: Option<&mut Viewer>) {
        let touch = ui.spacing().interact_size.y > 28.;
        ui.spacing_mut().interact_size.y = if touch { 32. } else { 26. };
        ui.spacing_mut().button_padding = vec2(5., 4.);
        ui.spacing_mut().item_spacing = vec2(5., 6.);
        ui.add_space(3.);
        let width = ui.available_width();
        ui.horizontal(|ui| {
            for (tab, icon, label) in [
                (Tab::Style, Icon::Molecule, "Style"),
                (Tab::Colors, Icon::Palette, "Colors"),
                (Tab::Saved, Icon::Save, "Saved"),
            ] {
                let text = if width < 255. && self.tab != tab {
                    ""
                } else {
                    label
                };
                if ui
                    .add(icon.tab(text, self.tab == tab))
                    .accessible_name(label)
                    .on_hover_text(label)
                    .clicked()
                {
                    self.tab = tab;
                    self.error = None;
                    self.saved = false;
                    self.delete = None;
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if Icon::Close.action(ui, "Close view controls").clicked() {
                    self.open = false;
                }
            });
        });
        ui.separator();
        if self.tab != Tab::Saved && (library.is_some() || !self.toolbar_selector) {
            self.selector(ui, viewer, library.as_deref(), ui.available_width() - 3.);
        }
        egui::ScrollArea::vertical()
            .id_salt(("view options", self.tab))
            .auto_shrink([false, true])
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                match self.tab {
                    Tab::Style => self.style(ui, viewer),
                    Tab::Colors => self.colors(ui, viewer),
                    Tab::Saved => self.presets(ui, viewer, library),
                }
                ui.add_space(4.);
            });
    }

    fn element_settings(&mut self, ui: &mut egui::Ui, viewer: &Viewer, a: &mut Appearance) {
        let choices = self.element_choices(ui, viewer);
        if choices.is_empty() {
            return;
        }
        let selected = self
            .selected_element
            .filter(|e| choices.contains(e))
            .unwrap_or(choices[0]);
        let mut e = selected;
        egui::ScrollArea::vertical()
            .id_salt("element symbols")
            .max_height(94.)
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = vec2(3., 3.);
                    for atom in choices {
                        let label = atom.symbol();
                        let button = egui::Button::selectable(e == atom, label);
                        if ui
                            .add_sized([32., 25.], button)
                            .on_hover_text(if atom == Element::UNKNOWN {
                                "X · virtual site or unknown element".to_owned()
                            } else {
                                format!("{} · {label}", atom.0)
                            })
                            .clicked()
                        {
                            e = atom;
                        }
                    }
                });
            });
        self.selected_element = Some(e);
        let symbol = e.symbol();
        ui.push_id(("appearance", symbol), |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.strong(symbol);
                let mut color = viewer.element_color(e);
                if ui.color_edit_button_srgb(&mut color).changed() {
                    a.element_colors.insert(symbol.into(), color);
                }
                let mut visible = !a.hidden_elements.contains(symbol);
                if ui.checkbox(&mut visible, "Visible").changed() {
                    if visible {
                        a.hidden_elements.remove(symbol);
                    } else {
                        a.hidden_elements.insert(symbol.into());
                    }
                }
                let mut bonds = !a.unbonded_elements.contains(symbol);
                if ui
                    .checkbox(&mut bonds, "Bonds")
                    .on_hover_text("Show bonds touching this element when enabled globally")
                    .changed()
                {
                    if bonds {
                        a.unbonded_elements.remove(symbol);
                    } else {
                        a.unbonded_elements.insert(symbol.into());
                    }
                }
            });
            let mut model = a.element_styles.get(symbol).copied();
            egui::ComboBox::from_id_salt("element model")
                .width(ui.available_width())
                .selected_text(model.map_or_else(
                    || format!("Global · {}", viewer.style().label()),
                    |s| s.label().into(),
                ))
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut model, None, "Use global model");
                    for style in AtomStyle::ALL {
                        ui.selectable_value(&mut model, Some(style), style.label());
                    }
                });
            if let Some(style) = model {
                a.element_styles.insert(symbol.into(), style);
            } else {
                a.element_styles.remove(symbol);
            }
            let mut size = a.element_scales.get(symbol).copied().unwrap_or(1.);
            scale(ui, "Size", &mut size, 0.2..=2.5);
            if size == 1. {
                a.element_scales.remove(symbol);
            } else {
                a.element_scales.insert(symbol.into(), size);
            }
            let mut factor = a.covalent_factor(e);
            ui.add_enabled_ui(
                e != Element::UNKNOWN && !viewer.has_explicit_bonds(),
                |ui| {
                    scale(ui, "Limit", &mut factor, 0.1..=3.);
                },
            );
            if factor != a.covalent_factor(e) {
                if factor == a.covalent_scale {
                    a.covalent_scales.remove(symbol);
                } else {
                    a.covalent_scales.insert(symbol.into(), factor);
                }
            }
            if viewer.has_explicit_bonds() {
                ui.weak("Stored connectivity takes priority.");
            } else if e == Element::UNKNOWN {
                ui.weak("X sites have no inferred bonds.");
            } else {
                ui.weak(format!(
                    "{} covalent radius · {:.3} Å",
                    symbol,
                    e.covalent_radius() * factor
                ));
            }
            ui.horizontal_wrapped(|ui| {
                if ui.small_button(format!("Reset {symbol}")).clicked() {
                    a.reset_element(symbol);
                }
                if ui
                    .small_button("Reset all elements")
                    .on_hover_text("Use the global style, colors and bond limit for every element")
                    .clicked()
                {
                    a.clear_element_overrides();
                }
            });
        });
    }

    fn style(&mut self, ui: &mut egui::Ui, viewer: &mut Viewer) {
        let mut a = viewer.appearance().clone();
        let w = (ui.available_width() - ui.spacing().item_spacing.x) * 0.5;
        for row in AtomStyle::ALL.chunks(2) {
            ui.horizontal(|ui| {
                for &style in row {
                    if ui
                        .add_sized(
                            [w, 33.],
                            egui::Button::new((style_icon(style), style.label()))
                                .gap(4.)
                                .selected(viewer.style() == style)
                                .corner_radius(6.),
                        )
                        .clicked()
                    {
                        viewer.set_style(style);
                    }
                }
            });
        }
        ui.add_space(4.);
        scale(ui, "Atoms", &mut a.atom_scale, 0.2..=2.5);
        if viewer.style() != AtomStyle::Spacefill || !a.element_styles.is_empty() {
            ui.horizontal(|ui| {
                ui.checkbox(&mut a.show_bonds, "Bonds");
                ui.add_enabled_ui(a.show_bonds, |ui| {
                    scale_in_row(ui, &mut a.bond_scale, 0.1..=3.);
                });
            });
        }
        ui.add_enabled_ui(!viewer.has_explicit_bonds(), |ui| {
            scale(ui, "Bond limit", &mut a.covalent_scale, 0.1..=3.);
        }).response.on_hover_text(if viewer.has_explicit_bonds() {
            "Using the stored connection table"
        } else {
            "Scale each covalent radius before adding the 0.45 Å tolerance. Element limits override this setting."
        });
        ui.collapsing("Elements", |ui| {
            self.element_settings(ui, viewer, &mut a);
        });
        ui.horizontal(|ui| {
            ui.label("Labels");
            egui::ComboBox::from_id_salt("view labels")
                .selected_text(viewer.labels.label())
                .width(ui.available_width() - 4.)
                .show_ui(ui, |ui| {
                    for choice in std::iter::once(Labels::None).chain(Labels::CHOICES) {
                        if choice != Labels::Charges || !viewer.charge_sets().is_empty() {
                            ui.selectable_value(&mut viewer.labels, choice, choice.label());
                        }
                    }
                });
        });
        if viewer.labels != Labels::None {
            scale(ui, "Text size", &mut a.label_scale, 0.6..=2.);
        }
        ui.horizontal_wrapped(|ui| {
            if ui.add(Icon::Axes.tab("Axes", a.axes)).clicked() {
                a.axes = !a.axes;
            }
            ui.checkbox(&mut a.orthographic, "Orthographic")
                .on_hover_text("Parallel projection without perspective foreshortening");
            if viewer.cell().is_some() {
                ui.checkbox(&mut viewer.show_cell, "Cell");
            }
            if viewer.mode().is_some() {
                ui.checkbox(&mut viewer.show_arrows, "Arrows");
            }
        });
        ui.separator();
        ui.horizontal(|ui| {
            ui.label("Camera");
            for (label, axis) in [
                ("X", Vec3::X),
                ("Y", Vec3::Y),
                ("Z", Vec3::Z),
                ("Iso", Vec3::ONE.normalize()),
            ] {
                if ui
                    .add_sized([34., 26.], egui::Button::new(label))
                    .on_hover_text("Align view; click again for the opposite side")
                    .clicked()
                {
                    let to = axis_rotation(self.destination(viewer), axis);
                    self.start_turn(ui, viewer, to, true);
                }
            }
            if Icon::Fit.action(ui, "Fit to window").clicked() {
                viewer.reset_view();
            }
        });
        ui.horizontal(|ui| {
            ui.label("Roll");
            for degrees in [-90_i32, -15, 15, 90] {
                if ui.button(format!("{degrees:+}°")).clicked() {
                    let mut camera = viewer.camera.clone();
                    camera.rotation = self.destination(viewer);
                    camera.roll((degrees as f32).to_radians());
                    self.start_turn(ui, viewer, camera.rotation, false);
                }
            }
        });
        ui.separator();
        ui.horizontal(|ui| {
            if ui
                .add(Icon::Reset.button("Reset style"))
                .on_hover_text("Restore default appearance and palette")
                .clicked()
            {
                viewer.set_style(AtomStyle::default());
                viewer.labels = Labels::None;
                viewer.set_coloring(Coloring::Element);
                viewer.show_cell = true;
                viewer.show_arrows = false;
                a = Appearance::default();
            }
            if ui.add(Icon::Save.button("Save view")).clicked() {
                self.tab = Tab::Saved;
                self.saved = false;
            }
        });
        viewer.set_appearance(a);
    }

    fn colors(&mut self, ui: &mut egui::Ui, viewer: &mut Viewer) {
        let mut a = viewer.appearance().clone();
        ui.horizontal(|ui| {
            ui.label("Background");
            let mut rgb = viewer.background().unwrap_or_else(|| background(ui));
            if ui.color_edit_button_srgb(&mut rgb).changed() {
                a.background = Some(rgb);
            }
            for (name, c) in [
                ("White", [255, 255, 255]),
                ("Slate", [24, 30, 42]),
                ("Black", [0, 0, 0]),
            ] {
                if swatch(ui, c, name, a.background == Some(c)) {
                    a.background = Some(c);
                }
            }
            if Icon::Reset.action(ui, "Use style background").clicked() {
                a.background = None;
            }
        });
        if a.show_bonds && viewer.style() != AtomStyle::Spacefill {
            ui.horizontal(|ui| {
                ui.label("Bonds");
                let mut color = a.bond_color.unwrap_or([107, 111, 125]);
                if ui.color_edit_button_srgb(&mut color).changed() {
                    a.bond_color = Some(color);
                }
                if ui
                    .selectable_label(a.bond_color.is_none(), "Auto")
                    .clicked()
                {
                    a.bond_color = None;
                }
                if ui
                    .selectable_label(a.bond_color.is_some(), "Solid")
                    .clicked()
                {
                    a.bond_color = Some(color);
                }
            });
        }
        ui.separator();
        lighting_controls(ui, &mut a.lighting);
        if !viewer.volume_fields().is_empty() {
            ui.separator();
            let mut surface = viewer.volume_options().style;
            ui.horizontal(|ui| {
                ui.label("Positive");
                ui.color_edit_button_srgb(&mut surface.positive);
                ui.label("Negative");
                ui.color_edit_button_srgb(&mut surface.negative);
            });
            scale(ui, "Opacity", &mut surface.opacity, 0.0..=1.);
            if surface != viewer.volume_options().style {
                a.surface = Some(surface);
            }
        }
        ui.separator();
        if !viewer.charge_sets().is_empty() {
            let mut by = viewer.coloring();
            let label = match by {
                Coloring::Element => "Element",
                Coloring::Charge(i) => viewer
                    .charge_sets()
                    .get(i)
                    .map_or("Element", |s| s.scheme.as_str()),
            };
            ui.horizontal(|ui| {
                ui.label("Color by");
                egui::ComboBox::from_id_salt("view scheme")
                    .width(ui.available_width() - 4.)
                    .selected_text(label)
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut by, Coloring::Element, "Element");
                        for (i, s) in viewer.charge_sets().iter().enumerate() {
                            ui.selectable_value(
                                &mut by,
                                Coloring::Charge(i),
                                format!("{} charges", s.scheme),
                            );
                        }
                    });
            });
            viewer.set_coloring(by);
        }
        ui.strong("Element colors");
        if viewer.coloring() != Coloring::Element {
            ui.weak("Switch Color by to Element to see the palette.");
        }
        {
            for row in self.element_choices(ui, viewer).chunks(3) {
                ui.horizontal(|ui| {
                    for &e in row {
                        ui.push_id(e.0, |ui| {
                            let mut rgb = viewer.element_color(e);
                            if ui.color_edit_button_srgb(&mut rgb).changed() {
                                a.element_colors.insert(e.symbol().to_owned(), rgb);
                            }
                            if ui
                                .add_sized([31., 24.], egui::Button::new(e.symbol()).frame(false))
                                .on_hover_text("Restore element color")
                                .clicked()
                            {
                                a.element_colors.remove(e.symbol());
                            }
                        });
                    }
                });
            }
        }
        ui.separator();
        if ui.add(Icon::Reset.button("Reset colors")).clicked() {
            a.background = None;
            a.bond_color = None;
            a.element_colors.clear();
            a.lighting = Lighting::default();
            a.surface = None;
            viewer.set_coloring(Coloring::Element);
        }
        viewer.set_appearance(a);
    }

    fn presets(&mut self, ui: &mut egui::Ui, viewer: &mut Viewer, library: Option<&mut Viewer>) {
        // Save the requested orientation even if the user reached Saved mid-turn.
        self.advance_turn(viewer, f64::INFINITY);
        let names = library.as_deref().unwrap_or(viewer).view_names();
        let exists = names.iter().any(|name| name == self.name.trim());
        let mut save = false;
        ui.horizontal(|ui| {
            let edit = ui.add(
                egui::TextEdit::singleline(&mut self.name)
                    .hint_text("View name")
                    .char_limit(64)
                    .desired_width((ui.available_width() - 83.).max(60.)),
            );
            if edit.changed() {
                self.saved = false;
                self.delete = None;
                self.error = None;
            }
            let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            let label = if exists { "Update" } else { "Save" };
            save = ui
                .add_enabled(!self.name.trim().is_empty(), Icon::Save.button(label))
                .clicked()
                || (enter && !exists);
        });
        if ui
            .checkbox(&mut self.with_camera, "Include camera")
            .on_hover_text("Save orientation, pan and zoom relative to the molecule")
            .changed()
        {
            self.saved = false;
        }
        let view_to_save = save.then(|| viewer.capture_view(self.with_camera));
        let store = library.unwrap_or(&mut *viewer);
        if let Some(view) = view_to_save {
            let result = store.save_view_preset(&self.name, &view);
            self.saved = result.is_ok();
            self.error = result.err();
            if self.saved {
                self.active = Some((ViewSource::Saved, self.name.trim().to_owned(), view));
            }
        }
        if self.saved {
            ui.weak("View saved");
        }
        ui.separator();
        let mut load = None;
        ui.horizontal(|ui| {
            let width = (ui.available_width() - 2. * ui.spacing().item_spacing.x) / 3.;
            for (index, (title, data, tip)) in EXAMPLES.into_iter().enumerate() {
                if example_button(ui, width, index, title)
                    .on_hover_text(tip)
                    .clicked()
                {
                    let preset = ViewPreset::from_toml(data).expect("tested built-in view");
                    let name = title.to_owned();
                    self.name = if names.contains(&name) {
                        String::new()
                    } else {
                        name
                    };
                    self.saved = false;
                    self.delete = None;
                    self.error = None;
                    self.with_camera = false;
                    self.active = Some((ViewSource::Builtin, title.to_owned(), preset.clone()));
                    load = Some(preset);
                }
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.weak("Startup");
            let selected = store
                .default_builtin_view()
                .or_else(|| store.default_view())
                .unwrap_or("Default");
            egui::ComboBox::from_id_salt("startup view")
                .width((ui.available_width() - 5.).max(105.))
                .truncate()
                .selected_text(selected.to_owned())
                .show_ui(ui, |ui| {
                    if ui
                        .selectable_label(
                            store.default_builtin_view().is_none()
                                && store.default_view().is_none(),
                            "Default",
                        )
                        .clicked()
                    {
                        self.error = store.set_default_view(None).err();
                    }
                    for (title, _, _) in EXAMPLES {
                        if ui
                            .selectable_label(store.default_builtin_view() == Some(title), title)
                            .clicked()
                        {
                            self.error = store.set_default_builtin_view(Some(title)).err();
                        }
                    }
                    if !names.is_empty() {
                        ui.separator();
                        ui.weak("Saved views");
                    }
                    for name in &names {
                        if ui
                            .selectable_label(store.default_view() == Some(name), name)
                            .clicked()
                        {
                            self.error = store.set_default_view(Some(name)).err();
                        }
                    }
                });
        });
        if !names.is_empty() {
            ui.separator();
        }
        for name in names {
            let is_default = store.default_view() == Some(&name);
            ui.push_id(&name, |ui| {
                ui.horizontal(|ui| {
                    let preset = store.view_preset(&name);
                    let camera = preset.as_ref().is_ok_and(|v| v.includes_camera());
                    let icon = if camera { Icon::View } else { Icon::Palette };
                    let selected = name == self.name;
                    let width = (ui.available_width() - 76.).max(50.);
                    let b = icon.tab(&name, selected).truncate();
                    if ui
                        .add_sized([width, 28.], b)
                        .on_hover_text(format!("Load {name}"))
                        .clicked()
                    {
                        self.error = None;
                        self.delete = None;
                        self.saved = false;
                        match preset {
                            Ok(preset) => {
                                self.active =
                                    Some((ViewSource::Saved, name.clone(), preset.clone()));
                                load = Some(preset);
                                self.name = name.clone();
                                self.with_camera = camera;
                            }
                            Err(e) => self.error = Some(e),
                        }
                    }
                    if ui
                        .add(Icon::Star.tab("", is_default))
                        .on_hover_text(if is_default {
                            "Clear startup style"
                        } else {
                            "Use style on startup"
                        })
                        .clicked()
                    {
                        self.error = store
                            .set_default_view((!is_default).then_some(name.as_str()))
                            .err();
                    }
                    if Icon::Delete.action(ui, "Delete view").clicked() {
                        self.delete = Some(name.clone());
                    }
                });
                if self.delete.as_ref() == Some(&name) {
                    ui.horizontal(|ui| {
                        if ui.button("Delete view").clicked() {
                            self.error = store.delete_view(&name).err();
                            if matches!(&self.active, Some((ViewSource::Saved, n, _)) if *n == name)
                            {
                                self.active = None;
                            }
                            self.delete = None;
                            self.saved = false;
                            if self.name == name {
                                self.name.clear();
                            }
                        }
                        if ui.button("Cancel").clicked() {
                            self.delete = None;
                        }
                    });
                }
            });
        }
        if !store.view_names().is_empty() {
            ui.separator();
        }
        if let Some(preset) = load {
            viewer.apply_view(&preset);
        }
        ui.horizontal(|ui| {
            if let Some(import) = &mut self.import
                && ui.add(Icon::Folder.button("Import")).clicked()
            {
                self.error = None;
                self.saved = false;
                match import() {
                    Ok(Some((name, data))) => match ViewPreset::from_toml(&data) {
                        Ok(view) => {
                            self.with_camera = view.includes_camera();
                            viewer.apply_view(&view);
                            self.name = name;
                        }
                        Err(e) => self.error = Some(e),
                    },
                    Ok(None) => {}
                    Err(e) => self.error = Some(e),
                }
            }
            if let Some(export) = &mut self.export
                && ui
                    .add(Icon::Save.button("Export"))
                    .on_hover_text("Export current view as TOML")
                    .clicked()
            {
                self.error = viewer
                    .capture_view(self.with_camera)
                    .to_toml()
                    .and_then(|s| export(&s))
                    .err();
            }
        });
        if self.import.is_none() || self.export.is_none() {
            ui.collapsing("Transfer settings", |ui| {
                if ui.button("Copy view").clicked() {
                    match viewer.capture_view(self.with_camera).to_toml() {
                        Ok(data) => ui.ctx().copy_text(data),
                        Err(e) => self.error = Some(e),
                    }
                }
                ui.add(
                    egui::TextEdit::multiline(&mut self.pasted)
                        .hint_text("Paste view TOML")
                        .desired_rows(3),
                );
                if ui
                    .add_enabled(!self.pasted.is_empty(), egui::Button::new("Load"))
                    .clicked()
                {
                    match ViewPreset::from_toml(&self.pasted) {
                        Ok(view) => {
                            self.with_camera = view.includes_camera();
                            viewer.apply_view(&view);
                            self.name.clear();
                            self.pasted.clear();
                            self.error = None;
                            self.saved = false;
                        }
                        Err(e) => self.error = Some(e),
                    }
                }
            });
        }
        if let Some(error) = &self.error {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
    }
}

fn example_button(
    ui: &mut egui::Ui,
    width: f32,
    index: usize,
    title: &'static str,
) -> egui::Response {
    let (background, text, left, right) = match index {
        0 => (
            Color32::WHITE,
            Color32::BLACK,
            Color32::from_gray(78),
            Color32::from_rgb(220, 48, 47),
        ),
        1 => (
            Color32::from_rgb(15, 23, 38),
            Color32::WHITE,
            Color32::from_rgb(51, 179, 185),
            Color32::from_gray(224),
        ),
        _ => (
            Color32::from_rgb(242, 245, 249),
            Color32::BLACK,
            Color32::from_rgb(39, 114, 211),
            Color32::from_rgb(237, 110, 50),
        ),
    };
    let preview = egui::Atom::paint(vec2(21., 20.), move |ui, args| {
        let c = args.rect.center();
        let a = c - vec2(5., -2.);
        let b = c + vec2(5., -2.);
        let p = ui.painter();
        if index != 2 {
            p.line_segment([a, b], (2.5, text));
        }
        for (center, color) in [(a, left), (b, right)] {
            p.circle_filled(center, if index == 2 { 5.4 } else { 4.3 }, color);
            p.circle_filled(
                center - Vec2::splat(1.3),
                1.4,
                Color32::from_white_alpha(100),
            );
        }
    });
    let label = egui::RichText::new(title).color(text);
    ui.add_sized(
        [width, 35.],
        egui::Button::new((preview, label))
            .gap(3.)
            .fill(background)
            .corner_radius(6.),
    )
}

fn lighting_controls(ui: &mut egui::Ui, light: &mut Lighting) {
    ui.horizontal(|ui| {
        let (rect, response) = ui.allocate_exact_size(Vec2::splat(63.), Sense::click_and_drag());
        let response = response
            .accessible_name("Light direction")
            .on_hover_cursor(egui::CursorIcon::Grab)
            .on_hover_text("Drag to move the light. Double-click to reset lighting.");
        let center = rect.center();
        let radius = rect.width() * 0.43;
        if response.double_clicked() {
            *light = Lighting::default();
        } else if (response.dragged() || response.clicked())
            && let Some(p) = response.interact_pointer_pos()
        {
            let d = (p - center) / radius;
            let d = d / d.length().max(1.);
            light.direction = [d.x, -d.y];
        }
        let width = ui.available_width();
        ui.vertical(|ui| {
            ui.spacing_mut().slider_width = (width - 118.).clamp(54., 185.);
            for (name, value) in [("Ambient", &mut light.ambient), ("Gloss", &mut light.gloss)] {
                ui.horizontal(|ui| {
                    ui.add_sized([55., 24.], egui::Label::new(name));
                    ui.add(egui::Slider::new(value, 0.0..=1.0).fixed_decimals(2));
                });
            }
        });
        if ui.is_rect_visible(rect) {
            light_preview(ui.painter(), center, radius, *light);
        }
    });
}

/// A small hemisphere shows the effect of the directional light while dragging.
fn light_preview(p: &egui::Painter, center: egui::Pos2, radius: f32, lighting: Lighting) {
    let light = Vec3::from(lighting.unit_vector());
    let half = (light + Vec3::Z).normalize();
    let mut mesh = egui::Mesh::default();
    const N: u32 = 40;
    const RINGS: u32 = 12;
    for ring in 0..=RINGS {
        let (r, z) = (std::f32::consts::FRAC_PI_2 * ring as f32 / RINGS as f32).sin_cos();
        for j in 0..N {
            let (y, x) = (std::f32::consts::TAU * j as f32 / N as f32).sin_cos();
            let n = Vec3::new(r * x, r * y, z);
            let diffuse = n.dot(light).max(0.);
            let specular = n.dot(half).max(0.).powi(60);
            let v = lighting.ambient + (1. - lighting.ambient) * diffuse;
            let gray = 0.52 * v + lighting.gloss * specular;
            mesh.colored_vertex(
                center + vec2(n.x, -n.y) * radius,
                Color32::from_gray((255. * gray.powf(1. / 2.2)) as u8),
            );
            if ring > 0 {
                let i = ring * N + j;
                let k = ring * N + (j + 1) % N;
                mesh.add_triangle(i - N, k, i);
                mesh.add_triangle(i - N, k - N, k);
            }
        }
    }
    p.add(mesh);
    let dot = center + vec2(light.x, -light.y) * radius;
    p.circle_stroke(
        center,
        radius,
        egui::Stroke::new(1., Color32::from_gray(135)),
    );
    p.circle_stroke(dot, 4., egui::Stroke::new(3., Color32::BLACK));
    p.circle_stroke(dot, 4., egui::Stroke::new(1.5, Color32::WHITE));
}

fn present_elements(viewer: &Viewer) -> Vec<Element> {
    let mut present = [false; 119];
    for &e in viewer.elements() {
        if let Some(slot) = present.get_mut(e.0 as usize) {
            *slot = true;
        }
    }
    (0..=118)
        .filter(|&z| present[z as usize])
        .map(Element)
        .collect()
}

fn matching_elements(query: &str) -> Vec<Element> {
    let query = query.trim().to_ascii_lowercase();
    (0..=118)
        .map(Element)
        .filter(|e| e.symbol().to_ascii_lowercase().starts_with(&query) || e.0.to_string() == query)
        .collect()
}

fn scale(ui: &mut egui::Ui, label: &str, value: &mut f32, range: std::ops::RangeInclusive<f32>) {
    ui.horizontal(|ui| {
        ui.add_sized([63., 24.], egui::Label::new(label));
        scale_in_row(ui, value, range);
    });
}

fn scale_in_row(ui: &mut egui::Ui, value: &mut f32, range: std::ops::RangeInclusive<f32>) {
    ui.spacing_mut().slider_width = (ui.available_width() - 66.).clamp(58., 190.);
    let mut percent = (*value * 100.).round();
    let r = ui.add(
        egui::Slider::new(
            &mut percent,
            (*range.start() * 100.)..=(*range.end() * 100.),
        )
        .suffix("%")
        .integer(),
    );
    if r.double_clicked() {
        *value = 1.;
    } else if r.changed() {
        *value = (percent / 100.).clamp(*range.start(), *range.end());
    }
}

fn swatch(ui: &mut egui::Ui, rgb: [u8; 3], tip: &str, active: bool) -> bool {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(22.), Sense::click());
    let stroke = if active || response.hovered() {
        ui.visuals().selection.stroke
    } else {
        ui.visuals().widgets.inactive.fg_stroke
    };
    ui.painter().circle(
        rect.center(),
        9.,
        Color32::from_rgb(rgb[0], rgb[1], rgb[2]),
        stroke,
    );
    response.accessible_name(tip).on_hover_text(tip).clicked()
}

fn style_icon(style: AtomStyle) -> egui::Atom<'static> {
    egui::Atom::paint(vec2(31., 22.), move |ui, args| {
        let p = ui.painter();
        let c = args.rect.center();
        let (r, t) = match style {
            AtomStyle::BallAndStick => (6.0, 3.8),
            AtomStyle::Spacefill => (9.0, 0.),
            AtomStyle::Sticks => (2.8, 5.6),
            AtomStyle::GaussView => (4.5, 1.8),
        };
        let left = c + vec2(-8., 3.);
        let right = c + vec2(7., -2.);
        let red = Color32::from_rgb(232, 84, 66);
        let blue = Color32::from_rgb(76, 148, 235);
        if t > 0. {
            for (end, ink) in [(left, red), (right, blue)] {
                p.line_segment(
                    [end, c],
                    (
                        t,
                        if style == AtomStyle::GaussView {
                            args.fallback_text_color
                        } else {
                            ink
                        },
                    ),
                );
            }
        }
        for (center, ink) in [(left, red), (right, blue)] {
            p.circle_filled(center, r, ink);
            p.circle_filled(
                center - Vec2::splat(r * 0.32),
                r * 0.32,
                Color32::from_white_alpha(95),
            );
        }
    })
}

fn axis_rotation(rotation: Quat, axis: Vec3) -> Quat {
    let current = rotation.inverse() * Vec3::Z;
    let eye = if current.dot(axis) > 0.999 {
        -axis
    } else {
        axis
    };
    let up = if eye.y.abs() > 0.99 {
        -Vec3::Z * eye.y
    } else {
        Vec3::Y
    };
    let right = up.cross(eye).normalize();
    let basis = glam::Mat3::from_rows(right, eye.cross(right), eye);
    Quat::from_mat3(&basis).normalize()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn palette_also_finds_elements_absent_from_the_current_structure() {
        assert_eq!(matching_elements("").len(), 119);
        assert_eq!(matching_elements("0"), vec![Element::UNKNOWN]);
        assert_eq!(matching_elements("x").first(), Some(&Element::UNKNOWN));
        assert_eq!(matching_elements(" og "), vec![Element(118)]);
        assert_eq!(matching_elements("79"), vec![Element(79)]);
        assert!(matching_elements("119").is_empty());
    }

    #[test]
    fn all_example_styles_are_valid_portable_views_without_a_pose() {
        for (_, data, _) in EXAMPLES {
            let preset = ViewPreset::from_toml(data).unwrap();
            assert!(!preset.includes_camera());
            let mut viewer = Viewer::new();
            viewer.apply_view(&preset);
            assert_eq!(viewer.capture_view(false), preset);
        }
    }

    #[test]
    fn camera_turns_interpolate_and_yield_to_manual_orbit() {
        let mut v = Viewer::new();
        let target = axis_rotation(v.camera.rotation, Vec3::X);
        let turn = || CameraTurn {
            from: Quat::IDENTITY,
            to: target,
            last: Quat::IDENTITY,
            since: 0.,
            fit: true,
        };
        let mut panel = ViewPanel {
            turn: Some(turn()),
            ..Default::default()
        };
        assert!(panel.advance_turn(&mut v, 0.11));
        let angle = v.camera.rotation.angle_between(Quat::IDENTITY);
        assert!((angle - std::f32::consts::FRAC_PI_4).abs() < 1e-5);
        assert!(!panel.advance_turn(&mut v, 0.22));
        assert_eq!(v.camera.rotation, target);
        v.camera.rotation = Quat::IDENTITY;
        panel.turn = Some(turn());
        assert!(panel.advance_turn(&mut v, 0.05));
        v.camera.rotate(0.1, 0.2);
        let manual = v.camera.rotation;
        assert!(!panel.advance_turn(&mut v, 0.12));
        assert_eq!(v.camera.rotation, manual);
    }

    #[test]
    fn axis_buttons_face_the_selected_axis_and_reverse_on_second_click() {
        let mut v = Viewer::new();
        for axis in [Vec3::X, Vec3::Y, Vec3::Z, Vec3::ONE.normalize()] {
            v.camera.rotation = axis_rotation(v.camera.rotation, axis);
            assert!((v.camera.rotation * axis).abs_diff_eq(Vec3::Z, 1e-5));
            v.camera.rotation = axis_rotation(v.camera.rotation, axis);
            assert!((v.camera.rotation * axis).abs_diff_eq(-Vec3::Z, 1e-5));
        }
    }
}
