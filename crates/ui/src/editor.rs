use super::*;
use molviz_app::{EditSides, Fragment, StructureEditor};

mod adjustment;
mod canvas;
mod controls;
mod library;
mod overlay;
use adjustment::{Adjustment, Value};
use canvas::{Drag, ViewTransition};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Select,
    Build,
    Geometry,
    Molecule,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tool {
    Atom,
    Group,
    Branch,
    AddAtom,
    Insert(Fragment),
    Library,
    Geometry,
    Molecule,
}

impl Tool {
    fn tab(self) -> Tab {
        match self {
            Self::Atom | Self::Group | Self::Branch => Tab::Select,
            Self::AddAtom | Self::Insert(_) | Self::Library => Tab::Build,
            Self::Geometry => Tab::Geometry,
            Self::Molecule => Tab::Molecule,
        }
    }

    fn movable(self) -> bool {
        matches!(self, Self::Atom | Self::Group)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Axis {
    Free,
    X,
    Y,
    Z,
    Guide,
}
impl Axis {
    fn label(self) -> &'static str {
        match self {
            Self::Free => "Free",
            Self::X => "X",
            Self::Y => "Y",
            Self::Z => "Z",
            Self::Guide => "Guide",
        }
    }
    fn direction(self, guide: Vec3) -> Option<Vec3> {
        match self {
            Self::Free => None,
            Self::X => Some(Vec3::X),
            Self::Y => Some(Vec3::Y),
            Self::Z => Some(Vec3::Z),
            Self::Guide => guide.try_normalize(),
        }
    }
}

#[derive(Clone, Copy)]
enum GuideInput {
    Closed,
    Vector,
    First,
    Second(Vec3),
    PlaneFirst,
    PlaneSecond(Vec3),
    PlaneThird(Vec3, Vec3),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Exit {
    Stay,
    Discard,
    ViewXyz,
    Export,
    Preferences,
}

pub(super) struct EditorPane {
    pub model: StructureEditor,
    tool: Tool,
    build_tool: Tool,
    library_dialog: Option<library::Dialog>,
    placing: Option<library::Choice>,
    brush: Element,
    drag: Option<Drag>,
    adjustment: Option<Adjustment>,
    hover: Option<egui::Pos2>,
    field_or_menu_focused: bool,
    field_generation: u32,
    axis: Axis,
    guide: Vec3,
    guide_input: GuideInput,
    vector: [f32; 3],
    sides: EditSides,
    target: f32,
    constraint: Option<&'static str>,
    center: Vec3,
    rotation: f32,
    rotating: bool,
    rotation_axis: Axis,
    message: Option<&'static str>,
    pinching: bool,
    fit: bool,
    aspect: f32,
    ensure_visible: bool,
    view: Option<ViewTransition>,
    confirm_close: bool,
    view_open: bool,
    #[cfg(all(
        feature = "calculation",
        not(any(target_arch = "wasm32", target_os = "android"))
    ))]
    calculation_active: bool,
    #[cfg(all(
        feature = "calculation",
        not(any(target_arch = "wasm32", target_os = "android"))
    ))]
    calculate: bool,
}

impl MolvizApp {
    pub(super) fn start_editor(&mut self, blank: bool) {
        if !self.viewer.module_enabled(Builtin::Editor) {
            return;
        }
        if !blank && self.navigation.is_snapshot() {
            self.navigation.resume_editing();
            return;
        }
        self.player.playing = false;
        #[cfg(feature = "view")]
        self.view_panel.new_document();
        let mut editor = EditorPane::new((!blank).then_some(&self.viewer));
        if blank {
            let style = self.viewer.capture_view(false);
            editor
                .model
                .configure_view(|display| display.apply_view(&style));
        }
        self.editor = Some(editor);
    }

    pub(super) fn editor_layout(&mut self, ui: &mut egui::Ui, frame: &eframe::Frame) {
        let editor = self.editor.as_mut().unwrap();
        editor.animate(ui);
        #[cfg(all(
            feature = "calculation",
            not(any(target_arch = "wasm32", target_os = "android"))
        ))]
        {
            editor.calculation_active = self.calculation.running();
        }
        let panel = if self.touch {
            egui::Panel::bottom("edit tools")
        } else {
            egui::Panel::top("edit tools")
        };
        let mut exit = Exit::Stay;
        panel.show(ui, |ui| {
            if editor.confirm_close {
                ui.horizontal_wrapped(|ui| {
                    if !editor.model.is_empty()
                        && ui
                            .add(Icon::OpenViewer.button("Open in Viewer"))
                            .on_hover_text("View the draft as XYZ and keep the edit history")
                            .clicked()
                    {
                        exit = Exit::ViewXyz;
                    }
                    if ui.button("Keep editing").clicked()
                        || ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
                    {
                        editor.confirm_close = false;
                    }
                    if ui.add(Icon::Delete.button("Discard draft")).clicked() {
                        exit = Exit::Discard;
                    }
                });
            } else {
                exit = editor.toolbar(ui, self.touch, &self.controls, self.viewer.modules());
                if let Some(message) = editor.message {
                    ui.colored_label(ui.visuals().error_fg_color, message);
                }
            }
            if let Some(error) = &self.viewer.error {
                ui.colored_label(ui.visuals().error_fg_color, error);
            }
        });
        #[cfg(all(
            feature = "calculation",
            not(any(target_arch = "wasm32", target_os = "android"))
        ))]
        if std::mem::take(&mut editor.calculate) {
            self.calculation.request();
        }
        match exit {
            Exit::Preferences => {
                self.open_preferences();
                ui.ctx().request_repaint();
                return;
            }
            Exit::Export => {
                editor.finish();
                self.open_export();
                ui.ctx().request_repaint();
                return;
            }
            Exit::ViewXyz => {
                editor.prepare_to_leave();
                match editor.model.xyz_viewer() {
                    Ok(next) => self.open_generated(next, true),
                    Err(message) => self.viewer.error = Some(message),
                }
                ui.ctx().request_repaint();
                return;
            }
            Exit::Discard => {
                self.editor = None;
                #[cfg(feature = "view")]
                self.view_panel.new_document();
                self.viewer.refresh_scene();
                ui.ctx().request_repaint();
                return;
            }
            Exit::Stay => {}
        }
        editor.library_modal(ui.ctx(), &mut self.viewer);
        #[cfg(feature = "view")]
        if self.viewer.module_enabled(Builtin::View)
            && (editor.view_open || self.view_panel.turning())
        {
            let before = editor.model.camera.clone();
            let style = editor.model.display().style();
            let appearance = editor.model.display().appearance().clone();
            editor.model.configure_view(|display| {
                self.view_panel
                    .show_attached(ui, display, &mut self.viewer, &mut editor.view_open);
            });
            if editor.model.camera != before {
                editor.view = None;
            } else if style != editor.model.display().style()
                || appearance.atom_scale != editor.model.display().appearance().atom_scale
                || appearance.element_scales != editor.model.display().appearance().element_scales
            {
                editor.ensure_visible = true;
            }
        }
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ui, |ui| self.viewport(ui, frame));
    }
}

impl EditorPane {
    pub(super) fn toggle_view(&mut self) {
        self.view_open = !self.view_open;
    }
    #[cfg(all(
        feature = "calculation",
        not(any(target_arch = "wasm32", target_os = "android"))
    ))]
    pub(super) fn use_optimization(
        &mut self,
        result: &molviz_app::calculation::Output,
    ) -> Result<(), String> {
        self.model.apply_optimization(result)?;
        self.fit = true;
        self.field_generation = self.field_generation.wrapping_add(1);
        self.sync_fields();
        Ok(())
    }

    pub(super) fn prepare_to_leave(&mut self) {
        self.finish();
        self.confirm_close = false;
        self.view = None;
        self.hover = None;
    }

    pub(super) fn new(source: Option<&Viewer>) -> Self {
        Self {
            model: StructureEditor::new(source),
            tool: if source.is_none() {
                Tool::AddAtom
            } else {
                Tool::Atom
            },
            build_tool: Tool::AddAtom,
            library_dialog: None,
            placing: None,
            brush: Element(6),
            axis: Axis::Free,
            guide: Vec3::ZERO,
            guide_input: GuideInput::Closed,
            vector: [1., 0., 0.],
            sides: EditSides::Last,
            target: 0.,
            constraint: None,
            center: Vec3::ZERO,
            rotating: true,
            rotation: 0.,
            rotation_axis: Axis::Z,
            message: None,
            drag: None,
            adjustment: None,
            hover: None,
            field_or_menu_focused: false,
            field_generation: 0,
            pinching: false,
            fit: false,
            aspect: 1.,
            ensure_visible: source.is_some(),
            view: None,
            confirm_close: false,
            view_open: false,
            #[cfg(all(
                feature = "calculation",
                not(any(target_arch = "wasm32", target_os = "android"))
            ))]
            calculation_active: false,
            #[cfg(all(
                feature = "calculation",
                not(any(target_arch = "wasm32", target_os = "android"))
            ))]
            calculate: false,
        }
    }

    fn choose(&mut self, tool: Tool) {
        self.finish();
        self.guide_input = GuideInput::Closed;
        self.message = None;
        self.tool = tool;
        match tool {
            Tool::AddAtom | Tool::Insert(_) | Tool::Library => self.build_tool = tool,
            Tool::Geometry | Tool::Branch => self.model.select(None),
            Tool::Atom => self.model.select(self.model.selected()),
            Tool::Molecule => {
                self.ensure_visible = true;
            }
            Tool::Group => {}
        }
        self.sync_fields();
    }

    fn history(&mut self, redo: bool) {
        self.finish();
        if redo {
            self.model.redo();
        } else {
            self.model.undo();
        }
        self.guide_input = GuideInput::Closed;
        if self.tool == Tool::Atom && self.model.selection().len() > 1 {
            self.tool = Tool::Group;
        }
        if self.tool == Tool::Geometry && self.model.selection().len() > 4 {
            self.model.select(None);
        }
        self.ensure_visible = true;
        self.sync_fields();
    }

    fn sync_fields(&mut self) {
        self.message = None;
        self.constraint = None;
        if self.tool == Tool::Molecule {
            self.center = self.model.mass_center();
            self.sync_rotation();
        } else if self.tool == Tool::Geometry {
            self.target = self.model.internal_value().unwrap_or(0.);
            if self.model.selection().len() >= 2 {
                self.constraint = self.model.internal_edit_error(self.sides);
            }
        }
    }

    fn sync_rotation(&mut self) {
        self.rotation = self
            .model
            .rotation_about(self.rotation_axis.direction(self.guide).unwrap_or(Vec3::Z));
    }

    fn set_guide(&mut self, vector: Vec3) {
        if let Some(dir) = vector.try_normalize() {
            self.guide = dir;
            if self.tool == Tool::Molecule && self.rotating {
                self.rotation_axis = Axis::Guide;
                self.sync_rotation();
            } else {
                self.axis = Axis::Guide;
            }
            self.guide_input = GuideInput::Closed;
            self.message = None;
        } else {
            self.message = Some("Choose a nonzero direction.");
        }
    }

    fn plane_normal(a: Vec3, b: Vec3, c: Vec3) -> Option<Vec3> {
        let u = (b - a).try_normalize()?;
        let v = (c - a).try_normalize()?;
        let n = u.cross(v);
        (n.length_squared() > 1e-8).then(|| n.normalize())
    }

    fn effective_axis(&self, ui: &egui::Ui) -> Axis {
        ui.input(|i| match (i.modifiers.shift, i.modifiers.ctrl) {
            (true, true) => Axis::Z,
            (true, false) => Axis::X,
            (false, true) => Axis::Y,
            _ => self.axis,
        })
    }
}
