//! File format detection and parsers.

mod cell;
mod dataset;
mod dcd;
mod gaussian;
mod h5md;
mod lammps;
mod openmm;
mod orca;
mod pdb;
pub mod project;
mod steps;
mod source;
mod summary;
mod text;
mod volume;
pub use volume::open_xtb_molden;
mod xtc;
mod xyz;

use std::io::{self, Read, SeekFrom};

use molviz_core::{CalcResult, Series};
use molviz_vfs::ReadSeek;

pub use dataset::{companion_candidates, open_with_neighbors};

/// How many leading bytes format detection looks at.
/// How much of a file tells its format.
pub const HEAD_SIZE: u64 = 8192;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Xyz,
    H5md,
    Cube,
    Fchk,
    Molden,
    Orca,
    OrcaHessian,
    /// Also the `g98.out` that xtb writes.
    Gaussian,
    /// The console output of xtb or CREST, which has no coordinates.
    XtbLog,
    CrestLog,
    Pdb,
    /// Coordinates only; the atoms come from a file next to it.
    Dcd,
    Xtc,
    LammpsData,
    LammpsDump,
    /// Thermodynamic output: series, no coordinates.
    LammpsLog,
    /// The reporter output of OpenMM: series, no coordinates.
    OpenMmCsv,
}

impl Format {
    /// Whether the format has only logged quantities, to plot with a trajectory.
    pub fn is_series(self) -> bool {
        matches!(self, Self::LammpsLog | Self::OpenMmCsv)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ParseError {
    #[error("{0}")]
    Data(String),
    #[error("could not read the file: {0}")]
    Io(#[from] io::Error),
    #[error(
        "the file format is not recognised; supported are xyz (also from xtb and CREST), ORCA \
         and Gaussian output, PDB, DCD, XTC, H5MD, Cube, FCHK, Molden, and LAMMPS data and dump files"
    )]
    UnknownFormat,
    #[error("this is the {program} output, which has no coordinates; open {instead}")]
    NoCoordinates {
        program: &'static str,
        instead: &'static str,
    },
    #[error("ORCA Hessian companion file: open the matching ORCA output to view its printed geometry and modes")]
    HessianCompanion,
    #[error("the file has no complete geometries")]
    NoFrames,
    #[error("line {line}: {message}")]
    Malformed { line: u64, message: String },
}

/// Determines the format from the first bytes of a file, whatever its name.
pub fn detect_format(head: &[u8]) -> Option<Format> {
    if head.starts_with(b"\x89HDF\r\n\x1a\n") {
        return Some(Format::H5md);
    }
    if dcd::looks_like_dcd(head) {
        return Some(Format::Dcd);
    }
    if xtc::looks_like_xtc(head) {
        return Some(Format::Xtc);
    }
    let text = String::from_utf8_lossy(head);
    if let Some(format) = volume::detect(&text) {
        return Some(format);
    }
    // ORCA and CREST print the banners of programs they call, so look for them first.
    let format = if text.trim_start().lines().next().is_some_and(|line| line.trim_end() == "$orca_hessian_file") {
        Format::OrcaHessian
    } else if orca::looks_like_orca(&text) {
        Format::Orca
    } else if gaussian::looks_like_gaussian(&text) {
        Format::Gaussian
    } else if text.contains("C R E S T") {
        Format::CrestLog
    } else if text.contains("x T B") {
        Format::XtbLog
    } else if lammps::looks_like_dump(&text) {
        Format::LammpsDump
    } else if lammps::looks_like_log(&text) {
        Format::LammpsLog
    } else if openmm::looks_like_csv(&text) {
        Format::OpenMmCsv
    } else if lammps::looks_like_data(&text) {
        Format::LammpsData
    } else if pdb::looks_like_pdb(&text) {
        Format::Pdb
    } else if xyz::looks_like_xyz(head) {
        Format::Xyz
    } else {
        return None;
    };
    Some(format)
}

/// The format of a file, from its first bytes.
pub fn detect_file_format(file: &mut dyn ReadSeek) -> Result<Option<Format>, ParseError> {
    let mut head = Vec::new();
    file.seek(SeekFrom::Start(0))?;
    file.take(HEAD_SIZE).read_to_end(&mut head)?;
    file.seek(SeekFrom::Start(0))?;
    Ok(detect_format(&head))
}

/// Detects the format of a file and reads it. Frames of trajectories are read later, on demand.
pub fn open(mut file: Box<dyn ReadSeek>) -> Result<CalcResult, ParseError> {
    match detect_file_format(file.as_mut())? {
        Some(format) => open_as(format, file),
        None => Err(ParseError::UnknownFormat),
    }
}

/// Read the original text of a report even when its coordinates live in a companion file.
pub fn text_source(file: Box<dyn ReadSeek>) -> Box<dyn molviz_core::TextSource> {
    source::share(file).1
}

fn open_as(format: Format, file: Box<dyn ReadSeek>) -> Result<CalcResult, ParseError> {
    let (file, source) = if matches!(format, Format::Dcd | Format::Xtc | Format::H5md) {
        (file, None)
    } else {
        let (file, source) = source::share(file);
        (file, Some(source))
    };
    let mut result = match format {
        Format::H5md => h5md::open(file),
        Format::Cube | Format::Fchk | Format::Molden => volume::open(format, file),
        Format::Xyz => xyz::open(file),
        Format::Orca => orca::open(file),
        Format::OrcaHessian => Err(ParseError::HessianCompanion),
        Format::Gaussian => gaussian::open(file),
        Format::Pdb => pdb::open(file),
        Format::Dcd => dcd::open(file),
        Format::Xtc => xtc::open(file),
        Format::LammpsData => lammps::open_data(file),
        Format::LammpsDump => lammps::open_dump(file),
        Format::XtbLog => Err(ParseError::NoCoordinates {
            program: "console xtb",
            instead: "xtbopt.xyz, xtbopt.log, xtb.trj or g98.out",
        }),
        Format::CrestLog => Err(ParseError::NoCoordinates {
            program: "console CREST",
            instead: "crest_conformers.xyz or crest_best.xyz",
        }),
        Format::LammpsLog => Err(ParseError::NoCoordinates {
            program: "LAMMPS thermo",
            instead: "the dump or data file next to it",
        }),
        Format::OpenMmCsv => Err(ParseError::NoCoordinates {
            program: "OpenMM reporter",
            instead: "the trajectory (DCD, XTC or PDB) next to it",
        }),
    }?;
    result.source = source;
    Ok(result)
}

/// The logged quantities of log.lammps or an OpenMM CSV; nothing for other formats.
pub fn read_series(mut file: Box<dyn ReadSeek>) -> Result<Vec<Series>, ParseError> {
    match detect_file_format(file.as_mut())? {
        Some(Format::LammpsLog) => lammps::read_log(file),
        Some(Format::OpenMmCsv) => openmm::read_csv(file),
        _ => Ok(Vec::new()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_by_content() {
        let cases: [(&str, Option<Format>); 12] = [
            ("\n   * O   R   C   A *\n", Some(Format::Orca)),
            (
                " Entering Gaussian System, Link 0=g16\n",
                Some(Format::Gaussian),
            ),
            (
                "      |                           x T B                           |\n",
                Some(Format::XtbLog),
            ),
            (
                "       |                 C R E S T                  |\n",
                Some(Format::CrestLog),
            ),
            ("$orca_hessian_file\n$hessian\n", Some(Format::OrcaHessian)),
            ("1\n\nH 0 0 0\n", Some(Format::Xyz)),
            (
                "HETATM    1  O   HOH A   1       0.000   0.000   0.117  1.00  0.00           O\n",
                Some(Format::Pdb),
            ),
            ("ITEM: TIMESTEP\n0\n", Some(Format::LammpsDump)),
            ("LAMMPS (2 Aug 2023)\n", Some(Format::LammpsLog)),
            ("#\"Step\",\"Temperature (K)\"\n", Some(Format::OpenMmCsv)),
            (
                "# data\n\n3 atoms\n2 atom types\n\n0 1 xlo xhi\n",
                Some(Format::LammpsData),
            ),
            ("%PDF-1.7\n", None),
        ];
        for (head, format) in cases {
            assert_eq!(detect_format(head.as_bytes()), format, "{head:?}");
        }
    }

    #[test]
    fn console_logs_explain_what_to_open() {
        let log = "      |                           x T B                           |\n";
        let error = open(Box::new(io::Cursor::new(log.as_bytes().to_vec())))
            .err()
            .unwrap();
        assert!(error.to_string().contains("xtbopt.xyz"));
    }
}
