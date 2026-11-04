//! Application state. Ties the parsers to the renderer and does not know which UI calls it.

use std::collections::BTreeMap;
use std::io::Cursor;
use std::path::Path;

use glam::Vec3;
use molviz_core::{
    CalcResult, Cell, Element, FrameClock, FrameSet, FrameSetKind, Section, Series, SeriesAxis,
    Topology, TrajectorySource, TypeInfo, TypeMap, Vibrations, detect_bonds,
};
use molviz_render::{OrbitCamera, RenderOptions, SceneData, SceneRenderer, VibrationData};
use molviz_vfs::{LocalDir, ReadSeek};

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
/// Of the arrow of the atom that moves most, in angstroms.
const ARROW_LENGTH: f32 = 1.4;
pub const DEFAULT_AMPLITUDE: f32 = 0.35;
/// One period of the vibration on screen, in seconds; real ones are femtoseconds.
pub const DEFAULT_PERIOD: f64 = 1.2;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AtomStyle {
    #[default]
    BallAndStick,
    Spacefill,
    Sticks,
    /// After GaussView: smaller balls, thick bonds, its colours; on white.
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

    /// The background the style wants, sRGB; `None` leaves it to the UI.
    pub fn background(self) -> Option<[u8; 3]> {
        (self == Self::GaussView).then_some([255, 255, 255])
    }

    fn bond_radius(self) -> f32 {
        match self {
            Self::GaussView => 0.15,
            _ => BOND_RADIUS,
        }
    }
}

/// Text next to each atom.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Labels {
    #[default]
    None,
    Elements,
    /// From one, as programs number atoms in their output.
    Numbers,
    Both,
}

impl Labels {
    pub const CHOICES: [Labels; 3] = [Self::Elements, Self::Numbers, Self::Both];

    pub fn label(self) -> &'static str {
        match self {
            Self::None => "No labels",
            Self::Elements => "Elements",
            Self::Numbers => "Atom numbers",
            Self::Both => "Elements and numbers",
        }
    }

    /// The text for atom `index`, or `None` for no label.
    pub fn text(self, index: usize, element: Element) -> Option<String> {
        match self {
            Self::None => None,
            Self::Elements => Some(element.symbol().to_owned()),
            Self::Numbers => Some((index + 1).to_string()),
            Self::Both => Some(format!("{}{}", element.symbol(), index + 1)),
        }
    }
}

struct Molecule {
    name: String,
    topology: Topology,
    trajectory: Box<dyn TrajectorySource>,
    energies: Option<Vec<f64>>,
    sections: Vec<Section>,
    /// The section being looked at.
    section: Option<usize>,
    frame: usize,
    positions: Vec<[f32; 3]>,
    comment: String,
    cell: Option<Cell>,
    /// The mode being shown, scaled so that the atom that moves most moves by one angstrom.
    mode: Option<(usize, Vec<[f32; 3]>)>,
    clock: FrameClock,
    series: Vec<Series>,
    type_table: BTreeMap<u32, TypeInfo>,
    type_map: TypeMap,
    /// Whether the bonds are the file's own, which a change of types leaves alone.
    bonds_from_file: bool,
}

/// The view as `fit` left it, to fit again when the viewport changes shape before the user has
/// moved the camera.
struct Fitted {
    camera: OrbitCamera,
    aspect: f32,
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
    /// Find bonds again whenever the geometry changes, as for a scan that breaks bonds.
    auto_rebond: bool,
    style: AtomStyle,
    molecule: Option<Molecule>,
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
            auto_rebond: false,
            style: AtomStyle::default(),
            molecule: None,
            stale: Stale::Nothing,
            vibration_stale: false,
            fit_pending: false,
            fitted: None,
        }
    }

    pub fn open_demo(&mut self) {
        self.open("benzene", Box::new(Cursor::new(DEMO.as_bytes())));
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
        let result = molviz_io::open_with_neighbors(&folder, &name);
        self.show(&name, result);
    }

    /// Replaces the molecule on success; on failure the current one stays.
    pub fn open(&mut self, name: &str, file: Box<dyn ReadSeek>) {
        self.show(name, molviz_io::open(file));
    }

    fn show(&mut self, name: &str, result: Result<CalcResult, molviz_io::ParseError>) {
        let result = result.map_err(|e| e.to_string()).and_then(|mut result| {
            // An optimization is shown at its result, a trajectory from its start.
            let frame = match result.sections.first() {
                Some(Section::Frames(set)) if set.kind != FrameSetKind::Trajectory => {
                    set.frames.last().copied().unwrap_or(0)
                }
                _ => 0,
            };
            let read = result
                .trajectory
                .read_frame(frame)
                .map_err(|e| e.to_string())?;
            let type_map = TypeMap::guess(&result.type_table);
            Ok(Molecule {
                name: name.to_owned(),
                bonds_from_file: !result.topology.bonds.is_empty(),
                topology: result.topology,
                trajectory: result.trajectory,
                energies: result.energies,
                section: (!result.sections.is_empty()).then_some(0),
                sections: result.sections,
                frame,
                positions: read.positions,
                comment: read.comment,
                cell: read.cell,
                mode: None,
                clock: result.clock,
                series: result.series,
                type_table: result.type_table,
                type_map,
            })
        });
        match result {
            Ok(molecule) => {
                self.molecule = Some(molecule);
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
        let showing_mode = self.mode().is_some();
        let Some(molecule) = &mut self.molecule else {
            return;
        };
        if index == molecule.frame && !showing_mode {
            return;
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
        match molecule.trajectory.read_frame(index) {
            Ok(frame) if frame.positions.len() == molecule.positions.len() => {
                molecule.frame = index;
                molecule.positions = frame.positions;
                molecule.comment = frame.comment;
                molecule.cell = frame.cell;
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
        let Some(molecule) = &mut self.molecule else {
            return;
        };
        if molecule.section == Some(index) {
            return;
        }
        let Some(section) = molecule.sections.get(index).cloned() else {
            return;
        };
        let previous = molecule.section.map(|s| molecule.sections[s].clone());
        molecule.section = Some(index);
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
                if let Some(frame) = vibrations.frame {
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

    pub fn mode(&self) -> Option<usize> {
        self.molecule
            .as_ref()?
            .mode
            .as_ref()
            .map(|(index, _)| *index)
    }

    /// Animates a mode of the set looked at, or with `None` stops on its geometry.
    pub fn set_mode(&mut self, index: Option<usize>) {
        if index == self.mode() {
            return;
        }
        let Some(vibrations) = self.vibrations() else {
            return;
        };
        let mode = match index {
            Some(index) => match vibrations.modes.get(index) {
                Some(mode) => Some((index, mode.normalized())),
                None => return,
            },
            None => None,
        };
        let positions = vibrations.positions.clone();
        let frame = vibrations.frame;
        let molecule = self.molecule.as_mut().expect("has vibrations");
        molecule.positions = positions;
        if let Some(frame) = frame {
            molecule.frame = frame;
        }
        molecule.mode = mode;
        self.vibration_stale = true;
        self.geometry_changed();
    }

    /// Whether the picture changes with time, so that it needs drawing again.
    pub fn is_animating(&self) -> bool {
        self.mode().is_some() && self.amplitude > 0.0
    }

    fn displacement(&self, time: f64) -> f32 {
        if self.mode().is_none() {
            return 0.0;
        }
        let phase = (std::f64::consts::TAU * time / self.period.max(0.05)).sin() as f32;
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
            background: self.style.background().unwrap_or(background),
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

    pub fn set_style(&mut self, style: AtomStyle) {
        if style != self.style {
            self.style = style;
            self.stale = Stale::Scene;
        }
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
    }

    /// Finds the bonds again from the covalent radii, for the geometry shown.
    pub fn rebond(&mut self) {
        if let Some(molecule) = &mut self.molecule {
            let bonds = detect_bonds(&molecule.topology.elements, &molecule.positions);
            if bonds != molecule.topology.bonds {
                molecule.topology.bonds = bonds;
                self.stale = Stale::Scene;
            }
        }
    }

    pub fn auto_rebond(&self) -> bool {
        self.auto_rebond
    }

    pub fn set_auto_rebond(&mut self, on: bool) {
        self.auto_rebond = on;
        if on {
            self.rebond();
        }
    }

    fn geometry_changed(&mut self) {
        self.stale = self.stale.max(Stale::Positions);
        if self.auto_rebond {
            self.rebond();
        }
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
        self.update_camera(aspect);
        let new_scene = self.stale == Stale::Scene;
        match (self.stale, &self.molecule) {
            (Stale::Scene, Some(molecule)) => {
                let (radii, colors, bonds) = style_atoms(self.style, &molecule.topology);
                renderer.set_scene(
                    device,
                    SceneData {
                        positions: &molecule.positions,
                        radii: &radii,
                        colors: &colors,
                        bonds,
                        bond_radius: self.style.bond_radius(),
                    },
                );
            }
            (Stale::Positions, Some(molecule)) => {
                renderer.update_positions(queue, &molecule.positions);
            }
            _ => {}
        }
        // A new scene has no mode on the GPU.
        if let (true, Some(molecule)) = (new_scene || self.vibration_stale, &self.molecule) {
            let vibration = molecule.mode.as_ref().map(|(_, mode)| VibrationData {
                positions: &molecule.positions,
                mode,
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
        let reshaped = self
            .fitted
            .as_ref()
            .is_some_and(|fitted| fitted.camera == self.camera && fitted.aspect != aspect);
        if let (true, Some(molecule)) = (self.fit_pending || reshaped, &self.molecule) {
            let (center, radius) = bounding_sphere(&molecule.positions);
            self.camera.fit(center, radius, aspect);
            self.fit_pending = false;
            self.fitted = Some(Fitted {
                camera: self.camera.clone(),
                aspect,
            });
        }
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
    let carbon = Element(6);
    match style {
        AtomStyle::BallAndStick => 0.1 + 0.3 * carbon.covalent_radius(),
        AtomStyle::Spacefill => carbon.vdw_radius(),
        AtomStyle::Sticks => BOND_RADIUS,
        AtomStyle::GaussView => 0.2 + 0.25 * carbon.covalent_radius(),
    }
}

fn style_atoms(style: AtomStyle, topology: &Topology) -> (Vec<f32>, Vec<[u8; 4]>, &[[u32; 2]]) {
    let elements = &topology.elements;
    // Whether the atoms have numeric types, as from LAMMPS.
    let typed = topology.types.len() == elements.len() && !topology.types.is_empty();
    let radii = elements
        .iter()
        .map(|element| match style {
            AtomStyle::BallAndStick => 0.1 + 0.3 * element.covalent_radius(),
            AtomStyle::Spacefill => element.vdw_radius(),
            AtomStyle::Sticks => BOND_RADIUS,
            AtomStyle::GaussView => 0.2 + 0.25 * element.covalent_radius(),
        })
        // Dummies and extra points are no atoms: keep them small. An atom with a type but no
        // element yet is a real one, drawn as carbon is.
        .enumerate()
        .map(|(i, radius)| match (elements[i], typed) {
            (Element::UNKNOWN, true) => untyped_radius(style),
            (Element::UNKNOWN, false) => radius.min(UNKNOWN_RADIUS),
            _ => radius,
        })
        .collect();
    let colors = elements
        .iter()
        .enumerate()
        .map(|(i, &element)| {
            let [r, g, b] = match (style, element, typed) {
                (_, Element::UNKNOWN, true) => {
                    TYPE_COLORS[topology.types[i] as usize % TYPE_COLORS.len()]
                }
                (AtomStyle::GaussView, _, _) => gaussview_color(element),
                _ => element.color(),
            };
            [r, g, b, 255]
        })
        .collect();
    let bonds = if style == AtomStyle::Spacefill {
        &[][..]
    } else {
        &topology.bonds
    };
    (radii, colors, bonds)
}

/// GaussView's colours where they differ from the usual ones: darker carbon, and hydrogen that
/// shows on white.
fn gaussview_color(element: Element) -> [u8; 3] {
    match element.0 {
        1 => [222, 222, 222],
        6 => [105, 105, 105],
        7 => [40, 60, 245],
        8 => [235, 20, 20],
        _ => element.color(),
    }
}

/// The centre of the bounding box and the radius around it, in angstroms.
fn bounding_sphere(positions: &[[f32; 3]]) -> (Vec3, f32) {
    let points = || positions.iter().map(|&p| Vec3::from(p));
    let min = points().fold(Vec3::INFINITY, Vec3::min);
    let max = points().fold(Vec3::NEG_INFINITY, Vec3::max);
    let center = (min + max) / 2.0;
    let radius = points().map(|p| p.distance(center)).fold(0.0, f32::max);
    (center, radius + 2.0)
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
        let (ball, _, bonds) = style_atoms(AtomStyle::BallAndStick, &topology);
        assert_eq!(bonds, [[0, 1]]);
        let (fill, _, bonds) = style_atoms(AtomStyle::Spacefill, &topology);
        assert!(bonds.is_empty());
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

    #[test]
    fn labels() {
        assert_eq!(Labels::Elements.text(0, Element(6)).as_deref(), Some("C"));
        assert_eq!(Labels::Numbers.text(4, Element(6)).as_deref(), Some("5"));
        assert_eq!(Labels::Both.text(4, Element(8)).as_deref(), Some("O5"));
        assert_eq!(Labels::None.text(0, Element(6)), None);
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
    fn bounding_sphere_covers_all_atoms() {
        let (center, radius) = bounding_sphere(&[[0.0; 3], [4.0, 0.0, 0.0]]);
        assert_eq!(center, Vec3::new(2.0, 0.0, 0.0));
        assert!(radius >= 2.0);
    }
}
