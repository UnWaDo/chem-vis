use glam::{Mat4, Quat, Vec2, Vec3, Vec4};

const FOV_Y: f32 = 30.0_f32.to_radians();
/// Keeps the near plane from eating depth precision when zoomed in.
const MIN_NEAR_FRACTION: f32 = 0.02;

/// A camera orbiting a target. Rotations are about the screen axes, so there is no gimbal lock.
#[derive(Debug, Clone, PartialEq)]
pub struct OrbitCamera {
    pub target: Vec3,
    pub distance: f32,
    /// From world to camera orientation.
    pub rotation: Quat,
    scene_center: Vec3,
    scene_radius: f32,
}

impl Default for OrbitCamera {
    fn default() -> Self {
        Self {
            target: Vec3::ZERO,
            distance: 10.0,
            rotation: Quat::IDENTITY,
            scene_center: Vec3::ZERO,
            scene_radius: 1.0,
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

    pub fn view(&self) -> Mat4 {
        Mat4::from_translation(Vec3::new(0.0, 0.0, -self.distance))
            * Mat4::from_quat(self.rotation)
            * Mat4::from_translation(-self.target)
    }

    pub fn projection(&self, aspect: f32) -> Mat4 {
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
    fn fit_centres_the_scene_and_keeps_it_in_view() {
        let mut camera = camera();
        assert!(camera.to_screen(Vec3::new(1.0, 2.0, 3.0), 1.0).length() < EPS);
        assert!(camera.to_screen(Vec3::new(6.0, 2.0, 3.0), 1.0).x.abs() < 1.0);
        camera.fit(Vec3::ZERO, 5.0, 0.5);
        assert!(camera.to_screen(Vec3::new(5.0, 0.0, 0.0), 0.5).x.abs() < 1.0);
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
    fn rotation_stays_normalised() {
        let mut camera = camera();
        for _ in 0..10_000 {
            camera.rotate(0.3, 0.7);
            camera.roll(0.1);
        }
        assert!((camera.rotation.length() - 1.0).abs() < EPS);
    }
}
