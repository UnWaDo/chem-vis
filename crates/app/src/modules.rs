//! Selection of built-in functionality and third-party extensions. Build-time
//! features define what is available. The same preferences control the UI,
//! file readers and both cached and fresh project indexes.
use crate::{Settings, Viewer};
use molviz_io::{
    Format,
    project::{self, Dataset},
};
use molviz_vfs::Entry;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Builtin {
    Editor,
    View,
    Calculation,
    Orca,
    Gaussian,
    Structures,
    Md,
    Lammps,
    H5md,
    Orbitals,
    Plugins,
}

impl Builtin {
    pub const ALL: [Self; 11] = [
        Self::Editor,
        Self::View,
        Self::Calculation,
        Self::Orca,
        Self::Gaussian,
        Self::Structures,
        Self::Md,
        Self::Lammps,
        Self::H5md,
        Self::Orbitals,
        Self::Plugins,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Self::Editor => "editor",
            Self::View => "view",
            Self::Calculation => "calculation",
            Self::Orca => "orca",
            Self::Gaussian => "gaussian",
            Self::Structures => "structures",
            Self::Md => "md",
            Self::Lammps => "lammps",
            Self::H5md => "h5md",
            Self::Orbitals => "orbitals",
            Self::Plugins => "plugins",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Editor => "Structure editor",
            Self::View => "View presets and appearance editor",
            Self::Calculation => "xTB calculations",
            Self::Orca => "ORCA · outputs, Hessians and inputs",
            Self::Gaussian => "Gaussian · outputs, g98.out and inputs",
            Self::Structures => "Molecular structures · SDF, MOL and MOL2",
            Self::Md => "MD · PDB, DCD, XTC and OpenMM",
            Self::Lammps => "LAMMPS · data, dump and log",
            Self::H5md => "H5MD trajectories",
            Self::Orbitals => "Orbitals and grids · Cube, FCHK and Molden",
            Self::Plugins => "WebAssembly extensions",
        }
    }

    pub const fn available(self) -> bool {
        match self {
            Self::Editor => cfg!(feature = "editor"),
            Self::View => cfg!(feature = "view"),
            Self::Calculation => cfg!(all(
                feature = "calculation",
                not(any(target_arch = "wasm32", target_os = "android"))
            )),
            Self::Orca => cfg!(feature = "orca"),
            Self::Gaussian => cfg!(feature = "gaussian"),
            Self::Structures => cfg!(feature = "structures"),
            Self::Md => cfg!(feature = "md"),
            Self::Lammps => cfg!(feature = "lammps"),
            Self::H5md => cfg!(feature = "h5md"),
            Self::Orbitals => cfg!(feature = "orbitals"),
            Self::Plugins => cfg!(feature = "plugins"),
        }
    }

    fn reader(format: Format) -> Option<Self> {
        Some(match format {
            Format::Orca | Format::OrcaHessian => Self::Orca,
            Format::Gaussian => Self::Gaussian,
            Format::Sdf | Format::Mol2 => Self::Structures,
            Format::H5md => Self::H5md,
            Format::Cube | Format::Fchk | Format::Molden => Self::Orbitals,
            Format::LammpsData | Format::LammpsDump | Format::LammpsLog => Self::Lammps,
            Format::OpenMmCsv | Format::Dcd | Format::Xtc | Format::Pdb => Self::Md,
            // XYZ (including xTB and CREST) is the common interchange format.
            Format::Xyz | Format::XtbLog | Format::CrestLog => return None,
        })
    }
}

/// Persist only opt-outs, so upgrading or using a smaller build preserves the
/// user's choices for modules that are not present in the current binary.
#[derive(Clone, Default, PartialEq, Debug, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Selection(BTreeSet<String>);

impl Selection {
    pub fn enabled(&self, module: Builtin) -> bool {
        module.available() && !self.0.contains(module.key())
    }
    pub fn set(&mut self, module: Builtin, enabled: bool) {
        if module.available() {
            self.toggle(module.key(), enabled);
        }
    }
    fn toggle(&mut self, key: &str, enabled: bool) {
        if enabled {
            self.0.remove(key);
        } else {
            self.0.insert(key.to_owned());
        }
    }
    pub fn reader_enabled(&self, format: Format) -> bool {
        Builtin::reader(format).is_none_or(|m| self.enabled(m))
    }
    pub(crate) fn group(&self, files: &[(Entry, Format)]) -> Vec<Dataset> {
        let active = files
            .iter()
            .filter(|(_, format)| self.reader_enabled(*format))
            .cloned()
            .collect::<Vec<_>>();
        project::group(&active)
    }
    pub fn extension_enabled(&self, id: &str) -> bool {
        !self.0.contains(&format!("plugin:{id}"))
    }
    pub fn set_extension(&mut self, id: &str, enabled: bool) {
        self.toggle(&format!("plugin:{id}"), enabled);
    }
}

impl Viewer {
    pub fn modules(&self) -> &Selection {
        &self.settings.modules
    }
    pub fn module_enabled(&self, module: Builtin) -> bool {
        self.modules().enabled(module)
    }

    /// Persist the complete settings dialog in a single write. A failed
    /// write leaves the live controls and project list untouched.
    pub fn apply_preferences(
        &mut self,
        modules: Selection,
        controls: String,
    ) -> Result<(), String> {
        let changed = self.settings.modules != modules;
        let mut settings = Settings {
            modules,
            ..self.settings.clone()
        };
        settings.preferences.insert("controls".into(), controls);
        self.commit_settings(settings)?;
        if changed {
            self.refresh_modules();
        }
        Ok(())
    }

    pub fn set_modules(&mut self, modules: Selection) -> Result<(), String> {
        if modules == self.settings.modules {
            return Ok(());
        }
        self.commit_settings(Settings {
            modules,
            ..self.settings.clone()
        })?;
        self.refresh_modules();
        Ok(())
    }

    pub(super) fn refresh_modules(&mut self) {
        if let Some(project) = &mut self.project {
            project.datasets = self.settings.modules.group(&project.files);
        }
    }

    pub(super) fn commit_settings(&mut self, settings: Settings) -> Result<(), String> {
        if let Some(storage) = &self.storage {
            storage
                .save_settings(&settings)
                .map_err(|e| e.to_string())?;
        }
        self.settings = settings;
        Ok(())
    }
}

#[cfg(all(test, feature = "orca"))]
mod tests {
    use super::*;
    use std::{fs, io::Cursor};

    #[test]
    fn disabled_readers_cover_direct_cached_and_restored_projects() {
        let dir = std::env::temp_dir().join(format!("molviz-policy-{}", std::process::id()));
        let folder = dir.join("files");
        fs::create_dir_all(&folder).unwrap();
        let data = include_bytes!("../../io/tests/data/hydrogen.orca.hess");
        fs::write(folder.join("job.hess"), data).unwrap();
        fs::write(folder.join("other.xyz"), "1\nH\nH 0 0 0\n").unwrap();
        let mut v = Viewer::new();
        v.use_storage(&dir);
        v.open_local(&folder);
        assert_eq!(v.project().unwrap().datasets.len(), 2);
        let mut modules = v.modules().clone();
        modules.set(Builtin::Orca, false);
        v.set_modules(modules).unwrap();
        assert_eq!(v.project().unwrap().datasets.len(), 1);
        v.open_project_file("job.hess");
        assert!(v.error.as_deref().unwrap().contains("disabled"));
        let mut reopened = Viewer::new();
        reopened.use_storage(&dir);
        reopened.open_local(&folder);
        assert_eq!(reopened.name(), Some("other.xyz"));
        reopened.open("disabled", Box::new(Cursor::new(data)));
        assert!(reopened.error.as_deref().unwrap().contains("disabled"));
        assert_eq!(reopened.name(), Some("other.xyz"));
        reopened.set_modules(Selection::default()).unwrap();
        assert_eq!(reopened.project().unwrap().datasets.len(), 2);
        reopened.open_project_file("job.hess");
        assert!(reopened.error.is_none());
        fs::remove_dir_all(&dir).unwrap();
    }
}
