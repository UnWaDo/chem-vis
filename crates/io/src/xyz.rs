//! Single and multi-frame xyz. Trailing columns on atom lines are ignored.

use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};

use molviz_core::{
    CalcResult, Element, Frame, SourceError, Topology, TrajectorySource, detect_bonds,
};
use molviz_vfs::ReadSeek;
use regex::{Regex, RegexBuilder};

use crate::ParseError;
use crate::text::comment_energy;

/// Reuse the index of the open file. The pattern runs on the complete comment
/// line, even when the structure list only displays its first few characters.
pub fn xyz_energies(
    source: &dyn TrajectorySource,
    pattern: Option<&str>,
    per_hartree: f64,
) -> Result<Vec<f64>, String> {
    if source.record_format() != Some("XYZ") {
        return Err("Energy patterns apply to XYZ comments only".into());
    }
    if !per_hartree.is_finite() || per_hartree <= 0. {
        return Err("Invalid energy unit".into());
    }
    let rule = pattern.map(EnergyPattern::compile).transpose()?;
    (0..source.num_frames())
        .map(|i| {
            let (_, comment) = source.record_info(i).ok_or("Missing XYZ record")?;
            let eh = match &rule {
                Some(r) => r.value(comment).map(|v| v / per_hartree),
                None => comment_energy(comment),
            };
            Ok(eh.filter(|v| v.is_finite()).unwrap_or(f64::NAN))
        })
        .collect()
}

struct EnergyPattern {
    regex: Regex,
    group: usize,
}

pub fn validate_xyz_pattern(pattern: &str) -> Result<(), String> {
    EnergyPattern::compile(pattern).map(|_| ())
}

impl EnergyPattern {
    fn compile(pattern: &str) -> Result<Self, String> {
        if pattern.trim().is_empty() || pattern.len() > 4096 {
            return Err("Enter a regular expression of 1–4096 bytes".into());
        }
        let regex = RegexBuilder::new(pattern)
            .size_limit(1 << 20)
            .dfa_size_limit(1 << 20)
            .nest_limit(64)
            .build()
            .map_err(|e| e.to_string())?;
        let group = regex
            .capture_names()
            .position(|name| name == Some("energy"))
            .unwrap_or(usize::from(regex.captures_len() > 1));
        Ok(Self { regex, group })
    }

    fn value(&self, line: &str) -> Option<f64> {
        let hit = self.regex.captures(line)?.get(self.group)?.as_str().trim();
        // Fortran double precision exponents are common in simulation output.
        hit.replace(['D', 'd'], "e")
            .replace(',', ".")
            .replace('−', "-")
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite())
    }
}

/// Where a frame is in the file, from its atom count line to the end of its last atom line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FrameSpan {
    offset: u64,
    len: u64,
    line: u64,
    atoms: usize,
}

struct Index {
    frames: Vec<FrameSpan>,
    comments: Vec<String>,
    /// From the comment lines, NaN where a comment has none.
    energies: Vec<f64>,
}

pub(crate) fn looks_like_xyz(head: &[u8]) -> bool {
    let text = String::from_utf8_lossy(head);
    let mut lines = text.lines().skip_while(|line| line.trim().is_empty());
    let Some(count) = lines.next().and_then(parse_count) else {
        return false;
    };
    let _comment = lines.next();
    match lines.next() {
        Some(line) if count > 0 => parse_atom(line).is_some(),
        _ => false,
    }
}

pub(crate) fn open(mut file: Box<dyn ReadSeek>) -> Result<CalcResult, ParseError> {
    let index = build_index(&mut BufReader::new(&mut file))?;
    let first = *index.frames.first().ok_or(ParseError::NoFrames)?;

    let mut source = XyzSource {
        file,
        comments: index.comments,
        frames: index.frames,
    };
    let (elements, frame) = source.parse_span(first)?;
    let bonds = detect_bonds(&elements, &frame.positions);
    Ok(
        CalcResult::new(Topology::new(elements, bonds), Box::new(source))
            .with_energies(index.energies),
    )
}

/// Records where the frames are without parsing atoms. Stops at the first thing that is not a
/// complete frame, so a file cut off by a running job keeps what was written.
fn build_index(reader: &mut impl BufRead) -> Result<Index, ParseError> {
    let mut frames = Vec::new();
    let mut energies = Vec::new();
    let mut comments = Vec::new();
    let mut line_number = 0;
    let mut line = Vec::new();
    let mut position = 0_u64;

    'frames: loop {
        line.clear();
        let read = reader.read_until(b'\n', &mut line)?;
        if read == 0 {
            break;
        }
        let offset = position;
        line_number += 1;
        let start = line_number;
        position += read as u64;
        let text = String::from_utf8_lossy(&line);
        if text.trim().is_empty() {
            continue;
        }
        let count = match parse_count(&text) {
            Some(count) if count > 0 => count,
            _ => break,
        };

        // The comment line and then the atom lines.
        let mut energy = f64::NAN;
        let mut comment = String::new();
        for remaining in (0..=count).rev() {
            line.clear();
            let read = reader.read_until(b'\n', &mut line)?;
            position += read as u64;
            line_number += 1;
            if remaining == count {
                let raw = String::from_utf8_lossy(&line);
                energy = comment_energy(&raw).unwrap_or(f64::NAN);
                comment = raw.trim_end_matches(['\r', '\n']).to_owned();
            }
            if line.last() != Some(&b'\n') {
                // A complete last record need not end in a newline.
                let parses = parse_atom(&String::from_utf8_lossy(&line)).is_some();
                if remaining > 0 || !parses {
                    break 'frames;
                }
            }
        }
        comments.push(comment);
        frames.push(FrameSpan {
            offset,
            len: position - offset,
            line: start,
            atoms: count,
        });
        energies.push(energy);
    }
    Ok(Index {
        comments,
        frames,
        energies,
    })
}

fn parse_count(line: &str) -> Option<usize> {
    line.trim_start_matches('\u{feff}').trim().parse().ok()
}

fn parse_atom(line: &str) -> Option<(Element, [f32; 3])> {
    let mut fields = line.split_whitespace();
    let name = fields.next()?;
    let mut coordinate = || fields.next()?.parse::<f32>().ok().filter(|c| c.is_finite());
    let position = [coordinate()?, coordinate()?, coordinate()?];
    let element = match name.parse::<u32>() {
        Ok(z) => Element::from_atomic_number(z).unwrap_or(Element::UNKNOWN),
        Err(_) if name.starts_with(|c: char| c.is_alphabetic()) => {
            Element::from_symbol(name).unwrap_or(Element::UNKNOWN)
        }
        Err(_) => return None,
    };
    Some((element, position))
}

struct XyzSource {
    file: Box<dyn ReadSeek>,
    comments: Vec<String>,
    frames: Vec<FrameSpan>,
}

impl XyzSource {
    fn parse_span(&mut self, span: FrameSpan) -> Result<(Vec<Element>, Frame), ParseError> {
        self.file.seek(SeekFrom::Start(span.offset))?;
        let mut bytes = Vec::new();
        self.file.as_mut().take(span.len).read_to_end(&mut bytes)?;
        let text = String::from_utf8_lossy(&bytes);

        let mut lines = text.lines().enumerate();
        let _count = lines.next();
        let comment = lines.next().map_or("", |(_, line)| line).trim().to_owned();

        let mut elements = Vec::with_capacity(span.atoms);
        let mut positions = Vec::with_capacity(span.atoms);
        for (number, line) in lines.take(span.atoms) {
            let (element, position) = parse_atom(line).ok_or_else(|| ParseError::Malformed {
                line: span.line + number as u64,
                message: format!("expected an atom, found \"{}\"", line.trim()),
            })?;
            elements.push(element);
            positions.push(position);
        }
        if positions.len() != span.atoms {
            return Err(ParseError::Data("XYZ record changed while reading".into()));
        }
        Ok((
            elements,
            Frame {
                positions,
                comment,
                cell: None,
            },
        ))
    }
}

impl TrajectorySource for XyzSource {
    fn num_atoms(&self) -> usize {
        self.frames[0].atoms
    }

    fn num_frames(&self) -> usize {
        self.frames.len()
    }

    fn read_frame(&mut self, index: usize) -> Result<Frame, SourceError> {
        let span = *self.frames.get(index).ok_or("no such frame")?;
        Ok(self.parse_span(span)?.1)
    }

    fn read_record(&mut self, index: usize) -> Result<(Frame, Option<Topology>), SourceError> {
        let span = *self.frames.get(index).ok_or("no such frame")?;
        let (elements, frame) = self.parse_span(span)?;
        Ok((frame, Some(Topology::new(elements, Vec::new()))))
    }

    fn record_format(&self) -> Option<&'static str> {
        Some("XYZ")
    }
    fn record_info(&self, index: usize) -> Option<(u64, &str)> {
        Some((self.frames.get(index)?.line, self.comments.get(index)?))
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    const WATER: &str = "3\nwater\nO 0.0 0.0 0.117\nH 0.0 0.757 -0.469\nH 0.0 -0.757 -0.469\n";

    fn parse(text: &str) -> Result<CalcResult, ParseError> {
        crate::open(Box::new(Cursor::new(text.as_bytes().to_vec())))
    }

    fn num_frames(text: &str) -> usize {
        parse(text).map_or(0, |result| result.trajectory.num_frames())
    }

    #[test]
    fn energy_pattern_accepts_group_names_units_and_whole_matches() {
        let text = format!(
            "1\n  step 1 PES=-2.5D+01 eV\r\nC 0 0 0\n1\nmissing\nH 0 1 0\n1\n{}PES=+1,5\nH 2 0 0",
            "a".repeat(900)
        );
        let result = parse(&text).unwrap();
        let src = result.trajectory.as_ref();
        let e = xyz_energies(src, Some(r"(?:step (\d+) )?PES=(?<energy>\S+)"), 2.0).unwrap();
        assert_eq!(e[0], -12.5);
        assert!(e[1].is_nan());
        assert_eq!(e[2], 0.75);
        assert_eq!(
            xyz_energies(src, Some(r"^  step \d+ PES=(\S+)"), 1.).unwrap()[0],
            -25.
        );
        assert_eq!(
            xyz_energies(src, Some(r"-\d+\.\d+D\+\d+"), 1.).unwrap()[0],
            -25.
        );
        for bad in ["", "(", "a{99999999}", r"(?<=E=)\S+"] {
            assert!(xyz_energies(src, Some(bad), 1.).is_err(), "{bad}");
        }
        assert!(
            xyz_energies(src, Some("PES"), 1.)
                .unwrap()
                .iter()
                .all(|v| v.is_nan())
        );
        for bad in ["NaN", "inf", "1e450", "1,23,4"] {
            assert_eq!(EnergyPattern::compile(".+").unwrap().value(bad), None);
        }
    }

    #[test]
    fn single_frame() {
        let mut result = parse(WATER).unwrap();
        assert_eq!(
            result.topology.elements,
            [Element(8), Element(1), Element(1)]
        );
        assert_eq!(result.topology.bonds, [[0, 1], [0, 2]]);
        assert_eq!(result.trajectory.num_atoms(), 3);
        let frame = result.trajectory.read_frame(0).unwrap();
        assert_eq!(frame.comment, "water");
        assert_eq!(frame.positions[1], [0.0, 0.757, -0.469]);
    }

    #[test]
    fn frames_are_read_in_any_order() {
        let text = format!("{WATER}3\nsecond\nO 1 0 0\nH 2 0 0\nH 3 0 0\n{WATER}");
        let mut result = parse(&text).unwrap();
        assert_eq!(result.trajectory.num_frames(), 3);
        assert_eq!(result.trajectory.read_frame(2).unwrap().comment, "water");
        let second = result.trajectory.read_frame(1).unwrap();
        assert_eq!(second.comment, "second");
        assert_eq!(second.positions[2], [3.0, 0.0, 0.0]);
        assert!(result.trajectory.read_frame(3).is_err());
    }

    #[test]
    fn atomic_numbers_and_labels() {
        let result = parse("3\n\n6 0 0 0\nC12 1.4 0 0\nZz 5 5 5\n").unwrap();
        assert_eq!(
            result.topology.elements,
            [Element(6), Element(6), Element::UNKNOWN]
        );
    }

    #[test]
    fn extra_columns_and_crlf() {
        let result = parse("1\r\nextended\r\nC 1 2 3 0.5 0.5 0.5\r\n");
        assert_eq!(
            result.unwrap().trajectory.read_frame(0).unwrap().positions,
            [[1.0, 2.0, 3.0]]
        );
    }

    #[test]
    fn blank_lines_between_frames() {
        assert_eq!(num_frames(&format!("\n{WATER}\n\n{WATER}\n")), 2);
    }

    #[test]
    fn missing_final_newline() {
        assert_eq!(num_frames(WATER.trim_end()), 1);
    }

    #[test]
    fn incomplete_last_frame_is_dropped() {
        let text = format!("{WATER}3\ncut\nO 0 0 0\nH 0 0.7");
        assert_eq!(num_frames(&text), 1);
    }

    #[test]
    fn mixed_structures_have_absolute_line_numbers_and_comments() {
        let mut parsed = parse(&format!("\n{WATER}\n1\r\nother\r\nC 0 0 0")).unwrap();
        let source = &mut parsed.trajectory;
        assert_eq!(source.num_frames(), 2);
        assert_eq!(source.record_info(0), Some((2, "water")));
        assert_eq!(source.record_info(1), Some((8, "other")));
        assert_eq!(
            source.read_record(1).unwrap().1.unwrap().elements,
            [Element(6)]
        );
    }

    #[test]
    fn trailing_garbage_is_ignored() {
        assert_eq!(num_frames(&format!("{WATER}*** job finished\n")), 1);
    }

    #[test]
    fn a_malformed_atom_in_a_later_frame_fails_only_that_frame() {
        let text = format!("{WATER}3\nbad\nO 0 0 oops\nH 2 0 0\nH 3 0 0\n");
        let mut result = parse(&text).unwrap();
        assert_eq!(result.trajectory.num_frames(), 2);
        assert!(result.trajectory.read_frame(0).is_ok());
        assert!(result.trajectory.read_frame(1).is_err());
    }

    #[test]
    fn energies_from_xtb_and_crest_comments() {
        let frame = |comment: &str| format!("1\n{comment}\nH 0 0 0\n");
        let xtb = format!(
            "{}{}",
            frame(" energy: -1.5 gnorm: 0.1 xtb: 6.6.1"),
            frame(" energy: -1.75 gnorm: 0.01 xtb: 6.6.1")
        );
        assert_eq!(parse(&xtb).unwrap().energies, Some(vec![-1.5, -1.75]));
        let partly = format!("{}{}", frame("  -42.5"), frame("no energy"));
        let energies = parse(&partly).unwrap().energies.unwrap();
        assert!(energies[0] == -42.5 && energies[1].is_nan());
        assert_eq!(parse(WATER).unwrap().energies, None);
    }

    #[test]
    fn huge_atom_count_does_not_allocate() {
        assert!(parse("999999999999\ncomment\nC 0 0 0\n").is_err());
    }

    #[test]
    fn other_files_are_not_xyz() {
        for text in [
            "",
            "\n\n",
            "hello\nworld\n",
            "1\ncomment\nnot an atom line\n",
            "0\n\n",
        ] {
            assert!(
                matches!(parse(text), Err(ParseError::UnknownFormat)),
                "{text:?}"
            );
        }
    }

    #[test]
    fn every_prefix_of_a_file_is_handled() {
        let text = format!("{WATER}{WATER}");
        let last_atom = WATER.trim_end().rfind('\n').unwrap();
        for end in 0..text.len() {
            let frames = num_frames(&text[..end]);
            if end <= last_atom {
                assert_eq!(frames, 0, "cut at {end}");
            } else if (WATER.len()..=WATER.len() + last_atom).contains(&end) {
                assert_eq!(frames, 1, "cut at {end}");
            } else if end > WATER.len() + last_atom {
                let last = &text[WATER.len() + last_atom + 1..end];
                assert_eq!(
                    frames,
                    1 + usize::from(parse_atom(last).is_some()),
                    "cut at {end}"
                );
            }
        }
        assert_eq!(num_frames(&text), 2);
    }
}
