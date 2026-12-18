use super::*;

/// A slider, its exact number field and a canvas drag all edit the same quantity.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Value {
    Rotation(f32),
    Center(Vec3),
    Internal(f32),
}

impl Value {
    fn interpolate(self, to: Self, t: f32) -> Self {
        if t >= 1. {
            return to;
        }
        let t = t * t * (3. - 2. * t);
        match (self, to) {
            (Self::Rotation(a), Self::Rotation(b)) => Self::Rotation(a + (b - a) * t),
            (Self::Center(a), Self::Center(b)) => Self::Center(a.lerp(b, t)),
            (Self::Internal(a), Self::Internal(b)) => Self::Internal(a + (b - a) * t),
            _ => unreachable!("one parameter per gesture"),
        }
    }
}

#[derive(Clone, Copy)]
struct Tween {
    to: Value,
    since: f64,
    duration: f32,
}

#[derive(Clone, Copy)]
pub(super) struct Adjustment {
    start: Value,
    tween: Option<Tween>,
    pan: Option<Pan>,
}

// Keep a numeric translation visible. Let the molecule use the free space in
// the viewport first, then move the camera with it, including on the depth axis.
#[derive(Clone, Copy)]
struct Pan {
    target: Vec3,
    clearance: f32,
    scale: glam::Vec2,
}

impl Pan {
    fn new(model: &StructureEditor, aspect: f32) -> Self {
        let camera = &model.camera;
        let offset = camera.rotation.inverse() * Vec3::new(camera.distance, camera.distance, 0.);
        Self {
            target: camera.target,
            clearance: (camera.distance - model.required_distance(aspect)).max(0.) * 0.8,
            scale: camera.to_screen(camera.target + offset, aspect).abs(),
        }
    }

    fn follow(self, camera: &mut OrbitCamera, delta: Vec3) {
        let d = camera.rotation * delta;
        let needed = (d.truncate().abs() * self.scale).max_element() + d.z.abs();
        let visible = (self.clearance / needed.max(f32::EPSILON)).min(1.);
        camera.target = self.target + delta * (1. - visible);
    }
}

impl EditorPane {
    fn current(&self, field: Value) -> Value {
        match field {
            Value::Rotation(_) => Value::Rotation(self.rotation),
            Value::Center(_) => Value::Center(self.center),
            Value::Internal(_) => Value::Internal(self.target),
        }
    }

    /// Continuous input tracks the pointer. A click on a track, a preset or a
    /// value entered on the keyboard arrives at its exact destination over time.
    pub(super) fn set_value(&mut self, mut to: Value, animate_at: Option<f64>) {
        if self.pinching {
            return;
        }
        // A typed dihedral across the signed boundary takes the short route.
        // A continuous drag follows the actual direction of the pointer.
        if let Value::Internal(angle) = to
            && self.model.selection().len() == 4
            && animate_at.is_some()
            && (angle - self.target).abs() > 180.
        {
            to =
                Value::Internal(self.target + (angle - self.target + 180.).rem_euclid(360.) - 180.);
        }
        if let Some(active) = self.adjustment {
            if active.tween.is_some_and(|t| t.to == to) && animate_at.is_some() {
                return;
            }
            if std::mem::discriminant(&active.start) != std::mem::discriminant(&to) {
                self.finish();
            } else if active.tween.is_some() {
                if animate_at.is_none() {
                    // A press on the track became a drag. Preserve its original undo point.
                    self.adjustment.as_mut().unwrap().tween = None;
                } else {
                    self.adjustment = None;
                    self.model.finish_move();
                }
            }
        }
        let current = self.current(to);
        if current == to {
            return;
        }
        self.message = None;
        let change = self.adjustment.get_or_insert_with(|| Adjustment {
            start: current,
            tween: None,
            pan: (matches!(current, Value::Center(_)) && self.drag.is_none()).then(|| {
                self.view = None;
                Pan::new(&self.model, self.aspect)
            }),
        });
        if let Some(since) = animate_at {
            let duration = match (current, to) {
                (Value::Rotation(a), Value::Rotation(b)) => (0.18 + (b - a).abs() / 540.).min(0.65),
                _ => 0.24,
            };
            change.tween = Some(Tween {
                to,
                since,
                duration,
            });
        } else {
            self.preview(to);
        }
    }

    fn preview(&mut self, value: Value) {
        let start = self.adjustment.unwrap().start;
        let result = match (start, value) {
            (Value::Rotation(initial), Value::Rotation(degrees)) => {
                self.rotation = degrees;
                let axis = self.rotation_axis.direction(self.guide).unwrap_or(Vec3::Z);
                self.model.preview_rotation(axis, degrees - initial)
            }
            (Value::Center(initial), Value::Center(position)) => {
                if let Some(pan) = self.adjustment.unwrap().pan {
                    pan.follow(&mut self.model.camera, position - initial);
                }
                self.center = position;
                self.model.preview_mass_center(position)
            }
            (_, Value::Internal(target)) => {
                self.target = target;
                self.model.preview_internal(target, self.sides)
            }
            _ => unreachable!("changed parameter during an adjustment"),
        };
        if let Err(message) = result {
            self.cancel();
            self.message = Some(message);
        }
    }

    pub(super) fn animate(&mut self, ui: &egui::Ui) {
        let (now, pressed) = ui.input(|i| (i.time, i.pointer.primary_down()));
        if self.advance(now, pressed) {
            ui.ctx().request_repaint();
        }
    }

    fn advance(&mut self, now: f64, pressed: bool) -> bool {
        let Some(Adjustment {
            start,
            tween: Some(tween),
            ..
        }) = self.adjustment
        else {
            return false;
        };
        let t = ((now - tween.since) as f32 / tween.duration).max(0.);
        if t >= 1. && !pressed {
            self.finish();
        } else {
            self.preview(start.interpolate(tween.to, t));
        }
        true
    }

    pub(super) fn is_animating(&self) -> bool {
        self.adjustment.is_some_and(|a| a.tween.is_some())
    }

    /// Finish first on export, undo and tool changes so these always see the
    /// requested coordinates, even if the last animation frame has yet to run.
    pub(super) fn finish(&mut self) {
        if let Some(tween) = self.adjustment.and_then(|a| a.tween) {
            self.preview(tween.to);
        }
        if let Some(change) = self.adjustment.take() {
            self.ensure_visible |= !matches!(change.start, Value::Rotation(_));
            if matches!(change.start, Value::Internal(_)) && self.model.selection().len() == 4 {
                self.target = self.model.internal_value().unwrap_or(self.target);
            }
        }
        self.model.finish_move();
        if self.tool == Tool::Molecule {
            self.sync_rotation();
        }
        self.drag = None;
    }

    pub(super) fn cancel(&mut self) {
        if let Some(change) = self.adjustment.take()
            && let Some(pan) = change.pan
        {
            self.model.camera.target = pan.target;
        }
        self.model.cancel_move();
        self.drag = None;
        self.sync_fields();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn molecule() -> EditorPane {
        let mut pane = EditorPane::new(None);
        pane.model.add(Element(6), -Vec3::X);
        pane.model.add(Element(6), Vec3::X);
        pane.choose(Tool::Molecule);
        pane
    }

    #[test]
    fn typed_rotation_visits_intermediate_poses_and_undo_restores_the_original() {
        let mut pane = molecule();
        let initial = pane.model.xyz();
        pane.set_value(Value::Rotation(90.), Some(0.));
        let mut previous = 0.;
        for i in 1..=6 {
            assert!(pane.advance(i as f64 * 0.05, false));
            let p = pane.model.position(1);
            assert!(p.y > previous && p.y < 1.);
            assert!((p.length() - 1.).abs() < 1e-5);
            previous = p.y;
        }
        pane.advance(0.5, false);
        assert!(pane.model.position(1).distance(Vec3::Y) < 1e-5);
        assert!(!pane.is_animating());
        pane.history(false);
        assert_eq!(pane.model.xyz(), initial);
        pane.history(true);
        assert!(pane.model.position(1).distance(Vec3::Y) < 1e-5);
    }

    #[test]
    fn a_track_click_that_becomes_a_drag_is_still_one_edit() {
        let mut pane = molecule();
        let initial = pane.model.xyz();
        pane.set_value(Value::Rotation(90.), Some(0.));
        pane.advance(0.1, true);
        pane.advance(0.5, true);
        pane.set_value(Value::Rotation(35.), None);
        pane.set_value(Value::Rotation(180.), None);
        pane.finish();
        assert!(pane.model.position(1).distance(-Vec3::X) < 1e-5);
        pane.history(false);
        assert_eq!(pane.model.xyz(), initial);
    }

    #[test]
    fn changing_axis_finishes_the_target_and_cancel_recovers_the_last_pose() {
        let mut pane = molecule();
        pane.set_value(Value::Rotation(90.), Some(0.));
        pane.advance(0.1, false);
        pane.choose(Tool::Atom);
        assert!(pane.model.position(1).distance(Vec3::Y) < 1e-5);
        let saved = pane.model.xyz();
        pane.choose(Tool::Molecule);
        pane.rotation_axis = Axis::X;
        pane.set_value(Value::Rotation(45.), None);
        assert_ne!(pane.model.xyz(), saved);
        pane.cancel();
        assert_eq!(pane.model.xyz(), saved);
        assert_eq!(pane.rotation, 0.);
        pane.set_value(Value::Center(Vec3::new(1., 2., 3.)), Some(1.));
        pane.advance(1.12, false);
        assert!(pane.model.mass_center().distance(Vec3::new(0.5, 1., 1.5)) < 1e-5);
        pane.cancel();
        assert_eq!(pane.model.xyz(), saved);
    }

    #[test]
    fn translation_stays_in_frame_and_escape_restores_the_original_camera() {
        for aspect in [0.42, 1.8] {
            let mut pane = molecule();
            pane.aspect = aspect;
            pane.rotating = false;
            pane.model.camera.rotate(0.7, 0.3);
            pane.model.camera = pane.model.framing(aspect, false);
            let initial = pane.model.camera.clone();
            let destination = Vec3::new(31., -7., 8.);
            pane.set_value(Value::Center(destination), Some(0.));
            for frame in 1..12 {
                pane.advance(frame as f64 * 0.02, false);
                assert!(pane.model.required_distance(aspect) <= pane.model.camera.distance);
            }
            assert_ne!(pane.model.camera.target, initial.target);
            pane.cancel();
            assert_eq!(pane.model.camera, initial);
            assert_eq!(pane.model.mass_center(), Vec3::ZERO);
            pane.set_value(Value::Center(destination), Some(1.));
            pane.finish();
            assert_eq!(pane.model.mass_center(), destination);
            assert!(pane.model.required_distance(aspect) <= pane.model.camera.distance);
        }
    }

    #[test]
    fn typed_dihedral_takes_the_short_path_across_the_signed_boundary() {
        let mut pane = EditorPane::new(None);
        for p in [Vec3::Y, Vec3::ZERO, Vec3::X, Vec3::new(1., -1., 0.02)] {
            pane.model.add(Element(6), p * 1.52);
        }
        pane.choose(Tool::Geometry);
        pane.model.select_all();
        pane.sides = EditSides::Both;
        pane.sync_fields();
        let start = pane.target;
        assert!(start.abs() > 178.);
        let fixed = pane.model.position(0);
        pane.set_value(Value::Internal(-start), Some(0.));
        pane.advance(0.12, false);
        assert!((pane.model.internal_value().unwrap().abs() - 180.).abs() < 0.01);
        pane.finish();
        assert!((pane.target + start).abs() < 0.01);
        assert!(fixed.distance(pane.model.position(0)) < 0.04);
    }

    #[test]
    fn consecutive_turns_and_history_share_the_same_reference_angle() {
        let mut pane = molecule();
        for value in [40., 65.] {
            pane.set_value(Value::Rotation(value), None);
            pane.finish();
            assert_eq!(pane.rotation, value);
            assert!(
                pane.model
                    .position(1)
                    .distance(glam::Quat::from_rotation_z(value.to_radians()) * Vec3::X)
                    < 1e-5
            );
        }
        pane.history(false);
        assert_eq!(pane.rotation, 40.);
        pane.history(true);
        assert_eq!(pane.rotation, 65.);
        pane.choose(Tool::Atom);
        pane.choose(Tool::Molecule);
        assert_eq!(pane.rotation, 65.);
    }
}
