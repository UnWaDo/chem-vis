//! A file together with the files next to it that complete it: the topology a DCD lacks, the
//! types and bonds a LAMMPS dump lacks, and the quantities a simulation logged.

use molviz_core::{CalcResult, Element, Series, Topology};
use molviz_vfs::{Entry, Vfs, parent};

use crate::{Format, ParseError, detect_file_format, lammps, open_as, pdb, read_series};

/// How many candidate files are tried before giving up; each may be large.
const MAX_CANDIDATES: usize = 8;

/// Opens `path` of `vfs`, and completes it from the files in the same folder. Without fitting
/// neighbours it is what [`crate::open`] gives.
pub fn open_with_neighbors(vfs: &dyn Vfs, path: &str) -> Result<CalcResult, ParseError> {
    let mut file = vfs.open(path)?;
    let format = detect_file_format(file.as_mut())?.ok_or(ParseError::UnknownFormat)?;
    let mut result = open_as(format, file)?;
    // A folder that cannot be listed, as for a file shared by another app, has no neighbours.
    let neighbours: Vec<Entry> = vfs
        .list_folder(parent(path))
        .unwrap_or_default()
        .into_iter()
        .filter(|entry| entry.path != path)
        .collect();
    let atoms = result.trajectory.num_atoms();
    match format {
        Format::Dcd => {
            if let Some(topology) = find_topology(vfs, path, &neighbours, atoms) {
                result.topology = topology;
            }
        }
        Format::LammpsDump => {
            if let Some(data) = find_data(vfs, path, &neighbours, atoms) {
                complete_dump(&mut result.topology, data.topology);
                result.type_table = data.types;
            }
        }
        _ => {}
    }
    let wanted = match format {
        Format::Dcd | Format::Pdb => Some(Format::OpenMmCsv),
        Format::LammpsDump | Format::LammpsData => Some(Format::LammpsLog),
        _ => None,
    };
    if let Some(wanted) = wanted {
        result.series = find_series(vfs, path, &neighbours, wanted);
    }
    Ok(result)
}

/// The name without its folder and extensions, lower case.
fn stem(path: &str) -> String {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.split('.').next().unwrap_or(name).to_lowercase()
}

/// How many leading characters two names share.
fn shared_prefix(a: &str, b: &str) -> usize {
    a.chars().zip(b.chars()).take_while(|(x, y)| x == y).count()
}

/// Neighbours with an extension of `extensions`, those sharing the start of the name first, and
/// small ones before large ones, as a topology file is small and a trajectory large.
fn candidates<'a>(path: &str, neighbours: &'a [Entry], extensions: &[&str]) -> Vec<&'a Entry> {
    let own = stem(path);
    let mut found: Vec<&Entry> = neighbours
        .iter()
        .filter(|entry| {
            if entry.path == path {
                return false;
            }
            let lower = entry.path.to_lowercase();
            extensions.iter().any(|e| lower.ends_with(e))
        })
        .collect();
    found.sort_by_key(|entry| {
        let related = shared_prefix(&own, &stem(&entry.path)) >= 3;
        (!related, entry.size)
    });
    found.truncate(MAX_CANDIDATES);
    found
}

/// Files the synchronous reader may try, for sources that must fetch them in advance.
pub fn companion_candidates<'a>(
    path: &str,
    format: Format,
    neighbours: &'a [Entry],
) -> Vec<(&'a Entry, Format)> {
    let (topologies, series) = match format {
        Format::Dcd => (
            candidates(path, neighbours, &[".pdb", ".ent"]),
            Format::OpenMmCsv,
        ),
        Format::LammpsDump => (data_candidates(path, neighbours), Format::LammpsLog),
        Format::Pdb => (vec![], Format::OpenMmCsv),
        Format::LammpsData => (vec![], Format::LammpsLog),
        _ => return vec![],
    };
    let topology = if format == Format::Dcd {
        Format::Pdb
    } else {
        Format::LammpsData
    };
    topologies
        .into_iter()
        .map(|e| (e, topology))
        .chain(
            series_candidates(path, neighbours, series)
                .into_iter()
                .map(|e| (e, series)),
        )
        .collect()
}

fn find_topology(
    vfs: &dyn Vfs,
    path: &str,
    neighbours: &[Entry],
    atoms: usize,
) -> Option<Topology> {
    candidates(path, neighbours, &[".pdb", ".ent"])
        .into_iter()
        .find_map(|entry| {
            let result = pdb::open(vfs.open(&entry.path).ok()?).ok()?;
            (result.topology.elements.len() == atoms).then_some(result.topology)
        })
}

fn data_candidates<'a>(path: &str, neighbours: &'a [Entry]) -> Vec<&'a Entry> {
    let mut found = candidates(path, neighbours, &[".data", ".lmp", ".dat"]);
    // Data files are often named data.*, with any extension.
    let named: Vec<&Entry> = neighbours
        .iter()
        .filter(|e| e.path != path && stem(&e.path).starts_with("data"))
        .filter(|e| !found.iter().any(|f| f.path == e.path))
        .collect();
    found.extend(named);
    found
}

fn find_data(
    vfs: &dyn Vfs,
    path: &str,
    neighbours: &[Entry],
    atoms: usize,
) -> Option<lammps::DataFile> {
    data_candidates(path, neighbours)
        .into_iter()
        .find_map(|entry| {
            let mut file = vfs.open(&entry.path).ok()?;
            if detect_file_format(file.as_mut()).ok()?? != Format::LammpsData {
                return None;
            }
            let data = lammps::read_data(file).ok()?;
            (data.topology.elements.len() == atoms).then_some(data)
        })
}

/// A dump has types, maybe elements and charges; the data file adds bonds and the types' masses.
fn complete_dump(dump: &mut Topology, data: Topology) {
    let has_elements = dump.elements.iter().all(|&e| e != Element::UNKNOWN);
    let types = if dump.types.is_empty() {
        data.types.clone()
    } else {
        dump.types.clone()
    };
    let elements = if has_elements {
        dump.elements.clone()
    } else {
        data.elements.clone()
    };
    let charges = if dump.charges.is_empty() {
        data.charges
    } else {
        std::mem::take(&mut dump.charges)
    };
    *dump = Topology {
        types,
        charges,
        names: data.names,
        ..Topology::new(elements, data.bonds)
    };
}

fn series_candidates<'a>(path: &str, neighbours: &'a [Entry], wanted: Format) -> Vec<&'a Entry> {
    let extensions: &[&str] = match wanted {
        Format::OpenMmCsv => &[".csv", ".txt", ".log"],
        _ => &["log.lammps", ".lammps", ".log"],
    };
    let mut found = candidates(path, neighbours, extensions);
    if wanted == Format::LammpsLog {
        // "log.lammps" and "log.123.lammps" share no start with the trajectory's name.
        found.sort_by_key(|e| !stem(&e.path).starts_with("log"));
    }
    found
}

fn find_series(vfs: &dyn Vfs, path: &str, neighbours: &[Entry], wanted: Format) -> Vec<Series> {
    series_candidates(path, neighbours, wanted)
        .into_iter()
        .find_map(|entry| {
            let mut file = vfs.open(&entry.path).ok()?;
            if detect_file_format(file.as_mut()).ok()?? != wanted {
                return None;
            }
            read_series(file).ok().filter(|s| !s.is_empty())
        })
        .unwrap_or_default()
}

#[cfg(test)]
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
        assert_eq!(
            result.topology.elements,
            [Element(8), Element(1), Element(1)]
        );
        assert_eq!(result.topology.bonds.len(), 2);
        assert_eq!(result.series.len(), 1);
        assert_eq!(result.series[0].name, "Temperature");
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
        let result = open_with_neighbors(&LocalDir::new(&dir), "run.lammpstrj").unwrap();
        assert_eq!(result.topology.elements, [Element(6), Element(8)]);
        assert_eq!(result.topology.bonds, [[0, 1]]);
        assert_eq!(result.type_table.len(), 2);
        assert_eq!(result.series[0].unit, "K");
        fs::remove_dir_all(dir).unwrap();
    }
}
