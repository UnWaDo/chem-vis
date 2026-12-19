//! Text exporters for one untransformed molecular geometry. The caller chooses
//! frames, filenames and storage. Templates can only format data, never run code.
mod template;
use molviz_core::{BondOrder, Cell, Element, Topology, bond_orders};
use std::fmt::Write;
pub use template::{EXAMPLE, GAUSSIAN, ORCA, Template};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Format {
    #[default]
    Xyz,
    Mol,
    Sdf,
    Mol2,
    Pdb,
    Orca,
    Gaussian,
    Custom,
}

impl Format {
    pub const ALL: [Self; 8] = [
        Self::Xyz,
        Self::Mol,
        Self::Sdf,
        Self::Mol2,
        Self::Pdb,
        Self::Orca,
        Self::Gaussian,
        Self::Custom,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Self::Xyz => "XYZ",
            Self::Mol => "MOL",
            Self::Sdf => "SDF",
            Self::Mol2 => "MOL2",
            Self::Pdb => "PDB",
            Self::Orca => "ORCA input",
            Self::Gaussian => "Gaussian input",
            Self::Custom => "Custom template",
        }
    }
    pub fn extension(self) -> &'static str {
        match self {
            Self::Xyz => "xyz",
            Self::Mol => "mol",
            Self::Sdf => "sdf",
            Self::Mol2 => "mol2",
            Self::Pdb => "pdb",
            Self::Orca => "inp",
            Self::Gaussian => "gjf",
            Self::Custom => "txt",
        }
    }
    pub fn multiple(self) -> bool {
        matches!(self, Self::Xyz | Self::Sdf | Self::Mol2 | Self::Custom)
    }
}

/// A snapshot of molecular data. Coordinates and cell vectors are in Å.
/// Coordinates include a held vibration phase when requested by the viewer.
#[derive(Clone, Debug, Default)]
pub struct Structure {
    pub name: String,
    pub comment: String,
    pub frame: usize,
    pub energy: Option<f64>,
    pub elements: Vec<Element>,
    pub positions: Vec<[f32; 3]>,
    pub bonds: Vec<[u32; 2]>,
    pub bond_orders: Option<Vec<BondOrder>>,
    pub formal_charges: Vec<i32>,
    pub sybyl_types: Vec<String>,
    pub names: Vec<String>,
    pub charges: Vec<f32>,
    pub atom_ids: Vec<i64>,
    pub types: Vec<u32>,
    pub cell: Option<Cell>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Options {
    pub format: Format,
    pub precision: usize,
    pub charge: i32,
    pub multiplicity: u32,
    pub infer_orders: bool,
    pub bohr: bool,
    pub template: String,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            format: Format::Xyz,
            precision: 8,
            charge: 0,
            multiplicity: 1,
            infer_orders: true,
            bohr: false,
            template: EXAMPLE.into(),
        }
    }
}

impl Options {
    pub fn validate(&self) -> Result<(), String> {
        if self.precision > 12 || self.multiplicity == 0 {
            return Err("Use 0–12 decimal places and positive multiplicity".into());
        }
        Ok(())
    }
}

impl Structure {
    pub fn from_topology(t: &Topology) -> Self {
        Self {
            elements: t.elements.clone(),
            bonds: t.bonds.clone(),
            bond_orders: t.bond_orders.clone(),
            formal_charges: t.formal_charges.clone(),
            sybyl_types: t.sybyl_types.clone(),
            names: t.names.clone(),
            charges: t.charges.clone(),
            atom_ids: t.atom_ids.clone(),
            types: t.types.clone(),
            ..Default::default()
        }
    }

    pub fn validate(&self) -> Result<(), String> {
        let n = self.elements.len();
        if n == 0 {
            return Err("The structure has no atoms".into());
        }
        if n != self.positions.len() || !self.positions.iter().flatten().all(|v| v.is_finite()) {
            return Err("Missing or invalid atomic coordinates".into());
        }
        if self
            .bonds
            .iter()
            .any(|&[a, b]| a == b || a as usize >= n || b as usize >= n)
        {
            return Err("Invalid bond endpoint".into());
        }
        if self
            .bond_orders
            .as_ref()
            .is_some_and(|o| o.len() != self.bonds.len())
            || (!self.formal_charges.is_empty() && self.formal_charges.len() != n)
        {
            return Err("Incomplete bond orders or formal charges".into());
        }
        Ok(())
    }

    pub fn write(&self, options: &Options) -> Result<String, String> {
        let source = match options.format {
            Format::Orca => Some(ORCA),
            Format::Gaussian => Some(GAUSSIAN),
            Format::Custom => Some(options.template.as_str()),
            _ => None,
        };
        if let Some(source) = source {
            return Template::parse(source)?.render(self, options);
        }
        self.validate()?;
        options.validate()?;
        let mut text = String::new();
        let name = self.name.replace(['\r', '\n'], " ");
        let title = if self.comment.trim().is_empty() {
            name.clone()
        } else {
            self.comment.replace(['\r', '\n'], " ")
        };
        match options.format {
            Format::Xyz => {
                writeln!(text, "{}\n{title}", self.elements.len()).unwrap();
                let d = options.precision;
                for (e, [x, y, z]) in self.elements.iter().zip(&self.positions) {
                    writeln!(text, "{} {x:.d$} {y:.d$} {z:.d$}", e.symbol()).unwrap();
                }
            }
            Format::Mol | Format::Sdf => {
                self.write_mol(&mut text, &title, &self.orders(options.infer_orders));
                if options.format == Format::Sdf {
                    writeln!(text, ">  <Frame>\n{}\n", self.frame + 1).unwrap();
                    if let Some(energy) = self.energy.filter(|e| e.is_finite()) {
                        writeln!(text, ">  <Energy_Eh>\n{energy}\n").unwrap();
                    }
                    text.push_str("$$$$\n");
                }
            }
            Format::Mol2 => self.write_mol2(
                &mut text,
                &title,
                &self.orders(options.infer_orders),
                options.precision,
            ),
            Format::Pdb => self.write_pdb(&mut text)?,
            Format::Orca | Format::Gaussian | Format::Custom => unreachable!(),
        }
        Ok(text)
    }

    fn orders(&self, infer: bool) -> Vec<BondOrder> {
        if let Some(orders) = &self.bond_orders {
            orders.clone()
        } else if infer {
            bond_orders(&self.elements, &self.positions, &self.bonds)
        } else {
            vec![BondOrder::Single; self.bonds.len()]
        }
    }

    fn write_mol(&self, text: &mut String, name: &str, orders: &[BondOrder]) {
        let n = self.elements.len();
        let m = self.bonds.len();
        let title: String = name.chars().take(80).collect();
        writeln!(text, "{title}\n  Molviz            3D\n").unwrap();
        let v3000 = n > 999
            || m > 999
            || self
                .positions
                .iter()
                .flatten()
                .any(|x| format!("{x:.4}").len() > 10);
        if v3000 {
            writeln!(text, "  0  0  0     0  0            999 V3000\nM  V30 BEGIN CTAB\nM  V30 COUNTS {n} {m} 0 0 0\nM  V30 BEGIN ATOM").unwrap();
            for (i, (e, [x, y, z])) in self.elements.iter().zip(&self.positions).enumerate() {
                write!(text, "M  V30 {} {} {x} {y} {z} 0", i + 1, e.symbol()).unwrap();
                if let Some(&q) = self.formal_charges.get(i)
                    && q != 0
                {
                    write!(text, " CHG={q}").unwrap();
                }
                text.push('\n');
            }
            text.push_str("M  V30 END ATOM\n");
            if m > 0 {
                text.push_str("M  V30 BEGIN BOND\n");
                for (i, (&[a, b], &order)) in self.bonds.iter().zip(orders).enumerate() {
                    writeln!(
                        text,
                        "M  V30 {} {} {} {}",
                        i + 1,
                        mdl_order(order),
                        a + 1,
                        b + 1
                    )
                    .unwrap();
                }
                text.push_str("M  V30 END BOND\n");
            }
            text.push_str("M  V30 END CTAB\n");
        } else {
            writeln!(text, "{n:3}{m:3}  0  0  0  0            999 V2000").unwrap();
            for (e, [x, y, z]) in self.elements.iter().zip(&self.positions) {
                writeln!(
                    text,
                    "{x:10.4}{y:10.4}{z:10.4} {:<3} 0  0  0  0  0  0  0  0  0  0  0  0",
                    e.symbol()
                )
                .unwrap();
            }
            for (&[a, b], &order) in self.bonds.iter().zip(orders) {
                writeln!(
                    text,
                    "{:3}{:3}{:3}  0  0  0  0",
                    a + 1,
                    b + 1,
                    mdl_order(order)
                )
                .unwrap();
            }
            let charged: Vec<_> = self
                .formal_charges
                .iter()
                .enumerate()
                .filter(|&(_, &q)| q != 0)
                .collect();
            for chunk in charged.chunks(8) {
                write!(text, "M  CHG{:3}", chunk.len()).unwrap();
                for &(i, q) in chunk {
                    write!(text, "{:4}{q:4}", i + 1).unwrap();
                }
                text.push('\n');
            }
        }
        text.push_str("M  END\n");
    }

    fn write_mol2(&self, text: &mut String, title: &str, orders: &[BondOrder], d: usize) {
        let n = self.elements.len();
        let charged = self.charges.len() == n && self.charges.iter().all(|q| q.is_finite());
        let scheme = if charged {
            "USER_CHARGES"
        } else {
            "NO_CHARGES"
        };
        writeln!(
            text,
            "@<TRIPOS>MOLECULE\n{title}\n{n} {} 1 0 0\nSMALL\n{scheme}\n\n@<TRIPOS>ATOM",
            self.bonds.len()
        )
        .unwrap();
        let mut multiple = vec![BondOrder::Single; n];
        let mut degree = vec![0; n];
        for (&bond, &order) in self.bonds.iter().zip(orders) {
            for i in bond.map(|i| i as usize) {
                degree[i] += 1;
                if order != BondOrder::Single
                    && (order != BondOrder::Amide || self.elements[i] == Element(7))
                {
                    multiple[i] = order;
                }
            }
        }
        for (i, (&e, [x, y, z])) in self.elements.iter().zip(&self.positions).enumerate() {
            let symbol = e.symbol();
            let id = i + 1;
            let atom = self
                .names
                .get(i)
                .filter(|s| is_field(s))
                .cloned()
                .unwrap_or_else(|| format!("{symbol}{id}"));
            let atom_type = self
                .sybyl_types
                .get(i)
                .filter(|s| is_field(s))
                .map(String::as_str)
                .unwrap_or_else(|| match (e.0, multiple[i]) {
                    (6, BondOrder::Aromatic) => "C.ar",
                    (6, BondOrder::Triple) => "C.1",
                    (6, BondOrder::Double) => "C.2",
                    (6, _) => "C.3",
                    (7, BondOrder::Aromatic) => "N.ar",
                    (7, BondOrder::Amide) => "N.am",
                    (7, BondOrder::Triple) => "N.1",
                    (7, BondOrder::Double) => "N.2",
                    (7, _) if degree[i] == 4 => "N.4",
                    (7, _) => "N.3",
                    (8, BondOrder::Double) => "O.2",
                    (8, _) => "O.3",
                    (15, _) => "P.3",
                    (16, BondOrder::Double) => "S.2",
                    (16, _) => "S.3",
                    (0, _) => "Du",
                    _ => symbol,
                });
            write!(
                text,
                "{id} {atom} {x:.d$} {y:.d$} {z:.d$} {atom_type} 1 MOL"
            )
            .unwrap();
            if charged {
                write!(text, " {}", self.charges[i]).unwrap();
            }
            text.push('\n');
        }
        text.push_str("@<TRIPOS>BOND\n");
        for (i, (&[a, b], &order)) in self.bonds.iter().zip(orders).enumerate() {
            let kind = order.tripos_code();
            writeln!(text, "{} {} {} {kind}", i + 1, a + 1, b + 1).unwrap();
        }
        text.push_str("@<TRIPOS>SUBSTRUCTURE\n1 MOL 1 GROUP\n");
    }

    fn write_pdb(&self, text: &mut String) -> Result<(), String> {
        if self.elements.len() > 99_999
            || self
                .positions
                .iter()
                .flatten()
                .any(|x| format!("{x:.3}").len() > 8)
        {
            return Err(
                "PDB atom number or coordinate exceeds its field width. Use SDF or XYZ.".into(),
            );
        }
        for (i, (e, [x, y, z])) in self.elements.iter().zip(&self.positions).enumerate() {
            let symbol = e.symbol();
            let atom = if symbol.len() == 1 {
                format!(" {symbol}")
            } else {
                symbol.to_string()
            };
            writeln!(text, "HETATM{:5} {atom:<4} MOL A   1    {x:8.3}{y:8.3}{z:8.3}  1.00  0.00          {symbol:>2}  ", i+1).unwrap();
        }
        let mut neighbors = vec![Vec::new(); self.elements.len()];
        for &[a, b] in &self.bonds {
            neighbors[a as usize].push(b + 1);
            neighbors[b as usize].push(a + 1);
        }
        for (i, mut ids) in neighbors.into_iter().enumerate() {
            ids.sort_unstable();
            for part in ids.chunks(4) {
                write!(text, "CONECT{:5}", i + 1).unwrap();
                for id in part {
                    write!(text, "{id:5}").unwrap();
                }
                text.push('\n');
            }
        }
        text.push_str("END\n");
        Ok(())
    }
}

fn is_field(s: &str) -> bool {
    !s.is_empty() && !s.chars().any(|c| c.is_whitespace() || c.is_control())
}

fn mdl_order(order: BondOrder) -> u8 {
    match order {
        BondOrder::Single | BondOrder::Amide => 1,
        BondOrder::Double => 2,
        BondOrder::Triple => 3,
        BondOrder::Aromatic => 4,
    }
}
