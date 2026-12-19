//! The index of a project: every file's format, found from its first bytes, and the files grouped
//! into data sets as programs write them. Grouping goes by names and formats only, so that
//! indexing a large folder stays quick; opening a data set does the rest.

use std::collections::HashMap;
use std::time::{SystemTime, UNIX_EPOCH};

use molviz_vfs::{Entry, Vfs, parent};

use crate::{Format, detect_file_format};

/// A group of files to open as one: `main` opened, with what lies next to it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dataset {
    pub name: String,
    pub folder: String,
    pub main: String,
    pub format: Format,
    /// The other files of the group, which may be opened alone too.
    pub members: Vec<String>,
}

/// What the index knew of a file, to skip reading it again while it does not change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Known {
    pub size: u64,
    /// Seconds since 1970, if the source knows.
    pub modified: Option<u64>,
    pub format: Option<Format>,
}

pub type IndexCache = HashMap<String, Known>;

fn seconds(time: Option<SystemTime>) -> Option<u64> {
    time?.duration_since(UNIX_EPOCH).ok().map(|d| d.as_secs())
}

impl Format {
    /// A stable name, for caches and settings.
    pub fn name(self) -> &'static str {
        match self {
            Self::H5md => "h5md",
            Self::Fchk => "fchk",
            Self::Molden => "molden",
            Self::Cube => "cube",
            Self::Xyz => "xyz",
            Self::Sdf => "sdf",
            Self::Mol2 => "mol2",
            Self::Orca => "orca",
            Self::OrcaHessian => "orca-hessian",
            Self::Gaussian => "gaussian",
            Self::XtbLog => "xtb-log",
            Self::CrestLog => "crest-log",
            Self::Pdb => "pdb",
            Self::Dcd => "dcd",
            Self::Xtc => "xtc",
            Self::LammpsData => "lammps-data",
            Self::LammpsDump => "lammps-dump",
            Self::LammpsLog => "lammps-log",
            Self::OpenMmCsv => "openmm-csv",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        [
            Self::H5md,
            Self::Fchk,
            Self::Molden,
            Self::Cube,
            Self::Xyz,
            Self::Sdf,
            Self::Mol2,
            Self::Orca,
            Self::OrcaHessian,
            Self::Gaussian,
            Self::XtbLog,
            Self::CrestLog,
            Self::Pdb,
            Self::Dcd,
            Self::Xtc,
            Self::LammpsData,
            Self::LammpsDump,
            Self::LammpsLog,
            Self::OpenMmCsv,
        ]
        .into_iter()
        .find(|f| f.name() == name)
    }
}

/// The formats of the files of `vfs`, from `cache` where size and date match, refreshing it.
pub fn scan(vfs: &dyn Vfs, cache: &mut IndexCache) -> std::io::Result<Vec<(Entry, Format)>> {
    let entries = vfs.list()?;
    let unknown: Vec<&str> = entries
        .iter()
        .filter(|entry| {
            cache.get(&entry.path).is_none_or(|known| {
                known.size != entry.size || known.modified != seconds(entry.modified)
            })
        })
        .map(|entry| entry.path.as_str())
        .collect();
    vfs.prefetch_heads(&unknown, crate::HEAD_SIZE);
    let mut found = Vec::new();
    let mut fresh = IndexCache::new();
    for entry in entries {
        let modified = seconds(entry.modified);
        let format = match cache.get(&entry.path) {
            Some(known) if known.size == entry.size && known.modified == modified => known.format,
            _ => vfs
                .open_head(&entry.path, crate::HEAD_SIZE)
                .ok()
                .and_then(|mut file| detect_file_format(file.as_mut()).ok().flatten()),
        };
        fresh.insert(
            entry.path.clone(),
            Known {
                size: entry.size,
                modified,
                format,
            },
        );
        if let Some(format) = format {
            found.push((entry, format));
        }
    }
    *cache = fresh;
    Ok(found)
}

fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// The name up to the first dot.
fn stem(path: &str) -> &str {
    let name = file_name(path);
    name.split('.').next().unwrap_or(name)
}

/// Groups the files found by [`scan`] into data sets, sorted by folder and name.
pub fn group(files: &[(Entry, Format)]) -> Vec<Dataset> {
    let mut by_folder: HashMap<&str, Vec<(&str, Format, u64)>> = HashMap::new();
    for (entry, format) in files {
        by_folder
            .entry(parent(&entry.path))
            .or_default()
            .push((&entry.path, *format, entry.size));
    }
    let mut datasets = Vec::new();
    for (folder, mut files) in by_folder {
        files.sort_by(|a, b| a.0.cmp(b.0));
        datasets.extend(group_folder(folder, &files));
    }
    datasets.sort_by(|a, b| (&a.folder, &a.name).cmp(&(&b.folder, &b.name)));
    datasets
}

/// A PDB file this large is a trajectory of its own rather than the topology of another.
const TOPOLOGY_SIZE: u64 = 20 << 20;

fn group_folder(folder: &str, files: &[(&str, Format, u64)]) -> Vec<Dataset> {
    let mut used = vec![false; files.len()];
    let mut datasets = Vec::new();
    #[cfg(feature = "orca")]
    let of = |format: Format| files.iter().enumerate().filter(move |(_, f)| f.1 == format);
    let mut add = |main: usize, members: Vec<usize>, name: String, used: &mut Vec<bool>| {
        used[main] = true;
        for &m in &members {
            used[m] = true;
        }
        datasets.push(Dataset {
            name,
            folder: folder.to_owned(),
            main: files[main].0.to_owned(),
            format: files[main].1,
            members: members.iter().map(|&m| files[m].0.to_owned()).collect(),
        });
    };

    // An ORCA job: its output and the files named after its input.
    #[cfg(feature = "orca")]
    for (i, &(path, _, _)) in of(Format::Orca) {
        let job = file_name(path).rsplit_once('.').map_or(file_name(path), |(base, _)| base);
        let short = stem(path);
        let unique_short = short != job && of(Format::Orca).all(|(j, f)| j == i || stem(f.0) != short);
        let members: Vec<usize> = files
            .iter()
            .enumerate()
            .filter(|&(j, &(other, format, _))| {
                let name = file_name(other);
                let belongs = |base: &str| {
                    name.starts_with(&format!("{base}_trj."))
                        || (format == Format::OrcaHessian
                            && crate::orca_hess::belongs_to(base, name))
                        || (format == Format::Molden
                            && (name.eq_ignore_ascii_case(&format!("{base}.molden"))
                                || name.eq_ignore_ascii_case(&format!("{base}.molden.input"))))
                        || name.starts_with(&format!("{base}.property"))
                        || name == format!("{base}.xyz")
                };
                j != i && format != Format::Orca && (belongs(job) || (unique_short && belongs(short)))
            })
            .map(|(j, _)| j)
            .collect();
        add(i, members, file_name(path).to_owned(), &mut used);
    }

    // xtb and CREST write files of fixed names into the folder of the run.
    let named = |names: &[&str], used: &[bool]| {
        files
            .iter()
            .enumerate()
            .filter(|(i, (path, _, _))| !used[*i] && names.contains(&file_name(path)))
            .map(|(i, _)| i)
            .collect::<Vec<_>>()
    };
    for (main_names, names) in [
        (
            &["crest_conformers.xyz", "crest_best.xyz"][..],
            &[
                "crest_conformers.xyz",
                "crest_best.xyz",
                "crest_rotamers.xyz",
            ][..],
        ),
        (
            &["xtbopt.log", "xtb.trj", "xtbopt.xyz"][..],
            &[
                "xtbopt.log",
                "xtb.trj",
                "xtbopt.xyz",
                "g98.out",
                "xtbscan.log",
            ][..],
        ),
    ] {
        let group = named(names, &used);
        let main = main_names
            .iter()
            .find_map(|m| group.iter().copied().find(|&i| file_name(files[i].0) == *m));
        if let Some(main) = main {
            let members = group.into_iter().filter(|&i| i != main).collect();
            add(
                main,
                members,
                file_name(files[main].0).to_owned(),
                &mut used,
            );
        }
    }

    // A trajectory with its topology, data file and logs.
    let series: Vec<usize> = files
        .iter()
        .enumerate()
        .filter(|(_, (_, f, _))| f.is_series())
        .map(|(i, _)| i)
        .collect();
    let mut topologies = Vec::new();
    for (i, &(path, format, _)) in files.iter().enumerate() {
        if used[i] || !matches!(format, Format::Dcd | Format::Xtc | Format::LammpsDump) {
            continue;
        }
        let own = stem(path).to_lowercase();
        let related = |other: &str| {
            let other = stem(other).to_lowercase();
            own.chars()
                .zip(other.chars())
                .take_while(|(a, b)| a == b)
                .count()
                >= 3
        };
        let mut members: Vec<usize> = files
            .iter()
            .enumerate()
            .filter(|&(j, &(other, f, size))| {
                j != i
                    && !used[j]
                    && match (format, f) {
                        (Format::Dcd | Format::Xtc, Format::Pdb) => related(other) && size < TOPOLOGY_SIZE,
                        (Format::LammpsDump, Format::LammpsData) => true,
                        _ => false,
                    }
            })
            .map(|(j, _)| j)
            .collect();
        let wanted = if matches!(format, Format::Dcd | Format::Xtc) {
            Format::OpenMmCsv
        } else {
            Format::LammpsLog
        };
        members.extend(series.iter().copied().filter(|&j| files[j].1 == wanted));
        // Members serve other trajectories too: one topology or log for several runs.
        used[i] = true;
        datasets.push(Dataset {
            name: file_name(path).to_owned(),
            folder: folder.to_owned(),
            main: path.to_owned(),
            format,
            members: members.iter().map(|&m| files[m].0.to_owned()).collect(),
        });
        topologies.extend(members.into_iter().filter(|&m| !files[m].1.is_series()));
    }
    for m in topologies {
        used[m] = true;
    }

    // Everything else that has coordinates stands alone.
    for (i, &(path, format, _)) in files.iter().enumerate() {
        let alone =
            !used[i] && !format.is_series() && !matches!(format, Format::XtbLog | Format::CrestLog);
        if alone {
            used[i] = true;
            datasets.push(Dataset {
                name: file_name(path).to_owned(),
                folder: folder.to_owned(),
                main: path.to_owned(),
                format,
                members: Vec::new(),
            });
        }
    }
    datasets
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(path: &str) -> Entry {
        Entry {
            path: path.to_owned(),
            size: 10,
            modified: None,
        }
    }

    fn sets(files: &[(&str, Format)]) -> Vec<(String, Vec<String>)> {
        let files: Vec<(Entry, Format)> = files.iter().map(|&(p, f)| (entry(p), f)).collect();
        group(&files)
            .into_iter()
            .map(|d| (d.main, d.members))
            .collect()
    }

    #[cfg(feature = "orca")]
    #[test]
    fn an_orca_job_with_its_files() {
        let found = sets(&[
            ("ts/job.out", Format::Orca),
            ("ts/job_trj.xyz", Format::Xyz),
            ("ts/job.hess", Format::OrcaHessian),
            ("ts/job.molden", Format::Molden),
            ("ts/job.xyz", Format::Xyz),
            ("ts/other.xyz", Format::Xyz),
        ]);
        assert_eq!(
            found,
            [
                (
                    "ts/job.out".into(),
                    vec![
                        "ts/job.hess".into(),
                        "ts/job.molden".into(),
                        "ts/job.xyz".into(),
                        "ts/job_trj.xyz".into()
                    ]
                ),
                ("ts/other.xyz".into(), vec![]),
            ]
        );
    }

    #[test]
    fn a_dcd_with_its_topology_and_reporter() {
        let found = sets(&[
            ("md/AcOH_traj.dcd", Format::Dcd),
            ("md/AcOH_topology.pdb", Format::Pdb),
            ("md/AcOH_data.csv", Format::OpenMmCsv),
            ("md/water.pdb", Format::Pdb),
        ]);
        assert_eq!(found[0].0, "md/AcOH_traj.dcd");
        assert_eq!(found[0].1, ["md/AcOH_topology.pdb", "md/AcOH_data.csv"]);
        assert_eq!(found[1], ("md/water.pdb".into(), vec![]));
        assert_eq!(found.len(), 2);
    }

    #[test]
    fn xtb_and_crest_runs_and_lone_logs() {
        let found = sets(&[
            ("a/xtbopt.log", Format::Xyz),
            ("a/xtbopt.xyz", Format::Xyz),
            ("a/g98.out", Format::Gaussian),
            ("a/out.log", Format::XtbLog),
            ("b/crest_conformers.xyz", Format::Xyz),
            ("b/crest_best.xyz", Format::Xyz),
            ("c/log.lammps", Format::LammpsLog),
        ]);
        assert_eq!(found.len(), 2, "{found:?}");
        assert_eq!(found[0].0, "a/xtbopt.log");
        assert_eq!(found[0].1, ["a/g98.out", "a/xtbopt.xyz"]);
        assert_eq!(found[1].0, "b/crest_conformers.xyz");
    }

    #[test]
    fn format_names_round_trip() {
        for format in [Format::Xyz, Format::LammpsDump, Format::OpenMmCsv] {
            assert_eq!(Format::from_name(format.name()), Some(format));
        }
    }
}
