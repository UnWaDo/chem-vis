//! The egui interface. Kept thin so that it can be replaced by a native one without touching the
//! core.

mod auxiliary;
mod axes;
#[cfg(all(
    feature = "calculation",
    not(any(target_arch = "wasm32", target_os = "android"))
))]
mod calculation;
mod color_scale;
mod controls;
#[cfg(all(
    test,
    feature = "editor",
    feature = "calculation",
    feature = "view",
    not(any(target_arch = "wasm32", target_os = "android"))
))]
mod desktop_test;
use controls::{Action, Controls, Preferences};
#[cfg(feature = "editor")]
mod editor;
mod export;
mod icons;
use icons::Icon;
#[cfg(feature = "editor")]
use icons::drop_button;
#[cfg(feature = "plugins")]
mod extensions;
mod inbox;
mod modules;
mod navigation;
mod plots;
mod source;
mod units;
#[cfg(feature = "view")]
mod view;
mod widgets;
mod xyz_energy;
pub type ImportView = Box<dyn FnMut() -> Result<Option<(String, String)>, String>>;
pub type ExportView = Box<dyn FnMut(&str) -> Result<(), String>>;

use std::path::PathBuf;

use eframe::egui::{
    self, Align2, Color32, FontId, PointerButton, Rect, SafeAreaInsets, Sense, Vec2, pos2, vec2,
};
use eframe::egui_wgpu::{self, WgpuConfiguration, WgpuSetup};
use glam::Vec3;
#[cfg(feature = "view")]
use molviz_app::AtomStyle;
#[cfg(any(
    feature = "view",
    all(
        feature = "calculation",
        not(any(target_arch = "wasm32", target_os = "android"))
    )
))]
use molviz_app::Coloring;
use molviz_app::{Labels, Viewer, modules::Builtin};
use molviz_core::{Element, FrameSetKind, Section, SeriesAxis, SourceSpan};
use molviz_render::{OrbitCamera, SceneRenderer};

pub use inbox::{Inbox, Incoming};
use units::{EnergyUnit, IrAxis, UvAxis};
use plots::VibrationalSpectrum;
use widgets::{centered, energy_plot, mode_label, play_button, section_labels};

/// Radians per point of drag.
const ROTATE_SPEED: f32 = 0.01;
/// Zoom exponent per point of scroll.
const SCROLL_ZOOM_SPEED: f32 = 0.002;
/// Radians per second with an arrow key held.
const KEY_ROTATE_SPEED: f32 = 1.6;
/// Viewport heights per second with Ctrl and an arrow key held.
const KEY_PAN_SPEED: f32 = 0.6;
/// Zoom exponent per second with + or − held.
const KEY_ZOOM_SPEED: f32 = 1.2;
const BACKGROUND_DARK: [u8; 3] = [24, 26, 32];
const BACKGROUND_LIGHT: [u8; 3] = [244, 244, 246];
const DEFAULT_RATE: f64 = 10.0;
/// Frames per second the player can be set to.
const RATES: std::ops::RangeInclusive<f64> = 0.1..=120.0;
/// From this width, in points, sections and modes go to a side panel.
const WIDE_LAYOUT: f32 = 900.0;
/// More labels than this would hide the molecule and slow drawing down.
const MAX_LABELS: usize = 3000;

/// How much of the window is under system bars and cutouts, in physical pixels: left, top, right,
/// bottom.
pub type SafeArea = Box<dyn Fn() -> [f32; 4]>;

/// Opens again a recent project of the platform's own sources, by its URI.
pub type Reopen = Box<dyn FnMut(&str)>;

#[cfg(target_arch = "wasm32")]
pub type BrowserConnect = Box<dyn FnMut(&str, &str, &str, &str)>;
#[cfg(target_arch = "wasm32")]
pub type DownloadSettings = Box<dyn FnMut(&str)>;

/// The platform's file dialog or download. Receives the suggested filename and text.
pub type SaveFile = Box<dyn FnMut(&str, &str)>;
/// Empty ID for installation. A reader receives only the explicitly picked file.
pub type PickExtension = Box<dyn FnMut(&str, &str)>;

/// What the platform shell provides.
#[derive(Default)]
pub struct Startup {
    /// A file to open instead of the demo molecule.
    pub path: Option<PathBuf>,
    /// Shows a file picker, on platforms that have one. What is picked arrives in `inbox`, at
    /// once or later.
    pub pick_file: Option<Box<dyn FnMut()>>,
    pub save_file: Option<SaveFile>,
    pub pick_extension: Option<PickExtension>,
    pub import_view: Option<ImportView>,
    pub export_view: Option<ExportView>,
    #[cfg(all(
        feature = "calculation",
        not(any(target_arch = "wasm32", target_os = "android"))
    ))]
    pub output_folder: Option<Box<dyn FnMut() -> Option<PathBuf>>>,
    pub pick_cube: Option<Box<dyn FnMut(u32)>>,
    /// Shows a folder picker, for a project; what is picked arrives in `inbox`.
    pub pick_folder: Option<Box<dyn FnMut()>>,
    /// Opens again a recent project of the platform's own sources, by its URI.
    pub reopen: Option<Reopen>,
    #[cfg(target_arch = "wasm32")]
    pub connect: Option<BrowserConnect>,
    #[cfg(target_arch = "wasm32")]
    pub download_settings: Option<DownloadSettings>,
    pub inbox: Inbox,
    /// Where settings, recent files and project indexes are kept.
    pub data_dir: Option<PathBuf>,
    /// How much of the window is under system bars and cutouts, in physical pixels: left, top,
    /// right, bottom.
    pub safe_area: Option<SafeArea>,
    /// Controls sized for fingers, and the toolbar at the bottom, within reach of a thumb.
    pub touch: bool,
    /// Explicit native clipboard request; replies through Incoming::PasteLink.
    pub paste_link: Option<Box<dyn FnMut()>>,
}

/// The wgpu settings the renderer expects; `WGPU_BACKEND` overrides the choice of backend.
pub fn wgpu_options() -> WgpuConfiguration {
    let mut options = WgpuConfiguration::default();
    if let WgpuSetup::CreateNew(setup) = &mut options.wgpu_setup {
        setup.instance_descriptor.backends = molviz_render::preferred_backends().with_env();
    }
    options
}

/// What a click in the list of sections chose, so that a drawer knows whether to close.
enum Picked {
    Nothing,
    /// Frames to look at.
    Frames,
    /// A set of modes, to choose one from next.
    Modes,
    Mode,
}

/// How the toolbar gets at the sections.
#[derive(Clone, Copy, PartialEq, Eq)]
enum SectionsAccess {
    None,
    /// Shows or hides the side panel.
    PanelToggle,
    /// Opens the drawer.
    Drawer,
}

struct Player {
    playing: bool,
    /// Frames per second.
    rate: f64,
    /// When to show the next frame, in egui time.
    next_step: f64,
}

pub struct MolvizApp {
    viewer: Viewer,
    #[cfg(feature = "editor")]
    editor: Option<editor::EditorPane>,
    navigation: navigation::Navigation,
    #[cfg(feature = "view")]
    view_panel: view::ViewPanel,
    #[cfg(all(
        feature = "calculation",
        not(any(target_arch = "wasm32", target_os = "android"))
    ))]
    calculation: calculation::CalculationPanel,
    save_file: Option<SaveFile>,
    #[cfg(feature = "plugins")]
    extensions: extensions::Extensions,
    export: Option<export::ExportPanel>,
    xyz_energy: Option<xyz_energy::EnergyDialog>,
    controls: Controls,
    preferences: Option<Preferences>,
    renderer: SceneRenderer,
    #[cfg(not(target_arch = "wasm32"))]
    github_icon: egui::TextureHandle,
    /// The renderer's texture as egui knows it, with the size it had when registered.
    texture: Option<(egui::TextureId, (u32, u32))>,
    pick_file: Option<Box<dyn FnMut()>>,
    pick_cube: Option<Box<dyn FnMut(u32)>>,
    document_generation: u32,
    pick_folder: Option<Box<dyn FnMut()>>,
    reopen: Option<Reopen>,
    #[cfg(target_arch = "wasm32")]
    connect: Option<BrowserConnect>,
    #[cfg(target_arch = "wasm32")]
    download_settings: Option<DownloadSettings>,
    inbox: Inbox,
    safe_area: Option<SafeArea>,
    touch: bool,
    paste_link: Option<Box<dyn FnMut()>>,
    player: Player,
    /// The side panel of a wide window, which the user may hide.
    side_panel: bool,
    /// The drawer that stands in for it elsewhere.
    drawer: bool,
    /// The window with the IR spectrum of the modes looked at.
    spectrum: bool,
    /// The window with the elements of numeric atom types.
    atom_types: bool,
    /// The window with the UV-Vis spectrum, and the widths of the bands of both spectra.
    uv_spectrum: bool,
    ir_width: f64,
    vibrational_kind: VibrationalSpectrum,
    uv_width: f64,
    /// Which of the logged quantities the plot shows.
    series_choice: usize,
    panel_tab: PanelTab,
    /// The name typed for a new preset of atom types.
    preset_name: String,
    /// The plot of the frames in view, with a table, in a window of its own.
    plot_window: bool,
    energy_unit: EnergyUnit,
    ir_axis: IrAxis,
    uv_axis: UvAxis,
    /// The excited state picked in the UV-Vis spectrum or its table.
    uv_state: Option<usize>,
    /// Where settings and the cache of remote projects are kept.
    #[cfg(not(target_arch = "wasm32"))]
    data_dir: Option<PathBuf>,
    /// What is being done in the background, such as connecting to a server.
    busy: Option<String>,
    /// The form for a link to a Nextcloud share or a WebDAV folder, while shown.
    link_form: Option<LinkForm>,
    source: source::SourceView,
    auxiliary: [auxiliary::AuxiliaryWindow; 4],
}

/// What the user types to open a remote folder.
#[derive(Default)]
struct LinkForm {
    link: String,
    user: String,
    password: String,
}

/// What the side panel or the drawer shows.
#[derive(Clone, Copy, PartialEq, Eq)]
enum PanelTab {
    /// The data sets of the project.
    Files,
    /// The optimizations, sets of modes and so on of the file open.
    Sections,
    Summary,
    Volume,
}

impl MolvizApp {
    pub fn new(context: &eframe::CreationContext<'_>, startup: Startup) -> Result<Self, String> {
        let render_state = context
            .wgpu_render_state
            .as_ref()
            .ok_or("the app needs the wgpu renderer")?;
        let mut viewer = Viewer::new();
        if let Some(dir) = &startup.data_dir {
            viewer.use_storage(dir);
        }
        match &startup.path {
            Some(path) => viewer.open_local(path),
            None => viewer.open_demo(),
        }
        startup.inbox.attach(&context.egui_ctx);
        if startup.touch {
            context.egui_ctx.all_styles_mut(|style| {
                let spacing = &mut style.spacing;
                spacing.interact_size = vec2(44.0, 34.0);
                spacing.button_padding = vec2(12.0, 7.0);
                spacing.item_spacing = vec2(10.0, 8.0);
                spacing.slider_rail_height = 6.0;
                spacing.icon_width = 22.0;
                spacing.icon_width_inner = 14.0;
            });
        }
        let preference = |key| viewer.preference(key).map(str::to_owned);
        let energy_unit = preference("energy_unit")
            .and_then(|u| EnergyUnit::from_label(&u))
            .unwrap_or_default();
        let ir_axis = preference("ir_axis")
            .and_then(|u| IrAxis::from_unit(&u))
            .unwrap_or_default();
        let uv_axis = preference("uv_axis")
            .and_then(|u| UvAxis::from_unit(&u))
            .unwrap_or_default();
        let rate = preference("frames_per_second")
            .and_then(|r| r.parse::<f64>().ok())
            .filter(|r| RATES.contains(r))
            .unwrap_or(DEFAULT_RATE);
        let mut app = Self {
            controls: Controls::load(&viewer),
            preferences: None,
            viewer,
            #[cfg(feature = "editor")]
            editor: None,
            navigation: navigation::Navigation::default(),
            #[cfg(feature = "view")]
            view_panel: view::ViewPanel::from_startup(startup.import_view, startup.export_view),
            #[cfg(all(
                feature = "calculation",
                not(any(target_arch = "wasm32", target_os = "android"))
            ))]
            calculation: calculation::CalculationPanel::new(startup.output_folder),
            save_file: startup.save_file,
            #[cfg(feature = "plugins")]
            extensions: extensions::Extensions::new(startup.pick_extension),
            export: None,
            xyz_energy: None,
            renderer: SceneRenderer::new(&render_state.adapter, &render_state.device),
            #[cfg(not(target_arch = "wasm32"))]
            github_icon: {
                let icon =
                    eframe::icon_data::from_png_bytes(include_bytes!("../assets/github.png"))
                        .map_err(|error| error.to_string())?;
                let image = egui::ColorImage::from_rgba_unmultiplied(
                    [icon.width as usize, icon.height as usize],
                    &icon.rgba,
                );
                context
                    .egui_ctx
                    .load_texture("GitHub", image, egui::TextureOptions::LINEAR)
            },
            texture: None,
            pick_file: startup.pick_file,
            pick_cube: startup.pick_cube,
            document_generation: 0,
            pick_folder: startup.pick_folder,
            reopen: startup.reopen,
            #[cfg(target_arch = "wasm32")]
            connect: startup.connect,
            #[cfg(target_arch = "wasm32")]
            download_settings: startup.download_settings,
            inbox: startup.inbox,
            safe_area: startup.safe_area,
            touch: startup.touch,
            paste_link: startup.paste_link,
            player: Player {
                playing: false,
                rate,
                next_step: 0.0,
            },
            side_panel: true,
            drawer: false,
            spectrum: false,
            atom_types: false,
            uv_spectrum: false,
            ir_width: widgets::IR_BAND_WIDTH,
            vibrational_kind: VibrationalSpectrum::Ir,
            uv_width: widgets::UV_BAND_WIDTH,
            series_choice: 0,
            panel_tab: PanelTab::Sections,
            preset_name: String::new(),
            plot_window: false,
            energy_unit,
            ir_axis,
            uv_axis,
            uv_state: None,
            #[cfg(not(target_arch = "wasm32"))]
            data_dir: startup.data_dir,
            busy: None,
            link_form: None,
            source: source::SourceView::default(),
            auxiliary: Default::default(),
        };
        app.after_open();
        Ok(app)
    }

    fn open_incoming(&mut self) {
        for item in self.inbox.take() {
            match item {
                Incoming::Extension { id, data } => {
                    #[cfg(feature = "plugins")]
                    self.on_extension_file(&id, data);
                    #[cfg(not(feature = "plugins"))]
                    {
                        let _ = (id, data);
                        self.viewer.error = Some("This build has no WebAssembly support".into());
                    }
                }
                Incoming::Cube {
                    generation,
                    name,
                    file,
                } => {
                    if generation == self.document_generation {
                        match self.viewer.add_cube(&name, file) {
                            Ok(()) => self.viewer.error = None,
                            Err(e) => self.viewer.error = Some(e),
                        }
                    }
                }
                Incoming::Bytes { name, key, bytes } => {
                    self.busy = None;
                    self.open_incoming_document(|v| v.open_named_file(&name, &key, bytes));
                }
                Incoming::Open(path) => {
                    self.open_incoming_document(|v| v.open_local(&path));
                }
                Incoming::Project { name, key, vfs } => {
                    self.busy = None;
                    self.open_incoming_document(|v| v.open_project(&name, &key, vfs, None));
                }
                Incoming::PasteLink(text) => {
                    if let Some(form) = &mut self.link_form {
                        form.link = text.trim().to_owned();
                    }
                }
                Incoming::Failed(message) => {
                    self.busy = None;
                    self.viewer.error = Some(message);
                }
            }
        }
        #[cfg(target_arch = "wasm32")]
        if self.viewer.finish_browser_open() {
            self.after_open();
        }
    }

    /// A file or project was opened: show its sections, or its files if no file is open.
    fn after_open(&mut self) {
        if self.viewer.error.is_some() {
            return;
        }
        self.navigation.external_document();
        self.reset_document_ui();
    }

    fn reset_document_ui(&mut self) {
        self.export = None;
        self.xyz_energy = None;
        self.drawer = false;
        self.spectrum = false;
        self.uv_spectrum = false;
        self.plot_window = false;
        self.atom_types = false;
        #[cfg(feature = "view")]
        self.view_panel.new_document();
        self.document_generation = self.document_generation.wrapping_add(1);
        self.player.playing = false;
        self.series_choice = 0;
        self.uv_state = None;
        self.source = source::SourceView::default();
        self.panel_tab = if self.viewer.project().is_some() && self.viewer.opened_path().is_none() {
            PanelTab::Files
        } else if !self.viewer.volume_fields().is_empty() {
            PanelTab::Volume
        } else {
            PanelTab::Sections
        };
        if self.viewer.project().is_some() {
            self.side_panel = true;
            // Nothing to look at yet: the files to choose from.
            self.drawer = self.viewer.opened_path().is_none();
        } else {
            self.side_panel = !self.viewer.sections().is_empty()
                || !self.viewer.summary().is_empty()
                || !self.viewer.volume_fields().is_empty();
        }
    }

    /// Pickers for a file or a folder, then what was opened recently.
    fn open_menu(&mut self, ui: &mut egui::Ui) {
        if let Some(pick) = self.pick_file.as_mut()
            && ui
                .add(Icon::File.button("Open file…"))
                .on_hover_text(self.controls.hint(Action::Open, "Open a file or archive"))
                .clicked()
        {
            ui.close();
            pick();
        }
        #[cfg(feature = "plugins")]
        self.extension_readers(ui);
        if let Some(pick) = self.pick_folder.as_mut()
            && ui
                .add(Icon::Folder.button("Open folder…"))
                .on_hover_text(
                    self.controls
                        .hint(Action::Folder, "Open a folder as a project"),
                )
                .clicked()
        {
            ui.close();
            pick();
        }
        if ui
            .add(Icon::Link.button("Open link…"))
            .on_hover_text(
                self.controls
                    .hint(Action::Link, "Open a Nextcloud link or WebDAV folder"),
            )
            .clicked()
        {
            ui.close();
            self.link_form = Some(LinkForm::default());
        }
        #[cfg(feature = "editor")]
        if self.viewer.module_enabled(Builtin::Editor)
            && ui
                .add(Icon::Build.button("New structure"))
                .on_hover_text(self.controls.hint(Action::New, "New structure"))
                .clicked()
        {
            self.start_editor(true);
            ui.close();
        }
        if ui
            .add_enabled(self.viewer.num_atoms() > 0, Icon::Save.button("Export…"))
            .on_hover_text(self.controls.hint(Action::Export, "Export structure"))
            .clicked()
        {
            self.open_export();
            ui.close();
        }
        ui.separator();
        self.recent_menu(ui);
    }

    /// Connects to a remote folder in the background; the project arrives in the inbox.
    fn open_remote(&mut self, link: String, user: String, password: String) {
        if self.busy.is_some() {
            return;
        }
        self.busy = Some(format!(
            "Connecting to {}…",
            molviz_vfs::remote::name_of(&link)
        ));
        self.viewer.error = None;
        #[cfg(target_arch = "wasm32")]
        if let Some(connect) = &mut self.connect {
            let remote = molviz_vfs::Remote::from_share_link(&link, &password)
                .unwrap_or_else(|| molviz_vfs::Remote::folder(&link, &user, &password));
            connect(link.trim(), &remote.url, &remote.user, &remote.password);
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let inbox = self.inbox.clone();
            let data_dir = self.data_dir.clone();
            std::thread::spawn(move || {
                let item =
                    match molviz_app::remote::connect(&link, &user, &password, data_dir.as_deref())
                    {
                        Ok(connected) => Incoming::Project {
                            name: connected.name,
                            key: connected.key,
                            vfs: connected.vfs,
                        },
                        Err(message) => Incoming::Failed(message),
                    };
                inbox.push(item);
            });
        }
    }

    /// The form for a link: a public link needs only a password if the share has one; another
    /// WebDAV folder may need a user name too.
    fn link_window(&mut self, ui: &egui::Ui) {
        let Some(form) = &mut self.link_form else {
            return;
        };
        let context = ui.ctx().clone();
        let content = context.content_rect();
        let mut open = true;
        let mut submit = false;
        let paste_link = &mut self.paste_link;
        egui::Window::new("Open a link")
            .order(egui::Order::Foreground)
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .pivot(Align2::CENTER_TOP)
            .default_pos(content.center_top() + vec2(0.0, 60.0))
            .constrain_to(content)
            .show(&context, |ui| {
                let width = (content.width() - 60.0).clamp(200.0, 460.0);
                ui.label("Nextcloud public link, or the URL of a WebDAV folder");
                let link = ui.add(
                    egui::TextEdit::singleline(&mut form.link)
                        .hint_text("https://cloud.example.org/s/…")
                        .desired_width(width),
                );
                if ui.button("Paste link").clicked() {
                    if let Some(paste) = paste_link.as_mut() {
                        paste();
                    } else {
                        link.request_focus();
                        ui.ctx().send_viewport_cmd(egui::ViewportCommand::RequestPaste);
                    }
                }
                let share = molviz_vfs::Remote::from_share_link(&form.link, "").is_some();
                if !share && !form.link.trim().is_empty() {
                    ui.add(
                        egui::TextEdit::singleline(&mut form.user)
                            .hint_text("User name")
                            .desired_width(width),
                    );
                }
                let password = ui.add(
                    egui::TextEdit::singleline(&mut form.password)
                        .password(true)
                        .hint_text(if share {
                            "Password of the share, if it has one"
                        } else {
                            "Password or app password"
                        })
                        .desired_width(width),
                );
                let entered = (link.lost_focus() || password.lost_focus())
                    && ui.input(|input| input.key_pressed(egui::Key::Enter));
                ui.weak("Files are cached on this device and open offline later.");
                let ready = form.link.trim().starts_with("http");
                let clicked = ui.add_enabled(ready, egui::Button::new("Open")).clicked();
                submit = ready && (clicked || entered);
            });
        if submit {
            let form = self.link_form.take().unwrap_or_default();
            self.open_remote(form.link, form.user, form.password);
        } else if !open {
            self.link_form = None;
        }
    }

    /// Recent projects first, then files. A path opens directly; a URI needs the platform.
    fn recent_menu(&mut self, ui: &mut egui::Ui) {
        let entries: Vec<(bool, String)> = (self
            .viewer
            .recent_projects()
            .iter()
            .map(|p| (true, p.clone())))
        .chain(
            self.viewer
                .recent_files()
                .iter()
                .map(|f| (false, f.clone())),
        )
        .collect();
        if entries.is_empty() {
            ui.label("Nothing opened yet");
            return;
        }
        let mut chosen = None;
        let mut last_kind = None;
        for (project, entry) in &entries {
            if last_kind.is_some_and(|k| k != *project) {
                ui.separator();
            }
            last_kind = Some(*project);
            let name = display_name(entry);
            let label = if *project { format!("{name}/") } else { name };
            if ui.button(label).on_hover_text(entry.as_str()).clicked() {
                chosen = Some(entry.clone());
                ui.close();
            }
        }
        if let Some(entry) = chosen {
            if molviz_vfs::remote::is_remote(&entry) {
                self.open_remote(entry, String::new(), String::new());
            } else if entry.contains("://") {
                if let Some(reopen) = self.reopen.as_mut() {
                    reopen(&entry);
                }
            } else {
                self.inbox.push(Incoming::Open(entry.into()));
            }
        }
    }

    fn toolbar(&mut self, ui: &mut egui::Ui, sections: SectionsAccess) {
        use egui::containers::menu::MenuButton;
        let reserve = if cfg!(target_arch = "wasm32") && !self.touch {
            42.
        } else {
            0.
        };
        let available = ui.available_width() - reserve;
        let back_label = available >= 635.;
        let back_width = if !self.navigation.can_go_back() {
            0.
        } else if back_label {
            72.
        } else {
            38.
        };
        let width = available - back_width;
        let labels = width >= 604.;
        let small = width < 400.;
        let summary = self.viewer.name().map(|name| {
            let (n, b) = (self.viewer.num_atoms(), self.viewer.num_bonds());
            let atoms = if n == 1 { "atom" } else { "atoms" };
            let bonds = if b == 1 { "bond" } else { "bonds" };
            format!("{name}  ·  {n} {atoms}  ·  {b} {bonds}")
        });
        ui.horizontal(|ui| {
            ui.spacing_mut().interact_size.y = if self.touch { 36. } else { 29. };
            ui.spacing_mut().button_padding = vec2(if small { 4. } else { 7. }, 4.);
            ui.spacing_mut().item_spacing.x = if small { 3. } else { 5. };
            self.navigation.back_button(ui, back_label);
            match sections {
                SectionsAccess::PanelToggle => {
                    if ui
                        .add(Icon::Panel.tab("", self.side_panel))
                        .accessible_name("Panel")
                        .on_hover_text("Sections, files and results")
                        .clicked()
                    {
                        self.side_panel = !self.side_panel;
                    }
                }
                SectionsAccess::Drawer => {
                    let panel = if width >= 380. { "Panel" } else { "" };
                    if ui
                        .add(Icon::Panel.button(panel))
                        .accessible_name("Panel")
                        .on_hover_text("Sections, files and results")
                        .clicked()
                    {
                        self.drawer = true;
                    }
                }
                SectionsAccess::None => {}
            }
            let open = if small {
                Icon::Folder.button("")
            } else {
                Icon::Folder.menu("File")
            };
            MenuButton::from_button(open)
                .ui(ui, |ui| self.open_menu(ui))
                .0
                .accessible_name("File")
                .on_hover_text("Open, create or export a structure");
            if self.viewer.has_source() {
                let (icon, label) = if self.source.visible {
                    (Icon::OpenViewer, "Molecule")
                } else {
                    (Icon::Source, "Source")
                };
                if ui
                    .add(icon.button(if labels { label } else { "" }))
                    .accessible_name(label)
                    .on_hover_text(self.controls.hint(Action::Source, label))
                    .clicked()
                {
                    self.toggle_source();
                }
            }
            #[cfg(feature = "view")]
            if self.viewer.module_enabled(Builtin::View) {
                self.view_panel.toolbar_selector = width >= 745.;
                if self.view_panel.toolbar_selector {
                    self.view_panel.selector(ui, &mut self.viewer, None, 132.);
                }
                let view = Icon::View.tab(
                    if width >= 375. { "View" } else { "" },
                    self.view_panel.open && !self.source.visible,
                );
                if ui
                    .add(view)
                    .accessible_name("View")
                    .on_hover_text(
                        self.controls
                            .hint(Action::View, "Style, colors, camera and saved views"),
                    )
                    .clicked()
                {
                    self.view_panel.open = !self.view_panel.open || self.source.visible;
                    self.source.visible = false;
                }
            }
            if Icon::Fit
                .action(ui, &self.controls.hint(Action::Fit, "Fit to window"))
                .clicked()
            {
                self.viewer.reset_view();
            }
            if width >= 420. {
                ui.separator();
            }
            #[cfg(feature = "editor")]
            if self.viewer.module_enabled(Builtin::Editor)
                && ui
                    .add_enabled(
                        self.viewer.num_atoms() > 0,
                        Icon::Edit.button(if labels { "Edit" } else { "" }),
                    )
                    .accessible_name("Edit")
                    .on_hover_text(self.controls.hint(Action::Edit, "Edit structure"))
                    .clicked()
            {
                self.start_editor(false);
            }
            #[cfg(all(
                feature = "calculation",
                not(any(target_arch = "wasm32", target_os = "android"))
            ))]
            if self.viewer.module_enabled(Builtin::Calculation) {
                self.calculate_button(ui, labels);
            }
            let tools = if labels {
                Icon::Tools.menu("Tools")
            } else {
                Icon::Tools.button("")
            };
            MenuButton::from_button(tools)
                .ui(ui, |ui| self.tools_menu(ui))
                .0
                .accessible_name("Tools")
                .on_hover_text("Measurements, bonds and spectra");
            if Icon::Settings
                .action(ui, &self.controls.hint(Action::Settings, "Settings"))
                .clicked()
            {
                self.open_preferences();
            }
            if width >= 970.
                && let Some(summary) = &summary
            {
                ui.add_space(5.);
                let size = [
                    (ui.available_width() - reserve).max(0.),
                    ui.spacing().interact_size.y,
                ];
                ui.add_sized(
                    size,
                    egui::Label::new(egui::RichText::new(summary).weak()).truncate(),
                )
                .on_hover_text(summary);
            }
        });
        ui.vertical_centered(|ui| {
            if width < 970.
                && let Some(summary) = &summary
            {
                ui.add(egui::Label::new(egui::RichText::new(summary).small().weak()).truncate());
            }
            if let Some(busy) = &self.busy {
                centered(ui, "busy", |ui| {
                    ui.spinner();
                    ui.label(busy);
                });
            }
            if let Some(error) = &self.viewer.error {
                ui.colored_label(ui.visuals().error_fg_color, error);
            }
        });
    }

    fn toggle_source(&mut self) {
        self.source.visible = !self.source.visible;
        self.player.playing = false;
        if self.source.visible && self.source.page.is_none() {
            self.load_source(1, 1);
        }
    }

    fn tools_menu(&mut self, ui: &mut egui::Ui) {
        #[cfg(feature = "plugins")]
        self.extension_tools(ui);
        if self.viewer.has_explicit_bonds() {
            ui.weak("Using stored connectivity");
        } else {
            if ui
                .button("Rebond")
                .on_hover_text(self.controls.hint(
                    Action::Rebond,
                    "Find bonds using covalent radii for this geometry",
                ))
                .clicked()
            {
                self.viewer.rebond();
                ui.close();
            }
            let mut auto = self.viewer.auto_rebond();
            if ui
                .checkbox(&mut auto, "Rebond every frame")
                .on_hover_text("For scans and trajectories in which bonds form and break")
                .changed()
            {
                self.viewer.set_auto_rebond(auto);
            }
        }
        ui.separator();
        if ui
            .checkbox(
                &mut self.spectrum,
                (Icon::Vibrations.shape(17.), "Vibrational spectra"),
            )
            .on_hover_text(self.controls.hint(
                Action::Frequencies,
                "Show spectra and a table of frequencies",
            ))
            .changed()
        {
            self.select_frequencies();
            ui.close();
        }
        if self.viewer.excitations().is_some()
            && ui
                .checkbox(&mut self.uv_spectrum, "UV-Vis spectrum")
                .on_hover_text("Of the excited states")
                .changed()
        {
            ui.close();
        }
        ui.separator();
        ui.weak("Click atoms to measure; Keep leaves the value on screen");
        let labels: Vec<String> = self
            .viewer
            .measurements()
            .iter()
            .filter_map(|m| self.viewer.measurement_label(m))
            .collect();
        let mut removed = None;
        for (index, label) in labels.iter().enumerate() {
            ui.horizontal(|ui| {
                ui.label(label);
                if Icon::Close.action(ui, "Remove measurement").clicked() {
                    removed = Some(index);
                }
            });
        }
        if let Some(index) = removed {
            self.viewer.remove_measurement(index);
        }
        if !labels.is_empty() && ui.button("Clear measurements").clicked() {
            self.viewer.clear_measurements();
        }
        if !self.viewer.atom_types().is_empty()
            && ui
                .checkbox(&mut self.atom_types, "Atom types")
                .on_hover_text("The element of each numeric type")
                .changed()
        {
            ui.close();
        }
    }

    /// The UV-Vis spectrum of the excited states and a table of them, in a window of its own.
    fn uv_window(&mut self, ui: &egui::Ui) {
        if !self.uv_spectrum {
            self.auxiliary[0].hide();
            return;
        }
        let Some(states) = self.viewer.excitations().map(|e| e.states.clone()) else {
            self.uv_spectrum = false;
            return;
        };
        let context = ui.ctx().clone();
        let mut open = true;
        let old_axis = self.uv_axis;
        let (sigma, axis, state) = (&mut self.uv_width, &mut self.uv_axis, &mut self.uv_state);
        self.auxiliary[0].show(&context, "uv spectrum", "UV-Vis spectrum", &mut open, self.touch, |ui| {
                ui.horizontal_wrapped(|ui| {
                    choice(ui, "uv axis", axis, &UvAxis::ALL, |a| a.unit());
                    ui.add(
                        egui::Slider::new(sigma, 0.02..=1.0)
                            .logarithmic(true)
                            .text("band width (σ), eV")
                            .fixed_decimals(2),
                    );
                });
                let axis = *axis;
                let current = *state;
                let picked = plots::plot_and_table(
                    ui,
                    |ui, size| plots::uv_spectrum(ui, &states, *sigma, axis, current, size),
                    |ui| {
                        let headers = ["State", "eV", "nm", "cm-1", "f"];
                        let cell = |row: usize, col: usize| {
                            let ev = states[row].energy_ev;
                            match col {
                                0 => (row + 1).to_string(),
                                1 => format!("{ev:.3}"),
                                2 => format!("{:.1}", UvAxis::Wavelength.of_ev(ev)),
                                3 => format!("{:.0}", UvAxis::Wavenumber.of_ev(ev)),
                                _ => format!("{:.4}", states[row].oscillator_strength),
                            }
                        };
                        plots::table(ui, "uv table", &headers, states.len(), cell, current)
                    },
                );
                if let Some(row) = picked.0.or(picked.1) {
                    *state = Some(row);
                }
            });
        self.uv_spectrum = open;
        if self.uv_axis != old_axis {
            self.viewer.set_preference("uv_axis", self.uv_axis.unit());
        }
    }

    /// The IR spectrum and a table of the modes in a window of its own; a click on a line or a
    /// row animates that mode.
    fn spectrum_window(&mut self, ui: &egui::Ui) {
        if !self.spectrum {
            self.auxiliary[1].hide();
            return;
        }
        let context = ui.ctx().clone();
        let mut open = true;
        let mut picked = None;
        let old_axis = self.ir_axis;
        let current = self.viewer.selected_frequency();
        let modes = self.viewer.vibrations().map(|v| v.modes.as_slice());
        let mut section = self.viewer.section();
        let labels = section_labels(self.viewer.sections());
        let choices: Vec<_> = labels
            .iter()
            .enumerate()
            .filter(|(i, _)| matches!(self.viewer.sections()[*i], Section::Vibrations(_)))
            .collect();
        let (axis, band_width, kind) = (
            &mut self.ir_axis,
            &mut self.ir_width,
            &mut self.vibrational_kind,
        );
        self.auxiliary[1].show(&context, "vibrational spectra", "Vibrational spectra", &mut open, self.touch, |ui| {
            if choices.len() > 1 || (modes.is_none() && !choices.is_empty()) {
                egui::ComboBox::from_id_salt("frequency set")
                    .selected_text(section.filter(|_| modes.is_some()).map_or("Select frequencies", |i| labels[i].as_str()))
                    .show_ui(ui, |ui| {
                        for &(index, label) in &choices {
                            ui.selectable_value(&mut section, Some(index), label);
                        }
                    });
            }
            match modes {
                Some(modes) => {
                    ui.horizontal_wrapped(|ui| {
                        choice(ui, "vibrational kind", kind, &[VibrationalSpectrum::Ir, VibrationalSpectrum::Raman], |k| k.label());
                        choice(ui, "ir axis", axis, &IrAxis::ALL, |a| a.unit());
                        if kind.has_lines(modes) {
                            ui.add(
                                egui::Slider::new(band_width, 2.0..=100.0)
                                    .text("band width, cm-1")
                                    .fixed_decimals(0),
                            );
                        } else {
                            ui.weak(match kind {
                                VibrationalSpectrum::Ir => "No IR intensities · showing frequencies by mode",
                                VibrationalSpectrum::Raman => "No Raman activities · showing frequencies by mode",
                            });
                        }
                    });
                    let axis = *axis;
                    let band_width = *band_width;
                    let kind = *kind;
                    let chosen = plots::plot_and_table(
                        ui,
                        |ui, size| {
                            if kind.has_lines(modes) {
                                plots::vibrational_spectrum(ui, modes, kind, current, band_width, axis, size)
                            } else {
                                let points: Vec<_> = modes.iter().enumerate().map(|(i, m)| {
                                    let value = if axis == IrAxis::Wavelength && m.frequency <= 0. {
                                        f64::NAN
                                    } else {
                                        axis.convert(m.frequency)
                                    };
                                    ((i + 1) as f64, value)
                                }).collect();
                                plots::line_plot(ui, &points, current, size, "Mode", axis.label())
                            }
                        },
                        |ui| {
                            let headers = ["Mode", axis.unit(), kind.unit()];
                            let decimals = axis.decimals();
                            let cell = |row: usize, col: usize| {
                                let mode = &modes[row];
                                match col {
                                    0 => (row + 1).to_string(),
                                    // An imaginary mode has no wavelength.
                                    1 if mode.frequency < 0.0 && axis == IrAxis::Wavelength => {
                                        format!("{:.1} cm-1", mode.frequency)
                                    }
                                    1 => format!("{:.decimals$}", axis.convert(mode.frequency)),
                                    _ => kind.intensity(mode)
                                        .map_or("—".to_owned(), |i| format!("{i:.2}")),
                                }
                            };
                            plots::table(ui, "ir table", &headers, modes.len(), cell, current)
                        },
                    );
                    picked = chosen.0.or(chosen.1);
                }
                None => {
                    if choices.is_empty() {
                        ui.label("No frequencies in this structure. Open an ORCA .hess file or a frequency output.");
                    }
                }
            }
        });
        self.spectrum = open;
        if self.ir_axis != old_axis {
            self.viewer.set_preference("ir_axis", self.ir_axis.unit());
        }
        if section != self.viewer.section()
            && let Some(index) = section
        {
            self.choose_section(index);
        } else if let Some(mode) = picked {
            self.viewer.set_mode(Some(mode));
        }
    }

    /// The plot of the frames in view, larger and with a table of the values, in a window of its
    /// own: energies of an optimization or a scan, or what a simulation logged.
    fn plot_window(&mut self, ui: &egui::Ui) {
        if !self.plot_window {
            self.auxiliary[2].hide();
            return;
        }
        let Some(set) = self.viewer.frames_in_view() else {
            self.plot_window = false;
            return;
        };
        let (frames, kind) = (set.frames.clone(), set.kind);
        let context = ui.ctx().clone();
        let mut open = true;
        let mut chosen = None;
        let old_unit = self.energy_unit;
        let position = frames.iter().position(|&f| f == self.viewer.frame());
        let energies: Option<Vec<f64>> = self
            .viewer
            .energies()
            .map(|all| frames.iter().map(|&f| all[f]).collect::<Vec<f64>>())
            .filter(|e| e.iter().any(|v| v.is_finite()));
        let title = self
            .viewer
            .section()
            .and_then(|index| section_labels(self.viewer.sections()).get(index).cloned())
            .unwrap_or_else(|| "Frames".to_owned());
        let series = self.viewer.series().to_vec();
        let series_choice = &mut self.series_choice;
        let unit = &mut self.energy_unit;
        let viewer = &self.viewer;
        self.auxiliary[2].show(&context, "frame plot", &title, &mut open, self.touch, |ui| {
                if let Some(energies) = &energies {
                    ui.horizontal(|ui| {
                        ui.label("ΔE in");
                        choice(ui, "energy unit", unit, &EnergyUnit::ALL, |u| u.label());
                    });
                    let unit = *unit;
                    let lowest = energies
                        .iter()
                        .copied()
                        .filter(|e| e.is_finite())
                        .fold(f64::INFINITY, f64::min);
                    let relative: Vec<(f64, f64)> = energies
                        .iter()
                        .enumerate()
                        .map(|(i, e)| ((i + 1) as f64, (e - lowest) * unit.per_hartree()))
                        .collect();
                    let x_title = match kind {
                        FrameSetKind::Scan => "point",
                        FrameSetKind::Optimization => "step",
                        _ => "frame",
                    };
                    let y_title = format!("ΔE, {}", unit.label());
                    let picked = plots::plot_and_table(
                        ui,
                        |ui, size| {
                            plots::line_plot(ui, &relative, position, size, x_title, &y_title)
                        },
                        |ui| {
                            let headers = ["#", "E, Eh", y_title.as_str()];
                            let decimals = unit.decimals();
                            let cell = |row: usize, col: usize| match col {
                                0 => (row + 1).to_string(),
                                1 if energies[row].is_finite() => format!("{:.8}", energies[row]),
                                2 if energies[row].is_finite() => {
                                    format!("{:.decimals$}", relative[row].1)
                                }
                                _ => "—".to_owned(),
                            };
                            let rows = frames.len();
                            plots::table(ui, "energy table", &headers, rows, cell, position)
                        },
                    );
                    chosen = picked.0.or(picked.1);
                } else if !series.is_empty() {
                    *series_choice = (*series_choice).min(series.len() - 1);
                    if series.len() > 1 {
                        egui::ComboBox::from_id_salt("window series")
                            .selected_text(series[*series_choice].name.as_str())
                            .show_ui(ui, |ui| {
                                for (index, s) in series.iter().enumerate() {
                                    ui.selectable_value(series_choice, index, &s.name);
                                }
                            });
                    }
                    let shown = &series[*series_choice];
                    let points: Vec<(f64, f64)> = shown
                        .x
                        .iter()
                        .copied()
                        .zip(shown.y.iter().copied())
                        .collect();
                    let current = viewer.frame_at(shown.axis).and_then(|at| {
                        points
                            .iter()
                            .enumerate()
                            .min_by(|a, b| (a.1.0 - at).abs().total_cmp(&(b.1.0 - at).abs()))
                            .map(|(i, _)| i)
                    });
                    let x_title = match shown.axis {
                        SeriesAxis::Step => "step".to_owned(),
                        SeriesAxis::Time => "time, ps".to_owned(),
                    };
                    let y_title = if shown.unit.is_empty() {
                        shown.name.clone()
                    } else {
                        format!("{}, {}", shown.name, shown.unit)
                    };
                    let picked = plots::plot_and_table(
                        ui,
                        |ui, size| plots::line_plot(ui, &points, current, size, &x_title, &y_title),
                        |ui| {
                            let headers = [x_title.as_str(), y_title.as_str()];
                            let cell = |row: usize, col: usize| {
                                let (x, y) = points[row];
                                plots::short(if col == 0 { x } else { y })
                            };
                            let rows = points.len();
                            plots::table(ui, "series table", &headers, rows, cell, current)
                        },
                    );
                    if let Some(i) = picked.0.or(picked.1)
                        && let Some(frame) = viewer.frame_near(shown.axis, points[i].0, &frames)
                    {
                        chosen = frames.iter().position(|&f| f == frame);
                    }
                } else {
                    ui.label("These frames have no energies.");
                }
            });
        self.plot_window = open;
        if self.energy_unit != old_unit {
            self.viewer
                .set_preference("energy_unit", self.energy_unit.label());
        }
        if let Some(at) = chosen {
            self.viewer.set_frame(frames[at]);
            self.player.playing = false;
        }
    }

    /// The side panel of a wide window, with a button to hide it.
    fn side_panel(&mut self, ui: &mut egui::Ui) {
        ui.add_space(4.0);
        if self.panel_tabs(ui, Icon::Collapse, "Hide the panel") {
            self.side_panel = false;
        }
        self.panel_body(ui);
    }

    /// The tabs there are, and a button to close; returns whether it was clicked.
    fn panel_tabs(&mut self, ui: &mut egui::Ui, close: Icon, hint: &str) -> bool {
        let has_files = self.viewer.project().is_some();
        let has_sections = !self.viewer.sections().is_empty();
        let has_summary = self.viewer.name().is_some();
        let has_volume = self.viewer.has_volume();
        let current_available = match self.panel_tab {
            PanelTab::Files => has_files,
            PanelTab::Sections => has_sections,
            PanelTab::Summary => has_summary,
            PanelTab::Volume => has_volume,
        };
        if !current_available {
            self.panel_tab = if has_sections { PanelTab::Sections } else if has_files { PanelTab::Files } else { PanelTab::Summary };
        }
        let mut closed = false;
        ui.horizontal_wrapped(|ui| {
            for (tab, label, shown) in [
                (PanelTab::Files, "Files", has_files),
                (PanelTab::Sections, "Sections", has_sections),
                (PanelTab::Summary, "Summary", has_summary),
                (PanelTab::Volume, "Volume", has_volume),
            ] {
                if shown && ui.selectable_label(self.panel_tab == tab, label).clicked() {
                    if tab == PanelTab::Volume {
                        if let Err(message) = self.viewer.activate_volume() {
                            self.viewer.error = Some(message);
                            continue;
                        }
                        self.player.playing = false;
                        self.source.visible = false;
                        self.spectrum &= self.viewer.vibrations().is_some();
                    }
                    self.panel_tab = tab;
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                closed = close.action(ui, hint).clicked();
            });
        });
        ui.separator();
        closed
    }

    fn panel_body(&mut self, ui: &mut egui::Ui) -> Picked {
        match self.panel_tab {
            PanelTab::Files => self.file_list(ui),
            PanelTab::Sections => self.section_list(ui),
            PanelTab::Summary => self.summary_list(ui),
            PanelTab::Volume => {
                egui::ScrollArea::vertical()
                    .id_salt("volume options")
                    .show(ui, |ui| self.volume_panel(ui))
                    .inner
            }
        }
    }

    fn volume_panel(&mut self, ui: &mut egui::Ui) -> Picked {
        let mut options = self.viewer.volume_options();
        let labels = self.viewer.volume_fields();
        if labels.is_empty() {
            return Picked::Nothing;
        }
        let homo = labels.iter().position(|s| s.starts_with("HOMO "));
        let lumo = labels.iter().position(|s| s.starts_with("LUMO "));
        if homo.is_some() || lumo.is_some() {
            ui.horizontal(|ui| {
                if ui.add_enabled(options.field > 0, Icon::Previous.button(""))
                    .on_hover_text("Previous orbital").clicked() {
                    options.field -= 1;
                }
                for (index, label) in [(homo, "HOMO"), (lumo, "LUMO")] {
                    if let Some(i) = index && ui.add(Icon::Orbitals.tab(label, options.field == i)).clicked() {
                        options.field = i;
                        options.visible = true;
                    }
                }
                if ui.add_enabled(options.field + 1 < labels.len(), Icon::Next.button(""))
                    .on_hover_text("Next orbital").clicked() {
                    options.field += 1;
                }
            });
        } else {
            ui.label("Surface field");
        }
        if labels.len() > 1 {
            egui::ComboBox::from_id_salt("volume field")
                .width(ui.available_width().min(340.))
                .selected_text(&labels[options.field])
                .show_ui(ui, |ui| {
                    for (i, label) in labels.iter().enumerate() {
                        ui.selectable_value(&mut options.field, i, label);
                    }
                });
        } else {
            ui.label(&labels[0]);
        }
        let same_field = options.field == self.viewer.volume_options().field;
        ui.checkbox(&mut options.visible, "Show isosurface");
        ui.horizontal(|ui| {
            ui.label("Isovalue");
            let speed = (options.level as f64 * 0.02).max(1e-12);
            ui.add(
                egui::DragValue::new(&mut options.level)
                    .speed(speed)
                    .range(1e-14..=f32::MAX as f64),
            );
        });
        if same_field && let Some([min, max]) = self.viewer.volume_range() {
            ui.weak(format!("Grid range   {min:.3e} to {max:.3e}"));
            let peak = min.abs().max(max.abs());
            if peak > 0. {
                let mut percent = 100. * options.level / peak;
                let response = ui.add(
                    egui::Slider::new(&mut percent, 0.001..=100.)
                        .logarithmic(true)
                        .suffix("%")
                        .text("of peak"),
                );
                if response.changed() {
                    options.level = (peak * (percent / 100.)).max(1e-14);
                }
                if options.level > peak {
                    ui.weak("Isovalue exceeds the sampled field.");
                }
            }
        }
        ui.collapsing("Appearance", |ui| {
            if options.map.is_none() {
                ui.horizontal(|ui| {
                    ui.color_edit_button_srgb(&mut options.style.positive);
                    ui.label("Positive");
                    ui.color_edit_button_srgb(&mut options.style.negative);
                    ui.label("Negative");
                });
            } else {
                color_scale::palette(ui, &mut options.map_style);
            }
            ui.add(egui::Slider::new(&mut options.style.opacity, 0.0..=1.).text("Opacity"));
        });
        let maps: Vec<_> = labels
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != options.field && self.viewer.is_cube_field(*i))
            .collect();
        ui.separator();
        if !maps.is_empty() {
            ui.label("Color by");
            let selected = options
                .map
                .and_then(|i| labels.get(i))
                .map_or("Surface sign", String::as_str);
            egui::ComboBox::from_id_salt("map field")
                .width(ui.available_width().min(340.))
                .selected_text(selected)
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut options.map, None, "Surface sign");
                    for (i, label) in maps {
                        ui.selectable_value(&mut options.map, Some(i), label);
                    }
                });
        }
        if let Some(pick) = &mut self.pick_cube
            && ui
                .button("Add Cube…")
                .on_hover_text("Load another field in the same molecular coordinate system")
                .clicked()
        {
            pick(self.document_generation);
        }
        if options.map.is_some() && same_field && options.map == self.viewer.volume_options().map {
            if let Some(values) = self.viewer.mapped_values() {
                ui.push_id((self.document_generation, options.field, options.map), |ui| {
                    color_scale::show(ui, &mut options.map_style, values);
                });
            }
            if self.viewer.outside_map() > 0 {
                ui.weak("Gray areas are outside the color grid.");
            }
        }
        let changed = options != self.viewer.volume_options();
        self.viewer.set_volume_options(options);
        if changed {
            ui.ctx().request_repaint();
        }
        ui.separator();
        if ui
            .add_enabled(
                self.viewer.can_hold_surface(),
                egui::Button::new("Hold surface"),
            )
            .on_hover_text("Keep this surface and its appearance while viewing another field")
            .clicked()
        {
            self.viewer.hold_surface();
        }
        let mut remove = None;
        for (i, label) in self.viewer.held_surfaces().enumerate() {
            ui.horizontal_wrapped(|ui| {
                if ui.small_button("Release").clicked() {
                    remove = Some(i);
                }
                ui.label(label);
            });
        }
        if let Some(i) = remove {
            self.viewer.release_surface(i);
        }
        Picked::Nothing
    }
    fn load_source(&mut self, first: u64, target: u64) -> bool {
        let page = self
            .viewer
            .source_lines(first, source::PAGE_LINES)
            .and_then(|page| {
                if !page.eof && target.saturating_sub(first) >= page.text.lines().count() as u64 {
                    self.viewer.source_lines(target, source::PAGE_LINES)
                } else {
                    Some(page)
                }
            });
        if let Some(page) = page {
            self.source.set_page(page, target);
            true
        } else {
            false
        }
    }

    fn reveal_source(&mut self, span: SourceSpan) {
        if self.load_source(span.start_line.saturating_sub(8).max(1), span.start_line) {
            self.source.selected = Some(span);
            self.source.visible = true;
            self.player.playing = false;
        }
    }

    fn summary_list(&mut self, ui: &mut egui::Ui) -> Picked {
        let mut chosen = None;
        egui::ScrollArea::vertical()
            .id_salt("summary")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.strong(self.viewer.name().unwrap_or("No file"));
                ui.label(format!(
                    "{} atoms · {} frames",
                    self.viewer.num_atoms(),
                    self.viewer.num_frames()
                ));
                #[cfg(all(
                    feature = "calculation",
                    not(any(target_arch = "wasm32", target_os = "android"))
                ))]
                self.calculation_summary(ui);
                for note in self.viewer.companion_notes() {
                    ui.label(note);
                }
                if self.viewer.summary().is_empty() {
                    let mut counts = std::collections::BTreeMap::new();
                    let mut mass = 0_f64;
                    for &element in self.viewer.elements() {
                        *counts.entry(element.symbol()).or_insert(0_u32) += 1;
                        mass += f64::from(element.mass());
                    }
                    if !counts.is_empty() && !counts.contains_key(Element::UNKNOWN.symbol()) {
                        ui.label(format!("{mass:.3} u"));
                    }
                    for (symbol, count) in counts {
                        ui.label(format!("{symbol}  ·  {count}"));
                    }
                    if let Some(energy) = self.viewer.energy() {
                        ui.label(format!("Frame energy: {energy:.8} Eh"));
                    }
                } else {
                    ui.weak("Select a value to see its original source.");
                }
                for (index, block) in self.viewer.summary().iter().enumerate() {
                    egui::CollapsingHeader::new(&block.title)
                        .id_salt(("summary block", index))
                        .default_open(true)
                        .show(ui, |ui| {
                            for entry in &block.entries {
                                let selected = self.source.selected == Some(entry.source);
                                let text =
                                    format!("{}\n{} {}", entry.label, entry.value, entry.unit);
                                let button = egui::Button::selectable(selected, text).wrap();
                                if ui
                                    .add_sized([ui.available_width(), 0.0], button)
                                    .on_hover_text(format!(
                                        "Source lines {}–{}",
                                        entry.source.start_line, entry.source.end_line
                                    ))
                                    .clicked()
                                {
                                    chosen = Some(entry.source);
                                }
                            }
                        });
                }
            });
        if let Some(span) = chosen {
            self.reveal_source(span);
            Picked::Frames
        } else {
            Picked::Nothing
        }
    }

    /// The data sets of the project, by folder; a click opens one, or one of its files alone.
    fn file_list(&mut self, ui: &mut egui::Ui) -> Picked {
        let Some(project) = self.viewer.project() else {
            return Picked::Nothing;
        };
        let name = project.name.clone();
        let datasets = &project.datasets;
        #[cfg(not(target_arch = "wasm32"))]
        let export_button = project
            .can_export()
            .then_some("Save settings in the folder");
        #[cfg(target_arch = "wasm32")]
        let export_button = self
            .download_settings
            .as_ref()
            .map(|_| "Download project.toml");
        let current = self.viewer.opened_path().map(str::to_owned);
        let mut chosen = None;
        let mut close = false;
        let mut export = false;
        ui.horizontal(|ui| {
            ui.strong(&name);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                close = ui.small_button("Close").clicked();
            });
        });
        if let Some(label) = export_button
            && ui
                .button(label)
                .on_hover_text(".molviz/project.toml, which then comes first")
                .clicked()
        {
            export = true;
        }
        if datasets.is_empty() {
            ui.weak("No files the app can open");
        }
        egui::ScrollArea::vertical()
            .id_salt("files")
            .show(ui, |ui| {
                let mut folder: Option<&str> = None;
                for dataset in datasets {
                    if folder != Some(dataset.folder.as_str()) {
                        folder = Some(dataset.folder.as_str());
                        if !dataset.folder.is_empty() {
                            ui.add_space(4.0);
                            ui.weak(format!("{}/", dataset.folder));
                        }
                    }
                    let open = current.as_deref() == Some(dataset.main.as_str());
                    if ui.selectable_label(open, &dataset.name).clicked() {
                        chosen = Some(dataset.main.clone());
                    }
                    if !dataset.members.is_empty() {
                        ui.indent(&dataset.main, |ui| {
                            if matches!(dataset.format.name(), "dcd" | "xtc" | "lammps-dump") {
                                ui.weak("Companion candidates");
                            }
                            let numbered = |path: &str| {
                                path.rsplit_once('.').is_some_and(|(stem, ext)| {
                                    ext.eq_ignore_ascii_case("hess")
                                        && stem.rsplit_once('.').is_some_and(|(_, n)| {
                                            !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())
                                        })
                                })
                            };
                            let count = dataset.members.iter().filter(|p| numbered(p)).count();
                            let mut entry = |ui: &mut egui::Ui, member: &String| {
                                let short = member.rsplit('/').next().unwrap_or(member);
                                let open = current.as_deref() == Some(member.as_str());
                                if ui.selectable_label(open, short).clicked() {
                                    chosen = Some(member.clone());
                                }
                            };
                            for member in &dataset.members {
                                if count < 5 || !numbered(member) {
                                    entry(ui, member);
                                }
                            }
                            if count >= 5 {
                                egui::CollapsingHeader::new(format!("Hessians by step ({count})"))
                                    .default_open(current.as_deref().is_some_and(numbered))
                                    .show(ui, |ui| {
                                        for member in dataset.members.iter().filter(|p| numbered(p))
                                        {
                                            entry(ui, member);
                                        }
                                    });
                            }
                        });
                    }
                }
            });
        if export {
            #[cfg(target_arch = "wasm32")]
            if let Some(download) = &mut self.download_settings {
                match project.settings_download() {
                    Ok(text) => download(&text),
                    Err(error) => self.viewer.error = Some(error),
                }
            }
            #[cfg(not(target_arch = "wasm32"))]
            {
                self.viewer.error = match self.viewer.export_project_settings() {
                    Ok(_) => None,
                    Err(error) => Some(format!("could not save the settings: {error}")),
                };
            }
        }
        if close {
            self.viewer.close_project();
            return Picked::Nothing;
        }
        match chosen {
            Some(path) => {
                self.viewer.open_project_file(&path);
                self.after_open();
                Picked::Frames
            }
            None => Picked::Nothing,
        }
    }

    /// The side panel as a drawer over the scene, for phones and narrow windows. A tap beside it,
    /// Escape, or choosing a mode or frames closes it.
    fn drawer(&mut self, ui: &egui::Ui) {
        let context = ui.ctx().clone();
        let shown = context.animate_bool_with_time(egui::Id::unique("drawer"), self.drawer, 0.18);
        if shown == 0.0 {
            return;
        }
        if context.input(|input| input.key_pressed(egui::Key::Escape)) {
            self.drawer = false;
        }
        let content = context.content_rect();
        let width = (content.width() * 0.85).min(if self.touch { 380.0 } else { 340.0 });

        egui::Area::new(egui::Id::unique("drawer shade"))
            .order(egui::Order::Middle)
            .fixed_pos(content.left_top())
            .show(&context, |ui| {
                let (rect, response) =
                    ui.allocate_exact_size(content.size(), Sense::click_and_drag());
                ui.painter().rect_filled(
                    rect,
                    0.0,
                    Color32::from_black_alpha((110.0 * shown) as u8),
                );
                if response.clicked() {
                    self.drawer = false;
                }
            });
        egui::Area::new(egui::Id::unique("drawer"))
            .order(egui::Order::Foreground)
            .fixed_pos(content.left_top() + vec2(-width * (1.0 - shown), 0.0))
            .show(&context, |ui| {
                egui::Frame::side_top_panel(ui.style()).show(ui, |ui| {
                    ui.set_min_size(vec2(width, content.height()));
                    ui.set_max_size(vec2(width, content.height()));
                    if self.panel_tabs(ui, Icon::Close, "Close") {
                        self.drawer = false;
                    }
                    match self.panel_body(ui) {
                        Picked::Mode | Picked::Frames => self.drawer = false,
                        Picked::Nothing | Picked::Modes => {}
                    }
                });
            });
    }

    /// The sections and, for a set of modes, the modes; returns what was picked.
    fn structure_list(&mut self, ui: &mut egui::Ui, format: &str) -> Picked {
        let count = self.viewer.num_frames();
        let active = self.viewer.frame();
        let mut picked = Picked::Nothing;
        if format == "XYZ" {
            self.energy_pattern_button(ui);
        }
        egui::CollapsingHeader::new(format!("Multiple {format} · {count}"))
            .id_salt(("structure list", self.document_generation))
            .default_open(true)
            .show(ui, |ui| {
                let key = ui
                    .scope_id()
                    .with(("visible records", self.document_generation));
                let mut scroll = egui::ScrollArea::vertical()
                    .id_salt(("records", self.document_generation))
                    .auto_shrink([false, false]);
                let height = ui.spacing().interact_size.y;
                let row = height + ui.spacing().item_spacing.y;
                let previous = ui.data(|d| d.get_temp::<(usize, std::ops::Range<usize>)>(key));
                if previous
                    .is_none_or(|(last, visible)| active != last && !visible.contains(&active))
                {
                    scroll = scroll.vertical_scroll_offset(
                        (row * active as f32 - ui.available_height() * 0.4).max(0.),
                    );
                }
                scroll.show_rows(ui, height, count, |ui, range| {
                    ui.data_mut(|d| d.insert_temp(key, (active, range.clone())));
                    for i in range {
                        let Some((line, comment)) = self.viewer.record_info(i) else {
                            continue;
                        };
                        let mut text = format!("{} · line {line}", i + 1);
                        let comment = comment.trim();
                        if !comment.is_empty() {
                            text.push_str(" · ");
                            text.extend(comment.chars().take(512));
                        }
                        let button = egui::Button::selectable(active == i, &text).truncate();
                        if ui
                            .add_sized([ui.available_width(), height], button)
                            .on_hover_text(text)
                            .clicked()
                        {
                            self.player.playing = false;
                            self.viewer.set_frame(i);
                            picked = Picked::Frames;
                        }
                    }
                });
            });
        picked
    }

    fn section_list(&mut self, ui: &mut egui::Ui) -> Picked {
        if let Some(format) = self.viewer.record_format()
            && self.viewer.num_frames() > 1
            && matches!(self.viewer.sections(), [Section::Frames(_)])
        {
            return self.structure_list(ui, format);
        }
        let mut picked = Picked::Nothing;
        let labels = section_labels(self.viewer.sections());
        let current = self.viewer.section();
        let mut chosen = None;
        // Keep room for modes only while a frequency section is active. When
        // selecting a set from the spectra window, reveal it once, then let
        // the user scroll freely through long optimization runs.
        let height = ui.available_height();
        let with_details = self.viewer.vibrations().is_some()
            || self
                .viewer
                .frames_in_view()
                .is_some_and(|s| s.kind == FrameSetKind::Optimization);
        let key = ui
            .scope_id()
            .with(("last section", self.document_generation));
        let reveal = ui.data_mut(|data| {
            let previous = data.get_temp::<Option<usize>>(key);
            data.insert_temp(key, current);
            previous != Some(current)
        });
        egui::ScrollArea::vertical()
            .id_salt("sections")
            .max_height(if with_details { height * 0.4 } else { height })
            .show(ui, |ui| {
                for (index, label) in labels.iter().enumerate() {
                    let active = current == Some(index);
                    let row = ui.selectable_label(active, label);
                    if reveal && active {
                        row.scroll_to_me(None);
                    }
                    if row.clicked() {
                        chosen = Some(index);
                    }
                }
            });
        if let Some(index) = chosen {
            self.choose_section(index);
            picked = if self.viewer.vibrations().is_some() {
                Picked::Modes
            } else {
                Picked::Frames
            };
        }

        let Some(vibrations) = self.viewer.vibrations() else {
            if let Some(set) = self.viewer.frames_in_view()
                && set.kind == FrameSetKind::Optimization
            {
                ui.separator();
                ui.strong("Optimization steps");
                let mut target = None;
                let row_height = ui.spacing().interact_size.y;
                egui::ScrollArea::vertical()
                    .id_salt(("steps", current))
                    .show_rows(ui, row_height, set.frames.len(), |ui, rows| {
                        for i in rows {
                            let frame = set.frames[i];
                            let mut label = (i + 1).to_string();
                            if let Some(e) = self
                                .viewer
                                .energies()
                                .and_then(|v| v.get(frame))
                                .filter(|e| e.is_finite())
                            {
                                label.push_str(&format!(" · {e:.8} Eh"));
                            }
                            let button =
                                egui::Button::selectable(self.viewer.frame() == frame, label)
                                    .truncate();
                            if ui
                                .add_sized([ui.available_width(), row_height], button)
                                .clicked()
                            {
                                target = Some(frame);
                            }
                        }
                    });
                if let Some(frame) = target {
                    self.viewer.set_frame(frame);
                    self.player.playing = false;
                    self.source.visible = false;
                    return Picked::Frames;
                }
            }
            return picked;
        };
        let modes = &vibrations.modes;
        ui.separator();
        let vectors = modes.iter().any(|mode| !mode.displacements.is_empty());
        ui.horizontal_wrapped(|ui| {
            ui.strong("Modes");
            if ui.small_button("Spectra…").clicked() {
                self.spectrum = true;
            }
        });
        if !vectors {
            ui.weak("Frequencies only. Open the matching .hess for displacement vectors.");
        }
        let mut mode = self.viewer.selected_frequency();
        let key = ui.scope_id().with(("last mode", self.document_generation));
        let follow = ui.data_mut(|data| {
            let previous = data.get_temp::<(Option<usize>, Option<usize>)>(key);
            data.insert_temp(key, (current, mode));
            previous != Some((current, mode))
        });
        egui::ScrollArea::vertical()
            .id_salt("modes")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let width = ui.available_width();
                let height = ui.spacing().interact_size.y;
                let clear = if vectors {
                    "No vibration"
                } else {
                    "Clear frequency"
                };
                let button = ui.add_sized(
                    [width, height],
                    egui::Button::selectable(mode.is_none(), clear),
                );
                if follow && mode.is_none() {
                    button.scroll_to_me(None);
                }
                if button.clicked() {
                    mode = None;
                }
                for (index, entry) in modes.iter().enumerate() {
                    let label = mode_label(entry);
                    let row = ui.add_sized(
                        [width, height],
                        egui::Button::selectable(mode == Some(index), label),
                    );
                    if follow && mode == Some(index) {
                        row.scroll_to_me(None);
                    }
                    if row.clicked() {
                        mode = Some(index);
                    }
                    if entry.displacements.is_empty() {
                        row.on_hover_text("Displacements were not printed for this frequency.");
                    }
                }
            });
        if mode != self.viewer.selected_frequency() {
            self.viewer.set_mode(mode);
            picked = Picked::Mode;
        }
        picked
    }

    fn choose_section(&mut self, index: usize) {
        self.viewer.set_section(index);
        self.player.playing = false;
        self.source.visible = false;
        self.spectrum &= self.viewer.vibrations().is_some();
        self.plot_window &= self
            .viewer
            .frames_in_view()
            .is_some_and(|s| s.frames.len() > 1);
    }

    /// What goes with the section looked at: the plot and the player for frames, the settings of
    /// the animation for modes.
    fn bottom_bar(&mut self, ui: &mut egui::Ui) {
        if let Some(v) = self.viewer.vibrations() {
            let vectors = v.modes.iter().any(|m| !m.displacements.is_empty());
            if let Some(i) = self.viewer.selected_frequency() {
                let movable = !v.modes[i].displacements.is_empty();
                let note = if movable { "" } else { "  ·  Frequency only" };
                let label = format!("Mode {}  ·  {}{note}", i + 1, mode_label(&v.modes[i]));
                centered(ui, "active mode", |ui| {
                    if movable {
                        let held = self.viewer.paused_phase().is_some();
                        let caption = if held { "Resume" } else { "Pause" };
                        let tip = if held {
                            "Resume from this phase"
                        } else {
                            "Freeze this geometry for export or editing"
                        };
                        if ui
                            .button(caption)
                            .on_hover_text(self.controls.hint(Action::Play, tip))
                            .clicked()
                        {
                            self.player.playing = false;
                            self.viewer.toggle_vibration_pause(ui.input(|i| i.time));
                        }
                    }
                    ui.strong(label);
                });
                if let Some(mut phase) = self.viewer.paused_phase() {
                    centered(ui, "held phase", |ui| {
                        if ui
                            .add(
                                egui::Slider::new(&mut phase, 0.0..=360.0)
                                    .text("Phase")
                                    .suffix("°")
                                    .max_decimals(1),
                            )
                            .changed()
                        {
                            self.viewer.hold_phase(phase);
                        }
                    });
                }
            }
            if vectors {
                self.animation_settings(ui);
            }
        }
        if self
            .viewer
            .frames_in_view()
            .is_some_and(|set| set.frames.len() > 1)
        {
            self.player(ui);
        }
    }

    fn animation_settings(&mut self, ui: &mut egui::Ui) {
        let viewer = &mut self.viewer;
        const VECTORS: &str = "Show displacement vectors";
        // A docked View panel may leave a desktop window as narrow as a phone.
        if self.touch || ui.available_width() < 660. {
            centered(ui, "vectors", |ui| {
                ui.checkbox(&mut viewer.show_arrows, VECTORS)
            });
            centered(ui, "amplitude", |ui| {
                ui.add(amplitude_slider(&mut viewer.amplitude))
            });
            centered(ui, "period", |ui| ui.add(period_slider(&mut viewer.period)));
        } else {
            centered(ui, "animation", |ui| {
                ui.checkbox(&mut viewer.show_arrows, VECTORS);
                ui.add(amplitude_slider(&mut viewer.amplitude));
                ui.add(period_slider(&mut viewer.period));
            });
        }
    }

    /// What the simulation logged, as temperature or energy, one quantity at a time; a click
    /// shows the frame nearest to that step or time.
    fn series_plot(&mut self, ui: &mut egui::Ui, frames: &[usize], height: f32) {
        let names: Vec<String> = self
            .viewer
            .series()
            .iter()
            .map(|s| s.name.clone())
            .collect();
        self.series_choice = self.series_choice.min(names.len() - 1);
        if names.len() > 1 {
            let choice = &mut self.series_choice;
            centered(ui, "series", |ui| {
                egui::ComboBox::from_id_salt("series")
                    .selected_text(names[*choice].as_str())
                    .show_ui(ui, |ui| {
                        for (index, name) in names.iter().enumerate() {
                            ui.selectable_value(choice, index, name);
                        }
                    });
            });
        }
        let series = &self.viewer.series()[self.series_choice];
        let axis = series.axis;
        let current = self.viewer.frame_at(axis);
        let picked = widgets::series_plot(ui, series, current, height);
        if let Some(value) = picked
            && let Some(frame) = self.viewer.frame_near(axis, value, frames)
        {
            self.viewer.set_frame(frame);
            self.player.playing = false;
        }
    }

    /// The energy plot and the slider over the frames in view.
    fn player(&mut self, ui: &mut egui::Ui) {
        let Some(set) = self.viewer.frames_in_view() else {
            return;
        };
        let frames = set.frames.clone();
        let position = frames.iter().position(|&f| f == self.viewer.frame());
        let time = ui.input(|input| input.time);
        if self.player.playing && time >= self.player.next_step {
            let next = position.map_or(0, |p| (p + 1) % frames.len());
            self.viewer.set_frame(frames[next]);
            self.player.next_step = time + 1.0 / self.player.rate;
        }
        if self.player.playing {
            let wait = (self.player.next_step - time).max(0.0);
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_secs_f64(wait));
        }
        let position = frames.iter().position(|&f| f == self.viewer.frame());

        let height = if self.touch { 76.0 } else { 60.0 };
        let unit = self.energy_unit;
        let energies: Option<Vec<f64>> = self
            .viewer
            .energies()
            .map(|all| frames.iter().map(|&f| all[f]).collect());
        let energies = energies.filter(|e| e.iter().any(|v| v.is_finite()));
        if let Some(energies) = &energies {
            if let Some(picked) = energy_plot(ui, energies, position, unit, height) {
                self.viewer.set_frame(frames[picked]);
                self.player.playing = false;
            }
        } else if !self.viewer.series().is_empty() {
            self.series_plot(ui, &frames, height);
        }

        let has_plot = energies.is_some() || !self.viewer.series().is_empty();
        // Wide enough to pick any frame, not so wide that the row stops looking like one.
        let slider_width = (ui.available_width() - 340.0).clamp(60.0, 900.0);
        let count = frames.len();
        centered(ui, "player", |ui| {
            if play_button(ui, self.player.playing)
                .on_hover_text(self.controls.hint(Action::Play, "Play or pause frames"))
                .clicked()
            {
                self.player.playing = !self.player.playing;
                self.player.next_step = time;
            }
            let rate = egui::DragValue::new(&mut self.player.rate)
                .range(RATES)
                .speed(0.2)
                .max_decimals(1)
                .suffix(" fps");
            let response = ui
                .add(rate)
                .on_hover_text("Frames per second: drag, or click and type");
            if response.changed() {
                let rate = self.player.rate.to_string();
                self.viewer.set_preference("frames_per_second", &rate);
            }

            let mut shown = position.map_or(1, |p| p + 1);
            ui.spacing_mut().slider_width = slider_width;
            let slider = egui::Slider::new(&mut shown, 1..=count).suffix(format!(" / {count}"));
            if ui.add(slider).changed() {
                self.viewer.set_frame(frames[shown - 1]);
                self.player.playing = false;
            }
            if has_plot && ui.add(Icon::Energy.tab("Plot", self.plot_window))
                .on_hover_text("The plot and a table of values in a window").clicked() {
                self.plot_window = !self.plot_window;
            }
        });
        if let Some(energy) = self.viewer.energy() {
            let lowest = energies_lowest(self.viewer.energies(), &frames);
            ui.vertical_centered(|ui| {
                ui.label(format!(
                    "E = {energy:.6} Eh   ΔE = {}",
                    unit.format(energy - lowest)
                ))
            });
        }
    }

    fn viewport(&mut self, ui: &mut egui::Ui, frame: &eframe::Frame) {
        let (rect, response) = ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
        if !self.input_blocked() {
            #[cfg(feature = "editor")]
            if let Some(editor) = &mut self.editor {
                editor.input(ui, &response, rect, &self.controls);
            }
            if !self.editing() {
                self.handle_input(ui, &response, rect);
            }
        }

        let Some(render_state) = frame.wgpu_render_state() else {
            return;
        };
        let scale = ui.pixels_per_point();
        let size = (
            (rect.width() * scale).round().max(1.0) as u32,
            (rect.height() * scale).round().max(1.0) as u32,
        );
        let (device, queue) = (&render_state.device, &render_state.queue);
        let aspect = size.0 as f32 / size.1 as f32;
        let time = ui.input(|input| input.time);
        #[cfg(feature = "editor")]
        let draft = self.editor.as_mut().map(|editor| {
            editor.model.sync(&mut self.renderer, device, queue, aspect);
            (&editor.model.camera, editor.model.display().render_options(time, background(ui)))
        });
        #[cfg(not(feature = "editor"))]
        let draft = None;
        let (camera, options) = draft.unwrap_or_else(|| {
            self.viewer.sync(&mut self.renderer, device, queue, aspect);
            (&self.viewer.camera, self.viewer.render_options(time, background(ui)))
        });
        self.renderer
            .render(device, queue, camera, size, &options);
        if !self.editing() && self.viewer.is_animating() {
            ui.ctx().request_repaint();
        }

        if let Some(id) = self.egui_texture(render_state, size) {
            let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
            ui.painter().image(id, rect, uv, Color32::WHITE);
        }
        #[cfg(feature = "editor")]
        if let Some(editor) = &self.editor {
            let display = editor.model.display();
            if display.appearance().axes {
                axes::draw_axes(ui, rect, &display.camera, options.background);
            }
            self.draw_labels(ui, rect, time, options.background);
            editor.highlight(ui, rect);
            return;
        }
        if self.viewer.show_cell {
            self.draw_cell(ui, rect, options.background);
        }
        // Labels over the lines of measurements, and the values of measurements where labels
        // leave room.
        self.draw_measurements(ui, rect, time);
        let placed = self.draw_labels(ui, rect, time, options.background);
        self.draw_measurement_values(ui, rect, time, options.background, placed);
        if self.viewer.appearance().axes {
            axes::draw_axes(ui, rect, &self.viewer.camera, options.background);
        }
        self.selection_bar(ui, rect);
    }

    /// The atoms selected, numbered, and the measurements kept, with their values, over the
    /// scene.
    fn draw_measurements(&self, ui: &egui::Ui, rect: Rect, time: f64) {
        let selection = self.viewer.selection();
        let measurements = self.viewer.measurements();
        if selection.is_empty() && measurements.is_empty() {
            return;
        }
        let positions = self.viewer.displayed_positions(time);
        let camera = &self.viewer.camera;
        let at = |i: usize| screen_point_unclipped(camera, *positions.get(i)?, rect);
        let painter = ui.painter_at(rect);
        let accent = Color32::from_rgb(255, 150, 20);
        let dashed = |points: &[egui::Pos2], color| {
            for pair in points.windows(2) {
                painter.add(egui::Shape::dashed_line(
                    &[pair[0], pair[1]],
                    egui::Stroke::new(1.5, color),
                    5.0,
                    4.0,
                ));
            }
        };
        for atoms in measurements {
            let points: Option<Vec<egui::Pos2>> = atoms.iter().map(|&i| at(i)).collect();
            let Some(points) = points else { continue };
            dashed(&points, accent);
        }
        let points: Vec<egui::Pos2> = selection.iter().filter_map(|&i| at(i)).collect();
        let selected = Color32::from_rgb(0, 190, 255);
        dashed(&points, selected);
        let small = FontId::proportional(if self.touch { 13.0 } else { 11.0 });
        for (number, point) in points.iter().enumerate() {
            painter.circle_stroke(*point, 10.0, egui::Stroke::new(2.5, selected));
            painter.text(
                *point + vec2(9.0, -9.0),
                Align2::LEFT_BOTTOM,
                (number + 1).to_string(),
                small.clone(),
                selected,
            );
        }
    }

    /// What the atoms selected measure, over the top of the scene, with buttons to keep it on
    /// screen or to clear the selection.
    fn selection_bar(&mut self, ui: &egui::Ui, rect: Rect) {
        let Some(label) = self.viewer.selection_label() else {
            return;
        };
        let measures = self.viewer.selection().len() >= 2;
        let mut keep = false;
        let mut clear = false;
        // At the bottom of the scene, away from the windows that open at the top.
        egui::Area::new(egui::Id::unique("selection"))
            .order(egui::Order::Middle)
            .pivot(Align2::CENTER_BOTTOM)
            .fixed_pos(rect.center_bottom() - vec2(0.0, 8.0))
            .constrain_to(rect)
            .show(ui.ctx(), |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new(label).monospace());
                        if measures {
                            keep =
                                ui.button("Keep")
                                    .on_hover_text(self.controls.hint(
                                        Action::Measure,
                                        "Keep this measurement across frames",
                                    ))
                                    .clicked();
                        }
                        clear = ui
                            .add(Icon::Close.button(""))
                            .on_hover_text(self.controls.hint(Action::Clear, "Clear the selection"))
                            .clicked();
                    });
                });
            });
        if keep {
            self.viewer.keep_selection();
        }
        if clear {
            self.viewer.clear_selection();
        }
    }

    /// The twelve edges of the periodic cell, over the scene.
    fn draw_cell(&self, ui: &egui::Ui, rect: Rect, background: [u8; 3]) {
        let Some(cell) = self.viewer.cell() else {
            return;
        };
        let light = background.iter().map(|&c| u32::from(c)).sum::<u32>() > 3 * 128;
        let color = if light {
            Color32::from_gray(90)
        } else {
            Color32::from_gray(170)
        };
        let origin = Vec3::from(cell.origin);
        let [a, b, c] = cell.vectors.map(Vec3::from);
        let corner = |i: u8| {
            origin
                + a * f32::from(i & 1)
                + b * f32::from((i >> 1) & 1)
                + c * f32::from((i >> 2) & 1)
        };
        let painter = ui.painter_at(rect);
        let camera = &self.viewer.camera;
        // Corners that differ in one bit share an edge.
        for i in 0..8u8 {
            for bit in [1u8, 2, 4] {
                let j = i | bit;
                if j == i {
                    continue;
                }
                if let (Some(p), Some(q)) = (
                    screen_point_unclipped(camera, corner(i), rect),
                    screen_point_unclipped(camera, corner(j), rect),
                ) {
                    painter.line_segment([p, q], egui::Stroke::new(1.0, color));
                }
            }
        }
    }

    /// Elements for the numeric atom types of the file, as LAMMPS writes them.
    fn atom_types_window(&mut self, ui: &egui::Ui) {
        if !self.atom_types {
            self.auxiliary[3].hide();
            return;
        }
        let types = self.viewer.atom_types();
        if types.is_empty() {
            self.atom_types = false;
            return;
        }
        let context = ui.ctx().clone();
        let mut open = true;
        let mut chosen = None;
        let map = self.viewer.type_map().cloned().unwrap_or_default();
        let presets = self.viewer.type_presets();
        let preset_name = &mut self.preset_name;
        let mut apply = None;
        let mut save = false;
        self.auxiliary[3].show(&context, "atom types", "Atom types", &mut open, self.touch, |ui| {
                egui::ScrollArea::vertical()
                    .max_height((ui.available_height() - 90.0).max(40.0))
                    .show(ui, |ui| {
                        egui::Grid::new("types").striped(true).show(ui, |ui| {
                            ui.strong("Type");
                            ui.strong("Atoms");
                            ui.strong("Mass");
                            ui.strong("Element");
                            ui.end_row();
                            for (atom_type, count, info) in &types {
                                ui.label(atom_type.to_string());
                                ui.label(count.to_string());
                                let mass =
                                    info.mass.map_or("—".to_owned(), |m| format!("{m:.3}"));
                                match &info.label {
                                    Some(label) => ui.label(format!("{mass} ({label})")),
                                    None => ui.label(mass),
                                };
                                let mut element = map.get(*atom_type);
                                egui::ComboBox::from_id_salt(("type", *atom_type))
                                    .selected_text(element.symbol())
                                    .height(300.0)
                                    .show_ui(ui, |ui| {
                                        for z in 0..=96u8 {
                                            let option = Element(z);
                                            ui.selectable_value(
                                                &mut element,
                                                option,
                                                option.symbol(),
                                            );
                                        }
                                    });
                                if element != map.get(*atom_type) {
                                    chosen = Some((*atom_type, element));
                                }
                                ui.end_row();
                            }
                        });
                    });
                // Type maps kept by name, for other files of the same force field.
                ui.separator();
                ui.horizontal_wrapped(|ui| {
                    if !presets.is_empty() {
                        ui.label("Presets:");
                    }
                    for name in &presets {
                        if ui.button(name).on_hover_text("Apply").clicked() {
                            apply = Some(name.clone());
                        }
                    }
                });
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(preset_name)
                            .hint_text("Name")
                            .desired_width(140.0),
                    );
                    let named = !preset_name.trim().is_empty();
                    save = ui
                        .add_enabled(named, egui::Button::new("Save as a preset"))
                        .clicked();
                });
            });
        self.atom_types = open;
        if let Some(name) = apply {
            self.viewer.apply_type_preset(&name);
        }
        if save {
            self.viewer.save_type_preset(&self.preset_name);
            self.preset_name.clear();
        }
        if let Some((atom_type, element)) = chosen {
            self.viewer.set_type_element(atom_type, element);
        }
    }

    /// Labels of the atoms in sight; returns where they went.
    fn draw_labels(&self, ui: &egui::Ui, rect: Rect, time: f64, _background: [u8; 3]) -> Vec<Rect> {
        #[cfg(feature = "editor")]
        let viewer = self.editor.as_ref().map_or(&self.viewer, |e| e.model.display());
        #[cfg(not(feature = "editor"))]
        let viewer = &self.viewer;
        let labels = viewer.labels;
        let elements = viewer.elements();
        if labels == Labels::None || elements.len() > MAX_LABELS {
            return Vec::new();
        }
        let font = FontId::proportional(
            viewer.appearance().label_scale * if self.touch { 15.0 } else { 14.0 },
        );
        let painter = ui.painter_at(rect);
        let positions = viewer.displayed_positions(time);
        let camera = &viewer.camera;
        let shown = unhidden_atoms(camera, &positions, viewer.atom_radii(), rect);
        let toward_eye = camera.rotation.inverse() * Vec3::Z;
        let eye = camera.target + toward_eye * camera.eye_distance();
        // Nearest first: a label that would run into one already placed, as where atoms overlap
        // on screen, is left out, so that the atom in front keeps its own.
        let mut order: Vec<usize> = (0..elements.len().min(positions.len()))
            .filter(|&i| shown.get(i).copied().unwrap_or(true))
            .collect();
        // By the near surface: a large atom covers a small one with a nearer centre.
        let radii = viewer.atom_radii();
        let near = |i: usize| {
            let distance = if camera.orthographic {
                (eye - positions[i]).dot(toward_eye)
            } else {
                positions[i].distance(eye)
            };
            distance - radii.get(i).copied().unwrap_or(0.0)
        };
        order.sort_by(|&a, &b| near(a).total_cmp(&near(b)));
        // Of two atoms whose labels collide, the one on top where they overlap keeps its label.
        let aspect = rect.width() / rect.height();
        let in_front = |a: usize, b: usize, pa: egui::Pos2, pb: egui::Pos2| {
            let middle = pa + (pb - pa) * 0.5;
            let ndc = glam::Vec2::new(
                (middle.x - rect.left()) / rect.width() * 2.0 - 1.0,
                1.0 - (middle.y - rect.top()) / rect.height() * 2.0,
            );
            let (origin, direction) = camera.ray(ndc, aspect);
            let hit = |i: usize| {
                let r = radii.get(i).copied().unwrap_or(0.0);
                let to = positions[i] - origin;
                let along = to.dot(direction);
                let miss2 = to.length_squared() - along * along;
                if miss2 <= r * r {
                    along - (r * r - miss2).sqrt()
                } else {
                    // Not under the ray: as far as its nearest point would be.
                    near(i) + (miss2.sqrt() - r)
                }
            };
            hit(a) < hit(b)
        };
        let mut placed: Vec<(Rect, usize, egui::Pos2, std::sync::Arc<egui::Galley>)> = Vec::new();
        for index in order {
            let (Some(label), Some(at)) = (
                labels.text(index, elements[index], viewer.charge(index)),
                screen_point(camera, positions[index], rect),
            ) else {
                continue;
            };
            let [r, g, b] = viewer.atom_label_color(index);
            let galley = painter.layout_no_wrap(label, font.clone(), Color32::from_rgb(r, g, b));
            let area = Rect::from_center_size(at, galley.size());
            let clashes: Vec<usize> = placed
                .iter()
                .enumerate()
                .filter(|(_, other)| other.0.shrink(1.0).intersects(area))
                .map(|(k, _)| k)
                .collect();
            if clashes
                .iter()
                .all(|&k| in_front(index, placed[k].1, at, placed[k].2))
            {
                for k in clashes.into_iter().rev() {
                    placed.remove(k);
                }
                placed.push((area, index, at, galley));
            }
        }
        for (area, _, _, galley) in &placed {
            painter.galley(area.min, galley.clone(), Color32::WHITE);
        }
        let placed: Vec<Rect> = placed.into_iter().map(|p| p.0).collect();
        placed
    }

    /// The values of the measurements kept, beside their lines where no label or other value
    /// is, on a backing that keeps them readable over atoms.
    fn draw_measurement_values(
        &self,
        ui: &egui::Ui,
        rect: Rect,
        time: f64,
        background: [u8; 3],
        mut placed: Vec<Rect>,
    ) {
        let measurements = self.viewer.measurements();
        if measurements.is_empty() {
            return;
        }
        let positions = self.viewer.displayed_positions(time);
        let camera = &self.viewer.camera;
        let painter = ui.painter_at(rect);
        let text = label_color(background);
        let [r, g, b] = background;
        let backing = Color32::from_rgba_unmultiplied(r, g, b, 210);
        let font = FontId::proportional(if self.touch { 15.0 } else { 13.0 });
        for atoms in measurements {
            let points: Option<Vec<egui::Pos2>> = atoms
                .iter()
                .map(|&i| screen_point_unclipped(camera, *positions.get(i)?, rect))
                .collect();
            let (Some(points), Some(value)) = (points, self.viewer.measurement_value(atoms)) else {
                continue;
            };
            let center =
                points.iter().fold(Vec2::ZERO, |s, p| s + p.to_vec2()) / points.len() as f32;
            let galley = painter.layout_no_wrap(value, font.clone(), text);
            let size = galley.size() + vec2(6.0, 2.0);
            let step = size.y * 0.5 + 8.0;
            let candidates = [
                vec2(0.0, -step),
                vec2(0.0, step),
                vec2(size.x * 0.5 + 12.0, 0.0),
                vec2(-size.x * 0.5 - 12.0, 0.0),
                vec2(0.0, -2.0 * step),
                vec2(0.0, 2.0 * step),
            ];
            let area = candidates
                .iter()
                .map(|offset| Rect::from_center_size(center.to_pos2() + *offset, size))
                .find(|area| !placed.iter().any(|other| other.intersects(*area)))
                .unwrap_or_else(|| Rect::from_center_size(center.to_pos2() + candidates[0], size));
            painter.rect_filled(area, 3.0, backing);
            painter.galley(area.min + vec2(3.0, 1.0), galley, text);
            placed.push(area);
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
        let wheel = self
            .controls
            .navigate(ui, response, rect, &mut self.viewer.camera, true);
        if self.controls.double_click_fits && response.double_clicked()
            || controls::free_keys(ui) && self.controls.pressed(ui, Action::Fit)
        {
            self.viewer.reset_view();
        }
        // A click selects the atom under it, or clears the selection off the molecule.
        if self.controls.click_selects
            && response.clicked()
            && let Some(pointer) = response.interact_pointer_pos()
        {
            let (origin, direction) = pointer_ray(&self.viewer.camera, rect, pointer);
            match self.viewer.pick_at(ui.input(|i| i.time), origin, direction) {
                Some(atom) => self.viewer.select_atom(atom),
                None => self.viewer.clear_selection(),
            }
        }
        if self.controls.hover_atoms
            && !self.touch
            && response.hovered()
            && !response.dragged()
            && let Some(pointer) = response.hover_pos()
        {
            let (origin, direction) = pointer_ray(&self.viewer.camera, rect, pointer);
            let t = ui.input(|i| i.time);
            if let Some(index) = self.viewer.pick_at(t, origin, direction) {
                let element = self.viewer.elements()[index].symbol();
                let [x, y, z] = self.viewer.displayed_positions(t)[index].to_array();
                response.clone().on_hover_text_at_pointer(format!(
                    "{element} {}\n{x:.4}  {y:.4}  {z:.4} Å",
                    index + 1
                ));
            }
        }
        if self
            .controls
            .move_camera(ui, &mut self.viewer.camera, rect.height())
        {
            ui.ctx().request_repaint();
        }
        let steps = wheel + self.controls.steps(ui);
        if steps != 0 {
            self.step(steps);
        }
    }

    /// Goes `steps` modes on in a set of frequencies, or frames on in the frames in view, as an
    /// optimization or a scan; stops at either end.
    fn step(&mut self, steps: i32) {
        if let Some(vibrations) = self.viewer.vibrations() {
            let last = vibrations.modes.len() as i32 - 1;
            if last < 0 {
                return;
            }
            let next = match self.viewer.selected_frequency() {
                Some(mode) => (mode as i32 + steps).clamp(0, last),
                None if steps > 0 => steps - 1,
                None => return,
            };
            self.viewer.set_mode(Some(next.clamp(0, last) as usize));
            return;
        }
        let Some(frames) = self.viewer.frames_in_view().map(|set| set.frames.clone()) else {
            return;
        };
        let Some(position) = frames.iter().position(|&f| f == self.viewer.frame()) else {
            return;
        };
        let next = (position as i32 + steps).clamp(0, frames.len() as i32 - 1) as usize;
        if next != position {
            self.viewer.set_frame(frames[next]);
        }
        self.player.playing = false;
    }
}

/// Text over the scene: dark on a light background, light on a dark one. No outline: on the
/// colours of atoms, an outline blurs the letters more than it separates them.
fn label_color(background: [u8; 3]) -> Color32 {
    let light = background.iter().map(|&c| u32::from(c)).sum::<u32>() > 3 * 128;
    if light {
        Color32::from_gray(10)
    } else {
        Color32::from_gray(245)
    }
}

/// A drop-down list of `options`.
fn choice<T: PartialEq + Copy>(
    ui: &mut egui::Ui,
    salt: &str,
    value: &mut T,
    options: &[T],
    label: impl Fn(T) -> &'static str,
) {
    egui::ComboBox::from_id_salt(salt)
        .selected_text(label(*value))
        .show_ui(ui, |ui| {
            for &option in options {
                ui.selectable_value(value, option, label(option));
            }
        });
}

/// The last part of a path or URI, decoded enough to read.
fn display_name(entry: &str) -> String {
    let last = entry
        .trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(entry);
    // Android tree URIs end in "primary%3ADownload%2Fruns".
    let decoded = last.replace("%3A", ":").replace("%2F", "/");
    decoded
        .rsplit(['/', ':'])
        .next()
        .unwrap_or(&decoded)
        .to_owned()
}

/// How far the atom that moves most swings.
fn amplitude_slider(amplitude: &mut f32) -> egui::Slider<'_> {
    egui::Slider::new(amplitude, 0.0..=1.0)
        .text("amplitude, Å")
        .fixed_decimals(2)
}

/// One swing, there and back, on screen.
fn period_slider(period: &mut f64) -> egui::Slider<'_> {
    egui::Slider::new(period, 0.2..=5.0)
        .logarithmic(true)
        .text("period, s")
        .fixed_decimals(1)
}

/// The lowest energy among `frames`.
fn energies_lowest(energies: Option<&[f64]>, frames: &[usize]) -> f64 {
    let Some(energies) = energies else {
        return f64::NAN;
    };
    frames
        .iter()
        .map(|&f| energies[f])
        .filter(|e| e.is_finite())
        .fold(f64::INFINITY, f64::min)
}

/// For each atom, whether the middle of it is in sight rather than behind a nearer atom: only
/// those get labels, so that the labels of atoms behind do not pile up on those in front.
fn unhidden_atoms(
    camera: &OrbitCamera,
    positions: &[Vec3],
    radii: &[f32],
    rect: Rect,
) -> Vec<bool> {
    if radii.len() != positions.len() {
        return vec![true; positions.len()];
    }
    let toward_eye = camera.rotation.inverse() * Vec3::Z;
    let eye = camera.target + toward_eye * camera.eye_distance();
    let right = camera.rotation.inverse() * Vec3::X;
    // Atoms by the cells of a screen grid that their discs reach, so that each atom is checked
    // against its neighbours on screen only.
    let discs: Vec<Option<(egui::Pos2, f32)>> = positions
        .iter()
        .zip(radii)
        .map(|(&p, &r)| {
            if r <= 0. {
                return None;
            }
            let center = screen_point_unclipped(camera, p, rect)?;
            let edge = screen_point_unclipped(camera, p + right * r, rect)?;
            Some((center, (edge - center).length()))
        })
        .collect();
    let cell = discs.iter().flatten().map(|d| d.1).fold(8.0_f32, f32::max);
    let key = |p: egui::Pos2| ((p.x / cell).floor() as i32, (p.y / cell).floor() as i32);
    let mut grid: std::collections::HashMap<(i32, i32), Vec<usize>> = Default::default();
    for (i, disc) in discs.iter().enumerate() {
        if let Some((center, _)) = disc {
            grid.entry(key(*center)).or_default().push(i);
        }
    }
    (0..positions.len())
        .map(|i| {
            if radii[i] <= 0. {
                return false;
            }
            let Some((center, _)) = discs[i] else {
                return true;
            };
            let origin = if camera.orthographic {
                positions[i] + toward_eye * (eye - positions[i]).dot(toward_eye)
            } else {
                eye
            };
            let to_i = positions[i] - origin;
            let direction = to_i.normalize_or_zero();
            // Where the ray through the middle of atom i meets its surface.
            let front = to_i.length() - radii[i];
            let (cx, cy) = key(center);
            let covered = (-1..=1).any(|dx| {
                (-1..=1).any(|dy| {
                    grid.get(&(cx + dx, cy + dy)).is_some_and(|atoms| {
                        atoms.iter().any(|&j| {
                            if j == i {
                                return false;
                            }
                            let to_j = positions[j] - origin;
                            let along = to_j.dot(direction);
                            let miss2 = to_j.length_squared() - along * along;
                            let r2 = radii[j] * radii[j];
                            miss2 < r2 && along - (r2 - miss2).sqrt() < front - 1e-3
                        })
                    })
                })
            });
            !covered
        })
        .collect()
}

/// Where a point is on screen, or `None` behind the camera or outside the viewport.
fn screen_point(camera: &OrbitCamera, point: Vec3, rect: Rect) -> Option<egui::Pos2> {
    let aspect = rect.width() / rect.height();
    let clip = camera.projection(aspect) * camera.view() * point.extend(1.0);
    if clip.w <= 0.0 {
        return None;
    }
    let (x, y) = (clip.x / clip.w, clip.y / clip.w);
    if x.abs() > 1.05 || y.abs() > 1.05 {
        return None;
    }
    Some(pos2(
        rect.left() + (x + 1.0) / 2.0 * rect.width(),
        rect.top() + (1.0 - y) / 2.0 * rect.height(),
    ))
}

/// Where a point is on screen, even outside the viewport; `None` behind the camera. Lines between
/// such points are clipped by the painter.
fn screen_point_unclipped(camera: &OrbitCamera, point: Vec3, rect: Rect) -> Option<egui::Pos2> {
    let aspect = rect.width() / rect.height();
    let clip = camera.projection(aspect) * camera.view() * point.extend(1.0);
    (clip.w > 0.0).then(|| {
        let (x, y) = (clip.x / clip.w, clip.y / clip.w);
        pos2(
            rect.left() + (x + 1.0) / 2.0 * rect.width(),
            rect.top() + (1.0 - y) / 2.0 * rect.height(),
        )
    })
}

impl eframe::App for MolvizApp {
    fn raw_input_hook(&mut self, context: &egui::Context, raw_input: &mut egui::RawInput) {
        if let Some(safe_area) = &self.safe_area {
            let [left, top, right, bottom] = safe_area().map(|px| px / context.pixels_per_point());
            raw_input.safe_area_insets = Some(SafeAreaInsets(egui::epaint::MarginF32 {
                left,
                right,
                top,
                bottom,
            }));
        }
    }

    fn clear_color(&self, visuals: &egui::Visuals) -> [f32; 4] {
        // What shows under the system bars is the background of the scene.
        let [r, g, b] = self
            .viewer
            .background()
            .unwrap_or(if visuals.dark_mode {
                BACKGROUND_DARK
            } else {
                BACKGROUND_LIGHT
            });
        Color32::from_rgb(r, g, b).to_normalized_gamma_f32()
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            let dropped =
                ui.input(|input| input.raw.dropped_files.first().map(|f| f.path().to_owned()));
            if let Some(path) = dropped {
                self.inbox.push(Incoming::Open(path));
            }
        }
        self.open_incoming();
        self.dispatch_shortcuts(ui);

        // The root Ui covers the parts under system bars too; the app keeps out of them, and the
        // clear colour fills them with the background of the scene.
        let content = ui.ctx().content_rect();
        ui.scope_builder(egui::UiBuilder::new().max_rect(content), |ui| {
            #[cfg(all(
                feature = "calculation",
                not(any(target_arch = "wasm32", target_os = "android"))
            ))]
            self.poll_calculation(ui.ctx());
            self.layout(ui, frame);
            self.finish_navigation(ui.ctx());
            self.energy_pattern_dialog(ui.ctx());
            self.export_dialog(ui.ctx());
            self.preferences_dialog(ui.ctx());
            #[cfg(feature = "plugins")]
            self.extension_dialog(ui.ctx());
            #[cfg(all(
                feature = "calculation",
                not(any(target_arch = "wasm32", target_os = "android"))
            ))]
            self.calculation_dialog(ui);
        });
    }
}

impl MolvizApp {
    fn editing(&self) -> bool {
        #[cfg(feature = "editor")]
        {
            self.editor.is_some()
        }
        #[cfg(not(feature = "editor"))]
        {
            false
        }
    }

    /// Whether there is anything to choose between: several sections, or modes.
    fn has_choices(&self) -> bool {
        let sections = self.viewer.sections();
        self.viewer.project().is_some()
            || self.viewer.name().is_some()
            || sections.len() > 1
            || sections.iter().any(|s| matches!(s, Section::Vibrations(_)))
    }

    fn layout(&mut self, ui: &mut egui::Ui, frame: &eframe::Frame) {
        #[cfg(feature = "editor")]
        if self.editor.is_some() {
            self.editor_layout(ui, frame);
            return;
        }
        // A wide window has a side panel; a phone and a narrow window a drawer instead. Either is
        // only worth it with something to choose from.
        #[cfg(feature = "view")]
        let view_width = if self.view_panel.open && !self.source.visible { 286. } else { 0. };
        #[cfg(not(feature = "view"))]
        let view_width = 0.;
        let access = match (
            self.has_choices(),
            ui.available_width() >= (WIDE_LAYOUT + view_width).min(1000.),
        ) {
            (false, _) => SectionsAccess::None,
            (true, true) if !self.touch => SectionsAccess::PanelToggle,
            (true, _) => SectionsAccess::Drawer,
        };
        // Panels shown first are nearer the edge of the window.
        if self.touch {
            egui::Panel::bottom("toolbar").show(ui, |ui| self.toolbar(ui, access));
        } else {
            egui::Panel::top("toolbar").show(ui, |ui| {
                #[cfg(not(target_arch = "wasm32"))]
                if ui.available_width() >= 350. {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                        widgets::repository_link(ui, self.github_icon.id(), 30.0);
                        ui.vertical(|ui| self.toolbar(ui, access));
                    });
                } else {
                    self.toolbar(ui, access);
                }
                #[cfg(target_arch = "wasm32")]
                self.toolbar(ui, access);
            });
        }
        #[cfg(feature = "view")]
        if !self.source.visible && self.viewer.module_enabled(Builtin::View) {
            self.view_panel.show(ui, &mut self.viewer);
        }
        if access == SectionsAccess::PanelToggle && self.side_panel && ui.available_width() >= 700.0 {
            egui::Panel::left("sections")
                .resizable(true)
                .default_size(300.0)
                .size_range(180.0..=640.0)
                .show(ui, |ui| self.side_panel(ui));
        }
        if self.viewer.vibrations().is_some()
            || self.viewer.frames_in_view().is_some_and(|set| set.frames.len() > 1)
        {
            egui::Panel::bottom("context").show(ui, |ui| self.bottom_bar(ui));
        }
        let background = if self.source.visible { egui::Frame::central_panel(ui.style()) } else { egui::Frame::NONE };
        egui::CentralPanel::default()
            .frame(background)
            .show(ui, |ui| {
                if self.source.visible {
                    if let Some(line) = self
                        .source
                        .scan_page(|start, count| self.viewer.source_lines(start, count))
                    {
                        let (first, target) = source::SourceView::target_page(line);
                        self.load_source(first, target);
                    }
                    if let Some((first, target)) = self.source.show(ui) {
                        self.load_source(first, target);
                    }
                    if self.source.searching() {
                        ui.ctx().request_repaint();
                    }
                } else {
                    self.viewport(ui, frame);
                }
            });
        #[cfg(not(target_arch = "wasm32"))]
        if self.touch {
            egui::Area::new(egui::Id::unique("repository link"))
                .anchor(Align2::RIGHT_TOP, vec2(-6.0, 4.0))
                .constrain_to(ui.ctx().content_rect())
                .movable(false)
                .show(ui.ctx(), |ui| {
                    widgets::repository_link(ui, self.github_icon.id(), 48.0)
                });
        }
        if access == SectionsAccess::Drawer {
            self.drawer(ui);
        }
        self.spectrum_window(ui);
        self.uv_window(ui);
        self.plot_window(ui);
        self.atom_types_window(ui);
        self.link_window(ui);
    }
}

fn pointer_ray(camera: &OrbitCamera, rect: Rect, pointer: egui::Pos2) -> (Vec3, Vec3) {
    let ndc = glam::Vec2::new(
        (pointer.x - rect.left()) / rect.width() * 2.0 - 1.0,
        1.0 - (pointer.y - rect.top()) / rect.height() * 2.0,
    );
    camera.ray(ndc, rect.aspect_ratio())
}

fn background(ui: &egui::Ui) -> [u8; 3] {
    if ui.visuals().dark_mode {
        BACKGROUND_DARK
    } else {
        BACKGROUND_LIGHT
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Moves a camera with `key` held, and `modifiers`, for a few frames.
    fn keys(key: egui::Key, modifiers: egui::Modifiers) -> OrbitCamera {
        let context = egui::Context::default();
        let mut camera = OrbitCamera::default();
        for frame in 0..3 {
            let mut input = egui::RawInput::default();
            if frame == 0 {
                input.events.push(egui::Event::ModifiersChanged(modifiers));
                input.events.push(egui::Event::Key {
                    key,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers,
                });
            }
            context
                .run_ui(input, |ui| {
                    Controls::default().move_camera(ui, &mut camera, 600.0);
                })
                .drop_without_applying_deltas();
        }
        camera
    }

    #[test]
    fn shift_arrows_rotate_and_ctrl_arrows_move() {
        let still = OrbitCamera::default();
        let turned = keys(egui::Key::ArrowRight, egui::Modifiers::SHIFT);
        assert_ne!(turned.rotation, still.rotation);
        assert_eq!(turned.target, still.target);
        assert_eq!(keys(egui::Key::ArrowRight, egui::Modifiers::NONE), still);

        let moved = keys(egui::Key::ArrowRight, egui::Modifiers::COMMAND);
        assert_eq!(moved.rotation, still.rotation);
        // The scene follows the arrow, so the target goes the other way.
        assert!(moved.target.x < 0.0, "{:?}", moved.target);

        let zoomed = keys(egui::Key::Plus, egui::Modifiers::NONE);
        assert!(zoomed.distance < still.distance);
    }

    #[test]
    fn arrows_alone_count_steps() {
        let context = egui::Context::default();
        let press = |key, modifiers| egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        };
        let run = |events: Vec<egui::Event>| {
            let mut steps = 0;
            let input = egui::RawInput {
                events,
                ..Default::default()
            };
            context
                .run_ui(input, |ui| steps = Controls::default().steps(ui))
                .drop_without_applying_deltas();
            steps
        };
        let none = egui::Modifiers::NONE;
        assert_eq!(run(vec![press(egui::Key::ArrowRight, none)]), 1);
        let back = vec![
            press(egui::Key::ArrowLeft, none),
            press(egui::Key::ArrowUp, none),
        ];
        assert_eq!(run(back), -2);
        let shifted = vec![
            egui::Event::ModifiersChanged(egui::Modifiers::SHIFT),
            press(egui::Key::ArrowRight, egui::Modifiers::SHIFT),
        ];
        assert_eq!(run(shifted), 0);
    }

    #[test]
    fn atoms_behind_others_get_no_label() {
        let mut camera = OrbitCamera::default();
        camera.fit(Vec3::ZERO, 3.0, 1.0);
        let rect = Rect::from_min_size(pos2(0.0, 0.0), vec2(400.0, 400.0));
        // The camera looks down -z: the first atom is in front of the second, the third beside.
        let positions = [
            Vec3::new(0.0, 0.0, 1.0),
            Vec3::ZERO,
            Vec3::new(2.0, 0.0, 0.0),
        ];
        let shown = unhidden_atoms(&camera, &positions, &[0.4, 0.4, 0.4], rect);
        assert_eq!(shown, [true, false, true]);
        // Small enough to miss the ray through the middle of the one behind.
        let offset = [
            Vec3::new(0.5, 0.0, 1.0),
            Vec3::ZERO,
            Vec3::new(2.0, 0.0, 0.0),
        ];
        let shown = unhidden_atoms(&camera, &offset, &[0.3, 0.3, 0.3], rect);
        assert_eq!(shown, [true, true, true]);
    }

    #[test]
    fn parallel_view_occludes_the_rear_label_off_the_central_axis() {
        let mut camera = OrbitCamera::default();
        camera.orthographic = true;
        camera.fit(Vec3::ZERO, 4., 1.);
        let rect = Rect::from_min_size(pos2(0.,0.), vec2(400.,400.));
        let positions = [Vec3::new(1.7,1.,2.),Vec3::new(1.7,1.,-2.)];
        assert_eq!(unhidden_atoms(&camera,&positions,&[0.2;2],rect),[true,false]);
    }

    #[test]
    fn points_behind_the_camera_get_no_label() {
        let mut camera = OrbitCamera::default();
        camera.fit(Vec3::ZERO, 2.0, 1.0);
        let rect = Rect::from_min_size(pos2(0.0, 0.0), vec2(100.0, 100.0));
        let center = screen_point(&camera, Vec3::ZERO, rect).unwrap();
        assert!((center - pos2(50.0, 50.0)).length() < 0.5);
        let behind = Vec3::new(0.0, 0.0, camera.distance + 1.0);
        assert!(screen_point(&camera, behind, rect).is_none());
    }
}
