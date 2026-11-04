//! Periodic cells.

/// The edge vectors of a cell from its lengths, in angstroms, and angles, in degrees, with the
/// first edge along x and the second in the xy plane, as PDB and DCD files mean them.
pub(crate) fn from_parameters(lengths: [f64; 3], angles: [f64; 3]) -> Option<[[f32; 3]; 3]> {
    let [a, b, c] = lengths;
    let [alpha, beta, gamma] = angles.map(f64::to_radians);
    if !(a > 0.0 && b > 0.0 && c > 0.0) || gamma.sin().abs() < 1e-6 {
        return None;
    }
    let cx = c * beta.cos();
    let cy = c * (alpha.cos() - beta.cos() * gamma.cos()) / gamma.sin();
    let cz2 = c * c - cx * cx - cy * cy;
    if cz2 <= 0.0 {
        return None;
    }
    let vectors = [
        [a, 0.0, 0.0],
        [b * gamma.cos(), b * gamma.sin(), 0.0],
        [cx, cy, cz2.sqrt()],
    ];
    Some(vectors.map(|v| v.map(|x| x as f32)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn orthogonal_and_hexagonal_cells() {
        let cube = from_parameters([25.0; 3], [90.0; 3]).unwrap();
        assert!((cube[1][1] - 25.0).abs() < 1e-4 && cube[1][0].abs() < 1e-4);
        assert!((cube[2][2] - 25.0).abs() < 1e-4);
        let hexagonal = from_parameters([2.0, 2.0, 5.0], [90.0, 90.0, 120.0]).unwrap();
        assert!((hexagonal[1][0] + 1.0).abs() < 1e-5);
        assert!((hexagonal[1][1] - 3f32.sqrt()).abs() < 1e-5);
        assert!(from_parameters([0.0, 1.0, 1.0], [90.0; 3]).is_none());
    }
}
