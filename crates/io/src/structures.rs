//! Random access to independent MDL and Tripos records. Keep only offsets
//! and titles in the index, and never reconstruct an explicit connection table.
use crate::{Format, ParseError};
use molviz_core::{BondOrder, CalcResult, Element, Frame, SourceError, Topology, TrajectorySource};
use molviz_vfs::ReadSeek;
use std::{
    collections::{HashMap, HashSet},
    io::{BufRead, BufReader, Read, Seek, SeekFrom},
};

pub(crate) fn detect(text: &str) -> Option<Format> {
    let text = text.trim_start_matches('\u{feff}');
    if text.lines().take(4).nth(3).is_some_and(|line| {
        let v = line.trim_end();
        (v.ends_with("V2000") || v.ends_with("V3000")) && counts(line).is_some()
    }) {
        return Some(Format::Sdf);
    }
    text.lines()
        .find(|line| {
            let line = line.trim();
            !line.is_empty() && !line.starts_with('#')
        })
        .filter(|line| line.trim().eq_ignore_ascii_case("@<TRIPOS>MOLECULE"))
        .map(|_| Format::Mol2)
}

#[derive(Default)]
struct Record {
    offset: u64,
    length: u64,
    line: u64,
    title: String,
    energy: Option<f64>,
}

struct Records {
    file: Box<dyn ReadSeek>,
    format: Format,
    atoms: usize,
    index: Vec<Record>,
}

pub(crate) fn open(format: Format, mut file: Box<dyn ReadSeek>) -> Result<CalcResult, ParseError> {
    let mut index = vec![];
    let mut next = Record {
        line: 1,
        ..Default::default()
    };
    let mut reader = BufReader::new(&mut file);
    let mut offset = 0;
    let mut line = 0;
    let mut started = format == Format::Sdf;
    let mut has_content = false;
    let mut read_energy = false;
    let mut raw = vec![];
    loop {
        raw.clear();
        let size = reader.read_until(b'\n', &mut raw)? as u64;
        if size == 0 {
            break;
        }
        line += 1;
        let s = String::from_utf8_lossy(&raw);
        let s = s.trim_start_matches('\u{feff}').trim();
        let delimiter = if format == Format::Mol2 {
            s.eq_ignore_ascii_case("@<TRIPOS>MOLECULE")
        } else {
            s == "$$$$"
        };
        if delimiter {
            if started && has_content {
                next.length = offset - next.offset;
                index.push(next);
            }
            next = Record {
                line: line + 1,
                offset: offset + size,
                ..Default::default()
            };
            started = true;
            has_content = false;
            read_energy = false;
        } else if started {
            has_content |= !s.is_empty();
            if line == next.line {
                next.title = s.chars().take(512).collect();
            }
            if read_energy {
                next.energy = s.parse::<f64>().ok().filter(|v| v.is_finite());
            }
            read_energy = format == Format::Sdf && s.starts_with('>') && s.contains("<Energy_Eh>");
        }
        offset += size;
    }
    if started && has_content {
        next.length = offset - next.offset;
        index.push(next);
    }
    if index.is_empty() {
        return Err(ParseError::NoFrames);
    }
    let energies = index.iter().map(|r| r.energy.unwrap_or(f64::NAN)).collect();
    let mut source = Records {
        file,
        format,
        atoms: 0,
        index,
    };
    let (topology, _) = source.parse(0)?;
    source.atoms = topology.elements.len();
    Ok(CalcResult::new(topology, Box::new(source)).with_energies(energies))
}

impl Records {
    fn parse(&mut self, i: usize) -> Result<(Topology, Frame), ParseError> {
        let record = self.index.get(i).ok_or(ParseError::NoFrames)?;
        self.file.seek(SeekFrom::Start(record.offset))?;
        let mut bytes = Vec::new();
        self.file
            .as_mut()
            .take(record.length)
            .read_to_end(&mut bytes)?;
        let text = String::from_utf8_lossy(&bytes);
        let text = text.trim_start_matches('\u{feff}');
        let parsed = if self.format == Format::Sdf {
            mdl(text)
        } else {
            mol2(text)
        };
        let (topology, mut frame) = parsed.map_err(|message| ParseError::Malformed {
            line: record.line,
            message: format!("{} record {}: {message}", self.format.name(), i + 1),
        })?;
        frame.comment.clone_from(&record.title);
        Ok((topology, frame))
    }
}

impl TrajectorySource for Records {
    fn num_atoms(&self) -> usize {
        self.atoms
    }
    fn num_frames(&self) -> usize {
        self.index.len()
    }
    fn read_frame(&mut self, index: usize) -> Result<Frame, SourceError> {
        Ok(self.parse(index)?.1)
    }
    fn read_record(&mut self, index: usize) -> Result<(Frame, Option<Topology>), SourceError> {
        let (topology, frame) = self.parse(index)?;
        Ok((frame, Some(topology)))
    }
    fn record_format(&self) -> Option<&'static str> {
        Some(if self.format == Format::Sdf {
            "SDF"
        } else {
            "MOL2"
        })
    }
    fn record_info(&self, index: usize) -> Option<(u64, &str)> {
        self.index.get(index).map(|r| (r.line, &*r.title))
    }
}

type Parsed<T> = Result<T, &'static str>;

#[derive(Default)]
struct Graph {
    atoms: HashMap<i64, u32>,
    connected: HashSet<[u32; 2]>,
    topology: Topology,
    orders: Vec<BondOrder>,
    frame: Frame,
}

impl Graph {
    fn atom(&mut self, id: i64, symbol: &str, xyz: [&str; 3]) -> Parsed<()> {
        let index = u32::try_from(self.atoms.len()).map_err(|_| "too many atoms")?;
        if id <= 0 || self.atoms.insert(id, index).is_some() {
            return Err("duplicate or invalid atom ID");
        }
        let element = match symbol {
            "D" | "T" => Element(1),
            _ => Element::from_symbol(symbol).unwrap_or(Element::UNKNOWN),
        };
        let mut position = [0.; 3];
        for (c, field) in position.iter_mut().zip(xyz) {
            *c = number(field)?;
        }
        self.topology.atom_ids.push(id);
        self.topology.elements.push(element);
        self.frame.positions.push(position);
        Ok(())
    }

    fn bond(&mut self, a: &str, b: &str, kind: &str) -> Parsed<()> {
        let index = |s: &str| {
            self.atoms
                .get(&id(s)?)
                .copied()
                .ok_or("unknown atom in bond")
        };
        let (a, b) = (index(a)?, index(b)?);
        if a == b || !self.connected.insert([a.min(b), a.max(b)]) {
            return Err("invalid or duplicate bond");
        }
        let order = match kind {
            "1" | "1.0" | "du" | "un" | "9" => BondOrder::Single,
            "2" | "2.0" => BondOrder::Double,
            "3" | "3.0" => BondOrder::Triple,
            "4" | "ar" | "1.5" => BondOrder::Aromatic,
            "am" => BondOrder::Amide,
            "nc" => return Ok(()),
            _ => return Err("unsupported bond type"),
        };
        self.topology.bonds.push([a, b]);
        self.orders.push(order);
        Ok(())
    }

    fn finish(mut self, n: usize, m: usize) -> Parsed<(Topology, Frame)> {
        if n == 0 || self.atoms.len() != n || self.connected.len() != m {
            return Err("atom or bond count does not match the record");
        }
        self.topology.bond_orders = Some(self.orders);
        Ok((self.topology, self.frame))
    }
}

fn id(s: &str) -> Parsed<i64> {
    s.trim().parse().map_err(|_| "invalid index")
}
fn number(s: &str) -> Parsed<f32> {
    s.trim()
        .parse::<f32>()
        .ok()
        .filter(|v| v.is_finite())
        .ok_or("invalid coordinate or charge")
}
fn counts(line: &str) -> Option<(usize, usize)> {
    if let (Some(a), Some(b)) = (line.get(..3), line.get(3..6))
        && let (Ok(n), Ok(m)) = (a.trim().parse(), b.trim().parse())
    {
        return Some((n, m));
    }
    let mut split = line.split_whitespace();
    Some((split.next()?.parse().ok()?, split.next()?.parse().ok()?))
}

fn mdl(text: &str) -> Parsed<(Topology, Frame)> {
    let mut lines = text.lines();
    let header = lines.nth(3).ok_or("missing counts line")?;
    if header.trim_end().ends_with("V3000") {
        return v3000(lines);
    }
    let (n, m) = counts(header).ok_or("invalid counts")?;
    let mut g = Graph::default();
    for i in 1..=n {
        let row = lines.next().ok_or("missing atom")?;
        let fields: Vec<_> = row.split_whitespace().collect();
        let (xyz, symbol, code) = if let (Some(x), Some(y), Some(z), Some(e)) = (
            row.get(..10),
            row.get(10..20),
            row.get(20..30),
            row.get(31..34),
        ) && [x, y, z].iter().all(|s| number(s).is_ok())
            && !e.trim().is_empty()
        {
            ([x, y, z], e.trim(), row.get(36..39))
        } else if fields.len() >= 4 {
            (
                [fields[0], fields[1], fields[2]],
                fields[3],
                fields.get(5).copied(),
            )
        } else {
            return Err("invalid atom line");
        };
        g.atom(i as i64, symbol, xyz)?;
        let q = match code.map(str::trim).unwrap_or("") {
            "1" => 3,
            "2" => 2,
            "3" => 1,
            "5" => -1,
            "6" => -2,
            "7" => -3,
            _ => 0,
        };
        g.topology.formal_charges.push(q);
    }
    for _ in 0..m {
        let row = lines.next().ok_or("missing bond")?;
        if let (Some(a), Some(b), Some(t)) = (row.get(..3), row.get(3..6), row.get(6..9))
            && [a, b, t].iter().all(|s| id(s).is_ok())
        {
            g.bond(a, b, t.trim())?;
        } else {
            let f: Vec<_> = row.split_whitespace().collect();
            if f.len() < 3 {
                return Err("invalid bond line");
            }
            g.bond(f[0], f[1], f[2])?;
        }
    }
    let mut charges = false;
    for row in lines {
        let mut fields = row.split_whitespace();
        if fields.next() != Some("M") {
            continue;
        }
        match fields.next() {
            Some("END") => return g.finish(n, m),
            Some("CHG") => {
                if !charges {
                    g.topology.formal_charges.fill(0);
                    charges = true;
                }
                let count = fields
                    .next()
                    .and_then(|v| v.parse::<usize>().ok())
                    .ok_or("missing charge count")?;
                for _ in 0..count {
                    let i = fields
                        .next()
                        .and_then(|v| v.parse::<usize>().ok())
                        .and_then(|v| v.checked_sub(1))
                        .ok_or("invalid charge index")?;
                    let q = fields
                        .next()
                        .and_then(|v| v.parse::<i32>().ok())
                        .ok_or("invalid charge")?;
                    *g.topology
                        .formal_charges
                        .get_mut(i)
                        .ok_or("charge references missing atom")? = q;
                }
            }
            _ => {}
        }
    }
    Err("missing M  END")
}

fn v3000(mut lines: std::str::Lines<'_>) -> Parsed<(Topology, Frame)> {
    let mut g = Graph::default();
    let mut counts = None;
    let mut section = String::new();
    let mut end = false;
    let mut bond_ids = HashSet::new();
    while let Some(row) = lines.next() {
        if row.trim() == "M  END" && end {
            let (n, m) = counts.ok_or("missing V3000 counts")?;
            return g.finish(n, m);
        }
        let Some(row) = row.trim_start().strip_prefix("M  V30 ") else {
            continue;
        };
        let mut line = row.trim_end().to_owned();
        while line.ends_with('-') {
            line.pop();
            let next = lines
                .next()
                .and_then(|s| s.trim_start().strip_prefix("M  V30 "))
                .ok_or("truncated V3000 continuation")?;
            line.push_str(next.trim_end());
        }
        let fields: Vec<_> = line.split_whitespace().collect();
        match fields.as_slice() {
            ["COUNTS", n, m, ..] => {
                counts = Some((
                    n.parse().map_err(|_| "invalid atom count")?,
                    m.parse().map_err(|_| "invalid bond count")?,
                ))
            }
            ["BEGIN", key] => section = (*key).to_owned(),
            ["END", key] => {
                end |= *key == "CTAB";
                section.clear();
            }
            [i, symbol, x, y, z, _, rest @ ..] if section == "ATOM" => {
                g.atom(id(i)?, symbol.trim_matches('"'), [x, y, z])?;
                let q = rest
                    .iter()
                    .find_map(|s| s.strip_prefix("CHG="))
                    .map(str::parse::<i32>)
                    .transpose()
                    .map_err(|_| "invalid atom charge")?
                    .unwrap_or(0);
                g.topology.formal_charges.push(q);
            }
            [i, t, a, b, ..] if section == "BOND" => {
                if !bond_ids.insert(id(i)?) {
                    return Err("duplicate bond ID");
                }
                g.bond(a, b, t)?;
            }
            _ if section == "ATOM" || section == "BOND" => return Err("invalid V3000 row"),
            _ => {}
        }
    }
    Err("incomplete V3000 record")
}

fn mol2(text: &str) -> Parsed<(Topology, Frame)> {
    let mut lines = text.lines();
    lines.next().ok_or("missing molecule title")?;
    let mut lines = lines
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.starts_with('#'));
    let mut fields = lines.next().ok_or("missing counts")?.split_whitespace();
    let n = fields
        .next()
        .and_then(|s| s.parse().ok())
        .ok_or("invalid atom count")?;
    let m = fields
        .next()
        .unwrap_or("0")
        .parse()
        .map_err(|_| "invalid bond count")?;
    let mut graph = Graph::default();
    let mut section = String::new();
    let mut bond_ids = HashSet::new();
    let mut charge_column = None;
    for line in lines {
        if line.starts_with('@') {
            section = line.to_ascii_uppercase();
            continue;
        }
        if section.is_empty() && line.eq_ignore_ascii_case("NO_CHARGES") {
            charge_column = Some(false);
            continue;
        }
        if section != "@<TRIPOS>ATOM" && section != "@<TRIPOS>BOND" {
            continue;
        }
        let f: Vec<_> = line.split_whitespace().collect();
        if section == "@<TRIPOS>ATOM" {
            if f.len() < 6 {
                return Err("incomplete MOL2 atom");
            }
            let symbol = f[5].split('.').next().unwrap();
            graph.atom(id(f[0])?, symbol, [f[2], f[3], f[4]])?;
            graph.topology.names.push(f[1].to_owned());
            graph.topology.sybyl_types.push(f[5].to_owned());
            if *charge_column.get_or_insert(f.len() >= 9) {
                graph
                    .topology
                    .charges
                    .push(number(f.get(8).ok_or("missing charge")?)?);
            }
        } else {
            if f.len() < 4 || !bond_ids.insert(id(f[0])?) {
                return Err("invalid MOL2 bond");
            }
            graph.bond(f[1], f[2], &f[3].to_ascii_lowercase())?;
        }
    }
    graph.finish(n, m)
}
