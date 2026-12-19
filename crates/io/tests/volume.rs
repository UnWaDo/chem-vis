#![cfg(feature = "orbitals")]

use molviz_io::{Format, detect_format, open};
use std::io::Cursor;
#[test]
fn molecular_cube_preserves_interleaved_fields_and_skew_axes() {
    let cube = "test\norbitals\n-1 0 0 0\n-2 1 0 0\n-2 .5 1 0\n-2 0 0 2\n1 1 0 0 0\n2 4 5\n0 8 1 9 2 10 3 11 4 12 5 13 6 14 7 15\n";
    assert_eq!(detect_format(cube.as_bytes()), Some(Format::Cube));
    let result = open(Box::new(Cursor::new(cube.as_bytes().to_vec()))).unwrap();
    let volume = result.volume.unwrap();
    assert_eq!(volume.labels(), ["Orbital 4", "Orbital 5"]);
    let second = volume.grid(1).unwrap();
    assert_eq!(second.values, [8., 9., 10., 11., 12., 13., 14., 15.]);
    assert_eq!(second.point([1, 1, 1]), [1.5, 1., 2.]);
    let short = cube.trim_end().trim_end_matches("15").as_bytes().to_vec();
    assert!(open(Box::new(Cursor::new(short))).is_err());
}
#[test]
fn a_single_normalized_molden_s_orbital_matches_analytic_values() {
    let molden = "[Molden Format]\n[Atoms] AU\nH 1 1 0 0 0\n[GTO]\n1 0\ns 1 1.0\n1 1\n[MO]\nEne=-.5\nSpin=Alpha\nOccup=1\n1 1\n";
    let data = open(Box::new(Cursor::new(molden.as_bytes().to_vec()))).unwrap();
    let source = data.volume.unwrap();
    let grid = source.grid(0).unwrap();
    for (idx, value) in grid.values.iter().enumerate().step_by(71) {
        let [_, ny, nz] = grid.size;
        let p = grid.point([idx / (ny * nz), idx / nz % ny, idx % nz]);
        let r2 = p
            .iter()
            .map(|x| (*x as f64 / 0.529177210903).powi(2))
            .sum::<f64>();
        let expected = (2. / std::f64::consts::PI).powf(0.75) * (-r2).exp();
        assert!((f64::from(*value) - expected).abs() < 1e-6);
    }
}
