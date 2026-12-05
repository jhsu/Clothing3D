//! Pattern edits requested over MCP. Each edit is plain data so a `batch`
//! can apply several as one undo step; lengths are in the user's display
//! units unless a value names its own unit.

use rmcp::schemars::{self, JsonSchema};
use serde::Deserialize;

use clothes3d_core::curves::{CurveEdit, HandleSide};
use clothes3d_core::allowance::InsetCorners;
use clothes3d_core::model::{CutCorner, DrapeForm, InternalLine, Isometry, LineKind, Pattern, Piece, Placement3d, Point, PointKind, Polycurve, Vec2};
use clothes3d_core::sewing::{EdgeSpan, OutlinePos, Seam, sew_proportionally};
use clothes3d_core::units::Units;

/// A length or coordinate: a number in the user's current units, or a string
/// that may name its unit (`"90mm"`, `"9 cm"`, `"3 1/2 in"`, `"5/8\""`).
#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum Length {
    Number(f64),
    Text(String),
}

impl Length {
    pub fn mm(&self, units: Units) -> Result<f64, String> {
        match self {
            Length::Number(v) if v.is_finite() => Ok(units.to_mm(*v)),
            Length::Number(v) => Err(format!("{v} is not a finite number")),
            Length::Text(s) => parse_length(s, units).ok_or_else(|| {
                format!("can't read length {s:?}: use a number, a fraction like \"3 1/2\", or add mm/cm/in")
            }),
        }
    }
}

fn parse_length(s: &str, units: Units) -> Option<f64> {
    let s = s.trim();
    if let Some(rest) = s.strip_prefix('-') {
        return parse_length(rest, units).map(|v| -v);
    }
    let lower = s.to_ascii_lowercase();
    const SUFFIXES: [(&str, Units, f64); 7] = [
        ("inches", Units::Inches, 1.0),
        ("inch", Units::Inches, 1.0),
        ("in", Units::Inches, 1.0),
        ("\"", Units::Inches, 1.0),
        ("mm", Units::Millimeters, 1.0),
        ("cm", Units::Millimeters, 10.0),
        ("m", Units::Millimeters, 1000.0),
    ];
    for (suffix, unit, scale) in SUFFIXES {
        if let Some(num) = lower.strip_suffix(suffix) {
            return unit.parse(num).map(|v| v * scale);
        }
    }
    units.parse(s)
}

/// A position or offset `{x, y}`; Y points up.
#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub struct Xy {
    pub x: Length,
    pub y: Length,
}

impl Xy {
    fn mm(&self, units: Units) -> Result<Vec2, String> {
        Ok(Vec2::new(self.x.mm(units)?, self.y.mm(units)?))
    }
}

/// A piece by index or by exact name.
#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum PieceRef {
    Index(usize),
    Name(String),
}

impl PieceRef {
    pub fn resolve(&self, pattern: &Pattern) -> Result<usize, String> {
        match self {
            PieceRef::Index(i) if *i < pattern.pieces.len() => Ok(*i),
            PieceRef::Index(i) => Err(format!("piece {i} doesn't exist (the pattern has {} pieces)", pattern.pieces.len())),
            PieceRef::Name(name) => {
                let hits: Vec<usize> =
                    pattern.pieces.iter().enumerate().filter(|(_, p)| &p.name == name).map(|(i, _)| i).collect();
                match hits[..] {
                    [i] => Ok(i),
                    [] => Err(format!("no piece named {name:?}")),
                    _ => Err(format!("several pieces are named {name:?} (indices {hits:?}); use an index")),
                }
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// Sharp corner.
    Turn,
    /// Smooth point the outline curves through.
    Curve,
}

impl From<Kind> for PointKind {
    fn from(k: Kind) -> Self {
        match k {
            Kind::Turn => PointKind::Turn,
            Kind::Curve => PointKind::Curve,
        }
    }
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub struct PointSpec {
    pub x: Length,
    pub y: Length,
    /// Defaults to `turn`.
    #[serde(default)]
    pub kind: Option<Kind>,
    /// Incoming Bézier handle as an offset from the point.
    #[serde(default)]
    pub handle_in: Option<Xy>,
    /// Outgoing Bézier handle as an offset from the point.
    #[serde(default)]
    pub handle_out: Option<Xy>,
    /// Seam allowance of the segment starting at this point, overriding the
    /// piece's (0 for none, e.g. on a fold).
    #[serde(default)]
    pub allowance: Option<Length>,
    /// How the cut line turns this corner (default `auto`).
    #[serde(default)]
    pub corner: Option<CornerSpec>,
}

/// How the seam allowance (cut line) turns a corner.
#[derive(Clone, Copy, Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CornerSpec {
    /// Extend to a point, cut straight across when that would be a spike.
    Auto,
    /// Always extend to a point, however sharp (visor tips, strap points).
    Sharp,
    /// Always cut straight across.
    Bevel,
}

impl From<CornerSpec> for CutCorner {
    fn from(c: CornerSpec) -> Self {
        match c {
            CornerSpec::Auto => CutCorner::Auto,
            CornerSpec::Sharp => CutCorner::Sharp,
            CornerSpec::Bevel => CutCorner::Bevel,
        }
    }
}

impl PointSpec {
    fn point(&self, units: Units) -> Result<Point, String> {
        Ok(Point {
            pos: Vec2::new(self.x.mm(units)?, self.y.mm(units)?),
            kind: self.kind.map_or(PointKind::Turn, Into::into),
            handle_in: self.handle_in.as_ref().map(|h| h.mm(units)).transpose()?,
            handle_out: self.handle_out.as_ref().map(|h| h.mm(units)).transpose()?,
            allowance: self.allowance.as_ref().map(|a| allowance_mm(a, units)).transpose()?,
            corner: self.corner.map_or(CutCorner::Auto, Into::into),
        })
    }
}

fn allowance_mm(width: &Length, units: Units) -> Result<f64, String> {
    let mm = width.mm(units)?;
    if mm < 0.0 { Err("seam allowance can't be negative".into()) } else { Ok(mm) }
}

fn points(specs: &[PointSpec], units: Units) -> Result<Vec<Point>, String> {
    specs.iter().map(|p| p.point(units)).collect()
}

fn default_true() -> bool {
    true
}

fn default_half() -> f64 {
    0.5
}

#[derive(Clone, Copy, Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Flip {
    /// Mirror left ↔ right.
    Horizontal,
    /// Mirror top ↔ bottom.
    Vertical,
}

#[derive(Clone, Copy, Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum End {
    Start,
    End,
}

/// A position on an outline: at point `point`, or at parameter `t` (0..1)
/// along segment `segment`.
#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub struct OutlineSpec {
    #[serde(default)]
    pub point: Option<usize>,
    #[serde(default)]
    pub segment: Option<usize>,
    #[serde(default)]
    pub t: Option<f64>,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Way {
    /// The shorter way around the outline.
    #[default]
    Shortest,
    /// In point order.
    Forward,
    /// Against point order.
    Backward,
}

/// One edge of a seam: a whole segment (`segment`), or a stretch of outline
/// from `start` to `end`. Seams sew the two edges' starts together. With
/// `line`, the edge runs along that internal line instead, its segments and
/// points numbered along the line: sew a pocket to its placement line, or a
/// dart's two legs to each other.
#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub struct SpanSpec {
    pub piece: PieceRef,
    /// Internal line index on the piece (from get_piece); omit for the
    /// outline.
    #[serde(default)]
    pub line: Option<usize>,
    /// Shorthand for the whole segment, walked in point order.
    #[serde(default)]
    pub segment: Option<usize>,
    #[serde(default)]
    pub start: Option<OutlineSpec>,
    #[serde(default)]
    pub end: Option<OutlineSpec>,
    /// Which way to walk from `start` to `end` (default: shortest).
    #[serde(default)]
    pub way: Way,
    /// Swap the edge's direction after building it.
    #[serde(default)]
    pub reverse: bool,
}

// ------------------------------------------------------------------ edits

#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub struct AddPiece {
    pub name: String,
    /// Outline points in order.
    pub points: Vec<PointSpec>,
    /// Closed outline (default true).
    #[serde(default = "default_true")]
    pub closed: bool,
    /// Seam allowance around the piece (default none).
    #[serde(default)]
    pub seam_allowance: Option<Length>,
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub struct SetPiecePoints {
    pub piece: PieceRef,
    pub points: Vec<PointSpec>,
    /// Keep the current setting when omitted.
    #[serde(default)]
    pub closed: Option<bool>,
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub struct PieceOnly {
    pub piece: PieceRef,
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub struct RenamePiece {
    pub piece: PieceRef,
    pub name: String,
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub struct SetPieceFabric {
    pub piece: PieceRef,
    /// Fabric preset slug the piece is cut from (an unknown slug returns the
    /// list); null for the drape's default fabric. Pieces cut from the same
    /// preset share one fabric.
    pub preset: Option<String>,
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub struct ArrangePiece {
    pub piece: PieceRef,
    /// Arrangement point to start the piece on for draping; null places it
    /// automatically, as laid out in 2D.
    pub point: Option<String>,
    /// Shift from the point: x around the body towards the piece's right
    /// (as seen from outside), y up. Default none.
    #[serde(default)]
    pub offset: Option<Xy>,
    /// Turn on the body, degrees counter-clockwise as seen from outside.
    #[serde(default)]
    pub rotation: Option<f64>,
    /// Mirrored, back side out.
    #[serde(default)]
    pub flipped: Option<bool>,
    /// Extra distance out from the arrangement surface.
    #[serde(default)]
    pub clearance: Option<Length>,
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub struct TransformPiece {
    pub piece: PieceRef,
    /// Applied first, about the piece's bounding-box center.
    #[serde(default)]
    pub flip: Option<Flip>,
    /// Degrees counter-clockwise about the piece's center, applied second.
    #[serde(default)]
    pub rotate: Option<f64>,
    /// Offset applied last.
    #[serde(default)]
    pub translate: Option<Xy>,
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub struct UnfoldPiece {
    pub piece: PieceRef,
    /// Straight, contiguous, collinear segments forming the fold line.
    pub segments: Vec<usize>,
    /// Keep the two halves linked, so later edits to one half are mirrored
    /// onto the other (default false).
    #[serde(default)]
    pub symmetric: bool,
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub struct MovePoint {
    pub piece: PieceRef,
    pub point: usize,
    /// New absolute position.
    #[serde(default)]
    pub to: Option<Xy>,
    /// Relative move (applied after `to`).
    #[serde(default)]
    pub by: Option<Xy>,
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub struct InsertPoint {
    pub piece: PieceRef,
    pub segment: usize,
    /// Position along the segment, 0..1 (default 0.5).
    #[serde(default = "default_half")]
    pub t: f64,
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub struct PointOnly {
    pub piece: PieceRef,
    pub point: usize,
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub struct SetPointKind {
    pub piece: PieceRef,
    pub point: usize,
    pub kind: Kind,
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub struct SetHandles {
    pub piece: PieceRef,
    pub point: usize,
    /// Incoming handle offset from the point.
    #[serde(default)]
    pub handle_in: Option<Xy>,
    /// Outgoing handle offset from the point.
    #[serde(default)]
    pub handle_out: Option<Xy>,
    /// On a curve point, setting one handle mirrors the other to keep the
    /// point smooth. Without it the point becomes a corner.
    #[serde(default = "default_true")]
    pub mirror: bool,
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub struct SetSegmentLength {
    pub piece: PieceRef,
    pub segment: usize,
    /// Target length (arc length for curved segments).
    pub length: Length,
    /// Which end point moves (default: the user's setting).
    #[serde(default)]
    pub moving: Option<End>,
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub struct SetSegmentHandles {
    pub piece: PieceRef,
    pub segment: usize,
    /// Handle leaving the segment's start point, as an offset from it.
    pub start_handle: Xy,
    /// Handle arriving at the segment's end point, as an offset from it.
    pub end_handle: Xy,
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub struct BendSegment {
    pub piece: PieceRef,
    pub segment: usize,
    /// Which spot on the segment to pull, 0..1 (default 0.5).
    #[serde(default = "default_half")]
    pub t: f64,
    /// How far to move that spot.
    pub by: Xy,
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub struct SegmentOnly {
    pub piece: PieceRef,
    pub segment: usize,
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub struct AddSeam {
    pub a: SpanSpec,
    pub b: SpanSpec,
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub struct SewMany {
    /// Edges of one side, taken end to end (any pieces).
    pub a: Vec<SpanSpec>,
    /// Edges of the other side, likewise.
    pub b: Vec<SpanSpec>,
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub struct SetSeamAllowance {
    pub piece: PieceRef,
    /// Allowance width; 0 for none. Omit it with `segments` to give those
    /// segments the piece's allowance again.
    #[serde(default)]
    pub width: Option<Length>,
    /// Segments to set. Omit to set the whole piece's allowance, which also
    /// resets every segment to it unless `keep_segment_widths`.
    #[serde(default)]
    pub segments: Option<Vec<usize>>,
    /// With no `segments`: keep segments that have their own width.
    #[serde(default)]
    pub keep_segment_widths: bool,
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub struct SeamOnly {
    pub seam: usize,
}

/// What an internal line marks.
#[derive(Clone, Copy, Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LineKindSpec {
    /// A reference marking with no effect on the garment.
    Mark,
    /// A stitch or placement line: dart legs, topstitching, where a pocket
    /// or zipper goes.
    Stitch,
    /// A crease the fabric is pressed along (see `fold_angle`).
    Fold,
    /// Where to cut and spread or overlap to change the length.
    LengthenShorten,
    /// A closed interior cutout / hole removed from the cloth.
    Cutout,
}

/// The line kind for `spec`, with a fold's angle from `angle` or `keep`
/// (the line's current kind), else the default.
fn line_kind(spec: LineKindSpec, angle: Option<f64>, keep: LineKind) -> Result<LineKind, String> {
    if let Some(a) = angle
        && !(0.0..=360.0).contains(&a)
    {
        return Err(format!("fold_angle must be between 0 and 360 degrees, got {a}"));
    }
    Ok(match spec {
        LineKindSpec::Mark => LineKind::Mark,
        LineKindSpec::Stitch => LineKind::Stitch,
        LineKindSpec::LengthenShorten => LineKind::LengthenShorten,
        LineKindSpec::Cutout => LineKind::Cutout,
        LineKindSpec::Fold => match (angle, keep) {
            (Some(angle), _) => LineKind::Fold { angle },
            (None, k @ LineKind::Fold { .. }) => k,
            (None, _) => LineKind::DEFAULT_FOLD,
        },
    })
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub struct AddLine {
    pub piece: PieceRef,
    /// The line's points in order (at least 2). Points on the piece's
    /// outline stay attached to it when the outline changes.
    pub points: Vec<PointSpec>,
    /// Closed into a shape, e.g. a pocket outline (default false; needs 3+ points).
    #[serde(default)]
    pub closed: bool,
    /// Default `mark`.
    #[serde(default)]
    pub kind: Option<LineKindSpec>,
    /// For folds: degrees between the two sides; 180 is flat, below 180
    /// folds towards the front, above towards the back (default 90).
    #[serde(default)]
    pub fold_angle: Option<f64>,
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub struct SetLine {
    pub piece: PieceRef,
    /// Index of the internal line on the piece.
    pub line: usize,
    /// Replace the points. Omit to keep them.
    #[serde(default)]
    pub points: Option<Vec<PointSpec>>,
    #[serde(default)]
    pub closed: Option<bool>,
    #[serde(default)]
    pub kind: Option<LineKindSpec>,
    /// For folds; setting it on another kind makes the line a fold.
    #[serde(default)]
    pub fold_angle: Option<f64>,
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub struct LineOnly {
    pub piece: PieceRef,
    pub line: usize,
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub struct AddDart {
    pub piece: PieceRef,
    /// Where the dart's middle is on the outline.
    pub at: OutlineSpec,
    /// The dart's point, inside the piece.
    pub tip: Xy,
    /// Intake: how far apart the legs start, along the outline.
    pub width: Length,
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub struct CutPiece {
    pub piece: PieceRef,
    /// Index of an open internal line running from the outline to the outline.
    pub line: usize,
    /// Sew the two cut edges back together (default false).
    #[serde(default)]
    pub sew: bool,
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub struct LengthenPiece {
    pub piece: PieceRef,
    /// Index of an open internal line running from the outline to the outline.
    pub line: usize,
    /// How much longer to make the piece across the line; negative shortens.
    pub amount: Length,
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub struct SlashSpread {
    pub piece: PieceRef,
    /// Index of an open internal line running from the outline to the outline.
    pub line: usize,
    /// The line end that stays joined: 0 for its first point, 1 for its last.
    pub hinge: usize,
    /// How far the sides open at the other end; negative overlaps them.
    pub amount: Length,
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub struct AddDrillHole {
    pub piece: PieceRef,
    pub at: Xy,
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub struct DrillHoleOnly {
    pub piece: PieceRef,
    pub hole: usize,
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub struct AddNotch {
    pub piece: PieceRef,
    /// Outline segment the notch is on.
    pub segment: usize,
    /// How far along the segment from its start (kept on the segment).
    pub distance: Length,
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub struct NotchOnly {
    pub piece: PieceRef,
    pub notch: usize,
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub struct SetGrain {
    pub piece: PieceRef,
    /// Degrees counter-clockwise from straight up the table (+Y); 0 is
    /// vertical, 90 horizontal, 45 on the bias.
    pub angle: f64,
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub struct AddRectangle {
    pub name: String,
    /// Bottom-left corner of the rectangle in 2D pattern space.
    pub origin: Xy,
    pub width: Length,
    pub height: Length,
    /// Optional circular corner radius (0 for sharp corners).
    #[serde(default)]
    pub corner_radius: Option<Length>,
    #[serde(default)]
    pub seam_allowance: Option<Length>,
    /// Optional fabric preset slug (an unknown slug returns the list).
    #[serde(default)]
    pub fabric: Option<String>,
    /// Optional cut quantity (>= 1, default 1).
    #[serde(default)]
    pub quantity: Option<u32>,
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub struct AddEllipse {
    pub name: String,
    pub center: Xy,
    /// Horizontal semi-axis (radius in X).
    pub rx: Length,
    /// Vertical semi-axis (radius in Y); defaults to `rx` for a circle.
    #[serde(default)]
    pub ry: Option<Length>,
    #[serde(default)]
    pub seam_allowance: Option<Length>,
    #[serde(default)]
    pub fabric: Option<String>,
    #[serde(default)]
    pub quantity: Option<u32>,
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub struct FilletCorner {
    pub piece: PieceRef,
    /// Outline corner point index to round.
    pub point: usize,
    pub radius: Length,
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub struct BoxCorner {
    pub piece: PieceRef,
    /// Outline corner point index to notch into a boxed corner.
    pub point: usize,
    /// Cutout distance along the incoming edge.
    pub width: Length,
    /// Cutout distance along the outgoing edge; defaults to `width`.
    #[serde(default)]
    pub height: Option<Length>,
    /// Sew the two newly cut box-corner edges together (default true).
    #[serde(default = "default_true")]
    pub sew: bool,
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub struct AddOffsetLine {
    pub piece: PieceRef,
    /// Inward offset distance from the outline.
    pub offset: Length,
    /// Line kind (default `stitch`).
    #[serde(default)]
    pub kind: Option<LineKindSpec>,
}

/// A 3D position `{x, y, z}` (Y up, floor at y = 0).
#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub struct Xyz {
    pub x: Length,
    pub y: Length,
    pub z: Length,
}

impl Xyz {
    fn mm(&self, units: Units) -> Result<[f64; 3], String> {
        Ok([self.x.mm(units)?, self.y.mm(units)?, self.z.mm(units)?])
    }
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub struct PlacePiece {
    pub piece: PieceRef,
    /// World position of the piece's center (Y up, floor at y = 0); null clears free placement.
    pub position: Option<Xyz>,
    /// Euler rotation `[rx, ry, rz]` in degrees (applied Z, X, Y). Default `[0, 0, 0]`.
    #[serde(default)]
    pub rotation: Option<[f64; 3]>,
    /// Mirror back side out before rotation (default false).
    #[serde(default)]
    pub flipped: Option<bool>,
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub struct SetPiecePins {
    pub piece: PieceRef,
    /// Outline positions to pin in place during 3D draping (empty clears pins).
    pub pins: Vec<OutlineSpec>,
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub struct SetPieceProps {
    pub piece: PieceRef,
    /// Optional per-piece simulation mesh edge length (null resets to global).
    #[serde(default)]
    pub particle_distance: Option<Option<Length>>,
    /// Cut quantity (>= 1).
    #[serde(default)]
    pub quantity: Option<u32>,
}

#[derive(Clone, Copy, Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FormSpec {
    DressForm,
    None,
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub struct SetDrapeForm {
    /// `"dress_form"` for garments on the mannequin, `"none"` for floor-only open space (bags).
    pub form: FormSpec,
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub struct WalkEdges {
    /// One edge, as in add_seam.
    pub a: SpanSpec,
    /// The edge it's sewn to, walked the same way.
    pub b: SpanSpec,
    /// Notch pairs `[notch on a's piece, notch on b's piece]` (indices from
    /// get_piece). Omit to pair the notches inside each edge in order.
    #[serde(default)]
    pub pairs: Option<Vec<[usize; 2]>>,
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub struct SewWalked {
    #[serde(flatten)]
    pub walk: WalkEdges,
    /// Spans (by index, from walk_edges) whose difference is intentional
    /// ease: their seams aren't reported as mismatched.
    #[serde(default)]
    pub ease_spans: Vec<usize>,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    #[default]
    A,
    B,
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub struct AdjustWalkSpan {
    #[serde(flatten)]
    pub walk: WalkEdges,
    /// The span to reshape (index from walk_edges).
    pub span: usize,
    /// Which edge's part of the span to reshape.
    #[serde(default)]
    pub side: Side,
    /// Its new length; omit to match the other edge's part.
    #[serde(default)]
    pub length: Option<Length>,
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub struct SetSeamEase {
    pub seam: usize,
    /// The length difference is intentional (easing in fullness): don't
    /// report the seam as mismatched.
    pub ease: bool,
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub struct DuplicateLinked {
    pub piece: PieceRef,
    /// Flip the copy left-right (the other side of a garment).
    #[serde(default)]
    pub mirrored: bool,
    /// The copy keeps its own seam allowance (default true); fabric, 3D
    /// placement and pins are always its own.
    #[serde(default = "default_true")]
    pub own_allowance: bool,
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub struct LinkPieces {
    pub a: PieceRef,
    /// A moved, turned or flipped copy of `a`, point for point.
    pub b: PieceRef,
    /// Each keeps its own seam allowance (default true).
    #[serde(default = "default_true")]
    pub own_allowance: bool,
}

/// What happens to the drawn corners when drafting from the cut line.
#[derive(Clone, Copy, Debug, Default, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum InsetCornersSpec {
    /// Keep every drawn corner, however sharp.
    #[default]
    Keep,
    /// Very sharp tips get cut straight across.
    Auto,
    /// Cut every corner of the allowance straight across.
    Bevel,
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub struct InsetToSewLine {
    pub piece: PieceRef,
    /// The seam allowance the drawn outline (taken as the cut line) is
    /// moved inward by; segments with their own allowance use theirs.
    pub allowance: Length,
    #[serde(default)]
    pub corners: InsetCornersSpec,
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub struct SetCutCorner {
    pub piece: PieceRef,
    pub point: usize,
    pub corner: CornerSpec,
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub struct GuideFromEdge {
    pub name: String,
    /// The edge the guide lies along, from its start towards its end (as in
    /// add_seam; only its ends matter).
    pub edge: SpanSpec,
    /// Take drill holes and mark lines this far in from the edge (default 50 mm).
    #[serde(default)]
    pub reach: Option<Length>,
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub struct PlaceGuide {
    pub guide: usize,
    /// The edge to place it along, from its start towards its end. Marks go
    /// on the inside, so the matching edge of a mirror-image piece mirrors them.
    pub edge: SpanSpec,
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub struct SetGuideMarks {
    pub guide: usize,
    /// Drill holes as `{x: along the edge from its start, y: in from it}`.
    #[serde(default)]
    pub holes: Option<Vec<Xy>>,
    /// Mark lines, each a list of points as for `holes`.
    #[serde(default)]
    pub lines: Option<Vec<Vec<Xy>>>,
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub struct RemoveGuide {
    pub guide: usize,
    /// Take it off only this placement (index); omit to delete the guide.
    #[serde(default)]
    pub placement: Option<usize>,
    /// Leave its marks on the pieces as plain marks (default false).
    #[serde(default)]
    pub keep_marks: bool,
}

/// One pattern edit, tagged by `op`.
#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Edit {
    AddPiece(AddPiece),
    AddRectangle(AddRectangle),
    AddEllipse(AddEllipse),
    SetPiecePoints(SetPiecePoints),
    RemovePiece(PieceOnly),
    DuplicatePiece(PieceOnly),
    RenamePiece(RenamePiece),
    SetPieceFabric(SetPieceFabric),
    ArrangePiece(ArrangePiece),
    PlacePiece(PlacePiece),
    SetPiecePins(SetPiecePins),
    SetPieceProps(SetPieceProps),
    SetDrapeForm(SetDrapeForm),
    TransformPiece(TransformPiece),
    UnfoldPiece(UnfoldPiece),
    MovePoint(MovePoint),
    InsertPoint(InsertPoint),
    RemovePoint(PointOnly),
    SetPointKind(SetPointKind),
    SetHandles(SetHandles),
    ClearHandles(PointOnly),
    SetSegmentLength(SetSegmentLength),
    SetSegmentHandles(SetSegmentHandles),
    BendSegment(BendSegment),
    StraightenSegment(SegmentOnly),
    FilletCorner(FilletCorner),
    BoxCorner(BoxCorner),
    AddOffsetLine(AddOffsetLine),
    SetSeamAllowance(SetSeamAllowance),
    AddSeam(AddSeam),
    SewMany(SewMany),
    RemoveSeam(SeamOnly),
    FlipSeam(SeamOnly),
    AddInternalLine(AddLine),
    SetInternalLine(SetLine),
    RemoveInternalLine(LineOnly),
    AddDrillHole(AddDrillHole),
    RemoveDrillHole(DrillHoleOnly),
    AddNotch(AddNotch),
    RemoveNotch(NotchOnly),
    SetGrain(SetGrain),
    AddDart(AddDart),
    CutPiece(CutPiece),
    LengthenPiece(LengthenPiece),
    SlashSpread(SlashSpread),
    SewWalked(SewWalked),
    AdjustWalkSpan(AdjustWalkSpan),
    SetSeamEase(SetSeamEase),
    DuplicateLinked(DuplicateLinked),
    LinkPieces(LinkPieces),
    UnlinkPiece(PieceOnly),
    InsetToSewLine(InsetToSewLine),
    SetCutCorner(SetCutCorner),
    GuideFromEdge(GuideFromEdge),
    PlaceGuide(PlaceGuide),
    SetGuideMarks(SetGuideMarks),
    RemoveGuide(RemoveGuide),
}

/// What an edit did, for the reply.
#[derive(Debug, Default)]
pub struct Outcome {
    /// Pieces whose geometry changed and still exist.
    pub touched: Vec<usize>,
    /// New piece / point / seam index, if the edit made one.
    pub created: Option<(&'static str, usize)>,
    pub notes: Vec<String>,
}

impl Outcome {
    fn piece(i: usize) -> Self {
        Self { touched: vec![i], ..Self::default() }
    }

    fn merge(&mut self, other: Outcome) {
        for i in other.touched {
            if !self.touched.contains(&i) {
                self.touched.push(i);
            }
        }
        if other.created.is_some() {
            self.created = other.created;
        }
        self.notes.extend(other.notes);
    }
}

pub struct EditEnv {
    pub units: Units,
    pub length_moves_start: bool,
}

fn check_point(piece: &Piece, i: usize) -> Result<(), String> {
    if i < piece.points.len() {
        Ok(())
    } else {
        Err(format!("point {i} doesn't exist ({:?} has {} points)", piece.name, piece.points.len()))
    }
}

fn check_segment(piece: &Piece, seg: usize) -> Result<(), String> {
    if seg < piece.segment_count() {
        Ok(())
    } else {
        Err(format!("segment {seg} doesn't exist ({:?} has {} segments)", piece.name, piece.segment_count()))
    }
}

fn check_line(piece: &Piece, i: usize) -> Result<(), String> {
    if i < piece.internals.len() {
        Ok(())
    } else {
        Err(format!("internal line {i} doesn't exist ({:?} has {} lines)", piece.name, piece.internals.len()))
    }
}

/// Points for an internal line, checking there are enough for `closed`.
fn line_points(specs: &[PointSpec], closed: bool, u: Units) -> Result<Vec<Point>, String> {
    let pts = points(specs, u)?;
    match (pts.len(), closed) {
        (0 | 1, _) => Err("an internal line needs at least 2 points".into()),
        (2, true) => Err("a closed internal line needs at least 3 points".into()),
        _ => Ok(pts),
    }
}

fn check_seam(pattern: &Pattern, i: usize) -> Result<(), String> {
    if i < pattern.seams.len() {
        Ok(())
    } else {
        Err(format!("seam {i} doesn't exist (the pattern has {} seams)", pattern.seams.len()))
    }
}

fn check_guide(pattern: &Pattern, g: usize) -> Result<(), String> {
    if g < pattern.guides.len() {
        Ok(())
    } else {
        Err(format!("guide {g} doesn't exist (the pattern has {} guides)", pattern.guides.len()))
    }
}

/// Pieces guide `g` is placed on.
fn guide_pieces(pattern: &Pattern, g: usize) -> Vec<usize> {
    let ids: Vec<u64> = pattern.guides[g].placements.iter().map(|pl| pl.piece).collect();
    (0..pattern.pieces.len()).filter(|&i| ids.contains(&pattern.pieces[i].id)).collect()
}

impl WalkEdges {
    /// The walk these edges and pairs describe.
    pub fn walk(&self, pattern: &Pattern) -> Result<clothes3d_core::walk::EdgeWalk, String> {
        let (a, b) = (span(pattern, &self.a)?, span(pattern, &self.b)?);
        let pairs: Option<Vec<(usize, usize)>> = self.pairs.as_ref().map(|p| p.iter().map(|&[x, y]| (x, y)).collect());
        Ok(pattern.walk_edges(a, b, pairs.as_deref(), &[], 0.0))
    }
}

fn check_t(t: f64) -> Result<f64, String> {
    if (0.0..=1.0).contains(&t) { Ok(t) } else { Err(format!("t must be between 0 and 1, got {t}")) }
}

fn check_quantity(q: u32) -> Result<u32, String> {
    if q == 0 { Err("quantity must be at least 1".into()) } else { Ok(q) }
}

fn push_shape(
    pattern: &mut Pattern,
    mut piece: Piece,
    seam_allowance: Option<&Length>,
    fabric: Option<&str>,
    quantity: Option<u32>,
    u: Units,
) -> Result<Outcome, String> {
    if let Some(a) = seam_allowance {
        piece.seam_allowance = allowance_mm(a, u)?;
    }
    if let Some(q) = quantity {
        piece.quantity = check_quantity(q)?;
    }
    let i = pattern.pieces.len();
    pattern.pieces.push(piece);
    if let Some(slug) = fabric
        && !pattern.set_piece_fabric(i, Some(slug))
    {
        pattern.pieces.pop();
        return Err(clothes3d_core::fabric::unknown_preset(slug));
    }
    Ok(Outcome { created: Some(("piece", i)), ..Outcome::piece(i) })
}

/// Drop seams on `piece` (its outline was replaced) and report how many.
fn drop_seams_on(pattern: &mut Pattern, piece: usize, out: &mut Outcome) {
    let before = pattern.seams.len();
    pattern.seams.retain(|s| s.spans().iter().all(|sp| !sp.on_outline_of(piece)));
    let dropped = before - pattern.seams.len();
    if dropped > 0 {
        out.notes.push(format!("removed {dropped} seam(s) attached to the replaced outline"));
    }
}

/// Remove pieces, shifting later piece indices; reports what moved.
fn note_reindex(out: &mut Outcome, removed: usize, count_before: usize) {
    if removed + 1 < count_before {
        out.notes.push(format!("pieces after {removed} moved down one index"));
    }
}

/// A position on `path`, an outline or internal line called `name`.
fn path_pos(path: &dyn Polycurve, name: &str, spec: &OutlineSpec) -> Result<OutlinePos, String> {
    let n = path.segment_count();
    match (spec.point, spec.segment) {
        (Some(i), None) => {
            if i >= path.points().len() {
                return Err(format!("point {i} doesn't exist ({name} has {} points)", path.points().len()));
            }
            if n == 0 {
                return Err(format!("{name} has no segments"));
            }
            Ok(path.point_pos(i))
        }
        (None, Some(seg)) => {
            if seg >= n {
                return Err(format!("segment {seg} doesn't exist ({name} has {n} segments)"));
            }
            Ok(OutlinePos::new(seg, check_t(spec.t.unwrap_or(0.0))?))
        }
        _ => Err("an outline position needs either `point` or `segment` (+ optional `t`)".into()),
    }
}

fn span(pattern: &Pattern, spec: &SpanSpec) -> Result<EdgeSpan, String> {
    let pi = spec.piece.resolve(pattern)?;
    let piece = &pattern.pieces[pi];
    let (line, path, name): (Option<u32>, &dyn Polycurve, String) = match spec.line {
        None => (None, piece, format!("{:?}", piece.name)),
        Some(li) => {
            check_line(piece, li)?;
            (Some(piece.internals[li].id), &piece.internals[li], format!("line {li} of {:?}", piece.name))
        }
    };
    let span = match (spec.segment, &spec.start, &spec.end) {
        (Some(seg), None, None) => {
            let (start, end) = (path_pos(path, &name, &OutlineSpec { point: None, segment: Some(seg), t: None })?, OutlinePos::new(seg, 1.0));
            EdgeSpan { line, piece: pi, start, end, forward: true }
        }
        (None, Some(s), Some(e)) => {
            let (start, end) = (path_pos(path, &name, s)?, path_pos(path, &name, e)?);
            match spec.way {
                Way::Shortest => EdgeSpan::shortest(&pattern.pieces, pi, line, start, end),
                Way::Forward | Way::Backward if !path.closed() => {
                    return Err("`way` only applies to closed outlines and lines".into());
                }
                Way::Forward => EdgeSpan { line, piece: pi, start, end, forward: true },
                Way::Backward => EdgeSpan { line, piece: pi, start, end, forward: false },
            }
        }
        _ => return Err("a seam edge needs either `segment` or both `start` and `end`".into()),
    };
    Ok(if spec.reverse { span.reversed() } else { span })
}

impl Edit {
    pub fn apply(&self, pattern: &mut Pattern, env: &EditEnv) -> Result<Outcome, String> {
        let u = env.units;
        match self {
            Edit::AddPiece(e) => {
                let mut piece = Piece::new(e.name.clone());
                piece.points = points(&e.points, u)?;
                piece.closed = e.closed && piece.points.len() >= 3;
                if e.closed && !piece.closed {
                    return Err("a closed piece needs at least 3 points".into());
                }
                if let Some(w) = &e.seam_allowance {
                    piece.seam_allowance = allowance_mm(w, u)?;
                }
                pattern.pieces.push(piece);
                let i = pattern.pieces.len() - 1;
                Ok(Outcome { created: Some(("piece", i)), ..Outcome::piece(i) })
            }
            Edit::SetPiecePoints(e) => {
                let i = e.piece.resolve(pattern)?;
                let pts = points(&e.points, u)?;
                let closed = e.closed.unwrap_or(pattern.pieces[i].closed);
                if closed && pts.len() < 3 {
                    return Err("a closed piece needs at least 3 points".into());
                }
                let mut out = Outcome::piece(i);
                drop_seams_on(pattern, i, &mut out);
                if pattern.is_linked(i) {
                    pattern.unlink(i);
                    out.notes.push("the piece's symmetry links were removed".into());
                }
                let piece = &mut pattern.pieces[i];
                piece.points = pts;
                piece.closed = closed;
                Ok(out)
            }
            Edit::RemovePiece(e) => {
                let i = e.piece.resolve(pattern)?;
                let n = pattern.pieces.len();
                pattern.remove_piece(i);
                let mut out = Outcome::default();
                note_reindex(&mut out, i, n);
                Ok(out)
            }
            Edit::DuplicatePiece(e) => {
                let i = e.piece.resolve(pattern)?;
                let copy = pattern.duplicate_piece(i);
                Ok(Outcome { created: Some(("piece", copy)), ..Outcome::piece(copy) })
            }
            Edit::RenamePiece(e) => {
                let i = e.piece.resolve(pattern)?;
                pattern.pieces[i].name = e.name.clone();
                Ok(Outcome::piece(i))
            }
            Edit::SetPieceFabric(e) => {
                let i = e.piece.resolve(pattern)?;
                if !pattern.set_piece_fabric(i, e.preset.as_deref()) {
                    return Err(clothes3d_core::fabric::unknown_preset(e.preset.as_deref().unwrap_or("")));
                }
                Ok(Outcome::piece(i))
            }
            Edit::ArrangePiece(e) => {
                let i = e.piece.resolve(pattern)?;
                let Some(point) = &e.point else {
                    pattern.pieces[i].arrangement = None;
                    return Ok(Outcome::piece(i));
                };
                if clothes3d_drape::body::arrangement_point(point).is_none() {
                    let ids: Vec<&str> = clothes3d_drape::body::arrangement_points().iter().map(|p| p.id).collect();
                    return Err(format!("no arrangement point {point:?}; the form has {}", ids.join(", ")));
                }
                if e.rotation.is_some_and(|r| !r.is_finite()) {
                    return Err("rotation must be a finite number".into());
                }
                let a = clothes3d_core::model::Arrangement {
                    point: point.clone(),
                    offset: e.offset.as_ref().map(|o| o.mm(u)).transpose()?.unwrap_or_default(),
                    rotation: e.rotation.unwrap_or(0.0),
                    flipped: e.flipped.unwrap_or(false),
                    clearance: e.clearance.as_ref().map(|c| c.mm(u)).transpose()?.unwrap_or(0.0).max(0.0),
                };
                pattern.pieces[i].arrangement = Some(a);
                Ok(Outcome::piece(i))
            }
            Edit::TransformPiece(e) => {
                let i = e.piece.resolve(pattern)?;
                let delta = e.translate.as_ref().map(|d| d.mm(u)).transpose()?;
                if e.rotate.is_some_and(|r| !r.is_finite()) {
                    return Err("rotate must be a finite angle in degrees".into());
                }
                // Through the pattern, so symmetry links move with the piece.
                if let Some(flip) = e.flip {
                    let iso = pattern.pieces[i].flipping(matches!(flip, Flip::Horizontal));
                    pattern.transform_piece(i, &iso);
                }
                if let Some(deg) = e.rotate {
                    let iso = pattern.pieces[i].rotation(deg);
                    pattern.transform_piece(i, &iso);
                }
                if let Some(d) = delta {
                    pattern.transform_piece(i, &Isometry::translation(d));
                }
                Ok(Outcome::piece(i))
            }
            Edit::UnfoldPiece(e) => {
                let i = e.piece.resolve(pattern)?;
                if e.symmetric {
                    pattern.unfold_symmetric(i, &e.segments)?;
                } else {
                    pattern.unfold(i, &e.segments)?;
                }
                Ok(Outcome::piece(i))
            }
            Edit::MovePoint(e) => {
                let i = e.piece.resolve(pattern)?;
                check_point(&pattern.pieces[i], e.point)?;
                if e.to.is_none() && e.by.is_none() {
                    return Err("give `to` (absolute) and/or `by` (relative)".into());
                }
                let to = e.to.as_ref().map(|p| p.mm(u)).transpose()?;
                let by = e.by.as_ref().map(|p| p.mm(u)).transpose()?;
                let pos = &mut pattern.pieces[i].points[e.point].pos;
                if let Some(to) = to {
                    *pos = to;
                }
                if let Some(by) = by {
                    *pos = *pos + by;
                }
                Ok(Outcome::piece(i))
            }
            Edit::InsertPoint(e) => {
                let i = e.piece.resolve(pattern)?;
                check_segment(&pattern.pieces[i], e.segment)?;
                let t = check_t(e.t)?;
                let new = pattern.insert_point(i, e.segment, t);
                let mut out = Outcome { created: Some(("point", new)), ..Outcome::piece(i) };
                out.notes.push(format!("points from {new} on moved up one index"));
                Ok(out)
            }
            Edit::RemovePoint(e) => {
                let i = e.piece.resolve(pattern)?;
                check_point(&pattern.pieces[i], e.point)?;
                let n = pattern.pieces.len();
                if pattern.remove_point(i, e.point) {
                    let mut out = Outcome::default();
                    out.notes.push("that was the last point; the piece was removed".into());
                    note_reindex(&mut out, i, n);
                    Ok(out)
                } else {
                    Ok(Outcome::piece(i))
                }
            }
            Edit::SetPointKind(e) => {
                let i = e.piece.resolve(pattern)?;
                check_point(&pattern.pieces[i], e.point)?;
                pattern.pieces[i].set_point_kind(e.point, e.kind.into());
                Ok(Outcome::piece(i))
            }
            Edit::SetHandles(e) => {
                let i = e.piece.resolve(pattern)?;
                let piece = &mut pattern.pieces[i];
                check_point(piece, e.point)?;
                if e.handle_in.is_none() && e.handle_out.is_none() {
                    return Err("give `handle_in` and/or `handle_out`".into());
                }
                let (has_in, has_out) = (piece.prev(e.point).is_some(), piece.next(e.point).is_some());
                for (side, h, exists) in [(HandleSide::In, &e.handle_in, has_in), (HandleSide::Out, &e.handle_out, has_out)] {
                    let Some(h) = h else { continue };
                    if !exists {
                        return Err(format!("point {} has no {side:?} segment to put a handle on", e.point));
                    }
                    // Setting both sides explicitly mustn't mirror one over the other.
                    let mirror = e.mirror && (e.handle_in.is_none() || e.handle_out.is_none());
                    piece.set_handle(e.point, side, h.mm(u)?, mirror);
                }
                Ok(Outcome::piece(i))
            }
            Edit::ClearHandles(e) => {
                let i = e.piece.resolve(pattern)?;
                check_point(&pattern.pieces[i], e.point)?;
                pattern.pieces[i].clear_handles(e.point);
                Ok(Outcome::piece(i))
            }
            Edit::SetSegmentLength(e) => {
                let i = e.piece.resolve(pattern)?;
                check_segment(&pattern.pieces[i], e.segment)?;
                let len = e.length.mm(u)?;
                if len <= 0.0 {
                    return Err("length must be positive".into());
                }
                let move_start = match e.moving {
                    Some(End::Start) => true,
                    Some(End::End) => false,
                    None => env.length_moves_start,
                };
                if !pattern.pieces[i].set_segment_length(e.segment, len, move_start) {
                    return Err("the segment has zero length, so it has no direction to stretch along".into());
                }
                Ok(Outcome::piece(i))
            }
            Edit::SetSegmentHandles(e) => {
                let i = e.piece.resolve(pattern)?;
                check_segment(&pattern.pieces[i], e.segment)?;
                let (a, b) = (e.start_handle.mm(u)?, e.end_handle.mm(u)?);
                pattern.pieces[i].set_segment_handles(e.segment, a, b);
                Ok(Outcome::piece(i))
            }
            Edit::BendSegment(e) => {
                let i = e.piece.resolve(pattern)?;
                let piece = &mut pattern.pieces[i];
                check_segment(piece, e.segment)?;
                let t = check_t(e.t)?;
                if t == 0.0 || t == 1.0 {
                    return Err("t must be strictly between 0 and 1 to bend a segment".into());
                }
                let start = piece.segment_handles(e.segment);
                piece.bend_segment(e.segment, t, start, e.by.mm(u)?);
                Ok(Outcome::piece(i))
            }
            Edit::StraightenSegment(e) => {
                let i = e.piece.resolve(pattern)?;
                check_segment(&pattern.pieces[i], e.segment)?;
                pattern.pieces[i].straighten_segment(e.segment);
                Ok(Outcome::piece(i))
            }
            Edit::SetSeamAllowance(e) => {
                let i = e.piece.resolve(pattern)?;
                let width = e.width.as_ref().map(|w| allowance_mm(w, u)).transpose()?;
                let piece = &mut pattern.pieces[i];
                let mut out = Outcome::piece(i);
                if !piece.closed {
                    out.notes.push("the piece is open, so its seam allowance won't show until it's closed".into());
                }
                match &e.segments {
                    Some(segs) => {
                        for &seg in segs {
                            check_segment(piece, seg)?;
                        }
                        for &seg in segs {
                            piece.points[seg].allowance = width;
                        }
                    }
                    None => {
                        piece.seam_allowance = width.ok_or("give `width` to set the whole piece's allowance")?;
                        if !e.keep_segment_widths {
                            piece.clear_allowance_overrides();
                        }
                    }
                }
                Ok(out)
            }
            Edit::AddSeam(e) => {
                let (a, b) = (span(pattern, &e.a)?, span(pattern, &e.b)?);
                pattern.seams.push(Seam::new(a, b));
                let mut out = Outcome { created: Some(("seam", pattern.seams.len() - 1)), ..Outcome::default() };
                out.touched = if a.piece == b.piece { vec![a.piece] } else { vec![a.piece, b.piece] };
                Ok(out)
            }
            Edit::SewMany(e) => {
                let side = |specs: &[SpanSpec]| specs.iter().map(|s| span(pattern, s)).collect::<Result<Vec<_>, _>>();
                let (a, b) = (side(&e.a)?, side(&e.b)?);
                let seams = sew_proportionally(&pattern.pieces, &a, &b);
                if seams.is_empty() {
                    return Err("both sides need at least one edge with some length".into());
                }
                let first = pattern.seams.len();
                let mut touched: Vec<usize> = a.iter().chain(&b).map(|s| s.piece).collect();
                touched.sort_unstable();
                touched.dedup();
                pattern.seams.extend(seams);
                let last = pattern.seams.len() - 1;
                let notes = vec![format!("seams {first} to {last} created")];
                Ok(Outcome { created: Some(("seam", first)), touched, notes })
            }
            Edit::RemoveSeam(e) => {
                check_seam(pattern, e.seam)?;
                pattern.seams.remove(e.seam);
                Ok(Outcome::default())
            }
            Edit::AddInternalLine(e) => {
                let i = e.piece.resolve(pattern)?;
                let mut line = InternalLine::new(line_points(&e.points, e.closed, u)?);
                line.closed = e.closed;
                // A fold angle alone makes it a fold.
                let fold = e.fold_angle.map(|_| LineKindSpec::Fold);
                let spec = e.kind.or(fold).unwrap_or(LineKindSpec::Mark);
                line.kind = line_kind(spec, e.fold_angle, LineKind::Mark)?;
                let lines = &mut pattern.pieces[i].internals;
                lines.push(line);
                Ok(Outcome { created: Some(("internal_line", lines.len() - 1)), ..Outcome::piece(i) })
            }
            Edit::SetInternalLine(e) => {
                let i = e.piece.resolve(pattern)?;
                check_line(&pattern.pieces[i], e.line)?;
                let line = &pattern.pieces[i].internals[e.line];
                let closed = e.closed.unwrap_or(line.closed);
                let pts = match &e.points {
                    Some(specs) => line_points(specs, closed, u)?,
                    None if closed && line.points.len() < 3 => {
                        return Err("a closed internal line needs at least 3 points".into());
                    }
                    None => line.points.clone(),
                };
                let spec = e.kind.or(e.fold_angle.map(|_| LineKindSpec::Fold));
                let kind = spec.map(|k| line_kind(k, e.fold_angle, line.kind)).transpose()?;
                let line = &mut pattern.pieces[i].internals[e.line];
                line.points = pts;
                line.closed = closed;
                if let Some(kind) = kind {
                    line.kind = kind;
                }
                Ok(Outcome::piece(i))
            }
            Edit::RemoveInternalLine(e) => {
                let i = e.piece.resolve(pattern)?;
                check_line(&pattern.pieces[i], e.line)?;
                pattern.remove_internal_line(i, e.line);
                let mut out = Outcome::piece(i);
                if e.line < pattern.pieces[i].internals.len() {
                    out.notes.push(format!("internal lines after {} moved down one index", e.line));
                }
                Ok(out)
            }
            Edit::AddDrillHole(e) => {
                let i = e.piece.resolve(pattern)?;
                let at = e.at.mm(u)?;
                let holes = &mut pattern.pieces[i].drill_holes;
                holes.push(at);
                Ok(Outcome { created: Some(("drill_hole", holes.len() - 1)), ..Outcome::piece(i) })
            }
            Edit::RemoveDrillHole(e) => {
                let i = e.piece.resolve(pattern)?;
                let piece = &mut pattern.pieces[i];
                if e.hole >= piece.drill_holes.len() {
                    let n = piece.drill_holes.len();
                    return Err(format!("drill hole {} doesn't exist ({:?} has {n})", e.hole, piece.name));
                }
                piece.drill_holes.remove(e.hole);
                Ok(Outcome::piece(i))
            }
            Edit::AddNotch(e) => {
                let i = e.piece.resolve(pattern)?;
                check_segment(&pattern.pieces[i], e.segment)?;
                let d = e.distance.mm(u)?;
                let at = pattern.pieces[i].pos_on_segment(e.segment, d);
                let added = pattern.add_notch(i, at);
                let mut out = Outcome { created: Some(("notch", added[0].1)), ..Outcome::piece(i) };
                for &(pi, n) in &added[1..] {
                    if !out.touched.contains(&pi) {
                        out.touched.push(pi);
                    }
                    out.notes.push(format!("matching notch {n} added on {}", pattern.pieces[pi].name));
                }
                Ok(out)
            }
            Edit::RemoveNotch(e) => {
                let i = e.piece.resolve(pattern)?;
                let piece = &pattern.pieces[i];
                if e.notch >= piece.notches.len() {
                    let n = piece.notches.len();
                    return Err(format!("notch {} doesn't exist ({:?} has {n})", e.notch, piece.name));
                }
                // A notch and its matches are one alignment mark, as in the app.
                let mut out = Outcome::piece(i);
                for pi in pattern.remove_notch_and_matches(i, e.notch) {
                    if !out.touched.contains(&pi) {
                        out.touched.push(pi);
                    }
                    out.notes.push(format!("its matching notch on {} was removed too", pattern.pieces[pi].name));
                }
                out.notes.push("later notches on these pieces moved down one index".into());
                Ok(out)
            }
            Edit::SetGrain(e) => {
                let i = e.piece.resolve(pattern)?;
                if !e.angle.is_finite() {
                    return Err(format!("{} is not a finite angle", e.angle));
                }
                let piece = &mut pattern.pieces[i];
                piece.grain = Some(piece.grain_line().at_angle(e.angle));
                Ok(Outcome::piece(i))
            }
            Edit::AddDart(e) => {
                let i = e.piece.resolve(pattern)?;
                let piece = &pattern.pieces[i];
                let at = path_pos(piece, &format!("{:?}", piece.name), &e.at)?;
                let legs = pattern.add_dart(i, at, e.tip.mm(u)?, e.width.mm(u)?)?;
                let mut out = Outcome { created: Some(("seam", pattern.seams.len() - 1)), ..Outcome::piece(i) };
                out.notes.push(format!("legs are internal lines {} and {}", legs[0], legs[1]));
                Ok(out)
            }
            Edit::CutPiece(e) => {
                let i = e.piece.resolve(pattern)?;
                check_line(&pattern.pieces[i], e.line)?;
                let new = pattern.cut_along_line(i, e.line, e.sew)?;
                Ok(Outcome { touched: vec![i, new], created: Some(("piece", new)), notes: Vec::new() })
            }
            Edit::LengthenPiece(e) => {
                let i = e.piece.resolve(pattern)?;
                check_line(&pattern.pieces[i], e.line)?;
                pattern.lengthen(i, e.line, e.amount.mm(u)?)?;
                Ok(Outcome::piece(i))
            }
            Edit::SlashSpread(e) => {
                let i = e.piece.resolve(pattern)?;
                check_line(&pattern.pieces[i], e.line)?;
                if e.hinge > 1 {
                    return Err(format!("hinge must be 0 or 1, got {}", e.hinge));
                }
                pattern.slash_spread(i, e.line, e.hinge, e.amount.mm(u)?)?;
                Ok(Outcome::piece(i))
            }
            Edit::AddRectangle(e) => {
                let origin = e.origin.mm(u)?;
                let w = e.width.mm(u)?;
                let h = e.height.mm(u)?;
                let r = e.corner_radius.as_ref().map(|r| r.mm(u)).transpose()?.unwrap_or(0.0);
                let piece = Piece::rounded_rectangle(&e.name, origin, w, h, r)?;
                push_shape(pattern, piece, e.seam_allowance.as_ref(), e.fabric.as_deref(), e.quantity, u)
            }
            Edit::AddEllipse(e) => {
                let center = e.center.mm(u)?;
                let rx = e.rx.mm(u)?;
                let ry = e.ry.as_ref().map(|v| v.mm(u)).transpose()?.unwrap_or(rx);
                let piece = Piece::ellipse(&e.name, center, rx, ry)?;
                push_shape(pattern, piece, e.seam_allowance.as_ref(), e.fabric.as_deref(), e.quantity, u)
            }
            Edit::FilletCorner(e) => {
                let i = e.piece.resolve(pattern)?;
                let r = e.radius.mm(u)?;
                pattern.fillet_corner(i, e.point, r)?;
                Ok(Outcome::piece(i))
            }
            Edit::BoxCorner(e) => {
                let i = e.piece.resolve(pattern)?;
                let w = e.width.mm(u)?;
                let h = e.height.as_ref().map(|v| v.mm(u)).transpose()?.unwrap_or(w);
                pattern.box_corner(i, e.point, w, h, e.sew)?;
                let created = e.sew.then(|| ("seam", pattern.seams.len() - 1));
                Ok(Outcome { created, ..Outcome::piece(i) })
            }
            Edit::AddOffsetLine(e) => {
                let i = e.piece.resolve(pattern)?;
                let offset = e.offset.mm(u)?;
                let kind = line_kind(e.kind.unwrap_or(LineKindSpec::Stitch), None, LineKind::Stitch)?;
                let li = pattern.add_offset_line(i, offset, kind)?;
                Ok(Outcome { created: Some(("line", li)), ..Outcome::piece(i) })
            }
            Edit::PlacePiece(e) => {
                let i = e.piece.resolve(pattern)?;
                let Some(pos) = &e.position else {
                    pattern.pieces[i].placement = None;
                    return Ok(Outcome::piece(i));
                };
                let position = pos.mm(u)?;
                let rotation = e.rotation.unwrap_or([0.0, 0.0, 0.0]);
                if !rotation.iter().all(|v| v.is_finite()) {
                    return Err("rotation angles must be finite".into());
                }
                pattern.pieces[i].placement = Some(Placement3d {
                    position,
                    rotation,
                    flipped: e.flipped.unwrap_or(false),
                });
                Ok(Outcome::piece(i))
            }
            Edit::SetPiecePins(e) => {
                let i = e.piece.resolve(pattern)?;
                let piece = &pattern.pieces[i];
                let name = format!("{:?}", piece.name);
                let pins = e.pins.iter().map(|spec| path_pos(piece, &name, spec)).collect::<Result<Vec<_>, _>>()?;
                pattern.pieces[i].pins = pins;
                Ok(Outcome::piece(i))
            }
            Edit::SetPieceProps(e) => {
                let i = e.piece.resolve(pattern)?;
                if let Some(pd) = &e.particle_distance {
                    pattern.pieces[i].particle_distance = match pd {
                        Some(len) => {
                            let mm = len.mm(u)?;
                            if !(2.0..=200.0).contains(&mm) {
                                return Err(format!("particle_distance must be between 2 and 200 mm, got {mm}"));
                            }
                            Some(mm)
                        }
                        None => None,
                    };
                }
                if let Some(q) = e.quantity {
                    pattern.pieces[i].quantity = check_quantity(q)?;
                }
                Ok(Outcome::piece(i))
            }
            Edit::SetDrapeForm(e) => {
                pattern.form = match e.form {
                    FormSpec::DressForm => DrapeForm::DressForm,
                    FormSpec::None => DrapeForm::None,
                };
                Ok(Outcome::default())
            }
            Edit::FlipSeam(e) => {
                check_seam(pattern, e.seam)?;
                let seam = &mut pattern.seams[e.seam];
                seam.b = seam.b.reversed();
                Ok(Outcome::default())
            }
            Edit::SewWalked(e) => {
                let mut walk = e.walk.walk(pattern)?;
                let n = walk.spans.len();
                for &i in &e.ease_spans {
                    walk.spans.get_mut(i).ok_or_else(|| format!("span {i} doesn't exist (the walk has {n})"))?.ease = true;
                }
                let made = pattern.sew_walked(&walk);
                let first = *made.first().ok_or("the edges have no length to sew")?;
                let mut out = Outcome { created: Some(("seam", first)), ..Outcome::default() };
                out.notes.push(format!("{} seams, one per span between paired notches: {}..={}", made.len(), first, first + made.len() - 1));
                Ok(out)
            }
            Edit::AdjustWalkSpan(e) => {
                let walk = e.walk.walk(pattern)?;
                let span = walk.spans.get(e.span).ok_or_else(|| format!("span {} doesn't exist (the walk has {})", e.span, walk.spans.len()))?;
                let (side, other) = match e.side {
                    Side::A => (0, span.length_b),
                    Side::B => (1, span.length_a),
                };
                let target = e.length.as_ref().map(|l| l.mm(u)).transpose()?.unwrap_or(other);
                let piece = if side == 0 { walk.a.piece } else { walk.b.piece };
                pattern.adjust_walk_span(&walk, e.span, side, target)?;
                Ok(Outcome::piece(piece))
            }
            Edit::SetSeamEase(e) => {
                check_seam(pattern, e.seam)?;
                pattern.seams[e.seam].ease = e.ease;
                Ok(Outcome::default())
            }
            Edit::DuplicateLinked(e) => {
                let i = e.piece.resolve(pattern)?;
                let copy = pattern.duplicate_linked(i, e.mirrored, e.own_allowance);
                Ok(Outcome { created: Some(("piece", copy)), ..Outcome::piece(copy) })
            }
            Edit::LinkPieces(e) => {
                let (a, b) = (e.a.resolve(pattern)?, e.b.resolve(pattern)?);
                pattern.link_pieces(a, b, e.own_allowance, 0.05)?;
                Ok(Outcome { touched: vec![a, b], ..Outcome::default() })
            }
            Edit::UnlinkPiece(e) => {
                let i = e.piece.resolve(pattern)?;
                if !pattern.is_linked(i) {
                    return Err(format!("{:?} isn't linked to anything", pattern.pieces[i].name));
                }
                pattern.unlink(i);
                Ok(Outcome::piece(i))
            }
            Edit::InsetToSewLine(e) => {
                let i = e.piece.resolve(pattern)?;
                let corners = match e.corners {
                    InsetCornersSpec::Keep => InsetCorners::Keep,
                    InsetCornersSpec::Auto => InsetCorners::Auto,
                    InsetCornersSpec::Bevel => InsetCorners::Bevel,
                };
                let r = pattern.inset_to_sew_line(i, allowance_mm(&e.allowance, u)?, corners)?;
                let mut out = Outcome::piece(i);
                out.notes.push(format!(
                    "the cut line follows the drawn outline within {:.2} mm along the edges; {} points added on curves, {} corners kept sharp",
                    r.max_deviation, r.added_points, r.sharp_corners
                ));
                Ok(out)
            }
            Edit::SetCutCorner(e) => {
                let i = e.piece.resolve(pattern)?;
                let p = &mut pattern.pieces[i];
                let n = p.points.len();
                p.points.get_mut(e.point).ok_or_else(|| format!("point {} doesn't exist ({n} points)", e.point))?.corner = e.corner.into();
                Ok(Outcome::piece(i))
            }
            Edit::GuideFromEdge(e) => {
                let edge = span(pattern, &e.edge)?;
                if edge.line.is_some() {
                    return Err("a guide lies along a piece's outline, not an internal line".into());
                }
                let reach = e.reach.as_ref().map(|r| r.mm(u)).transpose()?.unwrap_or(50.0);
                let g = pattern.guide_from_edge(e.name.clone(), edge.piece, edge.start, edge.end, reach)?;
                let guide = &pattern.guides[g];
                let mut out = Outcome { created: Some(("guide", g)), ..Outcome::piece(edge.piece) };
                out.notes.push(format!("guide {g} took {} holes and {} mark lines", guide.holes.len(), guide.lines.len()));
                Ok(out)
            }
            Edit::PlaceGuide(e) => {
                let edge = span(pattern, &e.edge)?;
                if edge.line.is_some() {
                    return Err("a guide lies along a piece's outline, not an internal line".into());
                }
                check_guide(pattern, e.guide)?;
                pattern.place_guide(e.guide, edge.piece, edge.start, edge.end)?;
                Ok(Outcome::piece(edge.piece))
            }
            Edit::SetGuideMarks(e) => {
                check_guide(pattern, e.guide)?;
                if let Some(holes) = &e.holes {
                    pattern.guides[e.guide].holes = holes.iter().map(|h| h.mm(u)).collect::<Result<_, _>>()?;
                }
                if let Some(lines) = &e.lines {
                    let lines: Vec<Vec<Vec2>> = lines.iter().map(|l| l.iter().map(|p| p.mm(u)).collect::<Result<_, _>>()).collect::<Result<_, _>>()?;
                    if lines.iter().any(|l| l.len() < 2) {
                        return Err("a mark line needs at least 2 points".into());
                    }
                    pattern.guides[e.guide].lines = lines;
                }
                pattern.apply_guides();
                Ok(Outcome { touched: guide_pieces(pattern, e.guide), ..Outcome::default() })
            }
            Edit::RemoveGuide(e) => {
                check_guide(pattern, e.guide)?;
                let touched = guide_pieces(pattern, e.guide);
                match e.placement {
                    Some(k) if k < pattern.guides[e.guide].placements.len() => pattern.remove_guide_placement(e.guide, k, e.keep_marks),
                    Some(k) => return Err(format!("guide {} has no placement {k}", e.guide)),
                    None => pattern.remove_guide(e.guide, e.keep_marks),
                }
                Ok(Outcome { touched, ..Outcome::default() })
            }
        }
    }
}

/// Apply `edits` in order; stops at the first failure (the caller discards
/// the partly edited pattern).
pub fn apply_all(edits: &[Edit], pattern: &mut Pattern, env: &EditEnv) -> Result<Outcome, String> {
    let mut out = Outcome::default();
    for (n, edit) in edits.iter().enumerate() {
        // Lines added by earlier edits get ids, so seams can be sewn to them.
        pattern.assign_piece_ids();
        let before = pattern.clone();
        let mut step = edit.apply(pattern, env).map_err(|e| {
            if edits.len() > 1 { format!("edit {n} failed, nothing was changed: {e}") } else { e }
        })?;
        // Repeat the edit on linked symmetric pieces and halves.
        if pattern.mirror_changes(&before, None) || pattern.symmetries != before.symmetries {
            let linked = pattern.symmetries.iter().filter(|s| step.touched.iter().any(|&i| s.touches(i)));
            let linked: Vec<usize> = linked.flat_map(|s| [s.a, s.b]).collect();
            step.merge(Outcome { touched: linked, ..Outcome::default() });
        }
        pattern.sync_guides(&before);
        pattern.follow_anchors(&before);
        // Removing pieces invalidates earlier touched indices.
        out.touched.retain(|&i| i < pattern.pieces.len());
        out.merge(step);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(units: Units) -> EditEnv {
        EditEnv { units, length_moves_start: false }
    }

    fn json<T: serde::de::DeserializeOwned>(v: serde_json::Value) -> T {
        serde_json::from_value(v).unwrap()
    }

    fn square_pattern() -> Pattern {
        let mut p = Pattern::default();
        let e: Edit = json(serde_json::json!({
            "op": "add_piece", "name": "sq",
            "points": [{"x": 0, "y": 0}, {"x": 100, "y": 0}, {"x": 100, "y": 100}, {"x": 0, "y": 100}]
        }));
        e.apply(&mut p, &env(Units::Millimeters)).unwrap();
        p
    }

    #[test]
    fn lengths_use_current_units_unless_named() {
        let mm = Units::Millimeters;
        let inch = Units::Inches;
        assert_eq!(Length::Number(2.0).mm(inch), Ok(50.8));
        assert_eq!(Length::Text("90mm".into()).mm(inch), Ok(90.0));
        assert_eq!(Length::Text("9 cm".into()).mm(inch), Ok(90.0));
        assert_eq!(Length::Text("3 1/2 in".into()).mm(mm), Ok(3.5 * 25.4));
        assert_eq!(Length::Text("5/8\"".into()).mm(mm), Ok(0.625 * 25.4));
        assert_eq!(Length::Text("-1 1/2".into()).mm(inch), Ok(-1.5 * 25.4));
        assert_eq!(Length::Text("12".into()).mm(mm), Ok(12.0));
        assert!(Length::Text("wide".into()).mm(mm).is_err());
    }

    #[test]
    fn internal_lines_and_drill_holes() {
        let mut p = square_pattern();
        let e = env(Units::Millimeters);
        let edits: Vec<Edit> = json(serde_json::json!([
            {"op": "add_internal_line", "piece": "sq", "kind": "stitch",
             "points": [{"x": 40, "y": 0}, {"x": 50, "y": 60}, {"x": 60, "y": 0}]},
            {"op": "add_internal_line", "piece": 0, "fold_angle": 120,
             "points": [{"x": 80, "y": 0}, {"x": 80, "y": 100}]},
            {"op": "add_drill_hole", "piece": 0, "at": {"x": 50, "y": 55}},
            {"op": "set_internal_line", "piece": 0, "line": 0, "kind": "fold"},
        ]));
        let out = apply_all(&edits, &mut p, &e).unwrap();
        assert_eq!(out.touched, [0]);
        let piece = &p.pieces[0];
        assert_eq!(piece.internals.len(), 2);
        assert_eq!(piece.internals[0].kind, LineKind::DEFAULT_FOLD);
        assert_eq!(piece.internals[1].kind, LineKind::Fold { angle: 120.0 });
        // Both ends of the vertical fold sit on the outline.
        assert!(piece.internals[1].anchors.iter().all(Option::is_some));
        assert_eq!(piece.drill_holes, [Vec2::new(50.0, 55.0)]);

        for bad in [
            serde_json::json!({"op": "add_internal_line", "piece": 0, "points": [{"x": 1, "y": 1}]}),
            serde_json::json!({"op": "add_internal_line", "piece": 0, "closed": true,
                               "points": [{"x": 1, "y": 1}, {"x": 2, "y": 2}]}),
            serde_json::json!({"op": "add_internal_line", "piece": 0, "fold_angle": 400,
                               "points": [{"x": 1, "y": 1}, {"x": 2, "y": 2}]}),
            serde_json::json!({"op": "set_internal_line", "piece": 0, "line": 5}),
            serde_json::json!({"op": "remove_drill_hole", "piece": 0, "hole": 3}),
        ] {
            assert!(json::<Edit>(bad).apply(&mut p, &e).is_err());
        }
        let rm: Edit = json(serde_json::json!({"op": "remove_internal_line", "piece": 0, "line": 0}));
        rm.apply(&mut p, &e).unwrap();
        assert_eq!(p.pieces[0].internals.len(), 1);
    }

    #[test]
    fn notches_and_grain() {
        let mut p = square_pattern();
        let e = env(Units::Inches);
        let setup: Vec<Edit> = json(serde_json::json!([
            {"op": "add_piece", "name": "Back",
             "points": [{"x": "200mm", "y": 0}, {"x": "300mm", "y": 0}, {"x": "300mm", "y": "100mm"}, {"x": "200mm", "y": "100mm"}]},
            {"op": "add_seam", "a": {"piece": "sq", "segment": 1}, "b": {"piece": "Back", "segment": 3, "reverse": true}},
        ]));
        apply_all(&setup, &mut p, &e).unwrap();

        // 30 mm up sq's right side; its match is 30 mm up Back's left side.
        let add: Edit = json(serde_json::json!({"op": "add_notch", "piece": "sq", "segment": 1, "distance": "30mm"}));
        let out = add.apply(&mut p, &e).unwrap();
        assert_eq!(out.created, Some(("notch", 0)));
        assert_eq!(out.touched, [0, 1]);
        assert_eq!(out.notes, ["matching notch 0 added on Back"]);
        let at = |p: &Pattern, pi: usize| p.pieces[pi].eval_pos(p.pieces[pi].notches[0].at);
        assert!((at(&p, 0) - Vec2::new(100.0, 30.0)).length() < 1e-6);
        assert!((at(&p, 1) - Vec2::new(200.0, 30.0)).length() < 1e-6);
        // Distance is in display units: 1 in along the bottom, off the seam.
        let add: Edit = json(serde_json::json!({"op": "add_notch", "piece": 0, "segment": 0, "distance": 1}));
        let out = add.apply(&mut p, &e).unwrap();
        assert_eq!((out.created, out.notes.len()), (Some(("notch", 1)), 0));
        assert!((p.pieces[0].notch_distance(1) - 25.4).abs() < 1e-6);

        let f = crate::report::Fmt { units: Units::Millimeters };
        let detail = crate::report::piece_detail(f, &p, 0);
        assert_eq!(detail["notches"][0]["matched_on"], serde_json::json!(["Back"]));
        assert_eq!(detail["notches"][0]["distance"], 30.0);
        assert_eq!(detail["grain"]["own"], false);

        for bad in [
            serde_json::json!({"op": "add_notch", "piece": 0, "segment": 9, "distance": 1}),
            serde_json::json!({"op": "remove_notch", "piece": 0, "notch": 5}),
        ] {
            assert!(json::<Edit>(bad).apply(&mut p, &e).is_err());
        }
        // Removing either of a matched pair removes both; the notch off the seam stays.
        let rm: Edit = json(serde_json::json!({"op": "remove_notch", "piece": 1, "notch": 0}));
        let out = rm.apply(&mut p, &e).unwrap();
        assert_eq!(out.touched, [1, 0]);
        assert!(p.pieces[1].notches.is_empty());
        assert_eq!(p.pieces[0].notches.len(), 1);
        // A notch on the seam without its match is reported.
        let lone = p.pieces[0].pos_on_segment(1, 30.0);
        p.pieces[0].notches.push(clothes3d_core::model::Notch { at: lone });
        let unmatched = crate::report::overview(f, &p, 1.0)["unmatched_notches"].clone();
        assert_eq!(unmatched.as_array().map(Vec::len), Some(1));
        assert_eq!(crate::report::piece_detail(f, &p, 0)["notches"][1]["missing_on"], serde_json::json!(["Back"]));

        let grain: Edit = json(serde_json::json!({"op": "set_grain", "piece": "sq", "angle": 45}));
        grain.apply(&mut p, &e).unwrap();
        let g = p.pieces[0].grain.expect("own grain line");
        assert!((g.angle() - 45.0).abs() < 1e-9);
        let detail = crate::report::piece_detail(f, &p, 0);
        assert_eq!((detail["grain"]["angle"].as_f64(), detail["grain"]["own"].as_bool()), (Some(45.0), Some(true)));
    }

    #[test]
    fn seams_sew_to_internal_lines() {
        let mut p = square_pattern();
        let e = env(Units::Millimeters);
        let edits: Vec<Edit> = json(serde_json::json!([
            {"op": "add_piece", "name": "pocket",
             "points": [{"x": 200, "y": 0}, {"x": 260, "y": 0}, {"x": 260, "y": 50}, {"x": 200, "y": 50}]},
            {"op": "add_internal_line", "piece": "sq", "kind": "stitch",
             "points": [{"x": 20, "y": 70}, {"x": 80, "y": 70}]},
            {"op": "add_seam", "a": {"piece": "pocket", "segment": 2, "reverse": true},
             "b": {"piece": "sq", "line": 0, "segment": 0}},
        ]));
        apply_all(&edits, &mut p, &e).unwrap();
        let seam = p.seams[0];
        assert_eq!(seam.b.line, Some(p.pieces[0].internals[0].id));
        assert!((seam.b.length(&p.pieces) - 60.0).abs() < 1e-9);
        let f = crate::report::Fmt { units: Units::Millimeters };
        assert_eq!(crate::report::seam(f, &p, 0, 1.0)["b"]["line"], 0);
        // Lines that don't exist, or positions off the line, are errors.
        for bad in [
            serde_json::json!({"op": "add_seam", "a": {"piece": 1, "segment": 0}, "b": {"piece": 0, "line": 3, "segment": 0}}),
            serde_json::json!({"op": "add_seam", "a": {"piece": 1, "segment": 0}, "b": {"piece": 0, "line": 0, "segment": 1}}),
        ] {
            assert!(json::<Edit>(bad).apply(&mut p, &e).is_err());
        }
    }

    #[test]
    fn darts_cuts_and_spreads() {
        let mut p = square_pattern();
        let e = env(Units::Millimeters);
        let edits: Vec<Edit> = json(serde_json::json!([
            {"op": "add_internal_line", "piece": "sq", "kind": "lengthen_shorten",
             "points": [{"x": 0, "y": 30}, {"x": 100, "y": 30}]},
            {"op": "lengthen_piece", "piece": "sq", "line": 0, "amount": "2cm"},
            {"op": "add_dart", "piece": "sq", "at": {"segment": 2, "t": 0.5}, "tip": {"x": 50, "y": 60}, "width": 16},
        ]));
        let out = apply_all(&edits, &mut p, &e).unwrap();
        assert_eq!(out.created, Some(("seam", 0)));
        let (lo, hi) = p.pieces[0].bounds().unwrap();
        assert!((hi.y - lo.y - 120.0).abs() < 1e-9, "{lo:?} {hi:?}");
        assert_eq!(p.pieces[0].internals.len(), 3);
        let cut: Vec<Edit> = json(serde_json::json!([
            {"op": "cut_piece", "piece": "sq", "line": 0, "sew": true},
        ]));
        let out = apply_all(&cut, &mut p, &e).unwrap();
        assert_eq!((out.created, p.pieces.len(), p.seams.len()), (Some(("piece", 1)), 2, 2));
        // The dart went with the top, now the new piece.
        assert_eq!(p.pieces[1].internals.len(), 2);
        assert!(p.seams[0].a.piece == 1 && p.seams[0].b.piece == 1);
        for bad in [
            serde_json::json!({"op": "slash_spread", "piece": 1, "line": 0, "hinge": 2, "amount": 10}),
            serde_json::json!({"op": "lengthen_piece", "piece": 1, "line": 0, "amount": 10}),
            serde_json::json!({"op": "add_dart", "piece": 0, "at": {"point": 0}, "tip": {"x": 500, "y": 0}, "width": 10}),
        ] {
            assert!(json::<Edit>(bad).apply(&mut p, &e).is_err());
        }
    }

    #[test]
    fn pieces_resolve_by_name_or_index() {
        let p = square_pattern();
        assert_eq!(PieceRef::Name("sq".into()).resolve(&p), Ok(0));
        assert!(PieceRef::Index(1).resolve(&p).is_err());
        assert!(PieceRef::Name("nope".into()).resolve(&p).is_err());
    }

    #[test]
    fn out_of_range_indices_are_errors_not_panics() {
        let mut p = square_pattern();
        let e = env(Units::Millimeters);
        for v in [
            serde_json::json!({"op": "move_point", "piece": 0, "point": 9, "to": {"x": 1, "y": 1}}),
            serde_json::json!({"op": "insert_point", "piece": 0, "segment": 4}),
            serde_json::json!({"op": "set_segment_length", "piece": 0, "segment": 7, "length": 5}),
            serde_json::json!({"op": "remove_seam", "seam": 0}),
            serde_json::json!({"op": "add_seam", "a": {"piece": 0, "segment": 0}, "b": {"piece": 0, "segment": 9}}),
        ] {
            assert!(json::<Edit>(v).apply(&mut p, &e).is_err());
        }
    }

    #[test]
    fn segment_length_in_inches() {
        let mut p = square_pattern();
        let e: Edit = json(serde_json::json!({"op": "set_segment_length", "piece": "sq", "segment": 0, "length": 5}));
        e.apply(&mut p, &env(Units::Inches)).unwrap();
        assert!((p.pieces[0].segment_length(0) - 127.0).abs() < 1e-9);
    }

    #[test]
    fn seam_from_segments_and_points() {
        let mut p = square_pattern();
        let e: Edit = json(serde_json::json!({"op": "add_seam",
            "a": {"piece": 0, "segment": 0},
            "b": {"piece": 0, "start": {"point": 3}, "end": {"point": 2}}}));
        let out = e.apply(&mut p, &env(Units::Millimeters)).unwrap();
        assert_eq!(out.created, Some(("seam", 0)));
        let [a, b] = p.seams[0].spans().map(|s| s.length(&p.pieces));
        assert!((a - 100.0).abs() < 1e-6 && (b - 100.0).abs() < 1e-6);
    }

    #[test]
    fn pieces_take_a_fabric_preset() {
        let mut p = square_pattern();
        let edits: Vec<Edit> = json(serde_json::json!([{"op": "set_piece_fabric", "piece": 0, "preset": "denim"}]));
        apply_all(&edits, &mut p, &env(Units::Millimeters)).unwrap();
        assert_eq!(p.fabric_of(0).map(|f| f.name.as_str()), Some("Denim"));
        let bad: Vec<Edit> = json(serde_json::json!([{"op": "set_piece_fabric", "piece": 0, "preset": "tweed"}]));
        let err = apply_all(&bad, &mut p, &env(Units::Millimeters)).unwrap_err();
        assert!(err.contains("silk-charmeuse"), "{err}");
        let back: Vec<Edit> = json(serde_json::json!([{"op": "set_piece_fabric", "piece": 0, "preset": null}]));
        apply_all(&back, &mut p, &env(Units::Millimeters)).unwrap();
        assert!(p.fabric_of(0).is_none() && p.fabrics.is_empty());
    }

    #[test]
    fn batch_failure_reports_step() {
        let mut p = square_pattern();
        let edits: Vec<Edit> = json(serde_json::json!([
            {"op": "rename_piece", "piece": 0, "name": "Front"},
            {"op": "remove_point", "piece": 0, "point": 42},
        ]));
        let err = apply_all(&edits, &mut p, &env(Units::Millimeters)).unwrap_err();
        assert!(err.starts_with("edit 1 failed"), "{err}");
    }

    #[test]
    fn edits_to_symmetric_halves_are_mirrored() {
        let mut p = square_pattern();
        let edits: Vec<Edit> = json(serde_json::json!([
            {"op": "unfold_piece", "piece": 0, "segments": [1], "symmetric": true},
            // Unfolded, point i mirrors point (n - i) % n; point 2 is (0, 0) and point 1 (0, 100).
            {"op": "move_point", "piece": 0, "point": 2, "by": {"x": 0, "y": 20}},
            {"op": "transform_piece", "piece": 0, "translate": {"x": 50, "y": 0}},
            {"op": "move_point", "piece": 0, "point": 1, "by": {"x": 0, "y": -10}},
        ]));
        let out = apply_all(&edits, &mut p, &env(Units::Millimeters)).unwrap();
        assert_eq!(out.touched, [0]);
        let pts: Vec<Vec2> = p.pieces[0].points.iter().map(|q| q.pos).collect();
        let n = pts.len();
        for (i, q) in pts.iter().enumerate() {
            let m = pts[(n - i) % n];
            // Mirror line moved with the piece to x = 150.
            assert!((q.x + m.x - 300.0).abs() < 1e-9 && (q.y - m.y).abs() < 1e-9, "{i}: {q:?} vs {m:?}");
        }
        assert_eq!(pts.iter().filter(|q| q.y == 20.0 || q.y == 90.0).count(), 4);
    }

    #[test]
    fn bag_drafting_and_placement_edits_work_together() {
        let mut p = Pattern::default();
        let edits: Vec<Edit> = json(serde_json::json!([
            {"op": "set_drape_form", "form": "none"},
            {"op": "add_rectangle", "name": "Front", "origin": {"x": 0, "y": 0}, "width": 300, "height": 340, "seam_allowance": 10, "fabric": "canvas", "quantity": 2},
            {"op": "box_corner", "piece": "Front", "point": 0, "width": 40, "sew": true},
            {"op": "add_ellipse", "name": "Base", "center": {"x": 400, "y": 100}, "rx": 90, "ry": 60, "fabric": "veg-tan-leather"},
            {"op": "add_offset_line", "piece": "Base", "offset": 8, "kind": "stitch"},
            {"op": "place_piece", "piece": "Base", "position": {"x": 0, "y": 5, "z": 0}, "rotation": [90, 0, 0]},
            {"op": "set_piece_pins", "piece": "Front", "pins": [{"segment": 3, "t": 0.5}]},
            {"op": "set_piece_props", "piece": "Front", "particle_distance": 12, "quantity": 2}
        ]));
        apply_all(&edits, &mut p, &env(Units::Millimeters)).unwrap();
        assert_eq!(p.form, DrapeForm::None);
        assert_eq!(p.pieces.len(), 2);
        assert_eq!(p.pieces[0].quantity, 2);
        assert_eq!(p.pieces[0].particle_distance, Some(12.0));
        assert_eq!(p.pieces[0].pins.len(), 1);
        assert_eq!(p.seams.len(), 1);
        assert_eq!(p.pieces[1].placement, Some(Placement3d::new([0.0, 5.0, 0.0], [90.0, 0.0, 0.0])));
        assert_eq!(p.pieces[1].internals.len(), 1);
        assert_eq!(p.fabric_of(1).map(|f| f.preset.as_deref()), Some(Some("veg-tan-leather")));
        for bad in [
            serde_json::json!({"op": "add_rectangle", "name": "Bad", "origin": {"x": 0, "y": 0}, "width": 50, "height": 50, "quantity": 0}),
            serde_json::json!({"op": "add_ellipse", "name": "Bad", "center": {"x": 0, "y": 0}, "rx": 20, "quantity": 0}),
            serde_json::json!({"op": "set_piece_props", "piece": "Front", "quantity": 0}),
        ] {
            assert_eq!(json::<Edit>(bad).apply(&mut p, &env(Units::Millimeters)).unwrap_err(), "quantity must be at least 1");
        }
    }

    #[test]
    fn walk_link_inset_and_guides() {
        let mut p = square_pattern();
        let e = env(Units::Millimeters);
        // Back: 110 tall; notches 30 up each right/left side, so span 0
        // matches and span 1 is 10 mm off.
        let setup: Vec<Edit> = json(serde_json::json!([
            {"op": "add_piece", "name": "Back",
             "points": [{"x": 200, "y": 0}, {"x": 300, "y": 0}, {"x": 300, "y": 110}, {"x": 200, "y": 110}]},
            {"op": "add_notch", "piece": "sq", "segment": 1, "distance": 30},
            {"op": "add_notch", "piece": "Back", "segment": 3, "distance": 80},
        ]));
        apply_all(&setup, &mut p, &e).unwrap();
        let walk: WalkEdges = json(serde_json::json!({"a": {"piece": "sq", "segment": 1}, "b": {"piece": "Back", "segment": 3, "reverse": true}}));
        let w = walk.walk(&p).unwrap();
        assert_eq!(w.spans.len(), 2);
        assert!(w.spans[0].delta.abs() < 1e-6 && (w.spans[1].delta + 10.0).abs() < 1e-6, "{:?}", w.spans);

        let sew: Edit = json(serde_json::json!({"op": "sew_walked", "a": {"piece": "sq", "segment": 1},
            "b": {"piece": "Back", "segment": 3, "reverse": true}, "ease_spans": [1]}));
        apply_all(&[sew], &mut p, &e).unwrap();
        assert_eq!(p.seams.len(), 2);
        assert!(!p.seams[0].ease && p.seams[1].ease);

        let fix: Edit = json(serde_json::json!({"op": "adjust_walk_span", "a": {"piece": "sq", "segment": 1},
            "b": {"piece": "Back", "segment": 3, "reverse": true}, "span": 1}));
        apply_all(&[fix], &mut p, &e).unwrap();
        // The notch became a point (2) on sq's right side, now points 1 to 3.
        let walk: WalkEdges = json(serde_json::json!({"a": {"piece": "sq", "start": {"point": 1}, "end": {"point": 3}, "way": "forward"},
            "b": {"piece": "Back", "segment": 3, "reverse": true}}));
        let w = walk.walk(&p).unwrap();
        assert!(w.spans.iter().all(|s| s.delta.abs() < 1e-3), "{:?}", w.spans);

        // A linked, mirrored lining with its own allowance; an inset; corners.
        let edits: Vec<Edit> = json(serde_json::json!([
            {"op": "duplicate_linked", "piece": "Back", "mirrored": true},
            {"op": "set_seam_allowance", "piece": "Back", "width": 10},
            {"op": "inset_to_sew_line", "piece": "sq", "allowance": 5},
            {"op": "set_cut_corner", "piece": "sq", "point": 0, "corner": "bevel"},
        ]));
        apply_all(&edits, &mut p, &e).unwrap();
        assert_eq!(p.symmetries.len(), 1);
        assert_eq!(p.pieces[2].seam_allowance, 0.0, "the lining keeps its own allowance");
        assert_eq!(p.pieces[0].seam_allowance, 5.0);
        assert_eq!(p.pieces[0].points[0].corner, CutCorner::Bevel);

        // Mark guide: a hole 20 along, 10 in, on sq's bottom; placed on Back's bottom.
        let edits: Vec<Edit> = json(serde_json::json!([
            {"op": "add_drill_hole", "piece": "sq", "at": {"x": 25, "y": 15}},
            {"op": "guide_from_edge", "name": "Snaps", "edge": {"piece": "sq", "segment": 0}, "reach": 20},
            {"op": "place_guide", "guide": 0, "edge": {"piece": "Back", "segment": 0}},
            {"op": "set_guide_marks", "guide": 0, "holes": [{"x": 30, "y": 10}]},
        ]));
        apply_all(&edits, &mut p, &e).unwrap();
        assert_eq!(p.guides[0].placements.len(), 2);
        assert!(p.pieces[1].drill_holes.iter().any(|h| (*h - Vec2::new(230.0, 10.0)).length() < 1e-6), "{:?}", p.pieces[1].drill_holes);
        let report = crate::report::overview(crate::report::Fmt { units: Units::Millimeters }, &p, 1.0);
        assert_eq!(report["guides"][0]["placements"][1]["piece"], 1);
        assert_eq!(report["seams"][1]["ease"], true);
    }
}
