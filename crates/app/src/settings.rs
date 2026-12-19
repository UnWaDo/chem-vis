//! What is kept between runs, as TOML with a schema version: the settings of the app, those of
//! each project, and the index of each project's files. A file that is missing, unreadable or of
//! a newer schema reads as defaults; nothing here may stop the app from starting.

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

use molviz_core::{Element, TypeMap};
use molviz_io::Format;
use molviz_io::project::{IndexCache, Known};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

/// Of every file written here.
pub const SCHEMA_VERSION: u32 = 1;
const INDEX_VERSION: u32 = 4;
/// How many recent files and projects are remembered.
const RECENT: usize = 12;
/// Where a project keeps its settings when they are saved into its folder.
pub const FOLDER_SETTINGS: &str = ".molviz/project.toml";

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub version: u32,
    /// Most recent first.
    pub recent_files: Vec<String>,
    pub recent_projects: Vec<String>,
    /// Named type maps, as type number → element symbol.
    pub type_presets: BTreeMap<String, BTreeMap<String, String>>,
    /// Each view is a self-contained, separately versioned TOML document.
    pub view_presets: BTreeMap<String, String>,
    pub default_view: Option<String>,
    /// Kept separate so a user preset may also be called "Print".
    pub default_builtin_view: Option<String>,
    pub modules: crate::modules::Selection,
    /// Manifests only. Module binaries are read on explicit invocation.
    pub extensions: BTreeMap<String, String>,
    pub export_templates: BTreeMap<String, crate::export::SavedTemplate>,
    /// Patterns are chosen manually for a particular Multiple XYZ document.
    pub xyz_energy_rules: BTreeMap<String, crate::xyz_energy::XyzEnergyRule>,
    /// Opaque entries let a build without the editor preserve the library.
    pub fragments: BTreeMap<String, String>,
    /// Choices of the interface, such as units, by name.
    pub preferences: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProjectSettings {
    pub version: u32,
    pub style: Option<String>,
    /// Type number → element symbol, over what the files suggest.
    pub type_map: BTreeMap<String, String>,
    /// The data set opened last, by its main file.
    pub last_dataset: Option<String>,
}

impl ProjectSettings {
    pub fn type_map(&self) -> TypeMap {
        TypeMap(
            self.type_map
                .iter()
                .filter_map(|(t, symbol)| Some((t.parse().ok()?, Element::from_symbol(symbol)?)))
                .collect(),
        )
    }
}

/// A type map as settings keep it.
pub fn type_map_table(map: &TypeMap) -> BTreeMap<String, String> {
    map.0
        .iter()
        .map(|(t, e)| (t.to_string(), e.symbol().to_owned()))
        .collect()
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct IndexFile {
    version: u32,
    readers: Vec<String>,
    files: BTreeMap<String, IndexRecord>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct IndexRecord {
    size: u64,
    modified: Option<u64>,
    format: Option<String>,
}

fn compiled_readers() -> Vec<String> {
    use crate::modules::Builtin::*;
    [Orca, Gaussian, Lammps, Md, H5md, Orbitals, Structures]
        .into_iter()
        .filter(|m| m.available())
        .map(|m| m.key().to_owned())
        .collect()
}

/// Puts `item` first in a list of recent things, without repeats.
pub fn remember(list: &mut Vec<String>, item: &str) {
    list.retain(|i| i != item);
    list.insert(0, item.to_owned());
    list.truncate(RECENT);
}

/// The folder of the app's own files.
#[derive(Debug, Clone)]
pub struct Storage {
    pub(crate) dir: PathBuf,
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn browser_storage() -> Option<web_sys::Storage> {
    web_sys::window()?.local_storage().ok().flatten()
}

impl Storage {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn read<T: DeserializeOwned + Default>(path: &Path) -> T {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|text| toml::from_str(&text).ok())
            .unwrap_or_default()
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn write<T: Serialize>(path: &Path, value: &T) -> io::Result<()> {
        let text = toml::to_string(value).map_err(io::Error::other)?;
        if let Some(folder) = path.parent() {
            std::fs::create_dir_all(folder)?;
        }
        // Into a temporary file first, so that a crash never leaves half a file.
        let temporary = path.with_extension("toml.new");
        std::fs::write(&temporary, text)?;
        std::fs::rename(temporary, path)
    }

    #[cfg(target_arch = "wasm32")]
    fn read<T: DeserializeOwned + Default>(path: &Path) -> T {
        browser_storage()
            .and_then(|s| s.get_item(&path.to_string_lossy()).ok().flatten())
            .and_then(|text| toml::from_str(&text).ok())
            .unwrap_or_default()
    }

    #[cfg(target_arch = "wasm32")]
    fn write<T: Serialize>(path: &Path, value: &T) -> io::Result<()> {
        let text = toml::to_string(value).map_err(io::Error::other)?;
        browser_storage()
            .ok_or_else(|| io::Error::other("browser storage unavailable"))?
            .set_item(&path.to_string_lossy(), &text)
            .map_err(|_| io::Error::other("browser storage unavailable or full"))
    }

    fn project_file(&self, key: &str, name: &str) -> PathBuf {
        self.dir
            .join("projects")
            .join(format!("{}.{name}", hash(key)))
    }

    pub fn settings(&self) -> Settings {
        let settings: Settings = Self::read(&self.dir.join("settings.toml"));
        if settings.version > SCHEMA_VERSION {
            Settings::default()
        } else {
            settings
        }
    }

    pub fn save_settings(&self, settings: &Settings) -> io::Result<()> {
        let settings = Settings {
            version: SCHEMA_VERSION,
            ..settings.clone()
        };
        Self::write(&self.dir.join("settings.toml"), &settings)
    }

    /// The settings of the project `key`, from its folder if they were saved there.
    pub fn project(&self, key: &str, folder: Option<&Path>) -> ProjectSettings {
        let in_folder = folder
            .map(|f| f.join(FOLDER_SETTINGS))
            .filter(|p| p.exists());
        let path = in_folder.unwrap_or_else(|| self.project_file(key, "toml"));
        let settings: ProjectSettings = Self::read(&path);
        if settings.version > SCHEMA_VERSION {
            ProjectSettings::default()
        } else {
            settings
        }
    }

    /// Saves where they were read from: the folder if they are kept there, the app otherwise.
    pub fn save_project(
        &self,
        key: &str,
        folder: Option<&Path>,
        settings: &ProjectSettings,
    ) -> io::Result<()> {
        let settings = ProjectSettings {
            version: SCHEMA_VERSION,
            ..settings.clone()
        };
        let in_folder = folder
            .map(|f| f.join(FOLDER_SETTINGS))
            .filter(|p| p.exists());
        Self::write(
            &in_folder.unwrap_or_else(|| self.project_file(key, "toml")),
            &settings,
        )
    }

    /// Writes the settings into the project's folder, where they then take precedence.
    pub fn export_project(folder: &Path, settings: &ProjectSettings) -> io::Result<PathBuf> {
        let path = folder.join(FOLDER_SETTINGS);
        let settings = ProjectSettings {
            version: SCHEMA_VERSION,
            ..settings.clone()
        };
        Self::write(&path, &settings)?;
        Ok(path)
    }

    pub fn index(&self, key: &str) -> IndexCache {
        let file: IndexFile = Self::read(&self.project_file(key, "index.toml"));
        if file.version > INDEX_VERSION {
            return IndexCache::new();
        }
        let refresh_unknown = file.version < INDEX_VERSION || file.readers != compiled_readers();
        file.files
            .into_iter()
            .filter(|(_, record)| !refresh_unknown || record.format.is_some())
            .map(|(path, record)| {
                let format = record.format.as_deref().and_then(Format::from_name);
                (
                    path,
                    Known {
                        size: record.size,
                        modified: record.modified,
                        format,
                    },
                )
            })
            .collect()
    }

    pub fn save_index(&self, key: &str, cache: &IndexCache) -> io::Result<()> {
        let file = IndexFile {
            version: INDEX_VERSION,
            readers: compiled_readers(),
            files: cache
                .iter()
                .map(|(path, known)| {
                    (
                        path.clone(),
                        IndexRecord {
                            size: known.size,
                            modified: known.modified,
                            format: known.format.map(|f| f.name().to_owned()),
                        },
                    )
                })
                .collect(),
        };
        Self::write(&self.project_file(key, "index.toml"), &file)
    }
}

/// FNV-1a, 64 bits, in hex: a file name for a project from its path or URI.
pub fn hash(key: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in key.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn storage(name: &str) -> (Storage, PathBuf) {
        let dir =
            std::env::temp_dir().join(format!("molviz-settings-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        (Storage::new(&dir), dir)
    }

    #[test]
    fn settings_round_trip_and_survive_garbage() {
        let (storage, dir) = storage("round");
        assert_eq!(storage.settings(), Settings::default());
        let mut settings = Settings::default();
        remember(&mut settings.recent_files, "a.xyz");
        remember(&mut settings.recent_files, "b.out");
        remember(&mut settings.recent_files, "a.xyz");
        assert_eq!(settings.recent_files, ["a.xyz", "b.out"]);
        settings
            .type_presets
            .insert("water".into(), BTreeMap::from([("1".into(), "O".into())]));
        storage.save_settings(&settings).unwrap();
        let read = storage.settings();
        assert_eq!(read.version, SCHEMA_VERSION);
        assert_eq!(read.recent_files, settings.recent_files);
        assert_eq!(read.type_presets, settings.type_presets);

        std::fs::write(dir.join("settings.toml"), "not = [valid").unwrap();
        assert_eq!(storage.settings(), Settings::default());
        std::fs::write(
            dir.join("settings.toml"),
            "version = 99\nrecent_files = [\"x\"]",
        )
        .unwrap();
        assert!(
            storage.settings().recent_files.is_empty(),
            "a newer schema is not guessed at"
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn project_settings_prefer_the_folder_once_saved_there() {
        let (storage, dir) = storage("project");
        let folder = dir.join("run");
        std::fs::create_dir_all(&folder).unwrap();
        let mut settings = ProjectSettings {
            last_dataset: Some("a.dcd".into()),
            ..Default::default()
        };
        settings.type_map.insert("2".into(), "O".into());
        storage
            .save_project("key", Some(&folder), &settings)
            .unwrap();
        assert_eq!(
            storage
                .project("key", Some(&folder))
                .last_dataset
                .as_deref(),
            Some("a.dcd")
        );
        assert_eq!(
            storage.project("key", Some(&folder)).type_map().get(2),
            Element(8)
        );

        let mut shared = settings.clone();
        shared.last_dataset = Some("b.dcd".into());
        Storage::export_project(&folder, &shared).unwrap();
        assert_eq!(
            storage
                .project("key", Some(&folder))
                .last_dataset
                .as_deref(),
            Some("b.dcd")
        );
        // Later saves go to the folder too.
        storage
            .save_project("key", Some(&folder), &settings)
            .unwrap();
        let text = std::fs::read_to_string(folder.join(FOLDER_SETTINGS)).unwrap();
        assert!(text.contains("a.dcd"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn index_round_trip() {
        let (storage, dir) = storage("index");
        let mut cache = IndexCache::new();
        cache.insert(
            "md/a.dcd".into(),
            Known {
                size: 10,
                modified: Some(5),
                format: Some(Format::Dcd),
            },
        );
        cache.insert(
            "notes.txt".into(),
            Known {
                size: 3,
                modified: None,
                format: None,
            },
        );
        storage.save_index("key", &cache).unwrap();
        assert_eq!(storage.index("key"), cache);
        // Previously unknown Hessian files must be identified on the next scan.
        let path = storage.project_file("key", "index.toml");
        let mut legacy: IndexFile = Storage::read(&path);
        legacy.version = 1;
        Storage::write(&path, &legacy).unwrap();
        let migrated = storage.index("key");
        assert_eq!(migrated.get("md/a.dcd"), cache.get("md/a.dcd"));
        assert!(!migrated.contains_key("notes.txt"));
        assert!(storage.index("other").is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
