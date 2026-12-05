//! Notch-by-notch seam walking: compare two edges between paired notches
//! before sewing, mark individual spans as intentional ease, or adjust one
//! span's curve length while keeping its endpoints (and neighboring spans)
//! fixed.

use std::f64::consts::PI;

use crate::curves::CurveEdit;
use crate::model::{Pattern, Piece, Polycurve, Vec2};
use crate::sewing::{EdgeSpan, OutlinePos, Seam, polyline_length};

/// Notches closer than this (mm) to an edge's start or end are taken as
/// sitting on the endpoint rather than splitting the edge.
const END_EPS: f64 = 0.5;
/// Vertices closer than this (mm) to a span endpoint reuse that vertex
/// instead of splitting the outline.
const VERTEX_EPS: f64 = 1e-4;

/// A notch found strictly inside an edge span being walked.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EdgeNotch {
    /// Index in `piece.notches`.
    pub index: usize,
    /// Outline position of the notch.
    pub at: OutlinePos,
    /// Arc-length distance (mm) from the edge's `start`.
    pub distance: f64,
    /// Position (mm) in pattern coordinates.
    pub pos: Vec2,
}

/// One stretch between consecutive paired notches (or edge ends) during a walk.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WalkSpan {
    pub index: usize,
    pub a: EdgeSpan,
    pub b: EdgeSpan,
    pub length_a: f64,
    pub length_b: f64,
    /// `length_a - length_b` (mm).
    pub delta: f64,
    /// Whether `delta.abs() <= tolerance`.
    pub within_tolerance: bool,
    /// Marked as intentional ease (does not trigger mismatch warnings).
    pub ease: bool,
    /// Paired notch indices `(notch_a, notch_b)` at this span's start, if any.
    pub start_pair: Option<(usize, usize)>,
    /// Paired notch indices `(notch_a, notch_b)` at this span's end, if any.
    pub end_pair: Option<(usize, usize)>,
}

/// Complete notch-by-notch comparison of two edges before creating seams.
#[derive(Clone, Debug, PartialEq)]
pub struct EdgeWalk {
    pub a: EdgeSpan,
    pub b: EdgeSpan,
    /// Interior notches along edge `a`, ordered from `a.start` to `a.end`.
    pub notches_a: Vec<EdgeNotch>,
    /// Interior notches along edge `b`, ordered from `b.start` to `b.end`.
    pub notches_b: Vec<EdgeNotch>,
    /// Paired notch indices `(notch_a, notch_b)` in walk order.
    pub pairs: Vec<(usize, usize)>,
    /// Interior notch indices on `a` not paired with any notch on `b`.
    pub unpaired_a: Vec<usize>,
    /// Interior notch indices on `b` not paired with any notch on `a`.
    pub unpaired_b: Vec<usize>,
    /// Consecutive spans between `start`, each paired notch, and `end`.
    pub spans: Vec<WalkSpan>,
    pub total_a: f64,
    pub total_b: f64,
    pub total_delta: f64,
}

impl EdgeSpan {
    /// All notches on `self.piece` strictly inside this outline span, ordered
    /// by distance from `self.start`. Internal-line spans have no notches.
    pub fn interior_notches(&self, pieces: &[Piece]) -> Vec<EdgeNotch> {
        if self.line.is_some() {
            return Vec::new();
        }
        let Some(piece) = pieces.get(self.piece) else { return Vec::new() };
        let total = self.length(pieces);
        if total <= 2.0 * END_EPS {
            return Vec::new();
        }
        let mut out: Vec<EdgeNotch> = piece
            .notches
            .iter()
            .enumerate()
            .filter_map(|(index, notch)| {
                let d = self.distance_to(pieces, notch.at)?;
                (d > END_EPS && d < total - END_EPS).then(|| EdgeNotch {
                    index,
                    at: notch.at,
                    distance: d,
                    pos: piece.eval_pos(notch.at),
                })
            })
            .collect();
        out.sort_by(|x, y| x.distance.total_cmp(&y.distance).then(x.index.cmp(&y.index)));
        out
    }
}

impl Pattern {
    /// Walk two edges `a` and `b` notch by notch.
    ///
    /// When `pairs` is `None`, interior notches on `a` and `b` are paired in
    /// order along each edge (`0↔0, 1↔1, ...`), leaving any excess notches
    /// unpaired. When `pairs` is `Some`, each `(na, nb)` pairs notch index `na`
    /// on `a.piece` with `nb` on `b.piece` (invalid, duplicate, or crossing
    /// pairs are ignored so spans remain monotonic along both edges).
    ///
    /// `ease_spans` marks individual spans by index as intentional ease.
    pub fn walk_edges(
        &self,
        a: EdgeSpan,
        b: EdgeSpan,
        pairs: Option<&[(usize, usize)]>,
        ease_spans: &[bool],
        tolerance: f64,
    ) -> EdgeWalk {
        let pieces = &self.pieces;
        let notches_a = a.interior_notches(pieces);
        let notches_b = b.interior_notches(pieces);

        // Resolve valid, strictly monotonic pairs along both edges.
        let resolved: Vec<(EdgeNotch, EdgeNotch)> = match pairs {
            None => notches_a.iter().copied().zip(notches_b.iter().copied()).collect(),
            Some(spec) => {
                let mut found: Vec<(EdgeNotch, EdgeNotch)> = spec
                    .iter()
                    .filter_map(|&(na, nb)| {
                        let a_n = notches_a.iter().copied().find(|n| n.index == na)?;
                        let b_n = notches_b.iter().copied().find(|n| n.index == nb)?;
                        Some((a_n, b_n))
                    })
                    .collect();
                found.sort_by(|x, y| x.0.distance.total_cmp(&y.0.distance));
                let mut monotonic: Vec<(EdgeNotch, EdgeNotch)> = Vec::with_capacity(found.len());
                for item in found {
                    let ok = monotonic.last().is_none_or(|prev| {
                        item.0.index != prev.0.index
                            && item.1.index != prev.1.index
                            && item.0.distance > prev.0.distance + 1e-6
                            && item.1.distance > prev.1.distance + 1e-6
                    });
                    if ok {
                        monotonic.push(item);
                    }
                }
                monotonic
            }
        };

        let pair_indices: Vec<(usize, usize)> = resolved.iter().map(|(x, y)| (x.index, y.index)).collect();
        let unpaired_a: Vec<usize> =
            notches_a.iter().map(|n| n.index).filter(|i| !pair_indices.iter().any(|p| p.0 == *i)).collect();
        let unpaired_b: Vec<usize> =
            notches_b.iter().map(|n| n.index).filter(|i| !pair_indices.iter().any(|p| p.1 == *i)).collect();

        // Build consecutive sub-spans between start, paired notches, and end.
        let mut pts_a: Vec<OutlinePos> = Vec::with_capacity(resolved.len() + 2);
        let mut pts_b: Vec<OutlinePos> = Vec::with_capacity(resolved.len() + 2);
        pts_a.push(a.start);
        pts_b.push(b.start);
        for (na, nb) in &resolved {
            pts_a.push(na.at);
            pts_b.push(nb.at);
        }
        pts_a.push(a.end);
        pts_b.push(b.end);

        let mut spans = Vec::with_capacity(resolved.len() + 1);
        for i in 0..=resolved.len() {
            let sa = EdgeSpan { start: pts_a[i], end: pts_a[i + 1], ..a };
            let sb = EdgeSpan { start: pts_b[i], end: pts_b[i + 1], ..b };
            let la = sa.length(pieces);
            let lb = sb.length(pieces);
            let delta = la - lb;
            let ease = ease_spans.get(i).copied().unwrap_or(false);
            spans.push(WalkSpan {
                index: i,
                a: sa,
                b: sb,
                length_a: la,
                length_b: lb,
                delta,
                within_tolerance: delta.abs() <= tolerance,
                ease,
                start_pair: i.checked_sub(1).map(|k| pair_indices[k]),
                end_pair: pair_indices.get(i).copied(),
            });
        }

        let total_a = a.length(pieces);
        let total_b = b.length(pieces);
        EdgeWalk {
            a,
            b,
            notches_a,
            notches_b,
            pairs: pair_indices,
            unpaired_a,
            unpaired_b,
            spans,
            total_a,
            total_b,
            total_delta: total_a - total_b,
        }
    }

    /// Create one [`Seam`] per span in `walk`, preserving each span's `ease`
    /// flag. Returns the indices of the newly created seams.
    pub fn sew_walked(&mut self, walk: &EdgeWalk) -> Vec<usize> {
        let first = self.seams.len();
        for span in &walk.spans {
            if span.length_a > 1e-6 && span.length_b > 1e-6 {
                self.seams.push(Seam::with_ease(span.a, span.b, span.ease));
            }
        }
        (first..self.seams.len()).collect()
    }

    /// Adjust the arc length of outline span `span` to `target_len` (mm) while
    /// keeping both endpoints (and all spans outside `span`) fixed.
    ///
    /// If either endpoint sits strictly inside a segment (for instance at a
    /// notch), the outline is split there first without changing its shape so
    /// neighboring spans stay untouched. Returns the updated [`EdgeSpan`] on
    /// the modified outline.
    pub fn adjust_span_length_fixed_ends(&mut self, span: EdgeSpan, target_len: f64) -> Result<EdgeSpan, &'static str> {
        if span.line.is_some() {
            return Err("Span adjustment applies to piece outlines, not internal lines");
        }
        if !target_len.is_finite() || target_len <= 1e-3 {
            return Err("Target length must be positive");
        }
        let pi = span.piece;
        if pi >= self.pieces.len() || self.pieces[pi].segment_count() == 0 {
            return Err("Piece has no outline segments");
        }
        let current_len = span.length(&self.pieces);
        if current_len <= 1e-6 {
            return Err("Span has zero length");
        }
        let p_start = self.pieces[pi].eval_pos(span.start);
        let p_end = self.pieces[pi].eval_pos(span.end);
        let chord_len = (p_end - p_start).length();
        if chord_len < 1e-6 {
            return Err("Span endpoints coincide; cannot adjust with fixed endpoints");
        }
        if target_len < chord_len - 1e-4 {
            return Err("Target length is shorter than the straight-line distance between the fixed endpoints");
        }
        if (current_len - target_len).abs() < 1e-4 {
            return Ok(span);
        }

        // Normalize to forward direction along the outline: from -> to.
        let (from_pos, to_pos) = if span.forward { (span.start, span.end) } else { (span.end, span.start) };
        let from_world = self.pieces[pi].eval_pos(from_pos);
        let to_world = self.pieces[pi].eval_pos(to_pos);

        // Work on a clone so errors never leave partial splits behind.
        let mut work = self.clone();
        // Materialize handles around the endpoint segments so splitting preserves
        // exact curve shape (even on automatic Catmull-Rom curve points).
        for pos in [from_pos, to_pos] {
            let (a, b) = work.pieces[pi].segment_ends(pos.seg);
            work.pieces[pi].materialize_handles(a);
            work.pieces[pi].materialize_handles(b);
        }
        // Split higher outline parameter first when both sit on the same segment
        // or different segments; track the other via exact endpoint coordinates
        // after de Casteljau splitting (exact to ~1e-12 mm).
        let split_order = if from_pos.seg == to_pos.seg && from_pos.t < to_pos.t {
            [(to_pos, to_world), (from_pos, from_world)]
        } else {
            [(from_pos, from_world), (to_pos, to_world)]
        };
        let mut cur_other = split_order[1].0;
        let first_split = ensure_vertex_at(&mut work, pi, split_order[0].0, split_order[0].1)?;
        if first_split {
            // Re-resolve the second position on the updated outline.
            if let Some(v) = find_vertex(&work.pieces[pi], split_order[1].1) {
                cur_other = work.pieces[pi].point_pos(v);
            } else {
                cur_other = exact_pos_for(&work.pieces[pi], split_order[1].1)?;
            }
        }
        ensure_vertex_at(&mut work, pi, cur_other, split_order[1].1)?;

        let v_from = find_vertex(&work.pieces[pi], from_world).ok_or("Could not locate start endpoint after split")?;
        let v_to = find_vertex(&work.pieces[pi], to_world).ok_or("Could not locate end endpoint after split")?;
        let verts = walk_vertices(&work.pieces[pi], v_from, v_to)?;
        if verts.len() < 2 {
            return Err("Span covers no segments");
        }

        let before_deform = work.clone();

        // Materialize handles on every vertex of the span so neighboring spans
        // keep their exact curves untouched.
        for &v in &verts {
            work.pieces[pi].materialize_handles(v);
        }

        let piece = &mut work.pieces[pi];
        let base_pts = piece.points.clone();
        let k = verts.len() - 1;

        // Cumulative arc-length fractions along the original span.
        let seg_lens: Vec<f64> = verts[..k].iter().map(|&v| polyline_length(&piece.sub_segment(v, 0.0, 1.0))).collect();
        let total_l0: f64 = seg_lens.iter().sum();
        let mut u = Vec::with_capacity(verts.len());
        let mut acc = 0.0;
        u.push(0.0);
        for &l in &seg_lens {
            acc += l;
            u.push((acc / total_l0.max(1e-9)).clamp(0.0, 1.0));
        }

        // Outward/bulge normal perpendicular to the chord.
        let a_pos = base_pts[v_from].pos;
        let b_pos = base_pts[v_to].pos;
        let chord = b_pos - a_pos;
        let t_hat = chord * (1.0 / chord.length());
        let left_n = Vec2::new(-t_hat.y, t_hat.x);
        // Pick the side the curve already bows toward; if straight, pick outward normal.
        let mut signed_bow = 0.0;
        let mut samples = 0usize;
        for &v in &verts[..k] {
            for step in 1..=4 {
                let q = piece.eval_segment(v, step as f64 / 5.0);
                signed_bow += (q - a_pos).dot(left_n);
                samples += 1;
            }
        }
        let avg_bow = if samples > 0 { signed_bow / samples as f64 } else { 0.0 };
        let global_n = if avg_bow.abs() > 0.25 {
            if avg_bow > 0.0 { left_n } else { left_n * -1.0 }
        } else {
            let mid_seg = verts[k / 2];
            let out_n = piece.outward_normal(OutlinePos::new(mid_seg, 0.5));
            if out_n.dot(left_n) >= 0.0 { left_n } else { left_n * -1.0 }
        };

        // Precompute local normals for interior vertices, aligned coherently with `global_n`.
        let mut local_n = vec![global_n; verts.len()];
        for j in 1..k {
            let prev = base_pts[verts[j - 1]].pos;
            let next = base_pts[verts[j + 1]].pos;
            let d = next - prev;
            let len = d.length();
            if len > 1e-6 {
                let mut n = Vec2::new(-d.y / len, d.x / len);
                if n.dot(global_n) < 0.0 {
                    n = n * -1.0;
                }
                local_n[j] = n;
            }
        }

        // Effective base handles for each span segment (straight segments use chord/3).
        let base_seg_handles: Vec<(Vec2, Vec2)> = (0..k)
            .map(|s| {
                let (va, vb) = (verts[s], verts[s + 1]);
                let d = base_pts[vb].pos - base_pts[va].pos;
                if base_pts[va].handle_out.is_none() && base_pts[vb].handle_in.is_none() {
                    (d * (1.0 / 3.0), d * (-1.0 / 3.0))
                } else {
                    (
                        base_pts[va].handle_out.unwrap_or_default(),
                        base_pts[vb].handle_in.unwrap_or_default(),
                    )
                }
            })
            .collect();

        let span_len = |p: &Piece| -> f64 {
            (0..k).map(|s| polyline_length(&p.sub_segment(verts[s], 0.0, 1.0))).sum()
        };

        if target_len < total_l0 {
            // Shorten by smoothly pulling interior points and handles toward the straight chord.
            let apply = |p: &mut Piece, t: f64| {
                p.points.clone_from(&base_pts);
                let straight_pos: Vec<Vec2> = (0..=k).map(|j| a_pos.lerp(b_pos, u[j])).collect();
                for j in 1..k {
                    p.points[verts[j]].pos = base_pts[verts[j]].pos.lerp(straight_pos[j], t);
                }
                for s in 0..k {
                    let (va, vb) = (verts[s], verts[s + 1]);
                    let d_straight = straight_pos[s + 1] - straight_pos[s];
                    let (h_out0, h_in0) = base_seg_handles[s];
                    let h_out = h_out0.lerp(d_straight * (1.0 / 3.0), t);
                    let h_in = h_in0.lerp(d_straight * (-1.0 / 3.0), t);
                    p.points[va].handle_out = Some(h_out);
                    p.points[vb].handle_in = Some(h_in);
                }
            };
            let (mut lo, mut hi) = (0.0f64, 1.0f64);
            for _ in 0..55 {
                let mid = 0.5 * (lo + hi);
                apply(piece, mid);
                let len = span_len(piece);
                if (len - target_len).abs() < 1e-6 {
                    break;
                }
                if len > target_len {
                    lo = mid;
                } else {
                    hi = mid;
                }
            }
        } else {
            // Lengthen by bowing interior points/handles smoothly outward along the bell weight.
            let apply = |p: &mut Piece, alpha: f64| {
                p.points.clone_from(&base_pts);
                if k == 1 {
                    let (va, vb) = (verts[0], verts[1]);
                    let (h_out0, h_in0) = base_seg_handles[0];
                    p.points[va].handle_out = Some(h_out0 + global_n * alpha);
                    p.points[vb].handle_in = Some(h_in0 + global_n * alpha);
                    return;
                }
                for j in 1..k {
                    let w = (PI * u[j]).sin();
                    p.points[verts[j]].pos = base_pts[verts[j]].pos + local_n[j] * (alpha * w);
                }
                for s in 0..k {
                    let (va, vb) = (verts[s], verts[s + 1]);
                    let old_d = base_pts[vb].pos - base_pts[va].pos;
                    let new_d = p.points[vb].pos - p.points[va].pos;
                    let (h_out0, h_in0) = base_seg_handles[s];
                    p.points[va].handle_out = Some(similarity_map(h_out0, old_d, new_d));
                    p.points[vb].handle_in = Some(similarity_map(h_in0, old_d, new_d));
                }
            };
            let mut lo = 0.0f64;
            let mut hi = (target_len - total_l0).max(1.0);
            for _ in 0..32 {
                apply(piece, hi);
                if span_len(piece) >= target_len {
                    break;
                }
                hi *= 2.0;
            }
            apply(piece, hi);
            if span_len(piece) < target_len - 1e-3 {
                return Err("Could not reach target length with fixed endpoints");
            }
            for _ in 0..55 {
                let mid = 0.5 * (lo + hi);
                apply(piece, mid);
                let len = span_len(piece);
                if (len - target_len).abs() < 1e-6 {
                    break;
                }
                if len < target_len {
                    lo = mid;
                } else {
                    hi = mid;
                }
            }
        }

        let focus = verts[verts.len() / 2];
        work.mirror_changes(&before_deform, Some((pi, focus)));
        work.follow_anchors(&before_deform);

        let updated_start = work.pieces[pi].point_pos(v_from);
        let updated_end = work.pieces[pi].point_pos(v_to);
        let updated = if span.forward {
            EdgeSpan { start: updated_start, end: updated_end, ..span }
        } else {
            EdgeSpan { start: updated_end, end: updated_start, ..span }
        };

        *self = work;
        Ok(updated)
    }
}

impl EdgeSpan {
    /// This outline span on `pieces` after points were added to its outline
    /// (its ends found again where they were in `before`).
    pub fn refound(&self, before: &[Piece], pieces: &[Piece]) -> Option<EdgeSpan> {
        if self.line.is_some() {
            return Some(*self);
        }
        let (old, now) = (before.get(self.piece)?, pieces.get(self.piece)?);
        let find = |pos: OutlinePos| {
            let at = old.eval_pos(pos);
            let (seg, t, _, d) = now.closest_on_outline(at)?;
            (d < 1e-3).then(|| OutlinePos::new(seg, t))
        };
        Some(EdgeSpan { start: find(self.start)?, end: find(self.end)?, ..*self })
    }
}

impl Pattern {
    /// Adjust span `index` of `walk` on edge `side` (0 for `a`, 1 for `b`)
    /// to `target` mm with [`Pattern::adjust_span_length_fixed_ends`], and
    /// return the walk's two edges on the edited outlines, to walk again.
    pub fn adjust_walk_span(&mut self, walk: &EdgeWalk, index: usize, side: usize, target: f64) -> Result<(EdgeSpan, EdgeSpan), String> {
        let span = walk.spans.get(index).ok_or("no such span")?;
        let sub = if side == 0 { span.a } else { span.b };
        let before = self.pieces.clone();
        self.adjust_span_length_fixed_ends(sub, target)?;
        let refind = |e: EdgeSpan| e.refound(&before, &self.pieces).ok_or_else(|| "lost the edge after adjusting it".to_string());
        Ok((refind(walk.a)?, refind(walk.b)?))
    }
}

/// Apply the 2D similarity transform mapping `old_d` to `new_d` to vector `v`.
fn similarity_map(v: Vec2, old_d: Vec2, new_d: Vec2) -> Vec2 {
    let old_len2 = old_d.dot(old_d);
    if old_len2 < 1e-12 {
        return v;
    }
    // Complex ratio q = new_d / old_d = (rx, ry).
    let rx = (new_d.x * old_d.x + new_d.y * old_d.y) / old_len2;
    let ry = (new_d.y * old_d.x - new_d.x * old_d.y) / old_len2;
    Vec2::new(v.x * rx - v.y * ry, v.x * ry + v.y * rx)
}

fn find_vertex(piece: &Piece, world: Vec2) -> Option<usize> {
    piece
        .points
        .iter()
        .enumerate()
        .map(|(i, p)| (i, (p.pos - world).length()))
        .filter(|&(_, d)| d <= VERTEX_EPS)
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(i, _)| i)
}

fn exact_pos_for(piece: &Piece, world: Vec2) -> Result<OutlinePos, &'static str> {
    let (seg, approx_t, _, _) = piece.closest_on_outline(world).ok_or("Piece has no outline")?;
    // Refine `t` on `seg` by ternary search so curved segments land within ~1e-12 mm.
    let d = |t: f64| (piece.eval_segment(seg, t) - world).length();
    let step = 1.0 / 32.0;
    let (mut lo, mut hi) = ((approx_t - step).max(0.0), (approx_t + step).min(1.0));
    for _ in 0..60 {
        let a = lo + (hi - lo) / 3.0;
        let b = hi - (hi - lo) / 3.0;
        if d(a) < d(b) { hi = b } else { lo = a }
    }
    Ok(OutlinePos::new(seg, 0.5 * (lo + hi)))
}

fn ensure_vertex_at(pattern: &mut Pattern, piece: usize, pos: OutlinePos, world: Vec2) -> Result<bool, &'static str> {
    if find_vertex(&pattern.pieces[piece], world).is_some() {
        return Ok(false);
    }
    let seg_len = pattern.pieces[piece].segment_length(pos.seg);
    let dist_start = polyline_length(&pattern.pieces[piece].sub_segment(pos.seg, 0.0, pos.t));
    if dist_start <= VERTEX_EPS || (seg_len - dist_start) <= VERTEX_EPS {
        return Ok(false);
    }
    pattern.insert_point(piece, pos.seg, pos.t);
    Ok(true)
}

/// Ordered vertices walking forward from `v_from` to `v_to` along `piece`.
fn walk_vertices(piece: &Piece, v_from: usize, v_to: usize) -> Result<Vec<usize>, &'static str> {
    let n = piece.points.len();
    let mut out = vec![v_from];
    let mut cur = v_from;
    for _ in 0..n {
        let Some(next) = piece.next(cur) else {
            return Err("Span does not connect along this open outline");
        };
        out.push(next);
        if next == v_to {
            return Ok(out);
        }
        cur = next;
    }
    Err("Span endpoints did not connect along outline")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Notch, Point, PointKind};

    fn rect(name: &str, x: f64, w: f64, h: f64) -> Piece {
        let mut p = Piece::new(name);
        for (px, py) in [(x, 0.0), (x + w, 0.0), (x + w, h), (x, h)] {
            p.points.push(Point::turn(Vec2::new(px, py)));
        }
        p.closed = true;
        p
    }

    #[test]
    fn walk_pairs_notches_and_reports_per_span_deltas() {
        // Piece A right edge: 300mm tall with notches at 100mm and 200mm.
        // Piece B left edge: 320mm tall with notches at 110mm and 210mm.
        // Middle span (crown) matches (100 vs 100); outer spans differ by -10mm each!
        let mut a = rect("Back", 0.0, 100.0, 300.0);
        a.notches.push(Notch { at: OutlinePos::new(1, 1.0 / 3.0) });
        a.notches.push(Notch { at: OutlinePos::new(1, 2.0 / 3.0) });

        let mut b = rect("Front", 200.0, 100.0, 320.0);
        // Segment 3 runs down from (200, 320) to (200, 0).
        // y = 110 is at t = (320 - 110) / 320 = 210/320; y = 210 is at t = 110/320.
        b.notches.push(Notch { at: OutlinePos::new(3, 110.0 / 320.0) });
        b.notches.push(Notch { at: OutlinePos::new(3, 210.0 / 320.0) });

        let pat = Pattern { pieces: vec![a, b], ..Pattern::default() };
        let ea = EdgeSpan { piece: 0, line: None, start: OutlinePos::new(1, 0.0), end: OutlinePos::new(1, 1.0), forward: true };
        let eb = EdgeSpan { piece: 1, line: None, start: OutlinePos::new(3, 1.0), end: OutlinePos::new(3, 0.0), forward: false };

        let walk = pat.walk_edges(ea, eb, None, &[true, false, false], 1.0);
        assert_eq!(walk.pairs.len(), 2);
        assert_eq!(walk.spans.len(), 3);
        assert!(walk.unpaired_a.is_empty() && walk.unpaired_b.is_empty());

        // Span 0: 100 vs 110 -> delta -10, marked as ease.
        assert!((walk.spans[0].delta + 10.0).abs() < 1e-6);
        assert!(!walk.spans[0].within_tolerance);
        assert!(walk.spans[0].ease);

        // Span 1 (crown): 100 vs 100 -> matches!
        assert!(walk.spans[1].delta.abs() < 1e-6);
        assert!(walk.spans[1].within_tolerance);

        // Span 2: 100 vs 110 -> delta -10, not ease.
        assert!((walk.spans[2].delta + 10.0).abs() < 1e-6);
        assert!(!walk.spans[2].ease);

        // Sewing the walk carries ease flags and suppresses warning on the eased span only.
        let mut pat = pat;
        let created = pat.sew_walked(&walk);
        assert_eq!(created, [0, 1, 2]);
        assert!(pat.seams[0].ease);
        assert!(!pat.seams[1].ease);
        assert!(!pat.seams[2].ease);

        let warnings = pat.check(1.0, |v| format!("{v:.1} mm"));
        let seam_warns: Vec<_> = warnings.iter().filter(|n| matches!(n.about, crate::annotate::About::Seam(_))).collect();
        // Only seam 2 (index 2) warns; seam 0 is intentional ease and seam 1 matches!
        assert_eq!(seam_warns.len(), 1);
        assert_eq!(seam_warns[0].about, crate::annotate::About::Seam(2));
    }

    #[test]
    fn adjust_span_keeps_endpoints_and_neighboring_spans_fixed() {
        // Curved arch with 3 spans delimited by notches.
        let mut p = Piece::new("Hood");
        p.points = vec![
            Point::turn(Vec2::new(0.0, 0.0)),
            Point { pos: Vec2::new(50.0, 20.0), kind: PointKind::Curve, ..Point::default() },
            Point { pos: Vec2::new(100.0, 30.0), kind: PointKind::Curve, ..Point::default() },
            Point { pos: Vec2::new(150.0, 20.0), kind: PointKind::Curve, ..Point::default() },
            Point::turn(Vec2::new(200.0, 0.0)),
            Point::turn(Vec2::new(200.0, -80.0)),
            Point::turn(Vec2::new(0.0, -80.0)),
        ];
        p.closed = true;
        // Two notches inside segments 1 and 2.
        p.notches.push(Notch { at: OutlinePos::new(1, 0.4) });
        p.notches.push(Notch { at: OutlinePos::new(2, 0.6) });

        let mut pat = Pattern { pieces: vec![p], ..Pattern::default() };
        let full = EdgeSpan { piece: 0, line: None, start: OutlinePos::new(0, 0.0), end: OutlinePos::new(4, 0.0), forward: true };
        let notches = full.interior_notches(&pat.pieces);
        let span0 = EdgeSpan { start: full.start, end: notches[0].at, ..full };
        let span1 = EdgeSpan { start: notches[0].at, end: notches[1].at, ..full };
        let span2 = EdgeSpan { start: notches[1].at, end: full.end, ..full };

        let n0_pos = notches[0].pos;
        let n1_pos = notches[1].pos;
        let p0_pos = pat.pieces[0].points[0].pos;
        let l0_before = span0.length(&pat.pieces);
        let l1_before = span1.length(&pat.pieces);
        let l2_before = span2.length(&pat.pieces);

        // Lengthen span0 by +8 mm with fixed endpoints.
        let target_long = l0_before + 8.0;
        let updated = pat.adjust_span_length_fixed_ends(span0, target_long).unwrap();
        assert!((updated.length(&pat.pieces) - target_long).abs() < 1e-3);
        // Endpoints did not move!
        assert!((pat.pieces[0].eval_pos(updated.start) - p0_pos).length() < 1e-6);
        assert!((pat.pieces[0].eval_pos(updated.end) - n0_pos).length() < 1e-6);
        // Crown (span1) and span2 kept their exact original lengths!
        let new_n0 = pat.pieces[0].notches[0].at;
        let new_n1 = pat.pieces[0].notches[1].at;
        let new_end = pat.pieces[0].point_pos(find_vertex(&pat.pieces[0], Vec2::new(200.0, 0.0)).unwrap());
        let l1_after = EdgeSpan { start: new_n0, end: new_n1, ..full }.length(&pat.pieces);
        let l2_after = EdgeSpan { start: new_n1, end: new_end, ..full }.length(&pat.pieces);
        assert!((l1_after - l1_before).abs() < 1e-4, "crown moved: {l1_before} -> {l1_after}");
        assert!((l2_after - l2_before).abs() < 1e-4, "span2 moved: {l2_before} -> {l2_after}");
        assert!((pat.pieces[0].eval_pos(new_n1) - n1_pos).length() < 1e-6);

        // Now shorten span0 back by -5 mm.
        let target_short = target_long - 5.0;
        let updated2 = pat.adjust_span_length_fixed_ends(updated, target_short).unwrap();
        assert!((updated2.length(&pat.pieces) - target_short).abs() < 1e-3);

        // Shorter than chord distance is rejected cleanly.
        let chord = (n0_pos - p0_pos).length();
        assert!(pat.adjust_span_length_fixed_ends(updated2, chord - 5.0).is_err());
    }

    #[test]
    fn adjust_single_straight_segment_bows_outward_to_target_length() {
        let mut pat = Pattern { pieces: vec![rect("Panel", 0.0, 100.0, 100.0)], ..Pattern::default() };
        let span = EdgeSpan { piece: 0, line: None, start: OutlinePos::new(1, 0.0), end: OutlinePos::new(2, 0.0), forward: true };
        let updated = pat.adjust_span_length_fixed_ends(span, 112.0).unwrap();
        assert!((updated.length(&pat.pieces) - 112.0).abs() < 1e-3);
        assert_eq!(pat.pieces[0].points[1].pos, Vec2::new(100.0, 0.0));
        assert_eq!(pat.pieces[0].points[2].pos, Vec2::new(100.0, 100.0));
        // Neighboring edges stay 100mm.
        assert!((pat.pieces[0].segment_length(0) - 100.0).abs() < 1e-6);
        assert!((pat.pieces[0].segment_length(2) - 100.0).abs() < 1e-6);
    }

    #[test]
    fn cozy_bopeep_hood_walk_matches_crown_and_adjusts_strap_span() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../patterns/CozyBopeepbySoftySupply/Cozy Bopeep by Softy Supply/Cozy Bopeep - Size B - Small Visor Assembly.json"
        );
        let Ok(json) = std::fs::read_to_string(path) else {
            return; // Pattern file not present in CI checkout
        };
        let mut pat: Pattern = serde_json::from_str(&json).unwrap();
        // Piece 0: A · Back Hood — Main (hood curve seg 0..18 forward)
        // Piece 2: B · Front Hood — Main (hood curve seg 0..8 backward, i.e. seg 0 -> 23 -> ... -> 8)
        let back = EdgeSpan { piece: 0, line: None, start: OutlinePos::new(0, 0.0), end: OutlinePos::new(18, 0.0), forward: true };
        let front = EdgeSpan { piece: 2, line: None, start: OutlinePos::new(0, 0.0), end: OutlinePos::new(8, 0.0), forward: false };
        let walk = pat.walk_edges(back, front, None, &[], 1.0);
        assert_eq!(walk.pairs.len(), 2, "both hood curves have 2 notches");
        assert_eq!(walk.spans.len(), 3, "3 spans: left strap, crown, right strap");
        let crown_before = walk.spans[1].length_a;

        // Adjust span 0 of Back Hood to match Front Hood's span 0 length!
        let target = walk.spans[0].length_b;
        let (back_now, front_now) = pat.adjust_walk_span(&walk, 0, 0, target).unwrap();

        // Re-walk: span 0 now matches within tolerance and crown stayed unchanged!
        let walk_after = pat.walk_edges(back_now, front_now, None, &[], 1.0);
        assert!(walk_after.spans[0].within_tolerance, "span 0 delta {}", walk_after.spans[0].delta);
        assert!((walk_after.spans[1].length_a - crown_before).abs() < 1e-3, "crown unchanged");
    }
}
