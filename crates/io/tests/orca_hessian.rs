#![cfg(feature = "orca")]

use std::fs;
use std::io::Cursor;

use molviz_io::{Format, companion_candidates, open, open_with_neighbors, project};
use molviz_vfs::{LocalDir, Vfs};

const HESS: &str = include_str!("data/hydrogen.orca.hess");
const LOG: &str = "* O   R   C   A *\nCARTESIAN COORDINATES (ANGSTROEM)\n--\nH 0 0 0\nH 0 0 1.0\n\n\
    CARTESIAN COORDINATES (ANGSTROEM)\n--\nH 0 0 1.0\nH 0 0 1.740848\n\n\
    freq. 1806.49  E(vib) ... 0.01\n";

#[test]
fn standalone_modes_source_and_intensities() {
    let mut result = open(Box::new(Cursor::new(HESS.as_bytes()))).unwrap();
    let v = result.vibrations().next().unwrap();
    assert_eq!(v.frame, Some(0));
    assert_eq!(v.modes.len(), 1);
    assert!((v.positions[1][2] - 0.740848).abs() < 1e-6);
    let mode = &v.modes[0];
    assert_eq!(mode.frequency, 1806.49);
    assert!((mode.ir_intensity.unwrap() - 102.51).abs() < 0.02);
    // The test file prints the two values with four significant figures.
    let z = 7071.0 / 10_000.0;
    assert_eq!(mode.displacements, [[0., 0., -z], [0., 0., z]]);
    assert!(
        result
            .source
            .as_mut()
            .unwrap()
            .read_lines(1, 1)
            .unwrap()
            .text
            .contains("$orca_hessian_file")
    );
    let imaginary = HESS.replace("1806.49", "-553.94");
    let result = open(Box::new(Cursor::new(imaginary.into_bytes()))).unwrap();
    assert_eq!(
        result.vibrations().next().unwrap().modes[0].frequency,
        -553.94
    );
}

#[test]
fn numbered_hessians_replace_thermal_lists_only_at_matching_frames() {
    let dir = std::env::temp_dir().join(format!("molviz-hess-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let folder = LocalDir::new(&dir);
    fs::write(dir.join("job.log"), LOG).unwrap();
    let result = open_with_neighbors(&folder, "job.log").unwrap();
    let v = result.vibrations().next().unwrap();
    assert_eq!(v.frame, Some(1));
    assert_eq!(v.modes[0].frequency, 1806.49);
    assert!(v.modes[0].displacements.is_empty());
    for name in ["job.001.hess", "job.hess", "other.hess"] {
        fs::write(dir.join(name), HESS).unwrap();
    }
    fs::write(dir.join("job.002.hess"), HESS.replace("0.0 1.4", "0.0 2.4")).unwrap();
    let datasets = project::group(&project::scan(&folder, &mut Default::default()).unwrap());
    assert_eq!(datasets.len(), 2);
    assert_eq!(datasets[0].members.len(), 3);
    assert_eq!(datasets[1].main, "other.hess");
    assert_eq!(
        companion_candidates("job.log", Format::Orca, &folder.list().unwrap()).len(),
        3
    );
    let result = open_with_neighbors(&folder, "job.log").unwrap();
    assert_eq!(result.vibrations().count(), 1);
    let v = result.vibrations().next().unwrap();
    assert_eq!(v.frame, Some(1));
    assert_eq!(v.positions[0], [0., 0., 1.]);
    assert_eq!(v.modes[0].displacements.len(), 2);
    assert!(
        result
            .companion_notes
            .iter()
            .any(|note| note.contains("different geometry"))
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn frequencies_are_independent_of_matrix_placement_and_optional_vectors() {
    let (begin, rest) = HESS.split_once("$vibrational_frequencies").unwrap();
    let (freq, rest) = rest.split_once("$normal_modes").unwrap();
    let (matrix, end) = rest.split_once("$atoms").unwrap();
    for (modes, vectors) in [("", 0), (matrix, 2)] {
        let block = if modes.is_empty() {
            String::new()
        } else {
            format!("$normal_modes{modes}")
        };
        let text = format!("{begin}{block}$vibrational_frequencies{freq}$atoms{end}");
        let result = open(Box::new(Cursor::new(text.into_bytes()))).unwrap();
        let m = &result.vibrations().next().unwrap().modes[0];
        assert_eq!(m.frequency, 1806.49);
        assert_eq!(m.displacements.len(), vectors);
    }
}

#[test]
fn invalid_dimensions_rows_and_numbers_are_rejected() {
    for data in [
        HESS.replace("6 6", "600000000 6"),
        HESS.replace("7.071E-01", "NaN"),
        HESS.replace("0    0 0 0", "9    0 0 0"),
        HESS.replace("1.4\n", "Infinity\n"),
        HESS[..HESS.find("$atoms").unwrap()].to_owned(),
    ] {
        assert!(open(Box::new(Cursor::new(data.into_bytes()))).is_err());
    }
}
