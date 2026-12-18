//! Live view controls. On narrow screens the controls dock below the viewport.
use super::*;
use glam::Quat;
use molviz_app::{Appearance, ViewPreset};
use molviz_render::Lighting;

const EXAMPLES: [(&str, &str, &str); 3] = [
    (
        "Print",
        include_str!("view/print.toml"),
        "White paper, parallel projection, fine bonds",
    ),
    (
        "Night",
        include_str!("view/night.toml"),
        "Dark background, brighter atoms and highlights",
    ),
    (
        "Orbitals",
        include_str!("view/orbitals.toml"),
        "Thin sticks and translucent blue and orange surfaces",
    ),
];

pub type ImportView = Box<dyn FnMut() -> Result<Option<(String, String)>, String>>;
pub type ExportView = Box<dyn FnMut(&str) -> Result<(), String>>;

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

#[derive(Default)]
pub(super) struct ViewPanel {
    pub open: bool,
    tab: Tab,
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
        if viewer.style() != AtomStyle::Spacefill {
            ui.horizontal(|ui| {
                ui.checkbox(&mut a.show_bonds, "Bonds");
                ui.add_enabled_ui(a.show_bonds, |ui| {
                    scale_in_row(ui, &mut a.bond_scale, 0.1..=3.);
                });
            });
        }
        if !viewer.elements().is_empty() {
            ui.collapsing("Element sizes", |ui| {
                for e in present_elements(viewer) {
                    let mut factor = a.element_scales.get(e.symbol()).copied().unwrap_or(1.);
                    scale(ui, e.symbol(), &mut factor, 0.2..=2.5);
                    if factor == 1. {
                        a.element_scales.remove(e.symbol());
                    } else {
                        a.element_scales.insert(e.symbol().to_owned(), factor);
                    }
                }
            });
        }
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
            if Icon::Fit.action(ui, "Fit to window (Space)").clicked() {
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
        if viewer.coloring() == Coloring::Element {
            for row in present_elements(viewer).chunks(3) {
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
                    load = Some(preset);
                }
            }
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
    (1..=118)
        .filter(|&z| present[z as usize])
        .map(Element)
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

pub(super) fn draw_axes(ui: &egui::Ui, rect: Rect, camera: &OrbitCamera, background: [u8; 3]) {
    if rect.width() < 130. || rect.height() < 130. {
        return;
    }
    let c = rect.left_bottom() + vec2(52., -52.);
    let painter = ui.painter_at(rect);
    let dark = u16::from(background[0]) + u16::from(background[1]) + u16::from(background[2]) < 390;
    let mut axes = [
        (
            camera.rotation * Vec3::X,
            "X",
            if dark { [255, 114, 106] } else { [191, 48, 42] },
        ),
        (
            camera.rotation * Vec3::Y,
            "Y",
            if dark { [104, 220, 157] } else { [9, 129, 73] },
        ),
        (
            camera.rotation * Vec3::Z,
            "Z",
            if dark {
                [106, 170, 255]
            } else {
                [30, 104, 213]
            },
        ),
    ];
    axes.sort_by(|a, b| a.0.z.total_cmp(&b.0.z));
    for (v, label, [r, g, b]) in axes {
        let color = Color32::from_rgb(r, g, b);
        let dir = vec2(v.x, -v.y);
        let end = c + dir * 27.;
        painter.line_segment([c, end], (2.2, color));
        painter.circle_filled(end, 3.1, color);
        let at = if dir.length_sq() < 0.1 {
            c + vec2(10., 10.)
        } else {
            end + dir.normalized() * 10.
        };
        painter.text(
            at,
            Align2::CENTER_CENTER,
            label,
            FontId::proportional(12.),
            color,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
