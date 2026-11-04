//! PDB, also with many models. Frames are indexed on the first pass and read on demand.
//!
//! Real files bend the format: the element columns are often empty, frames are separated by
//! MODEL/ENDMDL or only by END, and atom numbers past 99999 are written in hybrid-36 or wrap
//! around.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};

use molviz_core::{
    CalcResult, Cell, Element, Frame, SourceError, Topology, TrajectorySource, detect_bonds,
};
use molviz_vfs::ReadSeek;

use crate::{ParseError, cell};

#[derive(Debug, Clone, Copy)]
struct FrameSpan {
    offset: u64,
    len: u64,
}

pub(crate) fn looks_like_pdb(head: &str) -> bool {
    head.lines().any(|line| atom_line(line).is_some())
}

/// What an ATOM or HETATM record holds that matters here.
struct AtomLine<'a> {
    serial: &'a str,
    name: &'a str,
    position: [f32; 3],
    element: &'a str,
}

fn columns(line: &str, from: usize, to: usize) -> &str {
    line.get(from..to.min(line.len())).unwrap_or("")
}

fn atom_line(line: &str) -> Option<AtomLine<'_>> {
    if !(line.starts_with("ATOM  ") || line.starts_with("HETATM")) || !line.is_ascii() {
        return None;
    }
    let coordinate = |from| columns(line, from, from + 8).trim().parse::<f32>().ok();
    Some(AtomLine {
        serial: columns(line, 6, 11),
        name: columns(line, 12, 16),
        position: [coordinate(30)?, coordinate(38)?, coordinate(46)?],
        element: columns(line, 76, 78).trim(),
    })
}

/// The element from the element columns, or else from the atom name: by convention a one-letter
/// element starts in the second column of the name, and a two-letter one in the first.
fn element_of(atom: &AtomLine<'_>) -> Element {
    let symbol = |s: &str| {
        let letters: String = s.chars().filter(char::is_ascii_alphabetic).collect();
        Element::from_symbol(&letters).filter(|e| e.symbol().eq_ignore_ascii_case(&letters))
    };
    if let Some(element) = symbol(atom.element) {
        return element;
    }
    let name = atom.name;
    let first = name.chars().next().unwrap_or(' ');
    if first.is_ascii_alphabetic() && name.len() >= 2 {
        // "FE  ", "CL1 ": two letters, unless it is a common one-letter name like "CA" in a
        // protein, which PDB files would have written as " CA ".
        if let Some(element) = symbol(columns(name, 0, 2)) {
            return element;
        }
    }
    let rest = name.trim_start_matches(|c: char| c == ' ' || c.is_ascii_digit());
    rest.chars()
        .next()
        .and_then(|c| symbol(&c.to_string()))
        .unwrap_or(Element::UNKNOWN)
}

/// An atom number, in decimal or in hybrid-36 as programs write numbers past 99999.
fn serial_number(text: &str) -> Option<i64> {
    let text = text.trim();
    if let Ok(number) = text.parse() {
        return Some(number);
    }
    let first = text.chars().next()?;
    let digits = |alphabet: &str| -> Option<i64> {
        text.chars().try_fold(0_i64, |value, c| {
            Some(value * 36 + alphabet.find(c)? as i64)
        })
    };
    let width = text.len() as u32;
    if first.is_ascii_uppercase() {
        let value = digits("0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ")?;
        Some(value - 10 * 36_i64.pow(width - 1) + 10_i64.pow(width))
    } else if first.is_ascii_lowercase() {
        let value = digits("0123456789abcdefghijklmnopqrstuvwxyz")?;
        Some(value + 16 * 36_i64.pow(width - 1) + 10_i64.pow(width))
    } else {
        None
    }
}

fn cryst1(line: &str) -> Option<[[f32; 3]; 3]> {
    let value = |from, to| columns(line, from, to).trim().parse::<f64>().ok();
    let lengths = [value(6, 15)?, value(15, 24)?, value(24, 33)?];
    let angles = [value(33, 40)?, value(40, 47)?, value(47, 54)?];
    // Programs write a cell of 1 Å for "no cell".
    (lengths.iter().any(|&l| l > 1.0))
        .then(|| cell::from_parameters(lengths, angles))
        .flatten()
}

struct Index {
    frames: Vec<FrameSpan>,
    atoms: usize,
    /// CONECT records as pairs of atom numbers.
    connections: Vec<(i64, i64)>,
}

/// Frames end at ENDMDL, END or a new MODEL. A frame of another size ends the trajectory, as does
/// a last frame cut short.
fn build_index(reader: &mut impl BufRead) -> Result<Index, ParseError> {
    let mut frames = Vec::new();
    let mut connections = Vec::new();
    let mut atoms = 0;
    let mut position = 0_u64;
    let mut start = 0_u64;
    let mut in_frame = 0_usize;
    let mut line = Vec::new();
    /// Ends a frame of `count` atoms; false if it does not fit the frames before.
    fn close(
        frames: &mut Vec<FrameSpan>,
        atoms: &mut usize,
        count: usize,
        span: (u64, u64),
    ) -> bool {
        if count == 0 {
            return true;
        }
        if !frames.is_empty() && count != *atoms {
            return false;
        }
        *atoms = count;
        frames.push(FrameSpan {
            offset: span.0,
            len: span.1 - span.0,
        });
        true
    }
    loop {
        line.clear();
        let read = reader.read_until(b'\n', &mut line)?;
        if read == 0 {
            break;
        }
        let complete = line.last() == Some(&b'\n');
        position += read as u64;
        let text = String::from_utf8_lossy(&line);
        let text = text.trim_end_matches(['\n', '\r']);
        let record = columns(text, 0, 6).trim_end();
        match record {
            "ATOM" | "HETATM" if complete && atom_line(text).is_some() => in_frame += 1,
            "ATOM" | "HETATM" => {
                // A cut or broken atom line.
                break;
            }
            "ENDMDL" | "END" | "MODEL" => {
                let end = position - read as u64;
                if !close(&mut frames, &mut atoms, in_frame, (start, end)) {
                    in_frame = 0;
                    break;
                }
                in_frame = 0;
                start = position;
            }
            "CONECT" => connections.extend(conect(text)),
            _ => {}
        }
    }
    // A frame without an end record: whole unless the file was cut inside it, which only the
    // count can tell.
    if in_frame > 0 && (frames.is_empty() || in_frame == atoms) {
        close(&mut frames, &mut atoms, in_frame, (start, position));
    }
    Ok(Index {
        frames,
        atoms,
        connections,
    })
}

/// The bonds of a CONECT record, as pairs of atom numbers.
fn conect(line: &str) -> Vec<(i64, i64)> {
    let fixed: Option<Vec<i64>> = (6..31)
        .step_by(5)
        .map(|from| columns(line, from, from + 5))
        .filter(|field| !field.trim().is_empty())
        .map(serial_number)
        .collect();
    // Some writers drop the fixed columns once the numbers no longer fit.
    let numbers = fixed.unwrap_or_else(|| {
        line.split_whitespace()
            .skip(1)
            .filter_map(serial_number)
            .collect()
    });
    let Some((&atom, partners)) = numbers.split_first() else {
        return Vec::new();
    };
    partners.iter().map(|&partner| (atom, partner)).collect()
}

pub(crate) fn open(mut file: Box<dyn ReadSeek>) -> Result<CalcResult, ParseError> {
    let index = build_index(&mut BufReader::new(&mut file))?;
    let first = *index.frames.first().ok_or(ParseError::NoFrames)?;
    let mut source = PdbSource {
        file,
        atoms: index.atoms,
        frames: index.frames,
    };
    let (atoms, frame) = source.parse_span(first)?;
    let elements: Vec<Element> = atoms.iter().map(|a| a.0).collect();
    let mut bonds = detect_bonds(&elements, &frame.positions);
    // CONECT records add what distances miss, such as long bonds to metals, when the numbers
    // tell atoms apart.
    let mut by_serial = HashMap::new();
    let unique = atoms
        .iter()
        .enumerate()
        .all(|(i, a)| a.2.is_some_and(|s| by_serial.insert(s, i as u32).is_none()));
    if unique {
        for (a, b) in index.connections {
            if let (Some(&a), Some(&b)) = (by_serial.get(&a), by_serial.get(&b))
                && a != b
            {
                bonds.push([a.min(b), a.max(b)]);
            }
        }
        bonds.sort_unstable();
        bonds.dedup();
    }
    let topology = Topology {
        names: atoms.into_iter().map(|a| a.1).collect(),
        ..Topology::new(elements, bonds)
    };
    Ok(CalcResult::new(topology, Box::new(source)))
}

struct PdbSource {
    file: Box<dyn ReadSeek>,
    atoms: usize,
    frames: Vec<FrameSpan>,
}

/// Element, name and number of an atom.
type AtomInfo = (Element, String, Option<i64>);

impl PdbSource {
    fn parse_span(&mut self, span: FrameSpan) -> Result<(Vec<AtomInfo>, Frame), ParseError> {
        self.file.seek(SeekFrom::Start(span.offset))?;
        let mut bytes = Vec::new();
        self.file.as_mut().take(span.len).read_to_end(&mut bytes)?;
        let text = String::from_utf8_lossy(&bytes);
        let mut frame = Frame::new(Vec::with_capacity(self.atoms));
        let mut atoms = Vec::with_capacity(self.atoms);
        for line in text.lines() {
            if line.starts_with("CRYST1") {
                frame.cell = cryst1(line).map(|vectors| Cell {
                    origin: [0.0; 3],
                    vectors,
                });
            } else if let Some(atom) = atom_line(line) {
                frame.positions.push(atom.position);
                atoms.push((
                    element_of(&atom),
                    atom.name.trim().to_owned(),
                    serial_number(atom.serial),
                ));
            }
        }
        if frame.positions.len() != self.atoms {
            return Err(ParseError::Malformed {
                line: 0,
                message: format!(
                    "a model has {} atoms instead of {}",
                    frame.positions.len(),
                    self.atoms
                ),
            });
        }
        Ok((atoms, frame))
    }
}

impl TrajectorySource for PdbSource {
    fn num_atoms(&self) -> usize {
        self.atoms
    }

    fn num_frames(&self) -> usize {
        self.frames.len()
    }

    fn read_frame(&mut self, index: usize) -> Result<Frame, SourceError> {
        let span = *self.frames.get(index).ok_or("no such frame")?;
        Ok(self.parse_span(span)?.1)
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    fn parse(text: &str) -> Result<CalcResult, ParseError> {
        crate::open(Box::new(Cursor::new(text.as_bytes().to_vec())))
    }

    const WATER: &str = "\
REMARK   1 CREATED WITH OPENMM 7.7, 2023-10-04
CRYST1   25.000   25.000   25.000  90.00  90.00  90.00 P 1           1
HETATM    1  O   HOH A   1       0.000   0.000   0.117  1.00  0.00           O
HETATM    2  H1  HOH A   1       0.000   0.757  -0.469  1.00  0.00           H
HETATM    3  H2  HOH A   1       0.000  -0.757  -0.469  1.00  0.00           H
CONECT    1    2    3
END
";

    #[test]
    fn atoms_names_cell_and_bonds() {
        let mut result = parse(WATER).unwrap();
        assert_eq!(
            result.topology.elements,
            [Element(8), Element(1), Element(1)]
        );
        assert_eq!(result.topology.names, ["O", "H1", "H2"]);
        assert_eq!(result.topology.bonds, [[0, 1], [0, 2]]);
        let frame = result.trajectory.read_frame(0).unwrap();
        assert_eq!(frame.positions[1], [0.0, 0.757, -0.469]);
        assert!((frame.cell.unwrap().vectors[2][2] - 25.0).abs() < 1e-4);
    }

    #[test]
    fn models_and_frames_separated_by_end() {
        let model = |n: usize, x: f32| {
            format!(
                "MODEL     {n:>4}\nATOM      1  C   LIG     1    {x:8.3}   0.000   0.000  1.00  0.00           C\n\
                 ATOM      2  O   LIG     1    {:8.3}   0.000   0.000  1.00  0.00           O\nENDMDL\n",
                x + 1.2
            )
        };
        let text = format!("{}{}{}END\n", model(1, 0.0), model(2, 1.0), model(3, 2.0));
        let mut result = parse(&text).unwrap();
        assert_eq!(result.trajectory.num_frames(), 3);
        assert_eq!(
            result.trajectory.read_frame(2).unwrap().positions[0][0],
            2.0
        );
        // Frames separated only by END, as some trajectory writers do.
        let plain = WATER.replace("CONECT    1    2    3\n", "");
        assert_eq!(
            parse(&format!("{plain}{plain}"))
                .unwrap()
                .trajectory
                .num_frames(),
            2
        );
    }

    #[test]
    fn a_cut_last_model_is_dropped() {
        let text = format!(
            "{WATER}{}",
            &WATER[..WATER.find("HETATM    3").unwrap() + 40]
        );
        assert_eq!(parse(&text).unwrap().trajectory.num_frames(), 1);
    }

    #[test]
    fn elements_from_names_when_the_columns_are_empty() {
        let line = |name: &str| {
            format!("ATOM      1 {name} RES A   1       0.000   0.000   0.000  1.00  0.00")
        };
        let element = |name: &str| {
            let line = line(name);
            element_of(&atom_line(&line).unwrap())
        };
        assert_eq!(element(" CA "), Element(6), "C-alpha");
        assert_eq!(element("CA  "), Element(20), "calcium");
        assert_eq!(element("FE  "), Element(26));
        assert_eq!(element("1HB "), Element(1));
        assert_eq!(element(" N  "), Element(7));
    }

    #[test]
    fn hybrid_36_atom_numbers() {
        assert_eq!(serial_number("99999"), Some(99999));
        assert_eq!(serial_number("A0000"), Some(100000));
        assert_eq!(serial_number("A0001"), Some(100001));
        assert_eq!(
            serial_number("ZZZZZ"),
            Some(100000 + 26 * 36_i64.pow(4) - 1)
        );
        assert_eq!(serial_number("a0000"), Some(100000 + 26 * 36_i64.pow(4)));
        assert_eq!(serial_number("*****"), None);
    }

    #[test]
    fn detection() {
        assert!(looks_like_pdb(WATER));
        assert!(!looks_like_pdb("3\nwater\nO 0 0 0\n"));
    }
}
