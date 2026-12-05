//! Arrangement points: where pieces start out around the body before
//! draping, like CLO's arrangement points. Each lies on a surface a little
//! way out from the body, an elliptic cylinder around the torso or a limb;
//! a piece is wrapped onto it with its distances kept, its middle on the
//! point and its top edge at the point's height. Clearance grows the
//! surface outwards and upwards alike, so outer layers start outside and
//! above inner ones.

use clothes3d_core::model::{Arrangement, Placement3d, Vec2};
use clothes3d_sim::glam::{DQuat, DVec3};

/// An elliptic cylinder around `axis` through `base`: semi-axis `a` along
/// `e1` and `b` along `axis × e1`. Angles run from `e1` towards `axis × e1`,
/// so a piece wrapped onto it faces out with its right going that way.
#[derive(Clone, Copy, Debug)]
pub struct Surface {
    pub base: DVec3,
    pub axis: DVec3,
    pub e1: DVec3,
    pub a: f64,
    pub b: f64,
}

impl Surface {
    fn e2(&self) -> DVec3 {
        self.axis.cross(self.e1)
    }
}

/// A named spot to arrange pieces on.
#[derive(Clone, Copy, Debug)]
pub struct ArrangementPoint {
    pub id: &'static str,
    pub name: &'static str,
    pub surface: Surface,
    /// Angle around the surface of the piece's middle (radians).
    pub angle: f64,
    /// Height along the axis, from `base`, of the piece's top edge (m).
    pub top: f64,
}

impl ArrangementPoint {
    /// Where the point is, and the way out from the surface there.
    pub fn position(&self) -> (DVec3, DVec3) {
        let s = &self.surface;
        let (sin, cos) = self.angle.sin_cos();
        let out = (s.e1 * (cos * s.b) + s.e2() * (sin * s.a)).normalize();
        (s.base + s.axis * self.top + s.e1 * (s.a * cos) + s.e2() * (s.b * sin), out)
    }

    /// Wrap a piece's flat points (mm) onto the surface as `arrangement`
    /// says.
    pub fn place(&self, arrangement: &Arrangement, points: &[Vec2]) -> Vec<DVec3> {
        if points.is_empty() {
            return Vec::new();
        }
        let (lo, hi) = points.iter().fold((Vec2::new(f64::MAX, f64::MAX), Vec2::new(f64::MIN, f64::MIN)), |(lo, hi), p| {
            (Vec2::new(lo.x.min(p.x), lo.y.min(p.y)), Vec2::new(hi.x.max(p.x), hi.y.max(p.y)))
        });
        let center = (lo + hi) * 0.5;
        let (sin, cos) = arrangement.rotation.to_radians().sin_cos();
        // Turned and mirrored about the middle, in metres.
        let local: Vec<Vec2> = points
            .iter()
            .map(|&p| {
                let d = p - center;
                let d = if arrangement.flipped { Vec2::new(-d.x, d.y) } else { d };
                Vec2::new(d.x * cos - d.y * sin, d.x * sin + d.y * cos) * 1e-3
            })
            .collect();
        let top = local.iter().map(|p| p.y).fold(f64::MIN, f64::max);
        let s = &self.surface;
        let grow = arrangement.clearance * 1e-3;
        let ellipse = Ellipse::new(s.a + grow, s.b + grow);
        let start = ellipse.arc_at(self.angle);
        let offset = arrangement.offset * 1e-3;
        local
            .iter()
            .map(|p| {
                let angle = ellipse.angle_at(start + p.x + offset.x);
                let (sin, cos) = angle.sin_cos();
                // The surface grows over the top as well as around, so an
                // outer layer starts above an inner one at the shoulders.
                let height = self.top + grow + p.y - top + offset.y;
                s.base + s.axis * height + s.e1 * (ellipse.a * cos) + s.e2() * (ellipse.b * sin)
            })
            .collect()
    }
}

impl ArrangementPoint {
    /// The surface grown by a piece's clearance (mm), as an ellipse.
    fn ellipse(&self, clearance: f64) -> Ellipse {
        let grow = clearance * 1e-3;
        Ellipse::new(self.surface.a + grow, self.surface.b + grow)
    }

    /// Where a ray first meets the surface grown by `clearance` (mm).
    pub fn ray_hit(&self, clearance: f64, origin: DVec3, dir: DVec3) -> Option<DVec3> {
        let s = &self.surface;
        let e = self.ellipse(clearance);
        // In the cylinder's frame, scaled to a unit circle.
        let flat = |v: DVec3| (v.dot(s.e1) / e.a, v.dot(s.e2()) / e.b);
        let (ox, oy) = flat(origin - s.base);
        let (dx, dy) = flat(dir);
        let a = dx * dx + dy * dy;
        if a < 1e-18 {
            return None;
        }
        let b = 2.0 * (ox * dx + oy * dy);
        let c = ox * ox + oy * oy - 1.0;
        let disc = b * b - 4.0 * a * c;
        if disc < 0.0 {
            return None;
        }
        let root = disc.sqrt();
        let t = [(-b - root) / (2.0 * a), (-b + root) / (2.0 * a)].into_iter().find(|&t| t > 0.0)?;
        Some(origin + dir * t)
    }

    /// Position `q` on the surface grown by `clearance` (mm) as an
    /// arrangement offset would measure it (mm): around from the point,
    /// towards a piece's right, and up from its top.
    pub fn surface_offset(&self, clearance: f64, q: DVec3) -> Vec2 {
        let s = &self.surface;
        let e = self.ellipse(clearance);
        let rel = q - s.base;
        let angle = (rel.dot(s.e2()) / e.b).atan2(rel.dot(s.e1) / e.a);
        let mut around = e.arc_at(angle) - e.arc_at(self.angle);
        // The short way round.
        let p = e.perimeter();
        around -= (around / p).round() * p;
        Vec2::new(around, rel.dot(s.axis) - self.top - clearance * 1e-3) * 1e3
    }
}

/// Place a piece's flat points (mm) rigidly in 3D world space (metres, Y up)
/// according to [`Placement3d`].
pub fn place_3d(placement: &Placement3d, points: &[Vec2]) -> Vec<DVec3> {
    if points.is_empty() {
        return Vec::new();
    }
    let (lo, hi) = points.iter().fold((Vec2::new(f64::MAX, f64::MAX), Vec2::new(f64::MIN, f64::MIN)), |(lo, hi), p| {
        (Vec2::new(lo.x.min(p.x), lo.y.min(p.y)), Vec2::new(hi.x.max(p.x), hi.y.max(p.y)))
    });
    let center = (lo + hi) * 0.5;
    let [rx, ry, rz] = placement.rotation.map(f64::to_radians);
    let rot = DQuat::from_rotation_y(ry) * DQuat::from_rotation_x(rx) * DQuat::from_rotation_z(rz);
    let origin = DVec3::from_array(placement.position) * 1e-3;
    points
        .iter()
        .map(|&p| {
            let d = (p - center) * 1e-3;
            let x = if placement.flipped { -d.x } else { d.x };
            origin + rot * DVec3::new(x, d.y, 0.0)
        })
        .collect()
}

/// Samples around an ellipse for converting between angle and arc length.
const ARC_SAMPLES: usize = 720;

/// An ellipse `(a cos t, b sin t)` with its arc length tabulated.
struct Ellipse {
    a: f64,
    b: f64,
    /// Arc length from angle 0 to each sample's angle; the last entry is
    /// the perimeter.
    arc: Vec<f64>,
}

impl Ellipse {
    fn new(a: f64, b: f64) -> Self {
        let step = std::f64::consts::TAU / ARC_SAMPLES as f64;
        let point = |k: usize| {
            let t = k as f64 * step;
            Vec2::new(a * t.cos(), b * t.sin())
        };
        let mut arc = vec![0.0; ARC_SAMPLES + 1];
        for k in 1..=ARC_SAMPLES {
            arc[k] = arc[k - 1] + (point(k) - point(k - 1)).length();
        }
        Self { a, b, arc }
    }

    fn perimeter(&self) -> f64 {
        self.arc[ARC_SAMPLES]
    }

    /// Arc length from angle 0 to `angle`, counting whole turns.
    fn arc_at(&self, angle: f64) -> f64 {
        let tau = std::f64::consts::TAU;
        let turns = (angle / tau).floor();
        let f = (angle - turns * tau) / tau * ARC_SAMPLES as f64;
        let k = (f.floor() as usize).min(ARC_SAMPLES - 1);
        let within = self.arc[k] + (self.arc[k + 1] - self.arc[k]) * (f - k as f64);
        turns * self.perimeter() + within
    }

    /// Angle at arc length `s` from angle 0; the inverse of [`Self::arc_at`].
    fn angle_at(&self, s: f64) -> f64 {
        let p = self.perimeter();
        let turns = (s / p).floor();
        let within = s - turns * p;
        let k = self.arc.partition_point(|&a| a <= within).clamp(1, ARC_SAMPLES) - 1;
        let f = (within - self.arc[k]) / (self.arc[k + 1] - self.arc[k]);
        (turns + (k as f64 + f) / ARC_SAMPLES as f64) * std::f64::consts::TAU
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn front() -> ArrangementPoint {
        let surface = Surface { base: DVec3::ZERO, axis: DVec3::Y, e1: DVec3::Z, a: 0.15, b: 0.23 };
        ArrangementPoint { id: "front", name: "Front", surface, angle: 0.0, top: 1.5 }
    }

    fn rect(w: f64, h: f64) -> Vec<Vec2> {
        let mut out = Vec::new();
        for i in 0..=20 {
            for j in 0..=20 {
                out.push(Vec2::new(w * i as f64 / 20.0, h * j as f64 / 20.0));
            }
        }
        out
    }

    #[test]
    fn arc_length_round_trips() {
        let e = Ellipse::new(0.15, 0.23);
        for angle in [-7.0, -1.0, 0.0, 0.3, 2.0, 5.5, 9.0] {
            assert!((e.angle_at(e.arc_at(angle)) - angle).abs() < 1e-9, "{angle}");
        }
        let circle = Ellipse::new(0.1, 0.1);
        assert!((circle.perimeter() - std::f64::consts::TAU * 0.1).abs() < 1e-5);
    }

    #[test]
    fn pieces_wrap_with_distances_kept() {
        let pts = rect(400.0, 600.0);
        let x = front().place(&Arrangement::at("front"), &pts);
        // Middle of the top edge on the point; top at its height.
        let top_middle = x[10 * 21 + 20];
        assert!((top_middle - DVec3::new(0.0, 1.5, 0.15)).length() < 1e-9, "{top_middle}");
        // Distances along rows kept; the right side goes to +X from the front.
        let row: f64 = (0..20).map(|i| (x[(i + 1) * 21] - x[i * 21]).length()).sum();
        assert!((row - 0.4).abs() < 1e-3, "{row}");
        assert!(x[20 * 21].x > 0.1 && x[0].x < -0.1);
        // Bottom edge 600 mm down.
        assert!((x[0].y - 0.9).abs() < 1e-9);
    }

    #[test]
    fn offsets_turns_and_flips() {
        let pts = rect(200.0, 200.0);
        let p = front();
        let moved = Arrangement { offset: Vec2::new(0.0, -100.0), clearance: 20.0, ..Arrangement::at("front") };
        let x = p.place(&moved, &pts);
        assert!((x[10 * 21 + 20] - DVec3::new(0.0, 1.42, 0.17)).length() < 1e-9);
        // Flipped, the piece's right edge lands on the left.
        let flipped = p.place(&Arrangement { flipped: true, ..Arrangement::at("front") }, &pts);
        assert!(flipped[20 * 21].x < 0.0);
        // A quarter turn counter-clockwise puts the right edge on top.
        let turned = p.place(&Arrangement { rotation: 90.0, ..Arrangement::at("front") }, &pts);
        assert!((turned[20 * 21 + 10].y - 1.5).abs() < 1e-9);
    }

    #[test]
    fn rays_find_surface_offsets() {
        let p = front();
        // Straight at the front, 100 mm under the point's top.
        let hit = p.ray_hit(0.0, DVec3::new(0.0, 1.4, 2.0), DVec3::NEG_Z).unwrap();
        assert!((hit - DVec3::new(0.0, 1.4, 0.15)).length() < 1e-9, "{hit}");
        let o = p.surface_offset(0.0, hit);
        assert!(o.x.abs() < 1e-6 && (o.y + 100.0).abs() < 1e-6, "{o:?}");
        // A placed piece's top middle measures as its offset.
        let a = Arrangement { offset: Vec2::new(120.0, -40.0), clearance: 15.0, ..Arrangement::at("front") };
        let x = p.place(&a, &rect(100.0, 100.0));
        let o = p.surface_offset(15.0, x[10 * 21 + 20]);
        assert!((o - a.offset).length() < 0.2, "{o:?}");
        // Missing the surface.
        assert!(p.ray_hit(0.0, DVec3::new(1.0, 1.4, 2.0), DVec3::NEG_Z).is_none());
    }

    #[test]
    fn position_faces_out() {
        let (at, out) = front().position();
        assert!((at - DVec3::new(0.0, 1.5, 0.15)).length() < 1e-12);
        assert!((out - DVec3::Z).length() < 1e-12);
    }

    #[test]
    fn free_placement_orients_box_panels_rigidly() {
        let pts = vec![Vec2::new(0.0, 0.0), Vec2::new(200.0, 0.0), Vec2::new(200.0, 100.0), Vec2::new(0.0, 100.0)];
        // Flat base panel on floor (rx = 90°): normal faces -Y, centered at (0, 10 mm, 0).
        let base = place_3d(&Placement3d::new([0.0, 10.0, 0.0], [90.0, 0.0, 0.0]), &pts);
        for p in &base {
            assert!((p.y - 0.010).abs() < 1e-9, "base should lie flat at y=0.01: {p}");
        }
        let n = (base[1] - base[0]).cross(base[3] - base[0]).normalize();
        assert!((n - DVec3::NEG_Y).length() < 1e-9, "base front faces down: {n}");
        // Right side panel (ry = 90°): normal faces +X.
        let right = place_3d(&Placement3d::new([100.0, 150.0, 0.0], [0.0, 90.0, 0.0]), &pts);
        let nr = (right[1] - right[0]).cross(right[3] - right[0]).normalize();
        assert!((nr - DVec3::X).length() < 1e-9, "right panel faces +X: {nr}");
        assert!(((right[1] - right[0]).length() - 0.2).abs() < 1e-9);
    }
}
