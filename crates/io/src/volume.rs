//! Single-geometry volumetric formats.
mod fchk;
mod molden;
mod orbitals;

use crate::{Format, ParseError};
use molviz_core::{CalcResult, Element, Frame, Grid, InMemoryTrajectory, Topology, VolumeSource};
use molviz_vfs::ReadSeek;
use std::{borrow::Cow, io::Read};

const BOHR: f64 = 0.529177210903;
type Result<T> = std::result::Result<T, String>;
/// xTB writes normalized primitives but leaves its Molden title blank.
pub fn open_xtb_molden(data: &str) -> std::result::Result<CalcResult, ParseError> {
    molden::parse_impl(data, true).map_err(ParseError::Data)
}

pub fn detect(text: &str) -> Option<Format> {
    if text
        .trim_start()
        .to_ascii_lowercase()
        .starts_with("[molden format]")
    {
        return Some(Format::Molden);
    }
    if text
        .lines()
        .take(8)
        .any(|l| l.starts_with("Number of atoms ") && l.split_whitespace().nth(3) == Some("I"))
    {
        return Some(Format::Fchk);
    }
    let mut lines = text.lines().skip(2);
    for i in 0..4 {
        let row: Vec<_> = lines.next()?.split_whitespace().collect();
        if !(row.len() == 4 || (i == 0 && row.len() == 5))
            || row[0].parse::<i32>().is_err()
            || !row[1..4].iter().all(|x| number(x).is_ok())
        {
            return None;
        }
    }
    Some(Format::Cube)
}
pub fn open(
    format: Format,
    mut file: Box<dyn ReadSeek>,
) -> std::result::Result<CalcResult, ParseError> {
    let mut data = String::new();
    file.read_to_string(&mut data)?;
    match format {
        Format::Cube => cube(&data),
        Format::Fchk => fchk::parse(&data),
        Format::Molden => molden::parse(&data),
        _ => unreachable!(),
    }
    .map_err(|e| ParseError::Data(format!("{format:?}: {e}")))
}
fn number(s: &str) -> Result<f64> {
    let n = if s.contains(['d', 'D']) {
        s.replace(['d', 'D'], "E").parse::<f64>()
    } else {
        s.parse::<f64>()
    };
    n.ok()
        .filter(|x| x.is_finite())
        .ok_or_else(|| format!("invalid number {s}"))
}
fn triple(s: &[&str], scale: f64) -> Result<[f32; 3]> {
    if s.len() != 3 {
        return Err("expected three coordinates".into());
    }
    Ok([
        (number(s[0])? * scale) as f32,
        (number(s[1])? * scale) as f32,
        (number(s[2])? * scale) as f32,
    ])
}
fn geometry(
    elements: Vec<Element>,
    positions: Vec<[f32; 3]>,
    volume: Box<dyn VolumeSource>,
) -> Result<CalcResult> {
    if elements.len() != positions.len() {
        return Err("missing atom coordinates".into());
    }
    let bonds = molviz_core::detect_bonds(&elements, &positions);
    let mut result = CalcResult::new(
        Topology::new(elements, bonds),
        Box::new(InMemoryTrajectory::new(vec![Frame::new(positions)])),
    );
    result.volume = Some(volume);
    Ok(result)
}
struct Cube {
    labels: Vec<String>,
    grids: Vec<Grid>,
}
impl VolumeSource for Cube {
    fn is_cube(&self) -> bool {
        true
    }
    fn labels(&self) -> &[String] {
        &self.labels
    }
    fn default_level(&self) -> f32 {
        let max = self.grids[0]
            .values
            .iter()
            .map(|v| v.abs())
            .fold(0., f32::max);
        if max > 0.02 {
            0.02
        } else {
            (max * 0.2).max(1e-10)
        }
    }
    fn grid(&self, i: usize) -> Result<Cow<'_, Grid>> {
        self.grids
            .get(i)
            .map(Cow::Borrowed)
            .ok_or_else(|| "no such field".into())
    }
}
fn cube(data: &str) -> Result<CalcResult> {
    let mut lines = data.lines();
    lines.next();
    let title = lines.next().unwrap_or("").trim();
    let mut row = || -> Result<Vec<&str>> {
        Ok(lines
            .next()
            .ok_or("truncated Cube header")?
            .split_whitespace()
            .collect())
    };
    let header = row()?;
    if !(4..=5).contains(&header.len()) {
        return Err("invalid atom count and origin".into());
    }
    let nat = header[0].parse::<i32>().map_err(|_| "invalid atom count")?;
    let count = nat.unsigned_abs() as usize;
    let mut size = [0; 3];
    let mut axes = [[0.; 3]; 3];
    let mut signs = [false; 3];
    for i in 0..3 {
        let r = row()?;
        if r.len() != 4 {
            return Err("invalid grid axis".into());
        }
        let n = r[0].parse::<i32>().map_err(|_| "invalid grid size")?;
        size[i] = n.unsigned_abs() as usize;
        signs[i] = n < 0;
        axes[i] = triple(&r[1..], if n < 0 { 1. } else { BOHR })?;
    }
    if signs.iter().any(|s| *s != signs[0]) || size.contains(&0) {
        return Err("inconsistent grid dimensions or units".into());
    }
    let scale = if signs[0] { 1. } else { BOHR };
    let origin = triple(&header[1..4], scale)?;
    let mut elements = Vec::new();
    let mut positions = Vec::new();
    for _ in 0..count {
        let r = row()?;
        if r.len() != 5 {
            return Err("invalid atom record".into());
        }
        elements.push(Element(r[0].parse().map_err(|_| "invalid atomic number")?));
        positions.push(triple(&r[2..], scale)?);
    }
    let mut tokens = lines.flat_map(str::split_whitespace);
    let fields = if nat < 0 {
        tokens.next().ok_or("missing orbital count")?
    } else {
        header.get(4).copied().unwrap_or("1")
    }
    .parse::<usize>()
    .map_err(|_| "invalid field count")?;
    let points = size
        .iter()
        .try_fold(fields, |n, d| n.checked_mul(*d))
        .ok_or("grid too large")?;
    if fields == 0 || fields > 4096 || points > 128_000_000 || points > data.len() {
        return Err("invalid grid extent".into());
    }
    let mut labels = Vec::new();
    let mut grids = Vec::new();
    for i in 0..fields {
        labels.push(if nat < 0 {
            format!("Orbital {}", tokens.next().ok_or("missing orbital ID")?)
        } else if fields == 1 && !title.is_empty() {
            title.to_owned()
        } else {
            format!("Field {}", i + 1)
        });
        grids.push(Grid {
            origin,
            size,
            axes,
            values: Vec::with_capacity(points / fields),
        });
    }
    for i in 0..points {
        grids[i % fields]
            .values
            .push(number(tokens.next().ok_or("truncated voxel data")?)? as f32);
    }
    if tokens.next().is_some() {
        return Err("extra voxel data".into());
    }
    geometry(elements, positions, Box::new(Cube { labels, grids }))
}
