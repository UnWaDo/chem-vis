//! File format detection and parsers.

#[cfg(feature = "md")]
mod cell;
mod dataset;
#[cfg(feature = "md")]
mod dcd;
pub mod export;
#[cfg(feature = "gaussian")]
mod gaussian;
#[cfg(feature = "h5md")]
mod h5md;
#[cfg(feature = "lammps")]
mod lammps;
#[cfg(feature = "md")]
mod openmm;
#[cfg(feature = "orca")]
mod orca;
#[cfg(feature = "orca")]
mod orca_hess;
#[cfg(feature = "md")]
mod pdb;
pub mod project;
mod source;
#[cfg(any(feature = "orca", feature = "gaussian"))]
mod steps;
#[cfg(feature = "structures")]
mod structures;
#[cfg(any(feature = "orca", feature = "gaussian"))]
mod summary;
mod text;
#[cfg(feature = "orbitals")]
mod volume;
#[cfg(feature = "orbitals")]
pub use volume::open_xtb_molden;
#[cfg(feature = "md")]
mod xtc;
mod xyz;
pub use xyz::{validate_xyz_pattern, xyz_energies};

use std::io::{self, Read, SeekFrom};

use molviz_core::{CalcResult, Series};
use molviz_vfs::ReadSeek;

pub use dataset::{companion_candidates, open_with_neighbors, open_with_neighbors_if};

/// How many leading bytes format detection looks at.
/// How much of a file tells its format.
pub const HEAD_SIZE: u64 = 8192;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Xyz,
    Sdf,
    Mol2,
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
        "the file format is not recognised; supported are XYZ, SDF, MOL, MOL2, ORCA \
         and Gaussian output, PDB, DCD, XTC, H5MD, Cube, FCHK, Molden, and LAMMPS data and dump files"
    )]
    UnknownFormat,
    #[error("The {0:?} reader is disabled. See Settings > Modules.")]
    Disabled(Format),
    #[error("this is the {program} output, which has no coordinates; open {instead}")]
    NoCoordinates {
        program: &'static str,
        instead: &'static str,
    },
    #[error("the file has no complete geometries")]
    NoFrames,
    #[error("line {line}: {message}")]
    Malformed { line: u64, message: String },
}

/// Determines the format from the first bytes of a file, whatever its name.
pub fn detect_format(head: &[u8]) -> Option<Format> {
    #[cfg(feature = "h5md")]
    if head.starts_with(b"\x89HDF\r\n\x1a\n") {
        return Some(Format::H5md);
    }
    #[cfg(feature = "md")]
    {
        if dcd::looks_like_dcd(head) {
            return Some(Format::Dcd);
        }
        if xtc::looks_like_xtc(head) {
            return Some(Format::Xtc);
        }
    }
    let text = String::from_utf8_lossy(head);
    #[cfg(feature = "structures")]
    if let Some(format) = structures::detect(&text) {
        return Some(format);
    }
    #[cfg(feature = "orbitals")]
    if let Some(format) = volume::detect(&text) {
        return Some(format);
    }
    // ORCA and CREST print the banners of programs they call, so look for them first.
    #[cfg(feature = "orca")]
    {
        if text
            .trim_start_matches('\u{feff}')
            .trim_start()
            .lines()
            .next()
            .is_some_and(|line| line.trim_end() == "$orca_hessian_file")
        {
            return Some(Format::OrcaHessian);
        }
        if orca::looks_like_orca(&text) {
            return Some(Format::Orca);
        }
    }
    #[cfg(feature = "gaussian")]
    if gaussian::looks_like_gaussian(&text) {
        return Some(Format::Gaussian);
    }
    if text.contains("C R E S T") {
        return Some(Format::CrestLog);
    }
    if text.contains("x T B") {
        return Some(Format::XtbLog);
    }
    #[cfg(feature = "lammps")]
    {
        if lammps::looks_like_dump(&text) {
            return Some(Format::LammpsDump);
        }
        if lammps::looks_like_log(&text) {
            return Some(Format::LammpsLog);
        }
    }
    #[cfg(feature = "md")]
    if openmm::looks_like_csv(&text) {
        return Some(Format::OpenMmCsv);
    }
    #[cfg(feature = "lammps")]
    if lammps::looks_like_data(&text) {
        return Some(Format::LammpsData);
    }
    #[cfg(feature = "md")]
    if pdb::looks_like_pdb(&text) {
        return Some(Format::Pdb);
    }
    xyz::looks_like_xyz(head).then_some(Format::Xyz)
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
pub fn open(file: Box<dyn ReadSeek>) -> Result<CalcResult, ParseError> {
    open_if(file, |_| true)
}

/// Applies the reader policy before parsing or loading a trajectory.
pub fn open_if(
    mut file: Box<dyn ReadSeek>,
    enabled: impl Fn(Format) -> bool,
) -> Result<CalcResult, ParseError> {
    match detect_file_format(file.as_mut())? {
        Some(format) if !enabled(format) => Err(ParseError::Disabled(format)),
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
        #[cfg(feature = "h5md")]
        Format::H5md => h5md::open(file),
        #[cfg(feature = "orbitals")]
        Format::Cube | Format::Fchk | Format::Molden => volume::open(format, file),
        Format::Xyz => xyz::open(file),
        #[cfg(feature = "structures")]
        Format::Sdf | Format::Mol2 => structures::open(format, file),
        #[cfg(feature = "orca")]
        Format::Orca => orca::open(file),
        #[cfg(feature = "orca")]
        Format::OrcaHessian => orca_hess::open(file),
        #[cfg(feature = "gaussian")]
        Format::Gaussian => gaussian::open(file),
        #[cfg(feature = "md")]
        Format::Pdb => pdb::open(file),
        #[cfg(feature = "md")]
        Format::Dcd => dcd::open(file),
        #[cfg(feature = "md")]
        Format::Xtc => xtc::open(file),
        #[cfg(feature = "lammps")]
        Format::LammpsData => lammps::open_data(file),
        #[cfg(feature = "lammps")]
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
        #[allow(unreachable_patterns)]
        _ => Err(ParseError::Disabled(format)),
    }?;
    result.source = source;
    Ok(result)
}

/// The logged quantities of log.lammps or an OpenMM CSV; nothing for other formats.
pub fn read_series(mut file: Box<dyn ReadSeek>) -> Result<Vec<Series>, ParseError> {
    match detect_file_format(file.as_mut())? {
        #[cfg(feature = "lammps")]
        Some(Format::LammpsLog) => lammps::read_log(file),
        #[cfg(feature = "md")]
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
            let format = format.filter(|f| match f {
                Format::Orca | Format::OrcaHessian => cfg!(feature = "orca"),
                Format::Gaussian => cfg!(feature = "gaussian"),
                Format::Pdb | Format::OpenMmCsv => cfg!(feature = "md"),
                Format::LammpsDump | Format::LammpsLog | Format::LammpsData => {
                    cfg!(feature = "lammps")
                }
                _ => true,
            });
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
