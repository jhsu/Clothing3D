//! Cloth simulation for clothes3d.
//!
//! Pieces are meshed by [`clothes3d_core::mesh`]; their flat pattern shape is
//! the cloth's rest state. [`Cloth`] places the pieces in 3D and steps them
//! with Vertex Block Descent (Chen et al., SIGGRAPH 2024): each iteration
//! visits vertices one color group at a time, and moves every vertex in a
//! group, in parallel, to the minimum of its local energy (one Newton step on
//! a 3×3 system, backtracked until it lowers the energy). Iterating
//! converges towards implicit Euler.
//!
//! Stiff woven fabric is far stiffer than its mass at a frame's time step,
//! which block descent converges on slowly, so a few safeguards keep a
//! partially converged step honest:
//! - each step starts from the lowest-energy of staying put, coasting with
//!   the gravity actually felt (VBD's adaptive start), or free fall, so it
//!   never adds energy and resting cloth doesn't sag extra
//! - Chebyshev acceleration is kept only when it lowers the energy
//! - damping is viscous (strain and fold rate), so it never drags rigid
//!   motion; [`SimParams::air_damping`] brings a swinging garment to rest
//! - [`Cloth::residual`] measures distance from static equilibrium, which
//!   kinetic energy alone can't
//!
//! Units are SI (metres, kilograms, seconds); pattern millimetres are
//! converted on the way in. The world is Y up, like the pattern.
//!
//! Energies:
//! - [`membrane`]: orthotropic St. Venant–Kirchhoff stretch and shear in
//!   each triangle's weft/warp frame
//! - [`bending`]: dihedral-angle bending across interior edges, stiffer
//!   along warp or weft depending on the fold direction
//! - stitches: springs pulling seam vertex pairs together; wide gaps are
//!   drawn shut gradually ([`Cloth::close_seams`])
//! - contact: penalty against [`Collider`]s, with friction
//! - self-contact: penalty between cloth layers, with friction, and
//!   per-vertex movement bounds so cloth never passes through itself
//!   ([`self_contact`])

pub mod bending;
mod cloth;
mod collider;
mod coloring;
mod fabric;
pub mod membrane;
pub mod self_contact;

pub use cloth::{Cloth, PieceSetup, Placement, SimParams, StepStats};
pub use collider::Collider;
pub use fabric::Fabric;
pub use glam;
#[cfg(feature = "parallel")]
pub use rayon;
