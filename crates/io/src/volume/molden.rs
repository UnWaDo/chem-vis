use super::{
    BOHR, Result, geometry, number,
    orbitals::{Orbital, Orbitals, Shell},
};
use molviz_core::{CalcResult, Element};
pub(super) fn parse(data: &str) -> Result<CalcResult> {
    parse_impl(data, false)
}

pub(super) fn parse_impl(data: &str, from_xtb: bool) -> Result<CalcResult> {
    let mut sections = std::collections::HashMap::<String, Vec<&str>>::new();
    let mut name = String::new();
    let mut units = String::new();
    for line in data.lines().map(str::trim).filter(|s| !s.is_empty()) {
        if let Some(header) = line.strip_prefix('[') {
            let (tag, tail) = header.split_once(']').ok_or("invalid Molden section")?;
            name = tag.to_ascii_lowercase();
            if name == "atoms" {
                units = tail.to_ascii_lowercase();
            }
            sections.entry(name.clone()).or_default();
        } else if let Some(lines) = sections.get_mut(&name) {
            lines.push(line);
        }
    }
    let orca = sections.get("title").is_some_and(|lines| {
        lines
            .iter()
            .any(|l| l.to_ascii_lowercase().contains("orca_2mkl"))
    });
    let xtb = from_xtb
        || sections.get("title").is_some_and(|lines| {
            lines
                .iter()
                .any(|line| line.eq_ignore_ascii_case("Molviz xTB"))
        });
    let build_shell = |center, l, pure, primitives: &[(f64, f64)]| {
        if xtb {
            Shell::from_xtb(center, l, primitives)
        } else if orca {
            Shell::from_orca(center, l, pure, primitives)
        } else {
            Shell::new(center, l, pure, false, primitives)
        }
    };
    let scale = if units.contains("ang") {
        1. / BOHR
    } else if units.contains("au") {
        1.
    } else {
        return Err("unknown Molden atom units".into());
    };
    let mut centers = Vec::new();
    let mut elements = Vec::new();
    for line in sections.get("atoms").ok_or("missing [Atoms]")? {
        let r: Vec<_> = line.split_whitespace().collect();
        if r.len() != 6 {
            return Err("invalid Molden atom".into());
        }
        if r[1].parse::<usize>().ok() != Some(centers.len() + 1) {
            return Err("invalid atom sequence".into());
        }
        elements.push(Element(r[2].parse().map_err(|_| "invalid atomic number")?));
        centers.push([
            number(r[3])? * scale,
            number(r[4])? * scale,
            number(r[5])? * scale,
        ]);
    }
    let mut lines = sections.get("gto").ok_or("missing [GTO]")?.iter();
    let mut center = None;
    let mut shells = Vec::new();
    while let Some(line) = lines.next() {
        let r: Vec<_> = line.split_whitespace().collect();
        if let Ok(index) = r[0].parse::<usize>() {
            center = Some(
                *centers
                    .get(index.wrapping_sub(1))
                    .ok_or("invalid GTO atom")?,
            );
            continue;
        }
        let center = center.ok_or("shell before atom")?;
        let kind = r[0].to_ascii_lowercase();
        let n = r
            .get(1)
            .and_then(|s| s.parse::<usize>().ok())
            .ok_or("invalid shell length")?;
        let mut prim = Vec::new();
        let mut sp = Vec::new();
        for _ in 0..n {
            let row: Vec<_> = lines
                .next()
                .ok_or("truncated GTO")?
                .split_whitespace()
                .collect();
            if row.len() < 2 {
                return Err("missing primitive".into());
            }
            let a = number(row[0])?;
            prim.push((a, number(row[1])?));
            if kind == "sp" {
                sp.push((a, number(row.get(2).ok_or("missing P contraction")?)?))
            }
        }
        let l = match kind.as_str() {
            "s" | "sp" => 0,
            "p" => 1,
            "d" => 2,
            "f" => 3,
            "g" => 4,
            _ => return Err(format!("unsupported shell {kind}")),
        };
        let pure = sections.keys().any(|tag| match l {
            2 => tag.contains("5d"),
            3 => tag.contains("7f") || tag == "5d",
            4 => tag.contains("9g"),
            _ => false,
        });
        shells.push(build_shell(center, l, pure, &prim)?);
        if !sp.is_empty() {
            shells.push(build_shell(center, 1, false, &sp)?);
        }
    }
    let width = shells.iter().map(Shell::width).sum::<usize>();
    let new_orbital = || Orbital {
        energy: 0.,
        occupation: 0.,
        spin: "Alpha".into(),
        coefficients: vec![0.; width],
    };
    let mut orbitals = Vec::new();
    let mut current = new_orbital();
    let mut started = false;
    for line in sections.get("mo").ok_or("missing [MO]")? {
        if let Some((key, value)) = line.split_once('=') {
            if started {
                orbitals.push(current);
                current = new_orbital();
                started = false;
            }
            let value = value.trim();
            match key.trim().to_ascii_lowercase().as_str() {
                "ene" => current.energy = number(value)?,
                "occup" => current.occupation = number(value)?,
                "spin" => current.spin = value.to_owned(),
                _ => {}
            }
        } else {
            let mut fields = line.split_whitespace();
            let i = fields
                .next()
                .and_then(|x| x.parse::<usize>().ok())
                .ok_or("invalid basis function index")?;
            *current
                .coefficients
                .get_mut(i.wrapping_sub(1))
                .ok_or("basis function out of range")? =
                number(fields.next().ok_or("missing MO coefficient")?)?;
            started = true;
        }
    }
    if started {
        orbitals.push(current)
    }
    if !orca && !xtb && !orbitals.is_empty() {
        super::orbitals::correct_legacy_cartesian(&shells, &mut orbitals);
    }
    let positions = centers
        .iter()
        .map(|v| v.map(|x| (x * BOHR) as f32))
        .collect();
    geometry(
        elements,
        positions,
        Box::new(if xtb {
            Orbitals::from_xtb(shells, orbitals)?
        } else {
            Orbitals::new(shells, orbitals)?
        }),
    )
}
