//! Notches: marks on a piece's outline where two pieces line up when they
//! are sewn.
//!
//! A notch is stored as an outline position ([`OutlinePos`]), like a seam's
//! ends, so it stays where it is on the outline as points are added,
//! removed or moved. A notch on a sewn stretch has a partner: the place on
//! the other side of the seam that is sewn to it. Seams sew their sides
//! proportionally (as the drape does), so the partner is the same fraction
//! of the way along the other side; on a seam without ease that is the same
//! distance from its start.

use crate::model::{Notch, Pattern, Piece, Polycurve, Vec2};
use crate::sewing::{EdgeSpan, OutlinePos, polyline_length};

/// Notches closer than this (mm) are the same notch.
pub const SAME_NOTCH: f64 = 0.5;
/// How deep a notch cuts into the cloth from the cut edge (mm): 1/4 inch,
/// shallower where the seam allowance is narrower.
pub const NOTCH_DEPTH: f64 = 6.0;

/// Where a notch is sewn to on the other side of a seam.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NotchPartner {
    pub seam: usize,
    pub piece: usize,
    pub at: OutlinePos,
}

impl EdgeSpan {
    /// How far (mm) along the span from its start outline position `pos`
    /// is, if it lies on the span. Only for spans along an outline.
    pub fn distance_to(&self, pieces: &[Piece], pos: OutlinePos) -> Option<f64> {
        if self.line.is_some() {
            return None;
        }
        let piece = pieces.get(self.piece)?;
        let n = piece.segment_count();
        if n == 0 || pos.seg >= n {
            return None;
        }
        let (s, e, p) = (self.start.param(), self.end.param(), pos.param());
        const EPS: f64 = 1e-9;
        let inside = match (piece.closed, self.forward) {
            (true, true) => (p - s).rem_euclid(n as f64) <= (e - s).rem_euclid(n as f64) + EPS,
            (true, false) => (s - p).rem_euclid(n as f64) <= (s - e).rem_euclid(n as f64) + EPS,
            (false, true) => p >= s - EPS && p <= e + EPS,
            (false, false) => p <= s + EPS && p >= e - EPS,
        };
        if !inside {
            return None;
        }
        let walk = if self.forward { piece.walk(self.start, pos) } else { piece.walk(pos, self.start) };
        Some(polyline_length(&walk))
    }

    /// The outline position `dist` mm along the span from its start.
    pub fn pos_at(&self, pieces: &[Piece], dist: f64) -> Option<OutlinePos> {
        let piece = pieces.get(self.piece).filter(|_| self.line.is_none())?;
        let len = self.length(pieces);
        if dist >= len {
            return Some(self.end);
        }
        piece.pos_at_distance(self.start, dist.max(0.0), self.forward)
    }
}

impl Piece {
    /// How far notch `i` is (mm) along its segment from the segment's start.
    pub fn notch_distance(&self, i: usize) -> f64 {
        let at = self.notches[i].at;
        polyline_length(&self.walk(OutlinePos::new(at.seg, 0.0), at))
    }

    /// The position `dist` mm along segment `seg` from its start, kept on
    /// the segment.
    pub fn pos_on_segment(&self, seg: usize, dist: f64) -> OutlinePos {
        let len = self.segment_length(seg);
        if dist >= len {
            return OutlinePos::new(seg, 1.0);
        }
        self.pos_at_distance(OutlinePos::new(seg, 0.0), dist.max(0.0), true).unwrap_or(OutlinePos::new(seg, 1.0))
    }

    /// The unit normal pointing out of the piece at outline position `at`.
    pub fn outward_normal(&self, at: OutlinePos) -> Vec2 {
        const D: f64 = 1e-3;
        let (t0, t1) = ((at.t - D).max(0.0), (at.t + D).min(1.0));
        let t = self.eval_segment(at.seg, t1) - self.eval_segment(at.seg, t0);
        let len = t.length();
        if len < 1e-12 {
            return Vec2::new(0.0, 1.0);
        }
        // Outward is to the right of travel on a counter-clockwise outline (Y up).
        let side = if self.closed && self.area() < 0.0 { -1.0 } else { 1.0 };
        Vec2::new(t.y, -t.x) * (side / len)
    }

    /// The notch cut at outline position `at`: from the cut edge (the seam
    /// allowance out from the outline) into the piece, [`NOTCH_DEPTH`] deep
    /// or as deep as the allowance where that is narrower.
    pub fn notch_cut(&self, at: OutlinePos) -> (Vec2, Vec2) {
        let p = self.eval_pos(at);
        let n = self.outward_normal(at);
        let allowance = if self.closed { self.segment_allowance(at.seg) } else { 0.0 };
        let depth = if allowance > 0.0 { NOTCH_DEPTH.min(allowance) } else { NOTCH_DEPTH };
        (p + n * allowance, p + n * (allowance - depth))
    }

    /// The notch near `pos` on this piece (within [`SAME_NOTCH`]), other
    /// than `except`.
    pub fn notch_near(&self, pos: Vec2, except: Option<usize>) -> Option<usize> {
        (0..self.notches.len()).find(|&i| Some(i) != except && (self.eval_pos(self.notches[i].at) - pos).length() < SAME_NOTCH)
    }

    /// Drop notches on segments the outline no longer has.
    pub(crate) fn validate_notches(&mut self) {
        let n = self.segment_count();
        self.notches.retain(|x| x.at.seg < n);
    }
}

impl Pattern {
    /// Where notch `i` of `piece` is sewn to, across each seam along it.
    pub fn notch_partners(&self, piece: usize, i: usize) -> Vec<NotchPartner> {
        let Some(at) = self.pieces.get(piece).and_then(|p| p.notches.get(i)).map(|n| n.at) else { return Vec::new() };
        self.sewn_to(piece, at)
    }

    /// Where outline position `at` of `piece` is sewn to, across each seam
    /// along it, at the same fraction of the way along the other side.
    pub fn sewn_to(&self, piece: usize, at: OutlinePos) -> Vec<NotchPartner> {
        let pieces = &self.pieces;
        let mut out = Vec::new();
        for (seam, s) in self.seams.iter().enumerate() {
            let spans = s.spans();
            for side in 0..2 {
                let (mine, theirs) = (spans[side], spans[1 - side]);
                if mine.piece != piece || theirs.line.is_some() {
                    continue;
                }
                let Some(d) = mine.distance_to(pieces, at) else { continue };
                let (lm, lt) = (mine.length(pieces), theirs.length(pieces));
                let f = if lm > 1e-9 { d / lm } else { 0.0 };
                if let Some(pos) = theirs.pos_at(pieces, f * lt) {
                    out.push(NotchPartner { seam, piece: theirs.piece, at: pos });
                }
            }
        }
        out
    }

    /// Add a notch at `at` on `piece`'s outline, and a matching one
    /// wherever that place is sewn to. A notch already at either place is
    /// kept rather than doubled. Returns `(piece, notch)` of the notch at
    /// `at` first, then of each partner added.
    pub fn add_notch(&mut self, piece: usize, at: OutlinePos) -> Vec<(usize, usize)> {
        let pos = self.pieces[piece].eval_pos(at);
        let own = match self.pieces[piece].notch_near(pos, None) {
            Some(k) => k,
            None => {
                self.pieces[piece].notches.push(Notch { at });
                self.pieces[piece].notches.len() - 1
            }
        };
        let mut out = vec![(piece, own)];
        out.extend(self.match_notch(piece, own));
        out
    }

    /// Add the notches missing where notch `i` of `piece` is sewn to.
    /// Returns `(piece, notch)` of each added.
    pub fn match_notch(&mut self, piece: usize, i: usize) -> Vec<(usize, usize)> {
        let mut out = Vec::new();
        for partner in self.notch_partners(piece, i) {
            let other = &mut self.pieces[partner.piece];
            if other.notch_near(other.eval_pos(partner.at), None).is_none() {
                other.notches.push(Notch { at: partner.at });
                out.push((partner.piece, other.notches.len() - 1));
            }
        }
        out
    }

    /// Notches with no notch where they are sewn to: `(piece, notch,
    /// partner)` for each missing match.
    pub fn unmatched_notches(&self) -> Vec<(usize, usize, NotchPartner)> {
        let mut out = Vec::new();
        for (pi, piece) in self.pieces.iter().enumerate() {
            for i in 0..piece.notches.len() {
                for partner in self.notch_partners(pi, i) {
                    let other = &self.pieces[partner.piece];
                    if other.notch_near(other.eval_pos(partner.at), None).is_none() {
                        out.push((pi, i, partner));
                    }
                }
            }
        }
        out
    }

    /// Remove notch `i` of `piece`.
    pub fn remove_notch(&mut self, piece: usize, i: usize) {
        self.pieces[piece].notches.remove(i);
    }

    /// The notches matched to notch `i` of `piece`: `(seam, piece, notch)`
    /// for each notch where it is sewn to.
    pub fn matched_notches(&self, piece: usize, i: usize) -> Vec<(usize, usize, usize)> {
        self.notch_partners(piece, i)
            .into_iter()
            .filter_map(|m| {
                let other = &self.pieces[m.piece];
                other.notch_near(other.eval_pos(m.at), (m.piece == piece).then_some(i)).map(|k| (m.seam, m.piece, k))
            })
            .collect()
    }

    /// Move notch `i` of `piece` to `at`, taking the notches matched to it
    /// along so they stay matched.
    pub fn move_notch(&mut self, piece: usize, i: usize, at: OutlinePos) {
        let matched = self.matched_notches(piece, i);
        self.pieces[piece].notches[i].at = at;
        let now = self.sewn_to(piece, at);
        for (seam, pp, k) in matched {
            if let Some(m) = now.iter().find(|m| m.seam == seam && m.piece == pp) {
                self.pieces[pp].notches[k].at = m.at;
            }
        }
    }

    /// Remove notch `i` of `piece` and the notches matched to it. Returns
    /// the pieces matches were removed from.
    pub fn remove_notch_and_matches(&mut self, piece: usize, i: usize) -> Vec<usize> {
        let mut gone: Vec<(usize, usize)> = self.matched_notches(piece, i).into_iter().map(|(_, pp, k)| (pp, k)).collect();
        let others: Vec<usize> = gone.iter().map(|g| g.0).collect();
        gone.push((piece, i));
        gone.sort_unstable();
        gone.dedup();
        for (pp, k) in gone.into_iter().rev() {
            self.pieces[pp].notches.remove(k);
        }
        others
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Point;
    use crate::sewing::Seam;

    fn rect(name: &str, x: f64, w: f64, h: f64) -> Piece {
        let mut p = Piece::new(name);
        for (px, py) in [(x, 0.0), (x + w, 0.0), (x + w, h), (x, h)] {
            p.points.push(Point::turn(Vec2::new(px, py)));
        }
        p.closed = true;
        p
    }

    /// Two rectangles, the right side of A (segment 1, up) sewn to the left
    /// side of B (segment 3, down), each `ha` and `hb` tall.
    fn sewn(ha: f64, hb: f64) -> Pattern {
        let span = |piece, seg| EdgeSpan { piece, line: None, start: OutlinePos::new(seg, 0.0), end: OutlinePos::new(seg, 1.0), forward: true };
        // B's left side runs down (3: top-left to bottom-left); reversed, it runs up like A's.
        let b = EdgeSpan { start: OutlinePos::new(3, 1.0), end: OutlinePos::new(3, 0.0), forward: false, ..span(1, 3) };
        Pattern { pieces: vec![rect("A", 0.0, 100.0, ha), rect("B", 200.0, 100.0, hb)], seams: vec![Seam { a: span(0, 1), b }], ..Pattern::default() }
    }

    #[test]
    fn a_notch_on_a_seam_gets_its_match_on_the_other_side() {
        let mut pat = sewn(200.0, 200.0);
        let added = pat.add_notch(0, OutlinePos::new(1, 0.25));
        assert_eq!(added, [(0, 0), (1, 0)]);
        // 50 mm up A's right side is 50 mm up B's left side.
        let b = &pat.pieces[1];
        assert!((b.eval_pos(b.notches[0].at) - Vec2::new(200.0, 50.0)).length() < 1e-6);
        assert!(pat.unmatched_notches().is_empty());
        // Adding it again from either side doubles nothing.
        assert_eq!(pat.add_notch(1, b.notches[0].at), [(1, 0)]);
        assert_eq!((pat.pieces[0].notches.len(), pat.pieces[1].notches.len()), (1, 1));
    }

    #[test]
    fn an_eased_seam_places_the_match_proportionally() {
        // A's side is 200 long, B's 100: halfway up one is halfway up the other.
        let mut pat = sewn(200.0, 100.0);
        pat.add_notch(0, OutlinePos::new(1, 0.5));
        let b = &pat.pieces[1];
        assert!((b.eval_pos(b.notches[0].at) - Vec2::new(200.0, 50.0)).length() < 1e-6);
    }

    #[test]
    fn notches_off_a_seam_have_no_partner_and_a_missing_match_is_found() {
        let mut pat = sewn(200.0, 200.0);
        assert_eq!(pat.add_notch(0, OutlinePos::new(0, 0.5)), [(0, 0)]);
        pat.pieces[0].notches.push(Notch { at: OutlinePos::new(1, 0.5) });
        let missing = pat.unmatched_notches();
        assert_eq!(missing.len(), 1);
        assert_eq!((missing[0].0, missing[0].1, missing[0].2.piece), (0, 1, 1));
        assert_eq!(pat.match_notch(0, 1), [(1, 0)]);
        assert!(pat.unmatched_notches().is_empty());
    }

    #[test]
    fn moving_a_notch_takes_its_match_along_and_removing_takes_both() {
        let mut pat = sewn(200.0, 200.0);
        pat.add_notch(0, OutlinePos::new(1, 0.25));
        pat.move_notch(0, 0, OutlinePos::new(1, 0.5));
        let b = &pat.pieces[1];
        assert!((b.eval_pos(b.notches[0].at) - Vec2::new(200.0, 100.0)).length() < 1e-6);
        assert!(pat.unmatched_notches().is_empty());
        assert_eq!(pat.remove_notch_and_matches(0, 0), [1]);
        assert!(pat.pieces.iter().all(|p| p.notches.is_empty()));
    }

    #[test]
    fn notches_stay_put_as_points_are_added_and_removed() {
        let mut pat = sewn(200.0, 200.0);
        pat.add_notch(0, OutlinePos::new(1, 0.75)); // (100, 150)
        let at = |pat: &Pattern| pat.pieces[0].eval_pos(pat.pieces[0].notches[0].at);
        pat.insert_point(0, 1, 0.5);
        assert!((at(&pat) - Vec2::new(100.0, 150.0)).length() < 1e-6);
        pat.insert_point(0, 0, 0.5);
        assert!((at(&pat) - Vec2::new(100.0, 150.0)).length() < 1e-6);
        pat.remove_points(&[(0, 1)]);
        assert!((at(&pat) - Vec2::new(100.0, 150.0)).length() < 1e-6);
    }

    #[test]
    fn distance_along_a_segment_round_trips() {
        let mut p = rect("A", 0.0, 100.0, 200.0);
        p.notches.push(Notch { at: p.pos_on_segment(1, 30.0) });
        assert!((p.notch_distance(0) - 30.0).abs() < 1e-9);
        assert_eq!(p.pos_on_segment(1, 500.0), OutlinePos::new(1, 1.0));
    }

    #[test]
    fn a_notch_cuts_in_from_the_cut_edge() {
        let mut p = rect("A", 0.0, 100.0, 200.0);
        p.seam_allowance = 10.0;
        // The bottom edge, halfway: out is -Y.
        let (from, to) = p.notch_cut(OutlinePos::new(0, 0.5));
        assert!((from - Vec2::new(50.0, -10.0)).length() < 1e-6);
        assert!((to - Vec2::new(50.0, -4.0)).length() < 1e-6);
        p.seam_allowance = 0.0;
        let (from, to) = p.notch_cut(OutlinePos::new(0, 0.5));
        assert!((from - Vec2::new(50.0, 0.0)).length() < 1e-6);
        assert!((to - Vec2::new(50.0, 6.0)).length() < 1e-6);
    }

    #[test]
    fn turning_a_piece_turns_its_grain() {
        let mut p = rect("A", 0.0, 100.0, 200.0);
        assert_eq!(p.grain, None);
        assert!(p.grain_line().angle().abs() < 1e-9);
        p.translate(Vec2::new(5.0, 0.0));
        assert_eq!(p.grain, None, "moving alone keeps the default");
        p.rotate(30.0);
        assert!((p.grain_line().angle() - 30.0).abs() < 1e-9);
        assert!((p.grain_line().at_angle(-45.0).angle() + 45.0).abs() < 1e-9);
    }
}
