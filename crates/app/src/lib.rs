//! Application state. Ties the parsers to the renderer and does not know which UI calls it.

use std::io::Cursor;
use std::path::Path;

use glam::Vec3;
use molviz_core::{Topology, TrajectorySource};
use molviz_render::{OrbitCamera, SceneData, SceneRenderer};
use molviz_vfs::{LocalDir, ReadSeek, Vfs};

const DEMO: &str = include_str!("../assets/benzene.xyz");
const BOND_RADIUS: f32 = 0.12;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AtomStyle {
    #[default]
    BallAndStick,
    Spacefill,
    Sticks,
}

impl AtomStyle {
    pub const ALL: [AtomStyle; 3] = [Self::BallAndStick, Self::Spacefill, Self::Sticks];

    pub fn label(self) -> &'static str {
        match self {
            Self::BallAndStick => "Ball and stick",
            Self::Spacefill => "Spacefill",
            Self::Sticks => "Sticks",
        }
    }
}

struct Molecule {
    name: String,
    topology: Topology,
    trajectory: Box<dyn TrajectorySource>,
    frame: usize,
    positions: Vec<[f32; 3]>,
    comment: String,
}

/// What the renderer has yet to learn about.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Stale {
    Nothing,
    Positions,
    Scene,
}

pub struct Viewer {
    pub camera: OrbitCamera,
    /// The last thing that went wrong, for the user to read.
    pub error: Option<String>,
    style: AtomStyle,
    molecule: Option<Molecule>,
    stale: Stale,
    fit_pending: bool,
}

impl Default for Viewer {
    fn default() -> Self {
        Self::new()
    }
}

impl Viewer {
    pub fn new() -> Self {
        Self {
            camera: OrbitCamera::default(),
            error: None,
            style: AtomStyle::default(),
            molecule: None,
            stale: Stale::Nothing,
            fit_pending: false,
        }
    }

    pub fn open_demo(&mut self) {
        self.open("benzene", Box::new(Cursor::new(DEMO.as_bytes())));
    }

    pub fn open_path(&mut self, path: &Path) {
        let name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let folder = path.parent().filter(|p| !p.as_os_str().is_empty());
        match LocalDir::new(folder.unwrap_or(Path::new("."))).open(&name) {
            Ok(file) => self.open(&name, file),
            Err(error) => self.error = Some(format!("{name}: {error}")),
        }
    }

    /// Replaces the molecule on success; on failure the current one stays.
    pub fn open(&mut self, name: &str, file: Box<dyn ReadSeek>) {
        let result = molviz_io::open(file)
            .map_err(|e| e.to_string())
            .and_then(|mut result| {
                let frame = result.trajectory.read_frame(0).map_err(|e| e.to_string())?;
                Ok(Molecule {
                    name: name.to_owned(),
                    topology: result.topology,
                    trajectory: result.trajectory,
                    frame: 0,
                    positions: frame.positions,
                    comment: frame.comment,
                })
            });
        match result {
            Ok(molecule) => {
                self.molecule = Some(molecule);
                self.error = None;
                self.stale = Stale::Scene;
                self.fit_pending = true;
            }
            Err(error) => self.error = Some(format!("{name}: {error}")),
        }
    }

    pub fn name(&self) -> Option<&str> {
        self.molecule.as_ref().map(|m| m.name.as_str())
    }

    pub fn comment(&self) -> Option<&str> {
        self.molecule.as_ref().map(|m| m.comment.as_str())
    }

    pub fn num_atoms(&self) -> usize {
        self.molecule.as_ref().map_or(0, |m| m.positions.len())
    }

    pub fn num_bonds(&self) -> usize {
        self.molecule.as_ref().map_or(0, |m| m.topology.bonds.len())
    }

    pub fn num_frames(&self) -> usize {
        self.molecule
            .as_ref()
            .map_or(0, |m| m.trajectory.num_frames())
    }

    pub fn frame(&self) -> usize {
        self.molecule.as_ref().map_or(0, |m| m.frame)
    }

    pub fn set_frame(&mut self, index: usize) {
        let Some(molecule) = &mut self.molecule else {
            return;
        };
        if index == molecule.frame {
            return;
        }
        match molecule.trajectory.read_frame(index) {
            Ok(frame) if frame.positions.len() == molecule.positions.len() => {
                molecule.frame = index;
                molecule.positions = frame.positions;
                molecule.comment = frame.comment;
                self.stale = self.stale.max(Stale::Positions);
            }
            Ok(_) => {
                self.error = Some(format!("frame {index} has a different number of atoms"));
            }
            Err(error) => self.error = Some(format!("frame {index}: {error}")),
        }
    }

    pub fn style(&self) -> AtomStyle {
        self.style
    }

    pub fn set_style(&mut self, style: AtomStyle) {
        if style != self.style {
            self.style = style;
            self.stale = Stale::Scene;
        }
    }

    /// Frames the whole molecule at the next `sync`.
    pub fn reset_view(&mut self) {
        self.fit_pending = true;
    }

    /// Brings the renderer and the camera up to date; `aspect` is that of the viewport.
    pub fn sync(
        &mut self,
        renderer: &mut SceneRenderer,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        aspect: f32,
    ) {
        if let (true, Some(molecule)) = (self.fit_pending, &self.molecule) {
            let (center, radius) = bounding_sphere(&molecule.positions);
            self.camera.fit(center, radius, aspect);
            self.fit_pending = false;
        }
        match (self.stale, &self.molecule) {
            (Stale::Scene, Some(molecule)) => {
                let (radii, colors, bonds) = style_atoms(self.style, &molecule.topology);
                renderer.set_scene(
                    device,
                    SceneData {
                        positions: &molecule.positions,
                        radii: &radii,
                        colors: &colors,
                        bonds,
                        bond_radius: BOND_RADIUS,
                    },
                );
            }
            (Stale::Positions, Some(molecule)) => {
                renderer.update_positions(queue, &molecule.positions);
            }
            _ => {}
        }
        self.stale = Stale::Nothing;
    }
}

fn style_atoms(style: AtomStyle, topology: &Topology) -> (Vec<f32>, Vec<[u8; 4]>, &[[u32; 2]]) {
    let elements = &topology.elements;
    let radii = elements
        .iter()
        .map(|element| match style {
            AtomStyle::BallAndStick => 0.1 + 0.3 * element.covalent_radius(),
            AtomStyle::Spacefill => element.vdw_radius(),
            AtomStyle::Sticks => BOND_RADIUS,
        })
        .collect();
    let colors = elements
        .iter()
        .map(|element| {
            let [r, g, b] = element.color();
            [r, g, b, 255]
        })
        .collect();
    let bonds = if style == AtomStyle::Spacefill {
        &[][..]
    } else {
        &topology.bonds
    };
    (radii, colors, bonds)
}

/// The centre of the bounding box and the radius around it, in angstroms.
fn bounding_sphere(positions: &[[f32; 3]]) -> (Vec3, f32) {
    let points = || positions.iter().map(|&p| Vec3::from(p));
    let min = points().fold(Vec3::INFINITY, Vec3::min);
    let max = points().fold(Vec3::NEG_INFINITY, Vec3::max);
    let center = (min + max) / 2.0;
    let radius = points().map(|p| p.distance(center)).fold(0.0, f32::max);
    (center, radius + 2.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use molviz_core::Element;

    const TWO_FRAMES: &str = "2\nfirst\nC 0 0 0\nO 1.2 0 0\n2\nsecond\nC 0 0 0\nO 1.3 0 0\n";

    fn viewer(text: &'static str) -> Viewer {
        let mut viewer = Viewer::new();
        viewer.open("test", Box::new(Cursor::new(text.as_bytes())));
        viewer
    }

    #[test]
    fn opens_the_demo() {
        let mut viewer = Viewer::new();
        viewer.open_demo();
        assert_eq!(viewer.error, None);
        assert_eq!(viewer.num_atoms(), 12);
        assert_eq!(viewer.num_bonds(), 12);
    }

    #[test]
    fn a_bad_file_keeps_the_current_molecule() {
        let mut viewer = viewer(TWO_FRAMES);
        viewer.open("bad", Box::new(Cursor::new(&b"not a molecule"[..])));
        assert_eq!(viewer.name(), Some("test"));
        assert!(viewer.error.as_ref().unwrap().starts_with("bad: "));
    }

    #[test]
    fn a_missing_file_is_an_error_not_a_panic() {
        let mut viewer = Viewer::new();
        viewer.open_path(Path::new("no/such/file.xyz"));
        assert_eq!(viewer.num_atoms(), 0);
        assert!(viewer.error.is_some());
    }

    #[test]
    fn frame_change_marks_only_positions_stale() {
        let mut viewer = viewer(TWO_FRAMES);
        viewer.stale = Stale::Nothing;
        viewer.set_frame(1);
        assert_eq!(viewer.frame(), 1);
        assert_eq!(viewer.comment(), Some("second"));
        assert!(viewer.stale == Stale::Positions);
    }

    #[test]
    fn frame_change_does_not_downgrade_a_pending_scene() {
        let mut viewer = viewer(TWO_FRAMES);
        viewer.set_frame(1);
        assert!(viewer.stale == Stale::Scene);
    }

    #[test]
    fn out_of_range_frame_is_an_error() {
        let mut viewer = viewer(TWO_FRAMES);
        viewer.set_frame(5);
        assert_eq!(viewer.frame(), 0);
        assert!(viewer.error.is_some());
    }

    #[test]
    fn spacefill_has_no_bonds_and_larger_atoms() {
        let topology = Topology {
            elements: vec![Element(6), Element(1)],
            bonds: vec![[0, 1]],
        };
        let (ball, _, bonds) = style_atoms(AtomStyle::BallAndStick, &topology);
        assert_eq!(bonds, [[0, 1]]);
        let (fill, _, bonds) = style_atoms(AtomStyle::Spacefill, &topology);
        assert!(bonds.is_empty());
        assert!(fill[0] > ball[0]);
        assert!(ball[1] > BOND_RADIUS);
    }

    #[test]
    fn bounding_sphere_covers_all_atoms() {
        let (center, radius) = bounding_sphere(&[[0.0; 3], [4.0, 0.0, 0.0]]);
        assert_eq!(center, Vec3::new(2.0, 0.0, 0.0));
        assert!(radius >= 2.0);
    }
}
