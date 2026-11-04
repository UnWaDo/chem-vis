use std::collections::BTreeMap;

use crate::{Element, Topology};

/// How far, in daltons, a mass may be from a standard atomic weight to be taken for that element.
/// Wide enough for the rounded masses of data files, narrow enough not to take a united atom such
/// as CH2 (14.03) for anything but nitrogen.
const MASS_TOLERANCE: f32 = 0.3;

/// The element of each numeric atom type, as for LAMMPS, where files give types and not elements.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TypeMap(pub BTreeMap<u32, Element>);

/// What a data file says about an atom type.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TypeInfo {
    pub mass: Option<f32>,
    /// A comment after the mass, which writers such as OVITO and moltemplate fill with the element.
    pub label: Option<String>,
}

impl TypeMap {
    /// A first guess: the element a label names, or else the one of the nearest mass. Types that
    /// fit neither are left out.
    pub fn guess(types: &BTreeMap<u32, TypeInfo>) -> Self {
        let element = |info: &TypeInfo| {
            let from_label = info.label.as_deref().and_then(|label| {
                let word = label.split_whitespace().next()?;
                // Only a bare symbol: "CT" or "HW" are force-field type names, not elements.
                word.chars()
                    .all(|c| c.is_ascii_alphabetic())
                    .then(|| Element::from_symbol(word))
                    .flatten()
                    .filter(|e| e.symbol().eq_ignore_ascii_case(word))
            });
            from_label.or_else(|| Element::from_mass(info.mass?, MASS_TOLERANCE))
        };
        Self(
            types
                .iter()
                .filter_map(|(&id, info)| Some((id, element(info)?)))
                .collect(),
        )
    }

    pub fn get(&self, atom_type: u32) -> Element {
        self.0.get(&atom_type).copied().unwrap_or(Element::UNKNOWN)
    }

    /// Sets the element of every atom with a type; does nothing for a topology without types.
    pub fn apply(&self, topology: &mut Topology) {
        if topology.types.len() != topology.elements.len() {
            return;
        }
        for (element, &atom_type) in topology.elements.iter_mut().zip(&topology.types) {
            *element = self.get(atom_type);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(mass: f32, label: Option<&str>) -> TypeInfo {
        TypeInfo {
            mass: Some(mass),
            label: label.map(str::to_owned),
        }
    }

    #[test]
    fn guess_from_labels_then_masses() {
        let types = BTreeMap::from([
            (1, info(1.00794, Some("H"))),
            (2, info(1.0, None)),
            (3, info(12.0107, Some("CT"))),
            (4, info(99.0, Some("Zr"))),
            (5, info(5.0, None)),
        ]);
        let map = TypeMap::guess(&types);
        assert_eq!(map.get(1), Element(1));
        assert_eq!(map.get(2), Element(1));
        assert_eq!(map.get(3), Element(6), "a type name is not an element");
        assert_eq!(map.get(4), Element(40), "a label wins over the mass");
        assert_eq!(map.get(5), Element::UNKNOWN);
    }

    #[test]
    fn apply_sets_the_elements_of_typed_atoms() {
        let mut topology = Topology {
            elements: vec![Element::UNKNOWN; 3],
            types: vec![2, 1, 2],
            ..Default::default()
        };
        TypeMap(BTreeMap::from([(1, Element(8)), (2, Element(1))])).apply(&mut topology);
        assert_eq!(topology.elements, [Element(1), Element(8), Element(1)]);
    }
}
