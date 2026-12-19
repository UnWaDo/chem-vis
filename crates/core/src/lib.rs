//! Platform-independent data model. This crate depends on nothing.

mod bond_order;
mod bonds;
mod element;
mod model;
mod typemap;

pub use bond_order::{BondOrder, bond_orders};
pub use bonds::{detect_bonds, detect_bonds_with};
pub use element::Element;
pub use model::{
    CalcResult, Cell, ChargeSet, Excitation, Excitations, Frame, FrameClock, FrameSet,
    FrameSetKind, InMemoryTrajectory, Mode, Section, Series, SeriesAxis, SourceError, Topology,
    TrajectorySource, Vibrations, SourceSpan, SummaryEntry, SummaryBlock, SourceLines, TextSource,
};
pub use typemap::{TypeInfo, TypeMap};

/// Hartree to kcal/mol.
pub const KCAL_PER_HARTREE: f64 = 627.509_474;

mod volume;
pub use volume::{Grid, VolumeSource};
