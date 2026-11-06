//! Tailor's chalk on a slate cutting table: a dark theme for the Rune app.
//! Chalk blue still means selected and nothing else, so no seam is ever
//! blue. Spacing lives here too, so every panel breathes the same way.

use std::sync::OnceLock;

use rune::Color;
use rune_kit::{Kit, PaletteSeed};

pub const UI_FONT: &[u8] = include_bytes!("../../../assets/fonts/inter-tight/InterTight[wght].ttf");
pub const MONO_FONT: &[u8] = include_bytes!("../../../assets/fonts/ibm-plex-mono/IBMPlexMono-Regular.ttf");

/// An opaque sRGB color, `0xRRGGBB`.
pub fn srgb(hex: u32) -> Color {
    let [r, g, b, a] = clothes3d_drape::render::linear([(hex >> 16) as u8, (hex >> 8) as u8, hex as u8]);
    Color { r, g, b, a }
}

pub fn with_alpha(mut c: Color, a: f32) -> Color {
    c.a = a;
    c
}

/// Window background, behind every panel.
pub fn chrome() -> Color { srgb(0x141518) }
/// Toolbars, pane headers and the inspector.
pub fn panel() -> Color { srgb(0x1A1B1F) }
/// Raised controls on a panel: buttons, fields, chips.
pub fn raised() -> Color { srgb(0x24262B) }
pub fn raised_hover() -> Color { srgb(0x2D3035) }
/// The cutting table under the pattern.
pub fn table() -> Color { srgb(0x1E1F23) }
/// A piece of cloth on the table.
pub fn paper() -> Color { srgb(0x2A2C32) }
pub fn line() -> Color { srgb(0x2F3137) }
pub fn line_strong() -> Color { srgb(0x40434B) }
pub fn grid_minor() -> Color { srgb(0x24252A) }
pub fn grid_major() -> Color { srgb(0x2E3036) }
pub fn faint() -> Color { srgb(0x6C717B) }
pub fn muted() -> Color { srgb(0x9EA4AE) }
pub fn ink() -> Color { srgb(0xE6E8EB) }
pub fn accent() -> Color { srgb(0x7AA2FF) }
pub fn on_accent() -> Color { srgb(0x0E1424) }
pub fn selected_fill() -> Color { srgb(0x283452) }
/// A selected piece: paper with a faint accent tint, so its points and
/// handles stay the brightest thing on it.
pub fn selected_paper() -> Color { srgb(0x30364A) }
pub fn cut_line() -> Color { srgb(0x5E6470) }
/// The seam allowance band between the sewing line and the cut line.
pub fn allowance() -> Color { srgb(0x25272C) }
pub fn ok() -> Color { srgb(0x56C48F) }
pub fn warn() -> Color { srgb(0xE7AC45) }
/// The drape view's backdrop, as bytes for the renderer.
pub const STAGE: [u8; 3] = [0x1E, 0x1F, 0x23];

/// Seam identity colors, in order of creation, bright enough for slate:
/// chalk red, ochre, teal, violet, moss, cocoa.
pub const SEAMS: [u32; 6] = [0xF26B5E, 0xF0B43C, 0x3CC7B5, 0xAE8CF0, 0x8CC264, 0xC9A07E];

pub fn seam(i: usize) -> Color {
    srgb(SEAMS[i % SEAMS.len()])
}

/// rune-kit's tokens derived from the same slate, chalk and blue.
pub fn kit() -> &'static Kit {
    static KIT: OnceLock<Kit> = OnceLock::new();
    KIT.get_or_init(|| {
        let mut k = Kit::from_palette(PaletteSeed { bg: panel(), fg: ink(), accent: accent() });
        k.motion.control = crate::motion::CONTROL;
        k.motion.overlay = crate::motion::ENTER;
        k
    })
}

// Spacing, in points.
pub const GAP: f32 = 8.0;
pub const PAD: f32 = 12.0;
pub const RADIUS: f32 = 8.0;
pub const TOOLBAR_H: f32 = 52.0;
pub const STATUS_H: f32 = 32.0;
pub const INSPECTOR_W: f32 = 320.0;
pub const ROW_H: f32 = 30.0;
/// The inspector's label column: values line up just right of it.
pub const LABEL_W: f32 = 96.0;
