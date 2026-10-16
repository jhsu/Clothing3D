//! The 3D drape: the pattern simulated on a dress form in a background
//! thread ([`sim`]), seen through orbit cameras ([`camera`]) and drawn with
//! wgpu ([`render`]).

pub mod arrange;
pub mod body;
pub mod camera;
pub mod render;
pub mod sim;

pub use camera::OrbitCamera;
pub use render::DrapeRenderer;
pub use sim::{DrapeFrame, DrapeSim, FabricPreset, SeamGap, SimSettings};
