//! Free sewing: pairs of outline spans that are sewn together.
//!
//! A span is stored as two positions on a piece outline (segment index plus
//! parameter), so it follows the outline when points or pieces move. Spans
//! are directional: the start of span `a` is sewn to the start of span `b`.
//! A span can also run along one of a piece's internal lines instead, to
//! sew a pocket to its placement line or a dart's legs together.

use serde::{Deserialize, Serialize};

use crate::model::{Pattern, Piece, Point, Polycurve, Vec2, reflect};

/// Samples per curved segment when measuring spans. Finer than display
/// sampling so lengths agree between the length readout and length matching.
pub(crate) const SPAN_SAMPLES: usize = 64;

/// A location on a piece outline (or an internal line): segment `seg` at
/// parameter `t` in [0, 1].
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct OutlinePos {
    pub seg: usize,
    pub t: f64,
}

impl OutlinePos {
    pub const fn new(seg: usize, t: f64) -> Self {
        Self { seg, t }
    }

    pub(crate) fn param(self) -> f64 {
        self.seg as f64 + self.t
    }
}

/// A directional stretch of one piece's outline, or of one of its internal
/// lines.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct EdgeSpan {
    pub piece: usize,
    /// Id of the internal line the span runs along; `None` for the outline.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
    pub start: OutlinePos,
    pub end: OutlinePos,
    /// Walk the outline in point order (`true`) or against it.
    pub forward: bool,
}

impl EdgeSpan {
    /// Span from `start` to `end` on the outline of `piece`, or on its line
    /// `line`, taking the shorter way around (open paths have only one way).
    pub fn shortest(pieces: &[Piece], piece: usize, line: Option<u32>, start: OutlinePos, end: OutlinePos) -> Self {
        let span = Self { piece, line, start, end, forward: true };
        let forward = match span.path(pieces) {
            Some(p) if p.closed() => polyline_length(&p.walk(start, end)) <= polyline_length(&p.walk(end, start)),
            _ => end.param() >= start.param(),
        };
        Self { forward, ..span }
    }

    /// The outline or line the span runs along; `None` if the line is gone.
    pub fn path<'a>(&self, pieces: &'a [Piece]) -> Option<&'a dyn Polycurve> {
        let p = pieces.get(self.piece)?;
        match self.line {
            None => Some(p),
            Some(id) => Some(&p.internals[p.line_index(id)?]),
        }
    }

    /// Whether the span is on `piece`'s outline (not on a line).
    pub fn on_outline_of(&self, piece: usize) -> bool {
        self.piece == piece && self.line.is_none()
    }

    /// Where `pos` on the span's path is.
    pub fn eval(&self, pieces: &[Piece], pos: OutlinePos) -> Vec2 {
        self.path(pieces).map_or_else(Vec2::default, |p| p.eval_pos(pos))
    }

    pub fn reversed(self) -> Self {
        Self { start: self.end, end: self.start, forward: !self.forward, ..self }
    }

    pub fn polyline(&self, pieces: &[Piece]) -> Vec<Vec2> {
        let Some(p) = self.path(pieces) else { return Vec::new() };
        if self.forward {
            p.walk(self.start, self.end)
        } else {
            let mut pts = p.walk(self.end, self.start);
            pts.reverse();
            pts
        }
    }

    pub fn length(&self, pieces: &[Piece]) -> f64 {
        polyline_length(&self.polyline(pieces))
    }

    /// Whether the span runs along part of segment `seg` of its piece, which
    /// has `segment_count` segments. Touching a segment's end doesn't count.
    pub fn covers_segment(&self, segment_count: usize, seg: usize) -> bool {
        const EPS: f64 = 1e-9;
        if segment_count == 0 {
            return false;
        }
        let n = segment_count as f64;
        // The covered stretch as a start parameter and a length, walking forward.
        let (from, to) = if self.forward { (self.start, self.end) } else { (self.end, self.start) };
        let len = (to.param() - from.param()).rem_euclid(n);
        // Where the segment starts, measured forward from the stretch's start.
        let offset = (seg as f64 - from.param()).rem_euclid(n);
        // Overlap if the segment starts inside the stretch, or starts before
        // it and runs into it.
        len > EPS && (offset < len - EPS || offset > n - 1.0 + EPS)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Seam {
    pub a: EdgeSpan,
    pub b: EdgeSpan,
    /// Intentional ease: a length difference between `a` and `b` is desired
    /// (not flagged as a mismatch warning).
    #[serde(default, skip_serializing_if = "is_false")]
    pub ease: bool,
}

fn is_false(b: &bool) -> bool {
    !*b
}

impl Seam {
    pub const fn new(a: EdgeSpan, b: EdgeSpan) -> Self {
        Self { a, b, ease: false }
    }

    pub const fn with_ease(a: EdgeSpan, b: EdgeSpan, ease: bool) -> Self {
        Self { a, b, ease }
    }

    pub fn spans(&self) -> [EdgeSpan; 2] {
        [self.a, self.b]
    }

    pub(crate) fn spans_mut(&mut self) -> [&mut EdgeSpan; 2] {
        [&mut self.a, &mut self.b]
    }
}

/// Parameter of the point on segment `seg` of `path` nearest `p`.
fn nearest_t(path: &dyn Polycurve, seg: usize, p: Vec2) -> f64 {
    let d = |t: f64| (path.eval_segment(seg, t) - p).length();
    let best = (0..=SPAN_SAMPLES).map(|k| k as f64 / SPAN_SAMPLES as f64).min_by(|a, b| d(*a).total_cmp(&d(*b))).unwrap_or(0.0);
    // Then narrow down around the best sample.
    let step = 1.0 / SPAN_SAMPLES as f64;
    let (mut lo, mut hi) = ((best - step).max(0.0), (best + step).min(1.0));
    for _ in 0..60 {
        let (a, b) = (lo + (hi - lo) / 3.0, hi - (hi - lo) / 3.0);
        if d(a) < d(b) { hi = b } else { lo = a }
    }
    (lo + hi) * 0.5
}

/// Where position `p` goes when point parameter `t0` splits segment `seg`.
fn split_segment(p: OutlinePos, seg: usize, t0: f64) -> OutlinePos {
    if p.seg > seg {
        OutlinePos::new(p.seg + 1, p.t)
    } else if p.seg < seg {
        p
    } else if p.t < t0 {
        OutlinePos::new(seg, p.t / t0)
    } else if t0 < 1.0 {
        OutlinePos::new(seg + 1, (p.t - t0) / (1.0 - t0))
    } else {
        OutlinePos::new(seg + 1, 0.0)
    }
}

/// Where position `p` goes when the point between segments `prev` and `i`
/// goes and they merge into segment `merged`.
fn merge_segments(p: OutlinePos, prev: usize, i: usize, merged: usize) -> OutlinePos {
    if p.seg == prev {
        OutlinePos::new(merged, p.t * 0.5)
    } else if p.seg == i {
        OutlinePos::new(merged, 0.5 + p.t * 0.5)
    } else if p.seg > i {
        OutlinePos::new(p.seg - 1, p.t)
    } else {
        p
    }
}

pub fn polyline_length(pts: &[Vec2]) -> f64 {
    pts.windows(2).map(|w| (w[1] - w[0]).length()).sum()
}

/// Point at fraction `f` of the polyline's length.
pub fn point_at_fraction(pts: &[Vec2], f: f64) -> Vec2 {
    let mut remaining = polyline_length(pts) * f.clamp(0.0, 1.0);
    for w in pts.windows(2) {
        let len = (w[1] - w[0]).length();
        if remaining <= len && len > 0.0 {
            return w[0].lerp(w[1], remaining / len);
        }
        remaining -= len;
    }
    pts.last().copied().unwrap_or_default()
}

/// Breaks closer than this (mm) along either side are taken as one, so
/// edges of equal length don't leave slivers of seam between them.
const BREAK_MERGE: f64 = 0.5;

impl EdgeSpan {
    /// The part of the span from `d0` to `d1` mm along it (of `len` in all),
    /// ends within [`BREAK_MERGE`] of the span's own kept exactly.
    fn sub_span(&self, pieces: &[Piece], len: f64, d0: f64, d1: f64) -> Option<Self> {
        let p = self.path(pieces)?;
        let at = |d: f64| match d {
            d if d <= BREAK_MERGE => Some(self.start),
            d if d >= len - BREAK_MERGE => Some(self.end),
            d => p.pos_at_distance(self.start, d, self.forward),
        };
        Some(Self { start: at(d0)?, end: at(d1)?, ..*self })
    }
}

/// Sew spans `a`, taken end to end, to spans `b`, likewise (M:N sewing):
/// each point of `a` meets the point the same fraction of the way along `b`,
/// so a difference in length is shared out evenly. A seam runs between each
/// pair of consecutive breaks between spans, on either side. Empty if either
/// side has no length.
pub fn sew_proportionally(pieces: &[Piece], a: &[EdgeSpan], b: &[EdgeSpan]) -> Vec<Seam> {
    let sides = [a, b].map(|spans| {
        let spans: Vec<(EdgeSpan, f64)> =
            spans.iter().map(|s| (*s, s.length(pieces))).filter(|(_, l)| *l > 1e-9).collect();
        let total: f64 = spans.iter().map(|s| s.1).sum();
        (spans, total)
    });
    let longest = sides[0].1.max(sides[1].1);
    if sides.iter().any(|(spans, total)| spans.is_empty() || *total <= 1e-9) {
        return Vec::new();
    }
    // Where each side's spans meet, as fractions of its length; together.
    let mut breaks: Vec<f64> = vec![0.0, 1.0];
    for (spans, total) in &sides {
        let mut run = 0.0;
        for (_, len) in &spans[..spans.len() - 1] {
            run += len;
            breaks.push(run / total);
        }
    }
    breaks.sort_by(f64::total_cmp);
    breaks.dedup_by(|later, kept| (*later - *kept) * longest < BREAK_MERGE);
    if let Some(last) = breaks.last_mut() {
        *last = 1.0;
    }

    // The span holding the stretch between fractions `f0` and `f1` on a
    // side, cut to just that stretch.
    let cut = |(spans, total): &(Vec<(EdgeSpan, f64)>, f64), f0: f64, f1: f64| {
        let mid = (f0 + f1) * 0.5 * total;
        let mut start = 0.0;
        for (k, (span, len)) in spans.iter().enumerate() {
            if mid < start + len || k + 1 == spans.len() {
                return span.sub_span(pieces, *len, f0 * total - start, f1 * total - start);
            }
            start += len;
        }
        None
    };
    breaks
        .windows(2)
        .filter_map(|w| Some(Seam::new(cut(&sides[0], w[0], w[1])?, cut(&sides[1], w[0], w[1])?)))
        .collect()
}

// ------------------------------------------------------------------------
// Pattern edits that keep seams attached to their outlines.

impl Pattern {
    /// Change the outline positions on `piece` (seam ends and internal
    /// line anchors) with `f`.
    pub(crate) fn remap_positions(&mut self, piece: usize, f: impl Fn(OutlinePos) -> OutlinePos) {
        for seam in &mut self.seams {
            for span in seam.spans_mut() {
                if span.on_outline_of(piece) {
                    span.start = f(span.start);
                    span.end = f(span.end);
                }
            }
        }
        self.remap_anchors(piece, &f);
        let id = self.pieces[piece].id;
        self.remap_guides(id, &f);
    }

    /// Change the positions of seam ends on line `line` of `piece` with `f`.
    pub(crate) fn remap_line_positions(&mut self, piece: usize, line: usize, f: impl Fn(OutlinePos) -> OutlinePos) {
        let id = self.pieces[piece].internals[line].id;
        for seam in &mut self.seams {
            for span in seam.spans_mut() {
                if span.piece == piece && span.line == Some(id) && id != 0 {
                    span.start = f(span.start);
                    span.end = f(span.end);
                }
            }
        }
    }

    /// Remove internal line `line` of `piece` and the seams sewn to it.
    pub fn remove_internal_line(&mut self, piece: usize, line: usize) {
        self.pieces[piece].internals.remove(line);
        self.validate_seams();
    }

    /// Insert a point on segment `seg` of internal line `line` at `t`,
    /// keeping seams on the line in place. Returns the new point's index.
    pub fn insert_line_point(&mut self, piece: usize, line: usize, seg: usize, t: f64) -> usize {
        let idx = self.pieces[piece].internals[line].insert_on_segment(seg, t);
        self.remap_line_positions(piece, line, |p| split_segment(p, seg, t));
        idx
    }

    /// Remove point `i` of internal line `line`, keeping seams on the line
    /// where they can be kept; the line goes, with its seams, once it has
    /// fewer than 2 points. Returns whether the line was removed.
    pub fn remove_line_point(&mut self, piece: usize, line: usize, i: usize) -> bool {
        let l = &self.pieces[piece].internals[line];
        let (n, was_closed) = (l.points.len(), l.closed);
        if n <= 2 {
            self.pieces[piece].internals.remove(line);
            self.validate_seams();
            return true;
        }
        let old = self.pieces[piece].internals[line].clone();
        let mut new = old.clone();
        new.points.remove(i);
        if was_closed || (i > 0 && i < n - 1) {
            // The segments either side of the point merge into one; seam ends
            // on them keep their spot.
            let prev = (i + n - 1) % n;
            let merged = if i > 0 { i - 1 } else { n - 2 };
            self.remap_line_positions(piece, line, |p| {
                if p.seg == prev || p.seg == i {
                    OutlinePos::new(merged, nearest_t(&new, merged, old.eval_pos(p)))
                } else {
                    merge_segments(p, prev, i, merged)
                }
            });
        } else if i == 0 {
            self.remap_line_positions(piece, line, |p| {
                if p.seg == 0 { OutlinePos::new(0, 0.0) } else { OutlinePos::new(p.seg - 1, p.t) }
            });
        } else if i == n - 1 {
            let last = n.saturating_sub(3);
            self.remap_line_positions(piece, line, |p| if p.seg >= n - 2 { OutlinePos::new(last, 1.0) } else { p });
        }
        let l = &mut self.pieces[piece].internals[line];
        l.points.remove(i);
        if l.points.len() < 3 {
            l.closed = false;
        }
        self.validate_seams();
        false
    }

    /// Insert a point on an outline segment, ignoring symmetry links.
    /// Returns the new point's index.
    pub(crate) fn insert_point_raw(&mut self, piece: usize, seg: usize, t0: f64) -> usize {
        let idx = self.pieces[piece].insert_on_segment(seg, t0);
        self.remap_positions(piece, |p| split_segment(p, seg, t0));
        idx
    }

    /// Remove point `i`, ignoring symmetry links, opening the outline below 3
    /// points and removing the piece once empty. Returns `true` if the whole
    /// piece was removed.
    pub(crate) fn remove_point_raw(&mut self, piece: usize, i: usize) -> bool {
        let p = &mut self.pieces[piece];
        let n = p.points.len();
        let was_closed = p.closed;
        p.points.remove(i);
        if p.points.len() < 3 {
            p.closed = false;
        }
        if p.points.is_empty() {
            self.remove_piece(piece);
            return true;
        }

        if was_closed && !self.pieces[piece].closed {
            // Closing segment vanished; seams and anchors on this piece can't be kept.
            self.seams.retain(|s| s.spans().iter().all(|sp| !sp.on_outline_of(piece)));
            for line in &mut self.pieces[piece].internals {
                line.anchors = [None, None];
            }
        } else if i == 0 && !was_closed {
            self.remap_positions(piece, |p| {
                if p.seg == 0 { OutlinePos::new(0, 0.0) } else { OutlinePos::new(p.seg - 1, p.t) }
            });
        } else if i == n - 1 && !was_closed {
            let last = n.saturating_sub(3);
            self.remap_positions(piece, |p| {
                if p.seg >= n - 2 { OutlinePos::new(last, 1.0) } else { p }
            });
        } else {
            // Segments before and after the point merge into one.
            let prev = (i + n - 1) % n;
            let merged = if i > 0 { i - 1 } else { n - 2 };
            self.remap_positions(piece, |p| merge_segments(p, prev, i, merged));
        }
        self.validate_seams();
        false
    }

    /// Resize segment `seg`, which runs along side `side` (0 for A, 1 for B)
    /// of seam `seam`, until that side's edge is as long as the other's. The
    /// segment's end point moves unless `move_start`. Returns `false`, leaving
    /// the pattern unchanged, if the segment isn't on that edge or no length
    /// matches.
    pub fn match_seam_length(&mut self, seam: usize, side: usize, seg: usize, move_start: bool) -> bool {
        let spans = self.seams[seam].spans();
        let (mine, theirs) = (spans[side], spans[1 - side]);
        let pi = mine.piece;
        if mine.line.is_some() || !mine.covers_segment(self.pieces[pi].segment_count(), seg) {
            return false;
        }
        let original = self.pieces[pi].clone();
        // Edge length difference with the segment at length `len`.
        let diff = |pattern: &mut Self, len: f64| -> Option<f64> {
            pattern.pieces[pi] = original.clone();
            (pattern.pieces[pi].set_segment_length(seg, len, move_start))
                .then(|| mine.length(&pattern.pieces) - theirs.length(&pattern.pieces))
        };
        // Secant iteration: an edge's length grows with its segment's.
        let mut l0 = original.segment_length(seg);
        let Some(mut f0) = diff(self, l0) else { return false };
        let mut l1 = (l0 - f0).max(1e-3);
        for _ in 0..30 {
            let Some(f1) = diff(self, l1) else { break };
            if f1.abs() < 1e-6 {
                return true;
            }
            if (f1 - f0).abs() < 1e-12 {
                break;
            }
            let next = (l1 - f1 * (l1 - l0) / (f1 - f0)).max(1e-3);
            (l0, f0, l1) = (l1, f1, next);
        }
        self.pieces[pi] = original;
        false
    }

    /// Copy a piece (without its seams), placed to the right of the original.
    /// Returns the new piece's index.
    pub fn duplicate_piece(&mut self, piece: usize) -> usize {
        let mut copy = self.pieces[piece].clone();
        copy.name = format!("{} copy", copy.name);
        copy.translate(self.duplicate_offset(piece));
        self.pieces.push(copy);
        self.pieces.len() - 1
    }

    /// How far [`Self::duplicate_piece`] moves the copy: just clear to the right.
    pub(crate) fn duplicate_offset(&self, piece: usize) -> Vec2 {
        self.pieces[piece].bounds().map_or_else(Vec2::default, |(lo, hi)| Vec2::new(hi.x - lo.x + 20.0, 0.0))
    }

    /// Unfold a closed piece across a fold line made of the straight,
    /// contiguous, collinear segments `segs`: the piece is mirrored over that
    /// line and both halves merge into one symmetric outline, internal lines
    /// and drill holes included. Points inside
    /// the fold line are dropped. Seams on the original half are kept; seams
    /// on the fold are dropped, and so are symmetry links on the piece.
    pub fn unfold(&mut self, piece: usize, segs: &[usize]) -> Result<(), &'static str> {
        self.unfold_along(piece, segs).map(|_| ())
    }

    /// [`Self::unfold`], returning the fold line's end points. In the
    /// unfolded outline point `i` mirrors point `(n - i) % n`.
    pub(crate) fn unfold_along(&mut self, piece: usize, segs: &[usize]) -> Result<(Vec2, Vec2), &'static str> {
        let p = &self.pieces[piece];
        let n = p.points.len();
        if !p.closed || n < 3 {
            return Err("Unfold needs a closed piece");
        }
        if segs.is_empty() || segs.iter().any(|&s| s >= n) {
            return Err("Select the fold edge first");
        }
        if segs.iter().any(|&s| p.segment_is_curved(s)) {
            return Err("The fold edge must be straight (no curve points)");
        }
        let in_fold = |s: usize| segs.contains(&s);
        let m = (0..n).filter(|&s| in_fold(s)).count();
        // The chain starts at the only selected segment whose predecessor isn't selected.
        let starts: Vec<usize> = (0..n).filter(|&s| in_fold(s) && !in_fold((s + n - 1) % n)).collect();
        let [k] = starts[..] else {
            return Err("The selected edges must be connected end to end");
        };
        if m >= n - 1 {
            return Err("The fold can't use (almost) the whole outline");
        }
        let (fa, fb) = (p.points[k].pos, p.points[(k + m) % n].pos);
        let len = (fb - fa).length();
        if len < 1e-9 {
            return Err("The fold edge has zero length");
        }
        let off_line = (1..m).any(|i| {
            let q = p.points[(k + i) % n].pos;
            let d = fb - fa;
            ((q.x - fa.x) * d.y - (q.y - fa.y) * d.x).abs() / len > 0.5
        });
        if off_line {
            return Err("The selected edges aren't on one straight line");
        }

        // Walk from the fold's end point around to its start point, then
        // back through the mirrored interior points.
        let b = (k + m) % n;
        let mut half: Vec<Point> = (0..=n - m).map(|j| p.points[(b + j) % n]).collect();
        // Handles are offsets, so they reflect across the fold direction alone.
        let dir = fb - fa;
        let reflect_offset = |v: Vec2| reflect(v, Vec2::default(), dir);
        // The mirrored half runs in reverse, so incoming and outgoing swap.
        // A mirrored segment runs backwards, so it starts at the mirror of the
        // original segment's end point and takes that segment's allowance.
        let mirrored = (1..half.len() - 1).rev().map(|i| Point {
            pos: reflect(half[i].pos, fa, fb),
            kind: half[i].kind,
            handle_in: half[i].handle_out.map(reflect_offset),
            handle_out: half[i].handle_in.map(reflect_offset),
            allowance: half[i - 1].allowance,
            corner: half[i].corner,
        });
        let mirrored: Vec<Point> = mirrored.collect();
        // The fold ends now join their own mirror images.
        let last = half.len() - 1;
        half[last].allowance = half[last - 1].allowance;
        half[0].handle_in = half[0].handle_out.map(reflect_offset);
        half[last].handle_out = half[last].handle_in.map(reflect_offset);
        let points: Vec<Point> = half.into_iter().chain(mirrored).collect();

        self.seams.retain(|s| {
            s.spans()
                .iter()
                .all(|sp| !sp.on_outline_of(piece) || (!in_fold(sp.start.seg) && !in_fold(sp.end.seg)))
        });
        // Lines ending on the fold now end inside the piece; notches on it go.
        for line in &mut self.pieces[piece].internals {
            for a in &mut line.anchors {
                if a.is_some_and(|a| in_fold(a.seg)) {
                    *a = None;
                }
            }
        }
        self.pieces[piece].notches.retain(|n| !in_fold(n.at.seg));
        self.pieces[piece].pins.retain(|pin| !in_fold(pin.seg));
        // Original segment j now starts at index (j - b) mod n.
        self.remap_positions(piece, |pos| OutlinePos::new((pos.seg + n - b) % n, pos.t));
        self.pieces[piece].points = points;
        self.mirror_internals_across(piece, fa, fb);
        self.validate_symmetries();
        Ok((fa, fb))
    }

    pub fn remove_piece(&mut self, piece: usize) {
        self.pieces.remove(piece);
        self.seams.retain(|s| s.spans().iter().all(|sp| sp.piece != piece));
        for seam in &mut self.seams {
            for span in seam.spans_mut() {
                if span.piece > piece {
                    span.piece -= 1;
                }
            }
        }
        self.symmetries.retain(|s| s.a != piece && s.b != piece);
        for s in &mut self.symmetries {
            s.a -= usize::from(s.a > piece);
            s.b -= usize::from(s.b > piece);
        }
    }

    /// Drop seams whose spans no longer fit their outlines, or whose lines
    /// are gone.
    pub(crate) fn validate_seams(&mut self) {
        for p in &mut self.pieces {
            p.validate_notches();
            let segs = p.segment_count();
            p.pins.retain(|pin| pin.seg < segs);
        }
        let pieces = &self.pieces;
        self.seams.retain(|s| {
            s.spans().iter().all(|sp| {
                sp.path(pieces).is_some_and(|p| {
                    let n = p.segment_count();
                    sp.start.seg < n && sp.end.seg < n
                })
            })
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::curves::CurveEdit;
    use crate::model::{Point, PointKind};

    fn square(x: f64) -> Piece {
        let mut p = Piece::new("sq");
        for (px, py) in [(0.0, 0.0), (100.0, 0.0), (100.0, 100.0), (0.0, 100.0)] {
            p.points.push(Point::turn(Vec2::new(x + px, py)));
        }
        p.closed = true;
        p
    }

    /// Segment `seg` of piece `piece`, walked forward or backward.
    fn edge(piece: usize, seg: usize, forward: bool) -> EdgeSpan {
        let span = EdgeSpan { line: None, piece, start: OutlinePos::new(seg, 0.0), end: OutlinePos::new(seg, 1.0), forward: true };
        if forward { span } else { span.reversed() }
    }

    fn lengths(pieces: &[Piece], seams: &[Seam]) -> Vec<(f64, f64)> {
        seams.iter().map(|s| (s.a.length(pieces), s.b.length(pieces))).collect()
    }

    fn close(got: &[(f64, f64)], want: &[(f64, f64)]) -> bool {
        got.len() == want.len() && got.iter().zip(want).all(|(g, w)| (g.0 - w.0).abs() < 1e-6 && (g.1 - w.1).abs() < 1e-6)
    }

    #[test]
    fn one_edge_sews_to_several_in_proportion() {
        // A 300 mm rectangle's bottom to two 100 mm squares' bottoms: each
        // takes 150 mm of it, stretched 1.5 times.
        let mut long = square(0.0);
        long.points[1].pos.x = 300.0;
        long.points[2].pos.x = 300.0;
        let pieces = vec![long, square(400.0), square(600.0)];
        let seams = sew_proportionally(&pieces, &[edge(0, 0, true)], &[edge(1, 0, true), edge(2, 0, true)]);
        let got = lengths(&pieces, &seams);
        assert!(close(&got, &[(150.0, 100.0), (150.0, 100.0)]), "{got:?}");
        // In order and joined up: the first seam starts at A's start, the
        // second picks up where it left off.
        assert_eq!(seams[0].a.start, OutlinePos::new(0, 0.0));
        assert_eq!(seams[0].a.end, seams[1].a.start);
        assert_eq!(seams[1].a.end, OutlinePos::new(0, 1.0));
        assert_eq!((seams[0].b.piece, seams[1].b.piece), (1, 2));
    }

    #[test]
    fn breaks_on_both_sides_split_the_seams() {
        // A: 100 then 200 mm; B: 150 and 150 mm. Breaks at 1/3 and 1/2.
        let mut long = square(0.0);
        long.points[2].pos.y = 200.0;
        long.points[3].pos.y = 200.0;
        let mut wide = square(300.0);
        wide.points[1].pos.x = 450.0;
        wide.points[2].pos.x = 450.0;
        let pieces = vec![long, wide];
        // Square bottom (100) then right side (200); wide bottom (150) and
        // top walked backwards (150).
        let a = [edge(0, 0, true), edge(0, 1, true)];
        let b = [edge(1, 0, true), edge(1, 2, false)];
        let seams = sew_proportionally(&pieces, &a, &b);
        let got = lengths(&pieces, &seams);
        assert!(close(&got, &[(100.0, 100.0), (50.0, 50.0), (150.0, 150.0)]), "{got:?}");
        // Direction carries through: the last seam's B runs backwards.
        assert!(!seams[2].b.forward && seams[2].b.end == OutlinePos::new(2, 0.0));
    }

    #[test]
    fn matching_breaks_leave_no_slivers() {
        let pieces = vec![square(0.0), square(200.0)];
        let a = [edge(0, 0, true), edge(0, 1, true)];
        let b = [edge(1, 2, false), edge(1, 1, false)];
        let seams = sew_proportionally(&pieces, &a, &b);
        assert!(close(&lengths(&pieces, &seams), &[(100.0, 100.0), (100.0, 100.0)]));
        assert_eq!(seams[0].b, b[0]);
        assert!(sew_proportionally(&pieces, &a, &[]).is_empty());
    }

    #[test]
    fn matching_a_seam_resizes_one_segment() {
        // Edge A: half of the first square's bottom and its right side, 150
        // in all. Edge B: the second square's bottom and right side, 200.
        let pieces = vec![square(0.0), square(200.0)];
        let a = EdgeSpan { line: None, piece: 0, start: OutlinePos::new(0, 0.5), end: OutlinePos::new(2, 0.0), forward: true };
        let b = EdgeSpan { line: None, piece: 1, start: OutlinePos::new(0, 0.0), end: OutlinePos::new(2, 0.0), forward: true };
        let mut pattern = Pattern { pieces, seams: vec![Seam::new(a, b)], ..Pattern::default() };
        let edge = |p: &Pattern, side: usize| p.seams[0].spans()[side].length(&p.pieces);

        // Lengthening the bottom (moving its start), which A covers only half of.
        assert!(pattern.match_seam_length(0, 0, 0, true));
        assert!((edge(&pattern, 0) - 200.0).abs() < 1e-5, "{}", edge(&pattern, 0));
        assert!((pattern.pieces[0].segment_length(0) - 200.0).abs() < 1e-5);
        assert!((pattern.pieces[0].segment_length(1) - 100.0).abs() < 1e-9, "only segment 0 changes");

        // B catches up after A's right side is lengthened.
        pattern.pieces[0].set_segment_length(1, 130.0, false);
        assert!(pattern.match_seam_length(0, 1, 0, true));
        assert!((edge(&pattern, 1) - edge(&pattern, 0)).abs() < 1e-5);

        // A segment off the edge can't be used, and nothing changes.
        let before = pattern.clone();
        assert!(!pattern.match_seam_length(0, 0, 3, false));
        assert_eq!(pattern.pieces, before.pieces);
    }

    #[test]
    fn spans_cover_the_segments_they_run_along() {
        let span = |s: (usize, f64), e: (usize, f64), forward| EdgeSpan {
            piece: 0,
            line: None,
            start: OutlinePos::new(s.0, s.1),
            end: OutlinePos::new(e.0, e.1),
            forward,
        };
        let covered = |sp: EdgeSpan| (0..4).filter(|&seg| sp.covers_segment(4, seg)).collect::<Vec<_>>();
        // Whole segment 1, either direction.
        assert_eq!(covered(span((1, 0.0), (2, 0.0), true)), [1]);
        assert_eq!(covered(span((2, 0.0), (1, 0.0), false)), [1]);
        // Part of segment 0 into the middle of segment 2.
        assert_eq!(covered(span((0, 0.5), (2, 0.25), true)), [0, 1, 2]);
        // Wrapping past the closing segment 3 into segment 0.
        assert_eq!(covered(span((3, 0.5), (0, 0.5), true)), [0, 3]);
        // Inside one segment.
        assert_eq!(covered(span((2, 0.2), (2, 0.8), true)), [2]);
        // The long way round, backwards from 1 to 2: everything but segment 1.
        assert_eq!(covered(span((1, 0.0), (2, 0.0), false)), [0, 2, 3]);
        // Empty spans cover nothing.
        assert!(covered(span((1, 0.5), (1, 0.5), true)).is_empty());
    }

    #[test]
    fn shortest_span_wraps_around_closing_segment() {
        let pieces = vec![square(0.0)];
        // From the middle of the left edge (closing segment) to the middle of the bottom.
        let span = EdgeSpan::shortest(&pieces, 0, None, OutlinePos::new(3, 0.5), OutlinePos::new(0, 0.5));
        assert!(span.forward);
        assert!((span.length(&pieces) - 100.0).abs() < 1e-9);
        let pts = span.polyline(&pieces);
        assert_eq!(pts.first(), Some(&Vec2::new(0.0, 50.0)));
        assert_eq!(pts.last(), Some(&Vec2::new(50.0, 0.0)));

        // Reverse clicks: shortest way is now backwards.
        let back = EdgeSpan::shortest(&pieces, 0, None, OutlinePos::new(0, 0.5), OutlinePos::new(3, 0.5));
        assert!(!back.forward);
        assert!((back.length(&pieces) - 100.0).abs() < 1e-9);
        assert_eq!(back.polyline(&pieces).first(), Some(&Vec2::new(50.0, 0.0)));
    }

    #[test]
    fn same_segment_reverse_goes_around() {
        let pieces = vec![square(0.0)];
        let mut span =
            EdgeSpan::shortest(&pieces, 0, None, OutlinePos::new(0, 0.2), OutlinePos::new(0, 0.8));
        assert!((span.length(&pieces) - 60.0).abs() < 1e-9);
        span.forward = !span.forward;
        assert!((span.length(&pieces) - 340.0).abs() < 1e-9);
    }

    fn pattern_with_seam() -> Pattern {
        let pieces = vec![square(0.0), square(200.0)];
        let a = EdgeSpan::shortest(&pieces, 0, None, OutlinePos::new(1, 0.0), OutlinePos::new(1, 1.0));
        let b = EdgeSpan::shortest(&pieces, 1, None, OutlinePos::new(3, 1.0), OutlinePos::new(3, 0.0));
        Pattern { pieces, seams: vec![Seam::new(a, b)], ..Pattern::default() }
    }

    #[test]
    fn insert_point_keeps_seam_geometry() {
        let mut pat = pattern_with_seam();
        let before = pat.seams[0].a.polyline(&pat.pieces);
        pat.insert_point(0, 1, 0.25);
        pat.insert_point(0, 0, 0.5); // before the span: shifts indices
        let after = pat.seams[0].a.polyline(&pat.pieces);
        assert_eq!(before.first(), after.first());
        assert_eq!(before.last(), after.last());
        assert!((polyline_length(&after) - 100.0).abs() < 1e-9);
    }

    #[test]
    fn remove_point_and_piece_update_seams() {
        let mut pat = pattern_with_seam();
        pat.insert_point(0, 0, 0.5);
        assert!(!pat.remove_point(0, 1));
        assert_eq!(pat.seams[0].a.start.seg, 1);
        assert!((pat.seams[0].a.length(&pat.pieces) - 100.0).abs() < 1e-9);

        pat.pieces.insert(0, square(-200.0));
        for s in &mut pat.seams {
            s.a.piece += 1;
            s.b.piece += 1;
        }
        pat.remove_piece(0);
        assert_eq!((pat.seams[0].a.piece, pat.seams[0].b.piece), (0, 1));
        pat.remove_piece(1);
        assert!(pat.seams.is_empty());
    }

    #[test]
    fn distance_along_outline() {
        let mut p = square(0.0);
        let start = OutlinePos::new(0, 0.5); // (50, 0)
        let fwd = p.pos_at_distance(start, 120.0, true).unwrap();
        assert_eq!(p.eval_pos(fwd), Vec2::new(100.0, 70.0));
        // Backwards wraps through point 0 onto the closing segment.
        let back = p.pos_at_distance(start, 120.0, false).unwrap();
        assert_eq!(back.seg, 3);
        assert!((p.eval_pos(back) - Vec2::new(0.0, 70.0)).length() < 1e-9);
        assert!(p.pos_at_distance(start, 401.0, true).is_none());

        p.closed = false;
        assert!(p.pos_at_distance(start, 120.0, false).is_none());
        assert!(p.pos_at_distance(start, 250.0, true).is_some());
        assert!(p.pos_at_distance(start, 251.0, true).is_none());
    }

    #[test]
    fn matched_span_length_on_curve() {
        let mut p = square(0.0);
        p.points[1].kind = PointKind::Curve;
        p.points[2].kind = PointKind::Curve;
        let pieces = vec![p];
        let start = OutlinePos::new(0, 0.3);
        for (dist, forward) in [(37.0, true), (180.0, true), (95.5, false)] {
            let end = pieces[0].pos_at_distance(start, dist, forward).unwrap();
            let span = EdgeSpan { line: None, piece: 0, start, end, forward };
            assert!((span.length(&pieces) - dist).abs() < 0.01, "{dist}: {}", span.length(&pieces));
        }
    }

    #[test]
    fn unfold_mirrors_and_keeps_seams() {
        // Half of a 200 x 100 rectangle, fold along the right edge x = 100.
        let mut pat = pattern_with_seam();
        pat.seams[0].a.start = OutlinePos::new(0, 0.0); // bottom edge of piece 0
        pat.seams[0].a.end = OutlinePos::new(0, 1.0);
        let before = pat.seams[0].a.polyline(&pat.pieces);
        let area = pat.pieces[0].area().abs();

        assert_eq!(pat.unfold(0, &[1]), Ok(()));
        let p = &pat.pieces[0];
        assert_eq!(p.points.len(), 6);
        assert!((p.area().abs() - 2.0 * area).abs() < 1e-9);
        let (lo, hi) = p.bounds().unwrap();
        assert_eq!((lo, hi), (Vec2::new(0.0, 0.0), Vec2::new(200.0, 100.0)));
        assert_eq!(pat.seams[0].a.polyline(&pat.pieces), before);

        // A seam on the fold segment itself is dropped.
        let mut pat = pattern_with_seam();
        assert_eq!(pat.unfold(0, &[1]), Ok(()));
        assert!(pat.seams.is_empty());
    }

    #[test]
    fn unfold_along_multi_segment_edge() {
        let mut pat = pattern_with_seam();
        pat.seams.clear();
        // Split the right edge into three collinear segments: 1, 2, 3.
        pat.insert_point(0, 1, 0.25);
        pat.insert_point(0, 2, 0.5);
        assert_eq!(pat.pieces[0].points.len(), 6);
        // Selection order doesn't matter.
        assert_eq!(pat.unfold(0, &[3, 1, 2]), Ok(()));
        let p = &pat.pieces[0];
        assert_eq!(p.points.len(), 6); // interior fold points are dropped
        assert!((p.area().abs() - 20_000.0).abs() < 1e-9);
        assert_eq!(p.bounds(), Some((Vec2::new(0.0, 0.0), Vec2::new(200.0, 100.0))));
    }

    #[test]
    fn unfold_mirrors_handles() {
        let mut pat = pattern_with_seam();
        pat.seams.clear();
        // Bend the top edge (segment 2) upward, then unfold on the right edge.
        let start = pat.pieces[0].segment_handles(2);
        pat.pieces[0].bend_segment(2, 0.5, start, Vec2::new(0.0, 30.0));
        let half_area = pat.pieces[0].area().abs();
        assert_eq!(pat.unfold(0, &[1]), Ok(()));
        let p = &pat.pieces[0];
        assert!((p.area().abs() - 2.0 * half_area).abs() < 1e-6);
        let (lo, hi) = p.bounds().unwrap();
        // Symmetric about x = 100, with the bulge on both halves.
        assert!(((lo.x + hi.x) / 2.0 - 100.0).abs() < 1e-6);
        assert!(hi.y > 120.0);
    }

    #[test]
    fn unfold_rejects_bad_folds() {
        let mut pat = pattern_with_seam();
        pat.insert_point(0, 1, 0.5);
        // Not connected: segments 0 and 2 (bottom edge and upper right half).
        assert!(pat.unfold(0, &[0, 2]).is_err());
        // Connected but not collinear: bottom edge + lower right half.
        assert!(pat.unfold(0, &[0, 1]).is_err());
        // Nudge the middle point off the line: collinear check fails.
        pat.pieces[0].points[2].pos.x += 5.0;
        assert!(pat.unfold(0, &[1, 2]).is_err());
        assert_eq!(pat.pieces[0].points.len(), 5); // unchanged on error
    }

    /// A square with a line across it, its right edge sewn to the line.
    fn sewn_to_line() -> Pattern {
        let mut p = square(0.0);
        p.internals.push(crate::model::InternalLine::new(
            [(10.0, 50.0), (50.0, 50.0), (90.0, 50.0)].map(|(x, y)| Point::turn(Vec2::new(x, y))).to_vec(),
        ));
        p.assign_line_ids();
        let id = p.internals[0].id;
        let on_line = EdgeSpan { piece: 0, line: Some(id), start: OutlinePos::new(0, 0.5), end: OutlinePos::new(1, 0.5), forward: true };
        Pattern { pieces: vec![p, square(200.0)], seams: vec![Seam::new(on_line, edge(1, 3, false))], ..Pattern::default() }
    }

    #[test]
    fn seams_follow_their_lines() {
        let mut pat = sewn_to_line();
        let span = pat.seams[0].a;
        assert_eq!(span.polyline(&pat.pieces), [Vec2::new(30.0, 50.0), Vec2::new(50.0, 50.0), Vec2::new(70.0, 50.0)]);
        assert!((span.length(&pat.pieces) - 40.0).abs() < 1e-9);
        // Outline edits leave it be.
        pat.insert_point_raw(0, 0, 0.5);
        assert_eq!(pat.seams[0].a, span);
        // Points added to and removed from the line keep its ends in place.
        pat.insert_line_point(0, 0, 0, 0.25);
        let ends = |pat: &Pattern| {
            let pl = pat.seams[0].a.polyline(&pat.pieces);
            let round = |v: Vec2| Vec2::new((v.x * 1e4).round() / 1e4, (v.y * 1e4).round() / 1e4);
            (round(pl[0]), round(pl[pl.len() - 1]))
        };
        assert_eq!(ends(&pat), (Vec2::new(30.0, 50.0), Vec2::new(70.0, 50.0)));
        assert!(!pat.remove_line_point(0, 0, 2));
        assert_eq!(ends(&pat), (Vec2::new(30.0, 50.0), Vec2::new(70.0, 50.0)));
        // Lines can move around the list; the seam follows the id.
        pat.pieces[0].internals.insert(0, crate::model::InternalLine::default());
        pat.pieces[0].assign_line_ids();
        assert_eq!(ends(&pat), (Vec2::new(30.0, 50.0), Vec2::new(70.0, 50.0)));
        // Removing the line removes the seam.
        pat.remove_internal_line(0, 1);
        assert!(pat.seams.is_empty());
    }

    #[test]
    fn joining_renumbers_lines_and_keeps_their_seams() {
        let mut pat = sewn_to_line();
        let mut a = Piece::new("a");
        a.points = [(0.0, 300.0), (100.0, 300.0)].map(|(x, y)| Point::turn(Vec2::new(x, y))).to_vec();
        a.internals.push(crate::model::InternalLine::new(vec![Point::turn(Vec2::default()), Point::turn(Vec2::new(1.0, 0.0))]));
        a.assign_line_ids();
        // Make piece 0 an open line ending where `a` starts.
        pat.pieces[0].closed = false;
        pat.pieces[0].points.truncate(2);
        pat.pieces[0].points[1].pos = Vec2::new(0.0, 300.0);
        pat.pieces.push(a);
        let before = pat.seams[0].a.polyline(&pat.pieces);
        let joined = pat.join_ends((2, 0), (0, 1)).unwrap();
        let p = &pat.pieces[joined];
        assert_eq!(p.internals.len(), 2);
        assert_ne!(p.internals[0].id, p.internals[1].id);
        assert_eq!(pat.seams[0].a.piece, joined);
        assert_eq!(pat.seams[0].a.polyline(&pat.pieces), before);
    }

    #[test]
    fn duplicate_offsets_copy() {
        let mut pat = pattern_with_seam();
        let i = pat.duplicate_piece(0);
        assert_eq!(pat.pieces[i].name, "sq copy");
        assert_eq!(pat.pieces[i].points[0].pos, Vec2::new(120.0, 0.0));
        assert_eq!(pat.seams.len(), 1);
    }

    #[test]
    fn fraction_along_polyline() {
        let pts = [Vec2::new(0.0, 0.0), Vec2::new(10.0, 0.0), Vec2::new(10.0, 10.0)];
        assert_eq!(point_at_fraction(&pts, 0.75), Vec2::new(10.0, 5.0));
        assert_eq!(point_at_fraction(&pts, 1.0), Vec2::new(10.0, 10.0));
    }
}
