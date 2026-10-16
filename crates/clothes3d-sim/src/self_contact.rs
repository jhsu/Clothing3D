//! Cloth-on-cloth contact, after Offset Geometric Contact (Chen et al.,
//! SIGGRAPH 2025), simplified for Vertex Block Descent.
//!
//! Each sub-step starts by finding, with a uniform grid, every
//! vertex–triangle and edge–edge pair closer than the vertices' query
//! radius. Pairs closer than the contact radius push apart with a penalty
//! (and rub with friction), added to each vertex's local energy like body
//! contact. Every vertex is also kept within [`BOUND`] of the distance to
//! its nearest detected pair (its *bound*), so no two primitives can pass
//! through each other before the next detection: a pair `d` apart closes
//! by less than `2·BOUND·d < d`.
//!
//! Pairs that aren't folded onto each other are skipped: those a couple of
//! mesh edges apart (counting stitches as edges), and those not much
//! closer than the distance between them through the cloth ([`FOLD`]).
//! On smooth cloth they're always close, and bending keeps them apart.

use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};

use glam::{DMat3, DVec3};

/// Fraction of the distance to its nearest pair a vertex may move per
/// sub-step. Under one half, so neither side of a pair reaches the other.
pub const BOUND: f64 = 0.4;

/// Mesh hops (edges and stitches) within which pairs are skipped.
pub const SKIP_HOPS: usize = 2;

/// Pairs count only once this much closer than the distance between them
/// through the cloth: folded onto each other. Neighbours across a smooth
/// stretch of cloth are as far apart as through it, and bending and
/// stretch keep them so; counting them would needlessly hold back cloth
/// moving fast as a whole.
pub const FOLD: f64 = 0.5;

/// How contacts push and rub.
#[derive(Clone, Copy, Debug)]
pub struct ContactParams {
    /// Distance held between the primitives (m).
    pub radius: f64,
    /// Penalty stiffness (N/m).
    pub stiffness: f64,
    /// Coulomb friction coefficient.
    pub friction: f64,
    /// Relative sliding this sub-step under which friction holds still (m).
    pub still: f64,
}

/// A pair of primitives that may touch. Corners: vertex–triangle is
/// `[p, a, b, c]`; edge–edge is `[a0, a1, b0, b1]`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Contact {
    pub v: [u32; 4],
    pub edge_edge: bool,
}

impl Contact {
    /// Separation `Σ cⱼ·xⱼ` from the second primitive's closest point to
    /// the first's, and the coefficients `cⱼ`.
    pub fn separation(&self, x: [DVec3; 4]) -> (DVec3, [f64; 4]) {
        if self.edge_edge {
            let (s, t) = segments_closest(x[0], x[1], x[2], x[3]);
            let c = [1.0 - s, s, t - 1.0, -t];
            (x[0] * c[0] + x[1] * c[1] + x[2] * c[2] + x[3] * c[3], c)
        } else {
            let w = triangle_closest(x[0], x[1], x[2], x[3]);
            let c = [1.0, -w[0], -w[1], -w[2]];
            (x[0] - (x[1] * w[0] + x[2] * w[1] + x[3] * w[2]), c)
        }
    }

    /// For an edge–edge pair, whether the edges are closest at points
    /// inside both, not at an end of either.
    pub fn edges_cross_inside(&self, x: [DVec3; 4]) -> bool {
        const END: f64 = 1e-6;
        let (s, t) = segments_closest(x[0], x[1], x[2], x[3]);
        s > END && s < 1.0 - END && t > END && t < 1.0 - END
    }

    /// Distance between the primitives.
    pub fn distance(&self, x: [DVec3; 4]) -> f64 {
        self.separation(x).0.length()
    }

    /// Penalty `½·k·(r − d)²` closer than `r`, and for corner `c` its
    /// gradient and Gauss–Newton Hessian, plus lagged friction against the
    /// pair's relative sliding (`Σ cⱼ·Δxⱼ` for the corners' moves this
    /// sub-step). `None` when apart.
    pub fn vertex_terms(&self, x: [DVec3; 4], moved: [DVec3; 4], c: usize, p: &ContactParams) -> Option<(f64, DVec3, DMat3)> {
        let (r, k, mu) = (p.radius, p.stiffness, p.friction);
        let (sep, coef) = self.separation(x);
        let d = sep.length();
        if d >= r || d < 1e-12 {
            return None;
        }
        let n = sep / d;
        let force = k * (r - d);
        let cj = coef[c];
        let nn = DMat3::from_cols(n * n.x, n * n.y, n * n.z);
        let mut grad = -n * (force * cj);
        let mut hess = nn * (k * cj * cj);
        if mu > 0.0 {
            let rel: DVec3 = (0..4).map(|j| moved[j] * coef[j]).sum();
            let tangent = DMat3::IDENTITY - nn;
            let slide = tangent * rel;
            let scale = mu * force / slide.length().max(p.still);
            grad += slide * (scale * cj);
            hess += tangent * (scale * cj * cj);
        }
        Some((0.5 * k * (r - d) * (r - d), grad, hess))
    }

    pub fn energy(&self, x: [DVec3; 4], r: f64, k: f64) -> f64 {
        let d = self.distance(x);
        if d < r { 0.5 * k * (r - d) * (r - d) } else { 0.0 }
    }
}

/// Barycentric weights of the point of triangle `abc` closest to `p`
/// (Ericson, Real-Time Collision Detection, 5.1.5).
pub fn triangle_closest(p: DVec3, a: DVec3, b: DVec3, c: DVec3) -> [f64; 3] {
    let (ab, ac, ap) = (b - a, c - a, p - a);
    let (d1, d2) = (ab.dot(ap), ac.dot(ap));
    if d1 <= 0.0 && d2 <= 0.0 {
        return [1.0, 0.0, 0.0];
    }
    let bp = p - b;
    let (d3, d4) = (ab.dot(bp), ac.dot(bp));
    if d3 >= 0.0 && d4 <= d3 {
        return [0.0, 1.0, 0.0];
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        let v = d1 / (d1 - d3);
        return [1.0 - v, v, 0.0];
    }
    let cp = p - c;
    let (d5, d6) = (ab.dot(cp), ac.dot(cp));
    if d6 >= 0.0 && d5 <= d6 {
        return [0.0, 0.0, 1.0];
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        let w = d2 / (d2 - d6);
        return [1.0 - w, 0.0, w];
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && (d4 - d3) >= 0.0 && (d5 - d6) >= 0.0 {
        let w = (d4 - d3) / ((d4 - d3) + (d5 - d6));
        return [0.0, 1.0 - w, w];
    }
    let denom = va + vb + vc;
    if denom.abs() < 1e-300 {
        return [1.0, 0.0, 0.0];
    }
    let (v, w) = (vb / denom, vc / denom);
    [1.0 - v - w, v, w]
}

/// Parameters `(s, t)` of the closest points `p0 + s·(p1 − p0)` and
/// `q0 + t·(q1 − q0)` of two segments (Ericson 5.1.9).
pub fn segments_closest(p0: DVec3, p1: DVec3, q0: DVec3, q1: DVec3) -> (f64, f64) {
    let (d1, d2, r) = (p1 - p0, q1 - q0, p0 - q0);
    let (a, e, f) = (d1.length_squared(), d2.length_squared(), d2.dot(r));
    const EPS: f64 = 1e-24;
    if a <= EPS && e <= EPS {
        return (0.0, 0.0);
    }
    if a <= EPS {
        return (0.0, (f / e).clamp(0.0, 1.0));
    }
    let c = d1.dot(r);
    if e <= EPS {
        return ((-c / a).clamp(0.0, 1.0), 0.0);
    }
    let b = d1.dot(d2);
    let denom = a * e - b * b;
    let mut s = if denom > EPS * a * e { ((b * f - c * e) / denom).clamp(0.0, 1.0) } else { 0.0 };
    let mut t = (b * s + f) / e;
    if t < 0.0 {
        t = 0.0;
        s = (-c / a).clamp(0.0, 1.0);
    } else if t > 1.0 {
        t = 1.0;
        s = ((b - c) / a).clamp(0.0, 1.0);
    }
    (s, t)
}

/// A uniform grid over boxes, as sorted `(cell key, item)` entries and
/// where each cell's run of them starts and ends.
pub struct Grid {
    cell: f64,
    entries: Vec<(u64, u32)>,
    runs: HashMap<u64, (u32, u32), BuildHasherDefault<KeyHasher>>,
}

/// Hasher for cell keys, which are already well spread: one multiply.
#[derive(Default)]
pub struct KeyHasher(u64);

impl Hasher for KeyHasher {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 = (self.0.rotate_left(5) ^ b as u64).wrapping_mul(0x51_7c_c1_b7_27_22_0a_95);
        }
    }
    fn write_u64(&mut self, v: u64) {
        self.0 = (v ^ (v >> 29)).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    }
}

type Cell = [i64; 3];

impl Grid {
    pub fn new(cell: f64) -> Self {
        Self { cell, entries: Vec::new(), runs: HashMap::default() }
    }

    pub fn cell_of(&self, p: DVec3) -> Cell {
        let c = (p / self.cell).floor();
        [c.x as i64, c.y as i64, c.z as i64]
    }

    fn key([x, y, z]: Cell) -> u64 {
        const MASK: u64 = (1 << 21) - 1;
        ((x as u64 & MASK) << 42) | ((y as u64 & MASK) << 21) | (z as u64 & MASK)
    }

    /// Cells a box covers.
    pub fn cells(&self, lo: DVec3, hi: DVec3) -> impl Iterator<Item = Cell> + use<> {
        let (a, b) = (self.cell_of(lo), self.cell_of(hi));
        (a[0]..=b[0]).flat_map(move |x| (a[1]..=b[1]).flat_map(move |y| (a[2]..=b[2]).map(move |z| [x, y, z])))
    }

    /// Fill with items' boxes.
    pub fn build(&mut self, boxes: impl Iterator<Item = (DVec3, DVec3)>) {
        self.entries.clear();
        for (i, (lo, hi)) in boxes.enumerate() {
            for c in self.cells(lo, hi) {
                self.entries.push((Self::key(c), i as u32));
            }
        }
        #[cfg(feature = "parallel")]
        rayon::slice::ParallelSliceMut::par_sort_unstable(&mut self.entries[..]);
        #[cfg(not(feature = "parallel"))]
        self.entries.sort_unstable();
        self.runs.clear();
        let mut start = 0;
        for i in 1..=self.entries.len() {
            if i == self.entries.len() || self.entries[i].0 != self.entries[start].0 {
                self.runs.insert(self.entries[start].0, (start as u32, i as u32));
                start = i;
            }
        }
    }

    /// Items in cell `c`.
    pub fn items(&self, c: Cell) -> impl Iterator<Item = u32> + '_ {
        let (a, b) = self.runs.get(&Self::key(c)).copied().unwrap_or((0, 0));
        self.entries[a as usize..b as usize].iter().map(|e| e.1)
    }
}

/// Lower corner of the overlap of boxes `a` and `b`: a pair of boxes is
/// handled only in the cell holding it, so it's met once however many
/// cells they share.
pub fn overlap_min(a: (DVec3, DVec3), b: (DVec3, DVec3)) -> Option<DVec3> {
    let lo = a.0.max(b.0);
    let hi = a.1.min(b.1);
    (lo.cmple(hi).all()).then_some(lo)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Nearest point by brute force over a fine barycentric sampling.
    fn sampled_triangle(p: DVec3, t: [DVec3; 3]) -> f64 {
        let n = 200;
        let mut best = f64::MAX;
        for i in 0..=n {
            for j in 0..=n - i {
                let (u, v) = (i as f64 / n as f64, j as f64 / n as f64);
                best = best.min((p - (t[0] * (1.0 - u - v) + t[1] * u + t[2] * v)).length());
            }
        }
        best
    }

    #[test]
    fn closest_points_match_brute_force() {
        let t = [DVec3::new(0.0, 0.0, 0.0), DVec3::new(1.0, 0.1, 0.0), DVec3::new(0.2, 0.9, 0.1)];
        for p in [
            DVec3::new(0.3, 0.3, 0.5),
            DVec3::new(-0.5, -0.2, 0.1),
            DVec3::new(1.5, 0.0, -0.2),
            DVec3::new(0.7, 0.7, 0.3),
            DVec3::new(0.1, 1.5, 0.0),
            DVec3::new(0.5, -0.4, 0.2),
        ] {
            let w = triangle_closest(p, t[0], t[1], t[2]);
            let d = (p - (t[0] * w[0] + t[1] * w[1] + t[2] * w[2])).length();
            assert!((d - sampled_triangle(p, t)).abs() < 2e-3, "{p}: {d} vs {}", sampled_triangle(p, t));
            assert!(w.iter().all(|&x| x >= -1e-12) && (w.iter().sum::<f64>() - 1.0).abs() < 1e-12);
        }
        let (p0, p1) = (DVec3::new(0.0, 0.0, 0.0), DVec3::new(1.0, 0.0, 0.0));
        for (q0, q1) in [
            (DVec3::new(0.5, -1.0, 0.3), DVec3::new(0.5, 1.0, 0.3)),
            (DVec3::new(2.0, 1.0, 0.0), DVec3::new(3.0, 2.0, 0.0)),
            (DVec3::new(0.2, 0.5, 0.0), DVec3::new(0.8, 0.5, 0.0)),
        ] {
            let (s, t) = segments_closest(p0, p1, q0, q1);
            let d = (p0.lerp(p1, s) - q0.lerp(q1, t)).length();
            let mut best = f64::MAX;
            for i in 0..=400 {
                for j in 0..=400 {
                    best = best.min((p0.lerp(p1, i as f64 / 400.0) - q0.lerp(q1, j as f64 / 400.0)).length());
                }
            }
            assert!((d - best).abs() < 1e-3, "{d} vs {best}");
        }
    }

    #[test]
    fn contact_terms_match_finite_differences() {
        let contacts = [
            (Contact { v: [0, 1, 2, 3], edge_edge: false }, [DVec3::new(0.3, 0.2, 0.002), DVec3::ZERO, DVec3::new(1.0, 0.0, 0.0), DVec3::new(0.0, 1.0, 0.0)]),
            (
                Contact { v: [0, 1, 2, 3], edge_edge: true },
                [DVec3::new(0.0, 0.0, 0.0), DVec3::new(1.0, 0.0, 0.0), DVec3::new(0.4, -0.5, 0.0015), DVec3::new(0.6, 0.5, 0.0025)],
            ),
        ];
        let (r, k) = (0.003, 1000.0);
        let params = ContactParams { radius: r, stiffness: k, friction: 0.0, still: 1e-4 };
        for (contact, x) in contacts {
            for c in 0..4 {
                let (_, g, hess) = contact.vertex_terms(x, [DVec3::ZERO; 4], c, &params).expect("in contact");
                let eps = 1e-8;
                for axis in 0..3 {
                    let (mut xp, mut xm) = (x, x);
                    xp[c][axis] += eps;
                    xm[c][axis] -= eps;
                    let fd = (contact.energy(xp, r, k) - contact.energy(xm, r, k)) / (2.0 * eps);
                    assert!((fd - g[axis]).abs() < 1e-5, "corner {c} axis {axis}: {fd} vs {}", g[axis]);
                }
                assert!(hess.determinant() >= -1e-12);
            }
        }
    }

    #[test]
    fn grid_finds_overlapping_boxes() {
        let mut g = Grid::new(0.1);
        let boxes = [(DVec3::ZERO, DVec3::splat(0.05)), (DVec3::splat(0.25), DVec3::splat(0.35))];
        g.build(boxes.into_iter());
        let found: Vec<u32> = g.items(g.cell_of(DVec3::splat(0.3))).collect();
        assert_eq!(found, [1]);
        let q = (DVec3::splat(0.04), DVec3::splat(0.26));
        // Box 1 meets the query in one cell only.
        let mut hits = Vec::new();
        for c in g.cells(q.0, q.1) {
            hits.extend(g.items(c).filter(|&i| overlap_min(q, boxes[i as usize]).is_some_and(|m| g.cell_of(m) == c)));
        }
        assert_eq!(hits, [0, 1]);
    }
}
