use std::collections::BTreeMap;

use crate::{BondOrder, Element, TypeInfo};

pub type SourceError = Box<dyn std::error::Error + Send + Sync>;

/// Everything about a system that does not change between frames. The lists other than
/// `elements` are empty when the file has nothing for them.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Topology {
    pub elements: Vec<Element>,
    /// Original numeric atom IDs in topology order, when provided by the format.
    pub atom_ids: Vec<i64>,
    pub bonds: Vec<[u32; 2]>,
    /// An explicit connection table, including an intentionally empty one.
    /// Present orders correspond one-to-one with `bonds`.
    pub bond_orders: Option<Vec<BondOrder>>,
    /// Atom-wise formal charges (MDL) and original atom types (Tripos).
    pub formal_charges: Vec<i32>,
    pub sybyl_types: Vec<String>,
    /// As the file names them, such as "CA" in a PDB file.
    pub names: Vec<String>,
    /// Numeric atom types of force-field codes such as LAMMPS; see [`crate::TypeMap`].
    pub types: Vec<u32>,
    /// Partial charges, in elementary charges.
    pub charges: Vec<f32>,
}

impl Topology {
    pub fn new(elements: Vec<Element>, bonds: Vec<[u32; 2]>) -> Self {
        Self {
            elements,
            bonds,
            ..Default::default()
        }
    }
}

/// Coordinates of one frame, in angstroms.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Frame {
    pub positions: Vec<[f32; 3]>,
    pub comment: String,
    pub cell: Option<Cell>,
}

/// A periodic cell: the corner it starts from and its three edge vectors, in angstroms.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Cell {
    pub origin: [f32; 3],
    pub vectors: [[f32; 3]; 3],
}

impl Frame {
    pub fn new(positions: Vec<[f32; 3]>) -> Self {
        Self {
            positions,
            ..Default::default()
        }
    }
}

/// Where the frames of a trajectory are in a simulation, to line them up with what the program
/// logged about it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FrameClock {
    /// The integration step of each frame.
    pub steps: Option<Vec<u64>>,
    /// The time of each frame, in picoseconds.
    pub times: Option<Vec<f64>>,
}

/// What a series is plotted against.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SeriesAxis {
    Step,
    /// Picoseconds.
    Time,
}

/// A quantity logged during a simulation, such as the temperature, against steps or time.
#[derive(Debug, Clone, PartialEq)]
pub struct Series {
    pub name: String,
    /// As the program gives it, or empty.
    pub unit: String,
    pub axis: SeriesAxis,
    pub x: Vec<f64>,
    pub y: Vec<f64>,
}

/// A lazily read trajectory or a collection of separate molecular records.
pub trait TrajectorySource: Send {
    /// Atom count of the first frame. Individual records can differ.
    fn num_atoms(&self) -> usize;
    fn num_frames(&self) -> usize;
    fn read_frame(&mut self, index: usize) -> Result<Frame, SourceError>;

    /// Return the record-specific topology when it is stored with each frame.
    fn read_record(&mut self, index: usize) -> Result<(Frame, Option<Topology>), SourceError> {
        self.read_frame(index).map(|frame| (frame, None))
    }

    /// One-based line number and title, available without decoding coordinates.
    fn record_info(&self, _index: usize) -> Option<(u64, &str)> {
        None
    }

    fn record_format(&self) -> Option<&'static str> {
        None
    }
}

/// A range of lines in the original input file, one-based and inclusive.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SourceSpan {
    pub start_line: u64,
    pub end_line: u64,
}

/// A printed result or item of calculation metadata, retaining its printed precision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SummaryEntry {
    pub label: String,
    pub value: String,
    /// Empty for metadata, otherwise the unit as described by the output format.
    pub unit: String,
    pub source: SourceSpan,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SummaryBlock {
    pub title: String,
    pub entries: Vec<SummaryEntry>,
    /// The smallest range containing the entries (including any intervening output).
    pub source: SourceSpan,
}

/// A page of original source text, including the original line endings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceLines {
    pub first_line: u64,
    pub text: String,
    pub eof: bool,
}

/// Lazy access to the original text, independent of the trajectory's read position.
/// Invalid UTF-8 is displayed with replacement characters. Binary files have no text source.
pub trait TextSource: Send {
    /// Reads at most `max_lines` starting at a one-based line number. Implementations may
    /// return fewer lines to bound memory. An empty page with `eof` means past the end.
    fn read_lines(&mut self, start_line: u64, max_lines: usize) -> Result<SourceLines, SourceError>;
}

/// What a parser managed to find in a file.
pub struct CalcResult {
    pub topology: Topology,
    pub trajectory: Box<dyn TrajectorySource>,
    /// The energy of each frame in hartree, NaN where the file has none. `None` when no frame has one.
    pub energies: Option<Vec<f64>>,
    /// What the file holds, in the order it comes: optimizations, sets of frequencies and so on.
    pub sections: Vec<Section>,
    pub clock: FrameClock,
    /// Quantities logged alongside, as from log.lammps or the CSV of OpenMM.
    pub series: Vec<Series>,
    /// What the files say about the numeric atom types, for choosing their elements.
    pub type_table: BTreeMap<u32, TypeInfo>,
    /// Partial charges by scheme, the last of each the file prints.
    pub charges: Vec<ChargeSet>,
    /// Excited states, as from TD-DFT; the last set the file prints.
    pub excitations: Option<Excitations>,
    /// Calculation results and metadata with references into the original input.
    pub summary: Vec<SummaryBlock>,
    pub source: Option<Box<dyn TextSource>>,
    pub volume: Option<Box<dyn crate::VolumeSource>>,
    /// Companion files used or left ambiguous while opening this dataset.
    pub companion_notes: Vec<String>,
}

/// Partial charges of one scheme, such as Mulliken, in elementary charges.
#[derive(Debug, Clone, PartialEq)]
pub struct ChargeSet {
    pub scheme: String,
    /// The frame they were computed for.
    pub frame: Option<usize>,
    pub charges: Vec<f32>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Excitations {
    pub frame: Option<usize>,
    pub states: Vec<Excitation>,
}

/// A vertical excitation from the ground state.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Excitation {
    pub energy_ev: f64,
    pub wavelength_nm: f64,
    pub oscillator_strength: f64,
}

impl CalcResult {
    /// All frames as one trajectory.
    pub fn new(topology: Topology, trajectory: Box<dyn TrajectorySource>) -> Self {
        let frames = trajectory.num_frames();
        let sections = if frames > 1 {
            vec![Section::Frames(FrameSet {
                kind: FrameSetKind::Trajectory,
                frames: (0..frames).collect(),
            })]
        } else {
            Vec::new()
        };
        Self {
            topology,
            trajectory,
            energies: None,
            sections,
            clock: FrameClock::default(),
            series: Vec::new(),
            type_table: BTreeMap::new(),
            charges: Vec::new(),
            excitations: None,
            summary: Vec::new(),
            source: None,
            volume: None,
            companion_notes: Vec::new(),
        }
    }

    pub fn vibrations(&self) -> impl Iterator<Item = &Vibrations> {
        self.sections.iter().filter_map(|section| match section {
            Section::Vibrations(vibrations) => Some(vibrations),
            Section::Frames(_) => None,
        })
    }

    /// Keeps the energies only if they line up with the frames and at least one is known.
    pub fn with_energies(mut self, energies: Vec<f64>) -> Self {
        let usable = energies.len() == self.trajectory.num_frames()
            && energies.iter().any(|e| e.is_finite());
        self.energies = usable.then_some(energies);
        self
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Section {
    Frames(FrameSet),
    Vibrations(Vibrations),
}

/// Frames that belong together, by their indices in the trajectory.
#[derive(Debug, Clone, PartialEq)]
pub struct FrameSet {
    pub kind: FrameSetKind,
    pub frames: Vec<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameSetKind {
    /// Frames of a trajectory, an ensemble or anything else without more structure.
    Trajectory,
    Optimization,
    /// The last geometry of each optimization of a relaxed scan.
    Scan,
    /// Geometries printed outside an optimization, as by single points.
    Geometries,
}

/// Normal modes of one geometry.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Vibrations {
    /// The geometry the modes were computed for, in angstroms.
    pub positions: Vec<[f32; 3]>,
    /// The frame with that geometry, where the file prints it as one.
    pub frame: Option<usize>,
    pub modes: Vec<Mode>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Mode {
    /// In cm⁻¹; imaginary frequencies are negative.
    pub frequency: f64,
    /// In km/mol, where the file gives it.
    pub ir_intensity: Option<f64>,
    /// Raman scattering activity in Å⁴/amu, where the file gives it (not an intensity).
    pub raman_activity: Option<f64>,
    /// Cartesian displacement of each atom, in the file's normalisation.
    /// Empty when the output only lists frequencies (e.g. ORCA thermochemistry).
    pub displacements: Vec<[f32; 3]>,
}

impl Mode {
    /// The displacements scaled so that the atom that moves most moves by one.
    pub fn normalized(&self) -> Vec<[f32; 3]> {
        let largest = self
            .displacements
            .iter()
            .map(|d| (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt())
            .fold(0.0_f32, f32::max);
        let scale = if largest > 0.0 { 1.0 / largest } else { 0.0 };
        self.displacements
            .iter()
            .map(|d| d.map(|c| c * scale))
            .collect()
    }
}

/// Frames that are already in memory.
pub struct InMemoryTrajectory {
    frames: Vec<Frame>,
}

impl InMemoryTrajectory {
    pub fn new(frames: Vec<Frame>) -> Self {
        Self { frames }
    }
}

impl TrajectorySource for InMemoryTrajectory {
    fn num_atoms(&self) -> usize {
        self.frames.first().map_or(0, |f| f.positions.len())
    }

    fn num_frames(&self) -> usize {
        self.frames.len()
    }

    fn read_frame(&mut self, index: usize) -> Result<Frame, SourceError> {
        self.frames
            .get(index)
            .cloned()
            .ok_or_else(|| format!("no frame {index}").into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn result(frames: usize) -> CalcResult {
        let frames = vec![Frame::default(); frames];
        CalcResult::new(
            Topology::default(),
            Box::new(InMemoryTrajectory::new(frames)),
        )
    }

    #[test]
    fn energies_must_match_the_frames() {
        assert!(result(2).with_energies(vec![-1.0]).energies.is_none());
        assert!(
            result(2)
                .with_energies(vec![f64::NAN; 2])
                .energies
                .is_none()
        );
        let energies = result(2).with_energies(vec![f64::NAN, -1.0]).energies;
        assert_eq!(energies.unwrap()[1], -1.0);
    }

    #[test]
    fn normalized_mode_moves_the_largest_atom_by_one() {
        let mode = Mode {
            displacements: vec![[0.0, 0.3, 0.4], [0.1, 0.0, 0.0]],
            ..Default::default()
        };
        let normalized = mode.normalized();
        assert!((normalized[0][2] - 0.8).abs() < 1e-6);
        assert!((normalized[1][0] - 0.2).abs() < 1e-6);
        let still = Mode {
            displacements: vec![[0.0; 3]],
            ..Default::default()
        };
        assert_eq!(still.normalized(), [[0.0; 3]]);
    }
}
