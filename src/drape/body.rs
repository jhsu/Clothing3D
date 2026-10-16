//! A stand-in dress form until real mannequins can be loaded: a torso of
//! stadium-shaped cross-sections, with neck, shoulders and a stand. The
//! colliders are capsules; the drawn mesh is traced from them, so what you
//! see is what the cloth rests on.
//!
//! Metres, Y up, standing on the floor at the origin and facing +Z.
//! Proportions are roughly a misses 10: bust 90 cm, waist 74 cm, hip 98 cm.

use clothes3d_sim::Collider;

use super::arrange::{ArrangementPoint, Surface};
use clothes3d_sim::glam::{DVec3, Vec3};

/// Torso cross-sections from the hip up: height, half-length of the flat
/// middle across the body, and the radius rounding it off front and back.
const TORSO: [(f64, f64, f64); 9] = [
    (0.80, 0.065, 0.100),
    (0.88, 0.075, 0.108),
    (0.97, 0.065, 0.095),
    (1.05, 0.055, 0.083),
    (1.15, 0.060, 0.090),
    (1.26, 0.070, 0.098),
    (1.34, 0.080, 0.090),
    (1.40, 0.085, 0.075),
    (1.43, 0.065, 0.060),
];

/// Spacing of the collider capsules stacked up the torso (m); close enough
/// that the dips between them stay under a millimetre.
const SLICE: f64 = 0.02;

/// Height of the shoulder line, where pieces are first hung.
pub const SHOULDER_HEIGHT: f64 = 1.45;

/// Arrangement surface around the torso: about 4 cm clear of it at the
/// bust and hip, and clear of the shoulders.
const TORSO_SURFACE: Surface = Surface { base: DVec3::ZERO, axis: DVec3::Y, e1: DVec3::Z, a: 0.15, b: 0.24 };

/// Arm surface on the form's left (+X): around where an arm would hang,
/// 40° out from straight down, with its base at the shoulder point and
/// angles starting from the top of the arm.
fn arm_surface(side: f64) -> Surface {
    let (sin, cos) = 40f64.to_radians().sin_cos();
    Surface {
        base: DVec3::new(0.22 * side, 1.42, 0.0),
        axis: DVec3::new(-sin * side, cos, 0.0),
        e1: DVec3::new(cos * side, sin, 0.0),
        a: 0.07,
        b: 0.07,
    }
}

/// Where pieces can be arranged on the form. The form faces +Z, so its
/// left is +X.
pub fn arrangement_points() -> [ArrangementPoint; 8] {
    use std::f64::consts::{FRAC_PI_2, PI};
    let torso = |id, name, angle, top| ArrangementPoint { id, name, surface: TORSO_SURFACE, angle, top };
    let arm = |id, name, side| ArrangementPoint { id, name, surface: arm_surface(side), angle: 0.0, top: 0.0 };
    [
        torso("front", "Front", 0.0, SHOULDER_HEIGHT + 0.03),
        torso("back", "Back", PI, SHOULDER_HEIGHT + 0.03),
        torso("left_side", "Left side", FRAC_PI_2, 1.30),
        torso("right_side", "Right side", -FRAC_PI_2, 1.30),
        torso("front_hip", "Front hip", 0.0, 1.08),
        torso("back_hip", "Back hip", PI, 1.08),
        arm("left_arm", "Left arm", 1.0),
        arm("right_arm", "Right arm", -1.0),
    ]
}

pub fn arrangement_point(id: &str) -> Option<ArrangementPoint> {
    arrangement_points().into_iter().find(|p| p.id == id)
}

/// Torso section at height `y`, interpolated between [`TORSO`] rows.
fn section(y: f64) -> (f64, f64) {
    let i = TORSO.partition_point(|r| r.0 <= y).clamp(1, TORSO.len() - 1);
    let (a, b) = (TORSO[i - 1], TORSO[i]);
    let t = ((y - a.0) / (b.0 - a.0)).clamp(0.0, 1.0);
    (a.1 + (b.1 - a.1) * t, a.2 + (b.2 - a.2) * t)
}

/// Shapes besides the torso: neck, two shoulder slopes, the stand's pole.
fn limbs() -> [(DVec3, DVec3, f64); 4] {
    [
        (DVec3::new(0.0, 1.43, 0.0), DVec3::new(0.0, 1.56, 0.0), 0.055),
        (DVec3::new(-0.05, 1.45, 0.0), DVec3::new(-0.17, 1.40, 0.0), 0.045),
        (DVec3::new(0.05, 1.45, 0.0), DVec3::new(0.17, 1.40, 0.0), 0.045),
        (DVec3::new(0.0, 0.0, 0.0), DVec3::new(0.0, 0.80, 0.0), 0.015),
    ]
}

/// Torso colliders: horizontal capsules every [`SLICE`] up the torso.
fn torso() -> Vec<Collider> {
    let (bottom, top) = (TORSO[0].0, TORSO[TORSO.len() - 1].0);
    let n = ((top - bottom) / SLICE).ceil() as usize;
    (0..=n)
        .map(|k| {
            let y = bottom + (top - bottom) * k as f64 / n as f64;
            let (half, radius) = section(y);
            Collider::Capsule { a: DVec3::new(-half, y, 0.0), b: DVec3::new(half, y, 0.0), radius }
        })
        .collect()
}

/// Colliders: the torso, the limbs, and the floor.
pub fn colliders() -> Vec<Collider> {
    let mut out = torso();
    out.extend(limbs().map(|(a, b, radius)| Collider::Capsule { a, b, radius }));
    out.push(Collider::ground(0.0));
    out
}

/// A triangle mesh with per-vertex normals.
#[derive(Default)]
pub struct Mesh {
    pub positions: Vec<Vec3>,
    pub normals: Vec<Vec3>,
    pub indices: Vec<u32>,
}

impl Mesh {
    /// Join rings of `n` points each into a tube; `close` caps both ends.
    fn add_tube(&mut self, rings: &[Vec<(Vec3, Vec3)>], close: bool) {
        let base = self.positions.len() as u32;
        let n = rings[0].len() as u32;
        for ring in rings {
            for &(p, normal) in ring {
                self.positions.push(p);
                self.normals.push(normal);
            }
        }
        for r in 0..rings.len() as u32 - 1 {
            for i in 0..n {
                let (a, b) = (base + r * n + i, base + r * n + (i + 1) % n);
                let (c, d) = (a + n, b + n);
                self.indices.extend([a, b, d, a, d, c]);
            }
        }
        if close {
            for (ring, down) in [(0, true), (rings.len() as u32 - 1, false)] {
                let center = rings[ring as usize].iter().map(|r| r.0).sum::<Vec3>() / n as f32;
                let c = self.positions.len() as u32;
                self.positions.push(center);
                self.normals.push(if down { Vec3::NEG_Y } else { Vec3::Y });
                for i in 0..n {
                    let (a, b) = (base + ring * n + i, base + ring * n + (i + 1) % n);
                    self.indices.extend(if down { [c, b, a] } else { [c, a, b] });
                }
            }
        }
    }

    /// Capsule from `a` to `b`.
    fn add_capsule(&mut self, a: Vec3, b: Vec3, radius: f32) {
        let axis = (b - a).normalize();
        let side = axis.any_orthonormal_vector();
        let up = axis.cross(side);
        const AROUND: usize = 24;
        const CAP: usize = 6;
        let mut rings = Vec::new();
        // Hemisphere at `a`, cylinder, hemisphere at `b`.
        for k in 0..=2 * CAP + 1 {
            let (center, lat) = if k <= CAP {
                (a, -std::f32::consts::FRAC_PI_2 * (1.0 - k as f32 / CAP as f32))
            } else {
                (b, std::f32::consts::FRAC_PI_2 * ((k - CAP - 1) as f32 / CAP as f32))
            };
            let ring = (0..AROUND)
                .map(|i| {
                    let lon = std::f32::consts::TAU * i as f32 / AROUND as f32;
                    let normal = (side * lon.cos() + up * lon.sin()) * lat.cos() + axis * lat.sin();
                    (center + normal * radius, normal)
                })
                .collect();
            rings.push(ring);
        }
        self.add_tube(&rings, false);
    }
}

/// The form's surface for drawing.
pub fn mesh() -> Mesh {
    let mut mesh = Mesh::default();
    // Trace the torso colliders' outer surface ring by ring, from the bottom
    // of the lowest capsule to the top of the highest: along each direction
    // out from the middle, bisect for where the surface is.
    const AROUND: usize = 64;
    let torso = torso();
    let outside = |p: DVec3| torso.iter().all(|c| c.distance(p).0 > 0.0);
    let (first, last) = (TORSO[0], TORSO[TORSO.len() - 1]);
    let (y0, y1) = (first.0 - first.2, last.0 + last.2);
    let steps = 160;
    let rings: Vec<Vec<(Vec3, Vec3)>> = (0..=steps)
        .map(|k| {
            let y = y0 + (y1 - y0) * k as f64 / steps as f64;
            (0..AROUND)
                .map(|i| {
                    let a = std::f64::consts::TAU * i as f64 / AROUND as f64;
                    let dir = DVec3::new(a.cos(), 0.0, a.sin());
                    let (mut lo, mut hi) = (0.0, 0.5);
                    if outside(DVec3::new(0.0, y, 0.0)) {
                        hi = 0.0;
                    }
                    for _ in 0..30 {
                        let mid = 0.5 * (lo + hi);
                        if outside(DVec3::new(0.0, y, 0.0) + dir * mid) {
                            hi = mid;
                        } else {
                            lo = mid;
                        }
                    }
                    ((DVec3::new(0.0, y, 0.0) + dir * hi).as_vec3(), Vec3::ZERO)
                })
                .collect()
        })
        .collect();
    // Normals from differences across neighbouring points. Vertically they
    // span about two capsule spacings, which evens out the shallow ribs
    // between capsules that would otherwise show as bands.
    let span = ((2.0 * SLICE) / ((y1 - y0) / steps as f64)).round() as usize;
    let rings: Vec<Vec<(Vec3, Vec3)>> = (0..rings.len())
        .map(|k| {
            let (below, above) = (&rings[k.saturating_sub(span)], &rings[(k + span).min(rings.len() - 1)]);
            (0..AROUND)
                .map(|i| {
                    let p = rings[k][i].0;
                    let around = rings[k][(i + 1) % AROUND].0 - rings[k][(i + AROUND - 1) % AROUND].0;
                    let up = above[i].0 - below[i].0;
                    let mut n = around.cross(up).normalize_or(Vec3::Y);
                    if n.dot(Vec3::new(p.x, 0.0, p.z)) < 0.0 {
                        n = -n;
                    }
                    (p, n)
                })
                .collect()
        })
        .collect();
    mesh.add_tube(&rings, false);
    for (a, b, r) in limbs() {
        mesh.add_capsule(a.as_vec3(), b.as_vec3(), r as f32);
    }
    mesh
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Girth of the stadium at height `y` (m).
    fn girth(y: f64) -> f64 {
        let (half, r) = section(y);
        4.0 * half + std::f64::consts::TAU * r
    }

    #[test]
    fn proportions_are_plausible() {
        assert!((girth(1.26) - 0.90).abs() < 0.05, "bust {}", girth(1.26));
        assert!((girth(1.05) - 0.74).abs() < 0.05, "waist {}", girth(1.05));
        assert!((girth(0.88) - 0.98).abs() < 0.05, "hip {}", girth(0.88));
    }

    #[test]
    fn drawn_surface_is_what_collides() {
        let torso = torso();
        let m = mesh();
        // The traced torso comes first: 161 rings of 64, poles aside.
        for p in &m.positions[64..160 * 64] {
            let d = torso.iter().map(|c| c.distance(p.as_dvec3()).0).fold(f64::MAX, f64::min);
            assert!(d.abs() < 0.001, "{p} off the colliders by {d}");
        }
        // Normals point outwards.
        let p = m.positions[80 * 64];
        assert!(m.normals[80 * 64].dot(Vec3::new(p.x, 0.0, p.z)) > 0.0);
    }

    #[test]
    fn arrangement_surfaces_clear_the_form() {
        let colliders = colliders();
        let clear = |p: DVec3| colliders.iter().map(|c| c.distance(p).0).fold(f64::MAX, f64::min);
        // All the way round the torso surface, from the hip to above the
        // shoulders.
        for k in 0..=40 {
            let y = 0.8 + 0.7 * k as f64 / 40.0;
            for i in 0..72 {
                let t = std::f64::consts::TAU * i as f64 / 72.0;
                let s = TORSO_SURFACE;
                let p = DVec3::new(s.b * t.sin(), y, s.a * t.cos());
                assert!(clear(p) > 0.02, "torso surface at {p} is {} from the form", clear(p));
            }
        }
        // A sleeve's top, and its underarm 15 cm down.
        for side in [1.0, -1.0] {
            for point in arrangement_points().iter().filter(|p| p.surface.a < 0.1 && p.surface.base.x * side > 0.0) {
                let (top, _) = point.position();
                assert!(clear(top) > 0.02, "{} at {top}", point.id);
                let s = point.surface;
                let under = s.base - s.axis * 0.15 - s.e1 * s.a;
                assert!(clear(under) > 0.02, "{} underarm at {under}", point.id);
            }
        }
    }
}
