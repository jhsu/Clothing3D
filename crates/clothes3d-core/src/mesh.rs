//! Simulation meshes: closed pieces triangulated at a target edge length
//! (CLO's "particle distance"), with every seam sampled so its two sides get
//! the same number of vertices, paired up as stitches.
//!
//! Vertex positions are the pattern's own coordinates (mm). They are the
//! cloth's rest shape: a simulator measures stretch against them, and the
//! piece's grain fixes the warp/weft directions in the same space.
//!
//! Each piece's outline is resampled first: turn points stay exact, seams
//! are divided into equal fractions of their length (unequal sides spread
//! the ease evenly), and the rest is filled at the target spacing. The
//! interior is then a constrained Delaunay refinement that never splits the
//! outline, so stitched vertices stay on the outline where seams put them.

use std::collections::HashMap;

use spade::handles::FixedVertexHandle;
use spade::{AngleLimit, ConstrainedDelaunayTriangulation, Point2, RefinementParameters, Triangulation};

use crate::model::{Pattern, Piece, PointKind, Polycurve, Vec2};
use crate::sewing::{EdgeSpan, OutlinePos, SPAN_SAMPLES};

/// Default target edge length (mm), CLO's default particle distance.
pub const DEFAULT_EDGE_LENGTH: f64 = 20.0;

/// Outline samples closer than this fraction of the edge length merge,
/// except two corners.
const MERGE_FRACTION: f64 = 0.3;

/// Smallest angle the interior refinement aims for.
const MIN_ANGLE_DEG: f64 = 28.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MeshOptions {
    /// Target triangle edge length (mm).
    pub edge_length: f64,
}

impl Default for MeshOptions {
    fn default() -> Self {
        Self { edge_length: DEFAULT_EDGE_LENGTH }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MeshError {
    /// Only closed outlines enclose cloth.
    Open,
    /// The outline crosses or touches itself, or has no area.
    Invalid,
}

/// One piece's triangle mesh.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PieceMesh {
    /// Rest positions in pattern coordinates (mm). The outline's vertices
    /// come first, in outline point order; interior vertices follow.
    pub vertices: Vec<Vec2>,
    /// Counter-clockwise triangles.
    pub triangles: Vec<[u32; 3]>,
    /// Where each outline vertex sits on the piece outline; its length is
    /// the number of outline vertices.
    pub boundary: Vec<OutlinePos>,
}

impl PieceMesh {
    /// Total rest area of the triangles (mm²).
    pub fn area(&self) -> f64 {
        self.triangles.iter().map(|t| tri_area(self.tri(t))).sum()
    }

    fn tri(&self, t: &[u32; 3]) -> [Vec2; 3] {
        t.map(|i| self.vertices[i as usize])
    }
}

/// A vertex of one piece's mesh.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct VertexRef {
    pub piece: usize,
    pub vertex: u32,
}

/// Two outline vertices sewn together by seam `seam`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stitch {
    pub seam: usize,
    pub a: VertexRef,
    pub b: VertexRef,
}

/// A pattern's simulation mesh.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GarmentMesh {
    /// One entry per pattern piece, in the same order.
    pub pieces: Vec<Result<PieceMesh, MeshError>>,
    /// Stitches along each seam, in seam order and from each seam's start.
    /// Seams touching a piece that failed to mesh have none.
    pub stitches: Vec<Stitch>,
}

/// Mesh every piece of `pattern` and pair up the vertices along its seams.
pub fn mesh_pattern(pattern: &Pattern, opts: &MeshOptions) -> GarmentMesh {
    let h = opts.edge_length.max(1e-3);
    let arcs: Vec<Option<ArcTable>> =
        pattern.pieces.iter().map(|p| p.closed.then(|| ArcTable::new(p)).flatten()).collect();

    // Outline samples each piece must have, before merging. Seam samples
    // carry a slot id; slots pair up into stitches once vertices exist.
    let mut required: Vec<Vec<Sample>> = vec![Vec::new(); pattern.pieces.len()];
    for (pi, piece) in pattern.pieces.iter().enumerate() {
        if arcs[pi].is_none() {
            continue;
        }
        for (i, p) in piece.points.iter().enumerate() {
            if p.kind == PointKind::Turn || p.has_handles() {
                let s = arcs[pi].as_ref().unwrap().arc(piece.point_pos(i));
                required[pi].push(Sample { s, rank: Rank::Corner, slots: Vec::new() });
            }
        }
    }
    // (seam, a slot, b slot) for every stitch.
    let mut pairs: Vec<(usize, usize, usize)> = Vec::new();
    let mut next_slot = 0;
    for (k, seam) in pattern.seams.iter().enumerate() {
        let (Some(ta), Some(tb)) = (&arcs[seam.a.piece], &arcs[seam.b.piece]) else { continue };
        let (la, lb) = (ta.span_length(&seam.a), tb.span_length(&seam.b));
        if la <= 0.0 || lb <= 0.0 {
            continue;
        }
        let n = ((la.max(lb) / h).round() as usize).max(1);
        for i in 0..=n {
            let f = i as f64 / n as f64;
            let rank = if i == 0 || i == n { Rank::SeamEnd } else { Rank::Seam };
            for (span, table, len) in [(&seam.a, ta, la), (&seam.b, tb, lb)] {
                let start = table.arc(span.start);
                let s = if span.forward { start + len * f } else { start - len * f };
                let s = s.rem_euclid(table.total);
                required[span.piece].push(Sample { s, rank, slots: vec![next_slot] });
                next_slot += 1;
            }
            pairs.push((k, next_slot - 2, next_slot - 1));
        }
    }

    let mut slot_vertex: Vec<Option<VertexRef>> = vec![None; next_slot];
    let pieces = pattern
        .pieces
        .iter()
        .enumerate()
        .map(|(pi, piece)| {
            let Some(table) = &arcs[pi] else {
                return Err(if piece.closed { MeshError::Invalid } else { MeshError::Open });
            };
            let samples = outline_samples(std::mem::take(&mut required[pi]), table.total, h);
            let mesh = triangulate_piece(piece, table, &samples, h)?;
            for (v, sample) in samples.iter().enumerate() {
                for &slot in &sample.slots {
                    slot_vertex[slot] = Some(VertexRef { piece: pi, vertex: v as u32 });
                }
            }
            Ok(mesh)
        })
        .collect();

    let stitches = pairs
        .into_iter()
        .filter_map(|(seam, a, b)| Some(Stitch { seam, a: slot_vertex[a]?, b: slot_vertex[b]? }))
        .collect();
    GarmentMesh { pieces, stitches }
}

/// What put a sample on the outline; higher ranks keep their position when
/// samples merge.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Rank {
    Fill,
    Seam,
    SeamEnd,
    Corner,
}

#[derive(Clone, Debug)]
struct Sample {
    /// Arc length from the outline's start.
    s: f64,
    rank: Rank,
    /// Stitch slots landing on this sample.
    slots: Vec<usize>,
}

/// Merge required samples closer than the merge distance, then fill gaps
/// at about `h` spacing. Returns the samples in outline order.
fn outline_samples(mut req: Vec<Sample>, total: f64, h: f64) -> Vec<Sample> {
    let tol = (h * MERGE_FRACTION).min(total * 0.25);
    req.sort_by(|a, b| a.s.total_cmp(&b.s));
    let mut kept: Vec<Sample> = Vec::with_capacity(req.len());
    for sample in req {
        match kept.last_mut() {
            Some(last) if sample.s - last.s < tol && mergeable(last, &sample) => merge(last, sample),
            _ => kept.push(sample),
        }
    }
    // The outline is a loop: the last sample may sit just before the first.
    let n = kept.len();
    if n > 1 && kept[0].s + total - kept[n - 1].s < tol && mergeable(&kept[0], &kept[n - 1]) {
        let last = kept.pop().unwrap();
        merge(&mut kept[0], last);
    }
    if kept.is_empty() {
        kept.push(Sample { s: 0.0, rank: Rank::Fill, slots: Vec::new() });
    }

    let mut out = Vec::new();
    for i in 0..kept.len() {
        let s = kept[i].s;
        let next = if i + 1 < kept.len() { kept[i + 1].s } else { kept[0].s + total };
        let n = (((next - s) / h).round() as usize).max(1);
        out.push(kept[i].clone());
        for k in 1..n {
            let fs = (s + (next - s) * k as f64 / n as f64).rem_euclid(total);
            out.push(Sample { s: fs, rank: Rank::Fill, slots: Vec::new() });
        }
    }
    // An outline needs at least a triangle's worth of vertices.
    while out.len() < 3 {
        let (i, gap) = (0..out.len())
            .map(|i| {
                let next = if i + 1 < out.len() { out[i + 1].s } else { out[0].s + total };
                (i, next - out[i].s)
            })
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .unwrap();
        let s = (out[i].s + gap * 0.5).rem_euclid(total);
        out.insert(i + 1, Sample { s, rank: Rank::Fill, slots: Vec::new() });
    }
    out
}

/// Corners are the piece's shape, so they never merge with each other.
fn mergeable(a: &Sample, b: &Sample) -> bool {
    a.rank != Rank::Corner || b.rank != Rank::Corner
}

fn merge(into: &mut Sample, other: Sample) {
    if other.rank > into.rank {
        into.s = other.s;
        into.rank = other.rank;
    }
    into.slots.extend(other.slots);
}

fn triangulate_piece(
    piece: &Piece,
    table: &ArcTable,
    samples: &[Sample],
    h: f64,
) -> Result<PieceMesh, MeshError> {
    let boundary: Vec<OutlinePos> = samples.iter().map(|s| table.pos_at(s.s)).collect();
    let outline: Vec<Vec2> = boundary.iter().map(|&p| piece.eval_pos(p)).collect();
    let nb = outline.len();

    let mut cdt = ConstrainedDelaunayTriangulation::<Point2<f64>>::new();
    let mut handles = Vec::with_capacity(nb);
    for (i, p) in outline.iter().enumerate() {
        let handle = cdt.insert(Point2::new(p.x, p.y)).map_err(|_| MeshError::Invalid)?;
        // A repeated handle means two outline vertices coincide.
        if handle.index() != i {
            return Err(MeshError::Invalid);
        }
        handles.push(handle);
    }
    for i in 0..nb {
        // More than one edge means the outline runs through another of its
        // vertices; none means it crosses itself.
        if cdt.try_add_constraint(handles[i], handles[(i + 1) % nb]).len() != 1 {
            return Err(MeshError::Invalid);
        }
    }

    // Equilateral triangles with edge `h`; a little over that so refined
    // triangles average about `h` per edge.
    let max_area = 3f64.sqrt() / 4.0 * h * h * 1.4;
    let area = polygon_area(&outline).abs();
    if area < 1e-9 {
        return Err(MeshError::Invalid);
    }
    let budget = (area / max_area * 8.0) as usize + 4 * nb + 64;
    let result = cdt.refine(
        RefinementParameters::new()
            .exclude_outer_faces(true)
            .keep_constraint_edges()
            .with_angle_limit(AngleLimit::from_deg(MIN_ANGLE_DEG))
            .with_max_allowed_area(max_area)
            .with_min_required_area(max_area * 0.05)
            .with_max_additional_vertices(budget),
    );
    let excluded: std::collections::HashSet<_> = result.excluded_faces.into_iter().collect();

    let mut vertices = outline;
    let mut index: HashMap<FixedVertexHandle, u32> =
        handles.iter().enumerate().map(|(i, &h)| (h, i as u32)).collect();
    let mut triangles = Vec::new();
    for face in cdt.inner_faces() {
        if excluded.contains(&face.fix()) {
            continue;
        }
        let tri = face.vertices().map(|v| {
            *index.entry(v.fix()).or_insert_with(|| {
                let p = v.position();
                vertices.push(Vec2::new(p.x, p.y));
                (vertices.len() - 1) as u32
            })
        });
        let pts = tri.map(|i| vertices[i as usize]);
        triangles.push(if tri_area(pts) < 0.0 { [tri[0], tri[2], tri[1]] } else { tri });
    }
    Ok(PieceMesh { vertices, triangles, boundary })
}

/// Signed area of a triangle, positive when counter-clockwise.
fn tri_area([a, b, c]: [Vec2; 3]) -> f64 {
    ((b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x)) * 0.5
}

fn polygon_area(poly: &[Vec2]) -> f64 {
    let n = poly.len();
    (0..n).map(|i| poly[i].x * poly[(i + 1) % n].y - poly[(i + 1) % n].x * poly[i].y).sum::<f64>()
        * 0.5
}

/// Arc length along a closed outline as a function of outline parameter
/// (`seg + t`), sampled as finely as seam lengths are measured.
struct ArcTable {
    /// `(param, arc length)` at each sample, ending at `(segments, total)`.
    samples: Vec<(f64, f64)>,
    total: f64,
    segments: usize,
}

impl ArcTable {
    fn new(piece: &Piece) -> Option<Self> {
        let n = piece.segment_count();
        if n == 0 {
            return None;
        }
        let mut samples = Vec::new();
        let mut s = 0.0;
        for seg in 0..n {
            let steps = if piece.segment_is_curved(seg) { SPAN_SAMPLES } else { 1 };
            let mut prev = piece.eval_segment(seg, 0.0);
            for k in 0..steps {
                samples.push((seg as f64 + k as f64 / steps as f64, s));
                let p = piece.eval_segment(seg, (k + 1) as f64 / steps as f64);
                s += (p - prev).length();
                prev = p;
            }
        }
        samples.push((n as f64, s));
        (s > 0.0).then_some(Self { samples, total: s, segments: n })
    }

    fn arc(&self, pos: OutlinePos) -> f64 {
        let param = pos.seg as f64 + pos.t;
        let i = self.samples.partition_point(|&(p, _)| p <= param).clamp(1, self.samples.len() - 1);
        let ((p0, s0), (p1, s1)) = (self.samples[i - 1], self.samples[i]);
        let s = s0 + (s1 - s0) * ((param - p0) / (p1 - p0)).clamp(0.0, 1.0);
        s.rem_euclid(self.total)
    }

    fn pos_at(&self, s: f64) -> OutlinePos {
        let s = s.rem_euclid(self.total);
        let i = self.samples.partition_point(|&(_, a)| a <= s).clamp(1, self.samples.len() - 1);
        let ((p0, s0), (p1, s1)) = (self.samples[i - 1], self.samples[i]);
        let param = if s1 > s0 { p0 + (p1 - p0) * (s - s0) / (s1 - s0) } else { p0 };
        let seg = (param.floor() as usize).min(self.segments - 1);
        OutlinePos::new(seg, (param - seg as f64).clamp(0.0, 1.0))
    }

    /// Length of `span`, walking its direction around the loop.
    fn span_length(&self, span: &EdgeSpan) -> f64 {
        let (a, b) = (self.arc(span.start), self.arc(span.end));
        if span.forward { (b - a).rem_euclid(self.total) } else { (a - b).rem_euclid(self.total) }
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

    fn span(piece: usize, seg: usize, forward: bool) -> EdgeSpan {
        let (start, end) = (OutlinePos::new(seg, 0.0), OutlinePos::new(seg, 1.0));
        let s = EdgeSpan { piece, start, end, forward: true };
        if forward { s } else { s.reversed() }
    }

    fn opts(h: f64) -> MeshOptions {
        MeshOptions { edge_length: h }
    }

    fn edges(m: &PieceMesh) -> Vec<(u32, u32)> {
        let mut e: Vec<_> = m
            .triangles
            .iter()
            .flat_map(|t| [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])])
            .map(|(a, b)| (a.min(b), a.max(b)))
            .collect();
        e.sort();
        e.dedup();
        e
    }

    /// Triangles are CCW, cover the piece, and form a manifold disc whose
    /// boundary is exactly the outline loop.
    fn assert_valid(m: &PieceMesh, piece_area: f64) {
        assert!(m.triangles.iter().all(|t| tri_area(m.tri(t)) > 0.0));
        assert!((m.area() - piece_area).abs() < piece_area * 1e-3, "{} vs {piece_area}", m.area());
        let mut count: HashMap<(u32, u32), usize> = HashMap::new();
        for t in &m.triangles {
            for (a, b) in [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])] {
                *count.entry((a.min(b), a.max(b))).or_default() += 1;
            }
        }
        let nb = m.boundary.len() as u32;
        let mut border: Vec<_> = count.iter().filter(|e| *e.1 == 1).map(|e| *e.0).collect();
        border.sort();
        let mut expected: Vec<_> = (0..nb).map(|i| (i.min((i + 1) % nb), i.max((i + 1) % nb))).collect();
        expected.sort();
        assert_eq!(border, expected);
        assert!(count.values().all(|&c| c <= 2));
        // Euler characteristic of a disc.
        let (v, e, f) = (m.vertices.len() as i64, count.len() as i64, m.triangles.len() as i64);
        assert_eq!(v - e + f, 1);
    }

    #[test]
    fn square_is_evenly_meshed() {
        let pat = Pattern { pieces: vec![rect("sq", 0.0, 200.0, 200.0)], ..Default::default() };
        let gm = mesh_pattern(&pat, &opts(10.0));
        let m = gm.pieces[0].as_ref().unwrap();
        assert_valid(m, 40_000.0);
        assert_eq!(m.boundary.len(), 80);
        for i in 0..80 {
            let d = (m.vertices[(i + 1) % 80] - m.vertices[i]).length();
            assert!((d - 10.0).abs() < 1e-6);
        }
        let lens: Vec<f64> = edges(m)
            .iter()
            .map(|&(a, b)| (m.vertices[a as usize] - m.vertices[b as usize]).length())
            .collect();
        let mean = lens.iter().sum::<f64>() / lens.len() as f64;
        assert!((8.0..=12.0).contains(&mean), "mean edge {mean}");
        // Worst triangle: smallest angle stays well clear of slivers.
        let min_angle = m
            .triangles
            .iter()
            .map(|t| {
                let p = m.tri(t);
                (0..3)
                    .map(|i| {
                        let (u, v) = (p[(i + 1) % 3] - p[i], p[(i + 2) % 3] - p[i]);
                        (u.dot(v) / (u.length() * v.length())).acos().to_degrees()
                    })
                    .fold(180.0, f64::min)
            })
            .fold(180.0, f64::min);
        assert!(min_angle > 20.0, "min angle {min_angle}");
    }

    #[test]
    fn concave_and_curved_pieces() {
        let mut l = Piece::new("L");
        for (x, y) in [(0.0, 0.0), (200.0, 0.0), (200.0, 100.0), (100.0, 100.0), (100.0, 200.0), (0.0, 200.0)] {
            l.points.push(Point::turn(Vec2::new(x, y)));
        }
        l.closed = true;
        let mut round = rect("round", 300.0, 150.0, 150.0);
        round.points[2].kind = PointKind::Curve;
        // Clockwise outlines mesh the same.
        let mut cw = rect("cw", 500.0, 100.0, 50.0);
        cw.points.reverse();
        let pat = Pattern { pieces: vec![l, round, cw], ..Default::default() };
        let gm = mesh_pattern(&pat, &opts(12.0));
        for (i, piece) in pat.pieces.iter().enumerate() {
            let m = gm.pieces[i].as_ref().unwrap();
            // Polygon area of the mesh outline approximates a curved piece.
            let outline: Vec<Vec2> = m.vertices[..m.boundary.len()].to_vec();
            assert_valid(m, polygon_area(&outline).abs());
            assert!((m.area() - piece.area().abs()).abs() < piece.area().abs() * 0.01);
            // Every turn point is an exact outline vertex.
            for p in piece.points.iter().filter(|p| p.kind == PointKind::Turn) {
                assert!(outline.iter().any(|&v| (v - p.pos).length() < 1e-9));
            }
        }
    }

    #[test]
    fn seams_pair_equal_fractions_with_ease() {
        // Side seam: edge 1 of A (300 long) sewn to edge 3 of B (330 long,
        // eased in), both running bottom to top.
        let a = rect("front", 0.0, 200.0, 300.0);
        let b = rect("back", 300.0, 200.0, 330.0);
        let seam = Seam { a: span(0, 1, true), b: span(1, 3, false) };
        let pat = Pattern { pieces: vec![a, b], seams: vec![seam], ..Default::default() };
        let gm = mesh_pattern(&pat, &opts(15.0));
        let n = (330.0f64 / 15.0).round() as usize;
        assert_eq!(gm.stitches.len(), n + 1);
        let ma = gm.pieces[0].as_ref().unwrap();
        let mb = gm.pieces[1].as_ref().unwrap();
        for (i, st) in gm.stitches.iter().enumerate() {
            assert_eq!((st.seam, st.a.piece, st.b.piece), (0, 0, 1));
            let f = i as f64 / n as f64;
            let pa = ma.vertices[st.a.vertex as usize];
            let pb = mb.vertices[st.b.vertex as usize];
            assert!((pa - Vec2::new(200.0, 300.0 * f)).length() < 1e-6, "{pa:?}");
            assert!((pb - Vec2::new(300.0, 330.0 * f)).length() < 1e-6, "{pb:?}");
            assert!((st.a.vertex as usize) < ma.boundary.len());
        }
        assert_valid(ma, 60_000.0);
        assert_valid(mb, 66_000.0);
    }

    #[test]
    fn seams_meeting_at_a_corner_share_its_vertex() {
        let a = rect("a", 0.0, 100.0, 100.0);
        let b = rect("b", 200.0, 100.0, 100.0);
        // Two seams ending at A's corner (100, 100): edge 1 and edge 2.
        let seams = vec![
            Seam { a: span(0, 1, true), b: span(1, 3, false) },
            Seam { a: span(0, 2, true), b: span(1, 0, false) },
        ];
        let pat = Pattern { pieces: vec![a, b], seams, ..Default::default() };
        let gm = mesh_pattern(&pat, &opts(10.0));
        let corner = gm.pieces[0].as_ref().unwrap().vertices.iter().position(|&v| v == Vec2::new(100.0, 100.0));
        let corner = corner.unwrap() as u32;
        let at_corner: Vec<_> = gm.stitches.iter().filter(|s| s.a.vertex == corner).collect();
        assert_eq!(at_corner.len(), 2);
        assert_ne!(at_corner[0].seam, at_corner[1].seam);
    }

    #[test]
    fn unmeshable_pieces_report_why() {
        let mut open = rect("open", 0.0, 100.0, 100.0);
        open.closed = false;
        let mut bowtie = Piece::new("bowtie");
        for (x, y) in [(0.0, 0.0), (100.0, 100.0), (100.0, 0.0), (0.0, 100.0)] {
            bowtie.points.push(Point::turn(Vec2::new(x, y)));
        }
        bowtie.closed = true;
        let ok = rect("ok", 300.0, 100.0, 100.0);
        let seam = Seam { a: span(0, 1, true), b: span(2, 3, false) };
        let pat = Pattern { pieces: vec![open, bowtie, ok], seams: vec![seam], ..Default::default() };
        let gm = mesh_pattern(&pat, &opts(10.0));
        assert_eq!(gm.pieces[0], Err(MeshError::Open));
        assert_eq!(gm.pieces[1], Err(MeshError::Invalid));
        assert!(gm.pieces[2].is_ok());
        assert!(gm.stitches.is_empty());
    }

    #[test]
    fn tiny_pieces_still_mesh() {
        let pat = Pattern { pieces: vec![rect("tab", 0.0, 4.0, 3.0)], ..Default::default() };
        let gm = mesh_pattern(&pat, &opts(20.0));
        let m = gm.pieces[0].as_ref().unwrap();
        assert_valid(m, 12.0);
    }
}
