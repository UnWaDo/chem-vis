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
