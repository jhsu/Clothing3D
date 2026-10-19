//! Bending across interior edges (discrete shells, Grinspun et al. 2003).
//!
//! An edge shared by two triangles bends by the dihedral angle `θ` between
//! them; the energy is `½·k·(θ − θ₀)²` for rest angle `θ₀` (zero where the
//! cloth is flat at rest, the crease's angle along a fold line), with
//! `k = B · 3|e|² / (A₁ + A₂)` for bending rigidity `B` (N·m), rest edge
//! length `|e|` and rest triangle areas `A₁`, `A₂`. The Hessian is the
//! Gauss–Newton `k·∇θ∇θᵀ`, which is always positive semi-definite.

use glam::{DMat3, DVec3};

/// Bending element. Corners: `v[0]` and `v[1]` are the vertices opposite
/// the shared edge `v[2] → v[3]`, in the triangles `(v0, v2, v3)` and
/// `(v1, v3, v2)`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bend {
    pub v: [u32; 4],
    /// Stiffness `k` in `½·k·(θ − θ₀)²` (N·m).
    pub k: f64,
    /// Rest angle `θ₀`, signed like [`Bend::angle`] (radians).
    pub rest: f64,
}

/// Rest-state factor `3|e|² / (A₁ + A₂)` that turns rigidity into `k`.
pub fn shape_factor(edge_length: f64, area1: f64, area2: f64) -> f64 {
    3.0 * edge_length * edge_length / (area1 + area2)
}

impl Bend {
    /// How far angle `theta` is bent from rest, the short way round, so a
    /// crease near ±π doesn't spring the long way.
    fn deviation(&self, theta: f64) -> f64 {
        use std::f64::consts::{PI, TAU};
        (theta - self.rest + PI).rem_euclid(TAU) - PI
    }

    /// Angle and its gradient together, sharing the normals.
    pub fn angle_and_gradient(x: [DVec3; 4]) -> (f64, [DVec3; 4]) {
        let e = x[3] - x[2];
        let n1 = (x[2] - x[0]).cross(x[3] - x[0]);
        let n2 = (x[3] - x[1]).cross(x[2] - x[1]);
        let (len, a1, a2) = (e.length(), n1.length_squared(), n2.length_squared());
        if len < 1e-15 || a1 < 1e-30 || a2 < 1e-30 {
            return (0.0, [DVec3::ZERO; 4]);
        }
        let dir = e / len;
        let angle = n1.cross(n2).dot(dir).atan2(n1.dot(n2));
        let (u1, u2) = (n1 / a1, n2 / a2);
        let grad = [
            -u1 * len,
            -u2 * len,
            -u1 * (x[0] - x[3]).dot(dir) - u2 * (x[1] - x[3]).dot(dir),
            u1 * (x[0] - x[2]).dot(dir) + u2 * (x[1] - x[2]).dot(dir),
        ];
        (angle, grad)
    }

    /// Signed dihedral angle: zero when flat, positive when the triangles
    /// fold away from their normals' side.
    pub fn angle(x: [DVec3; 4]) -> f64 {
        let e = x[3] - x[2];
        let n1 = (x[2] - x[0]).cross(x[3] - x[0]);
        let n2 = (x[3] - x[1]).cross(x[2] - x[1]);
        let len = e.length();
        if len < 1e-15 {
            return 0.0;
        }
        n1.cross(n2).dot(e / len).atan2(n1.dot(n2))
    }

    /// Gradient of [`Self::angle`] with respect to each corner.
    pub fn angle_gradient(x: [DVec3; 4]) -> [DVec3; 4] {
        Self::angle_and_gradient(x).1
    }

    pub fn energy(&self, x: [DVec3; 4]) -> f64 {
        let d = self.deviation(Self::angle(x));
        0.5 * self.k * d * d
    }

    /// Gradient and Gauss–Newton Hessian block for corner `c`.
    pub fn vertex_derivatives(&self, x: [DVec3; 4], c: usize) -> (DVec3, DMat3) {
        let g = Self::angle_gradient(x)[c];
        let d = self.deviation(Self::angle(x));
        let hess = DMat3::from_cols(g * g.x, g * g.y, g * g.z) * self.k;
        (g * (self.k * d), hess)
    }

    /// Energy, its gradient plus damping force's negative for corner `c`, and
    /// the Hessian block with the damping block divided by the time step
    /// `h`, in one pass (see [`Membrane::vertex_terms`](crate::membrane::Membrane::vertex_terms)).
    pub fn vertex_terms(&self, x: [DVec3; 4], v: [DVec3; 4], c: usize, damping: f64, h: f64) -> (f64, DVec3, DMat3) {
        let (theta, grad) = Self::angle_and_gradient(x);
        let d = self.deviation(theta);
        let rate: f64 = (0..4).map(|j| grad[j].dot(v[j])).sum();
        let g = grad[c];
        let hess = DMat3::from_cols(g * g.x, g * g.y, g * g.z) * (self.k * (1.0 + damping / h));
        (0.5 * self.k * d * d, g * (self.k * (d + damping * rate)), hess)
    }

    /// Viscous damping `damping · k · θ̇` resisting the fold rate the corner
    /// velocities `v` cause. Returns, for corner `c`, the damping force's
    /// negative and its derivative with respect to that corner's velocity.
    pub fn damping(&self, x: [DVec3; 4], v: [DVec3; 4], c: usize, damping: f64) -> (DVec3, DMat3) {
        let grad = Self::angle_gradient(x);
        let rate: f64 = (0..4).map(|j| grad[j].dot(v[j])).sum();
        let g = grad[c];
        let scale = damping * self.k;
        (g * (scale * rate), DMat3::from_cols(g * g.x, g * g.y, g * g.z) * scale)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::membrane::tests::fd_check;

    fn folded() -> [DVec3; 4] {
        [
            DVec3::new(0.0, -0.01, 0.002),
            DVec3::new(0.001, 0.012, 0.004),
            DVec3::new(-0.009, 0.0, 0.0),
            DVec3::new(0.011, 0.001, 0.0),
        ]
    }

    #[test]
    fn flat_is_zero_and_sign_follows_fold() {
        let mut x = folded();
        x[0].z = 0.0;
        x[1].z = 0.0;
        assert!(Bend::angle(x).abs() < 1e-12);
        let up = Bend::angle(folded());
        x[0].z = -0.002;
        x[1].z = -0.004;
        assert!((Bend::angle(x) + up).abs() < 1e-9 && up.abs() > 0.1);
    }

    #[test]
    fn angle_gradient_matches_finite_differences() {
        let x = folded();
        let g = Bend::angle_gradient(x);
        let h = 1e-7;
        for c in 0..4 {
            for axis in 0..3 {
                let (mut xp, mut xm) = (x, x);
                xp[c][axis] += h;
                xm[c][axis] -= h;
                let fd = (Bend::angle(xp) - Bend::angle(xm)) / (2.0 * h);
                assert!((fd - g[c][axis]).abs() < 1e-5 * (1.0 + g[c].length()), "c{c} a{axis}: {fd} vs {}", g[c][axis]);
            }
        }
        // Rigid translations don't bend.
        assert!(g.iter().copied().sum::<DVec3>().length() < 1e-9);
    }

    #[test]
    fn energy_gradient_matches_finite_differences() {
        for rest in [0.0, 0.7, -2.5] {
            let b = Bend { v: [0, 1, 2, 3], k: 2e-5, rest };
            fd_check(4, &folded(), |x| b.energy([x[0], x[1], x[2], x[3]]), |x, c| b.vertex_derivatives([x[0], x[1], x[2], x[3]], c), false);
        }
    }

    #[test]
    fn creases_rest_at_their_angle_the_short_way_round() {
        let x = folded();
        let theta = Bend::angle(x);
        let at_rest = Bend { v: [0, 1, 2, 3], k: 1.0, rest: theta };
        assert!(at_rest.energy(x) < 1e-20);
        // Just past ±π is a small bend from a crease just short of it.
        let b = Bend { v: [0, 1, 2, 3], k: 1.0, rest: 3.1 };
        assert!((b.deviation(-3.1) - (std::f64::consts::TAU - 6.2)).abs() < 1e-12);
    }
}
