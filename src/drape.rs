//! The 3D drape (the `clothes3d-drape` crate) shown in egui: drape textures
//! registered with egui, and orbit cameras placed by egui rects.

use std::collections::HashMap;

use clothes3d_drape::glam::{Vec2, Vec3};
pub use clothes3d_drape::{DrapeFrame, DrapeSim, FabricPreset, OrbitCamera, SeamGap, SimSettings, body, gltf, render};
use eframe::egui::{Color32, Pos2, Rect, Rgba, TextureId};
use eframe::egui_wgpu::{RenderState, wgpu};

/// The drape renderer with each viewport's texture registered in egui.
pub struct DrapeRenderer {
    inner: clothes3d_drape::DrapeRenderer,
    textures: HashMap<usize, TextureId>,
}

impl DrapeRenderer {
    pub fn new(rs: &RenderState) -> Self {
        Self { inner: clothes3d_drape::DrapeRenderer::new(&rs.device, &rs.queue), textures: HashMap::new() }
    }

    pub fn set_show_form(&mut self, show: bool) {
        self.inner.show_form = show;
    }

    /// Render viewport `key` at `size` pixels and return its texture.
    pub fn render(&mut self, rs: &RenderState, key: usize, size: [u32; 2], camera: &OrbitCamera, scene: &render::Scene) -> TextureId {
        let fresh = self.inner.render(&rs.device, &rs.queue, key, size, camera, scene);
        let view = self.inner.view(key).expect("just rendered");
        let mut renderer = rs.renderer.write();
        match self.textures.get(&key) {
            Some(&id) if !fresh => id,
            Some(&id) => {
                renderer.update_egui_texture_from_wgpu_texture(&rs.device, view, wgpu::FilterMode::Linear, id);
                id
            }
            None => {
                let id = renderer.register_native_texture(&rs.device, view, wgpu::FilterMode::Linear);
                self.textures.insert(key, id);
                id
            }
        }
    }

    /// Drop the targets of viewports `keep` says are gone.
    pub fn retain(&mut self, rs: &RenderState, keep: impl Fn(usize) -> bool) {
        self.inner.retain(&keep);
        let mut renderer = rs.renderer.write();
        self.textures.retain(|&k, id| {
            let kept = keep(k);
            if !kept {
                renderer.free_texture(id);
            }
            kept
        });
    }
}

/// [`OrbitCamera`] picking in egui coordinates.
pub trait CameraInRect {
    /// World-space ray through screen position `pos` of a viewport at `rect`.
    fn ray_in(&self, rect: Rect, pos: Pos2) -> (Vec3, Vec3);
    /// Screen position of world point `p` in a viewport at `rect`, if it's
    /// in front of the camera.
    fn project_in(&self, rect: Rect, p: Vec3) -> Option<Pos2>;
}

impl CameraInRect for OrbitCamera {
    fn ray_in(&self, rect: Rect, pos: Pos2) -> (Vec3, Vec3) {
        OrbitCamera::ray(self, vec(rect.min), Vec2::new(rect.width(), rect.height()), vec(pos))
    }

    fn project_in(&self, rect: Rect, p: Vec3) -> Option<Pos2> {
        OrbitCamera::project(self, vec(rect.min), Vec2::new(rect.width(), rect.height()), p).map(|q| Pos2::new(q.x, q.y))
    }
}

fn vec(p: Pos2) -> Vec2 {
    Vec2::new(p.x, p.y)
}

/// A drape vertex colored by an egui color.
pub fn vertex(pos: Vec3, normal: Vec3, color: Color32) -> render::Vertex {
    render::Vertex::new(pos, normal, Rgba::from(color).to_array())
}
