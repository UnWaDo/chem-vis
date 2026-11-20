//! GROMACS XTC. Index frame headers and skip coordinate blocks on the VFS reader.
//! Only a requested frame passes through the decompressor.

use std::io::{self, Read, Seek, SeekFrom};
use std::panic::{AssertUnwindSafe, catch_unwind};

use molly::{Header, Magic, XTCReader};
use molviz_core::{
    CalcResult, Cell, Element, Frame, FrameClock, SourceError, Topology, TrajectorySource,
};
use molviz_vfs::ReadSeek;

use crate::ParseError;

pub(crate) fn looks_like_xtc(head: &[u8]) -> bool {
    head.get(..4)
        .is_some_and(|b| b == Magic::XTC_1995.to_be_bytes() || b == Magic::XTC_2023.to_be_bytes())
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

// The largest prefix includes the compression parameters and a 64-bit payload size.
struct Prefix {
    bytes: [u8; Header::SIZE + 40],
    len: usize,
    header: Header,
    payload: u64,
}

impl Prefix {
    fn read(file: &mut dyn ReadSeek) -> io::Result<Self> {
        let mut bytes = [0; Header::SIZE + 40];
        let mut len = Header::SIZE;
        file.read_exact(&mut bytes[..len])?;
        // molly asserts that the two counts agree.
        if bytes[4..8] != bytes[len - 4..len] {
            return Err(invalid("inconsistent atom counts in XTC header"));
        }
        let header = Header::read(&mut &bytes[..len])?;
        if header.natoms == 0 || header.natoms > i32::MAX as usize {
            return Err(invalid("invalid XTC atom count"));
        }
        let atoms = header.natoms as u64;
        let payload = if atoms <= 9 {
            atoms * 12
        } else {
            let count_start = len + 32;
            len = count_start + if header.magic == Magic::Xtc1995 { 4 } else { 8 };
            file.read_exact(&mut bytes[Header::SIZE..len])?;
            let precision =
                f32::from_be_bytes(bytes[Header::SIZE..Header::SIZE + 4].try_into().unwrap());
            if !precision.is_finite() || precision <= 0.0 {
                return Err(invalid("invalid XTC coordinate precision"));
            }
            let count = match header.magic {
                Magic::Xtc1995 => u64::from(u32::from_be_bytes(
                    bytes[count_start..len].try_into().unwrap(),
                )),
                Magic::Xtc2023 => u64::from_be_bytes(bytes[count_start..len].try_into().unwrap()),
            };
            // Each encoded absolute position needs at most three 32-bit coordinates
            // and run flags. Reject impossible lengths before molly sizes its buffers.
            if count < atoms.div_ceil(8) || count > 16 * atoms {
                return Err(invalid("invalid XTC coordinate block length"));
            }
            count.next_multiple_of(4)
        };
        Ok(Self {
            bytes,
            len,
            header,
            payload,
        })
    }
}

struct XtcSource {
    file: Box<dyn ReadSeek>,
    offsets: Vec<u64>,
    atoms: usize,
}

pub(crate) fn open(mut file: Box<dyn ReadSeek>) -> Result<CalcResult, ParseError> {
    let length = file.seek(SeekFrom::End(0))?;
    let mut offsets = Vec::new();
    let mut steps = Vec::new();
    let mut times = Vec::new();
    let mut offset = 0;
    let mut atoms = 0;
    while offset < length {
        file.seek(SeekFrom::Start(offset))?;
        let prefix = match Prefix::read(file.as_mut()) {
            Ok(prefix) => prefix,
            Err(err) if err.kind() == io::ErrorKind::UnexpectedEof => break,
            Err(err) => return Err(err.into()),
        };
        let size = prefix.len as u64 + prefix.payload;
        if size > length - offset {
            break;
        }
        if atoms != 0 && atoms != prefix.header.natoms {
            return Err(invalid("XTC atom count changed between frames").into());
        }
        atoms = prefix.header.natoms;
        offsets.push(offset);
        steps.push(u64::from(prefix.header.step));
        times.push(f64::from(prefix.header.time));
        offset += size;
    }
    if offsets.is_empty() {
        return Err(ParseError::NoFrames);
    }
    let mut result = CalcResult::new(
        Topology::new(vec![Element::UNKNOWN; atoms], Vec::new()),
        Box::new(XtcSource {
            file,
            offsets,
            atoms,
        }),
    );
    result.clock = FrameClock {
        steps: Some(steps),
        times: Some(times),
    };
    Ok(result)
}

impl TrajectorySource for XtcSource {
    fn num_atoms(&self) -> usize {
        self.atoms
    }

    fn num_frames(&self) -> usize {
        self.offsets.len()
    }

    fn read_frame(&mut self, index: usize) -> Result<Frame, SourceError> {
        let offset = *self.offsets.get(index).ok_or("no such XTC frame")?;
        self.file.seek(SeekFrom::Start(offset))?;
        let prefix = Prefix::read(self.file.as_mut())?;
        if prefix.header.natoms != self.atoms {
            return Err(invalid("XTC atom count changed after indexing").into());
        }
        let data = prefix.bytes[..prefix.len].chain(self.file.by_ref().take(prefix.payload));
        let mut decoded = molly::Frame::default();
        // The unbuffered decoder uses assertions for malformed compressed data.
        catch_unwind(AssertUnwindSafe(|| {
            XTCReader::new(data).read_frame(&mut decoded)
        }))
        .map_err(|_| invalid("invalid compressed XTC coordinates"))??;
        let angstroms = |v: [f32; 3]| v.map(|x| x * 10.0);
        let vectors = decoded.boxvec_cols_2d().map(angstroms);
        let cell = (vectors != [[0.0; 3]; 3]).then_some(Cell {
            origin: [0.0; 3],
            vectors,
        });
        Ok(Frame {
            positions: decoded.coords().map(angstroms).collect(),
            comment: String::new(),
            cell,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    fn frame(writer: &mut molly::XTCWriter<&mut Vec<u8>>, atoms: usize, step: u32) {
        let positions = (0..atoms)
            .flat_map(|i| [i as f32 * 0.1, -0.2, step as f32])
            .collect();
        writer
            .write_frame(&molly::Frame {
                positions,
                step,
                time: step as f32 * 0.5,
                boxvec: [1.0, 0.0, 0.0, 0.2, 2.0, 0.0, 0.3, -0.4, 3.0],
                ..Default::default()
            })
            .unwrap();
    }

    #[test]
    fn frames_by_offset_with_cells_clocks_and_an_incomplete_tail() {
        for atoms in [3, 30] {
            for magic in [Magic::Xtc1995, Magic::Xtc2023] {
                let mut bytes = Vec::new();
                let mut writer = molly::XTCWriter::new_with_magic(&mut bytes, magic);
                for step in [0, 2, 7, 9] {
                    frame(&mut writer, atoms, step);
                }
                bytes.truncate(bytes.len() - 3);
                let mut result = crate::open(Box::new(Cursor::new(bytes))).unwrap();
                assert!(result.source.is_none());
                assert_eq!(result.clock.steps.as_deref(), Some([0, 2, 7].as_slice()));
                assert_eq!(
                    result.clock.times.as_deref(),
                    Some([0.0, 1.0, 3.5].as_slice())
                );
                assert_eq!(result.trajectory.num_frames(), 3);
                for (index, z) in [(2, 70.0), (0, 0.0), (1, 20.0)] {
                    let got = result.trajectory.read_frame(index).unwrap();
                    assert_eq!(got.positions.len(), atoms);
                    for (i, p) in got.positions.iter().enumerate() {
                        assert!((p[0] - i as f32).abs() < 0.01);
                        assert!((p[1] + 2.0).abs() < 0.01 && (p[2] - z).abs() < 0.01);
                    }
                    assert_eq!(
                        got.cell.unwrap().vectors,
                        [[10., 0., 0.], [2., 20., 0.], [3., -4., 30.]]
                    );
                }
                assert!(result.trajectory.read_frame(3).is_err());
            }
        }
    }

    #[test]
    fn indexing_skips_compressed_coordinates_and_rejects_inconsistent_headers() {
        let mut bytes = Vec::new();
        let mut writer = molly::XTCWriter::new(&mut bytes);
        frame(&mut writer, 12, 0);
        frame(&mut writer, 12, 1);
        // The decoder rejects an invalid small-integer index; indexing skips this block.
        bytes[84..88].copy_from_slice(&999u32.to_be_bytes());
        let mut result = crate::open(Box::new(Cursor::new(bytes.clone()))).unwrap();
        assert!(result.trajectory.read_frame(0).is_err());
        assert!(result.trajectory.read_frame(1).is_ok());
        bytes[52..56].copy_from_slice(&7u32.to_be_bytes());
        assert!(crate::open(Box::new(Cursor::new(bytes))).is_err());
    }
}
