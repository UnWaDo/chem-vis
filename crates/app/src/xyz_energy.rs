//! Parse energy columns in indexed XYZ comments without reloading geometry.
use super::Viewer;
use molviz_core::KCAL_PER_HARTREE;
use serde::{Deserialize, Serialize};

/// The input unit for an XYZ rule and the display unit of energy differences
/// are independent. The rest of the application always uses hartree.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum EnergyUnit {
    Hartree,
    #[default]
    KcalMol,
    KjMol,
    Ev,
    Wavenumber,
}

impl EnergyUnit {
    pub const ALL: [Self; 5] = [
        Self::Hartree,
        Self::KcalMol,
        Self::KjMol,
        Self::Ev,
        Self::Wavenumber,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Hartree => "Eh",
            Self::KcalMol => "kcal/mol",
            Self::KjMol => "kJ/mol",
            Self::Ev => "eV",
            Self::Wavenumber => "cm-1",
        }
    }

    pub fn from_label(label: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|unit| unit.label() == label)
    }

    pub fn per_hartree(self) -> f64 {
        match self {
            Self::Hartree => 1.0,
            Self::KcalMol => KCAL_PER_HARTREE,
            Self::KjMol => 2_625.499_64,
            Self::Ev => 27.211_386_2,
            Self::Wavenumber => 219_474.631,
        }
    }

    /// Decimals that show a difference of energy to about 0.01 kcal/mol.
    pub fn decimals(self) -> usize {
        match self {
            Self::Hartree => 6,
            Self::KcalMol | Self::KjMol => 2,
            Self::Ev => 4,
            Self::Wavenumber => 1,
        }
    }

    /// "1.23 kcal/mol" for a difference given in hartree.
    pub fn format(self, hartree: f64) -> String {
        let decimals = self.decimals();
        format!(
            "{:.decimals$} {}",
            hartree * self.per_hartree(),
            self.label()
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct XyzEnergyRule {
    pub pattern: String,
    pub unit: EnergyUnit,
}

impl Default for XyzEnergyRule {
    fn default() -> Self {
        Self {
            pattern:
                r"(?i)\b(?:E|energy)\s*[:=]?\s*([-+]?(?:\d+[.,]?\d*|[.,]\d+)(?:[eEdD][-+]?\d+)?)"
                    .into(),
            unit: EnergyUnit::Hartree,
        }
    }
}

impl Viewer {
    pub fn xyz_energy_rule(&self) -> Option<&XyzEnergyRule> {
        self.molecule.as_ref()?.xyz_energy_rule.as_ref()
    }

    pub fn xyz_energy_rules(&self) -> &std::collections::BTreeMap<String, XyzEnergyRule> {
        &self.settings.xyz_energy_rules
    }

    pub fn store_xyz_energy_rule(
        &mut self,
        name: &str,
        rule: Option<XyzEnergyRule>,
    ) -> Result<(), String> {
        let name = name.trim();
        if name.is_empty() || name.chars().count() > 64 || name.chars().any(char::is_control) {
            return Err("Enter a rule name of 1–64 characters".into());
        }
        let mut settings = self.settings.clone();
        if let Some(rule) = rule {
            molviz_io::validate_xyz_pattern(&rule.pattern)?;
            settings.xyz_energy_rules.insert(name.to_owned(), rule);
        } else {
            settings.xyz_energy_rules.remove(name);
        }
        self.commit_settings(settings)
    }

    pub fn preview_xyz_energies(&self, rule: Option<&XyzEnergyRule>) -> Result<Vec<f64>, String> {
        let mol = self.molecule.as_ref().ok_or("Open an XYZ file first")?;
        molviz_io::xyz_energies(
            mol.trajectory.as_ref(),
            rule.map(|r| r.pattern.as_str()),
            rule.map_or(1., |r| r.unit.per_hartree()),
        )
    }

    /// Missing values remain NaN so plots, tables, templates and the selected
    /// frame all use the same gaps. Rejection leaves the entire document intact.
    pub fn apply_xyz_energies(&mut self, rule: Option<XyzEnergyRule>) -> Result<(), String> {
        let values = self.preview_xyz_energies(rule.as_ref())?;
        let matched = values.iter().any(|e| e.is_finite());
        if rule.is_some() && !matched {
            return Err("No numeric matches. Check the pattern and capture group.".into());
        }
        let mol = self.molecule.as_mut().unwrap();
        mol.energies = matched.then_some(values);
        mol.xyz_energy_rule = rule;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    const XYZ: &str =
        "1\nE = 2 PES=-27.2113862\nC 0 0 0\n1\nE = 5\nO 0 1 0\n1\nPES=54.4227724\nH 0 2 0\n";

    fn open(v: &mut Viewer, text: &str) {
        v.open(
            "frames.xyz",
            Box::new(Cursor::new(text.as_bytes().to_vec())),
        );
        assert_eq!(v.num_frames(), 3);
    }

    #[test]
    fn energy_rule_updates_only_valid_frames_and_can_be_reversed() {
        let mut v = Viewer::new();
        open(&mut v, XYZ);
        let mut rule = XyzEnergyRule {
            pattern: r"PES=(\S+)".into(),
            unit: EnergyUnit::Ev,
        };
        let preview = v.preview_xyz_energies(Some(&rule)).unwrap();
        assert_eq!(v.energy(), Some(2.));
        assert_eq!(preview[0], -1.);
        assert!(preview[1].is_nan());
        assert_eq!(preview[2], 2.);
        v.apply_xyz_energies(Some(rule.clone())).unwrap();
        assert_eq!(v.export_structure().unwrap().energy, Some(-1.));
        v.set_frame(1);
        assert!(v.energy().is_none());
        assert_eq!(v.export_structure().unwrap().energy, None);
        v.set_frame(2);
        for bad in ["(", "unmatched"] {
            rule.pattern = bad.into();
            assert!(v.apply_xyz_energies(Some(rule.clone())).is_err());
            assert!(v.xyz_energy_rules().is_empty());
            assert_eq!(v.energy(), Some(2.));
        }
        let options = crate::export::Options {
            format: crate::export::Format::Custom,
            template: "{{energy:.1}} ".into(),
            ..Default::default()
        };
        assert_eq!(v.export_frames(&options, 0, 2, 2).unwrap(), "-1.0 2.0 ");
        assert!(
            v.export_frames(&options, 0, 2, 1)
                .unwrap_err()
                .contains("Frame 2")
        );
        v.apply_xyz_energies(None).unwrap();
        assert_eq!(v.frame(), 2);
        assert!(v.energy().is_none());
        v.set_frame(1);
        assert_eq!(v.energy(), Some(5.));
    }

    #[test]
    fn named_rules_are_persistent_but_application_is_manual() {
        let dir = std::env::temp_dir().join(format!("molviz-xyz-{}", std::process::id()));
        let mut v = Viewer::new();
        v.use_storage(&dir);
        open(&mut v, XYZ);
        let rule = XyzEnergyRule {
            pattern: r"PES=(\S+)".into(),
            unit: EnergyUnit::Ev,
        };
        v.store_xyz_energy_rule("Расчёт", Some(rule.clone()))
            .unwrap();
        v.store_xyz_energy_rule("Second", Some(XyzEnergyRule::default()))
            .unwrap();
        let invalid = XyzEnergyRule {
            pattern: "(".into(),
            ..rule.clone()
        };
        assert!(v.store_xyz_energy_rule("Расчёт", Some(invalid)).is_err());
        assert!(v.store_xyz_energy_rule("  ", Some(rule.clone())).is_err());
        let mut v = Viewer::new();
        v.use_storage(&dir);
        open(&mut v, XYZ);
        assert_eq!(v.xyz_energy_rules().len(), 2);
        assert_eq!(v.energy(), Some(2.));
        v.apply_xyz_energies(Some(v.xyz_energy_rules()["Расчёт"].clone()))
            .unwrap();
        assert_eq!(v.energy(), Some(-1.));
        assert_eq!(v.xyz_energy_rule(), Some(&rule));
        v.store_xyz_energy_rule("Расчёт", None).unwrap();
        assert_eq!(v.energy(), Some(-1.));
        open(&mut v, XYZ);
        assert_eq!(v.energy(), Some(2.));
        assert!(v.xyz_energy_rule().is_none());
        v.use_storage(&dir);
        assert_eq!(v.xyz_energy_rules().len(), 1);
        assert!(v.xyz_energy_rules().contains_key("Second"));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
