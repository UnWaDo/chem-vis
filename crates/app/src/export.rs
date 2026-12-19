//! Export the equilibrium geometry or a range of frames without moving the player.
use super::{Coloring, Viewer};
pub use molviz_io::export::{EXAMPLE, Format, GAUSSIAN, ORCA, Options, Structure, Template};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedTemplate {
    pub extension: String,
    pub source: String,
    pub precision: usize,
    pub bohr: bool,
    pub infer_orders: bool,
    pub charge: i32,
    pub multiplicity: u32,
}

impl SavedTemplate {
    pub fn from_options(extension: &str, o: &Options) -> Self {
        Self {
            extension: extension.trim().trim_start_matches('.').into(),
            source: o.template.clone(),
            precision: o.precision,
            bohr: o.bohr,
            infer_orders: o.infer_orders,
            charge: o.charge,
            multiplicity: o.multiplicity,
        }
    }

    pub fn options(&self) -> Options {
        Options {
            format: Format::Custom,
            template: self.source.clone(),
            precision: self.precision,
            bohr: self.bohr,
            infer_orders: self.infer_orders,
            charge: self.charge,
            multiplicity: self.multiplicity,
        }
    }
}

pub fn filename(base: &str, extension: &str) -> Result<String, String> {
    let base = base.trim();
    let extension = extension.trim().trim_start_matches('.');
    if base.is_empty()
        || base.chars().count() > 120
        || base.ends_with('.')
        || base
            .chars()
            .any(|c| c.is_control() || r#"\/:*?"<>|"#.contains(c))
    {
        return Err("Enter a filename without a directory or special characters".into());
    }
    if extension.is_empty()
        || extension.len() > 16
        || !extension.bytes().all(|b| b.is_ascii_alphanumeric())
    {
        return Err("Use a file extension of 1–16 letters or digits".into());
    }
    Ok(format!("{base}.{extension}"))
}

impl Viewer {
    pub fn export_templates(&self) -> &BTreeMap<String, SavedTemplate> {
        &self.settings.export_templates
    }

    pub fn store_template(
        &mut self,
        name: &str,
        template: Option<SavedTemplate>,
    ) -> Result<(), String> {
        let name = name.trim();
        if name.is_empty() || name.chars().count() > 64 || name.chars().any(char::is_control) {
            return Err("Enter a template name of 1–64 characters".into());
        }
        let mut settings = self.settings.clone();
        if let Some(t) = template {
            filename("structure", &t.extension)?;
            t.options().validate()?;
            Template::parse(&t.source)?;
            settings.export_templates.insert(name.to_owned(), t);
        } else {
            settings.export_templates.remove(name);
        }
        self.commit_settings(settings)
    }

    pub fn export_structure(&self) -> Result<Structure, String> {
        let mol = self.molecule.as_ref().ok_or("Open a structure first")?;
        let charges = self
            .charge_sets()
            .get(match self.coloring {
                Coloring::Element => 0,
                Coloring::Charge(i) => i,
            })
            .filter(|c| c.frame.is_none_or(|f| f == mol.frame));
        Ok(Structure {
            name: mol.name.clone(),
            comment: mol.comment.clone(),
            frame: mol.frame,
            energy: self.energy(),
            positions: self.snapshot_positions(),
            charges: charges.map_or_else(Vec::new, |c| c.charges.clone()),
            cell: mol.cell,
            ..Structure::from_topology(&mol.topology)
        })
    }

    /// Zero-based and inclusive. Read through the trajectory's own lazy reader.
    pub fn export_frames(
        &mut self,
        options: &Options,
        first: usize,
        last: usize,
        stride: usize,
    ) -> Result<String, String> {
        if first > last || last >= self.num_frames() || stride == 0 {
            return Err("Invalid frame range".into());
        }
        if !options.format.multiple() && first != last {
            return Err("This format stores one structure".into());
        }
        let template = (options.format == Format::Custom)
            .then(|| Template::parse(&options.template))
            .transpose()?;
        let mut geometry = self.export_structure()?;
        let mol = self.molecule.as_mut().unwrap();
        let charges = mol.charges.get(match self.coloring {
            Coloring::Element => 0,
            Coloring::Charge(i) => i,
        });
        let mut text = String::new();
        for index in (first..=last).step_by(stride) {
            let (frame, topology) = mol
                .trajectory
                .read_record(index)
                .map_err(|e| format!("Frame {}: {e}", index + 1))?;
            let mut infer = self.auto_rebond;
            let mut use_source_charges = false;
            if let Some(t) = topology {
                if t.bond_orders.is_some() {
                    geometry = Structure::from_topology(&t);
                    geometry.name.clone_from(&mol.name);
                    if geometry.charges.is_empty() && t.formal_charges.iter().any(|&v| v != 0) {
                        geometry.charges = t.formal_charges.iter().map(|&v| v as f32).collect();
                    }
                    use_source_charges = true;
                } else if t.elements != geometry.elements {
                    geometry.elements = t.elements;
                    // Even XYZ validates endpoints. None of the previous
                    // record's bonds belong to this set of atoms.
                    geometry.bonds.clear();
                    infer = true;
                }
            }
            if frame.positions.len() != geometry.elements.len() {
                return Err(format!(
                    "Frame {} has a different number of atoms",
                    index + 1
                ));
            }
            geometry.positions = frame.positions;
            geometry.cell = frame.cell;
            geometry.comment = frame.comment;
            geometry.frame = index;
            geometry.energy = mol
                .energies
                .as_ref()
                .and_then(|v| v.get(index))
                .copied()
                .filter(|v| v.is_finite());
            if !use_source_charges {
                geometry.charges.clear();
                if let Some(c) = charges.filter(|c| c.frame.is_none_or(|f| f == index)) {
                    geometry.charges.extend_from_slice(&c.charges);
                }
            }
            if infer && geometry.bond_orders.is_none() && options.format != Format::Xyz {
                geometry.bonds = self
                    .appearance
                    .find_bonds(&geometry.elements, &geometry.positions);
            }
            let record = match &template {
                Some(t) => t.render(&geometry, options),
                None => geometry.write(options),
            }
            .map_err(|e| format!("Frame {}: {e}", index + 1))?;
            if text.len().saturating_add(record.len()) > 256 << 20 {
                return Err("Export exceeds 256 MiB. Choose a smaller frame range.".into());
            }
            text.push_str(&record);
        }
        Ok(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn range_does_not_change_viewer_and_writes_the_right_frames() {
        let mut v = Viewer::new();
        v.open(
            "steps.xyz",
            Box::new(Cursor::new(
                b"1\nA\nH 0 0 1\n1\nB\nH 0 0 2\n1\nC\nH 0 0 3\n".as_slice(),
            )),
        );
        v.set_frame(1);
        let text = v.export_frames(&Options::default(), 0, 2, 2).unwrap();
        assert_eq!(v.frame(), 1);
        assert!(text.contains("\nA\n") && text.contains("\nC\n") && !text.contains("\nB\n"));
        let sdf = v
            .export_frames(
                &Options {
                    format: Format::Sdf,
                    ..Default::default()
                },
                0,
                2,
                1,
            )
            .unwrap();
        assert_eq!(sdf.matches("$$$$").count(), 3);
        assert!(v.export_frames(&Options::default(), 0, 3, 1).is_err());
        assert!(v.export_frames(&Options::default(), 2, 0, 1).is_err());
    }

    #[test]
    fn templates_survive_reload_and_reject_mistakes() {
        let dir = std::env::temp_dir().join(format!("molviz-template-test-{}", std::process::id()));
        let mut v = Viewer::new();
        v.use_storage(&dir);
        let saved = SavedTemplate::from_options(
            "inp",
            &Options {
                template: ORCA.into(),
                charge: -2,
                ..Default::default()
            },
        );
        v.store_template("Input", Some(saved.clone())).unwrap();
        let mut v = Viewer::new();
        v.use_storage(&dir);
        assert_eq!(v.export_templates()["Input"], saved);
        let mut bad = saved.clone();
        bad.source = "{{#bonds}}".into();
        assert!(v.store_template("Input", Some(bad)).is_err());
        assert_eq!(v.export_templates()["Input"], saved);
        v.store_template("Input", None).unwrap();
        assert!(v.export_templates().is_empty());
        assert!(filename("../file", "xyz").is_err());
        assert!(filename("file", "../sdf").is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
