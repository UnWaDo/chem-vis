use std::collections::HashMap;

use crate::Element;

/// Added to the sum of covalent radii, angstroms (the Open Babel criterion).
const TOLERANCE: f32 = 0.45;
/// Closer pairs are overlapping atoms, not bonds.
const MIN_DISTANCE: f32 = 0.4;
/// A dense grid may have this many cells per atom before it pays to hash.
const MAX_CELLS_PER_ATOM: f64 = 4.0;

/// Finds bonds from geometry with a cell list, in O(N) for bounded density.
///
/// `elements` and `positions` must have the same length. Atoms with non-finite coordinates get no
/// bonds, and neither do those of unknown element: dummies and the extra points (virtual sites)
/// of force fields sit close to atoms without being bonded to them.
pub fn detect_bonds(elements: &[Element], positions: &[[f32; 3]]) -> Vec<[u32; 2]> {
    detect_bonds_with(elements, positions, |_| 1.)
}

/// Scale the covalent radius of each element before adding the distance tolerance.
/// A separate maximum is computed for the cell list so long bonds are not missed.
pub fn detect_bonds_with(
    elements: &[Element],
    positions: &[[f32; 3]],
    scale: impl Fn(Element) -> f32,
) -> Vec<[u32; 2]> {
    assert_eq!(elements.len(), positions.len());
    let radii: [f32; 119] = std::array::from_fn(|z| {
        let e = Element(z as u8);
        let factor = scale(e);
        if factor.is_finite() && factor > 0. {
            e.covalent_radius() * factor
        } else {
            0.
        }
    });
    let radius = |i: usize| radii.get(elements[i].0 as usize).copied().unwrap_or(0.);

    let finite = || {
        (0..positions.len()).filter(|&i| {
            elements[i] != Element::UNKNOWN
                && radius(i) > 0.
                && positions[i].iter().all(|c| c.is_finite())
        })
    };
    let Some(max_radius) = finite().map(radius).max_by(f32::total_cmp) else {
        return Vec::new();
    };

    let cell_size = 2.0 * max_radius + TOLERANCE;
    let mut min = [f32::INFINITY; 3];
    for i in finite() {
        for axis in 0..3 {
            min[axis] = min[axis].min(positions[i][axis]);
        }
    }
    let cell_of = |p: [f32; 3]| [0, 1, 2].map(|axis| ((p[axis] - min[axis]) / cell_size) as i32);

    let mut atoms: Vec<([i32; 3], u32)> = finite()
        .map(|i| (cell_of(positions[i]), i as u32))
        .collect();
    atoms.sort_unstable();

    let index = CellIndex::build(&atoms);
    let mut bonds = Vec::new();
    for &(cell, i) in &atoms {
        let i = i as usize;
        for dz in -1..=1 {
            for dy in -1..=1 {
                for dx in -1..=1 {
                    let neighbour = [
                        cell[0].saturating_add(dx),
                        cell[1].saturating_add(dy),
                        cell[2].saturating_add(dz),
                    ];
                    for &(_, j) in &atoms[index.range(neighbour)] {
                        let j = j as usize;
                        if j > i && bonded(positions, i, j, radius(i) + radius(j) + TOLERANCE) {
                            bonds.push([i as u32, j as u32]);
                        }
                    }
                }
            }
        }
    }
    bonds.sort_unstable();
    bonds
}

fn bonded(positions: &[[f32; 3]], i: usize, j: usize, max: f32) -> bool {
    let (a, b) = (positions[i], positions[j]);
    let d2: f32 = (0..3).map(|axis| (a[axis] - b[axis]).powi(2)).sum();
    d2 >= MIN_DISTANCE * MIN_DISTANCE && d2 <= max * max
}

/// Finds the run of atoms of a cell in the array sorted by cell.
enum CellIndex {
    Dense { dims: [i64; 3], starts: Vec<u32> },
    Sparse(HashMap<[i32; 3], (u32, u32)>),
}

impl CellIndex {
    fn build(atoms: &[([i32; 3], u32)]) -> Self {
        let mut dims = [0_i64; 3];
        for (cell, _) in atoms {
            for axis in 0..3 {
                dims[axis] = dims[axis].max(i64::from(cell[axis]) + 1);
            }
        }
        let cells = dims.iter().map(|&d| d as f64).product::<f64>();
        if cells <= MAX_CELLS_PER_ATOM * atoms.len() as f64 + 64.0 {
            let mut starts = vec![0_u32; cells as usize + 1];
            for (cell, _) in atoms {
                starts[dense_key(dims, *cell).unwrap() + 1] += 1;
            }
            for key in 1..starts.len() {
                starts[key] += starts[key - 1];
            }
            Self::Dense { dims, starts }
        } else {
            let mut runs = HashMap::new();
            let mut start = 0;
            for (end, pair) in atoms.windows(2).enumerate() {
                if pair[0].0 != pair[1].0 {
                    runs.insert(pair[0].0, (start as u32, end as u32 + 1));
                    start = end + 1;
                }
            }
            if let Some((cell, _)) = atoms.last() {
                runs.insert(*cell, (start as u32, atoms.len() as u32));
            }
            Self::Sparse(runs)
        }
    }

    fn range(&self, cell: [i32; 3]) -> std::ops::Range<usize> {
        match self {
            Self::Dense { dims, starts } => match dense_key(*dims, cell) {
                Some(key) => starts[key] as usize..starts[key + 1] as usize,
                None => 0..0,
            },
            Self::Sparse(runs) => runs
                .get(&cell)
                .map_or(0..0, |&(start, end)| start as usize..end as usize),
        }
    }
}

/// Keys grow in the order atoms are sorted in, so that `starts` delimits their runs.
fn dense_key(dims: [i64; 3], cell: [i32; 3]) -> Option<usize> {
    let [x, y, z] = cell.map(i64::from);
    let inside =
        (0..dims[0]).contains(&x) && (0..dims[1]).contains(&y) && (0..dims[2]).contains(&z);
    inside.then(|| ((x * dims[1] + y) * dims[2] + z) as usize)
}

#[cfg(test)]
mod tests {
    use super::*;

    const H: Element = Element(1);
    const C: Element = Element(6);
    const O: Element = Element(8);

    fn brute_force(elements: &[Element], positions: &[[f32; 3]]) -> Vec<[u32; 2]> {
        let mut bonds = Vec::new();
        for i in 0..positions.len() {
            for j in i + 1..positions.len() {
                let max = elements[i].covalent_radius() + elements[j].covalent_radius() + TOLERANCE;
                if bonded(positions, i, j, max) {
                    bonds.push([i as u32, j as u32]);
                }
            }
        }
        bonds
    }

    #[test]
    fn covalent_scales_apply_only_to_the_chosen_element_and_expand_cell_search() {
        let p = [[0., 0., 0.], [2.4, 0., 0.], [4.8, 0., 0.]];
        let elements = [C, O, O];
        assert!(detect_bonds(&elements, &p).is_empty());
        assert_eq!(
            detect_bonds_with(&elements, &p, |e| if e == C { 2. } else { 1. }),
            [[0, 1]]
        );
        assert_eq!(detect_bonds_with(&elements, &p, |_| 2.), [[0, 1], [1, 2]]);
    }

    #[test]
    fn water_has_two_bonds() {
        let elements = [O, H, H];
        let positions = [
            [0.0, 0.0, 0.117],
            [0.0, 0.757, -0.469],
            [0.0, -0.757, -0.469],
        ];
        assert_eq!(detect_bonds(&elements, &positions), vec![[0, 1], [0, 2]]);
    }

    #[test]
    fn distant_atoms_are_not_bonded() {
        assert!(detect_bonds(&[C, C], &[[0.0; 3], [3.0, 0.0, 0.0]]).is_empty());
    }

    #[test]
    fn overlapping_atoms_are_not_bonded() {
        assert!(detect_bonds(&[C, C], &[[0.0; 3], [0.1, 0.0, 0.0]]).is_empty());
    }

    #[test]
    fn extra_points_are_not_bonded() {
        let positions = [[0.0; 3], [0.3, 0.0, 0.0], [1.0, 0.0, 0.0]];
        let bonds = detect_bonds(&[O, Element::UNKNOWN, H], &positions);
        assert_eq!(bonds, [[0, 2]]);
    }

    #[test]
    fn empty_input() {
        assert!(detect_bonds(&[], &[]).is_empty());
    }

    #[test]
    fn non_finite_atoms_are_skipped() {
        let positions = [
            [0.0; 3],
            [f32::NAN, 0.0, 0.0],
            [1.4, 0.0, 0.0],
            [f32::INFINITY; 3],
        ];
        assert_eq!(detect_bonds(&[C; 4], &positions), vec![[0, 2]]);
    }

    #[test]
    fn dense_grid_matches_brute_force() {
        let mut positions = Vec::new();
        for x in 0..10 {
            for y in 0..10 {
                for z in 0..10 {
                    let wobble = ((x * 7 + y * 13 + z * 29) % 11) as f32 * 0.02;
                    positions.push([x as f32 * 1.5 + wobble, y as f32 * 1.5, z as f32 * 1.5]);
                }
            }
        }
        let elements = vec![C; positions.len()];
        let bonds = detect_bonds(&elements, &positions);
        assert!(!bonds.is_empty());
        assert_eq!(bonds, brute_force(&elements, &positions));
    }

    #[test]
    fn sparse_clusters_use_little_memory() {
        // Two pairs 10^7 angstroms apart: a dense grid here would need terabytes.
        let positions = [
            [0.0, 0.0, 0.0],
            [1.4, 0.0, 0.0],
            [1e7, 1e7, 1e7],
            [1e7, 1e7 + 1.0, 1e7],
        ];
        assert_eq!(detect_bonds(&[C; 4], &positions), vec![[0, 1], [2, 3]]);
    }

    #[test]
    fn extreme_coordinates_do_not_overflow() {
        let positions = [[-f32::MAX, 0.0, 0.0], [f32::MAX, 0.0, 0.0]];
        assert!(detect_bonds(&[C; 2], &positions).is_empty());
    }
}
