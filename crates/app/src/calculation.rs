//! Desktop-only, local xTB calculations. Each job owns a private working
//! directory and a child process. User file names never become CLI arguments.
use super::*;
use std::fmt::Write as _;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::process::{Child, Command, Stdio};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

mod result;
pub(crate) use result::Document;
pub use result::{Output, ResultView};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Method {
    Gfn1,
    #[default]
    Gfn2,
}

impl Method {
    pub fn label(self) -> &'static str {
        match self {
            Self::Gfn1 => "GFN1-xTB",
            Self::Gfn2 => "GFN2-xTB",
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Options {
    pub method: Method,
    pub optimize: bool,
    pub orbitals: bool,
    pub frequencies: bool,
    pub charge: i32,
    /// Number of unpaired electrons. None uses the lowest spin consistent with parity.
    pub unpaired: Option<u32>,
    pub threads: usize,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            method: Method::Gfn2,
            optimize: false,
            orbitals: false,
            frequencies: false,
            charge: 0,
            unpaired: None,
            threads: available_threads().min(4),
        }
    }
}

pub fn available_threads() -> usize {
    std::thread::available_parallelism().map_or(1, usize::from)
}

impl Options {
    fn task(self) -> &'static str {
        match (self.optimize, self.frequencies) {
            (false, false) => "--sp",
            (true, false) => "--opt",
            (false, true) => "--hess",
            (true, true) => "--ohess",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Input {
    pub(crate) elements: Vec<Element>,
    pub(crate) positions: Vec<[f32; 3]>,
}

impl Viewer {
    /// The reference geometry, or the pose explicitly held with Pause.
    pub fn calculation_input(&self) -> Result<Input, String> {
        let m = self.molecule.as_ref().ok_or("Open a molecule first")?;
        if m.cell.is_some() {
            return Err("This calculation is for an isolated molecule. Open the structure in Edit to use an isolated copy without the cell.".into());
        }
        Ok(Input {
            elements: m.topology.elements.clone(),
            positions: self.snapshot_positions(),
        })
    }
}

impl Input {
    pub fn atom_count(&self) -> usize {
        self.elements.len()
    }

    pub fn lowest_spin(&self, charge: i32) -> u32 {
        (self.elements.iter().map(|e| i64::from(e.0)).sum::<i64>() - i64::from(charge))
            .rem_euclid(2) as u32
    }

    /// Check once on taking the snapshot, including coordinates that xTB cannot use.
    pub fn validate(&self) -> Result<(), String> {
        if self.elements.is_empty() || self.elements.len() != self.positions.len() {
            return Err("Choose a structure with atoms".into());
        }
        let mut occupied = std::collections::HashSet::new();
        for (i, (&element, &position)) in self.elements.iter().zip(&self.positions).enumerate() {
            if !(1..=86).contains(&element.0) {
                return Err(format!(
                    "Atom {} ({}) is outside the H–Rn range of GFN-xTB",
                    i + 1,
                    element.symbol()
                ));
            }
            if !Vec3::from(position).is_finite() {
                return Err(format!("Atom {} has invalid coordinates", i + 1));
            }
            if !occupied.insert(position.map(|v| (v * 10000.).round() as i64)) {
                return Err(format!("Atom {} overlaps another atom", i + 1));
            }
        }
        Ok(())
    }

    pub fn spin(&self, options: Options) -> Result<u32, String> {
        let electrons =
            self.elements.iter().map(|e| i64::from(e.0)).sum::<i64>() - i64::from(options.charge);
        if electrons <= 0 {
            return Err("The charge leaves no electrons".into());
        }
        let unpaired = options.unpaired.unwrap_or((electrons % 2) as u32);
        if i64::from(unpaired) > electrons || (electrons - i64::from(unpaired)) % 2 != 0 {
            return Err(format!(
                "Unpaired electrons must have the same parity as the electron count ({electrons})"
            ));
        }
        if self.atom_count() < 2 && (options.optimize || options.frequencies) {
            return Err("Optimization and frequencies need at least two atoms".into());
        }
        if options.threads == 0 || options.threads > available_threads() {
            return Err("Invalid thread count".into());
        }
        Ok(unpaired)
    }

    pub fn xyz(&self) -> String {
        let mut xyz = format!("{}\nMolviz\n", self.atom_count());
        for (&e, [x, y, z]) in self.elements.iter().zip(&self.positions) {
            writeln!(xyz, "{} {x:.10} {y:.10} {z:.10}", e.symbol()).unwrap();
        }
        xyz
    }
}

const EXE: &str = if cfg!(windows) { "xtb.exe" } else { "xtb" };

/// Prefer an explicit user choice, then the portable package, then an installed build.
pub fn executable() -> Result<PathBuf, String> {
    if let Some(value) = std::env::var_os("MOLVIZ_XTB").filter(|v| !v.is_empty()) {
        let path = PathBuf::from(value);
        return if path.is_absolute() && path.is_file() {
            Ok(path)
        } else {
            Err(format!("MOLVIZ_XTB must be an absolute path to {EXE}"))
        };
    }
    if let Ok(app) = std::env::current_exe()
        && let Some(base) = app.parent()
    {
        let path = base.join("xtb").join("bin").join(EXE);
        if path.is_file() {
            return Ok(path);
        }
        #[cfg(target_os = "macos")]
        if let Some(contents) = base.parent() {
            let path = contents.join("Resources/xtb/bin/xtb");
            if path.is_file() {
                return Ok(path);
            }
        }
    }
    if let Some(paths) = std::env::var_os("PATH") {
        for base in std::env::split_paths(&paths).filter(|p| p.is_absolute()) {
            let path = base.join(EXE);
            if path.is_file() {
                return Ok(path);
            }
        }
    }
    Err(format!(
        "xTB not found. Keep the xtb folder next to Molviz or set MOLVIZ_XTB to the full path of {EXE}."
    ))
}

/// The handle is created only after an exclusive create. Never take ownership
/// of an existing directory, even if a stale job happens to have the same name.
struct WorkDir(PathBuf);

fn create_subdir(parent: &Path, prefix: &str) -> Result<PathBuf, String> {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    for i in 0..64 {
        let path = parent.join(format!("{prefix}-{stamp}-{}-{i}", std::process::id()));
        match fs::create_dir(&path) {
            Ok(()) => return Ok(path),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("Cannot create the calculation directory: {e}")),
        }
    }
    Err("Cannot allocate a unique calculation directory".into())
}

impl Drop for WorkDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn tail(path: &Path, bytes: u64) -> String {
    let Ok(mut file) = File::open(path) else {
        return String::new();
    };
    if let Ok(meta) = file.metadata() {
        let _ = file.seek(SeekFrom::Start(meta.len().saturating_sub(bytes)));
    }
    let mut buffer = Vec::new();
    let _ = file.take(bytes).read_to_end(&mut buffer);
    String::from_utf8_lossy(&buffer).into_owned()
}

pub struct Job {
    child: Option<Child>,
    directory: Option<WorkDir>,
    input: Input,
    options: Options,
    pub started: Instant,
}

impl Job {
    pub fn start(input: Input, options: Options) -> Result<Self, String> {
        let exe = executable()?;
        Self::with_engine(input, options, &exe)
    }

    fn with_engine(input: Input, options: Options, exe: &Path) -> Result<Self, String> {
        input.validate()?;
        let spin = input.spin(options)?;
        let directory = WorkDir(create_subdir(&std::env::temp_dir(), "molviz-xtb")?);
        let path = &directory.0;
        fs::write(path.join("input.xyz"), input.xyz()).map_err(|e| e.to_string())?;
        let log = File::create(path.join("run.log")).map_err(|e| e.to_string())?;
        let err = File::create(path.join("stderr.log")).map_err(|e| e.to_string())?;
        let mut command = Command::new(exe);
        let gfn = match options.method {
            Method::Gfn1 => "1",
            Method::Gfn2 => "2",
        };
        command
            .current_dir(path)
            .args(["input.xyz", "--gfn", gfn, options.task(), "--chrg"])
            .arg(options.charge.to_string())
            .arg("--uhf")
            .arg(spin.to_string())
            .args(["--json", "--norestart"])
            .env("OMP_NUM_THREADS", options.threads.to_string())
            .env("OMP_STACKSIZE", "512M")
            .env("OPENBLAS_NUM_THREADS", "1")
            .env("MKL_NUM_THREADS", "1")
            .stdin(Stdio::null())
            .stdout(log)
            .stderr(err);
        if options.orbitals {
            command.arg("--molden");
        }
        if let Some(base) = exe.parent().and_then(Path::parent) {
            let data = base.join("share").join("xtb");
            if data.is_dir() {
                command.env("XTBPATH", &data).env("XTBHOME", base);
            }
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        let child = command
            .spawn()
            .map_err(|e| format!("Cannot start {}: {e}", exe.display()))?;
        Ok(Self {
            child: Some(child),
            directory: Some(directory),
            input,
            options,
            started: Instant::now(),
        })
    }

    /// No pipes to block on large output. Poll while the UI continues rendering.
    pub fn poll(&mut self) -> Result<Option<Output>, String> {
        let child = self
            .child
            .as_mut()
            .ok_or("This calculation has already finished")?;
        let Some(status) = child.try_wait().map_err(|e| format!("xTB process: {e}"))? else {
            return Ok(None);
        };
        self.child.take();
        let directory = self.directory.take().ok_or("Missing xTB output")?;
        let log = tail(&directory.0.join("run.log"), 128 * 1024);
        if !status.success() {
            let err = tail(&directory.0.join("stderr.log"), 4096);
            let details = format!("{log}\n{err}")
                .lines()
                .rev()
                .map(str::trim)
                .filter(|s| !s.is_empty() && !s.starts_with('#') && !s.starts_with('-'))
                .take(8)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect::<Vec<_>>()
                .join("\n");
            return Err(format!("xTB failed ({status})\n{details}"));
        }
        Output::read(directory, self.input.clone(), self.options, &log).map(Some)
    }

    pub fn cancel(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        self.cancel();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::time::Duration;

    fn water() -> Input {
        Input {
            elements: vec![Element(8), Element(1), Element(1)],
            positions: vec![[0.; 3], [0.74, 0.58, 0.], [-0.74, 0.58, 0.]],
        }
    }

    fn full() -> Options {
        Options {
            optimize: true,
            frequencies: true,
            orbitals: true,
            threads: available_threads().min(2),
            ..Default::default()
        }
    }

    #[test]
    fn preflight_checks_parity_atoms_and_coordinates() {
        let mut input = water();
        input.validate().unwrap();
        let mut options = full();
        assert_eq!(input.spin(options), Ok(0));
        options.charge = 1;
        assert_eq!(input.spin(options), Ok(1));
        options.unpaired = Some(2);
        assert!(input.spin(options).is_err());
        options.charge = 10;
        assert!(input.spin(options).is_err());
        input.elements[0] = Element(92);
        assert!(input.validate().is_err());
        input.elements[0] = Element::UNKNOWN;
        assert!(input.validate().is_err());
        input = water();
        input.positions[1] = input.positions[0];
        assert!(input.validate().is_err());
        input.positions[1][1] = f32::NAN;
        assert!(input.validate().is_err());
    }

    #[test]
    fn each_job_has_its_own_directory_and_failed_launch_cleans_up() {
        let local = WorkDir(create_subdir(&std::env::temp_dir(), "molviz-check").unwrap());
        let target = local.0.join("missing");
        assert!(Job::with_engine(water(), full(), &target).is_err());
        let a = create_subdir(&local.0, "test").unwrap();
        let b = create_subdir(&local.0, "test").unwrap();
        drop(WorkDir(a.clone()));
        assert!(!a.exists() && b.is_dir());
    }

    #[test]
    fn no_convergence_marker_means_no_applicable_geometry() {
        let dir = WorkDir(create_subdir(&std::env::temp_dir(), "molviz-unconverged").unwrap());
        fs::write(dir.0.join("input.xyz"), water().xyz()).unwrap();
        fs::write(dir.0.join("xtbopt.xyz"), water().xyz()).unwrap();
        fs::write(dir.0.join("charges"), "-0.50 0.25 0.25").unwrap();
        let output =
            Arc::new(Output::read(dir, water(), full(), " | TOTAL ENERGY  -5.0 Eh |").unwrap());
        assert!(output.optimized.is_none());
        assert!(!output.warnings.is_empty());
        let v = output.open_in_viewer(&Viewer::new()).unwrap();
        assert_eq!(v.calculation_input().unwrap(), water());
        assert_eq!(v.energy(), None);
        assert!(v.charge_sets().is_empty());
    }

    #[test]
    fn short_optimization_log_keeps_the_final_geometry_out_of_the_plot() {
        let dir = WorkDir(create_subdir(&std::env::temp_dir(), "molviz-result").unwrap());
        let root = dir.0.clone();
        let log =
            "| TOTAL ENERGY   -4.9 Eh |\n\n | TOTAL ENERGY  -5.0 Eh |\n | HOMO-LUMO GAP  14 eV |\n";
        let input = water();
        let mut step = input.clone();
        step.positions[1][0] += 0.02;
        let mut optimized = step.clone();
        optimized.positions[2][0] -= 0.02;
        fs::write(root.join(".xtboptok"), "").unwrap();
        fs::write(root.join("xtbopt.xyz"), optimized.xyz()).unwrap();
        fs::write(
            root.join("xtbopt.log"),
            format!(
                "{}{}",
                input
                    .xyz()
                    .replace("Molviz", "energy: -4.8 gnorm: 0.1 xtb: 6.8.0"),
                step.xyz()
                    .replace("Molviz", "energy: -4.9 gnorm: 0.05 xtb: 6.8.0")
            ),
        )
        .unwrap();
        fs::write(root.join("charges"), "-0.50 0.25 0.25").unwrap();
        fs::write(root.join("run.log"), log).unwrap();
        // Optional data may be unusable. It must not replace the valid geometry.
        fs::write(root.join("g98.out"), "bad modes").unwrap();
        fs::write(root.join("molden.input"), "bad orbitals").unwrap();
        let output = Arc::new(Output::read(dir, input.clone(), full(), log).unwrap());
        let mut viewer = output.open_in_viewer(&Viewer::new()).unwrap();
        drop(output);
        assert!(root.is_dir());
        assert_eq!(viewer.calculation_input().unwrap(), optimized);
        assert_eq!(viewer.energy(), Some(-5.0));
        assert_eq!(viewer.charge(0), Some(-0.5));
        assert_eq!(viewer.summary()[0].entries[0].source.start_line, 3);
        assert!(!viewer.has_calculation_view(ResultView::Frequencies));
        assert!(!viewer.companion_notes().is_empty());
        viewer
            .set_calculation_view(ResultView::Optimization)
            .unwrap();
        assert_eq!(viewer.frames_in_view().unwrap().frames, vec![0, 1]);
        assert_eq!(viewer.energy(), Some(-4.9));
        assert_eq!(viewer.calculation_input().unwrap(), step);
        assert_eq!(viewer.charge(0), None);
        assert!(viewer.set_calculation_view(ResultView::Orbitals).is_err());
        assert_eq!(viewer.calculation_view(), Some(ResultView::Optimization));
        assert_eq!(viewer.calculation_input().unwrap(), step);
        viewer.set_frame(0);
        assert_eq!(viewer.calculation_input().unwrap(), input);
        viewer.set_calculation_view(ResultView::Structure).unwrap();
        assert_eq!(viewer.calculation_input().unwrap(), optimized);
        assert_eq!(
            viewer.source_lines(3, 1).unwrap().text.trim(),
            "| TOTAL ENERGY  -5.0 Eh |"
        );
        viewer.open("other.xyz", Box::new(Cursor::new(input.xyz().into_bytes())));
        assert!(viewer.calculation().is_none());
        assert_eq!(viewer.calculation_input().unwrap(), input);
        assert!(
            !root.exists(),
            "work directory still retained after closing result"
        );
    }

    #[test]
    fn single_point_result_has_no_unrequested_sections_and_exchanges_with_its_source() {
        let dir = WorkDir(create_subdir(&std::env::temp_dir(), "molviz-energy").unwrap());
        let input = water();
        fs::write(dir.0.join("input.xyz"), input.xyz()).unwrap();
        let output = Arc::new(
            Output::read(
                dir,
                input.clone(),
                Options::default(),
                " | TOTAL ENERGY  -5.0 Eh |",
            )
            .unwrap(),
        );
        let mut active = Viewer::new();
        active.open_named_file("water.xyz", "water.xyz", input.xyz().into_bytes());
        active.select_atom(0);
        active.camera.rotate(0.13, 0.27);
        let rotation = active.camera.rotation;
        let mut stored = output.open_in_viewer(&active).unwrap();
        active.exchange_document(&mut stored);
        assert_eq!(active.calculation_view(), Some(ResultView::Structure));
        assert!(!active.has_calculation_view(ResultView::Optimization));
        assert!(!active.has_calculation_view(ResultView::Orbitals));
        assert!(!active.has_calculation_view(ResultView::Frequencies));
        assert_eq!(active.energy(), Some(-5.0));
        assert_eq!(active.camera.rotation, rotation);
        assert!(active.selection().is_empty());
        assert_eq!(active.recent_files(), ["water.xyz"]);
        active.set_style(AtomStyle::Sticks);
        active.exchange_document(&mut stored);
        assert_eq!(active.name(), Some("water.xyz"));
        assert_eq!(active.selection(), &[0]);
        assert_eq!(active.camera.rotation, rotation);
        assert_eq!(active.recent_files(), ["water.xyz"]);
        assert!(active.calculation().is_none());
    }

    fn run(input: Input, options: Options) -> Arc<Output> {
        let mut job = Job::start(input, options).unwrap();
        loop {
            if let Some(output) = job.poll().unwrap() {
                return Arc::new(output);
            }
            assert!(
                job.started.elapsed() < Duration::from_secs(60),
                "xTB timeout"
            );
            std::thread::sleep(Duration::from_millis(12));
        }
    }

    fn check_orbitals(data: CalcResult) {
        let volume = data.volume.unwrap();
        let homo = volume.default_field();
        assert!(volume.labels()[homo].starts_with("HOMO "));
        assert!(volume.labels()[homo + 1].starts_with("LUMO "));
        for index in 0..volume.labels().len() {
            let grid = volume.grid(index).unwrap();
            let step = grid.axes[0][0] as f64 / 0.529177210903;
            let norm = grid
                .values
                .iter()
                .map(|&v| f64::from(v).powi(2))
                .sum::<f64>()
                * step.powi(3);
            println!("{} integral = {norm:.6}", volume.labels()[index]);
            assert!((1. - norm).abs() < 0.035, "orbital {index} norm {norm}");
        }
    }

    #[test]
    #[ignore = "requires local xTB"]
    fn xtb_water_all_outputs_and_undo() {
        let output = run(water(), full());
        assert!(output.warnings.is_empty(), "{:?}", output.warnings);
        println!(
            "Energy {} Eh, free {:?}, gap {:?} eV",
            output.energy, output.free_energy, output.gap
        );
        assert!((output.energy + 5.07054).abs() < 0.001);
        assert!((output.free_energy.unwrap() + 5.06807).abs() < 0.001);
        assert!((output.gap.unwrap() - 14.375).abs() < 0.03);
        assert_eq!(output.charges.len(), 3);
        assert!(output.charges.iter().sum::<f32>().abs() < 1e-4);
        let mut v = output.open_in_viewer(&Viewer::new()).unwrap();
        assert_eq!(v.calculation_view(), Some(ResultView::Structure));
        assert_eq!(v.charge_sets().len(), 1);
        let final_geometry = output.optimized.clone().unwrap();
        assert_eq!(v.calculation_input().unwrap(), final_geometry);
        assert!(v.has_source());
        let energy_line = v.summary()[0].entries[0].source.start_line;
        assert!(
            v.source_lines(energy_line, 1)
                .unwrap()
                .text
                .contains("TOTAL ENERGY")
        );
        v.select_atom(0);
        v.select_atom(1);
        v.keep_selection();
        v.set_calculation_view(ResultView::Optimization).unwrap();
        assert!(v.num_frames() > 1);
        assert_eq!(v.frame(), v.num_frames() - 1);
        assert!((v.energy().unwrap() - output.energy).abs() < 1e-5);
        v.set_frame(0);
        assert!(v.charge_sets().is_empty());
        v.set_calculation_view(ResultView::Orbitals).unwrap();
        assert_eq!(v.calculation_input().unwrap(), final_geometry);
        assert_eq!(v.volume_fields().len(), 6);
        assert_eq!(v.volume_options().field, 3);
        let mut options = v.volume_options();
        options.field = 4;
        v.set_volume_options(options);
        v.set_calculation_view(ResultView::Frequencies).unwrap();
        assert!(v.volume_fields().is_empty());
        assert_eq!(v.mode(), Some(0));
        assert_eq!(v.calculation_input().unwrap(), final_geometry);
        let modes = &v.vibrations().unwrap().modes;
        assert_eq!(modes.len(), 3);
        println!(
            "Frequencies {:?}",
            modes.iter().map(|m| m.frequency).collect::<Vec<_>>()
        );
        assert!((modes[0].frequency - 1540.6).abs() < 2.);
        assert!(modes[0].ir_intensity.unwrap() > 100.);
        assert!(modes.iter().all(|m| m.raman_activity.is_none()));
        v.set_mode(Some(2));
        v.set_calculation_view(ResultView::Orbitals).unwrap();
        assert_eq!(v.volume_options().field, 4);
        assert_eq!(v.mode(), None);
        v.set_calculation_view(ResultView::Optimization).unwrap();
        assert_eq!(v.frame(), 0);
        v.set_calculation_view(ResultView::Frequencies).unwrap();
        assert_eq!(v.mode(), Some(2));
        v.set_calculation_view(ResultView::Structure).unwrap();
        assert_eq!(v.measurements(), &[vec![0, 1]]);
        assert_eq!(v.calculation_input().unwrap(), final_geometry);
        assert!(v.charge(0).is_some());
        assert!(v.volume_fields().is_empty());
        assert_eq!(v.mode(), None);
        v.open(
            "water.xyz",
            Box::new(Cursor::new(water().xyz().into_bytes())),
        );
        let mut editor = StructureEditor::new(Some(&v));
        editor.apply_optimization(&output).unwrap();
        assert_ne!(editor.calculation_input(), water());
        assert!(editor.apply_optimization(&output).is_err());
        editor.undo();
        assert_eq!(editor.calculation_input(), water());
        assert!(!editor.can_undo());
        let dir = WorkDir(create_subdir(&std::env::temp_dir(), "molviz-export").unwrap());
        let folder = output.export(&dir.0).unwrap();
        assert!(folder.join("xtbopt.xyz").is_file());
        assert_ne!(folder, output.export(&dir.0).unwrap());
        check_orbitals(
            molviz_io::open(Box::new(
                File::open(folder.join("orbitals.molden")).unwrap(),
            ))
            .unwrap(),
        );
    }

    #[test]
    #[ignore = "requires local xTB"]
    fn xtb_cartesian_d_shells_and_open_shell_charge() {
        let input = Input {
            elements: vec![Element(16), Element(1), Element(1)],
            positions: vec![[0.; 3], [0.96, 0.92, 0.], [-0.96, 0.92, 0.]],
        };
        let output = run(
            input,
            Options {
                orbitals: true,
                ..Default::default()
            },
        );
        let folder = WorkDir(create_subdir(&std::env::temp_dir(), "molviz-d-orbitals").unwrap());
        let files = output.export(&folder.0).unwrap();
        let data = fs::read_to_string(files.join("molden.input")).unwrap();
        assert!(data.lines().any(|s| s.trim_start().starts_with("d ")));
        check_orbitals(molviz_io::open_xtb_molden(&data).unwrap());
        let cation = run(
            water(),
            Options {
                charge: 1,
                orbitals: true,
                ..Default::default()
            },
        );
        assert!((cation.charges.iter().sum::<f32>() - 1.).abs() < 1e-4);
        let v = cation.open_in_viewer(&Viewer::new()).unwrap();
        assert_eq!(v.calculation_view(), Some(ResultView::Orbitals));
        println!("Cation {:?}", v.volume_fields());
        assert!(v.volume_fields()[v.volume_options().field].starts_with("HOMO "));
    }

    #[test]
    #[ignore = "requires local xTB"]
    fn xtb_ferrocene_from_editor_has_two_normalized_frontier_orbitals() {
        let mut editor = StructureEditor::new(None);
        editor.insert_fragment(Fragment::Ferrocenyl, Vec3::ZERO, None);
        editor.add(Element(1), -1.08 * Vec3::X);
        let input = editor.calculation_input();
        assert_eq!(input.atom_count(), 21);
        for method in [Method::Gfn2, Method::Gfn1] {
            let output = run(
                input.clone(),
                Options {
                    orbitals: true,
                    method,
                    ..Options::default()
                },
            );
            assert!(output.warnings.is_empty(), "{:?}", output.warnings);
            assert!(output.charges.iter().sum::<f32>().abs() < 1e-3);
            let viewer = output.open_in_viewer(&Viewer::new()).unwrap();
            let volume = viewer.fields().unwrap().base();
            let homo = volume.default_field();
            for index in [homo, homo + 1] {
                let grid = volume.grid(index).unwrap();
                let step = grid.axes[0][0] as f64 / 0.529_177_210_903;
                let norm = grid
                    .values
                    .iter()
                    .map(|&v| f64::from(v).powi(2))
                    .sum::<f64>()
                    * step.powi(3);
                println!("{method:?} {} integral = {norm:.6}", volume.labels()[index]);
                assert!((1. - norm).abs() < 0.035);
            }
            assert!(volume.labels()[homo].starts_with("HOMO "));
            assert!(volume.labels()[homo + 1].starts_with("LUMO "));
        }
    }

    #[test]
    #[ignore = "requires local xTB"]
    fn xtb_linear_molecule_frequency_only() {
        let co2 = Input {
            elements: vec![Element(8), Element(6), Element(8)],
            positions: vec![[-1.16, 0., 0.], [0.; 3], [1.16, 0., 0.]],
        };
        let output = run(
            co2,
            Options {
                frequencies: true,
                ..Options::default()
            },
        );
        assert!(!output.has(ResultView::Optimization));
        let v = output.open_in_viewer(&Viewer::new()).unwrap();
        assert_eq!(v.calculation_view(), Some(ResultView::Frequencies));
        let modes = &v.vibrations().unwrap().modes;
        println!(
            "Linear CO2 frequencies {:?}",
            modes.iter().map(|m| m.frequency).collect::<Vec<_>>()
        );
        assert_eq!(modes.len(), 4);
        assert!(modes.iter().all(|m| m.frequency.is_finite()));
    }

    #[test]
    #[ignore = "requires local xTB"]
    fn xtb_single_point_gfn1_and_cancellation() {
        let output = run(
            water(),
            Options {
                method: Method::Gfn1,
                ..Default::default()
            },
        );
        assert!(output.energy.is_finite() && output.energy < 0.);
        assert_eq!(
            output.open_in_viewer(&Viewer::new()).unwrap().num_atoms(),
            3
        );
        assert!(!output.has(ResultView::Orbitals));
        assert!(!output.has(ResultView::Frequencies));
        assert!(!output.has(ResultView::Optimization));
        let mut job = Job::start(water(), full()).unwrap();
        let path = job.directory.as_ref().unwrap().0.clone();
        job.cancel();
        assert!(job.poll().is_err());
        drop(job);
        assert!(!path.exists());
    }
}
