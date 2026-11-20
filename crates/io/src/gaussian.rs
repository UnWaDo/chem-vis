//! Gaussian output, and the Gaussian-style `g98.out` that xtb writes with frequencies.
//!
//! Each step prints the geometry in the input orientation, in the standard orientation, or both.
//! The standard one is used where it is printed, because the normal modes are given in it.

use std::io::{BufRead, BufReader};

use molviz_core::{CalcResult, Element, Excitation, Mode, Vibrations};
use molviz_vfs::ReadSeek;

use crate::ParseError;
use crate::orca::Block;
use crate::steps::{Geometry, Steps, mode};
use crate::text::{Lines, parse_floats};

pub(crate) fn looks_like_gaussian(head: &str) -> bool {
    head.contains("Entering Gaussian System") || head.contains("Gaussian, Inc.")
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Orientation {
    Input,
    Standard,
}

#[derive(Default)]
struct Step {
    input: Option<Geometry>,
    standard: Option<Geometry>,
    energy: Option<f64>,
    /// The first step after the end of an optimization or a job.
    new_section: bool,
    optimization: bool,
}

impl Step {
    fn geometry(self) -> Option<Geometry> {
        self.standard.or(self.input)
    }

    fn positions(&self) -> Option<&[[f32; 3]]> {
        self.standard
            .as_ref()
            .or(self.input.as_ref())
            .map(|(_, positions)| positions.as_slice())
    }
}

enum Section {
    Orientation(Orientation),
    Energy(f64),
    /// This step is one of an optimization.
    OptimizationStep,
    /// A new job: what follows is something else.
    End,
    /// This step is one of the optimization of this point of a relaxed scan.
    ScanPoint(u32),
    FrequencyHeader,
    Frequencies(Vec<f64>),
    /// A table of charges of one scheme, in the third column.
    Charges(&'static str),
    /// Hirshfeld and CM5 charges in one table.
    Hirshfeld,
    ExcitedState(u32, Excitation),
}

fn section(line: &str) -> Option<Section> {
    let trimmed = line.trim();
    match trimmed {
        "Input orientation:" | "Z-Matrix orientation:" => {
            return Some(Section::Orientation(Orientation::Input));
        }
        "Standard orientation:" => return Some(Section::Orientation(Orientation::Standard)),
        _ => {}
    }
    if trimmed.starts_with("Harmonic frequencies") {
        return Some(Section::FrequencyHeader);
    }
    match trimmed {
        "Mulliken charges:"
        | "Mulliken atomic charges:"
        | "Mulliken charges and spin densities:" => {
            return Some(Section::Charges("Mulliken"));
        }
        "ESP charges:" => return Some(Section::Charges("ESP")),
        "APT charges:" => return Some(Section::Charges("APT")),
        _ => {}
    }
    if trimmed.starts_with("Hirshfeld charges, spin densities, dipoles, and CM5 charges") {
        return Some(Section::Hirshfeld);
    }
    // "Excited State   1:      Singlet-A      4.2815 eV  289.58 nm  f=0.0000  <S**2>=0.000"
    if let Some(rest) = trimmed.strip_prefix("Excited State") {
        let (number, rest) = rest.split_once(':')?;
        let fields: Vec<&str> = rest.split_whitespace().collect();
        let before = |unit: &str| {
            let at = fields.iter().position(|f| *f == unit)?;
            fields.get(at.checked_sub(1)?)?.parse::<f64>().ok()
        };
        let strength = fields
            .iter()
            .find_map(|f| f.strip_prefix("f="))?
            .parse()
            .ok()?;
        return Some(Section::ExcitedState(
            number.trim().parse().ok()?,
            Excitation {
                energy_ev: before("eV")?,
                wavelength_nm: before("nm")?,
                oscillator_strength: strength,
            },
        ));
    }
    // "Step number   3 out of a maximum of   20 on scan point     2 out of    11"
    if trimmed.starts_with("Step number") {
        let point = trimmed
            .split_once("on scan point")
            .and_then(|(_, rest)| rest.split_whitespace().next()?.parse().ok());
        return Some(point.map_or(Section::OptimizationStep, Section::ScanPoint));
    }
    // Not "Optimization completed": the final geometry is printed again after it.
    if trimmed.starts_with("Link1:") {
        return Some(Section::End);
    }
    if let Some(rest) = trimmed.strip_prefix("SCF Done:") {
        let value = rest.split_once('=')?.1.split_whitespace().next()?;
        return value.parse().ok().map(Section::Energy);
    }
    // "Frequencies --" and not the "Frequencies ---" of the high precision table.
    let rest = trimmed.strip_prefix("Frequencies --")?;
    if rest.starts_with('-') {
        return None;
    }
    let values: Option<Vec<f64>> = rest.split_whitespace().map(|f| f.parse().ok()).collect();
    values.map(Section::Frequencies)
}

pub(crate) fn open(file: Box<dyn ReadSeek>) -> Result<CalcResult, ParseError> {
    let mut lines = Lines::with_summary(BufReader::new(file), crate::Format::Gaussian);
    let mut steps: Vec<Step> = Vec::new();
    // Each set of modes with the step it belongs to.
    let mut mode_sets: Vec<(usize, Vec<Mode>)> = Vec::new();
    let mut ended = false;
    let mut scan_point = None;
    // Charges and excited states, with the step they belong to.
    let mut charge_sets: Vec<(usize, &'static str, Vec<f32>)> = Vec::new();
    let mut excitations: Vec<(usize, Vec<Excitation>)> = Vec::new();

    while let Some(line) = lines.next_line()? {
        match section(line) {
            None => {}
            Some(Section::Orientation(orientation)) => {
                let geometry = match read_orientation(&mut lines)? {
                    Block::Complete(geometry) => geometry,
                    Block::Invalid => continue,
                    Block::Cut => break,
                };
                // Both orientations of one step come before its energy.
                let same_step = steps.last().is_some_and(|step| {
                    step.energy.is_none()
                        && match orientation {
                            Orientation::Input => step.input.is_none(),
                            Orientation::Standard => step.standard.is_none(),
                        }
                });
                if !same_step {
                    steps.push(Step {
                        new_section: std::mem::take(&mut ended),
                        ..Default::default()
                    });
                }
                let step = steps.last_mut().expect("pushed above");
                match orientation {
                    Orientation::Input => step.input = Some(geometry),
                    Orientation::Standard => step.standard = Some(geometry),
                }
            }
            Some(Section::Energy(energy)) => {
                if let Some(step) = steps.last_mut() {
                    step.energy = Some(energy);
                }
            }
            Some(marker @ (Section::OptimizationStep | Section::ScanPoint(_))) => {
                let Some(step) = steps.last_mut() else {
                    continue;
                };
                step.optimization = true;
                if let Section::ScanPoint(point) = marker {
                    // Each point is an optimization of its own.
                    step.new_section |= scan_point.is_some_and(|last| last != point);
                    scan_point = Some(point);
                }
            }
            Some(Section::End) => ended = true,
            Some(Section::Charges(scheme)) => {
                let Some(step) = steps.len().checked_sub(1) else {
                    continue;
                };
                for (scheme, charges) in read_charges(&mut lines, &[(scheme, 0)])? {
                    charge_sets.push((step, scheme, charges));
                }
            }
            Some(Section::Hirshfeld) => {
                let Some(step) = steps.len().checked_sub(1) else {
                    continue;
                };
                // Q-H first, Q-CM5 sixth.
                for (scheme, charges) in read_charges(&mut lines, &[("Hirshfeld", 0), ("CM5", 5)])?
                {
                    charge_sets.push((step, scheme, charges));
                }
            }
            Some(Section::ExcitedState(number, state)) => {
                let Some(step) = steps.len().checked_sub(1) else {
                    continue;
                };
                // State 1 starts the states of a new calculation.
                if number == 1 || excitations.is_empty() {
                    excitations.push((step, Vec::new()));
                }
                if let Some((_, states)) = excitations.last_mut() {
                    states.push(state);
                }
            }
            // With freq=hpmodes the header comes twice, the first time before the table of high
            // precision; a set that stays empty is dropped.
            Some(Section::FrequencyHeader) => {
                if let Some(step) = steps.len().checked_sub(1) {
                    mode_sets.retain(|(_, modes)| !modes.is_empty());
                    mode_sets.push((step, Vec::new()));
                }
            }
            Some(Section::Frequencies(frequencies)) => {
                let Some((step, modes)) = mode_sets.last_mut() else {
                    continue;
                };
                let atoms = steps[*step].positions().map_or(0, <[_]>::len);
                match read_modes(&mut lines, &frequencies, atoms)? {
                    Some(block) => modes.extend(block),
                    None => break,
                }
            }
        }
    }

    let mut collected = Steps::default();
    if scan_point.is_some() {
        collected.mark_scan();
    }
    let mut mode_sets = mode_sets.into_iter().peekable();
    for (index, step) in steps.into_iter().enumerate() {
        if step.new_section {
            collected.end_section();
        }
        let (energy, optimization) = (step.energy, step.optimization);
        let frame = step
            .geometry()
            .and_then(|(elements, positions)| collected.push(elements, positions));
        if let (Some(energy), Some(_)) = (energy, frame) {
            collected.set_energy(energy);
        }
        if optimization && frame.is_some() {
            collected.in_optimization();
        }
        if frame.is_some() {
            for (_, scheme, charges) in charge_sets.iter().filter(|c| c.0 == index) {
                collected.set_charges(scheme, charges.clone());
            }
            for (_, states) in excitations.iter().filter(|e| e.0 == index) {
                collected.set_excitations(states.clone());
            }
        }
        while let Some((_, modes)) = mode_sets.next_if(|(step, _)| *step == index) {
            if let Some(frame) = frame {
                collected.add_vibrations(Vibrations {
                    positions: collected.positions(frame).to_vec(),
                    frame: Some(frame),
                    modes,
                });
            }
        }
    }
    let mut result = collected.finish()?;
    result.summary = lines.take_summary();
    Ok(result)
}

/// The table under an orientation header:
///
/// ```text
///  ---------------------------------------------------------------------
///  Center     Atomic      Atomic             Coordinates (Angstroms)
///  Number     Number       Type             X           Y           Z
///  ---------------------------------------------------------------------
///       1          8           0        0.000000    0.000000    0.117000
///  ---------------------------------------------------------------------
/// ```
///
/// Gaussian 98 has no "Atomic Type" column.
fn read_orientation(lines: &mut Lines<impl BufRead>) -> Result<Block<Geometry>, ParseError> {
    let mut rulers = 0;
    while rulers < 2 {
        let Some(line) = lines.next_line()? else {
            return Ok(Block::Cut);
        };
        if is_ruler(line) {
            rulers += 1;
        } else if rulers == 0 || !line.contains("Number") && !line.contains("Center") {
            return Ok(Block::Invalid);
        }
    }
    let mut elements = Vec::new();
    let mut positions = Vec::new();
    loop {
        let Some(line) = lines.next_line()? else {
            return Ok(Block::Cut);
        };
        if is_ruler(line) {
            break;
        }
        let fields: Vec<&str> = line.split_whitespace().collect();
        if !(5..=6).contains(&fields.len()) {
            return Ok(Block::Invalid);
        }
        let number = fields[1].parse::<i32>().ok();
        let position = parse_floats::<3>(&fields[fields.len() - 3..]);
        let (Some(number), Some(position)) = (number, position) else {
            return Ok(Block::Invalid);
        };
        // Dummy atoms of a Z-matrix are not atoms, and the other tables leave them out.
        let Ok(number) = u32::try_from(number) else {
            continue;
        };
        elements.push(Element::from_atomic_number(number).unwrap_or(Element::UNKNOWN));
        positions.push(position);
    }
    Ok(Block::Complete((elements, positions)))
}

/// Rows of `     1  C   -0.325032 ...` under a line of column names, up to the sum or total;
/// for each `(scheme, column)` the values of that column of numbers.
fn read_charges(
    lines: &mut Lines<impl BufRead>,
    columns: &[(&'static str, usize)],
) -> Result<Vec<(&'static str, Vec<f32>)>, ParseError> {
    let mut sets: Vec<(&'static str, Vec<f32>)> = columns
        .iter()
        .map(|&(scheme, _)| (scheme, Vec::new()))
        .collect();
    let mut started = false;
    while let Some(line) = lines.next_line()? {
        let fields: Vec<&str> = line.split_whitespace().collect();
        let is_row = fields.len() >= 3
            && fields[0].parse::<usize>().is_ok()
            && fields[1].chars().all(|c| c.is_ascii_alphabetic());
        if !is_row {
            if started {
                break;
            }
            // The line of column names.
            continue;
        }
        started = true;
        for ((_, values), &(_, column)) in sets.iter_mut().zip(columns) {
            if let Some(value) = fields.get(2 + column).and_then(|f| f.parse().ok()) {
                values.push(value);
            }
        }
    }
    Ok(sets)
}

fn is_ruler(line: &str) -> bool {
    let line = line.trim();
    line.len() > 10 && line.bytes().all(|b| b == b'-')
}

/// The rest of a block of up to three modes, after its "Frequencies --" line:
///
/// ```text
///  Red. masses --      1.0827                 1.0451                 1.0818
///  ...
///  IR Inten    --     62.3929                 2.7347                18.5994
///   Atom  AN      X      Y      Z        X      Y      Z        X      Y      Z
///      1   8     0.00   0.00  -0.07     0.00   0.00   0.05     0.00  -0.07   0.00
/// ```
///
/// `None` if the file ends inside it.
fn read_modes(
    lines: &mut Lines<impl BufRead>,
    frequencies: &[f64],
    atoms: usize,
) -> Result<Option<Vec<Mode>>, ParseError> {
    let count = frequencies.len();
    let mut intensities = vec![None; count];
    let mut activities = vec![None; count];
    loop {
        let Some(line) = lines.next_line()? else {
            return Ok(None);
        };
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("IR Inten") {
            let values = rest.trim_start().trim_start_matches('-').split_whitespace();
            for (slot, value) in intensities.iter_mut().zip(values) {
                *slot = value.parse::<f64>().ok().filter(|v| v.is_finite());
            }
        } else if let Some(rest) = trimmed.strip_prefix("Raman Activ") {
            let values = rest.trim_start().trim_start_matches('-').split_whitespace();
            for (slot, value) in activities.iter_mut().zip(values) {
                *slot = value.parse::<f64>().ok().filter(|v| v.is_finite());
            }
        } else if trimmed.starts_with("Atom") {
            break;
        } else if !trimmed.contains("--") {
            // Not part of this block after all.
            return Ok(Some(Vec::new()));
        }
    }

    let mut columns = vec![Vec::with_capacity(atoms * 3); count];
    for _ in 0..atoms {
        let Some(line) = lines.next_line()? else {
            return Ok(None);
        };
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.len() != 2 + 3 * count {
            return Ok(Some(Vec::new()));
        }
        for (column, values) in columns.iter_mut().zip(fields[2..].as_chunks::<3>().0) {
            column.extend(values.iter().map(|v| v.parse().unwrap_or(f32::NAN)));
        }
    }
    Ok(Some(
        frequencies
            .iter()
            .zip(intensities)
            .zip(activities)
            .zip(&columns)
            .filter_map(|(((&frequency, intensity), activity), column)| {
                let mut mode = mode(frequency, intensity, column)?;
                mode.raman_activity = activity;
                Some(mode)
            })
            .collect(),
    ))
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    const WATER_OPT_FREQ: &str = include_str!("../tests/data/water-opt-freq.gaussian.log");
    const XTB_G98: &str = include_str!("../tests/data/water.xtb-g98.out");

    fn parse(text: &str) -> Result<CalcResult, ParseError> {
        crate::open(Box::new(Cursor::new(text.as_bytes().to_vec())))
    }

    /// The first set of modes in the file.
    fn modes_of(text: &str) -> Vibrations {
        parse(text).unwrap().vibrations().next().unwrap().clone()
    }

    #[test]
    fn steps_use_the_standard_orientation() {
        let mut result = parse(WATER_OPT_FREQ).unwrap();
        assert_eq!(
            result.topology.elements,
            [Element(8), Element(1), Element(1)]
        );
        // Two optimisation steps, then the frequency job on the final geometry.
        assert_eq!(result.trajectory.num_frames(), 3);
        let first = result.trajectory.read_frame(0).unwrap();
        assert_eq!(first.positions[0], [0.0, 0.0, 0.1191]);
        assert_eq!(
            result.energies.unwrap(),
            [-76.3223845813, -76.3266639955, -76.3266640524]
        );
    }

    #[test]
    fn only_input_orientation_with_nosymm() {
        let text = WATER_OPT_FREQ.replace("Standard orientation:", "Something else:");
        let mut result = parse(&text).unwrap();
        assert_eq!(result.trajectory.num_frames(), 3);
        let first = result.trajectory.read_frame(0).unwrap();
        assert_eq!(first.positions[0], [0.0, 0.0, 0.117]);
    }

    #[test]
    fn frequencies_modes_and_intensities() {
        let vibrations = modes_of(WATER_OPT_FREQ);
        assert_eq!(vibrations.positions[1], [0.0, 0.759, -0.4669]);
        let frequencies: Vec<f64> = vibrations.modes.iter().map(|m| m.frequency).collect();
        assert_eq!(frequencies, [1638.4781, 3843.2201, 3949.1599]);
        assert_eq!(vibrations.modes[0].ir_intensity, Some(62.3929));
        assert_eq!(vibrations.modes[2].displacements[1], [0.0, 0.58, -0.4]);
    }

    #[test]
    fn the_optimization_and_then_the_frequency_job() {
        let result = parse(WATER_OPT_FREQ).unwrap();
        let sections: Vec<String> = result
            .sections
            .iter()
            .map(|section| match section {
                molviz_core::Section::Frames(set) => format!("{:?} {:?}", set.kind, set.frames),
                molviz_core::Section::Vibrations(v) => format!("modes at {:?}", v.frame),
            })
            .collect();
        assert_eq!(sections, ["Optimization [0, 1]", "modes at Some(2)"]);
    }

    #[test]
    fn charges_and_excited_states() {
        let block = " Mulliken charges:\n               1\n     1  O   -0.345678\n     2  H    0.172839\n\
                     \x20    3  H    0.172839\n Sum of Mulliken charges =  -0.00000\n\
                     \x20Mulliken charges with hydrogens summed into heavy atoms:\n               1\n\
                     \x20    1  O    0.000000\n\
                     \x20Hirshfeld charges, spin densities, dipoles, and CM5 charges using IRadAn=      4:\n\
                     \x20             Q-H        S-H        Dx         Dy         Dz        Q-CM5\n\
                     \x20    1  O   -0.30   0.0   0.0   0.0   0.0  -0.60\n\
                     \x20    2  H    0.15   0.0   0.0   0.0   0.0   0.30\n\
                     \x20    3  H    0.15   0.0   0.0   0.0   0.0   0.30\n\
                     \x20      Tot   0.00   0.0   0.0   0.0   0.0   0.00\n\
                     \x20Excited State   1:      Singlet-A      7.4815 eV  165.72 nm  f=0.0123  <S**2>=0.000\n\
                     \x20Excited State   2:      Singlet-A      9.1000 eV  136.25 nm  f=0.0800  <S**2>=0.000\n";
        let at = WATER_OPT_FREQ.find(" Low frequencies").unwrap();
        let text = format!("{}{block}{}", &WATER_OPT_FREQ[..at], &WATER_OPT_FREQ[at..]);
        let result = parse(&text).unwrap();
        let schemes: Vec<&str> = result.charges.iter().map(|c| c.scheme.as_str()).collect();
        assert_eq!(schemes, ["Mulliken", "Hirshfeld", "CM5"]);
        assert_eq!(result.charges[0].charges, [-0.345678, 0.172839, 0.172839]);
        assert_eq!(result.charges[2].charges, [-0.6, 0.3, 0.3]);
        let states = result.excitations.unwrap().states;
        assert_eq!(states.len(), 2);
        assert_eq!(states[1].energy_ev, 9.1);
        assert_eq!(states[1].oscillator_strength, 0.08);
    }

    #[test]
    fn hpmodes_table_is_skipped() {
        let vibrations = modes_of(WATER_OPT_FREQ);
        assert_eq!(vibrations.modes.len(), 3);
    }

    #[test]
    fn xtb_g98_output() {
        let result = parse(XTB_G98).unwrap();
        assert_eq!(result.trajectory.num_frames(), 1);
        let vibrations = result.vibrations().next().unwrap().clone();
        let frequencies: Vec<f64> = vibrations.modes.iter().map(|m| m.frequency).collect();
        assert_eq!(frequencies, [-35.12, 1539.86, 3640.29]);
        assert_eq!(vibrations.modes[1].displacements[0], [0.0, 0.0, -0.07]);
    }

    #[test]
    fn every_prefix_of_a_file_is_handled() {
        for end in (0..WATER_OPT_FREQ.len()).step_by(5) {
            if let Ok(result) = parse(&WATER_OPT_FREQ[..end]) {
                for v in result.vibrations() {
                    assert!(v.modes.iter().all(|m| m.displacements.len() == 3));
                }
            }
        }
    }
}
