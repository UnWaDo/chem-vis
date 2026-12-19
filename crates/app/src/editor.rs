use std::collections::VecDeque;
use std::fmt::Write;

use super::*;
mod fragments;
mod library;
pub use library::{SavedFragment, molecule_library};
#[cfg(test)]
mod tests_geometry;
mod transforms;
pub use fragments::Fragment;
pub use transforms::EditSides;
use transforms::InternalMotion;

#[derive(Clone, Default)]
struct Geometry {
    topology: Topology,
    positions: Vec<[f32; 3]>,
    selection: Vec<usize>,
    groups: Vec<usize>,
    // Consecutive turns on one axis share a reference. Store it with the
    // coordinates so undo and redo also restore the displayed angle.
    rotation: Option<(Vec3, f32)>,
    modified: bool,
}

// A gesture owns one immutable starting geometry. The displayed positions can be
// recalculated many times without rounding drift or consuming undo entries.
struct Preview {
    before: Geometry,
    motion: Motion,
}

enum Motion {
    Drag,
    Rigid { center: Vec3 },
    Internal(InternalMotion),
}

/// An independent, single-frame XYZ document. Calculation properties belong to the source.
pub struct StructureEditor {
    geometry: Geometry,
    undo: VecDeque<Geometry>,
    redo: Vec<Geometry>,
    preview: Option<Preview>,
    pub camera: OrbitCamera,
    // The draft has its own view and GPU cache. It never inherits a trajectory,
    // a charge scheme or a calculated field from the source document.
    display: Viewer,
    stale: Stale,
}

impl StructureEditor {
    pub fn new(source: Option<&Viewer>) -> Self {
        let mut geometry = Geometry::default();
        let mut camera = OrbitCamera::default();
        if let Some(viewer) = source
            && let Some(molecule) = &viewer.molecule
        {
            geometry.topology = if molecule.topology.bond_orders.is_some() {
                molecule.topology.clone()
            } else {
                Topology::new(
                    molecule.topology.elements.clone(),
                    molecule.topology.bonds.clone(),
                )
            };
            geometry.positions = viewer.snapshot_positions();
            if geometry.topology.bond_orders.is_none() && geometry.topology.bonds.is_empty() {
                geometry.topology.bonds = viewer
                    .appearance
                    .find_bonds(&geometry.topology.elements, &geometry.positions);
            }
            geometry.groups.resize(geometry.positions.len(), 0);
            camera = viewer.camera.clone();
        }
        let mut display = Viewer::new();
        display.show(
            "Draft",
            Ok(CalcResult::new(
                Topology::default(),
                Box::new(molviz_core::InMemoryTrajectory::new(vec![
                    molviz_core::Frame::default(),
                ])),
            )),
        );
        if let Some(viewer) = source {
            display.apply_view(&viewer.capture_view(false));
            if display.labels == Labels::Charges {
                display.labels = Labels::None;
            }
        }
        display.camera = camera.clone();
        display.fit_pending = false;
        display.refresh_scene();
        Self {
            geometry,
            camera,
            undo: VecDeque::new(),
            redo: Vec::new(),
            preview: None,
            display,
            stale: Stale::Scene,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.geometry.positions.is_empty()
    }
    pub fn atom_count(&self) -> usize {
        self.geometry.positions.len()
    }
    pub fn modified(&self) -> bool {
        self.geometry.modified || self.preview.is_some()
    }
    pub fn can_undo(&self) -> bool {
        self.preview.is_some() || !self.undo.is_empty()
    }
    pub fn can_redo(&self) -> bool {
        self.preview.is_none() && !self.redo.is_empty()
    }
    pub fn selected(&self) -> Option<usize> {
        self.selection().last().copied()
    }
    pub fn selection(&self) -> &[usize] {
        &self.geometry.selection
    }
    pub fn select_all(&mut self) {
        self.finish_move();
        self.geometry.selection = (0..self.geometry.positions.len()).collect();
    }
    pub fn position(&self, i: usize) -> Vec3 {
        self.geometry.positions[i].into()
    }
    pub fn element(&self, i: usize) -> Element {
        self.geometry.topology.elements[i]
    }
    pub fn atom_radius(&self, i: usize) -> f32 {
        self.display
            .atom_radii()
            .get(i)
            .copied()
            .unwrap_or_else(|| self.display_radius(self.element(i)))
    }
    pub fn selected_atom(&self) -> Option<(Element, Vec3)> {
        let i = self.selected()?;
        Some((
            self.geometry.topology.elements[i],
            self.geometry.positions[i].into(),
        ))
    }
    pub fn select(&mut self, index: Option<usize>) {
        self.finish_move();
        self.geometry.selection.clear();
        self.geometry
            .selection
            .extend(index.filter(|&i| i < self.geometry.positions.len()));
    }
    pub fn toggle_atom(&mut self, i: usize, group: bool) {
        self.finish_move();
        let Some(&tag) = self.geometry.groups.get(i) else {
            return;
        };
        let members: Vec<_> = if group && tag != 0 {
            self.geometry
                .groups
                .iter()
                .enumerate()
                .filter_map(|(j, &g)| (g == tag).then_some(j))
                .collect()
        } else {
            vec![i]
        };
        if members.iter().all(|j| self.selection().contains(j)) {
            self.geometry.selection.retain(|j| !members.contains(j));
        } else {
            for j in members {
                if !self.selection().contains(&j) {
                    self.geometry.selection.push(j);
                }
            }
        }
    }
    fn record(&mut self, before: Geometry) {
        self.geometry.rotation = None;
        self.push_history(before);
        self.stale = Stale::Scene;
    }

    fn push_history(&mut self, before: Geometry) {
        if self.undo.len() == 64 {
            self.undo.pop_front();
        }
        self.undo.push_back(before);
        self.redo.clear();
        self.geometry.modified = true;
    }
    pub fn add(&mut self, element: Element, position: Vec3) {
        if !position.is_finite() {
            return;
        }
        self.finish_move();
        self.record(self.geometry.clone());
        let i = self.geometry.positions.len();
        self.geometry.selection = vec![i];
        self.geometry.push_atom(element, position, 0);
        self.refresh_contacts();
    }
    pub fn remove(&mut self) {
        self.finish_move();
        if !self.selection().is_empty() {
            self.record(self.geometry.clone());
            self.geometry.remove_selected();
        }
    }
    pub fn replace_element(&mut self, element: Element) {
        self.finish_move();
        if let Some(i) = self.selected()
            && self.geometry.topology.elements[i] != element
        {
            self.record(self.geometry.clone());
            self.geometry.topology.elements[i] = element;
            if let Some(name) = self.geometry.topology.names.get_mut(i) {
                name.clear();
            }
            if let Some(kind) = self.geometry.topology.sybyl_types.get_mut(i) {
                kind.clear();
            }
            self.refresh_contacts();
        }
    }
    pub fn preview_move(&mut self, position: Vec3) {
        if let Some(i) = self.selected() {
            self.preview_drag(i, position);
        }
    }
    pub fn preview_drag(&mut self, anchor: usize, position: Vec3) {
        if !position.is_finite()
            || !self.selection().contains(&anchor)
            || self.position(anchor) == position
        {
            return;
        }
        if self
            .preview
            .as_ref()
            .is_some_and(|p| !matches!(p.motion, Motion::Drag))
        {
            self.finish_move();
        }
        let preview = self.preview.get_or_insert_with(|| Preview {
            before: self.geometry.clone(),
            motion: Motion::Drag,
        });
        let start = &preview.before;
        let delta = position - Vec3::from(start.positions[anchor]);
        for &i in &start.selection {
            self.geometry.positions[i] = (Vec3::from(start.positions[i]) + delta).to_array();
        }
        self.stale = self.stale.max(Stale::Positions);
    }
    pub fn finish_move(&mut self) {
        if let Some(Preview { before, motion }) = self.preview.take() {
            if before.positions == self.geometry.positions {
                self.geometry.rotation = before.rotation;
                return;
            }
            if matches!(motion, Motion::Drag) {
                self.refresh_contacts();
                self.record(before);
            } else {
                if matches!(motion, Motion::Internal(_)) {
                    self.geometry.rotation = None;
                }
                self.push_history(before);
            }
        }
    }
    pub fn cancel_move(&mut self) {
        if let Some(Preview { before, .. }) = self.preview.take() {
            self.geometry = before;
            self.stale = self.stale.max(Stale::Positions);
        }
    }
    pub fn undo(&mut self) {
        self.finish_move();
        if let Some(before) = self.undo.pop_back() {
            self.redo
                .push(std::mem::replace(&mut self.geometry, before));
            self.stale = Stale::Scene;
        }
    }
    pub fn redo(&mut self) {
        self.finish_move();
        if let Some(after) = self.redo.pop() {
            self.undo
                .push_back(std::mem::replace(&mut self.geometry, after));
            self.stale = Stale::Scene;
        }
    }
    #[cfg(all(
        feature = "calculation",
        not(any(target_arch = "wasm32", target_os = "android"))
    ))]
    pub fn calculation_input(&self) -> calculation::Input {
        calculation::Input {
            elements: self.geometry.topology.elements.clone(),
            positions: self.geometry.positions.clone(),
        }
    }

    #[cfg(all(
        feature = "calculation",
        not(any(target_arch = "wasm32", target_os = "android"))
    ))]
    pub fn apply_optimization(&mut self, output: &calculation::Output) -> Result<(), String> {
        let optimized = output.optimized.as_ref().ok_or("No converged geometry")?;
        if self.preview.is_some()
            || self.calculation_input() != output.input
            || optimized.elements != self.geometry.topology.elements
        {
            return Err("The draft has changed since this calculation. Save the result separately or restore the original geometry.".into());
        }
        optimized.validate()?;
        if self.geometry.positions != optimized.positions {
            self.record(self.geometry.clone());
            self.geometry.positions.clone_from(&optimized.positions);
        }
        Ok(())
    }

    pub fn refresh_scene(&mut self) {
        self.stale = Stale::Scene;
        self.display.refresh_scene();
    }

    pub fn xyz(&self) -> String {
        let mut text = format!("{}\nMolviz\n", self.geometry.positions.len());
        for (element, [x, y, z]) in self
            .geometry
            .topology
            .elements
            .iter()
            .zip(&self.geometry.positions)
        {
            writeln!(text, "{} {x} {y} {z}", element.symbol()).unwrap();
        }
        text
    }

    pub fn export_structure(&self) -> export::Structure {
        export::Structure {
            name: "Draft".into(),
            positions: self.geometry.positions.clone(),
            ..export::Structure::from_topology(&self.geometry.topology)
        }
    }

    /// Open exactly what Save XYZ would write, including the text source, without
    /// a temporary file or a synthetic entry in the user's recent files.
    pub fn xyz_viewer(&self) -> Result<Viewer, String> {
        if self.is_empty() {
            return Err("Add atoms first".into());
        }
        let mut viewer = Viewer::new();
        viewer.open(
            "structure.xyz",
            Box::new(Cursor::new(self.xyz().into_bytes())),
        );
        if let Some(error) = viewer.error.take() {
            return Err(error);
        }
        if let Some(m) = &mut viewer.molecule {
            m.topology.clone_from(&self.geometry.topology);
            m.bonds_from_file = m.topology.bond_orders.is_some();
            m.charges = topology_charges(Vec::new(), &m.topology);
        }
        viewer.inherit_view(&self.display);
        viewer.camera.rotation = self.camera.rotation;
        Ok(viewer)
    }

    pub fn pick(&self, origin: Vec3, direction: Vec3) -> Option<usize> {
        pick_atom(
            &self.geometry.positions,
            self.display.atom_radii(),
            origin,
            direction,
        )
    }

    /// Hit test the visible part of a bond after testing the atom spheres.
    /// The end nearest the pointer becomes the moving end.
    pub fn pick_bond(&self, origin: Vec3, direction: Vec3) -> Option<[usize; 2]> {
        if !self.display.appearance().show_bonds {
            return None;
        }
        let hit_radius = (self.display.style().bond_radius()
            * self.display.appearance().bond_scale)
            .max(BOND_RADIUS);
        let ray = direction.try_normalize()?;
        self.geometry
            .topology
            .bonds
            .iter()
            .filter_map(|&bond| {
                if !self
                    .display
                    .draws_bond(&self.geometry.topology.elements, bond)
                {
                    return None;
                }
                let [a, b] = bond.map(|i| i as usize);
                let start = self.position(a) - origin;
                let axis = self.position(b) - self.position(a);
                let projected = axis - ray * axis.dot(ray);
                let t = -start.dot(projected) / projected.length_squared();
                if !(0.0..=1.0).contains(&t) {
                    return None;
                }
                let closest = start + t * axis;
                let depth = closest.dot(ray);
                let miss = closest.cross(ray).length_squared();
                if depth < 0. || miss > hit_radius * hit_radius {
                    return None;
                }
                let pair = if t < 0.5 { [b, a] } else { [a, b] };
                Some((depth, pair))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, pair)| pair)
    }
    fn display_radius(&self, element: Element) -> f32 {
        self.display.displayed_radius(element, false)
    }
    pub fn required_distance(&self, aspect: f32) -> f32 {
        let mut camera = self.camera.clone();
        self.fit_atoms(&mut camera, self.camera.target, aspect);
        camera.distance
    }

    fn fit_atoms(&self, camera: &mut OrbitCamera, center: Vec3, aspect: f32) {
        let radii = self
            .geometry
            .topology
            .elements
            .iter()
            .map(|&e| self.display_radius(e))
            .collect::<Vec<_>>();
        camera.fit_atoms(center, &self.geometry.positions, &radii, aspect);
    }

    pub fn framing(&self, aspect: f32, allow_rotation: bool) -> OrbitCamera {
        if self.is_empty() {
            let mut camera = OrbitCamera::default();
            camera.orthographic = self.display.appearance().orthographic;
            return camera;
        }
        let mut camera = self.camera.clone();
        let center = self.mass_center();
        if allow_rotation {
            let radius = self
                .geometry
                .positions
                .iter()
                .zip(&self.geometry.topology.elements)
                .map(|(&p, &e)| Vec3::from(p).distance(center) + self.display_radius(e))
                .fold(0., f32::max);
            camera.fit(center, radius, aspect);
        } else {
            self.fit_atoms(&mut camera, center, aspect);
            camera.distance *= 1.12;
        }
        camera
    }
    pub fn display(&self) -> &Viewer {
        &self.display
    }

    fn prepare_display(&mut self) {
        if self.stale != Stale::Nothing {
            let molecule = self
                .display
                .molecule
                .as_mut()
                .expect("draft has a geometry");
            if self.stale == Stale::Scene {
                molecule.topology.clone_from(&self.geometry.topology);
            }
            molecule.positions.clone_from(&self.geometry.positions);
            self.display.stale = self.display.stale.max(self.stale);
            self.stale = Stale::Nothing;
        }
        self.display.camera = self.camera.clone();
    }

    /// The caller can change presentation without writing into the undo stack.
    pub fn configure_view(&mut self, change: impl FnOnce(&mut Viewer)) {
        self.prepare_display();
        let limits = (
            self.display.appearance.covalent_scale,
            self.display.appearance.covalent_scales.clone(),
        );
        change(&mut self.display);
        if (limits.0 != self.display.appearance.covalent_scale
            || limits.1 != self.display.appearance.covalent_scales)
            && self.geometry.topology.bond_orders.is_none()
            && let Some(m) = &self.display.molecule
        {
            self.geometry.topology.bonds.clone_from(&m.topology.bonds);
        }
        self.camera = self.display.camera.clone();
        if self.display.labels == Labels::Charges {
            self.display.labels = Labels::None;
        }
    }

    pub fn sync(
        &mut self,
        renderer: &mut SceneRenderer,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        aspect: f32,
    ) {
        self.prepare_display();
        self.display.sync(renderer, device, queue, aspect);
        self.camera = self.display.camera.clone();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drag_is_one_edit_and_an_interrupted_drag_preserves_redo() {
        let mut edit = StructureEditor::new(None);
        edit.add(Element(6), Vec3::ZERO);
        edit.preview_move(Vec3::X);
        edit.preview_move(Vec3::Y);
        edit.finish_move();
        edit.undo();
        assert_eq!(edit.selected_atom(), Some((Element(6), Vec3::ZERO)));
        edit.preview_move(Vec3::Z);
        edit.cancel_move();
        edit.redo();
        assert_eq!(edit.selected_atom(), Some((Element(6), Vec3::Y)));
        edit.remove();
        assert!(edit.is_empty());
        edit.undo();
        edit.replace_element(Element(8));
        assert!(!edit.can_redo());
        assert_eq!(edit.selected_atom(), Some((Element(8), Vec3::Y)));
    }

    #[test]
    fn edits_export_current_frame_and_leave_source_intact() {
        let mut viewer = Viewer::new();
        let trajectory = b"1\nfirst\nC 0 0 0\n1\nsecond\nC 1 2 3\n";
        viewer.open("frames.xyz", Box::new(Cursor::new(trajectory)));
        viewer.set_frame(1);
        let mut edit = StructureEditor::new(Some(&viewer));
        edit.select(Some(0));
        edit.replace_element(Element(8));
        edit.add(Element(1), Vec3::new(2., 2., 3.));
        edit.configure_view(|display| display.set_style(AtomStyle::Sticks));
        edit.camera.rotate(0.7, -0.5);
        let mut reopened = edit.xyz_viewer().unwrap();
        assert_eq!(reopened.name(), Some("structure.xyz"));
        assert_eq!(reopened.source_lines(1, 100).unwrap().text, edit.xyz());
        assert_eq!(reopened.style(), AtomStyle::Sticks);
        assert_eq!(reopened.camera.rotation, edit.camera.rotation);
        assert!(reopened.recent_files().is_empty() && reopened.project().is_none());
        assert_eq!(reopened.num_frames(), 1);
        assert!(reopened.sections().is_empty() && reopened.charge_sets().is_empty());
        assert!(StructureEditor::new(None).xyz_viewer().is_err());
        assert_eq!(reopened.elements(), &[Element(8), Element(1)]);
        assert_eq!(reopened.displayed_positions(0.)[0], Vec3::new(1., 2., 3.));
        assert_eq!(viewer.elements(), &[Element(6)]);
        assert_eq!(viewer.frame(), 1);
        edit.undo();
        edit.undo();
        assert!(!edit.modified());
    }
}
