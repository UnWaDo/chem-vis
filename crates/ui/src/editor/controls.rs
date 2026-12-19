use super::*;
use egui::containers::menu::MenuButton;

impl EditorPane {
    pub(super) fn toolbar(
        &mut self,
        ui: &mut egui::Ui,
        touch: bool,
        controls: &Controls,
        modules: &molviz_app::modules::Selection,
    ) -> Exit {
        let width = ui.available_width();
        let web_icon = cfg!(target_arch = "wasm32") && !touch;
        let narrow = width < 625.;
        let spacing = ui.spacing_mut();
        spacing.interact_size.y = spacing.interact_size.y.max(28.);
        spacing.interact_size.x = spacing.interact_size.y;
        spacing.item_spacing = vec2(if width < 720. { 3. } else { 5. }, 4.);
        spacing.button_padding = vec2(if width < 760. { 5. } else { 8. }, 4.);
        let mut exit = Exit::Stay;
        ui.horizontal(|ui| {
            MenuButton::from_button(Icon::Edit.menu("Editor")).ui(ui, |ui| {
                if ui.add(Icon::Back.button("Back to original")).clicked() {
                    self.finish();
                    self.confirm_close = self.model.modified();
                    if !self.confirm_close {
                        exit = Exit::Discard;
                    }
                    ui.close();
                }
                ui.separator();
                if (width <= 400. || self.tool.tab() != Tab::Select)
                    && ui
                        .add(Icon::Group.button("Select all"))
                        .on_hover_text(controls.hint(Action::SelectAll, "Select all"))
                        .clicked()
                {
                    self.select_all();
                    ui.close();
                }
                if modules.enabled(Builtin::View)
                    && !(width >= 745. || narrow && width >= 375.)
                    && ui
                        .add(Icon::View.tab("View", self.view_open))
                        .on_hover_text(controls.hint(Action::View, "View panel"))
                        .clicked()
                {
                    self.view_open = !self.view_open;
                    ui.close();
                }
                if !(narrow && width >= 340. || width >= 680.)
                    && ui
                        .add_enabled(!self.model.is_empty(), Icon::Save.button("Export…"))
                        .on_hover_text(controls.hint(Action::Export, "Export structure"))
                        .clicked()
                {
                    exit = Exit::Export;
                    ui.close();
                }
                if ui
                    .add(Icon::Settings.button("Settings"))
                    .on_hover_text(controls.hint(Action::Settings, "Settings"))
                    .clicked()
                {
                    exit = Exit::Preferences;
                    ui.close();
                }
            });
            if history_button(
                ui,
                false,
                self.model.can_undo() || self.is_animating(),
                controls,
            )
            .clicked()
            {
                self.history(false);
            }
            if history_button(
                ui,
                true,
                self.model.can_redo() && !self.is_animating(),
                controls,
            )
            .clicked()
            {
                self.history(true);
            }
            if !narrow {
                ui.separator();
                self.tabs(ui, false);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if web_icon {
                    ui.add_space(34.);
                }
                if ui
                    .add_enabled(
                        !self.model.is_empty(),
                        Icon::OpenViewer.button(if width >= 790. { "Viewer" } else { "" }),
                    )
                    .accessible_name("Open in Viewer")
                    .on_hover_text("Open in Viewer as XYZ")
                    .clicked()
                {
                    exit = Exit::ViewXyz;
                }
                if (narrow && width >= 340. || width >= 680.)
                    && ui
                        .add_enabled(
                            !self.model.is_empty(),
                            Icon::Save.button(if width >= 910. { "Export" } else { "" }),
                        )
                        .accessible_name("Export")
                        .on_hover_text(controls.hint(Action::Export, "Export structure"))
                        .clicked()
                {
                    exit = Exit::Export;
                }
                #[cfg(all(
                    feature = "calculation",
                    not(any(target_arch = "wasm32", target_os = "android"))
                ))]
                if modules.enabled(Builtin::Calculation)
                    && ui
                        .add_enabled(
                            !self.model.is_empty() || self.calculation_active,
                            Icon::Calculate
                                .button(if width < 960. {
                                    ""
                                } else if self.calculation_active {
                                    "Running"
                                } else {
                                    "Calculate"
                                })
                                .selected(self.calculation_active),
                        )
                        .accessible_name("Calculate")
                        .on_hover_text("Run xTB on this draft")
                        .clicked()
                {
                    self.finish();
                    self.calculate = true;
                }
                if modules.enabled(Builtin::View)
                    && (width >= 745. || narrow && width >= 375.)
                    && ui
                        .add(
                            Icon::View
                                .button(if width >= 1030. { "View" } else { "" })
                                .selected(self.view_open),
                        )
                        .accessible_name("View")
                        .on_hover_text("Style, colors, camera and saved views")
                        .clicked()
                {
                    self.view_open = !self.view_open;
                }
                if Icon::Fit
                    .action(ui, &controls.hint(Action::Fit, "Fit to window"))
                    .clicked()
                {
                    self.fit = true;
                }
            });
        });
        if narrow {
            ui.horizontal(|ui| self.tabs(ui, true));
        }
        // A DragValue can receive a second lost-focus event on the frame after
        // Escape. Retire that text buffer before it can commit a cancelled edit.
        if self.field_or_menu_focused && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.field_generation = self.field_generation.wrapping_add(1);
        }
        ui.push_id((self.tool.tab() as u8, self.field_generation), |ui| {
            if !matches!(self.guide_input, GuideInput::Closed) {
                self.guide_controls(ui);
            } else {
                match self.tool.tab() {
                    Tab::Select => self.selection_tools(ui, width),
                    Tab::Build => self.build_tools(ui),
                    Tab::Geometry => self.geometry_tools(ui, width),
                    Tab::Molecule => self.molecule_tools(ui, width),
                }
            }
        });
        exit
    }

    fn tabs(&mut self, ui: &mut egui::Ui, narrow: bool) {
        let width = if narrow {
            ((ui.available_width() - ui.spacing().item_spacing.x * 3.) / 4.).floor()
        } else {
            58.
        };
        for (tab, label, tip) in [
            (
                Tab::Select,
                "Select",
                "Drag atoms or groups · Drag empty space to orbit",
            ),
            (Tab::Build, "Build", "Place an atom or attach a fragment"),
            (
                Tab::Geometry,
                "Geometry",
                "Edit a bond length, angle or dihedral",
            ),
            (
                Tab::Molecule,
                "Molecule",
                "Rotate or move the entire molecule",
            ),
        ] {
            let icon = match tab {
                Tab::Select => Icon::Select,
                Tab::Build => Icon::Build,
                Tab::Geometry => Icon::Geometry,
                Tab::Molecule => Icon::Molecule,
            };
            let active = self.tool.tab() == tab;
            let button = if narrow && width < 96. {
                egui::Button::selectable(active, label)
            } else {
                icon.tab(label, active)
            };
            if ui
                .add(button.min_size(vec2(width, ui.spacing().interact_size.y)))
                .on_hover_text(tip)
                .clicked()
                && self.tool.tab() != tab
            {
                self.choose(match tab {
                    Tab::Select if self.model.selection().len() > 1 => Tool::Group,
                    Tab::Select => Tool::Atom,
                    Tab::Build => self.build_tool,
                    Tab::Geometry => Tool::Geometry,
                    Tab::Molecule => Tool::Molecule,
                });
            }
        }
    }

    fn selection_tools(&mut self, ui: &mut egui::Ui, width: f32) {
        ui.horizontal_wrapped(|ui| {
            for (tool, label, tip) in [
                (Tool::Atom, "Atom", "Drag any atom to move it"),
                (
                    Tool::Group,
                    "Group",
                    "Click to add or remove a group · Drag to move the selection",
                ),
                (
                    Tool::Branch,
                    "Branch",
                    "Click a bond near the end to move, or pick its two atoms",
                ),
            ] {
                let icon = match tool {
                    Tool::Atom => Icon::Atom,
                    Tool::Branch => Icon::Branch,
                    _ => Icon::Group,
                };
                if ui
                    .add(icon.tab(
                        if width >= 480. || self.tool == tool {
                            label
                        } else {
                            ""
                        },
                        self.tool == tool,
                    ))
                    .accessible_name(label)
                    .on_hover_text(tip)
                    .clicked()
                {
                    self.choose(tool);
                }
            }
            if width > 400. && ui.button("All").on_hover_text("Select all atoms").clicked() {
                self.select_all();
            }
            if self.tool == Tool::Branch {
                if ui.button("Cancel").clicked() {
                    self.choose(Tool::Atom);
                }
                ui.label(if self.model.selected().is_some() {
                    "Pick the moving side"
                } else {
                    "Pick the fixed atom"
                });
                return;
            }
            ui.separator();
            self.axes(ui, false, width >= 650.);
            if let Some((element, _)) = self.model.selected_atom() {
                if self.tool == Tool::Atom {
                    let button = Icon::Table.menu(element.symbol());
                    if let Some(e) = element_menu(ui, button, element) {
                        self.model.replace_element(e);
                    }
                }
                if Icon::Delete.action(ui, "Delete selection · Del").clicked() {
                    self.model.remove();
                }
            }
        });
    }

    pub(super) fn select_all(&mut self) {
        self.choose(Tool::Group);
        self.model.select_all();
    }

    fn build_tools(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            let atom = Icon::Table.menu(self.brush.symbol())
                .selected(self.tool == Tool::AddAtom);
            if let Some(e) = element_menu(ui, atom, self.brush) {
                self.choose(Tool::AddAtom);
                self.brush = e;
            }
            for (icon, label, list) in [
                (Icon::Organic, "Organic", Fragment::ORGANIC),
                (Icon::Metal, "Organometallic", Fragment::ORGANOMETALLIC),
            ] {
                let active = match self.tool {
                    Tool::Insert(f) if list.contains(&f) => Some(f),
                    _ => None,
                };
                let title = active.map_or(label, Fragment::label);
                let button = icon.menu(title).selected(active.is_some());
                MenuButton::from_button(button).ui(ui, |ui| {
                    egui::ScrollArea::vertical().max_height(380.).show(ui, |ui| {
                        for &f in list {
                            if mode(ui, active == Some(f), f.label(), 128.).clicked() {
                                self.choose(Tool::Insert(f));
                                ui.close();
                            }
                        }
                    });
                }).0.on_hover_text("Click empty space to place, an atom to attach, or a terminal H to replace it");
            }
            self.library_buttons(ui);
        });
    }

    fn axes(&mut self, ui: &mut egui::Ui, rotation: bool, expanded: bool) {
        let selected = if rotation {
            self.rotation_axis
        } else {
            self.effective_axis(ui)
        };
        let tip = if rotation {
            "Rotation axis through the center of mass"
        } else {
            "Drag direction · Shift X, Ctrl Y, Shift+Ctrl Z"
        };
        let label = if expanded {
            for axis in [Axis::Free, Axis::X, Axis::Y, Axis::Z] {
                if rotation && axis == Axis::Free {
                    continue;
                }
                if mode(ui, selected == axis, axis.label(), 30.)
                    .on_hover_text(tip)
                    .clicked()
                {
                    self.change_axis(axis, rotation);
                }
            }
            "Guide".to_owned()
        } else if selected == Axis::Free || selected == Axis::Guide {
            selected.label().to_owned()
        } else {
            format!("{} axis", selected.label())
        };
        let button = Icon::Guide.menu(&label).selected(selected == Axis::Guide);
        MenuButton::from_button(button)
            .ui(ui, |ui| {
                let mut has_choices = false;
                for choice in [Axis::Free, Axis::X, Axis::Y, Axis::Z, Axis::Guide] {
                    if (rotation && choice == Axis::Free)
                        || (expanded && choice != Axis::Guide)
                        || (choice == Axis::Guide && self.guide == Vec3::ZERO)
                    {
                        continue;
                    }
                    has_choices = true;
                    if ui
                        .selectable_label(selected == choice, choice.label())
                        .clicked()
                    {
                        self.change_axis(choice, rotation);
                        ui.close();
                    }
                }
                if has_choices {
                    ui.separator();
                }
                if ui.button("From two atoms…").clicked() {
                    self.finish();
                    self.guide_input = GuideInput::First;
                    self.message = None;
                    ui.close();
                }
                if ui
                    .button("Normal to three atoms…")
                    .on_hover_text(
                        "Pick three atoms to define a plane. The guide is perpendicular to it.",
                    )
                    .clicked()
                {
                    self.finish();
                    self.guide_input = GuideInput::PlaneFirst;
                    self.message = None;
                    ui.close();
                }
                if ui.button("Enter vector…").clicked() {
                    self.finish();
                    if self.guide != Vec3::ZERO {
                        self.vector = self.guide.to_array();
                    }
                    self.guide_input = GuideInput::Vector;
                    self.message = None;
                    ui.close();
                }
            })
            .0
            .on_hover_text(tip);
    }

    fn change_axis(&mut self, axis: Axis, rotation: bool) {
        self.finish();
        if rotation {
            self.rotation_axis = axis;
            self.sync_rotation();
        } else {
            self.axis = axis;
        }
    }

    fn guide_controls(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            match self.guide_input {
                GuideInput::Vector => {
                    xyz_fields(ui, &mut self.vector, 72.);
                    if ui.button("Use").clicked() {
                        self.set_guide(self.vector.into());
                    }
                }
                GuideInput::First => {
                    ui.label("Pick the guide origin");
                }
                GuideInput::Second(_) => {
                    ui.label("Pick the guide endpoint");
                }
                GuideInput::PlaneFirst => {
                    ui.label("Plane · pick atom 1 of 3");
                }
                GuideInput::PlaneSecond(_) => {
                    ui.label("Plane · pick atom 2 of 3");
                }
                GuideInput::PlaneThird(..) => {
                    ui.label("Plane · pick atom 3 of 3");
                }
                GuideInput::Closed => {}
            }
            if ui.button("Cancel").clicked() {
                self.guide_input = GuideInput::Closed;
                self.message = None;
            }
        });
    }

    fn geometry_tools(&mut self, ui: &mut egui::Ui, width: f32) {
        let count = self.model.selection().len();
        ui.horizontal_wrapped(|ui| {
            if count < 2 {
                ui.label("Pick a bond or 2–4 atoms in order");
                return;
            }
            ui.label(match count {
                2 => "Length",
                3 => "Angle",
                _ => "Dihedral",
            })
            .on_hover_text("Drag the last atom to adjust · Click empty space to clear");
            let label = |s| {
                if s == EditSides::Last {
                    "Last side"
                } else {
                    "Both sides"
                }
            };
            let mut sides = self.sides;
            if width < 565. {
                MenuButton::from_button(drop_button(label(sides))).ui(ui, |ui| {
                    for side in [EditSides::Last, EditSides::Both] {
                        if ui.selectable_value(&mut sides, side, label(side)).clicked() {
                            ui.close();
                        }
                    }
                });
            } else {
                for side in [EditSides::Last, EditSides::Both] {
                    if mode(ui, self.sides == side, label(side), 0.).clicked() {
                        sides = side;
                    }
                }
            }
            if self.sides != sides {
                self.finish();
                self.sides = sides;
                self.sync_fields();
            }
            if let Some(reason) = self.constraint {
                if let Some(value) = self.model.internal_value() {
                    ui.strong(if count == 2 {
                        format!("{value:.3} Å")
                    } else {
                        format!("{value:.2}°")
                    });
                }
                if ui.available_size_before_wrap().x < 135. {
                    ui.end_row();
                }
                ui.weak(reason);
                return;
            }
            if ui.available_size_before_wrap().x < 170. {
                ui.end_row();
            }
            let slider_width = (ui.available_size_before_wrap().x - 92.).clamp(75., 300.);
            self.slider(ui, false, slider_width);
        });
    }

    fn molecule_tools(&mut self, ui: &mut egui::Ui, width: f32) {
        ui.horizontal_wrapped(|ui| {
            for (rotate, label, tip) in [
                (
                    true,
                    "Rotate",
                    "Drag the molecule around its center of mass",
                ),
                (
                    false,
                    "Center",
                    "Set the center of mass in Å or drag the molecule",
                ),
            ] {
                let icon = if rotate { Icon::Rotate } else { Icon::Center };
                if ui
                    .add(icon.tab(label, self.rotating == rotate))
                    .on_hover_text(tip)
                    .clicked()
                    && self.rotating != rotate
                {
                    self.finish();
                    self.rotating = rotate;
                    self.sync_fields();
                    self.ensure_visible = rotate;
                }
            }
            if self.model.is_empty() {
                return;
            }
            ui.separator();
            self.axes(
                ui,
                self.rotating,
                width >= if self.rotating { 755. } else { 840. },
            );
            if self.rotating {
                if ui.available_size_before_wrap().x < 210. {
                    ui.end_row();
                }
                let slider_width =
                    ui.available_size_before_wrap().x - if width >= 650. { 190. } else { 92. };
                self.slider(ui, true, slider_width.clamp(80., 340.));
                if width >= 650. {
                    for (n, label) in [(-90., "−90°"), (90., "+90°")] {
                        if ui.button(label).clicked() {
                            self.finish();
                            self.set_value(
                                Value::Rotation(self.rotation + n),
                                Some(ui.input(|i| i.time)),
                            );
                        }
                    }
                }
            } else {
                if ui
                    .button("Origin")
                    .on_hover_text("Move center of mass to (0, 0, 0)")
                    .clicked()
                {
                    self.set_value(Value::Center(Vec3::ZERO), Some(ui.input(|i| i.time)));
                }
                if ui.available_size_before_wrap().x < 310. {
                    ui.end_row();
                }
                let mut coords = self.center.to_array();
                if let Some(animate) =
                    xyz_fields(ui, &mut coords, ((width - 12.) / 3.).clamp(78., 100.))
                {
                    self.set_value(
                        Value::Center(coords.into()),
                        animate.then(|| ui.input(|i| i.time)),
                    );
                }
            }
        });
    }

    fn slider(&mut self, ui: &mut egui::Ui, rotation: bool, width: f32) {
        let length = !rotation && self.model.selection().len() == 2;
        let angle = !rotation && self.model.selection().len() == 3;
        let mut value = if rotation { self.rotation } else { self.target };
        let limits = if rotation {
            -360.0..=360.0
        } else if length {
            0.3..=4.
        } else if angle {
            0.0..=180.
        } else {
            -180.0..=180.
        };
        let exact_range = if length {
            0.001..=10000.
        } else if rotation {
            -36000.0..=36000.
        } else {
            limits.clone()
        };
        let suffix = if length { " Å" } else { "°" };
        let as_value = |v| {
            if rotation {
                Value::Rotation(v)
            } else {
                Value::Internal(v)
            }
        };
        let previous = ui.spacing().slider_width;
        ui.spacing_mut().slider_width = width;
        let slider = ui.add(
            egui::Slider::new(&mut value, limits)
                .clamping(egui::SliderClamping::Edits)
                .show_value(false)
                .step_by(if length { 0.001 } else { 0.1 })
                .trailing_fill(true),
        );
        ui.spacing_mut().slider_width = previous;
        if slider.changed() {
            let time = ui.input(|i| (!i.pointer.is_decidedly_dragging()).then_some(i.time));
            self.set_value(as_value(value), time);
        }
        let number = ui
            .add_sized(
                vec2(84., ui.spacing().interact_size.y),
                egui::DragValue::new(&mut value)
                    .speed(if length { 0.005 } else { 0.5 })
                    .suffix(suffix)
                    .custom_parser(parse_coordinate)
                    .range(exact_range)
                    .clamp_existing_to_range(false)
                    .min_decimals(if length { 3 } else { 1 })
                    .max_decimals(4)
                    .update_while_editing(false),
            )
            .on_hover_text("Drag to adjust · Click to type");
        if number.changed() {
            self.set_value(
                as_value(value),
                (!number.dragged()).then(|| ui.input(|i| i.time)),
            );
        }
        if self.is_animating() {
            ui.ctx().request_repaint();
        }
    }
}

fn mode(ui: &mut egui::Ui, active: bool, label: &str, width: f32) -> egui::Response {
    ui.add(
        egui::Button::selectable(active, label).min_size(vec2(width, ui.spacing().interact_size.y)),
    )
}

fn xyz_fields(ui: &mut egui::Ui, value: &mut [f32; 3], width: f32) -> Option<bool> {
    let mut animate = None;
    for (v, axis) in value.iter_mut().zip(["X ", "Y ", "Z "]) {
        let response = ui.add_sized(
            vec2(width, ui.spacing().interact_size.y),
            egui::DragValue::new(v)
                .prefix(axis)
                .custom_parser(parse_coordinate)
                .speed(0.02)
                .min_decimals(2)
                .max_decimals(4)
                .update_while_editing(false),
        );
        if response.changed() {
            animate = Some(!response.dragged());
        }
    }
    animate
}

fn parse_coordinate(text: &str) -> Option<f64> {
    let value = text
        .trim()
        .trim_end_matches(['°', 'Å'])
        .trim()
        .replace('−', "-")
        .replace(',', ".")
        .parse::<f32>()
        .ok()?;
    value.is_finite().then_some(f64::from(value))
}

// Existing element picker, in the long-form (18-group) layout. Dashes are
// spacing in the grid. The two f-block rows are drawn underneath period 7.
const PERIODS: [&str; 9] = [
    "H  -  -  -  -  -  -  -  -  -  -  -  -  -  -  -  -  He",
    "Li Be -  -  -  -  -  -  -  -  -  -  B  C  N  O  F  Ne",
    "Na Mg -  -  -  -  -  -  -  -  -  -  Al Si P  S  Cl Ar",
    "K  Ca Sc Ti V  Cr Mn Fe Co Ni Cu Zn Ga Ge As Se Br Kr",
    "Rb Sr Y  Zr Nb Mo Tc Ru Rh Pd Ag Cd In Sn Sb Te I  Xe",
    "Cs Ba *  Hf Ta W  Re Os Ir Pt Au Hg Tl Pb Bi Po At Rn",
    "Fr Ra ** Rf Db Sg Bh Hs Mt Ds Rg Cn Nh Fl Mc Lv Ts Og",
    "-  -  *  La Ce Pr Nd Pm Sm Eu Gd Tb Dy Ho Er Tm Yb Lu",
    "-  -  ** Ac Th Pa U  Np Pu Am Cm Bk Cf Es Fm Md No Lr",
];

fn element_menu(ui: &mut egui::Ui, button: egui::Button<'_>, current: Element) -> Option<Element> {
    let mut chosen = None;
    let screen = ui.ctx().content_rect().size();
    let width = (screen.x - 42.).clamp(170., 648.);
    let cell = ((width - 36.) / 18.).floor().clamp(30., 34.);
    let search = ui.scope_id().with("element lookup");
    let (response, menu) = MenuButton::from_button(button)
        .config(
            egui::containers::menu::MenuConfig::new()
                .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside),
        )
        .ui(ui, |ui| {
            ui.set_width(width);
            let mut query = ui
                .data(|d| d.get_temp::<String>(search))
                .unwrap_or_default();
            ui.spacing_mut().button_padding = vec2(2., 2.);
            ui.spacing_mut().interact_size = vec2(cell, cell);
            ui.horizontal(|ui| {
                let edit = ui.add(
                    egui::TextEdit::singleline(&mut query)
                        .desired_width(100.)
                        .hint_text("Symbol / Z")
                        .char_limit(3),
                );
                let found = query
                    .trim()
                    .parse()
                    .ok()
                    .and_then(Element::from_atomic_number)
                    .or_else(|| Element::from_symbol(query.trim()));
                if let Some(e) = found {
                    if ui.button(e.symbol()).clicked()
                        || (edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)))
                    {
                        chosen = Some(e);
                        ui.close();
                    }
                } else if query.is_empty() {
                    for z in [6, 1, 8, 7, 16, 15, 9, 17, 35, 53] {
                        if ui.available_width() < cell + 4. {
                            break;
                        }
                        let e = Element(z);
                        if mode(ui, e == current, e.symbol(), cell).clicked() {
                            chosen = Some(e);
                            ui.close();
                        }
                    }
                }
            });
            ui.data_mut(|d| d.insert_temp(search, query));
            ui.separator();
            egui::ScrollArea::both()
                .auto_shrink([false, true])
                .max_height((screen.y - 185.).clamp(95., 390.))
                .show(ui, |ui| {
                    egui::Grid::new("editor elements")
                        .min_col_width(cell)
                        .min_row_height(cell)
                        .spacing(vec2(2., 2.))
                        .show(ui, |ui| {
                            for (period, row) in PERIODS.iter().enumerate() {
                                for (group, symbol) in row.split_ascii_whitespace().enumerate() {
                                    if symbol == "-" {
                                        ui.allocate_space(Vec2::splat(cell));
                                        continue;
                                    }
                                    if symbol.starts_with('*') {
                                        ui.add_sized([cell, cell], egui::Label::new(symbol));
                                        continue;
                                    }
                                    let Some(e) = Element::from_symbol(symbol) else {
                                        continue;
                                    };
                                    let tint = if period >= 7 {
                                        [151, 100, 224]
                                    } else if group == 17 {
                                        [47, 167, 191]
                                    } else if group == 16 {
                                        [57, 175, 101]
                                    } else if group == 0 && period != 0 {
                                        [234, 95, 88]
                                    } else if group == 1 {
                                        [236, 148, 34]
                                    } else if (2..12).contains(&group) {
                                        [62, 130, 230]
                                    } else {
                                        [91, 171, 149]
                                    };
                                    let fill = ui.visuals().panel_fill.lerp_to_gamma(
                                        Color32::from_rgb(tint[0], tint[1], tint[2]),
                                        if e == current { 0.52 } else { 0.20 },
                                    );
                                    let mut button = egui::Button::new(
                                        egui::RichText::new(symbol)
                                            .strong()
                                            .color(ui.visuals().text_color()),
                                    )
                                    .fill(fill)
                                    .corner_radius(4.);
                                    if e == current {
                                        button = button.stroke(egui::Stroke::new(
                                            2.,
                                            ui.visuals().strong_text_color(),
                                        ));
                                    }
                                    let r = ui.add_sized([cell, cell], button).on_hover_text(
                                        format!("{}  ·  Z = {}  ·  {:.3} u", symbol, e.0, e.mass()),
                                    );
                                    if r.hovered() {
                                        ui.painter().rect_stroke(
                                            r.rect,
                                            4.,
                                            (1.5, ui.visuals().strong_text_color()),
                                            egui::StrokeKind::Inside,
                                        );
                                    }
                                    if r.clicked() {
                                        chosen = Some(e);
                                        ui.close();
                                    }
                                }
                                ui.end_row();
                            }
                        });
                });
        });
    response
        .accessible_name("Periodic table")
        .on_hover_text("Periodic table");
    if menu.is_none() || chosen.is_some() {
        ui.data_mut(|d| d.remove::<String>(search));
    }
    chosen
}

fn history_button(
    ui: &mut egui::Ui,
    redo: bool,
    enabled: bool,
    controls: &Controls,
) -> egui::Response {
    let label = if redo {
        controls.hint(Action::Redo, "Redo")
    } else {
        controls.hint(Action::Undo, "Undo")
    };
    let icon = if redo { Icon::Redo } else { Icon::Undo };
    ui.add_enabled(enabled, icon.button(""))
        .accessible_name(&label)
        .on_hover_text(label)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn palette_covers_each_element_once_in_18_groups() {
        let mut elements = Vec::new();
        for row in PERIODS {
            assert_eq!(row.split_ascii_whitespace().count(), 18);
            elements.extend(
                row.split_ascii_whitespace()
                    .filter_map(Element::from_symbol)
                    .map(|e| e.0),
            );
        }
        elements.sort_unstable();
        assert_eq!(elements, (1..=118).collect::<Vec<_>>());
        assert_eq!(PERIODS[3].split_ascii_whitespace().nth(7), Some("Fe"));
    }

    #[test]
    fn numbers_accept_decimal_commas_and_reject_nonfinite_coordinates() {
        assert_eq!(parse_coordinate("1,25 Å"), Some(1.25));
        assert_eq!(parse_coordinate("−42.5°"), Some(-42.5));
        assert_eq!(parse_coordinate("inf"), None);
        assert_eq!(parse_coordinate("NaN"), None);
    }

    #[test]
    fn toolbar_fits_a_phone_and_stays_two_rows_on_a_wide_screen() {
        let context = egui::Context::default();
        let mut pane = EditorPane::new(None);
        pane.model.add(Element(6), Vec3::ZERO);
        pane.model.add(Element(6), 1.5 * Vec3::X);
        for width in [304., 344., 414., 550., 580., 646., 650., 800., 1100.] {
            for (name, tool) in [
                ("atom", Tool::Atom),
                ("group", Tool::Group),
                ("build", Tool::Insert(Fragment::Trifluoromethyl)),
                ("geometry", Tool::Geometry),
                ("rotate", Tool::Molecule),
                ("center", Tool::Molecule),
            ] {
                pane.rotating = name != "center";
                pane.choose(tool);
                if tool == Tool::Geometry {
                    pane.model.select_all();
                    pane.sync_fields();
                }
                let touch = width < 500.;
                let input = egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(width, 700.))),
                    ..Default::default()
                };
                context
                    .run_ui(input, |ui| {
                        if touch {
                            ui.spacing_mut().interact_size = vec2(44., 34.);
                        }
                        pane.toolbar(ui, touch, &Controls::default(), &Default::default());
                        let size = ui.min_rect().size();
                        assert!(size.x <= width + 1., "{width} {name} {size:?}");
                        let limit = if width >= 650. {
                            62.
                        } else if touch {
                            150.
                        } else {
                            126.
                        };
                        assert!(size.y <= limit, "{width} {name} {size:?}");
                    })
                    .drop_without_applying_deltas();
            }
        }
    }
}
