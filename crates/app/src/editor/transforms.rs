use super::*;
use fragments::Template;
use glam::Quat;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditSides {
    Last,
    Both,
}

/// Bond cuts and rotation axes are fixed for the duration of a slider drag.
pub(super) struct InternalMotion {
    initial: f32,
    sides: EditSides,
    axis: Vec3,
    pivot: Vec3,
    left: Vec<usize>,
    right: Vec<usize>,
}

/// Exactly the same coordinates are used for the outline and the final insertion.
pub struct FragmentPlacement {
    template: Template,
    host: Option<(usize, Vec3)>,
    substitute: Option<usize>,
}

impl FragmentPlacement {
    pub fn atoms(&self) -> &[(Element, Vec3)] {
        &self.template.atoms
    }

    pub fn bonds(&self) -> impl Iterator<Item = [Vec3; 2]> + '_ {
        let atoms = self.atoms();
        let internal = self
            .template
            .bonds
            .iter()
            .map(|b| b.map(|i| atoms[i as usize].1));
        let links = self
            .host
            .into_iter()
            .flat_map(move |(_, p)| self.template.anchors.iter().map(move |&i| [p, atoms[i].1]));
        internal.chain(links)
    }
}

impl Geometry {
    pub(super) fn push_atom(&mut self, element: Element, point: Vec3, group: usize) {
        let t = &mut self.topology;
        t.elements.push(element);
        self.positions.push(point.to_array());
        self.groups.push(group);
        if !t.formal_charges.is_empty() {
            t.formal_charges.push(0);
        }
        if !t.names.is_empty() {
            t.names.push(String::new());
        }
        if !t.sybyl_types.is_empty() {
            t.sybyl_types.push(String::new());
        }
        if !t.charges.is_empty() {
            t.charges.push(0.);
        }
        if !t.atom_ids.is_empty() {
            t.atom_ids.clear();
        }
    }

    fn rotation_about(&self, axis: Vec3) -> f32 {
        self.rotation
            .filter(|(previous, _)| previous.abs_diff_eq(axis, 1e-6))
            .map_or(0., |(_, angle)| angle)
    }

    pub(super) fn remove_selected(&mut self) {
        let mut keep = vec![true; self.positions.len()];
        for &i in &self.selection {
            keep[i] = false;
        }
        *self = self.subset(&keep);
    }

    pub(super) fn subset(&self, keep: &[bool]) -> Geometry {
        let mut remap = vec![0; keep.len()];
        let mut result = Geometry {
            modified: self.modified,
            ..Default::default()
        };
        let t = &self.topology;
        let dest = &mut result.topology;
        dest.bond_orders = t.bond_orders.as_ref().map(|_| Vec::new());
        for (i, &keep) in keep.iter().enumerate() {
            if keep {
                remap[i] = result.positions.len() as u32;
                result.positions.push(self.positions[i]);
                dest.elements.push(t.elements[i]);
                if let Some(&v) = t.formal_charges.get(i) {
                    dest.formal_charges.push(v);
                }
                if let Some(&v) = t.atom_ids.get(i) {
                    dest.atom_ids.push(v);
                }
                if let Some(&v) = t.charges.get(i) {
                    dest.charges.push(v);
                }
                if let Some(v) = t.names.get(i) {
                    dest.names.push(v.clone());
                }
                if let Some(v) = t.sybyl_types.get(i) {
                    dest.sybyl_types.push(v.clone());
                }
                result.groups.push(self.groups[i]);
            }
        }
        for (i, &bond) in t.bonds.iter().enumerate() {
            let [a, b] = bond.map(|i| i as usize);
            if keep[a] && keep[b] {
                dest.bonds.push([remap[a], remap[b]]);
                if let Some(orders) = &mut dest.bond_orders {
                    orders.push(t.bond_orders.as_ref().unwrap()[i]);
                }
            }
        }
        result
    }

    pub(super) fn neighbors(&self, atom: usize) -> impl Iterator<Item = usize> + '_ {
        self.topology.bonds.iter().filter_map(move |&[a, b]| {
            if a as usize == atom {
                Some(b as usize)
            } else if b as usize == atom {
                Some(a as usize)
            } else {
                None
            }
        })
    }
}

impl StructureEditor {
    pub fn select_bond_side(&mut self, fixed: usize, moving: usize) -> Result<(), &'static str> {
        self.finish_move();
        if !self.geometry.neighbors(fixed).any(|j| j == moving) {
            return Err("Pick two bonded atoms.");
        }
        let mut graph = vec![Vec::new(); self.geometry.positions.len()];
        for &[a, b] in &self.geometry.topology.bonds {
            let (a, b) = (a as usize, b as usize);
            if (a, b) != (fixed, moving) && (b, a) != (fixed, moving) {
                graph[a].push(b);
                graph[b].push(a);
            }
        }
        let group = component(&graph, moving);
        if group.contains(&fixed) {
            return Err("This bond is in a ring. Select the group by tapping its atoms.");
        }
        self.geometry.selection = group;
        Ok(())
    }
    // Keep internal bonds of rigid groups, including coordination bonds and stretched bonds.
    pub(super) fn refresh_contacts(&mut self) {
        if self.geometry.topology.bond_orders.is_some()
            || self.selection().len() == self.geometry.positions.len()
        {
            return;
        }
        let mut moving = vec![false; self.geometry.positions.len()];
        for &i in self.selection() {
            moving[i] = true;
        }
        let crossing = |&[a, b]: &[u32; 2]| moving[a as usize] != moving[b as usize];
        self.geometry.topology.bonds.retain(|bond| !crossing(bond));
        self.geometry.topology.bonds.extend(
            self.display
                .appearance
                .find_bonds(&self.geometry.topology.elements, &self.geometry.positions)
                .into_iter()
                .filter(crossing),
        );
    }

    pub fn fragment_preview(
        &self,
        fragment: Fragment,
        point: Vec3,
        picked: Option<usize>,
    ) -> Option<FragmentPlacement> {
        self.placement(fragment.template(), point, picked)
    }

    pub fn saved_fragment_preview(
        &self,
        fragment: &SavedFragment,
        point: Vec3,
        picked: Option<usize>,
        anchor: Option<usize>,
    ) -> Option<FragmentPlacement> {
        if picked.is_some() != anchor.is_some() {
            return None;
        }
        self.placement(fragment.template(anchor)?, point, picked)
    }

    fn placement(
        &self,
        mut template: Template,
        point: Vec3,
        picked: Option<usize>,
    ) -> Option<FragmentPlacement> {
        if !point.is_finite() || picked.is_some_and(|i| i >= self.geometry.positions.len()) {
            return None;
        }
        let mut host = picked;
        let mut substitute = None;
        let mut direction = Vec3::X;
        if let Some(i) = picked {
            let neighbors: Vec<_> = self.geometry.neighbors(i).collect();
            if self.geometry.topology.elements[i] == Element(1) && neighbors.len() == 1 {
                host = Some(neighbors[0]);
                substitute = Some(i);
                direction = (self.position(i) - self.position(neighbors[0]))
                    .try_normalize()
                    .unwrap_or(Vec3::X);
            } else if !neighbors.is_empty() {
                let arms: Vec<_> = neighbors
                    .iter()
                    .filter_map(|&j| (self.position(j) - self.position(i)).try_normalize())
                    .collect();
                let opposite = (-arms.iter().copied().sum::<Vec3>()).try_normalize();
                // Include the exact extension of a terminal bond and sample vacant solid angles.
                direction = opposite
                    .into_iter()
                    .chain((0..96).map(|k| {
                        let z = 1. - 2. * (k as f32 + 0.5) / 96.;
                        let (s, c) = (k as f32 * 2.3999631).sin_cos();
                        Vec3::new(c * (1. - z * z).sqrt(), s * (1. - z * z).sqrt(), z)
                    }))
                    .min_by(|a, b| {
                        let crowding =
                            |v: Vec3| arms.iter().map(|arm| arm.dot(v)).fold(-1., f32::max);
                        crowding(*a).total_cmp(&crowding(*b))
                    })
                    .unwrap_or(Vec3::X);
            }
        }
        let origin = host.map_or(point, |i| {
            let atom = template.anchors[0];
            let length = self.geometry.topology.elements[i].covalent_radius()
                + template.atoms[atom].0.covalent_radius();
            let radial = template.atoms[atom].1.length();
            self.position(i) + direction * (length * length - radial * radial).max(0.25).sqrt()
        });
        let rotation = if host.is_some() {
            Quat::from_rotation_arc(Vec3::X, direction)
        } else {
            let face = if template.anchors.len() > 1 {
                Quat::from_rotation_arc(Vec3::X, Vec3::Z)
            } else {
                Quat::IDENTITY
            };
            self.camera.rotation.inverse() * face
        };
        for (_, offset) in &mut template.atoms {
            *offset = origin + rotation * *offset;
        }
        Some(FragmentPlacement {
            template,
            host: host.map(|i| (i, self.position(i))),
            substitute,
        })
    }

    /// Attach at a heavy atom, substitute a terminal H, or place the free template at a point.
    pub fn insert_fragment(&mut self, fragment: Fragment, point: Vec3, picked: Option<usize>) {
        self.finish_move();
        if let Some(placement) = self.fragment_preview(fragment, point, picked) {
            self.insert_placement(placement);
        }
    }

    pub fn insert_saved_fragment(
        &mut self,
        fragment: &SavedFragment,
        point: Vec3,
        picked: Option<usize>,
        anchor: Option<usize>,
    ) -> bool {
        self.finish_move();
        let Some(placement) = self.saved_fragment_preview(fragment, point, picked, anchor) else {
            return false;
        };
        self.insert_placement(placement);
        true
    }

    fn insert_placement(&mut self, placement: FragmentPlacement) {
        let FragmentPlacement {
            template,
            host,
            substitute,
        } = placement;
        let mut host = host.map(|(i, _)| i);
        self.record(self.geometry.clone());
        if let Some(h) = substitute {
            self.geometry.selection = vec![h];
            self.geometry.remove_selected();
            host = host.map(|i| if i > h { i - 1 } else { i });
        }
        let start = self.geometry.positions.len();
        let tag = self.geometry.groups.iter().max().copied().unwrap_or(0) + 1;
        if template.properties.is_some() && self.geometry.topology.bond_orders.is_none() {
            let t = &mut self.geometry.topology;
            t.bond_orders = Some(bond_orders(&t.elements, &self.geometry.positions, &t.bonds));
        }
        for (element, position) in template.atoms {
            self.geometry.push_atom(element, position, tag);
        }
        self.geometry
            .topology
            .bonds
            .extend(template.bonds.iter().map(|b| b.map(|i| i + start as u32)));
        if let Some(host) = host {
            self.geometry.topology.bonds.extend(
                template
                    .anchors
                    .iter()
                    .map(|i| [host as u32, (start + i) as u32]),
            );
        }
        let t = &mut self.geometry.topology;
        if let Some(orders) = &mut t.bond_orders {
            if let Some(properties) = template.properties {
                orders.extend(properties.bond_orders.unwrap_or_default());
                fn copy<T: Clone + Default>(dest: &mut Vec<T>, start: usize, values: &[T]) {
                    if !values.is_empty() {
                        dest.resize(start + values.len(), T::default());
                        dest[start..].clone_from_slice(values);
                    }
                }
                copy(&mut t.formal_charges, start, &properties.formal_charges);
                copy(&mut t.charges, start, &properties.charges);
                copy(&mut t.names, start, &properties.names);
                copy(&mut t.sybyl_types, start, &properties.sybyl_types);
            } else {
                orders.extend(bond_orders(
                    &t.elements[start..],
                    &self.geometry.positions[start..],
                    &template.bonds,
                ));
            }
            orders.resize(t.bonds.len(), molviz_core::BondOrder::Single);
        }
        self.geometry.selection = (start..self.geometry.positions.len()).collect();
    }

    pub fn mass_center(&self) -> Vec3 {
        super::super::mass_center(&self.geometry.positions, &self.geometry.topology.elements)
    }
    pub fn rotation_about(&self, axis: Vec3) -> f32 {
        self.geometry.rotation_about(axis.normalize_or_zero())
    }
    pub fn set_mass_center(&mut self, center: Vec3) -> Result<(), &'static str> {
        self.finish_move();
        self.preview_mass_center(center)?;
        self.finish_move();
        Ok(())
    }
    pub fn rotate_molecule(&mut self, axis: Vec3, degrees: f32) -> Result<(), &'static str> {
        self.finish_move();
        self.preview_rotation(axis, degrees)?;
        self.finish_move();
        Ok(())
    }

    pub fn preview_mass_center(&mut self, destination: Vec3) -> Result<(), &'static str> {
        self.preview_rigid(|p, center| p + (destination - center))
    }

    /// The angle is measured from the beginning of this gesture, never from the previous frame.
    pub fn preview_rotation(&mut self, axis: Vec3, degrees: f32) -> Result<(), &'static str> {
        let axis = axis
            .try_normalize()
            .ok_or("Choose a nonzero rotation axis.")?;
        let angle = degrees % 360.;
        let rotation = Quat::from_axis_angle(axis, angle.to_radians());
        self.preview_rigid(|p, center| {
            if angle == 0. {
                p
            } else {
                center + rotation * (p - center)
            }
        })?;
        if let Some(preview) = &self.preview {
            let total = preview.before.rotation_about(axis) + degrees;
            let total = if total.abs() > 360. {
                total % 360.
            } else {
                total
            };
            self.geometry.rotation = Some((axis, total));
        }
        Ok(())
    }
    fn preview_rigid(
        &mut self,
        transform: impl Fn(Vec3, Vec3) -> Vec3,
    ) -> Result<(), &'static str> {
        if self.is_empty() {
            return Ok(());
        }
        if !matches!(
            self.preview,
            Some(Preview {
                motion: Motion::Rigid { .. },
                ..
            })
        ) {
            self.finish_move();
            self.preview = Some(Preview {
                before: self.geometry.clone(),
                motion: Motion::Rigid {
                    center: self.mass_center(),
                },
            });
        }
        let Some(Preview {
            before,
            motion: Motion::Rigid { center },
        }) = &self.preview
        else {
            unreachable!()
        };
        for (point, &source) in self.geometry.positions.iter_mut().zip(&before.positions) {
            *point = transform(source.into(), *center).to_array();
        }
        self.validate_preview()
    }
    fn validate_preview(&mut self) -> Result<(), &'static str> {
        if self
            .geometry
            .positions
            .iter()
            .flatten()
            .any(|v| !v.is_finite())
        {
            self.cancel_move();
            return Err("Coordinates must be finite.");
        }
        self.stale = self.stale.max(Stale::Positions);
        Ok(())
    }

    pub fn internal_value(&self) -> Option<f32> {
        if !(2..=4).contains(&self.selection().len()) {
            return None;
        }
        let points: Vec<_> = self.selection().iter().map(|&i| self.position(i)).collect();
        if points
            .windows(2)
            .any(|p| p[0].distance_squared(p[1]) < 1e-12)
        {
            return None;
        }
        if points.len() == 4
            && points.windows(3).any(|p| {
                (p[1] - p[0])
                    .normalize()
                    .cross((p[2] - p[1]).normalize())
                    .length_squared()
                    < 1e-10
            })
        {
            return None;
        }
        measure(&points).filter(|v| v.is_finite())
    }

    pub fn set_internal(&mut self, target: f32, sides: EditSides) -> Result<(), &'static str> {
        self.finish_move();
        let target = if self.selection().len() == 4
            && let Some(start) = self.internal_value()
        {
            start + (target - start + 180.).rem_euclid(360.) - 180.
        } else {
            target
        };
        self.preview_internal(target, sides)?;
        self.finish_move();
        Ok(())
    }

    pub fn internal_edit_error(&self, sides: EditSides) -> Option<&'static str> {
        self.internal_motion(sides).err()
    }

    pub fn preview_internal(&mut self, target: f32, sides: EditSides) -> Result<(), &'static str> {
        let count = self.selection().len();
        if !target.is_finite()
            || (count == 2 && target <= 0.)
            || (count == 3 && !(0.0..=180.).contains(&target))
        {
            return Err("Enter a positive distance or an angle from 0 to 180°.");
        }
        if !matches!(&self.preview, Some(Preview { motion: Motion::Internal(m), .. }) if m.sides == sides)
        {
            self.finish_move();
            self.preview = Some(Preview {
                motion: Motion::Internal(self.internal_motion(sides)?),
                before: self.geometry.clone(),
            });
        }
        let Some(Preview {
            motion: Motion::Internal(motion),
            before,
        }) = &self.preview
        else {
            unreachable!()
        };
        // A positive right-hand rotation about B→C decreases the signed dihedral.
        let mut delta = target - motion.initial;
        if count == 4 {
            delta = -delta;
        }
        if sides == EditSides::Both {
            delta *= 0.5;
        }
        for (atoms, change) in [(&motion.right, delta), (&motion.left, -delta)] {
            let rotation = Quat::from_axis_angle(motion.axis, change.to_radians());
            for &i in atoms {
                let p = Vec3::from(before.positions[i]);
                self.geometry.positions[i] = if change == 0. {
                    p
                } else if count == 2 {
                    p + motion.axis * change
                } else {
                    motion.pivot + rotation * (p - motion.pivot)
                }
                .to_array();
            }
        }
        self.validate_preview()
    }

    fn internal_motion(&self, sides: EditSides) -> Result<InternalMotion, &'static str> {
        let current = self.internal_value().ok_or("Undefined for these atoms")?;
        let picks = self.selection();
        let mut graph = vec![Vec::new(); self.geometry.positions.len()];
        for &[a, b] in &self.geometry.topology.bonds {
            let (a, b) = (a as usize, b as usize);
            graph[a].push(b);
            graph[b].push(a);
        }
        if picks.windows(2).any(|p| !graph[p[0]].contains(&p[1])) {
            return Err("Pick consecutive bonded atoms");
        }
        let (left, right, axis, pivot, cuts) = match *picks {
            [a, b] => (
                a,
                b,
                (self.position(b) - self.position(a)).normalize(),
                Vec3::ZERO,
                vec![(a, b)],
            ),
            [a, b, c] => {
                let u = (self.position(a) - self.position(b)).normalize();
                let v = (self.position(c) - self.position(b)).normalize();
                let axis = u
                    .cross(v)
                    .try_normalize()
                    .unwrap_or_else(|| u.any_orthonormal_vector());
                (a, c, axis, self.position(b), vec![(a, b), (b, c)])
            }
            [_, b, c, _] => (
                b,
                c,
                (self.position(c) - self.position(b)).normalize(),
                self.position(b),
                vec![(b, c)],
            ),
            _ => return Err("Pick two to four atoms."),
        };
        for (a, b) in cuts {
            graph[a].retain(|&i| i != b);
            graph[b].retain(|&i| i != a);
        }
        let right_atoms = component(&graph, right);
        let left_atoms = if sides == EditSides::Both {
            component(&graph, left)
        } else {
            Vec::new()
        };
        if right_atoms.contains(&left)
            || (picks.len() == 3
                && (right_atoms.contains(&picks[1]) || left_atoms.contains(&picks[1])))
        {
            return Err("Ring constraint");
        }
        Ok(InternalMotion {
            initial: current,
            sides,
            axis,
            pivot,
            left: left_atoms,
            right: right_atoms,
        })
    }
}

fn component(graph: &[Vec<usize>], start: usize) -> Vec<usize> {
    let mut visited = vec![false; graph.len()];
    visited[start] = true;
    let mut stack = vec![start];
    let mut atoms = Vec::new();
    while let Some(i) = stack.pop() {
        atoms.push(i);
        for &j in &graph[i] {
            if !visited[j] {
                visited[j] = true;
                stack.push(j);
            }
        }
    }
    atoms
}
