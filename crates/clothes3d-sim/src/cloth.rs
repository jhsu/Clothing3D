//! The simulated garment and its Vertex Block Descent time stepping.

use std::collections::HashMap;
use std::ops::Range;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering::Relaxed;

use clothes3d_core::mesh::GarmentMesh;
use clothes3d_core::model::{LineKind, Vec2};
use glam::{DMat3, DQuat, DVec2, DVec3};

use crate::bending::{self, Bend};
use crate::collider::Collider;
use crate::coloring;
use crate::fabric::Fabric;
use crate::membrane::Membrane;
use crate::self_contact::{self, Contact, Grid};

/// Initial guesses for a sub-step's solve.
#[derive(Clone, Copy)]
enum Guess {
    Still,
    Adaptive,
    FreeFall,
}

/// Halvings tried before a vertex update is given up.
const LINE_SEARCH_STEPS: usize = 8;

/// Extra stiffness of a pressed crease along a fold line, per metre of
/// line, as a multiple of the fabric's bending rigidity (1/m). Per length
/// rather than per triangle so it holds the same however fine the mesh.
const CREASE: f64 = 5_000.0;

/// Solver settings.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SimParams {
    /// Time advanced by one [`Cloth::step`] (s).
    pub dt: f64,
    /// Sub-steps per step; more resolve fast motion and stiff fabric better.
    pub substeps: u32,
    /// Sweeps over all vertices per sub-step; more converge closer to the
    /// exact implicit step (less spurious stretch).
    pub iterations: u32,
    pub gravity: DVec3,
    /// Stiffness of the springs pulling stitched vertices together (N/m).
    pub stitch_stiffness: f64,
    /// Time over which [`Cloth::close_seams`] draws gaping seams shut (s).
    /// Full-strength springs across a wide gap would snap the pieces
    /// together hard enough to tear through the body.
    pub seam_closing_time: f64,
    /// Longest time (s) spent first moving pieces with open seams as solid
    /// sheets towards the pieces they're sewn to, before seams close; 0
    /// skips it. Closing then starts from pieces already facing each other,
    /// instead of bending them into place from wherever they started.
    pub align_time: f64,
    /// Penalty stiffness of collider and cloth-on-cloth contact (N/m).
    pub contact_stiffness: f64,
    /// Keep the cloth from passing through itself.
    pub self_collision: bool,
    /// Distance cloth layers are held apart (m).
    pub self_contact_radius: f64,
    /// Sliding speed below which friction holds the cloth still (m/s).
    pub static_friction_speed: f64,
    /// Stiffness of the spring pulling a vertex towards where it's dragged
    /// ([`Cloth::pull`]) (N/m).
    pub pull_stiffness: f64,
    /// Air drag: fraction of a vertex's velocity resisted per second (1/s).
    /// Stretch and bending damping only resist deformation, so this is
    /// what lets a swinging garment come to rest.
    pub air_damping: f64,
    /// Chebyshev acceleration's spectral radius estimate, in [0, 1); 0 turns
    /// it off. Each extrapolation is kept only if it lowers the energy.
    pub acceleration: f64,
}

impl Default for SimParams {
    fn default() -> Self {
        Self {
            dt: 1.0 / 60.0,
            substeps: 1,
            iterations: 10,
            gravity: DVec3::new(0.0, -9.81, 0.0),
            stitch_stiffness: 2_000.0,
            seam_closing_time: 0.5,
            align_time: 1.0,
            contact_stiffness: 10_000.0,
            self_collision: true,
            self_contact_radius: 0.003,
            static_friction_speed: 0.01,
            pull_stiffness: 1_000.0,
            air_damping: 1.0,
            acceleration: 0.9,
        }
    }
}

/// Where a flat piece starts out in 3D: pattern point `(x, y)` (mm) goes
/// to `origin + x_axis·x + y_axis·y` with `x`, `y` in metres.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placement {
    pub origin: DVec3,
    pub x_axis: DVec3,
    pub y_axis: DVec3,
}

impl Placement {
    /// The pattern's own layout, standing in the XY plane at depth `z`.
    pub fn flat(z: f64) -> Self {
        Self { origin: DVec3::new(0.0, 0.0, z), x_axis: DVec3::X, y_axis: DVec3::Y }
    }

    pub fn apply(&self, p: Vec2) -> DVec3 {
        self.origin + self.x_axis * (p.x * 1e-3) + self.y_axis * (p.y * 1e-3)
    }
}

impl Default for Placement {
    fn default() -> Self {
        Self::flat(0.0)
    }
}

/// How one pattern piece is simulated.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PieceSetup {
    pub fabric: Fabric,
    /// Direction of the grain line (warp), in degrees counter-clockwise
    /// from the pattern's +Y.
    pub grain: f64,
    pub placement: Placement,
}

/// Summary of one step, e.g. to tell when the drape has settled.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct StepStats {
    pub kinetic_energy: f64,
    pub max_speed: f64,
    /// Root-mean-square speed, weighted by mass: how much the garment as a
    /// whole still moves, unswayed by a few restless vertices.
    pub rms_speed: f64,
}

/// Elements touching one vertex, with the vertex's corner in each.
#[derive(Clone, Debug, Default)]
struct Incident {
    membranes: Vec<(u32, u8)>,
    bends: Vec<(u32, u8)>,
    /// Vertices stitched to this one, and the stitch.
    stitched: Vec<(u32, u32)>,
}

/// A garment being simulated: every meshed piece's vertices in one array.
#[derive(Clone, Debug)]
pub struct Cloth {
    pub params: SimParams,
    x: Vec<DVec3>,
    v: Vec<DVec3>,
    /// Velocities one sub-step earlier, to estimate acceleration.
    v_prev: Vec<DVec3>,
    /// Positions at the start of the current sub-step.
    x_start: Vec<DVec3>,
    /// Inertial target: where each vertex would go with no internal forces.
    y: Vec<DVec3>,
    mass: Vec<f64>,
    pinned: Vec<bool>,
    fabrics: Vec<Fabric>,
    /// Index into `fabrics` per vertex.
    vertex_fabric: Vec<u32>,
    membranes: Vec<Membrane>,
    bends: Vec<Bend>,
    incident: Vec<Incident>,
    colors: Vec<Vec<u32>>,
    /// Vertex range of each pattern piece, `None` if it didn't mesh.
    pieces: Vec<Option<Range<u32>>>,
    /// Gap across each stitch when seam closing started.
    stitch_gap: Vec<f64>,
    /// Fraction of `stitch_gap` still allowed, falling from 1 to 0 while
    /// seams close.
    closing: f64,
    /// Time left (s) to move pieces as solid sheets before seams close.
    aligning: f64,
    /// While aligning: how far each piece is held out from the colliders
    /// (m), at least as far as it started (up to a limit) so layers stay
    /// in order; and the total stitch gap a few steps back, with the step
    /// count, to stop once pieces no longer come closer.
    align_clearance: Vec<f64>,
    align_progress: (f64, u32),
    /// Colliders each vertex could touch this sub-step: vertex `i`'s are
    /// `near[near_start[i]..near_start[i + 1]]`. Most of a body's shapes
    /// are far from any one vertex, so this saves testing them all.
    near_start: Vec<u32>,
    near: Vec<u16>,
    /// Mesh edges, for edge–edge contact, and the edges of each triangle
    /// that it owns (the first triangle with it), to find edges near an
    /// edge through the triangle grid.
    edges: Vec<[u32; 2]>,
    owned_edges: Vec<Vec<u32>>,
    /// Per vertex, the vertices within [`self_contact::SKIP_HOPS`] of it,
    /// sorted: pairs among them aren't contacts.
    skip: Vec<Vec<u32>>,
    /// Self-contacts this sub-step; vertex `i` is corner `slot` of
    /// `contacts[c]` for each `(c, slot)` in
    /// `contact_of[contact_start[i]..contact_start[i + 1]]`.
    contacts: Vec<Contact>,
    contact_start: Vec<u32>,
    contact_of: Vec<(u32, u8)>,
    /// How far each vertex may move from where it was at the last
    /// detection (m), and where that was.
    bound: Vec<f64>,
    x_detect: Vec<DVec3>,
    /// Vertices were moved from outside since the last detection.
    moved_since_detection: bool,
    /// Per vertex while the cloth is being dragged (else empty): where it's
    /// pulled to and how strongly, as a fraction of the pull stiffness.
    pulled: Vec<Option<(DVec3, f64)>>,
    /// Mean rest edge length (m), to size the contact grid.
    edge_length: f64,
    /// Each vertex in its piece's rest shape (rigidly placed), to measure
    /// distances through the cloth.
    rest: Vec<DVec3>,
    /// Per vertex, `(other piece, distance)` to the nearest vertex of its
    /// own piece sewn to that piece.
    to_seam: Vec<Vec<(u32, f64)>>,
}

/// Self-contact query radius, in contact radii: pairs further apart than
/// this can't come into contact before the next detection (each side moves
/// under [`self_contact::BOUND`] of the gap), so give vertices room to move.
const QUERY_RADII: f64 = 3.0;

/// Pairs closer than this many contact radii become contacts, pushing
/// apart once within one radius. Pairs between this and the query radius
/// can come a little closer than a radius before the next detection picks
/// them up, but their bounds still keep them from passing through.
const KEEP_RADII: f64 = 2.0;

/// Most extra self-contact detections in one sub-step, for vertices that
/// reached their bound.
const MAX_REDETECTIONS: u32 = 3;

/// How far past the cloth's thickness a collider counts as near (m), on
/// top of how far the vertex could travel in the sub-step.
const NEAR_MARGIN: f64 = 0.01;

/// Gaps under this (m) are left to the springs, without closing seams.
const CLOSED_GAP: f64 = 0.005;

/// While aligning: the fraction of its best-fit motion a piece makes per
/// step, how fast it may slide (m/s) and turn (rad/s), how far it's held
/// out from colliders (m), and the motion per step (m) under which it's
/// done.
const ALIGN_GAIN: f64 = 0.2;
const ALIGN_SPEED: f64 = 1.5;
const ALIGN_TURN: f64 = std::f64::consts::PI;
const ALIGN_CLEARANCE: f64 = 0.01;
const ALIGN_DONE: f64 = 5e-4;
/// A piece starting further out than this (m) may come in to it while
/// aligning; nearer, it keeps its distance, as an outer layer must.
const ALIGN_LAYER_LIMIT: f64 = 0.05;
/// Aligning stops when the total stitch gap shrank by less than this
/// fraction over [`ALIGN_WINDOW`] steps: pieces pressed against the form,
/// or held apart by another seam, have gone as far as they will.
const ALIGN_PROGRESS: f64 = 0.01;
const ALIGN_WINDOW: u32 = 6;

impl Cloth {
    /// Build from a meshed pattern, with one setup per pattern piece.
    pub fn new(garment: &GarmentMesh, setup: &[PieceSetup], params: SimParams) -> Self {
        assert_eq!(garment.pieces.len(), setup.len(), "one setup per pattern piece");
        let mut cloth = Self {
            params,
            x: Vec::new(),
            v: Vec::new(),
            v_prev: Vec::new(),
            x_start: Vec::new(),
            y: Vec::new(),
            mass: Vec::new(),
            pinned: Vec::new(),
            fabrics: setup.iter().map(|s| s.fabric).collect(),
            vertex_fabric: Vec::new(),
            membranes: Vec::new(),
            bends: Vec::new(),
            incident: Vec::new(),
            colors: Vec::new(),
            pieces: Vec::new(),
            stitch_gap: Vec::new(),
            closing: 0.0,
            aligning: 0.0,
            align_clearance: Vec::new(),
            align_progress: (f64::INFINITY, 0),
            near_start: Vec::new(),
            near: Vec::new(),
            edges: Vec::new(),
            owned_edges: Vec::new(),
            skip: Vec::new(),
            contacts: Vec::new(),
            contact_start: Vec::new(),
            contact_of: Vec::new(),
            bound: Vec::new(),
            x_detect: Vec::new(),
            moved_since_detection: true,
            pulled: Vec::new(),
            edge_length: 0.0,
            rest: Vec::new(),
            to_seam: Vec::new(),
        };

        for (pi, (mesh, s)) in garment.pieces.iter().zip(setup).enumerate() {
            let Ok(mesh) = mesh else {
                cloth.pieces.push(None);
                continue;
            };
            let base = cloth.x.len() as u32;
            cloth.pieces.push(Some(base..base + mesh.vertices.len() as u32));
            // Weft and warp axes in the pattern plane.
            let (sin, cos) = s.grain.to_radians().sin_cos();
            let (weft, warp) = (DVec2::new(cos, sin), DVec2::new(-sin, cos));
            let material: Vec<DVec2> = mesh
                .vertices
                .iter()
                .map(|p| {
                    let p = DVec2::new(p.x, p.y) * 1e-3;
                    DVec2::new(p.dot(weft), p.dot(warp))
                })
                .collect();
            for &p in &mesh.vertices {
                cloth.x.push(s.placement.apply(p));
                cloth.mass.push(0.0);
                cloth.vertex_fabric.push(pi as u32);
            }

            let stiffness = s.fabric.membrane();
            let mut areas = Vec::with_capacity(mesh.triangles.len());
            for t in &mesh.triangles {
                let rest = t.map(|i| material[i as usize]);
                let global = t.map(|i| base + i);
                let Some(m) = Membrane::new(global, rest, stiffness) else {
                    areas.push(0.0);
                    continue;
                };
                for &g in &global {
                    cloth.mass[g as usize] += s.fabric.density * m.area / 3.0;
                }
                areas.push(m.area);
                cloth.membranes.push(m);
            }

            // Rest angles of the edges along fold lines.
            let mut folds: HashMap<(u32, u32), f64> = HashMap::new();
            for line in &mesh.lines {
                let LineKind::Fold { angle } = line.kind else { continue };
                for w in line.vertices.windows(2) {
                    // The pattern's front faces along the triangles'
                    // normals; a positive angle folds away from them.
                    folds.insert((w[0].min(w[1]), w[0].max(w[1])), (angle - 180.0).to_radians());
                }
            }

            // Pair the two triangles on each interior edge. A triangle
            // (a, b, c) holds the directed edges a→b, b→c, c→a.
            let mut edges: HashMap<(u32, u32), (u32, usize)> = HashMap::new();
            for (ti, t) in mesh.triangles.iter().enumerate() {
                for k in 0..3 {
                    edges.insert((t[k], t[(k + 1) % 3]), (t[(k + 2) % 3], ti));
                }
            }
            for (&(a, b), &(opp_a, ta)) in &edges {
                // Visit each interior edge once, from its lower-index end.
                let Some(&(opp_b, tb)) = edges.get(&(b, a)) else { continue };
                if a > b || areas[ta] == 0.0 || areas[tb] == 0.0 {
                    continue;
                }
                let dir = material[b as usize] - material[a as usize];
                let len = dir.length();
                if len < 1e-12 {
                    continue;
                }
                // A fold along the warp bends the weft yarns, and vice versa.
                let d = dir / len;
                let rigidity = s.fabric.bend_weft * d.y * d.y + s.fabric.bend_warp * d.x * d.x;
                let mut k = rigidity * bending::shape_factor(len, areas[ta], areas[tb]);
                let rest = folds.get(&(a, b)).copied();
                if rest.is_some() {
                    k += rigidity * CREASE * len;
                }
                cloth.bends.push(Bend { v: [opp_a, opp_b, a, b].map(|i| base + i), k, rest: rest.unwrap_or(0.0) });
            }
        }

        let n = cloth.x.len();
        cloth.v = vec![DVec3::ZERO; n];
        cloth.v_prev = vec![DVec3::ZERO; n];
        cloth.x_start = cloth.x.clone();
        cloth.y = cloth.x.clone();
        cloth.pinned = vec![false; n];
        cloth.incident = vec![Incident::default(); n];
        let mut adjacency: Vec<Vec<u32>> = vec![Vec::new(); n];
        let mut link = |vs: &[u32]| {
            for &a in vs {
                for &b in vs {
                    if a != b {
                        adjacency[a as usize].push(b);
                    }
                }
            }
        };
        for (i, m) in cloth.membranes.iter().enumerate() {
            for (c, &v) in m.v.iter().enumerate() {
                cloth.incident[v as usize].membranes.push((i as u32, c as u8));
            }
            link(&m.v);
        }
        for (i, b) in cloth.bends.iter().enumerate() {
            for (c, &v) in b.v.iter().enumerate() {
                cloth.incident[v as usize].bends.push((i as u32, c as u8));
            }
            link(&b.v);
        }
        for st in &garment.stitches {
            let (Some(ra), Some(rb)) = (&cloth.pieces[st.a.piece], &cloth.pieces[st.b.piece]) else {
                continue;
            };
            let (a, b) = (ra.start + st.a.vertex, rb.start + st.b.vertex);
            if a != b {
                let k = cloth.stitch_gap.len() as u32;
                cloth.stitch_gap.push(0.0);
                cloth.incident[a as usize].stitched.push((b, k));
                cloth.incident[b as usize].stitched.push((a, k));
                link(&[a, b]);
            }
        }
        for adj in &mut adjacency {
            adj.sort_unstable();
            adj.dedup();
        }
        cloth.colors = coloring::color(&adjacency);
        cloth.build_skip_sets();
        cloth.bound = vec![f64::INFINITY; n];
        cloth.x_detect = cloth.x.clone();
        cloth.contact_start = vec![0; n + 1];
        cloth
    }

    /// Mesh edges, and for each vertex the vertices a few hops away along
    /// edges and stitches.
    fn build_skip_sets(&mut self) {
        let n = self.x.len();
        let mut links: Vec<Vec<u32>> = vec![Vec::new(); n];
        let mut edges = Vec::new();
        for m in &self.membranes {
            for k in 0..3 {
                let (a, b) = (m.v[k], m.v[(k + 1) % 3]);
                edges.push([a.min(b), a.max(b)]);
            }
        }
        edges.sort_unstable();
        edges.dedup();
        let mut total = 0.0;
        for &[a, b] in &edges {
            links[a as usize].push(b);
            links[b as usize].push(a);
            total += (self.x[a as usize] - self.x[b as usize]).length();
        }
        self.edge_length = if edges.is_empty() { 0.01 } else { total / edges.len() as f64 };
        for (i, inc) in self.incident.iter().enumerate() {
            for &(j, _) in &inc.stitched {
                links[i].push(j);
            }
        }
        // Breadth-first out to SKIP_HOPS from each vertex.
        let mut seen = vec![u32::MAX; n];
        self.skip = (0..n)
            .map(|start| {
                let mut out = vec![start as u32];
                seen[start] = start as u32;
                let mut frontier = vec![start as u32];
                for _ in 0..self_contact::SKIP_HOPS {
                    let mut next = Vec::new();
                    for &v in &frontier {
                        for &w in &links[v as usize] {
                            if seen[w as usize] != start as u32 {
                                seen[w as usize] = start as u32;
                                out.push(w);
                                next.push(w);
                            }
                        }
                    }
                    frontier = next;
                }
                out.sort_unstable();
                out
            })
            .collect();
        let mut owner = vec![u32::MAX; edges.len()];
        self.owned_edges = vec![Vec::new(); self.membranes.len()];
        for (t, m) in self.membranes.iter().enumerate() {
            for k in 0..3 {
                let (a, b) = (m.v[k], m.v[(k + 1) % 3]);
                let e = edges.binary_search(&[a.min(b), a.max(b)]).unwrap();
                if owner[e] == u32::MAX {
                    owner[e] = t as u32;
                    self.owned_edges[t].push(e as u32);
                }
            }
        }
        self.edges = edges;

        // Distances through the cloth: within a piece the rest distance;
        // between pieces, via the seam joining them.
        self.rest = self.x.clone();
        let mut seam_vertices: HashMap<(u32, u32), Vec<u32>> = HashMap::new();
        for (i, inc) in self.incident.iter().enumerate() {
            for &(j, _) in &inc.stitched {
                let (a, b) = (self.vertex_fabric[i], self.vertex_fabric[j as usize]);
                if a != b {
                    seam_vertices.entry((a, b)).or_default().push(i as u32);
                }
            }
        }
        self.to_seam = vec![Vec::new(); n];
        for (&(piece, other), seam) in &seam_vertices {
            for v in 0..n {
                if self.vertex_fabric[v] == piece {
                    let d = seam.iter().map(|&s| (self.rest[v] - self.rest[s as usize]).length()).fold(f64::MAX, f64::min);
                    self.to_seam[v].push((other, d));
                }
            }
        }
    }

    /// Shortest distance through the cloth from vertex `a` to vertex `b`
    /// (m), as far as it's cheap to tell: straight across their piece's
    /// rest shape, or via a seam between their two pieces; infinite if
    /// they're joined some other way, or not at all.
    fn cloth_distance(&self, a: u32, b: u32) -> f64 {
        let (pa, pb) = (self.vertex_fabric[a as usize], self.vertex_fabric[b as usize]);
        if pa == pb {
            return (self.rest[a as usize] - self.rest[b as usize]).length();
        }
        let via = |v: u32, other: u32| self.to_seam[v as usize].iter().find(|s| s.0 == other).map(|s| s.1);
        match (via(a, pb), via(b, pa)) {
            (Some(x), Some(y)) => x + y,
            _ => f64::INFINITY,
        }
    }

    /// Whether primitives `d` apart, with corners `v` (the first `split` on
    /// one side) are folded onto each other rather than just neighbours in
    /// a smooth stretch of cloth: much closer than through the cloth.
    fn folded(&self, v: &[u32; 4], split: usize, d: f64) -> bool {
        let mut through = f64::INFINITY;
        for &a in &v[..split] {
            for &b in &v[split..] {
                through = through.min(self.cloth_distance(a, b));
            }
        }
        d < self_contact::FOLD * through
    }

    pub fn positions(&self) -> &[DVec3] {
        &self.x
    }

    /// Mass of vertex `i` (kg): its share of the cloth around it.
    pub fn mass(&self, i: usize) -> f64 {
        self.mass[i]
    }

    pub fn velocities(&self) -> &[DVec3] {
        &self.v
    }

    /// Global vertex range of pattern piece `piece`; its vertices are in
    /// the order of the piece's mesh.
    pub fn piece_vertices(&self, piece: usize) -> Option<Range<u32>> {
        self.pieces.get(piece).cloned().flatten()
    }

    /// All triangles, as global vertex indices.
    pub fn triangles(&self) -> impl Iterator<Item = [u32; 3]> + '_ {
        self.membranes.iter().map(|m| m.v)
    }

    /// Largest principal stretch minus one, per triangle (same order as
    /// [`Self::triangles`]).
    pub fn triangle_strains(&self) -> Vec<f64> {
        self.membranes.iter().map(|m| m.strain(m.v.map(|i| self.x[i as usize]))).collect()
    }

    /// Number of color groups: sequential phases per iteration.
    pub fn color_count(&self) -> usize {
        self.colors.len()
    }

    /// Move vertex `i` to `p`, at rest.
    pub fn set_position(&mut self, i: usize, p: DVec3) {
        self.moved_since_detection = true;
        self.x[i] = p;
        self.v[i] = DVec3::ZERO;
        self.v_prev[i] = DVec3::ZERO;
    }

    /// How far the cloth is from static equilibrium: the largest net force
    /// on any free vertex (internal forces, gravity, contact), relative to
    /// that vertex's weight. Kinetic energy alone can't tell, since an
    /// unconverged solve can creep slowly far from equilibrium.
    pub fn residual(&self, colliders: &[Collider]) -> f64 {
        let h = self.params.dt / self.params.substeps.max(1) as f64;
        // With no motion this sub-step, the local force is the net force.
        let mut probe = self.clone();
        probe.x_start.copy_from_slice(&probe.x);
        let g = self.params.gravity;
        for i in 0..probe.x.len() {
            probe.y[i] = probe.x[i] + g * (h * h);
        }
        probe.find_near(colliders);
        probe.find_self_contacts();
        let weight = g.length().max(1e-12);
        (0..probe.x.len())
            .filter(|&i| !probe.pinned[i] && probe.mass[i] > 0.0)
            .map(|i| probe.local_force(i, h, colliders).1.length() / (probe.mass[i] * weight))
            .fold(0.0, f64::max)
    }

    /// Draw seams shut gradually from where the pieces are now, over
    /// [`SimParams::seam_closing_time`], with gravity held off meanwhile so
    /// pieces don't fall away before they're sewn; first, for up to
    /// [`SimParams::align_time`], move the pieces with open seams as solid
    /// sheets towards their partners. Seams already closed are left as
    /// they are.
    pub fn close_seams(&mut self) {
        let open = self.measure_gaps() > CLOSED_GAP;
        self.aligning = if open { self.params.align_time.max(0.0) } else { 0.0 };
        self.align_progress = (f64::INFINITY, 0);
        self.align_clearance.clear();
        self.closing = if open && self.params.seam_closing_time > 0.0 { 1.0 } else { 0.0 };
    }

    /// Record each stitch's gap as where closing starts from; the widest.
    fn measure_gaps(&mut self) -> f64 {
        let mut widest = 0.0f64;
        for (i, inc) in self.incident.iter().enumerate() {
            for &(j, k) in &inc.stitched {
                let gap = (self.x[i] - self.x[j as usize]).length();
                self.stitch_gap[k as usize] = gap;
                widest = widest.max(gap);
            }
        }
        widest
    }

    /// Whether seams are still being drawn shut (or pieces brought
    /// together first).
    pub fn closing_seams(&self) -> bool {
        self.closing > 0.0 || self.aligning > 0.0
    }

    /// Whether pieces are still moving as solid sheets towards each other,
    /// before their seams close.
    pub fn aligning(&self) -> bool {
        self.aligning > 0.0
    }

    /// One step of moving pieces as solid sheets: each piece with an open
    /// stitch slides and turns some way towards the best rigid fit of its
    /// stitches onto their partners (half way where the partner moves too),
    /// then is pushed back out of any collider it entered. Pieces whose
    /// stitches are all closed hold still, so one piece arranged anew comes
    /// to an already sewn garment rather than dragging it along. Stitches
    /// within one piece, such as a dart's, close by bending it instead, so
    /// they don't count here. Returns whether every piece has all but
    /// stopped.
    fn align_step(&mut self, dt: f64, colliders: &[Collider]) -> bool {
        let mut piece_of = vec![u32::MAX; self.x.len()];
        for (pi, r) in self.pieces.iter().enumerate() {
            if let Some(r) = r {
                piece_of[r.start as usize..r.end as usize].fill(pi as u32);
            }
        }
        let mut moving = vec![false; self.pieces.len()];
        let across = |i: usize, j: u32| piece_of[i] != piece_of[j as usize];
        for (i, inc) in self.incident.iter().enumerate() {
            if inc.stitched.iter().any(|&(j, _)| across(i, j) && (self.x[i] - self.x[j as usize]).length() > CLOSED_GAP) {
                moving[piece_of[i] as usize] = true;
            }
        }
        // Pieces with pinned vertices hold still during alignment so pins stay put.
        for (pi, r) in self.pieces.iter().enumerate() {
            if let Some(r) = r
                && self.pinned[r.start as usize..r.end as usize].iter().any(|&p| p)
            {
                moving[pi] = false;
            }
        }
        if self.align_clearance.is_empty() {
            self.align_clearance = self
                .pieces
                .iter()
                .map(|r| {
                    let r = r.clone().unwrap_or(0..0);
                    let start = (self.x[r.start as usize..r.end as usize].iter())
                        .flat_map(|&p| colliders.iter().map(move |c| c.distance(p).0))
                        .fold(f64::INFINITY, f64::min);
                    start.clamp(ALIGN_CLEARANCE, ALIGN_LAYER_LIMIT.max(ALIGN_CLEARANCE))
                })
                .collect();
        }
        let mut furthest = 0.0f64;
        let mut motions = Vec::new();
        for (pi, r) in self.pieces.iter().enumerate() {
            let Some(r) = r.clone().filter(|_| moving[pi]) else { continue };
            // Where each stitched vertex should go.
            let mut pulls = Vec::new();
            for i in r.clone() {
                for &(j, _) in self.incident[i as usize].stitched.iter().filter(|&&(j, _)| across(i as usize, j)) {
                    let share = if moving[piece_of[j as usize] as usize] { 0.5 } else { 1.0 };
                    pulls.push((self.x[i as usize], (self.x[j as usize] - self.x[i as usize]) * share));
                }
            }
            if pulls.is_empty() {
                continue;
            }
            // Best rigid fit, linearized: a shift and a small turn about
            // the stitches' middle, the turn solved through their inertia
            // (eased, as a single straight seam has none about its line).
            let n = pulls.len() as f64;
            let center = pulls.iter().map(|p| p.0).sum::<DVec3>() / n;
            let shift = pulls.iter().map(|p| p.1).sum::<DVec3>() / n;
            let mut inertia = DMat3::ZERO;
            let mut torque = DVec3::ZERO;
            for &(p, d) in &pulls {
                let arm = p - center;
                inertia += DMat3::from_diagonal(DVec3::splat(arm.length_squared())) - DMat3::from_cols(arm * arm.x, arm * arm.y, arm * arm.z);
                torque += arm.cross(d - shift);
            }
            let ease = 1e-3 * (inertia.x_axis.x + inertia.y_axis.y + inertia.z_axis.z) + 1e-12;
            inertia += DMat3::from_diagonal(DVec3::splat(ease));
            let mut turn = inertia.inverse() * torque * ALIGN_GAIN;
            let mut shift = shift * ALIGN_GAIN;
            shift = shift.clamp_length_max(ALIGN_SPEED * dt);
            turn = turn.clamp_length_max(ALIGN_TURN * dt);
            let reach = pulls.iter().map(|p| (p.0 - center).length()).fold(0.0, f64::max);
            furthest = furthest.max(shift.length() + turn.length() * reach);
            motions.push((pi, r, center, shift, turn));
        }
        for (pi, r, center, shift, turn) in motions {
            let clearance = self.align_clearance[pi];
            let q = DQuat::from_scaled_axis(turn);
            let range = r.start as usize..r.end as usize;
            for p in &mut self.x[range.clone()] {
                *p = center + shift + q * (*p - center);
            }
            // Out of whatever it was moved into, deepest point first.
            for _ in 0..4 {
                let mut deepest = (0.0, DVec3::ZERO);
                for &p in &self.x[range.clone()] {
                    for c in colliders {
                        let (d, normal) = c.distance(p);
                        if clearance - d > deepest.0 {
                            deepest = (clearance - d, normal);
                        }
                    }
                }
                if deepest.0 <= 0.0 {
                    break;
                }
                for p in &mut self.x[range.clone()] {
                    *p += deepest.1 * deepest.0;
                }
            }
        }
        self.v.fill(DVec3::ZERO);
        self.v_prev.fill(DVec3::ZERO);
        self.moved_since_detection = true;
        let total: f64 = (self.incident.iter().enumerate())
            .flat_map(|(i, inc)| inc.stitched.iter().map(move |&(j, _)| (i, j as usize)))
            .map(|(i, j)| (self.x[i] - self.x[j]).length())
            .sum();
        // Compare against the total a window of steps back.
        let (before, steps) = self.align_progress;
        let window_done = before.is_infinite() || steps + 1 >= ALIGN_WINDOW;
        let stalled = window_done && total > before * (1.0 - ALIGN_PROGRESS);
        self.align_progress = if window_done { (total, 0) } else { (before, steps + 1) };
        furthest < ALIGN_DONE || stalled
    }

    /// Gravity felt now: none while seams close.
    fn gravity(&self) -> DVec3 {
        if self.closing_seams() { DVec3::ZERO } else { self.params.gravity }
    }

    /// Rest length of stitch `k` (m): its gap shrinking while seams close.
    fn stitch_rest(&self, k: u32) -> f64 {
        self.stitch_gap[k as usize] * self.closing
    }

    /// Change the solver's settings mid-simulation. Contacts are found
    /// afresh on the next step, as self-collision may have just been
    /// turned on or the contact radius changed.
    pub fn set_params(&mut self, params: SimParams) {
        self.params = params;
        self.moved_since_detection = true;
    }

    /// Drag the cloth: pull each `(vertex, target, weight)` towards its
    /// target with a spring of `weight` × [`SimParams::pull_stiffness`].
    /// Pulling a patch with weights fading towards its edge tugs the cloth
    /// rather than a single point. Empty lets go.
    pub fn pull(&mut self, pulls: &[(usize, DVec3, f64)]) {
        self.pulled.clear();
        if pulls.is_empty() {
            return;
        }
        self.pulled.resize(self.x.len(), None);
        for &(i, target, weight) in pulls {
            if let Some(slot) = self.pulled.get_mut(i) {
                *slot = Some((target, weight.clamp(0.0, 1.0)));
            }
        }
    }

    /// The pull's energy, gradient and Hessian on vertex `i` at `p`.
    fn pull_terms(&self, i: usize, p: DVec3) -> Option<(f64, DVec3, f64)> {
        let (target, weight) = self.pulled.get(i).copied().flatten()?;
        let k = self.params.pull_stiffness * weight;
        Some((0.5 * k * (p - target).length_squared(), (p - target) * k, k))
    }

    /// Hold vertex `i` at `target`, or release it with `None`.
    pub fn pin(&mut self, i: usize, target: Option<DVec3>) {
        self.moved_since_detection = true;
        self.pinned[i] = target.is_some();
        if let Some(p) = target {
            self.x[i] = p;
            self.v[i] = DVec3::ZERO;
            self.v_prev[i] = DVec3::ZERO;
        }
    }

    /// Advance by `params.dt`.
    pub fn step(&mut self, colliders: &[Collider]) -> StepStats {
        if self.aligning > 0.0 {
            let dt = self.params.dt;
            let done = self.align_step(dt, colliders);
            self.aligning = if done { 0.0 } else { (self.aligning - dt).max(0.0) };
            if self.aligning == 0.0 && self.measure_gaps() <= CLOSED_GAP {
                self.closing = 0.0;
            }
            return StepStats::default();
        }
        let substeps = self.params.substeps.max(1);
        let h = self.params.dt / substeps as f64;
        let mut stats = StepStats::default();
        for _ in 0..substeps {
            self.substep(h, colliders);
            if self.closing > 0.0 {
                // Snap rounding leftovers, so N steps of dt close in N·dt.
                let left = self.closing - h / self.params.seam_closing_time;
                self.closing = if left > 1e-9 { left } else { 0.0 };
            }
        }
        let mut mass = 0.0;
        for (v, m) in self.v.iter().zip(&self.mass) {
            stats.kinetic_energy += 0.5 * m * v.length_squared();
            stats.max_speed = stats.max_speed.max(v.length());
            mass += m;
        }
        stats.rms_speed = (2.0 * stats.kinetic_energy / mass.max(1e-30)).sqrt();
        stats
    }

    fn substep(&mut self, h: f64, colliders: &[Collider]) {
        self.x_start.copy_from_slice(&self.x);
        let gravity = self.gravity();
        for i in 0..self.x.len() {
            if !self.pinned[i] {
                self.y[i] = self.x[i] + self.v[i] * h + gravity * (h * h);
            }
        }
        self.find_near(colliders);
        // The last detection still holds while every vertex is headed for
        // somewhere within its bound; slow cloth rarely needs a new one.
        let outgrown = self.moved_since_detection
            || (0..self.x.len()).any(|i| (self.y[i] - self.x_detect[i]).length() > self.bound[i] * 0.5);
        if outgrown || !self.params.self_collision {
            self.find_self_contacts();
        }
        // Start from the best of three guesses: staying put, the adaptive
        // guess, and free fall. The solve only lowers the incremental
        // potential from its start, so never starting above staying put
        // keeps it from adding energy, converged or not.
        //
        // The adaptive guess (VBD's adaptive initialization) coasts with
        // only as much of gravity as the vertex actually fell by last
        // sub-step: starting resting cloth from full free fall biases an
        // unconverged solve towards extra sag. Free fall in turn wins for
        // falling cloth, which the solve alone would slow down.
        let mut best = (self.incremental_potential(h, colliders), Guess::Still);
        for guess in [Guess::Adaptive, Guess::FreeFall] {
            self.start_from(guess, h);
            let e = self.incremental_potential(h, colliders);
            if e < best.0 {
                best = (e, guess);
            }
        }
        self.start_from(best.1, h);

        let rho = self.params.acceleration;
        // The two previous iterates, for Chebyshev acceleration.
        let (mut older, mut old) = if rho > 0.0 { (self.x.clone(), self.x.clone()) } else { (Vec::new(), Vec::new()) };
        let mut omega = 1.0;
        let mut redetections = 0;
        for iter in 0..self.params.iterations {
            let mut held = false;
            for c in 0..self.colors.len() {
                let updates = par_map(&self.colors[c], |i| self.solve_vertex(i as usize, h, colliders));
                for (&i, (p, h)) in self.colors[c].iter().zip(updates) {
                    self.x[i as usize] = p;
                    held |= h;
                }
            }
            if rho > 0.0 {
                omega = match iter {
                    0 => 1.0,
                    1 => 2.0 / (2.0 - rho * rho),
                    _ => 4.0 / (4.0 - rho * rho * omega),
                };
                if iter > 0 {
                    // Extrapolation isn't a descent step; keep it only if it
                    // lowers the potential, so it can't add energy either.
                    let before = self.incremental_potential(h, colliders);
                    let swept = self.x.clone();
                    for (i, &prev) in older.iter().enumerate() {
                        if !self.pinned[i] {
                            let p = prev + (self.x[i] - prev) * omega;
                            self.x[i] = self.within_bound(i, p).0;
                        }
                    }
                    if self.incremental_potential(h, colliders) > before {
                        self.x = swept;
                        omega = 1.0;
                    }
                }
                std::mem::swap(&mut older, &mut old);
                old.copy_from_slice(&self.x);
            }
            // A vertex the bound held back needs a new one from where it
            // is, as OGC does: detect again (a few times at most).
            if held && redetections < MAX_REDETECTIONS && iter + 1 < self.params.iterations {
                self.find_self_contacts();
                redetections += 1;
            }
        }

        self.v_prev.copy_from_slice(&self.v);
        for i in 0..self.x.len() {
            self.v[i] = if self.pinned[i] { DVec3::ZERO } else { (self.x[i] - self.x_start[i]) / h };
        }
    }

    /// Note, for every vertex, the colliders it could reach this sub-step:
    /// within its thickness plus a margin plus twice the distance to its
    /// inertial target.
    fn find_near(&mut self, colliders: &[Collider]) {
        self.near_start.clear();
        self.near.clear();
        self.near_start.push(0);
        for i in 0..self.x.len() {
            let reach = self.fabrics[self.vertex_fabric[i] as usize].thickness
                + NEAR_MARGIN
                + 2.0 * (self.y[i] - self.x_start[i]).length();
            for (k, col) in colliders.iter().enumerate() {
                if col.distance(self.x_start[i]).0 < reach {
                    self.near.push(k as u16);
                }
            }
            self.near_start.push(self.near.len() as u32);
        }
    }

    /// Find self-contacts and each vertex's bound (see [`self_contact`])
    /// from where the vertices are now: at a sub-step's start, and again
    /// mid-way when a vertex reaches its bound.
    fn find_self_contacts(&mut self) {
        let n = self.x.len();
        self.x_detect.copy_from_slice(&self.x);
        self.moved_since_detection = false;
        self.contacts.clear();
        self.contact_of.clear();
        if !self.params.self_collision || self.membranes.is_empty() {
            self.bound.fill(f64::INFINITY);
            self.contact_start.clear();
            self.contact_start.resize(n + 1, 0);
            return;
        }
        let r = self.params.self_contact_radius;
        let keep = KEEP_RADII * r;
        let query = QUERY_RADII * r;
        // Query radius: wide enough to keep every pair that could come into
        // contact, and that the bound allows each vertex its expected
        // motion. One for all, so a box padded by half of it on each side
        // finds exactly the pairs within it.
        let reach = (0..n)
            .map(|i| (self.y[i] - self.x[i]).length() / self_contact::BOUND)
            .fold(query, f64::max)
            * 1.2;
        let pad = DVec3::splat(0.5 * reach);
        let x = &self.x_detect;
        let skipped = |a: u32, b: u32| self.skip[a as usize].binary_search(&b).is_ok();
        let mut grid = Grid::new((self.edge_length * 3.0).max(reach));

        // Vertex–triangle pairs, from each vertex's side.
        let tris: Vec<(DVec3, DVec3)> = self
            .membranes
            .iter()
            .map(|m| {
                let p = m.v.map(|j| x[j as usize]);
                (p[0].min(p[1]).min(p[2]) - pad, p[0].max(p[1]).max(p[2]) + pad)
            })
            .collect();
        grid.build(tris.iter().copied());
        // Each vertex's nearest pair, as the bits of a non-negative float,
        // which order like the float: taken in parallel with a minimum.
        let nearest: Vec<AtomicU64> = (0..n).map(|_| AtomicU64::new(reach.to_bits())).collect();
        let note = |contact: &Contact, d: f64| {
            for &j in &contact.v {
                nearest[j as usize].fetch_min(d.to_bits(), Relaxed);
            }
        };
        let vertices: Vec<u32> = (0..n as u32).collect();
        let vt: Vec<Vec<Contact>> = par_map(&vertices, |v| {
            let p = x[v as usize];
            let query = (p - pad, p + pad);
            let mut kept = Vec::new();
            for c in grid.cells(query.0, query.1) {
                for t in grid.items(c) {
                    if self_contact::overlap_min(query, tris[t as usize]).is_none_or(|m| grid.cell_of(m) != c) {
                        continue;
                    }
                    let tv = self.membranes[t as usize].v;
                    if tv.iter().any(|&j| skipped(v, j)) {
                        continue;
                    }
                    let contact = Contact { v: [v, tv[0], tv[1], tv[2]], edge_edge: false };
                    let d = contact.distance(contact.v.map(|j| x[j as usize]));
                    if d < reach && self.folded(&contact.v, 1, d) {
                        note(&contact, d);
                        if d < keep {
                            kept.push(contact);
                        }
                    }
                }
            }
            kept
        });

        // Edge–edge pairs, each from its lower-numbered edge: the edges of
        // triangles near it, each through its owner so it's met once.
        let boxes: Vec<(DVec3, DVec3)> = self
            .edges
            .iter()
            .map(|&[a, b]| {
                let (a, b) = (x[a as usize], x[b as usize]);
                (a.min(b) - pad, a.max(b) + pad)
            })
            .collect();
        let edge_ids: Vec<u32> = (0..self.edges.len() as u32).collect();
        let ee: Vec<Vec<Contact>> = par_map(&edge_ids, |e| {
            let a = boxes[e as usize];
            let [a0, a1] = self.edges[e as usize];
            let mut kept = Vec::new();
            for c in grid.cells(a.0, a.1) {
                for t in grid.items(c) {
                    if self_contact::overlap_min(a, tris[t as usize]).is_none_or(|m| grid.cell_of(m) != c) {
                        continue;
                    }
                    for &f in &self.owned_edges[t as usize] {
                        if f <= e || self_contact::overlap_min(a, boxes[f as usize]).is_none() {
                            continue;
                        }
                        let [b0, b1] = self.edges[f as usize];
                        if skipped(a0, b0) || skipped(a0, b1) || skipped(a1, b0) || skipped(a1, b1) {
                            continue;
                        }
                        let contact = Contact { v: [a0, a1, b0, b1], edge_edge: true };
                        let at = contact.v.map(|j| x[j as usize]);
                        let d = contact.distance(at);
                        if d < reach && self.folded(&contact.v, 2, d) {
                            note(&contact, d);
                            // Edges closest at an end are a vertex–triangle
                            // contact already.
                            if d < keep && contact.edges_cross_inside(at) {
                                kept.push(contact);
                            }
                        }
                    }
                }
            }
            kept
        });
        let mut contacts = std::mem::take(&mut self.contacts);
        contacts.extend(vt.into_iter().flatten());
        contacts.extend(ee.into_iter().flatten());

        // Within the contact radius the contact pushes the pair apart, and
        // a bound shrinking with the gap would only stop it: count the gap
        // as at least the radius.
        for (b, d) in self.bound.iter_mut().zip(&nearest) {
            *b = self_contact::BOUND * f64::from_bits(d.load(Relaxed)).max(r);
        }
        // Who touches what.
        self.contact_start.clear();
        self.contact_start.resize(n + 1, 0);
        for c in &contacts {
            for &j in &c.v {
                self.contact_start[j as usize + 1] += 1;
            }
        }
        for i in 0..n {
            self.contact_start[i + 1] += self.contact_start[i];
        }
        let mut fill = self.contact_start.clone();
        self.contact_of.resize(contacts.len() * 4, (0, 0));
        for (ci, c) in contacts.iter().enumerate() {
            for (slot, &j) in c.v.iter().enumerate() {
                self.contact_of[fill[j as usize] as usize] = (ci as u32, slot as u8);
                fill[j as usize] += 1;
            }
        }
        self.contacts = contacts;
    }

    fn contacts_of(&self, i: usize) -> &[(u32, u8)] {
        &self.contact_of[self.contact_start[i] as usize..self.contact_start[i + 1] as usize]
    }

    /// `p`, pulled back to vertex `i`'s bound around where it was at the
    /// last detection, and whether it had to be.
    fn within_bound(&self, i: usize, p: DVec3) -> (DVec3, bool) {
        let d = p - self.x_detect[i];
        let limit = self.bound[i];
        let len = d.length();
        if len <= limit { (p, false) } else { (self.x_detect[i] + d * (limit / len), true) }
    }

    /// Self-contacts found this sub-step that are actually touching.
    pub fn self_contact_count(&self) -> usize {
        let (r, x) = (self.params.self_contact_radius, &self.x);
        self.contacts.iter().filter(|c| c.distance(c.v.map(|j| x[j as usize])) < r).count()
    }

    fn near_colliders<'a>(&'a self, i: usize, colliders: &'a [Collider]) -> impl Iterator<Item = &'a Collider> + 'a {
        let range = self.near_start[i] as usize..self.near_start[i + 1] as usize;
        self.near[range].iter().map(move |&k| &colliders[k as usize])
    }

    fn damping(&self, vertex: u32) -> f64 {
        self.fabrics[self.vertex_fabric[vertex as usize] as usize].damping
    }

    /// New position of vertex `i`: one Newton step on its local energy with
    /// every other vertex held fixed, and whether its bound held it back.
    fn solve_vertex(&self, i: usize, h: f64, colliders: &[Collider]) -> (DVec3, bool) {
        let xi = self.x[i];
        if self.pinned[i] {
            return (xi, false);
        }
        let (e0, f, hess) = self.local_force(i, h, colliders);
        let det = hess.determinant();
        if !det.is_finite() || det.abs() < 1e-30 {
            return (xi, false);
        }
        let step = hess.inverse() * f;
        if !step.is_finite() {
            return (xi, false);
        }
        // The bound is a ball holding `xi`, so the whole backtracking line
        // stays in it too.
        let (target, held) = self.within_bound(i, xi + step);
        let step = target - xi;
        // Backtrack until the local energy drops: on the nonlinear energy a
        // full Newton step can overshoot and pump energy into the cloth.
        let mut alpha = 1.0;
        for _ in 0..LINE_SEARCH_STEPS {
            let p = xi + step * alpha;
            if self.local_energy(i, p, h, colliders) <= e0 {
                return (p, held);
            }
            alpha *= 0.5;
        }
        (xi, false)
    }

    fn start_from(&mut self, guess: Guess, h: f64) {
        let gravity = self.gravity();
        let down = gravity.normalize_or_zero();
        for i in 0..self.x.len() {
            if self.pinned[i] {
                continue;
            }
            let guess = match guess {
                Guess::Still => self.x_start[i],
                Guess::FreeFall => self.y[i],
                Guess::Adaptive => {
                    let fell = ((self.v[i] - self.v_prev[i]) / h).dot(down).clamp(0.0, gravity.length());
                    self.x_start[i] + self.v[i] * h + down * (fell * h * h)
                }
            };
            self.x[i] = self.within_bound(i, guess).0;
        }
    }

    /// The energy each sub-step minimizes: inertia and air drag about the
    /// sub-step's start, plus elastic, stitch and contact energy.
    fn incremental_potential(&self, h: f64, colliders: &[Collider]) -> f64 {
        let vertex = |i: usize| {
            if self.pinned[i] {
                return 0.0;
            }
            let m = self.mass[i];
            let mut e = 0.5 * m / (h * h) * (self.x[i] - self.y[i]).length_squared()
                + 0.5 * m * self.params.air_damping / h * (self.x[i] - self.x_start[i]).length_squared();
            let thickness = self.fabrics[self.vertex_fabric[i] as usize].thickness;
            for col in self.near_colliders(i, colliders) {
                let gap = thickness - col.distance(self.x[i]).0;
                if gap > 0.0 {
                    e += 0.5 * self.params.contact_stiffness * gap * gap;
                }
            }
            if let Some((ep, _, _)) = self.pull_terms(i, self.x[i]) {
                e += ep;
            }
            for &(j, k) in &self.incident[i].stitched {
                // Each stitch is seen from both ends.
                let ks = self.params.stitch_stiffness;
                e += 0.5 * stitch_terms(self.x[i], self.x[j as usize], self.stitch_rest(k), ks).0;
            }
            e
        };
        let at = |j: u32| self.x[j as usize];
        let (r, k) = (self.params.self_contact_radius, self.params.contact_stiffness);
        par_sum(self.x.len(), vertex)
            + par_sum(self.contacts.len(), |c| self.contacts[c].energy(self.contacts[c].v.map(at), r, k))
            + par_sum(self.membranes.len(), |k| self.membranes[k].energy(self.membranes[k].v.map(at)))
            + par_sum(self.bends.len(), |k| self.bends[k].energy(self.bends[k].v.map(at)))
    }

    /// Vertex `i`'s share of the incremental potential with it moved to
    /// `p`: inertia, air drag, elastic energy of its elements, stitches and
    /// contact. Element damping and friction are left out; they only ever
    /// remove energy.
    fn local_energy(&self, i: usize, p: DVec3, h: f64, colliders: &[Collider]) -> f64 {
        let at = |j: u32| if j as usize == i { p } else { self.x[j as usize] };
        let inc = &self.incident[i];
        let mut e = 0.5 * self.mass[i] / (h * h) * (p - self.y[i]).length_squared()
            + 0.5 * self.mass[i] * self.params.air_damping / h * (p - self.x_start[i]).length_squared();
        for &(m, _) in &inc.membranes {
            let m = &self.membranes[m as usize];
            e += m.energy(m.v.map(at));
        }
        for &(b, _) in &inc.bends {
            let b = &self.bends[b as usize];
            e += b.energy(b.v.map(at));
        }
        for &(j, k) in &inc.stitched {
            e += stitch_terms(p, self.x[j as usize], self.stitch_rest(k), self.params.stitch_stiffness).0;
        }
        if let Some((ep, _, _)) = self.pull_terms(i, p) {
            e += ep;
        }
        let (r, kc) = (self.params.self_contact_radius, self.params.contact_stiffness);
        for &(c, _) in self.contacts_of(i) {
            let contact = &self.contacts[c as usize];
            e += contact.energy(contact.v.map(at), r, kc);
        }
        let thickness = self.fabrics[self.vertex_fabric[i] as usize].thickness;
        for col in self.near_colliders(i, colliders) {
            let gap = thickness - col.distance(p).0;
            if gap > 0.0 {
                e += 0.5 * self.params.contact_stiffness * gap * gap;
            }
        }
        e
    }

    /// Vertex `i`'s local energy where it is (as [`Self::local_energy`]),
    /// with its force (negative gradient, plus damping and friction) and
    /// Hessian.
    fn local_force(&self, i: usize, h: f64, colliders: &[Collider]) -> (f64, DVec3, DMat3) {
        let xi = self.x[i];
        let inertia = self.mass[i] / (h * h);
        let moved = xi - self.x_start[i];
        let drag = self.mass[i] * self.params.air_damping / h;
        let mut energy = 0.5 * inertia * (xi - self.y[i]).length_squared() + 0.5 * drag * moved.length_squared();
        let mut f = (self.y[i] - xi) * inertia - moved * drag;
        let mut hess = DMat3::IDENTITY * (inertia + drag);
        let inc = &self.incident[i];

        // Velocities over this sub-step so far, for damping.
        let vel = |j: u32| (self.x[j as usize] - self.x_start[j as usize]) / h;
        for &(e, c) in &inc.membranes {
            let m = &self.membranes[e as usize];
            let (ee, g, he) = m.vertex_terms(m.v.map(|j| self.x[j as usize]), m.v.map(vel), c as usize, self.damping(m.v[0]), h);
            energy += ee;
            f -= g;
            hess += he;
        }
        for &(e, c) in &inc.bends {
            let b = &self.bends[e as usize];
            let (ee, g, he) = b.vertex_terms(b.v.map(|j| self.x[j as usize]), b.v.map(vel), c as usize, self.damping(b.v[0]), h);
            energy += ee;
            f -= g;
            hess += he;
        }
        let ks = self.params.stitch_stiffness;
        for &(j, k) in &inc.stitched {
            let (ee, g, he) = stitch_terms(xi, self.x[j as usize], self.stitch_rest(k), ks);
            energy += ee;
            f -= g;
            hess += he;
        }
        if let Some((ep, g, k)) = self.pull_terms(i, xi) {
            energy += ep;
            f -= g;
            hess += DMat3::IDENTITY * k;
        }
        let contact_params = self_contact::ContactParams {
            radius: self.params.self_contact_radius,
            stiffness: self.params.contact_stiffness,
            friction: self.fabrics[self.vertex_fabric[i] as usize].friction,
            still: self.params.static_friction_speed * h,
        };
        for &(c, slot) in self.contacts_of(i) {
            let contact = &self.contacts[c as usize];
            let x = contact.v.map(|j| self.x[j as usize]);
            let moved = contact.v.map(|j| self.x[j as usize] - self.x_start[j as usize]);
            if let Some((ee, g, he)) = contact.vertex_terms(x, moved, slot as usize, &contact_params) {
                energy += ee;
                f -= g;
                hess += he;
            }
        }

        let fabric = &self.fabrics[self.vertex_fabric[i] as usize];
        let kc = self.params.contact_stiffness;
        for col in self.near_colliders(i, colliders) {
            let (d, n) = col.distance(xi);
            if d >= fabric.thickness {
                continue;
            }
            let normal_force = kc * (fabric.thickness - d);
            energy += 0.5 * normal_force * (fabric.thickness - d);
            f += n * normal_force;
            let nn = DMat3::from_cols(n * n.x, n * n.y, n * n.z);
            hess += nn * kc;
            // Friction opposes this sub-step's tangential motion; slow
            // sliding is resisted like a spring so resting cloth stays put.
            let tangent = DMat3::IDENTITY - nn;
            let slide = tangent * moved;
            let limit = self.params.static_friction_speed * h;
            let scale = fabric.friction * normal_force / slide.length().max(limit);
            f -= slide * scale;
            hess += tangent * scale;
        }
        (energy, f, hess)
    }
}

/// Smallest batch of work handed to one thread.
#[cfg(feature = "parallel")]
const PAR_CHUNK: usize = 64;
/// Fewest vertex solves per parallel task: colors are small, so bigger
/// chunks would leave most threads idle.
const SOLVE_CHUNK: usize = 8;

#[cfg(feature = "parallel")]
fn par_map<T: Send>(items: &[u32], f: impl Fn(u32) -> T + Sync + Send) -> Vec<T> {
    use rayon::prelude::*;
    items.par_iter().with_min_len(SOLVE_CHUNK).map(|&i| f(i)).collect()
}

#[cfg(feature = "parallel")]
fn par_sum(n: usize, f: impl Fn(usize) -> f64 + Sync + Send) -> f64 {
    use rayon::prelude::*;
    (0..n).into_par_iter().with_min_len(PAR_CHUNK).map(f).sum()
}

#[cfg(not(feature = "parallel"))]
fn par_sum(n: usize, f: impl Fn(usize) -> f64) -> f64 {
    (0..n).map(f).sum()
}

#[cfg(not(feature = "parallel"))]
fn par_map<T>(items: &[u32], f: impl Fn(u32) -> T) -> Vec<T> {
    items.iter().map(|&i| f(i)).collect()
}

/// Energy, gradient with respect to `a`, and Hessian of a stitch spring
/// from `a` to `b` with rest length `rest`. Closer than `rest` it pushes
/// back, so pieces closing a seam slow to the shrinking gap instead of
/// shooting past each other; its Hessian's sideways part is dropped there
/// to keep it positive semi-definite.
fn stitch_terms(a: DVec3, b: DVec3, rest: f64, k: f64) -> (f64, DVec3, DMat3) {
    let d = a - b;
    if rest <= 0.0 {
        return (0.5 * k * d.length_squared(), d * k, DMat3::IDENTITY * k);
    }
    let len = d.length();
    if len < 1e-12 {
        return (0.5 * k * rest * rest, DVec3::ZERO, DMat3::ZERO);
    }
    let n = d / len;
    let nn = DMat3::from_cols(n * n.x, n * n.y, n * n.z);
    let stretch = len - rest;
    let hess = (nn + (DMat3::IDENTITY - nn) * (stretch / len).max(0.0)) * k;
    (0.5 * k * stretch * stretch, n * (k * stretch), hess)
}

#[cfg(test)]
mod tests {
    use super::*;
    use clothes3d_core::mesh::{MeshOptions, mesh_pattern};
    use clothes3d_core::model::{InternalLine, Pattern, Piece, Point};
    use clothes3d_core::sewing::{EdgeSpan, OutlinePos, Seam};

    fn rect(x: f64, y: f64, w: f64, h: f64) -> Piece {
        let mut p = Piece::new("rect");
        for (px, py) in [(x, y), (x + w, y), (x + w, y + h), (x, y + h)] {
            p.points.push(Point::turn(Vec2::new(px, py)));
        }
        p.closed = true;
        p
    }

    fn build(pattern: &Pattern, edge: f64, setup: PieceSetup, params: SimParams) -> Cloth {
        let gm = mesh_pattern(pattern, &MeshOptions { edge_length: edge });
        Cloth::new(&gm, &vec![setup; pattern.pieces.len()], params)
    }

    fn assert_finite(c: &Cloth) {
        assert!(c.positions().iter().all(|p| p.is_finite()));
    }

    /// Ripple a flat cloth by about 1 mm so it can buckle out of plane, as
    /// any real placement would.
    fn ripple(c: &mut Cloth) {
        for i in 0..c.positions().len() {
            let q = c.positions()[i];
            c.set_position(i, q + DVec3::Z * 0.001 * (q.x * 37.0).sin() * (q.y * 23.0).cos());
        }
    }

    fn folded_sheet(w: f64, h: f64, fold: [(f64, f64); 2], angle: f64) -> Pattern {
        let mut p = rect(0.0, 0.0, w, h);
        let points = fold.iter().map(|&(x, y)| Point::turn(Vec2::new(x, y))).collect();
        p.internals.push(InternalLine { points, kind: LineKind::Fold { angle }, ..Default::default() });
        Pattern { pieces: vec![p], ..Default::default() }
    }

    fn nearest_vertex(c: &Cloth, p: DVec3) -> usize {
        (0..c.positions().len()).min_by(|&a, &b| (c.positions()[a] - p).length().total_cmp(&(c.positions()[b] - p).length())).unwrap()
    }

    /// Angle (degrees) at `f` between the directions to `a` and `b`.
    fn angle_at(c: &Cloth, f: usize, a: usize, b: usize) -> f64 {
        let x = c.positions();
        let (u, v) = (x[a] - x[f], x[b] - x[f]);
        (u.dot(v) / (u.length() * v.length())).acos().to_degrees()
    }

    #[test]
    fn fold_lines_crease_to_their_angle() {
        let params = SimParams { gravity: DVec3::ZERO, self_collision: false, ..SimParams::default() };
        for angle in [90.0, 135.0, 220.0] {
            let pat = folded_sheet(200.0, 100.0, [(100.0, 0.0), (100.0, 100.0)], angle);
            let mut c = build(&pat, 10.0, PieceSetup::default(), params);
            let [f, l, r] = [(0.1, 0.05), (0.0, 0.05), (0.2, 0.05)].map(|(x, y)| nearest_vertex(&c, DVec3::new(x, y, 0.0)));
            for _ in 0..240 {
                c.step(&[]);
            }
            assert_finite(&c);
            // Seen from the side the fold opens to: 360° − angle beyond 180°.
            let got = angle_at(&c, f, l, r);
            let want = if angle > 180.0 { 360.0 - angle } else { angle };
            assert!((got - want).abs() < 5.0, "{angle}° fold settled at {got}°");
            // Folds below 180° bring the halves round to the front (+Z).
            let x = c.positions();
            let forward = (x[l].z + x[r].z) * 0.5 - x[f].z;
            assert_eq!(forward > 0.0, angle < 180.0, "{angle}°: {forward}");
        }
    }

    #[test]
    fn creases_hold_a_flap_out_against_gravity() {
        // A 100 mm flap below a 90° fold, the sheet above it held flat.
        let pat = folded_sheet(200.0, 200.0, [(0.0, 100.0), (200.0, 100.0)], 90.0);
        let mut c = build(&pat, 10.0, PieceSetup::default(), SimParams { self_collision: false, ..SimParams::default() });
        for i in 0..c.positions().len() {
            if c.positions()[i].y > 0.0999 {
                c.pin(i, Some(c.positions()[i]));
            }
        }
        let [f, top, tip] = [(0.1, 0.1), (0.1, 0.2), (0.1, 0.0)].map(|(x, y)| nearest_vertex(&c, DVec3::new(x, y, 0.0)));
        for _ in 0..300 {
            c.step(&[]);
        }
        assert_finite(&c);
        let got = angle_at(&c, f, top, tip);
        let tip = c.positions()[tip];
        assert!(got < 120.0, "flap sagged to {got}°");
        assert!(tip.z > 0.05);
    }

    #[test]
    fn hanging_cloth_reaches_equilibrium() {
        // 400 × 400 mm poplin pinned by its top corners.
        let pat = Pattern { pieces: vec![rect(0.0, 0.0, 400.0, 400.0)], ..Default::default() };
        let mut c = build(&pat, 20.0, PieceSetup::default(), SimParams::default());
        assert!(c.color_count() < 20, "{} colors", c.color_count());
        ripple(&mut c);
        let corners: Vec<usize> = (0..c.positions().len())
            .filter(|&i| {
                let p = c.positions()[i];
                p.y > 0.3999 && (p.x < 1e-4 || p.x > 0.3999)
            })
            .collect();
        assert_eq!(corners.len(), 2);
        for &i in &corners {
            let p = c.positions()[i];
            c.pin(i, Some(DVec3::new(p.x, p.y, 0.0)));
        }
        for _ in 0..600 {
            c.step(&[]);
        }
        assert_finite(&c);
        // Net force on every vertex within 1% of its weight.
        let residual = c.residual(&[]);
        assert!(residual < 0.01, "residual {residual}");
        // Poplin barely stretches under its own weight, apart from where
        // the whole cloth hangs off a single point.
        let strains = c.triangle_strains();
        let max = strains.iter().fold(0.0f64, |a, &b| a.max(b));
        let mean = strains.iter().sum::<f64>() / strains.len() as f64;
        assert!(max < 0.01 && mean < 0.001, "max {max}, mean {mean}");
    }

    #[test]
    fn free_fall_matches_gravity() {
        let pat = Pattern { pieces: vec![rect(0.0, 0.0, 300.0, 300.0)], ..Default::default() };
        let mut c = build(&pat, 20.0, PieceSetup::default(), SimParams { air_damping: 0.0, ..Default::default() });
        let start = c.positions()[0].y;
        for _ in 0..30 {
            c.step(&[]);
        }
        // Implicit Euler: drop after n steps is g·dt²·n(n+1)/2.
        let dt = c.params.dt;
        let want = 9.81 * dt * dt * 30.0 * 31.0 / 2.0;
        let drop = start - c.positions()[0].y;
        assert!((drop / want - 1.0).abs() < 0.01, "fell {drop}, want {want}");
    }

    #[test]
    fn cloth_drapes_over_a_sphere_without_passing_through() {
        // 600 mm square of jersey dropped flat onto a 150 mm sphere.
        let pat = Pattern { pieces: vec![rect(-300.0, -300.0, 600.0, 600.0)], ..Default::default() };
        let setup = PieceSetup {
            fabric: Fabric::cotton_jersey(),
            placement: Placement { origin: DVec3::new(0.0, 0.2, 0.0), x_axis: DVec3::X, y_axis: DVec3::NEG_Z },
            ..Default::default()
        };
        let mut c = build(&pat, 20.0, setup, SimParams::default());
        let colliders = [Collider::Sphere { center: DVec3::ZERO, radius: 0.15 }, Collider::ground(-0.5)];
        for _ in 0..180 {
            c.step(&colliders);
        }
        assert_finite(&c);
        for p in c.positions() {
            for col in &colliders {
                assert!(col.distance(*p).0 > -0.001, "{p} inside by {}", col.distance(*p).0);
            }
        }
        // Rests on top and hangs down around it; folds may stand a little
        // proud of the top while they slide off.
        let top = c.positions().iter().map(|p| p.y).fold(f64::MIN, f64::max);
        let low = c.positions().iter().map(|p| p.y).fold(f64::MAX, f64::min);
        assert!((0.149..0.2).contains(&top), "top {top}");
        assert!(low < 0.0, "lowest {low}");
    }

    #[test]
    fn darts_sew_shut_into_a_bulge() {
        // A dart 40 mm wide at the hem, 120 mm long, its legs sewn together.
        let mut p = rect(0.0, 0.0, 300.0, 300.0);
        for x in [130.0, 170.0] {
            let points = [(x, 0.0), (150.0, 120.0)].map(|(x, y)| Point::turn(Vec2::new(x, y))).to_vec();
            p.internals.push(InternalLine { points, kind: LineKind::Stitch, ..Default::default() });
        }
        p.assign_line_ids();
        let leg = |li: usize| EdgeSpan {
            piece: 0,
            line: Some(p.internals[li].id),
            start: OutlinePos::new(0, 0.0),
            end: OutlinePos::new(0, 1.0),
            forward: true,
        };
        let seams = vec![Seam { a: leg(0), b: leg(1) }];
        let pat = Pattern { pieces: vec![p], seams, ..Default::default() };
        let gm = mesh_pattern(&pat, &MeshOptions { edge_length: 10.0 });
        assert!(gm.stitches.len() > 10);
        let params = SimParams { gravity: DVec3::ZERO, ..SimParams::default() };
        let mut c = Cloth::new(&gm, &[PieceSetup::default()], params);
        ripple(&mut c);
        c.close_seams();
        for _ in 0..240 {
            c.step(&[]);
        }
        assert_finite(&c);
        let gap = gm
            .stitches
            .iter()
            .map(|s| (c.positions()[s.a.vertex as usize] - c.positions()[s.b.vertex as usize]).length())
            .fold(0.0f64, f64::max);
        assert!(gap < 0.003, "dart gap {gap}");
        // The fabric the dart takes in makes it bulge out of the plane.
        let (lo, hi) = c.positions().iter().fold((f64::MAX, f64::MIN), |(lo, hi), p| (lo.min(p.z), hi.max(p.z)));
        assert!(hi - lo > 0.005, "flat: {lo} to {hi}");
    }

    #[test]
    fn seams_pull_pieces_together() {
        // Two panels 60 mm apart, right edge of one sewn to the left edge
        // of the other, resting on the ground so only the seam moves them.
        let pat = Pattern {
            pieces: vec![rect(0.0, 0.0, 200.0, 200.0), rect(260.0, 0.0, 200.0, 200.0)],
            seams: vec![Seam {
                a: EdgeSpan { line: None, piece: 0, start: OutlinePos::new(1, 0.0), end: OutlinePos::new(1, 1.0), forward: true },
                b: EdgeSpan { line: None, piece: 1, start: OutlinePos::new(3, 1.0), end: OutlinePos::new(3, 0.0), forward: false },
            }],
            ..Default::default()
        };
        let setup = PieceSetup {
            placement: Placement { origin: DVec3::new(0.0, 0.001, 0.0), x_axis: DVec3::X, y_axis: DVec3::NEG_Z },
            ..Default::default()
        };
        let gm = mesh_pattern(&pat, &MeshOptions { edge_length: 20.0 });
        let mut c = Cloth::new(&gm, &[setup; 2], SimParams::default());
        let gap = |c: &Cloth| {
            gm.stitches
                .iter()
                .map(|s| {
                    let a = c.piece_vertices(s.a.piece).unwrap().start + s.a.vertex;
                    let b = c.piece_vertices(s.b.piece).unwrap().start + s.b.vertex;
                    (c.positions()[a as usize] - c.positions()[b as usize]).length()
                })
                .fold(0.0f64, f64::max)
        };
        assert!(gap(&c) > 0.059);
        let ground = [Collider::ground(0.0)];
        for _ in 0..240 {
            c.step(&ground);
        }
        assert_finite(&c);
        assert!(gap(&c) < 0.002, "seam gap {}", gap(&c));
    }

    #[test]
    fn local_force_reports_the_local_energy() {
        let pat = Pattern { pieces: vec![rect(0.0, 0.0, 200.0, 200.0)], ..Default::default() };
        let mut c = build(&pat, 20.0, PieceSetup::default(), SimParams::default());
        ripple(&mut c);
        let colliders = [Collider::Sphere { center: DVec3::new(0.1, 0.1, -0.05), radius: 0.0505 }];
        for _ in 0..5 {
            c.step(&colliders);
        }
        let h = c.params.dt;
        for i in 0..c.positions().len() {
            let (e, _, _) = c.local_force(i, h, &colliders);
            let expected = c.local_energy(i, c.positions()[i], h, &colliders);
            assert!((e - expected).abs() <= 1e-9 * (1.0 + expected.abs()), "vertex {i}: {e} vs {expected}");
        }
    }

    #[test]
    fn pulling_drags_the_cloth_along() {
        let pat = Pattern { pieces: vec![rect(0.0, 0.0, 200.0, 200.0)], ..Default::default() };
        let mut c = build(&pat, 20.0, PieceSetup { placement: Placement { origin: DVec3::new(0.0, 0.001, 0.0), x_axis: DVec3::X, y_axis: DVec3::NEG_Z }, ..Default::default() }, SimParams::default());
        let ground = [Collider::ground(0.0)];
        // Lift a corner 10 cm.
        let corner = (0..c.positions().len()).find(|&i| (c.positions()[i] - DVec3::new(0.0, 0.001, 0.0)).length() < 1e-9).unwrap();
        c.pull(&[(corner, DVec3::new(0.0, 0.1, 0.0), 1.0)]);
        for _ in 0..120 {
            c.step(&ground);
        }
        assert!((c.positions()[corner] - DVec3::new(0.0, 0.1, 0.0)).length() < 0.002, "{}", c.positions()[corner]);
        // Let go: no longer held, it starts to fall.
        let held = c.positions()[corner].y;
        c.pull(&[]);
        for _ in 0..30 {
            c.step(&ground);
        }
        assert!(c.positions()[corner].y < held - 0.002, "{} from {held}", c.positions()[corner]);
    }

    /// Two 200 mm panels: one flat on the ground, one dropped onto it from
    /// `height`, offset so their meshes don't line up.
    fn stacked(height: f64, params: SimParams) -> (Cloth, usize) {
        let pat = Pattern { pieces: vec![rect(0.0, 0.0, 200.0, 200.0), rect(10.0, 10.0, 180.0, 180.0)], ..Default::default() };
        let gm = mesh_pattern(&pat, &MeshOptions { edge_length: 20.0 });
        let flat = |y: f64| PieceSetup { placement: Placement { origin: DVec3::new(0.0, y, 0.0), x_axis: DVec3::X, y_axis: DVec3::NEG_Z }, ..Default::default() };
        let c = Cloth::new(&gm, &[flat(0.001), flat(height)], params);
        let top = c.piece_vertices(1).unwrap().start as usize;
        (c, top)
    }

    #[test]
    fn cloth_lands_on_cloth() {
        let (mut c, top) = stacked(0.03, SimParams::default());
        let ground = [Collider::ground(0.0)];
        let mut touching = 0;
        for _ in 0..90 {
            c.step(&ground);
            touching = touching.max(c.self_contact_count());
        }
        assert_finite(&c);
        // The top panel rests a contact radius above the bottom one, not
        // on the ground through it.
        let lowest_top = c.positions()[top..].iter().map(|p| p.y).fold(f64::MAX, f64::min);
        let highest_bottom = c.positions()[..top].iter().map(|p| p.y).fold(f64::MIN, f64::max);
        assert!(lowest_top > highest_bottom + 0.002, "top {lowest_top}, bottom {highest_bottom}");
        assert!(touching > 50, "{touching} contacts");
        // Without self-collision it falls straight through.
        let (mut c, top) = stacked(0.03, SimParams { self_collision: false, ..SimParams::default() });
        for _ in 0..90 {
            c.step(&ground);
        }
        let lowest_top = c.positions()[top..].iter().map(|p| p.y).fold(f64::MAX, f64::min);
        assert!(lowest_top < 0.0015, "{lowest_top}");
    }

    #[test]
    fn fast_cloth_doesnt_tunnel() {
        // Thrown down at 3 m/s from 3 cm: 5 cm in one step, far past the
        // layer below, but the bounds hold it back for contact to catch.
        let (mut c, top) = stacked(0.03, SimParams::default());
        for i in top..c.positions().len() {
            c.v[i] = DVec3::new(0.0, -3.0, 0.0);
        }
        let ground = [Collider::ground(0.0)];
        for _ in 0..60 {
            c.step(&ground);
        }
        let lowest_top = c.positions()[top..].iter().map(|p| p.y).fold(f64::MAX, f64::min);
        let highest_bottom = c.positions()[..top].iter().map(|p| p.y).fold(f64::MIN, f64::max);
        assert!(lowest_top > highest_bottom, "top {lowest_top}, bottom {highest_bottom}");
    }

    #[test]
    fn wide_seams_close_gradually() {
        // Two panels 300 mm apart in mid-air, sewn edge to edge.
        let pat = Pattern {
            pieces: vec![rect(0.0, 0.0, 200.0, 200.0), rect(500.0, 0.0, 200.0, 200.0)],
            seams: vec![Seam {
                a: EdgeSpan { line: None, piece: 0, start: OutlinePos::new(1, 0.0), end: OutlinePos::new(1, 1.0), forward: true },
                b: EdgeSpan { line: None, piece: 1, start: OutlinePos::new(3, 1.0), end: OutlinePos::new(3, 0.0), forward: false },
            }],
            ..Default::default()
        };
        let gm = mesh_pattern(&pat, &MeshOptions { edge_length: 20.0 });
        // Closing alone, without bringing the panels together first.
        let params = SimParams { align_time: 0.0, ..SimParams::default() };
        let mut c = Cloth::new(&gm, &[PieceSetup::default(); 2], params);
        let gap = |c: &Cloth| {
            gm.stitches
                .iter()
                .map(|s| {
                    let a = c.piece_vertices(s.a.piece).unwrap().start + s.a.vertex;
                    let b = c.piece_vertices(s.b.piece).unwrap().start + s.b.vertex;
                    (c.positions()[a as usize] - c.positions()[b as usize]).length()
                })
                .fold(0.0f64, f64::max)
        };
        let height = |c: &Cloth| c.positions().iter().map(|p| p.y).sum::<f64>() / c.positions().len() as f64;
        let y0 = height(&c);
        c.close_seams();
        assert!(c.closing_seams());
        let mut fastest = 0.0f64;
        for _ in 0..15 {
            fastest = fastest.max(c.step(&[]).max_speed);
        }
        // A quarter second in: about half closed, and nothing fell.
        assert!((0.12..0.18).contains(&gap(&c)), "gap {}", gap(&c));
        assert!((height(&c) - y0).abs() < 1e-3, "fell {}", y0 - height(&c));
        for _ in 0..15 {
            fastest = fastest.max(c.step(&[]).max_speed);
        }
        assert!(!c.closing_seams());
        // Nearly closed (the springs trail the shrinking gap a little), and
        // not shot past each other.
        assert!(gap(&c) < 0.02, "gap {}", gap(&c));
        assert_finite(&c);
        // Each side travels 150 mm in half a second, not in a snap.
        assert!(fastest < 0.6, "fastest {fastest} m/s");
        // Then the seam holds, with gravity back on.
        for _ in 0..30 {
            c.step(&[]);
        }
        assert!(gap(&c) < 0.003, "seam gap {}", gap(&c));
    }

    #[test]
    fn pieces_align_as_solid_sheets_before_closing() {
        // Two panels in mid-air, the second turned half round and 300 mm
        // off, sewn edge to edge.
        let pat = Pattern {
            pieces: vec![rect(0.0, 0.0, 200.0, 200.0), rect(500.0, 0.0, 200.0, 200.0)],
            seams: vec![Seam {
                a: EdgeSpan { line: None, piece: 0, start: OutlinePos::new(1, 0.0), end: OutlinePos::new(1, 1.0), forward: true },
                b: EdgeSpan { line: None, piece: 1, start: OutlinePos::new(3, 1.0), end: OutlinePos::new(3, 0.0), forward: false },
            }],
            ..Default::default()
        };
        let gm = mesh_pattern(&pat, &MeshOptions { edge_length: 20.0 });
        let mut c = Cloth::new(&gm, &[PieceSetup::default(); 2], SimParams::default());
        let r = c.piece_vertices(1).unwrap();
        let turn = DQuat::from_rotation_y(1.2);
        let pivot = DVec3::new(0.6, 0.1, 0.0);
        for i in r.start as usize..r.end as usize {
            let p = c.positions()[i];
            c.set_position(i, pivot + turn * (p - pivot) + DVec3::new(0.0, 0.0, 0.2));
        }
        let rest: Vec<f64> = (r.start as usize + 1..r.end as usize).map(|i| (c.positions()[i] - c.positions()[r.start as usize]).length()).collect();
        let gap = |c: &Cloth| {
            gm.stitches
                .iter()
                .map(|s| {
                    let a = c.piece_vertices(s.a.piece).unwrap().start + s.a.vertex;
                    let b = c.piece_vertices(s.b.piece).unwrap().start + s.b.vertex;
                    (c.positions()[a as usize] - c.positions()[b as usize]).length()
                })
                .fold(0.0f64, f64::max)
        };
        let before = gap(&c);
        c.close_seams();
        assert!(c.aligning() && c.closing_seams());
        let mut steps = 0;
        while c.aligning() {
            c.step(&[]);
            steps += 1;
        }
        // Brought together within the second, without bending.
        assert!(steps <= 60, "{steps} steps");
        assert!(gap(&c) < 0.1 * before, "gap {} from {before}", gap(&c));
        for (k, i) in (r.start as usize + 1..r.end as usize).enumerate() {
            assert!(((c.positions()[i] - c.positions()[r.start as usize]).length() - rest[k]).abs() < 1e-9);
        }
        // Then whatever is left closes as usual.
        while c.closing_seams() {
            c.step(&[]);
        }
        assert!(gap(&c) < 0.02, "gap {}", gap(&c));
        assert_finite(&c);
    }

    #[test]
    fn aligning_keeps_pieces_out_of_colliders() {
        // The same panels either side of a ball in the way.
        let pat = Pattern {
            pieces: vec![rect(0.0, 0.0, 200.0, 200.0), rect(500.0, 0.0, 200.0, 200.0)],
            seams: vec![Seam {
                a: EdgeSpan { line: None, piece: 0, start: OutlinePos::new(1, 0.0), end: OutlinePos::new(1, 1.0), forward: true },
                b: EdgeSpan { line: None, piece: 1, start: OutlinePos::new(3, 1.0), end: OutlinePos::new(3, 0.0), forward: false },
            }],
            ..Default::default()
        };
        let gm = mesh_pattern(&pat, &MeshOptions { edge_length: 20.0 });
        let mut c = Cloth::new(&gm, &[PieceSetup::default(); 2], SimParams::default());
        let ball = [Collider::Sphere { center: DVec3::new(0.35, 0.1, 0.0), radius: 0.08 }];
        c.close_seams();
        while c.aligning() {
            c.step(&ball);
        }
        let deepest = c.positions().iter().map(|&p| ball[0].distance(p).0).fold(f64::MAX, f64::min);
        assert!(deepest > ALIGN_CLEARANCE - 1e-9, "{deepest}");
    }

    #[test]
    fn closed_seams_need_no_closing() {
        let pat = Pattern {
            pieces: vec![rect(0.0, 0.0, 200.0, 200.0), rect(200.0, 0.0, 200.0, 200.0)],
            seams: vec![Seam {
                a: EdgeSpan { line: None, piece: 0, start: OutlinePos::new(1, 0.0), end: OutlinePos::new(1, 1.0), forward: true },
                b: EdgeSpan { line: None, piece: 1, start: OutlinePos::new(3, 1.0), end: OutlinePos::new(3, 0.0), forward: false },
            }],
            ..Default::default()
        };
        let mut c = build(&pat, 20.0, PieceSetup::default(), SimParams::default());
        c.close_seams();
        assert!(!c.closing_seams());
    }

    #[test]
    fn stitch_terms_match_finite_differences() {
        let (a, b, k) = (DVec3::new(0.1, 0.02, -0.03), DVec3::new(-0.05, 0.01, 0.02), 2_000.0);
        for rest in [0.0, 0.05] {
            let (_, g, hess) = stitch_terms(a, b, rest, k);
            let eps = 1e-7;
            for axis in 0..3 {
                let mut d = DVec3::ZERO;
                d[axis] = eps;
                let num = (stitch_terms(a + d, b, rest, k).0 - stitch_terms(a - d, b, rest, k).0) / (2.0 * eps);
                assert!((num - g[axis]).abs() < 1e-4, "rest {rest} axis {axis}: {num} vs {}", g[axis]);
                let dg = (stitch_terms(a + d, b, rest, k).1 - stitch_terms(a - d, b, rest, k).1) / (2.0 * eps);
                assert!((dg - hess.col(axis)).length() < 1e-3, "rest {rest} axis {axis}");
            }
        }
    }

    #[test]
    fn hanging_strip_stretches_as_theory_predicts() {
        // A strip hung from its top edge stretches by ρgL²/2k along its
        // length k: stiff warp barely gives, soft weft visibly.
        let fabric = Fabric { stretch_warp: 2_000.0, stretch_weft: 100.0, shear: 50.0, poisson: 0.0, ..Fabric::default() };
        let pat = Pattern { pieces: vec![rect(0.0, 0.0, 100.0, 400.0)], ..Default::default() };
        let hang = |grain: f64| {
            let setup = PieceSetup { fabric, grain, ..Default::default() };
            let mut c = build(&pat, 20.0, setup, SimParams::default());
            for i in 0..c.positions().len() {
                if c.positions()[i].y > 0.3999 {
                    let p = c.positions()[i];
                    c.pin(i, Some(p));
                }
            }
            for _ in 0..600 {
                c.step(&[]);
            }
            -c.positions().iter().map(|p| p.y).fold(f64::MAX, f64::min)
        };
        let expected = |k: f64| fabric.density * 9.81 * 0.4 * 0.4 / (2.0 * k);
        let (warp, weft) = (hang(0.0), hang(90.0));
        // Within 10%, or 0.05 mm where the stiff warp leaves the solver a
        // sliver short of convergence.
        for (got, k) in [(warp, 2_000.0), (weft, 100.0)] {
            let want = expected(k);
            assert!((got - want).abs() < (0.1 * want).max(5e-5), "k {k}: {got} vs {want}");
        }
    }
}
