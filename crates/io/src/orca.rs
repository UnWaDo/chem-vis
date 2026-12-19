//! ORCA output: the geometry of every step with its energy, frequencies and normal modes.

use std::io::{BufRead, BufReader};

use molviz_core::{CalcResult, Element, Excitation, Mode, Vibrations};
use molviz_vfs::ReadSeek;

use crate::ParseError;
use crate::steps::{Block, Geometry, Steps, mode};
use crate::text::{Lines, parse_floats};

/// Lines before the data of a section that may be skipped, such as explanations and rulers.
const MAX_PREAMBLE: usize = 12;

pub(crate) fn looks_like_orca(head: &str) -> bool {
    head.contains("O   R   C   A")
}

enum Section {
    Geometry,
    Energy(f64),
    /// "GEOMETRY OPTIMIZATION CYCLE   3"; the first cycle starts an optimization.
    OptimizationCycle(u32),
    ScanStep,
    Frequencies,
    ThermalFrequency(f64),
    NormalModes,
    IrSpectrum,
    RamanSpectrum,
    Charges(&'static str),
    Absorption,
}

fn section(line: &str) -> Option<Section> {
    let line = line.trim();
    match line {
        "CARTESIAN COORDINATES (ANGSTROEM)" => return Some(Section::Geometry),
        "VIBRATIONAL FREQUENCIES" => return Some(Section::Frequencies),
        "NORMAL MODES" => return Some(Section::NormalModes),
        "IR SPECTRUM" => return Some(Section::IrSpectrum),
        "RAMAN SPECTRUM" => return Some(Section::RamanSpectrum),
        "MULLIKEN ATOMIC CHARGES" | "MULLIKEN ATOMIC CHARGES AND SPIN POPULATIONS" => {
            return Some(Section::Charges("Mulliken"));
        }
        "LOEWDIN ATOMIC CHARGES" | "LOEWDIN ATOMIC CHARGES AND SPIN POPULATIONS" => {
            return Some(Section::Charges("Loewdin"));
        }
        "CHELPG Charges" => return Some(Section::Charges("CHELPG")),
        "ABSORPTION SPECTRUM VIA TRANSITION ELECTRIC DIPOLE MOMENTS" => {
            return Some(Section::Absorption);
        }
        _ => {}
    }
    if let Some(rest) = line.strip_prefix("FINAL SINGLE POINT ENERGY") {
        return rest.trim().parse().ok().map(Section::Energy);
    }
    if let Some(rest) = line.strip_prefix("freq.") {
        let (value, _) = rest.split_once("E(vib)")?;
        return value
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite())
            .map(Section::ThermalFrequency);
    }
    // In a box of stars, as "*   GEOMETRY OPTIMIZATION CYCLE   1   *".
    let inner = line.strip_prefix('*')?.trim_end_matches('*').trim();
    if inner.starts_with("RELAXED SURFACE SCAN STEP") {
        return Some(Section::ScanStep);
    }
    let cycle = inner.strip_prefix("GEOMETRY OPTIMIZATION CYCLE")?;
    cycle.trim().parse().ok().map(Section::OptimizationCycle)
}

/// A set of frequencies as it is being read; ORCA prints the parts in separate sections.
struct PendingVibrations {
    frame: Option<usize>,
    frequencies: Vec<f64>,
    columns: Vec<Vec<f32>>,
    intensities: Vec<(usize, f64)>,
    activities: Vec<(usize, f64)>,
}

impl PendingVibrations {
    fn finish(self, steps: &mut Steps) {
        let Some(frame) = self.frame else {
            return;
        };
        let dimension = steps.positions(frame).len() * 3;
        if self.frequencies.len() != dimension {
            return;
        }
        let modes = self
            .frequencies
            .iter()
            .enumerate()
            // The six (or five) of translation and rotation.
            .filter(|(_, frequency)| frequency.is_finite() && frequency.abs() > 1e-3)
            .map(|(index, &frequency)| {
                let intensity = self
                    .intensities
                    .iter()
                    .find(|(i, _)| *i == index)
                    .map(|&(_, v)| v);
                let mut mode = self
                    .columns
                    .get(index)
                    .filter(|column| column.len() == dimension)
                    .and_then(|column| mode(frequency, intensity, column))
                    .unwrap_or(Mode {
                        frequency,
                        ir_intensity: intensity,
                        ..Mode::default()
                    });
                mode.raman_activity = self
                    .activities
                    .iter()
                    .find(|(i, _)| *i == index)
                    .map(|&(_, v)| v);
                mode
            })
            .collect();
        steps.add_vibrations(Vibrations {
            positions: steps.positions(frame).to_vec(),
            frame: Some(frame),
            modes,
        });
    }
}

pub(crate) fn open(file: Box<dyn ReadSeek>) -> Result<CalcResult, ParseError> {
    let mut lines = Lines::with_summary(BufReader::new(file), crate::Format::Orca);
    let mut steps = Steps::default();
    let mut pending: Option<PendingVibrations> = None;
    let mut thermal = std::collections::BTreeMap::<usize, Vec<Mode>>::new();
    let mut previous_thermal = false;

    while let Some(line) = lines.next_line()? {
        let section = section(line);
        let continued = previous_thermal;
        previous_thermal = matches!(section, Some(Section::ThermalFrequency(_)));
        match section {
            None => {}
            Some(Section::Geometry) => match read_geometry(&mut lines)? {
                Block::Complete((elements, positions)) => {
                    steps.push(elements, positions);
                }
                Block::Invalid => {}
                Block::Cut => break,
            },
            Some(Section::Energy(energy)) => steps.set_energy(energy),
            Some(Section::OptimizationCycle(1)) => steps.begin_optimization(),
            Some(Section::OptimizationCycle(_)) => steps.in_optimization(),
            Some(Section::ScanStep) => steps.mark_scan(),
            Some(Section::ThermalFrequency(frequency)) => {
                if let Some(frame) = steps.last_frame() {
                    let modes = thermal.entry(frame).or_default();
                    // Repeated temperatures print the very same list.
                    if !continued {
                        modes.clear();
                    }
                    modes.push(Mode {
                        frequency,
                        ..Mode::default()
                    });
                }
            }
            Some(Section::Frequencies) => {
                if let Some(done) = pending.take() {
                    done.finish(&mut steps);
                }
                pending = Some(PendingVibrations {
                    frame: steps.last_frame(),
                    frequencies: read_frequencies(&mut lines)?,
                    columns: Vec::new(),
                    intensities: Vec::new(),
                    activities: Vec::new(),
                });
            }
            Some(Section::NormalModes) => {
                if let Some(pending) = &mut pending
                    && let Some(frame) = pending.frame
                    && pending.frequencies.len() == steps.positions(frame).len() * 3
                {
                    pending.columns = read_normal_modes(&mut lines, pending.frequencies.len())?;
                }
            }
            Some(Section::IrSpectrum) => {
                if let Some(pending) = &mut pending {
                    pending.intensities = read_ir_spectrum(&mut lines)?;
                }
            }
            Some(Section::RamanSpectrum) => {
                if let Some(pending) = &mut pending {
                    pending.activities = read_raman_spectrum(&mut lines)?;
                }
            }
            Some(Section::Charges(scheme)) => {
                let charges = read_charges(&mut lines)?;
                steps.set_charges(scheme, charges);
            }
            Some(Section::Absorption) => {
                let states = read_absorption(&mut lines)?;
                steps.set_excitations(states);
            }
        }
    }
    if let Some(done) = pending {
        done.finish(&mut steps);
    }
    for (frame, modes) in thermal {
        if !steps.has_vibrations(frame) {
            steps.add_vibrations(Vibrations {
                positions: steps.positions(frame).to_vec(),
                frame: Some(frame),
                modes,
            });
        }
    }
    let mut result = steps.finish()?;
    result.summary = lines.take_summary();
    Ok(result)
}

/// Atom lines like `C  0.000  1.396  0.000` after a ruler, up to a blank line.
fn read_geometry(lines: &mut Lines<impl BufRead>) -> Result<Block<Geometry>, ParseError> {
    if lines.next_line()?.is_none() {
        return Ok(Block::Cut);
    }
    let mut elements = Vec::new();
    let mut positions = Vec::new();
    let mut valid = true;
    loop {
        let Some(line) = lines.next_line()? else {
            return Ok(Block::Cut);
        };
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.is_empty() {
            break;
        }
        // Ghost atoms are written with a colon, as in "H:".
        let element = Element::from_symbol(fields[0].trim_end_matches(':'));
        match (element, parse_floats::<3>(&fields[1..])) {
            (Some(element), Some(position)) if valid => {
                elements.push(element);
                positions.push(position);
            }
            _ => valid = false,
        }
    }
    Ok(if valid {
        Block::Complete((elements, positions))
    } else {
        Block::Invalid
    })
}

/// Lines like `   6:      1638.48 cm**-1`, with imaginary ones negative.
fn read_frequencies(lines: &mut Lines<impl BufRead>) -> Result<Vec<f64>, ParseError> {
    let mut frequencies = Vec::new();
    let mut skipped = 0;
    while let Some(line) = lines.next_line()? {
        let value = line.split_once(':').and_then(|(index, rest)| {
            index.trim().parse::<usize>().ok()?;
            rest.split_whitespace().next()?.parse::<f64>().ok()
        });
        match value {
            Some(value) => frequencies.push(value),
            None if !frequencies.is_empty() => break,
            None if skipped < MAX_PREAMBLE => skipped += 1,
            None => break,
        }
    }
    Ok(frequencies)
}

/// The 3N × 3N table of displacements, printed six columns at a time under a row of column
/// numbers. Grow columns only as actual rows arrive. A truncated log may still
/// contain useful frequencies, even if a whole block of vectors is missing.
fn read_normal_modes(
    lines: &mut Lines<impl BufRead>,
    size: usize,
) -> Result<Vec<Vec<f32>>, ParseError> {
    let mut columns = vec![Vec::new(); size];
    let mut started = false;
    let mut skipped = 0;
    'blocks: while let Some(line) = lines.next_line()? {
        let header: Option<Vec<usize>> = line.split_whitespace().map(|f| f.parse().ok()).collect();
        let header = header.filter(|h| !h.is_empty() && h.iter().all(|&c| c < size));
        let Some(header) = header else {
            if line.trim().is_empty() {
                continue;
            }
            if started || skipped >= MAX_PREAMBLE {
                break;
            }
            skipped += 1;
            continue;
        };
        started = true;
        let mut rows = 0;
        while rows < size {
            let Some(line) = lines.next_line()? else {
                break 'blocks;
            };
            let fields: Vec<&str> = line.split_whitespace().collect();
            let row = fields.first().and_then(|f| f.parse::<usize>().ok());
            // With symmetry, ORCA 6 puts the irreps, as in "1-Au", under the column numbers.
            if row.is_none() && rows == 0 && fields.len() == header.len() {
                continue;
            }
            let (Some(row), true) = (row, fields.len() == header.len() + 1) else {
                break 'blocks;
            };
            if row != rows {
                break 'blocks;
            }
            for (&column, field) in header.iter().zip(&fields[1..]) {
                if columns[column].len() != row {
                    break 'blocks;
                }
                columns[column].push(field.parse().unwrap_or(f32::NAN));
            }
            rows += 1;
        }
        if header.last() == size.checked_sub(1).as_ref() {
            break;
        }
    }
    Ok(columns)
}

/// Lines like `   0 C :    0.184923` (with a spin population after it in open shells), or
/// `  0   O   :      -0.712` for CHELPG.
fn read_charges(lines: &mut Lines<impl BufRead>) -> Result<Vec<f32>, ParseError> {
    let mut charges = Vec::new();
    let mut skipped = 0;
    while let Some(line) = lines.next_line()? {
        let value = line.split_once(':').and_then(|(atom, rest)| {
            atom.split_whitespace().next()?.parse::<usize>().ok()?;
            rest.split_whitespace().next()?.parse::<f32>().ok()
        });
        match value {
            Some(value) => charges.push(value),
            None if !charges.is_empty() => break,
            None if skipped < MAX_PREAMBLE => skipped += 1,
            None => break,
        }
    }
    Ok(charges)
}

/// Electron volts in a wavenumber.
const EV_PER_CM: f64 = 1.0 / 8065.544;

/// The table of transitions: ORCA 5 gives state, energy in cm-1, wavelength in nm and oscillator
/// strength; ORCA 6 names the transition, as `0-1A  ->  1-1A`, and gives the energy in eV first.
fn read_absorption(lines: &mut Lines<impl BufRead>) -> Result<Vec<Excitation>, ParseError> {
    let mut states = Vec::new();
    let mut skipped = 0;
    while let Some(line) = lines.next_line()? {
        let fields: Vec<&str> = line.split_whitespace().collect();
        let number = |i: usize| fields.get(i).and_then(|f| f.parse::<f64>().ok());
        let state = if fields.get(1) == Some(&"->") {
            (|| {
                Some(Excitation {
                    energy_ev: number(3)?,
                    wavelength_nm: number(5)?,
                    oscillator_strength: number(6)?,
                })
            })()
        } else if fields.first().is_some_and(|f| f.parse::<u32>().is_ok()) {
            (|| {
                Some(Excitation {
                    energy_ev: number(1)? * EV_PER_CM,
                    wavelength_nm: number(2)?,
                    oscillator_strength: number(3)?,
                })
            })()
        } else {
            None
        };
        match state {
            Some(state) => states.push(state),
            None if !states.is_empty() => break,
            None if skipped < MAX_PREAMBLE => skipped += 1,
            None => break,
        }
    }
    Ok(states)
}

/// `   6:   1638.48   0.012345   62.39  0.003829  ( ... )`: intensities in km/mol by mode number.
/// Older versions print no km/mol column, and then there is nothing to read.
fn read_ir_spectrum(lines: &mut Lines<impl BufRead>) -> Result<Vec<(usize, f64)>, ParseError> {
    let mut intensities = Vec::new();
    let mut has_intensity = false;
    let mut skipped = 0;
    while let Some(line) = lines.next_line()? {
        has_intensity |= line.contains("km/mol");
        let entry = line.split_once(':').and_then(|(index, rest)| {
            let index = index.trim().parse::<usize>().ok()?;
            let value = rest.split_whitespace().nth(2)?.parse::<f64>().ok()?;
            Some((index, value))
        });
        match entry {
            Some(entry) if has_intensity => intensities.push(entry),
            Some(_) => break,
            None if !intensities.is_empty() => break,
            None if skipped < MAX_PREAMBLE => skipped += 1,
            None => break,
        }
    }
    Ok(intensities)
}

/// Activities are a separate observable from IR intensities; ORCA labels their column
/// "Activity" and prints frequency, activity, then depolarization ratio after the colon.
fn read_raman_spectrum(lines: &mut Lines<impl BufRead>) -> Result<Vec<(usize, f64)>, ParseError> {
    let mut activities = Vec::new();
    let mut has_activity = false;
    let mut skipped = 0;
    while let Some(line) = lines.next_line()? {
        has_activity |= line.to_ascii_lowercase().contains("activity");
        let entry = line.split_once(':').and_then(|(index, rest)| {
            let index = index.trim().parse::<usize>().ok()?;
            let value = rest.split_whitespace().nth(1)?.parse::<f64>().ok().filter(|v| v.is_finite())?;
            Some((index, value))
        });
        match entry {
            Some(entry) if has_activity => activities.push(entry),
            Some(_) => break,
            None if !activities.is_empty() => break,
            None if skipped < MAX_PREAMBLE => skipped += 1,
            None => break,
        }
    }
    Ok(activities)
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    const WATER_OPT_FREQ: &str = include_str!("../tests/data/water-opt-freq.orca.out");

    fn parse(text: &str) -> Result<CalcResult, ParseError> {
        crate::open(Box::new(Cursor::new(text.as_bytes().to_vec())))
    }

    /// The first set of modes in the file.
    fn modes_of(text: &str) -> Vibrations {
        parse(text).unwrap().vibrations().next().unwrap().clone()
    }

    #[test]
    fn optimisation_steps_and_energies() {
        let mut result = parse(WATER_OPT_FREQ).unwrap();
        assert_eq!(
            result.topology.elements,
            [Element(8), Element(1), Element(1)]
        );
        assert_eq!(result.topology.bonds.len(), 2);
        assert_eq!(result.trajectory.num_frames(), 3);
        let last = result.trajectory.read_frame(2).unwrap();
        assert_eq!(last.positions[1], [0.0, 0.759_02, -0.466_95]);
        let energies = result.energies.unwrap();
        assert_eq!(
            energies,
            [-76.322_384_581_3, -76.326_663_995_5, -76.326_664_052_4]
        );
    }

    #[test]
    fn frequencies_and_modes() {
        let vibrations = modes_of(WATER_OPT_FREQ);
        assert_eq!(vibrations.positions[1], [0.0, 0.759_02, -0.466_95]);
        let frequencies: Vec<f64> = vibrations.modes.iter().map(|m| m.frequency).collect();
        assert_eq!(frequencies, [1638.48, 3843.22, 3949.16]);
        let intensities: Vec<_> = vibrations.modes.iter().map(|m| m.ir_intensity).collect();
        assert_eq!(intensities, [Some(62.39), Some(2.73), Some(18.6)]);
        let bend = &vibrations.modes[0].displacements;
        assert_eq!(bend[0], [0.0, 0.0, -0.069_313]);
        assert_eq!(bend[2], [0.0, -0.427_734, 0.550_098]);
        assert_eq!(
            vibrations.modes[2].displacements[1],
            [0.0, 0.551_127, -0.437_437]
        );
    }

    fn sections(result: &CalcResult) -> Vec<String> {
        result
            .sections
            .iter()
            .map(|section| match section {
                molviz_core::Section::Frames(set) => format!("{:?} {:?}", set.kind, set.frames),
                molviz_core::Section::Vibrations(v) => format!("modes at {:?}", v.frame),
            })
            .collect()
    }

    #[test]
    fn an_optimization_and_its_frequencies() {
        let result = parse(WATER_OPT_FREQ).unwrap();
        assert_eq!(
            sections(&result),
            ["Optimization [0, 1, 2]", "modes at Some(2)"]
        );
    }

    #[test]
    fn frequencies_at_the_start_of_a_ts_search_too() {
        // As with Calc_Hess: frequencies after the first cycle, and again at the end.
        let start = WATER_OPT_FREQ
            .find("-----------------------\nVIBRATIONAL")
            .unwrap();
        let end = WATER_OPT_FREQ.find("* The epsilon").unwrap();
        let first_energy = WATER_OPT_FREQ.find("FINAL SINGLE POINT ENERGY").unwrap();
        let after_first = first_energy + WATER_OPT_FREQ[first_energy..].find('\n').unwrap() + 1;
        let text = format!(
            "{}{}{}",
            &WATER_OPT_FREQ[..after_first],
            &WATER_OPT_FREQ[start..end],
            &WATER_OPT_FREQ[after_first..]
        );
        let result = parse(&text).unwrap();
        assert_eq!(
            sections(&result),
            [
                "Optimization [0, 1, 2]",
                "modes at Some(0)",
                "modes at Some(2)"
            ]
        );
        let first = result.vibrations().next().unwrap();
        assert_eq!(first.positions[1], [0.0, 0.757, -0.469]);
    }

    #[test]
    fn a_relaxed_scan() {
        let step = |n: usize, z: f32| {
            format!(
                "*   RELAXED SURFACE SCAN STEP  {n}   *\n\
                 *   GEOMETRY OPTIMIZATION CYCLE   1   *\n\
                 CARTESIAN COORDINATES (ANGSTROEM)\n---\n  H 0 0 0\n  H 0 0 {z}\n\n\
                 FINAL SINGLE POINT ENERGY  -1.1\n\
                 *   GEOMETRY OPTIMIZATION CYCLE   2   *\n\
                 CARTESIAN COORDINATES (ANGSTROEM)\n---\n  H 0 0 0\n  H 0 0 {z}1\n\n\
                 FINAL SINGLE POINT ENERGY  -1.2\n"
            )
        };
        let text = format!("* O   R   C   A *\n{}{}", step(1, 0.7), step(2, 0.8));
        let result = parse(&text).unwrap();
        assert_eq!(
            sections(&result),
            ["Scan [1, 3]", "Optimization [0, 1]", "Optimization [2, 3]"]
        );
    }

    /// The fixture with `block` after the energy of the final geometry.
    fn with_block(block: &str) -> String {
        let at = WATER_OPT_FREQ
            .find("-----------------------\nVIBRATIONAL")
            .unwrap();
        format!(
            "{}{block}\n{}",
            &WATER_OPT_FREQ[..at],
            &WATER_OPT_FREQ[at..]
        )
    }

    #[test]
    fn charges_of_several_schemes() {
        let text = with_block(
            "-----------------------\nMULLIKEN ATOMIC CHARGES\n-----------------------\n\
             \x20  0 O :   -0.345678\n   1 H :    0.172839\n   2 H :    0.172839\n\
             Sum of atomic charges:   -0.0000000\n\n\
             ----------------------\nLOEWDIN ATOMIC CHARGES\n----------------------\n\
             \x20  0 O :   -0.2\n   1 H :    0.1\n   2 H :    0.1\n\n\
             CHELPG Charges\n--------------------------------\n  0   O   :      -0.712\n\
             \x20 1   H   :       0.356\n  2   H   :       0.356\n--------------------------------\n",
        );
        let result = parse(&text).unwrap();
        let schemes: Vec<&str> = result.charges.iter().map(|c| c.scheme.as_str()).collect();
        assert_eq!(schemes, ["Mulliken", "Loewdin", "CHELPG"]);
        assert_eq!(result.charges[0].charges, [-0.345678, 0.172839, 0.172839]);
        assert_eq!(result.charges[2].charges[0], -0.712);
        assert_eq!(result.charges[0].frame, Some(2));
    }

    #[test]
    fn absorption_of_orca_5_and_6() {
        let orca5 = with_block(
            "         ABSORPTION SPECTRUM VIA TRANSITION ELECTRIC DIPOLE MOMENTS\n\
             -----------------------------------------------------------------------------\n\
             State   Energy    Wavelength  fosc         T2        TX        TY        TZ\n\
             \x20       (cm-1)      (nm)                 (au**2)    (au)      (au)      (au)\n\
             -----------------------------------------------------------------------------\n\
             \x20  1   24641.3    405.8   0.000791966   0.01058   0.05392  -0.07987   0.03597\n\
             \x20  2   28521.5    350.6   0.010391551   0.11995  -0.23939  -0.21754  -0.12374\n\n",
        );
        let states = parse(&orca5).unwrap().excitations.unwrap().states;
        assert_eq!(states.len(), 2);
        assert!((states[0].energy_ev - 3.0551).abs() < 1e-3);
        assert_eq!(
            (states[1].wavelength_nm, states[1].oscillator_strength),
            (350.6, 0.010391551)
        );

        let orca6 = with_block(
            "                     ABSORPTION SPECTRUM VIA TRANSITION ELECTRIC DIPOLE MOMENTS\n\
             ---------------------------------------------------------------------------\n\
             \x20    Transition      Energy     Energy  Wavelength fosc(D2)      D2\n\
             \x20                     (eV)      (cm-1)    (nm)                 (au**2)\n\
             ---------------------------------------------------------------------------\n\
             \x20 0-1A  ->  1-1A    2.114642   17055.7   586.3   2.193328265  42.33590\n\n",
        );
        let states = parse(&orca6).unwrap().excitations.unwrap().states;
        assert_eq!(states.len(), 1);
        assert_eq!(states[0].energy_ev, 2.114642);
        assert_eq!(states[0].wavelength_nm, 586.3);
    }

    #[test]
    fn orca_6_symmetry_labels() {
        let text = WATER_OPT_FREQ
            .replace(
                "   6:      1638.48 cm**-1",
                "   6:      1638.48 cm**-1    1-A1",
            )
            .replace(
                "                  6          7          8    \n",
                "                  6          7          8    \n               1-A1       2-A1       1-B2\n",
            );
        let vibrations = modes_of(&text);
        assert_eq!(vibrations.modes.len(), 3);
        assert_eq!(vibrations.modes[0].frequency, 1638.48);
    }

    #[test]
    fn imaginary_mode_is_negative() {
        let text = WATER_OPT_FREQ.replace("1638.48 cm**-1", "-412.07 cm**-1 ***imaginary mode***");
        let vibrations = modes_of(&text);
        assert_eq!(vibrations.modes[0].frequency, -412.07);
    }

    #[test]
    fn a_cut_file_keeps_what_was_written() {
        let cut = WATER_OPT_FREQ.find("NORMAL MODES").unwrap() + 200;
        let result = parse(&WATER_OPT_FREQ[..cut]).unwrap();
        assert_eq!(result.trajectory.num_frames(), 3);
        let partial = result.vibrations().next().unwrap();
        assert_eq!(partial.modes.len(), 3);
        assert!(partial.modes.iter().all(|m| m.displacements.is_empty()));

        for end in (0..WATER_OPT_FREQ.len()).step_by(7) {
            if let Ok(result) = parse(&WATER_OPT_FREQ[..end]) {
                for v in result.vibrations() {
                    assert!(
                        v.modes
                            .iter()
                            .all(|m| matches!(m.displacements.len(), 0 | 3))
                    );
                }
            }
        }
    }
}
