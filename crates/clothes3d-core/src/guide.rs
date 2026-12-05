//! Mark guides: reusable sets of marks (drill holes such as snap centers,
//! and mark lines such as a tie's alignment line) laid out along an edge,
//! and placed on any number of edges of any pieces.
//!
//! A guide keeps its marks in its own coordinates: `x` along the edge from
//! the placement's start towards its end, `y` in from the edge, into the
//! piece. Each placement puts a copy of every mark on its piece, on the
//! inside of the edge, so placing the guide on the matching edge of a
//! mirror-image piece mirrors the marks.
//!
//! Guides stay editable: change a guide's marks, or move or delete one of
//! its marks on any piece, and [`Pattern::sync_guides`] (run after every
//! edit) carries the change to every placement. Reshaping a piece moves
//! its guide marks with the edge they're placed on.

use serde::{Deserialize, Serialize};

use crate::model::{InternalLine, LineKind, Pattern, Piece, Point, Polycurve, Vec2};
use crate::sewing::OutlinePos;

/// Marks closer than this (mm) count as where the guide put them.
const SAME: f64 = 1e-6;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MarkGuide {
    pub name: String,
    /// Drill holes, as `(along, in)` from the placement's start.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub holes: Vec<Vec2>,
    /// Mark lines, each as points `(along, in)`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lines: Vec<Vec<Vec2>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub placements: Vec<GuidePlacement>,
}

/// Where a guide is placed: along a piece's outline from `start` towards
/// `end`, and the marks it put there.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GuidePlacement {
    /// The piece's [`Piece::id`].
    pub piece: u64,
    pub start: OutlinePos,
    pub end: OutlinePos,
    /// Where this placement's holes are, in guide order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub holes: Vec<Vec2>,
    /// Ids of this placement's mark lines, in guide order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lines: Vec<u32>,
}

/// A placement's coordinates: origin, along and in, in piece coordinates.
#[derive(Clone, Copy, Debug)]
struct Frame {
    o: Vec2,
    x: Vec2,
    y: Vec2,
}

impl Frame {
    /// The frame from `start` towards `end` on `piece`'s outline, `y`
    /// pointing into the piece. `None` if the two are the same spot.
    fn new(piece: &Piece, start: OutlinePos, end: OutlinePos) -> Option<Self> {
        let n = piece.segment_count();
        if start.seg >= n || end.seg >= n {
            return None;
        }
        let (o, e) = (piece.eval_pos(start), piece.eval_pos(end));
        let d = e - o;
        let len = d.length();
        if len < 1e-6 {
            return None;
        }
        let x = d * (1.0 / len);
        let left = Vec2::new(-x.y, x.x);
        let out = piece.outward_normal(start) + piece.outward_normal(end);
        let y = if piece.closed && out.dot(left) > 0.0 { left * -1.0 } else { left };
        Some(Self { o, x, y })
    }

    fn to_piece(self, p: Vec2) -> Vec2 {
        self.o + self.x * p.x + self.y * p.y
    }

    fn to_guide(self, p: Vec2) -> Vec2 {
        let d = p - self.o;
        Vec2::new(d.dot(self.x), d.dot(self.y))
    }
}

fn same(a: Vec2, b: Vec2) -> bool {
    (a - b).length() < SAME
}

impl GuidePlacement {
    fn piece_index(&self, pattern: &Pattern) -> Option<usize> {
        pattern.pieces.iter().position(|p| p.id == self.piece && p.id != 0)
    }

    fn frame(&self, piece: &Piece) -> Option<Frame> {
        Frame::new(piece, self.start, self.end)
    }
}

impl MarkGuide {
    /// Where this guide's marks go on `piece` placed by `frame`.
    fn marks_on(&self, frame: &Frame) -> (Vec<Vec2>, Vec<Vec<Vec2>>) {
        let holes = self.holes.iter().map(|&h| frame.to_piece(h)).collect();
        let lines = self.lines.iter().map(|l| l.iter().map(|&p| frame.to_piece(p)).collect()).collect();
        (holes, lines)
    }
}

/// The mark lines and holes of `piece` lying within `reach` of the edge
/// framed by `frame` (and no further along it than its ends ± `reach`):
/// `(hole indices, line indices)`.
fn marks_near(piece: &Piece, frame: &Frame, length: f64, reach: f64) -> (Vec<usize>, Vec<usize>) {
    let inside = |p: Vec2| {
        let q = frame.to_guide(p);
        (-reach..=length + reach).contains(&q.x) && (-1.0..=reach).contains(&q.y)
    };
    let holes = (0..piece.drill_holes.len()).filter(|&i| inside(piece.drill_holes[i])).collect();
    let lines = (0..piece.internals.len())
        .filter(|&i| {
            let l = &piece.internals[i];
            l.kind == LineKind::Mark && !l.closed && l.points.iter().all(|p| inside(p.pos))
        })
        .collect();
    (holes, lines)
}

impl Pattern {
    /// Make a guide from the marks already along an edge of `piece`, from
    /// `start` towards `end`: its drill holes and mark lines within `reach`
    /// (mm) of the edge. They become the guide's first placement. Returns
    /// the guide's index.
    pub fn guide_from_edge(&mut self, name: impl Into<String>, piece: usize, start: OutlinePos, end: OutlinePos, reach: f64) -> Result<usize, String> {
        self.assign_piece_ids();
        let p = self.pieces.get(piece).ok_or("no such piece")?;
        let frame = Frame::new(p, start, end).ok_or("the edge's start and end are the same spot")?;
        let length = (p.eval_pos(end) - p.eval_pos(start)).length();
        let (holes, lines) = marks_near(p, &frame, length, reach);
        let guide = MarkGuide {
            name: name.into(),
            holes: holes.iter().map(|&i| frame.to_guide(p.drill_holes[i])).collect(),
            lines: lines.iter().map(|&i| p.internals[i].points.iter().map(|q| frame.to_guide(q.pos)).collect()).collect(),
            placements: vec![GuidePlacement {
                piece: p.id,
                start,
                end,
                holes: holes.iter().map(|&i| p.drill_holes[i]).collect(),
                lines: lines.iter().map(|&i| p.internals[i].id).collect(),
            }],
        };
        self.guides.push(guide);
        Ok(self.guides.len() - 1)
    }

    /// Place guide `guide` along `piece`'s outline from `start` towards
    /// `end`, adding its marks there.
    pub fn place_guide(&mut self, guide: usize, piece: usize, start: OutlinePos, end: OutlinePos) -> Result<(), String> {
        self.assign_piece_ids();
        let p = self.pieces.get(piece).ok_or("no such piece")?;
        Frame::new(p, start, end).ok_or("the edge's start and end are the same spot")?;
        let id = p.id;
        let g = self.guides.get_mut(guide).ok_or("no such guide")?;
        g.placements.push(GuidePlacement { piece: id, start, end, holes: Vec::new(), lines: Vec::new() });
        self.apply_guides();
        Ok(())
    }

    /// Take placement `k` of guide `guide` off its piece; its marks go too
    /// unless `keep_marks`.
    pub fn remove_guide_placement(&mut self, guide: usize, k: usize, keep_marks: bool) {
        let Some(pl) = self.guides.get_mut(guide).filter(|g| k < g.placements.len()).map(|g| g.placements.remove(k)) else { return };
        if !keep_marks {
            self.clear_placement(&pl);
        }
    }

    /// Delete guide `guide`; its marks stay on the pieces as plain marks
    /// unless not `keep_marks`.
    pub fn remove_guide(&mut self, guide: usize, keep_marks: bool) {
        if guide >= self.guides.len() {
            return;
        }
        let g = self.guides.remove(guide);
        if !keep_marks {
            for pl in &g.placements {
                self.clear_placement(pl);
            }
        }
    }

    /// Remove the marks placement `pl` put on its piece.
    fn clear_placement(&mut self, pl: &GuidePlacement) {
        let Some(pi) = pl.piece_index(self) else { return };
        let piece = &mut self.pieces[pi];
        for &h in &pl.holes {
            if let Some(i) = piece.drill_holes.iter().position(|&q| same(q, h)) {
                piece.drill_holes.remove(i);
            }
        }
        for &id in &pl.lines {
            if let Some(li) = self.pieces[pi].line_index(id) {
                self.remove_internal_line(pi, li);
            }
        }
    }

    /// Positions of the outline on piece `id` moved by `f` (points were
    /// added or removed): placements there follow.
    pub(crate) fn remap_guides(&mut self, id: u64, f: &impl Fn(OutlinePos) -> OutlinePos) {
        for pl in self.guides.iter_mut().flat_map(|g| &mut g.placements) {
            if pl.piece == id && id != 0 {
                pl.start = f(pl.start);
                pl.end = f(pl.end);
            }
        }
    }

    /// Keep guides and their marks in step after an edit (`before` is the
    /// pattern before it): a guide mark moved or deleted on one piece
    /// changes the guide, then every placement gets the guide's marks where
    /// its edge now is. Returns whether anything changed.
    pub fn sync_guides(&mut self, before: &Pattern) -> bool {
        if self.guides.is_empty() {
            return false;
        }
        let mut changed = false;
        for g in 0..self.guides.len() {
            // Placements whose piece or edge is gone are dropped.
            let pattern = &*self;
            let keep: Vec<bool> = pattern.guides[g]
                .placements
                .iter()
                .map(|pl| pl.piece_index(pattern).is_some_and(|pi| pl.frame(&pattern.pieces[pi]).is_some()))
                .collect();
            if keep.contains(&false) {
                let mut it = keep.iter();
                self.guides[g].placements.retain(|_| *it.next().unwrap());
                changed = true;
            }
            changed |= self.take_mark_edits(g, before);
        }
        changed | self.apply_guides()
    }

    /// If a mark of guide `g` was moved or deleted on one of its pieces
    /// since `before`, make the guide match. Returns whether it changed.
    fn take_mark_edits(&mut self, g: usize, before: &Pattern) -> bool {
        for k in 0..self.guides[g].placements.len() {
            let pl = &self.guides[g].placements[k];
            let Some(pi) = pl.piece_index(self) else { continue };
            let piece = &self.pieces[pi];
            let Some(frame) = pl.frame(piece) else { continue };
            let old = before.pieces.iter().find(|p| p.id == piece.id);
            let guide = &self.guides[g];
            let mut holes: Vec<Option<Vec2>> = guide.holes.iter().map(|&h| Some(h)).collect();
            let mut lines: Vec<Option<Vec<Vec2>>> = guide.lines.iter().cloned().map(Some).collect();
            let mut edited = false;
            // Where this placement's holes are now, moved ones included.
            let mut applied = pl.holes.clone();
            for (j, &at) in pl.holes.iter().enumerate().take(holes.len()) {
                if piece.drill_holes.iter().any(|&q| same(q, at)) {
                    continue;
                }
                // Gone from where it was put: moved (same index, same count) or deleted.
                let was = old.and_then(|o| o.drill_holes.iter().position(|&q| same(q, at)).map(|i| (i, o.drill_holes.len())));
                holes[j] = match was {
                    Some((i, n)) if n == piece.drill_holes.len() => {
                        applied[j] = piece.drill_holes[i];
                        Some(frame.to_guide(piece.drill_holes[i]))
                    }
                    _ => None,
                };
                edited = true;
            }
            for (j, &id) in pl.lines.iter().enumerate().take(lines.len()) {
                let Some(li) = piece.line_index(id) else {
                    lines[j] = None;
                    edited = true;
                    continue;
                };
                let now: Vec<Vec2> = piece.internals[li].points.iter().map(|p| p.pos).collect();
                let then: Option<Vec<Vec2>> = old.and_then(|o| o.line_index(id).map(|i| o.internals[i].points.iter().map(|p| p.pos).collect()));
                let moved = then.is_none_or(|t| t.len() != now.len() || t.iter().zip(&now).any(|(a, b)| !same(*a, *b)));
                let expected: Vec<Vec2> = guide.lines[j].iter().map(|&p| frame.to_piece(p)).collect();
                let off = expected.len() != now.len() || expected.iter().zip(&now).any(|(a, b)| !same(*a, *b));
                if moved && off {
                    lines[j] = Some(now.iter().map(|&p| frame.to_guide(p)).collect());
                    edited = true;
                }
            }
            if !edited {
                continue;
            }
            // Deleted marks leave every placement: forget them here, and
            // drop them from the other placements' pieces.
            let gone_holes: Vec<usize> = (0..holes.len()).filter(|&j| holes[j].is_none()).collect();
            let gone_lines: Vec<usize> = (0..lines.len()).filter(|&j| lines[j].is_none()).collect();
            let mut placements = std::mem::take(&mut self.guides[g].placements);
            placements[k].holes = applied;
            for (m, other) in placements.iter_mut().enumerate() {
                let gone = GuidePlacement {
                    holes: gone_holes.iter().filter_map(|&j| other.holes.get(j).copied()).collect(),
                    lines: gone_lines.iter().filter_map(|&j| other.lines.get(j).copied()).collect(),
                    ..other.clone()
                };
                if m != k {
                    self.clear_placement(&gone);
                }
                let mut j = 0;
                other.holes.retain(|_| (!gone_holes.contains(&j), j += 1).0);
                let mut j = 0;
                other.lines.retain(|_| (!gone_lines.contains(&j), j += 1).0);
            }
            let guide = &mut self.guides[g];
            guide.placements = placements;
            guide.holes = holes.into_iter().flatten().collect();
            guide.lines = lines.into_iter().flatten().collect();
            return true;
        }
        false
    }

    /// Put every guide's marks where its placements say. Returns whether
    /// anything moved.
    pub fn apply_guides(&mut self) -> bool {
        let mut changed = false;
        for g in 0..self.guides.len() {
            for k in 0..self.guides[g].placements.len() {
                changed |= self.apply_placement(g, k);
            }
        }
        changed
    }

    fn apply_placement(&mut self, g: usize, k: usize) -> bool {
        let pl = self.guides[g].placements[k].clone();
        let Some(pi) = pl.piece_index(self) else { return false };
        let Some(frame) = pl.frame(&self.pieces[pi]) else { return false };
        let (holes, lines) = self.guides[g].marks_on(&frame);
        let piece = &self.pieces[pi];
        let holes_ok = holes.len() == pl.holes.len()
            && holes.iter().zip(&pl.holes).all(|(a, b)| same(*a, *b))
            && pl.holes.iter().all(|&h| piece.drill_holes.iter().any(|&q| same(q, h)));
        let lines_ok = lines.len() == pl.lines.len()
            && lines.iter().zip(&pl.lines).all(|(want, &id)| {
                piece.line_index(id).is_some_and(|li| {
                    let pts = &piece.internals[li].points;
                    pts.len() == want.len() && pts.iter().zip(want).all(|(p, w)| same(p.pos, *w))
                })
            });
        if holes_ok && lines_ok {
            return false;
        }
        // Holes: move the ones put here before, add or drop the rest.
        let piece = &mut self.pieces[pi];
        for &h in &pl.holes {
            if let Some(i) = piece.drill_holes.iter().position(|&q| same(q, h)) {
                piece.drill_holes.remove(i);
            }
        }
        piece.drill_holes.extend(&holes);
        // Lines keep their ids (and anything sewn to them) where they can.
        let mut ids = Vec::with_capacity(lines.len());
        for (j, want) in lines.iter().enumerate() {
            let points: Vec<Point> = want.iter().map(|&p| Point::turn(p)).collect();
            match pl.lines.get(j).and_then(|&id| piece.line_index(id)) {
                Some(li) => {
                    let line = &mut piece.internals[li];
                    line.points = points;
                    line.anchors = [None, None];
                    ids.push(line.id);
                }
                None => {
                    let mut line = InternalLine::new(points);
                    line.kind = LineKind::Mark;
                    piece.internals.push(line);
                    piece.assign_line_ids();
                    ids.push(piece.internals.last().map_or(0, |l| l.id));
                }
            }
        }
        for &id in pl.lines.iter().skip(lines.len()) {
            if let Some(li) = self.pieces[pi].line_index(id) {
                self.remove_internal_line(pi, li);
            }
        }
        let pl = &mut self.guides[g].placements[k];
        pl.holes = holes;
        pl.lines = ids;
        true
    }

    /// Guides placed on piece `pi`: `(guide, placement)`.
    pub fn guides_on(&self, pi: usize) -> Vec<(usize, usize)> {
        let Some(id) = self.pieces.get(pi).map(|p| p.id).filter(|&id| id != 0) else { return Vec::new() };
        let mut out = Vec::new();
        for (g, guide) in self.guides.iter().enumerate() {
            for (k, pl) in guide.placements.iter().enumerate() {
                if pl.piece == id {
                    out.push((g, k));
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: Vec2, b: Vec2) -> bool {
        (a - b).length() < 1e-6
    }

    /// A 40 × 300 strap, its long left edge (segment 3) running down.
    fn strap(name: &str, x: f64) -> Piece {
        let mut p = Piece::new(name);
        for (px, py) in [(x, 0.0), (x + 40.0, 0.0), (x + 40.0, 300.0), (x, 300.0)] {
            p.points.push(Point::turn(Vec2::new(px, py)));
        }
        p.closed = true;
        p
    }

    fn mark(a: Vec2, b: Vec2) -> InternalLine {
        let mut l = InternalLine::new(vec![Point::turn(a), Point::turn(b)]);
        l.kind = LineKind::Mark;
        l
    }

    /// Left strap with two snap centers and a tie line along its top; the
    /// right strap is its mirror image, beside it.
    fn straps() -> Pattern {
        let mut left = strap("Strap left", 0.0);
        left.drill_holes = vec![Vec2::new(20.0, 280.0), Vec2::new(20.0, 250.0)];
        left.internals.push(mark(Vec2::new(0.0, 230.0), Vec2::new(40.0, 230.0)));
        let right = strap("Strap right", 100.0);
        let mut pat = Pattern { pieces: vec![left, right], ..Pattern::default() };
        pat.assign_piece_ids();
        pat
    }

    #[test]
    fn guide_copies_marks_onto_the_mirror_strap_and_follows_edits() {
        let mut pat = straps();
        // From the top of each strap's outer edge downwards: left's left edge
        // (segment 3 runs up, so from its end) and right's right edge.
        let g = pat.guide_from_edge("Snaps", 0, OutlinePos::new(3, 0.0), OutlinePos::new(3, 1.0), 45.0).unwrap();
        let guide = &pat.guides[g];
        assert_eq!((guide.holes.len(), guide.lines.len()), (2, 1));
        assert!(close(guide.holes[0], Vec2::new(20.0, 20.0)), "{:?}", guide.holes);

        pat.place_guide(g, 1, OutlinePos::new(1, 1.0), OutlinePos::new(1, 0.0)).unwrap();
        let right = &pat.pieces[1];
        // Mirrored: 20 in from the right edge at x = 140, 20 down from the top.
        assert!(right.drill_holes.iter().any(|&h| close(h, Vec2::new(120.0, 280.0))), "{:?}", right.drill_holes);
        assert!(right.drill_holes.iter().any(|&h| close(h, Vec2::new(120.0, 250.0))));
        assert_eq!(right.internals.len(), 1);
        assert!(close(right.internals[0].points[0].pos, Vec2::new(140.0, 230.0)));

        // Moving a snap on the left strap moves it on the right.
        let before = pat.clone();
        pat.pieces[0].drill_holes[1] = Vec2::new(25.0, 240.0);
        assert!(pat.sync_guides(&before));
        assert!(pat.pieces[1].drill_holes.iter().any(|&h| close(h, Vec2::new(115.0, 240.0))), "{:?}", pat.pieces[1].drill_holes);
        assert_eq!(pat.pieces[1].drill_holes.len(), 2);
        assert_eq!(pat.pieces[0].drill_holes.len(), 2);

        // Editing the guide moves both.
        let before = pat.clone();
        pat.guides[g].lines[0] = vec![Vec2::new(80.0, 0.0), Vec2::new(80.0, 40.0)];
        pat.sync_guides(&before);
        assert!(close(pat.pieces[0].internals[0].points[0].pos, Vec2::new(0.0, 220.0)));
        assert!(close(pat.pieces[1].internals[0].points[0].pos, Vec2::new(140.0, 220.0)));

        // Lengthening the right strap moves its marks with its top edge.
        let before = pat.clone();
        for i in [2, 3] {
            pat.pieces[1].points[i].pos.y += 50.0;
        }
        pat.sync_guides(&before);
        assert!(pat.pieces[1].drill_holes.iter().any(|&h| close(h, Vec2::new(115.0, 290.0))), "{:?}", pat.pieces[1].drill_holes);
        assert!(pat.pieces[0].drill_holes.iter().any(|&h| close(h, Vec2::new(25.0, 240.0))));

        // Deleting a snap on one strap deletes it from the guide and the other.
        let before = pat.clone();
        pat.pieces[1].drill_holes.retain(|&h| !close(h, Vec2::new(120.0, 330.0)));
        pat.sync_guides(&before);
        assert_eq!(pat.guides[g].holes.len(), 1);
        assert_eq!(pat.pieces[0].drill_holes.len(), 1);

        // Survives a save.
        let json = serde_json::to_string(&pat).unwrap();
        assert_eq!(serde_json::from_str::<Pattern>(&json).unwrap(), pat);
    }

    #[test]
    fn placements_follow_inserted_points_and_go_with_their_piece() {
        let mut pat = straps();
        let g = pat.guide_from_edge("Snaps", 0, OutlinePos::new(3, 0.0), OutlinePos::new(3, 1.0), 45.0).unwrap();
        pat.place_guide(g, 1, OutlinePos::new(1, 1.0), OutlinePos::new(1, 0.0)).unwrap();
        let before = pat.clone();
        pat.insert_point(1, 0, 0.5);
        pat.sync_guides(&before);
        let pl = &pat.guides[g].placements[1];
        assert_eq!((pl.start, pl.end), (OutlinePos::new(2, 1.0), OutlinePos::new(2, 0.0)));
        assert_eq!(pat.pieces[1].drill_holes.len(), 2, "nothing moved, nothing added");

        let before = pat.clone();
        pat.remove_piece(1);
        pat.sync_guides(&before);
        assert_eq!(pat.guides[g].placements.len(), 1);

        pat.remove_guide(g, true);
        assert_eq!(pat.pieces[0].drill_holes.len(), 2, "marks stay as plain marks");
    }
}
