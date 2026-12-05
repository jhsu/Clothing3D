//! The sewing tools. Free sewing (S) takes four clicks: the start and end of
//! one edge, then of the edge it's sewn to, with the second edge's end
//! snapping to where its length matches the first. M:N sewing (M) picks
//! whole edges for side A, Enter, then side B, Enter, and sews them in
//! proportion to their lengths. Seams are picked by their stitches.

use clothes3d_core::annotate::Tone;
use clothes3d_core::model::{Pattern, Piece, Polycurve, Vec2};
use clothes3d_core::sewing::{EdgeSpan, OutlinePos, Seam, sew_proportionally};
use rune::{LineCap, Shape};

use crate::State;
use crate::edit::{PICK, distance, pick_internal, pick_outline, pick_point};
use crate::plan::Plan;
use crate::theme;
use crate::tools::ring;

/// How close (points) the pointer must come to snap the second edge's end
/// to the matching length.
const MATCH_SNAP: f32 = 12.0;

/// A place to sew from or to: on a piece's outline, or on its internal line
/// with id `line`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SewPos {
    piece: usize,
    line: Option<u32>,
    at: OutlinePos,
}

impl SewPos {
    fn to(self, end: OutlinePos, forward: bool) -> EdgeSpan {
        EdgeSpan { piece: self.piece, line: self.line, start: self.at, end, forward }
    }

    fn path<'a>(&self, pieces: &'a [Piece]) -> Option<&'a dyn Polycurve> {
        self.to(self.at, true).path(pieces)
    }

    fn pos(&self, pieces: &[Piece]) -> Vec2 {
        self.to(self.at, true).eval(pieces, self.at)
    }

    fn same_path(&self, other: &Self) -> bool {
        (self.piece, self.line) == (other.piece, other.line)
    }

    /// This spot on `other`'s path, if it lies on it.
    fn onto(&self, pieces: &[Piece], other: &Self) -> Option<Self> {
        let (seg, t, _, d) = other.path(pieces)?.closest_on_outline(self.pos(pieces))?;
        (d < 1e-4).then_some(Self { at: OutlinePos::new(seg, t), ..*other })
    }
}

/// Progress through free sewing's four clicks.
#[derive(Clone, Copy, Debug, Default)]
pub enum SewState {
    #[default]
    Idle,
    FirstStart(SewPos),
    First(EdgeSpan),
    SecondStart(EdgeSpan, SewPos),
}

/// Edges picked with M:N sewing: whole segments, each directed.
#[derive(Clone, Debug, Default)]
pub struct SewMany {
    pub a: Vec<EdgeSpan>,
    pub b: Vec<EdgeSpan>,
    /// Picking side B.
    pub on_b: bool,
}

impl SewMany {
    pub fn is_empty(&self) -> bool {
        self.a.is_empty() && self.b.is_empty()
    }
}

pub fn hint(s: &State) -> &'static str {
    match s.sew {
        SewState::Idle => "Click where the first edge starts, on an outline or internal line",
        SewState::FirstStart(_) => "Click where the first edge ends",
        SewState::First(_) => "Click where the edge it's sewn to starts",
        SewState::SecondStart(..) => "Click where it ends · it snaps to the matching length (Alt to bypass) · Esc cancels",
    }
}

pub fn many_hint(s: &State) -> &'static str {
    match (s.sew_many.on_b, s.sew_many.a.is_empty(), s.sew_many.b.is_empty()) {
        (false, true, _) => "Click the edges of side A (click again to reverse one)",
        (false, false, _) => "More edges for side A, or Enter to pick side B · Backspace drops the last",
        (true, _, true) => "Click the edges of side B",
        (true, _, false) => "More edges for side B, or Enter to sew · Backspace drops the last · Esc cancels",
    }
}

/// The closest outline or internal line position within reach.
fn pick_path(pattern: &Pattern, plan: Plan, at: [f32; 2]) -> Option<SewPos> {
    let pieces = &pattern.pieces;
    let outline = pick_outline(pattern, plan, at).map(|(pi, seg, t, _)| SewPos { piece: pi, line: None, at: OutlinePos::new(seg, t) });
    let line = pick_internal(pattern, plan, at)
        .map(|(pi, li, seg, t)| SewPos { piece: pi, line: Some(pieces[pi].internals[li].id), at: OutlinePos::new(seg, t) });
    let d = |p: &SewPos| distance(plan.to_screen(p.pos(pieces)), at);
    [outline, line].into_iter().flatten().min_by(|a, b| d(a).total_cmp(&d(b)))
}

/// Where to sew from or to: a point under the pointer, else the nearest path.
fn pick_sew_pos(pattern: &Pattern, plan: Plan, at: [f32; 2]) -> Option<SewPos> {
    let pieces = &pattern.pieces;
    if let Some(r) = pick_point(pattern, plan, at, None) {
        let path = r.path(pattern);
        if path.segment_count() > 0 {
            let line = r.line.map(|li| pieces[r.piece].internals[li].id);
            return Some(SewPos { piece: r.piece, line, at: path.point_pos(r.point) });
        }
    }
    pick_path(pattern, plan, at)
}

/// Ends on `start`'s path where an edge from it would be exactly as long as `a`.
fn matching_ends(pieces: &[Piece], a: &EdgeSpan, start: SewPos) -> Vec<EdgeSpan> {
    let len = a.length(pieces);
    let Some(p) = start.path(pieces) else { return Vec::new() };
    [true, false].into_iter().filter_map(|fw| p.pos_at_distance(start.at, len, fw).map(|end| start.to(end, fw))).collect()
}

/// The edge a click at `at` would complete, and whether it snapped to the matching length.
fn pending_span(s: &State, plan: Plan, at: [f32; 2], no_snap: bool) -> Option<(EdgeSpan, bool)> {
    let (start, first) = match s.sew {
        SewState::FirstStart(p) => (p, None),
        SewState::SecondStart(a, p) => (p, Some(a)),
        _ => return None,
    };
    let pieces = &s.pattern.pieces;
    if let Some(a) = first
        && s.settings.snap_match
        && !no_snap
        && s.tool != crate::tools::Tool::Walk
        && let Some((span, _)) = matching_ends(pieces, &a, start)
            .into_iter()
            .map(|sp| (sp, distance(plan.to_screen(sp.eval(pieces, sp.end)), at)))
            .filter(|(_, d)| *d <= MATCH_SNAP)
            .min_by(|x, y| x.1.total_cmp(&y.1))
    {
        return Some((span, true));
    }
    let end = pick_sew_pos(&s.pattern, plan, at)?;
    let (start, end) = if end.same_path(&start) {
        (start, end)
    } else if let Some(p) = start.onto(pieces, &end) {
        (p, end)
    } else {
        (start, end.onto(pieces, &start)?)
    };
    if (end.pos(pieces) - start.pos(pieces)).length() < 1e-6 {
        return None;
    }
    Some((EdgeSpan::shortest(pieces, start.piece, start.line, start.at, end.at), false))
}

fn segment_span(piece: usize, line: Option<u32>, seg: usize, forward: bool) -> EdgeSpan {
    let span = EdgeSpan { line, piece, start: OutlinePos::new(seg, 0.0), end: OutlinePos::new(seg, 1.0), forward: true };
    if forward { span } else { span.reversed() }
}

fn same_segment(a: &EdgeSpan, b: &EdgeSpan) -> bool {
    (a.piece, a.line) == (b.piece, b.line) && a.start.seg == b.start.seg
}

/// The edge an M:N click would pick: the segment under it, running on from
/// the last edge picked on this side if it joins it, else from the end
/// nearer the click.
fn many_pick(s: &State, plan: Plan, at: [f32; 2]) -> Option<EdgeSpan> {
    let p = pick_path(&s.pattern, plan, at)?;
    let pieces = &s.pattern.pieces;
    let (seg, t) = (p.at.seg, p.at.t);
    let span = segment_span(p.piece, p.line, seg, true);
    let side = if s.sew_many.on_b { &s.sew_many.b } else { &s.sew_many.a };
    let joins = |pos: OutlinePos| {
        side.last()
            .filter(|last| last.piece == p.piece && !same_segment(last, &span))
            .is_some_and(|last| (last.eval(pieces, last.end) - span.eval(pieces, pos)).length() < 1e-6)
    };
    let forward = if joins(OutlinePos::new(seg, 0.0)) {
        true
    } else if joins(OutlinePos::new(seg, 1.0)) {
        false
    } else {
        t < 0.5
    };
    Some(segment_span(p.piece, p.line, seg, forward))
}

/// A press with a sewing tool; Alt skips the matching-length snap.
pub fn press(s: &mut State, plan: Plan, at: [f32; 2], alt: bool) {
    s.pattern.assign_piece_ids();
    if s.tool == crate::tools::Tool::SewMany {
        let Some(span) = many_pick(s, plan, at) else { return };
        let m = &mut s.sew_many;
        let other = if m.on_b { &m.a } else { &m.b };
        if other.iter().any(|o| same_segment(o, &span)) {
            let name = if m.on_b { "A" } else { "B" };
            s.message(format!("That edge is already on side {name}"));
            return;
        }
        let side = if m.on_b { &mut m.b } else { &mut m.a };
        match side.iter_mut().find(|o| same_segment(o, &span)) {
            Some(picked) => *picked = picked.reversed(),
            None => side.push(span),
        }
        return;
    }
    match s.sew {
        SewState::Idle | SewState::First(_) => {
            let Some(p) = pick_sew_pos(&s.pattern, plan, at) else { return };
            s.sew = match s.sew {
                SewState::First(a) => SewState::SecondStart(a, p),
                _ => SewState::FirstStart(p),
            };
        }
        SewState::FirstStart(start) | SewState::SecondStart(_, start) => {
            let Some((span, _)) = pending_span(s, plan, at, alt) else {
                if pick_sew_pos(&s.pattern, plan, at).is_some_and(|p| !p.same_path(&start)) {
                    s.message("The end must be on the same outline or internal line as the start");
                }
                return;
            };
            let SewState::SecondStart(a, _) = s.sew else {
                s.sew = SewState::First(span);
                return;
            };
            if s.tool == crate::tools::Tool::Walk {
                s.sew = SewState::Idle;
                s.walk = Some(crate::walk::Walk::new(a, span));
                s.message("Walking the edges: each span between paired notches is in the inspector");
                return;
            }
            s.checkpoint();
            s.pattern.seams.push(Seam::new(a, span));
            s.sel.select_seam(s.pattern.seams.len() - 1, false);
            let pieces = &s.pattern.pieces;
            let (la, lb) = (a.length(pieces), span.length(pieces));
            let u = s.settings.lengths();
            s.message(format!("Seam created: {} ↔ {} (Δ {})", u.format(la), u.format(lb), u.format(la - lb)));
            s.sew = SewState::Idle;
            s.send_pattern();
        }
    }
}

/// Enter with M:N sewing: on to side B, or sew.
pub fn many_next(s: &mut State) {
    let m = &s.sew_many;
    if !m.on_b {
        s.sew_many.on_b = !m.a.is_empty();
        return;
    }
    let seams = sew_proportionally(&s.pattern.pieces, &m.a, &m.b);
    if seams.is_empty() {
        return;
    }
    let [la, lb] = [&m.a, &m.b].map(|side| side.iter().map(|e| e.length(&s.pattern.pieces)).sum::<f64>());
    s.checkpoint();
    let first = s.pattern.seams.len();
    let count = seams.len();
    s.pattern.seams.extend(seams);
    s.sel.select_seam(first, false);
    let u = s.settings.lengths();
    s.message(format!("{count} seam{} created: {} ↔ {} (Δ {})", if count == 1 { "" } else { "s" }, u.format(la), u.format(lb), u.format(la - lb)));
    s.sew_many = SewMany::default();
    s.send_pattern();
}

/// Backspace with M:N sewing: drop the last edge picked.
pub fn many_back(s: &mut State) {
    let m = &mut s.sew_many;
    if m.on_b && m.b.is_empty() {
        m.on_b = false;
    } else if m.on_b {
        m.b.pop();
    } else {
        m.a.pop();
    }
}

/// The seam whose stitches pass within reach of `at`.
pub fn pick_seam(pattern: &Pattern, plan: Plan, at: [f32; 2]) -> Option<usize> {
    let mut best: Option<(usize, f32)> = None;
    for (i, seam) in pattern.seams.iter().enumerate() {
        for span in seam.spans() {
            let pts: Vec<[f32; 2]> = span.polyline(&pattern.pieces).into_iter().map(|p| plan.to_screen(p)).collect();
            for w in pts.windows(2) {
                let d = to_segment(at, w[0], w[1]);
                if d <= PICK && best.is_none_or(|b| d < b.1) {
                    best = Some((i, d));
                }
            }
        }
    }
    best.map(|b| b.0)
}

fn to_segment(p: [f32; 2], a: [f32; 2], b: [f32; 2]) -> f32 {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let len2 = dx * dx + dy * dy;
    let t = if len2 < 1e-9 { 0.0 } else { (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / len2).clamp(0.0, 1.0) };
    distance(p, [a[0] + dx * t, a[1] + dy * t])
}

/// A span drawn along its path, with an arrowhead where it ends.
pub fn span(shape: Shape, pieces: &[Piece], plan: Plan, sp: &EdgeSpan, width: f32, color: rune::Color) -> Shape {
    let pts: Vec<[f32; 2]> = sp.polyline(pieces).into_iter().map(|p| plan.to_screen(p)).collect();
    let shape = arrowhead(shape, &pts, color);
    shape.stroke_with(pts, false, width, LineCap::Round, color)
}

fn arrowhead(shape: Shape, pts: &[[f32; 2]], color: rune::Color) -> Shape {
    let Some(&tip) = pts.last() else { return shape };
    let dir = pts.windows(2).rev().map(|w| [w[1][0] - w[0][0], w[1][1] - w[0][1]]).find(|d| d[0].hypot(d[1]) > 0.5);
    let Some(d) = dir else { return shape };
    let l = d[0].hypot(d[1]);
    let (ux, uy) = (d[0] / l, d[1] / l);
    let back = [tip[0] - ux * 10.0, tip[1] - uy * 10.0];
    shape.fill(vec![tip, [back[0] - uy * 5.0, back[1] + ux * 5.0], [back[0] + uy * 5.0, back[1] - ux * 5.0]], color)
}

/// The sewing tools' previews: edges picked so far, the edge a click would make.
pub fn preview(s: &State, plan: Plan, at: [f32; 2], mut shape: Shape) -> Shape {
    let pieces = &s.pattern.pieces;
    let accent = theme::accent();
    let soft = theme::with_alpha(accent, 0.5);
    if s.tool == crate::tools::Tool::SewMany {
        let m = &s.sew_many;
        if !m.a.is_empty() && !m.b.is_empty() {
            for seam in sew_proportionally(pieces, &m.a, &m.b) {
                for sp in seam.spans() {
                    shape = span(shape, pieces, plan, &sp, 5.0, theme::with_alpha(accent, 0.25));
                }
            }
        }
        for (side, current) in [(&m.a, !m.on_b), (&m.b, m.on_b)] {
            for sp in side {
                shape = span(shape, pieces, plan, sp, 3.0, if current { accent } else { soft });
            }
        }
        if let Some(sp) = many_pick(s, plan, at) {
            shape = span(shape, pieces, plan, &sp, 2.0, soft);
        }
        return shape;
    }
    let first = match s.sew {
        SewState::First(a) | SewState::SecondStart(a, _) => Some(a),
        _ => None,
    };
    if let Some(a) = first {
        shape = span(shape, pieces, plan, &a, 3.0, accent);
    }
    match s.sew {
        SewState::FirstStart(p) | SewState::SecondStart(_, p) => {
            shape = ring(shape, plan.to_screen(p.pos(pieces)), 4.0);
            if let Some((sp, matched)) = pending_span(s, plan, at, false) {
                let color = if matched { theme::ok() } else { soft };
                shape = span(shape, pieces, plan, &sp, 3.0, color);
            }
        }
        SewState::Idle | SewState::First(_) => {
            if let Some(p) = pick_sew_pos(&s.pattern, plan, at) {
                shape = ring(shape, plan.to_screen(p.pos(pieces)), 4.0);
            }
        }
    }
    shape
}

/// The labels beside the pointer while sewing: lengths so far.
pub fn readout(s: &State, plan: Plan, at: [f32; 2]) -> Option<(String, Tone)> {
    let pieces = &s.pattern.pieces;
    let u = s.settings.lengths();
    let tol = s.settings.seam_tolerance;
    if s.tool == crate::tools::Tool::SewMany {
        let m = &s.sew_many;
        let total = |side: &[EdgeSpan]| side.iter().map(|e| e.length(pieces)).sum::<f64>();
        return match (m.a.len(), m.b.len()) {
            (0, _) => None,
            (_, 0) => Some((format!("A {}", u.format(total(&m.a))), Tone::Neutral)),
            _ => {
                let (la, lb) = (total(&m.a), total(&m.b));
                let ok = (la - lb).abs() <= tol;
                Some((format!("A {} ↔ B {} · Δ {}", u.format(la), u.format(lb), u.number(la - lb)), if ok { Tone::Good } else { Tone::Warning }))
            }
        };
    }
    let (sp, _) = pending_span(s, plan, at, false)?;
    let len = sp.length(pieces);
    match s.sew {
        SewState::SecondStart(a, _) => {
            let la = a.length(pieces);
            let ok = (la - len).abs() <= tol;
            Some((format!("{} · Δ {}", u.format(len), u.number(la - len)), if ok { Tone::Good } else { Tone::Warning }))
        }
        _ => Some((u.format(len), Tone::Neutral)),
    }
}
