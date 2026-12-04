//! Pattern-making tools that reshape pieces along their internal lines:
//! adding a dart, cutting a piece in two, lengthening or shortening, and
//! slash and spread.
//!
//! The cutting tools work on an open line whose ends are both anchored on
//! a closed outline. The line splits the piece into two sides: side A runs
//! along the outline from the line's start to its end and back along the
//! line, side B the rest of the way round and back. Seams and line anchors
//! on the outline follow the points they were on.

use crate::curves::CurveEdit;
use crate::model::{InternalLine, Isometry, LineKind, Notch, Pattern, Piece, Point, PointKind, Polycurve, Vec2};
use crate::sewing::{EdgeSpan, OutlinePos, Seam, sew_proportionally};

/// Parameters this close to a segment's end are taken as its end point.
const AT_END: f64 = 1e-6;

fn cross(a: Vec2, b: Vec2) -> f64 {
    a.x * b.y - a.y * b.x
}

fn point_in_polygon(poly: &[Vec2], p: Vec2) -> bool {
    let n = poly.len();
    let mut inside = false;
    for i in 0..n {
        let (a, b) = (poly[i], poly[(i + 1) % n]);
        if (a.y > p.y) != (b.y > p.y) && p.x < a.x + (p.y - a.y) / (b.y - a.y) * (b.x - a.x) {
            inside = !inside;
        }
    }
    inside
}

pub(crate) fn signed_area(poly: &[Vec2]) -> f64 {
    let n = poly.len();
    (0..n).map(|i| cross(poly[i], poly[(i + 1) % n])).sum::<f64>() * 0.5
}

/// The point with its handles swapped, for walking a path backwards.
fn reversed(p: Point) -> Point {
    Point { handle_in: p.handle_out, handle_out: p.handle_in, ..p }
}

/// Outline position of parameter `r` (segment plus fraction) on a closed
/// outline of `n` segments.
fn at_param(r: f64, n: usize) -> OutlinePos {
    let r = if r >= n as f64 { r - n as f64 } else { r }.max(0.0);
    let seg = (r.floor() as usize).min(n - 1);
    OutlinePos::new(seg, (r - seg as f64).min(1.0))
}

/// The outline span of `span` as the parameter it starts from, walking
/// forward, and its length in segments, on an outline of `n` segments.
fn forward_range(span: &EdgeSpan, n: usize) -> (f64, f64) {
    let (from, to) = if span.forward { (span.start, span.end) } else { (span.end, span.start) };
    let start = from.seg as f64 + from.t;
    (start, (to.seg as f64 + to.t - start).rem_euclid(n as f64))
}

/// Start cut-off piece `b` for draping where it was beside `a`: its
/// arrangement shifted by how far its top middle is from `a`'s. Only for
/// unturned arrangements; turned ones are left as they are.
fn place_beside(a: &Piece, b: &mut Piece) {
    let (Some((lo_a, hi_a)), Some((lo_b, hi_b))) = (a.bounds(), b.bounds()) else { return };
    let Some(arr) = &mut b.arrangement else { return };
    if arr.rotation != 0.0 {
        return;
    }
    let dx = (lo_b.x + hi_b.x - lo_a.x - hi_a.x) * 0.5;
    arr.offset = arr.offset + Vec2::new(if arr.flipped { -dx } else { dx }, hi_b.y - hi_a.y);
}

/// Whether the outline turns a corner (a turn point where it bends more
/// than a few degrees) strictly between `a` and `b`, walking forward.
fn corner_between(p: &Piece, a: OutlinePos, b: OutlinePos) -> bool {
    const BEND: f64 = 10.0;
    let n = p.segment_count();
    let span = (b.param() - a.param()).rem_euclid(n as f64);
    (0..n).any(|k| {
        let from_a = (k as f64 - a.param()).rem_euclid(n as f64);
        if from_a <= AT_END || from_a >= span - AT_END || p.points[k].kind != PointKind::Turn {
            return false;
        }
        let prev = (k + n - 1) % n;
        let before = p.eval_segment(prev, 1.0) - p.eval_segment(prev, 0.98);
        let after = p.eval_segment(k, 0.02) - p.eval_segment(k, 0.0);
        cross(before, after).atan2(before.dot(after)).to_degrees().abs() > BEND
    })
}

/// The two sides of a piece either side of a cutting line.
struct Sides {
    /// Outline points where the line starts and ends.
    k: [usize; 2],
    /// Segments of outline along side A (from `k[0]` to `k[1]`).
    len_a: usize,
    /// Points of the outline.
    n: usize,
}

impl Sides {
    /// Whether outline parameter `r` (walking forward) is on side A.
    fn on_a(&self, r: f64) -> bool {
        (r - self.k[0] as f64).rem_euclid(self.n as f64) < self.len_a as f64
    }
}

impl Pattern {
    /// Whether a dart `width` wide can open at `at` on `piece`'s outline
    /// and, given its `tip`, reach it; `Err` says why not. The mouth must
    /// fit on the outline without spanning a corner, and the tip and both
    /// legs must be inside the piece.
    pub fn dart_check(&self, piece: usize, at: OutlinePos, width: f64, tip: Option<Vec2>) -> Result<[OutlinePos; 2], &'static str> {
        let p = &self.pieces[piece];
        if !p.closed || p.segment_count() < 3 {
            return Err("Darts go in closed pieces");
        }
        if width.is_nan() || width <= 0.0 {
            return Err("The dart needs a width");
        }
        if width >= p.perimeter() * 0.5 {
            return Err("The dart is wider than the piece");
        }
        let ends = [false, true].map(|forward| p.pos_at_distance(at, width * 0.5, forward));
        let [Some(a), Some(b)] = ends else { return Err("The dart is wider than the piece") };
        if corner_between(p, a, b) {
            return Err("A dart can't open across a corner");
        }
        if let Some(tip) = tip {
            let inside = |end: OutlinePos| p.contains(p.eval_pos(end).lerp(tip, 0.5));
            if !p.contains(tip) || !inside(a) || !inside(b) {
                return Err("The dart's tip must be inside the piece");
            }
        }
        Ok([a, b])
    }

    /// Add a dart to closed `piece`: two stitch-line legs from the outline,
    /// `width` mm apart along it either side of `at`, meeting at `tip`, and
    /// a seam sewing the legs together. Returns the legs' line indices.
    /// Fails, changing nothing, where [`Self::dart_check`] does.
    pub fn add_dart(&mut self, piece: usize, at: OutlinePos, tip: Vec2, width: f64) -> Result<[usize; 2], &'static str> {
        let [a, b] = self.dart_check(piece, at, width, Some(tip))?;
        let p = &self.pieces[piece];
        let legs = [a, b].map(|end| {
            let mut leg = InternalLine::new(vec![Point::turn(p.eval_pos(end)), Point::turn(tip)]);
            leg.kind = LineKind::Stitch;
            leg.anchors = [Some(end), None];
            leg
        });
        let p = &mut self.pieces[piece];
        let first = p.internals.len();
        p.internals.extend(legs);
        p.assign_line_ids();
        let leg = |i: usize| EdgeSpan {
            piece,
            line: Some(p.internals[i].id),
            start: OutlinePos::new(0, 0.0),
            end: OutlinePos::new(0, 1.0),
            forward: true,
        };
        self.seams.push(Seam { a: leg(first), b: leg(first + 1) });
        Ok([first, first + 1])
    }

    /// Check that line `line` of `piece` can cut it: an open line inside a
    /// closed piece, from the outline to the outline.
    fn cutting_line(&self, piece: usize, line: usize) -> Result<[OutlinePos; 2], &'static str> {
        let p = &self.pieces[piece];
        let l = &p.internals[line];
        if !p.closed || p.segment_count() < 3 {
            return Err("Only closed pieces can be cut");
        }
        if l.closed || l.points.len() < 2 {
            return Err("The line must be open");
        }
        let [Some(a), Some(b)] = l.anchors else {
            return Err("Both ends of the line must be on the outline");
        };
        let ends = [l.points[0].pos, l.points[l.points.len() - 1].pos];
        if (ends[0] - ends[1]).length() < 1e-3 {
            return Err("The line's ends must be apart");
        }
        let pts = l.flatten();
        let mids = pts.windows(2).map(|w| w[0].lerp(w[1], 0.5));
        if !mids.into_iter().all(|m| p.contains(m)) {
            return Err("The line must run inside the piece");
        }
        Ok([a, b])
    }

    /// The outline point at `pos`, added (keeping seams in place) unless
    /// there is one.
    fn point_at(&mut self, piece: usize, pos: OutlinePos) -> usize {
        let p = &self.pieces[piece];
        if pos.t < AT_END {
            pos.seg
        } else if pos.t > 1.0 - AT_END {
            p.next(pos.seg).unwrap_or(pos.seg)
        } else {
            self.insert_point_raw(piece, pos.seg, pos.t)
        }
    }

    /// Put points on the outline where line `line` meets it, freezing the
    /// curves there. With `split_seams`, seams running over them are split
    /// so none crosses from one side of the line to the other.
    fn split_sides(&mut self, piece: usize, line: usize, split_seams: bool) -> Sides {
        let a = self.pieces[piece].internals[line].anchors[0].expect("checked by cutting_line");
        let mut k0 = self.point_at(piece, a);
        let b = self.pieces[piece].internals[line].anchors[1].expect("checked by cutting_line");
        let count = self.pieces[piece].points.len();
        let k1 = self.point_at(piece, b);
        if self.pieces[piece].points.len() > count && k0 >= k1 {
            k0 += 1;
        }
        let p = &mut self.pieces[piece];
        p.materialize_handles(k0);
        p.materialize_handles(k1);
        let l = &mut p.internals[line];
        let last = l.points.len() - 1;
        l.materialize_handles(0);
        l.materialize_handles(last);
        let n = p.points.len();
        if split_seams {
            self.split_seams_at(piece, &[k0, k1]);
        }
        Sides { k: [k0, k1], len_a: (k1 + n - k0) % n, n }
    }

    /// Split seams on `piece`'s outline running over any of points `cuts`
    /// in two there, sharing out the other edge in proportion.
    fn split_seams_at(&mut self, piece: usize, cuts: &[usize]) {
        let n = self.pieces[piece].segment_count();
        let crossing = |span: &EdgeSpan| {
            let (start, len) = forward_range(span, n);
            let inside = |&&k: &&usize| {
                let offset = (k as f64 - start).rem_euclid(n as f64);
                offset > AT_END && offset < len - AT_END
            };
            span.on_outline_of(piece).then(|| cuts.iter().find(inside).copied()).flatten()
        };
        for _ in 0..1000 {
            let found = self.seams.iter().enumerate().find_map(|(si, seam)| {
                seam.spans().iter().enumerate().find_map(|(side, span)| crossing(span).map(|k| (si, side, k)))
            });
            let Some((si, side, k)) = found else { return };
            let spans = self.seams.remove(si).spans();
            let (mine, theirs) = (spans[side], spans[1 - side]);
            let at = OutlinePos::new(k, 0.0);
            let parts = [EdgeSpan { end: at, ..mine }, EdgeSpan { start: at, ..mine }];
            for s in sew_proportionally(&self.pieces, &parts, &[theirs]) {
                self.seams.push(if side == 0 { s } else { Seam { a: s.b, b: s.a } });
            }
        }
    }

    /// Outline of side A (`a`) or B of `piece` cut along `line`, flattened.
    fn side_polygon(&self, piece: usize, line: usize, a: bool) -> Vec<Vec2> {
        let p = &self.pieces[piece];
        let l = &p.internals[line];
        let [Some(s), Some(e)] = l.anchors else { return Vec::new() };
        let mut poly = if a { p.walk(s, e) } else { p.walk(e, s) };
        let mut along = l.flatten();
        if a {
            along.reverse();
        }
        poly.extend(&along[1..along.len() - 1]);
        poly
    }

    /// Cut closed `piece` in two along its line `line`, which must run from
    /// the outline to the outline. The piece keeps side A; side B becomes a
    /// new piece, returned. Lines, drill holes and seams go with the side
    /// they're on (seams on the cutting line go with side A); seams running
    /// over the cut are split there. With `sew`, the cut edges are sewn back
    /// together. Symmetry links on the piece are dropped.
    pub fn cut_along_line(&mut self, piece: usize, line: usize, sew: bool) -> Result<usize, &'static str> {
        self.cutting_line(piece, line)?;
        let poly_a = self.side_polygon(piece, line, true);
        let sides = self.split_sides(piece, line, true);
        let Sides { k: [k0, k1], len_a, n } = sides;
        let len_b = n - len_a;
        let p = &self.pieces[piece];
        let cut = p.internals[line].clone();
        let m = cut.points.len() - 1;

        // Each side's outline, then its stretch of the line back to the start.
        let side = |from: usize, len: usize, forward: bool| -> Vec<Point> {
            let mut along: Vec<Point> = cut.points.clone();
            if !forward {
                along = along.into_iter().rev().map(reversed).collect();
            }
            let mut pts: Vec<Point> = (0..=len).map(|i| p.points[(from + i) % n]).collect();
            let last = pts.len() - 1;
            pts[0].handle_in = along[m].handle_in;
            pts[last].handle_out = along[0].handle_out;
            for i in [0, last] {
                pts[i].kind = PointKind::Turn;
                pts[i].allowance = if i == last { None } else { pts[i].allowance };
            }
            pts.extend(along[1..m].iter().map(|q| Point { allowance: None, ..*q }));
            pts
        };
        let pts_a = side(k0, len_a, false);
        let pts_b = side(k1, len_b, true);
        let (na, nb) = (pts_a.len(), pts_b.len());

        let new = self.pieces.len();
        let mut b = Piece { id: 0, name: format!("{} 2", p.name), points: pts_b, internals: Vec::new(), drill_holes: Vec::new(), notches: Vec::new(), pins: Vec::new(), ..p.clone() };
        let mut a = Piece { points: pts_a, internals: Vec::new(), drill_holes: Vec::new(), notches: Vec::new(), pins: Vec::new(), ..p.clone() };

        // Where an outline span on the old piece goes: side and range.
        let to_side = |start: f64, len: f64| -> (bool, OutlinePos, OutlinePos) {
            let on_a = sides.on_a(start + len * 0.5);
            let (base, count) = if on_a { (k0, na) } else { (k1, nb) };
            let from = (start - base as f64).rem_euclid(n as f64);
            let from = if from > (n as f64) - AT_END { 0.0 } else { from };
            (on_a, at_param(from, count), at_param(from + len, count))
        };
        let cut_id = cut.id;
        let mut b_lines = Vec::new();
        for (li, l) in p.internals.iter().enumerate() {
            if li == line {
                continue;
            }
            let pts = l.flatten();
            let on_a = pts.iter().filter(|&&q| point_in_polygon(&poly_a, q)).count() * 2 >= pts.len();
            let mut l = l.clone();
            for anchor in &mut l.anchors {
                *anchor = anchor.and_then(|pos| {
                    let (side_a, at, _) = to_side(pos.seg as f64 + pos.t, 0.0);
                    (side_a == on_a).then_some(at)
                });
            }
            if !on_a {
                b_lines.push(l.id);
            }
            (if on_a { &mut a } else { &mut b }).internals.push(l);
        }
        for &h in &p.drill_holes {
            (if point_in_polygon(&poly_a, h) { &mut a } else { &mut b }).drill_holes.push(h);
        }
        for n in &p.notches {
            let (on_a, at, _) = to_side(n.at.seg as f64 + n.at.t, 0.0);
            (if on_a { &mut a } else { &mut b }).notches.push(Notch { at });
        }
        for &pin in &p.pins {
            let (on_a, at, _) = to_side(pin.seg as f64 + pin.t, 0.0);
            (if on_a { &mut a } else { &mut b }).pins.push(at);
        }

        for seam in &mut self.seams {
            for span in seam.spans_mut() {
                if span.piece != piece {
                    continue;
                }
                match span.line {
                    None => {
                        let (start, len) = forward_range(span, n);
                        let (on_a, from, to) = to_side(start, len);
                        let (s, e) = if span.forward { (from, to) } else { (to, from) };
                        *span = EdgeSpan { piece: if on_a { piece } else { new }, start: s, end: e, ..*span };
                    }
                    Some(id) if id == cut_id => {
                        // Side A runs back along the line, from its end.
                        let back = |pos: OutlinePos| at_param(len_a as f64 + m as f64 - (pos.seg as f64 + pos.t), na);
                        *span = EdgeSpan { line: None, start: back(span.start), end: back(span.end), forward: !span.forward, ..*span };
                    }
                    Some(id) if b_lines.contains(&id) => span.piece = new,
                    Some(_) => {}
                }
            }
        }
        place_beside(&a, &mut b);
        self.pieces[piece] = a;
        self.pieces.push(b);
        if sew {
            let edge = |piece: usize, from: usize, count: usize| EdgeSpan {
                piece,
                line: None,
                start: OutlinePos::new(from, 0.0),
                end: OutlinePos::new(count - 1, 1.0),
                forward: true,
            };
            self.seams.push(Seam { a: edge(piece, len_a, na).reversed(), b: edge(new, len_b, nb) });
        }
        self.symmetries.retain(|s| !s.touches(piece));
        self.assign_piece_ids();
        self.validate_seams();
        Ok(new)
    }

    /// Open `piece` along its line `line` and move the smaller side by the
    /// isometry `map` gives for it: the line's direction from start to end,
    /// and whether that side lies to the right of it. The outline is split
    /// where the line meets it, except at `hinge` (0 or 1, the line end that
    /// stays joined), and straight segments bridge the gaps.
    fn spread_along(
        &mut self,
        piece: usize,
        line: usize,
        hinge: Option<usize>,
        map: impl FnOnce([Vec2; 2], bool) -> Result<Isometry, &'static str>,
    ) -> Result<(), &'static str> {
        self.cutting_line(piece, line)?;
        let polys = [true, false].map(|a| self.side_polygon(piece, line, a));
        let move_a = signed_area(&polys[0]).abs() <= signed_area(&polys[1]).abs();
        let moving = &polys[usize::from(!move_a)];
        // Side A lies right of the line on a counter-clockwise outline.
        let right = move_a == (self.pieces[piece].area() > 0.0);
        let l = &self.pieces[piece].internals[line];
        let ends = [l.points[0].pos, l.points[l.points.len() - 1].pos];
        let map = map(ends, right)?;

        // Which of the other lines' points and holes move, before the outline does.
        let p = &self.pieces[piece];
        let line_moves: Vec<Vec<bool>> = (p.internals.iter().enumerate())
            .map(|(li, l)| l.points.iter().map(|q| li != line && point_in_polygon(moving, q.pos)).collect())
            .collect();
        let hole_moves: Vec<bool> = p.drill_holes.iter().map(|&h| point_in_polygon(moving, h)).collect();

        let Sides { k: [k0, k1], .. } = self.split_sides(piece, line, false);
        // The moving side runs forward from `enter` to `leave`.
        let (mut enter, mut leave) = if move_a { (k0, k1) } else { (k1, k0) };
        let hinge_at = hinge.map(|h| [k0, k1][h]);
        // Split each open end into a point staying with the fixed side and
        // one going with the moving side, the next point along the outline.
        let mut first = enter;
        if hinge_at != Some(enter) {
            self.duplicate_point(piece, enter);
            first = enter + 1;
            leave += usize::from(leave > enter);
        }
        let mut last = leave;
        if hinge_at != Some(leave) {
            self.duplicate_point(piece, leave);
            if first > leave {
                first += 1;
            }
            if enter > leave {
                enter += 1;
            }
            last = leave;
        }
        let p = &mut self.pieces[piece];
        let n = p.points.len();
        let mut i = first;
        loop {
            let q = &mut p.points[i];
            q.pos = map.apply(q.pos);
            q.handle_in = q.handle_in.map(|h| map.linear(h));
            q.handle_out = q.handle_out.map(|h| map.linear(h));
            if i == last {
                break;
            }
            i = (i + 1) % n;
        }
        // The cutting line stays with the fixed side.
        let fixed_end = |k: usize, duplicated: bool| OutlinePos::new((if duplicated && k == leave { k + 1 } else { k }) % n, 0.0);
        let at_enter = fixed_end(enter, hinge_at != Some(enter));
        let at_leave = fixed_end(leave, hinge_at != Some(leave));
        let l = &mut p.internals[line];
        l.anchors = if move_a { [Some(at_enter), Some(at_leave)] } else { [Some(at_leave), Some(at_enter)] };

        for (l, moves) in p.internals.iter_mut().zip(&line_moves) {
            for (q, _) in l.points.iter_mut().zip(moves).filter(|(_, m)| **m) {
                q.pos = map.apply(q.pos);
                q.handle_in = q.handle_in.map(|h| map.linear(h));
                q.handle_out = q.handle_out.map(|h| map.linear(h));
            }
        }
        for (h, _) in p.drill_holes.iter_mut().zip(&hole_moves).filter(|(_, m)| **m) {
            *h = map.apply(*h);
        }
        // Line ends on the outline stay on it, wherever it went.
        let p = &mut self.pieces[piece];
        let outline = p.clone();
        for l in &mut p.internals {
            let last = l.points.len() - 1;
            for (side, i) in [(0, 0), (1, last)] {
                if let Some(a) = l.anchors[side] {
                    l.points[i].pos = outline.eval_pos(a);
                }
            }
        }
        self.symmetries.retain(|s| !s.touches(piece));
        Ok(())
    }

    /// Put a copy of outline point `k` right after it, joined to it by a
    /// straight segment (of no length yet). The copy takes the curve
    /// leaving the point, and seams and anchors starting there.
    fn duplicate_point(&mut self, piece: usize, k: usize) {
        let p = &mut self.pieces[piece];
        let mut copy = p.points[k];
        copy.kind = PointKind::Turn;
        copy.handle_in = None;
        let q = &mut p.points[k];
        q.kind = PointKind::Turn;
        q.handle_out = None;
        q.allowance = None;
        p.points.insert(k + 1, copy);
        self.remap_positions(piece, |pos| if pos.seg >= k { OutlinePos::new(pos.seg + 1, pos.t) } else { pos });
    }

    /// Lengthen (positive `amount`, mm) or shorten `piece` across its line
    /// `line`: the smaller side moves away from the line, square to it, and
    /// straight segments bridge the gap. Shortening overlaps the sides; the
    /// outline then needs truing.
    pub fn lengthen(&mut self, piece: usize, line: usize, amount: f64) -> Result<(), &'static str> {
        self.spread_along(piece, line, None, |[a, b], right| {
            let d = b - a;
            let len = d.length();
            let normal = Vec2::new(d.y, -d.x) * (1.0 / len);
            Ok(Isometry::translation(normal * if right { amount } else { -amount }))
        })
    }

    /// Slash `piece` along its line `line` and spread the smaller side open
    /// by `amount` mm at one end of the line, turning it about the other
    /// end, `hinge` (0 for the line's start, 1 for its end). A negative
    /// amount closes the sides over each other.
    pub fn slash_spread(&mut self, piece: usize, line: usize, hinge: usize, amount: f64) -> Result<(), &'static str> {
        self.spread_along(piece, line, Some(hinge), |ends, right| {
            let (h, o) = (ends[hinge], ends[1 - hinge]);
            let reach = (o - h).length();
            if amount.abs() >= 2.0 * reach {
                return Err("The spread is wider than the line is long");
            }
            // Seen from the hinge, the moving side lies on the left when it's
            // right of a line running towards the hinge.
            let left = right == (hinge == 1);
            let angle = 2.0 * (amount / (2.0 * reach)).asin().to_degrees();
            Ok(Isometry::rotation(h, if left { angle } else { -angle }))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(w: f64, h: f64) -> Piece {
        let mut p = Piece::new("r");
        p.points = [(0.0, 0.0), (w, 0.0), (w, h), (0.0, h)].map(|(x, y)| Point::turn(Vec2::new(x, y))).to_vec();
        p.closed = true;
        p
    }

    /// A 100 × 200 rectangle with a line across it at height `y`.
    fn crossed(y: f64) -> Pattern {
        let mut p = rect(100.0, 200.0);
        let mut l = InternalLine::new(vec![Point::turn(Vec2::new(0.0, y)), Point::turn(Vec2::new(100.0, y))]);
        l.kind = LineKind::LengthenShorten;
        l.anchors = [p.outline_pos_at(l.points[0].pos), p.outline_pos_at(l.points[1].pos)];
        p.internals.push(l);
        let mut pat = Pattern { pieces: vec![p], ..Pattern::default() };
        pat.assign_piece_ids();
        pat
    }

    fn bounds(p: &Piece) -> (Vec2, Vec2) {
        p.bounds().unwrap()
    }

    fn close(a: Vec2, b: Vec2) -> bool {
        (a - b).length() < 1e-6
    }

    #[test]
    fn darts_cant_open_across_a_corner_but_can_beside_one() {
        let pat = Pattern { pieces: vec![rect(100.0, 200.0)], ..Pattern::default() };
        // 5 mm from the bottom-right corner, 20 wide: it would wrap round it.
        assert_eq!(pat.dart_check(0, OutlinePos::new(0, 0.95), 20.0, None), Err("A dart can't open across a corner"));
        assert!(pat.dart_check(0, OutlinePos::new(0, 0.85), 20.0, None).is_ok());
        assert_eq!(pat.dart_check(0, OutlinePos::new(0, 0.5), 20.0, Some(Vec2::new(50.0, -10.0))), Err("The dart's tip must be inside the piece"));
    }

    #[test]
    fn cutting_takes_each_notch_to_its_side() {
        let mut pat = crossed(100.0);
        // Up the right side at 50 (below the line) and 150 (above it).
        pat.pieces[0].notches = vec![Notch { at: OutlinePos::new(1, 0.25) }, Notch { at: OutlinePos::new(1, 0.75) }];
        let b = pat.cut_along_line(0, 0, false).unwrap();
        let at = |pi: usize| -> Vec<Vec2> { let p = &pat.pieces[pi]; p.notches.iter().map(|n| p.eval_pos(n.at)).collect() };
        let (on_a, on_b) = (at(0), at(b));
        assert_eq!((on_a.len(), on_b.len()), (1, 1));
        let all: Vec<Vec2> = on_a.into_iter().chain(on_b).collect();
        assert!(all.iter().any(|&p| close(p, Vec2::new(100.0, 50.0))));
        assert!(all.iter().any(|&p| close(p, Vec2::new(100.0, 150.0))));
    }

    #[test]
    fn unfolding_mirrors_notches_and_drops_those_on_the_fold() {
        let mut pat = Pattern { pieces: vec![rect(100.0, 200.0)], ..Pattern::default() };
        // One on the bottom edge, one on the left edge (the fold).
        pat.pieces[0].notches = vec![Notch { at: OutlinePos::new(0, 0.3) }, Notch { at: OutlinePos::new(3, 0.5) }];
        pat.unfold(0, &[3]).unwrap();
        let p = &pat.pieces[0];
        let mut xs: Vec<f64> = p.notches.iter().map(|n| p.eval_pos(n.at)).map(|q| { assert!(q.y.abs() < 1e-6); q.x }).collect();
        xs.sort_by(f64::total_cmp);
        assert_eq!(xs.len(), 2);
        assert!((xs[0] + 30.0).abs() < 1e-6 && (xs[1] - 30.0).abs() < 1e-6, "{xs:?}");
    }

    #[test]
    fn a_notch_on_one_mirrored_piece_appears_on_the_other() {
        let mut pat = Pattern { pieces: vec![rect(100.0, 200.0)], ..Pattern::default() };
        let copy = pat.duplicate_mirrored(0);
        let before = pat.clone();
        pat.pieces[0].notches.push(Notch { at: OutlinePos::new(1, 0.5) });
        pat.mirror_changes(&before, None);
        let p = &pat.pieces[copy];
        assert_eq!(p.notches.len(), 1);
        let want = pat.symmetries[0].map.apply(Vec2::new(100.0, 100.0));
        assert!(close(p.eval_pos(p.notches[0].at), want));
        // Removing it takes the copy's away too.
        let before = pat.clone();
        pat.pieces[0].notches.clear();
        pat.mirror_changes(&before, None);
        assert!(pat.pieces[copy].notches.is_empty());
    }

    #[test]
    fn darts_are_two_legs_sewn_together() {
        let mut pat = Pattern { pieces: vec![rect(100.0, 200.0)], ..Pattern::default() };
        let legs = pat.add_dart(0, OutlinePos::new(0, 0.5), Vec2::new(50.0, 80.0), 20.0).unwrap();
        let p = &pat.pieces[0];
        let starts = legs.map(|i| p.internals[i].points[0].pos);
        assert!(close(starts[0], Vec2::new(40.0, 0.0)) && close(starts[1], Vec2::new(60.0, 0.0)));
        assert!(legs.iter().all(|&i| p.internals[i].kind == LineKind::Stitch && p.internals[i].anchors[0].is_some()));
        let [seam] = &pat.seams[..] else { panic!("one seam") };
        assert_eq!((seam.a.length(&pat.pieces), seam.b.length(&pat.pieces)), (p.internals[legs[0]].perimeter(), p.internals[legs[1]].perimeter()));
        assert!(pat.add_dart(0, OutlinePos::new(0, 0.5), Vec2::new(50.0, -10.0), 20.0).is_err());
        assert!(pat.add_dart(0, OutlinePos::new(0, 0.5), Vec2::new(50.0, 80.0), 400.0).is_err());
    }

    #[test]
    fn cutting_splits_the_piece_and_its_seams() {
        let mut pat = crossed(50.0);
        let other = rect(100.0, 200.0);
        pat.pieces.push(other);
        // The left side, crossing the cut, sewn to the other piece's right side.
        let side = |piece, seg| EdgeSpan { piece, line: None, start: OutlinePos::new(seg, 0.0), end: OutlinePos::new(seg, 1.0), forward: true };
        pat.seams.push(Seam { a: side(0, 3), b: side(1, 1).reversed() });
        pat.pieces[0].drill_holes = vec![Vec2::new(50.0, 20.0), Vec2::new(50.0, 150.0)];
        pat.pieces[0].arrangement = Some(crate::model::Arrangement::at("front"));
        let new = pat.cut_along_line(0, 0, true).unwrap();
        // Draped where it was: its top 150 mm above the kept side's.
        assert_eq!(pat.pieces[new].arrangement.as_ref().unwrap().offset, Vec2::new(0.0, 150.0));
        assert_eq!(new, 2);
        let (a, b) = (&pat.pieces[0], &pat.pieces[2]);
        assert_eq!(bounds(a), (Vec2::new(0.0, 0.0), Vec2::new(100.0, 50.0)));
        assert_eq!(bounds(b), (Vec2::new(0.0, 50.0), Vec2::new(100.0, 200.0)));
        assert!((a.area().abs() - 5000.0).abs() < 1e-6 && (b.area().abs() - 15000.0).abs() < 1e-6);
        assert!(a.internals.is_empty() && b.internals.is_empty());
        assert_eq!((a.drill_holes.len(), b.drill_holes.len()), (1, 1));
        assert!(b.id != 0 && b.id != a.id);
        // The left side's seam split at the cut, the other edge shared out
        // in proportion; and the cut edges sewn back together.
        assert_eq!(pat.seams.len(), 3);
        for s in &pat.seams {
            let (la, lb) = (s.a.length(&pat.pieces), s.b.length(&pat.pieces));
            assert!((la - lb).abs() < 1e-6, "{la} vs {lb}");
            for t in [0.0, 1.0] {
                let ends = [s.a, s.b].map(|sp| crate::sewing::point_at_fraction(&sp.polyline(&pat.pieces), t));
                if s.a.piece != 1 && s.b.piece != 1 {
                    assert!(close(ends[0], ends[1]), "cut seam ends {ends:?}");
                }
            }
        }
        let lens: Vec<f64> = pat.seams.iter().map(|s| s.a.length(&pat.pieces)).collect();
        assert!(lens.iter().any(|l| (l - 50.0).abs() < 1e-6) && lens.iter().any(|l| (l - 150.0).abs() < 1e-6));
        assert!(lens.iter().any(|l| (l - 100.0).abs() < 1e-6));
    }

    #[test]
    fn lines_and_their_seams_go_with_their_side() {
        let mut pat = crossed(50.0);
        let l = &mut pat.pieces[0].internals[0];
        l.points.insert(1, Point::turn(Vec2::new(50.0, 80.0)));
        let mut pocket = InternalLine::new([(20.0, 120.0), (80.0, 120.0), (80.0, 180.0)].map(|(x, y)| Point::turn(Vec2::new(x, y))).to_vec());
        pocket.kind = LineKind::Stitch;
        pat.pieces[0].internals.push(pocket);
        pat.pieces.push(rect(60.0, 60.0));
        pat.assign_piece_ids();
        let ids: Vec<u32> = pat.pieces[0].internals.iter().map(|l| l.id).collect();
        let on = |line: u32, seg: usize| EdgeSpan { piece: 0, line: Some(line), start: OutlinePos::new(seg, 0.0), end: OutlinePos::new(seg, 1.0), forward: true };
        let top = EdgeSpan { piece: 1, line: None, start: OutlinePos::new(2, 0.0), end: OutlinePos::new(2, 1.0), forward: true };
        pat.seams = vec![Seam { a: on(ids[1], 0), b: top }, Seam { a: on(ids[0], 0), b: top }];
        let before: Vec<Vec<Vec2>> = pat.seams.iter().map(|s| s.a.polyline(&pat.pieces)).collect();
        let new = pat.cut_along_line(0, 0, false).unwrap();
        let (a, b) = (&pat.pieces[0], &pat.pieces[new]);
        assert!((a.area().abs() - (5000.0 + 1500.0)).abs() < 1e-6);
        assert!((b.area().abs() - (15000.0 - 1500.0)).abs() < 1e-6);
        assert_eq!((a.internals.len(), b.internals.len()), (0, 1));
        // The pocket's seam moved with it; the cut line's became side A's edge.
        assert_eq!((pat.seams[0].a.piece, pat.seams[0].a.line), (new, Some(ids[1])));
        assert_eq!((pat.seams[1].a.piece, pat.seams[1].a.line), (0, None));
        for (s, old) in pat.seams.iter().zip(before) {
            let now = s.a.polyline(&pat.pieces);
            assert!(close(now[0], old[0]) && close(now[now.len() - 1], old[old.len() - 1]), "{now:?} vs {old:?}");
        }
    }

    #[test]
    fn cutting_needs_a_line_across() {
        let mut pat = crossed(50.0);
        pat.pieces[0].internals[0].anchors[1] = None;
        assert!(pat.cut_along_line(0, 0, false).is_err());
        assert!(pat.lengthen(0, 0, 10.0).is_err());
    }

    #[test]
    fn lengthening_moves_the_smaller_side() {
        let mut pat = crossed(50.0);
        let mut inner = InternalLine::new(vec![Point::turn(Vec2::new(50.0, 20.0)), Point::turn(Vec2::new(50.0, 150.0))]);
        inner.kind = LineKind::Mark;
        pat.pieces[0].internals.push(inner);
        pat.pieces[0].drill_holes = vec![Vec2::new(10.0, 10.0), Vec2::new(10.0, 100.0)];
        // The bottom edge, sewn to itself reversed, follows its points.
        let bottom = EdgeSpan { piece: 0, line: None, start: OutlinePos::new(0, 0.0), end: OutlinePos::new(0, 1.0), forward: true };
        let left = EdgeSpan { piece: 0, line: None, start: OutlinePos::new(3, 0.0), end: OutlinePos::new(3, 1.0), forward: true };
        pat.seams.push(Seam { a: bottom, b: left });
        pat.lengthen(0, 0, 30.0).unwrap();
        let p = &pat.pieces[0];
        assert_eq!(bounds(p), (Vec2::new(0.0, -30.0), Vec2::new(100.0, 200.0)));
        assert!((p.area().abs() - 23000.0).abs() < 1e-6);
        assert_eq!(p.points.len(), 8);
        // The line stays with the top, the mark crossing it stretches.
        let l = &p.internals[0];
        assert!(close(l.points[0].pos, Vec2::new(0.0, 50.0)) && close(l.points[1].pos, Vec2::new(100.0, 50.0)));
        assert!(close(p.eval_pos(l.anchors[0].unwrap()), l.points[0].pos));
        assert!(close(p.eval_pos(l.anchors[1].unwrap()), l.points[1].pos));
        assert!(close(p.internals[1].points[0].pos, Vec2::new(50.0, -10.0)));
        assert!(close(p.internals[1].points[1].pos, Vec2::new(50.0, 150.0)));
        assert_eq!(p.drill_holes, vec![Vec2::new(10.0, -20.0), Vec2::new(10.0, 100.0)]);
        // The bottom moved; the left side grew by the bridge.
        let s = pat.seams[0];
        assert!((s.a.length(&pat.pieces) - 100.0).abs() < 1e-6);
        assert!((s.b.length(&pat.pieces) - 230.0).abs() < 1e-6);
        assert!(close(s.a.eval(&pat.pieces, s.a.start), Vec2::new(0.0, -30.0)));
    }

    #[test]
    fn lengthening_works_whichever_way_the_line_runs() {
        let mut pat = crossed(150.0);
        pat.pieces[0].internals[0].points.reverse();
        pat.pieces[0].internals[0].anchors.reverse();
        pat.lengthen(0, 0, -20.0).unwrap();
        assert_eq!(bounds(&pat.pieces[0]), (Vec2::new(0.0, 0.0), Vec2::new(100.0, 180.0)));
        assert!((pat.pieces[0].area().abs() - 18000.0).abs() < 1e-6);
    }

    #[test]
    fn slash_and_spread_opens_a_wedge_at_one_end() {
        let mut pat = crossed(50.0);
        pat.slash_spread(0, 0, 0, 20.0).unwrap();
        let p = &pat.pieces[0];
        // Hinged at the left: the left side stays joined, the right opens
        // 20 mm, the bottom turning down.
        assert_eq!(p.points.len(), 7);
        let right: Vec<Vec2> = p.points.iter().map(|q| q.pos).filter(|q| (q.x - 100.0).abs() < 1.0 && q.y < 60.0).collect();
        assert_eq!(right.len(), 1, "{right:?}");
        let opened = p.points.iter().map(|q| q.pos).filter(|q| q.x > 90.0 && q.y < 50.0).map(|q| (q - Vec2::new(100.0, 50.0)).length());
        assert!(opened.into_iter().any(|d| (d - 20.0).abs() < 1e-6));
        assert!(pat.slash_spread(0, 0, 0, 500.0).is_err());
    }
}
