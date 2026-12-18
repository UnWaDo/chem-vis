use glam::{Mat4, Quat, Vec2, Vec3, Vec4};

const FOV_Y: f32 = 30.0_f32.to_radians();
/// Keeps the near plane from eating depth precision when zoomed in.
const MIN_NEAR_FRACTION: f32 = 0.02;
/// Small numerical clearance without the old bounding sphere's five percent margin.
const ATOM_FIT_MARGIN: f32 = 1.01;
const MIN_FIT_DISTANCE: f32 = 1e-3;

/// A camera orbiting a target. Rotations are about the screen axes, so there is no gimbal lock.
#[derive(Debug, Clone, PartialEq)]
pub struct OrbitCamera {
    pub target: Vec3,
    pub distance: f32,
    /// Parallel rays, with the same scale at the orbit pivot as perspective.
    pub orthographic: bool,
    /// From world to camera orientation.
    pub rotation: Quat,
    scene_center: Vec3,
    scene_radius: f32,
    /// Sphere-inclusive bounds in the orientation in which the atoms were fitted.
    atom_bounds: Option<(Quat, Vec3, Vec3)>,
}

impl Default for OrbitCamera {
    fn default() -> Self {
        Self {
            target: Vec3::ZERO,
            distance: 10.0,
            orthographic: false,
            rotation: Quat::IDENTITY,
            scene_center: Vec3::ZERO,
            scene_radius: 1.0,
            atom_bounds: None,
        }
    }
}

impl OrbitCamera {
    /// Frames a bounding sphere in a viewport of the given aspect ratio.
    pub fn fit(&mut self, center: Vec3, radius: f32, aspect: f32) {
        let half_fov = (FOV_Y / 2.0).min((aspect * (FOV_Y / 2.0).tan()).atan());
        self.scene_center = center;
        self.scene_radius = radius.max(0.5);
        self.target = center;
        self.distance = self.scene_radius / half_fov.sin() * 1.05;
        self.atom_bounds = None;
    }

    /// Fits atom spheres about `center`, keeping the current rotation and using `center`
    /// as both the target and orbit pivot. Radii are in the same world units as positions.
    ///
    /// The slices must have equal lengths, `center` must be finite, and `aspect`
    /// must be finite and positive.
    /// Negative radii are treated as zero; atoms with non-finite positions or radii are
    /// ignored. Empty or point-sized scenes retain a small, finite viewing distance.
    pub fn fit_atoms(&mut self, center: Vec3, positions: &[[f32; 3]], radii: &[f32], aspect: f32) {
        assert_eq!(positions.len(), radii.len());
        assert!(center.is_finite());
        assert!(aspect.is_finite() && aspect > 0.0);

        // Fit to 1/ATOM_FIT_MARGIN of the viewport, rather than padding distance:
        // multiplying distance would waste space for atoms far in front of the pivot.
        let tan_y = (FOV_Y / 2.0).tan() / ATOM_FIT_MARGIN;
        let tan_x = aspect * tan_y;
        let mut distance = MIN_FIT_DISTANCE;
        let mut radius = MIN_FIT_DISTANCE;
        let mut min = Vec3::splat(f32::INFINITY);
        let mut max = Vec3::splat(f32::NEG_INFINITY);
        for (&position, &r) in positions.iter().zip(radii) {
            let offset = Vec3::from_array(position) - center;
            if !offset.is_finite() || !r.is_finite() {
                continue;
            }
            let r = r.max(0.0);
            let p = self.rotation * offset;
            // Each side plane must be at least r from the sphere's center.
            // For example, (distance - z) * tan_x - |x| >= r * sqrt(1 + tan_x²).
            distance = if self.orthographic {
                distance
                    .max((p.x.abs() + r) / tan_x)
                    .max((p.y.abs() + r) / tan_y)
            } else {
                distance
                    .max(p.z + p.x.abs() / tan_x + r * (1.0 / tan_x).hypot(1.0))
                    .max(p.z + p.y.abs() / tan_y + r * (1.0 / tan_y).hypot(1.0))
            };
            radius = radius.max(offset.length() + r);
            min = min.min(p - Vec3::splat(r));
            max = max.max(p + Vec3::splat(r));
        }
        if !min.is_finite() {
            min = Vec3::ZERO;
            max = Vec3::ZERO;
        }
        self.target = center;
        self.scene_center = center;
        self.scene_radius = radius;
        self.distance = distance;
        self.atom_bounds = Some((self.rotation, min, max));
    }

    /// Refreshes clipping bounds for changing geometries/animations, without moving the view.
    /// A tight fit must not leave the near/far planes tied to an earlier frame.
    pub fn update_atom_bounds(&mut self, positions: &[[f32; 3]], radii: &[f32]) {
        assert_eq!(positions.len(), radii.len());
        let mut min = Vec3::splat(f32::INFINITY);
        let mut max = Vec3::splat(f32::NEG_INFINITY);
        let mut radius = MIN_FIT_DISTANCE;
        for (&position, &r) in positions.iter().zip(radii) {
            let offset = Vec3::from_array(position) - self.scene_center;
            if !offset.is_finite() || !r.is_finite() {
                continue;
            }
            let r = r.max(0.0);
            let p = self.rotation * offset;
            min = min.min(p - Vec3::splat(r));
            max = max.max(p + Vec3::splat(r));
            radius = radius.max(offset.length() + r);
        }
        if !min.is_finite() {
            min = Vec3::ZERO;
            max = Vec3::ZERO;
        }
        self.scene_radius = radius;
        self.atom_bounds = Some((self.rotation, min, max));
    }

    /// Rotates about the screen axes, in radians. Positive angles follow a drag right and down.
    pub fn rotate(&mut self, right: f32, down: f32) {
        let turn = Quat::from_rotation_y(right) * Quat::from_rotation_x(down);
        self.rotation = (turn * self.rotation).normalize();
    }

    /// Rolls about the view axis, in radians, clockwise on screen.
    pub fn roll(&mut self, clockwise: f32) {
        self.rotation = (Quat::from_rotation_z(-clockwise) * self.rotation).normalize();
    }

    /// Moves the scene with a drag of the given size, in pixels of a viewport `height` tall.
    pub fn pan(&mut self, right: f32, down: f32, height: f32) {
        let scale = 2.0 * self.distance * (FOV_Y / 2.0).tan() / height;
        self.target -= self.rotation.inverse() * Vec3::new(right, -down, 0.0) * scale;
    }

    /// Zooms in by a factor; values below one zoom out.
    pub fn zoom(&mut self, factor: f32) {
        let max = self.scene_radius * 20.0 / (FOV_Y / 2.0).sin();
        self.distance = (self.distance / factor).clamp(self.scene_radius * 0.02, max);
    }

    /// In parallel projection the zoom controls the field size. Keep the
    /// eye behind the entire scene even when zooming deep into a structure.
    pub fn eye_distance(&self) -> f32 {
        if self.orthographic {
            self.scene_radius * 1.1 + self.target.distance(self.scene_center) + 1.0
        } else {
            self.distance
        }
    }

    pub fn view(&self) -> Mat4 {
        Mat4::from_translation(Vec3::new(0.0, 0.0, -self.eye_distance()))
            * Mat4::from_quat(self.rotation)
            * Mat4::from_translation(-self.target)
    }

    pub fn projection(&self, aspect: f32) -> Mat4 {
        if self.orthographic {
            let y = self.distance * (FOV_Y * 0.5).tan();
            let x = y * aspect;
            // Symmetric orthographic projection with near = 0 and wgpu depth in [0, 1].
            return Mat4::from_scale(Vec3::new(1.0 / x, 1.0 / y, -0.5 / self.eye_distance()));
        }
        if let Some((rotation, min, max)) = self.atom_bounds {
            // Transform the fitted bounds when orbiting or panning. At the fitted
            // orientation these give the exact front/back sphere extents, even for
            // a deep scene whose nearest atom lies within 2% of the camera distance.
            let turn = self.rotation * rotation.inverse();
            let center =
                turn * ((min + max) * 0.5) + self.rotation * (self.scene_center - self.target);
            let half = (max - min) * 0.5;
            let extent = (turn.inverse() * Vec3::Z).abs().dot(half);
            let front = self.distance - center.z - extent;
            let back = self.distance - center.z + extent;
            let near = (front * 0.99).max(MIN_FIT_DISTANCE * f32::EPSILON);
            let far = (back * 1.01).max(near * 2.0);
            return perspective(aspect, near, far);
        }
        // The radii of the atoms on the surface are not known here, so leave a margin.
        let extent = self.scene_radius * 1.1 + 4.0 + self.target.distance(self.scene_center);
        let near = (self.distance - extent).max(self.distance * MIN_NEAR_FRACTION);
        perspective(aspect, near, self.distance + extent)
    }

    /// The ray from the camera through a point of the screen, in normalised device coordinates:
    /// where it starts, on the near plane, and its direction, in world space.
    pub fn ray(&self, screen: Vec2, aspect: f32) -> (Vec3, Vec3) {
        let inverse = (self.projection(aspect) * self.view()).inverse();
        let near = inverse.project_point3(screen.extend(0.0));
        let far = inverse.project_point3(screen.extend(1.0));
        (near, (far - near).normalize())
    }

    /// Where a world point appears, in normalised device coordinates.
    pub fn to_screen(&self, point: Vec3, aspect: f32) -> Vec2 {
        let clip = self.projection(aspect) * self.view() * point.extend(1.0);
        Vec2::new(clip.x, clip.y) / clip.w
    }
}

/// Right-handed perspective with depth from 0 at `near` to 1 at `far`.
fn perspective(aspect: f32, near: f32, far: f32) -> Mat4 {
    let f = 1.0 / (FOV_Y / 2.0).tan();
    let depth = far / (near - far);
    Mat4::from_cols(
        Vec4::new(f / aspect, 0.0, 0.0, 0.0),
        Vec4::new(0.0, f, 0.0, 0.0),
        Vec4::new(0.0, 0.0, depth, -1.0),
        Vec4::new(0.0, 0.0, near * depth, 0.0),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const EPS: f32 = 1e-3;

    fn camera() -> OrbitCamera {
        let mut camera = OrbitCamera::default();
        camera.fit(Vec3::new(1.0, 2.0, 3.0), 5.0, 1.0);
        camera
    }

    #[test]
    fn changing_geometry_refreshes_depth_without_moving_the_camera() {
        let mut camera = OrbitCamera::default();
        camera.fit_atoms(Vec3::ZERO, &[[0.0; 3]], &[0.3], 1.0);
        let view = (camera.target, camera.distance, camera.rotation);
        for z in [-5.0, 0.5] {
            camera.update_atom_bounds(&[[0.0, 0.0, z]], &[0.3]);
            assert_eq!((camera.target, camera.distance, camera.rotation), view);
            for surface in [z - 0.3, z + 0.3] {
                let point = camera.projection(1.0)
                    * camera.view()
                    * Vec3::new(0.0, 0.0, surface).extend(1.0);
                assert!((0.0..=1.0).contains(&(point.z / point.w)));
            }
        }
    }

    #[test]
    fn fit_centres_the_scene_and_keeps_it_in_view() {
        let mut camera = camera();
        assert!(camera.to_screen(Vec3::new(1.0, 2.0, 3.0), 1.0).length() < EPS);
        assert!(camera.to_screen(Vec3::new(6.0, 2.0, 3.0), 1.0).x.abs() < 1.0);
        camera.fit(Vec3::ZERO, 5.0, 0.5);
        assert!(camera.to_screen(Vec3::new(5.0, 0.0, 0.0), 0.5).x.abs() < 1.0);
    }

    /// Project sphere poles and points nearest the four side planes. Center-only
    /// tests miss clipping of large atoms and perspective magnification in front.
    fn assert_spheres_fit(
        camera: &OrbitCamera,
        positions: &[[f32; 3]],
        radii: &[f32],
        aspect: f32,
    ) -> f32 {
        let tan_y = (FOV_Y / 2.0).tan();
        let tan_x = aspect * tan_y;
        let directions = [
            Vec3::X,
            -Vec3::X,
            Vec3::Y,
            -Vec3::Y,
            Vec3::Z,
            -Vec3::Z,
            Vec3::new(1.0, 0.0, tan_x).normalize(),
            Vec3::new(-1.0, 0.0, tan_x).normalize(),
            Vec3::new(0.0, 1.0, tan_y).normalize(),
            Vec3::new(0.0, -1.0, tan_y).normalize(),
        ];
        let matrix = camera.projection(aspect) * camera.view();
        assert!(matrix.is_finite());
        let mut edge: f32 = 0.0;
        for (&position, &radius) in positions.iter().zip(radii) {
            for direction in directions {
                let point =
                    Vec3::from_array(position) + camera.rotation.inverse() * direction * radius;
                let clip = matrix * point.extend(1.0);
                assert!(clip.w > 0.0, "sphere behind camera: {clip}");
                let ndc = clip.truncate() / clip.w;
                assert!(ndc.is_finite());
                assert!(ndc.x.abs() <= 1.0 + 1e-5, "horizontal clipping: {ndc}");
                assert!(ndc.y.abs() <= 1.0 + 1e-5, "vertical clipping: {ndc}");
                assert!((0.0..=1.0).contains(&ndc.z), "depth clipping: {ndc}");
                edge = edge.max(ndc.x.abs()).max(ndc.y.abs());
            }
        }
        edge
    }

    #[test]
    fn atom_fit_preserves_rotation_and_uses_the_supplied_pivot() {
        let center = Vec3::new(2.0, -3.0, 1.0);
        let positions = [[-8.0, 1.0, -3.0], [3.0, -2.0, 6.0], [5.0, 4.0, 0.0]];
        let radii = [0.3, 1.8, 0.7];
        for aspect in [0.35, 1.0, 3.5] {
            let mut camera = camera();
            camera.rotate(0.7, -0.4);
            camera.roll(0.3);
            let rotation = camera.rotation;
            camera.fit_atoms(center, &positions, &radii, aspect);
            assert_eq!(camera.rotation, rotation);
            assert_eq!(camera.target, center);
            assert!(camera.to_screen(center, aspect).length() < EPS);
            let edge = assert_spheres_fit(&camera, &positions, &radii, aspect);
            assert!(
                edge > 0.98,
                "excess blank margin at aspect {aspect}: {edge}"
            );
            camera.rotate(-0.2, 0.5);
            assert!(camera.to_screen(center, aspect).length() < EPS);
            // Refitting must account for the changed orientation without resetting it.
            let rotation = camera.rotation;
            camera.fit_atoms(center, &positions, &radii, aspect);
            assert_eq!(camera.rotation, rotation);
            assert_spheres_fit(&camera, &positions, &radii, aspect);
        }
    }

    #[test]
    fn atom_fit_uses_sphere_tangents_and_the_limiting_aspect_axis() {
        for radius in [0.001, 0.4, 7.0] {
            let positions = [[1.0, 2.0, 3.0]];
            let center = Vec3::from_array(positions[0]);
            for aspect in [0.4, 1.0, 2.5] {
                let mut camera = OrbitCamera::default();
                camera.fit_atoms(center, &positions, &[radius], aspect);
                let tan = (FOV_Y / 2.0).tan() * aspect.min(1.0) / ATOM_FIT_MARGIN;
                let expected = radius * (1.0 / tan).hypot(1.0);
                assert!((camera.distance - expected).abs() < expected * 1e-5);
                assert!(assert_spheres_fit(&camera, &positions, &[radius], aspect) > 0.98);
            }
        }
    }

    #[test]
    fn atom_fit_is_tight_for_a_long_scene_in_the_view_direction() {
        let positions = [[0.0, 0.0, -1000.0], [0.0, 0.0, 1000.0]];
        let radii = [0.1, 0.1];
        let mut camera = OrbitCamera::default();
        camera.fit_atoms(Vec3::ZERO, &positions, &radii, 1.0);
        assert!(camera.distance > 1000.1 && camera.distance < 1000.5);
        assert!(assert_spheres_fit(&camera, &positions, &radii, 1.0) > 0.98);
        // The old sphere fit reserves large margins for empty space in x/y.
        let mut old = OrbitCamera::default();
        old.fit(Vec3::ZERO, 1000.1, 1.0);
        assert!(camera.distance < old.distance * 0.3);
    }

    #[test]
    fn atom_bounds_keep_depth_valid_after_pan_rotation_and_zoom_out() {
        let positions = [[-3.0, -1.0, -6.0], [4.0, 2.0, 8.0]];
        let radii = [0.7, 1.2];
        let mut camera = OrbitCamera::default();
        camera.fit_atoms(Vec3::ZERO, &positions, &radii, 1.0);
        camera.zoom(0.2);
        camera.rotate(0.8, -0.5);
        camera.pan(20.0, -10.0, 1000.0);
        assert_spheres_fit(&camera, &positions, &radii, 1.0);
    }

    #[test]
    fn atom_fit_handles_empty_and_point_sized_scenes() {
        let center = Vec3::new(1.0, -2.0, 3.0);
        for (positions, radii) in [
            (vec![], vec![]),
            (vec![center.to_array(); 3], vec![0.0; 3]),
            (vec![[f32::NAN, 0.0, 0.0]], vec![1.0]),
        ] {
            let mut camera = OrbitCamera::default();
            camera.rotate(0.7, 0.4);
            camera.fit_atoms(center, &positions, &radii, 1.0);
            assert_eq!(camera.target, center);
            assert!(camera.distance.is_finite() && camera.distance > 0.0);
            assert!(camera.projection(1.0).is_finite());
            let depth = (camera.projection(1.0) * camera.view())
                .project_point3(center)
                .z;
            assert!((0.0..=1.0).contains(&depth));
            camera.zoom(1e9);
            assert!(camera.projection(1.0).is_finite());
            camera.zoom(1e-9);
            assert!(camera.projection(1.0).is_finite());
        }
    }

    #[test]
    fn old_fit_clears_atom_specific_bounds() {
        let mut camera = OrbitCamera::default();
        camera.fit_atoms(Vec3::ZERO, &[[0.0; 3]], &[0.1], 1.0);
        camera.fit(Vec3::new(1.0, 2.0, 3.0), 5.0, 1.0);
        assert_eq!(camera, self::camera());
    }

    #[test]
    fn dragging_right_moves_the_front_of_the_scene_right() {
        let mut camera = camera();
        let front = Vec3::new(1.0, 2.0, 8.0);
        camera.rotate(0.3, 0.0);
        assert!(camera.to_screen(front, 1.0).x > 0.0);
    }

    #[test]
    fn dragging_down_moves_the_front_of_the_scene_down() {
        let mut camera = camera();
        let front = Vec3::new(1.0, 2.0, 8.0);
        camera.rotate(0.0, 0.3);
        assert!(camera.to_screen(front, 1.0).y < 0.0);
    }

    #[test]
    fn panning_follows_the_pointer_by_the_same_number_of_pixels() {
        for right_angle in [0.0, 1.0] {
            let mut camera = camera();
            camera.rotate(right_angle, 0.5);
            let center = Vec3::new(1.0, 2.0, 3.0);
            camera.pan(100.0, 50.0, 1000.0);
            let screen = camera.to_screen(center, 1.0);
            assert!((screen.x - 0.2).abs() < EPS, "{screen}");
            assert!((screen.y + 0.1).abs() < EPS, "{screen}");
        }
    }

    #[test]
    fn roll_is_clockwise_on_screen() {
        let mut camera = camera();
        camera.roll(std::f32::consts::FRAC_PI_2);
        // The top of the screen goes to the right.
        assert!(camera.to_screen(Vec3::new(1.0, 7.0, 3.0), 1.0).x > 0.0);
    }

    #[test]
    fn a_ray_through_the_screen_point_of_a_world_point_passes_it() {
        let mut camera = camera();
        camera.rotate(0.4, -0.3);
        let point = Vec3::new(2.0, 3.0, 1.0);
        let (origin, direction) = camera.ray(camera.to_screen(point, 1.5), 1.5);
        let along = (point - origin).dot(direction);
        assert!(along > 0.0);
        assert!((origin + direction * along - point).length() < 1e-3);
    }

    #[test]
    fn zoom_is_clamped() {
        let mut camera = camera();
        camera.zoom(1e9);
        assert!(camera.distance > 0.0);
        camera.zoom(1e-9);
        assert!(camera.distance.is_finite());
        assert!(camera.projection(1.0).is_finite());
    }

    #[test]
    fn parallel_view_has_depth_independent_size_and_parallel_picking_rays() {
        let mut camera = OrbitCamera {
            orthographic: true,
            ..Default::default()
        };
        let points = [[-1., 0., -40.], [1., 0., 40.]];
        camera.fit_atoms(Vec3::ZERO, &points, &[0.5; 2], 1.);
        assert!(camera.distance < 10.);
        let at = |z| camera.to_screen(Vec3::new(1., 0., z), 1.);
        assert!(at(-40.).abs_diff_eq(at(40.), 1e-6));
        let (a, dir) = camera.ray(at(-40.), 1.);
        let (b, dir2) = camera.ray(-at(-40.), 1.);
        assert!(dir.abs_diff_eq(dir2, 1e-6) && dir.abs_diff_eq(-Vec3::Z, 1e-5));
        assert!((a.x - 1.).abs() < 1e-5 && (b.x + 1.).abs() < 1e-5);
        camera.zoom(20.);
        for point in points {
            let ndc = (camera.projection(1.) * camera.view()).project_point3(Vec3::from(point));
            assert!((0.0..1.0).contains(&ndc.z));
        }
    }

    #[test]
    fn rotation_stays_normalised() {
        let mut camera = camera();
        for _ in 0..10_000 {
            camera.rotate(0.3, 0.7);
            camera.roll(0.1);
        }
        assert!((camera.rotation.length() - 1.0).abs() < EPS);
    }
}
