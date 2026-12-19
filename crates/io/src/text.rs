//! Helpers for line-oriented program output.

#[cfg(any(
    test,
    feature = "orca",
    feature = "gaussian",
    feature = "md",
    feature = "lammps"
))]
use std::io::{self, BufRead};

/// Lines of a file that may not be valid UTF-8 and may still be being written.
#[cfg(any(
    test,
    feature = "orca",
    feature = "gaussian",
    feature = "md",
    feature = "lammps"
))]
pub(crate) struct Lines<R> {
    reader: R,
    buffer: Vec<u8>,
    line: String,
    number: u64,
    #[cfg(any(feature = "orca", feature = "gaussian"))]
    summary: Option<crate::summary::LogSummary>,
}

#[cfg(any(
    test,
    feature = "orca",
    feature = "gaussian",
    feature = "md",
    feature = "lammps"
))]
impl<R: BufRead> Lines<R> {
    pub(crate) fn new(reader: R) -> Self {
        Self {
            reader,
            buffer: Vec::new(),
            line: String::new(),
            number: 0,
            #[cfg(any(feature = "orca", feature = "gaussian"))]
            summary: None,
        }
    }

    #[cfg(any(feature = "orca", feature = "gaussian"))]
    pub(crate) fn with_summary(reader: R, format: crate::Format) -> Self {
        Self { summary: Some(crate::summary::LogSummary::new(format)), ..Self::new(reader) }
    }

    #[cfg(any(feature = "orca", feature = "gaussian"))]
    pub(crate) fn take_summary(&mut self) -> Vec<molviz_core::SummaryBlock> {
        self.summary.take().map_or_else(Vec::new, |summary| summary.finish())
    }

    /// The next line without its line break. A last line without one is taken as cut off by a
    /// running job and is not returned.
    pub(crate) fn next_line(&mut self) -> io::Result<Option<&str>> {
        self.buffer.clear();
        self.reader.read_until(b'\n', &mut self.buffer)?;
        if self.buffer.last() != Some(&b'\n') {
            return Ok(None);
        }
        self.line.clear();
        self.line.push_str(&String::from_utf8_lossy(&self.buffer));
        self.number += 1;
        let line = self.line.trim_end_matches(['\n', '\r']);
        #[cfg(any(feature = "orca", feature = "gaussian"))]
        if let Some(summary) = &mut self.summary {
            summary.observe(line, self.number);
        }
        Ok(Some(line))
    }
}

#[cfg(any(feature = "orca", feature = "gaussian"))]
pub(crate) fn parse_floats<const N: usize>(fields: &[&str]) -> Option<[f32; N]> {
    let mut out = [0.0; N];
    if fields.len() != N {
        return None;
    }
    for (value, field) in out.iter_mut().zip(fields) {
        *value = field.parse::<f32>().ok().filter(|v| v.is_finite())?;
    }
    Some(out)
}

/// The energy in a comment line of a multi-frame xyz, as xtb, CREST and ORCA write them:
/// `energy: -5.07 gnorm: ...`, `... E -76.32`, or a lone number.
pub(crate) fn comment_energy(comment: &str) -> Option<f64> {
    let fields: Vec<&str> = comment
        .split_whitespace()
        .filter(|field| !matches!(*field, ":" | "="))
        .collect();
    let number = |field: &str| field.parse::<f64>().ok().filter(|v| v.is_finite());
    for pair in fields.windows(2) {
        let key = pair[0].trim_end_matches([':', '=']).to_ascii_lowercase();
        if key == "energy" || key == "e" {
            return number(pair[1]);
        }
    }
    // A lone integer is more likely a frame number than an energy.
    fields
        .first()
        .filter(|field| field.contains('.'))
        .and_then(|field| number(field))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn energies_in_comments() {
        let cases = [
            (
                " energy: -5.070544440538 gnorm: 0.000425 xtb: 6.6.1",
                Some(-5.070544440538),
            ),
            (
                "Coordinates from ORCA-job input E -76.326663995508",
                Some(-76.326663995508),
            ),
            ("  -42.35862396", Some(-42.35862396)),
            ("-42.35862396 !CONF1", Some(-42.35862396)),
            ("E = -1.5", Some(-1.5)),
            ("Energy= -1.5", Some(-1.5)),
            ("frame 3", None),
            ("1", None),
            ("", None),
        ];
        for (comment, energy) in cases {
            assert_eq!(comment_energy(comment), energy, "{comment:?}");
        }
    }

    #[test]
    fn unterminated_last_line_is_dropped() {
        let mut lines = Lines::new(&b"one\r\ntwo\nthr"[..]);
        assert_eq!(lines.next_line().unwrap(), Some("one"));
        assert_eq!(lines.next_line().unwrap(), Some("two"));
        assert_eq!(lines.next_line().unwrap(), None);
    }
}
