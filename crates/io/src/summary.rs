//! A streaming observer: even lines consumed inside geometry/mode tables retain their true
//! source numbers. Only selected metadata/results are retained, never the whole log.

use molviz_core::{SourceSpan, SummaryBlock, SummaryEntry};

use crate::Format;

pub(crate) struct LogSummary {
    format: Format,
    blocks: Vec<SummaryBlock>,
    job: usize,
    metadata: Option<usize>,
    energy: Option<usize>,
    thermo: Option<usize>,
    route: Option<(usize, usize)>,
}

impl LogSummary {
    pub(crate) fn new(format: Format) -> Self {
        Self { format, blocks: Vec::new(), job: 1, metadata: None, energy: None, thermo: None, route: None }
    }

    pub(crate) fn finish(self) -> Vec<SummaryBlock> {
        self.blocks
    }

    fn block(&mut self, title: &str) -> usize {
        let index = self.blocks.len();
        self.blocks.push(SummaryBlock {
            title: format!("Job {} · {title}", self.job),
            entries: Vec::new(),
            source: SourceSpan::default(),
        });
        index
    }

    fn add(&mut self, block: usize, label: &str, value: &str, unit: &str, line: u64) {
        let entry = SummaryEntry {
            label: label.into(), value: value.into(), unit: unit.into(),
            source: SourceSpan { start_line: line, end_line: line },
        };
        let block = &mut self.blocks[block];
        if let Some(old) = block.entries.iter_mut().find(|e| e.label == label) {
            *old = entry;
        } else {
            block.entries.push(entry);
        }
        Self::update_span(block);
    }

    fn update_span(block: &mut SummaryBlock) {
        block.source = SourceSpan {
            start_line: block.entries.iter().map(|e| e.source.start_line).min().unwrap_or(0),
            end_line: block.entries.iter().map(|e| e.source.end_line).max().unwrap_or(0),
        };
    }

    fn metadata(&mut self, label: &str, value: &str, line: u64) {
        let index = match self.metadata { Some(i) => i, None => {
            let i = self.block("Metadata"); self.metadata = Some(i); i
        }};
        self.add(index, label, value, "", line);
    }

    fn thermochemistry(&mut self, label: &str, value: &str, unit: &str, line: u64) {
        let index = match self.thermo { Some(i) => i, None => {
            let i = self.block("Thermochemistry"); self.thermo = Some(i); i
        }};
        self.add(index, label, value, unit, line);
    }

    pub(crate) fn observe(&mut self, line: &str, number: u64) {
        let text = line.trim();
        let boundary = match self.format {
            Format::Gaussian => text.starts_with("Link1:") || text.starts_with("--Link1--"),
            Format::Orca => text.strip_prefix("JOB NUMBER")
                .or_else(|| text.strip_prefix("COMPOUND JOB"))
                .is_some_and(|rest| rest.split_whitespace().next() != Some("1")),
            _ => false,
        };
        if boundary {
            if self.metadata.is_some() || self.energy.is_some() || self.thermo.is_some() {
                self.job += 1;
            }
            self.metadata = None;
            self.energy = None;
            self.thermo = None;
            self.route = None;
            return;
        }
        if let Some((block, entry)) = self.route {
            if !text.is_empty() && !text.starts_with("---") {
                let entry = &mut self.blocks[block].entries[entry];
                entry.value.push(' ');
                entry.value.push_str(text);
                entry.source.end_line = number;
                Self::update_span(&mut self.blocks[block]);
                return;
            }
            self.route = None;
        }
        match self.format {
            Format::Gaussian => self.gaussian(text, number),
            Format::Orca => self.orca(text, number),
            _ => {}
        }
    }

    fn final_energy(&mut self, label: &str, value: &str, number: u64) {
        let Some(value) = numeric_token(value) else { return };
        let index = match self.energy { Some(i) => i, None => {
            let i = self.block("Final energy"); self.energy = Some(i); i
        }};
        self.add(index, label, value, "hartree", number);
    }

    fn gaussian(&mut self, text: &str, number: u64) {
        if text.starts_with("Gaussian ") && text.contains("Rev") {
            self.metadata("Program", text, number);
        } else if text.starts_with('#') {
            self.metadata("Route", text, number);
            let block = self.metadata.expect("metadata inserted");
            let entry = self.blocks[block].entries.iter().position(|e| e.label == "Route").unwrap();
            self.route = Some((block, entry));
        } else if let Some(rest) = text.strip_prefix('%') {
            if let Some((label, value)) = rest.split_once('=') {
                self.metadata(label.trim(), value.trim(), number);
            }
        } else if text.starts_with("Charge") && text.contains("Multiplicity") {
            if let Some((charge, multiplicity)) = text.split_once("Multiplicity") {
                if let Some(value) = charge.split_once('=').map(|(_, v)| v.trim()) {
                    self.metadata("Charge", value, number);
                }
                if let Some(value) = multiplicity.split_once('=').map(|(_, v)| v.trim()) {
                    self.metadata("Multiplicity", value, number);
                }
            }
        } else if let Some(rest) = text.strip_prefix("SCF Done:") {
            if let Some((_, value)) = rest.split_once('=') {
                self.final_energy("Final SCF energy", value, number);
            }
        } else if text.contains("- Thermochemistry -") {
            self.thermo = None;
        } else if text.starts_with("Temperature") && text.contains("Kelvin") {
            if let Some(value) = numeric_token(text.trim_start_matches("Temperature")) {
                self.thermochemistry("Temperature", value, "K", number);
            }
            if let Some((_, rest)) = text.split_once("Pressure") {
                if let Some(value) = numeric_token(rest) {
                    self.thermochemistry("Pressure", value, "atm", number);
                }
            }
        } else if text.starts_with("Normal termination") || text.starts_with("Error termination") {
            self.metadata("Termination", text, number);
        } else if text.starts_with("Job cpu time:") || text.starts_with("Elapsed time:") {
            if let Some((label, value)) = text.split_once(':') {
                self.metadata(label, value.trim(), number);
            }
        } else if let Some(rest) = text.strip_prefix("Stoichiometry") {
            self.metadata("Stoichiometry", rest.trim(), number);
        } else if let Some(rest) = text.strip_prefix("Standard basis:") {
            self.metadata("Basis", rest.trim(), number);
        } else {
            for label in [
                "Zero-point correction", "Thermal correction to Energy", "Thermal correction to Enthalpy",
                "Thermal correction to Gibbs Free Energy", "Sum of electronic and zero-point Energies",
                "Sum of electronic and thermal Energies", "Sum of electronic and thermal Enthalpies",
                "Sum of electronic and thermal Free Energies",
            ] {
                if let Some(rest) = text.strip_prefix(label) {
                    if let Some(value) = rest.split_once('=').and_then(|(_, v)| numeric_token(v)) {
                        self.thermochemistry(label, value, "hartree", number);
                    }
                    break;
                }
            }
        }
    }

    fn orca(&mut self, text: &str, number: u64) {
        if text.starts_with("Program Version") {
            self.metadata("Program", text, number);
        } else if let Some(rest) = text.strip_prefix("FINAL SINGLE POINT ENERGY") {
            self.final_energy("Final single point energy", rest, number);
        } else if text.starts_with("THERMOCHEMISTRY AT") {
            self.thermo = None;
            if let Some(value) = text.strip_prefix("THERMOCHEMISTRY AT").and_then(|s| s.split_whitespace().next()) {
                let value = value.trim_end_matches('K');
                if is_number(value) {
                    self.thermochemistry("Temperature", value, "K", number);
                }
            }
        } else if text.contains("ORCA TERMINATED NORMALLY") || text.contains("ORCA finished by error termination") {
            self.metadata("Termination", text.trim_matches('*').trim(), number);
        } else if let Some(rest) = text.strip_prefix("TOTAL RUN TIME:") {
            self.metadata("Total run time", rest.trim(), number);
        } else if let Some((_, input)) = text.split_once('>').filter(|_| text.starts_with('|')) {
            let input = input.trim();
            if input.starts_with('!') {
                self.metadata("Keywords", input, number);
            } else if let Some(rest) = input.strip_prefix("* xyz ").or_else(|| input.strip_prefix("* xyzfile ")) {
                let mut fields = rest.split_whitespace();
                if let Some(charge) = fields.next() { self.metadata("Charge", charge, number); }
                if let Some(multiplicity) = fields.next() { self.metadata("Multiplicity", multiplicity, number); }
            }
        } else {
            for label in ["Total Charge", "Multiplicity", "Number of atoms", "Number of basis functions"] {
                if let Some(rest) = text.strip_prefix(label) {
                    if let Some(value) = numeric_token(rest) { self.metadata(label, value, number); }
                    return;
                }
            }
            for (label, unit) in [
                ("Electronic energy", "hartree"), ("Zero point energy", "hartree"), ("Thermal vibrational correction", "hartree"),
                ("Thermal rotational correction", "hartree"), ("Thermal translational correction", "hartree"),
                ("Total thermal energy", "hartree"), ("Thermal Enthalpy correction", "hartree"),
                ("Total Enthalpy", "hartree"), ("Final entropy term", "hartree"),
                ("Total entropy correction", "hartree"),
                ("Final Gibbs free energy", "hartree"), ("G-E(el)", "hartree"),
                ("Temperature", "K"), ("Pressure", "atm"),
            ] {
                if let Some(rest) = text.strip_prefix(label) {
                    // Temperature and pressure outside a thermochemistry section may describe
                    // other algorithms; do not invent a thermochemistry block for them.
                    if matches!(label, "Temperature" | "Pressure") && self.thermo.is_none() { return; }
                    if let Some(value) = numeric_token(rest) {
                        self.thermochemistry(label, value, unit, number);
                    }
                    return;
                }
            }
        }
    }
}

fn is_number(text: &str) -> bool {
    text.replace(['D', 'd'], "E").parse::<f64>().is_ok_and(f64::is_finite)
}

fn numeric_token(text: &str) -> Option<&str> {
    text.split_whitespace().find(|token| is_number(token))
}
