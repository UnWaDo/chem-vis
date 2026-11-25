//! Machine-readable samples for scripts/compare-parsers.py.
use std::{env, fs::File};
fn main() -> Result<(), molviz_core::SourceError> {
    let path = env::args_os().nth(1).ok_or("expected input file")?;
    let mut data = molviz_io::open(Box::new(File::open(path)?))?;
    let elements: Vec<_> = data.topology.elements.iter().map(|e| e.0).collect();
    println!("atoms\t{elements:?}");
    println!("frames\t{}", data.trajectory.num_frames());
    for index in 0..data.trajectory.num_frames() {
        let frame = data.trajectory.read_frame(index)?;
        println!("positions\t{:?}", frame.positions);
        if let Some(cell) = frame.cell {
            println!("cell\t{:?}", cell.vectors);
        }
    }
    if let Some(values) = data.energies {
        for value in values {
            if value.is_finite() {
                println!("energy\t{value}");
            }
        }
    }
    if let Some(values) = &data.clock.times {
        println!("times\t{values:?}");
    }
    for set in &data.charges {
        println!("charge/{}\t{:?}", set.scheme.to_lowercase(), set.charges);
    }
    for v in data.sections.iter().filter_map(|s| {
        if let molviz_core::Section::Vibrations(v) = s {
            Some(v)
        } else {
            None
        }
    }) {
        println!(
            "freq\t{:?}",
            v.modes.iter().map(|m| m.frequency).collect::<Vec<_>>()
        );
        for m in &v.modes {
            println!("mode\t{:?}", m.displacements);
            if let Some(ir) = m.ir_intensity {
                println!("ir\t{ir}");
            }
        }
    }
    if let Some(v) = data.volume {
        println!("fields\t{}", v.labels().len());
        let field = v.default_field();
        println!("field\t{field}");
        for label in v.labels() {
            println!("label\t{label}");
        }
        let grid = v.grid(field)?;
        println!("grid\t{:?}", grid.size);
        // The same lattice points can be independently evaluated by a basis-set library.
        for (i, &value) in grid
            .values
            .iter()
            .enumerate()
            .step_by((grid.values.len() / 700).max(1))
        {
            let [_, ny, nz] = grid.size;
            let idx = [i / (ny * nz), i / nz % ny, i % nz];
            println!("sample\t[{:?},{:?},{}]", idx, grid.point(idx), value);
        }
    }
    Ok(())
}
