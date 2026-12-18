use super::*;

#[derive(Clone, Copy)]
pub(super) enum Drag {
    Move {
        atom: Option<usize>,
        origin: Vec3,
        press: egui::Pos2,
    },
    Turn {
        pivot: egui::Pos2,
        view_axis: Vec3,
        last: egui::Pos2,
    },
    Length {
        start: f32,
        origin: Vec3,
        axis: Vec3,
        press: egui::Pos2,
    },
}

pub(super) struct ViewTransition {
    start: Vec3,
    distance: f32,
    end: OrbitCamera,
    since: f64,
}

impl EditorPane {
    pub fn input(&mut self, ui: &egui::Ui, response: &egui::Response, rect: Rect) {
        self.hover = None;
        if self.confirm_close || !rect.is_positive() {
            return;
        }
        let primary_down = ui.input(|i| i.pointer.primary_down());
        if ui.input(|i| i.multi_touch().is_some()) {
            self.pinching = true;
            if self.drag.is_some() || self.adjustment.is_some() {
                self.cancel();
            }
        }
        let popup = egui::Popup::is_any_open(ui.ctx());
        let keys = !ui.ctx().egui_wants_keyboard_input() && !popup;
        // egui removes text focus on Escape before the frame begins. Remember
        // the previous frame to avoid also using that same key to leave a tool.
        let was_editing = std::mem::replace(&mut self.field_or_menu_focused, !keys);
        if (keys && !was_editing || self.drag.is_some() || self.adjustment.is_some())
            && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
        {
            if self.drag.is_some() || self.adjustment.is_some() {
                self.cancel();
                self.pinching = primary_down;
            } else if !matches!(self.guide_input, GuideInput::Closed) {
                self.guide_input = GuideInput::Closed;
                self.message = None;
            } else {
                self.choose(Tool::Atom);
                self.model.select(None);
            }
        }
        if !self.pinching
            && !popup
            && matches!(self.guide_input, GuideInput::Closed)
            && response.drag_started_by(PointerButton::Primary)
            && let Some(press) = ui.input(|i| i.pointer.press_origin())
        {
            self.begin_drag(rect, press);
        }
        let navigating = response.dragged()
            || ui.input(|i| {
                i.multi_touch().is_some()
                    || (response.hovered()
                        && (i.smooth_scroll_delta.y != 0. || i.zoom_delta() != 1.))
            });
        if navigating {
            self.view = None;
        }
        navigate(
            ui,
            response,
            rect,
            &mut self.model.camera,
            self.drag.is_none() && !self.pinching,
        );
        if self.drag.is_some()
            && let Some(pointer) = ui.input(|i| i.pointer.interact_pos())
        {
            self.update_drag(rect, pointer, self.effective_axis(ui).direction(self.guide));
        }
        if !primary_down
            && (self.drag.is_some() || self.adjustment.is_some() && !self.is_animating())
        {
            self.finish();
            ui.ctx().request_repaint();
        }
        if !self.pinching
            && !popup
            && response.clicked()
            && let Some(pointer) = response.interact_pointer_pos()
        {
            self.finish();
            let (atom, point) = self.hit(rect, pointer);
            if atom.is_none()
                && let Some(bond) = self.bond_at(rect, pointer)
            {
                self.click_bond(bond);
            } else {
                self.click_canvas(atom, point);
            }
            ui.ctx().request_repaint();
        }
        if !ui.input(|i| i.pointer.any_down() || i.multi_touch().is_some()) {
            self.pinching = false;
        }
        if !self.pinching && !popup && response.hovered() && !response.dragged() {
            self.hover = response.hover_pos();
        }
        if self.drag.is_some() || response.dragged() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
        }
        if self.drag.is_none() && keys && !self.pinching {
            use egui::{Key, Modifiers};
            ui.input_mut(|i| {
                if i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::Z)
                    || i.consume_key(Modifiers::COMMAND, Key::Y)
                {
                    self.history(true);
                } else if i.consume_key(Modifiers::COMMAND, Key::Z) {
                    self.history(false);
                }
                if i.consume_key(Modifiers::COMMAND, Key::A) {
                    self.select_all();
                }
                if self.tool.movable() && i.consume_key(Modifiers::NONE, Key::Delete) {
                    self.model.remove();
                }
                self.fit |= i.consume_key(Modifiers::NONE, Key::Space);
            });
            if move_by_keys(ui, &mut self.model.camera, rect.height()) {
                self.view = None;
                ui.ctx().request_repaint();
            }
        }
        if self.adjustment.is_some() || self.drag.is_some() {
            ui.ctx().request_repaint();
        }
        self.update_view(ui, rect);
    }

    fn update_view(&mut self, ui: &egui::Ui, rect: Rect) {
        let now = ui.input(|i| i.time);
        self.ensure_visible |= rect.aspect_ratio() < self.aspect - 0.02 && !self.model.is_empty();
        self.aspect = rect.aspect_ratio();
        if self.fit || self.ensure_visible {
            let rotate = self.tool == Tool::Molecule && self.rotating;
            let mut end = self.model.framing(rect.aspect_ratio(), rotate);
            let current = &self.model.camera;
            // Preserve a deliberate zoom-out. Give a rotating molecule enough
            // clearance in every orientation without re-fitting at every angle.
            let outside = self.model.required_distance(self.aspect) > current.distance
                || rotate && current.target.distance(end.target) > current.distance * 0.005;
            if self.fit || outside || end.distance > current.distance * 1.015 {
                if !self.fit {
                    end.distance = end.distance.max(current.distance);
                }
                self.view = Some(ViewTransition {
                    start: current.target,
                    distance: current.distance,
                    end,
                    since: now,
                });
            }
            self.fit = false;
            self.ensure_visible = false;
        }
        if let Some(view) = &self.view {
            let t = ((now - view.since) as f32 / 0.22).clamp(0., 1.);
            let ease = t * t * (3. - 2. * t);
            if t >= 1. {
                self.model.camera = self.view.take().unwrap().end;
            } else {
                self.model.camera.target = view.start.lerp(view.end.target, ease);
                self.model.camera.distance =
                    view.distance + (view.end.distance - view.distance) * ease;
                ui.ctx().request_repaint();
            }
        }
    }

    pub(super) fn hit(&self, rect: Rect, pointer: egui::Pos2) -> (Option<usize>, Option<Vec3>) {
        let ray = pointer_ray(&self.model.camera, rect, pointer);
        let picked = self.model.pick(ray.0, ray.1);
        let center = self
            .model
            .selected_atom()
            .map_or(self.model.camera.target, |(_, p)| p);
        let point = picked
            .map(|i| self.model.position(i))
            .or_else(|| on_plane(&self.model.camera, ray, center));
        (picked, point)
    }

    pub(super) fn bond_at(&self, rect: Rect, pointer: egui::Pos2) -> Option<[usize; 2]> {
        if !matches!(self.tool, Tool::Geometry | Tool::Branch)
            || !matches!(self.guide_input, GuideInput::Closed)
        {
            return None;
        }
        let (origin, dir) = pointer_ray(&self.model.camera, rect, pointer);
        let mut bond = self.model.pick_bond(origin, dir)?;
        if self.model.selected() == Some(bond[1]) && !self.model.selection().contains(&bond[0]) {
            bond.reverse();
        }
        Some(bond)
    }

    fn click_bond(&mut self, [fixed, moving]: [usize; 2]) {
        self.message = None;
        if self.tool == Tool::Branch {
            self.select_branch(fixed, moving);
            return;
        }
        let selected = self.model.selection();
        if selected.len() >= 4 || self.model.selected() != Some(fixed) || selected.contains(&moving)
        {
            self.model.select(Some(fixed));
        }
        self.model.toggle_atom(moving, false);
        self.sync_fields();
    }

    fn select_branch(&mut self, fixed: usize, moving: usize) {
        match self.model.select_bond_side(fixed, moving) {
            Ok(()) => self.tool = Tool::Group,
            Err(e) => self.message = Some(e),
        }
    }

    pub(super) fn over_handle(&self, rect: Rect, cursor: egui::Pos2) -> bool {
        if self.tool != Tool::Molecule || self.model.is_empty() {
            return false;
        }
        let (origin, dir) = pointer_ray(&self.model.camera, rect, cursor);
        screen_point_unclipped(&self.model.camera, self.center, rect)
            .is_some_and(|p| p.distance(cursor) <= if self.rotating { 37. } else { 14. })
            || self.model.pick_bond(origin, dir).is_some()
    }

    fn begin_drag(&mut self, rect: Rect, press: egui::Pos2) {
        let (picked, _) = self.hit(rect, press);
        if picked.is_none() && !self.over_handle(rect, press) {
            return;
        }
        self.finish();
        self.message = None;
        match self.tool {
            Tool::Atom | Tool::Group => {
                let atom = picked.unwrap();
                if !self.model.selection().contains(&atom) {
                    self.model.select(None);
                    self.model.toggle_atom(atom, self.tool == Tool::Group);
                }
                self.drag = Some(Drag::Move {
                    atom: picked,
                    origin: self.model.position(atom),
                    press,
                });
            }
            Tool::Molecule if !self.model.is_empty() => {
                if self.rotating {
                    self.turn_drag(
                        rect,
                        press,
                        self.center,
                        self.rotation_axis.direction(self.guide).unwrap_or(Vec3::Z),
                    );
                } else {
                    self.drag = Some(Drag::Move {
                        atom: None,
                        origin: self.center,
                        press,
                    });
                }
            }
            Tool::Geometry if picked == self.model.selected() && self.constraint.is_none() => {
                let p = |i| self.model.position(i);
                match *self.model.selection() {
                    [a, b] => {
                        self.drag = Some(Drag::Length {
                            start: self.target,
                            origin: p(b),
                            axis: (p(b) - p(a)).normalize(),
                            press,
                        });
                    }
                    [a, b, c] => {
                        let u = (p(a) - p(b)).normalize();
                        let normal = u
                            .cross(p(c) - p(b))
                            .try_normalize()
                            .unwrap_or_else(|| u.any_orthonormal_vector());
                        self.turn_drag(rect, press, p(b), normal);
                    }
                    [_, b, c, _] => self.turn_drag(rect, press, p(c), (p(b) - p(c)).normalize()),
                    _ => {}
                }
            }
            _ => {}
        }
    }

    fn turn_drag(&mut self, rect: Rect, press: egui::Pos2, center: Vec3, axis: Vec3) {
        if let Some(pivot) = screen_point_unclipped(&self.model.camera, center, rect) {
            self.drag = Some(Drag::Turn {
                pivot,
                view_axis: self.model.camera.rotation * axis,
                last: press,
            });
        }
    }

    fn update_drag(&mut self, rect: Rect, pointer: egui::Pos2, guide: Option<Vec3>) {
        let camera = &self.model.camera;
        let multiplier = if self.sides == EditSides::Both {
            2.
        } else {
            1.
        };
        match self.drag.unwrap() {
            Drag::Move {
                atom,
                origin,
                press,
            } => {
                let point = if let Some(axis) = guide {
                    axis_drag(camera, rect, origin, axis, pointer - press)
                } else {
                    let plane = |p| on_plane(camera, pointer_ray(camera, rect, p), origin);
                    plane(press)
                        .zip(plane(pointer))
                        .map(|(from, to)| origin + (to - from))
                };
                if let Some(p) = point {
                    if let Some(i) = atom {
                        self.model.preview_drag(i, p);
                    } else {
                        self.set_value(Value::Center(p), None);
                    }
                }
            }
            Drag::Length {
                start,
                origin,
                axis,
                press,
            } => {
                if let Some(p) = axis_drag(camera, rect, origin, axis, pointer - press) {
                    let target = start + (p - origin).dot(axis) * multiplier;
                    self.set_value(Value::Internal(target.max(0.01)), None);
                }
            }
            Drag::Turn {
                pivot,
                view_axis,
                last,
            } => {
                let change = turn_angle(view_axis, last - pivot, pointer - pivot, rect);
                self.drag = Some(Drag::Turn {
                    pivot,
                    view_axis,
                    last: pointer,
                });
                if self.tool == Tool::Molecule {
                    self.set_value(Value::Rotation(self.rotation + change), None);
                } else {
                    let target = self.target + change * multiplier;
                    let target = if self.model.selection().len() == 3 {
                        target.clamp(0., 180.)
                    } else {
                        target
                    };
                    self.set_value(Value::Internal(target), None);
                }
            }
        }
    }

    fn click_canvas(&mut self, picked: Option<usize>, position: Option<Vec3>) {
        self.message = None;
        if !matches!(self.guide_input, GuideInput::Closed) {
            if let Some(i) = picked {
                let p = self.model.position(i);
                match self.guide_input {
                    GuideInput::First => self.guide_input = GuideInput::Second(p),
                    GuideInput::Second(start) => self.set_guide(p - start),
                    _ => {}
                }
            }
            return;
        }
        match self.tool {
            Tool::Geometry => {
                if let Some(i) = picked {
                    if self.model.selection().len() == 4 && !self.model.selection().contains(&i) {
                        self.model.select(None);
                    }
                    self.model.toggle_atom(i, false);
                } else {
                    self.model.select(None);
                }
                self.sync_fields();
            }
            Tool::Group => {
                if let Some(i) = picked {
                    self.model.toggle_atom(i, true);
                } else {
                    self.model.select(None);
                }
            }
            Tool::Branch => {
                if let (Some(a), Some(b)) = (self.model.selected(), picked) {
                    self.select_branch(a, b);
                } else {
                    self.model.select(picked);
                }
            }
            Tool::Insert(f) => {
                if let Some(p) = position {
                    self.fit = self.model.is_empty();
                    self.model.insert_fragment(f, p, picked);
                    self.ensure_visible = true;
                    self.tool = Tool::Group;
                }
            }
            Tool::AddAtom if picked.is_none() => {
                if let Some(p) = position {
                    self.model.add(self.brush, p);
                }
            }
            Tool::Molecule => {}
            _ => {
                self.tool = Tool::Atom;
                self.model.select(picked);
            }
        }
    }
}

// For an axis pointing toward the camera, follow the polar angle of the pointer.
// Edge-on axes have no usable projected circle: drag across the axis instead.
fn turn_angle(view_axis: Vec3, from: Vec2, to: Vec2, rect: Rect) -> f32 {
    if view_axis.z.abs() >= 0.55 && from.length() > 10. && to.length() > 10. {
        let cross = from.y * to.x - from.x * to.y;
        cross.atan2(from.dot(to)).to_degrees() * view_axis.z.signum()
    } else {
        let tangent = vec2(view_axis.y, view_axis.x);
        let direction = if tangent.length_sq() < 0.01 {
            Vec2::X
        } else {
            tangent.normalized()
        };
        (to - from).dot(direction) * 360. / rect.width().min(rect.height()).max(100.)
    }
}

fn axis_drag(
    camera: &OrbitCamera,
    rect: Rect,
    center: Vec3,
    axis: Vec3,
    delta: Vec2,
) -> Option<Vec3> {
    let screen = |p| screen_point_unclipped(camera, p, rect);
    let origin = screen(center)?;
    let scale = screen(center + camera.rotation.inverse() * Vec3::X)?.distance(origin);
    let view_axis = camera.rotation * axis;
    let projected = vec2(view_axis.x, -view_axis.y);
    let distance = if projected.length_sq() > 0.025 {
        delta.dot(projected) / (scale * projected.length_sq())
    } else {
        -delta.y * view_axis.z.signum() / scale
    };
    (distance.is_finite()).then_some(center + axis * distance)
}

fn on_plane(camera: &OrbitCamera, (origin, direction): (Vec3, Vec3), center: Vec3) -> Option<Vec3> {
    let normal = camera.rotation.inverse() * Vec3::Z;
    let distance = (center - origin).dot(normal) / direction.dot(normal);
    let point = origin + direction * distance;
    point.is_finite().then_some(point)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn constrained_drag_stays_on_the_guide_including_an_end_on_axis() {
        let rect = Rect::from_min_size(pos2(0., 0.), vec2(360., 640.));
        let camera = OrbitCamera::default();
        let center = Vec3::new(0.2, 0.3, 0.);
        for axis in [
            Vec3::X,
            Vec3::Y,
            Vec3::Z,
            Vec3::new(1., 2., -1.).normalize(),
        ] {
            let delta = axis_drag(&camera, rect, center, axis, vec2(40., -60.)).unwrap() - center;
            assert!(delta.is_finite() && delta.length() > 0.01);
            assert!(delta.cross(axis).length() < 1e-5);
        }
    }

    #[test]
    fn adjacent_bonds_build_an_ordered_path_and_branch_selection_can_use_one_click() {
        let mut pane = EditorPane::new(None);
        for p in [Vec3::Y, Vec3::ZERO, Vec3::X, Vec3::X + Vec3::Z] {
            pane.model.add(Element(6), p * 1.52);
        }
        pane.choose(Tool::Geometry);
        for i in 0..3 {
            pane.click_bond([i, i + 1]);
            assert_eq!(pane.model.selection().len(), i + 2);
            assert!(pane.constraint.is_none());
        }
        assert_eq!(pane.model.selection(), &[0, 1, 2, 3]);
        pane.choose(Tool::Branch);
        pane.click_bond([1, 2]);
        assert!(pane.tool == Tool::Group);
        assert_eq!(pane.model.selection(), &[2, 3]);
    }

    #[test]
    fn rotation_tracks_the_pointer_on_both_faces_and_edge_on() {
        let rect = Rect::from_min_size(pos2(0., 0.), vec2(400., 400.));
        let right = vec2(100., 0.);
        let up = vec2(0., -100.);
        assert_eq!(turn_angle(Vec3::Z, right, up, rect), 90.);
        assert_eq!(turn_angle(-Vec3::Z, right, up, rect), -90.);
        assert_eq!(turn_angle(Vec3::Y, up, up + right, rect), 90.);
        assert_eq!(turn_angle(Vec3::X, right, right + up, rect), -90.);
    }
}
