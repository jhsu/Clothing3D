//! Orbit camera for drape viewports: circles a target point, Y up.

use clothes3d_sim::glam::camera::rh::{proj, view};
use clothes3d_sim::glam::{Mat4, Vec3};
use eframe::egui::{Pos2, Rect};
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

    /// World-space ray through screen position `pos` of a viewport at `rect`.
    pub fn ray(&self, rect: Rect, pos: Pos2) -> (Vec3, Vec3) {
        let inv = self.view_proj(rect.aspect_ratio()).inverse();
        let ndc_x = (pos.x - rect.left()) / rect.width() * 2.0 - 1.0;
        let ndc_y = 1.0 - (pos.y - rect.top()) / rect.height() * 2.0;
        let near = inv.project_point3(Vec3::new(ndc_x, ndc_y, 0.0));
        let far = inv.project_point3(Vec3::new(ndc_x, ndc_y, 1.0));
        (near, (far - near).normalize())
    }

    /// Screen position of world point `p` in a viewport at `rect`, if it's
    /// in front of the camera.
    pub fn project(&self, rect: Rect, p: Vec3) -> Option<Pos2> {
        let clip = self.view_proj(rect.aspect_ratio()) * p.extend(1.0);
        if clip.w <= 0.0 {
            return None;
        }
        let ndc = clip.truncate() / clip.w;
        Some(Pos2::new(rect.left() + (ndc.x + 1.0) * 0.5 * rect.width(), rect.top() + (1.0 - ndc.y) * 0.5 * rect.height()))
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
    use eframe::egui::pos2;

    #[test]
    fn centre_ray_hits_the_target() {
        let cam = OrbitCamera { yaw: 0.7, pitch: 0.3, ..Default::default() };
        let rect = Rect::from_min_max(pos2(10.0, 20.0), pos2(410.0, 320.0));
        let (o, d) = cam.ray(rect, rect.center());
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
