//! Static shapes the cloth rests on, queried as signed distances.

use glam::DVec3;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Collider {
    /// Half-space below the plane through `point` facing `normal`.
    Plane { point: DVec3, normal: DVec3 },
    Sphere { center: DVec3, radius: f64 },
    /// Segment `a`–`b` swept by a sphere of `radius`.
    Capsule { a: DVec3, b: DVec3, radius: f64 },
}

impl Collider {
    /// Ground plane at height `y`.
    pub fn ground(y: f64) -> Self {
        Self::Plane { point: DVec3::new(0.0, y, 0.0), normal: DVec3::Y }
    }

    /// Signed distance from `p` to the surface (negative inside) and the
    /// outward normal there.
    pub fn distance(&self, p: DVec3) -> (f64, DVec3) {
        match *self {
            Self::Plane { point, normal } => {
                let n = normal.normalize();
                ((p - point).dot(n), n)
            }
            Self::Sphere { center, radius } => from_core(p, center, radius),
            Self::Capsule { a, b, radius } => {
                let ab = b - a;
                let t = ((p - a).dot(ab) / ab.length_squared().max(1e-30)).clamp(0.0, 1.0);
                from_core(p, a + ab * t, radius)
            }
        }
    }
}

/// Distance from `p` to a sphere of `radius` around `core`.
fn from_core(p: DVec3, core: DVec3, radius: f64) -> (f64, DVec3) {
    let d = p - core;
    let len = d.length();
    let n = if len > 1e-12 { d / len } else { DVec3::Y };
    (len - radius, n)
}
