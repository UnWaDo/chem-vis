//! File format detection and parsers.

mod gaussian;
mod orca;
mod steps;
mod text;
mod xyz;

use std::io::{self, Read, Seek, SeekFrom};

use molviz_core::CalcResult;
use molviz_vfs::ReadSeek;

/// How many leading bytes format detection looks at.
const HEAD_SIZE: u64 = 8192;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Xyz,
    Orca,
    /// Also the `g98.out` that xtb writes.
    Gaussian,
    /// The console output of xtb or CREST, which has no coordinates.
    XtbLog,
    CrestLog,
}

#[derive(Debug, thiserror::Error)]
pub enum ParseError {
    #[error("could not read the file: {0}")]
    Io(#[from] io::Error),
    #[error(
        "the file format is not recognised; supported are xyz (also from xtb and CREST) and \
         ORCA and Gaussian output"
    )]
    UnknownFormat,
    #[error("this is the console output of {program}, which has no coordinates; open {instead}")]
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
    let text = String::from_utf8_lossy(head);
    // ORCA and CREST print the banners of programs they call, so look for them first.
    if orca::looks_like_orca(&text) {
        Some(Format::Orca)
    } else if gaussian::looks_like_gaussian(&text) {
        Some(Format::Gaussian)
    } else if text.contains("C R E S T") {
        Some(Format::CrestLog)
    } else if text.contains("x T B") {
        Some(Format::XtbLog)
    } else if xyz::looks_like_xyz(head) {
        Some(Format::Xyz)
    } else {
        None
    }
}

/// Detects the format of a file and reads it. Frames of xyz files are read later, on demand.
pub fn open(mut file: Box<dyn ReadSeek>) -> Result<CalcResult, ParseError> {
    let mut head = Vec::new();
    file.seek(SeekFrom::Start(0))?;
    file.as_mut().take(HEAD_SIZE).read_to_end(&mut head)?;
    file.seek(SeekFrom::Start(0))?;
    match detect_format(&head) {
        Some(Format::Xyz) => xyz::open(file),
        Some(Format::Orca) => orca::open(file),
        Some(Format::Gaussian) => gaussian::open(file),
        Some(Format::XtbLog) => Err(ParseError::NoCoordinates {
            program: "xtb",
            instead: "xtbopt.xyz, xtbopt.log, xtb.trj or g98.out",
        }),
        Some(Format::CrestLog) => Err(ParseError::NoCoordinates {
            program: "CREST",
            instead: "crest_conformers.xyz or crest_best.xyz",
        }),
        None => Err(ParseError::UnknownFormat),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_by_content() {
        let cases: [(&str, Option<Format>); 6] = [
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
            ("1\n\nH 0 0 0\n", Some(Format::Xyz)),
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
