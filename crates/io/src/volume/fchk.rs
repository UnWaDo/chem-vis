use super::{
    BOHR, Result, geometry, number,
    orbitals::{Orbital, Orbitals, Shell},
};
use molviz_core::{CalcResult, Element};
use std::collections::HashMap;

pub(super) fn parse(data: &str) -> Result<CalcResult> {
    // Fixed-width labels can contain spaces, parentheses and punctuation.
    let mut fields = HashMap::<&str, Vec<&str>>::new();
    let mut lines = data.lines().skip(2).peekable();
    while let Some(line) = lines.next() {
        let Some((label, value)) = line.split_at_checked(40) else {
            continue;
        };
        let mut value = value.split_whitespace();
        if !matches!(value.next(), Some("I" | "R")) {
            continue;
        }
        let label = label.trim_end();
        if !matches!(
            label,
            "Atomic numbers"
                | "Current cartesian coordinates"
                | "Shell types"
                | "Number of primitives per shell"
                | "Shell to atom map"
                | "Primitive exponents"
                | "Contraction coefficients"
                | "P(S=P) Contraction coefficients"
                | "Coordinates of each shell"
                | "Alpha MO coefficients"
                | "Beta MO coefficients"
                | "Alpha Orbital Energies"
                | "Beta Orbital Energies"
                | "Number of alpha electrons"
                | "Number of beta electrons"
        ) {
            continue;
        }
        let first = value.next().ok_or("missing FCHK field")?;
        let values = if first == "N=" {
            let n = value
                .next()
                .and_then(|s| s.parse::<usize>().ok())
                .ok_or("invalid FCHK array length")?;
            let mut tokens = Vec::new();
            while tokens.len() < n {
                tokens.extend(
                    lines
                        .next()
                        .ok_or("truncated FCHK array")?
                        .split_whitespace(),
                );
            }
            if tokens.len() != n {
                return Err(format!("wrong length for {label}"));
            }
            tokens
        } else {
            vec![first]
        };
        fields.insert(label, values);
    }
    let field = |name: &str| fields.get(name).ok_or_else(|| format!("missing {name}"));
    let ints = |name: &str| -> Result<Vec<i32>> {
        field(name)?
            .iter()
            .map(|s| s.parse().map_err(|_| format!("invalid {name}")))
            .collect()
    };
    let reals =
        |name: &str| -> Result<Vec<f64>> { field(name)?.iter().map(|s| number(s)).collect() };
    let elements = ints("Atomic numbers")?
        .into_iter()
        .map(|n| {
            u8::try_from(n)
                .map(Element)
                .map_err(|_| "invalid atomic number".to_string())
        })
        .collect::<Result<Vec<_>>>()?;
    let coords = reals("Current cartesian coordinates")?;
    if coords.len() != 3 * elements.len() {
        return Err("wrong coordinate count".into());
    }
    let centers: Vec<_> = coords.chunks_exact(3).map(|v| [v[0], v[1], v[2]]).collect();
    let positions = centers
        .iter()
        .map(|v| v.map(|x| (x * BOHR) as f32))
        .collect();
    let types = ints("Shell types")?;
    let atoms = ints("Shell to atom map")?;
    let counts = ints("Number of primitives per shell")?;
    let shell_centers = fields
        .contains_key("Coordinates of each shell")
        .then(|| reals("Coordinates of each shell"))
        .transpose()?;
    if atoms.len() != types.len()
        || counts.len() != types.len()
        || shell_centers
            .as_ref()
            .is_some_and(|p| p.len() != 3 * types.len())
    {
        return Err("inconsistent shell arrays".into());
    }
    let exponents = reals("Primitive exponents")?;
    let coefficients = reals("Contraction coefficients")?;
    let sp = if types.contains(&-1) {
        reals("P(S=P) Contraction coefficients")?
    } else {
        vec![]
    };
    let mut offset = 0usize;
    let mut shells = vec![];
    for (i, &kind) in types.iter().enumerate() {
        let n = usize::try_from(counts[i]).map_err(|_| "invalid primitive count")?;
        let end = offset.checked_add(n).ok_or("invalid primitive extent")?;
        let center = if let Some(x) = &shell_centers {
            [x[3 * i], x[3 * i + 1], x[3 * i + 2]]
        } else {
            *centers
                .get((atoms[i] as usize).wrapping_sub(1))
                .ok_or("invalid shell atom")?
        };
        let mut add = |l, pure, weights: &[f64]| -> Result<()> {
            let primitives: Vec<_> = exponents
                .get(offset..end)
                .ok_or("truncated exponents")?
                .iter()
                .copied()
                .zip(
                    weights
                        .get(offset..end)
                        .ok_or("truncated contractions")?
                        .iter()
                        .copied(),
                )
                .collect();
            shells.push(Shell::new(center, l, pure, true, &primitives)?);
            Ok(())
        };
        if kind == -1 {
            add(0, false, &coefficients)?;
            add(1, false, &sp)?
        } else {
            add(kind.unsigned_abs() as usize, kind < 0, &coefficients)?
        }
        offset = end;
    }
    let width: usize = shells.iter().map(Shell::width).sum();
    let unrestricted = fields.contains_key("Beta MO coefficients");
    let mut orbitals = Vec::new();
    let alpha = ints("Number of alpha electrons")?[0];
    let beta = ints("Number of beta electrons")?[0];
    for spin in if unrestricted {
        &["Alpha", "Beta"][..]
    } else {
        &["Alpha"][..]
    } {
        let energies = reals(&format!("{spin} Orbital Energies"))?;
        let coeff = reals(&format!("{spin} MO coefficients"))?;
        if width == 0 || energies.len().checked_mul(width) != Some(coeff.len()) {
            return Err("invalid MO coefficient dimensions".into());
        }
        for (i, (energy, c)) in energies
            .into_iter()
            .zip(coeff.chunks_exact(width))
            .enumerate()
        {
            let occupied = |n: i32| f64::from((i as i64) < n as i64);
            let occupation = if !unrestricted {
                occupied(alpha) + occupied(beta)
            } else if *spin == "Beta" {
                occupied(beta)
            } else {
                occupied(alpha)
            };
            orbitals.push(Orbital {
                energy,
                occupation,
                spin: spin.to_string(),
                coefficients: c.to_vec(),
            });
        }
    }
    geometry(
        elements,
        positions,
        Box::new(Orbitals::new(shells, orbitals)?),
    )
}
