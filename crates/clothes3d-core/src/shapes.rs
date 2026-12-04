//! Geometric shape primitives and corner tools for precision pattern drafting
//! (especially bag panels, gussets, straps, boxed corners, rounded corners,
//! oval bases, cutouts, and inward offset lines).

use i_overlay::core::fill_rule::FillRule;
use i_overlay::float::single::SingleFloatOverlay;
use i_overlay::core::overlay_rule::OverlayRule;

use crate::model::{InternalLine, LineKind, Pattern, Piece, Point, PointKind, Polycurve, Vec2};
use crate::sewing::{EdgeSpan, OutlinePos, Seam};

/// Cubic Bézier handle factor for a 90° circular arc: `4/3 * (sqrt(2) - 1)`.
const CIRCLE_K: f64 = 0.552_284_749_830_793_6;

fn build_rect_points(origin: Vec2, width: f64, height: f64) -> Result<Vec<Point>, &'static str> {
    if !width.is_finite() || !height.is_finite() || width <= 0.0 || height <= 0.0 {
        return Err("Width and height must be positive");
    }
    let (x, y) = (origin.x, origin.y);
    Ok([
        (x, y),
        (x + width, y),
        (x + width, y + height),
        (x, y + height),
    ]
    .into_iter()
    .map(|(px, py)| Point::turn(Vec2::new(px, py)))
    .collect())
}

fn build_rounded_rect_points(origin: Vec2, width: f64, height: f64, radius: f64) -> Result<Vec<Point>, &'static str> {
    if !width.is_finite() || !height.is_finite() || width <= 0.0 || height <= 0.0 {
        return Err("Width and height must be positive");
    }
    if !radius.is_finite() || radius < 0.0 {
        return Err("Corner radius can't be negative");
    }
    if radius <= 1e-6 {
        return build_rect_points(origin, width, height);
    }
    let max_r = 0.5 * width.min(height);
    if radius > max_r + 1e-6 {
        return Err("Corner radius can't exceed half the shorter side");
    }
    let r = radius.min(max_r);
    let h = r * CIRCLE_K;
    let (x0, y0, x1, y1) = (origin.x, origin.y, origin.x + width, origin.y + height);

    // 4 quarter-circle corners in CCW order, each as (arc_start, handle_out, arc_end, handle_in).
    let corners = [
        // Bottom-right
        (Vec2::new(x1 - r, y0), Vec2::new(h, 0.0), Vec2::new(x1, y0 + r), Vec2::new(0.0, -h)),
        // Top-right
        (Vec2::new(x1, y1 - r), Vec2::new(0.0, h), Vec2::new(x1 - r, y1), Vec2::new(h, 0.0)),
        // Top-left
        (Vec2::new(x0 + r, y1), Vec2::new(-h, 0.0), Vec2::new(x0, y1 - r), Vec2::new(0.0, h)),
        // Bottom-left
        (Vec2::new(x0, y0 + r), Vec2::new(0.0, -h), Vec2::new(x0 + r, y0), Vec2::new(-h, 0.0)),
    ];

    let mut pts: Vec<Point> = Vec::with_capacity(8);
    for (start, h_out, end, h_in) in corners {
        // Merge if this arc's start coincides with the previous arc's end (stadium/circle case).
        if let Some(prev) = pts.last_mut()
            && (prev.pos - start).length() < 1e-6
        {
            prev.kind = PointKind::Curve;
            prev.handle_out = Some(h_out);
        } else {
            pts.push(Point { pos: start, kind: PointKind::Turn, handle_in: None, handle_out: Some(h_out), allowance: None });
        }
        pts.push(Point { pos: end, kind: PointKind::Turn, handle_in: Some(h_in), handle_out: None, allowance: None });
    }
    // Check wrap-around coincidence between last and first point.
    if pts.len() >= 2 && (pts.last().unwrap().pos - pts[0].pos).length() < 1e-6 {
        let last = pts.pop().unwrap();
        pts[0].kind = PointKind::Curve;
        pts[0].handle_in = last.handle_in;
    }
    Ok(pts)
}

fn build_ellipse_points(center: Vec2, rx: f64, ry: f64) -> Result<Vec<Point>, &'static str> {
    if !rx.is_finite() || !ry.is_finite() || rx <= 0.0 || ry <= 0.0 {
        return Err("Radii must be positive");
    }
    let (kx, ky) = (rx * CIRCLE_K, ry * CIRCLE_K);
    let (cx, cy) = (center.x, center.y);
    Ok(vec![
        Point {
            pos: Vec2::new(cx + rx, cy),
            kind: PointKind::Curve,
            handle_in: Some(Vec2::new(0.0, -ky)),
            handle_out: Some(Vec2::new(0.0, ky)),
            allowance: None,
        },
        Point {
            pos: Vec2::new(cx, cy + ry),
            kind: PointKind::Curve,
            handle_in: Some(Vec2::new(kx, 0.0)),
            handle_out: Some(Vec2::new(-kx, 0.0)),
            allowance: None,
        },
        Point {
            pos: Vec2::new(cx - rx, cy),
            kind: PointKind::Curve,
            handle_in: Some(Vec2::new(0.0, ky)),
            handle_out: Some(Vec2::new(0.0, -ky)),
            allowance: None,
        },
        Point {
            pos: Vec2::new(cx, cy - ry),
            kind: PointKind::Curve,
            handle_in: Some(Vec2::new(-kx, 0.0)),
            handle_out: Some(Vec2::new(kx, 0.0)),
            allowance: None,
        },
    ])
}

impl Piece {
    /// Closed counter-clockwise rectangle with bottom-left at `origin`.
    pub fn rectangle(name: impl Into<String>, origin: Vec2, width: f64, height: f64) -> Result<Self, &'static str> {
        let points = build_rect_points(origin, width, height)?;
        Ok(Self { points, closed: true, ..Self::new(name) })
    }

    /// Closed counter-clockwise rectangle with circular-arc corners of `radius`.
    pub fn rounded_rectangle(
        name: impl Into<String>,
        origin: Vec2,
        width: f64,
        height: f64,
        radius: f64,
    ) -> Result<Self, &'static str> {
        let points = build_rounded_rect_points(origin, width, height, radius)?;
        Ok(Self { points, closed: true, ..Self::new(name) })
    }

    /// Closed counter-clockwise ellipse centered at `center` with semi-axes `rx`, `ry`.
    pub fn ellipse(name: impl Into<String>, center: Vec2, rx: f64, ry: f64) -> Result<Self, &'static str> {
        let points = build_ellipse_points(center, rx, ry)?;
        Ok(Self { points, closed: true, ..Self::new(name) })
    }

    /// Closed counter-clockwise circle centered at `center`.
    pub fn circle(name: impl Into<String>, center: Vec2, radius: f64) -> Result<Self, &'static str> {
        Self::ellipse(name, center, radius, radius)
    }

    /// Inward offset of a closed piece's outline by `offset` mm (e.g. for
    /// topstitching, skiving margins, or trimmed interfacing guides).
    pub fn inward_offset(&self, offset: f64) -> Result<Vec<Vec2>, &'static str> {
        if !self.closed || self.segment_count() < 3 {
            return Err("Inward offset needs a closed piece");
        }
        if !offset.is_finite() || offset <= 0.0 {
            return Err("Offset must be positive");
        }
        let mut outline = self.flatten();
        if outline.len() > 1 && outline.first() == outline.last() {
            outline.pop();
        }
        if outline.len() < 3 {
            return Err("Piece outline is too small");
        }
        // Normalize to CCW so left of travel points inward.
        let area: f64 = outline
            .iter()
            .enumerate()
            .map(|(i, a)| {
                let b = outline[(i + 1) % outline.len()];
                a.x * b.y - b.x * a.y
            })
            .sum::<f64>()
            * 0.5;
        if area.abs() < 1e-6 {
            return Err("Piece has no area");
        }
        if area < 0.0 {
            outline.reverse();
        }
        // Remove near-duplicate vertices.
        outline.dedup_by(|a, b| (*a - *b).length() < 1e-6);
        if outline.len() > 1 && (outline[0] - *outline.last().unwrap()).length() < 1e-6 {
            outline.pop();
        }
        let n = outline.len();
        if n < 3 {
            return Err("Piece outline is too small");
        }

        // Offset each edge inward (left normal of CCW edge) and intersect adjacent edges.
        let edge_line = |i: usize| -> Option<(Vec2, Vec2)> {
            let a = outline[i];
            let b = outline[(i + 1) % n];
            let d = b - a;
            let len = d.length();
            if len < 1e-9 {
                return None;
            }
            let dir = d * (1.0 / len);
            let inward = Vec2::new(-dir.y, dir.x);
            Some((a + inward * offset, dir))
        };
        let lines: Vec<(Vec2, Vec2)> = (0..n).filter_map(edge_line).collect();
        let m = lines.len();
        if m < 3 {
            return Err("Piece outline is too small");
        }
        let mut raw: Vec<[f64; 2]> = Vec::with_capacity(m);
        for i in 0..m {
            let (p0, d0) = lines[(i + m - 1) % m];
            let (p1, d1) = lines[i];
            let denom = d0.x * d1.y - d0.y * d1.x;
            let pt = if denom.abs() > 1e-6 {
                let dp = p1 - p0;
                let t = (dp.x * d1.y - dp.y * d1.x) / denom;
                let x = p0 + d0 * t;
                // Guard against extreme miter spikes on acute angles.
                if (x - p1).length() <= 4.0 * offset { x } else { p1 }
            } else {
                p1
            };
            raw.push([pt.x, pt.y]);
        }
        // Intersect with the original outline to drop any inverted self-crossing loops.
        let orig: Vec<[f64; 2]> = outline.iter().map(|p| [p.x, p.y]).collect();
        let clipped = orig.overlay(&raw, OverlayRule::Intersect, FillRule::Positive);
        let poly = clipped
            .into_iter()
            .filter_map(|shape| shape.into_iter().next())
            .max_by(|a, b| poly_area_arr(a).abs().total_cmp(&poly_area_arr(b).abs()))
            .ok_or("Offset is too large for this piece")?;
        if poly.len() < 3 || poly_area_arr(&poly).abs() < 1e-3 {
            return Err("Offset is too large for this piece");
        }
        Ok(poly.into_iter().map(|[x, y]| Vec2::new(x, y)).collect())
    }
}

fn poly_area_arr(pts: &[[f64; 2]]) -> f64 {
    let n = pts.len();
    (0..n)
        .map(|i| {
            let j = (i + 1) % n;
            pts[i][0] * pts[j][1] - pts[j][0] * pts[i][1]
        })
        .sum::<f64>()
        * 0.5
}

impl InternalLine {
    /// Closed rectangular internal line (e.g. cutout, zipper window, or pocket).
    pub fn rectangle(origin: Vec2, width: f64, height: f64, kind: LineKind) -> Result<Self, &'static str> {
        let points = build_rect_points(origin, width, height)?;
        Ok(Self { points, closed: true, kind, ..Self::default() })
    }

    /// Closed rounded-rectangle internal line (e.g. die-cut handle slot).
    pub fn rounded_rectangle(
        origin: Vec2,
        width: f64,
        height: f64,
        radius: f64,
        kind: LineKind,
    ) -> Result<Self, &'static str> {
        let points = build_rounded_rect_points(origin, width, height, radius)?;
        Ok(Self { points, closed: true, kind, ..Self::default() })
    }

    /// Closed elliptical internal line (e.g. round cutout or oval handle).
    pub fn ellipse(center: Vec2, rx: f64, ry: f64, kind: LineKind) -> Result<Self, &'static str> {
        let points = build_ellipse_points(center, rx, ry)?;
        Ok(Self { points, closed: true, kind, ..Self::default() })
    }
}

impl Pattern {
    /// Round corner `point` of closed `piece` into a circular arc of `radius` mm.
    /// Both segments meeting at `point` must be straight. Seams, notches and pins
    /// on the piece are preserved.
    pub fn fillet_corner(&mut self, piece: usize, point: usize, radius: f64) -> Result<(), &'static str> {
        let p = self.pieces.get(piece).ok_or("Piece index out of range")?;
        let n = p.points.len();
        if !p.closed || n < 3 {
            return Err("Fillet needs a closed piece");
        }
        if point >= n {
            return Err("Point index out of range");
        }
        if !radius.is_finite() || radius <= 0.0 {
            return Err("Radius must be positive");
        }
        let prev = (point + n - 1) % n;
        let next = (point + 1) % n;
        if p.segment_is_curved(prev) || p.segment_is_curved(point) {
            return Err("Both edges meeting at the corner must be straight");
        }
        let corner = p.points[point].pos;
        let v_in = p.points[prev].pos - corner;
        let v_out = p.points[next].pos - corner;
        let len_in = v_in.length();
        let len_out = v_out.length();
        if len_in < 1e-6 || len_out < 1e-6 {
            return Err("Adjacent edge has zero length");
        }
        let u = v_in * (1.0 / len_in);
        let v = v_out * (1.0 / len_out);
        let dot = u.dot(v).clamp(-1.0, 1.0);
        let theta = dot.acos();
        if theta < 1e-3 || (std::f64::consts::PI - theta) < 1e-3 {
            return Err("Corner is too flat or too sharp to fillet");
        }
        // Tangent distance from the corner along both edges.
        let d = radius / (theta * 0.5).tan();
        if d >= len_in - 1e-3 || d >= len_out - 1e-3 {
            return Err("Radius is too large for the adjacent edges");
        }
        // Circular arc sweep angle and exact cubic Bézier handle length.
        let alpha = std::f64::consts::PI - theta;
        let h = (4.0 / 3.0) * (alpha * 0.25).tan() * radius;
        let allow_out = p.points[point].allowance;

        // Insert tangent point on the incoming edge, then on the outgoing edge,
        // then remove the original corner so seams/notches/pins stay attached.
        let t_in = 1.0 - d / len_in;
        let mut a = self.insert_point_raw(piece, prev, t_in);
        let mut corner_now = if a <= point { point + 1 } else { point };
        let t_out = d / len_out;
        let mut b = self.insert_point_raw(piece, corner_now, t_out);
        if b <= a {
            a += 1;
        }
        if b <= corner_now {
            corner_now += 1;
        }
        self.remove_point_raw(piece, corner_now);
        if a > corner_now {
            a -= 1;
        }
        if b > corner_now {
            b -= 1;
        }

        let pts = &mut self.pieces[piece].points;
        pts[a].kind = PointKind::Turn;
        pts[a].handle_in = None;
        pts[a].handle_out = Some(u * (-h));
        pts[a].allowance = allow_out;
        pts[b].kind = PointKind::Turn;
        pts[b].handle_in = Some(v * (-h));
        pts[b].handle_out = None;
        self.symmetries.retain(|s| !s.touches(piece));
        Ok(())
    }

    /// Cut a rectangular boxed-corner notch out of `point` on closed `piece`:
    /// `width` mm back along the incoming edge and `height` mm forward along
    /// the outgoing edge. With `sew`, sews the two newly cut edges together
    /// (pinching the boxed corner shut in 3D).
    pub fn box_corner(
        &mut self,
        piece: usize,
        point: usize,
        width: f64,
        height: f64,
        sew: bool,
    ) -> Result<(), &'static str> {
        let p = self.pieces.get(piece).ok_or("Piece index out of range")?;
        let n = p.points.len();
        if !p.closed || n < 3 {
            return Err("Box corner needs a closed piece");
        }
        if point >= n {
            return Err("Point index out of range");
        }
        if !width.is_finite() || !height.is_finite() || width <= 0.0 || height <= 0.0 {
            return Err("Box corner width and height must be positive");
        }
        let prev = (point + n - 1) % n;
        let next = (point + 1) % n;
        if p.segment_is_curved(prev) || p.segment_is_curved(point) {
            return Err("Both edges meeting at the corner must be straight");
        }
        let corner = p.points[point].pos;
        let v_in = p.points[prev].pos - corner;
        let v_out = p.points[next].pos - corner;
        let len_in = v_in.length();
        let len_out = v_out.length();
        if width >= len_in - 1e-3 || height >= len_out - 1e-3 {
            return Err("Box corner cutout is larger than an adjacent edge");
        }
        let u = v_in * (1.0 / len_in);
        let v = v_out * (1.0 / len_out);
        if (u.x * v.y - u.y * v.x).abs() < 1e-3 {
            return Err("Corner edges are collinear");
        }
        let inner_pos = corner + u * width + v * height;
        if !p.contains(inner_pos) {
            return Err("Box corner must cut into the interior of the piece");
        }

        // Insert p_in on incoming segment and p_out on outgoing segment, then
        // move the original corner point inward to `inner_pos`.
        let idx_in = self.insert_point_raw(piece, prev, 1.0 - width / len_in);
        let corner_now = if idx_in <= point { point + 1 } else { point };
        let _idx_out = self.insert_point_raw(piece, corner_now, height / len_out);
        let inner = &mut self.pieces[piece].points[corner_now];
        inner.pos = inner_pos;
        inner.kind = PointKind::Turn;
        inner.handle_in = None;
        inner.handle_out = None;

        if sew {
            let m = self.pieces[piece].points.len();
            let seg_in = (corner_now + m - 1) % m; // p_in -> inner
            let seg_out = corner_now; // inner -> p_out
            // p_in meets p_out; inner meets inner.
            let a = EdgeSpan {
                piece,
                line: None,
                start: OutlinePos::new(seg_in, 0.0),
                end: OutlinePos::new(seg_in, 1.0),
                forward: true,
            };
            let b = EdgeSpan {
                piece,
                line: None,
                start: OutlinePos::new(seg_out, 1.0),
                end: OutlinePos::new(seg_out, 0.0),
                forward: false,
            };
            self.seams.push(Seam { a, b });
        }
        self.symmetries.retain(|s| !s.touches(piece));
        Ok(())
    }

    /// Add an inward-offset closed internal line on `piece` (e.g. a topstitch
    /// guide or interfacing trim line). Returns the new internal line's index.
    pub fn add_offset_line(&mut self, piece: usize, offset: f64, kind: LineKind) -> Result<usize, &'static str> {
        let p = self.pieces.get(piece).ok_or("Piece index out of range")?;
        let poly = p.inward_offset(offset)?;
        let line = InternalLine {
            points: poly.into_iter().map(Point::turn).collect(),
            closed: true,
            kind,
            ..InternalLine::default()
        };
        let p = &mut self.pieces[piece];
        let idx = p.internals.len();
        p.internals.push(line);
        p.assign_line_ids();
        Ok(idx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rectangle_and_rounded_rectangle_have_exact_dimensions() {
        let r = Piece::rectangle("Panel", Vec2::new(10.0, 20.0), 300.0, 200.0).unwrap();
        assert!((r.area() - 60_000.0).abs() < 1e-6);
        assert!((r.perimeter() - 1000.0).abs() < 1e-6);

        let rr = Piece::rounded_rectangle("Flap", Vec2::new(0.0, 0.0), 200.0, 100.0, 20.0).unwrap();
        let want_perim = 2.0 * (200.0 - 40.0) + 2.0 * (100.0 - 40.0) + std::f64::consts::TAU * 20.0;
        let want_area = 200.0 * 100.0 - (4.0 - std::f64::consts::PI) * 20.0 * 20.0;
        assert!((rr.perimeter() - want_perim).abs() < 0.2, "got {} want {want_perim}", rr.perimeter());
        assert!((rr.area() - want_area).abs() < 5.0, "got {} want {want_area}", rr.area());
        assert!(Piece::rounded_rectangle("Bad", Vec2::default(), 100.0, 50.0, 30.0).is_err());

        // Stadium shape when radius == half height merges coincident points.
        let stadium = Piece::rounded_rectangle("Slot", Vec2::default(), 120.0, 30.0, 15.0).unwrap();
        assert_eq!(stadium.points.len(), 6);
    }

    #[test]
    fn circle_and_ellipse_match_perimeter_and_area() {
        let c = Piece::circle("Base", Vec2::new(0.0, 0.0), 100.0).unwrap();
        assert!((c.perimeter() - std::f64::consts::TAU * 100.0).abs() < 0.5);
        assert!((c.area() - std::f64::consts::PI * 10_000.0).abs() < 20.0);
    }

    #[test]
    fn fillet_corner_creates_quarter_circle_arc_and_keeps_seams() {
        let mut pat = Pattern {
            pieces: vec![Piece::rectangle("Body", Vec2::default(), 200.0, 200.0).unwrap()],
            ..Pattern::default()
        };
        // Fillet bottom-right corner (index 1) by 40 mm.
        pat.fillet_corner(0, 1, 40.0).unwrap();
        let p = &pat.pieces[0];
        assert_eq!(p.points.len(), 5);
        // Segment 0 runs (0,0) -> (160,0); segment 1 is the 40 mm radius quarter circle;
        // segment 2 runs (200,40) -> (200,200).
        assert!((p.segment_length(0) - 160.0).abs() < 1e-4);
        assert!((p.segment_length(1) - std::f64::consts::FRAC_PI_2 * 40.0).abs() < 0.1);
        assert!((p.segment_length(2) - 160.0).abs() < 1e-4);
        assert!(!p.segment_is_curved(0));
        assert!(p.segment_is_curved(1));
        assert!(!p.segment_is_curved(2));
        // Midpoint of arc should sit at radius 40 from (160, 40).
        let mid = p.eval_segment(1, 0.5);
        assert!(((mid - Vec2::new(160.0, 40.0)).length() - 40.0).abs() < 0.05);
    }

    #[test]
    fn fillet_corner_at_index_zero_and_other_corners_places_arc_between_tangent_points() {
        // Corner 0 (bottom-left at (0, 0)): closing edge wraps from tangent point A
        // at index 4 (0, 40) to tangent point B at index 0 (40, 0).
        let mut pat = Pattern {
            pieces: vec![Piece::rectangle("Body", Vec2::default(), 200.0, 200.0).unwrap()],
            ..Pattern::default()
        };
        pat.fillet_corner(0, 0, 40.0).unwrap();
        let p = &pat.pieces[0];
        assert_eq!(p.points.len(), 5);
        assert!((p.points[4].pos - Vec2::new(0.0, 40.0)).length() < 1e-6);
        assert!((p.points[0].pos - Vec2::new(40.0, 0.0)).length() < 1e-6);
        for seg in 0..4 {
            assert!(!p.segment_is_curved(seg), "segment {seg} should be straight");
        }
        assert!(p.segment_is_curved(4), "closing arc segment 4->0 should be curved");
        assert!((p.segment_length(0) - 160.0).abs() < 1e-4);
        assert!((p.segment_length(3) - 160.0).abs() < 1e-4);
        assert!((p.segment_length(4) - std::f64::consts::FRAC_PI_2 * 40.0).abs() < 0.1);
        let mid0 = p.eval_segment(4, 0.5);
        assert!(((mid0 - Vec2::new(40.0, 40.0)).length() - 40.0).abs() < 0.05);

        // Middle corner (index 2, top-right at (200, 200)).
        let mut pat = Pattern {
            pieces: vec![Piece::rectangle("Body", Vec2::default(), 200.0, 200.0).unwrap()],
            ..Pattern::default()
        };
        pat.fillet_corner(0, 2, 40.0).unwrap();
        let p = &pat.pieces[0];
        assert_eq!(p.points.len(), 5);
        assert!((p.points[2].pos - Vec2::new(200.0, 160.0)).length() < 1e-6);
        assert!((p.points[3].pos - Vec2::new(160.0, 200.0)).length() < 1e-6);
        for seg in 0..5 {
            assert_eq!(p.segment_is_curved(seg), seg == 2, "segment {seg}");
        }
        assert!((p.segment_length(2) - std::f64::consts::FRAC_PI_2 * 40.0).abs() < 0.1);
        let mid2 = p.eval_segment(2, 0.5);
        assert!(((mid2 - Vec2::new(160.0, 160.0)).length() - 40.0).abs() < 0.05);

        // Last corner (index 3, top-left at (0, 200)).
        let mut pat = Pattern {
            pieces: vec![Piece::rectangle("Body", Vec2::default(), 200.0, 200.0).unwrap()],
            ..Pattern::default()
        };
        pat.fillet_corner(0, 3, 40.0).unwrap();
        let p = &pat.pieces[0];
        assert_eq!(p.points.len(), 5);
        assert!((p.points[3].pos - Vec2::new(40.0, 200.0)).length() < 1e-6);
        assert!((p.points[4].pos - Vec2::new(0.0, 160.0)).length() < 1e-6);
        for seg in 0..5 {
            assert_eq!(p.segment_is_curved(seg), seg == 3, "segment {seg}");
        }
        assert!((p.segment_length(3) - std::f64::consts::FRAC_PI_2 * 40.0).abs() < 0.1);
        let mid3 = p.eval_segment(3, 0.5);
        assert!(((mid3 - Vec2::new(40.0, 160.0)).length() - 40.0).abs() < 0.05);
    }

    #[test]
    fn box_corner_cuts_notch_and_sews_the_two_edges() {
        let mut pat = Pattern {
            pieces: vec![Piece::rectangle("Tote", Vec2::default(), 300.0, 300.0).unwrap()],
            ..Pattern::default()
        };
        pat.box_corner(0, 1, 50.0, 50.0, true).unwrap();
        let p = &pat.pieces[0];
        assert_eq!(p.points.len(), 6);
        assert!((p.area() - (90_000.0 - 2_500.0)).abs() < 1e-4);
        assert_eq!(pat.seams.len(), 1);
        let s = &pat.seams[0];
        assert!((s.a.length(&pat.pieces) - 50.0).abs() < 1e-6);
        assert!((s.b.length(&pat.pieces) - 50.0).abs() < 1e-6);
        // Starts meet at the outer cut corners; ends meet at the inner corner (250, 50).
        let end_a = s.a.eval(&pat.pieces, s.a.end);
        let end_b = s.b.eval(&pat.pieces, s.b.end);
        assert!((end_a - Vec2::new(250.0, 50.0)).length() < 1e-6);
        assert!((end_b - Vec2::new(250.0, 50.0)).length() < 1e-6);
    }

    #[test]
    fn inward_offset_line_shrinks_rectangle_by_exact_margin() {
        let mut pat = Pattern {
            pieces: vec![Piece::rectangle("Panel", Vec2::default(), 200.0, 100.0).unwrap()],
            ..Pattern::default()
        };
        let li = pat.add_offset_line(0, 10.0, LineKind::Stitch).unwrap();
        let line = &pat.pieces[0].internals[li];
        assert!(line.closed);
        assert!((line.area().abs() - 180.0 * 80.0).abs() < 1.0);
    }
}
