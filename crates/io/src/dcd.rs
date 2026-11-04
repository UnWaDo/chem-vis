//! DCD trajectories as CHARMM, NAMD and OpenMM write them: Fortran records of either byte order,
//! an optional cell before each frame. Every frame has the same size, so a frame is found by its
//! offset, and a file still being written has as many frames as fit.
//!
//! A DCD file has coordinates only; the atoms come from a topology file next to it.

use std::io::{self, Read, Seek, SeekFrom};

use molviz_core::{
    CalcResult, Cell, Element, Frame, FrameClock, SourceError, Topology, TrajectorySource,
};
use molviz_vfs::ReadSeek;

use crate::{ParseError, cell};

/// The AKMA unit of time in picoseconds, in which the header gives the time step.
const AKMA_PS: f64 = 0.048_888_21;

pub(crate) fn looks_like_dcd(head: &[u8]) -> bool {
    head.len() >= 8
        && &head[4..8] == b"CORD"
        && (head[..4] == 84u32.to_le_bytes() || head[..4] == 84u32.to_be_bytes())
}

struct Header {
    little: bool,
    atoms: usize,
    has_cell: bool,
    first_step: i64,
    interval: i64,
    /// In AKMA units.
    time_step: f32,
    data_offset: u64,
}

impl Header {
    fn frame_bytes(&self) -> u64 {
        let coordinates = 3 * (8 + 4 * self.atoms as u64);
        if self.has_cell {
            56 + coordinates
        } else {
            coordinates
        }
    }
}

fn malformed(message: impl Into<String>) -> ParseError {
    ParseError::Malformed {
        line: 0,
        message: message.into(),
    }
}

fn read_header(file: &mut dyn ReadSeek) -> Result<Header, ParseError> {
    file.seek(SeekFrom::Start(0))?;
    let mut first = [0u8; 92];
    file.read_exact(&mut first)?;
    let little = first[..4] == 84u32.to_le_bytes();
    let int = |bytes: &[u8]| {
        let bytes: [u8; 4] = bytes.try_into().expect("four bytes");
        if little {
            i32::from_le_bytes(bytes)
        } else {
            i32::from_be_bytes(bytes)
        }
    };
    // After the marker and "CORD", twenty control words.
    let control = |i: usize| int(&first[8 + 4 * i..12 + 4 * i]);
    let fixed_atoms = control(8);
    let time_step = f32::from_bits(control(9) as u32);
    let charmm = control(19) != 0;
    if fixed_atoms != 0 {
        return Err(malformed("DCD files with fixed atoms are not supported"));
    }
    if charmm && control(11) != 0 {
        return Err(malformed(
            "DCD files with a fourth dimension are not supported",
        ));
    }

    // The title record, of any length, then the atom count.
    let mut marker = [0u8; 4];
    file.read_exact(&mut marker)?;
    let title = int(&marker);
    if !(4..=100_000).contains(&title) {
        return Err(malformed("the DCD title record is broken"));
    }
    file.seek(SeekFrom::Current(i64::from(title) + 4))?;
    let mut atoms = [0u8; 12];
    file.read_exact(&mut atoms)?;
    let count = int(&atoms[4..8]);
    if int(&atoms[..4]) != 4 || count <= 0 {
        return Err(malformed("the DCD atom count record is broken"));
    }
    Ok(Header {
        little,
        atoms: count as usize,
        has_cell: charmm && control(10) != 0,
        first_step: i64::from(control(1)),
        interval: i64::from(control(2)).max(1),
        time_step,
        data_offset: file.stream_position()?,
    })
}

pub(crate) fn open(mut file: Box<dyn ReadSeek>) -> Result<CalcResult, ParseError> {
    let header = read_header(file.as_mut())?;
    let length = file.seek(SeekFrom::End(0))?;
    let frames = (length.saturating_sub(header.data_offset) / header.frame_bytes()) as usize;
    if frames == 0 {
        return Err(ParseError::NoFrames);
    }
    let steps: Vec<u64> = (0..frames as i64)
        .map(|i| (header.first_step + i * header.interval).max(0) as u64)
        .collect();
    let time_step = f64::from(header.time_step) * AKMA_PS;
    let times = (time_step > 0.0).then(|| steps.iter().map(|&s| s as f64 * time_step).collect());
    let atoms = header.atoms;
    let mut result = CalcResult::new(
        Topology::new(vec![Element::UNKNOWN; atoms], Vec::new()),
        Box::new(DcdSource {
            file,
            header,
            frames,
        }),
    );
    result.clock = FrameClock {
        steps: Some(steps),
        times,
    };
    Ok(result)
}

struct DcdSource {
    file: Box<dyn ReadSeek>,
    header: Header,
    frames: usize,
}

impl DcdSource {
    fn read_record(&mut self, bytes: usize) -> io::Result<Vec<u8>> {
        let mut record = vec![0u8; bytes + 8];
        self.file.read_exact(&mut record)?;
        Ok(record[4..4 + bytes].to_vec())
    }
}

impl TrajectorySource for DcdSource {
    fn num_atoms(&self) -> usize {
        self.header.atoms
    }

    fn num_frames(&self) -> usize {
        self.frames
    }

    fn read_frame(&mut self, index: usize) -> Result<Frame, SourceError> {
        if index >= self.frames {
            return Err("no such frame".into());
        }
        let offset = self.header.data_offset + index as u64 * self.header.frame_bytes();
        self.file.seek(SeekFrom::Start(offset))?;
        let little = self.header.little;
        let mut cell = None;
        if self.header.has_cell {
            let record = self.read_record(48)?;
            let value = |i: usize| {
                let bytes: [u8; 8] = record[8 * i..8 * i + 8].try_into().expect("eight bytes");
                if little {
                    f64::from_le_bytes(bytes)
                } else {
                    f64::from_be_bytes(bytes)
                }
            };
            // A, gamma, B, beta, alpha, C; newer writers give the angles as cosines.
            let [a, gamma, b, beta, alpha, c] = std::array::from_fn(value);
            let angle = |x: f64| {
                if x.abs() <= 1.0 {
                    x.acos().to_degrees()
                } else {
                    x
                }
            };
            cell = cell::from_parameters([a, b, c], [angle(alpha), angle(beta), angle(gamma)]).map(
                |vectors| Cell {
                    origin: [0.0; 3],
                    vectors,
                },
            );
        }
        let atoms = self.header.atoms;
        let mut axes = Vec::with_capacity(3);
        for _ in 0..3 {
            let record = self.read_record(4 * atoms)?;
            let values: Vec<f32> = record
                .as_chunks::<4>()
                .0
                .iter()
                .map(|&b| {
                    if little {
                        f32::from_le_bytes(b)
                    } else {
                        f32::from_be_bytes(b)
                    }
                })
                .collect();
            axes.push(values);
        }
        let positions = (0..atoms)
            .map(|i| [axes[0][i], axes[1][i], axes[2][i]])
            .collect();
        Ok(Frame {
            positions,
            comment: String::new(),
            cell,
        })
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::io::Cursor;

    use super::*;

    /// A DCD file as OpenMM writes it, of `frames` frames of `atoms` atoms at x = frame + atom.
    pub(crate) fn write_dcd(atoms: usize, frames: usize, cell: bool) -> Vec<u8> {
        let mut out = Vec::new();
        let record = |out: &mut Vec<u8>, body: &[u8]| {
            out.extend((body.len() as u32).to_le_bytes());
            out.extend(body);
            out.extend((body.len() as u32).to_le_bytes());
        };
        let mut control = [0i32; 20];
        control[0] = frames as i32;
        control[1] = 1000;
        control[2] = 500;
        control[9] = (0.002 / AKMA_PS as f32).to_bits() as i32;
        control[10] = i32::from(cell);
        control[19] = 24;
        let mut first = b"CORD".to_vec();
        first.extend(control.iter().flat_map(|c| c.to_le_bytes()));
        record(&mut out, &first);
        let mut title = 1i32.to_le_bytes().to_vec();
        title.extend([b' '; 80]);
        record(&mut out, &title);
        record(&mut out, &(atoms as i32).to_le_bytes());
        for frame in 0..frames {
            if cell {
                let parameters = [20.0f64, 0.0, 20.0, 0.0, 0.0, 20.0];
                let body: Vec<u8> = parameters.iter().flat_map(|p| p.to_le_bytes()).collect();
                record(&mut out, &body);
            }
            for axis in 0..3 {
                let body: Vec<u8> = (0..atoms)
                    .flat_map(|atom| {
                        let x = if axis == 0 {
                            (frame + atom) as f32
                        } else {
                            0.0
                        };
                        x.to_le_bytes()
                    })
                    .collect();
                record(&mut out, &body);
            }
        }
        out
    }

    #[test]
    fn frames_by_offset_with_cells_and_times() {
        let bytes = write_dcd(3, 4, true);
        assert!(looks_like_dcd(&bytes));
        let mut result = crate::open(Box::new(Cursor::new(bytes))).unwrap();
        assert_eq!(result.trajectory.num_atoms(), 3);
        assert_eq!(result.trajectory.num_frames(), 4);
        let frame = result.trajectory.read_frame(2).unwrap();
        assert_eq!(frame.positions[1], [3.0, 0.0, 0.0]);
        // Cosines of 90 degrees.
        assert!((frame.cell.unwrap().vectors[1][1] - 20.0).abs() < 1e-4);
        assert_eq!(
            result.clock.steps.as_deref(),
            Some(&[1000, 1500, 2000, 2500][..])
        );
        let times = result.clock.times.unwrap();
        assert!((times[1] - 3.0).abs() < 1e-3, "{times:?}");
    }

    #[test]
    fn a_file_being_written_has_the_frames_that_fit() {
        let mut bytes = write_dcd(5, 3, false);
        bytes.truncate(bytes.len() - 10);
        let result = crate::open(Box::new(Cursor::new(bytes))).unwrap();
        assert_eq!(result.trajectory.num_frames(), 2);
    }
}
