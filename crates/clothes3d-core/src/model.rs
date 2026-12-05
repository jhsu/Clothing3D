//! Pattern data model.
//!
//! Units are millimetres, Y up (CAD convention, matches DXF). The structure
//! intentionally mirrors what DXF-AAMA/ASTM expects so import/export can be
//! added later:
//! - a `Piece` boundary is a closed polyline (AAMA layer 1)
//! - each boundary point is either a turn point (layer 2) or a curve point
//!   (layer 3); curve points are smoothly interpolated by readers
//! - internal lines (layer 8), notches (layer 4), the grain line (layer 7)
//!   and drill holes (layer 13) are stored on their `Piece`.
//!
//! Curved segments are cubic Béziers. A point's optional handles set the
//! control points explicitly; where a handle is absent, curve points get an
//! automatic smooth tangent (Catmull-Rom style) and turn points none. DXF-AAMA
//! has no Béziers, so export will sample them into curve points.

use serde::{Deserialize, Serialize};

use crate::curves::CurveEdit;
use crate::sewing::{OutlinePos, SPAN_SAMPLES, Seam};
use crate::symmetry::Symmetry;

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Vec2 {
    pub x: f64,
    pub y: f64,
}

impl Vec2 {
    pub const fn new(x: f64, y: f64) -> Self {
        Self { x, y }
    }
    pub fn length(self) -> f64 {
        self.x.hypot(self.y)
    }
    pub fn dot(self, o: Self) -> f64 {
        self.x * o.x + self.y * o.y
    }
    pub fn lerp(self, o: Self, t: f64) -> Self {
        self + (o - self) * t
    }
}

impl std::ops::Add for Vec2 {
    type Output = Self;
    fn add(self, o: Self) -> Self {
        Self::new(self.x + o.x, self.y + o.y)
    }
}
impl std::ops::Sub for Vec2 {
    type Output = Self;
    fn sub(self, o: Self) -> Self {
        Self::new(self.x - o.x, self.y - o.y)
    }
}
impl std::ops::Mul<f64> for Vec2 {
    type Output = Self;
    fn mul(self, s: f64) -> Self {
        Self::new(self.x * s, self.y * s)
    }
}

/// A distance-preserving map `p ↦ m·p + t`: a rotation or a reflection, plus
/// a translation. `x` and `y` are the columns of `m`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Isometry {
    pub x: Vec2,
    pub y: Vec2,
    pub t: Vec2,
}

impl Default for Isometry {
    fn default() -> Self {
        Self::IDENTITY
    }
}

impl Isometry {
    pub const IDENTITY: Self = Self { x: Vec2::new(1.0, 0.0), y: Vec2::new(0.0, 1.0), t: Vec2::new(0.0, 0.0) };

    pub fn translation(d: Vec2) -> Self {
        Self { t: d, ..Self::IDENTITY }
    }

    /// Counter-clockwise rotation by `degrees` about `c`.
    pub fn rotation(c: Vec2, degrees: f64) -> Self {
        let (sin, cos) = degrees.to_radians().sin_cos();
        Self { x: Vec2::new(cos, sin), y: Vec2::new(-sin, cos), t: Vec2::default() }.fixing(c)
    }

    /// Reflection across the line through `a` and `b`.
    pub fn mirror(a: Vec2, b: Vec2) -> Self {
        let d = b - a;
        let len2 = d.dot(d);
        if len2 == 0.0 {
            return Self::IDENTITY;
        }
        // Columns of the reflection matrix: (cos 2θ, sin 2θ) and (sin 2θ, -cos 2θ).
        let (cos, sin) = ((d.x * d.x - d.y * d.y) / len2, 2.0 * d.x * d.y / len2);
        Self { x: Vec2::new(cos, sin), y: Vec2::new(sin, -cos), t: Vec2::default() }.fixing(a)
    }

    /// The same linear part, translated so that `c` maps to itself.
    fn fixing(self, c: Vec2) -> Self {
        Self { t: c - self.linear(c), ..self }
    }

    /// Apply to an offset (such as a Bézier handle): rotation/reflection only.
    pub fn linear(&self, v: Vec2) -> Vec2 {
        self.x * v.x + self.y * v.y
    }

    pub fn apply(&self, p: Vec2) -> Vec2 {
        self.linear(p) + self.t
    }

    /// This map followed by `next`.
    pub fn then(&self, next: &Self) -> Self {
        Self { x: next.linear(self.x), y: next.linear(self.y), t: next.apply(self.t) }
    }

    pub fn inverse(&self) -> Self {
        // The linear part is orthogonal, so its inverse is its transpose.
        let m = Self { x: Vec2::new(self.x.x, self.y.x), y: Vec2::new(self.x.y, self.y.y), t: Vec2::default() };
        Self { t: m.linear(self.t) * -1.0, ..m }
    }

    /// The mirror line `(point, unit direction)` of a reflection, ignoring
    /// any slide along it; `None` for rotations and translations.
    pub fn mirror_line(&self) -> Option<(Vec2, Vec2)> {
        if self.x.x * self.y.y - self.y.x * self.x.y >= 0.0 {
            return None;
        }
        let angle = self.x.y.atan2(self.x.x) / 2.0;
        let dir = Vec2::new(angle.cos(), angle.sin());
        let slide = self.t.dot(dir);
        Some(((self.t - dir * slide) * 0.5, dir))
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum PointKind {
    /// Sharp corner (AAMA "turn point").
    #[default]
    Turn,
    /// Smooth point the outline curves through (AAMA "curve point").
    Curve,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Point {
    pub pos: Vec2,
    pub kind: PointKind,
    /// Incoming Bézier handle, as an offset from `pos`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handle_in: Option<Vec2>,
    /// Outgoing Bézier handle, as an offset from `pos`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handle_out: Option<Vec2>,
    /// Seam allowance (mm) of the segment starting at this point, overriding
    /// the piece's default. `Some(0.0)` means no allowance on that segment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allowance: Option<f64>,
    /// How the cut line turns the corner at this point (see
    /// [`CutCorner`]); only matters at corners of closed pieces.
    #[serde(default, skip_serializing_if = "CutCorner::is_auto")]
    pub corner: CutCorner,
}

/// How the seam allowance (cut line) turns a convex corner of the sew line.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CutCorner {
    /// Extend both allowance edges to a point, cutting it straight across
    /// when that point would be a long spike (very acute corners).
    #[default]
    Auto,
    /// Always extend to a point, however sharp: a visor tip or strap point
    /// keeps its shape on the cut line.
    Sharp,
    /// Always cut straight across the corner, trimming bulk.
    Bevel,
}

impl CutCorner {
    pub const ALL: [CutCorner; 3] = [CutCorner::Auto, CutCorner::Sharp, CutCorner::Bevel];

    pub fn is_auto(&self) -> bool {
        *self == CutCorner::Auto
    }

    pub fn label(self) -> &'static str {
        match self {
            CutCorner::Auto => "Auto",
            CutCorner::Sharp => "Sharp",
            CutCorner::Bevel => "Bevel",
        }
    }
}

impl Point {
    pub fn turn(pos: Vec2) -> Self {
        Self { pos, ..Self::default() }
    }

    pub fn has_handles(&self) -> bool {
        self.handle_in.is_some() || self.handle_out.is_some()
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Piece {
    /// Identity that survives edits and reordering, unique in its pattern;
    /// 0 until [`Pattern::assign_piece_ids`] gives it one.
    #[serde(default, skip_serializing_if = "is_zero_id")]
    pub id: u64,
    pub name: String,
    pub points: Vec<Point>,
    pub closed: bool,
    /// Default seam allowance (mm) for segments without their own.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub seam_allowance: f64,
    /// Where the piece starts out around the body for draping; `None`
    /// places it automatically.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arrangement: Option<Arrangement>,
    /// Free 3D starting pose for draping (bags, off-body parts), taking
    /// precedence over `arrangement` when set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placement: Option<Placement3d>,
    /// Lines drawn inside the piece, in the same coordinates as `points`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub internals: Vec<InternalLine>,
    /// Drill holes: dots marking points inside the piece, such as a dart's
    /// tip or a pocket's corners (AAMA layer 13).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub drill_holes: Vec<Vec2>,
    /// Notches: marks on the outline where pieces line up when sewn (AAMA
    /// layer 4). They sit on the outline as positions, so they follow it
    /// when points are added, removed or moved (see [`crate::notch`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notches: Vec<Notch>,
    /// Outline positions pinned in place during 3D draping (e.g. hanging a
    /// bag by its strap tops or tacking a base to the table).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pins: Vec<OutlinePos>,
    /// The grain line: the direction the warp runs in the cloth (AAMA layer
    /// 7). `None` until set or until the piece is turned: it then reads as
    /// [`Piece::default_grain`], straight up the table.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grain: Option<GrainLine>,
    /// Id of the fabric in [`Pattern::fabrics`] the piece is cut from;
    /// `None` (or an id no fabric has) drapes with the default fabric.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fabric: Option<u64>,
    /// Optional per-piece simulation mesh edge length (mm), overriding the
    /// global particle distance (useful for narrow straps or bindings).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub particle_distance: Option<f64>,
    /// Number of copies to cut for this piece (default 1, written to DXF).
    #[serde(default = "default_quantity", skip_serializing_if = "is_one_u32")]
    pub quantity: u32,
}

/// A notch on a piece's outline.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Notch {
    pub at: OutlinePos,
}

/// A grain line, drawn from `start` to `end` in the piece's coordinates.
/// The warp runs along it; which way it points doesn't matter to the cloth.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct GrainLine {
    pub start: Vec2,
    pub end: Vec2,
}

impl GrainLine {
    /// Its direction in degrees counter-clockwise from the table's +Y (the
    /// convention of the drape's `PieceSetup::grain`), in (-90, 90].
    pub fn angle(&self) -> f64 {
        let d = self.end - self.start;
        let a = (-d.x).atan2(d.y).to_degrees();
        // A line has no head: fold the half-turn away.
        if a > 90.0 + 1e-9 {
            a - 180.0
        } else if a <= -90.0 + 1e-9 {
            a + 180.0
        } else {
            a
        }
    }

    pub fn length(&self) -> f64 {
        (self.end - self.start).length()
    }

    pub fn mapped(&self, iso: &Isometry) -> Self {
        Self { start: iso.apply(self.start), end: iso.apply(self.end) }
    }

    /// The line turned about its middle to `degrees` (as [`Self::angle`]),
    /// keeping its length.
    pub fn at_angle(&self, degrees: f64) -> Self {
        let mid = self.start.lerp(self.end, 0.5);
        let half = self.length() * 0.5;
        let (sin, cos) = degrees.to_radians().sin_cos();
        let d = Vec2::new(-sin, cos) * half;
        Self { start: mid - d, end: mid + d }
    }
}

/// A line drawn inside a piece: a marking such as a dart leg, a placement
/// or stitch line, a fold, or a lengthen/shorten line.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct InternalLine {
    /// Identity that survives edits and reordering, unique on its piece,
    /// for seams sewn to the line; 0 until [`Pattern::assign_piece_ids`]
    /// gives it one.
    #[serde(default, skip_serializing_if = "is_zero_line_id")]
    pub id: u32,
    pub points: Vec<Point>,
    /// Closed into a shape (e.g. a pocket outline or a cutout).
    #[serde(default, skip_serializing_if = "is_false")]
    pub closed: bool,
    #[serde(default)]
    pub kind: LineKind,
    /// Where the first and last points sit on the piece's outline, for an
    /// open line ending on it (see [`crate::internal`]).
    #[serde(default, skip_serializing_if = "no_anchors")]
    pub anchors: [Option<OutlinePos>; 2],
}

fn no_anchors(a: &[Option<OutlinePos>; 2]) -> bool {
    a.iter().all(Option::is_none)
}

/// What an internal line marks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "type")]
pub enum LineKind {
    /// A reference marking with no effect on the garment.
    #[default]
    Mark,
    /// A stitch or placement line: darts, topstitching, where a pocket or
    /// zipper goes.
    Stitch,
    /// A crease the fabric is pressed along. `angle` is the fold angle in
    /// degrees between the two sides: 180 is flat, below 180 folds towards
    /// the front, above towards the back.
    Fold { angle: f64 },
    /// Where to cut and spread or overlap the piece to adjust its length.
    LengthenShorten,
    /// A closed interior cutout / hole removed from the cloth (die-cut
    /// handle, recessed zipper window, strap pass-through slot).
    Cutout,
}

impl LineKind {
    pub const DEFAULT_FOLD: Self = Self::Fold { angle: 90.0 };

    pub fn label(self) -> &'static str {
        match self {
            Self::Mark => "Mark",
            Self::Stitch => "Stitch line",
            Self::Fold { .. } => "Fold line",
            Self::LengthenShorten => "Lengthen/shorten",
            Self::Cutout => "Cutout",
        }
    }
}

impl InternalLine {
    pub fn new(points: Vec<Point>) -> Self {
        Self { points, ..Self::default() }
    }
}

impl Polycurve for InternalLine {
    fn points(&self) -> &[Point] {
        &self.points
    }

    fn points_mut(&mut self) -> &mut Vec<Point> {
        &mut self.points
    }

    fn closed(&self) -> bool {
        self.closed
    }
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// A piece's starting place for draping: wrapped around one of the body's
/// arrangement points, its top edge at the point's height and its middle
/// on the point, then moved by `offset`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Arrangement {
    /// Id of the arrangement point, e.g. `"front"` or `"left_arm"`.
    pub point: String,
    /// Shift from the point (mm): `x` around the surface, towards the
    /// piece's right as seen from outside; `y` up.
    #[serde(default, skip_serializing_if = "is_origin")]
    pub offset: Vec2,
    /// Turn in the surface, degrees counter-clockwise.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub rotation: f64,
    /// Mirrored, so the piece's back faces out.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub flipped: bool,
    /// Extra distance out from the arrangement surface (mm).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub clearance: f64,
}

impl Arrangement {
    pub fn at(point: impl Into<String>) -> Self {
        Self { point: point.into(), ..Self::default() }
    }
}

/// What the pattern drapes against in 3D.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DrapeForm {
    /// Stand-in dress form (default, for garments).
    #[default]
    DressForm,
    /// Open space over the floor only, no mannequin (for bags and accessories).
    None,
}

impl DrapeForm {
    pub fn is_default(&self) -> bool {
        matches!(self, Self::DressForm)
    }
}

/// Free 3D starting pose for a piece in world space (mm, Y up, floor at y = 0).
///
/// The piece's 2D bounding-box center is placed at `position`. Before rotation
/// it lies in the XY plane facing +Z (or -Z when `flipped`). `rotation` gives
/// Euler angles `[rx, ry, rz]` in degrees, applied in order Z (in-plane roll),
/// then X (pitch/tilt), then Y (yaw around vertical up):
/// - `[0, 0, 0]` — upright front panel facing +Z
/// - `[0, 180, 0]` — upright back panel facing -Z
/// - `[0, 90, 0]` — upright right panel facing +X
/// - `[0, -90, 0]` — upright left panel facing -X
/// - `[90, 0, 0]` — flat base panel facing -Y (down)
/// - `[-90, 0, 0]` — flat top/lid panel facing +Y (up)
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Placement3d {
    pub position: [f64; 3],
    #[serde(default, skip_serializing_if = "is_zero_vec3")]
    pub rotation: [f64; 3],
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub flipped: bool,
}

impl Placement3d {
    pub const fn new(position: [f64; 3], rotation: [f64; 3]) -> Self {
        Self { position, rotation, flipped: false }
    }
}

fn is_zero_vec3(v: &[f64; 3]) -> bool {
    *v == [0.0, 0.0, 0.0]
}

fn default_quantity() -> u32 {
    1
}

fn is_one_u32(v: &u32) -> bool {
    *v == 1
}

fn is_zero(v: &f64) -> bool {
    *v == 0.0
}

fn is_zero_id(v: &u64) -> bool {
    *v == 0
}

fn is_zero_line_id(v: &u32) -> bool {
    *v == 0
}

fn is_origin(v: &Vec2) -> bool {
    *v == Vec2::default()
}

/// Number of samples used to flatten one curved segment.
const CURVE_SAMPLES: usize = 32;

impl Piece {
    /// Index of the internal line with id `id`.
    pub fn line_index(&self, id: u32) -> Option<usize> {
        (id != 0).then(|| self.internals.iter().position(|l| l.id == id)).flatten()
    }

    /// Give every line without an id, or repeating an earlier line's, a
    /// new one. Returns whether any changed.
    pub fn assign_line_ids(&mut self) -> bool {
        let mut next = self.internals.iter().map(|l| l.id).max().unwrap_or(0) + 1;
        let mut seen = std::collections::HashSet::new();
        let mut changed = false;
        for line in &mut self.internals {
            if line.id == 0 || !seen.insert(line.id) {
                line.id = next;
                seen.insert(next);
                next += 1;
                changed = true;
            }
        }
        changed
    }
}

impl Piece {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            id: 0,
            name: name.into(),
            points: Vec::new(),
            closed: false,
            seam_allowance: 0.0,
            arrangement: None,
            placement: None,
            internals: Vec::new(),
            drill_holes: Vec::new(),
            notches: Vec::new(),
            pins: Vec::new(),
            grain: None,
            fabric: None,
            particle_distance: None,
            quantity: 1,
        }
    }

    /// The grain line a piece without its own shows: straight up the table
    /// through the middle of the piece, over half its height.
    pub fn default_grain(&self) -> GrainLine {
        let (lo, hi) = self.bounds().unwrap_or_default();
        let c = lo.lerp(hi, 0.5);
        let half = ((hi.y - lo.y) * 0.3).max(10.0);
        GrainLine { start: Vec2::new(c.x, c.y - half), end: Vec2::new(c.x, c.y + half) }
    }

    /// The piece's grain line, its own or [`Self::default_grain`].
    pub fn grain_line(&self) -> GrainLine {
        self.grain.unwrap_or_else(|| self.default_grain())
    }

    /// Where pattern point `p` lies on the cloth, in metres: across the
    /// weft and along the warp, from the middle of the grain line. Textures
    /// laid out in these coordinates repeat at their real size and follow
    /// the grain, however the piece is turned on the table.
    pub fn cloth_coords(&self, p: Vec2) -> [f64; 2] {
        let g = self.grain_line();
        let (sin, cos) = g.angle().to_radians().sin_cos();
        let d = p - g.start.lerp(g.end, 0.5);
        let weft = d.x * cos + d.y * sin;
        let warp = -d.x * sin + d.y * cos;
        [weft * 1e-3, warp * 1e-3]
    }

    /// Outline polygon (without the repeated closing point) and its fill
    /// triangles as index triples. Empty unless the piece is closed.
    pub fn fill_triangles(&self) -> (Vec<Vec2>, Vec<[usize; 3]>) {
        if !self.closed {
            return (Vec::new(), Vec::new());
        }
        let mut poly = self.flatten();
        if poly.len() > 1 && poly.first() == poly.last() {
            poly.pop();
        }
        let tris = triangulate(&poly);
        (poly, tris)
    }

    /// Center of the bounding box (the pivot for rotating and flipping).
    pub fn center(&self) -> Vec2 {
        self.bounds().map_or_else(Vec2::default, |(lo, hi)| lo.lerp(hi, 0.5))
    }

    /// Move every point (and turn its handles) by `iso`. Turning or
    /// mirroring a piece turns its grain with it, so one without its own
    /// grain line is given the one it had.
    pub fn transform(&mut self, iso: &Isometry) {
        if self.grain.is_none() && (iso.x != Isometry::IDENTITY.x || iso.y != Isometry::IDENTITY.y) && !self.points.is_empty() {
            self.grain = Some(self.default_grain());
        }
        self.grain = self.grain.map(|g| g.mapped(iso));
        // Notches are positions on the outline: they move with it.
        self.transform_points(iso);
        for line in &mut self.internals {
            line.transform_points(iso);
        }
        for d in &mut self.drill_holes {
            *d = iso.apply(*d);
        }
    }

    /// Counter-clockwise rotation by `degrees` about the bounding-box center.
    pub fn rotation(&self, degrees: f64) -> Isometry {
        Isometry::rotation(self.center(), degrees)
    }

    /// Left-right (`horizontal`) or top-bottom mirror about the bounding-box center.
    pub fn flipping(&self, horizontal: bool) -> Isometry {
        let c = self.center();
        let along = if horizontal { Vec2::new(0.0, 1.0) } else { Vec2::new(1.0, 0.0) };
        Isometry::mirror(c, c + along)
    }

    /// Rotate counter-clockwise by `degrees` about the bounding-box center.
    pub fn rotate(&mut self, degrees: f64) {
        self.transform(&self.rotation(degrees));
    }

    /// Mirror left-right (`horizontal`) or top-bottom about the bounding-box center.
    pub fn flip(&mut self, horizontal: bool) {
        self.transform(&self.flipping(horizontal));
    }

    pub fn translate(&mut self, d: Vec2) {
        self.transform(&Isometry::translation(d));
    }
}

/// A chain of points joined by straight or curved segments: a piece's
/// outline or an internal line. Segment `i` runs from point `i` to the next.
pub trait Polycurve {
    fn points(&self) -> &[Point];
    fn points_mut(&mut self) -> &mut Vec<Point>;
    /// Whether a last segment joins the last point back to the first.
    fn closed(&self) -> bool;

    fn segment_count(&self) -> usize {
        match (self.points().len(), self.closed()) {
            (0 | 1, _) => 0,
            (n, true) => n,
            (n, false) => n - 1,
        }
    }

    /// Index of the point following `i`, honoring closure.
    fn next(&self, i: usize) -> Option<usize> {
        let n = self.points().len();
        if i + 1 < n {
            Some(i + 1)
        } else if self.closed() && n > 1 {
            Some(0)
        } else {
            None
        }
    }

    fn prev(&self, i: usize) -> Option<usize> {
        let n = self.points().len();
        if i > 0 {
            Some(i - 1)
        } else if self.closed() && n > 1 {
            Some(n - 1)
        } else {
            None
        }
    }

    /// Automatic tangent at point `i` (Catmull-Rom). Turn points have a zero
    /// tangent, so a segment between two turn points is a straight line.
    fn auto_tangent(&self, i: usize) -> Vec2 {
        let p = &self.points()[i];
        if p.kind == PointKind::Turn {
            return Vec2::default();
        }
        let prev = self.prev(i).map_or(p.pos, |j| self.points()[j].pos);
        let next = self.next(i).map_or(p.pos, |j| self.points()[j].pos);
        (next - prev) * 0.5
    }

    fn segment_is_curved(&self, seg: usize) -> bool {
        let Some(b) = self.next(seg) else { return false };
        let (pa, pb) = (&self.points()[seg], &self.points()[b]);
        pa.kind == PointKind::Curve
            || pb.kind == PointKind::Curve
            || pa.handle_out.is_some()
            || pb.handle_in.is_some()
    }

    /// Effective outgoing handle of point `i`: explicit, else the automatic
    /// one for curve points (a third of the tangent, Hermite-equivalent).
    fn out_handle(&self, i: usize) -> Vec2 {
        self.points()[i].handle_out.unwrap_or_else(|| self.auto_tangent(i) * (1.0 / 3.0))
    }

    /// Effective incoming handle of point `i` (see [`Self::out_handle`]).
    fn in_handle(&self, i: usize) -> Vec2 {
        self.points()[i].handle_in.unwrap_or_else(|| self.auto_tangent(i) * (-1.0 / 3.0))
    }

    /// Absolute Bézier points `[p0, c0, c1, p1]` of segment `seg`.
    fn segment_bezier(&self, seg: usize) -> [Vec2; 4] {
        let b = self.next(seg).expect("segment index out of range");
        let (p0, p1) = (self.points()[seg].pos, self.points()[b].pos);
        [p0, p0 + self.out_handle(seg), p1 + self.in_handle(b), p1]
    }

    /// Evaluate segment `seg` (from point `seg` to the next) at `t` in [0, 1].
    fn eval_segment(&self, seg: usize, t: f64) -> Vec2 {
        let b = self.next(seg).expect("segment index out of range");
        let (p0, p1) = (self.points()[seg].pos, self.points()[b].pos);
        if !self.segment_is_curved(seg) {
            return p0.lerp(p1, t);
        }
        let [_, c0, c1, _] = self.segment_bezier(seg);
        let u = 1.0 - t;
        p0 * (u * u * u) + c0 * (3.0 * u * u * t) + c1 * (3.0 * u * t * t) + p1 * (t * t * t)
    }

    /// Sampled polyline for one segment, including both endpoints.
    fn flatten_segment(&self, seg: usize) -> Vec<Vec2> {
        if !self.segment_is_curved(seg) {
            let b = self.next(seg).unwrap();
            return vec![self.points()[seg].pos, self.points()[b].pos];
        }
        (0..=CURVE_SAMPLES)
            .map(|k| self.eval_segment(seg, k as f64 / CURVE_SAMPLES as f64))
            .collect()
    }

    /// Full outline as a polyline (closed outlines repeat the first point).
    fn flatten(&self) -> Vec<Vec2> {
        let mut out = Vec::new();
        for seg in 0..self.segment_count() {
            let pts = self.flatten_segment(seg);
            let skip = usize::from(!out.is_empty());
            out.extend(pts.into_iter().skip(skip));
        }
        if out.is_empty() {
            out.extend(self.points().iter().map(|p| p.pos));
        }
        out
    }

    /// Closest point on the outline to `p`: `(segment, t, position, distance)`.
    fn closest_on_outline(&self, p: Vec2) -> Option<(usize, f64, Vec2, f64)> {
        let mut best: Option<(usize, f64, Vec2, f64)> = None;
        for seg in 0..self.segment_count() {
            let pts = self.flatten_segment(seg);
            let n = (pts.len() - 1) as f64;
            for (k, w) in pts.windows(2).enumerate() {
                let (q, local_t) = closest_on_line(w[0], w[1], p);
                let d = (q - p).length();
                if best.is_none_or(|b| d < b.3) {
                    best = Some((seg, (k as f64 + local_t) / n, q, d));
                }
            }
        }
        best
    }

    /// Insert a point on segment `seg` at parameter `t`. Returns its index.
    /// A segment with handles is split exactly (de Casteljau), so its shape
    /// is unchanged; the halves keep the original parameterization.
    fn insert_on_segment(&mut self, seg: usize, t: f64) -> usize {
        let pos = self.eval_segment(seg, t);
        let idx = seg + 1;
        let (a, b) = self.segment_ends(seg);
        // Both halves keep the split segment's allowance.
        let allowance = self.points()[a].allowance;
        if self.points()[a].handle_out.is_none() && self.points()[b].handle_in.is_none() {
            let kind = if self.segment_is_curved(seg) { PointKind::Curve } else { PointKind::Turn };
            self.points_mut().insert(idx, Point { pos, kind, allowance, ..Point::default() });
            return idx;
        }
        // Freeze automatic handles at both ends: their tangents depend on the
        // neighbors, which are about to change.
        self.materialize_handles(a);
        self.materialize_handles(b);
        let [p0, c0, c1, p1] = self.segment_bezier(seg);
        let (q0, q1, q2) = (p0.lerp(c0, t), c0.lerp(c1, t), c1.lerp(p1, t));
        let (r0, r1) = (q0.lerp(q1, t), q1.lerp(q2, t));
        self.points_mut()[a].handle_out = Some(q0 - p0);
        self.points_mut()[b].handle_in = Some(q2 - p1);
        let mid = Point {
            pos,
            kind: PointKind::Curve,
            handle_in: Some(r0 - pos),
            handle_out: Some(r1 - pos),
            allowance,
            corner: CutCorner::Auto,
        };
        self.points_mut().insert(idx, mid);
        idx
    }

    /// Signed area (positive = counter-clockwise). Only meaningful when closed.
    fn area(&self) -> f64 {
        let pts = self.flatten();
        pts.windows(2).map(|w| w[0].x * w[1].y - w[1].x * w[0].y).sum::<f64>() * 0.5
    }

    /// Whether `p` lies inside the closed outline (even-odd rule).
    fn contains(&self, p: Vec2) -> bool {
        if !self.closed() {
            return false;
        }
        let pts = self.flatten();
        let mut inside = false;
        for w in pts.windows(2) {
            let (a, b) = (w[0], w[1]);
            if (a.y > p.y) != (b.y > p.y) && p.x < a.x + (p.y - a.y) / (b.y - a.y) * (b.x - a.x) {
                inside = !inside;
            }
        }
        inside
    }

    /// Axis-aligned bounds of the outline as `(min, max)`.
    fn bounds(&self) -> Option<(Vec2, Vec2)> {
        let mut pts = self.flatten().into_iter();
        let first = pts.next()?;
        Some(pts.fold((first, first), |(lo, hi), p| {
            (Vec2::new(lo.x.min(p.x), lo.y.min(p.y)), Vec2::new(hi.x.max(p.x), hi.y.max(p.y)))
        }))
    }

    /// End point indices `(start, end)` of segment `seg`.
    fn segment_ends(&self, seg: usize) -> (usize, usize) {
        (seg, self.next(seg).expect("segment index out of range"))
    }

    fn segment_length(&self, seg: usize) -> f64 {
        self.flatten_segment(seg).windows(2).map(|w| (w[1] - w[0]).length()).sum()
    }

    /// Change the length of segment `seg` by sliding one end point along the
    /// line between the ends; the end point moves unless `move_start`. Curved
    /// segments are solved for their arc length. Returns `false` if the
    /// segment is degenerate and has no direction.
    fn set_segment_length(&mut self, seg: usize, target: f64, move_start: bool) -> bool {
        let (a, b) = self.segment_ends(seg);
        let (fixed, moving) = if move_start { (b, a) } else { (a, b) };
        let origin = self.points()[fixed].pos;
        let chord = self.points()[moving].pos - origin;
        let chord_len = chord.length();
        if chord_len < 1e-9 || target <= 0.0 {
            return false;
        }
        let dir = chord * (1.0 / chord_len);
        let place = |p: &mut Self, s: f64| {
            p.points_mut()[moving].pos = origin + dir * s;
            p.segment_length(seg)
        };
        if !self.segment_is_curved(seg) {
            place(self, target);
            return true;
        }
        // Secant iteration on the chord length; arc length grows with it.
        let (mut s0, mut f0) = (chord_len, self.segment_length(seg) - target);
        let mut s1 = chord_len * target / (f0 + target);
        for _ in 0..50 {
            let f1 = place(self, s1) - target;
            if f1.abs() < 1e-6 || (f1 - f0).abs() < 1e-12 {
                break;
            }
            let next = (s1 - f1 * (s1 - s0) / (f1 - f0)).max(1e-6);
            (s0, f0, s1) = (s1, f1, next);
        }
        true
    }

    fn perimeter(&self) -> f64 {
        self.flatten().windows(2).map(|w| (w[1] - w[0]).length()).sum()
    }

    /// Move every point (and turn its handles) by `iso`.
    fn transform_points(&mut self, iso: &Isometry) {
        for p in self.points_mut() {
            p.pos = iso.apply(p.pos);
            p.handle_in = p.handle_in.map(|h| iso.linear(h));
            p.handle_out = p.handle_out.map(|h| iso.linear(h));
        }
    }

    fn eval_pos(&self, pos: OutlinePos) -> Vec2 {
        self.eval_segment(pos.seg, pos.t)
    }

    /// Outline position of point `i` (the last point of an open outline is
    /// the end of the final segment).
    fn point_pos(&self, i: usize) -> OutlinePos {
        if i >= self.segment_count() {
            OutlinePos::new(self.segment_count().saturating_sub(1), 1.0)
        } else {
            OutlinePos::new(i, 0.0)
        }
    }

    /// Samples of segment `seg` between parameters `t0` and `t1`.
    fn sub_segment(&self, seg: usize, t0: f64, t1: f64) -> Vec<Vec2> {
        let steps = if self.segment_is_curved(seg) {
            ((SPAN_SAMPLES as f64 * (t1 - t0)).ceil() as usize).max(1)
        } else {
            1
        };
        (0..=steps)
            .map(|k| self.eval_segment(seg, t0 + (t1 - t0) * k as f64 / steps as f64))
            .collect()
    }

    /// Walk the outline in point order from `s` to `e`, wrapping around a
    /// closed outline if needed.
    fn walk(&self, s: OutlinePos, e: OutlinePos) -> Vec<Vec2> {
        let n = self.segment_count();
        let mut out: Vec<Vec2> = Vec::new();
        let (mut seg, mut t) = (s.seg, s.t);
        for _ in 0..=n {
            let done = seg == e.seg && e.t >= t;
            let part = self.sub_segment(seg, t, if done { e.t } else { 1.0 });
            let skip = usize::from(!out.is_empty());
            out.extend(part.into_iter().skip(skip));
            if done || n == 0 {
                break;
            }
            seg = (seg + 1) % n;
            t = 0.0;
        }
        out
    }

    /// Position `dist` mm along the outline from `start`, walking in point
    /// order (`forward`) or against it. `None` if an open outline ends first
    /// or `dist` exceeds a full lap.
    fn pos_at_distance(&self, start: OutlinePos, dist: f64, forward: bool) -> Option<OutlinePos> {
        let n = self.segment_count();
        let mut remaining = dist;
        let (mut seg, mut t) = (start.seg, start.t);
        for lap in 0..=n {
            // The final pass ends back at the start: one full lap at most.
            let t_end = if lap == n { start.t } else if forward { 1.0 } else { 0.0 };
            let steps = if self.segment_is_curved(seg) { SPAN_SAMPLES } else { 1 };
            let (mut prev_t, mut prev) = (t, self.eval_segment(seg, t));
            for k in 1..=steps {
                let nt = t + (t_end - t) * k as f64 / steps as f64;
                let p = self.eval_segment(seg, nt);
                let len = (p - prev).length();
                if len >= remaining && len > 0.0 {
                    return Some(OutlinePos::new(seg, prev_t + (nt - prev_t) * remaining / len));
                }
                remaining -= len;
                (prev_t, prev) = (nt, p);
            }
            if forward {
                seg = if seg + 1 < n { seg + 1 } else if self.closed() { 0 } else { return None };
                t = 0.0;
            } else {
                seg = if seg > 0 { seg - 1 } else if self.closed() { n - 1 } else { return None };
                t = 1.0;
            }
        }
        None
    }
}

impl Polycurve for Piece {
    fn points(&self) -> &[Point] {
        &self.points
    }

    fn points_mut(&mut self) -> &mut Vec<Point> {
        &mut self.points
    }

    fn closed(&self) -> bool {
        self.closed
    }
}

/// Mirror `p` across the infinite line through `a` and `b`.
pub fn reflect(p: Vec2, a: Vec2, b: Vec2) -> Vec2 {
    let ab = b - a;
    let len2 = ab.dot(ab);
    if len2 == 0.0 {
        return p;
    }
    let foot = a + ab * ((p - a).dot(ab) / len2);
    foot * 2.0 - p
}

/// Closest point on segment `a`–`b` to `p`, with its parameter along the segment.
pub fn closest_on_line(a: Vec2, b: Vec2, p: Vec2) -> (Vec2, f64) {
    let ab = b - a;
    let len2 = ab.dot(ab);
    if len2 == 0.0 {
        return (a, 0.0);
    }
    let t = ((p - a).dot(ab) / len2).clamp(0.0, 1.0);
    (a.lerp(b, t), t)
}

fn cross(o: Vec2, a: Vec2, b: Vec2) -> f64 {
    (a.x - o.x) * (b.y - o.y) - (a.y - o.y) * (b.x - o.x)
}

/// Triangulate a simple polygon (either winding, concave allowed) by ear
/// clipping. Self-intersecting input still yields triangles covering
/// roughly the right area rather than looping forever.
pub fn triangulate(poly: &[Vec2]) -> Vec<[usize; 3]> {
    let n = poly.len();
    if n < 3 {
        return Vec::new();
    }
    let signed_area: f64 =
        (0..n).map(|i| cross(Vec2::default(), poly[i], poly[(i + 1) % n])).sum();
    let mut idx: Vec<usize> = (0..n).collect();
    if signed_area < 0.0 {
        idx.reverse();
    }

    let mut tris = Vec::with_capacity(n - 2);
    while idx.len() > 3 {
        let m = idx.len();
        let ear = (0..m).find(|&i| {
            let (a, b, c) = (idx[(i + m - 1) % m], idx[i], idx[(i + 1) % m]);
            let (pa, pb, pc) = (poly[a], poly[b], poly[c]);
            if cross(pa, pb, pc) <= 0.0 {
                return false; // reflex or degenerate corner
            }
            idx.iter().all(|&j| {
                j == a || j == b || j == c || {
                    let p = poly[j];
                    // Outside (or on the edge of) triangle abc.
                    cross(pa, pb, p) < 0.0 || cross(pb, pc, p) < 0.0 || cross(pc, pa, p) < 0.0
                }
            })
        });
        // No ear means degenerate/self-intersecting input: clip anyway.
        let i = ear.unwrap_or(0);
        tris.push([idx[(i + m - 1) % m], idx[i], idx[(i + 1) % m]]);
        idx.remove(i);
    }
    tris.push([idx[0], idx[1], idx[2]]);
    tris
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Pattern {
    pub pieces: Vec<Piece>,
    #[serde(default)]
    pub seams: Vec<Seam>,
    /// Pieces and halves of pieces edited as mirror images of each other.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub symmetries: Vec<Symmetry>,
    /// Next piece id to give out; ids aren't reused, so a new piece is
    /// never mistaken for a deleted one.
    #[serde(default, skip_serializing_if = "is_zero_id")]
    pub next_piece_id: u64,
    /// The fabrics pieces are cut from, each piece naming one by id.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fabrics: Vec<crate::fabric::FabricDef>,
    /// What the pattern drapes against in 3D (dress form or open floor).
    #[serde(default, skip_serializing_if = "DrapeForm::is_default")]
    pub form: DrapeForm,
    /// Reusable mark layouts placed along piece edges.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub guides: Vec<crate::guide::MarkGuide>,
}

impl Pattern {
    /// The fabric piece `pi` is cut from, if it names one the pattern has.
    pub fn fabric_of(&self, pi: usize) -> Option<&crate::fabric::FabricDef> {
        let id = self.pieces.get(pi)?.fabric?;
        self.fabric(id)
    }

    pub fn fabric(&self, id: u64) -> Option<&crate::fabric::FabricDef> {
        self.fabrics.iter().find(|f| f.id == id)
    }

    /// The pattern's fabric made from preset `slug`, added if there's
    /// none yet. Returns its id, or `None` for an unknown preset.
    pub fn fabric_from_preset(&mut self, slug: &str) -> Option<u64> {
        if let Some(f) = self.fabrics.iter().find(|f| f.preset.as_deref() == Some(slug)) {
            return Some(f.id);
        }
        let preset = crate::fabric::preset(slug)?;
        let id = self.fabrics.iter().map(|f| f.id).max().unwrap_or(0) + 1;
        self.fabrics.push(preset.to_def(id));
        Some(id)
    }

    /// Cut piece `pi` from preset `slug` (`None` for the default fabric).
    /// Returns whether the preset exists.
    pub fn set_piece_fabric(&mut self, pi: usize, slug: Option<&str>) -> bool {
        let id = match slug {
            Some(slug) => match self.fabric_from_preset(slug) {
                Some(id) => Some(id),
                None => return false,
            },
            None => None,
        };
        if let Some(p) = self.pieces.get_mut(pi) {
            p.fabric = id;
        }
        self.drop_unused_fabrics();
        true
    }

    /// Forget fabrics no piece is cut from and that are still as their
    /// preset made them; tweaked ones are kept, as work not to lose.
    pub fn drop_unused_fabrics(&mut self) {
        let used: std::collections::HashSet<u64> = self.pieces.iter().filter_map(|p| p.fabric).collect();
        self.fabrics.retain(|f| {
            used.contains(&f.id)
                || f.preset.as_deref().and_then(crate::fabric::preset).is_none_or(|p| p.to_def(f.id) != *f)
        });
    }

    /// Give an id to every piece without one, and a new one to every
    /// piece repeating an earlier piece's id (a copy); likewise for the
    /// internal lines of each piece. Returns whether anything changed.
    pub fn assign_piece_ids(&mut self) -> bool {
        let highest = self.pieces.iter().map(|p| p.id).max().unwrap_or(0);
        let mut next = self.next_piece_id.max(highest + 1);
        let mut seen = std::collections::HashSet::new();
        let mut changed = false;
        for p in &mut self.pieces {
            if p.id == 0 || !seen.insert(p.id) {
                p.id = next;
                seen.insert(next);
                next += 1;
                changed = true;
            }
        }
        self.next_piece_id = next;
        for p in &mut self.pieces {
            changed |= p.assign_line_ids();
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn square() -> Piece {
        let mut p = Piece::new("sq");
        for (x, y) in [(0.0, 0.0), (100.0, 0.0), (100.0, 100.0), (0.0, 100.0)] {
            p.points.push(Point::turn(Vec2::new(x, y)));
        }
        p.closed = true;
        p
    }

    #[test]
    fn internal_lines_move_with_their_piece() {
        let mut p = square();
        p.internals.push(InternalLine::new(vec![Point::turn(Vec2::new(10.0, 10.0)), Point::turn(Vec2::new(90.0, 10.0))]));
        p.translate(Vec2::new(5.0, 0.0));
        p.rotate(90.0);
        let line = &p.internals[0];
        // Rotated about the square's center (55, 50).
        assert!((line.points[0].pos - Vec2::new(95.0, 10.0)).length() < 1e-9);
        assert!((line.points[1].pos - Vec2::new(95.0, 90.0)).length() < 1e-9);
        assert!((line.perimeter() - 80.0).abs() < 1e-9);
    }

    #[test]
    fn internal_lines_round_trip_and_stay_out_of_plain_pieces() {
        let plain = serde_json::to_string(&square()).unwrap();
        assert!(!plain.contains("internals"));
        let mut p = square();
        let mut line = InternalLine::new(vec![Point::turn(Vec2::new(0.0, 0.0)), Point::turn(Vec2::new(1.0, 1.0))]);
        line.kind = LineKind::Fold { angle: 135.0 };
        p.internals.push(line);
        let back: Piece = serde_json::from_str(&serde_json::to_string(&p).unwrap()).unwrap();
        assert_eq!(back, p);
    }

    #[test]
    fn square_area_and_perimeter() {
        let p = square();
        assert_eq!(p.segment_count(), 4);
        assert!((p.area() - 10_000.0).abs() < 1e-9);
        assert!((p.perimeter() - 400.0).abs() < 1e-9);
    }

    #[test]
    fn insert_on_closing_segment() {
        let mut p = square();
        let (seg, t, pos, d) = p.closest_on_outline(Vec2::new(-5.0, 50.0)).unwrap();
        assert_eq!(seg, 3);
        assert!((d - 5.0).abs() < 1e-9);
        assert_eq!(pos, Vec2::new(0.0, 50.0));
        let idx = p.insert_on_segment(seg, t);
        assert_eq!(idx, 4);
        assert_eq!(p.points[4].pos, Vec2::new(0.0, 50.0));
        assert!((p.area() - 10_000.0).abs() < 1e-9);
    }

    #[test]
    fn insert_on_straight_segment_is_linear() {
        let mut p = square();
        let idx = p.insert_on_segment(0, 0.2);
        assert_eq!(p.points[idx].pos, Vec2::new(20.0, 0.0));
    }

    #[test]
    fn curve_points_pass_through_endpoints() {
        let mut p = square();
        p.points[1].kind = PointKind::Curve;
        assert!(p.segment_is_curved(0));
        assert_eq!(p.eval_segment(0, 0.0), p.points[0].pos);
        assert_eq!(p.eval_segment(0, 1.0), p.points[1].pos);
        assert!(!p.segment_is_curved(2));
    }

    fn tri_area(poly: &[Vec2], tris: &[[usize; 3]]) -> f64 {
        tris.iter().map(|t| cross(poly[t[0]], poly[t[1]], poly[t[2]]).abs() * 0.5).sum()
    }

    #[test]
    fn triangulate_concave_both_windings() {
        // L-shape, area 3 * 100 * 100.
        let mut poly: Vec<Vec2> = [(0, 0), (200, 0), (200, 100), (100, 100), (100, 200), (0, 200)]
            .iter()
            .map(|&(x, y)| Vec2::new(x as f64, y as f64))
            .collect();
        for _ in 0..2 {
            let tris = triangulate(&poly);
            assert_eq!(tris.len(), poly.len() - 2);
            assert!((tri_area(&poly, &tris) - 30_000.0).abs() < 1e-6);
            poly.reverse();
        }
    }

    #[test]
    fn closed_piece_fill_matches_area() {
        let mut p = square();
        p.points[1].kind = PointKind::Curve;
        let (poly, tris) = p.fill_triangles();
        assert!((tri_area(&poly, &tris) - p.area().abs()).abs() < 1e-6);
        p.closed = false;
        assert!(p.fill_triangles().1.is_empty());
    }

    #[test]
    fn contains_and_translate() {
        let mut p = square();
        assert!(p.contains(Vec2::new(50.0, 50.0)));
        assert!(!p.contains(Vec2::new(150.0, 50.0)));
        p.translate(Vec2::new(100.0, 0.0));
        assert!(p.contains(Vec2::new(150.0, 50.0)));
        p.closed = false;
        assert!(!p.contains(Vec2::new(150.0, 50.0)));
    }

    #[test]
    fn rotate_and_flip_about_center() {
        let mut p = square();
        p.points[2].pos = Vec2::new(100.0, 200.0); // make it asymmetric
        let c = p.center();
        p.rotate(90.0);
        assert!((p.center() - c).length() < 1e-9);
        // (0,0) rotated 90° CCW about (50,100) lands at (150,50).
        assert!((p.points[0].pos - Vec2::new(150.0, 50.0)).length() < 1e-9);
        let mut q = square();
        q.flip(true);
        assert_eq!(q.points[0].pos, Vec2::new(100.0, 0.0));
        q.flip(false);
        assert_eq!(q.points[0].pos, Vec2::new(100.0, 100.0));
    }

    #[test]
    fn set_straight_and_curved_segment_length() {
        let mut p = square();
        assert!(p.set_segment_length(0, 150.0, false));
        assert_eq!(p.points[1].pos, Vec2::new(150.0, 0.0));
        assert!(p.set_segment_length(0, 50.0, true));
        assert_eq!(p.points[0].pos, Vec2::new(100.0, 0.0));

        let mut c = square();
        c.points[1].kind = PointKind::Curve;
        for target in [80.0, 140.0, 200.0] {
            assert!(c.set_segment_length(0, target, false));
            assert!((c.segment_length(0) - target).abs() < 1e-4, "{}", c.segment_length(0));
        }
    }

    #[test]
    fn reflect_across_line() {
        let r = reflect(Vec2::new(1.0, 2.0), Vec2::new(0.0, 0.0), Vec2::new(0.0, 5.0));
        assert_eq!(r, Vec2::new(-1.0, 2.0));
    }

    #[test]
    fn open_piece_segments() {
        let mut p = square();
        p.closed = false;
        assert_eq!(p.segment_count(), 3);
        assert_eq!(p.flatten().len(), 4);
    }

    #[test]
    fn arrangements_round_trip_and_are_optional() {
        let mut p = square();
        let json = serde_json::to_string(&p).unwrap();
        assert!(!json.contains("arrangement"), "{json}");
        p.arrangement = Some(Arrangement { offset: Vec2::new(0.0, -50.0), flipped: true, ..Arrangement::at("back") });
        let json = serde_json::to_string(&p).unwrap();
        assert!(!json.contains("rotation"), "defaults left out: {json}");
        assert_eq!(serde_json::from_str::<Piece>(&json).unwrap(), p);
    }

    #[test]
    fn piece_ids_are_unique_and_never_reused() {
        let mut pat = Pattern { pieces: vec![square(), square()], ..Default::default() };
        assert!(pat.assign_piece_ids());
        assert_eq!(pat.pieces.iter().map(|p| p.id).collect::<Vec<_>>(), [1, 2]);
        assert!(!pat.assign_piece_ids());
        // A copy gets its own id; the original keeps its.
        pat.pieces.insert(1, pat.pieces[0].clone());
        pat.assign_piece_ids();
        assert_eq!(pat.pieces.iter().map(|p| p.id).collect::<Vec<_>>(), [1, 3, 2]);
        // Deleting the newest doesn't free its id.
        pat.pieces.remove(1);
        pat.pieces.push(square());
        pat.assign_piece_ids();
        assert_eq!(pat.pieces[2].id, 4);
    }
}
