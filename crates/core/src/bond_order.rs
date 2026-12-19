//! Bond orders guessed from lengths, as viewers that draw double bonds do for files without them.

use crate::Element;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BondOrder {
    #[default]
    Single,
    /// Tripos amide. A single bond in formats without an amide code.
    Amide,
    Double,
    Triple,
    /// In a six-membered ring of bonds between single and double, as in benzene and pyridine.
    Aromatic,
}

impl BondOrder {
    /// Tripos codes keep aromatic and amide bonds distinct from single ones.
    pub fn tripos_code(self) -> &'static str {
        match self {
            Self::Single => "1",
            Self::Double => "2",
            Self::Triple => "3",
            Self::Aromatic => "ar",
            Self::Amide => "am",
        }
    }
}

/// Typical lengths of single, double and triple bonds between two elements, in angstroms; no
/// triple bond where the third is `None`.
fn lengths(a: Element, b: Element) -> Option<(f32, f32, Option<f32>)> {
    let (a, b) = if a.0 <= b.0 { (a.0, b.0) } else { (b.0, a.0) };
    Some(match (a, b) {
        (6, 6) => (1.54, 1.34, Some(1.20)),
        (6, 7) => (1.47, 1.28, Some(1.16)),
        (6, 8) => (1.43, 1.21, Some(1.13)),
        (6, 15) => (1.85, 1.67, None),
        (6, 16) => (1.82, 1.60, None),
        (7, 7) => (1.45, 1.25, Some(1.10)),
        (7, 8) => (1.40, 1.21, None),
        (8, 8) => (1.48, 1.21, None),
        (8, 15) => (1.60, 1.48, None),
        (8, 16) => (1.58, 1.43, None),
        (7, 16) => (1.68, 1.54, None),
        _ => return None,
    })
}

/// Bonds an element makes at most, counting a double bond as two.
fn valence(element: Element) -> u8 {
    match element.0 {
        6 => 4,
        // Four for the nitrogen of nitro groups and N-oxides, drawn with one double bond.
        7 => 4,
        8 => 2,
        15 => 5,
        16 => 6,
        _ => 1,
    }
}

/// An order for each bond, from its length, the elements and how many neighbours the atoms have.
/// Bonds to hydrogen and metals are single. An atom never gets more bonds than its valence.
pub fn bond_orders(
    elements: &[Element],
    positions: &[[f32; 3]],
    bonds: &[[u32; 2]],
) -> Vec<BondOrder> {
    let atoms = elements.len();
    let mut neighbors = vec![Vec::new(); atoms];
    for (index, &[a, b]) in bonds.iter().enumerate() {
        neighbors[a as usize].push((b as usize, index));
        neighbors[b as usize].push((a as usize, index));
    }
    let degree = |atom: usize| neighbors[atom].len() as u8;
    let distance = |[a, b]: [u32; 2]| {
        let (p, q) = (positions[a as usize], positions[b as usize]);
        ((p[0] - q[0]).powi(2) + (p[1] - q[1]).powi(2) + (p[2] - q[2]).powi(2)).sqrt()
    };

    // What the length alone suggests, and how sure it is: how far below the single bond.
    let mut wanted: Vec<(usize, u8, f32)> = Vec::new();
    for (index, &bond) in bonds.iter().enumerate() {
        let [a, b] = bond.map(|i| i as usize);
        let Some((single, double, triple)) = lengths(elements[a], elements[b]) else {
            continue;
        };
        let d = distance(bond);
        let extra = match triple {
            Some(triple) if d < (double + triple) / 2.0 => 2,
            _ if d < (single + double) / 2.0 => 1,
            _ => 0,
        };
        if extra > 0 {
            wanted.push((index, extra, single - d));
        }
    }

    // Six-membered rings of sp2 carbon and nitrogen with every bond shorter than single.
    let mut orders = vec![BondOrder::Single; bonds.len()];
    let shortened = |index: usize| {
        let [a, b] = bonds[index].map(|i| i as usize);
        let Some((single, double, _)) = lengths(elements[a], elements[b]) else {
            return false;
        };
        let ring_atom = |i: usize| matches!(elements[i].0, 6 | 7) && degree(i) <= 3;
        let d = distance(bonds[index]);
        ring_atom(a) && ring_atom(b) && d < single - 0.25 * (single - double)
    };
    for index in 0..bonds.len() {
        if orders[index] == BondOrder::Aromatic || !shortened(index) {
            continue;
        }
        if let Some(ring) = six_ring(&neighbors, bonds, index)
            && ring.iter().all(|&bond| shortened(bond))
        {
            for bond in ring {
                orders[bond] = BondOrder::Aromatic;
            }
        }
    }

    // Each atom has bonds to spare beyond one a neighbour; an aromatic bond takes half of one.
    let mut spare: Vec<f32> = (0..atoms)
        .map(|i| f32::from(valence(elements[i]).saturating_sub(degree(i))))
        .collect();
    for (index, order) in orders.iter().enumerate() {
        if *order == BondOrder::Aromatic {
            for atom in bonds[index] {
                spare[atom as usize] -= 0.5;
            }
        }
    }
    // The clearest cases first, so that they get the spare bonds.
    wanted.sort_by(|x, y| y.2.total_cmp(&x.2));
    for (index, extra, _) in wanted {
        if orders[index] == BondOrder::Aromatic {
            continue;
        }
        let [a, b] = bonds[index].map(|i| i as usize);
        let fits = (1..=extra)
            .rev()
            .find(|&e| spare[a] >= f32::from(e) - 0.01 && spare[b] >= f32::from(e) - 0.01);
        if let Some(extra) = fits {
            spare[a] -= f32::from(extra);
            spare[b] -= f32::from(extra);
            orders[index] = if extra == 2 {
                BondOrder::Triple
            } else {
                BondOrder::Double
            };
        }
    }
    orders
}

/// The bonds of a six-membered ring through bond `start`, if there is one.
fn six_ring(
    neighbors: &[Vec<(usize, usize)>],
    bonds: &[[u32; 2]],
    start: usize,
) -> Option<Vec<usize>> {
    let [a, b] = bonds[start].map(|i| i as usize);
    // Paths of five bonds from b back to a that do not use the starting bond or revisit atoms.
    let mut path_atoms = vec![b];
    let mut path_bonds = vec![start];
    fn walk(
        neighbors: &[Vec<(usize, usize)>],
        target: usize,
        atoms: &mut Vec<usize>,
        bonds: &mut Vec<usize>,
    ) -> bool {
        let here = *atoms.last().expect("never empty");
        if bonds.len() == 6 {
            return here == target;
        }
        for &(next, bond) in &neighbors[here] {
            let closing = next == target && bonds.len() == 5;
            if bonds.contains(&bond) || (atoms.contains(&next) && !closing) {
                continue;
            }
            if next == target && !closing {
                continue;
            }
            atoms.push(next);
            bonds.push(bond);
            if walk(neighbors, target, atoms, bonds) {
                return true;
            }
            atoms.pop();
            bonds.pop();
        }
        false
    }
    walk(neighbors, a, &mut path_atoms, &mut path_bonds).then_some(path_bonds)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect_bonds;

    fn orders(atoms: &[(u8, [f32; 3])]) -> Vec<([u32; 2], BondOrder)> {
        let elements: Vec<Element> = atoms.iter().map(|a| Element(a.0)).collect();
        let positions: Vec<[f32; 3]> = atoms.iter().map(|a| a.1).collect();
        let bonds = detect_bonds(&elements, &positions);
        let orders = bond_orders(&elements, &positions, &bonds);
        bonds.into_iter().zip(orders).collect()
    }

    fn order_of(found: &[([u32; 2], BondOrder)], bond: [u32; 2]) -> BondOrder {
        found.iter().find(|f| f.0 == bond).expect("bonded").1
    }

    #[test]
    fn ethylene_acetylene_and_ethane() {
        let ethylene = orders(&[
            (6, [0.0, 0.0, 0.0]),
            (6, [1.33, 0.0, 0.0]),
            (1, [-0.57, 0.93, 0.0]),
            (1, [-0.57, -0.93, 0.0]),
            (1, [1.90, 0.93, 0.0]),
            (1, [1.90, -0.93, 0.0]),
        ]);
        assert_eq!(order_of(&ethylene, [0, 1]), BondOrder::Double);
        assert_eq!(order_of(&ethylene, [0, 2]), BondOrder::Single);
        let acetylene = orders(&[
            (6, [0.0, 0.0, 0.0]),
            (6, [1.20, 0.0, 0.0]),
            (1, [-1.06, 0.0, 0.0]),
            (1, [2.26, 0.0, 0.0]),
        ]);
        assert_eq!(order_of(&acetylene, [0, 1]), BondOrder::Triple);
        let ethane = orders(&[
            (6, [0.0, 0.0, 0.0]),
            (6, [1.53, 0.0, 0.0]),
            (1, [-0.36, 1.03, 0.0]),
            (1, [-0.36, -0.51, 0.89]),
            (1, [-0.36, -0.51, -0.89]),
            (1, [1.89, 1.03, 0.0]),
            (1, [1.89, -0.51, 0.89]),
            (1, [1.89, -0.51, -0.89]),
        ]);
        assert!(ethane.iter().all(|b| b.1 == BondOrder::Single));
    }

    #[test]
    fn carbon_dioxide_has_two_double_bonds() {
        let co2 = orders(&[
            (6, [0.0, 0.0, 0.0]),
            (8, [1.16, 0.0, 0.0]),
            (8, [-1.16, 0.0, 0.0]),
        ]);
        assert!(co2.iter().all(|b| b.1 == BondOrder::Double), "{co2:?}");
    }

    #[test]
    fn benzene_is_aromatic() {
        let mut atoms = Vec::new();
        for k in 0..6 {
            let angle = std::f32::consts::FRAC_PI_3 * k as f32;
            let (s, c) = angle.sin_cos();
            atoms.push((6, [1.39 * c, 1.39 * s, 0.0]));
            atoms.push((1, [2.47 * c, 2.47 * s, 0.0]));
        }
        let found = orders(&atoms);
        let ring: Vec<_> = found
            .iter()
            .filter(|(bond, _)| bond.iter().all(|&i| i % 2 == 0))
            .collect();
        assert_eq!(ring.len(), 6);
        assert!(ring.iter().all(|b| b.1 == BondOrder::Aromatic), "{ring:?}");
        assert!(
            found
                .iter()
                .filter(|b| b.1 != BondOrder::Aromatic)
                .all(|b| b.1 == BondOrder::Single)
        );
    }

    #[test]
    fn a_carboxylate_gets_one_double_bond() {
        // Both C-O bonds 1.25 Å: carbon has room for one more.
        let found = orders(&[
            (6, [0.0, 0.0, 0.0]),
            (8, [1.08, 0.63, 0.0]),
            (8, [-1.08, 0.63, 0.0]),
            (6, [0.0, -1.52, 0.0]),
        ]);
        let doubles = found.iter().filter(|b| b.1 == BondOrder::Double).count();
        assert_eq!(doubles, 1, "{found:?}");
    }
}
