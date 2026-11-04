//! The CSV of OpenMM's StateDataReporter: a header of quoted names with units, as
//! `#"Step","Time (ps)","Potential Energy (kJ/mole)"`, then a row a report.

use std::io::BufReader;

use molviz_core::{Series, SeriesAxis};
use molviz_vfs::ReadSeek;

use crate::ParseError;
use crate::text::Lines;

pub(crate) fn looks_like_csv(head: &str) -> bool {
    head.starts_with("#\"")
}

/// "Potential Energy (kJ/mole)" as name and unit.
fn name_and_unit(header: &str) -> (String, String) {
    let header = header.trim().trim_matches('"');
    match header.rsplit_once(" (") {
        Some((name, unit)) if unit.ends_with(')') => {
            (name.to_owned(), unit.trim_end_matches(')').to_owned())
        }
        _ => (header.to_owned(), String::new()),
    }
}

/// Every column but the step, time and progress, against the step if there is one, or else the
/// time. A last row cut short is left out.
pub(crate) fn read_csv(file: Box<dyn ReadSeek>) -> Result<Vec<Series>, ParseError> {
    let mut lines = Lines::new(BufReader::new(file));
    let Some(header) = lines.next_line()? else {
        return Ok(Vec::new());
    };
    let columns: Vec<(String, String)> = header
        .trim_start_matches('#')
        .split(',')
        .map(name_and_unit)
        .collect();
    let position = |name: &str| columns.iter().position(|(n, _)| n == name);
    let (axis, x) = match (position("Step"), position("Time")) {
        (Some(step), _) => (SeriesAxis::Step, step),
        (None, Some(time)) => (SeriesAxis::Time, time),
        (None, None) => return Ok(Vec::new()),
    };
    let skipped = [
        "Step",
        "Time",
        "Elapsed Time",
        "Speed",
        "Progress",
        "Time Remaining",
    ];
    let mut series: Vec<(usize, Series)> = columns
        .iter()
        .enumerate()
        .filter(|(_, (name, _))| !skipped.contains(&name.as_str()))
        .map(|(index, (name, unit))| {
            (
                index,
                Series {
                    name: name.clone(),
                    unit: unit.clone(),
                    axis,
                    x: Vec::new(),
                    y: Vec::new(),
                },
            )
        })
        .collect();
    while let Some(line) = lines.next_line()? {
        let values: Vec<Option<f64>> = line.split(',').map(|v| v.trim().parse().ok()).collect();
        if values.len() != columns.len() {
            continue;
        }
        let Some(at) = values[x] else {
            continue;
        };
        for (index, series) in &mut series {
            if let Some(value) = values[*index] {
                series.x.push(at);
                series.y.push(value);
            }
        }
    }
    Ok(series.into_iter().map(|(_, s)| s).collect())
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    #[test]
    fn columns_with_units_against_time() {
        let csv = "#\"Time (ps)\",\"Potential Energy (kJ/mole)\",\"Temperature (K)\"\n\
                   0.002,-28985.26,226.7\n0.004,-28875.16,201.4\n0.006,-288";
        assert!(looks_like_csv(csv));
        let series = read_csv(Box::new(Cursor::new(csv.as_bytes().to_vec()))).unwrap();
        assert_eq!(series.len(), 2);
        assert_eq!(series[0].name, "Potential Energy");
        assert_eq!(series[0].unit, "kJ/mole");
        assert_eq!(series[1].unit, "K");
        assert_eq!(series[0].axis, SeriesAxis::Time);
        assert_eq!(series[1].x, [0.002, 0.004]);
    }

    #[test]
    fn the_step_is_the_axis_when_there_is_one() {
        let csv = "#\"Step\",\"Time (ps)\",\"Speed (ns/day)\",\"Temperature (K)\"\n10,0.02,5,300\n";
        let series = read_csv(Box::new(Cursor::new(csv.as_bytes().to_vec()))).unwrap();
        assert_eq!(series.len(), 1);
        assert_eq!((series[0].axis, series[0].x[0]), (SeriesAxis::Step, 10.0));
    }
}
