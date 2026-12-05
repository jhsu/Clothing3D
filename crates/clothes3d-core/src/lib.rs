//! Platform-independent core of clothes3d: the pattern data model and free
//! sewing logic, plus the units and settings every front end shares. No UI
//! dependencies, so it builds for native and `wasm32-unknown-unknown` alike;
//! the settings file is the only I/O.

pub mod allowance;
pub mod annotate;
pub mod curves;
pub mod dxf;
pub mod fabric;
pub mod guide;
pub mod internal;
pub mod join;
pub mod mesh;
pub mod model;
pub mod notch;
pub mod sewing;
pub mod settings;
pub mod shapes;
pub mod symmetry;
pub mod tools;
pub mod units;
pub mod walk;
