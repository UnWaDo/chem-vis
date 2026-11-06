//! Units the user can choose for energies and spectra.

use molviz_core::KCAL_PER_HARTREE;

/// Electron volts times nanometres.
pub const EV_NM: f64 = 1_239.841_98;
/// Wavenumbers in cm-1 per electron volt.
pub const CM_PER_EV: f64 = 8_065.544;

/// For differences of energy, as in plots of optimizations and scans.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum EnergyUnit {
    Hartree,
    #[default]
    KcalMol,
    KjMol,
    Ev,
    Wavenumber,
}

impl EnergyUnit {
    pub const ALL: [Self; 5] = [
        Self::Hartree,
        Self::KcalMol,
        Self::KjMol,
        Self::Ev,
        Self::Wavenumber,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Hartree => "Eh",
            Self::KcalMol => "kcal/mol",
            Self::KjMol => "kJ/mol",
            Self::Ev => "eV",
            Self::Wavenumber => "cm-1",
        }
    }

    pub fn from_label(label: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|unit| unit.label() == label)
    }

    pub fn per_hartree(self) -> f64 {
        match self {
            Self::Hartree => 1.0,
            Self::KcalMol => KCAL_PER_HARTREE,
            Self::KjMol => 2_625.499_64,
            Self::Ev => 27.211_386_2,
            Self::Wavenumber => 219_474.631,
        }
    }

    /// Decimals that show a difference of energy to about 0.01 kcal/mol.
    pub fn decimals(self) -> usize {
        match self {
            Self::Hartree => 6,
            Self::KcalMol | Self::KjMol => 2,
            Self::Ev => 4,
            Self::Wavenumber => 1,
        }
    }

    /// "1.23 kcal/mol" for a difference given in hartree.
    pub fn format(self, hartree: f64) -> String {
        let decimals = self.decimals();
        format!(
            "{:.decimals$} {}",
            hartree * self.per_hartree(),
            self.label()
        )
    }
}

/// The axis of a UV-Vis spectrum.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum UvAxis {
    #[default]
    Wavelength,
    Wavenumber,
    Energy,
}

impl UvAxis {
    pub const ALL: [Self; 3] = [Self::Wavelength, Self::Wavenumber, Self::Energy];

    pub fn label(self) -> &'static str {
        match self {
            Self::Wavelength => "wavelength, nm",
            Self::Wavenumber => "wavenumber, cm-1",
            Self::Energy => "energy, eV",
        }
    }

    pub fn unit(self) -> &'static str {
        match self {
            Self::Wavelength => "nm",
            Self::Wavenumber => "cm-1",
            Self::Energy => "eV",
        }
    }

    pub fn from_unit(unit: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|axis| axis.unit() == unit)
    }

    pub fn of_ev(self, ev: f64) -> f64 {
        match self {
            Self::Wavelength => EV_NM / ev,
            Self::Wavenumber => ev * CM_PER_EV,
            Self::Energy => ev,
        }
    }

    pub fn to_ev(self, value: f64) -> f64 {
        match self {
            Self::Wavelength => EV_NM / value,
            Self::Wavenumber => value / CM_PER_EV,
            Self::Energy => value,
        }
    }
}

/// The axis of an IR spectrum.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum IrAxis {
    /// Falling to the right, as IR spectra are drawn.
    #[default]
    Wavenumber,
    Wavelength,
}

impl IrAxis {
    pub const ALL: [Self; 2] = [Self::Wavenumber, Self::Wavelength];

    pub fn label(self) -> &'static str {
        match self {
            Self::Wavenumber => "wavenumber, cm-1",
            Self::Wavelength => "wavelength, µm",
        }
    }

    pub fn unit(self) -> &'static str {
        match self {
            Self::Wavenumber => "cm-1",
            Self::Wavelength => "µm",
        }
    }

    pub fn from_unit(unit: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|axis| axis.unit() == unit)
    }

    /// From a wavenumber in cm-1, and back: the conversion is its own inverse.
    pub fn convert(self, value: f64) -> f64 {
        match self {
            Self::Wavenumber => value,
            Self::Wavelength => 1e4 / value,
        }
    }

    pub fn decimals(self) -> usize {
        match self {
            Self::Wavenumber => 1,
            Self::Wavelength => 3,
        }
    }
}

/// Round values between `low` and `high` for an axis, about `count` of them.
pub fn nice_ticks(low: f64, high: f64, count: usize) -> Vec<f64> {
    let (low, high) = (low.min(high), low.max(high));
    let span = high - low;
    if !span.is_finite() || span <= 0.0 {
        return vec![low];
    }
    let rough = span / count.max(1) as f64;
    let magnitude = 10f64.powf(rough.log10().floor());
    let step = [1.0, 2.0, 2.5, 5.0, 10.0]
        .into_iter()
        .map(|f| f * magnitude)
        .find(|&step| step >= rough)
        .unwrap_or(10.0 * magnitude);
    let mut ticks = Vec::new();
    let mut tick = (low / step).ceil() * step;
    while tick <= high + step * 1e-9 {
        // No "-0".
        ticks.push(if tick.abs() < step * 1e-9 { 0.0 } else { tick });
        tick += step;
    }
    ticks
}

/// A tick value with as many decimals as its step needs.
pub fn tick_label(value: f64, ticks: &[f64]) -> String {
    let step = match ticks {
        [a, b, ..] => (b - a).abs(),
        _ => value.abs().max(1.0),
    };
    let half = f64::from(u8::from(step_has_half(step)));
    let decimals = (half - step.log10().floor()).max(0.0) as usize;
    format!("{value:.decimals$}")
}

/// Whether a step like 2.5 or 0.25 needs one more decimal than its magnitude.
fn step_has_half(step: f64) -> bool {
    let scaled = step / 10f64.powf(step.log10().floor());
    (scaled - 2.5).abs() < 1e-6
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn energies_convert() {
        assert_eq!(EnergyUnit::KcalMol.format(0.001), "0.63 kcal/mol");
        assert_eq!(EnergyUnit::Ev.format(1.0), "27.2114 eV");
        assert_eq!(EnergyUnit::from_label("kJ/mol"), Some(EnergyUnit::KjMol));
    }

    #[test]
    fn spectral_axes_convert_both_ways() {
        for axis in UvAxis::ALL {
            assert!((axis.to_ev(axis.of_ev(3.1)) - 3.1).abs() < 1e-9);
        }
        assert!((UvAxis::Wavelength.of_ev(3.0) - 413.28).abs() < 0.01);
        assert!((IrAxis::Wavelength.convert(1000.0) - 10.0).abs() < 1e-12);
    }

    #[test]
    fn ticks_are_round() {
        assert_eq!(nice_ticks(0.0, 10.0, 5), [0.0, 2.0, 4.0, 6.0, 8.0, 10.0]);
        assert_eq!(nice_ticks(-0.3, 0.3, 3), [-0.2, 0.0, 0.2]);
        assert_eq!(
            nice_ticks(200.0, 450.0, 5),
            [200.0, 250.0, 300.0, 350.0, 400.0, 450.0]
        );
        let ticks = nice_ticks(0.0, 1.0, 4);
        assert_eq!(ticks, [0.0, 0.25, 0.5, 0.75, 1.0]);
        assert_eq!(tick_label(0.25, &ticks), "0.25");
        assert_eq!(tick_label(300.0, &[200.0, 250.0]), "300");
        assert_eq!(nice_ticks(5.0, 5.0, 4), [5.0]);
    }
}
