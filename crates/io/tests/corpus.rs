//! Opens every file of a corpus of real outputs. Set MOLVIZ_CORPUS to a text file with one path per
//! line. Prefix a path with `open<TAB>` to require a successful parse. By default this exercises the bundled fixtures.
//!
//! No file may make a parser panic. The summary shows what each file gave.

use std::path::Path;

use molviz_io::{Format, ParseError, detect_format};

#[test]
fn corpus() {
    let list = match std::env::var_os("MOLVIZ_CORPUS") {
        Some(path) => std::fs::read_to_string(path).expect("corpus list"),
        None => [
            "water.xyz",
            #[cfg(feature = "gaussian")]
            "water-opt-freq.gaussian.log",
            #[cfg(feature = "gaussian")]
            "water.xtb-g98.out",
            #[cfg(feature = "orca")]
            "water-opt-freq.orca.out",
            #[cfg(feature = "orca")]
            "hydrogen.orca.hess",
        ]
            .map(|name| format!("open\t{}/tests/data/{name}", env!("CARGO_MANIFEST_DIR")))
            .join("\n"),
    };
    assert!(list.lines().any(|line| !line.trim().is_empty()), "empty corpus");
    let mut failures = Vec::new();
    let mut opened = 0;
    for line in list.lines().filter(|l| !l.trim().is_empty()) {
        let required = line.starts_with("open\t");
        let path = Path::new(line.rsplit('\t').next().unwrap().trim());
        let file = std::fs::File::open(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        let mut head = vec![0; 8192];
        let read = std::io::Read::read(&mut &file, &mut head).expect("read corpus file header");
        let format = detect_format(&head[..read]);
        // With the files next to it, as the app opens them.
        let folder = molviz_vfs::LocalDir::new(path.parent().unwrap_or(Path::new(".")));
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        match molviz_io::open_with_neighbors(&folder, &name) {
            Ok(mut result) => {
                opened += 1;
                let frames = result.trajectory.num_frames();
                let modes = result.vibrations().last().map_or(0, |v| v.modes.len());
                let sets = result.vibrations().count();
                let energies = result.energies.as_ref().map_or(0, |e| e.len());
                // Independent structures may have different topologies.
                assert!(frames > 0, "{}", path.display());
                for index in 0..frames {
                    let (frame, topology) = result.trajectory.read_record(index).unwrap();
                    let topology = topology.as_ref().unwrap_or(&result.topology);
                    assert_eq!(frame.positions.len(), topology.elements.len());
                }
                // As "Optimization 24, modes 48 at 23".
                let mut outline = Vec::new();
                for section in &result.sections {
                    match section {
                        molviz_core::Section::Frames(set) => {
                            assert!(set.frames.iter().all(|&f| f < frames));
                            outline.push(format!("{:?} {}", set.kind, set.frames.len()));
                        }
                        molviz_core::Section::Vibrations(v) => {
                            assert!(v.frame.is_none_or(|f| f < frames));
                            outline.push(format!("modes {} at {:?}", v.modes.len(), v.frame));
                        }
                    }
                }
                let unknown = result
                    .topology
                    .elements
                    .iter()
                    .filter(|e| **e == molviz_core::Element::UNKNOWN)
                    .count();
                for set in &result.charges {
                    assert_eq!(set.charges.len(), result.topology.elements.len());
                }
                let schemes: Vec<&str> = result.charges.iter().map(|c| c.scheme.as_str()).collect();
                outline.push(format!(
                    "{} bonds, {unknown} unknown, {} series, charges [{}], {} excited states",
                    result.topology.bonds.len(),
                    result.series.len(),
                    schemes.join(" "),
                    result.excitations.as_ref().map_or(0, |e| e.states.len())
                ));
                println!(
                    "ok\t{format:?}\t{} atoms\t{frames} frames\t{energies} energies\t{modes} modes\t{sets} sets\t{} sections\t{}\t{}",
                    result.topology.elements.len(),
                    result.sections.len(),
                    path.display(),
                    outline.join(", ")
                );
            }
            Err(error) => {
                let expected = !required
                    && matches!(
                        (format, &error),
                        (
                            Some(
                                Format::XtbLog
                                    | Format::CrestLog
                                    | Format::LammpsLog
                                    | Format::OpenMmCsv
                            ),
                            ParseError::NoCoordinates { .. }
                        ) | (None, ParseError::UnknownFormat)
                    );
                println!(
                    "{}\t{format:?}\t{error}\t{}",
                    if expected { "skip" } else { "FAIL" },
                    path.display()
                );
                if !expected {
                    failures.push(path.to_owned());
                }
            }
        }
    }
    println!("{opened} opened, {} failed", failures.len());
    assert!(failures.is_empty(), "unexpected parser failures: {failures:?}");
    assert!(opened > 0, "corpus contained no readable coordinate files");
}
