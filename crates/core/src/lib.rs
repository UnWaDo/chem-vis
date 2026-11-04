//! Platform-independent data model. This crate depends on nothing.

mod bonds;
mod element;
mod model;

pub use bonds::detect_bonds;
pub use element::Element;
pub use model::{
    CalcResult, Frame, FrameSet, FrameSetKind, InMemoryTrajectory, Mode, Section, SourceError,
    Topology, TrajectorySource, Vibrations,
};

/// Hartree to kcal/mol.
pub const KCAL_PER_HARTREE: f64 = 627.509_474;
