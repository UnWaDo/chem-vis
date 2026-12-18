use super::{BOHR, Result};
use molviz_core::{Grid, VolumeSource};
use std::borrow::Cow;

type Powers = [usize; 3];
type Polynomial = Vec<(Powers, f64)>;
pub(super) struct Shell {
    pub center: [f64; 3],
    // Contraction times radial primitive normalization, all in atomic units.
    primitives: Vec<(f64, f64)>,
    components: Vec<Polynomial>,
    cartesian_scales: Vec<f64>,
}
fn factorial(n: usize) -> f64 {
    (1..=n).map(|v| v as f64).product()
}
fn odd(l: usize) -> f64 {
    (1..=l).map(|v| (2 * v - 1) as f64).product()
}
fn cartesian(l: usize, gaussian: bool) -> Vec<Powers> {
    let order: &[&str] = match l {
        0 => &[""],
        1 => &["x", "y", "z"],
        2 => &["xx", "yy", "zz", "xy", "xz", "yz"],
        3 => &[
            "xxx", "yyy", "zzz", "xyy", "xxy", "xxz", "xzz", "yzz", "yyz", "xyz",
        ],
        4 if !gaussian => &[
            "xxxx", "yyyy", "zzzz", "xxxy", "xxxz", "yyyx", "yyyz", "zzzx", "zzzy", "xxyy", "xxzz",
            "yyzz", "xxyz", "yyxz", "zzxy",
        ],
        // Gaussian stores g and higher Cartesian components in reverse lexicographic order.
        _ => {
            return (0..=l)
                .flat_map(|x| (0..=l - x).map(move |y| [x, y, l - x - y]))
                .collect();
        }
    };
    order
        .iter()
        .map(|s| std::array::from_fn(|i| s.bytes().filter(|&c| c == b"xyz"[i]).count()))
        .collect()
}
// Real regular solid harmonics in Gaussian/Molden order (0,+1,-1,...).
// Expand r^l P_l^m(z/r) times cos/sin(m phi), without the Condon-Shortley phase.
fn solid(l: usize, m: usize, sine: bool) -> Polynomial {
    let normalization =
        (if m == 0 { 1. } else { 2. } * factorial(l - m) / factorial(l + m) / odd(l)).sqrt();
    let mut terms = std::collections::BTreeMap::new();
    for k in 0..=(l - m) / 2 {
        let legendre = (-1f64).powi(k as i32) * factorial(2 * l - 2 * k)
            / (2f64.powi(l as i32) * factorial(k) * factorial(l - k) * factorial(l - 2 * k - m));
        for j in (usize::from(sine)..=m).step_by(2) {
            let azimuth =
                (-1f64).powi((j / 2) as i32) * factorial(m) / (factorial(j) * factorial(m - j));
            for x in 0..=k {
                for y in 0..=k - x {
                    let z = k - x - y;
                    let powers = [m - j + 2 * x, j + 2 * y, l - 2 * k - m + 2 * z];
                    *terms.entry(powers).or_insert(0.) +=
                        normalization * legendre * azimuth * factorial(k)
                            / (factorial(x) * factorial(y) * factorial(z));
                }
            }
        }
    }
    terms.into_iter().collect()
}
impl Shell {
    pub fn new(
        center: [f64; 3],
        l: usize,
        pure: bool,
        gaussian: bool,
        primitives: &[(f64, f64)],
    ) -> Result<Self> {
        if l > 4 {
            return Err(format!(
                "unsupported shell angular momentum {l} (maximum g)"
            ));
        }
        if primitives.is_empty()
            || primitives
                .iter()
                .any(|(a, c)| *a <= 0. || !a.is_finite() || !c.is_finite())
        {
            return Err("invalid Gaussian primitive".into());
        }
        let components = if pure && l >= 2 {
            let mut polynomials = vec![solid(l, 0, false)];
            for m in 1..=l {
                polynomials.push(solid(l, m, false));
                polynomials.push(solid(l, m, true));
            }
            polynomials
        } else {
            cartesian(l, gaussian)
                .into_iter()
                .map(|p| vec![(p, 1. / p.into_iter().map(odd).product::<f64>().sqrt())])
                .collect()
        };
        let primitives = primitives
            .iter()
            .map(|&(a, c)| {
                (
                    a,
                    c * (2. * a / std::f64::consts::PI).powf(0.75) * (4. * a).powf(l as f64 / 2.),
                )
            })
            .collect();
        let cartesian_scales = if pure {
            vec![1.; components.len()]
        } else {
            cartesian(l, gaussian)
                .into_iter()
                .map(|p| (odd(l) / p.into_iter().map(odd).product::<f64>()).sqrt())
                .collect()
        };
        Ok(Self {
            center,
            primitives,
            components,
            cartesian_scales,
        })
    }
    // xTB's printmold writes normalized Cartesian primitive coefficients
    // for the pure powers (xx, yy, zz). The component polynomials already
    // divide those by sqrt((2l-1)!!), so cancel that factor here.
    pub fn from_xtb(center: [f64; 3], l: usize, primitives: &[(f64, f64)]) -> Result<Self> {
        let mut shell = Self::new(center, l, false, false, primitives)?;
        for ((_, weight), &(_, printed)) in shell.primitives.iter_mut().zip(primitives) {
            *weight = printed * odd(l).sqrt();
        }
        Ok(shell)
    }
    // orca_2mkl includes primitive normalization in the printed contractions.
    pub fn from_orca(
        center: [f64; 3],
        l: usize,
        pure: bool,
        primitives: &[(f64, f64)],
    ) -> Result<Self> {
        let mut shell = Self::new(center, l, pure, false, primitives)?;
        if l <= 1 || pure {
            for ((_, weight), &(_, printed)) in shell.primitives.iter_mut().zip(primitives) {
                *weight = if l == 4 {
                    printed * 3f64.sqrt()
                } else {
                    printed
                };
            }
        }
        if pure && l >= 3 {
            for poly in &mut shell.components[5..] {
                for (_, coefficient) in poly {
                    *coefficient = -*coefficient;
                }
            }
        }
        Ok(shell)
    }
    pub fn width(&self) -> usize {
        self.components.len()
    }
}

pub(super) struct Orbital {
    pub energy: f64,
    pub occupation: f64,
    pub spin: String,
    pub coefficients: Vec<f64>,
}
pub(super) struct Orbitals {
    shells: Vec<Shell>,
    orbitals: Vec<Orbital>,
    labels: Vec<String>,
    homo: usize,
}
/// Older PSI4 Molden files use a common normalization for every Cartesian
/// component of a shell. With a complete MO basis, C S C^T = I determines
/// the AO norms without needing producer/version tags (often absent).
pub(super) fn correct_legacy_cartesian(shells: &[Shell], orbitals: &mut [Orbital]) {
    let scales: Vec<_> = shells
        .iter()
        .flat_map(|s| s.cartesian_scales.iter().copied())
        .collect();
    let n = scales.len();
    if n == 0 || n > 512 || scales.iter().all(|&x| x == 1.) {
        return;
    }
    let same_spin: Vec<_> = orbitals
        .iter()
        .filter(|o| o.spin == orbitals[0].spin)
        .collect();
    if same_spin.len() != n || same_spin.iter().any(|o| o.coefficients.len() != n) {
        return;
    }
    let mut matrix: Vec<Vec<f64>> = same_spin
        .iter()
        .enumerate()
        .map(|(i, o)| {
            let mut row = o.coefficients.clone();
            row.resize(2 * n, 0.);
            row[n + i] = 1.;
            row
        })
        .collect();
    for i in 0..n {
        let pivot = (i..n)
            .max_by(|&a, &b| matrix[a][i].abs().total_cmp(&matrix[b][i].abs()))
            .unwrap();
        matrix.swap(i, pivot);
        let diagonal = matrix[i][i];
        if diagonal.abs() < 1e-12 {
            return;
        }
        for x in &mut matrix[i][i..] {
            *x /= diagonal;
        }
        let row = matrix[i].clone();
        for (k, other) in matrix.iter_mut().enumerate() {
            if k != i {
                let factor = other[i];
                for (x, p) in other[i..].iter_mut().zip(&row[i..]) {
                    *x -= factor * p;
                }
            }
        }
    }
    let mut standard_error = 0f64;
    let mut legacy_error = 0f64;
    for (row, &scale) in matrix.iter().zip(&scales) {
        let norm = row[n..].iter().map(|x| x * x).sum::<f64>();
        standard_error = standard_error.max((norm - 1.).abs());
        legacy_error = legacy_error.max((norm * scale * scale - 1.).abs());
    }
    if standard_error > 0.01 && legacy_error < 0.002 {
        for orbital in orbitals {
            for (c, scale) in orbital.coefficients.iter_mut().zip(&scales) {
                *c /= scale;
            }
        }
    }
}
impl Orbitals {
    pub fn from_xtb(shells: Vec<Shell>, orbitals: Vec<Orbital>) -> Result<Self> {
        let mut source = Self::new(shells, orbitals)?;
        // Electronic smearing can leave tiny occupations on virtual orbitals.
        let homo = source
            .orbitals
            .iter()
            .enumerate()
            .filter(|(_, o)| o.occupation >= 0.5)
            .max_by(|a, b| a.1.energy.total_cmp(&b.1.energy))
            .map(|(i, _)| i);
        let lumo = source
            .orbitals
            .iter()
            .enumerate()
            .filter(|(_, o)| o.occupation < 0.5)
            .min_by(|a, b| a.1.energy.total_cmp(&b.1.energy))
            .map(|(i, _)| i);
        source.homo = homo.unwrap_or(0);
        for (i, (label, o)) in source.labels.iter_mut().zip(&source.orbitals).enumerate() {
            let prefix = if Some(i) == homo {
                "HOMO"
            } else if Some(i) == lumo {
                "LUMO"
            } else {
                "MO"
            };
            *label = format!(
                "{prefix} {}   {:.3} eV   occ {:.2}",
                i + 1,
                o.energy * 27.211_386_246,
                o.occupation
            );
        }
        Ok(source)
    }

    pub fn new(shells: Vec<Shell>, orbitals: Vec<Orbital>) -> Result<Self> {
        let n: usize = shells.iter().map(Shell::width).sum();
        if n == 0 || orbitals.is_empty() || orbitals.iter().any(|o| o.coefficients.len() != n) {
            return Err("basis size and orbital coefficients disagree".into());
        }
        let homo = orbitals
            .iter()
            .enumerate()
            .filter(|(_, o)| o.occupation > 0.)
            .max_by(|a, b| a.1.energy.total_cmp(&b.1.energy))
            .map_or(0, |(i, _)| i);
        let mut spin_numbers = std::collections::HashMap::new();
        let labels = orbitals
            .iter()
            .map(|o| {
                let number = spin_numbers.entry(&o.spin).or_insert(0);
                *number += 1;
                format!(
                    "{} {}   {:.4} Eh   occ {:.2}",
                    o.spin, number, o.energy, o.occupation
                )
            })
            .collect();
        Ok(Self {
            shells,
            orbitals,
            labels,
            homo,
        })
    }
}
impl VolumeSource for Orbitals {
    fn labels(&self) -> &[String] {
        &self.labels
    }
    fn default_field(&self) -> usize {
        self.homo
    }
    fn grid(&self, index: usize) -> Result<Cow<'_, Grid>> {
        let orbital = self.orbitals.get(index).ok_or("missing orbital")?;
        let mut lo = [f64::INFINITY; 3];
        let mut hi = [f64::NEG_INFINITY; 3];
        let mut offset = 0;
        let mut fields = Vec::new();
        for shell in &self.shells {
            for i in 0..3 {
                lo[i] = lo[i].min(shell.center[i] - 5.);
                hi[i] = hi[i].max(shell.center[i] + 5.);
            }
            let mut terms = std::collections::BTreeMap::new();
            for (component, &c) in shell.components.iter().zip(&orbital.coefficients[offset..]) {
                for &(p, factor) in component {
                    *terms.entry(p).or_insert(0.) += factor * c;
                }
            }
            offset += shell.width();
            let terms: Polynomial = terms.into_iter().filter(|(_, c)| c.abs() > 1e-12).collect();
            if !terms.is_empty() {
                fields.push((shell, terms));
            }
        }
        // Limit the longest dimension; a fixed upper bound also keeps browser interaction responsive.
        let step = (0..3).map(|d| (hi[d] - lo[d]) / 64.).fold(0.32, f64::max);
        let size = std::array::from_fn(|i| ((hi[i] - lo[i]) / step).ceil() as usize + 1);
        let axes = std::array::from_fn(|i| {
            std::array::from_fn(|j| if i == j { (step * BOHR) as f32 } else { 0. })
        });
        let mut values = vec![0f32; size.iter().product()];
        // Separable primitive exponentials avoid an exp per primitive per voxel.
        for (shell, poly) in fields {
            let coord: [Vec<f64>; 3] = std::array::from_fn(|d| {
                (0..size[d])
                    .map(|i| lo[d] + i as f64 * step - shell.center[d])
                    .collect()
            });
            let powers: [Vec<[f64; 5]>; 3] = std::array::from_fn(|d| {
                coord[d]
                    .iter()
                    .map(|&v| [1., v, v * v, v * v * v, v * v * v * v])
                    .collect()
            });
            let mut radial = vec![0.; values.len()];
            for &(alpha, weight) in &shell.primitives {
                let exp: [Vec<f64>; 3] = std::array::from_fn(|d| {
                    coord[d].iter().map(|&v| (-alpha * v * v).exp()).collect()
                });
                for (i, row) in radial.chunks_exact_mut(size[2]).enumerate() {
                    let factor = weight * exp[0][i / size[1]] * exp[1][i % size[1]];
                    if factor.abs() < 1e-18 {
                        continue;
                    }
                    for (v, z) in row.iter_mut().zip(&exp[2]) {
                        *v += factor * z;
                    }
                }
            }
            for (i, row) in values.chunks_exact_mut(size[2]).enumerate() {
                let x = &powers[0][i / size[1]];
                let y = &powers[1][i % size[1]];
                for &([a, b, c], coefficient) in &poly {
                    let factor = x[a] * y[b] * coefficient;
                    for (k, v) in row.iter_mut().enumerate() {
                        *v += (factor * powers[2][k][c] * radial[i * size[2] + k]) as f32;
                    }
                }
            }
        }
        Ok(Cow::Owned(Grid {
            origin: lo.map(|v| (v * BOHR) as f32),
            axes,
            size,
            values,
        }))
    }
}
