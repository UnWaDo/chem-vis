//! Read H5MD position hyperslabs through the same seekable source used by projects.

use crate::ParseError;
use hdf5_pure::{Dataset, File, ReadSeekSource};
use molviz_core::{CalcResult, Cell, Element, Frame, SourceError, Topology, TrajectorySource};
use molviz_vfs::ReadSeek;

struct Trajectory {
    positions: Dataset,
    frames: usize,
    atoms: usize,
    scale: f32,
    edges: Option<(Dataset, Vec<u64>, f32, bool)>,
}

fn scale(dataset: &Dataset, time: bool) -> Result<f32, SourceError> {
    let attrs = dataset.attrs()?;
    let unit = attrs
        .get("unit")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_lowercase();
    match (time, unit.as_str()) {
        (false, "" | "angstrom" | "å" | "a") | (true, "" | "ps") => Ok(1.),
        (false, "nm") => Ok(10.),
        (false, "bohr") => Ok(0.5291772),
        (false, "pm") | (true, "fs") => Ok(if time { 0.001 } else { 0.01 }),
        (true, "ns") => Ok(1000.),
        _ => Err(format!("unsupported H5MD unit {unit}").into()),
    }
}
impl TrajectorySource for Trajectory {
    fn num_frames(&self) -> usize {
        self.frames
    }
    fn num_atoms(&self) -> usize {
        self.atoms
    }
    fn read_frame(&mut self, index: usize) -> Result<Frame, SourceError> {
        if index >= self.frames {
            return Err("frame out of bounds".into());
        }
        let raw = self
            .positions
            .read_f32_region(&[index as u64, 0, 0], &[1, self.atoms as u64, 3])?;
        let mut frame = Frame::new(
            raw.chunks_exact(3)
                .map(|v| [v[0], v[1], v[2]].map(|x| x * self.scale))
                .collect(),
        );
        if let Some((ds, shape, scale, variable)) = &self.edges {
            let mut start = vec![0; shape.len()];
            let mut count = shape.clone();
            if *variable {
                start[0] = index as u64;
                count[0] = 1;
            }
            let raw = ds.read_f32_region(&start, &count)?;
            let mut vectors = [[0.; 3]; 3];
            for (i, x) in raw.into_iter().enumerate() {
                if count.last() == Some(&3) && (shape.len() - usize::from(*variable)) == 1 {
                    vectors[i][i] = x * scale;
                } else {
                    vectors[i / 3][i % 3] = x * scale;
                }
            }
            frame.cell = Some(Cell {
                origin: [0.; 3],
                vectors,
            });
        }
        Ok(frame)
    }
}
pub fn open(file: Box<dyn ReadSeek>) -> Result<CalcResult, ParseError> {
    parse(file).map_err(|e| ParseError::Data(format!("H5MD: {e}")))
}
fn parse(file: Box<dyn ReadSeek>) -> Result<CalcResult, SourceError> {
    let hdf = File::from_source(ReadSeekSource::new(file)?)?;
    hdf.group("h5md")
        .map_err(|_| "missing h5md group in HDF5 file")?;
    let particles = hdf.group("particles")?;
    let mut groups = particles
        .groups()?
        .into_iter()
        .filter(|name| particles.dataset(&format!("{name}/position/value")).is_ok());
    let group = particles.group(&groups.next().ok_or("missing position/value")?)?;
    if groups.next().is_some() {
        return Err("multiple position groups are unsupported".into());
    }
    let positions = group.dataset("position/value")?;
    let shape = positions.shape()?;
    let &[frames, atoms, 3] = shape.as_slice() else {
        return Err("expected frames × atoms × 3 coordinates".into());
    };
    if frames == 0 || frames > 10_000_000 || atoms == 0 || atoms > 10_000_000 {
        return Err("invalid trajectory dimensions".into());
    }
    let position_scale = scale(&positions, false)?;
    let edge_data = group
        .dataset("box/edges/value")
        .map(|d| (d, true))
        .or_else(|_| group.dataset("box/edges").map(|d| (d, false)))
        .ok();
    let edges = if let Some((ds, variable)) = edge_data {
        let shape = ds.shape()?;
        if (variable && shape.first() != Some(&frames))
            || !matches!(&shape[usize::from(variable)..], [3] | [3, 3])
        {
            return Err("unsupported box dimensions".into());
        }
        let units = if ds.attrs()?.contains_key("unit") {
            scale(&ds, false)?
        } else {
            position_scale
        };
        Some((ds, shape, units, variable))
    } else {
        None
    };
    let trajectory = Trajectory {
        positions,
        frames: frames as usize,
        atoms: atoms as usize,
        scale: position_scale,
        edges,
    };
    let mut result = CalcResult::new(
        Topology::new(vec![Element::UNKNOWN; atoms as usize], vec![]),
        Box::new(trajectory),
    );
    if let Ok(ds) = group.dataset("position/time") {
        if ds.shape()? == [frames] {
            let unit = scale(&ds, true)? as f64;
            result.clock.times = Some(ds.read_f64()?.iter().map(|v| v * unit).collect());
        }
    }
    if let Ok(ds) = group.dataset("position/step") {
        if ds.shape()? == [frames] {
            result.clock.steps = Some(ds.read_u64()?);
        }
    }
    Ok(result)
}
