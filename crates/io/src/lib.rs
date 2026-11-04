//! File format detection and parsers.

mod xyz;

use std::io::{self, Read, Seek, SeekFrom};

use molviz_core::CalcResult;
use molviz_vfs::ReadSeek;

/// How many leading bytes format detection looks at.
const HEAD_SIZE: u64 = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Xyz,
}

#[derive(Debug, thiserror::Error)]
pub enum ParseError {
    #[error("could not read the file: {0}")]
    Io(#[from] io::Error),
    #[error("the file format is not recognised")]
    UnknownFormat,
    #[error("the file has no complete frames")]
    NoFrames,
    #[error("line {line}: {message}")]
    Malformed { line: u64, message: String },
}

/// Determines the format from the first bytes of a file, whatever its name.
pub fn detect_format(head: &[u8]) -> Option<Format> {
    xyz::looks_like_xyz(head).then_some(Format::Xyz)
}

/// Detects the format of a file and indexes it. Frames are read later, on demand.
pub fn open(mut file: Box<dyn ReadSeek>) -> Result<CalcResult, ParseError> {
    let mut head = Vec::new();
    file.as_mut().take(HEAD_SIZE).read_to_end(&mut head)?;
    file.seek(SeekFrom::Start(0))?;
    match detect_format(&head) {
        Some(Format::Xyz) => xyz::open(file),
        None => Err(ParseError::UnknownFormat),
    }
}
