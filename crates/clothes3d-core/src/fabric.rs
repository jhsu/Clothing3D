//! Fabrics: how a cloth behaves in the drape ([`FabricPhysics`]) and how it
//! looks when rendered ([`FabricLook`]), together as a [`FabricDef`].
//!
//! A pattern keeps the fabrics its pieces are cut from (`Pattern::fabrics`),
//! each piece naming one by id. A fabric starts as a copy of one of the
//! [`presets`] and can be tweaked from there without touching the preset.
//!
//! The look is deliberately small and renderer-neutral: a base color,
//! roughness, sheen (the soft rim light of fibres), opacity, the weave
//! structure and its thread count, and an optional printed image laid on
//! the cloth at a real size. Exporters map it onto their own materials
//! (glTF's metallic-roughness with `KHR_materials_sheen`, Blender's
//! Principled BSDF), and keep the whole definition alongside so a richer
//! material can be rebuilt from it.

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// Physical properties of a fabric, in SI units. Warp runs along the
/// piece's grain line, weft across it.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct FabricPhysics {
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
    /// Viscous damping of stretch and bending, as a time constant (s).
    pub damping: f64,
    /// Coulomb friction coefficient against colliders.
    pub friction: f64,
    /// The cloth's thickness, kept clear of colliders (m).
    pub thickness: f64,
}

/// An opaque sRGB color, written `"#rrggbb"`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub struct Rgb(pub [u8; 3]);

impl Rgb {
    pub const fn hex(hex: u32) -> Self {
        Self([(hex >> 16) as u8, (hex >> 8) as u8, hex as u8])
    }

    /// Linear-light components (0..1), as renderers and glTF want them.
    pub fn linear(self) -> [f32; 3] {
        self.0.map(|c| {
            let c = c as f32 / 255.0;
            if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
        })
    }

    pub fn to_hex_string(self) -> String {
        let [r, g, b] = self.0;
        format!("#{r:02x}{g:02x}{b:02x}")
    }

    pub fn parse(s: &str) -> Option<Self> {
        let s = s.strip_prefix('#').unwrap_or(s);
        if s.len() != 6 || !s.is_ascii() {
            return None;
        }
        u32::from_str_radix(s, 16).ok().map(Self::hex)
    }
}

impl Serialize for Rgb {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.to_hex_string())
    }
}

impl<'de> Deserialize<'de> for Rgb {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        Self::parse(&s).ok_or_else(|| serde::de::Error::custom(format!("expected a color like \"#a1b2c3\", got {s:?}")))
    }
}

/// How the cloth's yarns are put together: what a renderer draws close up.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Weave {
    /// Over one, under one: poplin, linen, canvas, chiffon.
    #[default]
    Plain,
    /// Diagonal ribs: denim, gabardine, drill.
    Twill,
    /// Long floats that catch the light: charmeuse, duchess satin.
    Satin,
    /// Knitted loops in rows: T-shirt jersey.
    Jersey,
    /// Knitted ribs running along the warp: cuffs and collars.
    Rib,
    /// Cut pile standing up from the cloth: velvet, velour, corduroy.
    Pile,
    /// Fibres matted together, no visible yarns: felt, melton, fleece.
    Felted,
    /// Not woven at all: leather, vinyl, film.
    Sheet,
}

impl Weave {
    pub const ALL: [Self; 8] = [Self::Plain, Self::Twill, Self::Satin, Self::Jersey, Self::Rib, Self::Pile, Self::Felted, Self::Sheet];

    pub fn name(self) -> &'static str {
        match self {
            Self::Plain => "Plain weave",
            Self::Twill => "Twill",
            Self::Satin => "Satin",
            Self::Jersey => "Jersey knit",
            Self::Rib => "Rib knit",
            Self::Pile => "Pile",
            Self::Felted => "Felted",
            Self::Sheet => "Sheet",
        }
    }

    pub fn is_knit(self) -> bool {
        matches!(self, Self::Jersey | Self::Rib)
    }
}

/// An image printed on the cloth, repeating at a real size.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Print {
    /// The image file: absolute, or relative to the pattern file.
    pub image: String,
    /// How much cloth one repeat of the image covers (mm), across the
    /// weft and along the warp.
    pub width: f64,
    pub height: f64,
    /// Where the repeat starts, from the grain line's middle (mm).
    #[serde(default, skip_serializing_if = "is_zero_pair")]
    pub offset: [f64; 2],
    /// Turn of the print against the grain (degrees, counter-clockwise).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub rotation: f64,
}

/// How a fabric looks, for rendering and for export.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FabricLook {
    /// The cloth's color as seen in daylight.
    pub color: Rgb,
    /// Microfacet roughness, 0 mirror-smooth to 1 fully matte.
    pub roughness: f32,
    /// Color of the soft glow fibres give at grazing angles; black for none.
    pub sheen_color: Rgb,
    /// How spread out that glow is (0..1).
    pub sheen_roughness: f32,
    /// 1 opaque, less for sheer cloth.
    #[serde(default = "one", skip_serializing_if = "is_one")]
    pub opacity: f32,
    pub weave: Weave,
    /// Yarns (or knit wales) per centimetre: how fine the weave is.
    pub threads_per_cm: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub print: Option<Print>,
}

/// A fabric in a pattern: an id its pieces refer to it by, a name, and how
/// it behaves and looks.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FabricDef {
    /// Unique in its pattern, never 0.
    pub id: u64,
    pub name: String,
    /// The preset it was made from, if any (see [`presets`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preset: Option<String>,
    pub physics: FabricPhysics,
    pub look: FabricLook,
}

/// A built-in fabric to start from.
#[derive(Clone, Debug, PartialEq)]
pub struct Preset {
    /// Stable identifier, kept in pattern files: `"cotton-poplin"`.
    pub slug: &'static str,
    pub name: &'static str,
    /// One line about it: `"Woven · 120 gsm"`.
    pub description: &'static str,
    pub physics: FabricPhysics,
    pub look: FabricLook,
}

impl Preset {
    /// A pattern fabric made from this preset, with id `id`.
    pub fn to_def(&self, id: u64) -> FabricDef {
        FabricDef { id, name: self.name.into(), preset: Some(self.slug.into()), physics: self.physics, look: self.look.clone() }
    }

    pub fn gsm(&self) -> f64 {
        self.physics.density * 1000.0
    }
}

#[allow(clippy::too_many_arguments)]
fn physics(density: f64, stretch: (f64, f64), shear: f64, poisson: f64, bend: (f64, f64), friction: f64, thickness_mm: f64) -> FabricPhysics {
    FabricPhysics {
        density,
        stretch_weft: stretch.0,
        stretch_warp: stretch.1,
        shear,
        poisson,
        bend_weft: bend.0,
        bend_warp: bend.1,
        damping: 2e-4,
        friction,
        thickness: thickness_mm * 1e-3,
    }
}

fn look(color: u32, roughness: f32, sheen: (u32, f32), weave: Weave, threads_per_cm: f32) -> FabricLook {
    FabricLook {
        color: Rgb::hex(color),
        roughness,
        sheen_color: Rgb::hex(sheen.0),
        sheen_roughness: sheen.1,
        opacity: 1.0,
        weave,
        threads_per_cm,
        print: None,
    }
}

/// The built-in fabrics, lightest-handed first within each family. The
/// physical numbers are typical of each cloth, not measured from any one.
pub fn presets() -> Vec<Preset> {
    use Weave::*;
    vec![
        Preset {
            slug: "cotton-poplin",
            name: "Cotton poplin",
            description: "Woven shirting · 120 gsm",
            physics: physics(0.12, (8_000.0, 12_000.0), 400.0, 0.2, (6e-6, 9e-6), 0.4, 1.0),
            look: look(0xF4F1EA, 0.85, (0x3A3A38, 0.5), Plain, 50.0),
        },
        Preset {
            slug: "cotton-jersey",
            name: "Cotton jersey",
            description: "Knit T-shirting · 180 gsm",
            physics: physics(0.18, (600.0, 1_200.0), 150.0, 0.3, (2e-6, 3e-6), 0.5, 1.5),
            look: look(0x9AA7B4, 0.9, (0x4A4F55, 0.6), Jersey, 14.0),
        },
        Preset {
            slug: "rib-knit",
            name: "Rib knit",
            description: "1×1 rib for cuffs and bands · 260 gsm",
            physics: physics(0.26, (300.0, 1_500.0), 100.0, 0.4, (4e-6, 5e-6), 0.55, 2.0),
            look: look(0x6B7B5E, 0.92, (0x3F463A, 0.6), Rib, 8.0),
        },
        Preset {
            slug: "linen",
            name: "Linen",
            description: "Woven, crisp and slubby · 170 gsm",
            physics: physics(0.17, (15_000.0, 18_000.0), 800.0, 0.15, (2e-5, 2.5e-5), 0.55, 0.8),
            look: look(0xD9CFBF, 0.92, (0x5A554C, 0.55), Plain, 16.0),
        },
        Preset {
            slug: "denim",
            name: "Denim",
            description: "3×1 twill, 12 oz · 400 gsm",
            physics: physics(0.40, (30_000.0, 40_000.0), 1_500.0, 0.15, (6e-5, 9e-5), 0.5, 1.2),
            look: look(0x2F4A6D, 0.88, (0x34465C, 0.5), Twill, 26.0),
        },
        Preset {
            slug: "canvas",
            name: "Cotton canvas",
            description: "Heavy duck for bags and workwear · 340 gsm",
            physics: physics(0.34, (40_000.0, 50_000.0), 2_500.0, 0.1, (1.5e-4, 2e-4), 0.6, 1.2),
            look: look(0xC8B98F, 0.95, (0x4F4A3A, 0.5), Plain, 14.0),
        },
        Preset {
            slug: "wool-suiting",
            name: "Wool suiting",
            description: "Worsted gabardine · 260 gsm",
            physics: physics(0.26, (14_000.0, 20_000.0), 600.0, 0.2, (3e-5, 4e-5), 0.45, 1.0),
            look: look(0x4A4F57, 0.8, (0x40444B, 0.45), Twill, 30.0),
        },
        Preset {
            slug: "wool-melton",
            name: "Wool melton",
            description: "Felted coating · 500 gsm",
            physics: physics(0.50, (20_000.0, 22_000.0), 2_000.0, 0.25, (1.8e-4, 2e-4), 0.6, 3.0),
            look: look(0xA67B5B, 0.97, (0x7A5C44, 0.7), Felted, 0.0),
        },
        Preset {
            slug: "silk-charmeuse",
            name: "Silk charmeuse",
            description: "Fluid satin, lustrous face · 80 gsm",
            physics: physics(0.08, (4_000.0, 5_000.0), 120.0, 0.25, (5e-7, 8e-7), 0.2, 0.4),
            look: look(0xC9A9A6, 0.32, (0xF2DDD8, 0.25), Satin, 60.0),
        },
        Preset {
            slug: "chiffon",
            name: "Chiffon",
            description: "Sheer, floaty plain weave · 40 gsm",
            physics: physics(0.04, (1_500.0, 2_000.0), 60.0, 0.3, (1e-7, 1.5e-7), 0.3, 0.3),
            look: FabricLook { opacity: 0.45, ..look(0xE8DCCF, 0.7, (0xF5EEE6, 0.4), Plain, 40.0) },
        },
        Preset {
            slug: "velvet",
            name: "Velvet",
            description: "Cut pile, deep color, strong sheen · 300 gsm",
            physics: physics(0.30, (6_000.0, 8_000.0), 300.0, 0.25, (2e-5, 2.5e-5), 0.7, 2.0),
            look: look(0x5A1E3A, 0.95, (0xE7A9C5, 0.35), Pile, 0.0),
        },
        Preset {
            slug: "lambskin",
            name: "Lambskin leather",
            description: "Soft garment leather, 0.8 mm · 550 gsm",
            physics: physics(0.55, (20_000.0, 20_000.0), 3_000.0, 0.4, (1e-4, 1e-4), 0.6, 0.8),
            look: look(0x3B2A20, 0.55, (0x000000, 0.5), Sheet, 0.0),
        },
        Preset {
            slug: "veg-tan-leather",
            name: "Veg-tan leather",
            description: "Structured bag leather, 2.2 mm · 1600 gsm",
            physics: physics(1.60, (60_000.0, 60_000.0), 10_000.0, 0.35, (3e-3, 3e-3), 0.65, 2.2),
            look: look(0x8B5A33, 0.48, (0x24160C, 0.4), Sheet, 0.0),
        },
        Preset {
            slug: "cordura",
            name: "Cordura 1000D",
            description: "Abrasion-resistant packcloth · 330 gsm",
            physics: physics(0.33, (55_000.0, 65_000.0), 3_000.0, 0.12, (1.2e-4, 1.5e-4), 0.55, 0.9),
            look: look(0x2F363B, 0.78, (0x3D454B, 0.5), Plain, 16.0),
        },
        Preset {
            slug: "webbing",
            name: "Strap webbing",
            description: "Heavy woven strap tape, 1.8 mm · 600 gsm",
            physics: physics(0.60, (40_000.0, 80_000.0), 4_000.0, 0.1, (2.5e-4, 4e-4), 0.65, 1.8),
            look: look(0x2A2927, 0.88, (0x3F3E3B, 0.5), Twill, 12.0),
        },
        Preset {
            slug: "foam-stabilizer",
            name: "Bag stabilizer",
            description: "Structured foam / interfaced shell, 3 mm · 450 gsm",
            physics: physics(0.45, (35_000.0, 35_000.0), 5_000.0, 0.2, (1.5e-3, 1.5e-3), 0.6, 3.0),
            look: look(0xD8D2C5, 0.92, (0x4A4740, 0.5), Felted, 0.0),
        },
    ]
}

/// The preset called `slug`.
pub fn preset(slug: &str) -> Option<Preset> {
    presets().into_iter().find(|p| p.slug == slug)
}

/// Error message for an unknown fabric preset slug, listing the built-in ones.
pub fn unknown_preset(slug: &str) -> String {
    let slugs: Vec<&str> = presets().iter().map(|p| p.slug).collect();
    format!("no fabric preset {slug:?}; there are {}", slugs.join(", "))
}

/// The fabric a pattern drapes with where nothing else is said.
pub fn default_physics() -> FabricPhysics {
    preset("cotton-poplin").expect("built-in preset").physics
}

fn one() -> f32 {
    1.0
}

fn is_one(v: &f32) -> bool {
    *v == 1.0
}

fn is_zero(v: &f64) -> bool {
    *v == 0.0
}

fn is_zero_pair(v: &[f64; 2]) -> bool {
    *v == [0.0, 0.0]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_have_unique_slugs_and_sane_numbers() {
        let all = presets();
        assert!(all.len() >= 10);
        let mut slugs: Vec<_> = all.iter().map(|p| p.slug).collect();
        slugs.sort();
        slugs.dedup();
        assert_eq!(slugs.len(), all.len());
        for p in &all {
            let f = &p.physics;
            for v in [f.density, f.stretch_weft, f.stretch_warp, f.shear, f.bend_weft, f.bend_warp, f.thickness] {
                assert!(v > 0.0 && v.is_finite(), "{}", p.slug);
            }
            assert!((0.0..1.0).contains(&f.poisson), "{}", p.slug);
            assert!((0.0..=1.0).contains(&p.look.roughness) && (0.0..=1.0).contains(&p.look.opacity), "{}", p.slug);
        }
    }

    #[test]
    fn colors_round_trip_as_hex() {
        let c = Rgb::hex(0x2F4A6D);
        assert_eq!(serde_json::to_string(&c).unwrap(), "\"#2f4a6d\"");
        assert_eq!(serde_json::from_str::<Rgb>("\"#2F4A6D\"").unwrap(), c);
        assert!(serde_json::from_str::<Rgb>("\"blue\"").is_err());
        let [r, g, b] = Rgb::hex(0xFFFFFF).linear();
        assert!((r - 1.0).abs() < 1e-6 && (g - 1.0).abs() < 1e-6 && (b - 1.0).abs() < 1e-6);
        assert!((Rgb::hex(0x808080).linear()[0] - 0.2158).abs() < 1e-3);
    }

    #[test]
    fn a_fabric_round_trips_and_keeps_its_files_small() {
        let def = preset("chiffon").unwrap().to_def(3);
        let text = serde_json::to_string(&def).unwrap();
        assert!(text.contains("\"opacity\":0.45"));
        assert!(!text.contains("print"));
        assert_eq!(serde_json::from_str::<FabricDef>(&text).unwrap(), def);
        let opaque = serde_json::to_string(&preset("denim").unwrap().to_def(1)).unwrap();
        assert!(!opaque.contains("opacity"));
    }
}
