//! The egui interface. Kept thin so that it can be replaced by a native one without touching the
//! core.

use std::path::PathBuf;

use eframe::egui::{self, Color32, PointerButton, Rect, Sense, Vec2, pos2};
use eframe::egui_wgpu::{self, WgpuConfiguration, WgpuSetup};
use molviz_app::{AtomStyle, Viewer};
use molviz_render::SceneRenderer;

/// Radians per point of drag.
const ROTATE_SPEED: f32 = 0.01;
/// Zoom exponent per point of scroll.
const SCROLL_ZOOM_SPEED: f32 = 0.002;
const BACKGROUND_DARK: [u8; 3] = [24, 26, 32];
const BACKGROUND_LIGHT: [u8; 3] = [244, 244, 246];

/// What the platform shell provides.
#[derive(Default)]
pub struct Startup {
    /// A file to open instead of the demo molecule.
    pub path: Option<PathBuf>,
    /// Shows a file picker, on platforms that have one yet.
    pub pick_file: Option<Box<dyn FnMut() -> Option<PathBuf>>>,
}

/// The wgpu settings the renderer expects; `WGPU_BACKEND` overrides the choice of backend.
pub fn wgpu_options() -> WgpuConfiguration {
    let mut options = WgpuConfiguration::default();
    if let WgpuSetup::CreateNew(setup) = &mut options.wgpu_setup {
        setup.instance_descriptor.backends = molviz_render::preferred_backends().with_env();
    }
    options
}

pub struct MolvizApp {
    viewer: Viewer,
    renderer: SceneRenderer,
    /// The renderer's texture as egui knows it, with the size it had when registered.
    texture: Option<(egui::TextureId, (u32, u32))>,
    pick_file: Option<Box<dyn FnMut() -> Option<PathBuf>>>,
}

impl MolvizApp {
    pub fn new(context: &eframe::CreationContext<'_>, startup: Startup) -> Result<Self, String> {
        let render_state = context
            .wgpu_render_state
            .as_ref()
            .ok_or("the app needs the wgpu renderer")?;
        let mut viewer = Viewer::new();
        match &startup.path {
            Some(path) => viewer.open_path(path),
            None => viewer.open_demo(),
        }
        Ok(Self {
            viewer,
            renderer: SceneRenderer::new(&render_state.adapter, &render_state.device),
            texture: None,
            pick_file: startup.pick_file,
        })
    }

    fn top_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            let pick = self.pick_file.as_mut();
            if let Some(pick) = pick
                && ui.button("Open…").clicked()
                && let Some(path) = pick()
            {
                self.viewer.open_path(&path);
            }

            let mut style = self.viewer.style();
            egui::ComboBox::from_id_salt("style")
                .selected_text(style.label())
                .show_ui(ui, |ui| {
                    for option in AtomStyle::ALL {
                        ui.selectable_value(&mut style, option, option.label());
                    }
                });
            self.viewer.set_style(style);

            if ui.button("Fit").clicked() {
                self.viewer.reset_view();
            }
            if let Some(name) = self.viewer.name() {
                ui.label(format!(
                    "{name}: {} atoms, {} bonds",
                    self.viewer.num_atoms(),
                    self.viewer.num_bonds()
                ));
            }
        });
        if let Some(error) = &self.viewer.error {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
    }

    fn frame_bar(&mut self, ui: &mut egui::Ui) {
        let mut frame = self.viewer.frame();
        ui.horizontal(|ui| {
            let last = self.viewer.num_frames() - 1;
            ui.spacing_mut().slider_width = (ui.available_width() - 90.0).max(60.0);
            ui.add(egui::Slider::new(&mut frame, 0..=last).text("frame"));
        });
        self.viewer.set_frame(frame);
    }

    fn viewport(&mut self, ui: &mut egui::Ui, frame: &eframe::Frame) {
        let (rect, response) = ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
        self.handle_input(ui, &response, rect);

        let Some(render_state) = frame.wgpu_render_state() else {
            return;
        };
        let scale = ui.pixels_per_point();
        let size = (
            (rect.width() * scale).round().max(1.0) as u32,
            (rect.height() * scale).round().max(1.0) as u32,
        );
        let (device, queue) = (&render_state.device, &render_state.queue);
        self.viewer.sync(
            &mut self.renderer,
            device,
            queue,
            size.0 as f32 / size.1 as f32,
        );
        let background = if ui.visuals().dark_mode {
            BACKGROUND_DARK
        } else {
            BACKGROUND_LIGHT
        };
        self.renderer
            .render(device, queue, &self.viewer.camera, size, background);

        if let Some(id) = self.egui_texture(render_state, size) {
            let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
            ui.painter().image(id, rect, uv, Color32::WHITE);
        }
    }

    /// Tells egui about the render target, again whenever a resize replaced it.
    fn egui_texture(
        &mut self,
        render_state: &egui_wgpu::RenderState,
        size: (u32, u32),
    ) -> Option<egui::TextureId> {
        let view = self.renderer.texture_view()?;
        // The texture is drawn pixel for pixel.
        let filter = eframe::wgpu::FilterMode::Nearest;
        let mut egui_renderer = render_state.renderer.write();
        match self.texture {
            Some((id, registered)) if registered == size => Some(id),
            Some((id, _)) => {
                egui_renderer.update_egui_texture_from_wgpu_texture(
                    &render_state.device,
                    view,
                    filter,
                    id,
                );
                self.texture = Some((id, size));
                Some(id)
            }
            None => {
                let id = egui_renderer.register_native_texture(&render_state.device, view, filter);
                self.texture = Some((id, size));
                Some(id)
            }
        }
    }

    fn handle_input(&mut self, ui: &egui::Ui, response: &egui::Response, rect: Rect) {
        let camera = &mut self.viewer.camera;
        let multi_touch = ui.input(|input| input.multi_touch());
        if let Some(touch) = multi_touch {
            camera.zoom(touch.zoom_delta);
            camera.roll(touch.rotation_delta);
            camera.pan(
                touch.translation_delta.x,
                touch.translation_delta.y,
                rect.height(),
            );
        } else if response.dragged_by(PointerButton::Primary) {
            let delta = response.drag_delta() * ROTATE_SPEED;
            camera.rotate(delta.x, delta.y);
        } else if response.dragged_by(PointerButton::Secondary)
            || response.dragged_by(PointerButton::Middle)
        {
            let delta: Vec2 = response.drag_delta();
            camera.pan(delta.x, delta.y, rect.height());
        }

        if response.hovered() {
            let (scroll, pinch) =
                ui.input(|input| (input.smooth_scroll_delta.y, input.zoom_delta()));
            camera.zoom((scroll * SCROLL_ZOOM_SPEED).exp() * pinch);
        }
        if response.double_clicked() {
            self.viewer.reset_view();
        }
    }
}

impl eframe::App for MolvizApp {
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let dropped =
            ui.input(|input| input.raw.dropped_files.first().map(|f| f.path().to_owned()));
        if let Some(path) = dropped {
            self.viewer.open_path(&path);
        }

        egui::Panel::top("top").show(ui, |ui| self.top_bar(ui));
        if self.viewer.num_frames() > 1 {
            egui::Panel::bottom("frames").show(ui, |ui| self.frame_bar(ui));
        }
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ui, |ui| self.viewport(ui, frame));
    }
}
