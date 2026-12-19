//! User fragments and complete, hydrogenated starting structures for Build.
use super::{fragments::Template, *};
use glam::Quat;
use molviz_core::BondOrder;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::sync::OnceLock;

type Library = BTreeMap<String, BTreeMap<String, SavedFragment>>;

pub fn molecule_library() -> &'static Library {
    static LIBRARY: OnceLock<Library> = OnceLock::new();
    LIBRARY.get_or_init(|| {
        toml::from_str(include_str!("../../assets/molecules.toml"))
            .expect("checked molecule library")
    })
}

/// Atom and bond indices are local to the fragment and zero-based.
/// The default anchor can be changed without modifying a library entry.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedFragment {
    elements: Vec<u8>,
    positions: Vec<[f32; 3]>,
    bonds: Vec<[u32; 3]>,
    anchor: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    formal_charges: Vec<i32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    charges: Vec<f32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    names: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    sybyl_types: Vec<String>,
}

fn order_code(order: BondOrder) -> u32 {
    match order {
        BondOrder::Single => 1,
        BondOrder::Double => 2,
        BondOrder::Triple => 3,
        BondOrder::Aromatic => 4,
        BondOrder::Amide => 5,
    }
}

fn bond_order(code: u32) -> BondOrder {
    match code {
        2 => BondOrder::Double,
        3 => BondOrder::Triple,
        4 => BondOrder::Aromatic,
        5 => BondOrder::Amide,
        _ => BondOrder::Single,
    }
}

impl SavedFragment {
    pub fn anchor(&self) -> usize {
        self.anchor
    }
    pub fn atom_count(&self) -> usize {
        self.elements.len()
    }
    pub fn element(&self, index: usize) -> Element {
        Element(self.elements[index])
    }
    pub fn bond_count(&self) -> usize {
        self.bonds.len()
    }
    pub fn positions(&self) -> &[[f32; 3]] {
        &self.positions
    }
    pub fn bonds(&self) -> impl Iterator<Item = [usize; 2]> + '_ {
        self.bonds.iter().map(|&[a, b, _]| [a as usize, b as usize])
    }

    fn validate(&self) -> Result<(), String> {
        let n = self.atom_count();
        if self.anchor >= n
            || self.positions.len() != n
            || self.elements.iter().any(|&z| z > 118)
            || !self.positions.iter().flatten().all(|v| v.is_finite())
            || !self.charges.iter().all(|q| q.is_finite())
            || [
                self.formal_charges.len(),
                self.charges.len(),
                self.names.len(),
                self.sybyl_types.len(),
            ]
            .iter()
            .any(|&len| len != 0 && len != n)
        {
            return Err("Invalid atoms or attachment atom in fragment".into());
        }
        let mut pairs = BTreeSet::new();
        for &[a, b, kind] in &self.bonds {
            if a == b
                || a as usize >= n
                || b as usize >= n
                || !(1..=5).contains(&kind)
                || !pairs.insert([a.min(b), a.max(b)])
            {
                return Err("Invalid connectivity in fragment".into());
            }
        }
        Ok(())
    }

    pub(super) fn template(&self, attach: Option<usize>) -> Option<Template> {
        if attach.is_some_and(|i| i >= self.atom_count()) {
            return None;
        }
        let mut g = Geometry {
            positions: self.positions.clone(),
            groups: vec![0; self.atom_count()],
            topology: Topology {
                elements: self.elements.iter().copied().map(Element).collect(),
                bonds: self.bonds.iter().map(|&[a, b, _]| [a, b]).collect(),
                bond_orders: Some(self.bonds.iter().map(|b| bond_order(b[2])).collect()),
                charges: self.charges.clone(),
                formal_charges: self.formal_charges.clone(),
                names: self.names.clone(),
                sybyl_types: self.sybyl_types.clone(),
                ..Default::default()
            },
            ..Default::default()
        };
        let mut anchors = Vec::new();
        let (origin, rotation) = if let Some(i) = attach {
            let at = Vec3::from(g.positions[i]);
            let neighbors: Vec<_> = g.neighbors(i).collect();
            let (origin, direction) = if self.element(i) == Element(1) && neighbors.len() == 1 {
                // A selected terminal hydrogen defines both the leaving group and direction.
                let partner = neighbors[0];
                let p = Vec3::from(g.positions[partner]);
                g.selection.push(i);
                g.remove_selected();
                anchors.push(if partner > i { partner - 1 } else { partner });
                (p, p - at)
            } else {
                anchors.push(i);
                let inward = neighbors
                    .iter()
                    .map(|&j| (Vec3::from(g.positions[j]) - at).normalize_or_zero())
                    .sum::<Vec3>();
                (at, inward)
            };
            let rotation =
                Quat::from_rotation_arc(direction.try_normalize().unwrap_or(Vec3::X), Vec3::X);
            (origin, rotation)
        } else {
            let center = g.positions.iter().copied().map(Vec3::from).sum::<Vec3>()
                / g.positions.len() as f32;
            (center, Quat::IDENTITY)
        };
        let atoms = g
            .topology
            .elements
            .iter()
            .copied()
            .zip(&g.positions)
            .map(|(e, &p)| (e, rotation * (Vec3::from(p) - origin)))
            .collect();
        Some(Template {
            atoms,
            bonds: std::mem::take(&mut g.topology.bonds),
            anchors,
            properties: Some(g.topology),
        })
    }
}

impl StructureEditor {
    /// Capture the chosen atoms in source order. The incoming anchor is an index in the draft.
    pub fn capture_fragment(
        &self,
        selection_only: bool,
        anchor: usize,
    ) -> Result<SavedFragment, String> {
        let mut keep = vec![!selection_only; self.geometry.positions.len()];
        for &i in self.selection() {
            keep[i] = true;
        }
        if !keep.get(anchor).copied().unwrap_or(false) {
            return Err("Choose an attachment atom belonging to the fragment".into());
        }
        let local = keep[..anchor].iter().filter(|&&b| b).count();
        let subset = self.geometry.subset(&keep);
        let t = subset.topology;
        let orders = t
            .bond_orders
            .unwrap_or_else(|| bond_orders(&t.elements, &subset.positions, &t.bonds));
        let fragment = SavedFragment {
            anchor: local,
            elements: t.elements.iter().map(|e| e.0).collect(),
            positions: subset.positions,
            bonds: t
                .bonds
                .into_iter()
                .zip(orders)
                .map(|([a, b], order)| [a, b, order_code(order)])
                .collect(),
            charges: t.charges,
            formal_charges: t.formal_charges,
            names: t.names,
            sybyl_types: t.sybyl_types,
        };
        fragment.validate()?;
        Ok(fragment)
    }
}

impl Viewer {
    pub fn fragment_names(&self) -> impl Iterator<Item = &str> {
        self.settings.fragments.keys().map(String::as_str)
    }

    pub fn saved_fragment(&self, name: &str) -> Result<SavedFragment, String> {
        let data = self
            .settings
            .fragments
            .get(name)
            .ok_or("Fragment not found")?;
        let fragment: SavedFragment = toml::from_str(data).map_err(|e| e.to_string())?;
        fragment.validate()?;
        Ok(fragment)
    }

    pub fn store_fragment(
        &mut self,
        name: &str,
        data: Option<&SavedFragment>,
    ) -> Result<(), String> {
        let name = name.trim();
        if name.is_empty() || name.chars().count() > 64 || name.chars().any(char::is_control) {
            return Err("Enter a fragment name of 1–64 characters".into());
        }
        let mut settings = self.settings.clone();
        if let Some(fragment) = data {
            fragment.validate()?;
            settings.fragments.insert(
                name.into(),
                toml::to_string(fragment).map_err(|e| e.to_string())?,
            );
        } else {
            settings.fragments.remove(name);
        }
        self.commit_settings(settings)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_molecules_are_whole_and_insert_with_their_own_bonds() {
        let mut count = 0;
        for group in molecule_library().values() {
            for (name, f) in group {
                f.validate().unwrap_or_else(|e| panic!("{name}: {e}"));
                assert!(
                    f.atom_count() > 1 && f.bond_count() >= f.atom_count() - 1,
                    "{name}"
                );
                let mut e = StructureEditor::new(None);
                assert!(e.insert_saved_fragment(f, Vec3::ZERO, None, None));
                let s = e.export_structure();
                s.validate().unwrap();
                assert_eq!(s.elements.len(), f.atom_count());
                assert_eq!(s.bonds.len(), f.bond_count());
                assert_eq!(s.bond_orders.unwrap().len(), f.bond_count());
                for [i, j] in f.bonds() {
                    let length = e.position(i).distance(e.position(j));
                    assert!((0.55..2.6).contains(&length), "{name} {length}");
                }
                count += 1;
            }
        }
        assert_eq!(count, 62);
        let norbornane = &molecule_library()["Bicyclic"]["Norbornane"];
        assert_eq!(norbornane.atom_count(), 19);
        assert_eq!(norbornane.bond_count(), 20);
    }

    #[test]
    fn selection_is_remapped_persists_and_can_be_reused_then_deleted() {
        let dir = std::env::temp_dir().join(format!("molviz-fragments-{}", std::process::id()));
        let mut viewer = Viewer::new();
        viewer.use_storage(&dir);
        let mut e = StructureEditor::new(None);
        e.add(Element(1), Vec3::X);
        e.add(Element(8), Vec3::ZERO);
        e.add(Element(1), Vec3::Y);
        e.toggle_atom(1, false);
        let subset = e.capture_fragment(true, 2).unwrap();
        assert_eq!(subset.elements, [8, 1]);
        assert_eq!(subset.bonds, [[0, 1, 1]]);
        assert_eq!(subset.anchor(), 1);
        assert!(e.capture_fragment(true, 0).is_err());
        assert_eq!(e.capture_fragment(false, 0).unwrap().atom_count(), 3);
        viewer.store_fragment("Группа OH", Some(&subset)).unwrap();
        let mut other = Viewer::new();
        other.use_storage(&dir);
        let saved = other.saved_fragment("Группа OH").unwrap();
        assert_eq!(saved, subset);
        assert!(e.insert_saved_fragment(&saved, Vec3::X * 5., None, None));
        let s = e.export_structure();
        assert_eq!(s.bonds, [[0, 1], [1, 2], [3, 4]]);
        assert_eq!(e.selection(), [3, 4]);
        e.undo();
        assert!(e.insert_saved_fragment(&saved, Vec3::X, Some(0), Some(0)));
        let s = e.export_structure();
        assert_eq!(s.elements, [Element(8), Element(1), Element(8), Element(1)]);
        assert_eq!(s.bonds, [[0, 1], [2, 3], [0, 2]]);
        e.undo();
        assert_eq!(e.atom_count(), 3);
        other.store_fragment("Группа OH", None).unwrap();
        viewer.use_storage(&dir);
        assert_eq!(viewer.fragment_names().count(), 0);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn attachment_replaces_hydrogens_on_both_sides_and_matches_preview() {
        let f = &molecule_library()["Small molecules"]["Methane"];
        let mut e = StructureEditor::new(None);
        assert!(e.insert_saved_fragment(f, Vec3::ZERO, None, None));
        assert!(!e.insert_saved_fragment(f, Vec3::ZERO, Some(0), None));
        assert!(!e.insert_saved_fragment(f, Vec3::ZERO, None, Some(0)));
        let atom = Some(f.anchor());
        let preview = e.saved_fragment_preview(f, Vec3::ZERO, atom, atom).unwrap();
        assert!(e.insert_saved_fragment(f, Vec3::ZERO, atom, atom));
        assert_eq!(e.atom_count(), 8);
        assert_eq!(e.export_structure().bonds.len(), 7);
        for (&(_, p), &i) in preview.atoms().iter().zip(e.selection()) {
            assert_eq!(p, e.position(i));
        }
        assert!((e.position(0).distance(e.position(4)) - 1.52).abs() < 1e-5);
    }
}
