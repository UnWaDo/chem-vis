use super::{BondOrder, Format, Options, Structure, mdl_order};
use std::cell::OnceCell;
use std::fmt::Write;

pub const ORCA: &str = "! B3LYP def2-SVP SP\n\n* xyz {{charge}} {{multiplicity}}\n{{#atoms}}{{symbol:<3}} {{x}} {{y}} {{z}}\n{{/atoms}}*\n";
pub const GAUSSIAN: &str = "#p B3LYP/6-31G(d) SP Geom=Connectivity\n\n{{name}}\n\n{{charge}} {{multiplicity}}\n{{#atoms}}{{symbol:<3}} {{x}} {{y}} {{z}}\n{{/atoms}}\n{{connectivity}}\n";
pub const EXAMPLE: &str = "{{name}} · frame {{frame}}\n\nAtoms {{atom_count}} ({{units}})\n{{#atoms}}{{i:4}} {{symbol:<3}} {{x:14.8}} {{y:14.8}} {{z:14.8}}\n{{/atoms}}\nBonds {{bond_count}}\n{{#bonds}}{{a}} {{b}} {{order}}\n{{/bonds}}";

pub struct Template<'a>(Vec<Part<'a>>);

#[derive(Clone, Copy, PartialEq)]
enum Block {
    Document,
    Atoms,
    Bonds,
    Cell,
}

enum Part<'a> {
    Text(&'a str),
    Field(&'a str, Spec),
    Repeat(Block, Vec<Part<'a>>),
}

#[derive(Default)]
struct Spec {
    left: bool,
    width: usize,
    precision: Option<usize>,
    exponent: bool,
}

impl Spec {
    fn parse(value: &str) -> Result<Self, String> {
        let bad = || format!("Invalid format '{value}'. Try 12.6, .8, .4e or <4.");
        let left = value.starts_with('<');
        let exponent = value.ends_with('e');
        let value = value.strip_prefix(['<', '>']).unwrap_or(value);
        let value = value.strip_suffix('e').unwrap_or(value);
        let (width, precision) = match value.split_once('.') {
            Some((w, p)) => (
                w,
                Some(p.parse().ok().filter(|&p| p <= 12).ok_or_else(bad)?),
            ),
            None => (value, None),
        };
        let width = if width.is_empty() {
            0
        } else {
            width.parse().ok().filter(|&w| w <= 128).ok_or_else(bad)?
        };
        Ok(Self {
            left,
            width,
            precision,
            exponent,
        })
    }

    fn real(&self, x: f64, default: usize) -> Result<String, String> {
        if !x.is_finite() {
            return Err("Cannot write a non-finite value".into());
        }
        let d = self.precision.unwrap_or(default);
        Ok(if self.exponent {
            format!("{x:.d$e}")
        } else {
            format!("{x:.d$}")
        })
    }
}

fn field_allowed(name: &str, block: Block) -> bool {
    matches!(
        name,
        "name"
            | "comment"
            | "frame"
            | "frame0"
            | "atom_count"
            | "bond_count"
            | "charge"
            | "multiplicity"
            | "units"
            | "energy"
            | "connectivity"
    ) || match block {
        Block::Atoms => matches!(
            name,
            "i" | "i0"
                | "id"
                | "symbol"
                | "atomic_number"
                | "mass"
                | "x"
                | "y"
                | "z"
                | "q"
                | "type"
                | "atom_name"
                | "sybyl_type"
                | "formal_charge"
        ),
        Block::Bonds => matches!(
            name,
            "i" | "i0"
                | "a"
                | "b"
                | "a0"
                | "b0"
                | "a_id"
                | "b_id"
                | "a_symbol"
                | "b_symbol"
                | "order"
                | "mdl_order"
                | "mol2_order"
                | "length"
        ),
        Block::Cell => matches!(name, "i" | "i0" | "x" | "y" | "z"),
        Block::Document => false,
    }
}

impl<'a> Template<'a> {
    pub fn parse(source: &'a str) -> Result<Self, String> {
        if source.trim().is_empty() || source.len() > 65_536 {
            return Err("Enter a template up to 64 KiB".into());
        }
        let mut parts = Vec::new();
        let mut body = Vec::new();
        let mut block = Block::Document;
        let mut rest = source;
        while let Some((before, after)) = rest.split_once("{{") {
            let (field, tail) = after.split_once("}}").ok_or("Missing closing }}")?;
            rest = tail;
            let target = if block == Block::Document {
                &mut parts
            } else {
                &mut body
            };
            if !before.is_empty() {
                target.push(Part::Text(before));
            }
            let field = field.trim();
            if field.starts_with(['#', '/']) {
                let kind = match &field[1..] {
                    "atoms" => Block::Atoms,
                    "bonds" => Block::Bonds,
                    "cell" => Block::Cell,
                    _ => return Err(format!("Unknown block {field}")),
                };
                if field.starts_with('#') {
                    if block != Block::Document {
                        return Err("Blocks cannot be nested".into());
                    }
                    block = kind;
                } else {
                    if kind != block {
                        return Err(format!("Unexpected closing block {field}"));
                    }
                    parts.push(Part::Repeat(block, std::mem::take(&mut body)));
                    block = Block::Document;
                }
            } else {
                let (name, fmt) = field.split_once(':').unwrap_or((field, ""));
                if !field_allowed(name, block)
                    || (name == "connectivity" && block != Block::Document)
                {
                    return Err(format!("Unknown or misplaced field '{name}'"));
                }
                let spec = Spec::parse(fmt)?;
                if (spec.precision.is_some() || spec.exponent)
                    && !matches!(
                        name,
                        "x" | "y" | "z" | "q" | "energy" | "mass" | "length" | "order"
                    )
                {
                    return Err(format!("Field '{name}' supports width and alignment only"));
                }
                target.push(Part::Field(name, spec));
            }
        }
        if block != Block::Document {
            return Err("Missing block terminator".into());
        }
        parts.push(Part::Text(rest));
        Ok(Template(parts))
    }

    pub fn render(&self, s: &Structure, options: &Options) -> Result<String, String> {
        s.validate()?;
        options.validate()?;
        let bohr = options.format == Format::Custom && options.bohr;
        let mut ctx = Context {
            s,
            options,
            orders: OnceCell::new(),
            scale: if bohr { 1. / 0.529_177_210_903 } else { 1. },
            text: String::new(),
        };
        ctx.append(&self.0, Block::Document, 0)?;
        Ok(ctx.text)
    }
}

struct Context<'a> {
    s: &'a Structure,
    options: &'a Options,
    orders: OnceCell<Vec<BondOrder>>,
    scale: f64,
    text: String,
}

fn order(order: BondOrder) -> &'static str {
    match order {
        BondOrder::Single | BondOrder::Amide => "1.0",
        BondOrder::Double => "2.0",
        BondOrder::Triple => "3.0",
        BondOrder::Aromatic => "1.5",
    }
}

impl Context<'_> {
    fn append(&mut self, parts: &[Part<'_>], block: Block, index: usize) -> Result<(), String> {
        for part in parts {
            match part {
                Part::Text(t) => self.text.push_str(t),
                Part::Field(field, spec) => {
                    let value = self.value(field, spec, block, index)?;
                    let width = spec.width;
                    if spec.left {
                        write!(self.text, "{value:<width$}").unwrap();
                    } else {
                        write!(self.text, "{value:>width$}").unwrap();
                    }
                }
                Part::Repeat(kind, body) => {
                    let n = match kind {
                        Block::Atoms => self.s.elements.len(),
                        Block::Bonds => self.s.bonds.len(),
                        Block::Cell => self
                            .s
                            .cell
                            .ok_or("The frame has no cell vectors")?
                            .vectors
                            .len(),
                        Block::Document => unreachable!(),
                    };
                    for i in 0..n {
                        self.append(body, *kind, i)?;
                    }
                }
            }
            if self.text.len() > 64 << 20 {
                return Err("Template output exceeds 64 MiB per frame".into());
            }
        }
        Ok(())
    }

    fn value(&self, name: &str, spec: &Spec, block: Block, i: usize) -> Result<String, String> {
        let s = self.s;
        let orders = || {
            self.orders
                .get_or_init(|| s.orders(self.options.infer_orders))
        };
        let id = |j| {
            s.atom_ids
                .get(j)
                .copied()
                .unwrap_or(j as i64 + 1)
                .to_string()
        };
        let number = |x: f64| spec.real(x, self.options.precision.min(12));
        Ok(match name {
            "name" => s.name.replace(['\r', '\n'], " "),
            "comment" => s.comment.replace(['\r', '\n'], " "),
            "frame" => (s.frame + 1).to_string(),
            "frame0" => s.frame.to_string(),
            "atom_count" => s.elements.len().to_string(),
            "bond_count" => s.bonds.len().to_string(),
            "charge" => self.options.charge.to_string(),
            "multiplicity" => self.options.multiplicity.to_string(),
            "units" => if self.scale == 1. { "angstrom" } else { "bohr" }.into(),
            "energy" => number(s.energy.ok_or("Missing energy for this frame")?)?,
            "i" => (i + 1).to_string(),
            "i0" => i.to_string(),
            "id" => id(i),
            "symbol" => s.elements[i].symbol().into(),
            "atomic_number" => s.elements[i].0.to_string(),
            "atom_name" => s
                .names
                .get(i)
                .filter(|n| !n.is_empty())
                .ok_or("Missing atom name")?
                .replace(['\r', '\n'], " "),
            "sybyl_type" => s
                .sybyl_types
                .get(i)
                .filter(|t| !t.is_empty())
                .ok_or("Missing Tripos atom type")?
                .to_owned(),
            "formal_charge" => s
                .formal_charges
                .get(i)
                .ok_or("No formal charges for this frame")?
                .to_string(),
            "mass" => number(s.elements[i].mass() as f64)?,
            "type" => s
                .types
                .get(i)
                .ok_or("No atom types in this structure")?
                .to_string(),
            "q" => number(
                *s.charges
                    .get(i)
                    .ok_or("No partial charges for this frame")? as f64,
            )?,
            "x" | "y" | "z" => {
                let xyz = if block == Block::Cell {
                    s.cell.unwrap().vectors[i]
                } else {
                    s.positions[i]
                };
                let k = match name {
                    "x" => 0,
                    "y" => 1,
                    _ => 2,
                };
                number(xyz[k] as f64 * self.scale)?
            }
            "a" | "a0" | "b" | "b0" => {
                let j = usize::from(name.starts_with('b'));
                (s.bonds[i][j] + u32::from(!name.ends_with('0'))).to_string()
            }
            "a_id" | "b_id" => id(s.bonds[i][usize::from(name == "b_id")] as usize),
            "a_symbol" | "b_symbol" => {
                let j = s.bonds[i][usize::from(name == "b_symbol")] as usize;
                s.elements[j].symbol().into()
            }
            "order" if spec.precision.is_some() || spec.exponent => {
                number(order(orders()[i]).parse().unwrap())?
            }
            "order" => order(orders()[i]).into(),
            "mdl_order" => mdl_order(orders()[i]).to_string(),
            "mol2_order" => orders()[i].tripos_code().into(),
            "length" => {
                let [a, b] = s.bonds[i].map(|j| s.positions[j as usize]);
                number(
                    a.iter()
                        .zip(b)
                        .map(|(&x, y)| (x as f64 - y as f64).powi(2))
                        .sum::<f64>()
                        .sqrt()
                        * self.scale,
                )?
            }
            "connectivity" => {
                let mut lines: Vec<String> =
                    (1..=s.elements.len()).map(|n| n.to_string()).collect();
                for (&[a, b], &kind) in s.bonds.iter().zip(orders()) {
                    write!(
                        lines[a.min(b) as usize],
                        " {} {}",
                        a.max(b) + 1,
                        order(kind)
                    )
                    .unwrap();
                }
                lines.join("\n") + "\n"
            }
            _ => unreachable!("checked by Template::parse"),
        })
    }
}
