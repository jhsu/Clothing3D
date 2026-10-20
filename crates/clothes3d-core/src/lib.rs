//! Platform-independent core of clothes3d: the pattern data model and free
//! sewing logic. No I/O or UI dependencies, so it builds for native and
//! `wasm32-unknown-unknown` alike.

pub mod allowance;
pub mod curves;
pub mod dxf;
pub mod internal;
pub mod join;
pub mod mesh;
pub mod model;
pub mod sewing;
pub mod symmetry;
pub mod tools;
