//! A file together with the files next to it that complete it: the topology a DCD lacks, the
//! types and bonds a LAMMPS dump lacks, and the quantities a simulation logged.

use molviz_core::CalcResult;
#[cfg(feature = "lammps")]
use molviz_core::{Element, Topology};
use molviz_vfs::{Entry, Vfs, parent};

#[cfg(feature = "lammps")]
use crate::lammps;
#[cfg(feature = "md")]
use crate::pdb;
use crate::{Format, ParseError, detect_file_format, open_as, read_series};

/// How many candidate files are tried before giving up; each may be large.
const MAX_CANDIDATES: usize = 8;

/// Opens `path` of `vfs`, and completes it from the files in the same folder. Without fitting
/// neighbours it is what [`crate::open`] gives.
pub fn open_with_neighbors(vfs: &dyn Vfs, path: &str) -> Result<CalcResult, ParseError> {
    open_with_neighbors_if(vfs, path, |_| true)
}

/// Companions always belong to the same module as the main document.
pub fn open_with_neighbors_if(
    vfs: &dyn Vfs,
    path: &str,
    enabled: impl Fn(Format) -> bool,
) -> Result<CalcResult, ParseError> {
    let mut file = vfs.open(path)?;
    let format = detect_file_format(file.as_mut())?.ok_or(ParseError::UnknownFormat)?;
    if !enabled(format) {
        return Err(ParseError::Disabled(format));
    }
    let mut result = open_as(format, file)?;
    // A folder that cannot be listed, as for a file shared by another app, has no neighbours.
    let neighbours: Vec<Entry> = vfs
        .list_folder(parent(path))
        .unwrap_or_default()
        .into_iter()
        .filter(|entry| entry.path != path)
        .collect();
    #[cfg(feature = "orca")]
    if format == Format::Orca {
        crate::orca_hess::attach(vfs, path, &neighbours, &mut result);
    }
    let notes = &mut result.companion_notes;
    #[cfg(any(feature = "md", feature = "lammps"))]
    let topology = &mut result.topology;
    match format {
        #[cfg(feature = "md")]
        Format::Dcd | Format::Xtc => {
            let atoms = topology.elements.len();
            if let Some(pdb) = companion(path, &neighbours, "Topology", notes, |e| {
                eligible(e, Format::Pdb)
            }, |p| {
                let parsed = pdb::open(vfs.open(p).ok()?).ok()?;
                (parsed.topology.elements.len() == atoms).then_some(parsed.topology)
            }) {
                *topology = pdb;
            }
        }
        #[cfg(feature = "lammps")]
        Format::LammpsDump => {
            if topology.atom_ids.is_empty() {
                notes.push("Topology from data file unavailable: dump has no atom IDs.".into());
            } else if let Some(data) = companion(path, &neighbours, "Topology", notes, |e| {
                eligible(e, Format::LammpsData)
            }, |p| {
                let mut file = vfs.open(p).ok()?;
                if detect_file_format(file.as_mut()).ok()?? != Format::LammpsData {
                    return None;
                }
                let data = lammps::read_data(file).ok()?;
                let compatible = topology.atom_ids == data.topology.atom_ids
                    && (topology.types.is_empty() || topology.types == data.topology.types)
                    && topology.elements.iter().zip(&data.topology.elements)
                        .all(|(&a, &b)| a == Element::UNKNOWN || b == Element::UNKNOWN || a == b);
                compatible.then_some(data)
            }) {
                complete_dump(topology, data.topology);
                result.type_table = data.types;
            }
        }
        _ => {}
    }
    let wanted = match format {
        Format::Dcd | Format::Xtc | Format::Pdb => Some(Format::OpenMmCsv),
        Format::LammpsDump | Format::LammpsData => Some(Format::LammpsLog),
        _ => None,
    };
    if let Some(wanted) = wanted
        && let Some(series) = companion(
            path,
            &neighbours,
            "Time series",
            notes,
            |e| eligible(e, wanted),
            |p| {
                let mut file = vfs.open(p).ok()?;
                if detect_file_format(file.as_mut()).ok()?? != wanted {
                    return None;
                }
                read_series(file).ok().filter(|s| !s.is_empty())
            },
        )
    {
        result.series = series;
    }
    Ok(result)
}

fn basename(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn has_suffix(path: &str, suffixes: &[&str]) -> bool {
    let name = basename(path).to_ascii_lowercase();
    suffixes.iter().any(|suffix| name.ends_with(suffix))
}

fn stem(path: &str) -> String {
    let name = basename(path);
    name.rsplit_once('.').map_or(name, |(stem, _)| stem).to_lowercase()
}

// Compare complete leading name components, so run1 and run10 are distinct.
fn affinity(main: &str, candidate: &str) -> usize {
    if main == candidate {
        return usize::MAX;
    }
    let separators = ['_', '-', '.'];
    main.split(separators)
        .zip(candidate.split(separators))
        .take_while(|(a, b)| a == b)
        .count()
}

fn eligible(path: &str, format: Format) -> bool {
    match format {
        Format::Pdb => has_suffix(path, &[".pdb", ".ent"]),
        Format::LammpsData => has_suffix(path, &[".data", ".lmp", ".dat"]) || basename(path).to_ascii_lowercase().starts_with("data"),
        Format::LammpsLog => has_suffix(path, &["log.lammps", ".lammps", ".log"]),
        Format::OpenMmCsv => has_suffix(path, &[".csv", ".txt", ".log"]),
        _ => false,
    }
}

/// Candidates a remote project must fetch before the synchronous companion reader runs.
pub fn companion_candidates<'a>(path: &str, format: Format, neighbours: &'a [Entry]) -> Vec<(&'a Entry, Format)> {
    #[cfg(feature = "orca")]
    if format == Format::Orca {
        return crate::orca_hess::candidates(path, neighbours)
            .into_iter()
            .map(|e| (e, Format::OrcaHessian))
            .collect();
    }
    let roles: &[Format] = match format {
        Format::Dcd | Format::Xtc => &[Format::Pdb, Format::OpenMmCsv],
        Format::LammpsDump => &[Format::LammpsData, Format::LammpsLog],
        Format::Pdb => &[Format::OpenMmCsv],
        Format::LammpsData => &[Format::LammpsLog],
        _ => &[],
    };
    let own = stem(path);
    let mut result = Vec::new();
    for &role in roles {
        let mut entries: Vec<_> = neighbours.iter().filter(|e| e.path != path && eligible(&e.path, role)).collect();
        entries.sort_by_cached_key(|e| (std::cmp::Reverse(affinity(&own, &stem(&e.path))), &e.path));
        result.extend(entries.into_iter().take(MAX_CANDIDATES).map(|e| (e, role)));
    }
    result
}

fn companion<T>(
    main: &str,
    neighbours: &[Entry],
    role: &str,
    notes: &mut Vec<String>,
    eligible: impl Fn(&str) -> bool,
    read: impl Fn(&str) -> Option<T>,
) -> Option<T> {
    let own = stem(main);
    let mut candidates: Vec<_> = neighbours.iter().filter(|e| eligible(&e.path))
        .map(|e| (affinity(&own, &stem(&e.path)), e.path.as_str())).collect();
    candidates.sort_by_key(|&(score, path)| (std::cmp::Reverse(score), path));
    let main_extension = std::path::Path::new(main).extension();
    let peers: Vec<_> = neighbours.iter()
        .filter(|e| main_extension.is_some() && std::path::Path::new(&e.path).extension() == main_extension && !eligible(&e.path))
        .map(|e| stem(&e.path)).collect();
    let mut tried = 0;
    for group in candidates.chunk_by(|a, b| a.0 == b.0) {
        tried += group.len();
        if tried > MAX_CANDIDATES {
            notes.push(format!("{role} not attached: too many candidates: {}",
                group.iter().map(|&(_, p)| p).collect::<Vec<_>>().join(", ")));
            return None;
        }
        let mut matched = Vec::new();
        let mut value = None;
        for &(_, path) in group {
            let candidate_stem = stem(path);
            if peers.iter().any(|peer| affinity(peer, &candidate_stem) > group[0].0) {
                continue;
            }
            if let Some(data) = read(path) {
                matched.push(path);
                // Retain at most one parsed companion.
                if matched.len() == 1 {
                    value = Some(data);
                }
            }
        }
        match matched.as_slice() {
            [] => continue,
            [path] if peers.iter().any(|peer| affinity(peer, &stem(path)) == group[0].0) => {
                notes.push(format!("{role} not attached: {path} also matches another trajectory."));
                return None;
            }
            [path] => {
                notes.push(format!("{role}: {path}"));
                return value;
            }
            _ => {
                notes.push(format!("{role} not attached: ambiguous candidates: {}", matched.join(", ")));
                return None;
            }
        }
    }
    if !candidates.is_empty() {
        notes.push(format!("{role}: no compatible file found."));
    }
    None
}

/// A dump has types, maybe elements and charges; the data file adds bonds and the types' masses.
#[cfg(feature = "lammps")]
fn complete_dump(dump: &mut Topology, data: Topology) {
    let types = if dump.types.is_empty() {
        data.types
    } else {
        std::mem::take(&mut dump.types)
    };
    let mut elements = std::mem::take(&mut dump.elements);
    for (element, other) in elements.iter_mut().zip(data.elements) {
        if *element == Element::UNKNOWN {
            *element = other;
        }
    }
    let charges = if dump.charges.is_empty() {
        data.charges
    } else {
        std::mem::take(&mut dump.charges)
    };
    *dump = Topology {
        atom_ids: data.atom_ids,
        types,
        charges,
        names: data.names,
        ..Topology::new(elements, data.bonds)
    };
}

#[cfg(all(test, feature = "md", feature = "lammps"))]
mod tests {
    use std::fs;

    use molviz_vfs::LocalDir;

    use super::*;
    use crate::dcd::tests::write_dcd;

    fn folder(name: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("molviz-dataset-{name}-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    const TOPOLOGY: &str = "\
HETATM    1  O   HOH A   1       0.000   0.000   0.117  1.00  0.00           O
HETATM    2  H1  HOH A   1       0.000   0.757  -0.469  1.00  0.00           H
HETATM    3  H2  HOH A   1       0.000  -0.757  -0.469  1.00  0.00           H
END
";

    #[test]
    fn a_dcd_takes_its_atoms_and_series_from_the_folder() {
        let dir = folder("dcd");
        fs::write(dir.join("water_traj.dcd"), write_dcd(3, 2, false)).unwrap();
        fs::write(dir.join("water_topology.pdb"), TOPOLOGY).unwrap();
        // Another system of another size, which must not be taken.
        fs::write(
            dir.join("aaa.pdb"),
            TOPOLOGY.replace("HETATM    3", "REMARK    3"),
        )
        .unwrap();
        fs::write(
            dir.join("water_data.csv"),
            "#\"Time (ps)\",\"Temperature (K)\"\n3.0,300\n4.0,301\n",
        )
        .unwrap();
        let result = open_with_neighbors(&LocalDir::new(&dir), "water_traj.dcd").unwrap();
        assert!(result.source.is_none(), "binary trajectories have no text source");
        assert_eq!(
            result.topology.elements,
            [Element(8), Element(1), Element(1)]
        );
        assert_eq!(result.topology.bonds.len(), 2);
        assert_eq!(result.series.len(), 1);
        assert_eq!(result.series[0].name, "Temperature");
        fs::write(dir.join("water_other.pdb"), TOPOLOGY).unwrap();
        fs::copy(dir.join("water_data.csv"), dir.join("water_other.csv")).unwrap();
        let ambiguous = open_with_neighbors(&LocalDir::new(&dir), "water_traj.dcd").unwrap();
        assert_eq!(ambiguous.topology.elements, [Element::UNKNOWN; 3]);
        assert!(ambiguous.series.is_empty());
        assert!(ambiguous.companion_notes.iter().any(|n| n.contains("water_other.csv") && n.contains("water_data.csv")));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn an_xtc_project_uses_its_pdb_and_reporter() {
        let dir = folder("xtc");
        // Content detection must also work without the conventional extension.
        let path = "water_traj.bin";
        let file = fs::File::create(dir.join(path)).unwrap();
        molly::XTCWriter::new(file).write_frame(&molly::Frame {
            positions: vec![0.0; 9],
            ..Default::default()
        }).unwrap();
        fs::write(dir.join("water_topology.pdb"), TOPOLOGY).unwrap();
        fs::write(dir.join("water_data.csv"), "#\"Time (ps)\",\"Temperature (K)\"\n0,300\n").unwrap();
        let vfs = LocalDir::new(&dir);
        let files = crate::project::scan(&vfs, &mut Default::default()).unwrap();
        let sets = crate::project::group(&files);
        assert_eq!(sets.len(), 1);
        assert_eq!(sets[0].format, Format::Xtc);
        assert_eq!(sets[0].main, path);
        assert_eq!(sets[0].members, ["water_topology.pdb", "water_data.csv"]);
        let mut result = open_with_neighbors(&vfs, path).unwrap();
        assert_eq!(result.topology.elements, [Element(8), Element(1), Element(1)]);
        assert_eq!(result.series[0].name, "Temperature");
        assert!(result.trajectory.read_frame(0).unwrap().cell.is_none());
        drop(result);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_dump_takes_types_and_bonds_from_a_data_file() {
        let dir = folder("dump");
        fs::write(
            dir.join("run.lammpstrj"),
            "ITEM: TIMESTEP\n0\nITEM: NUMBER OF ATOMS\n2\nITEM: BOX BOUNDS pp pp pp\n0 10\n0 10\n0 10\n\
             ITEM: ATOMS id type x y z\n1 1 0 0 0\n2 2 1.1 0 0\n",
        )
        .unwrap();
        fs::write(
            dir.join("system.data"),
            "# data\n\n2 atoms\n2 atom types\n1 bonds\n\n0 10 xlo xhi\n0 10 ylo yhi\n0 10 zlo zhi\n\n\
             Masses\n\n1 12.011\n2 15.999\n\nAtoms # atomic\n\n1 1 0 0 0\n2 2 1.1 0 0\n\nBonds\n\n1 1 1 2\n",
        )
        .unwrap();
        fs::write(
            dir.join("log.lammps"),
            "LAMMPS (2 Aug 2023)\nunits real\n   Step Temp\n 0 300\n 10 310\nLoop time of 1\n",
        )
        .unwrap();
        let mut result = open_with_neighbors(&LocalDir::new(&dir), "run.lammpstrj").unwrap();
        let original = fs::read_to_string(dir.join("run.lammpstrj")).unwrap();
        assert_eq!(result.source.as_mut().unwrap().read_lines(1, 100).unwrap().text, original);
        assert_eq!(result.trajectory.read_frame(0).unwrap().positions[1], [1.1, 0.0, 0.0]);
        assert_eq!(result.topology.elements, [Element(6), Element(8)]);
        assert_eq!(result.topology.bonds, [[0, 1]]);
        assert_eq!(result.type_table.len(), 2);
        assert_eq!(result.series[0].unit, "K");

        let data = fs::read_to_string(dir.join("system.data")).unwrap();
        let wrong = data.replace("1 1 0 0 0", "101 1 0 0 0")
            .replace("2 2 1.1", "102 2 1.1").replace("1 1 1 2", "1 1 101 102");
        fs::write(dir.join("system.data"), wrong).unwrap();
        let open = || open_with_neighbors(&LocalDir::new(&dir), "run.lammpstrj").unwrap();
        assert!(open().topology.bonds.is_empty());
        assert_eq!(open().topology.elements, [Element::UNKNOWN; 2]);
        fs::write(dir.join("system.data"), &data).unwrap();
        fs::write(dir.join("other.data"), &data).unwrap();
        let ambiguous = open();
        assert!(ambiguous.topology.bonds.is_empty());
        assert!(ambiguous.companion_notes.iter().any(|note| note.contains("other.data") && note.contains("system.data")));
        fs::write(dir.join("run.data"), &data).unwrap();
        let exact = open();
        assert_eq!(exact.topology.bonds, [[0, 1]]);
        assert!(exact.companion_notes.iter().any(|note| note == "Topology: run.data"));
        fs::remove_dir_all(dir).unwrap();
    }
}
