//! ORCA writes the frequencies and the Cartesian eigenvectors to the Hessian file
//! even when the log only contains the thermal corrections. Skip the force constants:
//! they are a second, usually very large, matrix and are not displacements.
use std::io::{BufRead, BufReader};

use molviz_core::{CalcResult, Element, Mode, Section, Vibrations};
use molviz_vfs::{Entry, ReadSeek, Vfs};

use crate::{Format, ParseError, detect_file_format, steps::Steps};

const BOHR: f64 = 0.529_177_210_903;

fn invalid(section: &str) -> ParseError {
    ParseError::Data(format!("ORCA Hessian: missing or invalid {section}"))
}

fn number(field: &str) -> Option<f64> {
    field
        .replace(['D', 'd'], "E")
        .parse::<f64>()
        .ok()
        .filter(|n| n.is_finite())
}

fn row(
    lines: &mut impl Iterator<Item = std::io::Result<String>>,
    section: &str,
) -> Result<String, ParseError> {
    for line in lines {
        let line = line?;
        if !line.trim().is_empty() && !line.trim_start().starts_with('#') {
            return Ok(line);
        }
    }
    Err(invalid(section))
}

fn count(
    lines: &mut impl Iterator<Item = std::io::Result<String>>,
    section: &str,
) -> Result<usize, ParseError> {
    row(lines, section)?
        .trim()
        .parse::<usize>()
        .ok()
        .filter(|&n| n > 0)
        .ok_or_else(|| invalid(section))
}

fn normal_modes(
    lines: &mut impl Iterator<Item = std::io::Result<String>>,
) -> Result<Vec<Vec<[f32; 3]>>, ParseError> {
    let bad = || invalid("$normal_modes");
    let header = row(lines, "$normal_modes")?;
    let mut fields = header.split_whitespace();
    let size = fields
        .next()
        .and_then(|n| n.parse::<usize>().ok())
        .ok_or_else(bad)?;
    if size == 0
        || !size.is_multiple_of(3)
        || fields.next().and_then(|n| n.parse().ok()) != Some(size)
        || fields.next().is_some()
    {
        return Err(bad());
    }
    // Allocate only for rows actually read. A corrupt dimension must not cause
    // an allocation proportional to its square.
    let mut columns = Vec::new();
    while columns.len() < size {
        let header = row(lines, "$normal_modes")?;
        let first = columns.len();
        for field in header.split_whitespace() {
            if field.parse().ok() != Some(columns.len()) || columns.len() >= size {
                return Err(bad());
            }
            columns.push(Vec::new());
        }
        for r in 0..size {
            let line = row(lines, "$normal_modes")?;
            let mut fields = line.split_whitespace();
            if fields.next().and_then(|f| f.parse().ok()) != Some(r) {
                return Err(bad());
            }
            for column in &mut columns[first..] {
                let v = fields.next().and_then(number).ok_or_else(bad)? as f32;
                if !v.is_finite() {
                    return Err(bad());
                }
                if r % 3 == 0 {
                    column.push([0.0; 3]);
                }
                column[r / 3][r % 3] = v;
            }
            if fields.next().is_some() {
                return Err(bad());
            }
        }
    }
    Ok(columns)
}

pub(crate) fn open(file: Box<dyn ReadSeek>) -> Result<CalcResult, ParseError> {
    let mut lines = BufReader::new(file).lines();
    let mut elements = Vec::new();
    let mut positions = Vec::new();
    let mut frequencies = Vec::new();
    let mut columns = Vec::new();
    let mut infrared = Vec::new();
    let mut raman = Vec::new();
    while let Some(line) = lines.next() {
        let line = line?;
        let section = line.trim();
        let bad = || invalid(section);
        match section {
            "$atoms" => {
                let n = count(&mut lines, section)?;
                for _ in 0..n {
                    let line = row(&mut lines, section)?;
                    let mut fields = line.split_whitespace();
                    let symbol = fields.next().ok_or_else(bad)?.trim_end_matches(':');
                    elements.push(Element::from_symbol(symbol).ok_or_else(bad)?);
                    fields.next().and_then(number).ok_or_else(bad)?; // isotope mass
                    let mut position = [0.; 3];
                    for coord in &mut position {
                        *coord = (fields.next().and_then(number).ok_or_else(bad)? * BOHR) as f32;
                        if !coord.is_finite() {
                            return Err(bad());
                        }
                    }
                    positions.push(position);
                }
            }
            "$vibrational_frequencies" => {
                let n = count(&mut lines, section)?;
                for i in 0..n {
                    let line = row(&mut lines, section)?;
                    let mut fields = line.split_whitespace();
                    if fields.next().and_then(|f| f.parse().ok()) != Some(i) {
                        return Err(bad());
                    }
                    frequencies.push(fields.next().and_then(number).ok_or_else(bad)?);
                }
            }
            "$normal_modes" => columns = normal_modes(&mut lines)?,
            "$ir_spectrum" | "$raman_spectrum" => {
                let n = count(&mut lines, section)?;
                for _ in 0..n {
                    let line = row(&mut lines, section)?;
                    let fields: Vec<_> = line.split_whitespace().map(number).collect();
                    let Some(&Some(freq)) = fields.first() else {
                        return Err(bad());
                    };
                    if section == "$raman_spectrum" {
                        raman.push((freq, fields.get(1).copied().flatten()));
                    } else {
                        // Five columns: wavenumber, T**2 (a.u.), TX, TY, TZ.
                        // Convert to km/mol with 4π² α N_A a₀² / 30 for cm⁻¹.
                        // Newer extended tables carry Int directly after eps.
                        let intensity = match fields.as_slice() {
                            [_, Some(t2), _, _, _] if freq > 0. && *t2 >= 0. => {
                                Some(16.194_106 * freq * t2)
                            }
                            [_, _, int, _, _, _, ..] => *int,
                            _ => None,
                        };
                        infrared.push((freq, intensity.filter(|v| v.is_finite())));
                    }
                }
            }
            _ => {}
        }
    }
    if elements.is_empty() {
        return Err(invalid("$atoms"));
    }
    if !frequencies.is_empty() && frequencies.len() != elements.len() * 3 {
        return Err(invalid("$vibrational_frequencies dimensions"));
    }
    if !columns.is_empty() && columns.len() != frequencies.len() {
        return Err(invalid("$normal_modes dimensions"));
    }
    let mut steps = Steps::default();
    let frame = steps.push(elements, positions.clone());
    let mut modes = Vec::new();
    let mut columns = columns.into_iter();
    for (i, frequency) in frequencies.into_iter().enumerate() {
        let displacements = columns.next().unwrap_or_default();
        if frequency.abs() <= 1e-3 {
            continue;
        }
        let value = |table: &[(f64, Option<f64>)]| {
            table
                .get(i)
                .filter(|(f, _)| (frequency - f).abs() <= 0.02)
                .and_then(|&(_, v)| v)
        };
        modes.push(Mode {
            frequency,
            displacements,
            ir_intensity: value(&infrared),
            raman_activity: value(&raman),
        });
    }
    steps.add_vibrations(Vibrations {
        positions,
        frame,
        modes,
    });
    steps.finish()
}

/// The final job.hess and the periodic job.001.hess, job.002.hess, ... .
pub(crate) fn belongs_to(job: &str, name: &str) -> bool {
    let Some((base, ext)) = name.rsplit_once('.') else {
        return false;
    };
    ext.eq_ignore_ascii_case("hess")
        && (base.eq_ignore_ascii_case(job)
            || base.rsplit_once('.').is_some_and(|(stem, index)| {
                stem.eq_ignore_ascii_case(job)
                    && !index.is_empty()
                    && index.bytes().all(|b| b.is_ascii_digit())
            }))
}

pub(crate) fn candidates<'a>(path: &str, neighbours: &'a [Entry]) -> Vec<&'a Entry> {
    let name = path.rsplit('/').next().unwrap_or(path);
    let job = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
    let mut files: Vec<_> = neighbours
        .iter()
        .filter(|e| belongs_to(job, e.path.rsplit('/').next().unwrap_or(&e.path)))
        .collect();
    // Always try the final file first. Bound aggregate work for large projects.
    files.sort_by_key(|e| std::cmp::Reverse(e.path.to_ascii_lowercase()));
    let mut budget = 128u64 << 20;
    files.retain(|e| {
        if e.size > budget {
            return false;
        }
        budget -= e.size;
        true
    });
    files.truncate(128);
    files
}

/// The Hessian is often translated to its centre of mass. Matching relative
/// positions preserves orientation, which is essential for the displacement vectors.
fn matching_frame(
    result: &mut CalcResult,
    positions: &[[f32; 3]],
) -> Option<(usize, Vec<[f32; 3]>)> {
    let mut best = 2e-5_f32;
    let mut matched = None;
    for i in (0..result.trajectory.num_frames()).rev() {
        let Ok(frame) = result.trajectory.read_frame(i) else {
            continue;
        };
        if frame.positions.len() != positions.len() || positions.is_empty() {
            continue;
        }
        let mut error = 0.0_f32;
        for (a, b) in frame.positions.iter().zip(positions) {
            for j in 0..3 {
                let offset = frame.positions[0][j] - positions[0][j];
                error = error.max((a[j] - b[j] - offset).abs());
            }
            if error >= best {
                break;
            }
        }
        if error < best {
            best = error;
            matched = Some((i, frame.positions));
        }
    }
    matched
}

pub(crate) fn attach(vfs: &dyn Vfs, path: &str, neighbours: &[Entry], result: &mut CalcResult) {
    for entry in candidates(path, neighbours) {
        let Ok(mut file) = vfs.open(&entry.path) else {
            continue;
        };
        if detect_file_format(file.as_mut()).ok().flatten() != Some(Format::OrcaHessian) {
            continue;
        }
        let Ok(hess) = open(file) else { continue };
        if result.topology.elements != hess.topology.elements {
            continue;
        }
        let Some(mut set) = hess.sections.into_iter().find_map(|s| match s {
            Section::Vibrations(v) => Some(v),
            _ => None,
        }) else {
            continue;
        };
        let Some((frame, positions)) = matching_frame(result, &set.positions) else {
            result
                .companion_notes
                .push(format!("Skipped {} (different geometry).", entry.path));
            continue;
        };
        set.positions = positions;
        set.frame = Some(frame);
        let same = result.sections.iter_mut().find_map(|s| match s {
            Section::Vibrations(v) if v.frame == Some(frame) => Some(v),
            _ => None,
        });
        if let Some(old) = same {
            // The output may include Raman data but lack vectors. Merge by
            // mode number only when the two frequency tables agree to print
            // precision. Never pair modes on the basis of geometry alone.
            let same_modes = old.modes.len() == set.modes.len()
                && old
                    .modes
                    .iter()
                    .zip(&set.modes)
                    .all(|(a, b)| (a.frequency - b.frequency).abs() <= 0.02);
            if same_modes {
                for (report, hess) in old.modes.iter_mut().zip(&mut set.modes) {
                    let ir = report.ir_intensity.or(hess.ir_intensity);
                    let raman = report.raman_activity.or(hess.raman_activity);
                    report.ir_intensity = ir;
                    hess.ir_intensity = ir;
                    report.raman_activity = raman;
                    hess.raman_activity = raman;
                    if hess.displacements.is_empty() && !report.displacements.is_empty() {
                        hess.displacements.clone_from(&report.displacements);
                    }
                }
            }
            if old.modes.iter().all(|m| !m.displacements.is_empty()) {
                continue;
            }
            if !same_modes && set.modes.iter().all(|m| m.displacements.is_empty()) {
                continue;
            }
            *old = set;
        } else {
            let at = result
                .sections
                .iter()
                .position(|s| matches!(s, Section::Vibrations(v) if v.frame > Some(frame)))
                .unwrap_or(result.sections.len());
            result.sections.insert(at, Section::Vibrations(set));
        }
        result.companion_notes.push(format!(
            "Frequencies at frame {}: {}",
            frame + 1,
            entry.path
        ));
    }
}
