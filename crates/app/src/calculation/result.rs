use super::*;
use molviz_core::{Frame, SourceError, SourceSpan, SummaryEntry};
use std::io::{BufRead, BufReader};
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum ResultView {
    #[default]
    Structure,
    Optimization,
    Orbitals,
    Frequencies,
}

pub struct Output {
    directory: WorkDir,
    pub input: Input,
    pub options: Options,
    pub energy: f64,
    pub gap: Option<f64>,
    pub free_energy: Option<f64>,
    pub charges: Vec<f32>,
    pub optimized: Option<Input>,
    pub warnings: Vec<String>,
}

fn property(log: &str, name: &str) -> Option<f64> {
    log.lines().rev().find_map(|line| {
        line.trim_start()
            .strip_prefix('|')?
            .trim_start()
            .strip_prefix(name)?
            .split_ascii_whitespace()
            .next()?
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite())
    })
}

fn parse_file(path: &Path) -> Result<CalcResult, String> {
    let file = File::open(path).map_err(|e| e.to_string())?;
    molviz_io::open(Box::new(file)).map_err(|e| e.to_string())
}

impl Input {
    /// Companion formats can round coordinates differently from XYZ.
    fn matches_positions(&self, positions: &[[f32; 3]]) -> bool {
        positions.len() == self.atom_count()
            && positions
                .iter()
                .zip(&self.positions)
                .all(|(&a, &b)| Vec3::from(a).abs_diff_eq(Vec3::from(b), 1e-3))
    }
}

impl Output {
    pub(super) fn read(
        directory: WorkDir,
        input: Input,
        options: Options,
        log: &str,
    ) -> Result<Self, String> {
        let energy =
            property(log, "TOTAL ENERGY").ok_or("xTB did not report a finite total energy")?;
        let root = &directory.0;
        let mut warnings = Vec::new();
        let optimized = if !options.optimize {
            None
        } else if !root.join(".xtboptok").is_file() || !root.join("xtbopt.xyz").is_file() {
            warnings.push("Optimization did not converge. No geometry will be applied.".into());
            None
        } else {
            let mut data = parse_file(&root.join("xtbopt.xyz"))?;
            let positions = data
                .trajectory
                .read_frame(0)
                .map_err(|e| e.to_string())?
                .positions;
            let final_frame = Input {
                elements: data.topology.elements,
                positions,
            };
            final_frame.validate()?;
            if final_frame.elements != input.elements {
                return Err("xTB changed the atom order".into());
            }
            Some(final_frame)
        };
        for (requested, file) in [
            (options.frequencies, "g98.out"),
            (options.orbitals, "molden.input"),
            (options.optimize, "xtbopt.log"),
        ] {
            if requested && !root.join(file).is_file() {
                warnings.push(format!("Missing xTB output: {file}"));
            }
        }
        let charges = fs::read_to_string(root.join("charges"))
            .ok()
            .and_then(|text| {
                text.split_ascii_whitespace()
                    .map(|n| n.parse::<f32>().ok().filter(|v| v.is_finite()))
                    .collect::<Option<Vec<f32>>>()
            })
            .filter(|charges| charges.len() == input.atom_count())
            .unwrap_or_default();
        let gap = property(log, "HOMO-LUMO GAP");
        let free_energy = property(log, "TOTAL FREE ENERGY");
        Ok(Self {
            directory,
            input,
            options,
            energy,
            gap,
            free_energy,
            charges,
            optimized,
            warnings,
        })
    }

    pub fn has(&self, view: ResultView) -> bool {
        let root = &self.directory.0;
        match view {
            ResultView::Structure => true,
            ResultView::Optimization => self.options.optimize && root.join("xtbopt.log").is_file(),
            ResultView::Orbitals => self.options.orbitals && root.join("molden.input").is_file(),
            ResultView::Frequencies => self.options.frequencies && root.join("g98.out").is_file(),
        }
    }

    /// One viewer document for the whole run. Only load the wavefunction
    /// when first displaying orbitals: it can be much larger than the geometry.
    pub fn open_in_viewer(self: &Arc<Self>, source: &Viewer) -> Result<Viewer, String> {
        let root = &self.directory.0;
        let name = self.options.method.label();
        let geometry = self.optimized.as_ref().unwrap_or(&self.input);
        let mut data = parse_file(&root.join(if self.optimized.is_some() {
            "xtbopt.xyz"
        } else {
            "input.xyz"
        }))?;
        if data.topology.elements != geometry.elements {
            return Err("Unexpected atoms in xTB result".into());
        }

        data.companion_notes.clone_from(&self.warnings);
        let mut final_frame = 0;
        let converged = !self.options.optimize || self.optimized.is_some();
        data.energies = converged.then(|| vec![self.energy]);
        if self.has(ResultView::Optimization) {
            match self.steps(geometry) {
                Ok((path, index)) => {
                    final_frame = index;
                    data.trajectory = path.trajectory;
                    data.energies = path.energies;
                    data.sections = path.sections;
                }
                Err(message) => data
                    .companion_notes
                    .push(format!("Optimization: {message}")),
            }
        }
        // The final structure and its properties have their own stationary section.
        // Stepping through an optimization must not animate the final orbitals.
        data.sections.insert(
            0,
            Section::Frames(FrameSet {
                kind: FrameSetKind::Geometries,
                frames: vec![final_frame],
            }),
        );
        if !self.charges.is_empty() && converged {
            data.charges = vec![ChargeSet {
                scheme: name.into(),
                frame: Some(final_frame),
                charges: self.charges.clone(),
            }];
        }
        if self.has(ResultView::Frequencies) {
            match self.modes(geometry, final_frame) {
                Ok(modes) => data.sections.push(Section::Vibrations(modes)),
                Err(message) => data.companion_notes.push(format!("Frequencies: {message}")),
            }
        }
        if let Ok(file) = File::open(root.join("run.log")) {
            data.source = Some(molviz_io::text_source(Box::new(file)));
            data.summary = report_summary(&root.join("run.log"));
        }

        let mut viewer = Viewer::new();
        viewer.show(name, Ok(data));
        let Some(molecule) = viewer.molecule.as_mut() else {
            return Err(viewer
                .error
                .take()
                .unwrap_or_else(|| "Cannot open xTB result".into()));
        };
        molecule.calculation = Some(Document {
            output: Arc::clone(self),
            view: ResultView::Structure,
            has_orbitals: self.has(ResultView::Orbitals),
            final_frame,
            last_step: None,
            last_mode: Some(0),
        });
        viewer.inherit_view(source);
        if !self.options.optimize {
            let initial = if viewer.has_calculation_view(ResultView::Orbitals) {
                ResultView::Orbitals
            } else if viewer.has_calculation_view(ResultView::Frequencies) {
                ResultView::Frequencies
            } else {
                ResultView::Structure
            };
            // A bad optional property should never prevent access to the run or its files.
            if let Err(message) = viewer.set_calculation_view(initial) {
                viewer.error = Some(message);
            }
        }
        Ok(viewer)
    }

    fn steps(&self, geometry: &Input) -> Result<(CalcResult, usize), String> {
        let mut path = parse_file(&self.directory.0.join("xtbopt.log"))?;
        if path.topology.elements != geometry.elements {
            return Err("Unexpected atom order".into());
        }
        let count = path.trajectory.num_frames();
        let last = count.checked_sub(1).ok_or("Missing steps")?;
        let frame = path
            .trajectory
            .read_frame(last)
            .map_err(|e| e.to_string())?;
        let energies = path.energies.get_or_insert_with(|| vec![f64::NAN; count]);
        let index = if frame.positions == geometry.positions {
            if self.optimized.is_some() {
                energies[last] = self.energy;
            }
            last
        } else {
            // A truncated optimization log can lack the final .xyz geometry.
            // Keep the extra geometry out of the steps and the energy graph.
            path.trajectory = Box::new(WithFinalFrame {
                steps: path.trajectory,
                geometry: Frame::new(geometry.positions.clone()),
            });
            energies.push(if self.optimized.is_some() {
                self.energy
            } else {
                f64::NAN
            });
            count
        };
        path.sections = vec![Section::Frames(FrameSet {
            kind: FrameSetKind::Optimization,
            frames: (0..count).collect(),
        })];
        Ok((path, index))
    }

    fn modes(&self, geometry: &Input, frame: usize) -> Result<Vibrations, String> {
        let data = parse_file(&self.directory.0.join("g98.out"))?;
        if data.topology.elements != geometry.elements {
            return Err("Unexpected atom order".into());
        }
        let mut vibrations = data
            .sections
            .into_iter()
            .find_map(|s| match s {
                Section::Vibrations(v) if !v.modes.is_empty() => Some(v),
                _ => None,
            })
            .ok_or("No vibrational modes")?;
        // g98.out prints fewer decimal places. Use the full precision geometry
        // after verifying that these modes belong to the same structure.
        if !geometry.matches_positions(&vibrations.positions) {
            return Err("Geometry differs from the calculated structure".into());
        }
        vibrations.positions.clone_from(&geometry.positions);
        vibrations.frame = Some(frame);
        for mode in &mut vibrations.modes {
            // xTB's Gaussian-compatible report emits placeholder Raman zeroes.
            mode.raman_activity = None;
        }
        Ok(vibrations)
    }

    fn orbitals(&self) -> Result<volume::Fields, String> {
        let text =
            fs::read_to_string(self.directory.0.join("molden.input")).map_err(|e| e.to_string())?;
        let mut data = molviz_io::open_xtb_molden(&text).map_err(|e| e.to_string())?;
        let geometry = self.optimized.as_ref().unwrap_or(&self.input);
        let coordinates = data.trajectory.read_frame(0).map_err(|e| e.to_string())?;
        if data.topology.elements != geometry.elements
            || !geometry.matches_positions(&coordinates.positions)
        {
            return Err("Orbital geometry differs from the calculated structure".into());
        }
        Ok(volume::Fields::new(
            "xTB",
            data.volume.ok_or("Missing orbitals")?,
        ))
    }

    /// Keep the native files untouched. A tagged copy carries the normalization
    /// convention when reopened independently in Molviz.
    pub fn export(&self, folder: &Path) -> Result<PathBuf, String> {
        let out = create_subdir(folder, "xTB")?;
        for entry in fs::read_dir(&self.directory.0).map_err(|e| e.to_string())? {
            let entry = entry.map_err(|e| e.to_string())?;
            if !entry.file_type().map_err(|e| e.to_string())?.is_file() {
                continue;
            }
            fs::copy(entry.path(), out.join(entry.file_name())).map_err(|e| e.to_string())?;
        }
        if self.has(ResultView::Orbitals) {
            let data = fs::read_to_string(out.join("molden.input")).map_err(|e| e.to_string())?;
            let tagged = data.replacen("[Title]", "[Title]\nMolviz xTB", 1);
            fs::write(out.join("orbitals.molden"), tagged).map_err(|e| e.to_string())?;
        }
        Ok(out)
    }
}

/// Geometry, selections, charges and volumes belong to one ordinary viewer.
/// Keep the directory alive even if another calculation becomes the latest.
pub(crate) struct Document {
    output: Arc<Output>,
    view: ResultView,
    has_orbitals: bool,
    pub(crate) final_frame: usize,
    last_step: Option<usize>,
    last_mode: Option<usize>,
}

struct WithFinalFrame {
    steps: Box<dyn TrajectorySource>,
    geometry: Frame,
}

impl TrajectorySource for WithFinalFrame {
    fn num_atoms(&self) -> usize {
        self.steps.num_atoms()
    }
    fn num_frames(&self) -> usize {
        self.steps.num_frames() + 1
    }
    fn read_frame(&mut self, index: usize) -> Result<Frame, SourceError> {
        if index == self.steps.num_frames() {
            Ok(self.geometry.clone())
        } else {
            self.steps.read_frame(index)
        }
    }
}

/// Preserve line numbers and printed precision for the normal source navigator.
fn report_summary(path: &Path) -> Vec<SummaryBlock> {
    let Ok(file) = File::open(path) else {
        return vec![];
    };
    let metrics = [
        ("TOTAL ENERGY", "Energy", "Eh"),
        ("HOMO-LUMO GAP", "HOMO–LUMO", "eV"),
        ("TOTAL FREE ENERGY", "Free energy", "Eh"),
    ];
    let mut last = [None, None, None];
    for (index, line) in BufReader::new(file)
        .split(b'\n')
        .map_while(Result::ok)
        .enumerate()
    {
        let Ok(line) = std::str::from_utf8(&line) else {
            continue;
        };
        let Some(row) = line.trim_start().strip_prefix('|') else {
            continue;
        };
        for (i, (key, label, unit)) in metrics.iter().copied().enumerate() {
            if let Some(value) = row
                .trim_start()
                .strip_prefix(key)
                .and_then(|v| v.split_ascii_whitespace().next())
                && value.parse::<f64>().is_ok_and(f64::is_finite)
            {
                let line = index as u64 + 1;
                last[i] = Some(SummaryEntry {
                    label: label.to_owned(),
                    value: value.to_owned(),
                    unit: unit.to_owned(),
                    source: SourceSpan {
                        start_line: line,
                        end_line: line,
                    },
                });
            }
        }
    }
    let entries: Vec<_> = last.into_iter().flatten().collect();
    let Some(start_line) = entries.iter().map(|e| e.source.start_line).min() else {
        return vec![];
    };
    let end_line = entries
        .iter()
        .map(|e| e.source.end_line)
        .max()
        .unwrap_or(start_line);
    vec![SummaryBlock {
        title: "xTB".into(),
        entries,
        source: SourceSpan {
            start_line,
            end_line,
        },
    }]
}

impl Viewer {
    fn calculation_document(&self) -> Option<&Document> {
        self.molecule.as_ref()?.calculation.as_ref()
    }

    pub fn calculation(&self) -> Option<&Arc<Output>> {
        self.calculation_document().map(|doc| &doc.output)
    }

    pub fn calculation_view(&self) -> Option<ResultView> {
        self.calculation_document().map(|doc| doc.view)
    }

    fn calculation_section(&self, view: ResultView) -> Option<usize> {
        let doc = self.calculation_document()?;
        match view {
            ResultView::Structure => Some(0),
            ResultView::Orbitals => doc.has_orbitals.then_some(0),
            ResultView::Optimization => self.sections().iter().position(|section| {
                matches!(section, Section::Frames(s) if s.kind == FrameSetKind::Optimization)
            }),
            ResultView::Frequencies => self.sections().iter().position(|section| {
                matches!(section, Section::Vibrations(_))
            }),
        }
    }

    pub fn has_calculation_view(&self, view: ResultView) -> bool {
        self.calculation_section(view).is_some()
    }

    pub fn set_calculation_view(&mut self, view: ResultView) -> Result<(), String> {
        let section = self
            .calculation_section(view)
            .ok_or("This output is unavailable")?;
        let previous = self.calculation_view().ok_or("No calculation")?;
        if view == previous {
            return Ok(());
        }
        let molecule = self.molecule.as_mut().unwrap();
        let doc = molecule.calculation.as_mut().unwrap();
        let first_orbital = view == ResultView::Orbitals && molecule.volume.is_none();
        if first_orbital {
            // Complete the fallible read before leaving the current section.
            let fields = doc.output.orbitals()?;
            self.volume_display.reset(Some(&fields));
            molecule.volume = Some(fields);
        }
        match previous {
            ResultView::Optimization => doc.last_step = Some(molecule.frame),
            ResultView::Frequencies => doc.last_mode = molecule.mode.as_ref().map(|(i, _)| *i),
            _ => {}
        }
        doc.view = view;
        let (step, mode) = (doc.last_step, doc.last_mode);
        self.load_section(section);
        match view {
            ResultView::Frequencies => self.set_mode(mode),
            ResultView::Optimization => {
                if let Some(step) = step {
                    self.set_frame(step);
                }
            }
            ResultView::Orbitals => {
                if first_orbital {
                    // A frontal view of a p orbital can hide both its other lobe and the molecule.
                    if self.camera.rotation == glam::Quat::IDENTITY {
                        self.camera.rotate(1.05, 0.43);
                    }
                    if self.style() == AtomStyle::Spacefill {
                        self.set_style(AtomStyle::BallAndStick);
                    }
                }
                let mut options = self.volume_options();
                options.style = self.appearance.surface.unwrap_or(SurfaceStyle {
                    opacity: 0.58,
                    ..Default::default()
                });
                self.set_volume_options(options);
            }
            ResultView::Structure => {}
        }
        if previous == ResultView::Orbitals || view == ResultView::Orbitals {
            self.volume_display.dirty = true;
            if first_orbital
                || self
                    .fitted
                    .as_ref()
                    .is_some_and(|fit| fit.camera == self.camera)
            {
                self.reset_view();
            }
        }
        self.error = None;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn metrics_use_the_final_summary_and_skip_malformed_values() {
        let log = "| TOTAL ENERGY   -89.0 Eh |\n| TOTAL ENERGY  -91.5 Eh |\n  | TOTAL FREE ENERGY   -91.25 Eh  |\n| HOMO-LUMO GAP nan eV |";
        assert_eq!(property(log, "TOTAL ENERGY"), Some(-91.5));
        assert_eq!(property(log, "TOTAL FREE ENERGY"), Some(-91.25));
        assert_eq!(property(log, "HOMO-LUMO GAP"), None);
    }
}
