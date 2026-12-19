use glam::{Quat, Vec3};
use molviz_core::Element;
use std::f32::consts::TAU;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Fragment {
    Methyl,
    Ethyl,
    Isopropyl,
    TertButyl,
    Vinyl,
    Ethynyl,
    Phenyl,
    Hydroxy,
    Methoxy,
    Amino,
    Carboxyl,
    Cyano,
    Trifluoromethyl,
    Carbonyl,
    Cyclopentadienyl,
    PentamethylCp,
    Trimethylphosphine,
    Triphenylphosphine,
    Acetonitrile,
    Ethylene,
    Ferrocenyl,
    TungstenPentacarbonyl,
}

impl Fragment {
    pub const ORGANIC: &[Self] = &[
        Self::Methyl,
        Self::Ethyl,
        Self::Isopropyl,
        Self::TertButyl,
        Self::Vinyl,
        Self::Ethynyl,
        Self::Phenyl,
        Self::Hydroxy,
        Self::Methoxy,
        Self::Amino,
        Self::Carboxyl,
        Self::Cyano,
        Self::Trifluoromethyl,
    ];
    pub const ORGANOMETALLIC: &[Self] = &[
        Self::Carbonyl,
        Self::Cyclopentadienyl,
        Self::PentamethylCp,
        Self::Trimethylphosphine,
        Self::Triphenylphosphine,
        Self::Acetonitrile,
        Self::Ethylene,
        Self::Ferrocenyl,
        Self::TungstenPentacarbonyl,
    ];
    pub fn label(self) -> &'static str {
        use Fragment::*;
        match self {
            Methyl => "Methyl",
            Ethyl => "Ethyl",
            Isopropyl => "Isopropyl",
            TertButyl => "tert-Butyl",
            Vinyl => "Vinyl",
            Ethynyl => "Ethynyl",
            Phenyl => "Phenyl",
            Hydroxy => "Hydroxy",
            Methoxy => "Methoxy",
            Amino => "Amino",
            Carboxyl => "Carboxyl",
            Cyano => "Cyano",
            Trifluoromethyl => "Trifluoromethyl",
            Carbonyl => "CO",
            Cyclopentadienyl => "Cp",
            PentamethylCp => "Cp*",
            Trimethylphosphine => "PMe3",
            Triphenylphosphine => "PPh3",
            Acetonitrile => "MeCN",
            Ethylene => "Ethylene",
            Ferrocenyl => "Ferrocenyl",
            TungstenPentacarbonyl => "W(CO)5",
        }
    }

    // Idealized building coordinates in Å. The incoming attachment points along +X.
    pub(super) fn template(self) -> Template {
        use Fragment::*;
        let mut t = Template::default();
        let x = Vec3::X;
        let y = Vec3::Y;
        let root = match self {
            Hydroxy | Methoxy => 8,
            Amino | Acetonitrile => 7,
            Trimethylphosphine | Triphenylphosphine => 15,
            TungstenPentacarbonyl => 74,
            _ => 6,
        };
        if self == Ferrocenyl {
            let iron = t.add(26, Vec3::new(1.20, 0., -1.65), None);
            for layer in 0..2 {
                let center = Vec3::new(1.20, 0., -3.30 * layer as f32);
                let mut ring = [0; 5];
                for (i, atom) in ring.iter_mut().enumerate() {
                    let (s, c) = (TAU * (i as f32 + 0.5 * layer as f32) / 5.).sin_cos();
                    let radial = Vec3::new(-c, s, 0.);
                    *atom = t.add(6, center + 1.20 * radial, Some(iron));
                    if i == 0 && layer == 0 {
                        t.anchors.push(*atom);
                    } else {
                        t.branch(*atom, 1, radial * 1.08);
                    }
                }
                for i in 0..5 {
                    t.bonds.push([ring[i] as u32, ring[(i + 1) % 5] as u32]);
                }
            }
            return t;
        }
        if matches!(self, Cyclopentadienyl | PentamethylCp) {
            for i in 0..5 {
                let (s, c) = (TAU * i as f32 / 5.).sin_cos();
                let radial = Vec3::new(0., c, s);
                let atom = t.add(6, radial * 1.20, None);
                t.anchors.push(atom);
                if self == PentamethylCp {
                    t.methyl(atom, radial, 1.50);
                } else {
                    t.branch(atom, 1, radial * 1.08);
                }
            }
            for i in 0..5 {
                t.bonds
                    .push([t.anchors[i] as u32, t.anchors[(i + 1) % 5] as u32]);
            }
            return t;
        }
        if self == Ethylene {
            for sign in [-1., 1.] {
                let atom = t.add(6, sign * y * 0.67, None);
                t.anchors.push(atom);
                for side in [-1., 1.] {
                    t.branch(
                        atom,
                        1,
                        1.08 * (0.5 * sign * y + 0.8660254 * side * Vec3::Z),
                    );
                }
            }
            t.bonds.push([0, 3]);
            return t;
        }
        if self == Phenyl {
            t.phenyl(Vec3::ZERO, x, None);
            t.anchors.push(0);
            return t;
        }
        t.add(root, Vec3::ZERO, None);
        t.anchors.push(0);
        let trig = |sign: f32| 0.5 * x + sign * 0.8660254 * y;
        match self {
            Methyl | Ethyl | Isopropyl | TertButyl | Trifluoromethyl | Trimethylphosphine
            | Triphenylphosphine => {
                let branches = match self {
                    Ethyl => 1,
                    Isopropyl => 2,
                    TertButyl | Trimethylphosphine | Triphenylphosphine => 3,
                    _ => 0,
                };
                for (i, dir) in tetrahedral(x).into_iter().enumerate() {
                    if self == Triphenylphosphine {
                        t.phenyl(dir * 1.84, dir, Some(0));
                    } else if i < branches {
                        t.methyl(0, dir, if root == 15 { 1.84 } else { 1.53 });
                    } else if self == Trifluoromethyl {
                        t.branch(0, 9, dir * 1.34);
                    } else {
                        t.branch(0, 1, dir * 1.09);
                    }
                }
            }
            Hydroxy | Methoxy | Amino => {
                let d = tetrahedral(x);
                if self == Methoxy {
                    t.methyl(0, d[0], 1.43);
                } else if self == Amino {
                    for dir in &d[..2] {
                        t.branch(0, 1, *dir * 1.01);
                    }
                } else {
                    t.branch(0, 1, d[0] * 0.97);
                }
            }
            Carboxyl => {
                t.branch(0, 8, trig(-1.) * 1.22);
                let oxygen = t.branch(0, 8, trig(1.) * 1.33);
                t.branch(oxygen, 1, x * 0.97);
            }
            Cyano | Carbonyl => {
                t.branch(
                    0,
                    if self == Cyano { 7 } else { 8 },
                    x * if self == Cyano { 1.16 } else { 1.15 },
                );
            }
            Acetonitrile => {
                let c = t.branch(0, 6, x * 1.16);
                t.methyl(c, x, 1.46);
            }
            Ethynyl => {
                let c = t.branch(0, 6, x * 1.20);
                t.branch(c, 1, x * 1.06);
            }
            Vinyl => {
                let c = t.branch(0, 6, trig(1.) * 1.34);
                t.branch(0, 1, trig(-1.) * 1.08);
                t.branch(c, 1, x * 1.08);
                t.branch(c, 1, -trig(-1.) * 1.08);
            }
            TungstenPentacarbonyl => {
                for axis in [x, y, -y, Vec3::Z, -Vec3::Z] {
                    let carbon = t.branch(0, 6, axis * 2.04);
                    t.branch(carbon, 8, axis * 1.15);
                }
            }
            Phenyl | Cyclopentadienyl | PentamethylCp | Ethylene | Ferrocenyl => unreachable!(),
        }
        t
    }
}

#[derive(Default)]
pub(super) struct Template {
    pub atoms: Vec<(Element, Vec3)>,
    pub bonds: Vec<[u32; 2]>,
    pub anchors: Vec<usize>,
    pub properties: Option<molviz_core::Topology>,
}

fn tetrahedral(axis: Vec3) -> [Vec3; 3] {
    let rotation = Quat::from_rotation_arc(Vec3::X, axis);
    std::array::from_fn(|i| {
        let (s, c) = (TAU * i as f32 / 3.).sin_cos();
        rotation * Vec3::new(1., 8f32.sqrt() * c, 8f32.sqrt() * s) / 3.
    })
}
impl Template {
    fn add(&mut self, z: u8, p: Vec3, parent: Option<usize>) -> usize {
        let i = self.atoms.len();
        self.atoms.push((Element(z), p));
        if let Some(j) = parent {
            self.bonds.push([j as u32, i as u32]);
        }
        i
    }
    fn branch(&mut self, parent: usize, z: u8, offset: Vec3) -> usize {
        self.add(z, self.atoms[parent].1 + offset, Some(parent))
    }
    fn methyl(&mut self, parent: usize, axis: Vec3, length: f32) {
        let c = self.branch(parent, 6, axis * length);
        for d in tetrahedral(axis) {
            self.branch(c, 1, d * 1.09);
        }
    }
    fn phenyl(&mut self, first: Vec3, axis: Vec3, parent: Option<usize>) {
        let center = first + axis * 1.40;
        let side = Quat::from_rotation_arc(Vec3::X, axis) * Vec3::Y;
        let mut ring = [0; 6];
        for (i, atom) in ring.iter_mut().enumerate() {
            let (s, c) = (TAU * i as f32 / 6.).sin_cos();
            let radial = side * s - axis * c;
            *atom = self.add(
                6,
                center + radial * 1.40,
                if i == 0 { parent } else { None },
            );
            if i > 0 {
                self.branch(*atom, 1, radial * 1.08);
            }
        }
        for i in 0..6 {
            self.bonds.push([ring[i] as u32, ring[(i + 1) % 6] as u32]);
        }
    }
}
