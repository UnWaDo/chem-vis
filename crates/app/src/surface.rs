use glam::{Mat3, Vec3};
use molviz_core::Grid;
use molviz_render::SurfaceVertex;

const OFFSETS: [[usize; 3]; 8] = [
    [0, 0, 0],
    [1, 0, 0],
    [0, 1, 0],
    [1, 1, 0],
    [0, 0, 1],
    [1, 0, 1],
    [0, 1, 1],
    [1, 1, 1],
];
// Adjacent cells split each shared face along the same diagonal.
const TETS: [[usize; 4]; 6] = [
    [0, 1, 3, 7],
    [0, 3, 2, 7],
    [0, 2, 6, 7],
    [0, 6, 4, 7],
    [0, 4, 5, 7],
    [0, 5, 1, 7],
];
pub fn mesh(grid: &Grid, level: f32) -> Result<Vec<SurfaceVertex>, String> {
    let [nx, ny, nz] = grid.size;
    if [nx, ny, nz].contains(&0) || !level.is_finite() || level <= 0. {
        return Err("Invalid surface level or grid".into());
    }
    let axes = Mat3::from_cols_array_2d(&grid.axes);
    if axes.determinant().abs() < 1e-15 {
        return Err("Singular grid axes".into());
    }
    let normals = axes.inverse().transpose();
    let value = |[x, y, z]: [usize; 3]| grid.values[(x * ny + y) * nz + z];
    let mut mesh = Vec::new();
    for x in 0..nx - 1 {
        for y in 0..ny - 1 {
            for z in 0..nz - 1 {
                let points = OFFSETS.map(|d| [x + d[0], y + d[1], z + d[2]]);
                let values = points.map(value);
                let low = values.into_iter().fold(f32::INFINITY, f32::min);
                let high = values.into_iter().fold(f32::NEG_INFINITY, f32::max);
                if (level < low || level > high) && (-level < low || -level > high) {
                    continue;
                }
                let positions = points.map(|p| Vec3::from(grid.point(p)));
                let gradients = points.map(|p| {
                    normals
                        * Vec3::from(std::array::from_fn(|d| {
                            let mut a = p;
                            let mut b = p;
                            a[d] = a[d].saturating_sub(1);
                            b[d] = (b[d] + 1).min(grid.size[d] - 1);
                            (value(b) - value(a)) / (b[d] - a[d]).max(1) as f32
                        }))
                });
                for sign in [1., -1.] {
                    let iso = sign * level;
                    if iso < low || iso > high {
                        continue;
                    }
                    let vertex = |a: usize, b: usize| {
                        let t = (iso - values[a]) / (values[b] - values[a]);
                        SurfaceVertex {
                            position: positions[a].lerp(positions[b], t).to_array(),
                            normal: (-sign * gradients[a].lerp(gradients[b], t))
                                .normalize_or_zero()
                                .to_array(),
                            sign,
                            color: [255; 4],
                        }
                    };
                    for tet in TETS {
                        let mut above = [0; 4];
                        let mut below = [0; 4];
                        let (mut na, mut nb) = (0, 0);
                        for i in tet {
                            if values[i] >= iso {
                                above[na] = i;
                                na += 1
                            } else {
                                below[nb] = i;
                                nb += 1
                            }
                        }
                        match na {
                            1 => mesh.extend(below[..3].iter().map(|&i| vertex(above[0], i))),
                            3 => mesh.extend(above[..3].iter().map(|&i| vertex(below[0], i))),
                            2 => {
                                let [a, b, ..] = above;
                                let [c, d, ..] = below;
                                let (ac, ad, bc, bd) =
                                    (vertex(a, c), vertex(a, d), vertex(b, c), vertex(b, d));
                                mesh.extend([ac, bc, bd, ac, bd, ad]);
                            }
                            _ => {}
                        }
                    }
                    if mesh.len() > 3_000_000 {
                        return Err("Surface too large; choose a different isovalue".into());
                    }
                }
            }
        }
    }
    Ok(mesh)
}
