//! Keeping internal lines and drill holes in step with the rest of the
//! pattern: mirrored across symmetry links, and attached to the outline.
//!
//! Line ends placed on the outline are anchored there as an
//! [`OutlinePos`], remapped like seam ends when outline points are added or
//! removed, so a line follows when its outline is edited.
//!
//! Lines on linked pieces are matched by shape rather than stored as pairs:
//! a line's partner is the line that is its mirror image. When a line
//! changes, the partner of its old shape takes the mirror of its new one; a
//! line with no partner gets one, and removing a line removes its partner.
//! A line that is its own mirror image (across a piece's own mirror line)
//! has none. Applying the same edit twice changes nothing more.

use crate::model::{InternalLine, Isometry, Notch, Pattern, Piece, Point, Polycurve, Vec2};
use crate::notch::SAME_NOTCH;
use crate::sewing::OutlinePos;

/// Positions closer than this (mm) count as equal.
const SAME: f64 = 1e-6;
/// A line end this close (mm) to the outline is anchored to it.
const ON_OUTLINE: f64 = 1e-4;

fn same_points(a: &[Point], b: impl Iterator<Item = Vec2> + Clone) -> bool {
    a.len() == b.clone().count() && a.iter().zip(b).all(|(p, q)| (p.pos - q).length() < SAME)
}

impl InternalLine {
    /// Whether the two lines have the same kind and points, in either
    /// direction; for closed lines, starting anywhere.
    pub fn same_shape(&self, other: &Self) -> bool {
        if self.kind != other.kind || self.closed != other.closed || self.points.len() != other.points.len() {
            return false;
        }
        let n = self.points.len();
        let theirs = |start: usize, rev: bool| {
            (0..n).map(move |i| {
                let j = if rev { (start + n - i) % n } else { (start + i) % n };
                other.points[j].pos
            })
        };
        let starts = if self.closed { 0..n } else { 0..1 };
        starts.clone().any(|s| same_points(&self.points, theirs(s, false)))
            || if self.closed {
                starts.into_iter().any(|s| same_points(&self.points, theirs(s, true)))
            } else {
                same_points(&self.points, theirs(n - 1, true))
            }
    }

    /// The line moved by `map`, unanchored.
    pub fn mapped(&self, map: &Isometry) -> Self {
        let mut line = Self { anchors: [None, None], ..self.clone() };
        line.transform_points(map);
        line
    }

    /// Indices of the points that can be anchored: the ends of an open line.
    fn ends(&self) -> [usize; 2] {
        [0, self.points.len().saturating_sub(1)]
    }
}

impl Piece {
    /// The outline position at `p`, if `p` is on the outline.
    pub fn outline_pos_at(&self, p: Vec2) -> Option<OutlinePos> {
        let (seg, t, _, d) = self.closest_on_outline(p)?;
        (d < ON_OUTLINE).then_some(OutlinePos::new(seg, t))
    }
}

/// Bring `target`'s items in line with the edits from `old` to `now` on the
/// source side, where `mirror` maps a source item to its image on the target
/// and `same` compares items. `self_side` is true when source and target are
/// the same list (the halves of one piece). An image replacing an item first
/// takes what it should keep of it with `keep`. Returns whether `target`
/// changed.
fn spread<T: Clone>(
    old: &[T],
    now: &[T],
    target: &mut Vec<T>,
    self_side: bool,
    mirror: impl Fn(&T) -> T,
    same: impl Fn(&T, &T) -> bool,
    keep: impl Fn(&T, &mut T),
) -> bool {
    let mut changed = false;
    // Edited in place where the count is unchanged; otherwise added or removed.
    let edits: Vec<(Option<&T>, Option<&T>)> = if old.len() == now.len() {
        old.iter().zip(now).filter(|(o, n)| !same(o, n)).map(|(o, n)| (Some(o), Some(n))).collect()
    } else {
        let removed = old.iter().filter(|o| !now.iter().any(|n| same(o, n))).map(|o| (Some(o), None));
        let added = now.iter().filter(|n| !old.iter().any(|o| same(o, n))).map(|n| (None, Some(n)));
        removed.chain(added).collect()
    };
    for (o, n) in edits {
        // The old item's partner, unless it was its own mirror image.
        let partner = o.and_then(|o| {
            let image = mirror(o);
            (!(self_side && same(&image, o))).then(|| target.iter().position(|t| same(t, &image))).flatten()
        });
        match n {
            Some(n) => {
                let mut image = mirror(n);
                if target.iter().any(|t| same(t, &image)) {
                    continue;
                }
                if self_side && same(&image, n) {
                    // Now its own mirror image: the old partner goes.
                    if let Some(k) = partner {
                        target.remove(k);
                        changed = true;
                    }
                    continue;
                }
                match partner {
                    Some(k) => {
                        keep(&target[k], &mut image);
                        target[k] = image;
                    }
                    None => target.push(image),
                }
                changed = true;
            }
            None => {
                if let Some(k) = partner {
                    target.remove(k);
                    changed = true;
                }
            }
        }
    }
    changed
}

/// Where each of `piece`'s notches is.
fn notch_points(piece: &Piece) -> Vec<Vec2> {
    piece.notches.iter().map(|n| piece.eval_pos(n.at)).collect()
}

impl Pattern {
    /// Repeat on linked pieces and halves the internal line, drill hole,
    /// notch and grain line
    /// edits made since `before`. Returns whether anything changed.
    pub(crate) fn mirror_internals(&mut self, before: &Pattern) -> bool {
        let mut changed = false;
        for k in 0..self.symmetries.len() {
            let s = &self.symmetries[k];
            let mut sides = vec![(s.a, s.b, s.map)];
            if !s.is_halves() {
                sides.push((s.b, s.a, s.map.inverse()));
            }
            for (from, to, map) in sides {
                let (Some(old), Some(_)) = (before.pieces.get(from), self.pieces.get(to)) else { continue };
                let now = &self.pieces[from];
                // Notches as where they are, so they compare across pieces.
                let (old_notches, now_notches) = (notch_points(old), notch_points(now));
                let grain_moved = old.grain != now.grain && from != to;
                if old.internals.len() == now.internals.len()
                    && old.drill_holes == now.drill_holes
                    && old_notches == now_notches
                    && !grain_moved
                    && old.internals.iter().zip(&now.internals).all(|(a, b)| a.same_shape(b))
                {
                    continue;
                }
                let (now_lines, now_holes, now_grain) = (now.internals.clone(), now.drill_holes.clone(), now.grain);
                let target = &mut self.pieces[to];
                let halves = from == to;
                if grain_moved && target.grain != now_grain.map(|g| g.mapped(&map)) {
                    target.grain = now_grain.map(|g| g.mapped(&map));
                    changed = true;
                }
                let mut target_notches = notch_points(target);
                if spread(&old_notches, &now_notches, &mut target_notches, halves, |&p| map.apply(p), |a, b| (*a - *b).length() < SAME_NOTCH, |_, _| {}) {
                    target.notches = target_notches
                        .into_iter()
                        .filter_map(|p| target.closest_on_outline(p).map(|(seg, t, ..)| Notch { at: OutlinePos::new(seg, t) }))
                        .collect();
                    changed = true;
                }
                // A replaced line keeps its id, so seams sewn to it stay; new
                // ones get theirs from `assign_piece_ids`.
                changed |= spread(
                    &old.internals,
                    &now_lines,
                    &mut target.internals,
                    halves,
                    |l| l.mapped(&map),
                    |a, b| a.same_shape(b),
                    |old, new| new.id = old.id,
                );
                changed |= spread(
                    &old.drill_holes,
                    &now_holes,
                    &mut target.drill_holes,
                    halves,
                    |&p| map.apply(p),
                    |a, b| (*a - *b).length() < SAME,
                    |_, _| {},
                );
            }
        }
        if changed {
            for p in &mut self.pieces {
                p.assign_line_ids();
            }
            self.validate_seams();
        }
        changed
    }

    /// Keep internal line ends attached to the outline: an end moved since
    /// `before` (or on a new line), or not yet anchored, is anchored where it
    /// now is if that's on the outline; an anchored end that didn't move
    /// follows its anchor.
    /// Returns whether any line moved.
    pub fn follow_anchors(&mut self, before: &Pattern) -> bool {
        let mut changed = false;
        for (pi, piece) in self.pieces.iter_mut().enumerate() {
            let old_piece = before.pieces.get(pi).filter(|p| p.id == piece.id);
            for li in 0..piece.internals.len() {
                let old = old_piece.and_then(|p| p.internals.get(li));
                let line = &piece.internals[li];
                if line.closed || line.points.len() < 2 {
                    if line.anchors != [None, None] {
                        piece.internals[li].anchors = [None, None];
                    }
                    continue;
                }
                for (side, i) in line.ends().into_iter().enumerate() {
                    let pos = piece.internals[li].points[i].pos;
                    let moved = old.is_none_or(|o| {
                        o.points.len() != piece.internals[li].points.len() || (o.points[i].pos - pos).length() > SAME
                    });
                    let anchor = piece.internals[li].anchors[side];
                    // Unanchored ends are checked every time, so lines from
                    // older files attach too.
                    if moved || anchor.is_none_or(|a| a.seg >= piece.segment_count()) {
                        let next = piece.outline_pos_at(pos);
                        piece.internals[li].anchors[side] = next;
                    } else if let Some(a) = anchor {
                        let at = piece.eval_pos(a);
                        if (at - pos).length() > SAME {
                            piece.internals[li].points[i].pos = at;
                            changed = true;
                        }
                    }
                }
            }
        }
        changed
    }

    /// Change the anchors of `piece`'s lines with `f`, like seam ends.
    pub(crate) fn remap_anchors(&mut self, piece: usize, f: impl Fn(OutlinePos) -> OutlinePos) {
        for line in &mut self.pieces[piece].internals {
            for a in line.anchors.iter_mut().flatten() {
                *a = f(*a);
            }
        }
        for n in &mut self.pieces[piece].notches {
            n.at = f(n.at);
        }
        for pin in &mut self.pieces[piece].pins {
            *pin = f(*pin);
        }
    }

    /// Add the mirror images (across `fa`–`fb`) of `piece`'s internal lines,
    /// drill holes, notches and pins, except those that are their own.
    pub(crate) fn mirror_internals_across(&mut self, piece: usize, fa: Vec2, fb: Vec2) {
        let map = Isometry::mirror(fa, fb);
        let p = &mut self.pieces[piece];
        let lines: Vec<InternalLine> = p.internals.iter().map(|l| l.mapped(&map)).collect();
        for (line, image) in p.internals.clone().iter().zip(lines) {
            if !line.same_shape(&image) {
                p.internals.push(image);
            }
        }
        let holes: Vec<Vec2> = p.drill_holes.iter().map(|&h| map.apply(h)).collect();
        for (h, image) in p.drill_holes.clone().into_iter().zip(holes) {
            if (h - image).length() >= SAME {
                p.drill_holes.push(image);
            }
        }
        let notches: Vec<Vec2> = p.notches.iter().map(|n| map.apply(p.eval_pos(n.at))).collect();
        for image in notches {
            if p.notch_near(image, None).is_none()
                && let Some((seg, t, ..)) = p.closest_on_outline(image)
            {
                p.notches.push(Notch { at: OutlinePos::new(seg, t) });
            }
        }
        let pins: Vec<Vec2> = p.pins.iter().map(|&pin| map.apply(p.eval_pos(pin))).collect();
        for image in pins {
            if !p.pins.iter().any(|&pin| (p.eval_pos(pin) - image).length() < SAME)
                && let Some((seg, t, ..)) = p.closest_on_outline(image)
            {
                p.pins.push(OutlinePos::new(seg, t));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::LineKind;

    fn line(pts: &[(f64, f64)]) -> InternalLine {
        InternalLine::new(pts.iter().map(|&(x, y)| Point::turn(Vec2::new(x, y))).collect())
    }

    fn rect(x: f64, w: f64) -> Piece {
        let mut p = Piece::new("r");
        p.points = [(x, 0.0), (x + w, 0.0), (x + w, 100.0), (x, 100.0)]
            .map(|(x, y)| Point::turn(Vec2::new(x, y)))
            .to_vec();
        p.closed = true;
        p
    }

    #[test]
    fn same_shape_ignores_direction_and_start() {
        let a = line(&[(0.0, 0.0), (10.0, 0.0), (10.0, 10.0)]);
        let b = line(&[(10.0, 10.0), (10.0, 0.0), (0.0, 0.0)]);
        assert!(a.same_shape(&b));
        let mut c = a.clone();
        c.kind = LineKind::Stitch;
        assert!(!a.same_shape(&c));
        let (mut sq, mut sq2) = (line(&[(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)]), line(&[(1.0, 1.0), (1.0, 0.0), (0.0, 0.0), (0.0, 1.0)]));
        sq.closed = true;
        sq2.closed = true;
        assert!(sq.same_shape(&sq2));
    }

    /// A 200-wide rectangle linked as halves across x = 100.
    fn halves() -> Pattern {
        let mut pat = Pattern { pieces: vec![rect(0.0, 100.0)], ..Pattern::default() };
        pat.unfold_symmetric(0, &[1]).unwrap();
        pat
    }

    #[test]
    fn lines_and_holes_mirror_across_halves() {
        let mut pat = halves();
        let before = pat.clone();
        pat.pieces[0].internals.push(line(&[(20.0, 0.0), (40.0, 60.0)]));
        pat.pieces[0].drill_holes.push(Vec2::new(40.0, 55.0));
        // A centre line is its own mirror image.
        pat.pieces[0].internals.push(line(&[(100.0, 0.0), (100.0, 100.0)]));
        assert!(pat.mirror_internals(&before));
        let p = &pat.pieces[0];
        assert_eq!(p.internals.len(), 3);
        assert!(p.internals[2].same_shape(&line(&[(180.0, 0.0), (160.0, 60.0)])));
        assert_eq!(p.drill_holes.len(), 2);
        assert!((p.drill_holes[1] - Vec2::new(160.0, 55.0)).length() < 1e-9);
        // Idempotent.
        assert!(!pat.mirror_internals(&before));

        // Moving a point moves the partner; deleting removes it.
        let before = pat.clone();
        pat.pieces[0].internals[0].points[1].pos = Vec2::new(50.0, 70.0);
        assert!(pat.mirror_internals(&before));
        assert!(pat.pieces[0].internals[2].same_shape(&line(&[(180.0, 0.0), (150.0, 70.0)])));
        let before = pat.clone();
        pat.pieces[0].internals.remove(0);
        pat.pieces[0].drill_holes.remove(0);
        assert!(pat.mirror_internals(&before));
        assert_eq!(pat.pieces[0].internals.len(), 1);
        assert!(pat.pieces[0].drill_holes.is_empty());
    }

    #[test]
    fn mirrored_lines_keep_seams_sewn_to_them() {
        use crate::sewing::{EdgeSpan, OutlinePos, Seam};
        let mut pat = halves();
        pat.pieces.push(rect(400.0, 100.0));
        let before = pat.clone();
        pat.pieces[0].internals.push(line(&[(20.0, 10.0), (40.0, 60.0)]));
        pat.mirror_internals(&before);
        pat.assign_piece_ids();
        let partner = pat.pieces[0].internals[1].id;
        let span = |piece, line| EdgeSpan { piece, line, start: OutlinePos::new(0, 0.0), end: OutlinePos::new(0, 1.0), forward: true };
        pat.seams.push(Seam { a: span(0, Some(partner)), b: span(1, None) });
        // Moving the line moves its partner, which keeps its id and seam.
        let before = pat.clone();
        pat.pieces[0].internals[0].points[1].pos = Vec2::new(50.0, 70.0);
        assert!(pat.mirror_internals(&before));
        assert_eq!(pat.pieces[0].internals[1].id, partner);
        assert_eq!(pat.seams.len(), 1);
        // Deleting it deletes the partner and the seam.
        let before = pat.clone();
        pat.pieces[0].internals.remove(0);
        assert!(pat.mirror_internals(&before));
        assert!(pat.pieces[0].internals.is_empty() && pat.seams.is_empty());
    }

    #[test]
    fn lines_follow_onto_mirrored_copies_both_ways() {
        let mut pat = Pattern { pieces: vec![rect(0.0, 100.0)], ..Pattern::default() };
        let copy = pat.duplicate_mirrored(0);
        let before = pat.clone();
        pat.pieces[copy].internals.push(line(&[(130.0, 10.0), (150.0, 50.0)]));
        assert!(pat.mirror_changes(&before, None));
        assert_eq!(pat.pieces[0].internals.len(), 1);
        let back = pat.pieces[0].internals[0].mapped(&pat.symmetries[0].map);
        assert!(back.same_shape(&pat.pieces[copy].internals[0]));
    }

    #[test]
    fn unfold_mirrors_lines() {
        let mut pat = Pattern { pieces: vec![rect(0.0, 100.0)], ..Pattern::default() };
        pat.pieces[0].internals.push(line(&[(20.0, 0.0), (40.0, 60.0)]));
        pat.pieces[0].drill_holes.push(Vec2::new(100.0, 50.0)); // on the fold
        pat.unfold(0, &[1]).unwrap();
        assert_eq!(pat.pieces[0].internals.len(), 2);
        assert_eq!(pat.pieces[0].drill_holes.len(), 1);
    }

    #[test]
    fn unfold_mirrors_pins() {
        let mut pat = Pattern { pieces: vec![rect(0.0, 100.0)], ..Pattern::default() };
        // Off-fold pin at (30, 100) on the top edge (segment 2: (100, 100) -> (0, 100)).
        pat.pieces[0].pins.push(OutlinePos::new(2, 0.7));
        // On-fold pin at the top fold corner (100, 100).
        pat.pieces[0].pins.push(OutlinePos::new(2, 0.0));
        // Pin on the fold edge itself (100, 50), dropped by unfold.
        pat.pieces[0].pins.push(OutlinePos::new(1, 0.5));
        pat.unfold_symmetric(0, &[1]).unwrap();
        let p = &pat.pieces[0];
        let positions: Vec<Vec2> = p.pins.iter().map(|&pin| p.eval_pos(pin)).collect();
        let count_near = |target: Vec2| positions.iter().filter(|&&q| (q - target).length() < 1e-6).count();
        assert_eq!(positions.len(), 3, "{positions:?}");
        assert_eq!(count_near(Vec2::new(30.0, 100.0)), 1);
        assert_eq!(count_near(Vec2::new(170.0, 100.0)), 1);
        assert_eq!(count_near(Vec2::new(100.0, 100.0)), 1);
    }

    #[test]
    fn unfold_frees_line_ends_on_the_fold() {
        let mut pat = Pattern { pieces: vec![rect(0.0, 100.0)], ..Pattern::default() };
        pat.pieces[0].internals.push(line(&[(50.0, 50.0), (100.0, 50.0)]));
        let before = pat.clone();
        pat.follow_anchors(&before);
        assert!(pat.pieces[0].internals[0].anchors[1].is_some());
        pat.unfold(0, &[1]).unwrap();
        let before = pat.clone();
        pat.follow_anchors(&before);
        assert_eq!(pat.pieces[0].internals[0].points[1].pos, Vec2::new(100.0, 50.0));
        assert_eq!(pat.pieces[0].internals[0].anchors[1], None);
    }

    #[test]
    fn line_ends_follow_the_outline() {
        let mut pat = Pattern { pieces: vec![rect(0.0, 100.0)], ..Pattern::default() };
        let before = pat.clone();
        pat.pieces[0].internals.push(line(&[(50.0, 0.0), (50.0, 50.0)]));
        pat.follow_anchors(&before);
        assert_eq!(pat.pieces[0].internals[0].anchors, [Some(OutlinePos::new(0, 0.5)), None]);

        // Lower the bottom edge: the anchored end goes with it.
        let before = pat.clone();
        for i in [0, 1] {
            pat.pieces[0].points[i].pos.y = -20.0;
        }
        assert!(pat.follow_anchors(&before));
        let l = &pat.pieces[0].internals[0];
        assert!((l.points[0].pos - Vec2::new(50.0, -20.0)).length() < 1e-9);
        assert_eq!(l.points[1].pos, Vec2::new(50.0, 50.0));

        // An outline point inserted before it keeps it in place.
        pat.insert_point(0, 0, 0.25);
        let before = pat.clone();
        assert!(!pat.follow_anchors(&before));
        assert!((pat.pieces[0].internals[0].points[0].pos - Vec2::new(50.0, -20.0)).length() < 1e-9);

        // Dragging the end off the outline unanchors it.
        let before = pat.clone();
        pat.pieces[0].internals[0].points[0].pos = Vec2::new(50.0, 10.0);
        pat.follow_anchors(&before);
        assert_eq!(pat.pieces[0].internals[0].anchors[0], None);
    }
}
