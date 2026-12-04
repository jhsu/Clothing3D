//! What a drape viewport draws over the form: the garment, colored by
//! strain or plain with the selected piece tinted, and its seams as ribbons
//! facing the camera. A trimmed port of `drape_scene` in the egui app.

use clothes3d_drape::glam::{Vec2, Vec3};
use clothes3d_drape::render::{Scene, Vertex, linear};
use clothes3d_drape::{DrapeFrame, OrbitCamera};

const CLOTH: [u8; 3] = [0xFA, 0xF8, 0xF2];
/// Strain map stops: no stretch, half scale, full scale.
const STRAIN_STOPS: [(f32, [u8; 3]); 3] = [(0.0, [0xF6, 0xEF, 0xDF]), (0.06, [0xE6, 0xB0, 0x4E]), (0.12, [0xD6, 0x45, 0x3A])];
const ACCENT: [u8; 3] = [0x2D, 0x5B, 0xD8];
/// Width of seam lines on the garment (m), and how far they float above it
/// towards the viewer so the cloth doesn't hide them.
const SEAM_WIDTH: f32 = 0.003;
const SEAM_LIFT: f32 = 0.0015;

pub struct Look {
    pub strain: bool,
    pub selected: Option<usize>,
    /// Each piece's fabric color, for pieces cut from a fabric of their
    /// own; the rest are plain cloth.
    pub fabric_colors: Vec<Option<[u8; 3]>>,
}

impl Look {
    pub fn new(pattern: &clothes3d_core::model::Pattern, strain: bool, selected: Option<usize>) -> Self {
        let fabric_colors = (0..pattern.pieces.len()).map(|pi| pattern.fabric_of(pi).map(|f| f.look.color.0)).collect();
        Self { strain, selected, fabric_colors }
    }
}

pub fn build(frame: &DrapeFrame, cam: &OrbitCamera, look: &Look) -> Scene {
    let n = frame.positions.len();
    let mut normals = vec![Vec3::ZERO; n];
    for t in &frame.triangles {
        let [a, b, c] = t.map(|i| frame.positions[i as usize]);
        let normal = (b - a).cross(c - a);
        for &i in t {
            normals[i as usize] += normal;
        }
    }
    let mut scene = Scene::default();
    scene.vertices.reserve(n);
    for (((&p, normal), &strain), &piece) in frame.positions.iter().zip(&normals).zip(&frame.strain).zip(&frame.vertex_piece) {
        let cloth = look.fabric_colors.get(piece as usize).copied().flatten().unwrap_or(CLOTH);
        let mut color = if look.strain { strain_color(strain) } else { srgb(cloth) };
        if look.selected == Some(piece as usize) {
            color = mix(color, srgb(ACCENT), 0.35);
        }
        scene.vertices.push(Vertex::new(p, normal.normalize_or(Vec3::Y), linear(color.map(|c| (c * 255.0).round() as u8))));
    }
    scene.indices.extend(frame.triangles.iter().flatten());

    let eye = cam.eye();
    let at = |v: u32| frame.positions[v as usize];
    for &(seam, a, b) in &frame.seam_edges {
        let hex = crate::theme::SEAMS[seam % crate::theme::SEAMS.len()];
        ribbon(&mut scene, eye, at(a), at(b), SEAM_WIDTH, linear([(hex >> 16) as u8, (hex >> 8) as u8, hex as u8]));
    }
    scene
}

/// The piece under the ray through `pos` in a viewport `size` points
/// across: the nearest triangle it hits.
pub fn pick(frame: &DrapeFrame, cam: &OrbitCamera, size: Vec2, pos: Vec2) -> Option<usize> {
    let (origin, dir) = cam.ray(Vec2::ZERO, size, pos);
    let mut best: Option<(f32, u32)> = None;
    for t in &frame.triangles {
        let [a, b, c] = t.map(|i| frame.positions[i as usize]);
        if let Some(d) = hit(origin, dir, a, b, c)
            && best.is_none_or(|(bd, _)| d < bd)
        {
            best = Some((d, t[0]));
        }
    }
    best.map(|(_, v)| frame.vertex_piece[v as usize] as usize)
}

/// Möller–Trumbore: distance along the ray to triangle `abc`.
fn hit(origin: Vec3, dir: Vec3, a: Vec3, b: Vec3, c: Vec3) -> Option<f32> {
    let (e1, e2) = (b - a, c - a);
    let p = dir.cross(e2);
    let det = e1.dot(p);
    if det.abs() < 1e-9 {
        return None;
    }
    let s = origin - a;
    let u = s.dot(p) / det;
    let q = s.cross(e1);
    let v = dir.dot(q) / det;
    let t = e2.dot(q) / det;
    (u >= 0.0 && v >= 0.0 && u + v <= 1.0 && t > 0.0).then_some(t)
}

fn ribbon(scene: &mut Scene, eye: Vec3, p: Vec3, q: Vec3, width: f32, color: [f32; 4]) {
    let to_eye = (eye - (p + q) * 0.5).normalize();
    let side = (q - p).cross(to_eye).normalize_or_zero() * (width * 0.5);
    let lift = to_eye * SEAM_LIFT;
    let base = scene.vertices.len() as u32;
    for corner in [p - side, p + side, q + side, q - side] {
        scene.vertices.push(Vertex::new(corner + lift, Vec3::ZERO, color));
    }
    scene.indices.extend([base, base + 1, base + 2, base, base + 2, base + 3]);
}

/// Gamma-space color in 0..1, mixed in gamma space like egui's
/// `lerp_to_gamma`, so the two UIs tint alike.
fn srgb(c: [u8; 3]) -> [f32; 3] {
    c.map(|c| c as f32 / 255.0)
}

fn mix(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [0, 1, 2].map(|i| a[i] + (b[i] - a[i]) * t)
}

fn strain_color(strain: f32) -> [f32; 3] {
    let s = strain.max(0.0);
    for w in STRAIN_STOPS.windows(2) {
        let ((a, ca), (b, cb)) = (w[0], w[1]);
        if s <= b {
            return mix(srgb(ca), srgb(cb), (s - a) / (b - a));
        }
    }
    srgb(STRAIN_STOPS[STRAIN_STOPS.len() - 1].1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_ray_through_the_middle_picks_the_triangle_in_front() {
        let frame = DrapeFrame {
            positions: vec![
                Vec3::new(-1.0, 0.0, 0.5),
                Vec3::new(1.0, 0.0, 0.5),
                Vec3::new(0.0, 3.0, 0.5),
                Vec3::new(-1.0, 0.0, -0.5),
                Vec3::new(1.0, 0.0, -0.5),
                Vec3::new(0.0, 3.0, -0.5),
            ],
            triangles: vec![[3, 4, 5], [0, 1, 2]],
            vertex_piece: vec![0, 0, 0, 1, 1, 1],
            ..Default::default()
        };
        let cam = OrbitCamera::default();
        let size = Vec2::new(400.0, 300.0);
        assert_eq!(pick(&frame, &cam, size, size * 0.5), Some(0), "the nearer sheet faces the camera");
        assert_eq!(pick(&frame, &cam, size, Vec2::new(1.0, 1.0)), None);
    }
}
