//! Editing the pattern in a 2D pane: what's selected, picking points,
//! Bézier handles, edges, internal lines, drill holes and pieces, snapping,
//! and the drags that move them. Edits go through the core's calls
//! (`CurveEdit::set_handle`, `Pattern::transform_piece`), and every change is mirrored onto linked symmetric pieces
//! (`Pattern::mirror_changes`) as it happens.

use clothes3d_core::curves::{CurveEdit, HandleSide};
use clothes3d_core::model::{Isometry, Pattern, Point, Polycurve, Vec2};
use rune::{Drag, MagnifyEvent, Phase, PointerButton, PointerEvent, Tx, WheelEvent};

use crate::State;
use crate::plan::Plan;
use crate::tools::{self, Tool};

/// How close (points) the pointer must be to pick a point, handle or edge,
/// or to snap onto a point.
pub const PICK: f32 = 7.0;

/// A point on a piece's outline (`line: None`) or on one of its internal lines.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PointRef {
    pub piece: usize,
    pub line: Option<usize>,
    pub point: usize,
}

impl PointRef {
    pub fn path(self, pattern: &Pattern) -> &dyn Polycurve {
        let piece = &pattern.pieces[self.piece];
        match self.line {
            Some(li) => &piece.internals[li],
            None => piece,
        }
    }

    pub fn path_mut(self, pattern: &mut Pattern) -> &mut dyn Polycurve {
        let piece = &mut pattern.pieces[self.piece];
        match self.line {
            Some(li) => &mut piece.internals[li],
            None => piece,
        }
    }

    pub fn get(self, pattern: &Pattern) -> &Point {
        &self.path(pattern).points()[self.point]
    }

    /// Whether this still names a point of `pattern`.
    pub fn exists(self, pattern: &Pattern) -> bool {
        pattern.pieces.get(self.piece).is_some_and(|p| match self.line {
            Some(li) => p.internals.get(li).is_some_and(|l| self.point < l.points.len()),
            None => self.point < p.points.len(),
        })
    }
}

/// Every point of the pattern, outlines then internal lines, piece by piece.
pub fn all_points(pattern: &Pattern) -> impl Iterator<Item = (PointRef, &Point)> {
    pattern.pieces.iter().enumerate().flat_map(|(pi, piece)| {
        let outline = piece.points.iter().enumerate().map(move |(i, p)| (PointRef { piece: pi, line: None, point: i }, p));
        let lines = piece.internals.iter().enumerate().flat_map(move |(li, line)| {
            line.points.iter().enumerate().map(move |(i, p)| (PointRef { piece: pi, line: Some(li), point: i }, p))
        });
        outline.chain(lines)
    })
}

/// What's under the pointer, in picking order.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Hit {
    Handle(PointRef, HandleSide),
    Point(PointRef),
    /// Drill hole `(piece, hole)`.
    Hole(usize, usize),
    /// Notch `(piece, notch)`.
    Notch(usize, usize),
    /// An end (0 start, 1 end) of a selected piece's grain line.
    Grain(usize, usize),
    /// Outline segment `seg` of a piece, at parameter `t`.
    Segment(usize, usize, f64),
    /// Internal line `li` of a piece.
    Line(usize, usize),
    Piece(usize),
    /// A seam, with the seam selection tool.
    Seam(usize),
}

/// What's selected. The most specific part shows in the inspector.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Selection {
    pub piece: Option<usize>,
    pub points: Vec<PointRef>,
    /// Outline segments `(piece, seg)`.
    pub segments: Vec<(usize, usize)>,
    /// Internal line `(piece, line)`.
    pub line: Option<(usize, usize)>,
    /// Drill hole `(piece, hole)`.
    pub hole: Option<(usize, usize)>,
    /// Notch `(piece, notch)`.
    pub notch: Option<(usize, usize)>,
    /// The piece whose grain line is selected.
    pub grain: Option<usize>,
    pub seams: Vec<usize>,
}

fn toggle_in<T: PartialEq>(list: &mut Vec<T>, item: T, additive: bool) {
    match list.iter().position(|x| *x == item) {
        Some(i) if additive => drop(list.remove(i)),
        Some(_) => {}
        None => list.push(item),
    }
}

impl Selection {
    pub fn clear(&mut self) {
        *self = Selection::default();
    }

    pub fn is_empty(&self) -> bool {
        *self == Selection::default()
    }

    pub fn piece(pi: usize) -> Self {
        Selection { piece: Some(pi), ..Selection::default() }
    }

    /// Select point `r`; `additive` (Shift) toggles it in the selection instead.
    pub fn select_point(&mut self, r: PointRef, additive: bool) {
        if !additive {
            self.clear();
        }
        self.seams.clear();
        toggle_in(&mut self.points, r, additive);
        self.piece = Some(r.piece);
    }

    pub fn select_segment(&mut self, pi: usize, seg: usize, additive: bool) {
        if !additive {
            self.clear();
        }
        self.seams.clear();
        toggle_in(&mut self.segments, (pi, seg), additive);
        self.piece = Some(pi);
    }

    pub fn select_line(&mut self, pi: usize, li: usize) {
        *self = Selection { line: Some((pi, li)), ..Selection::piece(pi) };
    }

    pub fn select_hole(&mut self, pi: usize, h: usize) {
        *self = Selection { hole: Some((pi, h)), ..Selection::piece(pi) };
    }

    pub fn select_notch(&mut self, pi: usize, i: usize) {
        *self = Selection { notch: Some((pi, i)), ..Selection::piece(pi) };
    }

    pub fn select_grain(&mut self, pi: usize) {
        *self = Selection { grain: Some(pi), ..Selection::piece(pi) };
    }

    pub fn select_seam(&mut self, i: usize, additive: bool) {
        let mut seams = if additive { std::mem::take(&mut self.seams) } else { Vec::new() };
        toggle_in(&mut seams, i, additive);
        *self = Selection { seams, ..Selection::default() };
    }

    pub fn single_point(&self) -> Option<PointRef> {
        match self.points[..] {
            [r] => Some(r),
            _ => None,
        }
    }

    /// The one selected segment, if exactly one segment and no points are selected.
    pub fn single_segment(&self) -> Option<(usize, usize)> {
        match self.segments[..] {
            [s] if self.points.is_empty() => Some(s),
            _ => None,
        }
    }

    /// Drop anything an edit (undo, delete, a tool) left dangling.
    pub fn validate(&mut self, pattern: &Pattern) {
        let pieces = &pattern.pieces;
        self.points.retain(|r| r.exists(pattern));
        self.segments.retain(|&(pi, seg)| pieces.get(pi).is_some_and(|p| seg < p.segment_count()));
        self.line = self.line.filter(|&(pi, li)| pieces.get(pi).is_some_and(|p| li < p.internals.len()));
        self.hole = self.hole.filter(|&(pi, h)| pieces.get(pi).is_some_and(|p| h < p.drill_holes.len()));
        self.notch = self.notch.filter(|&(pi, i)| pieces.get(pi).is_some_and(|p| i < p.notches.len()));
        self.grain = self.grain.filter(|&pi| pieces.get(pi).is_some_and(|p| p.closed));
        self.seams.retain(|&i| i < pattern.seams.len());
        self.piece = self.piece.filter(|&pi| pi < pieces.len());
    }
}

/// A drag in progress on a pattern pane.
#[derive(Clone, Debug)]
pub enum EditDrag {
    /// Selected points, moved together by the grabbed point's snapped offset.
    Points { grabbed: PointRef, original: Vec<(PointRef, Vec2)> },
    Handle { point: PointRef, side: HandleSide },
    Hole { piece: usize, hole: usize },
    /// Sliding a notch along its outline (its matches follow).
    Notch { piece: usize, notch: usize },
    /// Moving one end of a grain line.
    Grain { piece: usize, end: usize },
    /// Bending a segment: the curve point at `t` follows the pointer, from
    /// the segment's handles when the drag began.
    Bend { piece: usize, seg: usize, t: f64, grab: Vec2, start: (Vec2, Vec2) },
    Piece { piece: usize, start: Vec2, moved: Vec2 },
    /// A selection rectangle, corners in the pane's local points.
    Marquee { start: [f32; 2], end: [f32; 2], additive: bool },
    /// Panning; the pointer travel already applied.
    Pan { seen: [f32; 2] },
}

pub fn distance(a: [f32; 2], b: [f32; 2]) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

/// Points whose handles are shown and draggable: the selected points, the
/// ends of selected segments, and their mirror images on linked pieces.
pub fn handle_points(s: &State) -> Vec<PointRef> {
    let mut out = s.sel.points.clone();
    for &(pi, seg) in &s.sel.segments {
        let (a, b) = s.pattern.pieces[pi].segment_ends(seg);
        for point in [a, b] {
            let r = PointRef { piece: pi, line: None, point };
            if !out.contains(&r) {
                out.push(r);
            }
        }
    }
    for r in out.clone().into_iter().filter(|r| r.line.is_none()) {
        for (piece, point) in s.pattern.mirror_images(r.piece, r.point) {
            let m = PointRef { piece, line: None, point };
            if !out.contains(&m) {
                out.push(m);
            }
        }
    }
    out
}

pub fn pick(s: &State, plan: Plan, at: [f32; 2]) -> Option<Hit> {
    let pattern = &s.pattern;
    for r in handle_points(s) {
        let path = r.path(pattern);
        let pos = path.points()[r.point].pos;
        let (hin, hout) = path.visible_handles(r.point);
        for (h, side) in [(hout, HandleSide::Out), (hin, HandleSide::In)] {
            if let Some(h) = h
                && distance(plan.to_screen(pos + h), at) <= PICK
            {
                return Some(Hit::Handle(r, side));
            }
        }
    }
    if let Some(hit) = pick_grain(s, plan, at) {
        return Some(hit);
    }
    if let Some(r) = pick_point(pattern, plan, at, None) {
        return Some(Hit::Point(r));
    }
    if let Some((pi, h)) = pick_hole(pattern, plan, at) {
        return Some(Hit::Hole(pi, h));
    }
    if let Some((pi, i)) = pick_notch(pattern, plan, at) {
        return Some(Hit::Notch(pi, i));
    }
    if let Some((pi, seg, t, _)) = pick_outline(pattern, plan, at) {
        return Some(Hit::Segment(pi, seg, t));
    }
    if let Some((pi, li, ..)) = pick_internal(pattern, plan, at) {
        return Some(Hit::Line(pi, li));
    }
    crate::plan::piece_at(pattern, plan.to_world(at)).map(Hit::Piece)
}

/// The nearest point within reach of `at`, other than those in `skip`.
pub fn pick_point(pattern: &Pattern, plan: Plan, at: [f32; 2], skip: Option<&[(PointRef, Vec2)]>) -> Option<PointRef> {
    let mut best: Option<(PointRef, f32)> = None;
    for (r, p) in all_points(pattern) {
        if skip.is_some_and(|s| s.iter().any(|(q, _)| *q == r)) {
            continue;
        }
        let d = distance(plan.to_screen(p.pos), at);
        if d <= PICK && best.is_none_or(|b| d < b.1) {
            best = Some((r, d));
        }
    }
    best.map(|b| b.0)
}

/// The ends of the selected piece's grain line (only a selected piece's
/// can be picked: elsewhere a press on its middle moves the piece).
fn pick_grain(s: &State, plan: Plan, at: [f32; 2]) -> Option<Hit> {
    let pi = s.sel.piece.filter(|_| !s.tool.sewing())?;
    let piece = s.pattern.pieces.get(pi).filter(|p| p.closed)?;
    let g = piece.grain_line();
    [g.start, g.end].into_iter().position(|e| distance(plan.to_screen(e), at) <= PICK).map(|end| Hit::Grain(pi, end))
}

/// The notch within reach of `at`: near its point on the outline or its cut.
pub fn pick_notch(pattern: &Pattern, plan: Plan, at: [f32; 2]) -> Option<(usize, usize)> {
    pattern.pieces.iter().enumerate().find_map(|(pi, p)| {
        (0..p.notches.len()).find(|&i| {
            let (a, b) = p.notch_cut(p.notches[i].at);
            let (a, b, c) = (plan.to_screen(a), plan.to_screen(b), plan.to_screen(p.eval_pos(p.notches[i].at)));
            distance(c, at) <= PICK || distance(a, at) <= PICK * 0.7 || distance(b, at) <= PICK * 0.7
        }).map(|i| (pi, i))
    })
}

pub fn pick_hole(pattern: &Pattern, plan: Plan, at: [f32; 2]) -> Option<(usize, usize)> {
    pattern.pieces.iter().enumerate().find_map(|(pi, p)| {
        p.drill_holes.iter().position(|&h| distance(plan.to_screen(h), at) <= PICK).map(|h| (pi, h))
    })
}

/// The closest outline position within reach of `at`: `(piece, segment, t, pos)`.
pub fn pick_outline(pattern: &Pattern, plan: Plan, at: [f32; 2]) -> Option<(usize, usize, f64, Vec2)> {
    let w = plan.to_world(at);
    let max = f64::from(PICK) / plan.zoom;
    pattern.pieces.iter().enumerate()
        .filter_map(|(pi, p)| p.closest_on_outline(w).map(|c| (pi, c)))
        .filter(|(_, c)| c.3 <= max)
        .min_by(|a, b| a.1.3.total_cmp(&b.1.3))
        .map(|(pi, (seg, t, pos, _))| (pi, seg, t, pos))
}

/// The closest internal line position within reach: `(piece, line, segment, t)`.
pub fn pick_internal(pattern: &Pattern, plan: Plan, at: [f32; 2]) -> Option<(usize, usize, usize, f64)> {
    let w = plan.to_world(at);
    let max = f64::from(PICK) / plan.zoom;
    pattern.pieces.iter().enumerate()
        .flat_map(|(pi, p)| p.internals.iter().enumerate().map(move |(li, line)| (pi, li, line)))
        .filter_map(|(pi, li, line)| line.closest_on_outline(w).map(|c| (pi, li, c)))
        .filter(|(.., c)| c.3 <= max)
        .min_by(|a, b| a.2.3.total_cmp(&b.2.3))
        .map(|(pi, li, (seg, t, ..))| (pi, li, seg, t))
}

/// Round `v` to the grid when grid snapping is on.
pub fn grid(s: &State, v: Vec2) -> Vec2 {
    let step = s.settings.snap_step;
    if s.settings.snap_grid && step > 0.0 {
        Vec2::new((v.x / step).round() * step, (v.y / step).round() * step)
    } else {
        v
    }
}

/// Where a point dragged to `at` lands: on a point within reach (not one
/// being dragged) when point snapping is on, else on the grid. `line`
/// points (internal lines) can also land on an outline.
pub fn snap(s: &State, plan: Plan, at: [f32; 2], dragged: &[(PointRef, Vec2)], line: bool) -> (Vec2, Option<PointRef>) {
    if s.settings.snap_points
        && let Some(r) = pick_point(&s.pattern, plan, at, Some(dragged))
    {
        return (r.get(&s.pattern).pos, Some(r));
    }
    if line && let Some((.., pos)) = pick_outline(&s.pattern, plan, at) {
        return (pos, None);
    }
    (grid(s, plan.to_world(at)), None)
}

/// Mirrors the edit since `before` onto linked symmetric pieces and lets
/// internal lines follow their anchors, as the edit happens.
fn mirror(s: &mut State, before: &Pattern, focus: Option<PointRef>) {
    let focus = focus.filter(|r| r.line.is_none()).map(|r| (r.piece, r.point));
    s.pattern.mirror_changes(before, focus);
    s.pattern.follow_anchors(before);
}

/// A press and drag on a pattern pane: the active tool's, or Select's
/// handle, point, hole, edge, piece or marquee. Middle drag pans.
pub fn pane_drag(pane: usize) -> impl Fn(&mut State, &mut Drag, &mut Tx) {
    move |s, d, tx| {
        s.active = pane;
        let mut plan = s.plan(pane);
        let at = [d.x, d.y];
        if d.phase == Phase::Down {
            // Edits from here on mustn't move the camera: a pane still framing every piece
            // would refit as a piece is drawn.
            s.layout.set_plan(pane, plan);
            s.drag = start(s, plan, at, d.clicks, tx);
            return;
        }
        let Some(drag) = s.drag.clone() else { return };
        let before = s.pattern.clone();
        match drag {
            EditDrag::Pan { seen } => {
                plan.pan(d.dx - seen[0], d.dy - seen[1]);
                s.layout.set_plan(pane, plan);
                s.drag = Some(EditDrag::Pan { seen: [d.dx, d.dy] });
            }
            EditDrag::Marquee { start, additive, .. } => {
                s.drag = Some(EditDrag::Marquee { start, end: at, additive });
            }
            EditDrag::Points { grabbed, ref original } => {
                let from = original.iter().find(|(q, _)| *q == grabbed).map(|&(_, p)| p).unwrap();
                let (to, onto) = snap(s, plan, at, original, grabbed.line.is_some());
                s.snapped = onto;
                let delta = to - from;
                for &(q, o) in original {
                    q.path_mut(&mut s.pattern).points_mut()[q.point].pos = o + delta;
                }
                mirror(s, &before, Some(grabbed));
            }
            EditDrag::Handle { point, side } => {
                let path = point.path_mut(&mut s.pattern);
                let offset = plan.to_world(at) - path.points()[point.point].pos;
                // Alt breaks a smooth point's handles apart.
                path.set_handle(point.point, side, offset, !tx.mods().alt);
                mirror(s, &before, Some(point));
            }
            EditDrag::Hole { piece, hole } => {
                let to = snap(s, plan, at, &[], false).0;
                s.pattern.pieces[piece].drill_holes[hole] = to;
            }
            EditDrag::Notch { piece, notch } => {
                let p = &s.pattern.pieces[piece];
                if let Some((seg, t, ..)) = p.closest_on_outline(plan.to_world(at)) {
                    // Snap to points and middles, not onto other notches.
                    let (to, name) = p.snap_spot(clothes3d_core::sewing::OutlinePos::new(seg, t), f64::from(PICK) / plan.zoom);
                    let to = if name == Some(clothes3d_core::annotate::SpotName::Notch) { clothes3d_core::sewing::OutlinePos::new(seg, t) } else { to };
                    s.pattern.move_notch(piece, notch, to);
                }
            }
            EditDrag::Grain { piece, end } => {
                let to = snap(s, plan, at, &[], false).0;
                let p = &mut s.pattern.pieces[piece];
                let mut g = p.grain_line();
                if end == 0 { g.start = to } else { g.end = to }
                if g.length() > 1.0 {
                    p.grain = Some(g);
                }
                mirror(s, &before, None);
            }
            EditDrag::Bend { piece, seg, t, grab, start } => {
                s.pattern.pieces[piece].bend_segment(seg, t, start, plan.to_world(at) - grab);
                mirror(s, &before, None);
            }
            EditDrag::Piece { piece, start, moved } => {
                let delta = grid(s, plan.to_world(at) - start);
                s.pattern.transform_piece(piece, &Isometry::translation(delta - moved));
                s.drag = Some(EditDrag::Piece { piece, start, moved: delta });
            }
        }
        if d.phase == Phase::Up {
            finish(s, plan, d.cancelled());
        }
    }
}

/// What a press at `at` starts. Tools other than Select and Curve act on
/// the press and start no drag (the seam selector's marquee aside).
fn start(s: &mut State, plan: Plan, at: [f32; 2], clicks: u32, tx: &Tx) -> Option<EditDrag> {
    if tx.button() == PointerButton::Middle {
        return Some(EditDrag::Pan { seen: [0.0; 2] });
    }
    let shift = tx.mods().shift;
    match s.tool {
        Tool::Select | Tool::Curve => {}
        Tool::SelectSeam => {
            return match crate::sew::pick_seam(&s.pattern, plan, at) {
                Some(i) => {
                    s.sel.select_seam(i, shift);
                    None
                }
                None => Some(EditDrag::Marquee { start: at, end: at, additive: shift }),
            };
        }
        Tool::Sew | Tool::SewMany | Tool::Walk => {
            // A click while walking starts picking a new pair of edges.
            s.walk = None;
            crate::sew::press(s, plan, at, tx.mods().alt);
            return None;
        }
        _ => {
            tools::press(s, plan, at, clicks);
            return None;
        }
    }
    if clicks == 2 {
        tools::double_click(s, plan, at);
        return None;
    }
    let drag = select_start(s, plan, at, tx);
    // A move is undone as one step; a press that moves nothing leaves no step.
    if matches!(drag, Some(EditDrag::Points { .. } | EditDrag::Handle { .. } | EditDrag::Hole { .. } | EditDrag::Notch { .. } | EditDrag::Grain { .. } | EditDrag::Bend { .. } | EditDrag::Piece { .. })) {
        s.checkpoint();
    }
    drag
}

fn select_start(s: &mut State, plan: Plan, at: [f32; 2], tx: &Tx) -> Option<EditDrag> {
    let shift = tx.mods().shift;
    // Ctrl forces a selection rectangle, even over a piece.
    let hit = if tx.mods().ctrl { None } else { pick(s, plan, at) };
    let curve = s.tool == Tool::Curve;
    let piece_drag = |pi| EditDrag::Piece { piece: pi, start: plan.to_world(at), moved: Vec2::default() };
    Some(match hit {
        Some(Hit::Handle(point, side)) => EditDrag::Handle { point, side },
        Some(Hit::Point(r)) => {
            // Pressing an unselected point selects it (Shift adds it) first.
            if !s.sel.points.contains(&r) {
                s.sel.select_point(r, shift);
            }
            let original = s.sel.points.iter().map(|&q| (q, q.get(&s.pattern).pos)).collect();
            EditDrag::Points { grabbed: r, original }
        }
        Some(Hit::Hole(piece, hole)) => {
            s.sel.select_hole(piece, hole);
            EditDrag::Hole { piece, hole }
        }
        Some(Hit::Notch(piece, notch)) => {
            s.sel.select_notch(piece, notch);
            EditDrag::Notch { piece, notch }
        }
        Some(Hit::Grain(piece, end)) => {
            s.sel.select_grain(piece);
            EditDrag::Grain { piece, end }
        }
        Some(Hit::Segment(pi, seg, t)) if curve => {
            s.sel.select_segment(pi, seg, false);
            let start = s.pattern.pieces[pi].segment_handles(seg);
            EditDrag::Bend { piece: pi, seg, t, grab: plan.to_world(at), start }
        }
        Some(Hit::Segment(pi, seg, _)) => {
            s.sel.select_segment(pi, seg, shift);
            piece_drag(pi)
        }
        Some(Hit::Line(pi, li)) => {
            s.sel.select_line(pi, li);
            piece_drag(pi)
        }
        Some(Hit::Piece(pi)) if !curve => {
            if s.sel.piece != Some(pi) || !shift {
                s.sel = Selection::piece(pi);
            }
            piece_drag(pi)
        }
        _ => EditDrag::Marquee { start: at, end: at, additive: shift },
    })
}

fn finish(s: &mut State, plan: Plan, cancelled: bool) {
    s.snapped = None;
    match s.drag.take() {
        Some(EditDrag::Marquee { start, end, additive }) if !cancelled => {
            let (lo, hi) = ([start[0].min(end[0]), start[1].min(end[1])], [start[0].max(end[0]), start[1].max(end[1])]);
            let inside = |q: [f32; 2]| (lo[0]..=hi[0]).contains(&q[0]) && (lo[1]..=hi[1]).contains(&q[1]);
            if !additive {
                s.sel.clear();
            }
            if hi[0] - lo[0] < 2.0 && hi[1] - lo[1] < 2.0 {
                return; // a click on empty paper
            }
            if s.tool == Tool::SelectSeam {
                for (i, seam) in s.pattern.seams.iter().enumerate() {
                    let pieces = &s.pattern.pieces;
                    let on = seam.spans().iter().any(|sp| sp.polyline(pieces).into_iter().any(|p| inside(plan.to_screen(p))));
                    if on && !s.sel.seams.contains(&i) {
                        s.sel.seams.push(i);
                    }
                }
                return;
            }
            for (r, p) in all_points(&s.pattern) {
                if inside(plan.to_screen(p.pos)) && !s.sel.points.contains(&r) {
                    s.sel.points.push(r);
                }
            }
            s.sel.piece = s.sel.points.first().map(|r| r.piece);
        }
        Some(EditDrag::Points { grabbed, original }) => {
            if original.len() == 1 {
                tools::join_dropped_end(s, grabbed);
            }
            s.edited();
        }
        Some(EditDrag::Handle { .. } | EditDrag::Hole { .. } | EditDrag::Notch { .. } | EditDrag::Grain { .. } | EditDrag::Bend { .. } | EditDrag::Piece { .. }) => s.edited(),
        _ => {}
    }
}

/// Hover highlight and tool previews; events that change nothing skip the view.
pub fn pane_hover(pane: usize) -> impl Fn(&mut State, PointerEvent, &mut Tx) {
    move |s, e, tx| {
        if s.drag.is_some() {
            return;
        }
        let at = [e.x, e.y];
        let plan = s.plan(pane);
        let hit = match s.tool {
            Tool::SelectSeam => crate::sew::pick_seam(&s.pattern, plan, at).map(Hit::Seam),
            _ => pick(s, plan, at),
        };
        let hover = hit.map(|h| (pane, h));
        // A tool's preview follows the pointer; otherwise only a new hover redraws.
        let moved = tools::previews(s) && s.pointer != Some((pane, at));
        s.pointer = Some((pane, at));
        if hover == s.hover && !moved {
            tx.live_only();
        } else {
            s.hover = hover;
        }
    }
}

/// A mouse wheel zooms about the pointer; a trackpad's precise scroll pans.
pub fn pane_wheel(pane: usize) -> impl Fn(&mut State, WheelEvent, &mut Tx) -> bool {
    move |s, e, _| {
        let mut plan = s.plan(pane);
        if e.precise {
            plan.pan(e.dx, e.dy);
        } else {
            plan.zoom_at([e.x, e.y], f64::from(-e.dy * 0.004).exp());
        }
        s.layout.set_plan(pane, plan);
        true
    }
}

/// A pinch, or Ctrl + wheel off macOS, zooms about the pointer.
pub fn pane_magnify(pane: usize) -> impl Fn(&mut State, MagnifyEvent, &mut Tx) -> bool {
    move |s, e, _| {
        let mut plan = s.plan(pane);
        plan.zoom_at([e.x, e.y], f64::from(1.0 + e.delta));
        s.layout.set_plan(pane, plan);
        true
    }
}
