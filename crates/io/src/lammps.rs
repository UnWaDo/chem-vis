//! LAMMPS: data files (topology and one geometry), dump files (trajectories) and log.lammps
//! (thermodynamic output). Atoms are ordered by their ids, so that a data file and a dump of the
//! same system agree.

use std::collections::{BTreeMap, HashMap};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};

use molviz_core::{
    CalcResult, Cell, Element, Frame, FrameClock, InMemoryTrajectory, Series, SeriesAxis,
    SourceError, Topology, TrajectorySource, TypeInfo, TypeMap,
};
use molviz_vfs::ReadSeek;

use crate::ParseError;
use crate::text::Lines;

/// The types and what the data file says about them, for the type map.
pub type TypeTable = BTreeMap<u32, TypeInfo>;

pub(crate) fn looks_like_data(head: &str) -> bool {
    let mut lines = head.lines().skip(1).map(str::trim);
    let header: Vec<&str> = lines.by_ref().take(30).collect();
    let has = |keyword: &str| {
        header.iter().any(|line| {
            let mut words = line.split_whitespace();
            words.next().is_some_and(|n| n.parse::<u64>().is_ok())
                && words.collect::<Vec<_>>().join(" ") == keyword
        })
    };
    has("atoms") && has("atom types")
}

pub(crate) fn looks_like_dump(head: &str) -> bool {
    head.trim_start().starts_with("ITEM: TIMESTEP")
}

pub(crate) fn looks_like_log(head: &str) -> bool {
    head.trim_start().starts_with("LAMMPS (")
}

fn malformed(message: impl Into<String>) -> ParseError {
    ParseError::Malformed {
        line: 0,
        message: message.into(),
    }
}

/// A box from its bounds and tilts.
fn box_cell(lo: [f64; 3], hi: [f64; 3], tilt: [f64; 3]) -> Cell {
    let [xy, xz, yz] = tilt;
    let vectors = [
        [hi[0] - lo[0], 0.0, 0.0],
        [xy, hi[1] - lo[1], 0.0],
        [xz, yz, hi[2] - lo[2]],
    ];
    Cell {
        origin: lo.map(|x| x as f32),
        vectors: vectors.map(|v| v.map(|x| x as f32)),
    }
}

// ---------------------------------------------------------------------------------------------
// Data files

/// What a data file holds about its atoms.
pub(crate) struct DataFile {
    pub(crate) topology: Topology,
    pub(crate) types: TypeTable,
    pub(crate) frame: Frame,
}

/// The columns of the Atoms section for each atom style, as offsets of the fields.
struct Style {
    atom_type: usize,
    charge: Option<usize>,
    x: usize,
}

fn style(name: Option<&str>, fields: usize, sample: &[&str]) -> Option<Style> {
    let style = |atom_type, charge, x| {
        Some(Style {
            atom_type,
            charge,
            x,
        })
    };
    match name {
        Some("atomic") => style(1, None, 2),
        Some("charge") => style(1, Some(2), 3),
        Some("molecular" | "bond" | "angle") => style(2, None, 3),
        Some("full") => style(2, Some(3), 4),
        // Without a style comment, by the number of fields, with or without the image flags.
        _ => match fields {
            5 | 8 => style(1, None, 2),
            7 | 10 => style(2, Some(3), 4),
            6 | 9 => {
                // charge: id type q x y z; molecular: id mol type x y z.
                let third_is_charge = sample.get(2).is_some_and(|f| f.contains(['.', 'e', 'E']));
                if third_is_charge {
                    style(1, Some(2), 3)
                } else {
                    style(2, None, 3)
                }
            }
            _ => None,
        },
    }
}

pub(crate) fn read_data(file: Box<dyn ReadSeek>) -> Result<DataFile, ParseError> {
    let mut lines = Lines::new(BufReader::new(file));
    let _title = lines.next_line()?;
    let mut atoms = 0usize;
    let (mut lo, mut hi, mut tilt) = ([0.0; 3], [0.0; 3], [0.0; 3]);
    let mut has_box = false;
    let mut types = TypeTable::new();
    // id → (type, charge, position)
    let mut atom_rows: BTreeMap<i64, (u32, Option<f32>, [f32; 3])> = BTreeMap::new();
    let mut bond_rows: Vec<(i64, i64)> = Vec::new();
    let mut section: Option<String> = None;
    let mut style_name: Option<String> = None;

    while let Some(line) = lines.next_line()? {
        let (content, comment) = match line.split_once('#') {
            Some((content, comment)) => (content.trim(), Some(comment.trim())),
            None => (line.trim(), None),
        };
        if content.is_empty() {
            continue;
        }
        let fields: Vec<&str> = content.split_whitespace().collect();
        let first_is_number = fields[0].parse::<f64>().is_ok();
        if !first_is_number {
            // A section header, as "Atoms # full".
            section = Some(content.to_owned());
            if content == "Atoms" {
                style_name = comment.map(str::to_owned);
            }
            continue;
        }
        match section.as_deref() {
            None => {
                // The header: counts and the box.
                let keyword = fields
                    .iter()
                    .skip_while(|f| f.parse::<f64>().is_ok())
                    .copied()
                    .collect::<Vec<_>>()
                    .join(" ");
                let number = |i: usize| fields[i].parse::<f64>().unwrap_or(0.0);
                match keyword.as_str() {
                    "atoms" => atoms = fields[0].parse().unwrap_or(0),
                    "xlo xhi" => (lo[0], hi[0], has_box) = (number(0), number(1), true),
                    "ylo yhi" => (lo[1], hi[1]) = (number(0), number(1)),
                    "zlo zhi" => (lo[2], hi[2]) = (number(0), number(1)),
                    "xy xz yz" => tilt = [number(0), number(1), number(2)],
                    _ => {}
                }
            }
            Some("Masses") => {
                if let (Ok(id), Some(mass)) = (fields[0].parse(), fields.get(1)) {
                    types.insert(
                        id,
                        TypeInfo {
                            mass: mass.parse().ok(),
                            label: comment.filter(|c| !c.is_empty()).map(str::to_owned),
                        },
                    );
                }
            }
            Some("Atoms") => {
                let style = style(style_name.as_deref(), fields.len(), &fields)
                    .ok_or_else(|| malformed(format!("cannot read the atom line \"{content}\"")))?;
                let number = |i: usize| fields.get(i).and_then(|f| f.parse::<f32>().ok());
                let (Ok(id), Some(atom_type), Some(x), Some(y), Some(z)) = (
                    fields[0].parse::<i64>(),
                    fields
                        .get(style.atom_type)
                        .and_then(|f| f.parse::<u32>().ok()),
                    number(style.x),
                    number(style.x + 1),
                    number(style.x + 2),
                ) else {
                    return Err(malformed(format!(
                        "cannot read the atom line \"{content}\""
                    )));
                };
                let charge = style.charge.and_then(number);
                atom_rows.insert(id, (atom_type, charge, [x, y, z]));
            }
            Some("Bonds") => {
                if let (Some(Ok(a)), Some(Ok(b))) = (
                    fields.get(2).map(|f| f.parse::<i64>()),
                    fields.get(3).map(|f| f.parse::<i64>()),
                ) {
                    bond_rows.push((a, b));
                }
            }
            _ => {}
        }
    }
    if atom_rows.is_empty() || (atoms > 0 && atom_rows.len() != atoms) {
        return Err(ParseError::NoFrames);
    }

    let index: HashMap<i64, u32> = atom_rows
        .keys()
        .enumerate()
        .map(|(i, &id)| (id, i as u32))
        .collect();
    let mut bonds: Vec<[u32; 2]> = bond_rows
        .iter()
        .filter_map(|(a, b)| {
            let (a, b) = (*index.get(a)?, *index.get(b)?);
            (a != b).then(|| [a.min(b), a.max(b)])
        })
        .collect();
    bonds.sort_unstable();
    bonds.dedup();
    let atom_types: Vec<u32> = atom_rows.values().map(|row| row.0).collect();
    let charges: Vec<f32> = if atom_rows.values().all(|row| row.1.is_some()) {
        atom_rows.values().map(|row| row.1.unwrap_or(0.0)).collect()
    } else {
        Vec::new()
    };
    let mut topology = Topology {
        atom_ids: atom_rows.keys().copied().collect(),
        types: atom_types,
        charges,
        ..Topology::new(vec![Element::UNKNOWN; atom_rows.len()], bonds)
    };
    TypeMap::guess(&types).apply(&mut topology);
    let mut frame = Frame::new(atom_rows.values().map(|row| row.2).collect());
    if has_box {
        frame.cell = Some(box_cell(lo, hi, tilt));
    }
    Ok(DataFile {
        topology,
        types,
        frame,
    })
}

pub(crate) fn open_data(file: Box<dyn ReadSeek>) -> Result<CalcResult, ParseError> {
    let data = read_data(file)?;
    let mut result = CalcResult::new(
        data.topology,
        Box::new(InMemoryTrajectory::new(vec![data.frame])),
    );
    result.type_table = data.types;
    Ok(result)
}

// ---------------------------------------------------------------------------------------------
// Dump files

#[derive(Clone, Copy)]
struct DumpSpan {
    offset: u64,
    len: u64,
}

pub(crate) fn open_dump(mut file: Box<dyn ReadSeek>) -> Result<CalcResult, ParseError> {
    let (spans, steps, atoms) = index_dump(&mut BufReader::new(&mut file))?;
    let mut source = DumpSource {
        file,
        spans,
        atoms,
        order: None,
    };
    let first = source.parse(0)?;
    let topology = Topology {
        atom_ids: first.atom_ids,
        types: first.types,
        charges: first.charges,
        ..Topology::new(first.elements, Vec::new())
    };
    let mut result = CalcResult::new(topology, Box::new(source));
    result.clock = FrameClock {
        steps: Some(steps),
        times: None,
    };
    Ok(result)
}

/// The frames, their steps and the number of atoms. A frame of another size, or one cut short,
/// ends the trajectory.
fn index_dump(reader: &mut impl BufRead) -> Result<(Vec<DumpSpan>, Vec<u64>, usize), ParseError> {
    let mut spans = Vec::new();
    let mut steps = Vec::new();
    let mut atoms = 0usize;
    let mut position = 0u64;
    let mut line = Vec::new();
    let next_line =
        |reader: &mut dyn BufRead, line: &mut Vec<u8>| -> std::io::Result<Option<u64>> {
            line.clear();
            let read = reader.read_until(b'\n', line)?;
            Ok((read > 0 && line.last() == Some(&b'\n')).then_some(read as u64))
        };
    'frames: loop {
        let start = position;
        let Some(read) = next_line(reader, &mut line)? else {
            break;
        };
        position += read;
        if !line.starts_with(b"ITEM: TIMESTEP") {
            break;
        }
        let mut step = None;
        let mut count = None;
        // Header items up to the atoms.
        loop {
            let Some(read) = next_line(reader, &mut line)? else {
                break 'frames;
            };
            position += read;
            let text = String::from_utf8_lossy(&line).trim().to_owned();
            if step.is_none() && !text.starts_with("ITEM:") {
                step = text.parse::<u64>().ok();
                continue;
            }
            if text.starts_with("ITEM: NUMBER OF ATOMS") {
                let Some(read) = next_line(reader, &mut line)? else {
                    break 'frames;
                };
                position += read;
                count = String::from_utf8_lossy(&line).trim().parse::<usize>().ok();
            } else if text.starts_with("ITEM: ATOMS") {
                break;
            }
        }
        let (Some(step), Some(count)) = (step, count) else {
            break;
        };
        if !spans.is_empty() && count != atoms {
            break;
        }
        for _ in 0..count {
            let Some(read) = next_line(reader, &mut line)? else {
                break 'frames;
            };
            position += read;
        }
        atoms = count;
        spans.push(DumpSpan {
            offset: start,
            len: position - start,
        });
        steps.push(step);
    }
    if spans.is_empty() {
        return Err(ParseError::NoFrames);
    }
    Ok((spans, steps, atoms))
}

struct DumpFrame {
    atom_ids: Vec<i64>,
    frame: Frame,
    types: Vec<u32>,
    elements: Vec<Element>,
    charges: Vec<f32>,
}

struct DumpSource {
    file: Box<dyn ReadSeek>,
    spans: Vec<DumpSpan>,
    atoms: usize,
    /// Where each id goes, from the first frame: atoms are sorted by id.
    order: Option<HashMap<i64, usize>>,
}

impl DumpSource {
    fn parse(&mut self, index: usize) -> Result<DumpFrame, ParseError> {
        let span = self.spans[index];
        self.file.seek(SeekFrom::Start(span.offset))?;
        let mut bytes = Vec::new();
        self.file.as_mut().take(span.len).read_to_end(&mut bytes)?;
        let text = String::from_utf8_lossy(&bytes);
        let mut lines = text.lines();

        let mut lo = [0.0; 3];
        let mut hi = [0.0; 3];
        let mut tilt = [0.0; 3];
        let mut columns: Vec<String> = Vec::new();
        while let Some(line) = lines.next() {
            if let Some(rest) = line.strip_prefix("ITEM: BOX BOUNDS") {
                let triclinic = rest.contains("xy");
                for axis in 0..3 {
                    let values: Vec<f64> = lines
                        .next()
                        .unwrap_or("")
                        .split_whitespace()
                        .filter_map(|v| v.parse().ok())
                        .collect();
                    lo[axis] = values.first().copied().unwrap_or(0.0);
                    hi[axis] = values.get(1).copied().unwrap_or(0.0);
                    if triclinic {
                        tilt[axis] = values.get(2).copied().unwrap_or(0.0);
                    }
                }
                if triclinic {
                    // The bounds of a triclinic box enclose the tilted cell.
                    let [xy, xz, yz] = tilt;
                    lo[0] -= 0f64.min(xy).min(xz).min(xy + xz);
                    hi[0] -= 0f64.max(xy).max(xz).max(xy + xz);
                    lo[1] -= 0f64.min(yz);
                    hi[1] -= 0f64.max(yz);
                }
            } else if let Some(rest) = line.strip_prefix("ITEM: ATOMS") {
                columns = rest.split_whitespace().map(str::to_owned).collect();
                break;
            }
        }
        let column = |names: &[&str]| {
            names
                .iter()
                .find_map(|n| columns.iter().position(|c| c == n))
        };
        let id = column(&["id"]);
        let atom_type = column(&["type"]);
        let element = column(&["element"]);
        let charge = column(&["q"]);
        let (position, scaled) = if let Some(x) = column(&["x", "xu"]) {
            ((x, column(&["y", "yu"]), column(&["z", "zu"])), false)
        } else if let Some(x) = column(&["xs", "xsu"]) {
            ((x, column(&["ys", "ysu"]), column(&["zs", "zsu"])), true)
        } else {
            return Err(malformed("the dump has no coordinates"));
        };
        let (Some(px), Some(py), Some(pz)) = (Some(position.0), position.1, position.2) else {
            return Err(malformed("the dump has no coordinates"));
        };
        let cell = box_cell(lo, hi, tilt);

        let mut rows = Vec::with_capacity(self.atoms);
        for line in lines.take(self.atoms) {
            let fields: Vec<&str> = line.split_whitespace().collect();
            let number = |i: usize| fields.get(i).and_then(|f| f.parse::<f64>().ok());
            let (Some(x), Some(y), Some(z)) = (number(px), number(py), number(pz)) else {
                return Err(malformed(format!("cannot read the atom line \"{line}\"")));
            };
            let position = if scaled {
                let at = |axis: usize| {
                    f64::from(cell.origin[axis])
                        + x * f64::from(cell.vectors[0][axis])
                        + y * f64::from(cell.vectors[1][axis])
                        + z * f64::from(cell.vectors[2][axis])
                };
                [at(0), at(1), at(2)]
            } else {
                [x, y, z]
            };
            let atom_id = match id {
                Some(i) => Some(fields.get(i).and_then(|s| s.parse::<i64>().ok())
                    .ok_or_else(|| malformed("invalid dump atom id"))?),
                None => None,
            };
            rows.push((
                atom_id,
                atom_type.and_then(|i| fields.get(i)?.parse::<u32>().ok()),
                element.and_then(|i| Element::from_symbol(fields.get(i)?)),
                charge.and_then(|i| fields.get(i)?.parse::<f32>().ok()),
                position.map(|c| c as f32),
            ));
        }
        if rows.len() != self.atoms {
            return Err(malformed("a frame of the dump is cut short"));
        }
        // Sort by id, the same way in every frame.
        let order = self.order.get_or_insert_with(|| {
            let mut ids: Vec<(i64, usize)> = rows
                .iter()
                .enumerate()
                .map(|(i, row)| (row.0.unwrap_or(i as i64), i))
                .collect();
            ids.sort_unstable();
            ids.iter()
                .enumerate()
                .map(|(slot, &(id, _))| (id, slot))
                .collect()
        });
        let mut sorted = vec![None; self.atoms];
        for (i, row) in rows.into_iter().enumerate() {
            let slot = *order
                .get(&row.0.unwrap_or(i as i64))
                .ok_or_else(|| malformed("an atom id of a later frame is not in the first"))?;
            sorted[slot] = Some(row);
        }
        let rows: Vec<_> = sorted
            .into_iter()
            .collect::<Option<Vec<_>>>()
            .ok_or_else(|| malformed("an atom id appears twice in a frame"))?;
        let mut frame = Frame::new(rows.iter().map(|row| row.4).collect());
        frame.cell = Some(cell);
        Ok(DumpFrame {
            atom_ids: if index == 0 { rows.iter().filter_map(|row| row.0).collect() } else { Vec::new() },
            frame,
            types: if rows.iter().all(|row| row.1.is_some()) {
                rows.iter().map(|row| row.1.unwrap_or(0)).collect()
            } else {
                Vec::new()
            },
            elements: rows
                .iter()
                .map(|row| row.2.unwrap_or(Element::UNKNOWN))
                .collect(),
            charges: if rows.iter().all(|row| row.3.is_some()) {
                rows.iter().map(|row| row.3.unwrap_or(0.0)).collect()
            } else {
                Vec::new()
            },
        })
    }
}

impl TrajectorySource for DumpSource {
    fn num_atoms(&self) -> usize {
        self.atoms
    }

    fn num_frames(&self) -> usize {
        self.spans.len()
    }

    fn read_frame(&mut self, index: usize) -> Result<Frame, SourceError> {
        if index >= self.spans.len() {
            return Err("no such frame".into());
        }
        Ok(self.parse(index)?.frame)
    }
}

// ---------------------------------------------------------------------------------------------
// log.lammps

/// The thermodynamic output of every run, against the step. Columns of the same name in later
/// runs continue the series.
pub(crate) fn read_log(file: Box<dyn ReadSeek>) -> Result<Vec<Series>, ParseError> {
    let mut lines = Lines::new(BufReader::new(file));
    let mut units = "lj".to_owned();
    let mut series: Vec<Series> = Vec::new();
    let mut columns: Option<Vec<String>> = None;
    while let Some(line) = lines.next_line()? {
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.first() == Some(&"units") && fields.len() >= 2 {
            units = fields[1].to_owned();
            continue;
        }
        if fields.first() == Some(&"Step") && fields.len() > 1 {
            columns = Some(fields.iter().map(|f| (*f).to_owned()).collect());
            continue;
        }
        let Some(names) = &columns else {
            continue;
        };
        let values: Option<Vec<f64>> = fields.iter().map(|f| f.parse().ok()).collect();
        let Some(values) = values.filter(|v| v.len() == names.len()) else {
            // "Loop time of ..." or a warning ends the table.
            columns = None;
            continue;
        };
        let step = values[0];
        for (name, &value) in names.iter().zip(&values).skip(1) {
            let index = match series.iter().position(|s| &s.name == name) {
                Some(index) => index,
                None => {
                    series.push(Series {
                        name: name.clone(),
                        unit: thermo_unit(name, &units).to_owned(),
                        axis: SeriesAxis::Step,
                        x: Vec::new(),
                        y: Vec::new(),
                    });
                    series.len() - 1
                }
            };
            let series = &mut series[index];
            // A run starts with the last step of the one before.
            if series.x.last() == Some(&step) {
                series.y.pop();
                series.x.pop();
            }
            series.x.push(step);
            series.y.push(value);
        }
    }
    Ok(series)
}

/// The unit LAMMPS uses for a thermo keyword with a units style.
fn thermo_unit(keyword: &str, units: &str) -> &'static str {
    let energy = matches!(
        keyword,
        "PotEng"
            | "KinEng"
            | "TotEng"
            | "E_pair"
            | "E_mol"
            | "E_vdwl"
            | "E_coul"
            | "E_bond"
            | "E_angle"
            | "E_dihed"
            | "E_impro"
            | "E_long"
            | "Enthalpy"
            | "Ecouple"
            | "Econserve"
    );
    match (keyword, units) {
        ("Temp", "real" | "metal") => "K",
        ("Press", "real") => "atm",
        ("Press", "metal") => "bar",
        ("Volume", "real" | "metal") => "Å³",
        ("Density", "real" | "metal") => "g/cm³",
        (_, "real") if energy => "kcal/mol",
        (_, "metal") if energy => "eV",
        _ => "",
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    const DATA: &str = "\
# LAMMPS data file written by OVITO Basic 3.9.2

3 atoms
2 atom types
2 bonds
1 bond types

0.0 10.0 xlo xhi
0.0 10.0 ylo yhi
0.0 10.0 zlo zhi

Masses

1 15.9994  # O
2 1.008

Atoms  # full

3 1 2 0.41 0.0 -0.757 -0.469
1 1 1 -0.82 0.0 0.0 0.117
2 1 2 0.41 0.0 0.757 -0.469

Bonds

1 1 1 2
2 1 1 3
";

    fn file(text: &str) -> Box<dyn ReadSeek> {
        Box::new(Cursor::new(text.as_bytes().to_vec()))
    }

    #[test]
    fn data_file_by_id_with_types_charges_and_bonds() {
        assert!(looks_like_data(DATA));
        let mut result = crate::open(file(DATA)).unwrap();
        let topology = &result.topology;
        assert_eq!(topology.elements, [Element(8), Element(1), Element(1)]);
        assert_eq!(topology.types, [1, 2, 2]);
        assert_eq!(topology.charges, [-0.82, 0.41, 0.41]);
        assert_eq!(topology.bonds, [[0, 1], [0, 2]]);
        let frame = result.trajectory.read_frame(0).unwrap();
        assert_eq!(frame.positions[2], [0.0, -0.757, -0.469]);
        assert_eq!(frame.cell.unwrap().vectors[0][0], 10.0);
        assert_eq!(result.type_table[&1].label.as_deref(), Some("O"));
    }

    #[test]
    fn atom_styles_without_comments() {
        let atomic = DATA.replace("Atoms  # full", "Atoms").replace(
            "3 1 2 0.41 0.0 -0.757 -0.469\n1 1 1 -0.82 0.0 0.0 0.117\n2 1 2 0.41 0.0 0.757 -0.469",
            "1 1 0.0 0.0 0.117\n2 2 0.0 0.757 -0.469\n3 2 0.0 -0.757 -0.469",
        );
        let result = crate::open(file(&atomic)).unwrap();
        assert_eq!(result.topology.types, [1, 2, 2]);
        assert!(result.topology.charges.is_empty());
    }

    const DUMP: &str = "\
ITEM: TIMESTEP
1400
ITEM: NUMBER OF ATOMS
3
ITEM: BOX BOUNDS pp pp pp
0.0 10.0
0.0 10.0
0.0 10.0
ITEM: ATOMS id type xs ys zs
2 2 0.0 0.0757 -0.0469
1 1 0.0 0.0 0.0117
3 2 0.0 -0.0757 -0.0469
ITEM: TIMESTEP
1500
ITEM: NUMBER OF ATOMS
3
ITEM: BOX BOUNDS pp pp pp
0.0 10.0
0.0 10.0
0.0 10.0
ITEM: ATOMS id type xs ys zs
3 2 0.1 -0.0757 -0.0469
1 1 0.1 0.0 0.0117
2 2 0.1 0.0757 -0.0469
";

    #[test]
    fn dump_frames_sorted_by_id_with_scaled_coordinates() {
        assert!(looks_like_dump(DUMP));
        let mut result = crate::open(file(DUMP)).unwrap();
        assert_eq!(result.trajectory.num_frames(), 2);
        assert_eq!(result.topology.types, [1, 2, 2]);
        assert_eq!(result.clock.steps.as_deref(), Some(&[1400, 1500][..]));
        let second = result.trajectory.read_frame(1).unwrap();
        assert!((second.positions[0][0] - 1.0).abs() < 1e-5);
        assert!((second.positions[1][1] - 0.757).abs() < 1e-5);
        assert!((second.positions[2][1] + 0.757).abs() < 1e-5);
    }

    #[test]
    fn a_cut_dump_keeps_its_whole_frames() {
        let cut = &DUMP[..DUMP.len() - 20];
        assert_eq!(crate::open(file(cut)).unwrap().trajectory.num_frames(), 1);
    }

    #[test]
    fn thermo_of_several_runs() {
        let log = "\
LAMMPS (2 Aug 2023)
units real
Per MPI rank memory allocation (min/avg/max) = 10 | 10 | 10 Mbytes
   Step          Temp          PotEng
         0   300           -100.5
       100   310.5         -101.25
Loop time of 1.0 on 1 procs for 100 steps
   Step          Temp          PotEng
       100   310.5         -101.25
       200   305           -102
Loop time of 1.0 on 1 procs for 100 steps
";
        assert!(looks_like_log(log));
        let series = read_log(file(log)).unwrap();
        assert_eq!(series.len(), 2);
        assert_eq!(series[0].name, "Temp");
        assert_eq!(series[0].unit, "K");
        assert_eq!(series[1].unit, "kcal/mol");
        assert_eq!(series[0].x, [0.0, 100.0, 200.0]);
        assert_eq!(series[1].y, [-100.5, -101.25, -102.0]);
    }
}
