//! Platform-independent data model. This crate depends on nothing.

mod bonds;
mod element;
mod model;

pub use bonds::detect_bonds;
pub use element::Element;
pub use model::{CalcResult, Frame, InMemoryTrajectory, SourceError, Topology, TrajectorySource};
