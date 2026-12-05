//! The clothes3d MCP server, run by the desktop app, so AI agents
//! can edit the open pattern live. Serves Streamable HTTP on
//! `127.0.0.1:<port>/mcp`; each tool call is handed to the UI thread as a
//! [`Job`] on the app's [`Host`], applied as one undo step and repainted.

mod edit;
mod render;
mod report;

use std::sync::Arc;
use std::time::Duration;

use base64::Engine;
use clothes3d_core::model::Pattern;
use clothes3d_core::units::Units;
use clothes3d_drape::DrapeSim;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{CallToolResult, ContentBlock};
use rmcp::schemars::{self, JsonSchema};
use rmcp::transport::streamable_http_server::session::local::LocalSessionManager;
use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService};
use rmcp::{ErrorData, tool, tool_handler, tool_router};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

pub use edit::{Edit, EditEnv, Outcome, PieceRef, apply_all as apply_edits};
pub use report::Fmt;

/// The editor as tool calls see it, on its UI thread.
pub trait Host {
    fn pattern(&self) -> &Pattern;
    /// The user's display units.
    fn units(&self) -> Units;
    fn seam_tolerance(&self) -> f64;
    /// Whether setting a segment's length moves its start rather than its end.
    fn length_moves_start(&self) -> bool;
    /// Replace the pattern as one undo step; `label` says what the agent did.
    fn commit(&mut self, label: &str, pattern: Pattern);
    /// The selection, as `{piece, points: [{piece, point}], segments: [{piece, segment}], seams}`.
    fn selection(&self) -> Value;
    /// The drape, if a 3D view is running it.
    fn drape(&mut self) -> Option<&mut DrapeSim>;
    fn gravity(&self) -> bool;
    fn set_gravity(&mut self, on: bool);
    /// Undo (or redo); false if there was nothing to do.
    fn undo(&mut self, redo: bool) -> bool;
}

/// Work for the UI thread.
pub type Job = Box<dyn FnOnce(&mut dyn Host) + Send>;

/// How long a tool call waits for the UI thread. Frames stop while the
/// window is hidden on some compositors, so don't wait forever.
const UI_TIMEOUT: Duration = Duration::from_secs(10);

/// A running server; dropping it shuts the server down.
pub struct McpServer {
    pub port: u16,
    cancel: CancellationToken,
}

impl McpServer {
    /// Listen on `port`, handing each tool call's work to `dispatch`, which
    /// must get it run on the UI thread soon (queue it and wake the loop).
    pub fn start(port: u16, dispatch: impl Fn(Job) + Send + Sync + 'static) -> Result<Self, String> {
        let listener = std::net::TcpListener::bind(("127.0.0.1", port))
            .map_err(|e| format!("MCP server couldn't listen on port {port}: {e}"))?;
        listener.set_nonblocking(true).map_err(|e| e.to_string())?;
        let cancel = CancellationToken::new();
        let tools = Tools { tool_router: Tools::tool_router(), dispatch: Arc::new(dispatch) };
        let config = StreamableHttpServerConfig::default()
            .enforce_origin_validation() // no browser pages
            .with_cancellation_token(cancel.clone());
        let service: StreamableHttpService<Tools, LocalSessionManager> =
            StreamableHttpService::new(move || Ok(tools.clone()), Default::default(), config);
        let shutdown = cancel.clone();
        std::thread::Builder::new()
            .name("mcp".into())
            .spawn(move || {
                let rt = match tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build() {
                    Ok(rt) => rt,
                    Err(e) => return eprintln!("MCP runtime failed: {e}"),
                };
                rt.block_on(async move {
                    let listener = match tokio::net::TcpListener::from_std(listener) {
                        Ok(l) => l,
                        Err(e) => return eprintln!("MCP listener failed: {e}"),
                    };
                    let router = axum::Router::new().nest_service("/mcp", service);
                    let _ = axum::serve(listener, router)
                        .with_graceful_shutdown(async move { shutdown.cancelled_owned().await })
                        .await;
                });
            })
            .map_err(|e| e.to_string())?;
        Ok(Self { port, cancel })
    }

    pub fn url(&self) -> String {
        format!("http://127.0.0.1:{}/mcp", self.port)
    }
}

impl Drop for McpServer {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

// ------------------------------------------------------------------ hosts

fn fmt(host: &dyn Host) -> Fmt {
    Fmt { units: host.units() }
}

/// Apply agent edits to a copy of the pattern; on success it replaces the
/// pattern as one undo step, on failure nothing changes.
fn apply(host: &mut dyn Host, label: &str, edits: &[Edit]) -> Result<Outcome, String> {
    let env = EditEnv { units: host.units(), length_moves_start: host.length_moves_start() };
    let mut next = host.pattern().clone();
    // Agent input reaches core code that indexes freely; never take the app down with it.
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| apply_edits(edits, &mut next, &env)))
        .unwrap_or_else(|_| Err("internal error while editing; nothing was changed".into()))?;
    host.commit(label, next);
    Ok(outcome)
}

/// Control the drape (reset, simulate or pause it; gravity on or off) and
/// report its latest frame. Fails while no 3D view is open.
fn drape(host: &mut dyn Host, action: Option<&str>, gravity: Option<bool>) -> Result<Value, String> {
    let f = fmt(host);
    if host.drape().is_none() {
        return Err("no 3D view is open; the drape runs only while one is".into());
    }
    if let Some(on) = gravity {
        host.set_gravity(on);
    }
    let on = host.gravity();
    let sim = host.drape().expect("checked above");
    match action {
        None => {}
        Some("reset") => sim.reset(),
        Some("simulate") => sim.set_paused(false),
        Some("pause") => sim.set_paused(true),
        Some(other) => return Err(format!("unknown action {other:?}: use reset, simulate or pause")),
    }
    let frame = sim.frame();
    Ok(json!({
        "units": f.name(),
        "paused": sim.paused(),
        "gravity": on,
        "time": frame.sim_time,
        "sewing": frame.sewing,
        "aligning": frame.aligning,
        "settled_after": frame.settled_after,
        "open_seams": frame.seam_gaps.iter().map(|g| json!({
            "seam": g.seam,
            "widest": f.len(g.widest as f64 * 1e3),
            "twisted": g.twisted,
            "through_body": g.through_body,
        })).collect::<Vec<_>>(),
    }))
}

// ------------------------------------------------------------------ tools

#[derive(Clone)]
struct Tools {
    tool_router: rmcp::handler::server::router::tool::ToolRouter<Self>,
    dispatch: Arc<dyn Fn(Job) + Send + Sync>,
}

fn fail(msg: impl Into<String>) -> CallToolResult {
    CallToolResult::error(vec![ContentBlock::text(msg.into())])
}

fn ok_json(v: &Value) -> CallToolResult {
    CallToolResult::success(vec![ContentBlock::text(v.to_string())])
}

impl Tools {
    /// Run `f` on the UI thread with the host and wait for its result.
    async fn on_ui<R: Send + 'static>(&self, f: impl FnOnce(&mut dyn Host) -> R + Send + 'static) -> Result<R, ErrorData> {
        let (tx, rx) = tokio::sync::oneshot::channel();
        (self.dispatch)(Box::new(move |host| {
            let _ = tx.send(f(host));
        }));
        match tokio::time::timeout(UI_TIMEOUT, rx).await {
            Ok(Ok(r)) => Ok(r),
            Ok(Err(_)) => Err(ErrorData::internal_error("clothes3d dropped the request", None)),
            Err(_) => Err(ErrorData::internal_error(
                "clothes3d didn't respond; its window may be minimized or hidden",
                None,
            )),
        }
    }

    async fn edit(&self, label: &'static str, edits: Vec<Edit>) -> Result<CallToolResult, ErrorData> {
        self.on_ui(move |host| match apply(host, label, &edits) {
            Ok(out) => ok_json(&outcome_json(fmt(host), host.pattern(), &out, host.seam_tolerance())),
            Err(e) => fail(e),
        })
        .await
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
struct GetPiece {
    /// Piece index or exact name.
    piece: PieceRef,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct DrapeControl {
    /// "reset", "simulate" or "pause"; omit to only report.
    #[serde(default)]
    action: Option<String>,
    /// Turn gravity on or off; off leaves pieces floating where sewn.
    #[serde(default)]
    gravity: Option<bool>,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct Render {
    /// Only this piece (index or name); default: the whole pattern.
    #[serde(default)]
    piece: Option<PieceRef>,
    /// Label point indices (default true).
    #[serde(default = "yes")]
    point_labels: bool,
    /// Label segment indices as s0, s1, … (default true).
    #[serde(default = "yes")]
    segment_labels: bool,
    /// Draw seams with their index and start notch (default true).
    #[serde(default = "yes")]
    seams: bool,
    /// Longest image side in pixels, 256–2048 (default 1024).
    #[serde(default)]
    size: Option<u32>,
}

fn yes() -> bool {
    true
}

#[derive(Debug, Deserialize, JsonSchema)]
struct Batch {
    /// Edits applied in order, each shaped like the matching tool's
    /// arguments plus `"op": "<tool name>"`. All succeed or none apply.
    edits: Vec<Edit>,
}

#[tool_router]
impl Tools {
    /// Overview of the open pattern: the units every length is in, each piece
    /// (index, name, closed, point/segment counts, perimeter, area, bounds)
    /// and every seam with both edge lengths and whether they match within
    /// the seam tolerance. Start here.
    #[tool(annotations(read_only_hint = true))]
    async fn get_pattern(&self) -> Result<CallToolResult, ErrorData> {
        self.on_ui(|host| ok_json(&overview(host))).await
    }

    /// One piece in full: points (x, y, kind turn/curve, Bézier handle
    /// offsets), segments (from/to point, length, curved) and the seams on it.
    /// Segment i runs from point i to point i+1 (the last closes the outline).
    #[tool(annotations(read_only_hint = true))]
    async fn get_piece(&self, Parameters(p): Parameters<GetPiece>) -> Result<CallToolResult, ErrorData> {
        self.on_ui(move |host| match piece_json(fmt(host), host.pattern(), &p.piece) {
            Ok(v) => ok_json(&v),
            Err(e) => fail(e),
        })
        .await
    }

    /// What the user has selected in the editor (piece, points, segments,
    /// seam), so requests like "lengthen this edge" can be resolved.
    #[tool(annotations(read_only_hint = true))]
    async fn get_selection(&self) -> Result<CallToolResult, ErrorData> {
        self.on_ui(|host| ok_json(&host.selection())).await
    }

    /// PNG picture of the pattern (or one piece), Y up, with point indices,
    /// segment indices (s0, s1, …), piece names, seams (colored, labeled,
    /// with a tick at each edge's start) and a scale bar. Use it to check
    /// shapes after editing.
    #[tool(annotations(read_only_hint = true))]
    async fn render(&self, Parameters(p): Parameters<Render>) -> Result<CallToolResult, ErrorData> {
        let snapshot = self
            .on_ui(move |host| {
                let piece = p.piece.as_ref().map(|r| r.resolve(host.pattern())).transpose()?;
                Ok::<_, String>((
                    host.pattern().clone(),
                    render::RenderOptions {
                        piece,
                        point_labels: p.point_labels,
                        segment_labels: p.segment_labels,
                        seams: p.seams,
                        size: p.size.unwrap_or(1024),
                        units: host.units(),
                    },
                ))
            })
            .await?;
        let (pattern, opts) = match snapshot {
            Ok(s) => s,
            Err(e) => return Ok(fail(e)),
        };
        let png = tokio::task::spawn_blocking(move || render::render_png(&pattern, &opts))
            .await
            .map_err(|e| ErrorData::internal_error(e.to_string(), None))?;
        Ok(match png {
            Ok(png) => CallToolResult::success(vec![ContentBlock::image(
                base64::engine::general_purpose::STANDARD.encode(png),
                "image/png",
            )]),
            Err(e) => fail(e),
        })
    }

    /// Add a piece from its outline points, in order. Returns its index.
    #[tool]
    async fn add_piece(&self, Parameters(p): Parameters<edit::AddPiece>) -> Result<CallToolResult, ErrorData> {
        self.edit("add piece", vec![Edit::AddPiece(p)]).await
    }

    /// Add a closed rectangular (or rounded-rectangle) piece from `origin` (bottom-left),
    /// `width`, `height`, and optional `corner_radius`, `seam_allowance`, `fabric`, `quantity`.
    #[tool]
    async fn add_rectangle(&self, Parameters(p): Parameters<edit::AddRectangle>) -> Result<CallToolResult, ErrorData> {
        self.edit("add rectangle", vec![Edit::AddRectangle(p)]).await
    }

    /// Add a closed circle or ellipse piece centered at `center` with semi-axis `rx` (and optional `ry`).
    #[tool]
    async fn add_ellipse(&self, Parameters(p): Parameters<edit::AddEllipse>) -> Result<CallToolResult, ErrorData> {
        self.edit("add ellipse", vec![Edit::AddEllipse(p)]).await
    }

    /// Round a straight corner `point` of a closed piece into a circular arc of `radius`.
    #[tool]
    async fn fillet_corner(&self, Parameters(p): Parameters<edit::FilletCorner>) -> Result<CallToolResult, ErrorData> {
        self.edit("fillet corner", vec![Edit::FilletCorner(p)]).await
    }

    /// Cut a rectangular boxed-corner notch out of `point` (`width` along incoming edge,
    /// `height` along outgoing edge, default square) and optionally sew the two cut edges together.
    #[tool]
    async fn box_corner(&self, Parameters(p): Parameters<edit::BoxCorner>) -> Result<CallToolResult, ErrorData> {
        self.edit("box corner", vec![Edit::BoxCorner(p)]).await
    }

    /// Add a closed internal line offset inward from a piece's outline (e.g. topstitch or interfacing trim).
    #[tool]
    async fn add_offset_line(&self, Parameters(p): Parameters<edit::AddOffsetLine>) -> Result<CallToolResult, ErrorData> {
        self.edit("add offset line", vec![Edit::AddOffsetLine(p)]).await
    }

    /// Place a closed piece rigidly in 3D space (position `{x,y,z}` with Y up and floor at y=0,
    /// Euler rotation `[rx, ry, rz]` degrees applied Z, X, Y). Takes precedence over body arrangement.
    #[tool]
    async fn place_piece(&self, Parameters(p): Parameters<edit::PlacePiece>) -> Result<CallToolResult, ErrorData> {
        self.edit("place piece", vec![Edit::PlacePiece(p)]).await
    }

    /// Pin outline positions on a piece so those vertices stay fixed in 3D during draping
    /// (e.g. hanging a bag by its strap tops or tacking a base to the floor).
    #[tool]
    async fn set_piece_pins(&self, Parameters(p): Parameters<edit::SetPiecePins>) -> Result<CallToolResult, ErrorData> {
        self.edit("set piece pins", vec![Edit::SetPiecePins(p)]).await
    }

    /// Set piece-level production/simulation properties: per-piece `particle_distance`
    /// (e.g. finer mesh for narrow straps) and cut `quantity`.
    #[tool]
    async fn set_piece_props(&self, Parameters(p): Parameters<edit::SetPieceProps>) -> Result<CallToolResult, ErrorData> {
        self.edit("set piece properties", vec![Edit::SetPieceProps(p)]).await
    }

    /// Set whether the pattern drapes on the dress form (`"dress_form"`) or in open space
    /// over the floor only (`"none"`, for bags and accessories).
    #[tool]
    async fn set_drape_form(&self, Parameters(p): Parameters<edit::SetDrapeForm>) -> Result<CallToolResult, ErrorData> {
        self.edit("set drape form", vec![Edit::SetDrapeForm(p)]).await
    }

    /// Replace a piece's whole outline. Seams on the piece are removed.
    #[tool]
    async fn set_piece_points(
        &self,
        Parameters(p): Parameters<edit::SetPiecePoints>,
    ) -> Result<CallToolResult, ErrorData> {
        self.edit("replace outline", vec![Edit::SetPiecePoints(p)]).await
    }

    /// Delete a piece and its seams. Later pieces move down one index.
    #[tool(annotations(destructive_hint = true))]
    async fn remove_piece(&self, Parameters(p): Parameters<edit::PieceOnly>) -> Result<CallToolResult, ErrorData> {
        self.edit("remove piece", vec![Edit::RemovePiece(p)]).await
    }

    /// Copy a piece (without seams), placed to the right of the original.
    #[tool]
    async fn duplicate_piece(&self, Parameters(p): Parameters<edit::PieceOnly>) -> Result<CallToolResult, ErrorData> {
        self.edit("duplicate piece", vec![Edit::DuplicatePiece(p)]).await
    }

    #[tool(description = "Rename a piece.")]
    async fn rename_piece(&self, Parameters(p): Parameters<edit::RenamePiece>) -> Result<CallToolResult, ErrorData> {
        self.edit("rename piece", vec![Edit::RenamePiece(p)]).await
    }

    /// Choose the fabric a piece is cut from, by preset: it drapes as that
    /// cloth (weight, stretch, stiffness) and exports with its material.
    #[tool]
    async fn set_piece_fabric(&self, Parameters(p): Parameters<edit::SetPieceFabric>) -> Result<CallToolResult, ErrorData> {
        self.edit("set piece fabric", vec![Edit::SetPieceFabric(p)]).await
    }

    /// Set where a closed piece starts out on the dress form for draping:
    /// wrapped around an arrangement point (front, back, left_side,
    /// right_side, front_hip, back_hip, left_arm, right_arm; the form faces
    /// the viewer, so its left is the viewer's right) with its middle on the
    /// point and its top edge at the point's height. Null point = automatic.
    /// Replaces the whole arrangement; omitted fields go back to defaults.
    #[tool]
    async fn arrange_piece(&self, Parameters(p): Parameters<edit::ArrangePiece>) -> Result<CallToolResult, ErrorData> {
        self.edit("arrange piece", vec![Edit::ArrangePiece(p)]).await
    }

    /// Flip, rotate (degrees counter-clockwise, about the piece center) and/or
    /// translate a piece, in that order. Seams follow.
    #[tool]
    async fn transform_piece(
        &self,
        Parameters(p): Parameters<edit::TransformPiece>,
    ) -> Result<CallToolResult, ErrorData> {
        self.edit("transform piece", vec![Edit::TransformPiece(p)]).await
    }

    /// Mirror a closed piece across a fold line made of straight, contiguous,
    /// collinear segments, merging both halves into one symmetric piece. With
    /// `symmetric`, the halves stay linked: later edits to one half are
    /// mirrored onto the other.
    #[tool]
    async fn unfold_piece(&self, Parameters(p): Parameters<edit::UnfoldPiece>) -> Result<CallToolResult, ErrorData> {
        self.edit("unfold piece", vec![Edit::UnfoldPiece(p)]).await
    }

    /// Move a point to an absolute position (`to`) and/or by an offset (`by`).
    #[tool]
    async fn move_point(&self, Parameters(p): Parameters<edit::MovePoint>) -> Result<CallToolResult, ErrorData> {
        self.edit("move point", vec![Edit::MovePoint(p)]).await
    }

    /// Insert a point on a segment at parameter t (0..1) without changing the
    /// outline's shape. Later points shift up one index; seams stay attached.
    #[tool]
    async fn insert_point(&self, Parameters(p): Parameters<edit::InsertPoint>) -> Result<CallToolResult, ErrorData> {
        self.edit("insert point", vec![Edit::InsertPoint(p)]).await
    }

    /// Delete a point; its two segments merge. Later points shift down one index.
    #[tool(annotations(destructive_hint = true))]
    async fn remove_point(&self, Parameters(p): Parameters<edit::PointOnly>) -> Result<CallToolResult, ErrorData> {
        self.edit("remove point", vec![Edit::RemovePoint(p)]).await
    }

    /// Make a point a sharp corner (`turn`) or a smooth curve point (`curve`).
    #[tool]
    async fn set_point_kind(&self, Parameters(p): Parameters<edit::SetPointKind>) -> Result<CallToolResult, ErrorData> {
        self.edit("set point kind", vec![Edit::SetPointKind(p)]).await
    }

    /// Set a point's Bézier handles (offsets from the point) to shape the
    /// curves on either side of it.
    #[tool]
    async fn set_handles(&self, Parameters(p): Parameters<edit::SetHandles>) -> Result<CallToolResult, ErrorData> {
        self.edit("set handles", vec![Edit::SetHandles(p)]).await
    }

    /// Remove a point's explicit handles; curve points go back to automatic smoothing.
    #[tool]
    async fn clear_handles(&self, Parameters(p): Parameters<edit::PointOnly>) -> Result<CallToolResult, ErrorData> {
        self.edit("clear handles", vec![Edit::ClearHandles(p)]).await
    }

    /// Set a segment's length by sliding one end point along the chord.
    /// Curved segments are solved for arc length.
    #[tool]
    async fn set_segment_length(
        &self,
        Parameters(p): Parameters<edit::SetSegmentLength>,
    ) -> Result<CallToolResult, ErrorData> {
        self.edit("set segment length", vec![Edit::SetSegmentLength(p)]).await
    }

    /// Set both control handles of a segment (cubic Bézier), as offsets from
    /// its start and end points. Smooth neighbors stay smoothly joined.
    #[tool]
    async fn set_segment_handles(
        &self,
        Parameters(p): Parameters<edit::SetSegmentHandles>,
    ) -> Result<CallToolResult, ErrorData> {
        self.edit("set segment handles", vec![Edit::SetSegmentHandles(p)]).await
    }

    /// Bend a segment so the spot at parameter t moves by `by`, like dragging
    /// the edge in the editor. Straight segments become curves.
    #[tool]
    async fn bend_segment(&self, Parameters(p): Parameters<edit::BendSegment>) -> Result<CallToolResult, ErrorData> {
        self.edit("bend segment", vec![Edit::BendSegment(p)]).await
    }

    #[tool(description = "Make a segment straight.")]
    async fn straighten_segment(
        &self,
        Parameters(p): Parameters<edit::SegmentOnly>,
    ) -> Result<CallToolResult, ErrorData> {
        self.edit("straighten segment", vec![Edit::StraightenSegment(p)]).await
    }

    /// Set seam allowance (the cut line outside the sew-line outline). Without
    /// `segments`, sets the whole piece's allowance and resets every segment
    /// to it. With `segments`, gives just those their own width (e.g. a deeper
    /// hem, 0 on a fold), or with no `width` returns them to the piece's.
    #[tool]
    async fn set_seam_allowance(
        &self,
        Parameters(p): Parameters<edit::SetSeamAllowance>,
    ) -> Result<CallToolResult, ErrorData> {
        self.edit("set seam allowance", vec![Edit::SetSeamAllowance(p)]).await
    }

    /// Sew two edges together. Each edge is a whole segment, or a stretch of
    /// outline from `start` to `end` (each a point, or a segment + t). Give
    /// `line` to run an edge along one of the piece's internal lines
    /// instead, its points and segments numbered along the line: a pocket
    /// onto its placement line, or a dart's two legs (from the hem to the
    /// tip) to each other. The starts of the two edges are sewn to each
    /// other. Returns the seam and both lengths; compare them to check the
    /// edges match.
    #[tool]
    async fn add_seam(&self, Parameters(p): Parameters<edit::AddSeam>) -> Result<CallToolResult, ErrorData> {
        self.edit("add seam", vec![Edit::AddSeam(p)]).await
    }

    /// M:N sewing: sew edges `a`, taken end to end, to edges `b`, likewise,
    /// sharing any difference in length out in proportion (each point of
    /// `a` meets the point the same fraction of the way along `b`). Edges are
    /// specified as in add_seam and may be on any pieces. Makes one seam per
    /// stretch between consecutive edge ends on either side; returns the
    /// first.
    #[tool]
    async fn sew_many(&self, Parameters(p): Parameters<edit::SewMany>) -> Result<CallToolResult, ErrorData> {
        self.edit("sew many", vec![Edit::SewMany(p)]).await
    }

    /// Delete a seam. Later seams move down one index.
    #[tool(annotations(destructive_hint = true))]
    async fn remove_seam(&self, Parameters(p): Parameters<edit::SeamOnly>) -> Result<CallToolResult, ErrorData> {
        self.edit("remove seam", vec![Edit::RemoveSeam(p)]).await
    }

    /// Walk two edges notch by notch before sewing them: pairs the notches
    /// inside each edge (in order, or as given in `pairs`) and reports each
    /// span between them with both lengths and the difference, so you can
    /// see which stretch is off rather than one total. Edges as in add_seam.
    #[tool(annotations(read_only_hint = true))]
    async fn walk_edges(&self, Parameters(p): Parameters<edit::WalkEdges>) -> Result<CallToolResult, ErrorData> {
        self.on_ui(move |host| match p.walk(host.pattern()) {
            Ok(w) => ok_json(&report::walk(fmt(host), host.pattern(), &w)),
            Err(e) => fail(e),
        })
        .await
    }

    /// Sew two edges one seam per span between paired notches (see
    /// walk_edges), so the notches meet. Spans in `ease_spans` are marked as
    /// intentional ease and not reported as mismatched.
    #[tool]
    async fn sew_walked(&self, Parameters(p): Parameters<edit::SewWalked>) -> Result<CallToolResult, ErrorData> {
        self.edit("sew walked", vec![Edit::SewWalked(p)]).await
    }

    /// Reshape one span of a walk (see walk_edges) to a length, by default
    /// the other edge's: its ends (the notches or edge ends) and every other
    /// span stay exactly where they are; the curve between bows out or
    /// flattens.
    #[tool]
    async fn adjust_walk_span(&self, Parameters(p): Parameters<edit::AdjustWalkSpan>) -> Result<CallToolResult, ErrorData> {
        self.edit("adjust span", vec![Edit::AdjustWalkSpan(p)]).await
    }

    /// Mark a seam's length difference as intentional ease (or not).
    #[tool]
    async fn set_seam_ease(&self, Parameters(p): Parameters<edit::SetSeamEase>) -> Result<CallToolResult, ErrorData> {
        self.edit("seam ease", vec![Edit::SetSeamEase(p)]).await
    }

    /// Copy a piece as a linked copy, for a lining or facing (or, with
    /// `mirrored`, the other side): edits to either's outline, curves,
    /// notches, internal lines, drill holes and grain repeat on the other.
    /// Fabric, 3D placement and pins stay each piece's own, and the seam
    /// allowance too unless `own_allowance` is false.
    #[tool]
    async fn duplicate_linked(&self, Parameters(p): Parameters<edit::DuplicateLinked>) -> Result<CallToolResult, ErrorData> {
        self.edit("linked copy", vec![Edit::DuplicateLinked(p)]).await
    }

    /// Link two existing pieces of the same shape (`b` a moved, turned or
    /// flipped copy of `a`, point for point), like a main piece and its
    /// lining drafted separately, so later edits carry over.
    #[tool]
    async fn link_pieces(&self, Parameters(p): Parameters<edit::LinkPieces>) -> Result<CallToolResult, ErrorData> {
        self.edit("link pieces", vec![Edit::LinkPieces(p)]).await
    }

    /// Unlink a piece from its linked copies and mirrored halves, so they
    /// can be edited apart.
    #[tool]
    async fn unlink_piece(&self, Parameters(p): Parameters<edit::PieceOnly>) -> Result<CallToolResult, ErrorData> {
        self.edit("unlink piece", vec![Edit::UnlinkPiece(p)]).await
    }

    /// Draft from the cut line: take the piece's outline as drawn to be its
    /// cut line, move it inward by `allowance` to make the sew line, and
    /// give the piece that allowance, so the cut line stays where it was
    /// drawn. `corners`: `keep` (default) keeps every drawn corner however
    /// sharp, `auto` lets very sharp tips be cut across, `bevel` cuts every
    /// corner across.
    #[tool]
    async fn inset_to_sew_line(&self, Parameters(p): Parameters<edit::InsetToSewLine>) -> Result<CallToolResult, ErrorData> {
        self.edit("inset to sew line", vec![Edit::InsetToSewLine(p)]).await
    }

    /// How the cut line turns the corner at a point: `auto`, `sharp` (always
    /// a point) or `bevel` (always cut across).
    #[tool]
    async fn set_cut_corner(&self, Parameters(p): Parameters<edit::SetCutCorner>) -> Result<CallToolResult, ErrorData> {
        self.edit("cut corner", vec![Edit::SetCutCorner(p)]).await
    }

    /// Make a reusable mark guide from the drill holes (snap centers…) and
    /// mark lines along an edge. The guide keeps them relative to the edge;
    /// place it on other edges with place_guide. Moving one of its marks on
    /// any piece, or changing the guide, updates every placement.
    #[tool]
    async fn guide_from_edge(&self, Parameters(p): Parameters<edit::GuideFromEdge>) -> Result<CallToolResult, ErrorData> {
        self.edit("guide from edge", vec![Edit::GuideFromEdge(p)]).await
    }

    /// Place a mark guide along an edge (from its start towards its end),
    /// adding its marks on the inside; on the matching edge of a mirror-image
    /// piece the marks come out mirrored.
    #[tool]
    async fn place_guide(&self, Parameters(p): Parameters<edit::PlaceGuide>) -> Result<CallToolResult, ErrorData> {
        self.edit("place guide", vec![Edit::PlaceGuide(p)]).await
    }

    /// Change a mark guide's holes and/or mark lines (`{x: along, y: in}`);
    /// every placement follows.
    #[tool]
    async fn set_guide_marks(&self, Parameters(p): Parameters<edit::SetGuideMarks>) -> Result<CallToolResult, ErrorData> {
        self.edit("guide marks", vec![Edit::SetGuideMarks(p)]).await
    }

    /// Delete a mark guide, or take it off one placement.
    #[tool(annotations(destructive_hint = true))]
    async fn remove_guide(&self, Parameters(p): Parameters<edit::RemoveGuide>) -> Result<CallToolResult, ErrorData> {
        self.edit("remove guide", vec![Edit::RemoveGuide(p)]).await
    }

    /// Reverse a seam's second edge, swapping which ends are sewn together.
    #[tool]
    async fn flip_seam(&self, Parameters(p): Parameters<edit::SeamOnly>) -> Result<CallToolResult, ErrorData> {
        self.edit("flip seam", vec![Edit::FlipSeam(p)]).await
    }

    /// Draw an internal line inside a piece: a dart leg or stitch line
    /// (`stitch`), a fold (`fold`, with `fold_angle`), a lengthen/shorten line,
    /// or a plain marking (`mark`, the default). Ends placed exactly on the
    /// outline stay attached to it. On symmetric pieces the mirror image is
    /// added too. Returns the line's index on the piece.
    #[tool]
    async fn add_internal_line(&self, Parameters(p): Parameters<edit::AddLine>) -> Result<CallToolResult, ErrorData> {
        self.edit("add internal line", vec![Edit::AddInternalLine(p)]).await
    }

    /// Change an internal line's points, closure, kind or fold angle;
    /// omitted fields stay as they are.
    #[tool]
    async fn set_internal_line(&self, Parameters(p): Parameters<edit::SetLine>) -> Result<CallToolResult, ErrorData> {
        self.edit("set internal line", vec![Edit::SetInternalLine(p)]).await
    }

    /// Delete an internal line. Later lines on the piece move down one index.
    #[tool(annotations(destructive_hint = true))]
    async fn remove_internal_line(
        &self,
        Parameters(p): Parameters<edit::LineOnly>,
    ) -> Result<CallToolResult, ErrorData> {
        self.edit("remove internal line", vec![Edit::RemoveInternalLine(p)]).await
    }

    /// Mark a drill hole: a dot inside a piece, e.g. a dart's tip or a
    /// pocket's corners. Returns its index on the piece.
    #[tool]
    async fn add_drill_hole(&self, Parameters(p): Parameters<edit::AddDrillHole>) -> Result<CallToolResult, ErrorData> {
        self.edit("add drill hole", vec![Edit::AddDrillHole(p)]).await
    }

    /// Delete a drill hole. Later holes on the piece move down one index.
    #[tool(annotations(destructive_hint = true))]
    async fn remove_drill_hole(
        &self,
        Parameters(p): Parameters<edit::DrillHoleOnly>,
    ) -> Result<CallToolResult, ErrorData> {
        self.edit("remove drill hole", vec![Edit::RemoveDrillHole(p)]).await
    }

    /// Mark a notch on a piece's outline, `distance` along `segment` from
    /// its start. Where that spot is sewn, a matching notch is added on the
    /// other side of the seam too (at the same fraction along it); notes
    /// name each one. Returns the notch's index on the piece. get_piece
    /// lists notches, the pieces they match on and where a match is missing.
    #[tool]
    async fn add_notch(&self, Parameters(p): Parameters<edit::AddNotch>) -> Result<CallToolResult, ErrorData> {
        self.edit("add notch", vec![Edit::AddNotch(p)]).await
    }

    /// Delete a notch and its matching notches where it is sewn (they mark
    /// one place). Later notches on those pieces move down one index.
    #[tool(annotations(destructive_hint = true))]
    async fn remove_notch(&self, Parameters(p): Parameters<edit::NotchOnly>) -> Result<CallToolResult, ErrorData> {
        self.edit("remove notch", vec![Edit::RemoveNotch(p)]).await
    }

    /// Set a piece's grain line direction: `angle` degrees counter-clockwise
    /// from straight up the table (0 straight grain, 90 cross grain, 45 bias).
    /// The line turns about its middle; get_piece reports it under "grain".
    #[tool]
    async fn set_grain(&self, Parameters(p): Parameters<edit::SetGrain>) -> Result<CallToolResult, ErrorData> {
        self.edit("set grain", vec![Edit::SetGrain(p)]).await
    }

    /// Add a dart: two stitch-line legs from the outline, `width` apart along
    /// it either side of `at`, meeting at `tip`, sewn to each other so the
    /// dart closes in the drape. Returns the new seam; a note names the legs'
    /// line indices.
    #[tool]
    async fn add_dart(&self, Parameters(p): Parameters<edit::AddDart>) -> Result<CallToolResult, ErrorData> {
        self.edit("add dart", vec![Edit::AddDart(p)]).await
    }

    /// Cut a closed piece in two along an internal line running from the
    /// outline to the outline. The piece keeps the side running along the
    /// outline from the line's first point to its last; the other side
    /// becomes a new piece (returned). Lines, holes and seams go with their
    /// side, seams over the cut are split there, and `sew` sews the cut
    /// edges back together. Symmetry links on the piece are dropped.
    #[tool]
    async fn cut_piece(&self, Parameters(p): Parameters<edit::CutPiece>) -> Result<CallToolResult, ErrorData> {
        self.edit("cut piece", vec![Edit::CutPiece(p)]).await
    }

    /// Lengthen (or, with a negative amount, shorten) a piece across an
    /// internal line running from the outline to the outline, usually a
    /// lengthen/shorten line: the smaller side moves square away from the
    /// line and straight segments bridge the gap. Shortening overlaps the
    /// sides, leaving the outline to true. Symmetry links are dropped.
    #[tool]
    async fn lengthen_piece(&self, Parameters(p): Parameters<edit::LengthenPiece>) -> Result<CallToolResult, ErrorData> {
        self.edit("lengthen piece", vec![Edit::LengthenPiece(p)]).await
    }

    /// Slash a piece along an internal line running from the outline to the
    /// outline and spread the smaller side open by `amount` at one end,
    /// turning it about the other end (`hinge`), e.g. to add flare. Straight
    /// segments bridge the opening; a negative amount overlaps the sides.
    /// Symmetry links are dropped.
    #[tool]
    async fn slash_spread(&self, Parameters(p): Parameters<edit::SlashSpread>) -> Result<CallToolResult, ErrorData> {
        self.edit("slash and spread", vec![Edit::SlashSpread(p)]).await
    }

    /// Apply several edits as one undo step; if any fails, none apply.
    /// Indices in later edits see the effect of earlier ones.
    #[tool]
    async fn batch(&self, Parameters(p): Parameters<Batch>) -> Result<CallToolResult, ErrorData> {
        self.edit("batch edit", p.edits).await
    }

    /// Control the 3D drape, which runs while a 3D view is open, and report
    /// its latest state: whether it's paused, simulated time, whether
    /// pieces are still being brought together as solid sheets (aligning)
    /// or their seams sewn, and seams still open, each flagged if twisted
    /// (its sides run opposite ways; flip_seam fixes it) or closing through
    /// the form. "reset" puts pieces back where they start out and holds
    /// them there, seams open, until "simulate"; the report reflects the
    /// last frame, so call again with no action to see a reset take effect.
    #[tool]
    async fn drape(&self, Parameters(p): Parameters<DrapeControl>) -> Result<CallToolResult, ErrorData> {
        self.on_ui(move |host| match drape(host, p.action.as_deref(), p.gravity) {
            Ok(v) => ok_json(&v),
            Err(e) => fail(e),
        })
        .await
    }

    /// Undo the last change (the agent's or the user's).
    #[tool]
    async fn undo(&self) -> Result<CallToolResult, ErrorData> {
        self.on_ui(|host| if host.undo(false) { ok_json(&overview(host)) } else { fail("nothing to undo") })
            .await
    }

    /// Redo the last undone change.
    #[tool]
    async fn redo(&self) -> Result<CallToolResult, ErrorData> {
        self.on_ui(|host| if host.undo(true) { ok_json(&overview(host)) } else { fail("nothing to redo") })
            .await
    }
}

#[tool_handler(
    router = self.tool_router,
    name = "clothes3d",
    instructions = "Live control of the clothes3d sewing-pattern editor; the user sees every change \
immediately and can undo it. Lengths and coordinates use the user's display units (named in every \
reply as \"units\"); bare numbers are in those units, and strings may name a unit: \"90mm\", \"9 cm\", \
\"3 1/2 in\". Y points up. Pieces are outlines of turn (corner) and curve (smooth) points; segment i \
runs from point i to point i+1. Outlines are sew lines; seam allowance (set_seam_allowance) adds a \
cut line outside them, per piece or per segment. Symmetric pieces (get_pattern lists them under \
\"symmetries\") are linked: an edit to one side is repeated, mirrored, on the other; linings and facings can be \
linked copies (duplicate_linked, link_pieces). Check edges with walk_edges before sewing them notch by notch; \
mark guides (guide_from_edge, place_guide) keep repeated marks in step. Call get_pattern first, render to look at shapes, and batch for \
multi-step changes. Indices shift after inserting or removing points, pieces and seams; every edit \
reply lists the updated pieces."
)]
impl rmcp::ServerHandler for Tools {}

/// The reply for a successful edit: what was created, the updated pieces in
/// full, and seams on them that no longer match.
fn outcome_json(app_units: Fmt, pattern: &Pattern, out: &Outcome, tolerance: f64) -> Value {
    let mut v = json!({ "units": app_units.name() });
    if let Some((kind, index)) = out.created {
        v["created"] = json!({ kind: index });
    }
    if !out.notes.is_empty() {
        v["notes"] = out.notes.clone().into();
    }
    v["pieces"] =
        out.touched.iter().map(|&i| report::piece_detail(app_units, pattern, i)).collect::<Vec<_>>().into();
    if let Some(("seam", i)) = out.created {
        v["seam"] = report::seam(app_units, pattern, i, tolerance);
    }
    let warnings = report::seam_warnings(app_units, pattern, &out.touched, tolerance);
    if !warnings.is_empty() {
        v["mismatched_seams"] = warnings.into();
    }
    v
}

fn overview(host: &dyn Host) -> Value {
    report::overview(fmt(host), host.pattern(), host.seam_tolerance())
}

fn piece_json(f: Fmt, pattern: &Pattern, piece: &PieceRef) -> Result<Value, String> {
    let i = piece.resolve(pattern)?;
    let mut v = report::piece_detail(f, pattern, i);
    v["units"] = f.name().into();
    Ok(v)
}

