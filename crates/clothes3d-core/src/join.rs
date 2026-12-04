//! Joining open outlines end to end: closing a line into a piece, or
//! merging two lines into one; likewise for a piece's internal lines.
//! Seams on the joined lines stay attached.

use crate::model::{InternalLine, Pattern, Piece, Point};
use crate::sewing::OutlinePos;

/// End points closer than this (mm) are merged into one point when joined.
const SAME_POINT: f64 = 1e-6;

impl Piece {
    /// Whether point `i` is the first or last point of an open outline.
    pub fn is_open_end(&self, i: usize) -> bool {
        !self.closed && !self.points.is_empty() && (i == 0 || i + 1 == self.points.len())
    }
}

impl InternalLine {
    /// Whether point `i` is the first or last point of an open line.
    pub fn is_open_end(&self, i: usize) -> bool {
        !self.closed && !self.points.is_empty() && (i == 0 || i + 1 == self.points.len())
    }
}

impl Pattern {
    /// Reverse the point order of open piece `piece`, keeping its shape,
    /// per-segment allowances and seams.
    pub fn reverse_open(&mut self, piece: usize) {
        let p = &mut self.pieces[piece];
        if p.closed || p.points.len() < 2 {
            return;
        }
        let n = p.points.len();
        // Each point holds the allowance of the segment starting at it, which
        // after reversal starts at the segment's other end.
        let allowances: Vec<_> = p.points.iter().map(|q| q.allowance).collect();
        p.points.reverse();
        for (j, q) in p.points.iter_mut().enumerate() {
            std::mem::swap(&mut q.handle_in, &mut q.handle_out);
            q.allowance = if j + 1 < n { allowances[n - 2 - j] } else { None };
        }
        for seam in &mut self.seams {
            for span in seam.spans_mut() {
                if span.on_outline_of(piece) {
                    span.forward = !span.forward;
                }
            }
        }
        self.remap_positions(piece, |pos| OutlinePos::new(n - 2 - pos.seg, 1.0 - pos.t));
    }

    /// Join end point `a` of an open piece to end point `b`, each given as
    /// `(piece, point)`. Both ends of one piece close it; ends of two pieces
    /// merge them into one open line, which keeps `a`'s piece name and
    /// settings. Ends at the same spot become a single point; otherwise a
    /// straight segment joins them. Symmetry links on the joined pieces are
    /// dropped. Returns the joined piece's index, or `None` (leaving the
    /// pattern unchanged) if the points aren't two different open ends or a
    /// closed piece would have fewer than 3 points.
    pub fn join_ends(&mut self, a: (usize, usize), b: (usize, usize)) -> Option<usize> {
        let end = |(pi, i): (usize, usize)| self.pieces.get(pi).is_some_and(|p| p.is_open_end(i));
        if a == b || !end(a) || !end(b) {
            return None;
        }
        if a.0 == b.0 {
            return self.close_open(a.0).then_some(a.0);
        }
        let (pa, pb) = (a.0, b.0);
        self.unlink(pa);
        self.unlink(pb);
        // Orient so `a` ends at the joint and `b` starts there.
        if a.1 == 0 {
            self.reverse_open(pa);
        }
        if b.1 != 0 {
            self.reverse_open(pb);
        }
        let tail = self.pieces[pb].points.clone();
        let head = &mut self.pieces[pa].points;
        let m = head.len();
        let merged = (head[m - 1].pos - tail[0].pos).length() < SAME_POINT;
        let offset = if merged {
            let last = &mut head[m - 1];
            last.handle_out = tail[0].handle_out;
            last.allowance = tail[0].allowance;
            head.extend_from_slice(&tail[1..]);
            m - 1
        } else {
            head.extend_from_slice(&tail);
            m
        };
        // `b`'s seam ends, lines and drill holes move over to `a`, its lines
        // renumbered after `a`'s.
        self.remap_positions(pb, |pos| OutlinePos::new(pos.seg + offset, pos.t));
        let first_id = self.pieces[pa].internals.iter().map(|l| l.id).max().unwrap_or(0);
        for line in &mut self.pieces[pb].internals {
            line.id = if line.id == 0 { 0 } else { line.id + first_id };
        }
        for seam in &mut self.seams {
            for span in seam.spans_mut() {
                if span.piece == pb {
                    span.piece = pa;
                    span.line = span.line.map(|id| id + first_id);
                }
            }
        }
        let lines = std::mem::take(&mut self.pieces[pb].internals);
        let holes = std::mem::take(&mut self.pieces[pb].drill_holes);
        let notches = std::mem::take(&mut self.pieces[pb].notches);
        let pins = std::mem::take(&mut self.pieces[pb].pins);
        self.pieces[pa].internals.extend(lines);
        self.pieces[pa].drill_holes.extend(holes);
        self.pieces[pa].notches.extend(notches);
        self.pieces[pa].pins.extend(pins);
        self.remove_piece(pb);
        Some(pa - usize::from(pb < pa))
    }

    /// Reverse the point order of open internal line `line` of `piece`,
    /// keeping its shape, anchors and seams.
    pub fn reverse_line(&mut self, piece: usize, line: usize) {
        let l = &mut self.pieces[piece].internals[line];
        if l.closed || l.points.len() < 2 {
            return;
        }
        let n = l.points.len();
        l.points.reverse();
        for q in &mut l.points {
            std::mem::swap(&mut q.handle_in, &mut q.handle_out);
        }
        l.anchors.reverse();
        let id = l.id;
        for seam in &mut self.seams {
            for span in seam.spans_mut() {
                if span.piece == piece && span.line == Some(id) && id != 0 {
                    span.forward = !span.forward;
                }
            }
        }
        self.remap_line_positions(piece, line, |pos| OutlinePos::new(n - 2 - pos.seg, 1.0 - pos.t));
    }

    /// Join end point `a` of an open internal line of `piece` to end point
    /// `b`, each given as `(line, point)`, like [`Pattern::join_ends`]: both
    /// ends of one line close it; ends of two lines merge them into one,
    /// which keeps `a`'s kind and id. Returns the joined line's index, or
    /// `None` (leaving the pattern unchanged) if the points aren't two
    /// different open ends or a closed line would have fewer than 3 points.
    pub fn join_line_ends(&mut self, piece: usize, a: (usize, usize), b: (usize, usize)) -> Option<usize> {
        let lines = &self.pieces.get(piece)?.internals;
        let end = |(li, i): (usize, usize)| lines.get(li).is_some_and(|l| l.is_open_end(i));
        if a == b || !end(a) || !end(b) {
            return None;
        }
        if a.0 == b.0 {
            return self.close_line(piece, a.0).then_some(a.0);
        }
        let (la, lb) = (a.0, b.0);
        // Orient so `a` ends at the joint and `b` starts there.
        if a.1 == 0 {
            self.reverse_line(piece, la);
        }
        if b.1 != 0 {
            self.reverse_line(piece, lb);
        }
        let lines = &mut self.pieces[piece].internals;
        let tail = lines[lb].clone();
        let head = &mut lines[la];
        let m = head.points.len();
        let merged = (head.points[m - 1].pos - tail.points[0].pos).length() < SAME_POINT;
        let offset = if merged {
            head.points[m - 1].handle_out = tail.points[0].handle_out;
            head.points.extend_from_slice(&tail.points[1..]);
            m - 1
        } else {
            head.points.extend_from_slice(&tail.points);
            m
        };
        head.anchors[1] = tail.anchors[1];
        // `b`'s seams move over to `a`.
        self.remap_line_positions(piece, lb, |pos| OutlinePos::new(pos.seg + offset, pos.t));
        let id_a = self.pieces[piece].internals[la].id;
        for seam in &mut self.seams {
            for span in seam.spans_mut() {
                if span.piece == piece && span.line == Some(tail.id) && tail.id != 0 {
                    span.line = Some(id_a);
                }
            }
        }
        self.pieces[piece].internals.remove(lb);
        self.validate_seams();
        Some(la - usize::from(lb < la))
    }

    /// Close open internal line `line` of `piece`, merging its end points if
    /// they're at the same spot. Returns `false`, leaving it unchanged,
    /// below 3 points.
    fn close_line(&mut self, piece: usize, line: usize) -> bool {
        let l = &mut self.pieces[piece].internals[line];
        let n = l.points.len();
        let merged = (l.points[0].pos - l.points[n - 1].pos).length() < SAME_POINT;
        if n < if merged { 4 } else { 3 } {
            return false;
        }
        if merged {
            let last: Point = l.points.pop().expect("n >= 4");
            l.points[0].handle_in = last.handle_in;
        }
        l.closed = true;
        l.anchors = [None, None];
        true
    }

    /// Close open piece `piece`, merging its end points if they're at the
    /// same spot. Returns `false`, leaving it unchanged, below 3 points.
    fn close_open(&mut self, piece: usize) -> bool {
        let pts = &self.pieces[piece].points;
        let n = pts.len();
        let merged = (pts[0].pos - pts[n - 1].pos).length() < SAME_POINT;
        if n < if merged { 4 } else { 3 } {
            return false;
        }
        self.unlink(piece);
        let p = &mut self.pieces[piece];
        if merged {
            // Segment n-2 now runs to the first point instead of the last:
            // same index, so seams on it stay put.
            let last: Point = p.points.pop().expect("n >= 4");
            p.points[0].handle_in = last.handle_in;
        }
        p.closed = true;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Vec2;
    use crate::sewing::{EdgeSpan, Seam};

    fn line(name: &str, pts: &[(f64, f64)]) -> Piece {
        let mut p = Piece::new(name);
        p.points = pts.iter().map(|&(x, y)| Point::turn(Vec2::new(x, y))).collect();
        p
    }

    fn positions(p: &Piece) -> Vec<(f64, f64)> {
        p.points.iter().map(|q| (q.pos.x, q.pos.y)).collect()
    }

    #[test]
    fn closes_a_line_at_its_first_point() {
        let mut pat =
            Pattern { pieces: vec![line("a", &[(0.0, 0.0), (10.0, 0.0), (10.0, 10.0)])], ..Pattern::default() };
        assert_eq!(pat.join_ends((0, 2), (0, 0)), Some(0));
        assert!(pat.pieces[0].closed);
        assert_eq!(pat.pieces[0].points.len(), 3);
    }

    #[test]
    fn closing_merges_coincident_ends() {
        let pts = [(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 0.0)];
        let mut pat = Pattern { pieces: vec![line("a", &pts)], ..Pattern::default() };
        assert_eq!(pat.join_ends((0, 0), (0, 3)), Some(0));
        assert!(pat.pieces[0].closed);
        assert_eq!(positions(&pat.pieces[0]), vec![(0.0, 0.0), (10.0, 0.0), (10.0, 10.0)]);
    }

    #[test]
    fn refuses_too_small_or_middle_points() {
        let mut pat =
            Pattern { pieces: vec![line("a", &[(0.0, 0.0), (10.0, 0.0), (20.0, 0.0)])], ..Pattern::default() };
        assert_eq!(pat.join_ends((0, 1), (0, 0)), None);
        let mut two = Pattern { pieces: vec![line("a", &[(0.0, 0.0), (10.0, 0.0)])], ..Pattern::default() };
        assert_eq!(two.join_ends((0, 1), (0, 0)), None);
    }

    #[test]
    fn merges_two_lines_in_every_orientation() {
        let a = [(0.0, 0.0), (10.0, 0.0)];
        let b = [(10.0, 0.0), (10.0, 10.0)];
        let want = vec![(0.0, 0.0), (10.0, 0.0), (10.0, 10.0)];
        for (ra, rb) in [(false, false), (true, false), (false, true), (true, true)] {
            let mut pa = line("a", &a);
            let mut pb = line("b", &b);
            if ra {
                pa.points.reverse();
            }
            if rb {
                pb.points.reverse();
            }
            let mut pat = Pattern { pieces: vec![pb, pa], ..Pattern::default() };
            let ea = if ra { 0 } else { 1 };
            let eb = if rb { 1 } else { 0 };
            assert_eq!(pat.join_ends((1, ea), (0, eb)), Some(0));
            assert_eq!(pat.pieces.len(), 1);
            assert_eq!(pat.pieces[0].name, "a");
            let got = positions(&pat.pieces[0]);
            let mut rev = want.clone();
            rev.reverse();
            assert!(got == want || got == rev, "{got:?}");
        }
    }

    #[test]
    fn gap_between_lines_becomes_a_segment() {
        let mut pat = Pattern {
            pieces: vec![line("a", &[(0.0, 0.0), (10.0, 0.0)]), line("b", &[(20.0, 0.0), (30.0, 0.0)])],
            ..Pattern::default()
        };
        assert_eq!(pat.join_ends((0, 1), (1, 0)), Some(0));
        assert_eq!(positions(&pat.pieces[0]), vec![(0.0, 0.0), (10.0, 0.0), (20.0, 0.0), (30.0, 0.0)]);
    }

    #[test]
    fn seams_follow_the_joined_lines() {
        let a = line("a", &[(0.0, 0.0), (10.0, 0.0), (20.0, 0.0)]);
        // `b` runs right to left, so it gets reversed before appending.
        let b = line("b", &[(40.0, 0.0), (30.0, 0.0), (20.0, 0.0)]);
        let c = line("c", &[(0.0, 50.0), (100.0, 50.0)]);
        let on_b = EdgeSpan { line: None, piece: 1, start: OutlinePos::new(0, 0.25), end: OutlinePos::new(0, 0.75), forward: true };
        let on_c = EdgeSpan { line: None, piece: 2, start: OutlinePos::new(0, 0.0), end: OutlinePos::new(0, 1.0), forward: true };
        let mut pat = Pattern { pieces: vec![a, b, c], seams: vec![Seam { a: on_b, b: on_c }], ..Pattern::default() };
        let before = on_b.polyline(&pat.pieces);
        assert_eq!(pat.join_ends((0, 2), (1, 2)), Some(0));
        let seam = pat.seams[0];
        assert_eq!(seam.a.piece, 0);
        assert_eq!(seam.b.piece, 1);
        let after = seam.a.polyline(&pat.pieces);
        assert!((after[0] - before[0]).length() < 1e-9);
        assert!((after[after.len() - 1] - before[before.len() - 1]).length() < 1e-9);
    }

    fn with_lines(lines: &[&[(f64, f64)]]) -> Pattern {
        let mut p = line("p", &[(-100.0, -100.0), (100.0, -100.0), (100.0, 100.0), (-100.0, 100.0)]);
        p.closed = true;
        p.internals = lines
            .iter()
            .enumerate()
            .map(|(i, pts)| {
                let mut l = InternalLine::new(pts.iter().map(|&(x, y)| Point::turn(Vec2::new(x, y))).collect());
                l.id = i as u32 + 1;
                l
            })
            .collect();
        Pattern { pieces: vec![p], ..Pattern::default() }
    }

    fn line_positions(l: &InternalLine) -> Vec<(f64, f64)> {
        l.points.iter().map(|q| (q.pos.x, q.pos.y)).collect()
    }

    #[test]
    fn merges_internal_lines_in_every_orientation() {
        let a = [(0.0, 0.0), (10.0, 0.0)];
        let b = [(10.0, 0.0), (10.0, 10.0)];
        let want = vec![(0.0, 0.0), (10.0, 0.0), (10.0, 10.0)];
        for (ra, rb) in [(false, false), (true, false), (false, true), (true, true)] {
            let (mut la, mut lb) = (a.to_vec(), b.to_vec());
            if ra {
                la.reverse();
            }
            if rb {
                lb.reverse();
            }
            let mut pat = with_lines(&[&lb, &la]);
            let ea = if ra { 0 } else { 1 };
            let eb = if rb { 1 } else { 0 };
            assert_eq!(pat.join_line_ends(0, (1, ea), (0, eb)), Some(0));
            let lines = &pat.pieces[0].internals;
            assert_eq!(lines.len(), 1);
            assert_eq!(lines[0].id, 2, "the line joined onto keeps its id");
            let got = line_positions(&lines[0]);
            let mut rev = want.clone();
            rev.reverse();
            assert!(got == want || got == rev, "{got:?}");
        }
    }

    #[test]
    fn closes_an_internal_line_and_refuses_middles() {
        let mut pat = with_lines(&[&[(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 0.0)]]);
        assert_eq!(pat.join_line_ends(0, (0, 1), (0, 0)), None);
        assert_eq!(pat.join_line_ends(0, (0, 3), (0, 0)), Some(0));
        let l = &pat.pieces[0].internals[0];
        assert!(l.closed);
        assert_eq!(l.points.len(), 3);
    }

    #[test]
    fn seams_follow_joined_internal_lines() {
        let mut pat = with_lines(&[&[(0.0, 0.0), (10.0, 0.0), (20.0, 0.0)], &[(40.0, 0.0), (30.0, 0.0), (20.0, 0.0)]]);
        let on_b = EdgeSpan { line: Some(2), piece: 0, start: OutlinePos::new(0, 0.25), end: OutlinePos::new(1, 0.5), forward: true };
        let on_outline = EdgeSpan { line: None, piece: 0, start: OutlinePos::new(0, 0.0), end: OutlinePos::new(0, 0.1), forward: true };
        pat.seams = vec![Seam { a: on_b, b: on_outline }];
        let before = on_b.polyline(&pat.pieces);
        assert_eq!(pat.join_line_ends(0, (0, 2), (1, 2)), Some(0));
        let seam = pat.seams[0];
        assert_eq!(seam.a.line, Some(1));
        let after = seam.a.polyline(&pat.pieces);
        assert!((after[0] - before[0]).length() < 1e-9);
        assert!((after[after.len() - 1] - before[before.len() - 1]).length() < 1e-9);
    }
}
