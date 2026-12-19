//! Application state. Ties the parsers to the renderer and does not know which UI calls it.

#[cfg(feature = "plugins")]
pub mod extensions;
pub mod modules;
#[cfg(not(target_arch = "wasm32"))]
pub mod remote;
pub mod settings;
use modules::Builtin;
#[cfg(all(
    feature = "calculation",
    not(any(target_arch = "wasm32", target_os = "android"))
))]
pub mod calculation;
pub mod export;
pub mod view;
pub mod xyz_energy;
pub use view::{Appearance, ViewPreset};
mod color_scale;
pub use color_scale::{AutoFit, ColorScale, MapStyle, SurfaceValues};
#[cfg(feature = "editor")]
mod editor;
mod surface;
#[cfg(feature = "editor")]
pub use editor::{EditSides, Fragment, SavedFragment, StructureEditor, molecule_library};
mod volume;
pub use volume::{SurfaceStyle, VolumeOptions};

use std::collections::BTreeMap;
use std::io::Cursor;
use std::path::{Path, PathBuf};

use glam::Vec3;
use molviz_core::{
    CalcResult, Cell, ChargeSet, Element, Excitations, FrameClock, FrameSet, FrameSetKind, Section,
    Series, SeriesAxis, SourceLines, SummaryBlock, TextSource, Topology, TrajectorySource,
    TypeInfo, TypeMap, Vibrations, bond_orders,
};
use molviz_io::project::{self, Dataset};
use molviz_render::{OrbitCamera, RenderOptions, SceneData, SceneRenderer, VibrationData};
use molviz_vfs::{ArchiveKind, LocalDir, ReadSeek, Vfs};
use settings::{ProjectSettings, Settings, Storage, remember, type_map_table};

const DEMO: &str = include_str!("../assets/benzene.xyz");
const BOND_RADIUS: f32 = 0.12;
/// Of atoms of unknown element, such as the extra points of force fields.
const UNKNOWN_RADIUS: f32 = 0.12;
/// Longer bonds in a periodic cell are taken to cross it and are not drawn, in angstroms.
const MAX_PERIODIC_BOND: f32 = 4.0;
/// Colours for atoms with a numeric type but no element yet, by type.
const TYPE_COLORS: [[u8; 3]; 10] = [
    [230, 159, 0],
    [86, 180, 233],
    [0, 158, 115],
    [240, 228, 66],
    [0, 114, 178],
    [213, 94, 0],
    [204, 121, 167],
    [150, 150, 150],
    [120, 70, 190],
    [90, 200, 120],
];
/// Atoms in a selection: four make a dihedral.
const MAX_SELECTION: usize = 4;
/// Of the arrow of the atom that moves most, in angstroms.
const ARROW_LENGTH: f32 = 1.4;
pub const DEFAULT_AMPLITUDE: f32 = 0.35;
/// One period of the vibration on screen, in seconds; real ones are femtoseconds.
pub const DEFAULT_PERIOD: f64 = 1.2;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum AtomStyle {
    #[default]
    BallAndStick,
    Spacefill,
    Sticks,
    /// After GaussView: its colours and proportions, thin bonds in one dark grey, thicker for
    /// higher orders; on white rather than its blue.
    GaussView,
}

impl AtomStyle {
    pub const ALL: [AtomStyle; 4] = [
        Self::BallAndStick,
        Self::Spacefill,
        Self::Sticks,
        Self::GaussView,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::BallAndStick => "Ball and stick",
            Self::Spacefill => "Spacefill",
            Self::Sticks => "Sticks",
            Self::GaussView => "GaussView",
        }
    }

    pub fn from_label(label: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|style| style.label() == label)
    }

    /// The background the style wants, sRGB; `None` leaves it to the UI.
    pub fn background(self) -> Option<[u8; 3]> {
        (self == Self::GaussView).then_some([255, 255, 255])
    }

    fn bond_radius(self) -> f32 {
        match self {
            Self::GaussView => 0.045,
            _ => BOND_RADIUS,
        }
    }

    /// One colour for every bond, sRGB; `None` colours each half as its atom.
    fn bond_color(self) -> Option<[u8; 4]> {
        (self == Self::GaussView).then_some(GAUSSVIEW_BOND)
    }

    /// Whether double, triple and aromatic bonds are thicker than single ones.
    fn shows_bond_orders(self) -> bool {
        self == Self::GaussView
    }

    /// Label ink chosen from the atom colour, not the viewport background.
    pub fn label_color(self, color: [u8; 3]) -> [u8; 3] {
        // The sphere shader shades much of the surface below the base colour. Prefer white
        // on mid/dark atoms (including carbon); keep black on hydrogen and pale metals.
        let [r, g, b] = color.map(f32::from);
        if 0.2126 * r + 0.7152 * g + 0.0722 * b < 155.0 {
            [255; 3]
        } else {
            [0; 3]
        }
    }

    fn atom_radius(self, element: Element) -> f32 {
        match self {
            Self::BallAndStick => 0.1 + 0.3 * element.covalent_radius(),
            Self::Spacefill => element.vdw_radius(),
            Self::Sticks => BOND_RADIUS,
            Self::GaussView => 0.14 + 0.17 * element.covalent_radius(),
        }
    }
}

/// Text next to each atom.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum Labels {
    #[default]
    None,
    Elements,
    /// From one, as programs number atoms in their output.
    Numbers,
    Both,
    /// Of the charges the atoms are coloured by, or else the first set there is.
    Charges,
}

impl Labels {
    pub const CHOICES: [Labels; 4] = [Self::Elements, Self::Numbers, Self::Both, Self::Charges];

    pub fn label(self) -> &'static str {
        match self {
            Self::None => "No labels",
            Self::Elements => "Elements",
            Self::Numbers => "Atom numbers",
            Self::Both => "Elements and numbers",
            Self::Charges => "Charges",
        }
    }

    /// The text for atom `index`, or `None` for no label.
    pub fn text(self, index: usize, element: Element, charge: Option<f32>) -> Option<String> {
        match self {
            Self::None => None,
            Self::Elements => Some(element.symbol().to_owned()),
            Self::Numbers => Some((index + 1).to_string()),
            Self::Both => Some(format!("{}{}", element.symbol(), index + 1)),
            Self::Charges => charge.map(|q| format!("{q:+.2}")),
        }
    }
}

/// What the colour of an atom says.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Coloring {
    #[default]
    Element,
    /// The partial charge of one of the sets, from red for negative to blue for positive.
    Charge(usize),
}

struct Molecule {
    volume: Option<volume::Fields>,
    name: String,
    topology: Topology,
    trajectory: Box<dyn TrajectorySource>,
    energies: Option<Vec<f64>>,
    xyz_energy_rule: Option<xyz_energy::XyzEnergyRule>,
    sections: Vec<Section>,
    /// The section being looked at.
    section: Option<usize>,
    frame: usize,
    positions: Vec<[f32; 3]>,
    comment: String,
    cell: Option<Cell>,
    /// The mode being shown, scaled so that the atom that moves most moves by one angstrom.
    mode: Option<(usize, Vec<[f32; 3]>)>,
    /// Time shift in cycles and the held phase in cycles, local to this document.
    phase_offset: f64,
    paused_phase: Option<f64>,
    /// A reported frequency that can be highlighted but has no displacement vectors.
    frequency_only: Option<usize>,
    clock: FrameClock,
    series: Vec<Series>,
    type_table: BTreeMap<u32, TypeInfo>,
    type_map: TypeMap,
    charges: Vec<ChargeSet>,
    excitations: Option<Excitations>,
    summary: Vec<SummaryBlock>,
    companion_notes: Vec<String>,
    source: Option<Box<dyn TextSource>>,
    /// Whether the bonds are the file's own, which a change of types leaves alone.
    bonds_from_file: bool,
    #[cfg(all(
        feature = "calculation",
        not(any(target_arch = "wasm32", target_os = "android"))
    ))]
    calculation: Option<calculation::Document>,
}

/// A folder or an archive of data sets, with settings of its own.
pub struct Project {
    pub name: String,
    /// The path or URI the project was opened from, which its settings are kept under.
    pub key: String,
    pub datasets: Vec<Dataset>,
    files: Vec<(molviz_vfs::Entry, molviz_io::Format)>,
    vfs: Box<dyn Vfs>,
    settings: ProjectSettings,
    /// The folder on the local file system, into which settings can be saved.
    folder: Option<PathBuf>,
}

impl Project {
    #[cfg(target_arch = "wasm32")]
    pub fn settings_download(&self) -> Result<String, String> {
        let settings = ProjectSettings {
            version: settings::SCHEMA_VERSION,
            ..self.settings.clone()
        };
        toml::to_string(&settings).map_err(|e| e.to_string())
    }

    /// Whether the settings can go into the project's folder.
    pub fn can_export(&self) -> bool {
        self.folder.is_some()
    }
}

/// The view as `fit` left it, to fit again when the viewport changes shape before the user has
/// moved the camera.
struct Fitted {
    camera: OrbitCamera,
    aspect: f32,
    vibration: Option<(usize, f32)>,
}

/// What the renderer has yet to learn about.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Stale {
    Nothing,
    Positions,
    Scene,
}

pub struct Viewer {
    pub camera: OrbitCamera,
    /// The last thing that went wrong, for the user to read.
    pub error: Option<String>,
    /// How far atoms swing along a mode, in angstroms for the atom that moves most.
    pub amplitude: f32,
    /// One period of the animation, in seconds.
    pub period: f64,
    pub show_arrows: bool,
    pub labels: Labels,
    /// The outline of the periodic cell, where there is one.
    pub show_cell: bool,
    coloring: Coloring,
    /// The atoms clicked, up to four: their position, distance, angle or dihedral is shown.
    selection: Vec<usize>,
    /// Selections kept, which stay on screen and follow the frames.
    measurements: Vec<Vec<usize>>,
    /// Of the atoms as last drawn, for picking.
    radii: Vec<f32>,
    colors: Vec<[u8; 4]>,
    /// Find bonds again whenever the geometry changes, as for a scan that breaks bonds.
    auto_rebond: bool,
    style: AtomStyle,
    appearance: Appearance,
    molecule: Option<Molecule>,
    volume_display: volume::Display,
    surface_bounds: Vec<[f32; 3]>,
    project: Option<Project>,
    storage: Option<Storage>,
    settings: Settings,
    stale: Stale,
    vibration_stale: bool,
    fit_pending: bool,
    fitted: Option<Fitted>,
}

impl Default for Viewer {
    fn default() -> Self {
        Self::new()
    }
}

impl Viewer {
    pub fn new() -> Self {
        Self {
            camera: OrbitCamera::default(),
            error: None,
            amplitude: DEFAULT_AMPLITUDE,
            period: DEFAULT_PERIOD,
            show_arrows: false,
            labels: Labels::None,
            show_cell: true,
            coloring: Coloring::Element,
            selection: Vec::new(),
            measurements: Vec::new(),
            radii: Vec::new(),
            colors: Vec::new(),
            auto_rebond: false,
            style: AtomStyle::default(),
            appearance: Appearance::default(),
            molecule: None,
            volume_display: Default::default(),
            surface_bounds: vec![],
            project: None,
            storage: None,
            settings: Settings::default(),
            stale: Stale::Nothing,
            vibration_stale: false,
            fit_pending: false,
            fitted: None,
        }
    }

    pub fn open_demo(&mut self) {
        self.open("benzene", Box::new(Cursor::new(DEMO.as_bytes())));
    }

    /// Exchange two documents, leaving storage, preferences and named views with
    /// the active viewer. The suspended scene will be uploaded again on return.
    pub fn exchange_document(&mut self, other: &mut Self) {
        std::mem::swap(self, other);
        std::mem::swap(&mut self.storage, &mut other.storage);
        std::mem::swap(&mut self.settings, &mut other.settings);
        self.refresh_modules();
        self.refresh_scene();
    }

    /// Keep the presentation of a related structure while fitting the new geometry.
    pub fn inherit_view(&mut self, from: &Self) {
        self.apply_view(&from.capture_view(false));
        self.camera.rotation = from.camera.rotation;
        self.amplitude = from.amplitude;
        self.period = from.period;
        self.auto_rebond = from.auto_rebond;
        if self.labels == Labels::Charges && self.charge_sets().is_empty() {
            self.labels = Labels::None;
        }
        self.reset_view();
    }

    /// Keeps settings, recent files and project indexes in `dir` from now on.
    pub fn use_storage(&mut self, dir: impl Into<PathBuf>) {
        let storage = Storage::new(dir);
        self.settings = storage.settings();
        self.storage = Some(storage);
        if self.module_enabled(Builtin::View) {
            self.restore_default_view();
        }
    }

    fn save_settings(&mut self) {
        if let Some(storage) = &self.storage
            && let Err(error) = storage.save_settings(&self.settings)
        {
            self.error = Some(format!("could not save the settings: {error}"));
        }
    }

    fn save_project_settings(&mut self) {
        if let (Some(storage), Some(project)) = (&self.storage, &self.project)
            && let Err(error) =
                storage.save_project(&project.key, project.folder.as_deref(), &project.settings)
        {
            self.error = Some(format!("could not save the project settings: {error}"));
        }
    }

    /// Most recent first, as paths or URIs.
    pub fn recent_files(&self) -> &[String] {
        &self.settings.recent_files
    }

    /// A choice of the interface kept between runs, such as a unit.
    pub fn preference(&self, key: &str) -> Option<&str> {
        self.settings.preferences.get(key).map(String::as_str)
    }

    pub fn set_preference(&mut self, key: &str, value: &str) {
        if self.preference(key) != Some(value) {
            self.settings
                .preferences
                .insert(key.to_owned(), value.to_owned());
            self.save_settings();
        }
    }

    pub fn recent_projects(&self) -> &[String] {
        &self.settings.recent_projects
    }

    /// A file, or a folder or an archive as a project, of the local file system.
    pub fn open_local(&mut self, path: &Path) {
        let archive = ArchiveKind::from_name(&path.to_string_lossy()).is_some();
        if path.is_dir() || archive {
            match molviz_vfs::open_local(path) {
                Ok(vfs) => {
                    let name = path.file_name().unwrap_or_default().to_string_lossy();
                    let folder = path.is_dir().then(|| path.to_owned());
                    self.open_project(&name, &path.to_string_lossy(), vfs, folder);
                }
                Err(error) => self.error = Some(format!("{}: {error}", path.display())),
            }
            return;
        }
        self.open_path(path);
        if self.error.is_none() {
            remember(&mut self.settings.recent_files, &path.to_string_lossy());
            self.save_settings();
        }
    }

    /// Indexes a project and opens the data set looked at last, or the only one.
    pub fn open_project(
        &mut self,
        name: &str,
        key: &str,
        vfs: Box<dyn Vfs>,
        folder: Option<PathBuf>,
    ) {
        // Browser sources already supply fresh headers. Re-sniff them even if a file
        // was replaced by one of the same size.
        #[cfg(target_arch = "wasm32")]
        let mut cache = project::IndexCache::new();
        #[cfg(not(target_arch = "wasm32"))]
        let mut cache = self
            .storage
            .as_ref()
            .map(|s| s.index(key))
            .unwrap_or_default();
        let files = match project::scan(vfs.as_ref(), &mut cache) {
            Ok(files) => files,
            Err(error) => {
                self.error = Some(format!("{name}: {error}"));
                return;
            }
        };
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(storage) = &self.storage {
            // The index is a cache: not saving it costs time, nothing else.
            let _ = storage.save_index(key, &cache);
        }
        let settings = self
            .storage
            .as_ref()
            .map(|s| s.project(key, folder.as_deref()))
            .unwrap_or_default();
        #[cfg(target_arch = "wasm32")]
        let settings = if settings.version == 0 {
            use std::io::Read;
            vfs.open(settings::FOLDER_SETTINGS)
                .ok()
                .and_then(|f| {
                    let mut text = String::new();
                    f.take(1 << 20).read_to_string(&mut text).ok()?;
                    toml::from_str::<ProjectSettings>(&text).ok()
                })
                .filter(|s| s.version <= settings::SCHEMA_VERSION)
                .unwrap_or(settings)
        } else {
            settings
        };
        self.close_project();
        if let Some(style) = settings.style.as_deref().and_then(AtomStyle::from_label) {
            self.set_style(style);
        }
        let datasets = self.modules().group(&files);
        let mut settings = settings;
        let open = settings
            .last_dataset
            .take()
            .filter(|last| {
                files.iter().any(|(entry, format)| {
                    &entry.path == last && self.modules().reader_enabled(*format)
                })
            })
            .or_else(|| (datasets.len() == 1).then(|| datasets[0].main.clone()));
        self.project = Some(Project {
            name: name.to_owned(),
            key: key.to_owned(),
            datasets,
            files,
            vfs,
            settings,
            folder,
        });
        self.error = None;
        remember(&mut self.settings.recent_projects, key);
        self.save_settings();
        if let Some(path) = open {
            self.open_project_file(&path);
        }
    }

    pub fn project(&self) -> Option<&Project> {
        self.project.as_ref()
    }

    /// The file of the project that is open, by its path in the project.
    pub fn opened_path(&self) -> Option<&str> {
        self.project.as_ref()?.settings.last_dataset.as_deref()
    }

    pub fn close_project(&mut self) {
        self.project = None;
    }

    /// Opens a file of the project with the files next to it, as a data set.
    pub fn open_project_file(&mut self, path: &str) {
        let Some(project) = &self.project else {
            return;
        };
        if let Some((_, format)) = project.files.iter().find(|(e, _)| e.path == path)
            && !self.modules().reader_enabled(*format)
        {
            self.error = Some(molviz_io::ParseError::Disabled(*format).to_string());
            return;
        }
        #[cfg(target_arch = "wasm32")]
        match project.vfs.ready_to_open(path) {
            Ok(true) => {}
            Ok(false) => return,
            Err(error) => {
                self.error = Some(error.to_string());
                return;
            }
        }
        let result = molviz_io::open_with_neighbors_if(project.vfs.as_ref(), path, |f| {
            self.modules().reader_enabled(f)
        });
        let name = path.rsplit('/').next().unwrap_or(path).to_owned();
        let overrides = project.settings.type_map();
        self.show(&name, result);
        if self.error.is_some() {
            return;
        }
        // Elements the user chose for types in this project win over the guess.
        if let Some(molecule) = &mut self.molecule
            && !molecule.topology.types.is_empty()
            && !overrides.0.is_empty()
        {
            molecule.type_map.0.extend(overrides.0);
            molecule.type_map.apply(&mut molecule.topology);
            if !molecule.bonds_from_file {
                self.rebond();
            }
        }
        if let Some(project) = &mut self.project {
            project.settings.last_dataset = Some(path.to_owned());
        }
        self.save_project_settings();
    }

    #[cfg(target_arch = "wasm32")]
    pub fn finish_browser_open(&mut self) -> bool {
        let Some(result) = self.project.as_ref().and_then(|p| p.vfs.completed_open()) else {
            return false;
        };
        match result {
            Ok(path) => self.open_project_file(&path),
            Err(error) => self.error = Some(error.to_string()),
        }
        true
    }

    /// Saves the project's settings into its folder, where they then take precedence.
    pub fn export_project_settings(&mut self) -> Result<PathBuf, String> {
        let project = self.project.as_ref().ok_or("no project is open")?;
        let folder = project
            .folder
            .as_deref()
            .ok_or("this project is not a folder of the file system")?;
        Storage::export_project(folder, &project.settings).map_err(|e| e.to_string())
    }

    /// The names of the saved type maps.
    pub fn type_presets(&self) -> Vec<String> {
        self.settings.type_presets.keys().cloned().collect()
    }

    /// Keeps the elements of the types under a name, for other files.
    pub fn save_type_preset(&mut self, name: &str) {
        let Some(map) = self.type_map() else {
            return;
        };
        let table = type_map_table(map);
        self.settings
            .type_presets
            .insert(name.trim().to_owned(), table);
        self.save_settings();
    }

    pub fn apply_type_preset(&mut self, name: &str) {
        let Some(table) = self.settings.type_presets.get(name).cloned() else {
            return;
        };
        let preset = ProjectSettings {
            type_map: table,
            ..Default::default()
        }
        .type_map();
        for (atom_type, element) in preset.0 {
            self.set_type_element(atom_type, element);
        }
    }

    /// Opens a file of the local file system, with what lies next to it that belongs to it.
    pub fn open_path(&mut self, path: &Path) {
        let name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let folder = path.parent().filter(|p| !p.as_os_str().is_empty());
        let folder = LocalDir::new(folder.unwrap_or(Path::new(".")));
        let result =
            molviz_io::open_with_neighbors_if(&folder, &name, |f| self.modules().reader_enabled(f));
        self.show(&name, result);
    }

    pub fn open_named_file(&mut self, name: &str, key: &str, bytes: Vec<u8>) {
        self.open(name, Box::new(Cursor::new(bytes)));
        if self.error.is_none() {
            self.close_project();
            remember(&mut self.settings.recent_files, key);
            self.save_settings();
        }
    }

    /// Replaces the molecule on success; on failure the current one stays.
    pub fn open(&mut self, name: &str, file: Box<dyn ReadSeek>) {
        let result = molviz_io::open_if(file, |f| self.modules().reader_enabled(f));
        self.show(name, result);
    }

    fn show(&mut self, name: &str, result: Result<CalcResult, molviz_io::ParseError>) {
        let result = result.map_err(|e| e.to_string()).and_then(|mut result| {
            // A frequency table can be the first visible section even when
            // earlier single geometries were omitted from the section list.
            let frame = match result.sections.first() {
                Some(Section::Frames(set)) if set.kind != FrameSetKind::Trajectory => {
                    set.frames.last().copied().unwrap_or(0)
                }
                Some(Section::Vibrations(v)) => v.frame.unwrap_or(0),
                _ => 0,
            };
            let read = result
                .trajectory
                .read_frame(frame)
                .map_err(|e| e.to_string())?;
            let positions = match result.sections.first() {
                Some(Section::Vibrations(v)) => v.positions.clone(),
                _ => read.positions,
            };
            let type_map = TypeMap::guess(&result.type_table);
            let charges = topology_charges(result.charges, &result.topology);
            Ok(Molecule {
                volume: result.volume.map(|v| volume::Fields::new(name, v)),
                name: name.to_owned(),
                bonds_from_file: result.topology.bond_orders.is_some()
                    || !result.topology.bonds.is_empty(),
                #[cfg(all(
                    feature = "calculation",
                    not(any(target_arch = "wasm32", target_os = "android"))
                ))]
                calculation: None,
                topology: result.topology,
                trajectory: result.trajectory,
                energies: result.energies,
                xyz_energy_rule: None,
                section: (!result.sections.is_empty()).then_some(0),
                sections: result.sections,
                frame,
                positions,
                comment: read.comment,
                cell: read.cell,
                mode: None,
                phase_offset: 0.,
                paused_phase: None,
                frequency_only: None,
                clock: result.clock,
                series: result.series,
                type_table: result.type_table,
                charges,
                excitations: result.excitations,
                summary: result.summary,
                companion_notes: result.companion_notes,
                source: result.source,
                type_map,
            })
        });
        match result {
            Ok(molecule) => {
                // The sets of charges of another file are others.
                self.coloring = Coloring::Element;
                self.measurements.clear();
                self.selection.clear();
                self.volume_display.reset(molecule.volume.as_ref());
                if let Some(style) = self.appearance.surface {
                    self.volume_display.options.style = style;
                }
                self.molecule = Some(molecule);
                if self.appearance.custom_limits() {
                    self.rebond();
                }
                self.error = None;
                self.stale = Stale::Scene;
                self.fit_pending = true;
            }
            Err(error) => self.error = Some(format!("{name}: {error}")),
        }
    }

    pub fn name(&self) -> Option<&str> {
        self.molecule.as_ref().map(|m| m.name.as_str())
    }

    pub fn summary(&self) -> &[SummaryBlock] {
        self.molecule.as_ref().map_or(&[], |m| m.summary.as_slice())
    }

    fn fields(&self) -> Option<&volume::Fields> {
        #[cfg(all(
            feature = "calculation",
            not(any(target_arch = "wasm32", target_os = "android"))
        ))]
        if self
            .calculation_view()
            .is_some_and(|view| view != calculation::ResultView::Orbitals)
        {
            return None;
        }
        self.molecule.as_ref()?.volume.as_ref()
    }
    pub fn volume_fields(&self) -> &[String] {
        self.fields().map_or(&[], |v| v.labels.as_slice())
    }

    /// Orbitals in a calculation are read on demand, when Volume is opened.
    pub fn has_volume(&self) -> bool {
        #[cfg(all(
            feature = "calculation",
            not(any(target_arch = "wasm32", target_os = "android"))
        ))]
        if self.has_calculation_view(calculation::ResultView::Orbitals) {
            return true;
        }
        !self.volume_fields().is_empty()
    }

    pub fn activate_volume(&mut self) -> Result<(), String> {
        #[cfg(all(
            feature = "calculation",
            not(any(target_arch = "wasm32", target_os = "android"))
        ))]
        if self.calculation().is_some() {
            return self.set_calculation_view(calculation::ResultView::Orbitals);
        }
        Ok(())
    }
    pub fn is_cube_field(&self, index: usize) -> bool {
        self.fields().is_some_and(|v| v.is_cube(index))
    }
    pub fn volume_options(&self) -> VolumeOptions {
        self.volume_display.options
    }
    pub fn volume_range(&self) -> Option<[f32; 2]> {
        self.volume_display.range
    }
    pub fn mapped_values(&self) -> Option<SurfaceValues> {
        self.volume_display.mapped_values
    }
    pub fn outside_map(&self) -> usize {
        self.volume_display.outside
    }
    pub fn set_volume_options(&mut self, options: VolumeOptions) {
        let old = self.volume_options();
        let geometry_changed = old.field != options.field
            || old.level != options.level
            || old.visible != options.visible;
        if geometry_changed && self.fitted.as_ref().is_some_and(|f| f.camera == self.camera) {
            self.fit_pending = true;
        }
        self.volume_display.configure(options);
        if self.volume_options().style != old.style {
            self.appearance.surface = Some(self.volume_options().style);
        }
    }
    pub fn can_hold_surface(&self) -> bool {
        self.volume_display.can_hold()
    }
    pub fn hold_surface(&mut self) {
        if let Some(label) = self
            .volume_fields()
            .get(self.volume_options().field)
            .cloned()
        {
            self.volume_display.hold(&label);
        }
    }
    pub fn held_surfaces(&self) -> impl Iterator<Item = &str> {
        self.volume_display.held_labels()
    }
    pub fn release_surface(&mut self, i: usize) {
        self.volume_display.remove(i);
    }
    pub fn add_cube(&mut self, name: &str, mut file: Box<dyn ReadSeek>) -> Result<(), String> {
        if !self.module_enabled(Builtin::Orbitals) {
            return Err("Enable Orbitals in Settings > Modules".into());
        }
        let fields = self
            .molecule
            .as_mut()
            .and_then(|m| m.volume.as_mut())
            .ok_or("Open a volume before adding a Cube file")?;
        if molviz_io::detect_file_format(file.as_mut()).map_err(|e| e.to_string())?
            != Some(molviz_io::Format::Cube)
        {
            return Err(format!("{name}: expected a Gaussian Cube grid"));
        }
        let data = molviz_io::open(file).map_err(|e| format!("{name}: {e}"))?;
        let first = fields.add(name, data.volume.ok_or("Missing grid in Cube file")?);
        let mut options = self.volume_display.options;
        options.map = Some(first);
        self.volume_display.configure(options);
        Ok(())
    }
    fn sync_surface(&mut self, renderer: &mut SceneRenderer, device: &wgpu::Device) {
        if !self.volume_display.dirty {
            return;
        }
        self.volume_display.dirty = false;
        self.surface_bounds.clear();
        // Suppress held surfaces too when leaving the orbital view. The cached
        // fields, isovalues and maps remain available when the user returns.
        if self.fields().is_none() {
            renderer.set_surface(device, &[]);
            return;
        }
        let ok = if let Some(fields) = self.molecule.as_ref().and_then(|m| m.volume.as_ref()) {
            match self.volume_display.update(fields) {
                Ok(()) => true,
                Err(e) => {
                    self.error = Some(e);
                    false
                }
            }
        } else {
            false
        };
        let max_vertices = (device.limits().max_buffer_size
            / std::mem::size_of::<molviz_render::SurfaceVertex>() as u64)
            .min(u32::MAX as u64) as usize;
        let mesh = match self.volume_display.vertices(ok, max_vertices) {
            Ok(mesh) => mesh,
            Err(error) => {
                self.error = Some(error);
                renderer.set_surface(device, &[]);
                return;
            }
        };
        if !mesh.is_empty() {
            let mut min = Vec3::splat(f32::INFINITY);
            let mut max = Vec3::splat(f32::NEG_INFINITY);
            for v in mesh.iter() {
                let p = Vec3::from(v.position);
                min = min.min(p);
                max = max.max(p);
            }
            for i in 0..8 {
                self.surface_bounds.push(std::array::from_fn(|d| {
                    if i & (1 << d) == 0 { min[d] } else { max[d] }
                }));
            }
        }
        renderer.set_surface(device, &mesh);
    }
    pub fn companion_notes(&self) -> &[String] {
        self.molecule.as_ref().map_or(&[], |m| &m.companion_notes)
    }

    pub fn has_source(&self) -> bool {
        self.molecule.as_ref().is_some_and(|m| m.source.is_some())
    }

    /// Reads only one page of the original file, leaving trajectory seeking independent.
    pub fn source_lines(&mut self, first: u64, count: usize) -> Option<SourceLines> {
        let source = self.molecule.as_mut()?.source.as_mut()?;
        match source.read_lines(first, count) {
            Ok(lines) => Some(lines),
            Err(error) => {
                self.error = Some(format!("could not read the source: {error}"));
                None
            }
        }
    }

    pub fn comment(&self) -> Option<&str> {
        self.molecule.as_ref().map(|m| m.comment.as_str())
    }

    pub fn num_atoms(&self) -> usize {
        self.molecule.as_ref().map_or(0, |m| m.positions.len())
    }

    pub fn num_bonds(&self) -> usize {
        self.molecule.as_ref().map_or(0, |m| m.topology.bonds.len())
    }

    pub fn elements(&self) -> &[Element] {
        self.molecule
            .as_ref()
            .map_or(&[], |m| m.topology.elements.as_slice())
    }

    pub fn record_info(&self, index: usize) -> Option<(u64, &str)> {
        self.molecule.as_ref()?.trajectory.record_info(index)
    }

    pub fn record_format(&self) -> Option<&'static str> {
        self.molecule.as_ref()?.trajectory.record_format()
    }

    pub fn num_frames(&self) -> usize {
        self.molecule
            .as_ref()
            .map_or(0, |m| m.trajectory.num_frames())
    }

    /// In the whole trajectory.
    pub fn frame(&self) -> usize {
        self.molecule.as_ref().map_or(0, |m| m.frame)
    }

    /// Shows a frame; this ends the animation of a mode, and leaves a section of modes for one
    /// with the frame.
    pub fn set_frame(&mut self, index: usize) {
        let Some(molecule) = &self.molecule else {
            return;
        };
        if index == molecule.frame {
            if self.selected_frequency().is_none() {
                return;
            }
            if self.frames_in_view().is_none() {
                // Standalone Hessians have no frame section to switch to.
                self.set_mode(None);
                return;
            }
        }
        if self.load_frame(index)
            && let Some(molecule) = &mut self.molecule
            && let Some(Section::Vibrations(_)) = molecule.section.map(|s| &molecule.sections[s])
        {
            molecule.section = frames_section_of(&molecule.sections, index);
        }
    }

    /// Reads a frame and shows it without a mode; false if it could not be read.
    fn load_frame(&mut self, index: usize) -> bool {
        let Some(molecule) = &mut self.molecule else {
            return false;
        };
        match molecule.trajectory.read_record(index) {
            Ok((frame, topology))
                if frame.positions.len()
                    == topology
                        .as_ref()
                        .unwrap_or(&molecule.topology)
                        .elements
                        .len() =>
            {
                if let Some(mut t) = topology
                    && (t.bond_orders.is_some() || t.elements != molecule.topology.elements)
                {
                    if t.bond_orders.is_none() {
                        t.bonds = self.appearance.find_bonds(&t.elements, &frame.positions);
                    }
                    self.selection.clear();
                    self.measurements.clear();
                    molecule.charges = topology_charges(Vec::new(), &t);
                    if let Coloring::Charge(i) = self.coloring
                        && i >= molecule.charges.len()
                    {
                        self.coloring = Coloring::Element;
                    }
                    if molecule.charges.is_empty() && self.labels == Labels::Charges {
                        self.labels = Labels::None;
                    }
                    self.fit_pending |= t.elements != molecule.topology.elements;
                    molecule.bonds_from_file = t.bond_orders.is_some();
                    molecule.topology = t;
                    self.stale = Stale::Scene;
                }
                molecule.frame = index;
                molecule.positions = frame.positions;
                molecule.comment = frame.comment;
                molecule.cell = frame.cell;
                molecule.frequency_only = None;
                molecule.paused_phase = None;
                if molecule.mode.take().is_some() {
                    self.vibration_stale = true;
                }
                self.geometry_changed();
                true
            }
            Ok(_) => {
                self.error = Some(format!("frame {index} has a different number of atoms"));
                false
            }
            Err(error) => {
                self.error = Some(format!("frame {index}: {error}"));
                false
            }
        }
    }

    /// Optimizations, sets of modes and so on, in file order.
    pub fn sections(&self) -> &[Section] {
        self.molecule
            .as_ref()
            .map_or(&[], |m| m.sections.as_slice())
    }

    pub fn section(&self) -> Option<usize> {
        self.molecule.as_ref()?.section
    }

    /// Looks at a section: the frames of one stay where they are if the frame shown is one of
    /// them, and a set of modes shows the geometry it belongs to.
    pub fn set_section(&mut self, index: usize) {
        #[cfg(all(
            feature = "calculation",
            not(any(target_arch = "wasm32", target_os = "android"))
        ))]
        if self.calculation().is_some() {
            use calculation::ResultView;
            let view = match self.sections().get(index) {
                Some(Section::Frames(f)) if f.kind == FrameSetKind::Optimization => {
                    ResultView::Optimization
                }
                Some(Section::Frames(_)) => ResultView::Structure,
                Some(Section::Vibrations(_)) => ResultView::Frequencies,
                None => return,
            };
            if let Err(message) = self.set_calculation_view(view) {
                self.error = Some(message);
            }
            return;
        }
        self.load_section(index);
    }

    fn load_section(&mut self, index: usize) {
        let Some(molecule) = &mut self.molecule else {
            return;
        };
        if molecule.section == Some(index) {
            return;
        }
        let Some(section) = molecule.sections.get(index) else {
            return;
        };
        let previous = molecule.section.map(|s| &molecule.sections[s]);
        molecule.section = Some(index);
        molecule.frequency_only = None;
        molecule.paused_phase = None;
        match section {
            Section::Frames(set) => {
                let frame = if set.frames.contains(&molecule.frame) {
                    molecule.frame
                } else {
                    set.frames.last().copied().unwrap_or(0)
                };
                // The geometry of a set of modes may not be the frame's, so read it again.
                let from_modes = matches!(previous, Some(Section::Vibrations(_)));
                if from_modes || frame != molecule.frame {
                    self.load_frame(frame);
                }
            }
            Section::Vibrations(vibrations) => {
                molecule.positions = vibrations.positions.clone();
                if let Some(frame) = vibrations.frame
                    && frame != molecule.frame
                {
                    // The mode's geometry is authoritative, but exports also
                    // need the linked frame's comment and unit cell.
                    let metadata = molecule.trajectory.read_frame(frame).ok();
                    molecule.cell = metadata.as_ref().and_then(|f| f.cell);
                    molecule.comment = metadata.map(|f| f.comment).unwrap_or_default();
                    molecule.frame = frame;
                }
                if molecule.mode.take().is_some() {
                    self.vibration_stale = true;
                }
                self.geometry_changed();
            }
        }
    }

    /// The frames to step through now: those of the section looked at, or for a set of modes
    /// those of the section its geometry is in.
    pub fn frames_in_view(&self) -> Option<&FrameSet> {
        let molecule = self.molecule.as_ref()?;
        let index = match &molecule.sections[molecule.section?] {
            Section::Frames(_) => molecule.section?,
            Section::Vibrations(v) => frames_section_of(&molecule.sections, v.frame?)?,
        };
        match &molecule.sections[index] {
            Section::Frames(set) => Some(set),
            Section::Vibrations(_) => None,
        }
    }

    /// In hartree for every frame, NaN for frames without one.
    pub fn energies(&self) -> Option<&[f64]> {
        self.molecule.as_ref()?.energies.as_deref()
    }

    /// Of the frame shown.
    pub fn energy(&self) -> Option<f64> {
        let energy = *self.energies()?.get(self.frame())?;
        energy.is_finite().then_some(energy)
    }

    /// The set of modes looked at.
    pub fn vibrations(&self) -> Option<&Vibrations> {
        let molecule = self.molecule.as_ref()?;
        match &molecule.sections[molecule.section?] {
            Section::Vibrations(vibrations) => Some(vibrations),
            Section::Frames(_) => None,
        }
    }

    /// Prefer the closest complete set when an optimization also contains
    /// thermal frequency lists without vectors.
    pub fn nearest_frequencies(&self) -> Option<usize> {
        self.sections()
            .iter()
            .enumerate()
            .filter_map(|(i, section)| {
                let Section::Vibrations(v) = section else {
                    return None;
                };
                let has_vectors = v.modes.iter().any(|m| !m.displacements.is_empty());
                Some((
                    !has_vectors,
                    v.frame
                        .map_or(usize::MAX, |frame| frame.abs_diff(self.frame())),
                    i,
                ))
            })
            .min()
            .map(|(_, _, i)| i)
    }

    pub fn mode(&self) -> Option<usize> {
        self.molecule
            .as_ref()?
            .mode
            .as_ref()
            .map(|(index, _)| *index)
    }

    /// Index in the table, including an entry from a frequency-only report.
    pub fn selected_frequency(&self) -> Option<usize> {
        self.mode().or(self.molecule.as_ref()?.frequency_only)
    }

    /// Selects a frequency and animates it when the vectors were printed.
    /// With `None` the viewer stops on the equilibrium geometry.
    pub fn set_mode(&mut self, index: Option<usize>) {
        if index == self.selected_frequency() {
            return;
        }
        let Some(vibrations) = self.vibrations() else {
            return;
        };
        let mode = match index {
            Some(index) => match vibrations.modes.get(index) {
                Some(mode) if mode.displacements.is_empty() => None,
                Some(mode) if mode.displacements.len() == vibrations.positions.len() => {
                    Some((index, mode.normalized()))
                }
                _ => return,
            },
            None => None,
        };
        // The selected section has already set the equilibrium positions.
        // A purely static selection only changes the highlighted row.
        let changed = self.mode().is_some() || mode.is_some();
        let molecule = self.molecule.as_mut().expect("has vibrations");
        molecule.frequency_only = index.filter(|_| mode.is_none());
        molecule.paused_phase = None;
        molecule.phase_offset = 0.;
        molecule.mode = mode;
        if changed {
            self.vibration_stale = true;
            self.geometry_changed();
        }
    }

    /// Whether the picture changes with time, so that it needs drawing again.
    pub fn is_animating(&self) -> bool {
        self.mode().is_some() && self.paused_phase().is_none() && self.amplitude > 0.0
    }

    /// Held phase in degrees. Changes to the period do not move a held pose.
    pub fn paused_phase(&self) -> Option<f64> {
        self.molecule.as_ref()?.paused_phase.map(|x| x * 360.)
    }

    pub fn hold_phase(&mut self, degrees: f64) {
        if degrees.is_finite()
            && let Some(m) = &mut self.molecule
            && m.mode.is_some()
        {
            m.paused_phase = Some(degrees.clamp(0., 360.) / 360.);
        }
    }

    pub fn toggle_vibration_pause(&mut self, time: f64) {
        let Some(m) = &mut self.molecule else { return };
        if m.mode.is_none() || !time.is_finite() {
            return;
        }
        let now = time / self.period.max(0.05);
        if let Some(phase) = m.paused_phase.take() {
            m.phase_offset = (phase - now).rem_euclid(1.);
        } else {
            m.paused_phase = Some((now + m.phase_offset).rem_euclid(1.));
        }
    }

    /// While playing, actions use the equilibrium geometry. An explicit pause
    /// makes the exact on-screen pose available to export, editing and xTB.
    fn snapshot_position(&self, atom: usize) -> Option<Vec3> {
        let m = self.molecule.as_ref()?;
        let mut p = Vec3::from(*m.positions.get(atom)?);
        if m.paused_phase.is_some()
            && let Some((_, mode)) = &m.mode
        {
            p += Vec3::from(*mode.get(atom)?) * self.displacement(0.);
        }
        Some(p)
    }

    fn snapshot_positions(&self) -> Vec<[f32; 3]> {
        if self.paused_phase().is_some() {
            self.displayed_positions(0.)
                .into_iter()
                .map(|p| p.to_array())
                .collect()
        } else {
            self.molecule
                .as_ref()
                .map(|m| m.positions.clone())
                .unwrap_or_default()
        }
    }

    fn vibration_extent(&self) -> f32 {
        self.amplitude + if self.show_arrows { ARROW_LENGTH } else { 0.0 }
    }

    fn displacement(&self, time: f64) -> f32 {
        if self.mode().is_none() {
            return 0.0;
        }
        let m = self.molecule.as_ref().unwrap();
        let cycles = m
            .paused_phase
            .unwrap_or_else(|| (time / self.period.max(0.05) + m.phase_offset).rem_euclid(1.));
        let phase = (std::f64::consts::TAU * cycles).sin() as f32;
        self.amplitude * phase
    }

    /// Where the atoms are drawn at `time`, in seconds, with the mode shown.
    pub fn displayed_positions(&self, time: f64) -> Vec<Vec3> {
        let Some(molecule) = &self.molecule else {
            return Vec::new();
        };
        let displacement = self.displacement(time);
        let mode = molecule.mode.as_ref().map(|(_, mode)| mode.as_slice());
        molecule
            .positions
            .iter()
            .enumerate()
            .map(|(i, &p)| {
                let offset = mode.map_or(Vec3::ZERO, |m| Vec3::from(m[i]) * displacement);
                Vec3::from(p) + offset
            })
            .collect()
    }

    /// How to draw the scene at `time`, in seconds, on `background` unless the style has its own.
    pub fn render_options(&self, time: f64, background: [u8; 3]) -> RenderOptions {
        let showing_mode = self.mode().is_some();
        RenderOptions {
            background: self.background().unwrap_or(background),
            lighting: self.appearance.lighting,
            displacement: self.displacement(time),
            arrow_length: (showing_mode && self.show_arrows).then_some(ARROW_LENGTH),
            // A bond across the cell joins an atom to a wrapped neighbour; no bond is this long.
            max_bond_length: self.cell().map(|cell| {
                let length = |v: [f32; 3]| Vec3::from(v).length();
                let shortest = cell
                    .vectors
                    .map(length)
                    .into_iter()
                    .fold(f32::INFINITY, f32::min);
                (0.5 * shortest).min(MAX_PERIODIC_BOND)
            }),
        }
    }

    pub fn style(&self) -> AtomStyle {
        self.style
    }

    /// Draws with a style, which a project remembers.
    pub fn set_style(&mut self, style: AtomStyle) {
        if style == self.style {
            return;
        }
        self.style = style;
        self.stale = Stale::Scene;
        if self.fitted.as_ref().is_some_and(|f| f.camera == self.camera) {
            self.fit_pending = true;
        }
        if let Some(project) = &mut self.project {
            project.settings.style = Some(style.label().to_owned());
            self.save_project_settings();
        }
    }

    /// Partial charges by scheme, those of a force field last.
    pub fn charge_sets(&self) -> &[ChargeSet] {
        let Some(molecule) = &self.molecule else {
            return &[];
        };
        #[cfg(all(
            feature = "calculation",
            not(any(target_arch = "wasm32", target_os = "android"))
        ))]
        if molecule
            .calculation
            .as_ref()
            .is_some_and(|c| c.final_frame != molecule.frame)
        {
            return &[];
        }
        &molecule.charges
    }

    pub fn coloring(&self) -> Coloring {
        self.coloring
    }

    pub fn set_coloring(&mut self, coloring: Coloring) {
        if coloring != self.coloring {
            self.coloring = coloring;
            self.stale = Stale::Scene;
        }
    }

    /// The charge of an atom in the set the atoms are coloured by, or else in the first set.
    pub fn charge(&self, atom: usize) -> Option<f32> {
        let sets = self.charge_sets();
        let set = match self.coloring {
            Coloring::Charge(set) => sets.get(set),
            Coloring::Element => sets.first(),
        }?;
        set.charges.get(atom).copied()
    }

    /// The excited states, as from TD-DFT.
    pub fn excitations(&self) -> Option<&Excitations> {
        self.molecule.as_ref()?.excitations.as_ref()
    }

    /// Quantities the simulation logged, as from log.lammps.
    pub fn series(&self) -> &[Series] {
        self.molecule.as_ref().map_or(&[], |m| m.series.as_slice())
    }

    /// Where the frame shown is on an axis of the series, if the trajectory says.
    pub fn frame_at(&self, axis: SeriesAxis) -> Option<f64> {
        let molecule = self.molecule.as_ref()?;
        clock_value(&molecule.clock, axis, molecule.frame)
    }

    /// The frame of `frames` nearest to `value` on an axis of the series.
    pub fn frame_near(&self, axis: SeriesAxis, value: f64, frames: &[usize]) -> Option<usize> {
        let molecule = self.molecule.as_ref()?;
        frames
            .iter()
            .filter_map(|&f| Some((f, clock_value(&molecule.clock, axis, f)?)))
            .min_by(|a, b| (a.1 - value).abs().total_cmp(&(b.1 - value).abs()))
            .map(|(f, _)| f)
    }

    /// The periodic cell of the frame shown.
    pub fn cell(&self) -> Option<Cell> {
        self.molecule.as_ref()?.cell
    }

    /// The numeric atom types with how many atoms have each and what the files say about them.
    pub fn atom_types(&self) -> Vec<(u32, usize, TypeInfo)> {
        let Some(molecule) = &self.molecule else {
            return Vec::new();
        };
        let mut counts: BTreeMap<u32, usize> = BTreeMap::new();
        for &atom_type in &molecule.topology.types {
            *counts.entry(atom_type).or_default() += 1;
        }
        counts
            .into_iter()
            .map(|(t, n)| {
                (
                    t,
                    n,
                    molecule.type_table.get(&t).cloned().unwrap_or_default(),
                )
            })
            .collect()
    }

    pub fn type_map(&self) -> Option<&TypeMap> {
        Some(&self.molecule.as_ref()?.type_map)
    }

    /// Gives every atom of a type an element. Without bonds of the file's own, bonds are found
    /// again, since they depend on the elements.
    pub fn set_type_element(&mut self, atom_type: u32, element: Element) {
        let Some(molecule) = &mut self.molecule else {
            return;
        };
        molecule.type_map.0.insert(atom_type, element);
        molecule.type_map.apply(&mut molecule.topology);
        self.stale = Stale::Scene;
        if !molecule.bonds_from_file {
            self.rebond();
        }
        if let Some(project) = &mut self.project {
            project
                .settings
                .type_map
                .insert(atom_type.to_string(), element.symbol().to_owned());
            self.save_project_settings();
        }
    }

    pub fn has_explicit_bonds(&self) -> bool {
        self.molecule
            .as_ref()
            .is_some_and(|m| m.topology.bond_orders.is_some())
    }

    /// Finds the bonds again from the covalent radii, for the geometry shown.
    pub fn rebond(&mut self) {
        if let Some(molecule) = &mut self.molecule
            && molecule.topology.bond_orders.is_none()
        {
            let bonds = self
                .appearance
                .find_bonds(&molecule.topology.elements, &molecule.positions);
            if bonds != molecule.topology.bonds {
                molecule.topology.bonds = bonds;
                self.stale = Stale::Scene;
            }
        }
    }

    pub fn auto_rebond(&self) -> bool {
        self.auto_rebond && !self.has_explicit_bonds()
    }

    pub fn set_auto_rebond(&mut self, on: bool) {
        if self.has_explicit_bonds() {
            return;
        }
        self.auto_rebond = on;
        if on {
            self.rebond();
        }
    }

    fn geometry_changed(&mut self) {
        self.stale = self.stale.max(Stale::Positions);
        #[cfg(all(
            feature = "calculation",
            not(any(target_arch = "wasm32", target_os = "android"))
        ))]
        if self.calculation().is_some() && matches!(self.coloring, Coloring::Charge(_)) {
            self.stale = Stale::Scene;
        }
        if self.auto_rebond {
            self.rebond();
        }
    }

    /// The radii of the atoms as last drawn, in angstroms.
    pub fn atom_radii(&self) -> &[f32] {
        &self.radii
    }

    pub fn atom_label_color(&self, atom: usize) -> [u8; 3] {
        let [r, g, b, _] = self.colors.get(atom).copied().unwrap_or([144, 144, 144, 255]);
        self.style.label_color([r, g, b])
    }

    /// The atom a ray hits first, by the spheres as drawn.
    pub fn pick(&self, origin: Vec3, direction: Vec3) -> Option<usize> {
        let molecule = self.molecule.as_ref()?;
        pick_atom(&molecule.positions, &self.radii, origin, direction)
    }

    /// Follow the displayed displacement, leaving measurements on the reference geometry.
    pub fn pick_at(&self, time: f64, origin: Vec3, direction: Vec3) -> Option<usize> {
        if self.mode().is_some() {
            pick_atom(&self.displayed_positions(time), &self.radii, origin, direction)
        } else {
            self.pick(origin, direction)
        }
    }

    /// Restore the viewer after another document used the same GPU renderer.
    pub fn refresh_scene(&mut self) {
        self.stale = Stale::Scene;
        self.volume_display.dirty = true;
    }

    /// Adds a clicked atom to the selection. Clicking a selected atom takes it out; a fifth
    /// atom starts a new selection.
    pub fn select_atom(&mut self, atom: usize) {
        if atom >= self.num_atoms() {
            return;
        }
        if let Some(at) = self.selection.iter().position(|&a| a == atom) {
            self.selection.remove(at);
            return;
        }
        if self.selection.len() == MAX_SELECTION {
            self.selection.clear();
        }
        self.selection.push(atom);
    }

    pub fn selection(&self) -> &[usize] {
        &self.selection
    }

    pub fn clear_selection(&mut self) {
        self.selection.clear();
    }

    /// Keeps the distance, angle or dihedral of the selection on screen, and clears it.
    pub fn keep_selection(&mut self) {
        if (2..=MAX_SELECTION).contains(&self.selection.len()) {
            self.measurements.push(std::mem::take(&mut self.selection));
        }
    }

    /// What the selection measures: "C3 1.234 -0.500 2.000 Å" for one atom, as
    /// [`Self::measurement_label`] for more.
    pub fn selection_label(&self) -> Option<String> {
        match *self.selection.as_slice() {
            [atom] => {
                let [x, y, z] = self.snapshot_position(atom)?.to_array();
                Some(format!(
                    "{}  x {x:.4}  y {y:.4}  z {z:.4} Å",
                    self.atom_name(atom)
                ))
            }
            [] => None,
            ref atoms => self.measurement_label(atoms),
        }
    }

    /// "C3": the element and the number of the atom, from one.
    pub fn atom_name(&self, atom: usize) -> String {
        let symbol = self.elements().get(atom).map_or("X", |e| e.symbol());
        format!("{symbol}{}", atom + 1)
    }

    pub fn measurements(&self) -> &[Vec<usize>] {
        &self.measurements
    }

    pub fn remove_measurement(&mut self, index: usize) {
        if index < self.measurements.len() {
            self.measurements.remove(index);
        }
    }

    pub fn clear_measurements(&mut self) {
        self.measurements.clear();
        self.selection.clear();
    }

    /// A distance in angstroms, an angle or a dihedral in degrees, for the geometry shown.
    pub fn measure(&self, atoms: &[usize]) -> Option<f32> {
        let points: Option<Vec<Vec3>> = atoms.iter().map(|&i| self.snapshot_position(i)).collect();
        measure(&points?)
    }

    /// The value of a measurement with its unit, as "0.958 Å" or "104.5°".
    pub fn measurement_value(&self, atoms: &[usize]) -> Option<String> {
        let value = self.measure(atoms)?;
        Some(if atoms.len() == 2 {
            format!("{value:.3} Å")
        } else {
            format!("{value:.1}°")
        })
    }

    /// The text of a measurement, as "O1–H2 0.958 Å".
    pub fn measurement_label(&self, atoms: &[usize]) -> Option<String> {
        let value = self.measurement_value(atoms)?;
        let names: Vec<String> = atoms.iter().map(|&i| self.atom_name(i)).collect();
        Some(format!("{} {value}", names.join("–")))
    }

    /// Frames the whole molecule at the next `sync`.
    pub fn reset_view(&mut self) {
        self.fit_pending = true;
    }

    /// Brings the renderer and the camera up to date; `aspect` is that of the viewport.
    pub fn sync(
        &mut self,
        renderer: &mut SceneRenderer,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        aspect: f32,
    ) {
        let surface_changed = self.volume_display.dirty;
        self.sync_surface(renderer, device);
        self.update_camera(aspect);
        let new_scene = self.stale == Stale::Scene;
        match (self.stale, &self.molecule) {
            (Stale::Scene, Some(molecule)) => {
                let charges = match self.coloring {
                    Coloring::Charge(set) => {
                        self.charge_sets().get(set).map(|s| s.charges.as_slice())
                    }
                    Coloring::Element => None,
                };
                let (radii, colors) = self.styled_atoms(&molecule.topology, charges);
                let (bonds, bond_radii) =
                    self.styled_bonds(&molecule.topology, &molecule.positions);
                let radius = self.style.bond_radius() * self.appearance.bond_scale;
                renderer.set_scene(
                    device,
                    SceneData {
                        positions: &molecule.positions,
                        radii: &radii,
                        colors: &colors,
                        bonds: &bonds,
                        bond_radius: radius,
                        bond_color: self.bond_color(),
                        bond_radii: &bond_radii,
                    },
                );
                self.radii = radii;
                self.colors = colors;
            }
            (Stale::Positions, Some(molecule)) => {
                renderer.update_positions(queue, &molecule.positions);
            }
            (Stale::Scene, None) => renderer.set_scene(device, SceneData::default()),
            _ => {}
        }
        if let Some(molecule) = &self.molecule
            && (surface_changed || self.stale != Stale::Nothing || molecule.mode.is_some())
        {
            let followed_fit = self.fitted.as_ref().is_some_and(|f| f.camera == self.camera);
            let mut radii = self.radii.clone();
            if let Some((_, mode)) = &molecule.mode {
                let extent = self.vibration_extent();
                for (radius, displacement) in radii.iter_mut().zip(mode) {
                    *radius += Vec3::from(*displacement).length() * extent;
                }
            }
            if self.surface_bounds.is_empty() {
                self.camera.update_atom_bounds(&molecule.positions, &radii);
            } else {
                let mut points = molecule.positions.clone();
                points.extend(&self.surface_bounds);
                radii.resize(points.len(), 0.);
                self.camera.update_atom_bounds(&points, &radii);
            }
            if followed_fit && let Some(fitted) = &mut self.fitted {
                fitted.camera = self.camera.clone();
            }
        }
        // A new scene has no mode on the GPU.
        if let (true, Some(molecule)) = (new_scene || self.vibration_stale, &self.molecule) {
            let mut visible_mode = Vec::new();
            let vibration = molecule.mode.as_ref().map(|(_, mode)| VibrationData {
                positions: &molecule.positions,
                mode: if self.appearance.hidden_elements.is_empty() {
                    mode
                } else {
                    visible_mode.extend(
                        mode.iter()
                            .zip(&self.radii)
                            .map(|(&m, &r)| if r > 0. { m } else { [0.; 3] }),
                    );
                    &visible_mode
                },
            });
            renderer.set_vibration(device, vibration);
        }
        self.stale = Stale::Nothing;
        self.vibration_stale = false;
    }
}

impl Viewer {
    /// Fits the view when asked to, and again when the viewport changes shape (a phone turned, a
    /// window resized) as long as the user has not moved the camera since.
    fn update_camera(&mut self, aspect: f32) {
        let vibration = self.mode().map(|mode| (mode, self.vibration_extent()));
        let reshaped = self.fitted.as_ref().is_some_and(|fitted| {
            fitted.camera == self.camera
                && (fitted.aspect != aspect || fitted.vibration != vibration)
        });
        if let (true, Some(molecule)) = (self.fit_pending || reshaped, &self.molecule) {
            let center = if molecule.positions.is_empty() && !self.surface_bounds.is_empty() {
                (Vec3::from(self.surface_bounds[0]) + Vec3::from(self.surface_bounds[7])) * 0.5
            } else {
                center_of_mass(&molecule.positions, &molecule.topology)
            };
            let (mut radii, _) = self.styled_atoms(&molecule.topology, None);
            // Reserve the animation's full swing when fitting a selected normal mode.
            if let Some((_, mode)) = &molecule.mode {
                for (radius, displacement) in radii.iter_mut().zip(mode) {
                    *radius += Vec3::from(*displacement).length() * self.vibration_extent();
                }
            }
            if self.surface_bounds.is_empty() {
                self.camera
                    .fit_atoms(center, &molecule.positions, &radii, aspect);
            } else {
                let mut points = molecule.positions.clone();
                points.extend(&self.surface_bounds);
                radii.resize(points.len(), 0.);
                self.camera.fit_atoms(center, &points, &radii, aspect);
            }
            // Leave room for labels and a visible border around the fitted spheres.
            self.camera.distance *= 1.08;
            self.fit_pending = false;
            self.fitted = Some(Fitted {
                camera: self.camera.clone(),
                aspect,
                vibration,
            });
        }
    }
}

fn pick_atom<P: Copy + Into<Vec3>>(
    positions: &[P],
    radii: &[f32],
    origin: Vec3,
    direction: Vec3,
) -> Option<usize> {
    let direction = direction.try_normalize()?;
    positions
        .iter()
        .enumerate()
        .filter_map(|(i, &p)| {
            let radius = radii.get(i).copied().unwrap_or(0.3);
            if radius <= 0. {
                return None;
            }
            let to = p.into() - origin;
            let along = to.dot(direction);
            let miss2 = to.cross(direction).length_squared();
            // The picking margin on a thin stick must never hide an actual sphere behind it.
            let margin = miss2 > radius * radius;
            let effective = if margin { 0.25 } else { radius };
            if miss2 > effective * effective {
                return None;
            }
            let half = (effective * effective - miss2).sqrt();
            (along + half >= 0.0).then_some((margin, (along - half).max(0.0), i))
        })
        .min_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)))
        .map(|(_, _, i)| i)
}

/// The distance of two points, the angle at the middle of three, or the dihedral of four.
fn measure(points: &[Vec3]) -> Option<f32> {
    match *points {
        [a, b] => Some(a.distance(b)),
        [a, b, c] => Some((a - b).angle_between(c - b).to_degrees()),
        [a, b, c, d] => {
            let (b1, b2, b3) = (b - a, c - b, d - c);
            let (n1, n2) = (b1.cross(b2), b2.cross(b3));
            let m = n1.cross(b2.normalize());
            Some(m.dot(n2).atan2(n1.dot(n2)).to_degrees())
        }
        _ => None,
    }
}

/// The step or time of a frame.
fn clock_value(clock: &FrameClock, axis: SeriesAxis, frame: usize) -> Option<f64> {
    match axis {
        SeriesAxis::Step => clock.steps.as_ref()?.get(frame).map(|&s| s as f64),
        SeriesAxis::Time => clock.times.as_ref()?.get(frame).copied(),
    }
}

/// The section of frames that has `frame`, preferring an optimization to the summary of a scan.
fn frames_section_of(sections: &[Section], frame: usize) -> Option<usize> {
    let has = |kind_ok: fn(FrameSetKind) -> bool| {
        sections.iter().position(|section| match section {
            Section::Frames(set) => kind_ok(set.kind) && set.frames.contains(&frame),
            Section::Vibrations(_) => false,
        })
    };
    has(|kind| kind != FrameSetKind::Scan).or_else(|| has(|_| true))
}

/// The radius of an atom with a type but no element, as that of carbon.
fn untyped_radius(style: AtomStyle) -> f32 {
    style.atom_radius(Element(6))
}

/// From red for the most negative charge through white to blue for the most positive.
fn charge_color(charge: f32, scale: f32) -> [u8; 3] {
    let t = (charge / scale).clamp(-1.0, 1.0);
    let toward = if t < 0.0 {
        [215.0, 48.0, 39.0]
    } else {
        [49.0, 90.0, 210.0]
    };
    let white = 245.0;
    toward.map(|c: f32| (white + (c - white) * t.abs()).round() as u8)
}

fn topology_charges(sets: Vec<ChargeSet>, topology: &Topology) -> Vec<ChargeSet> {
    let mut sets = charge_sets(sets, &topology.charges);
    if topology.formal_charges.iter().any(|&q| q != 0) {
        sets.push(ChargeSet {
            scheme: "Formal".to_owned(),
            frame: None,
            charges: topology.formal_charges.iter().map(|&q| q as f32).collect(),
        });
    }
    sets
}

/// The charge sets of a file, with those of the topology, as from a force field, last.
fn charge_sets(mut sets: Vec<ChargeSet>, topology: &[f32]) -> Vec<ChargeSet> {
    if !topology.is_empty() {
        sets.push(ChargeSet {
            scheme: "Force field".to_owned(),
            frame: None,
            charges: topology.to_vec(),
        });
    }
    sets
}

/// Bonds in the GaussView style: thin, dark grey and the same for all, as there.
const GAUSSVIEW_BOND: [u8; 4] = [110, 110, 110, 255];

/// How much thicker than single a bond is in the GaussView style: it shows the order by
/// thickness alone.
fn gaussview_thickness(order: molviz_core::BondOrder) -> f32 {
    match order {
        molviz_core::BondOrder::Single | molviz_core::BondOrder::Amide => 1.0,
        molviz_core::BondOrder::Aromatic => 1.3,
        molviz_core::BondOrder::Double => 1.6,
        molviz_core::BondOrder::Triple => 2.1,
    }
}

/// GaussView's colours where they differ from the usual ones: dark grey carbon, light grey
/// hydrogen that shows on white, pure red and blue.
fn gaussview_color(element: Element) -> [u8; 3] {
    match element.0 {
        1 => [225, 225, 225],
        6 => [100, 100, 100],
        7 => [30, 40, 255],
        8 => [255, 10, 10],
        9 | 17 => [40, 220, 40],
        16 => [255, 230, 30],
        _ => element.color(),
    }
}

/// Mass-weighted pivot using elemental weights; centroid if all elements are unknown.
fn center_of_mass(positions: &[[f32; 3]], topology: &Topology) -> Vec3 {
    mass_center(positions, &topology.elements)
}

fn mass_center(positions: &[[f32; 3]], elements: &[Element]) -> Vec3 {
    let mut weighted = glam::DVec3::ZERO;
    let mut total = 0.0_f64;
    let mut centroid = glam::DVec3::ZERO;
    let mut count = 0;
    for (i, &position) in positions.iter().enumerate() {
        let position = Vec3::from(position).as_dvec3();
        if !position.is_finite() {
            continue;
        }
        let mass = elements.get(i).map_or(0.0, |e| e.mass()) as f64;
        weighted += position * mass;
        total += mass;
        centroid += position;
        count += 1;
    }
    if total > 0.0 {
        (weighted / total).as_vec3()
    } else if count > 0 {
        (centroid / count as f64).as_vec3()
    } else {
        Vec3::ZERO
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use molviz_core::Mode;

    const TWO_FRAMES: &str = "2\nfirst\nC 0 0 0\nO 1.2 0 0\n2\nsecond\nC 0 0 0\nO 1.3 0 0\n";

    fn viewer(text: &'static str) -> Viewer {
        let mut viewer = Viewer::new();
        viewer.open("test", Box::new(Cursor::new(text.as_bytes())));
        viewer
    }

    #[test]
    fn opens_the_demo() {
        let mut viewer = Viewer::new();
        viewer.open_demo();
        assert_eq!(viewer.error, None);
        assert_eq!(viewer.num_atoms(), 12);
        assert_eq!(viewer.num_bonds(), 12);
        assert!(viewer.sections().is_empty());
    }

    #[test]
    fn a_bad_file_keeps_the_current_molecule() {
        let mut viewer = viewer(TWO_FRAMES);
        viewer.open("bad", Box::new(Cursor::new(&b"not a molecule"[..])));
        assert_eq!(viewer.name(), Some("test"));
        assert!(viewer.error.as_ref().unwrap().starts_with("bad: "));
    }

    #[test]
    fn a_missing_file_is_an_error_not_a_panic() {
        let mut viewer = Viewer::new();
        viewer.open_path(Path::new("no/such/file.xyz"));
        assert_eq!(viewer.num_atoms(), 0);
        assert!(viewer.error.is_some());
    }

    #[test]
    fn frame_change_marks_only_positions_stale() {
        let mut viewer = viewer(TWO_FRAMES);
        viewer.stale = Stale::Nothing;
        viewer.set_frame(1);
        assert_eq!(viewer.frame(), 1);
        assert_eq!(viewer.comment(), Some("second"));
        assert!(viewer.stale == Stale::Positions);
    }

    #[test]
    fn frame_change_does_not_downgrade_a_pending_scene() {
        let mut viewer = viewer(TWO_FRAMES);
        viewer.set_frame(1);
        assert!(viewer.stale == Stale::Scene);
    }

    #[test]
    fn out_of_range_frame_is_an_error() {
        let mut viewer = viewer(TWO_FRAMES);
        viewer.set_frame(5);
        assert_eq!(viewer.frame(), 0);
        assert!(viewer.error.is_some());
    }

    #[test]
    fn spacefill_has_no_bonds_and_larger_atoms() {
        let topology = Topology::new(vec![Element(6), Element(1)], vec![[0, 1]]);
        let mut v = Viewer::new();
        let (ball, _) = v.styled_atoms(&topology, None);
        assert_eq!(&*v.styled_bonds(&topology, &[[0.; 3]; 2]).0, &[[0, 1]]);
        v.set_style(AtomStyle::Spacefill);
        let (fill, _) = v.styled_atoms(&topology, None);
        assert!(v.styled_bonds(&topology, &[[0.; 3]; 2]).0.is_empty());
        assert!(fill[0] > ball[0]);
        assert!(ball[1] > BOND_RADIUS);
    }

    #[test]
    fn gaussview_is_on_white() {
        let mut viewer = Viewer::new();
        assert_eq!(viewer.render_options(0.0, [1, 2, 3]).background, [1, 2, 3]);
        viewer.set_style(AtomStyle::GaussView);
        assert_eq!(viewer.render_options(0.0, [1, 2, 3]).background, [255; 3]);
    }

    #[test]
    fn energies_of_the_frames() {
        let text = "1\n energy: -1.5\nH 0 0 0\n1\n energy: -1.25\nH 0 0 0.1\n";
        let mut viewer = viewer(Box::leak(text.to_owned().into_boxed_str()));
        assert_eq!(viewer.energies(), Some(&[-1.5, -1.25][..]));
        assert_eq!(viewer.energy(), Some(-1.5));
        viewer.set_frame(1);
        assert_eq!(viewer.energy(), Some(-1.25));
    }

    /// An optimization of three frames with modes after its first and its last frame.
    fn with_sections() -> Viewer {
        let mut viewer =
            viewer("2\n\nC 0 0 0\nO 1.4 0 0\n2\n\nC 0 0 0\nO 1.3 0 0\n2\n\nC 0 0 0\nO 1.2 0 0\n");
        let modes = |frame: usize, x: f32| {
            Section::Vibrations(Vibrations {
                positions: vec![[0.0; 3], [x, 0.0, 0.0]],
                frame: Some(frame),
                modes: vec![Mode {
                    frequency: 2100.0,
                    ir_intensity: None,
                    raman_activity: None,
                    displacements: vec![[0.5, 0.0, 0.0], [-0.25, 0.0, 0.0]],
                }],
            })
        };
        let molecule = viewer.molecule.as_mut().unwrap();
        molecule.sections = vec![
            Section::Frames(FrameSet {
                kind: FrameSetKind::Optimization,
                frames: vec![0, 1, 2],
            }),
            modes(0, 1.4),
            modes(2, 1.2),
        ];
        viewer
    }

    #[test]
    fn frequency_first_document_uses_the_linked_geometry_and_frame_metadata() {
        let mut result = molviz_io::open(Box::new(Cursor::new(TWO_FRAMES.as_bytes()))).unwrap();
        let spectrum = |frame, distance| {
            Section::Vibrations(Vibrations {
                frame: Some(frame),
                positions: vec![[0.; 3], [distance, 0., 0.]],
                modes: vec![Mode {
                    frequency: 2100.,
                    displacements: vec![[1., 0., 0.], [-1., 0., 0.]],
                    ..Default::default()
                }],
            })
        };
        result.sections = vec![spectrum(1, 1.30001), spectrum(0, 1.2)];
        let mut viewer = Viewer::new();
        viewer.show("compound", Ok(result));
        viewer.set_mode(Some(0));
        let first = viewer.export_structure().unwrap();
        assert_eq!(first.frame, 1);
        assert_eq!(first.comment, "second");
        assert_eq!(first.positions[1][0], 1.30001);
        viewer.set_section(1);
        let second = viewer.export_structure().unwrap();
        assert_eq!(second.frame, 0);
        assert_eq!(second.comment, "first");
        assert_eq!(second.positions[1][0], 1.2);
    }

    #[cfg(feature = "orca")]
    #[test]
    fn returning_to_the_only_frame_keeps_a_standalone_hessian_accessible() {
        let mut v = viewer(include_str!("../../io/tests/data/hydrogen.orca.hess"));
        v.set_mode(Some(0));
        assert!(v.is_animating());
        v.set_frame(0);
        assert!(!v.is_animating());
        assert!(v.vibrations().is_some());
        v.set_mode(Some(0));
        assert!(v.is_animating());
    }

    #[test]
    fn a_set_of_modes_moves_to_its_frame() {
        let mut viewer = with_sections();
        viewer.set_section(2);
        assert_eq!(viewer.frame(), 2);
        assert_eq!(viewer.frames_in_view().unwrap().frames, [0, 1, 2]);
        viewer.set_mode(Some(0));
        assert_eq!(viewer.mode(), Some(0));
        let molecule = viewer.molecule.as_ref().unwrap();
        assert_eq!(molecule.positions[1], [1.2, 0.0, 0.0]);
        assert_eq!(molecule.mode.as_ref().unwrap().1[0], [1.0, 0.0, 0.0]);
        assert!(viewer.is_animating());

        viewer.set_section(1);
        assert_eq!((viewer.frame(), viewer.mode()), (0, None));
        assert_eq!(
            viewer.molecule.as_ref().unwrap().positions[1],
            [1.4, 0.0, 0.0]
        );
    }

    #[test]
    fn a_frequency_without_vectors_can_be_selected_without_animating() {
        let mut v = with_sections();
        let Section::Vibrations(set) = &mut v.molecule.as_mut().unwrap().sections[2] else {
            panic!()
        };
        let mut thermal = set.modes[0].clone();
        thermal.displacements.clear();
        set.modes.push(thermal);
        let last = set.modes.len() - 1;
        v.set_section(2);
        v.set_mode(Some(0));
        assert!(v.is_animating());
        v.set_mode(Some(last));
        assert_eq!(v.selected_frequency(), Some(last));
        assert_eq!(v.mode(), None);
        assert!(!v.is_animating());
        assert_eq!(v.displayed_positions(0.), v.displayed_positions(0.35));
        v.set_section(1);
        assert_eq!(v.selected_frequency(), None);
    }

    #[test]
    fn a_frame_ends_the_mode_and_goes_back_to_the_frames() {
        let mut viewer = with_sections();
        viewer.set_section(2);
        viewer.set_mode(Some(0));
        viewer.set_frame(1);
        assert_eq!(viewer.mode(), None);
        assert_eq!(viewer.section(), Some(0));
        assert_eq!(
            viewer.molecule.as_ref().unwrap().positions[1],
            [1.3, 0.0, 0.0]
        );
        viewer.set_mode(Some(0));
        assert_eq!(viewer.mode(), None, "no modes in an optimization");
    }

    #[test]
    fn holding_a_mode_exports_and_measures_the_displayed_pose_then_resumes_in_phase() {
        let mut viewer = with_sections();
        viewer.set_section(2);
        viewer.set_mode(Some(0));
        let time = DEFAULT_PERIOD / 4.;
        let shown = viewer.displayed_positions(time);
        assert_ne!(
            viewer.export_structure().unwrap().positions[0],
            shown[0].to_array()
        );
        viewer.toggle_vibration_pause(time);
        assert!(!viewer.is_animating());
        assert_eq!(viewer.displayed_positions(time + 0.64), shown);
        assert_eq!(
            viewer.export_structure().unwrap().positions[0],
            shown[0].to_array()
        );
        assert_eq!(viewer.measure(&[0, 1]), Some(shown[0].distance(shown[1])));
        #[cfg(feature = "editor")]
        assert_eq!(StructureEditor::new(Some(&viewer)).position(0), shown[0]);
        viewer.hold_phase(270.);
        viewer.period = 2.;
        let held = viewer.displayed_positions(55.);
        assert!(held[0].x < 0.);
        viewer.toggle_vibration_pause(55.);
        assert_eq!(viewer.displayed_positions(55.), held);
        assert!(viewer.is_animating());
        viewer.hold_phase(90.);
        viewer.set_mode(None);
        assert_eq!(viewer.paused_phase(), None);
        assert_eq!(viewer.export_structure().unwrap().positions[0], [0.; 3]);
    }

    #[test]
    fn the_mode_swings_in_time() {
        let mut viewer = with_sections();
        viewer.set_section(2);
        let still = viewer.render_options(0.3, [0; 3]);
        assert_eq!((still.displacement, still.arrow_length), (0.0, None));
        viewer.set_mode(Some(0));
        let quarter = viewer.render_options(DEFAULT_PERIOD / 4.0, [0; 3]);
        assert!((quarter.displacement - DEFAULT_AMPLITUDE).abs() < 1e-6);
        assert_eq!(quarter.arrow_length, None, "vectors are off at first");
        viewer.show_arrows = true;
        assert_eq!(
            viewer.render_options(0.0, [0; 3]).arrow_length,
            Some(ARROW_LENGTH)
        );
        viewer.period = 2.0 * DEFAULT_PERIOD;
        let slower = viewer.render_options(DEFAULT_PERIOD / 4.0, [0; 3]);
        assert!(slower.displacement < quarter.displacement);
        // Labels follow: the first atom moves along x by the whole amplitude at a quarter period.
        let moved = viewer.displayed_positions(viewer.period / 4.0);
        assert!((moved[0].x - DEFAULT_AMPLITUDE).abs() < 1e-5);
    }

    #[test]
    fn rebond_follows_the_geometry() {
        let mut viewer = viewer("2\n\nH 0 0 0\nH 3 0 0\n2\n\nH 0 0 0\nH 0.75 0 0\n");
        assert_eq!(viewer.num_bonds(), 0);
        viewer.set_frame(1);
        assert_eq!(viewer.num_bonds(), 0);
        viewer.rebond();
        assert_eq!(viewer.num_bonds(), 1);
        viewer.set_auto_rebond(true);
        viewer.set_frame(0);
        assert_eq!(viewer.num_bonds(), 0);
    }

    #[cfg(feature = "lammps")]
    #[test]
    fn types_get_elements_and_bonds_follow() {
        let dump = "ITEM: TIMESTEP\n0\nITEM: NUMBER OF ATOMS\n2\nITEM: BOX BOUNDS pp pp pp\n0 9\n0 9\n0 9\n\
                    ITEM: ATOMS id type x y z\n1 1 0 0 0\n2 2 1.1 0 0\nITEM: TIMESTEP\n100\n\
                    ITEM: NUMBER OF ATOMS\n2\nITEM: BOX BOUNDS pp pp pp\n0 9\n0 9\n0 9\n\
                    ITEM: ATOMS id type x y z\n1 1 0 0 0\n2 2 1.2 0 0\n";
        let mut viewer = viewer(Box::leak(dump.to_owned().into_boxed_str()));
        assert_eq!(viewer.elements(), [Element::UNKNOWN; 2]);
        assert_eq!(viewer.num_bonds(), 0);
        assert_eq!(viewer.atom_types().len(), 2);
        assert_eq!(viewer.cell().unwrap().vectors[0][0], 9.0);
        viewer.set_type_element(1, Element(6));
        viewer.set_type_element(2, Element(8));
        assert_eq!(viewer.elements(), [Element(6), Element(8)]);
        assert_eq!(viewer.num_bonds(), 1);
        assert_eq!(viewer.frame_at(SeriesAxis::Step), Some(0.0));
        assert_eq!(viewer.frame_near(SeriesAxis::Step, 80.0, &[0, 1]), Some(1));
        assert_eq!(viewer.frame_at(SeriesAxis::Time), None);
    }

    #[cfg(feature = "lammps")]
    #[test]
    fn a_project_remembers_its_data_set_and_types() {
        let root = std::env::temp_dir().join(format!("molviz-project-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let folder = root.join("run");
        std::fs::create_dir_all(folder.join("md")).unwrap();
        std::fs::write(
            folder.join("water.xyz"),
            "3\n\nO 0 0 0\nH 0.76 0 0.6\nH -0.76 0 0.6\n",
        )
        .unwrap();
        std::fs::write(
            folder.join("md/run.lammpstrj"),
            "ITEM: TIMESTEP\n0\nITEM: NUMBER OF ATOMS\n2\nITEM: BOX BOUNDS pp pp pp\n0 9\n0 9\n0 9\n\
             ITEM: ATOMS id type x y z\n1 1 0 0 0\n2 2 1.1 0 0\n",
        )
        .unwrap();
        let open = || {
            let mut viewer = Viewer::new();
            viewer.use_storage(root.join("app"));
            viewer.open_local(&folder);
            viewer
        };

        let mut viewer = open();
        assert_eq!(viewer.error, None);
        let project = viewer.project().unwrap();
        assert_eq!(project.datasets.len(), 2);
        assert!(
            viewer.name().is_none(),
            "two data sets: none is opened by itself"
        );
        viewer.open_project_file("md/run.lammpstrj");
        viewer.set_type_element(1, Element(6));
        viewer.set_type_element(2, Element(8));
        viewer.set_style(AtomStyle::Sticks);
        assert_eq!(viewer.recent_projects().len(), 1);

        // A new run: the same data set, elements and style.
        let viewer = open();
        assert_eq!(viewer.name(), Some("run.lammpstrj"));
        assert_eq!(viewer.elements(), [Element(6), Element(8)]);
        assert_eq!(viewer.num_bonds(), 1);
        assert_eq!(viewer.style(), AtomStyle::Sticks);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[cfg(feature = "lammps")]
    #[test]
    fn type_presets() {
        let root = std::env::temp_dir().join(format!("molviz-presets-{}", std::process::id()));
        let dump = "ITEM: TIMESTEP\n0\nITEM: NUMBER OF ATOMS\n2\nITEM: BOX BOUNDS pp pp pp\n0 9\n0 9\n0 9\n\
                    ITEM: ATOMS id type x y z\n1 1 0 0 0\n2 2 1.1 0 0\n";
        let mut viewer = viewer(Box::leak(dump.to_owned().into_boxed_str()));
        viewer.use_storage(&root);
        viewer.set_type_element(1, Element(1));
        viewer.set_type_element(2, Element(8));
        viewer.save_type_preset("water ");
        assert_eq!(viewer.type_presets(), ["water"]);
        viewer.set_type_element(1, Element(6));
        viewer.apply_type_preset("water");
        assert_eq!(viewer.elements(), [Element(1), Element(8)]);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn measurements_of_water() {
        let mut viewer = viewer("3\n\nO 0 0 0\nH 0.96 0 0\nH -0.24 0.93 0\n");
        assert!((viewer.measure(&[0, 1]).unwrap() - 0.96).abs() < 1e-5);
        let angle = viewer.measure(&[1, 0, 2]).unwrap();
        assert!((angle - 104.47).abs() < 0.1, "{angle}");
        viewer.select_atom(0);
        assert_eq!(
            viewer.selection_label().unwrap(),
            "O1  x 0.0000  y 0.0000  z 0.0000 Å"
        );
        viewer.select_atom(0);
        assert!(viewer.selection().is_empty(), "a second click deselects");
        viewer.select_atom(0);
        viewer.select_atom(2);
        assert_eq!(viewer.selection_label().unwrap(), "O1–H3 0.960 Å");
        viewer.select_atom(1);
        assert_eq!(viewer.selection_label().unwrap(), "O1–H3–H2 37.8°");
        viewer.keep_selection();
        assert!(viewer.selection().is_empty());
        viewer.select_atom(0);
        viewer.select_atom(2);
        viewer.keep_selection();
        assert_eq!(viewer.measurements()[1], [0, 2]);
        viewer.remove_measurement(0);
        assert_eq!(viewer.measurements(), [vec![0, 2]]);
    }

    #[test]
    fn a_fifth_atom_starts_a_new_selection() {
        let mut viewer = viewer(
            "5

C 0 0 0
C 1.5 0 0
C 2 1.4 0
C 3.5 1.4 0
C 4 2.8 0
",
        );
        for atom in 0..5 {
            viewer.select_atom(atom);
        }
        assert_eq!(viewer.selection(), [4]);
        viewer.select_atom(9);
        assert_eq!(viewer.selection(), [4], "no such atom");
    }

    #[test]
    fn dihedrals_have_a_sign() {
        let cis = [Vec3::X, Vec3::ZERO, Vec3::Z, Vec3::Z + Vec3::X];
        assert!(measure(&cis).unwrap().abs() < 1e-3);
        let trans = [Vec3::X, Vec3::ZERO, Vec3::Z, Vec3::Z - Vec3::X];
        assert!((measure(&trans).unwrap().abs() - 180.0).abs() < 1e-3);
        let plus = measure(&[Vec3::X, Vec3::ZERO, Vec3::Z, Vec3::Z + Vec3::Y]).unwrap();
        let minus = measure(&[Vec3::X, Vec3::ZERO, Vec3::Z, Vec3::Z - Vec3::Y]).unwrap();
        assert!((plus.abs() - 90.0).abs() < 1e-3 && plus == -minus);
    }

    #[test]
    fn picking_the_nearest_atom_along_the_ray() {
        let viewer = viewer("2\n\nC 0 0 0\nO 0 0 3\n");
        let from_front = viewer.pick(Vec3::new(0.0, 0.0, 10.0), -Vec3::Z);
        assert_eq!(from_front, Some(1));
        assert_eq!(viewer.pick(Vec3::new(5.0, 0.0, 10.0), -Vec3::Z), None);
    }

    #[test]
    fn a_thin_atoms_hit_margin_does_not_cover_a_visible_sphere() {
        let ray = Vec3::new(0.0, 0.0, 5.0);
        let atoms = [Vec3::new(0.19, 0., 2.), Vec3::ZERO];
        assert_eq!(pick_atom(&atoms, &[0.1, 0.6], ray, -Vec3::Z), Some(1));
        assert_eq!(pick_atom(&atoms, &[0.4, 0.6], ray, -Vec3::Z), Some(0));
        assert_eq!(pick_atom(&atoms[..1], &[0.1], ray, -Vec3::Z), Some(0));
    }

    #[test]
    fn a_fitted_view_tracks_the_mode_and_vectors_until_the_camera_moves() {
        let mut v = with_sections();
        v.set_section(2);
        v.set_mode(Some(0));
        v.amplitude = 0.8;
        v.update_camera(1.);
        let initial = v.camera.distance;
        v.show_arrows = true;
        v.update_camera(1.);
        assert!(v.camera.distance > initial);
        v.camera.zoom(1.3);
        let manual = v.camera.distance;
        v.show_arrows = false;
        v.update_camera(1.);
        assert_eq!(v.camera.distance, manual);
        let time = v.period / 4.;
        let ray = v.displayed_positions(time)[0] + Vec3::Z * 5.;
        assert_eq!(v.pick_at(time, ray, -Vec3::Z), Some(0));
    }

    #[test]
    fn colouring_by_charge() {
        assert_eq!(charge_color(0.0, 1.0), [245, 245, 245]);
        assert_eq!(charge_color(-1.0, 1.0), [215, 48, 39]);
        assert_eq!(charge_color(5.0, 1.0), [49, 90, 210]);
        let sets = charge_sets(Vec::new(), &[0.4, -0.4]);
        assert_eq!(sets[0].scheme, "Force field");
    }

    #[test]
    fn labels() {
        assert_eq!(
            Labels::Elements.text(0, Element(6), None).as_deref(),
            Some("C")
        );
        assert_eq!(
            Labels::Numbers.text(4, Element(6), None).as_deref(),
            Some("5")
        );
        assert_eq!(
            Labels::Both.text(4, Element(8), None).as_deref(),
            Some("O5")
        );
        assert_eq!(Labels::None.text(0, Element(6), None), None);
        assert_eq!(
            Labels::Charges.text(0, Element(8), Some(-0.345)).as_deref(),
            Some("-0.34")
        );
        assert_eq!(Labels::Charges.text(0, Element(8), None), None);
    }

    #[test]
    fn the_view_fits_again_when_the_viewport_turns_unless_moved() {
        let mut viewer = viewer(TWO_FRAMES);
        viewer.update_camera(2.0);
        let wide = viewer.camera.distance;
        viewer.update_camera(0.5);
        assert!(viewer.camera.distance > wide);

        viewer.camera.rotate(0.3, 0.0);
        let moved = viewer.camera.clone();
        viewer.update_camera(2.0);
        assert_eq!(viewer.camera, moved);
    }

    #[test]
    fn fit_pivots_at_the_center_of_mass_after_panning_and_rotation() {
        let mut viewer = viewer("2\n\nH 10 2 3\nO 12 2 3\n");
        viewer.camera.pan(80.0, 50.0, 600.0);
        viewer.camera.rotate(0.4, -0.3);
        viewer.update_camera(1.5);
        let expected_x = 10.0 + 2.0 * Element(8).mass() / (Element(1).mass() + Element(8).mass());
        assert!((viewer.camera.target.x - expected_x).abs() < 1e-5);
        assert!((viewer.camera.target.y - 2.0).abs() < 1e-5);
        assert!(viewer.camera.to_screen(viewer.camera.target, 1.5).length() < 1e-5);
        let target = viewer.camera.target;
        viewer.camera.rotate(0.7, 0.2);
        assert_eq!(viewer.camera.target, target);
    }

    #[test]
    fn unknown_elements_use_a_finite_centroid() {
        assert_eq!(center_of_mass(&[], &Topology::default()), Vec3::ZERO);
        let topology = Topology::new(vec![Element::UNKNOWN; 2], vec![]);
        assert_eq!(center_of_mass(&[[1.0; 3], [3.0; 3]], &topology), Vec3::splat(2.0));
    }

    #[test]
    fn standard_styles_choose_readable_atom_ink() {
        for style in AtomStyle::ALL {
            assert_eq!(style.label_color([100; 3]), [255; 3]);
            assert_eq!(style.label_color([225; 3]), [0; 3]);
            assert_eq!(style.label_color([87, 89, 97]), [255; 3]);
        }
    }
}
