//! Triangle membrane energy: orthotropic St. Venant–Kirchhoff.
//!
//! Each triangle's rest shape is given in its material frame, axis 0 along
//! the weft and axis 1 along the warp. With deformation gradient `F` (3×2)
//! and Green strain `E = ½(FᵀF − I)`, the energy density is
//!
//! `Ψ = ½·weft·E₀₀² + ½·warp·E₁₁² + cross·E₀₀·E₁₁ + 2·shear·E₀₁²`
//!
//! and the energy is `Ψ` times the rest area. The isotropic case is the
//! usual StVK with `weft = warp = 2μ + λ`, `cross = λ`, `shear = μ`.

use glam::{DMat3, DVec2, DVec3};

/// Membrane stiffness in the weft/warp frame (N/m).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MembraneStiffness {
    pub weft: f64,
    pub warp: f64,
    pub cross: f64,
    pub shear: f64,
}

/// One triangle's rest state.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Membrane {
    /// Vertex indices.
    pub v: [u32; 3],
    /// `F = Σ xᵢ wᵢᵀ`: the rows of the inverse rest edge matrix, and minus
    /// their sum for the first corner.
    w: [DVec2; 3],
    /// Rest area (m²).
    pub area: f64,
    pub k: MembraneStiffness,
}

impl Membrane {
    /// `rest` holds the corners in the weft/warp frame (m). `None` for a
    /// degenerate triangle.
    pub fn new(v: [u32; 3], rest: [DVec2; 3], k: MembraneStiffness) -> Option<Self> {
        let (e1, e2) = (rest[1] - rest[0], rest[2] - rest[0]);
        let det = e1.perp_dot(e2);
        if det.abs() < 1e-14 {
            return None;
        }
        // Inverse of the 2×2 matrix with columns e1, e2.
        let r0 = DVec2::new(e2.y, -e2.x) / det;
        let r1 = DVec2::new(-e1.y, e1.x) / det;
        Some(Self { v, w: [-(r0 + r1), r0, r1], area: det.abs() * 0.5, k })
    }

    /// Columns of the deformation gradient: how the weft and warp axes map
    /// into the world.
    pub fn deformation(&self, x: [DVec3; 3]) -> (DVec3, DVec3) {
        let f0 = x[0] * self.w[0].x + x[1] * self.w[1].x + x[2] * self.w[2].x;
        let f1 = x[0] * self.w[0].y + x[1] * self.w[1].y + x[2] * self.w[2].y;
        (f0, f1)
    }

    /// Green strain `(E₀₀, E₁₁, E₀₁)`.
    fn strain_tensor(f0: DVec3, f1: DVec3) -> (f64, f64, f64) {
        (0.5 * (f0.length_squared() - 1.0), 0.5 * (f1.length_squared() - 1.0), 0.5 * f0.dot(f1))
    }

    pub fn energy(&self, x: [DVec3; 3]) -> f64 {
        let (f0, f1) = self.deformation(x);
        let (e00, e11, e01) = Self::strain_tensor(f0, f1);
        let k = &self.k;
        self.area
            * (0.5 * k.weft * e00 * e00
                + 0.5 * k.warp * e11 * e11
                + k.cross * e00 * e11
                + 2.0 * k.shear * e01 * e01)
    }

    /// Stress `C : E` for a symmetric strain (or strain rate) `(e00, e11, e01)`.
    fn stress(&self, (e00, e11, e01): (f64, f64, f64)) -> (f64, f64, f64) {
        let k = &self.k;
        (k.weft * e00 + k.cross * e11, k.cross * e00 + k.warp * e11, 2.0 * k.shear * e01)
    }

    /// `F·S·w`: the force a stress `S` puts on the corner with weights `w`,
    /// per unit area.
    fn traction(f0: DVec3, f1: DVec3, (s00, s11, s01): (f64, f64, f64), w: DVec2) -> DVec3 {
        f0 * (s00 * w.x + s01 * w.y) + f1 * (s01 * w.x + s11 * w.y)
    }

    /// Everything the solver needs for corner `c` in one pass: the energy,
    /// its gradient plus the damping force's negative for corner velocities
    /// `v`, and the Hessian block with the damping block divided by the
    /// time step `h` (velocity is displacement over `h`).
    pub fn vertex_terms(&self, x: [DVec3; 3], v: [DVec3; 3], c: usize, damping: f64, h: f64) -> (f64, DVec3, DMat3) {
        let (f0, f1) = self.deformation(x);
        let (d0, d1) = self.deformation(v);
        let w = self.w[c];
        let strain = Self::strain_tensor(f0, f1);
        let s = self.stress(strain);
        // ½ E : C : E
        let energy = 0.5 * self.area * (s.0 * strain.0 + s.1 * strain.1 + 2.0 * s.2 * strain.2);
        let r = self.stress((f0.dot(d0), f1.dot(d1), 0.5 * (f0.dot(d1) + f1.dot(d0))));
        let grad = (Self::traction(f0, f1, s, w) + Self::traction(f0, f1, r, w) * damping) * self.area;
        let geometric = (w.x * (s.0 * w.x + s.2 * w.y) + w.y * (s.2 * w.x + s.1 * w.y)).max(0.0);
        let hess = (self.material_block(f0, f1, w) * (1.0 + damping / h) + DMat3::IDENTITY * geometric) * self.area;
        (energy, grad, hess)
    }

    /// Gradient of the energy with respect to corner `c`, and that corner's
    /// 3×3 Hessian block, made positive semi-definite by dropping the
    /// compressive part of the geometric stiffness.
    pub fn vertex_derivatives(&self, x: [DVec3; 3], c: usize) -> (DVec3, DMat3) {
        let (f0, f1) = self.deformation(x);
        let s = self.stress(Self::strain_tensor(f0, f1));
        let (s00, s11, s01) = s;
        let w = self.w[c];
        let grad = Self::traction(f0, f1, s, w) * self.area;

        let material = self.material_block(f0, f1, w);
        let geometric = (w.x * (s00 * w.x + s01 * w.y) + w.y * (s01 * w.x + s11 * w.y)).max(0.0);
        let hess = (material + DMat3::IDENTITY * geometric) * self.area;
        (grad, hess)
    }

    /// Viscous damping: a stress `damping · C : Ė` resisting the strain
    /// rate the corner velocities `v` cause. Returns, for corner `c`, the
    /// damping force's negative (to add to the energy gradient) and its
    /// derivative with respect to that corner's velocity. Only strain rate
    /// is resisted, so rigid motion is free, and the damping always removes
    /// energy.
    pub fn damping(&self, x: [DVec3; 3], v: [DVec3; 3], c: usize, damping: f64) -> (DVec3, DMat3) {
        let (f0, f1) = self.deformation(x);
        let (d0, d1) = self.deformation(v);
        let r = self.stress((f0.dot(d0), f1.dot(d1), 0.5 * (f0.dot(d1) + f1.dot(d0))));
        let scale = damping * self.area;
        (Self::traction(f0, f1, r, self.w[c]) * scale, self.material_block(f0, f1, self.w[c]) * scale)
    }

    /// `F·M·Fᵀ`, where `M` maps `Fᵀδ` to the stress change seen along `w`:
    /// the stiffness of the strain itself, always positive semi-definite.
    fn material_block(&self, f0: DVec3, f1: DVec3, w: DVec2) -> DMat3 {
        let k = &self.k;
        let m00 = k.weft * w.x * w.x + k.shear * w.y * w.y;
        let m11 = k.shear * w.x * w.x + k.warp * w.y * w.y;
        let m01 = (k.cross + k.shear) * w.x * w.y;
        let outer = |a: DVec3, b: DVec3| DMat3::from_cols(a * b.x, a * b.y, a * b.z);
        outer(f0, f0) * m00 + outer(f1, f1) * m11 + (outer(f0, f1) + outer(f1, f0)) * m01
    }

    /// Largest principal stretch minus one: 0.05 is 5% longer than at rest
    /// in the most stretched direction; negative under compression.
    pub fn strain(&self, x: [DVec3; 3]) -> f64 {
        let (f0, f1) = self.deformation(x);
        // Eigenvalues of the 2×2 right Cauchy–Green tensor FᵀF.
        let (a, b, c) = (f0.length_squared(), f1.length_squared(), f0.dot(f1));
        let mean = 0.5 * (a + b);
        let dev = (0.25 * (a - b) * (a - b) + c * c).sqrt();
        (mean + dev).sqrt() - 1.0
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn fd_check(
        n: usize,
        x: &[DVec3],
        energy: impl Fn(&[DVec3]) -> f64,
        derivs: impl Fn(&[DVec3], usize) -> (DVec3, DMat3),
        check_hessian: bool,
    ) {
        let h = 1e-7;
        for c in 0..n {
            let (g, hess) = derivs(x, c);
            for axis in 0..3 {
                let mut xp = x.to_vec();
                let mut xm = x.to_vec();
                xp[c][axis] += h;
                xm[c][axis] -= h;
                let fd = (energy(&xp) - energy(&xm)) / (2.0 * h);
                assert!((fd - g[axis]).abs() < 1e-6 * (1.0 + g.length()), "grad c{c} a{axis}: {fd} vs {}", g[axis]);
                if check_hessian {
                    let col = (derivs(&xp, c).0 - derivs(&xm, c).0) / (2.0 * h);
                    let want = hess.col(axis);
                    assert!((col - want).length() < 1e-4 * (1.0 + want.length()), "hess c{c} a{axis}: {col} vs {want}");
                }
            }
        }
    }

    fn tri() -> (Membrane, [DVec3; 3]) {
        let k = MembraneStiffness { weft: 800.0, warp: 1200.0, cross: 200.0, shear: 150.0 };
        let rest = [DVec2::new(0.0, 0.0), DVec2::new(0.02, 0.001), DVec2::new(0.006, 0.018)];
        let m = Membrane::new([0, 1, 2], rest, k).unwrap();
        // Stretched every way and moved off the plane.
        let x = [DVec3::new(0.1, 0.2, 0.0), DVec3::new(0.124, 0.203, 0.004), DVec3::new(0.107, 0.222, -0.003)];
        (m, x)
    }

    #[test]
    fn rest_and_rigid_motion_cost_nothing() {
        let (m, _) = tri();
        let rest = [DVec3::new(0.0, 0.0, 0.0), DVec3::new(0.02, 0.001, 0.0), DVec3::new(0.006, 0.018, 0.0)];
        let rot = DMat3::from_axis_angle(DVec3::new(1.0, 2.0, 3.0).normalize(), 0.7);
        let moved = rest.map(|p| rot * p + DVec3::new(1.0, -2.0, 0.5));
        assert!(m.energy(moved).abs() < 1e-12);
        assert!(m.vertex_derivatives(moved, 1).0.length() < 1e-9);
        assert!(m.strain(moved).abs() < 1e-9);
    }

    #[test]
    fn derivatives_match_finite_differences() {
        let (m, x) = tri();
        fd_check(3, &x, |x| m.energy([x[0], x[1], x[2]]), |x, c| m.vertex_derivatives([x[0], x[1], x[2]], c), true);
    }

    #[test]
    fn damping_resists_only_deformation() {
        let (m, x) = tri();
        // Rigid translation and spin cost nothing.
        let spin = DVec3::new(0.3, -1.0, 2.0);
        let rigid = [x[0], x[1], x[2]].map(|p| DVec3::new(0.5, 0.2, -0.1) + spin.cross(p - x[0]));
        for c in 0..3 {
            assert!(m.damping(x, rigid, c, 0.01).0.length() < 1e-9);
        }
        // Damping power is never negative: Σ gᵢ·vᵢ ≥ 0.
        let v = [DVec3::new(0.1, 0.0, 0.3), DVec3::new(-0.2, 0.4, 0.0), DVec3::new(0.0, -0.1, 0.2)];
        let power: f64 = (0..3).map(|c| m.damping(x, v, c, 0.01).0.dot(v[c])).sum();
        assert!(power > 0.0);
        // The block is the derivative with respect to the corner's velocity.
        let (g, b) = m.damping(x, v, 1, 0.01);
        let mut v2 = v;
        v2[1].y += 1e-6;
        let fd = (m.damping(x, v2, 1, 0.01).0 - g) / 1e-6;
        assert!((fd - b.col(1)).length() < 1e-6 * (1.0 + fd.length()));
    }

    #[test]
    fn combined_terms_match_the_parts() {
        let (m, x) = tri();
        let v = [DVec3::new(0.1, 0.0, 0.3), DVec3::new(-0.2, 0.4, 0.0), DVec3::new(0.0, -0.1, 0.2)];
        for c in 0..3 {
            let (g, he) = m.vertex_derivatives(x, c);
            let (gd, hd) = m.damping(x, v, c, 0.01);
            let (et, gt, ht) = m.vertex_terms(x, v, c, 0.01, 0.005);
            assert!((et - m.energy(x)).abs() < 1e-12 * (1.0 + et.abs()));
            assert!((gt - g - gd).length() < 1e-12 * (1.0 + g.length()));
            assert!((ht - he - hd * 200.0).abs_diff_eq(DMat3::ZERO, 1e-9 * (1.0 + he.col(0).length())));
        }
    }

    #[test]
    fn warp_is_stiffer_than_weft() {
        let k = MembraneStiffness { weft: 100.0, warp: 1000.0, cross: 0.0, shear: 10.0 };
        let rest = [DVec2::ZERO, DVec2::new(0.01, 0.0), DVec2::new(0.0, 0.01)];
        let m = Membrane::new([0, 1, 2], rest, k).unwrap();
        let base = rest.map(|p| p.extend(0.0));
        let mut along_weft = base;
        along_weft[1].x *= 1.1;
        let mut along_warp = base;
        along_warp[2].y *= 1.1;
        assert!((m.energy(along_warp) / m.energy(along_weft) - 10.0).abs() < 1e-9);
        assert!((m.strain(along_warp) - 0.1).abs() < 1e-9);
    }
}
