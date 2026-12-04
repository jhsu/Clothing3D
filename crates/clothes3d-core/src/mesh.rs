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
//!
//! Internal lines are built into the mesh as chains of triangle edges, so a
//! fold can crease exactly along one, and drill holes become vertices. Line
//! ends on the outline get outline vertices of their own. Lines are sampled
//! like outlines, so seams sewn to a line get their stitch vertices on it.

use std::collections::HashMap;

use spade::handles::FixedVertexHandle;
use spade::{AngleLimit, ConstrainedDelaunayTriangulation, Point2, RefinementParameters, Triangulation};

use crate::model::{LineKind, Pattern, Piece, PointKind, Polycurve, Vec2};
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
    /// The piece's internal lines as chains of mesh vertices joined by
    /// triangle edges. A line broken where it leaves the piece gives one
    /// chain per stretch inside it; a closed line's chain ends at its start.
    pub lines: Vec<MeshLine>,
    /// The vertex at each of the piece's drill holes, `None` for holes
    /// outside it or on its outline.
    pub drill_holes: Vec<Option<u32>>,
    /// Outline vertices pinned in place during 3D draping (from [`Piece::pins`]).
    pub pins: Vec<u32>,
}

/// One stretch of an internal line through a piece's mesh.
#[derive(Clone, Debug, PartialEq)]
pub struct MeshLine {
    /// Index of the line on its piece.
    pub line: usize,
    pub kind: LineKind,
    /// Vertices along the line, in its direction; consecutive ones share a
    /// triangle edge.
    pub vertices: Vec<u32>,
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
    let default_h = opts.edge_length.max(1e-3);
    let piece_h: Vec<f64> = pattern
        .pieces
        .iter()
        .map(|p| p.particle_distance.filter(|v| v.is_finite() && *v > 0.0).unwrap_or(default_h).max(1e-3))
        .collect();
    let arcs: Vec<Option<ArcTable>> =
        pattern.pieces.iter().map(|p| p.closed.then(|| ArcTable::new(p)).flatten()).collect();
    let line_arcs: Vec<Vec<Option<ArcTable>>> = pattern
        .pieces
        .iter()
        .map(|p| p.internals.iter().map(|l| (l.points.len() >= 2).then(|| ArcTable::new(l)).flatten()).collect())
        .collect();

    // Outline samples each piece must have, before merging. Seam samples
    // carry a slot id; slots pair up into stitches once vertices exist.
    let mut required: Vec<Vec<Sample>> = vec![Vec::new(); pattern.pieces.len()];
    // Likewise along each internal line, which keeps its corners and ends.
    let mut line_required: Vec<Vec<Vec<Sample>>> =
        pattern.pieces.iter().map(|p| vec![Vec::new(); p.internals.len()]).collect();
    for (pi, piece) in pattern.pieces.iter().enumerate() {
        if arcs[pi].is_none() {
            continue;
        }
        let table = arcs[pi].as_ref().unwrap();
        for (li, line) in piece.internals.iter().enumerate() {
            let Some(table) = &line_arcs[pi][li] else { continue };
            let last = line.points.len() - 1;
            for (i, p) in line.points.iter().enumerate() {
                let end = !line.closed && (i == 0 || i == last);
                if end || p.kind == PointKind::Turn || p.has_handles() {
                    let s = table.arc(line.point_pos(i));
                    line_required[pi][li].push(Sample { s, rank: Rank::Corner, slots: Vec::new() });
                }
            }
        }
        for (i, p) in piece.points.iter().enumerate() {
            if p.kind == PointKind::Turn || p.has_handles() {
                let s = table.arc(piece.point_pos(i));
                required[pi].push(Sample { s, rank: Rank::Corner, slots: Vec::new() });
            }
        }
        for line in piece.internals.iter().filter(|l| !l.closed && l.points.len() >= 2) {
            for i in [0, line.points.len() - 1] {
                if let Some(pos) = piece.outline_pos_at(line.points[i].pos) {
                    let s = table.arc(pos);
                    required[pi].push(Sample { s, rank: Rank::LineEnd, slots: Vec::new() });
                }
            }
        }
        for &pin in &piece.pins {
            if pin.seg < piece.segment_count() {
                let s = table.arc(pin);
                required[pi].push(Sample { s, rank: Rank::LineEnd, slots: Vec::new() });
            }
        }
    }
    // (seam, a slot, b slot) for every stitch.
    let mut pairs: Vec<(usize, usize, usize)> = Vec::new();
    let mut next_slot = 0;
    // The line a span runs along, if any, and its arc table; `None` if the
    // span's piece won't mesh or its line is gone.
    let path = |span: &EdgeSpan| -> Option<(Option<usize>, &ArcTable)> {
        arcs[span.piece].as_ref()?;
        match span.line {
            None => Some((None, arcs[span.piece].as_ref()?)),
            Some(id) => {
                let li = pattern.pieces[span.piece].line_index(id)?;
                Some((Some(li), line_arcs[span.piece][li].as_ref()?))
            }
        }
    };
    // Midlines of seams sewing a piece to itself, like a dart's legs: the
    // fabric between the two sides folds there as they close.
    let mut tucks: Vec<Vec<Vec<Vec2>>> = vec![Vec::new(); pattern.pieces.len()];
    for (k, seam) in pattern.seams.iter().enumerate() {
        let (Some((line_a, ta)), Some((line_b, tb))) = (path(&seam.a), path(&seam.b)) else { continue };
        let tuck = seam.a.piece == seam.b.piece;
        let mut midline = Vec::new();
        let (la, lb) = (ta.span_length(&seam.a), tb.span_length(&seam.b));
        if la <= 0.0 || lb <= 0.0 {
            continue;
        }
        let seam_h = piece_h[seam.a.piece].min(piece_h[seam.b.piece]);
        let n = ((la.max(lb) / seam_h).round() as usize).max(1);
        for i in 0..=n {
            let f = i as f64 / n as f64;
            let rank = if i == 0 || i == n { Rank::SeamEnd } else { Rank::Seam };
            let mut middle = Vec2::default();
            for (span, line, table, len) in [(&seam.a, line_a, ta, la), (&seam.b, line_b, tb, lb)] {
                let start = table.arc(span.start);
                let s = table.wrap(if span.forward { start + len * f } else { start - len * f });
                if tuck {
                    middle = middle + span.eval(&pattern.pieces, table.pos_at(s)) * 0.5;
                }
                let sample = Sample { s, rank, slots: vec![next_slot] };
                match line {
                    None => required[span.piece].push(sample),
                    Some(li) => line_required[span.piece][li].push(sample),
                }
                next_slot += 1;
            }
            pairs.push((k, next_slot - 2, next_slot - 1));
            midline.push(middle);
        }
        if tuck {
            tucks[seam.a.piece].push(midline);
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
            let h = piece_h[pi];
            let samples = outline_samples(std::mem::take(&mut required[pi]), table.total, h, true);
            let lines: Vec<LineSamples> = (0..piece.internals.len())
                .filter_map(|li| {
                    let table = line_arcs[pi][li].as_ref()?;
                    let line = &piece.internals[li];
                    let samples = outline_samples(std::mem::take(&mut line_required[pi][li]), table.total, h, line.closed);
                    let points = samples.iter().map(|s| line.eval_pos(table.pos_at(s.s))).collect();
                    Some(LineSamples { line: li, samples, points })
                })
                .collect();
            let (mesh, line_vertices) = triangulate_piece(piece, table, &samples, &lines, &tucks[pi], h)?;
            let outline_vertices = (0..samples.len() as u32).map(Some);
            let all = samples.iter().zip(outline_vertices).chain(
                lines.iter().zip(&line_vertices).flat_map(|(l, vs)| l.samples.iter().zip(vs.iter().copied())),
            );
            for (sample, v) in all {
                for &slot in &sample.slots {
                    slot_vertex[slot] = v.map(|vertex| VertexRef { piece: pi, vertex });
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
    LineEnd,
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

/// The mesh vertex at each sample of each line, `None` where left out.
type LineVertices = Vec<Vec<Option<u32>>>;

/// Samples along one internal line and where they are.
struct LineSamples {
    line: usize,
    samples: Vec<Sample>,
    points: Vec<Vec2>,
}

/// Merge required samples closer than the merge distance, then fill gaps
/// at about `h` spacing. Returns the samples in order along the path, a
/// loop if `closed`; an open path's ends must be among the required samples.
fn outline_samples(mut req: Vec<Sample>, total: f64, h: f64, closed: bool) -> Vec<Sample> {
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
    if closed && n > 1 && kept[0].s + total - kept[n - 1].s < tol && mergeable(&kept[0], &kept[n - 1]) {
        let last = kept.pop().unwrap();
        merge(&mut kept[0], last);
    }
    if kept.is_empty() {
        kept.push(Sample { s: 0.0, rank: Rank::Fill, slots: Vec::new() });
    }

    let mut out = Vec::new();
    for i in 0..kept.len() {
        let s = kept[i].s;
        out.push(kept[i].clone());
        if !closed && i + 1 == kept.len() {
            break;
        }
        let next = if i + 1 < kept.len() { kept[i + 1].s } else { kept[0].s + total };
        let n = (((next - s) / h).round() as usize).max(1);
        for k in 1..n {
            let fs = (s + (next - s) * k as f64 / n as f64).rem_euclid(total);
            out.push(Sample { s: fs, rank: Rank::Fill, slots: Vec::new() });
        }
    }
    // An outline needs at least a triangle's worth of vertices.
    while closed && out.len() < 3 {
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

/// Mesh `piece` with outline `samples`, its internal lines through
/// `lines`, and edges along the polylines `tucks`. Also returns the vertex
/// at each line sample, `None` for those left out.
fn triangulate_piece(
    piece: &Piece,
    table: &ArcTable,
    samples: &[Sample],
    lines: &[LineSamples],
    tucks: &[Vec<Vec2>],
    h: f64,
) -> Result<(PieceMesh, LineVertices), MeshError> {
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

    // Holes go in before lines, so a line through one runs through its vertex.
    let tol = h * NEAR_OUTLINE;
    let usable = |p: Vec2| point_in_polygon(&outline, p) && distance_to_polygon(&outline, p) > tol;
    let hole_handles: Vec<Option<FixedVertexHandle>> = piece
        .drill_holes
        .iter()
        .map(|&p| if usable(p) { cdt.insert(Point2::new(p.x, p.y)).ok() } else { None })
        .collect();
    let mut chains: Vec<(usize, Vec<FixedVertexHandle>)> = Vec::new();
    let mut line_handles: Vec<Vec<Option<FixedVertexHandle>>> = Vec::new();
    for ls in lines {
        let (li, line, pts) = (ls.line, &piece.internals[ls.line], &ls.points);
        let last = pts.len() - 1;
        let at: Vec<Option<FixedVertexHandle>> = pts
            .iter()
            .enumerate()
            .map(|(j, &p)| {
                if !line.closed && (j == 0 || j == last) && piece.outline_pos_at(p).is_some() {
                    // Its own outline vertex, which `mesh_pattern` asked for.
                    let (i, d) = nearest(&outline, p)?;
                    (d < h * MERGE_FRACTION + 1e-9).then_some(handles[i])
                } else if usable(p) {
                    cdt.insert(Point2::new(p.x, p.y)).ok()
                } else {
                    None
                }
            })
            .collect();
        let mut chain: Vec<FixedVertexHandle> = Vec::new();
        let pairs = if line.closed { pts.len() } else { last };
        for j in 0..pairs {
            let (a, b) = (at[j], at[(j + 1) % pts.len()]);
            let joined = match (a, b) {
                (Some(a), Some(b)) if a != b && !crosses_outline(&outline, &handles, &cdt, a, b) => {
                    cdt.add_constraint_and_split(a, b, |p| p);
                    true
                }
                _ => false,
            };
            if joined {
                if chain.is_empty() {
                    chain.push(a.unwrap());
                }
                chain.push(b.unwrap());
            } else if chain.len() >= 2 {
                chains.push((li, std::mem::take(&mut chain)));
            } else {
                chain.clear();
            }
        }
        if chain.len() >= 2 {
            chains.push((li, chain));
        }
        line_handles.push(at);
    }

    for tuck in tucks {
        let at: Vec<Option<FixedVertexHandle>> =
            tuck.iter().map(|&p| if usable(p) { cdt.insert(Point2::new(p.x, p.y)).ok() } else { None }).collect();
        for w in at.windows(2) {
            if let [Some(a), Some(b)] = *w
                && a != b
                && !crosses_outline(&outline, &handles, &cdt, a, b)
            {
                cdt.add_constraint_and_split(a, b, |p| p);
            }
        }
    }

    // Equilateral triangles with edge `h`; a little over that so refined
    // triangles average about `h` per edge.
    let max_area = 3f64.sqrt() / 4.0 * h * h * 1.4;
    let area = polygon_area(&outline).abs();
    if area < 1e-9 {
        return Err(MeshError::Invalid);
    }
    // Spade tells inside from outside by how many constraints a face is
    // behind, which would cut a closed line's inside out of the piece; with
    // closed lines, everything is refined and sorted out below.
    let loops = piece.internals.iter().any(|l| l.closed);
    let budget = (area / max_area * 8.0) as usize + 4 * nb + 64;
    let budget = if loops { budget * 2 } else { budget };
    cdt.refine(
        RefinementParameters::new()
            .exclude_outer_faces(!loops)
            .keep_constraint_edges()
            .with_angle_limit(AngleLimit::from_deg(MIN_ANGLE_DEG))
            .with_max_allowed_area(max_area)
            .with_min_required_area(max_area * 0.05)
            .with_max_additional_vertices(budget),
    );

    let cutouts: Vec<&[Vec2]> = lines
        .iter()
        .filter(|ls| {
            let l = &piece.internals[ls.line];
            l.closed && l.kind == LineKind::Cutout && ls.points.len() >= 3
        })
        .map(|ls| ls.points.as_slice())
        .collect();

    let mut vertices = outline.clone();
    let mut index: HashMap<FixedVertexHandle, u32> =
        handles.iter().enumerate().map(|(i, &h)| (h, i as u32)).collect();
    let mut triangles = Vec::new();
    for face in cdt.inner_faces() {
        let corners = face.vertices().map(|v| v.position());
        let centroid = Vec2::new(
            (corners[0].x + corners[1].x + corners[2].x) / 3.0,
            (corners[0].y + corners[1].y + corners[2].y) / 3.0,
        );
        if !point_in_polygon(&outline, centroid) || cutouts.iter().any(|hole| point_in_polygon(hole, centroid)) {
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

    let mesh_lines = chains
        .into_iter()
        .filter_map(|(li, chain)| {
            let walked = walk_constraints(&cdt, &chain)?;
            let vertices = walked.iter().map(|v| index.get(v).copied()).collect::<Option<Vec<u32>>>()?;
            Some(MeshLine { line: li, kind: piece.internals[li].kind, vertices })
        })
        .collect();
    let drill_holes = hole_handles.iter().map(|h| h.and_then(|h| index.get(&h).copied())).collect();
    let line_vertices = line_handles.iter().map(|hs| hs.iter().map(|h| h.and_then(|h| index.get(&h).copied())).collect()).collect();
    let mut pins = Vec::new();
    for &pin in &piece.pins {
        if pin.seg >= piece.segment_count() {
            continue;
        }
        let target = piece.eval_pos(pin);
        if let Some((vi, _)) = outline
            .iter()
            .enumerate()
            .min_by(|(_, a), (_, b)| (**a - target).length().total_cmp(&(**b - target).length()))
        {
            let v = vi as u32;
            if !pins.contains(&v) {
                pins.push(v);
            }
        }
    }
    Ok((PieceMesh { vertices, triangles, boundary, lines: mesh_lines, drill_holes, pins }, line_vertices))
}

/// Line samples closer to the outline than this fraction of the edge
/// length are left out, so no sliver triangles form between the two.
const NEAR_OUTLINE: f64 = 0.05;

/// Whether the straight edge `a`–`b` would cross or touch the outline
/// anywhere but at its own end vertices.
fn crosses_outline(
    outline: &[Vec2],
    handles: &[FixedVertexHandle],
    cdt: &ConstrainedDelaunayTriangulation<Point2<f64>>,
    a: FixedVertexHandle,
    b: FixedVertexHandle,
) -> bool {
    let pos = |v: FixedVertexHandle| {
        let p = cdt.vertex(v).position();
        Vec2::new(p.x, p.y)
    };
    let (p, q) = (pos(a), pos(b));
    let n = outline.len();
    (0..n).any(|i| {
        let j = (i + 1) % n;
        let shared = [handles[i], handles[j]].iter().any(|&h| h == a || h == b);
        !shared && segments_touch(p, q, outline[i], outline[j])
    })
}

/// Follow constraint edges from each chain vertex to the next, through any
/// vertices other lines or holes split the edge at.
fn walk_constraints(
    cdt: &ConstrainedDelaunayTriangulation<Point2<f64>>,
    chain: &[FixedVertexHandle],
) -> Option<Vec<FixedVertexHandle>> {
    let pos = |v: FixedVertexHandle| {
        let p = cdt.vertex(v).position();
        Vec2::new(p.x, p.y)
    };
    let mut out = vec![chain[0]];
    for w in chain.windows(2) {
        let (mut at, to) = (w[0], w[1]);
        let mut steps = 0;
        while at != to {
            let dir = pos(to) - pos(at);
            // Of the constraint edges out of `at`, the one heading most
            // directly for `to`.
            let next = cdt
                .vertex(at)
                .out_edges()
                .filter(|e| e.is_constraint_edge())
                .map(|e| e.to().fix())
                .max_by(|&x, &y| {
                    let cos = |v| {
                        let d: Vec2 = pos(v) - pos(at);
                        d.dot(dir) / (d.length() * dir.length()).max(1e-300)
                    };
                    cos(x).total_cmp(&cos(y))
                })?;
            at = next;
            out.push(at);
            steps += 1;
            if steps > 10_000 {
                return None;
            }
        }
    }
    Some(out)
}

/// Whether segments `p`–`q` and `a`–`b` intersect, touching included.
fn segments_touch(p: Vec2, q: Vec2, a: Vec2, b: Vec2) -> bool {
    let cross = |o: Vec2, u: Vec2, v: Vec2| (u.x - o.x) * (v.y - o.y) - (u.y - o.y) * (v.x - o.x);
    let (d1, d2) = (cross(a, b, p), cross(a, b, q));
    let (d3, d4) = (cross(p, q, a), cross(p, q, b));
    let within = |o: Vec2, u: Vec2, v: Vec2| {
        v.x >= o.x.min(u.x) && v.x <= o.x.max(u.x) && v.y >= o.y.min(u.y) && v.y <= o.y.max(u.y)
    };
    if ((d1 > 0.0) != (d2 > 0.0)) && ((d3 > 0.0) != (d4 > 0.0)) && d1 != 0.0 && d2 != 0.0 && d3 != 0.0 && d4 != 0.0 {
        return true;
    }
    (d1 == 0.0 && within(a, b, p))
        || (d2 == 0.0 && within(a, b, q))
        || (d3 == 0.0 && within(p, q, a))
        || (d4 == 0.0 && within(p, q, b))
}

/// The polygon vertex nearest `p`, and its distance.
fn nearest(poly: &[Vec2], p: Vec2) -> Option<(usize, f64)> {
    poly.iter().map(|&v| (v - p).length()).enumerate().min_by(|a, b| a.1.total_cmp(&b.1))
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

fn distance_to_polygon(poly: &[Vec2], p: Vec2) -> f64 {
    let n = poly.len();
    (0..n)
        .map(|i| {
            let (a, b) = (poly[i], poly[(i + 1) % n]);
            let ab = b - a;
            let t = if ab.dot(ab) > 0.0 { ((p - a).dot(ab) / ab.dot(ab)).clamp(0.0, 1.0) } else { 0.0 };
            (a + ab * t - p).length()
        })
        .fold(f64::INFINITY, f64::min)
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

/// Arc length along an outline or internal line as a function of its
/// parameter (`seg + t`), sampled as finely as seam lengths are measured.
struct ArcTable {
    /// `(param, arc length)` at each sample, ending at `(segments, total)`.
    samples: Vec<(f64, f64)>,
    total: f64,
    segments: usize,
    /// A loop, where arc lengths wrap around.
    closed: bool,
}

impl ArcTable {
    fn new(piece: &dyn Polycurve) -> Option<Self> {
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
        (s > 0.0).then_some(Self { samples, total: s, segments: n, closed: piece.closed() })
    }

    /// Arc length `s` brought onto the path: around a loop, or clamped to
    /// an open path's ends.
    fn wrap(&self, s: f64) -> f64 {
        if self.closed { s.rem_euclid(self.total) } else { s.clamp(0.0, self.total) }
    }

    fn arc(&self, pos: OutlinePos) -> f64 {
        let param = pos.seg as f64 + pos.t;
        let i = self.samples.partition_point(|&(p, _)| p <= param).clamp(1, self.samples.len() - 1);
        let ((p0, s0), (p1, s1)) = (self.samples[i - 1], self.samples[i]);
        let s = s0 + (s1 - s0) * ((param - p0) / (p1 - p0)).clamp(0.0, 1.0);
        // An open path's end is at its full length, not back at 0.
        if self.closed { s.rem_euclid(self.total) } else { s.clamp(0.0, self.total) }
    }

    fn pos_at(&self, s: f64) -> OutlinePos {
        let s = self.wrap(s);
        let i = self.samples.partition_point(|&(_, a)| a <= s).clamp(1, self.samples.len() - 1);
        let ((p0, s0), (p1, s1)) = (self.samples[i - 1], self.samples[i]);
        let param = if s1 > s0 { p0 + (p1 - p0) * (s - s0) / (s1 - s0) } else { p0 };
        let seg = (param.floor() as usize).min(self.segments - 1);
        OutlinePos::new(seg, (param - seg as f64).clamp(0.0, 1.0))
    }

    /// Length of `span`, walking its direction around the loop.
    fn span_length(&self, span: &EdgeSpan) -> f64 {
        let (a, b) = (self.arc(span.start), self.arc(span.end));
        let d = if span.forward { b - a } else { a - b };
        if self.closed { d.rem_euclid(self.total) } else { d.max(0.0) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{InternalLine, Point};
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
        let s = EdgeSpan { line: None, piece, start, end, forward: true };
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

    fn with_line(piece: &mut Piece, pts: &[(f64, f64)], closed: bool, kind: LineKind) {
        let points = pts.iter().map(|&(x, y)| Point::turn(Vec2::new(x, y))).collect();
        piece.internals.push(InternalLine { points, closed, kind, ..Default::default() });
    }

    /// Consecutive chain vertices share a triangle edge.
    fn assert_on_edges(m: &PieceMesh, chain: &[u32]) {
        let e = edges(m);
        for w in chain.windows(2) {
            assert!(e.binary_search(&(w[0].min(w[1]), w[0].max(w[1]))).is_ok(), "{w:?} is not an edge");
        }
    }

    #[test]
    fn lines_run_along_triangle_edges() {
        let mut p = rect("front", 0.0, 200.0, 300.0);
        // A fold from edge to edge, off the sample grid.
        with_line(&mut p, &[(0.0, 123.0), (200.0, 123.0)], false, LineKind::DEFAULT_FOLD);
        // A free dart leg inside.
        with_line(&mut p, &[(50.0, 200.0), (80.0, 280.0)], false, LineKind::Stitch);
        let pat = Pattern { pieces: vec![p], ..Default::default() };
        let gm = mesh_pattern(&pat, &opts(15.0));
        let m = gm.pieces[0].as_ref().unwrap();
        assert_valid(m, 60_000.0);
        assert_eq!(m.lines.len(), 2);
        let fold = &m.lines[0];
        assert_eq!((fold.line, fold.kind), (0, LineKind::DEFAULT_FOLD));
        assert_on_edges(m, &fold.vertices);
        for &v in &fold.vertices {
            assert!((m.vertices[v as usize].y - 123.0).abs() < 1e-9);
        }
        // Both ends are outline vertices, exactly where the line ends.
        let nb = m.boundary.len() as u32;
        let (first, last) = (fold.vertices[0], *fold.vertices.last().unwrap());
        assert!(first < nb && last < nb);
        assert!((m.vertices[first as usize] - Vec2::new(0.0, 123.0)).length() < 1e-9);
        assert!((m.vertices[last as usize] - Vec2::new(200.0, 123.0)).length() < 1e-9);
        assert!(fold.vertices.len() >= 200 / 15);
        let leg = &m.lines[1];
        assert_on_edges(m, &leg.vertices);
        assert_eq!(m.vertices[leg.vertices[0] as usize], Vec2::new(50.0, 200.0));
    }

    #[test]
    fn closed_lines_keep_their_inside() {
        let mut p = rect("front", 0.0, 200.0, 200.0);
        with_line(&mut p, &[(50.0, 50.0), (150.0, 50.0), (150.0, 120.0), (50.0, 120.0)], true, LineKind::Stitch);
        let pat = Pattern { pieces: vec![p], ..Default::default() };
        let m = mesh_pattern(&pat, &opts(10.0)).pieces.remove(0).unwrap();
        assert_valid(&m, 40_000.0);
        let pocket = &m.lines[0].vertices;
        assert_eq!(pocket.first(), pocket.last());
        assert_on_edges(&m, pocket);
        assert!(pocket.len() > 30);
    }

    #[test]
    fn crossing_lines_share_a_vertex() {
        let mut p = rect("front", 0.0, 200.0, 200.0);
        with_line(&mut p, &[(20.0, 100.0), (180.0, 100.0)], false, LineKind::Mark);
        with_line(&mut p, &[(100.0, 20.0), (100.0, 180.0)], false, LineKind::Mark);
        let pat = Pattern { pieces: vec![p], ..Default::default() };
        let m = mesh_pattern(&pat, &opts(13.0)).pieces.remove(0).unwrap();
        assert_valid(&m, 40_000.0);
        let [a, b] = [&m.lines[0].vertices, &m.lines[1].vertices];
        assert_on_edges(&m, a);
        assert_on_edges(&m, b);
        let shared: Vec<_> = a.iter().filter(|v| b.contains(v)).collect();
        assert_eq!(shared.len(), 1);
        assert!((m.vertices[*shared[0] as usize] - Vec2::new(100.0, 100.0)).length() < 1e-6);
    }

    #[test]
    fn lines_leaving_the_piece_keep_the_inside_stretch() {
        let mut l = Piece::new("L");
        for (x, y) in [(0.0, 0.0), (200.0, 0.0), (200.0, 100.0), (100.0, 100.0), (100.0, 200.0), (0.0, 200.0)] {
            l.points.push(Point::turn(Vec2::new(x, y)));
        }
        l.closed = true;
        // Starts outside the piece, crosses the notch of the L.
        with_line(&mut l, &[(-50.0, 50.0), (150.0, 150.0)], false, LineKind::Mark);
        l.drill_holes = vec![Vec2::new(50.0, 150.0), Vec2::new(150.0, 150.0)];
        let pat = Pattern { pieces: vec![l], ..Default::default() };
        let m = mesh_pattern(&pat, &opts(10.0)).pieces.remove(0).unwrap();
        assert_valid(&m, 30_000.0);
        assert!(!m.lines.is_empty());
        for line in &m.lines {
            assert_on_edges(&m, &line.vertices);
            for &v in &line.vertices {
                let p = m.vertices[v as usize];
                assert!(p.x >= 0.0 && !(p.x > 100.0 && p.y > 100.0), "{p:?} outside");
            }
        }
        assert_eq!(m.drill_holes.len(), 2);
        assert_eq!(m.vertices[m.drill_holes[0].unwrap() as usize], Vec2::new(50.0, 150.0));
        assert_eq!(m.drill_holes[1], None);
    }

    #[test]
    fn seams_sew_to_internal_lines() {
        // A pocket's top edge (edge 2, 100 long, right to left) sewn to a
        // placement line across the front, and a dart's legs to each other.
        let mut front = rect("front", 0.0, 300.0, 300.0);
        with_line(&mut front, &[(100.0, 200.0), (200.0, 200.0)], false, LineKind::Stitch);
        with_line(&mut front, &[(130.0, 0.0), (150.0, 120.0)], false, LineKind::Stitch);
        with_line(&mut front, &[(170.0, 0.0), (150.0, 120.0)], false, LineKind::Stitch);
        front.assign_line_ids();
        let ids: Vec<u32> = front.internals.iter().map(|l| l.id).collect();
        let pocket = rect("pocket", 400.0, 100.0, 120.0);
        let on_line = |id, start: f64, end: f64| EdgeSpan {
            piece: 0,
            line: Some(id),
            start: OutlinePos::new(0, start),
            end: OutlinePos::new(0, end),
            forward: end >= start,
        };
        let seams = vec![
            Seam { a: span(1, 2, true), b: on_line(ids[0], 1.0, 0.0) },
            Seam { a: on_line(ids[1], 0.0, 1.0), b: on_line(ids[2], 0.0, 1.0) },
        ];
        let pat = Pattern { pieces: vec![front, pocket], seams, ..Default::default() };
        let gm = mesh_pattern(&pat, &opts(10.0));
        let m = gm.pieces[0].as_ref().unwrap();
        assert_valid(m, 90_000.0);
        let along = |seam: usize| gm.stitches.iter().filter(move |s| s.seam == seam);
        // Pocket edge from (500, 120) to (400, 120) meets the line from
        // (200, 200) to (100, 200), point for point.
        let n = along(0).count();
        assert_eq!(n, 11);
        let mp = gm.pieces[1].as_ref().unwrap();
        for (i, st) in along(0).enumerate() {
            let f = i as f64 / (n - 1) as f64;
            let on_front = m.vertices[st.b.vertex as usize];
            assert!((on_front - Vec2::new(200.0 - 100.0 * f, 200.0)).length() < 1e-6, "{on_front:?}");
            assert!((mp.vertices[st.a.vertex as usize] - Vec2::new(500.0 - 100.0 * f, 120.0)).length() < 1e-6);
        }
        // The stitched vertices are on the line's chain of edges.
        let chain = &m.lines.iter().find(|l| l.line == 0).unwrap().vertices;
        assert!(along(0).all(|st| chain.contains(&st.b.vertex)));
        // The dart legs: from the outline to the shared tip.
        let legs: Vec<_> = along(1).collect();
        assert!(legs.len() > 5);
        assert!((legs[0].a.vertex as usize) < m.boundary.len() && (legs[0].b.vertex as usize) < m.boundary.len());
        let tip = legs.last().unwrap();
        assert_eq!(tip.a.vertex, tip.b.vertex);
    }

    #[test]
    fn tiny_pieces_still_mesh() {
        let pat = Pattern { pieces: vec![rect("tab", 0.0, 4.0, 3.0)], ..Default::default() };
        let gm = mesh_pattern(&pat, &opts(20.0));
        let m = gm.pieces[0].as_ref().unwrap();
        assert_valid(m, 12.0);
    }

    #[test]
    fn cutout_removes_triangles_inside_closed_hole() {
        let mut p = rect("panel", 0.0, 200.0, 200.0);
        let hole = InternalLine::rectangle(Vec2::new(60.0, 120.0), 80.0, 30.0, LineKind::Cutout).unwrap();
        p.internals.push(hole);
        let pat = Pattern { pieces: vec![p], ..Default::default() };
        let gm = mesh_pattern(&pat, &opts(15.0));
        let m = gm.pieces[0].as_ref().unwrap();
        // Area is 200*200 - 80*30 = 37600, all triangles CCW, Euler characteristic 0 (annulus).
        assert!(m.triangles.iter().all(|t| tri_area(m.tri(t)) > 0.0));
        assert!((m.area() - (40_000.0 - 2_400.0)).abs() < 1.0, "area {}", m.area());
        let mut count: HashMap<(u32, u32), usize> = HashMap::new();
        for t in &m.triangles {
            for (a, b) in [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])] {
                *count.entry((a.min(b), a.max(b))).or_default() += 1;
            }
        }
        assert!(count.values().all(|&c| c <= 2));
        let (v, e, f) = (m.vertices.len() as i64, count.len() as i64, m.triangles.len() as i64);
        assert_eq!(v - e + f, 0, "disc with one hole has Euler characteristic 0");
        // No triangle centroid falls inside the hole.
        for t in &m.triangles {
            let [a, b, c] = t.map(|i| m.vertices[i as usize]);
            let mid = Vec2::new((a.x + b.x + c.x) / 3.0, (a.y + b.y + c.y) / 3.0);
            assert!(!(mid.x > 60.5 && mid.x < 139.5 && mid.y > 120.5 && mid.y < 149.5), "triangle inside cutout at {mid:?}");
        }
    }

    #[test]
    fn per_piece_particle_distance_and_pins_mesh_cleanly() {
        let mut body = rect("body", 0.0, 200.0, 200.0);
        let mut strap = rect("strap", 250.0, 30.0, 200.0);
        strap.particle_distance = Some(8.0);
        strap.pins.push(OutlinePos::new(2, 0.5)); // middle of top edge (265, 200)
        body.pins.push(OutlinePos::new(0, 0.0));
        let seam = Seam { a: span(0, 1, true), b: span(1, 3, false) };
        let pat = Pattern { pieces: vec![body, strap], seams: vec![seam], ..Default::default() };
        let gm = mesh_pattern(&pat, &opts(25.0));
        let mb = gm.pieces[0].as_ref().unwrap();
        let ms = gm.pieces[1].as_ref().unwrap();
        assert_valid(mb, 40_000.0);
        assert_valid(ms, 6_000.0);
        // Finer strap has multiple vertices across its 30 mm width and along the seam.
        assert!(ms.vertices.len() > 80, "expected fine strap mesh, got {}", ms.vertices.len());
        assert!(gm.stitches.len() >= 25, "seam sampled at finer piece's resolution");
        assert_eq!(ms.pins.len(), 1);
        let pin_pos = ms.vertices[ms.pins[0] as usize];
        assert!((pin_pos - Vec2::new(265.0, 200.0)).length() < 1e-4, "{pin_pos:?}");
    }
}
