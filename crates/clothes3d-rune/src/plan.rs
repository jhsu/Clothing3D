//! The 2D pattern view: a camera over pattern space (mm, Y up), the shape a
//! pattern pane draws, and which piece is under a point.

use clothes3d_core::curves::{CurveEdit, HandleSide};
use clothes3d_core::model::{Pattern, PointKind, Polycurve, Vec2};
use std::hash::Hash;

use rune::{Color, LineCap, Shape};

use crate::edit::{EditDrag, Hit, PointRef, handle_points};
use crate::{State, theme};

pub const MIN_ZOOM: f64 = 0.02;
pub const MAX_ZOOM: f64 = 200.0;

/// Maps pattern space to the canvas's local points (Y down): the pattern
/// point at the canvas's top-left corner, and points per millimetre.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Plan {
    pub top_left: Vec2,
    pub zoom: f64,
}

impl Plan {
    pub fn to_screen(self, p: Vec2) -> [f32; 2] {
        [((p.x - self.top_left.x) * self.zoom) as f32, ((self.top_left.y - p.y) * self.zoom) as f32]
    }

    pub fn to_world(self, [x, y]: [f32; 2]) -> Vec2 {
        Vec2::new(self.top_left.x + f64::from(x) / self.zoom, self.top_left.y - f64::from(y) / self.zoom)
    }

    /// Pan by a screen-space delta.
    pub fn pan(&mut self, dx: f32, dy: f32) {
        self.top_left.x -= f64::from(dx) / self.zoom;
        self.top_left.y += f64::from(dy) / self.zoom;
    }

    /// Zoom by `factor`, keeping the pattern point under `anchor` fixed.
    pub fn zoom_at(&mut self, anchor: [f32; 2], factor: f64) {
        let before = self.to_world(anchor);
        self.zoom = (self.zoom * factor).clamp(MIN_ZOOM, MAX_ZOOM);
        let after = self.to_world(anchor);
        self.top_left = self.top_left + (before - after);
    }

    /// Frames `bounds` (every piece's, from [`pattern_bounds`]) in a canvas
    /// `size` points across, with a margin.
    pub fn fit(bounds: Option<Bounds>, [w, h]: [f32; 2]) -> Plan {
        let (min, max) = bounds.unwrap_or((Vec2::new(0.0, 0.0), Vec2::new(500.0, 500.0)));
        let size = max - min;
        let zoom = (f64::from(w) / size.x.max(1.0)).min(f64::from(h) / size.y.max(1.0)) * 0.85;
        let zoom = zoom.clamp(MIN_ZOOM, MAX_ZOOM);
        let center = min.lerp(max, 0.5);
        let top_left = Vec2::new(center.x - f64::from(w) * 0.5 / zoom, center.y + f64::from(h) * 0.5 / zoom);
        Plan { top_left, zoom }
    }
}

/// A box's lowest and highest corners (mm).
pub type Bounds = (Vec2, Vec2);

/// The corners of the box around every piece, seam allowance included;
/// `None` for no pieces. Slow on big pieces (it offsets each outline by
/// its allowance): [`crate::State`] keeps it until the pattern changes.
pub fn pattern_bounds(pattern: &Pattern) -> Option<Bounds> {
    pattern.pieces.iter().filter_map(|p| p.outer_bounds()).reduce(|(lo, hi), (a, b)| {
        (Vec2::new(lo.x.min(a.x), lo.y.min(a.y)), Vec2::new(hi.x.max(b.x), hi.y.max(b.y)))
    })
}

/// The topmost piece whose outline contains pattern point `p`.
pub fn piece_at(pattern: &Pattern, p: Vec2) -> Option<usize> {
    pattern.pieces.iter().rposition(|piece| piece.contains(p))
}

/// A pattern pane draws in layers, each built again only when what it
/// shows changes ([`rune::memo`]): the grid; each piece (allowance, paper,
/// outline, picked edges, internal lines, drill holes, the selected one in
/// chalk blue); the seams in their identity colors; each piece's points
/// (diamonds are corners, circles smooth points) and handles. Sewing mode
/// hides the points. What follows the pointer is in [`overlay`].
///
/// Each layer's `*_version` hashes everything its builder reads: a missing
/// input leaves that layer stale.
fn plan_bits(plan: Plan) -> [u64; 3] {
    [plan.top_left.x.to_bits(), plan.top_left.y.to_bits(), plan.zoom.to_bits()]
}

/// The hovered thing in `pane`, without where along an edge, which no layer draws.
fn hover_key(s: &State, pane: usize) -> Option<(u8, usize, Option<usize>, usize, bool)> {
    s.hover.filter(|h| h.0 == pane).map(|(_, h)| match h {
        Hit::Handle(r, side) => (0, r.piece, r.line, r.point, side == HandleSide::Out),
        Hit::Point(r) => (1, r.piece, r.line, r.point, false),
        Hit::Hole(pi, h) => (2, pi, None, h, false),
        Hit::Segment(pi, seg, _) => (3, pi, None, seg, false),
        Hit::Line(pi, li) => (4, pi, None, li, false),
        Hit::Piece(pi) => (5, pi, None, 0, false),
        Hit::Seam(si) => (6, si, None, 0, false),
        Hit::Notch(pi, i) => (7, pi, None, i, false),
        Hit::Grain(pi, end) => (8, pi, None, end, false),
    })
}

pub fn grid_version(s: &State, plan: Plan, size: [f32; 2]) -> impl Hash {
    (s.settings.units, plan_bits(plan), size.map(f32::to_bits))
}

pub fn piece_version(s: &State, pi: usize, plan: Plan) -> impl Hash {
    let sel = &s.sel;
    // Only what concerns this piece, so picking on another leaves it be.
    // Hovering draws in the overlay: a big piece isn't drawn again for it.
    (
        s.piece_revision(pi),
        sel.piece == Some(pi),
        sel.segments.iter().filter(|e| e.0 == pi).collect::<Vec<_>>(),
        sel.line.filter(|l| l.0 == pi),
        sel.hole.filter(|h| h.0 == pi),
        sel.notch.filter(|n| n.0 == pi),
        sel.grain == Some(pi),
        s.tool.sewing(),
        s.settings.show_allowance,
        plan_bits(plan),
    )
}

/// Piece `pi`'s paper and lines.
pub fn piece_layer(s: &State, pi: usize, plan: Plan) -> Shape {
    let mut shape = Shape::new();
    let Some(piece) = s.pattern.pieces.get(pi) else { return shape };
    let sewing = s.tool.sewing();
    let at = |p: Vec2| plan.to_screen(p);
    let selected = s.sel.piece == Some(pi) && !sewing;
    let mut outline: Vec<[f32; 2]> = piece.flatten().into_iter().map(at).collect();
    if piece.closed && outline.len() > 3 {
        outline.pop(); // closing vertex
        if s.settings.show_allowance && piece.has_allowance() {
            let mut cut: Vec<[f32; 2]> = piece.cut_line().into_iter().map(at).collect();
            cut.pop();
            if cut.len() >= 3 {
                shape = shape.fill(simplify(&cut, FILL_TOLERANCE), theme::allowance())
                    .stroke_with(simplify(&cut, STROKE_TOLERANCE), true, 1.0, LineCap::Round, theme::cut_line());
            }
        }
        let fill = if selected { theme::selected_paper() } else { theme::paper() };
        // Rune triangulates fills by ear clipping on every frame, quadratic in their points:
        // a fill needs far fewer points than the outline stroked over it.
        shape = shape.fill(simplify(&outline, FILL_TOLERANCE), fill);
    }
    let ink = if selected { theme::accent() } else if sewing { theme::muted() } else { theme::ink() };
    // Each stroke segment is an instance: drop the samples no one could see.
    let outline = if piece.closed { simplify(&outline, STROKE_TOLERANCE) } else { outline };
    shape = shape.stroke_with(outline, piece.closed, if selected { 2.0 } else { 1.5 }, LineCap::Round, ink);
    // Selected edges (hovered ones are in the overlay).
    for seg in 0..piece.segment_count() {
        if s.sel.segments.contains(&(pi, seg)) {
            let pts: Vec<[f32; 2]> = piece.flatten_segment(seg).into_iter().map(at).collect();
            shape = shape.stroke_with(pts, false, 4.0, LineCap::Round, theme::accent());
        }
    }
    for (li, line) in piece.internals.iter().enumerate() {
        let pts: Vec<[f32; 2]> = line.flatten().into_iter().map(at).collect();
        let chosen = s.sel.line == Some((pi, li));
        if line.closed && line.kind == clothes3d_core::model::LineKind::Cutout && pts.len() >= 3 {
            shape = shape.fill(pts.clone(), theme::table());
        }
        let (color, width) = if chosen {
            (theme::accent(), 2.0)
        } else if line.kind == clothes3d_core::model::LineKind::Cutout {
            (theme::ink(), 1.5)
        } else {
            (theme::muted(), 1.2)
        };
        shape = shape.stroke_with(pts, line.closed, width, LineCap::Round, color);
    }
    for (h, &hole) in piece.drill_holes.iter().enumerate() {
        let c = at(hole);
        let color = if s.sel.hole == Some((pi, h)) { theme::accent() } else { theme::ink() };
        shape = shape.line([c[0] - 3.5, c[1] - 3.5], [c[0] + 3.5, c[1] + 3.5], 1.5, LineCap::Round, color)
            .line([c[0] - 3.5, c[1] + 3.5], [c[0] + 3.5, c[1] - 3.5], 1.5, LineCap::Round, color);
    }
    // Notches: a short cut in from the cut edge.
    for (i, n) in piece.notches.iter().enumerate() {
        let (a, b) = piece.notch_cut(n.at);
        let chosen = s.sel.notch == Some((pi, i));
        let (color, width) = if chosen { (theme::accent(), 3.0) } else { (ink, 1.8) };
        let (a, b) = notch_on_screen(at(a), at(b));
        shape = shape.line(a, b, width, LineCap::Round, color);
    }
    if piece.closed && !sewing {
        shape = grain(shape, plan, piece, selected, s.sel.grain == Some(pi));
    }
    shape
}

/// A notch's cut on screen, at least [`NOTCH_MIN`] points long however far
/// out the view is, so it can be seen and picked.
pub fn notch_on_screen(a: [f32; 2], b: [f32; 2]) -> ([f32; 2], [f32; 2]) {
    const NOTCH_MIN: f32 = 9.0;
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let len = dx.hypot(dy);
    if len >= NOTCH_MIN || len < 1e-6 {
        return (a, b);
    }
    let k = NOTCH_MIN / len;
    (a, [a[0] + dx * k, a[1] + dy * k])
}

/// A piece's grain line, an arrowhead at each end; the ends show as
/// handles while the piece is selected.
fn grain(mut shape: Shape, plan: Plan, piece: &clothes3d_core::model::Piece, selected: bool, chosen: bool) -> Shape {
    let g = piece.grain_line();
    let (a, b) = (plan.to_screen(g.start), plan.to_screen(g.end));
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let len = dx.hypot(dy);
    if len < 12.0 {
        return shape;
    }
    let color = if chosen { theme::accent() } else { theme::muted() };
    let width = if chosen { 1.8 } else { 1.2 };
    shape = shape.line(a, b, width, LineCap::Round, color);
    let (ux, uy) = (dx / len, dy / len);
    // Each head points out along the line, its barbs 7 points back at ±25°.
    for (tip, sx, sy) in [(b, ux, uy), (a, -ux, -uy)] {
        for side in [-1.0f32, 1.0] {
            let (sin, cos) = (25f32.to_radians() * side).sin_cos();
            let (bx, by) = (-(sx * cos - sy * sin), -(sx * sin + sy * cos));
            shape = shape.line(tip, [tip[0] + bx * 7.0, tip[1] + by * 7.0], width, LineCap::Round, color);
        }
        if selected {
            shape = shape.fill(circle(tip, 3.0), color);
        }
    }
    shape
}

pub fn seams_version(s: &State, pane: usize, plan: Plan) -> impl Hash {
    // Seams run along any piece's edges, so any change to the pattern counts.
    (
        s.pattern_revision(),
        &s.sel.seams,
        (s.sel.line, s.spread_pivot),
        hover_key(s, pane).filter(|h| h.0 == 6),
        s.seam_hover,
        s.tool.sewing(),
        plan_bits(plan),
    )
}

/// The spread pivot of a selected line, then every seam.
pub fn seams_layer(s: &State, pane: usize, plan: Plan) -> Shape {
    let pattern = &s.pattern;
    let sewing = s.tool.sewing();
    let at = |p: Vec2| plan.to_screen(p);
    let mut shape = spread_pivot(s, plan, Shape::new());
    for (si, seam) in pattern.seams.iter().enumerate() {
        let chosen = s.sel.seams.contains(&si);
        let hot = s.hover == Some((pane, Hit::Seam(si)));
        let width = if chosen { 5.0 } else if hot || sewing { 3.5 } else { 2.5 };
        // Pointed at in the inspector: a glow under both sides.
        if s.seam_hover == Some(si) {
            for side in seam.spans() {
                let pts: Vec<[f32; 2]> = side.polyline(&pattern.pieces).into_iter().map(at).collect();
                shape = shape.stroke(pts, width + 9.0, theme::with_alpha(theme::seam(si), 0.35));
            }
        }
        for side in seam.spans() {
            if sewing || chosen {
                shape = crate::sew::span(shape, &pattern.pieces, plan, &side, width, theme::seam(si));
            } else {
                let pts: Vec<[f32; 2]> = side.polyline(&pattern.pieces).into_iter().map(at).collect();
                shape = shape.stroke(pts, width, theme::seam(si));
            }
        }
    }
    shape
}

/// The handles piece `pi` shows: of selected points, of selected edges'
/// ends, and of their mirror images (which may be on another piece).
fn handles_on(s: &State, pi: usize) -> Vec<PointRef> {
    handle_points(s).into_iter().filter(|r| r.piece == pi).collect()
}

pub fn points_version(s: &State, pane: usize, pi: usize, plan: Plan) -> impl Hash {
    let hover = hover_key(s, pane).filter(|h| matches!(h.0, 0 | 1) && h.1 == pi);
    (
        s.piece_revision(pi),
        s.sel.piece == Some(pi),
        s.sel.points.iter().filter(|r| r.piece == pi).collect::<Vec<_>>(),
        handles_on(s, pi),
        hover,
        s.tool.sewing(),
        plan_bits(plan),
    )
}

/// Piece `pi`'s points and handles (none while sewing).
pub fn points_layer(s: &State, pane: usize, pi: usize, plan: Plan) -> Shape {
    let mut shape = Shape::new();
    let Some(piece) = s.pattern.pieces.get(pi) else { return shape };
    if s.tool.sewing() {
        return shape;
    }
    let at = |p: Vec2| plan.to_screen(p);
    let hovered = |h: Hit| s.hover == Some((pane, h));
    let on_selected = s.sel.piece == Some(pi);
    let outline = piece.points.iter().enumerate().map(|(i, p)| (PointRef { piece: pi, line: None, point: i }, p));
    let lines = piece.internals.iter().enumerate()
        .flat_map(|(li, line)| line.points.iter().enumerate().map(move |(i, p)| (PointRef { piece: pi, line: Some(li), point: i }, p)));
    for (r, p) in outline.chain(lines) {
        let chosen = s.sel.points.contains(&r);
        let size = if r.line.is_some() { 2.6 } else { 3.5 } + if on_selected { 1.0 } else { 0.0 };
        let size = if hovered(Hit::Point(r)) { size + 1.5 } else { size };
        let stroke = if on_selected || chosen { theme::accent() } else { theme::muted() };
        let fill = if chosen { theme::accent() } else { theme::table() };
        shape = point(shape, at(p.pos), p.kind, size, fill, stroke);
    }
    for r in handles_on(s, pi) {
        let path = r.path(&s.pattern);
        let pos = path.points()[r.point].pos;
        let (hin, hout) = path.visible_handles(r.point);
        for (h, side) in [(hin, HandleSide::In), (hout, HandleSide::Out)] {
            let Some(h) = h else { continue };
            let (a, b) = (at(pos), at(pos + h));
            shape = shape.line(a, b, 1.0, LineCap::Butt, theme::accent());
            let r = if hovered(Hit::Handle(r, side)) { 4.5 } else { 3.0 };
            shape = shape.fill(circle(b, r), theme::accent());
        }
    }
    shape
}

/// Every layer, bottom first, as a pane draws them: for timing and tests.
#[cfg(test)]
pub fn base(s: &State, pane: usize, plan: Plan, size: [f32; 2]) -> Vec<Shape> {
    let mut layers = vec![grid(s, plan, size)];
    let n = s.pattern.pieces.len();
    layers.extend((0..n).map(|pi| piece_layer(s, pi, plan)));
    layers.push(seams_layer(s, pane, plan));
    layers.extend((0..n).map(|pi| points_layer(s, pane, pi, plan)));
    layers
}

/// What's drawn over [`base`] while working: the hovered edge or line,
/// tool previews, the point a drag is snapping onto, and the marquee.
pub fn overlay(s: &State, pane: usize, plan: Plan) -> Shape {
    let at = |p: Vec2| plan.to_screen(p);
    let mut shape = hovered_path(s, pane, plan, Shape::new());
    shape = crate::tools::preview(s, pane, plan, shape);
    if let Some(r) = s.snapped {
        shape = shape.stroke_with(circle(at(r.get(&s.pattern).pos), 8.0), true, 1.5, LineCap::Round, theme::accent());
    }
    if let Some(EditDrag::Marquee { start, end, .. }) = &s.drag
        && s.active == pane
    {
        let rect = vec![*start, [end[0], start[1]], *end, [start[0], end[1]]];
        shape = shape.fill(rect.clone(), theme::with_alpha(theme::accent(), 0.1)).stroke_with(rect, true, 1.0, LineCap::Butt, theme::accent());
    }
    shape
}

/// The hovered edge (not while sewing) or internal line, unless already
/// drawn selected: here rather than in its piece's layer, so pointing about
/// a big piece doesn't draw it all again.
fn hovered_path(s: &State, pane: usize, plan: Plan, shape: Shape) -> Shape {
    let at = |p: Vec2| plan.to_screen(p);
    match s.hover {
        Some((p, Hit::Segment(pi, seg, _))) if p == pane && !s.tool.sewing() && !s.sel.segments.contains(&(pi, seg)) => {
            let Some(piece) = s.pattern.pieces.get(pi).filter(|piece| seg < piece.segment_count()) else { return shape };
            let pts: Vec<[f32; 2]> = piece.flatten_segment(seg).into_iter().map(at).collect();
            shape.stroke_with(pts, false, 3.0, LineCap::Round, theme::with_alpha(theme::accent(), 0.5))
        }
        Some((p, Hit::Notch(pi, i))) if p == pane && s.sel.notch != Some((pi, i)) => {
            let Some(piece) = s.pattern.pieces.get(pi).filter(|piece| i < piece.notches.len()) else { return shape };
            let (a, b) = piece.notch_cut(piece.notches[i].at);
            let (a, b) = notch_on_screen(at(a), at(b));
            shape.line(a, b, 3.0, LineCap::Round, theme::with_alpha(theme::accent(), 0.6))
        }
        Some((p, Hit::Grain(pi, end))) if p == pane => {
            let Some(piece) = s.pattern.pieces.get(pi) else { return shape };
            let g = piece.grain_line();
            shape.stroke_with(circle(at(if end == 0 { g.start } else { g.end }), 6.0), true, 1.5, LineCap::Round, theme::accent())
        }
        Some((p, Hit::Line(pi, li))) if p == pane && s.sel.line != Some((pi, li)) => {
            let Some(line) = s.pattern.pieces.get(pi).and_then(|piece| piece.internals.get(li)) else { return shape };
            let pts: Vec<[f32; 2]> = line.flatten().into_iter().map(at).collect();
            shape.stroke_with(pts, line.closed, 2.0, LineCap::Round, theme::ink())
        }
        _ => shape,
    }
}

/// The pivot end of the selected line, while its card offers spreading.
fn spread_pivot(s: &State, plan: Plan, shape: Shape) -> Shape {
    let Some((pi, li)) = s.sel.line else { return shape };
    let Some(line) = s.pattern.pieces.get(pi).and_then(|p| p.internals.get(li)) else { return shape };
    if line.closed || line.anchors.iter().any(Option::is_none) || line.points.len() < 2 {
        return shape;
    }
    let end = if s.spread_pivot == 0 { 0 } else { line.points.len() - 1 };
    let c = plan.to_screen(line.points[end].pos);
    shape.fill(circle(c, 5.0), theme::ink()).fill(circle(c, 2.2), theme::table())
}

/// A length label: which edge, where its centre sits, its text and ink.
pub struct LengthLabel {
    pub edge: (usize, usize),
    pub at: [f32; 2],
    pub text: String,
    pub ink: Color,
}

/// Length labels for every edge with lengths on,
/// otherwise for the selected edges and the edges beside selected points.
/// Each sits just outside its edge, clear of the line; where labels would
/// overlap only the first is kept, those of picked edges before the rest.
pub fn length_labels(s: &State, plan: Plan, size: [f32; 2]) -> Vec<LengthLabel> {
    let mut all = candidate_labels(s, plan, size);
    // Picked edges' labels claim their place first (a stable sort keeps the order otherwise).
    all.sort_by_key(|l| l.ink != theme::accent());
    let mut kept: Vec<LengthLabel> = Vec::new();
    for label in all {
        if !kept.iter().any(|k| overlaps(k, &label)) {
            kept.push(label);
            if kept.len() >= MAX_LABELS {
                break;
            }
        }
    }
    kept
}

/// At most this many labels show; past it they'd only clutter.
const MAX_LABELS: usize = 300;

/// Whether two labels' tags would touch, with a little air between them.
fn overlaps(a: &LengthLabel, b: &LengthLabel) -> bool {
    const AIR: f32 = 2.0;
    let ([aw, ah], [bw, bh]) = (tag_size(&a.text), tag_size(&b.text));
    (a.at[0] - b.at[0]).abs() * 2.0 < aw + bw + AIR * 2.0 && (a.at[1] - b.at[1]).abs() * 2.0 < ah + bh + AIR * 2.0
}

/// Every label [`length_labels`] might show, before thinning.
fn candidate_labels(s: &State, plan: Plan, size: [f32; 2]) -> Vec<LengthLabel> {
    let u = s.settings.lengths();
    let mut out = Vec::new();
    for (pi, piece) in s.pattern.pieces.iter().enumerate() {
        // Most pieces show none: nothing of theirs is selected.
        if !s.settings.show_lengths && !s.sel.segments.iter().any(|e| e.0 == pi) && !s.sel.points.iter().any(|r| r.piece == pi && r.line.is_none()) {
            continue;
        }
        let n = piece.segment_count();
        // Outward is to the right of travel on a counter-clockwise outline (Y up).
        let side = if piece.closed && piece.area() < 0.0 { -1.0 } else { 1.0 };
        for seg in 0..n {
            let picked = s.sel.segments.contains(&(pi, seg)) || near_selected_point(s, pi, seg, n, piece.closed);
            if !s.settings.show_lengths && !picked {
                continue;
            }
            let mid = piece.eval_segment(seg, 0.5);
            let p = plan.to_screen(mid);
            if p[0] < -60.0 || p[1] < -30.0 || p[0] > size[0] + 60.0 || p[1] > size[1] + 30.0 {
                continue;
            }
            let t = piece.eval_segment(seg, 0.55) - piece.eval_segment(seg, 0.45);
            let len = t.x.hypot(t.y);
            // Screen Y runs down, so the outward normal's Y flips.
            let nrm = if len > 1e-9 { [(t.y * side / len) as f32, (t.x * side / len) as f32] } else { [0.0, -1.0] };
            let label = u.format(piece.segment_length(seg));
            let [w, h] = tag_size(&label);
            // Far enough along the normal that the box clears the line.
            let d = nrm[0].abs() * w / 2.0 + nrm[1].abs() * h / 2.0 + 4.0;
            let ink = if picked { theme::accent() } else { theme::muted() };
            out.push(LengthLabel { edge: (pi, seg), at: [p[0] + nrm[0] * d, p[1] + nrm[1] * d], text: label, ink });
        }
    }
    out
}

/// Whether outline segment `seg` of piece `pi` (of `n`) starts or ends at
/// a selected point.
fn near_selected_point(s: &State, pi: usize, seg: usize, n: usize, closed: bool) -> bool {
    s.sel.points.iter().any(|r| r.piece == pi && r.line.is_none() && (r.point == seg || (closed && (r.point + n - 1) % n == seg) || (!closed && r.point == seg + 1)))
}

/// A length tag's size in points: [`crate::MONO_SMALL`] digits plus padding.
pub fn tag_size(label: &str) -> [f32; 2] {
    [label.chars().count() as f32 * 6.6 + 10.0, 18.0]
}

/// How far (points) a fill's simplified edge may stray from the outline.
/// Under the outline's stroke, a quarter point doesn't show.
const FILL_TOLERANCE: f32 = 0.25;
/// The same for outline strokes, a tenth of a point, well under a pixel.
const STROKE_TOLERANCE: f32 = 0.1;

/// `points` (a closed polygon) with every vertex dropped that lies within
/// `tolerance` of the line its neighbours keep (Douglas–Peucker).
pub fn simplify(points: &[[f32; 2]], tolerance: f32) -> Vec<[f32; 2]> {
    let n = points.len();
    if n <= 4 {
        return points.to_vec();
    }
    // Split the ring at the vertex farthest from the first, so each half is an open run.
    let far = (1..n).max_by(|&a, &b| dist2(points[0], points[a]).total_cmp(&dist2(points[0], points[b]))).unwrap();
    let mut keep = vec![false; n];
    (keep[0], keep[far]) = (true, true);
    let mut stack = vec![(0, far), (far, n)];
    while let Some((a, b)) = stack.pop() {
        let (pa, pb) = (points[a], points[b % n]);
        let worst = (a + 1..b).map(|i| (i, off_line(points[i], pa, pb))).max_by(|x, y| x.1.total_cmp(&y.1));
        if let Some((i, d)) = worst
            && d > tolerance
        {
            keep[i] = true;
            stack.extend([(a, i), (i, b)]);
        }
    }
    points.iter().zip(keep).filter_map(|(&p, k)| k.then_some(p)).collect()
}

fn dist2(a: [f32; 2], b: [f32; 2]) -> f32 {
    (a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)
}

/// Distance from `p` to the line through `a` and `b`.
fn off_line(p: [f32; 2], a: [f32; 2], b: [f32; 2]) -> f32 {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let len = dx.hypot(dy);
    if len < 1e-6 {
        return dist2(p, a).sqrt();
    }
    ((p[0] - a[0]) * dy - (p[1] - a[1]) * dx).abs() / len
}

/// A point marker `r` points across: a diamond for a corner, a circle for a
/// smooth point.
fn point(shape: Shape, c: [f32; 2], kind: PointKind, r: f32, fill: Color, stroke: Color) -> Shape {
    let outline = match kind {
        PointKind::Turn => vec![[c[0], c[1] - r], [c[0] + r, c[1]], [c[0], c[1] + r], [c[0] - r, c[1]]],
        PointKind::Curve => circle(c, r * 0.85),
    };
    shape.fill(outline.clone(), fill).stroke_with(outline, true, 1.5, LineCap::Round, stroke)
}

fn circle(c: [f32; 2], r: f32) -> Vec<[f32; 2]> {
    (0..12).map(|i| {
        let a = std::f32::consts::TAU * i as f32 / 12.0;
        [c[0] + r * a.cos(), c[1] + r * a.sin()]
    }).collect()
}

/// Grid lines at the units' nice steps, the coarser ones brighter.
pub fn grid(s: &State, plan: Plan, [w, h]: [f32; 2]) -> Shape {
    let mut shape = Shape::new();
    let (step, major) = s.settings.units.grid_steps(plan.zoom, 8.0);
    let lo = plan.to_world([0.0, h]);
    let hi = plan.to_world([w, 0.0]);
    if (hi.x - lo.x) / step > 400.0 {
        return shape;
    }
    let is_major = |v: f64| ((v / major).round() * major - v).abs() < step * 0.01;
    let mut x = (lo.x / step).floor() * step;
    while x <= hi.x {
        let sx = plan.to_screen(Vec2::new(x, 0.0))[0];
        shape = shape.line([sx, 0.0], [sx, h], 1.0, LineCap::Butt, if is_major(x) { theme::grid_major() } else { theme::grid_minor() });
        x += step;
    }
    let mut y = (lo.y / step).floor() * step;
    while y <= hi.y {
        let sy = plan.to_screen(Vec2::new(0.0, y))[1];
        shape = shape.line([0.0, sy], [w, sy], 1.0, LineCap::Butt, if is_major(y) { theme::grid_major() } else { theme::grid_minor() });
        y += step;
    }
    shape
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn screen_and_world_round_trip_and_zoom_keeps_the_anchor() {
        let mut plan = Plan { top_left: Vec2::new(-20.0, 300.0), zoom: 1.5 };
        let p = Vec2::new(42.0, 17.0);
        let back = plan.to_world(plan.to_screen(p));
        assert!((back - p).length() < 1e-4);
        let anchor = [120.0, 80.0];
        let under = plan.to_world(anchor);
        plan.zoom_at(anchor, 2.0);
        assert!((plan.to_world(anchor) - under).length() < 1e-4);
    }

    #[test]
    fn simplifying_keeps_corners_and_stays_within_tolerance() {
        let circle: Vec<[f32; 2]> = (0..1280)
            .map(|i| {
                let a = std::f32::consts::TAU * i as f32 / 1280.0;
                [40.0 * a.cos(), 40.0 * a.sin()]
            })
            .collect();
        let fewer = simplify(&circle, 0.25);
        assert!(fewer.len() < 60, "{} points", fewer.len());
        for p in &circle {
            let near = (0..fewer.len()).map(|i| {
                let (a, b) = (fewer[i], fewer[(i + 1) % fewer.len()]);
                let t = (((p[0] - a[0]) * (b[0] - a[0]) + (p[1] - a[1]) * (b[1] - a[1])) / dist2(a, b)).clamp(0.0, 1.0);
                dist2(*p, [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]).sqrt()
            });
            assert!(near.fold(f32::MAX, f32::min) <= 0.26);
        }
        let square = [[0.0, 0.0], [5.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0], [0.0, 5.0]];
        assert_eq!(simplify(&square, 0.25), [[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]]);
    }
}
