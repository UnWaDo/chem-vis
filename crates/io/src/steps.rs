//! Collects what a program log prints as it goes: geometries, grouped into optimizations, and
//! sets of normal modes.

use molviz_core::{
    CalcResult, ChargeSet, Element, Excitation, Excitations, Frame, FrameSet, FrameSetKind,
    InMemoryTrajectory, Mode, Section, Topology, Vibrations, detect_bonds,
};

use crate::ParseError;

pub(crate) enum Block<T> {
    Complete(T),
    /// Not what was expected; the rest of the file may still be fine.
    Invalid,
    /// The file ends inside the block.
    Cut,
}

/// The atoms of one printed geometry.
pub(crate) type Geometry = (Vec<Element>, Vec<[f32; 3]>);

#[derive(Default)]
pub(crate) struct Steps {
    elements: Vec<Element>,
    frames: Vec<Frame>,
    energies: Vec<f64>,
    sections: Vec<Section>,
    /// The frame section geometries go to; a new one is opened when there is none.
    open: Option<usize>,
    scan: bool,
    charges: Vec<ChargeSet>,
    excitations: Option<Excitations>,
}

impl Steps {
    /// Adds a geometry and returns its frame. One of a different system, as in a later job of a
    /// compound input, is skipped, since the frames share a topology.
    pub(crate) fn push(
        &mut self,
        elements: Vec<Element>,
        positions: Vec<[f32; 3]>,
    ) -> Option<usize> {
        if positions.is_empty() {
            return None;
        }
        if self.frames.is_empty() {
            self.elements = elements;
        } else if elements != self.elements {
            return None;
        }
        let index = self.frames.len();
        self.frames.push(Frame::new(positions));
        self.energies.push(f64::NAN);
        let section = match self.open {
            Some(section) => section,
            None => self.open_section(FrameSetKind::Geometries),
        };
        if let Section::Frames(set) = &mut self.sections[section] {
            set.frames.push(index);
        }
        Some(index)
    }

    /// The geometries that follow belong to a new optimization.
    pub(crate) fn begin_optimization(&mut self) {
        self.open_section(FrameSetKind::Optimization);
    }

    /// Marks the geometries so far, if not in an optimization yet, as one: the program says so
    /// only after the first of them.
    pub(crate) fn in_optimization(&mut self) {
        if let Some(Section::Frames(set)) = self.open.map(|i| &mut self.sections[i]) {
            set.kind = FrameSetKind::Optimization;
        } else {
            self.begin_optimization();
        }
    }

    /// The geometries that follow start a new section, of a kind not known yet.
    #[cfg(any(test, feature = "gaussian"))]
    pub(crate) fn end_section(&mut self) {
        self.open = None;
    }

    /// Partial charges of the last geometry; a later set of the same scheme replaces it. A set of
    /// another size, as of a fragment, is dropped.
    pub(crate) fn set_charges(&mut self, scheme: &str, charges: Vec<f32>) {
        if charges.len() != self.elements.len() || charges.is_empty() {
            return;
        }
        let set = ChargeSet {
            scheme: scheme.to_owned(),
            frame: self.last_frame(),
            charges,
        };
        match self.charges.iter_mut().find(|c| c.scheme == scheme) {
            Some(old) => *old = set,
            None => self.charges.push(set),
        }
    }

    /// Excited states of the last geometry, replacing any before.
    pub(crate) fn set_excitations(&mut self, states: Vec<Excitation>) {
        if !states.is_empty() {
            self.excitations = Some(Excitations {
                frame: self.last_frame(),
                states,
            });
        }
    }

    /// The optimizations are the steps of a relaxed scan.
    pub(crate) fn mark_scan(&mut self) {
        self.scan = true;
    }

    fn open_section(&mut self, kind: FrameSetKind) -> usize {
        // An optimization announced before any of its geometries replaces an empty section.
        if let Some(Section::Frames(set)) = self.open.map(|i| &mut self.sections[i])
            && set.frames.is_empty()
        {
            set.kind = kind;
            return self.open.expect("checked above");
        }
        self.sections.push(Section::Frames(FrameSet {
            kind,
            frames: Vec::new(),
        }));
        self.open = Some(self.sections.len() - 1);
        self.sections.len() - 1
    }

    /// Sets the energy of the last geometry; a later value for the same geometry wins.
    pub(crate) fn set_energy(&mut self, energy: f64) {
        if let Some(last) = self.energies.last_mut() {
            *last = energy;
        }
    }

    pub(crate) fn last_frame(&self) -> Option<usize> {
        self.frames.len().checked_sub(1)
    }

    pub(crate) fn positions(&self, frame: usize) -> &[[f32; 3]] {
        &self.frames[frame].positions
    }

    #[cfg(feature = "orca")]
    pub(crate) fn has_vibrations(&self, frame: usize) -> bool {
        self.sections
            .iter()
            .any(|s| matches!(s, Section::Vibrations(v) if v.frame == Some(frame)))
    }

    /// Adds a set of modes in file order. Sets that do not fit the system are dropped.
    pub(crate) fn add_vibrations(&mut self, vibrations: Vibrations) {
        let atoms = self.elements.len();
        let fits = !vibrations.modes.is_empty()
            && vibrations.positions.len() == atoms
            && vibrations
                .modes
                .iter()
                .all(|mode| mode.displacements.is_empty() || mode.displacements.len() == atoms);
        if fits {
            self.sections.push(Section::Vibrations(vibrations));
        }
    }

    pub(crate) fn finish(mut self) -> Result<CalcResult, ParseError> {
        let last = self.frames.last().ok_or(ParseError::NoFrames)?;
        // The last geometry is the most likely to be a sensible one, such as an optimized
        // structure; a start from far apart fragments has no bonds yet.
        let bonds = detect_bonds(&self.elements, &last.positions);

        let optimizations: Vec<usize> = self
            .sections
            .iter()
            .filter_map(|section| match section {
                Section::Frames(set) if set.kind == FrameSetKind::Optimization => {
                    set.frames.last().copied()
                }
                _ => None,
            })
            .collect();
        if self.scan && optimizations.len() > 1 {
            self.sections.insert(
                0,
                Section::Frames(FrameSet {
                    kind: FrameSetKind::Scan,
                    frames: optimizations,
                }),
            );
        }
        // A lone geometry, as printed again before frequencies, is no section worth listing. When
        // it repeats the end of the section before, modes point there instead, so that showing
        // them moves that section's slider.
        let mut previous_last: Option<usize> = None;
        let mut moved = Vec::new();
        for section in &self.sections {
            let Section::Frames(set) = section else {
                continue;
            };
            if let ([lone], Some(last)) = (set.frames.as_slice(), previous_last)
                && same_geometry(&self.frames[*lone].positions, &self.frames[last].positions)
            {
                moved.push((*lone, last));
            } else if set.frames.len() > 1 {
                previous_last = set.frames.last().copied();
            }
        }
        for section in &mut self.sections {
            if let Section::Vibrations(vibrations) = section
                && let Some(&(_, to)) = moved
                    .iter()
                    .find(|(from, _)| Some(*from) == vibrations.frame)
            {
                vibrations.frame = Some(to);
            }
        }
        self.sections.retain(|section| match section {
            Section::Frames(set) => set.frames.len() > 1,
            Section::Vibrations(_) => true,
        });

        let mut result = CalcResult::new(
            Topology::new(self.elements, bonds),
            Box::new(InMemoryTrajectory::new(self.frames)),
        )
        .with_energies(self.energies);
        result.sections = self.sections;
        result.charges = self.charges;
        result.excitations = self.excitations;
        Ok(result)
    }
}

/// Equal to the printed precision.
fn same_geometry(a: &[[f32; 3]], b: &[[f32; 3]]) -> bool {
    a.len() == b.len()
        && a.iter()
            .flatten()
            .zip(b.iter().flatten())
            .all(|(x, y)| (x - y).abs() < 2e-5)
}

/// A mode from columns of a displacement table, or `None` if the table had gaps.
pub(crate) fn mode(frequency: f64, ir_intensity: Option<f64>, column: &[f32]) -> Option<Mode> {
    let (atoms, rest) = column.as_chunks::<3>();
    if column.iter().any(|v| !v.is_finite()) || !rest.is_empty() {
        return None;
    }
    Some(Mode {
        frequency,
        ir_intensity,
        raman_activity: None,
        displacements: atoms.to_vec(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn geometry(x: f32) -> Geometry {
        (vec![Element(1), Element(1)], vec![[0.0; 3], [x, 0.0, 0.0]])
    }

    fn kinds(result: &CalcResult) -> Vec<String> {
        result
            .sections
            .iter()
            .map(|section| match section {
                Section::Frames(set) => format!("{:?} {:?}", set.kind, set.frames),
                Section::Vibrations(v) => format!("modes at {:?}", v.frame),
            })
            .collect()
    }

    fn vibrations(steps: &Steps) -> Vibrations {
        let frame = steps.last_frame();
        Vibrations {
            positions: steps.positions(frame.unwrap()).to_vec(),
            frame,
            modes: vec![Mode {
                frequency: 100.0,
                ir_intensity: None,
                raman_activity: None,
                displacements: vec![[0.0; 3]; 2],
            }],
        }
    }

    #[test]
    fn optimizations_and_frequencies_in_file_order() {
        let mut steps = Steps::default();
        steps.begin_optimization();
        let (e, p) = geometry(1.0);
        steps.push(e, p);
        steps.add_vibrations(vibrations(&steps));
        for x in [0.9, 0.8] {
            let (e, p) = geometry(x);
            steps.push(e, p);
        }
        steps.add_vibrations(vibrations(&steps));
        let result = steps.finish().unwrap();
        assert_eq!(
            kinds(&result),
            [
                "Optimization [0, 1, 2]",
                "modes at Some(0)",
                "modes at Some(2)"
            ]
        );
    }

    #[test]
    fn a_scan_lists_the_last_geometry_of_each_step() {
        let mut steps = Steps::default();
        steps.mark_scan();
        for point in 0..3 {
            steps.begin_optimization();
            for cycle in 0..2 {
                let (e, p) = geometry(1.0 + point as f32 + 0.1 * cycle as f32);
                steps.push(e, p);
            }
        }
        let result = steps.finish().unwrap();
        assert_eq!(kinds(&result)[0], "Scan [1, 3, 5]");
        assert_eq!(result.sections.len(), 4);
    }

    #[test]
    fn modes_of_a_repeated_final_geometry_point_at_the_optimization() {
        let mut steps = Steps::default();
        steps.begin_optimization();
        for x in [1.0, 0.8] {
            let (e, p) = geometry(x);
            steps.push(e, p);
        }
        // A frequency job that prints the final geometry again.
        steps.end_section();
        let (e, p) = geometry(0.8);
        steps.push(e, p);
        steps.add_vibrations(vibrations(&steps));
        let result = steps.finish().unwrap();
        assert_eq!(kinds(&result), ["Optimization [0, 1]", "modes at Some(1)"]);
    }

    #[test]
    fn a_lone_geometry_is_not_a_section() {
        let mut steps = Steps::default();
        let (e, p) = geometry(1.0);
        steps.push(e, p);
        assert!(steps.finish().unwrap().sections.is_empty());
    }

    #[test]
    fn bonds_come_from_the_last_geometry() {
        let mut steps = Steps::default();
        for x in [3.0, 0.75] {
            let (e, p) = geometry(x);
            steps.push(e, p);
        }
        assert_eq!(steps.finish().unwrap().topology.bonds, [[0, 1]]);
    }
}
