//! The 3D drape: the pattern simulated on a dress form in a background
//! thread ([`sim`]), seen through orbit cameras ([`camera`]) and drawn with
//! wgpu ([`render`]). Nothing here knows which UI toolkit shows it: the
//! renderer records into the caller's command encoder and leaves each
//! viewport's picture in a texture for the UI to place.

pub mod arrange;
pub mod body;
pub mod camera;
pub mod gltf;
pub mod render;
pub mod sim;

pub use camera::OrbitCamera;
pub use clothes3d_sim::glam;
pub use render::DrapeRenderer;
pub use sim::{DrapeFrame, DrapeSim, FabricPreset, SeamGap, SimSettings};
pub use wgpu;
