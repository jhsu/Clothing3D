//! Fabric physical properties.

use crate::membrane::MembraneStiffness;

/// Physical properties of a fabric, in SI units. Warp runs along the
/// piece's grain line, weft across it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fabric {
    /// Mass per area (kg/m²); 120 gsm is 0.12.
    pub density: f64,
    /// Stretch stiffness along the weft and the warp (N/m).
    pub stretch_weft: f64,
    pub stretch_warp: f64,
    /// In-plane shear stiffness (N/m).
    pub shear: f64,
    /// How much stretching one way narrows the other (0..1).
    pub poisson: f64,
    /// Bending rigidity bending the weft and the warp yarns (N·m).
    pub bend_weft: f64,
    pub bend_warp: f64,
    /// Viscous damping of stretch and bending, as a time constant (s):
    /// the fabric resists straining at this many seconds times its
    /// stiffness.
    pub damping: f64,
    /// Coulomb friction coefficient against colliders.
    pub friction: f64,
    /// Distance kept from colliders (m).
    pub thickness: f64,
}

impl Fabric {
    /// Plain-weave cotton shirting, about 120 gsm.
    pub fn cotton_poplin() -> Self {
        Self {
            density: 0.12,
            stretch_weft: 8_000.0,
            stretch_warp: 12_000.0,
            shear: 400.0,
            poisson: 0.2,
            bend_weft: 6e-6,
            bend_warp: 9e-6,
            damping: 2e-4,
            friction: 0.4,
            thickness: 0.001,
        }
    }

    /// Single-jersey cotton knit, about 180 gsm: soft and stretchy.
    pub fn cotton_jersey() -> Self {
        Self {
            density: 0.18,
            stretch_weft: 600.0,
            stretch_warp: 1_200.0,
            shear: 150.0,
            poisson: 0.3,
            bend_weft: 2e-6,
            bend_warp: 3e-6,
            damping: 2e-4,
            friction: 0.5,
            thickness: 0.0015,
        }
    }

    pub(crate) fn membrane(&self) -> MembraneStiffness {
        let cross = self.poisson.clamp(0.0, 0.99) * (self.stretch_weft * self.stretch_warp).sqrt();
        MembraneStiffness { weft: self.stretch_weft, warp: self.stretch_warp, cross, shear: self.shear }
    }
}

impl Default for Fabric {
    fn default() -> Self {
        Self::cotton_poplin()
    }
}
