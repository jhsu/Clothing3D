//! Orbit camera for drape viewports: circles a target point, Y up.

use clothes3d_sim::glam::camera::rh::{proj, view};
use clothes3d_sim::glam::{Mat4, Vec2, Vec3};
use serde::{Deserialize, Serialize};

/// Vertical field of view (radians).
const FOV: f32 = 0.6;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct OrbitCamera {
    pub target: [f32; 3],
    /// Angle around the vertical axis (radians); 0 looks at the front of
    /// the form from +Z.
    pub yaw: f32,
    /// Angle above the horizon (radians).
    pub pitch: f32,
    /// Distance from the target (m).
    pub distance: f32,
}

impl Default for OrbitCamera {
    fn default() -> Self {
        Self { target: [0.0, 1.15, 0.0], yaw: 0.0, pitch: 0.12, distance: 2.4 }
    }
}

impl OrbitCamera {
    pub fn eye(&self) -> Vec3 {
        let (sy, cy) = self.yaw.sin_cos();
        let (sp, cp) = self.pitch.sin_cos();
        Vec3::from(self.target) + Vec3::new(sy * cp, sp, cy * cp) * self.distance
    }

    pub fn view_proj(&self, aspect: f32) -> Mat4 {
        let near = (self.distance * 0.01).max(0.005);
        // WebGPU's clip space: depth 0 to 1, Y up.
        let proj = proj::directx::perspective(FOV, aspect.max(1e-3), near, self.distance * 10.0 + 10.0);
        proj * view::look_at_mat4(self.eye(), self.target.into(), Vec3::Y)
    }

    /// World-space ray through screen position `pos` of a viewport whose
    /// top-left corner is `min`, `size` across.
    pub fn ray(&self, min: Vec2, size: Vec2, pos: Vec2) -> (Vec3, Vec3) {
        let inv = self.view_proj(size.x / size.y).inverse();
        let ndc_x = (pos.x - min.x) / size.x * 2.0 - 1.0;
        let ndc_y = 1.0 - (pos.y - min.y) / size.y * 2.0;
        let near = inv.project_point3(Vec3::new(ndc_x, ndc_y, 0.0));
        let far = inv.project_point3(Vec3::new(ndc_x, ndc_y, 1.0));
        (near, (far - near).normalize())
    }

    /// Screen position of world point `p` in a viewport at `min`, `size`
    /// across, if it's in front of the camera.
    pub fn project(&self, min: Vec2, size: Vec2, p: Vec3) -> Option<Vec2> {
        let clip = self.view_proj(size.x / size.y) * p.extend(1.0);
        if clip.w <= 0.0 {
            return None;
        }
        let ndc = clip.truncate() / clip.w;
        Some(min + Vec2::new((ndc.x + 1.0) * 0.5, (1.0 - ndc.y) * 0.5) * size)
    }

    /// Turn by a screen drag of `(dx, dy)` pixels.
    pub fn orbit(&mut self, dx: f32, dy: f32) {
        self.yaw -= dx * 0.008;
        self.pitch = (self.pitch + dy * 0.008).clamp(-1.5, 1.5);
    }

    /// Slide the target so the scene follows a drag of `(dx, dy)` pixels in
    /// a viewport `height` pixels tall.
    pub fn pan(&mut self, dx: f32, dy: f32, height: f32) {
        let per_pixel = 2.0 * self.distance * (FOV * 0.5).tan() / height.max(1.0);
        let forward = (Vec3::from(self.target) - self.eye()).normalize();
        let right = forward.cross(Vec3::Y).normalize();
        let up = right.cross(forward);
        let t = Vec3::from(self.target) + (-right * dx + up * dy) * per_pixel;
        self.target = t.into();
    }

    /// Move closer (`factor` > 1) or further away.
    pub fn zoom(&mut self, factor: f32) {
        self.distance = (self.distance / factor).clamp(0.2, 20.0);
    }

    /// Look from the front, side or back (`yaw` of 0, π/2 or π), level.
    pub fn look_from(&mut self, yaw: f32) {
        self.yaw = yaw;
        self.pitch = 0.12;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn centre_ray_hits_the_target() {
        let cam = OrbitCamera { yaw: 0.7, pitch: 0.3, ..Default::default() };
        let (min, size) = (Vec2::new(10.0, 20.0), Vec2::new(400.0, 300.0));
        let (o, d) = cam.ray(min, size, min + size * 0.5);
        let to_target = Vec3::from(cam.target) - o;
        assert!(to_target.cross(d).length() < 1e-3);
    }

    #[test]
    fn front_view_looks_down_minus_z() {
        let cam = OrbitCamera::default();
        let eye = cam.eye();
        assert!(eye.z > 2.0 && eye.x.abs() < 1e-6);
    }
}
