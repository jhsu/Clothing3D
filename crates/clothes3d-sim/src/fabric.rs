//! Fabric physical properties.

use clothes3d_core::fabric::FabricPhysics;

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
        Self::preset("cotton-poplin")
    }

    /// Single-jersey cotton knit, about 180 gsm: soft and stretchy.
    pub fn cotton_jersey() -> Self {
        Self::preset("cotton-jersey")
    }

    /// One of the built-in fabrics of [`clothes3d_core::fabric::presets`].
    ///
    /// # Panics
    /// If there's no preset `slug`.
    pub fn preset(slug: &str) -> Self {
        clothes3d_core::fabric::preset(slug).unwrap_or_else(|| panic!("no fabric preset {slug:?}")).physics.into()
    }

    pub(crate) fn membrane(&self) -> MembraneStiffness {
        let cross = self.poisson.clamp(0.0, 0.99) * (self.stretch_weft * self.stretch_warp).sqrt();
        MembraneStiffness { weft: self.stretch_weft, warp: self.stretch_warp, cross, shear: self.shear }
    }
}

impl From<FabricPhysics> for Fabric {
    fn from(f: FabricPhysics) -> Self {
        Self {
            density: f.density,
            stretch_weft: f.stretch_weft,
            stretch_warp: f.stretch_warp,
            shear: f.shear,
            poisson: f.poisson,
            bend_weft: f.bend_weft,
            bend_warp: f.bend_warp,
            damping: f.damping,
            friction: f.friction,
            thickness: f.thickness,
        }
    }
}

impl Default for Fabric {
    fn default() -> Self {
        Self::cotton_poplin()
    }
}
