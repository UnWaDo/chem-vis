use crate::Element;

pub type SourceError = Box<dyn std::error::Error + Send + Sync>;

/// Everything about a system that does not change between frames.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Topology {
    pub elements: Vec<Element>,
    pub bonds: Vec<[u32; 2]>,
}

/// Coordinates of one frame, in angstroms.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Frame {
    pub positions: Vec<[f32; 3]>,
    pub comment: String,
}

/// A lazily read sequence of frames sharing one topology.
pub trait TrajectorySource: Send {
    fn num_atoms(&self) -> usize;
    fn num_frames(&self) -> usize;
    fn read_frame(&mut self, index: usize) -> Result<Frame, SourceError>;
}

/// What a parser managed to find in a file.
pub struct CalcResult {
    pub topology: Topology,
    pub trajectory: Box<dyn TrajectorySource>,
    /// The energy of each frame in hartree, NaN where the file has none. `None` when no frame has one.
    pub energies: Option<Vec<f64>>,
    /// What the file holds, in the order it comes: optimizations, sets of frequencies and so on.
    pub sections: Vec<Section>,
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
    /// Cartesian displacement of each atom, in the file's normalisation.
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
