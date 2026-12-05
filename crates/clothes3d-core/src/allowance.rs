//! Seam allowance: the cut line around a piece's sew line.
//!
//! A piece's outline is its sew line. Each segment has an allowance width:
//! its start point's `allowance` override, else the piece's `seam_allowance`.
//! The cut line offsets every segment outward by its width and joins
//! neighbors at the intersection of their offset lines (mitered corners);
//! loops where the offset folds into itself (tight concave curves, notches
//! narrower than the allowance) are cut out.

use i_overlay::core::fill_rule::FillRule;
use i_overlay::float::simplify::SimplifyShape;

use crate::curves::CurveEdit;
use crate::model::{CutCorner, Pattern, Piece, PointKind, Polycurve, Vec2};

/// Corners sharper than this (miter length over allowance width) are beveled
/// instead of extended to a spike.
const MITER_LIMIT: f64 = 4.0;
/// Offset ends closer than this (mm) are merged into one vertex.
const JOIN_EPS: f64 = 1e-3;

impl Piece {
    /// Seam allowance (mm) of segment `seg`: its own, else the piece default.
    pub fn segment_allowance(&self, seg: usize) -> f64 {
        self.points[seg].allowance.unwrap_or(self.seam_allowance).max(0.0)
    }

    /// Whether the piece has a cut line: closed, with some allowance.
    pub fn has_allowance(&self) -> bool {
        self.closed && (0..self.segment_count()).any(|s| self.segment_allowance(s) > 0.0)
    }

    /// Set the allowance of every segment to the piece default by dropping
    /// their overrides.
    pub fn clear_allowance_overrides(&mut self) {
        for p in &mut self.points {
            p.allowance = None;
        }
    }

    /// Axis-aligned bounds including the seam allowance, as `(min, max)`.
    pub fn outer_bounds(&self) -> Option<(Vec2, Vec2)> {
        let cut = self.cut_line();
        if cut.is_empty() {
            return self.bounds();
        }
        Some(cut.iter().fold((cut[0], cut[0]), |(lo, hi), p| {
            (Vec2::new(lo.x.min(p.x), lo.y.min(p.y)), Vec2::new(hi.x.max(p.x), hi.y.max(p.y)))
        }))
    }

    /// The cut line: the outline offset outward by each segment's allowance,
    /// as a closed counter-clockwise polyline (first point repeated). Empty
    /// without allowance.
    pub fn cut_line(&self) -> Vec<Vec2> {
        if !self.has_allowance() {
            return Vec::new();
        }
        // Outward is to the right of travel for counter-clockwise outlines.
        let side = if self.area() < 0.0 { -1.0 } else { 1.0 };
        // (offset samples, width, sew-line corner at the segment's end, its style)
        let offsets: Vec<(Vec<Vec2>, f64, Vec2, CutCorner)> = (0..self.segment_count())
            .filter_map(|seg| {
                let w = self.segment_allowance(seg);
                let pts = self.flatten_segment(seg);
                let corner = pts[pts.len() - 1];
                let style = self.points[self.segment_ends(seg).1].corner;
                let mut off = offset_polyline(&pts, w * side)?;
                // The ends sit square to the curve's true tangents, so
                // corners extend along them rather than along the last chord.
                let (t0, t1) = end_tangents(&self.segment_bezier(seg));
                let last = off.len() - 1;
                if let (Some(t0), Some(t1), true) = (unit(t0), unit(t1), self.segment_is_curved(seg)) {
                    off[0] = pts[0] + perp(t0) * (w * side);
                    off[last] = pts[pts.len() - 1] + perp(t1) * (w * side);
                    // A sliver along each tangent, so joins extend along it.
                    off.insert(1, off[0] + t0 * 1e-3);
                    let last = off.len() - 1;
                    off.insert(last, off[last] - t1 * 1e-3);
                }
                Some((off, w, corner, style))
            })
            .collect();
        let n = offsets.len();
        if n < 2 {
            return Vec::new();
        }

        // Each segment adds its interior samples; joins supply the corners.
        let mut poly = Vec::new();
        for (i, (pts, w, corner, style)) in offsets.iter().enumerate() {
            let (next, next_w, ..) = &offsets[(i + 1) % n];
            poly.extend_from_slice(&pts[1..pts.len() - 1]);
            let convex = cross(pts[pts.len() - 1] - pts[pts.len() - 2], next[1] - next[0]) * side > 0.0;
            join(&mut poly, pts, *w, next, *next_w, convex.then_some(*corner), *style);
        }
        let mut outline = self.flatten();
        outline.pop();
        let mut poly = outer_boundary(&outline, &poly);
        if let Some(&first) = poly.first() {
            poly.push(first);
        }
        poly
    }
}

/// Directions a Bézier `[p0, c0, c1, p1]` leaves its start and arrives at its end.
fn end_tangents(b: &[Vec2; 4]) -> (Vec2, Vec2) {
    let long = |v: &Vec2| v.length() > 1e-9;
    let t0 = [b[1] - b[0], b[2] - b[0], b[3] - b[0]].into_iter().find(long).unwrap_or_default();
    let t1 = [b[3] - b[2], b[3] - b[1], b[3] - b[0]].into_iter().find(long).unwrap_or_default();
    (t0, t1)
}

fn perp(d: Vec2) -> Vec2 {
    Vec2::new(d.y, -d.x)
}

fn cross(a: Vec2, b: Vec2) -> f64 {
    a.x * b.y - a.y * b.x
}

fn unit(v: Vec2) -> Option<Vec2> {
    let len = v.length();
    (len > 1e-12).then(|| v * (1.0 / len))
}

/// Offset an open polyline by `dist` to the right of travel (negative: left),
/// mitering its interior vertices. `None` if it has no length.
fn offset_polyline(pts: &[Vec2], dist: f64) -> Option<Vec<Vec2>> {
    let mut pts = pts.to_vec();
    pts.dedup_by(|a, b| (*a - *b).length() < 1e-9);
    if pts.len() < 2 {
        return None;
    }
    let normals: Vec<Vec2> = pts.windows(2).map(|w| unit(w[1] - w[0]).map_or(Vec2::default(), perp)).collect();
    let last = normals.len() - 1;
    Some(
        (0..pts.len())
            .map(|k| {
                let (n0, n1) = (normals[k.saturating_sub(1)], normals[k.min(last)]);
                let Some(avg) = unit(n0 + n1) else { return pts[k] + n1 * dist };
                // Scale so both adjacent offset edges stay `dist` away.
                let cos = avg.dot(n1).max(0.5);
                pts[k] + avg * (dist / cos)
            })
            .collect(),
    )
}

/// Join the end of offset segment `a` (width `wa`) to the start of the next
/// offset segment `b`, pushing the corner vertices onto `poly`. At a convex
/// sew-line `corner` the offsets meet where their lines intersect, even when
/// that's short of one offset's end (very different widths, e.g. beside a
/// fold with none); other corners are joined straight and the overlap is
/// cut out later. `style` picks between a point and a straight cut at
/// convex corners.
fn join(poly: &mut Vec<Vec2>, a: &[Vec2], wa: f64, b: &[Vec2], wb: f64, corner: Option<Vec2>, style: CutCorner) {
    let (a_end, b_start) = (a[a.len() - 1], b[0]);
    if (a_end - b_start).length() < JOIN_EPS {
        poly.push(a_end.lerp(b_start, 0.5));
        return;
    }
    let corner = corner.filter(|_| style != CutCorner::Bevel);
    let a_dir = a_end - a[a.len() - 2];
    let b_dir = b[1] - b_start;
    if let Some(corner) = corner
        && let (Some(ua), Some(ub)) = (unit(a_dir), unit(b_dir))
        && cross(ua, ub).abs() > 1e-6
    {
        // a_end + a_dir·u = b_start + b_dir·v
        let u = cross(b_start - a_end, b_dir) / cross(a_dir, b_dir);
        let x = a_end + a_dir * u;
        if style == CutCorner::Sharp || (x - corner).length() <= MITER_LIMIT * wa.max(wb) {
            poly.push(x);
            return;
        }
    }
    poly.push(a_end);
    poly.push(b_start);
}

fn signed_area(poly: &[Vec2]) -> f64 {
    let n = poly.len();
    (0..n).map(|i| cross(poly[i], poly[(i + 1) % n])).sum::<f64>() * 0.5
}

/// Outer boundary of the region covered by `outline` together with the
/// outward offset `raw` (both closed, no repeated end vertex), as a
/// counter-clockwise polygon. Where the offset folds back on itself (tight
/// concave curves, notches narrower than the allowance) its loops wind the
/// other way and drop out under the positive fill rule.
fn outer_boundary(outline: &[Vec2], raw: &[Vec2]) -> Vec<Vec2> {
    let ccw = |pts: &[Vec2]| {
        let mut c: Vec<[f64; 2]> = pts.iter().map(|p| [p.x, p.y]).collect();
        if signed_area(pts) < 0.0 {
            c.reverse();
        }
        c
    };
    let contours = vec![ccw(outline), ccw(raw)];
    let shapes = contours.simplify_shape(FillRule::Positive);
    let to_vec = |c: &Vec<[f64; 2]>| c.iter().map(|p| Vec2::new(p[0], p[1])).collect::<Vec<_>>();
    shapes
        .iter()
        .filter_map(|shape| shape.first().map(to_vec))
        .max_by(|a, b| signed_area(a).abs().total_cmp(&signed_area(b).abs()))
        .unwrap_or_default()
}

/// What happens to the drawn corners when a cut line becomes a sew line
/// ([`Pattern::inset_to_sew_line`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum InsetCorners {
    /// Keep every corner of the drawn cut line: corners too sharp for an
    /// automatic point are marked [`CutCorner::Sharp`].
    #[default]
    Keep,
    /// Automatic corners: very sharp tips get cut straight across.
    Auto,
    /// Cut every convex corner of the allowance straight across.
    Bevel,
}

/// How closely the new sew line's cut line follows the drawn one.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct InsetReport {
    /// Largest distance (mm) between the drawn outline and the new cut line
    /// along the edges (corners left out: [`InsetCorners`] decides them).
    pub max_deviation: f64,
    /// Points added on curves to follow them within tolerance.
    pub added_points: usize,
    /// Corners marked [`CutCorner::Sharp`] to keep their tip.
    pub sharp_corners: usize,
}

/// Curved edges are split until the new cut line is this close (mm) to the drawn one.
const INSET_TOL: f64 = 0.1;
/// Most rounds of splitting curved edges.
const INSET_ROUNDS: usize = 4;

/// Where lines `p + d·u` and `q + e·v` cross.
fn intersect(p: Vec2, d: Vec2, q: Vec2, e: Vec2) -> Option<Vec2> {
    let den = cross(d, e);
    (den.abs() > 1e-9 * d.length() * e.length()).then(|| p + d * (cross(q - p, e) / den))
}

/// One edge moved inward: its Bézier points (offset with Tiller–Hanson for
/// curves), whether it's curved, and its end tangents.
struct Inset {
    p0: Vec2,
    c0: Vec2,
    c1: Vec2,
    p1: Vec2,
    curved: bool,
    t0: Vec2,
    t1: Vec2,
}

fn inset_segment(piece: &Piece, seg: usize, w: f64, side: f64) -> Inset {
    let inward = |d: Vec2| {
        let len = d.length().max(1e-12);
        Vec2::new(-d.y, d.x) * (side / len)
    };
    let [a, b, c, d] = piece.segment_bezier(seg);
    if !piece.segment_is_curved(seg) {
        let n = inward(d - a);
        return Inset { p0: a + n * w, c0: a + n * w, c1: d + n * w, p1: d + n * w, curved: false, t0: d - a, t1: d - a };
    }
    let long = |v: Vec2| v.length() > 1e-9;
    let t0 = [b - a, c - a, d - a].into_iter().find(|&v| long(v)).unwrap_or(d - a);
    let t1 = [d - c, d - b, d - a].into_iter().find(|&v| long(v)).unwrap_or(d - a);
    let (p0, p1) = (a + inward(t0) * w, d + inward(t1) * w);
    // Moving a curve inward by `w` shrinks its radius of curvature `r` to
    // `r - w` where it bends inward (grows it where it bends outward), so
    // the handle at each end scales by `1 - w·κ`, down to nothing where
    // `r < w`. At a Bézier's ends `κ = (2/3)·(l0 × l1)/|h|³` for the first
    // two legs (or last two), `h` being the handle's leg.
    let scale = |l0: Vec2, l1: Vec2, h: Vec2| {
        if !long(h) {
            return 0.0;
        }
        let k = side * (2.0 / 3.0) * cross(l0, l1) / h.length().powi(3);
        (1.0 - w * k).max(0.0)
    };
    let c0 = p0 + (b - a) * scale(b - a, c - b, b - a);
    let c1 = p1 + (c - d) * scale(c - b, d - c, d - c);
    Inset { p0, c0, c1, p1, curved: true, t0, t1 }
}

/// `piece` (a closed outline drawn as the cut line) moved inward by each
/// segment's allowance (`width` unless the segment has its own), with
/// corners marked per `corners`, the number marked sharp, and how far each
/// corner's miter reaches. Fails where an edge would vanish.
fn inset_piece(piece: &Piece, width: f64, corners: InsetCorners) -> Result<(Piece, usize, Vec<f64>), String> {
    let mut p = piece.clone();
    let n = p.points.len();
    for i in 0..n {
        p.materialize_handles(i);
    }
    p.seam_allowance = width;
    let side = if p.area() < 0.0 { -1.0 } else { 1.0 };
    let outward = |d: Vec2| Vec2::new(d.y, -d.x) * (side / d.length().max(1e-12));
    let widths: Vec<f64> = (0..n).map(|s| p.segment_allowance(s)).collect();
    let offs: Vec<Inset> = (0..n).map(|s| inset_segment(&p, s, widths[s], side)).collect();
    let mut sharp = 0;
    let mut reach = vec![0.0; n];
    let mut out = p.points.clone();
    for v in 0..n {
        let pv = (v + n - 1) % n;
        let (prev, next) = (&offs[pv], &offs[v]);
        let (wp, wn) = (widths[pv], widths[v]);
        let turn = match (unit(prev.t1), unit(next.t0)) {
            (Some(a), Some(b)) => cross(a, b).abs() + f64::from(u8::from(a.dot(b) < 0.0)),
            _ => 0.0,
        };
        // At a corner the cut line extends both allowance edges along their
        // tangents until they meet: put the sew-line corner where that lands
        // on the drawn one. A curve's tangent there depends on where the
        // corner trims it, so settle the two together. Smooth points, and
        // corners that barely turn, just move inward.
        let corner = p.points[v].kind == PointKind::Turn && turn > 1e-3;
        let (mut tp, mut tn) = (prev.t1, next.t0);
        let mut miter = None;
        for _ in 0..if corner { 12 } else { 0 } {
            let Some(m) = intersect(outward(tp) * wp, tp, outward(tn) * wn, tn).filter(|m| m.length() < 50.0 * wp.max(wn).max(1.0)) else {
                break;
            };
            miter = Some(m);
            let x = p.points[v].pos - m;
            if prev.curved {
                tp = bezier_tangent(&prev.bezier(), closest_param(&prev.bezier(), x)).filter(|t| t.dot(prev.t1) > 0.0).unwrap_or(tp);
            }
            if next.curved {
                tn = bezier_tangent(&next.bezier(), closest_param(&next.bezier(), x)).filter(|t| t.dot(next.t0) > 0.0).unwrap_or(tn);
            }
        }
        let x = match miter {
            Some(m) => p.points[v].pos - m,
            None => prev.p1.lerp(next.p0, 0.5),
        };
        reach[v] = miter.map_or(0.0, Vec2::length);
        let convex = cross(prev.t1, next.t0) * side > 1e-9;
        let point = &mut out[v];
        point.pos = x;
        point.corner = match corners {
            InsetCorners::Bevel if convex => CutCorner::Bevel,
            InsetCorners::Keep if convex && reach[v] > MITER_LIMIT * wp.max(wn) - 1e-6 => {
                sharp += 1;
                CutCorner::Sharp
            }
            _ => CutCorner::Auto,
        };
    }
    // Curves run from corner to corner: trimmed where a corner cuts into
    // them, else moved onto it as they are.
    for (s, off) in offs.iter().enumerate() {
        let e = (s + 1) % n;
        if !off.curved {
            out[s].handle_out = None;
            out[e].handle_in = None;
            continue;
        }
        let bez = [off.p0, off.c0, off.c1, off.p1];
        let (u0, u1) = (closest_param(&bez, out[s].pos), closest_param(&bez, out[e].pos));
        let trim = u1 - u0 > 0.05;
        // Handles keep their direction: the cut line's corners extend along them.
        let [q0, c0, c1, q1] = if trim { sub_bezier(&bez, u0, u1) } else { bez };
        out[s].handle_out = Some(c0 - q0);
        out[e].handle_in = Some(c1 - q1);
    }
    for s in 0..n {
        let (a, b) = (out[s].pos, out[(s + 1) % n].pos);
        let (oa, ob) = (piece.points[s].pos, piece.points[(s + 1) % n].pos);
        if !p.segment_is_curved(s) && (b - a).dot(ob - oa) <= 0.0 {
            return Err(format!("edge {s} is too short or narrow for a {width:.1} mm allowance"));
        }
    }
    p.points = out;
    if p.area() * side <= 0.0 {
        return Err(format!("the piece is too narrow for a {width:.1} mm allowance"));
    }
    Ok((p, sharp, reach))
}

impl Inset {
    fn bezier(&self) -> [Vec2; 4] {
        [self.p0, self.c0, self.c1, self.p1]
    }
}

/// Direction of Bézier `b` at `t`, if it has one.
fn bezier_tangent(b: &[Vec2; 4], t: f64) -> Option<Vec2> {
    let u = 1.0 - t;
    let d = (b[1] - b[0]) * (u * u) + (b[2] - b[1]) * (2.0 * u * t) + (b[3] - b[2]) * (t * t);
    unit(d)
}

fn bezier_at(b: &[Vec2; 4], t: f64) -> Vec2 {
    let u = 1.0 - t;
    b[0] * (u * u * u) + b[1] * (3.0 * u * u * t) + b[2] * (3.0 * u * t * t) + b[3] * (t * t * t)
}

/// Parameter of the point on Bézier `b` closest to `q`.
fn closest_param(b: &[Vec2; 4], q: Vec2) -> f64 {
    const N: usize = 64;
    let d = |t: f64| (bezier_at(b, t) - q).length();
    let k = (0..=N).min_by(|&x, &y| d(x as f64 / N as f64).total_cmp(&d(y as f64 / N as f64))).unwrap_or(0);
    let (mut lo, mut hi) = ((k as f64 - 1.0).max(0.0) / N as f64, (k as f64 + 1.0).min(N as f64) / N as f64);
    for _ in 0..40 {
        let (m1, m2) = (lo + (hi - lo) / 3.0, hi - (hi - lo) / 3.0);
        if d(m1) < d(m2) { hi = m2 } else { lo = m1 }
    }
    0.5 * (lo + hi)
}

/// The part of Bézier `b` between parameters `u0 < u1`, as a Bézier.
fn sub_bezier(b: &[Vec2; 4], u0: f64, u1: f64) -> [Vec2; 4] {
    // Split at `u1`, keep the first part; split that at `u0 / u1`, keep the second.
    let split = |b: &[Vec2; 4], t: f64| {
        let (q0, q1, q2) = (b[0].lerp(b[1], t), b[1].lerp(b[2], t), b[2].lerp(b[3], t));
        let (r0, r1) = (q0.lerp(q1, t), q1.lerp(q2, t));
        let m = r0.lerp(r1, t);
        ([b[0], q0, r0, m], [m, r1, q2, b[3]])
    };
    let (left, _) = split(b, u1);
    if u0 <= 0.0 || u1 <= 0.0 {
        return left;
    }
    split(&left, u0 / u1).1
}

/// Distance from `q` to the closed polyline `poly`.
fn to_polyline(q: Vec2, poly: &[Vec2]) -> f64 {
    poly.windows(2).map(|w| (crate::model::closest_on_line(w[0], w[1], q).0 - q).length()).fold(f64::INFINITY, f64::min)
}

/// For each segment of `drawn`, how far it is from the cut line of `sewn`,
/// leaving out each corner's miter (within `reach` of it).
fn segment_deviation(drawn: &Piece, sewn: &Piece, reach: &[f64]) -> Vec<f64> {
    let cut = sewn.cut_line();
    (0..drawn.segment_count())
        .map(|s| {
            let (a, b) = drawn.segment_ends(s);
            let (pa, pb) = (drawn.points[a].pos, drawn.points[b].pos);
            (1..20)
                .map(|k| drawn.eval_segment(s, k as f64 / 20.0))
                .filter(|&q| (q - pa).length() > reach[a] && (q - pb).length() > reach[b])
                .map(|q| to_polyline(q, &cut))
                .fold(0.0, f64::max)
        })
        .collect()
}

impl Pattern {
    /// Draft from the cut line: take `piece`'s outline as drawn to be its
    /// cut line, move it inward by `width` (segments with their own
    /// allowance by theirs) to make the sew line, and give the piece that
    /// allowance, so its cut line lands back where it was drawn. Curved
    /// edges get extra points where needed to follow within 0.1 mm;
    /// `corners` decides what happens at the corners. Seams, notches and
    /// linked pieces follow.
    pub fn inset_to_sew_line(&mut self, piece: usize, width: f64, corners: InsetCorners) -> Result<InsetReport, String> {
        let Some(p) = self.pieces.get(piece) else { return Err("no such piece".into()) };
        if !p.closed || p.points.len() < 3 {
            return Err("only a closed piece has a cut line to draft from".into());
        }
        if !(width.is_finite() && width > 0.0) {
            return Err("the allowance must be more than 0".into());
        }
        let start = self.clone();
        let n0 = p.points.len();
        let mut work = self.clone();
        // The best try so far: (deviation, sewn piece, sharp corners, pattern it came from).
        let mut best: Option<(f64, Piece, usize, Pattern)> = None;
        for round in 0..=INSET_ROUNDS {
            let drawn = &work.pieces[piece];
            let (sewn, sharp, reach) = inset_piece(drawn, width, corners)?;
            let devs = segment_deviation(drawn, &sewn, &reach);
            let worst = devs.iter().copied().fold(0.0, f64::max);
            // Curves that stray get split, except next to corners: those
            // are trimmed by the corner's miter, not followed.
            let bad: Vec<usize> = (0..devs.len())
                .filter(|&s| {
                    let (a, b) = drawn.segment_ends(s);
                    devs[s] > INSET_TOL && drawn.segment_is_curved(s) && reach[a] == 0.0 && reach[b] == 0.0
                })
                .collect();
            if best.as_ref().is_none_or(|b| worst < b.0) {
                best = Some((worst, sewn, sharp, work.clone()));
            }
            if bad.is_empty() || round == INSET_ROUNDS {
                break;
            }
            for s in bad.into_iter().rev() {
                work.insert_point(piece, s, 0.5);
            }
        }
        let (max_deviation, sewn, sharp_corners, mut work) = best.expect("at least one round");
        let refined = work.clone();
        work.pieces[piece] = Piece { points: sewn.points, seam_allowance: width, ..work.pieces[piece].clone() };
        work.mirror_changes(&refined, None);
        work.follow_anchors(&start);
        let added_points = work.pieces[piece].points.len() - n0;
        *self = work;
        Ok(InsetReport { max_deviation, added_points, sharp_corners })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Point, PointKind};
    use crate::model::Pattern;

    fn piece(pts: &[(f64, f64)]) -> Piece {
        let mut p = Piece::new("p");
        p.points = pts.iter().map(|&(x, y)| Point::turn(Vec2::new(x, y))).collect();
        p.closed = true;
        p
    }

    fn square() -> Piece {
        piece(&[(0.0, 0.0), (100.0, 0.0), (100.0, 100.0), (0.0, 100.0)])
    }

    fn approx(a: Vec2, b: (f64, f64)) -> bool {
        (a - Vec2::new(b.0, b.1)).length() < 1e-6
    }

    #[test]
    fn no_allowance_no_cut_line() {
        let mut p = square();
        assert!(p.cut_line().is_empty());
        p.seam_allowance = 10.0;
        p.closed = false;
        assert!(p.cut_line().is_empty());
    }

    #[test]
    fn uniform_square_both_windings() {
        for flip in [false, true] {
            let mut p = square();
            if flip {
                p.points.reverse();
            }
            p.seam_allowance = 10.0;
            let cut = p.cut_line();
            assert_eq!(cut.len(), 5, "{cut:?}");
            assert_eq!(cut.first(), cut.last());
            for corner in [(-10.0, -10.0), (110.0, -10.0), (110.0, 110.0), (-10.0, 110.0)] {
                assert!(cut.iter().any(|&q| approx(q, corner)), "{corner:?} missing from {cut:?}");
            }
            assert!((signed_area(&cut[..4]).abs() - 120.0 * 120.0).abs() < 1e-6);
        }
    }

    #[test]
    fn per_segment_widths_and_zero_override() {
        let mut p = square();
        p.seam_allowance = 10.0;
        p.points[0].allowance = Some(30.0); // bottom: hem
        p.points[3].allowance = Some(0.0); // left: fold
        assert_eq!(p.segment_allowance(0), 30.0);
        assert_eq!(p.segment_allowance(1), 10.0);
        let cut = p.cut_line();
        for corner in [(0.0, -30.0), (110.0, -30.0), (110.0, 110.0), (0.0, 110.0)] {
            assert!(cut.iter().any(|&q| approx(q, corner)), "{corner:?} missing from {cut:?}");
        }
        p.clear_allowance_overrides();
        assert_eq!(p.segment_allowance(0), 10.0);
    }

    #[test]
    fn allowance_stops_at_fold() {
        // Left edge is a fold (no allowance); the slanted top meets it at an
        // obtuse corner, where the offset must end on the fold line.
        let mut p = piece(&[(0.0, 0.0), (100.0, 0.0), (100.0, 80.0), (0.0, 100.0)]);
        p.seam_allowance = 10.0;
        p.points[3].allowance = Some(0.0);
        let cut = p.cut_line();
        assert!(cut.iter().all(|q| q.x > -1e-6), "{cut:?}");
        assert!(cut.iter().any(|&q| approx(q, (0.0, -10.0))), "{cut:?}");
        let top = cut.iter().filter(|q| q.x.abs() < 1e-6).map(|q| q.y).fold(f64::MIN, f64::max);
        assert!((top - (100.0 + 10.0 * (1.0 + 0.2f64.powi(2)).sqrt())).abs() < 1e-6, "{cut:?}");
    }

    #[test]
    fn concave_corner_is_trimmed() {
        // L-shape: the inner corner at (100, 100) is concave.
        let mut p = piece(&[(0.0, 0.0), (200.0, 0.0), (200.0, 100.0), (100.0, 100.0), (100.0, 200.0), (0.0, 200.0)]);
        p.seam_allowance = 10.0;
        let cut = p.cut_line();
        assert!(cut.iter().any(|&q| approx(q, (110.0, 110.0))), "{cut:?}");
        assert_eq!(cut.len(), 7, "{cut:?}");
        // Mitered offset of a rectilinear outline: area + perimeter·w + w²·(convex − concave corners).
        let expected = 30_000.0 + 800.0 * 10.0 + 100.0 * (5.0 - 1.0);
        assert!((signed_area(&cut[..cut.len() - 1]) - expected).abs() < 1e-6);
    }

    #[test]
    fn narrow_notch_loop_removed() {
        // A 10 mm wide slot with 10 mm allowance: its offsets cross.
        let mut p = piece(&[
            (0.0, 0.0),
            (100.0, 0.0),
            (100.0, 100.0),
            (55.0, 100.0),
            (55.0, 40.0),
            (45.0, 40.0),
            (45.0, 100.0),
            (0.0, 100.0),
        ]);
        p.seam_allowance = 10.0;
        let cut = p.cut_line();
        // The slot fills in completely: the cut line is the plain square.
        assert_eq!(cut.len(), 5, "{cut:?}");
        assert!((signed_area(&cut[..4]) - 120.0 * 120.0).abs() < 1e-6, "{cut:?}");
    }

    #[test]
    fn curves_offset_by_allowance() {
        let mut p = square();
        p.points[1].kind = PointKind::Curve;
        p.points[2].kind = PointKind::Curve;
        p.seam_allowance = 15.0;
        let cut = p.cut_line();
        // Cut-line vertices sit one allowance off the sew line, mitered
        // corners a bit farther.
        let mut on_offset = 0;
        for &q in &cut {
            let d = p.closest_on_outline(q).unwrap().3;
            assert!((14.5..=15.0 * MITER_LIMIT).contains(&d), "{q:?} is {d} away");
            on_offset += usize::from((d - 15.0).abs() < 0.5);
        }
        assert!(on_offset * 10 >= cut.len() * 9, "{on_offset} of {}", cut.len());
    }

    #[test]
    fn insert_and_unfold_keep_allowances() {
        let mut p = square();
        p.points[0].allowance = Some(30.0);
        let idx = p.insert_on_segment(0, 0.5);
        assert_eq!(p.points[idx].allowance, Some(30.0));

        // Half piece: left edge is the fold, bottom (seg 0) a hem.
        let mut pattern = crate::model::Pattern { pieces: vec![square()], seams: vec![], ..Default::default() };
        let half = &mut pattern.pieces[0];
        half.points[0].allowance = Some(30.0);
        half.points[1].allowance = Some(15.0);
        half.points[2].allowance = Some(5.0);
        pattern.unfold(0, &[3]).unwrap();
        let full = &pattern.pieces[0];
        assert_eq!(full.points.len(), 6);
        // Hem along both halves of the bottom, sides 15, top 5.
        for seg in 0..full.segment_count() {
            let mid = full.eval_segment(seg, 0.5);
            let want = if mid.y.abs() < 1e-9 {
                30.0
            } else if (mid.y - 100.0).abs() < 1e-9 {
                5.0
            } else {
                15.0
            };
            assert_eq!(full.segment_allowance(seg), want, "segment {seg} at {mid:?}");
        }
    }

    fn pattern(p: Piece) -> Pattern {
        Pattern { pieces: vec![p], ..Pattern::default() }
    }

    #[test]
    fn inset_square_gives_back_its_cut_line() {
        let mut pat = pattern(piece(&[(0.0, 0.0), (120.0, 0.0), (120.0, 120.0), (0.0, 120.0)]));
        pat.pieces[0].notches.push(crate::model::Notch { at: crate::sewing::OutlinePos::new(0, 0.5) });
        let r = pat.inset_to_sew_line(0, 10.0, InsetCorners::Keep).unwrap();
        let p = &pat.pieces[0];
        assert!(r.max_deviation < 1e-6, "{r:?}");
        assert_eq!(p.seam_allowance, 10.0);
        for corner in [(10.0, 10.0), (110.0, 10.0), (110.0, 110.0), (10.0, 110.0)] {
            assert!(p.points.iter().any(|q| approx(q.pos, corner)), "{corner:?}");
        }
        assert!(approx(p.eval_pos(p.notches[0].at), (60.0, 10.0)));
        for corner in [(0.0, 0.0), (120.0, 0.0), (120.0, 120.0), (0.0, 120.0)] {
            assert!(p.cut_line().iter().any(|&q| approx(q, corner)), "{corner:?}");
        }
    }

    #[test]
    fn inset_keeps_or_blunts_a_sharp_tip() {
        // A visor-like point: a 160 mm long tip only 20 mm wide at its base.
        let tip = piece(&[(0.0, 0.0), (160.0, 10.0), (0.0, 20.0)]);
        let mut keep = pattern(tip.clone());
        let r = keep.inset_to_sew_line(0, 3.0, InsetCorners::Keep).unwrap();
        assert!(r.sharp_corners >= 1, "{r:?}");
        let p = &keep.pieces[0];
        assert_eq!(p.points.iter().filter(|q| q.corner == CutCorner::Sharp).count(), r.sharp_corners);
        assert!(p.cut_line().iter().any(|&q| approx(q, (160.0, 10.0)) || (q - Vec2::new(160.0, 10.0)).length() < 1e-6), "tip kept");

        let mut blunt = pattern(tip.clone());
        blunt.inset_to_sew_line(0, 3.0, InsetCorners::Auto).unwrap();
        let reach = blunt.pieces[0].cut_line().iter().map(|q| q.x).fold(f64::MIN, f64::max);
        assert!(reach < 159.0, "tip cut across at {reach}");

        let mut bevel = pattern(piece(&[(0.0, 0.0), (120.0, 0.0), (120.0, 120.0), (0.0, 120.0)]));
        bevel.inset_to_sew_line(0, 10.0, InsetCorners::Bevel).unwrap();
        let cut = bevel.pieces[0].cut_line();
        assert!(!cut.iter().any(|&q| approx(q, (0.0, 0.0))), "{cut:?}");
        assert_eq!(cut.len(), 9, "{cut:?}");
    }

    #[test]
    fn inset_follows_curves_and_rejects_a_too_narrow_strap() {
        // Tightest radius 36 mm, so a 12 mm allowance fits all the way round.
        let oval = Piece::ellipse("oval", Vec2::new(0.0, 0.0), 100.0, 60.0).unwrap();
        let mut pat = pattern(oval);
        let r = pat.inset_to_sew_line(0, 12.0, InsetCorners::Keep).unwrap();
        assert!(r.max_deviation <= INSET_TOL, "{r:?}");
        assert!(r.added_points > 0, "{r:?}");

        let mut strap = pattern(piece(&[(0.0, 0.0), (300.0, 0.0), (300.0, 15.0), (0.0, 15.0)]));
        let before = strap.clone();
        assert!(strap.inset_to_sew_line(0, 10.0, InsetCorners::Keep).is_err());
        assert_eq!(strap, before, "nothing changes on failure");
        assert!(strap.inset_to_sew_line(0, 5.0, InsetCorners::Keep).is_ok());
    }

    #[test]
    fn inset_cozy_bopeep_pieces_follow_their_drawn_outlines() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../patterns/CozyBopeepbySoftySupply/Cozy Bopeep by Softy Supply/Cozy Bopeep - Size B - Small Visor Assembly.json"
        );
        let Ok(json) = std::fs::read_to_string(path) else { return };
        let pat: Pattern = serde_json::from_str(&json).unwrap();
        // The hoods and visor, drawn as cut lines, follow to within a millimetre
        // (the visor's curved tips are the worst) and keep their tips.
        for i in 0..6 {
            let mut p = pat.clone();
            p.pieces[i].clear_allowance_overrides();
            let r = p.inset_to_sew_line(i, 10.0, InsetCorners::Keep).unwrap_or_else(|e| panic!("{}: {e}", pat.pieces[i].name));
            assert!(r.max_deviation <= 1.0, "{}: {r:?}", pat.pieces[i].name);
            assert_eq!(p.seams.len(), pat.seams.len());
            let cut = p.pieces[i].cut_line();
            for (k, q) in pat.pieces[i].points.iter().enumerate().filter(|(_, q)| q.kind == PointKind::Turn) {
                let miss = cut.iter().map(|c| (*c - q.pos).length()).fold(f64::MAX, f64::min);
                assert!(miss < 0.5, "{} corner {k} missed by {miss}", pat.pieces[i].name);
            }
        }
        // The ties' 5 mm wide ends can't take a 10 mm allowance all round.
        let mut p = pat.clone();
        let e = p.inset_to_sew_line(6, 10.0, InsetCorners::Keep).unwrap_err();
        assert!(e.contains("edge"), "{e}");
    }
}
