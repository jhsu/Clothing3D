//! Runs the drape simulation on its own thread, so the editor stays
//! responsive while the garment settles. The UI sends the pattern whenever
//! it changes and reads back the latest [`DrapeFrame`].
//!
//! A changed pattern is remeshed and the new mesh starts where the old one
//! had draped (each new vertex is placed by its position in the old flat
//! mesh), so edits continue the drape instead of restarting it. Pieces with
//! nothing to carry over, or newly arranged, start on their arrangement
//! point, or without one wrapped around a cylinder around the form, laid
//! out as in the 2D view; then their seams are drawn shut.

use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::Instant;

use clothes3d_core::mesh::{GarmentMesh, MeshOptions, PieceMesh, mesh_pattern};
use clothes3d_core::model::{DrapeForm, LineKind, Pattern, Piece, Polycurve, Vec2};
use clothes3d_sim::glam::{DVec3, Vec3};
use clothes3d_sim::{Cloth, Collider, Fabric, PieceSetup, SimParams, rayon};
use serde::{Deserialize, Serialize};

use super::arrange;
use super::body;

/// Fabrics to drape with.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum FabricPreset {
    #[default]
    CottonPoplin,
    CottonJersey,
}

impl FabricPreset {
    pub const ALL: [Self; 2] = [Self::CottonPoplin, Self::CottonJersey];

    pub fn name(self) -> &'static str {
        match self {
            Self::CottonPoplin => "Cotton poplin",
            Self::CottonJersey => "Cotton jersey",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::CottonPoplin => "Woven · 120 gsm",
            Self::CottonJersey => "Knit · 180 gsm",
        }
    }

    /// The built-in fabric it is (see [`clothes3d_core::fabric::presets`]).
    pub fn slug(self) -> &'static str {
        match self {
            Self::CottonPoplin => "cotton-poplin",
            Self::CottonJersey => "cotton-jersey",
        }
    }

    pub fn fabric(self) -> Fabric {
        Fabric::preset(self.slug())
    }

    /// The fabric as a pattern would hold it, for pieces cut from no
    /// fabric of their own.
    pub fn def(self) -> clothes3d_core::fabric::FabricDef {
        clothes3d_core::fabric::preset(self.slug()).expect("built-in preset").to_def(0)
    }
}

/// How finely and how hard to simulate: fewer points and sweeps are
/// faster, more are smoother and stretch less.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SimSettings {
    /// Distance between simulation points, the mesh's target edge length
    /// (mm), like CLO's particle distance.
    pub particle_distance: f64,
    /// Solver sweeps per sub-step.
    pub iterations: u32,
    /// Sub-steps per frame.
    pub substeps: u32,
    pub self_collision: bool,
    /// Off leaves pieces floating where they're sewn, e.g. to see a bag
    /// take shape without it slumping.
    pub gravity: bool,
    /// Bring pieces together as solid sheets before closing their seams.
    pub align: bool,
}

impl SimSettings {
    pub const PARTICLE_DISTANCE: std::ops::RangeInclusive<f64> = 5.0..=50.0;
    pub const ITERATIONS: std::ops::RangeInclusive<u32> = 1..=50;
    pub const SUBSTEPS: std::ops::RangeInclusive<u32> = 1..=8;

    fn mesh(&self) -> MeshOptions {
        let (lo, hi) = Self::PARTICLE_DISTANCE.into_inner();
        MeshOptions { edge_length: self.particle_distance.clamp(lo, hi) }
    }

    fn params(&self) -> SimParams {
        SimParams {
            iterations: self.iterations.max(1),
            substeps: self.substeps.max(1),
            self_collision: self.self_collision,
            gravity: if self.gravity { SimParams::default().gravity } else { DVec3::ZERO },
            align_time: if self.align { SimParams::default().align_time } else { 0.0 },
            ..SimParams::default()
        }
    }
}

impl Default for SimSettings {
    fn default() -> Self {
        let p = SimParams::default();
        Self {
            particle_distance: MeshOptions::default().edge_length,
            iterations: p.iterations,
            substeps: p.substeps,
            self_collision: p.self_collision,
            gravity: true,
            align: true,
        }
    }
}

/// The garment's latest state, for drawing.
#[derive(Clone, Debug, Default)]
pub struct DrapeFrame {
    pub positions: Vec<Vec3>,
    /// Each vertex's rest position on its flat piece, in pattern
    /// coordinates (mm): where it was cut from the cloth.
    pub flat: Vec<[f32; 2]>,
    pub triangles: Vec<[u32; 3]>,
    /// Pattern piece of each vertex.
    pub vertex_piece: Vec<u32>,
    /// Largest stretch of the triangles around each vertex (0.05 = 5%).
    pub strain: Vec<f32>,
    /// Seam lines: `(seam, vertex, vertex)` for each stretch along either
    /// side of a seam.
    pub seam_edges: Vec<(usize, u32, u32)>,
    /// Seams whose sides are still apart, and how they'd close.
    pub seam_gaps: Vec<SeamGap>,
    /// Internal lines on the cloth, one entry per stretch of a line inside
    /// its piece.
    pub lines: Vec<FrameLine>,
    /// Drill holes: `(piece, hole, vertex)`.
    pub drill_holes: Vec<(usize, usize, u32)>,
    /// Pinned vertices: `(piece, vertex)`.
    pub pins: Vec<(usize, u32)>,
    /// Simulated time since the last change (s).
    pub sim_time: f64,
    /// When the garment stopped moving, in simulated time.
    pub settled_after: Option<f64>,
    /// Seams are still being drawn shut.
    pub sewing: bool,
    /// Pieces are still being brought together as solid sheets, before
    /// their seams close.
    pub aligning: bool,
    /// Wall-clock time of the last step (ms).
    pub step_ms: f64,
    /// Pieces that couldn't be meshed (open or self-intersecting).
    pub unmeshed: usize,
}

/// An internal line's vertices on the cloth.
#[derive(Clone, Debug, PartialEq)]
pub struct FrameLine {
    pub piece: usize,
    /// Index of the line on its piece.
    pub line: usize,
    pub kind: LineKind,
    pub vertices: Vec<u32>,
}

/// A seam whose pieces are still apart: its stitches, and what looks
/// wrong about how they'd close.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SeamGap {
    pub seam: usize,
    /// Stitched vertex pairs, from the seam's start.
    pub pairs: Vec<(u32, u32)>,
    /// Widest gap across the seam (m).
    pub widest: f32,
    /// The sides run opposite ways, so the seam would close crossed over.
    pub twisted: bool,
    /// Some stitch would close through the form.
    pub through_body: bool,
}

impl SeamGap {
    pub fn trouble(&self) -> bool {
        self.twisted || self.through_body
    }
}

/// Gaps narrower than this (m) count as sewn: a sewn seam rests a few
/// millimetres open, its stitches stretched by the cloth's weight.
const OPEN_GAP: f64 = 0.01;
/// How deep inside the form (m) a stitch's path must go to count as
/// closing through it, not just grazing it.
const THROUGH_DEPTH: f64 = 0.01;

/// Speed (mass-weighted RMS) under which the garment counts as still (m/s),
/// and for how many steps in a row.
const STILL_SPEED: f64 = 0.001;
const STILL_STEPS: u32 = 30;
/// Simulated seconds after which a garment that won't settle is stopped.
const GIVE_UP_AFTER: f64 = 60.0;

/// Requests from the UI, and the latest frame for it.
#[derive(Default)]
struct Shared {
    pattern: Option<Pattern>,
    fabric: Fabric,
    settings: SimSettings,
    paused: bool,
    restart: bool,
    quit: bool,
    /// Vertex being dragged and where to, and whether that changed.
    pull: Vec<(usize, DVec3, f64)>,
    pull_changed: bool,
    frame: Arc<DrapeFrame>,
}

type Channel = Arc<(Mutex<Shared>, Condvar)>;

/// Handle to the simulation thread; dropping it stops the thread.
pub struct DrapeSim {
    channel: Channel,
    thread: Option<JoinHandle<()>>,
    /// Pattern last sent, to send only changes.
    sent: Option<Pattern>,
    fabric: FabricPreset,
    settings: SimSettings,
    paused: bool,
    pulling: Vec<(u32, Vec3, f32)>,
}

impl DrapeSim {
    /// Start the thread; `wake` is called whenever a new frame is ready.
    pub fn new(wake: impl Fn() + Send + 'static, fabric: FabricPreset, settings: SimSettings) -> Self {
        let shared = Shared { fabric: fabric.fabric(), settings, ..Default::default() };
        let channel: Channel = Arc::new((Mutex::new(shared), Condvar::new()));
        let worker = Arc::clone(&channel);
        let thread = std::thread::Builder::new()
            .name("drape".into())
            .spawn(move || run(&worker, &wake))
            .expect("spawn drape thread");
        Self { channel, thread: Some(thread), sent: None, fabric, settings, paused: false, pulling: Vec::new() }
    }

    fn send(&self, f: impl FnOnce(&mut Shared)) {
        let (lock, wake) = &*self.channel;
        f(&mut lock.lock().unwrap());
        wake.notify_one();
    }

    /// Drape `pattern`, if it changed since the last call.
    pub fn update_pattern(&mut self, pattern: &Pattern) {
        if self.sent.as_ref() != Some(pattern) {
            self.sent = Some(pattern.clone());
            self.send(|s| s.pattern = Some(pattern.clone()));
        }
    }

    pub fn set_fabric(&mut self, fabric: FabricPreset) {
        if fabric != self.fabric {
            self.fabric = fabric;
            self.send(|s| s.fabric = fabric.fabric());
        }
    }

    /// A new particle distance remeshes the garment, carrying its drape
    /// over; the rest apply from the next step.
    pub fn set_settings(&mut self, settings: SimSettings) {
        if settings != self.settings {
            self.settings = settings;
            self.send(|s| s.settings = settings);
        }
    }

    pub fn paused(&self) -> bool {
        self.paused
    }

    pub fn set_paused(&mut self, paused: bool) {
        self.paused = paused;
        self.send(|s| s.paused = paused);
    }

    /// Tug the cloth: pull each `(vertex, target, weight)` of the latest
    /// frame towards its target (see [`Cloth::pull`]); empty lets go.
    pub fn pull(&mut self, pull: Vec<(u32, Vec3, f32)>) {
        if pull != self.pulling {
            let sent = pull.iter().map(|&(v, t, w)| (v as usize, t.as_dvec3(), w as f64)).collect();
            self.pulling = pull;
            self.send(|s| {
                s.pull = sent;
                s.pull_changed = true;
            });
        }
    }

    /// Put every piece back where it starts out and hold it there, with
    /// its seams still open, until simulated again.
    pub fn reset(&mut self) {
        self.paused = true;
        self.send(|s| {
            s.restart = true;
            s.paused = true;
        });
    }

    pub fn frame(&self) -> Arc<DrapeFrame> {
        Arc::clone(&self.channel.0.lock().unwrap().frame)
    }
}

impl Drop for DrapeSim {
    fn drop(&mut self) {
        self.send(|s| s.quit = true);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// A built simulation and what it was built from.
struct Drape {
    pattern: Pattern,
    fabric: Fabric,
    settings: SimSettings,
    garment: GarmentMesh,
    cloth: Cloth,
    sim_time: f64,
    /// Simulated time of the last nudge (a pull, or pieces re-arranged).
    woken_at: f64,
    still_steps: u32,
    settled_after: Option<f64>,
    step_ms: f64,
}

impl Drape {
    fn active(&self) -> bool {
        self.settled_after.is_none() && self.sim_time - self.woken_at < GIVE_UP_AFTER
    }

    /// Run again after settling or giving up.
    fn wake(&mut self) {
        self.settled_after = None;
        self.still_steps = 0;
        self.woken_at = self.sim_time;
    }

    /// Take `pattern` without remeshing if it differs only in where
    /// pieces lie in the 2D layout or are arranged on the form. Moving a
    /// piece in 2D leaves its drape be (its flat mesh moves with it, so
    /// later edits still carry the drape over); a piece arranged anew is
    /// placed again.
    fn relayout(&mut self, pattern: &Pattern) -> bool {
        if pattern.pieces.len() != self.pattern.pieces.len()
            || pattern.seams != self.pattern.seams
            || pattern.symmetries != self.pattern.symmetries
            || pattern.fabrics != self.pattern.fabrics
            || pattern.form != self.pattern.form
        {
            return false;
        }
        let Some(shifts) = pattern.pieces.iter().zip(&self.pattern.pieces).map(|(new, old)| moved_by(old, new)).collect::<Option<Vec<Vec2>>>() else {
            return false;
        };
        let wrap = Wrap::new(pattern);
        let mut placed = false;
        for (pi, (piece, shift)) in pattern.pieces.iter().zip(shifts).enumerate() {
            let rearranged = piece.arrangement != self.pattern.pieces[pi].arrangement
                || piece.placement != self.pattern.pieces[pi].placement;
            let Some(Ok(mesh)) = self.garment.pieces.get_mut(pi) else { continue };
            for v in &mut mesh.vertices {
                *v = *v + shift;
            }
            let Some(range) = self.cloth.piece_vertices(pi).filter(|_| rearranged) else { continue };
            let positions = starting_positions(piece, mesh, &wrap, pattern.form);
            for (k, pos) in positions.iter().enumerate() {
                self.cloth.set_position(range.start as usize + k, *pos);
            }
            for &local_v in &mesh.pins {
                let v = range.start as usize + local_v as usize;
                self.cloth.pin(v, Some(positions[local_v as usize]));
            }
            placed = true;
        }
        self.pattern = pattern.clone();
        if placed {
            self.cloth.close_seams();
            self.wake();
        }
        true
    }
}

/// How far `new` is `old` moved in the 2D layout, if that's all that
/// changed besides its arrangement.
fn moved_by(old: &Piece, new: &Piece) -> Option<Vec2> {
    if old.id != new.id || old.points.len() != new.points.len() {
        return None;
    }
    let shift = match (old.points.first(), new.points.first()) {
        (Some(a), Some(b)) => b.pos - a.pos,
        _ => Vec2::default(),
    };
    let mut moved = old.clone();
    if moved.internals.len() != new.internals.len() || moved.drill_holes.len() != new.drill_holes.len() {
        return None;
    }
    // Dragging adds up offsets, so allow for rounding.
    let follow = |p: &mut Vec2, q: Vec2| {
        let close = (*p + shift - q).length() <= 1e-6;
        *p = q;
        close
    };
    let lines = moved.internals.iter_mut().zip(&new.internals).filter(|(a, b)| a.points.len() == b.points.len());
    let line_points = lines.flat_map(|(a, b)| a.points.iter_mut().zip(&b.points));
    for (p, q) in moved.points.iter_mut().zip(&new.points).chain(line_points) {
        if !follow(&mut p.pos, q.pos) {
            return None;
        }
    }
    for (p, &q) in moved.drill_holes.iter_mut().zip(&new.drill_holes) {
        if !follow(p, q) {
            return None;
        }
    }
    moved.arrangement = new.arrangement.clone();
    moved.placement = new.placement;
    (moved == *new).then_some(shift)
}

/// Threads for the solver: one per physical core (assuming two hardware
/// threads per core), up to 16. More only add synchronization, as each
/// iteration waits on every color.
fn solver_pool() -> rayon::ThreadPool {
    let logical = std::thread::available_parallelism().map_or(2, |n| n.get());
    rayon::ThreadPoolBuilder::new()
        .num_threads((logical / 2).clamp(1, 16))
        .thread_name(|i| format!("drape-{i}"))
        .build()
        .expect("drape thread pool")
}

#[cfg(test)]
fn colliders_for(form: DrapeForm) -> Vec<Collider> {
    match form {
        DrapeForm::DressForm => body::colliders(),
        DrapeForm::None => vec![Collider::ground(0.0)],
    }
}

fn run(channel: &Channel, wake: &dyn Fn()) {
    let pool = solver_pool();
    let form_colliders = body::colliders();
    let floor_only = vec![Collider::ground(0.0)];
    let mut drape: Option<Drape> = None;
    loop {
        // Wait for something to do.
        let (pattern, fabric, settings, restart, paused, pull) = {
            let (lock, wake) = &**channel;
            let mut s = lock.lock().unwrap();
            loop {
                if s.quit {
                    return;
                }
                let changed = drape.as_ref().is_some_and(|d| d.fabric != s.fabric || d.settings != s.settings);
                let stepping = !s.paused && drape.as_ref().is_some_and(Drape::active);
                if s.pattern.is_some() || s.restart || changed || stepping || s.pull_changed {
                    break;
                }
                s = wake.wait(s).unwrap();
            }
            let pull = std::mem::take(&mut s.pull_changed).then(|| s.pull.clone());
            (s.pattern.take(), s.fabric, s.settings, std::mem::take(&mut s.restart), s.paused, pull)
        };

        // A new fabric or particle distance needs a new cloth; other
        // settings apply to the running one.
        let remesh = drape.as_ref().is_some_and(|d| d.fabric != fabric || d.settings.mesh() != settings.mesh());
        if let Some(d) = drape.as_mut().filter(|d| !remesh && d.settings != settings) {
            d.settings = settings;
            d.cloth.set_params(settings.params());
            d.wake();
        }
        let rearranged = match (&pattern, drape.as_mut()) {
            (Some(p), Some(d)) if !restart && !remesh => d.relayout(p),
            _ => false,
        };
        let rebuild = match (&pattern, &drape) {
            _ if rearranged => None,
            (Some(p), _) => Some(p.clone()),
            (None, Some(d)) if restart || remesh => Some(d.pattern.clone()),
            _ => None,
        };
        if let Some(p) = rebuild {
            let previous = if restart { None } else { drape.as_ref() };
            drape = Some(build(p, fabric, settings, previous));
        }
        let Some(d) = drape.as_mut() else { continue };
        let colliders: &[Collider] = match d.pattern.form {
            DrapeForm::DressForm => &form_colliders,
            DrapeForm::None => &floor_only,
        };
        if let Some(pull) = pull {
            d.cloth.pull(&pull);
            d.wake();
        }
        if !paused && d.active() {
            let t = Instant::now();
            let stats = pool.install(|| d.cloth.step(colliders));
            d.step_ms = t.elapsed().as_secs_f64() * 1e3;
            d.sim_time += d.cloth.params.dt;
            let still = stats.rms_speed < STILL_SPEED && !d.cloth.closing_seams();
            d.still_steps = if still { d.still_steps + 1 } else { 0 };
            if d.still_steps >= STILL_STEPS {
                d.settled_after = Some(d.sim_time);
            }
        }
        channel.0.lock().unwrap().frame = Arc::new(frame(d, colliders));
        wake();
    }
}

/// Mesh `pattern` and set its vertices where `previous` had draped them,
/// or around the form, then start closing whatever seams gape.
fn build(mut pattern: Pattern, fabric: Fabric, settings: SimSettings, previous: Option<&Drape>) -> Drape {
    pattern.assign_piece_ids();
    let garment = mesh_pattern(&pattern, &settings.mesh());
    // The warp runs along each piece's grain line, however it lies on the
    // table; a piece cut from a fabric of its own drapes as that.
    let setup: Vec<PieceSetup> = (0..garment.pieces.len())
        .map(|pi| PieceSetup {
            fabric: pattern.fabric_of(pi).map_or(fabric, |f| f.physics.into()),
            grain: pattern.pieces.get(pi).map_or(0.0, |p| p.grain_line().angle()),
            ..Default::default()
        })
        .collect();
    let mut cloth = Cloth::new(&garment, &setup, settings.params());
    let wrap = Wrap::new(&pattern);
    for (pi, mesh) in garment.pieces.iter().enumerate() {
        let (Ok(mesh), Some(range)) = (mesh, cloth.piece_vertices(pi)) else { continue };
        let piece = &pattern.pieces[pi];
        // The same piece in the old drape, carried over unless it was
        // arranged anew.
        let old = previous.and_then(|d| {
            if d.pattern.form != pattern.form {
                return None;
            }
            let oi = d.pattern.pieces.iter().position(|p| p.id == piece.id)?;
            if d.pattern.pieces[oi].arrangement != piece.arrangement || d.pattern.pieces[oi].placement != piece.placement {
                return None;
            }
            match (d.garment.pieces.get(oi), d.cloth.piece_vertices(oi)) {
                (Some(Ok(m)), Some(r)) => Some((m, &d.cloth.positions()[r.start as usize..r.end as usize])),
                _ => None,
            }
        });
        let positions = match old {
            Some((m, x)) if m.vertices == mesh.vertices => x.to_vec(),
            Some((m, x)) => mesh.vertices.iter().map(|&p| carry(m, x, p)).collect(),
            None => starting_positions(piece, mesh, &wrap, pattern.form),
        };
        for (k, pos) in positions.iter().enumerate() {
            cloth.set_position(range.start as usize + k, *pos);
        }
        for &local_v in &mesh.pins {
            let v = range.start as usize + local_v as usize;
            cloth.pin(v, Some(positions[local_v as usize]));
        }
    }
    cloth.close_seams();
    Drape {
        pattern,
        fabric,
        settings,
        garment,
        cloth,
        sim_time: 0.0,
        woken_at: 0.0,
        still_steps: 0,
        settled_after: None,
        step_ms: previous.map_or(0.0, |d| d.step_ms),
    }
}

/// Where a piece's mesh starts out: at its free 3D placement if set, else on
/// its dress-form arrangement point, else laid out automatically (wrapped
/// around the form, or standing above the floor when there is no form).
fn starting_positions(piece: &Piece, mesh: &PieceMesh, wrap: &Wrap, form: DrapeForm) -> Vec<DVec3> {
    if let Some(p) = &piece.placement {
        return arrange::place_3d(p, &mesh.vertices);
    }
    if form == DrapeForm::DressForm
        && let Some((a, point)) = piece.arrangement.as_ref().and_then(|a| Some((a, body::arrangement_point(&a.point)?)))
    {
        return point.place(a, &mesh.vertices);
    }
    match form {
        DrapeForm::DressForm => mesh.vertices.iter().map(|&p| wrap.place(p)).collect(),
        DrapeForm::None => mesh.vertices.iter().map(|&p| wrap.place_flat(p)).collect(),
    }
}

/// Where flat point `p` went in a draped piece: interpolated over the old
/// flat mesh's triangle containing it (or the nearest, extrapolating).
fn carry(old: &PieceMesh, x: &[DVec3], p: Vec2) -> DVec3 {
    let mut best = (f64::MIN, [0u32; 3], [1.0, 0.0, 0.0]);
    for t in &old.triangles {
        let [a, b, c] = t.map(|i| old.vertices[i as usize]);
        let det = (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x);
        if det.abs() < 1e-12 {
            continue;
        }
        let w1 = ((p.x - a.x) * (c.y - a.y) - (p.y - a.y) * (c.x - a.x)) / det;
        let w2 = ((b.x - a.x) * (p.y - a.y) - (b.y - a.y) * (p.x - a.x)) / det;
        let w = [1.0 - w1 - w2, w1, w2];
        let inside = w[0].min(w[1]).min(w[2]);
        if inside > best.0 {
            best = (inside, *t, w);
            if inside >= 0.0 {
                break;
            }
        }
    }
    let (_, t, w) = best;
    (0..3).map(|k| x[t[k] as usize] * w[k]).sum()
}

/// Wraps the 2D layout around a vertical cylinder around the form: the
/// layout's middle at the front, its top at the shoulders, distances kept.
struct Wrap {
    center_x: f64,
    bottom: f64,
    top: f64,
    radius: f64,
}

impl Wrap {
    fn new(pattern: &Pattern) -> Self {
        let bounds = pattern.pieces.iter().filter(|p| p.closed).filter_map(|p| p.bounds());
        let (lo, hi) = bounds.fold((Vec2::new(f64::MAX, f64::MAX), Vec2::new(f64::MIN, f64::MIN)), |(lo, hi), (a, b)| {
            (Vec2::new(lo.x.min(a.x), lo.y.min(a.y)), Vec2::new(hi.x.max(b.x), hi.y.max(b.y)))
        });
        let width = ((hi.x - lo.x) * 1e-3).max(0.0);
        // Clear of the form, and wide enough to take the layout in one turn.
        let radius = (width / std::f64::consts::TAU).max(0.27);
        Self { center_x: (lo.x + hi.x) * 0.5, bottom: lo.y, top: hi.y, radius }
    }

    fn place(&self, p: Vec2) -> DVec3 {
        let angle = (p.x - self.center_x) * 1e-3 / self.radius;
        let y = body::SHOULDER_HEIGHT + 0.05 - (self.top - p.y) * 1e-3;
        DVec3::new(self.radius * angle.sin(), y, self.radius * angle.cos())
    }

    /// Standing upright in the XY plane just above the floor, for patterns
    /// without a dress form.
    fn place_flat(&self, p: Vec2) -> DVec3 {
        DVec3::new((p.x - self.center_x) * 1e-3, 0.05 + (p.y - self.bottom) * 1e-3, 0.0)
    }
}

/// Seams still open in `d`, checked for twists and for stitches that
/// would close through `colliders` (the ground aside).
fn seam_gaps(d: &Drape, colliders: &[Collider]) -> Vec<SeamGap> {
    let x = d.cloth.positions();
    let global = |r: clothes3d_core::mesh::VertexRef| d.cloth.piece_vertices(r.piece).map(|range| range.start + r.vertex);
    let form: Vec<&Collider> = colliders.iter().filter(|c| !matches!(c, Collider::Plane { .. })).collect();
    let inside = |p: DVec3| form.iter().any(|c| c.distance(p).0 < -THROUGH_DEPTH);
    let mut gaps: Vec<SeamGap> = Vec::new();
    for st in &d.garment.stitches {
        let (Some(a), Some(b)) = (global(st.a), global(st.b)) else { continue };
        if gaps.last().is_none_or(|g| g.seam != st.seam) {
            gaps.push(SeamGap { seam: st.seam, ..Default::default() });
        }
        let g = gaps.last_mut().unwrap();
        g.pairs.push((a, b));
        let (p, q) = (x[a as usize], x[b as usize]);
        g.widest = g.widest.max((q - p).length() as f32);
        g.through_body |= [0.25, 0.5, 0.75].into_iter().any(|t| inside(p.lerp(q, t)));
    }
    gaps.retain(|g| g.widest as f64 > OPEN_GAP);
    for g in &mut gaps {
        g.twisted = twisted(x, &g.pairs);
    }
    gaps
}

/// Whether the two sides of a seam run opposite ways as seen across the
/// gap, so drawing it shut would cross it over. Seams too curled up to
/// have a direction (loops, tight curves) aren't judged.
fn twisted(x: &[DVec3], pairs: &[(u32, u32)]) -> bool {
    let (Some(&(a0, b0)), Some(&(a1, b1))) = (pairs.first(), pairs.last()) else { return false };
    let at = |i: u32| x[i as usize];
    let across = pairs.iter().map(|&(a, b)| at(b) - at(a)).sum::<DVec3>().normalize_or_zero();
    let flat = |v: DVec3| v - across * v.dot(across);
    let side = |ends: (u32, u32), path: &mut dyn Iterator<Item = u32>| {
        let length: f64 = path.collect::<Vec<_>>().windows(2).map(|w| (at(w[1]) - at(w[0])).length()).sum();
        let chord = flat(at(ends.1) - at(ends.0));
        (chord.length() > 0.25 * length).then_some(chord)
    };
    let da = side((a0, a1), &mut pairs.iter().map(|p| p.0));
    let db = side((b0, b1), &mut pairs.iter().map(|p| p.1));
    match (da, db) {
        (Some(da), Some(db)) => da.normalize().dot(db.normalize()) < -0.3,
        _ => false,
    }
}

fn frame(d: &Drape, colliders: &[Collider]) -> DrapeFrame {
    let cloth = &d.cloth;
    let n = cloth.positions().len();
    let mut vertex_piece = vec![0u32; n];
    for pi in 0..d.garment.pieces.len() {
        if let Some(r) = cloth.piece_vertices(pi) {
            vertex_piece[r.start as usize..r.end as usize].fill(pi as u32);
        }
    }
    let triangles: Vec<[u32; 3]> = cloth.triangles().collect();
    let mut strain = vec![0f32; n];
    for (t, s) in triangles.iter().zip(cloth.triangle_strains()) {
        for &v in t {
            strain[v as usize] = strain[v as usize].max(s as f32);
        }
    }
    let global = |r: clothes3d_core::mesh::VertexRef| cloth.piece_vertices(r.piece).map(|range| range.start + r.vertex);
    let mut seam_edges = Vec::new();
    for w in d.garment.stitches.windows(2) {
        if w[0].seam != w[1].seam {
            continue;
        }
        for (a, b) in [(w[0].a, w[1].a), (w[0].b, w[1].b)] {
            if let (Some(a), Some(b)) = (global(a), global(b)) {
                seam_edges.push((w[0].seam, a, b));
            }
        }
    }
    let mut lines = Vec::new();
    let mut drill_holes = Vec::new();
    let mut pins = Vec::new();
    let mut flat = vec![[0f32; 2]; n];
    for (pi, mesh) in d.garment.pieces.iter().enumerate() {
        let (Ok(mesh), Some(range)) = (mesh, cloth.piece_vertices(pi)) else { continue };
        for (k, v) in mesh.vertices.iter().enumerate() {
            flat[range.start as usize + k] = [v.x as f32, v.y as f32];
        }
        for l in &mesh.lines {
            let vertices = l.vertices.iter().map(|v| range.start + v).collect();
            lines.push(FrameLine { piece: pi, line: l.line, kind: l.kind, vertices });
        }
        for (h, v) in mesh.drill_holes.iter().enumerate() {
            if let Some(v) = v {
                drill_holes.push((pi, h, range.start + v));
            }
        }
        for &v in &mesh.pins {
            pins.push((pi, range.start + v));
        }
    }
    DrapeFrame {
        positions: cloth.positions().iter().map(|p| p.as_vec3()).collect(),
        flat,
        triangles,
        vertex_piece,
        strain,
        seam_edges,
        seam_gaps: seam_gaps(d, colliders),
        lines,
        drill_holes,
        pins,
        sim_time: d.sim_time,
        settled_after: d.settled_after,
        sewing: d.cloth.closing_seams(),
        aligning: d.cloth.aligning(),
        step_ms: d.step_ms,
        unmeshed: d.garment.pieces.iter().filter(|p| p.is_err()).count(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clothes3d_core::model::{Arrangement, InternalLine, Isometry, Point};

    fn rect(x: f64, w: f64, h: f64) -> Piece {
        let mut p = Piece::new("r");
        for (px, py) in [(x, 0.0), (x + w, 0.0), (x + w, h), (x, h)] {
            p.points.push(Point::turn(Vec2::new(px, py)));
        }
        p.closed = true;
        p
    }

    #[test]
    fn wrapping_keeps_distances_and_clears_the_form() {
        let pat = Pattern { pieces: vec![rect(0.0, 500.0, 600.0), rect(600.0, 500.0, 600.0)], ..Default::default() };
        let wrap = Wrap::new(&pat);
        let (a, b) = (wrap.place(Vec2::new(100.0, 300.0)), wrap.place(Vec2::new(110.0, 300.0)));
        assert!(((a - b).length() - 0.010).abs() < 1e-5);
        let top = wrap.place(Vec2::new(550.0, 600.0));
        assert!((top.y - body::SHOULDER_HEIGHT - 0.05).abs() < 1e-9);
        assert!(top.z > 0.25, "middle of the layout faces front");
        for c in body::colliders() {
            assert!(c.distance(a).0 > 0.0);
        }
    }

    #[test]
    fn arranged_pieces_start_on_their_point_and_move_alone() {
        let mut front = rect(0.0, 400.0, 500.0);
        front.arrangement = Some(Arrangement::at("front"));
        let mut back = rect(500.0, 400.0, 500.0);
        back.arrangement = Some(Arrangement::at("back"));
        let pat = Pattern { pieces: vec![front, back], ..Default::default() };
        let d = build(pat.clone(), Fabric::default(), SimSettings::default(), None);
        let middle = |d: &Drape, pi: usize| {
            let r = d.cloth.piece_vertices(pi).unwrap();
            let x = &d.cloth.positions()[r.start as usize..r.end as usize];
            x.iter().sum::<DVec3>() / x.len() as f64
        };
        assert!(middle(&d, 0).z > 0.1 && middle(&d, 1).z < -0.1);
        // Lift the back: only it moves.
        let mut lifted = pat;
        lifted.pieces[1].arrangement.as_mut().unwrap().offset.y = 100.0;
        let e = build(lifted, Fabric::default(), SimSettings::default(), Some(&d));
        assert!((middle(&e, 0) - middle(&d, 0)).length() < 1e-12);
        assert!(((middle(&e, 1) - middle(&d, 1)) - DVec3::new(0.0, 0.1, 0.0)).length() < 1e-9);
    }

    #[test]
    fn coarser_particles_mean_fewer_points_keeping_the_drape() {
        let pat = Pattern { pieces: vec![rect(0.0, 300.0, 300.0)], ..Default::default() };
        let mut d = build(pat.clone(), Fabric::default(), SimSettings::default(), None);
        for i in 0..d.cloth.positions().len() {
            let p = d.cloth.positions()[i];
            d.cloth.set_position(i, p + DVec3::new(0.0, -0.5, 0.0));
        }
        let coarse = SimSettings { particle_distance: 40.0, ..SimSettings::default() };
        let e = build(pat, Fabric::default(), coarse, Some(&d));
        let (n, m) = (d.cloth.positions().len(), e.cloth.positions().len());
        assert!(m * 3 < n, "{m} vs {n}");
        // The drop carries over to the new points.
        let y = |d: &Drape| d.cloth.positions().iter().map(|p| p.y).sum::<f64>() / d.cloth.positions().len() as f64;
        assert!((y(&e) - y(&d)).abs() < 0.02, "{} vs {}", y(&e), y(&d));
    }

    #[test]
    fn pieces_drape_as_their_own_fabric() {
        let mut pat = top();
        assert!(pat.set_piece_fabric(1, Some("denim")));
        let d = build(pat.clone(), Fabric::default(), SimSettings::default(), None);
        let mass = |d: &Drape, pi: usize| d.cloth.piece_vertices(pi).unwrap().map(|v| d.cloth.mass(v as usize)).sum::<f64>();
        let ratio = mass(&d, 1) / mass(&d, 0);
        // Denim weighs 400 gsm against the default poplin's 120.
        assert!((ratio / (0.40 / 0.12) - 1.0).abs() < 0.2, "{ratio}");
        // Changing only a fabric's numbers is a change the drape takes up.
        let mut d = d;
        let mut tweaked = pat;
        tweaked.fabrics[0].physics.density = 0.2;
        assert!(!d.relayout(&tweaked));
    }

    /// Every preset drapes without blowing up: a front and back sewn at
    /// the shoulders, dropped onto the form.
    #[test]
    fn every_preset_drapes_stably() {
        let colliders = body::colliders();
        for preset in clothes3d_core::fabric::presets() {
            let mut pat = top();
            for pi in 0..pat.pieces.len() {
                assert!(pat.set_piece_fabric(pi, Some(preset.slug)));
            }
            let mut d = build(pat, Fabric::default(), SimSettings { particle_distance: 30.0, ..SimSettings::default() }, None);
            for _ in 0..120 {
                d.cloth.step(&colliders);
            }
            let x = d.cloth.positions();
            assert!(x.iter().all(|p| p.is_finite()), "{} blew up", preset.slug);
            let fastest = d.cloth.velocities().iter().map(|v| v.length()).fold(0.0, f64::max);
            assert!(fastest < 5.0, "{} still flying about at {fastest} m/s", preset.slug);
        }
    }

    #[test]
    fn new_pieces_dont_take_over_deleted_ones() {
        let pat = Pattern { pieces: vec![rect(0.0, 300.0, 300.0), rect(400.0, 300.0, 300.0)], ..Default::default() };
        let mut d = build(pat.clone(), Fabric::default(), SimSettings::default(), None);
        for i in 0..d.cloth.positions().len() {
            let p = d.cloth.positions()[i];
            d.cloth.set_position(i, p + DVec3::new(0.0, -0.5, 0.0));
        }
        // Delete the first piece and add a new one in its place in the list.
        let mut edited = d.pattern.clone();
        edited.pieces.remove(0);
        edited.pieces.insert(0, rect(0.0, 300.0, 300.0));
        let e = build(edited, Fabric::default(), SimSettings::default(), Some(&d));
        let first = |d: &Drape, pi: usize| d.cloth.positions()[d.cloth.piece_vertices(pi).unwrap().start as usize];
        // The new piece starts fresh; the kept one keeps its drape though
        // it moved down the list.
        assert!((first(&e, 0) - Wrap::new(&e.pattern).place(Vec2::new(0.0, 0.0))).length() < 1e-9);
        assert!((first(&e, 1) - first(&d, 1)).length() < 1e-9);
    }

    #[test]
    fn moving_an_arrangement_moves_only_that_piece_without_remeshing() {
        let mut d = build(top(), Fabric::default(), SimSettings::default(), None);
        for _ in 0..30 {
            d.cloth.step(&body::colliders());
        }
        let before = d.cloth.positions().to_vec();
        let mut moved = d.pattern.clone();
        moved.pieces[1].arrangement.as_mut().unwrap().offset.y = 50.0;
        assert!(d.relayout(&moved));
        let back = d.cloth.piece_vertices(1).unwrap();
        let front = d.cloth.piece_vertices(0).unwrap();
        assert_eq!(&d.cloth.positions()[front.start as usize..front.end as usize], &before[front.start as usize..front.end as usize]);
        let lifted = d.cloth.positions()[back.start as usize].y - before[back.start as usize].y;
        assert!(lifted > 0.02, "{lifted}");
        assert!(d.cloth.closing_seams());
        // Anything else is a rebuild.
        let mut renamed = moved.clone();
        renamed.pieces[0].name = "Other".into();
        assert!(!d.relayout(&renamed));
    }

    #[test]
    fn moving_pieces_in_2d_leaves_the_drape_be() {
        let mut d = build(top(), Fabric::default(), SimSettings::default(), None);
        while d.cloth.closing_seams() {
            d.cloth.step(&body::colliders());
        }
        let draped = d.cloth.positions().to_vec();
        let mut moved = d.pattern.clone();
        for p in &mut moved.pieces[1].points {
            p.pos = p.pos + Vec2::new(-1234.5, 300.25);
        }
        assert!(d.relayout(&moved));
        assert_eq!(d.cloth.positions(), &draped[..]);
        assert!(!d.cloth.closing_seams());
        // A later edit of the moved piece still carries its drape over.
        let mut edited = moved.clone();
        edited.pieces[1].points[0].pos.y -= 20.0;
        let e = build(edited, Fabric::default(), SimSettings::default(), Some(&d));
        let (old, new) = (d.cloth.piece_vertices(1).unwrap(), e.cloth.piece_vertices(1).unwrap());
        let middle = |x: &[DVec3]| x.iter().sum::<DVec3>() / x.len() as f64;
        let shift = middle(&e.cloth.positions()[new.start as usize..new.end as usize]) - middle(&draped[old.start as usize..old.end as usize]);
        assert!(shift.length() < 0.01, "moved {shift}");
    }

    #[test]
    fn internal_lines_ride_along() {
        let mut pat = Pattern { pieces: vec![rect(0.0, 200.0, 300.0)], ..Default::default() };
        let points = [(0.0, 150.0), (200.0, 150.0)].map(|(x, y)| Point::turn(Vec2::new(x, y))).to_vec();
        pat.pieces[0].internals.push(InternalLine { points, kind: LineKind::DEFAULT_FOLD, ..Default::default() });
        pat.pieces[0].drill_holes.push(Vec2::new(100.0, 50.0));
        let mut d = build(pat, Fabric::default(), SimSettings::default(), None);
        let f = frame(&d, &[]);
        assert_eq!(f.lines.len(), 1);
        assert_eq!((f.lines[0].piece, f.lines[0].line, f.lines[0].kind), (0, 0, LineKind::DEFAULT_FOLD));
        assert_eq!(f.drill_holes.len(), 1);
        // Moving the piece moves its lines and holes too: no remesh.
        let mut moved = d.pattern.clone();
        let shift = Vec2::new(-512.25, 80.5);
        moved.pieces[0].transform(&Isometry::translation(shift));
        assert!(d.relayout(&moved));
        // Editing a line does remesh.
        let mut edited = moved.clone();
        edited.pieces[0].internals[0].kind = LineKind::Stitch;
        assert!(!d.relayout(&edited));
    }

    #[test]
    fn edits_carry_the_drape_over() {
        let pat = Pattern { pieces: vec![rect(0.0, 300.0, 300.0)], ..Default::default() };
        let mut d = build(pat.clone(), Fabric::default(), SimSettings::default(), None);
        // Pretend it draped: shift everything.
        for i in 0..d.cloth.positions().len() {
            let p = d.cloth.positions()[i];
            d.cloth.set_position(i, p + DVec3::new(0.0, -0.1, 0.05));
        }
        let mut wider = pat;
        wider.pieces[0].points[1].pos.x = 320.0;
        wider.pieces[0].points[2].pos.x = 320.0;
        let e = build(wider, Fabric::default(), SimSettings::default(), Some(&d));
        // A corner that didn't move in 2D lands where it was draped.
        let was = d.cloth.positions()[0];
        let now = e.cloth.positions()[0];
        assert!((was - now).length() < 1e-9, "{was} vs {now}");
        // The moved corner extrapolates past the old edge, 20 mm further on.
        let corner = e.garment.pieces[0].as_ref().unwrap().vertices.iter().position(|v| v.x == 320.0 && v.y == 0.0).unwrap();
        let old_corner = Wrap::new(&d.pattern).place(Vec2::new(300.0, 0.0)) + DVec3::new(0.0, -0.1, 0.05);
        assert!((e.cloth.positions()[corner] - old_corner).length() < 0.03);
    }

    /// A sleeveless top, front and back sewn at the sides and shoulders,
    /// arranged on the form.
    #[test]
    fn open_seams_are_checked_for_twists_and_the_form() {
        let colliders = body::colliders();
        let d = build(top(), Fabric::default(), SimSettings::default(), None);
        let gaps = seam_gaps(&d, &colliders);
        assert_eq!(gaps.iter().map(|g| g.seam).collect::<Vec<_>>(), [0, 1, 2, 3]);
        assert!(gaps.iter().all(|g| !g.trouble()), "{:?}", gaps.iter().map(|g| (g.twisted, g.through_body)).collect::<Vec<_>>());
        // One side reversed: that seam would close crossed over.
        let mut pat = top();
        pat.seams[0].b = pat.seams[0].b.reversed();
        let d = build(pat, Fabric::default(), SimSettings::default(), None);
        let gaps = seam_gaps(&d, &colliders);
        assert!(gaps[0].twisted && gaps[1..].iter().all(|g| !g.twisted));
        // The back started down at the hips: its shoulders would be pulled
        // up through the form.
        let mut pat = top();
        pat.pieces[1].arrangement.as_mut().unwrap().point = "back_hip".into();
        let d = build(pat, Fabric::default(), SimSettings::default(), None);
        assert!(seam_gaps(&d, &colliders).iter().any(|g| g.through_body));
    }

    #[test]
    fn gravity_off_leaves_pieces_floating() {
        let off = SimSettings { gravity: false, ..SimSettings::default() };
        assert_eq!(off.params().gravity, DVec3::ZERO);
        assert_eq!(SimSettings::default().params().gravity, SimParams::default().gravity);
    }

    #[test]
    fn closed_seams_have_no_gaps() {
        let mut d = build(top(), Fabric::default(), SimSettings::default(), None);
        let colliders = body::colliders();
        // Seams drawn shut, then a second to pull in the last of them.
        while d.cloth.closing_seams() {
            d.cloth.step(&colliders);
        }
        for _ in 0..60 {
            d.cloth.step(&colliders);
        }
        let gaps = seam_gaps(&d, &colliders);
        assert!(gaps.is_empty(), "{:?}", gaps.iter().map(|g| g.widest).collect::<Vec<_>>());
    }

    pub(crate) fn top() -> Pattern {
        use clothes3d_core::sewing::{EdgeSpan, OutlinePos, Seam};
        let outline = [(0.0, 0.0), (480.0, 0.0), (480.0, 500.0), (420.0, 640.0), (330.0, 660.0), (240.0, 610.0), (150.0, 660.0), (60.0, 640.0), (0.0, 500.0)];
        let piece = |name: &str, dx: f64, point: &str| {
            let mut p = Piece::new(name);
            p.points = outline.iter().map(|&(x, y)| Point::turn(Vec2::new(x + dx, y))).collect();
            p.closed = true;
            p.arrangement = Some(Arrangement { clearance: 10.0, ..Arrangement::at(point) });
            p
        };
        // Front segment `a` to back segment `b`, sewn end to end.
        let seam = |a: usize, b: usize| Seam {
            a: EdgeSpan { line: None, piece: 0, start: OutlinePos::new(a, 0.0), end: OutlinePos::new(a, 1.0), forward: true },
            b: EdgeSpan { line: None, piece: 1, start: OutlinePos::new(b, 1.0), end: OutlinePos::new(b, 0.0), forward: false },
        };
        Pattern {
            pieces: vec![piece("Front", 0.0, "front"), piece("Back", 600.0, "back")],
            seams: vec![seam(1, 8), seam(8, 1), seam(3, 6), seam(6, 3)],
            ..Default::default()
        }
    }

    /// [`top`] inside a 8% larger copy of it, arranged 25 mm further out.
    fn two_layers() -> Pattern {
        let mut p = top();
        let inner = p.clone();
        for (k, piece) in inner.pieces.iter().enumerate() {
            let mut outer = piece.clone();
            outer.name = format!("Outer {}", piece.name);
            for pt in &mut outer.points {
                pt.pos = Vec2::new(240.0 + (pt.pos.x % 600.0 - 240.0) * 1.08 + 1200.0 + 600.0 * k as f64, pt.pos.y * 1.08 - 660.0 * 0.08);
            }
            outer.arrangement.as_mut().unwrap().clearance = 35.0;
            p.pieces.push(outer);
        }
        for seam in inner.seams {
            let mut s = seam;
            s.a.piece += 2;
            s.b.piece += 2;
            p.seams.push(s);
        }
        p
    }

    /// Times draping [`top`], or with `LAYERS=2` [`two_layers`]:
    /// `cargo test --release bench_top -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn bench_top() {
        let colliders = body::colliders();
        let pattern = if std::env::var("LAYERS").is_ok_and(|v| v == "2") { two_layers() } else { top() };
        let mut d = build(pattern, Fabric::default(), SimSettings::default(), None);
        let pool = solver_pool();
        let t = Instant::now();
        let mut steps = 0;
        while steps < 600 {
            let stats = pool.install(|| d.cloth.step(&colliders));
            steps += 1;
            d.sim_time += d.cloth.params.dt;
            d.still_steps = if stats.rms_speed < STILL_SPEED && !d.cloth.closing_seams() { d.still_steps + 1 } else { 0 };
            if d.still_steps >= STILL_STEPS && d.settled_after.is_none() {
                d.settled_after = Some(d.sim_time);
            }
        }
        let per = t.elapsed() / steps;
        let mut strains = d.cloth.triangle_strains();
        strains.sort_by(f64::total_cmp);
        let strain = strains[strains.len() - 1];
        let p99 = strains[strains.len() * 99 / 100];
        println!(
            "{} vertices: {per:.1?}/step, {steps} steps, settled {:?}, strain p99 {p99:.3} max {strain:.3}, residual {:.4}",
            d.cloth.positions().len(),
            d.settled_after,
            d.cloth.residual(&colliders)
        );
    }

    #[test]
    fn free_placement_pins_and_floor_only_drape_a_bag_panel() {
        use clothes3d_core::model::Placement3d;
        use clothes3d_core::sewing::OutlinePos;

        let mut panel = rect(0.0, 200.0, 200.0);
        panel.placement = Some(Placement3d::new([0.0, 300.0, 0.0], [0.0, 0.0, 0.0]));
        // Pin top-left and top-right corners (segment 2, t = 0 and t = 1).
        panel.pins = vec![OutlinePos::new(2, 0.0), OutlinePos::new(2, 1.0)];
        let pat = Pattern { pieces: vec![panel], form: DrapeForm::None, ..Default::default() };
        let colliders = colliders_for(pat.form);
        assert_eq!(colliders.len(), 1, "floor-only collider when form is None");
        let mut d = build(pat, Fabric::default(), SimSettings::default(), None);
        let f0 = frame(&d, &colliders);
        assert_eq!(f0.pins.len(), 2);
        let pinned_y: Vec<f32> = f0.pins.iter().map(|&(_, v)| f0.positions[v as usize].y).collect();
        for _ in 0..30 {
            d.cloth.step(&colliders);
        }
        let f1 = frame(&d, &colliders);
        // Pinned corners stay fixed at y = 0.40 m while gravity runs.
        for (&(_, v), y0) in f1.pins.iter().zip(pinned_y) {
            assert!((f1.positions[v as usize].y - y0).abs() < 1e-5, "pin moved!");
        }
    }
}
