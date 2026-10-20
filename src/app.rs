use std::path::PathBuf;

mod drape_view;
mod inspector;
mod pattern_tools;
mod sew_many;
mod sewing_mode;

use sew_many::SewMany;
use sewing_mode::Mode;

use eframe::egui::{
    self, Align2, Color32, FontId, Key, Modifiers, PointerButton, Pos2, Rect, Sense, Stroke, pos2,
};
use eframe::egui_wgpu::RenderState;

use serde::{Deserialize, Serialize};

use crate::curves::{CurveEdit, HandleSide};
use crate::drape::{DrapeRenderer, DrapeSim, FabricPreset, SimSettings};
use crate::mcp::{self, McpServer};
use crate::dxf;
use crate::palette::{Entry, Palette};
use crate::settings::Settings;
use crate::theme;
use crate::units::{InchFormat, Lengths, Units};
use crate::model::{InternalLine, Isometry, LineKind, Pattern, Piece, Point, PointKind, Polycurve, Vec2, triangulate};
use crate::sewing::{EdgeSpan, OutlinePos, Seam, point_at_fraction};
use crate::view::{Projection, View};
use crate::viewport::{self, Viewport};
use crate::widgets::{self, SeamRow, ToolIcon};

/// Pick radius for points and lines, in screen pixels.
const PICK_PX: f32 = 8.0;
const UNDO_LIMIT: usize = 200;
/// Storage key for the persisted working session.
const SESSION_KEY: &str = "session";
/// Screen distance within which a sewing end snaps to the matching-length point.
const MATCH_SNAP_PX: f32 = 12.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tool {
    Select,
    Draw,
    Line,
    Dart,
    AddPoint,
    Curve,
    SelectSeam,
    Sew,
    SewMany,
}

impl Tool {
    fn mode(self) -> Mode {
        match self {
            Tool::SelectSeam | Tool::Sew | Tool::SewMany => Mode::Sewing,
            _ => Mode::Pattern,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Tool::Select => "Select (V)",
            Tool::Draw => "Draw piece (P)",
            Tool::Line => "Internal line (I)",
            Tool::Dart => "Dart (T)",
            Tool::AddPoint => "Add point (A)",
            Tool::Curve => "Edit curve (E)",
            Tool::SelectSeam => "Select seam (V)",
            Tool::Sew => "Free sewing (S)",
            Tool::SewMany => "M:N sewing (M)",
        }
    }

    fn icon(self) -> ToolIcon {
        match self {
            Tool::Select => ToolIcon::Select,
            Tool::Draw => ToolIcon::Draw,
            Tool::Line => ToolIcon::Line,
            Tool::Dart => ToolIcon::Dart,
            Tool::AddPoint => ToolIcon::AddPoint,
            Tool::Curve => ToolIcon::Curve,
            Tool::SelectSeam => ToolIcon::SelectSeam,
            Tool::Sew => ToolIcon::Sew,
            Tool::SewMany => ToolIcon::SewMany,
        }
    }

    /// Shortcut key.
    fn key(self) -> &'static str {
        match self {
            Tool::Select => "V",
            Tool::Draw => "P",
            Tool::Line => "I",
            Tool::Dart => "T",
            Tool::AddPoint => "A",
            Tool::Curve => "E",
            Tool::SelectSeam => "V",
            Tool::Sew => "S",
            Tool::SewMany => "M",
        }
    }

    /// Longer help, shown on the tool's button.
    fn help(self) -> &'static str {
        match self {
            Tool::Select => {
                "Click a point or edge to select (Shift+click for several), or drag a box on empty \
                 canvas (Ctrl+drag over pieces) to select points. Type a length + Enter \
                 to resize one segment. Drag to move (arrows nudge), drag handles to shape curves. \
                 Double-click an edge to add a point. R rotate, H flip, Ctrl+D duplicate, U unfold. \
                 Shift+U unfolds symmetric and Ctrl+Shift+D makes a mirrored copy: edits to one side \
                 are mirrored onto the other"
            }
            Tool::Draw => {
                "Click to place points, or type a length + Enter to place the next point toward the \
                 cursor. Click the first point or press Enter to close, Esc to stop. Click the end of \
                 an open line to continue it, or join it to the line being drawn"
            }
            Tool::Line => {
                "Click on a piece to start a line inside it: dart legs, stitch and placement lines, \
                 folds, lengthen/shorten lines. Click to add points (they snap to the outline), or type \
                 a length + Enter. Enter or Esc ends the line; clicking its first point closes it. \
                 Click the end of an open line to continue it, or join it to the line being drawn. \
                 Double-click to place a drill hole"
            }
            Tool::Dart => {
                "Click the outline where the dart opens, then click its tip. The legs are drawn as \
                 stitch lines and sewn together, so the dart closes in the drape. Type a length + \
                 Enter to set the dart's width"
            }
            Tool::AddPoint => "Click on an outline to insert a point",
            Tool::Curve => {
                "Drag an edge to bend it; double-click it to remove the curvature. Select points or \
                 edges to show handles; drag a handle to shape the curve (Alt breaks a smooth point)"
            }
            Tool::SelectSeam => {
                "Click a seam's edge or badge to select it (Shift+click for several), or drag a box \
                 across seams. Delete removes the selected seams"
            }
            Tool::Sew => {
                "Click a start point on an edge or internal line, then its end; then the same for \
                 the edge to sew it to. Sew a pocket to its placement line, or a dart's legs together"
            }
            Tool::SewMany => {
                "Click whole edges or internal line segments, on any pieces, for one side (each starts at the end nearer the \
                 click; click again to reverse), Enter, then the edges for the other side and Enter \
                 to sew them: lengths are shared out in proportion"
            }
        }
    }
}

/// Everything runnable from the command palette.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Command {
    Tool(Tool),
    ClosePiece,
    Undo,
    Redo,
    New,
    Open,
    Save,
    SaveAs,
    ExportDxf,
    Fit,
    SplitView,
    CloseView,
    ToggleGrid,
    ToggleSnapPoints,
    ToggleMatchSnap,
    ToggleLengths,
    ToggleAllowance,
    ToggleUnits,
    Settings,
    Delete,
    ToggleCurve,
    ClearHandles,
    Straighten,
    RotateCw,
    RotateCcw,
    FlipH,
    FlipV,
    Duplicate,
    DuplicateMirrored,
    Unfold,
    UnfoldSymmetric,
    Unlink,
    AddAllowance,
    RemoveAllowance,
    DrapeView,
    ToggleSimulation,
    ResetDrape,
    ToggleGravity,
}

/// Palette rows: command, label, shortcut. Tools first, since activating a
/// tool is the most common use.
const COMMANDS: &[(Command, &str, &str)] = &[
    (Command::Tool(Tool::Select), "Select tool", "V"),
    (Command::Tool(Tool::Draw), "Draw piece tool", "P"),
    (Command::Tool(Tool::Line), "Internal line tool", "I"),
    (Command::Tool(Tool::Dart), "Dart tool", "T"),
    (Command::Tool(Tool::AddPoint), "Add point tool", "A"),
    (Command::Tool(Tool::Curve), "Edit curve tool", "E"),
    (Command::Tool(Tool::SelectSeam), "Select seam tool", "V"),
    (Command::Tool(Tool::Sew), "Free sewing tool", "S"),
    (Command::Tool(Tool::SewMany), "M:N sewing tool", "M"),
    (Command::ClosePiece, "Close piece or line being drawn", "Enter"),
    (Command::Undo, "Undo", "Ctrl+Z"),
    (Command::Redo, "Redo", "Ctrl+Shift+Z"),
    (Command::New, "New pattern", ""),
    (Command::Open, "Open pattern…", "Ctrl+O"),
    (Command::Save, "Save pattern", "Ctrl+S"),
    (Command::SaveAs, "Save pattern as…", ""),
    (Command::ExportDxf, "Export DXF (AAMA/ASTM)…", ""),
    (Command::Fit, "Fit view to pattern", "F"),
    (Command::SplitView, "Split view", ""),
    (Command::DrapeView, "Show / hide 3D drape view", "D"),
    (Command::ToggleSimulation, "Pause / resume drape simulation", "Space"),
    (Command::ResetDrape, "Reset drape", ""),
    (Command::ToggleGravity, "Toggle gravity", ""),
    (Command::CloseView, "Close view", ""),
    (Command::ToggleGrid, "Toggle grid snapping", "G"),
    (Command::ToggleSnapPoints, "Toggle snap to points", ""),
    (Command::ToggleMatchSnap, "Toggle snap to matching seam length", ""),
    (Command::ToggleLengths, "Toggle segment length labels", "L"),
    (Command::ToggleAllowance, "Toggle seam allowance display", ""),
    (Command::ToggleUnits, "Toggle units (mm / inches)", ""),
    (Command::Settings, "Settings…", ""),
    (Command::Delete, "Delete selection", "Del"),
    (Command::ToggleCurve, "Toggle turn / curve point", "C"),
    (Command::ClearHandles, "Clear point handles", ""),
    (Command::Straighten, "Remove curvature from selected segments", "Shift+C"),
    (Command::RotateCw, "Rotate piece 90° clockwise", "R"),
    (Command::RotateCcw, "Rotate piece 90° counter-clockwise", "Shift+R"),
    (Command::FlipH, "Flip piece horizontally", "H"),
    (Command::FlipV, "Flip piece vertically", "Shift+H"),
    (Command::Duplicate, "Duplicate piece", "Ctrl+D"),
    (Command::DuplicateMirrored, "Duplicate piece mirrored (linked symmetric)", "Ctrl+Shift+D"),
    (Command::Unfold, "Unfold piece along selected edges", "U"),
    (Command::UnfoldSymmetric, "Unfold piece symmetric (linked halves)", "Shift+U"),
    (Command::Unlink, "Unlink symmetric piece", ""),
    (Command::AddAllowance, "Add seam allowance around piece", ""),
    (Command::RemoveAllowance, "Remove seam allowance from piece", ""),
];

/// An in-progress drag with the Select tool.
enum Drag {
    /// Selected points, moved together by the grabbed point's (snapped) offset.
    Points { grabbed: PointRef, original: Vec<(PointRef, Vec2)> },
    /// Whole piece, `moved` so far from where the drag started; grid snapping
    /// applies to the total displacement rather than accumulating error.
    Piece { piece: usize, start: Vec2, moved: Vec2 },
    /// One Bézier handle of a point.
    Handle { point: PointRef, side: HandleSide },
    /// A drill hole `(piece, hole)`.
    Hole { hole: (usize, usize) },
    /// Bending a segment: the curve point at `t` follows the cursor, starting
    /// from the segment's handles when the drag began.
    Bend { piece: usize, seg: usize, t: f64, grab: Vec2, start: (Vec2, Vec2) },
    /// Rectangle selection between two screen positions of `viewport`;
    /// `additive` (Shift) adds to the current selection instead of replacing it.
    Marquee { viewport: usize, start: Pos2, end: Pos2, additive: bool },
}

/// A place to sew from or to: on a piece's outline, or on its internal line
/// with id `line`.
#[derive(Clone, Copy, Debug, PartialEq)]
struct SewPos {
    piece: usize,
    line: Option<u32>,
    at: OutlinePos,
}

impl SewPos {
    /// The span from here to `end` on the same path.
    fn to(self, end: OutlinePos, forward: bool) -> EdgeSpan {
        EdgeSpan { piece: self.piece, line: self.line, start: self.at, end, forward }
    }

    fn path<'a>(&self, pieces: &'a [Piece]) -> Option<&'a dyn Polycurve> {
        self.to(self.at, true).path(pieces)
    }

    fn pos(&self, pieces: &[Piece]) -> Vec2 {
        self.to(self.at, true).eval(pieces, self.at)
    }

    fn same_path(&self, other: &Self) -> bool {
        (self.piece, self.line) == (other.piece, other.line)
    }

    /// This spot on `other`'s path, if it lies on it.
    fn onto(&self, pieces: &[Piece], other: &Self) -> Option<Self> {
        let (seg, t, _, d) = other.path(pieces)?.closest_on_outline(self.pos(pieces))?;
        (d < 1e-4).then_some(Self { at: OutlinePos::new(seg, t), ..*other })
    }
}

/// Progress through the four clicks of the free sewing tool.
#[derive(Clone, Copy, Debug)]
enum SewState {
    Idle,
    /// First span's start chosen.
    FirstStart(SewPos),
    /// First span complete.
    First(EdgeSpan),
    /// First span complete, second span's start chosen.
    SecondStart(EdgeSpan, SewPos),
}

/// A piece's outline (`line: None`) or one of its internal lines.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PathRef {
    piece: usize,
    line: Option<usize>,
}

impl PathRef {
    const fn outline(piece: usize) -> Self {
        Self { piece, line: None }
    }

    fn get(self, pattern: &Pattern) -> &dyn Polycurve {
        let piece = &pattern.pieces[self.piece];
        match self.line {
            Some(li) => &piece.internals[li],
            None => piece,
        }
    }

    fn get_mut(self, pattern: &mut Pattern) -> &mut dyn Polycurve {
        let piece = &mut pattern.pieces[self.piece];
        match self.line {
            Some(li) => &mut piece.internals[li],
            None => piece,
        }
    }

    fn exists(self, pattern: &Pattern) -> bool {
        pattern.pieces.get(self.piece).is_some_and(|p| self.line.is_none_or(|li| li < p.internals.len()))
    }
}

/// A point on a piece's outline or on one of its internal lines.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PointRef {
    piece: usize,
    line: Option<usize>,
    point: usize,
}

impl PointRef {
    const fn outline(piece: usize, point: usize) -> Self {
        Self { piece, line: None, point }
    }

    const fn path(self) -> PathRef {
        PathRef { piece: self.piece, line: self.line }
    }

    fn get(self, pattern: &Pattern) -> &Point {
        &self.path().get(pattern).points()[self.point]
    }

    fn get_mut(self, pattern: &mut Pattern) -> &mut Point {
        &mut self.path().get_mut(pattern).points_mut()[self.point]
    }

    fn exists(self, pattern: &Pattern) -> bool {
        self.path().exists(pattern) && self.point < self.path().get(pattern).points().len()
    }
}

/// Working state restored on the next launch.
#[derive(Serialize, Deserialize)]
#[serde(default)]
struct Session {
    pattern: Pattern,
    file: Option<PathBuf>,
    viewports: Vec<Viewport>,
    active_viewport: usize,
    fabric: FabricPreset,
    sim: SimSettings,
    /// Camera of sessions saved before there were several viewports.
    #[serde(skip_serializing, deserialize_with = "legacy_view")]
    view: Option<View>,
}

/// Old sessions stored the camera as a plain `view: (...)`, not an `Option`.
fn legacy_view<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<View>, D::Error> {
    View::deserialize(d).map(Some)
}

impl Default for Session {
    fn default() -> Self {
        App::default().session()
    }
}

pub struct App {
    pattern: Pattern,
    /// Windows onto the pattern, laid out side by side; never empty.
    viewports: Vec<Viewport>,
    /// The viewport last hovered: keyboard view commands apply to it.
    active_viewport: usize,
    tool: Tool,
    selected_piece: Option<usize>,
    /// Selected points; Shift+click adds or removes.
    selected_points: Vec<PointRef>,
    /// Selected seams; Shift+click adds or removes.
    selected_seams: Vec<usize>,
    /// Selected outline segments `(piece, seg)`; Shift+click adds or removes.
    selected_segments: Vec<(usize, usize)>,
    /// Selected internal line `(piece, line)`.
    selected_line: Option<(usize, usize)>,
    /// Selected drill hole `(piece, hole)`.
    selected_hole: Option<(usize, usize)>,
    /// Digits typed for a precise length (draw tool or selected segment).
    length_input: String,
    /// Angle (degrees, counter-clockwise) for the "Rotate by" command.
    rotate_angle: f64,
    sew: SewState,
    sew_many: SewMany,
    /// Where the dart being placed opens: `(piece, outline position)`.
    dart: Option<(usize, OutlinePos)>,
    /// Which end of a line slash and spread turns about (0 start, 1 end).
    spread_pivot: usize,
    /// Tool last used in each mode, to return to on switching.
    pattern_tool: Tool,
    sewing_tool: Tool,
    /// Piece outline or internal line being drawn with the Draw or Line tool.
    drawing: Option<PathRef>,
    /// Point or piece being dragged with the Select tool.
    dragging: Option<Drag>,
    undo: Vec<Pattern>,
    redo: Vec<Pattern>,
    /// Application preferences, saved apart from the session.
    settings: Settings,
    /// Settings as last written to disk, to save only on change.
    saved_settings: Settings,
    show_settings: bool,
    /// Edge under the last right-click `(piece, seg, t)`, for the context menu.
    context_target: Option<(usize, usize, f64)>,
    file: Option<PathBuf>,
    status: String,
    cursor_world: Option<Vec2>,
    palette: Palette,
    /// MCP server for AI agents, while enabled in the settings.
    mcp: Option<McpServer>,
    /// Why the MCP server isn't running, if starting it failed.
    mcp_error: Option<String>,
    /// `(enabled, port)` the MCP server was last started or stopped for.
    mcp_applied: Option<(bool, u16)>,
    /// For starting the MCP server, which wakes the UI on requests.
    egui_ctx: Option<egui::Context>,
    /// Drape simulation, running while a viewport shows it.
    drape: Option<DrapeSim>,
    drape_renderer: Option<DrapeRenderer>,
    /// The GPU, for drawing drape viewports; `None` until the first frame.
    render_state: Option<RenderState>,
    fabric: FabricPreset,
    sim_settings: SimSettings,
    show_strain: bool,
    show_seam_lines: bool,
    show_internal_lines: bool,
    /// In-progress drag in a drape viewport.
    drape_drag: Option<drape_view::DrapeDrag>,
    /// Drape viewports show arrangement points to click.
    arranging: bool,
}

impl Default for App {
    fn default() -> Self {
        Self {
            pattern: Pattern::default(),
            viewports: vec![Viewport::default()],
            active_viewport: 0,
            tool: Tool::Draw,
            selected_piece: None,
            selected_points: Vec::new(),
            selected_seams: Vec::new(),
            selected_segments: Vec::new(),
            length_input: String::new(),
            rotate_angle: 15.0,
            sew: SewState::Idle,
            sew_many: SewMany::default(),
            dart: None,
            spread_pivot: 0,
            pattern_tool: Tool::Select,
            sewing_tool: Tool::SelectSeam,
            drawing: None,
            selected_line: None,
            selected_hole: None,
            dragging: None,
            undo: Vec::new(),
            redo: Vec::new(),
            settings: Settings::default(),
            saved_settings: Settings::default(),
            show_settings: false,
            context_target: None,
            file: None,
            status: String::new(),
            cursor_world: None,
            palette: Palette::default(),
            mcp: None,
            mcp_error: None,
            mcp_applied: None,
            egui_ctx: None,
            drape: None,
            drape_renderer: None,
            render_state: None,
            fabric: FabricPreset::default(),
            sim_settings: SimSettings::default(),
            show_strain: true,
            show_seam_lines: true,
            show_internal_lines: true,
            drape_drag: None,
            arranging: false,
        }
    }
}

impl App {
    /// Create the app, restoring the previous session from `storage`. A
    /// pattern file given on the command line takes precedence.
    pub fn new(ctx: &egui::Context, storage: Option<&dyn eframe::Storage>, path: Option<PathBuf>) -> Self {
        theme::apply(ctx);
        let mut app = Self { egui_ctx: Some(ctx.clone()), ..Self::default() };
        let (settings, error) = Settings::load();
        app.saved_settings = settings.clone();
        app.settings = settings;
        if let Some(e) = error {
            app.status = e;
        }
        if let Some(session) = storage.and_then(|s| eframe::get_value::<Session>(s, SESSION_KEY)) {
            app.restore(session);
        }
        if let Some(path) = path {
            app.load(path);
            // Loading pushes an undo step; a fresh launch shouldn't start with one.
            app.undo.clear();
        }
        app.sync_mcp_server();
        app
    }

    fn session(&self) -> Session {
        Session {
            pattern: self.pattern.clone(),
            file: self.file.clone(),
            viewports: self.viewports.clone(),
            active_viewport: self.active_viewport,
            fabric: self.fabric,
            sim: self.sim_settings,
            view: None,
        }
    }

    fn restore(&mut self, s: Session) {
        self.pattern = s.pattern;
        self.file = s.file;
        // Only old sessions have `view`; their `viewports` is just the default.
        self.viewports = match (s.view, s.viewports) {
            (Some(view), _) => vec![Viewport::pattern(view)],
            (None, v) if !v.is_empty() => v,
            _ => vec![Viewport::default()],
        };
        self.active_viewport = s.active_viewport.min(self.viewports.len() - 1);
        self.fabric = s.fabric;
        self.sim_settings = s.sim;
        // A stale or hand-edited session must not leave dangling indices.
        self.validate_selection();
    }

    // ---------------------------------------------------------------- history

    /// Snapshot the pattern before a modification.
    fn checkpoint(&mut self) {
        self.undo.push(self.pattern.clone());
        if self.undo.len() > UNDO_LIMIT {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    fn undo(&mut self) {
        if let Some(prev) = self.undo.pop() {
            self.redo.push(std::mem::replace(&mut self.pattern, prev));
            self.after_history_change();
        }
    }

    fn redo(&mut self) {
        if let Some(next) = self.redo.pop() {
            self.undo.push(std::mem::replace(&mut self.pattern, next));
            self.after_history_change();
        }
    }

    fn after_history_change(&mut self) {
        self.drawing = None;
        self.dragging = None;
        self.sew = SewState::Idle;
        self.sew_many = SewMany::default();
        self.validate_selection();
    }

    fn validate_selection(&mut self) {
        let n = self.pattern.pieces.len();
        if self.selected_piece.is_some_and(|i| i >= n) {
            self.selected_piece = None;
        }
        let pieces = &self.pattern.pieces;
        self.selected_points.retain(|r| r.exists(&self.pattern));
        self.selected_segments
            .retain(|&(pi, seg)| pieces.get(pi).is_some_and(|p| seg < p.segment_count()));
        let seams = self.pattern.seams.len();
        self.selected_seams.retain(|&i| i < seams);
        if self.selected_line.is_some_and(|(pi, li)| !PathRef { piece: pi, line: Some(li) }.exists(&self.pattern)) {
            self.selected_line = None;
        }
        if self.selected_hole.is_some_and(|(pi, h)| self.pattern.pieces.get(pi).is_none_or(|p| h >= p.drill_holes.len())) {
            self.selected_hole = None;
        }
        if self.drawing.is_some_and(|d| !d.exists(&self.pattern)) {
            self.drawing = None;
        }
    }

    // ----------------------------------------------------------------- files

    fn new_pattern(&mut self) {
        self.checkpoint();
        self.pattern = Pattern::default();
        self.file = None;
        self.after_history_change();
        self.clear_selection();
    }

    fn open(&mut self) {
        if let Some(path) = rfd::FileDialog::new().add_filter("Pattern", &["json"]).pick_file() {
            self.load(path);
        }
    }

    fn load(&mut self, path: PathBuf) {
        let result = std::fs::read_to_string(&path)
            .map_err(|e| e.to_string())
            .and_then(|s| serde_json::from_str::<Pattern>(&s).map_err(|e| e.to_string()));
        match result {
            Ok(p) => {
                self.checkpoint();
                self.pattern = p;
                self.after_history_change();
                self.status = format!("Opened {}", path.display());
                self.file = Some(path);
                self.fit_all();
            }
            Err(e) => self.status = format!("Open failed: {e}"),
        }
    }

    fn save(&mut self, save_as: bool) {
        let path = match (&self.file, save_as) {
            (Some(p), false) => p.clone(),
            _ => {
                let Some(p) = rfd::FileDialog::new()
                    .add_filter("Pattern", &["json"])
                    .set_file_name("pattern.json")
                    .save_file()
                else {
                    return;
                };
                p
            }
        };
        let result = serde_json::to_string_pretty(&self.pattern)
            .map_err(|e| e.to_string())
            .and_then(|s| std::fs::write(&path, s).map_err(|e| e.to_string()));
        match result {
            Ok(()) => {
                self.status = format!("Saved {}", path.display());
                self.file = Some(path);
            }
            Err(e) => self.status = format!("Save failed: {e}"),
        }
    }

    fn export_dxf(&mut self) {
        let stem = self.file.as_ref().and_then(|f| f.file_stem()).map(|s| s.to_string_lossy().into_owned());
        let style = stem.as_deref().unwrap_or("pattern");
        let Some(path) = rfd::FileDialog::new()
            .add_filter("DXF (AAMA/ASTM)", &["dxf"])
            .set_file_name(format!("{style}.dxf"))
            .save_file()
        else {
            return;
        };
        let export = dxf::export_aama(&self.pattern, style);
        let exported = self.pattern.pieces.len() - export.skipped.len();
        self.status = match std::fs::write(&path, export.text) {
            Ok(()) if export.skipped.is_empty() => {
                format!("Exported {exported} piece(s) to {}", path.display())
            }
            Ok(()) => format!(
                "Exported {exported} piece(s) to {}; skipped open piece(s): {}",
                path.display(),
                export.skipped.join(", ")
            ),
            Err(e) => format!("Export failed: {e}"),
        };
    }

    // --------------------------------------------------------------- editing

    fn set_tool(&mut self, tool: Tool) {
        if tool != self.tool {
            self.finish_drawing(false);
        }
        self.tool = tool;
        match tool.mode() {
            Mode::Pattern => self.pattern_tool = tool,
            Mode::Sewing => self.sewing_tool = tool,
        }
        self.sew = SewState::Idle;
        self.sew_many = SewMany::default();
        self.dart = None;
        self.dragging = None;
    }

    /// End the piece being drawn. Closes it if requested and it has 3+ points;
    /// discards it if it has fewer than 2 points.
    fn finish_drawing(&mut self, close: bool) {
        let Some(d) = self.drawing.take() else { return };
        let n = d.get(&self.pattern).points().len();
        let piece = &mut self.pattern.pieces[d.piece];
        if n < 2 {
            match d.line {
                Some(li) => drop(piece.internals.remove(li)),
                None => self.pattern.remove_piece(d.piece),
            }
            self.clear_selection();
            return;
        }
        if close && n >= 3 {
            match d.line {
                Some(li) => piece.internals[li].closed = true,
                None => piece.closed = true,
            }
        }
    }

    /// After dragging point `r` on its own: if it's the end of an open line
    /// and was dropped onto another open end (snapped to the same spot),
    /// join the two, closing the line if both ends are its own.
    fn join_dropped_end(&mut self, r: PointRef) {
        if let Some(li) = r.line {
            self.join_dropped_line_end(r.piece, li, r.point);
            return;
        }
        let pieces = &self.pattern.pieces;
        if !pieces[r.piece].is_open_end(r.point) {
            return;
        }
        let at = pieces[r.piece].points[r.point].pos;
        let target = pieces.iter().enumerate().find_map(|(pi, p)| {
            (0..p.points.len())
                .find(|&i| (pi, i) != (r.piece, r.point) && p.is_open_end(i) && (p.points[i].pos - at).length() < 1e-6)
                .map(|i| (pi, i))
        });
        let Some(target) = target else { return };
        let closing = target.0 == r.piece;
        if let Some(joined) = self.pattern.join_ends((r.piece, r.point), target) {
            self.clear_selection();
            self.selected_piece = Some(joined);
            self.status = if closing { "Piece closed" } else { "Lines joined" }.into();
        }
    }

    /// [`Self::join_dropped_end`] for point `i` of internal line `li` of
    /// piece `pi`, joining it to another open line end on the piece.
    fn join_dropped_line_end(&mut self, pi: usize, li: usize, i: usize) {
        let lines = &self.pattern.pieces[pi].internals;
        if !lines[li].is_open_end(i) {
            return;
        }
        let at = lines[li].points[i].pos;
        let target = lines.iter().enumerate().find_map(|(lj, l)| {
            (0..l.points.len())
                .find(|&j| (lj, j) != (li, i) && l.is_open_end(j) && (l.points[j].pos - at).length() < 1e-6)
                .map(|j| (lj, j))
        });
        let Some(target) = target else { return };
        let closing = target.0 == li;
        if let Some(joined) = self.pattern.join_line_ends(pi, target, (li, i)) {
            self.select_line(pi, joined);
            self.status = if closing { "Line closed" } else { "Lines joined" }.into();
        }
    }

    fn delete_selection(&mut self) {
        if !self.selected_seams.is_empty() {
            self.checkpoint();
            let mut seams = std::mem::take(&mut self.selected_seams);
            seams.sort_unstable();
            seams.dedup();
            for i in seams.into_iter().rev() {
                self.pattern.seams.remove(i);
            }
        } else if !self.selected_points.is_empty() {
            self.checkpoint();
            // Internal line points first: removing them never shifts piece indices.
            let mut on_lines: Vec<PointRef> = self.selected_points.iter().filter(|r| r.line.is_some()).copied().collect();
            on_lines.sort_by_key(|r| std::cmp::Reverse((r.piece, r.line, r.point)));
            for r in on_lines {
                self.remove_line_point(r);
            }
            self.selected_points.retain(|r| r.line.is_none());
            // Mirror images on linked symmetric pieces go too.
            let points: Vec<(usize, usize)> = self.selected_points.drain(..).map(|r| (r.piece, r.point)).collect();
            let removed = self.pattern.remove_points(&points);
            // Removing a piece shifts the indices after it.
            if self.drawing.is_some_and(|d| removed.iter().any(|&p| p <= d.piece)) {
                self.drawing = None;
            }
            self.selected_segments.clear();
        } else if let Some((pi, h)) = self.selected_hole.take() {
            self.checkpoint();
            self.pattern.pieces[pi].drill_holes.remove(h);
        } else if let Some((pi, li)) = self.selected_line.take() {
            self.checkpoint();
            self.pattern.remove_internal_line(pi, li);
            self.drawing = None;
        } else if let Some(i) = self.selected_piece.take() {
            self.checkpoint();
            self.pattern.remove_piece(i);
            self.drawing = None;
            self.clear_selection();
        }
        self.validate_selection();
    }

    /// Remove point `r` of an internal line, and the line once it has fewer
    /// than 2 points; a closed line opens below 3.
    fn remove_line_point(&mut self, r: PointRef) {
        let Some(li) = r.line else { return };
        if self.pattern.remove_line_point(r.piece, li, r.point) {
            self.drawing = None;
        }
    }

    /// Toggle the selected points between turn and curve (all follow the first).
    fn toggle_curve(&mut self) {
        let Some(first) = self.selected_points.first() else { return };
        let kind = match first.get(&self.pattern).kind {
            PointKind::Turn => PointKind::Curve,
            PointKind::Curve => PointKind::Turn,
        };
        self.set_point_kind(kind);
    }

    fn set_point_kind(&mut self, kind: PointKind) {
        self.checkpoint();
        for r in &self.selected_points {
            r.path().get_mut(&mut self.pattern).set_point_kind(r.point, kind);
        }
    }

    fn clear_selected_handles(&mut self) {
        self.checkpoint();
        for r in &self.selected_points {
            r.path().get_mut(&mut self.pattern).clear_handles(r.point);
        }
    }

    /// Remove the curvature of the selected segments.
    fn straighten_selected(&mut self) {
        if self.selected_segments.is_empty() {
            self.status = "Select the segment(s) to remove curvature from".into();
            return;
        }
        self.checkpoint();
        for &(pi, seg) in &self.selected_segments {
            self.pattern.pieces[pi].straighten_segment(seg);
        }
    }

    /// Points whose handles are shown and draggable: selected points and the
    /// end points of selected segments.
    fn handle_points(&self) -> Vec<PointRef> {
        let mut out = self.selected_points.clone();
        for &(pi, seg) in &self.selected_segments {
            let (a, b) = self.pattern.pieces[pi].segment_ends(seg);
            for point in [a, b] {
                let r = PointRef::outline(pi, point);
                if !out.contains(&r) {
                    out.push(r);
                }
            }
        }
        // Mirror images on linked symmetric pieces show their handles too.
        for r in out.clone().into_iter().filter(|r| r.line.is_none()) {
            for (piece, point) in self.pattern.mirror_images(r.piece, r.point) {
                let m = PointRef::outline(piece, point);
                if !out.contains(&m) {
                    out.push(m);
                }
            }
        }
        out
    }

    /// Visible handle under `screen`, if any.
    fn pick_handle(&self, proj: Projection, screen: Pos2) -> Option<(PointRef, HandleSide)> {
        self.handle_points().into_iter().find_map(|r| {
            let path = r.path().get(&self.pattern);
            let pos = path.points()[r.point].pos;
            let (hin, hout) = path.visible_handles(r.point);
            [(hout, HandleSide::Out), (hin, HandleSide::In)].into_iter().find_map(|(h, side)| {
                let h = h?;
                (proj.to_screen(pos + h).distance(screen) <= PICK_PX).then_some((r, side))
            })
        })
    }

    /// The point an edit in progress centers on. Where both sides of a
    /// symmetry link changed, its side wins.
    fn mirror_focus(&self) -> Option<(usize, usize)> {
        let r = match &self.dragging {
            Some(Drag::Points { grabbed, .. }) => Some(*grabbed),
            Some(Drag::Handle { point, .. }) => Some(*point),
            _ => self.selected_points.first().copied(),
        }?;
        r.line.is_none().then_some((r.piece, r.point))
    }

    /// Repeat the edits made since `before` on linked symmetric pieces and
    /// halves. Edits are made to one side only and mirrored here, once per
    /// frame before painting, so the other side follows live while dragging.
    /// Internal lines ending on an outline then follow it. Returns whether
    /// anything changed.
    fn mirror_edits(&mut self, before: &Pattern) -> bool {
        let focus = self.mirror_focus();
        self.pattern.mirror_changes(before, focus) | self.pattern.follow_anchors(before)
    }

    // ------------------------------------------------------------- selection

    fn clear_selection(&mut self) {
        self.selected_piece = None;
        self.selected_line = None;
        self.selected_hole = None;
        self.selected_points.clear();
        self.selected_segments.clear();
        self.selected_seams.clear();
        self.length_input.clear();
    }

    /// Select a seam; with `additive` (Shift) toggle it in the seam
    /// selection instead.
    fn select_seam(&mut self, i: usize, additive: bool) {
        let seams = std::mem::take(&mut self.selected_seams);
        self.clear_selection();
        if additive {
            self.selected_seams = seams;
        }
        toggle_in(&mut self.selected_seams, i, additive);
    }

    /// Select a point; with `additive` (Shift) toggle it in the selection instead.
    fn select_point(&mut self, r: PointRef, additive: bool) {
        if !additive {
            self.clear_selection();
        }
        self.length_input.clear();
        self.selected_seams.clear();
        toggle_in(&mut self.selected_points, r, additive);
        self.selected_piece = Some(r.piece);
    }

    /// Select a segment; with `additive` (Shift) toggle it in the selection instead.
    fn select_segment(&mut self, pi: usize, seg: usize, additive: bool) {
        if !additive {
            self.clear_selection();
        }
        self.length_input.clear();
        self.selected_seams.clear();
        toggle_in(&mut self.selected_segments, (pi, seg), additive);
        self.selected_piece = Some(pi);
    }

    /// Select drill hole `(piece, hole)`.
    fn select_hole(&mut self, hole: (usize, usize)) {
        self.clear_selection();
        self.selected_hole = Some(hole);
        self.selected_piece = Some(hole.0);
    }

    /// Select internal line `li` of piece `pi`.
    fn select_line(&mut self, pi: usize, li: usize) {
        self.clear_selection();
        self.selected_line = Some((pi, li));
        self.selected_piece = Some(pi);
    }

    /// Select the points inside screen rectangle `area` (added to the
    /// selection when `additive`).
    fn select_in_rect(&mut self, proj: Projection, area: Rect, additive: bool) {
        if !additive {
            self.clear_selection();
        }
        self.length_input.clear();
        self.selected_seams.clear();
        for (r, p) in all_points(&self.pattern) {
            if area.contains(proj.to_screen(p.pos)) && !self.selected_points.contains(&r) {
                self.selected_points.push(r);
            }
        }
        if let Some(r) = self.selected_points.last() {
            self.selected_piece = Some(r.piece);
        }
    }

    fn single_point(&self) -> Option<PointRef> {
        match self.selected_points[..] {
            [r] => Some(r),
            _ => None,
        }
    }

    /// The one selected segment, if exactly one segment and no points are selected.
    fn single_segment(&self) -> Option<(usize, usize)> {
        match self.selected_segments[..] {
            [s] if self.selected_points.is_empty() => Some(s),
            _ => None,
        }
    }

    /// Whether typed digits currently feed `length_input`.
    fn length_input_active(&self) -> bool {
        match self.tool {
            Tool::Draw | Tool::Line => self.drawing.is_some(),
            Tool::Dart => self.dart.is_some(),
            Tool::Select => self.single_segment().is_some(),
            _ => false,
        }
    }

    fn set_segment_length(&mut self, pi: usize, seg: usize, len: f64) {
        self.checkpoint();
        if !self.pattern.pieces[pi].set_segment_length(seg, len, self.settings.length_moves_start) {
            self.undo.pop();
            self.status = "Can't set the length of a zero-length segment".into();
        }
    }

    /// Apply the typed length: place the next point while drawing, or resize
    /// the selected segment.
    fn apply_length_input(&mut self) {
        let Some(len) = self.settings.units.parse(&self.length_input) else {
            self.status = format!("Not a length: {}", self.length_input);
            self.length_input.clear();
            return;
        };
        self.length_input.clear();
        if len <= 0.0 {
            return;
        }
        if self.tool == Tool::Dart {
            self.settings.dart_width = len;
            self.status = format!("Darts are now {} wide", self.settings.lengths().format(len));
            return;
        }
        if self.tool == Tool::Select {
            if let Some((pi, seg)) = self.single_segment() {
                self.set_segment_length(pi, seg, len);
            }
            return;
        }
        let Some(d) = self.drawing else { return };
        let pts = d.get(&self.pattern).points();
        let Some(last) = pts.last().map(|p| p.pos) else { return };
        // Head toward the cursor; fall back to continuing the previous segment, then +X.
        let toward = self.cursor_world.map(|c| c - last).filter(|d| d.length() > 1e-9);
        let previous = (pts.len() >= 2).then(|| last - pts[pts.len() - 2].pos);
        let dir = toward.or(previous).filter(|d| d.length() > 1e-9).unwrap_or(Vec2::new(1.0, 0.0));
        let pos = last + dir * (len / dir.length());
        self.checkpoint();
        let pts = d.get_mut(&mut self.pattern).points_mut();
        pts.push(Point::turn(pos));
        self.selected_points = vec![PointRef { piece: d.piece, line: d.line, point: pts.len() - 1 }];
    }

    // ------------------------------------------------------ piece transforms

    // Whole-piece moves go through the pattern so symmetry links move along.

    fn rotate_selected(&mut self, degrees: f64) {
        let Some(pi) = self.selected_piece else { return };
        self.checkpoint();
        let iso = self.pattern.pieces[pi].rotation(degrees);
        self.pattern.transform_piece(pi, &iso);
    }

    fn flip_selected(&mut self, horizontal: bool) {
        let Some(pi) = self.selected_piece else { return };
        self.checkpoint();
        let iso = self.pattern.pieces[pi].flipping(horizontal);
        self.pattern.transform_piece(pi, &iso);
    }

    /// Copy the selected piece; `mirrored` flips the copy and links the two
    /// so edits to either are mirrored onto the other.
    fn duplicate_selected(&mut self, mirrored: bool) {
        let Some(pi) = self.selected_piece else { return };
        self.checkpoint();
        let copy = if mirrored { self.pattern.duplicate_mirrored(pi) } else { self.pattern.duplicate_piece(pi) };
        self.clear_selection();
        self.selected_piece = Some(copy);
        if mirrored {
            self.status = "Mirrored copy linked: edits to either piece are mirrored onto the other".into();
        }
    }

    fn unlink_selected(&mut self) {
        let Some(pi) = self.selected_piece.filter(|&pi| self.pattern.is_linked(pi)) else { return };
        self.checkpoint();
        self.pattern.unlink(pi);
        self.status = "Symmetry unlinked: the sides are now edited independently".into();
    }

    /// Piece and segments of the current segment selection, if all on one piece.
    fn fold_selection(&self) -> Option<(usize, Vec<usize>)> {
        let (pi, _) = *self.selected_segments.first()?;
        self.selected_segments
            .iter()
            .all(|&(p, _)| p == pi)
            .then(|| (pi, self.selected_segments.iter().map(|&(_, s)| s).collect()))
    }

    /// Unfold along the selected edges; `symmetric` keeps the halves linked.
    fn unfold_selected(&mut self, symmetric: bool) {
        let Some((pi, segs)) = self.fold_selection() else {
            self.status = "Select the straight edge(s) of one closed piece to unfold along \
                           (Shift+click for several)"
                .into();
            return;
        };
        self.checkpoint();
        let result =
            if symmetric { self.pattern.unfold_symmetric(pi, &segs) } else { self.pattern.unfold(pi, &segs) };
        match result {
            Ok(()) => {
                self.clear_selection();
                self.selected_piece = Some(pi);
                self.status = if symmetric {
                    "Piece unfolded symmetric: edits to one half are mirrored onto the other".into()
                } else {
                    "Piece unfolded".into()
                };
            }
            Err(e) => {
                self.undo.pop();
                self.status = e.into();
            }
        }
    }

    /// Cheap pre-check for enabling the Unfold command; `unfold` does the
    /// full validation (connected, collinear) and reports why it fails.
    fn can_unfold(&self) -> bool {
        self.fold_selection().is_some_and(|(pi, segs)| {
            let p = &self.pattern.pieces[pi];
            p.closed && segs.iter().all(|&s| !p.segment_is_curved(s))
        })
    }

    /// Frame the whole pattern in viewport `vi`, laid out in `rect`.
    fn fit_view(&mut self, vi: usize, rect: Rect) {
        let Some((min, max)) = self.pattern.pieces.iter().filter_map(|p| p.outer_bounds()).reduce(
            |(lo, hi), (a, b)| {
                (Vec2::new(lo.x.min(a.x), lo.y.min(a.y)), Vec2::new(hi.x.max(b.x), hi.y.max(b.y)))
            },
        ) else {
            if let Some(view) = self.viewports[vi].camera_mut() {
                *view = View::default();
            }
            return;
        };
        if let Some(view) = self.viewports[vi].camera_mut() {
            view.fit(rect, min, max);
        }
    }

    fn fit_active(&mut self) {
        self.viewports[self.active_viewport].fit_requested = true;
    }

    fn fit_all(&mut self) {
        for v in &mut self.viewports {
            v.fit_requested = true;
        }
    }

    /// Open a second window onto the pattern beside the active one, starting
    /// from the same camera.
    fn split_view(&mut self) {
        let active = &mut self.viewports[self.active_viewport];
        active.share /= 2.0;
        let copy = active.clone();
        self.viewports.insert(self.active_viewport + 1, copy);
        self.active_viewport += 1;
    }

    /// Close the active viewport, keeping at least one.
    fn close_view(&mut self) {
        if self.viewports.len() <= 1 {
            return;
        }
        let vi = self.active_viewport;
        // A neighbor takes over its width.
        let share = self.viewports.remove(vi).share;
        self.viewports[vi.saturating_sub(1)].share += share;
        if let Some(Drag::Marquee { viewport, .. }) = &mut self.dragging {
            if *viewport == vi {
                self.dragging = None;
            } else if *viewport > vi {
                *viewport -= 1;
            }
        }
        self.active_viewport = vi.min(self.viewports.len() - 1);
    }

    // --------------------------------------------------------------- picking

    fn pick_point(&self, proj: Projection, screen: Pos2) -> Option<PointRef> {
        let mut best: Option<(PointRef, f32)> = None;
        for (r, p) in all_points(&self.pattern) {
            let d = proj.to_screen(p.pos).distance(screen);
            if d <= PICK_PX && best.is_none_or(|b| d < b.1) {
                best = Some((r, d));
            }
        }
        best.map(|b| b.0)
    }

    /// Drill hole under `screen`: `(piece, hole)`.
    fn pick_hole(&self, proj: Projection, screen: Pos2) -> Option<(usize, usize)> {
        (self.pattern.pieces.iter().enumerate())
            .flat_map(|(pi, p)| p.drill_holes.iter().enumerate().map(move |(h, &at)| ((pi, h), at)))
            .map(|(r, at)| (r, proj.to_screen(at).distance(screen)))
            .filter(|&(_, d)| d <= PICK_PX)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(r, _)| r)
    }

    /// Closest internal line within pick range: `(piece, line, segment, t)`.
    fn pick_internal(&self, proj: Projection, screen: Pos2) -> Option<(usize, usize, usize, f64)> {
        let world = proj.to_world(screen);
        let max = f64::from(PICK_PX) / proj.zoom();
        (self.pattern.pieces.iter().enumerate())
            .flat_map(|(pi, p)| p.internals.iter().enumerate().map(move |(li, line)| (pi, li, line)))
            .filter_map(|(pi, li, line)| line.closest_on_outline(world).map(|c| (pi, li, c)))
            .filter(|(.., c)| c.3 <= max)
            .min_by(|a, b| a.2.3.total_cmp(&b.2.3))
            .map(|(pi, li, (seg, t, ..))| (pi, li, seg, t))
    }

    /// Closest outline location within pick range: `(piece, segment, t, pos)`.
    fn pick_outline(&self, proj: Projection, screen: Pos2) -> Option<(usize, usize, f64, Vec2)> {
        let world = proj.to_world(screen);
        let max = f64::from(PICK_PX) / proj.zoom();
        self.pattern
            .pieces
            .iter()
            .enumerate()
            .filter_map(|(pi, p)| p.closest_on_outline(world).map(|c| (pi, c)))
            .filter(|(_, c)| c.3 <= max)
            .min_by(|a, b| a.1.3.total_cmp(&b.1.3))
            .map(|(pi, (seg, t, pos, _))| (pi, seg, t, pos))
    }

    /// Outline or internal line location for sewing: snaps to nearby
    /// points, else the closest outline or line position within pick range.
    fn pick_sew_pos(&self, proj: Projection, screen: Pos2) -> Option<SewPos> {
        let pieces = &self.pattern.pieces;
        if let Some(r) = self.pick_point(proj, screen) {
            let path = r.path().get(&self.pattern);
            if path.segment_count() > 0 {
                let line = r.line.map(|li| pieces[r.piece].internals[li].id);
                return Some(SewPos { piece: r.piece, line, at: path.point_pos(r.point) });
            }
        }
        self.pick_path(proj, screen)
    }

    /// The closest outline or internal line position within pick range.
    fn pick_path(&self, proj: Projection, screen: Pos2) -> Option<SewPos> {
        let pieces = &self.pattern.pieces;
        let outline = self.pick_outline(proj, screen).map(|(pi, seg, t, _)| SewPos { piece: pi, line: None, at: OutlinePos::new(seg, t) });
        let line = self.pick_internal(proj, screen).map(|(pi, li, seg, t)| SewPos {
            piece: pi,
            line: Some(pieces[pi].internals[li].id),
            at: OutlinePos::new(seg, t),
        });
        let distance = |p: &SewPos| proj.to_screen(p.pos(pieces)).distance(screen);
        [outline, line].into_iter().flatten().min_by(|a, b| distance(a).total_cmp(&distance(b)))
    }

    /// Topmost piece whose outline is near `screen` or whose fill contains it.
    fn pick_piece(&self, proj: Projection, screen: Pos2) -> Option<usize> {
        if let Some((pi, ..)) = self.pick_outline(proj, screen) {
            return Some(pi);
        }
        let world = proj.to_world(screen);
        self.pattern.pieces.iter().rposition(|p| p.contains(world))
    }

    /// Round a displacement to the grid step when grid snapping is on.
    fn snap_offset(&self, d: Vec2) -> Vec2 {
        if self.settings.snap_grid && self.settings.snap_step > 0.0 {
            let s = self.settings.snap_step;
            Vec2::new((d.x / s).round() * s, (d.y / s).round() * s)
        } else {
            d
        }
    }

    /// Move the selected points by `d`, or the whole selected piece if no
    /// points are selected (one undo step per call).
    fn nudge_selected(&mut self, d: Vec2) {
        if !self.selected_points.is_empty() {
            self.checkpoint();
            for r in &self.selected_points {
                let p = r.get_mut(&mut self.pattern);
                p.pos = p.pos + d;
            }
            return;
        }
        if let Some((pi, h)) = self.selected_hole {
            self.checkpoint();
            let at = &mut self.pattern.pieces[pi].drill_holes[h];
            *at = *at + d;
            return;
        }
        let Some(pi) = self.selected_piece else { return };
        self.checkpoint();
        self.pattern.transform_piece(pi, &Isometry::translation(d));
    }

    /// Snap a world position to existing points (excluding `skip`) or the grid.
    fn snap(&self, proj: Projection, screen: Pos2, skip: Option<PointRef>) -> Vec2 {
        if self.settings.snap_points
            && let Some(r) = self.pick_point(proj, screen)
            && Some(r) != skip
        {
            return r.get(&self.pattern).pos;
        }
        let w = proj.to_world(screen);
        if self.settings.snap_grid && self.settings.snap_step > 0.0 {
            let s = self.settings.snap_step;
            Vec2::new((w.x / s).round() * s, (w.y / s).round() * s)
        } else {
            w
        }
    }

    /// Like [`Self::snap`], but with point snapping on a position near an
    /// outline also snaps onto it, so internal lines can end on the edge.
    /// `skip` is a point being dragged, which shouldn't snap to itself.
    fn snap_line(&self, proj: Projection, screen: Pos2, skip: Option<PointRef>) -> Vec2 {
        if self.settings.snap_points
            && self.pick_point(proj, screen).is_none_or(|r| Some(r) == skip)
            && let Some((.., pos)) = self.pick_outline(proj, screen)
        {
            return pos;
        }
        self.snap(proj, screen, skip)
    }

    // -------------------------------------------------------------- viewport

    /// The canvas area: lays the viewports out side by side, lets each
    /// handle input, then paints them all. `frame_start` is the pattern at
    /// the start of the frame, for mirroring this frame's edits before painting.
    fn viewports(&mut self, ui: &mut egui::Ui, frame_start: &Pattern) {
        let area = ui.available_rect_before_wrap();
        let shares: Vec<f32> = self.viewports.iter().map(|v| v.share).collect();
        let rects = viewport::layout(area, &shares);
        self.cursor_world = None;
        let mut frames = Vec::new();
        let mut drapes = Vec::new();
        for (vi, &rect) in rects.iter().enumerate() {
            let response = ui.interact(rect, ui.id().with(("viewport", vi)), Sense::click_and_drag());
            if self.viewports[vi].is_drape() {
                self.drape_input(vi, &response);
                drapes.push((vi, rect));
            } else if let Some(proj) = self.viewport_input(vi, &response) {
                frames.push((vi, proj, response.hover_pos()));
            }
        }
        self.mirror_edits(frame_start);
        let painter = ui.painter_at(area);
        painter.rect_filled(area, 0.0, theme::CUT_LINE);
        for (vi, proj, hover) in frames {
            self.paint(vi, &painter, proj, hover);
        }
        for (vi, rect) in drapes {
            self.paint_drape(ui, &painter, vi, rect);
        }
        self.dividers(ui, &painter, area, &rects);
        self.tool_dock(ui.ctx(), area);
    }

    /// Draggable dividers between the viewports laid out in `rects`:
    /// dragging one trades width between its neighbors, double-clicking
    /// evens them out.
    fn dividers(&mut self, ui: &egui::Ui, painter: &egui::Painter, area: Rect, rects: &[Rect]) {
        let width = area.width() - viewport::GAP * (rects.len().saturating_sub(1)) as f32;
        let mut shares: Vec<f32> = self.viewports.iter().map(|v| v.share).collect();
        for (i, rect) in rects.iter().enumerate().take(rects.len().saturating_sub(1)) {
            let handle = viewport::divider(*rect);
            let response = ui
                .interact(handle, ui.id().with(("divider", i)), Sense::click_and_drag())
                .on_hover_cursor(egui::CursorIcon::ResizeHorizontal);
            if response.dragged() {
                viewport::resize(&mut shares, i, response.drag_delta().x, width);
            }
            if response.double_clicked() {
                viewport::even_out(&mut shares, i);
            }
            if response.hovered() || response.dragged() {
                let x = handle.center().x;
                painter.vline(x, handle.y_range(), Stroke::new(3.0, theme::MUTED));
            }
        }
        for (v, share) in self.viewports.iter_mut().zip(shares) {
            v.share = share;
        }
    }

    /// Floating tool dock at the bottom center of the canvas `area`.
    fn tool_dock(&mut self, ctx: &egui::Context, area: Rect) {
        egui::Area::new(egui::Id::new("tool_dock"))
            .pivot(Align2::CENTER_BOTTOM)
            .fixed_pos(area.center_bottom() - egui::vec2(0.0, 16.0))
            .show(ctx, |ui| {
                egui::Frame::new()
                    .fill(theme::PAPER)
                    .stroke(Stroke::new(1.0, theme::LINE))
                    .corner_radius(12.0)
                    .inner_margin(5.0)
                    .shadow(egui::Shadow { offset: [0, 6], blur: 20, spread: 0, color: Color32::from_black_alpha(26) })
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 2.0;
                            ui.add_space(4.0);
                            self.mode_switch(ui);
                            ui.add_space(4.0);
                            ui.separator();
                            for &tool in self.mode().tools() {
                                let tip = format!("{}\n\n{}", tool.label(), tool.help());
                                if widgets::tool_button(ui, tool.icon(), tool.key(), self.tool == tool)
                                    .on_hover_text(tip)
                                    .clicked()
                                {
                                    self.set_tool(tool);
                                }
                            }
                            ui.add_space(4.0);
                            ui.separator();
                            let commands = egui::Button::new(egui::RichText::new("Commands").color(theme::MUTED))
                                .frame(false);
                            if ui.add(commands).on_hover_text("Command palette (Ctrl K)").clicked() {
                                self.palette.open();
                            }
                            widgets::key_cap(ui, "Ctrl K");
                            ui.add_space(4.0);
                        });
                    });
            });
    }

    /// Navigation and tool input for viewport `vi`. Returns its projection
    /// for painting, if it shows the flat pattern.
    fn viewport_input(&mut self, vi: usize, response: &egui::Response) -> Option<Projection> {
        let rect = response.rect;
        if response.hovered() {
            self.active_viewport = vi;
        }
        if std::mem::take(&mut self.viewports[vi].fit_requested) {
            self.fit_view(vi, rect);
        }
        let view = self.viewports[vi].camera_mut()?;

        // Navigation: scroll/pinch zooms at cursor, middle/right drag pans.
        if let Some(hover) = response.hover_pos() {
            let (scroll, pinch) = response.ctx.input(|i| (i.smooth_scroll_delta.y, i.zoom_delta()));
            let factor = f64::from(pinch) * (f64::from(scroll) * 0.002).exp();
            if factor != 1.0 {
                view.zoom_at(rect, hover, factor);
            }
        }
        if response.dragged_by(PointerButton::Middle) || response.dragged_by(PointerButton::Secondary)
        {
            let d = response.drag_delta();
            view.pan(d.x, d.y);
        }
        let proj = Projection { view: *view, rect };

        if let Some(hover) = response.hover_pos() {
            self.cursor_world = Some(proj.to_world(hover));
        }

        match self.tool {
            Tool::Select | Tool::Curve => self.select_tool(vi, response, proj),
            Tool::Draw => self.draw_tool(response, proj),
            Tool::Line => self.line_tool(response, proj),
            Tool::Dart => self.dart_tool(response, proj),
            Tool::AddPoint => self.add_point_tool(response, proj),
            Tool::SelectSeam => self.select_seam_tool(vi, response, proj),
            Tool::Sew => self.sew_tool(response, proj),
            Tool::SewMany => self.sew_many_tool(response, proj),
        }

        if response.secondary_clicked() {
            self.context_target = response
                .interact_pointer_pos()
                .and_then(|pos| self.pick_outline(proj, pos))
                .map(|(pi, seg, t, _)| (pi, seg, t));
        }
        response.context_menu(|ui| self.viewport_context_menu(ui));
        Some(proj)
    }

    /// Right-click menu: segment actions when an edge was clicked.
    fn viewport_context_menu(&mut self, ui: &mut egui::Ui) {
        if let Some((pi, seg, t)) = self.context_target
            && pi < self.pattern.pieces.len()
            && seg < self.pattern.pieces[pi].segment_count()
        {
            let curved = self.pattern.pieces[pi].segment_is_curved(seg);
            if ui.add_enabled(curved, egui::Button::new("Remove curvature")).clicked() {
                self.checkpoint();
                self.pattern.pieces[pi].straighten_segment(seg);
                self.select_segment(pi, seg, false);
                ui.close();
            }
            if ui.button("Insert point here").clicked() {
                self.checkpoint();
                let idx = self.pattern.insert_point(pi, seg, t);
                self.select_point(PointRef::outline(pi, idx), false);
                ui.close();
            }
            if ui.button("Select segment").clicked() {
                self.select_segment(pi, seg, false);
                ui.close();
            }
            let seams = self.seams_on_segment(pi, seg);
            let label = format!("Delete seams on this edge ({})", seams.len());
            if ui.add_enabled(!seams.is_empty(), egui::Button::new(label)).clicked() {
                self.clear_selection();
                self.selected_seams = seams;
                self.delete_selection();
                ui.close();
            }
            ui.separator();
        }
        if ui.button("Fit to pattern").clicked() {
            self.fit_active();
            ui.close();
        }
        if ui.button("Command palette…").clicked() {
            self.palette.open();
            ui.close();
        }
    }

    fn select_tool(&mut self, vi: usize, response: &egui::Response, proj: Projection) {
        let (shift, alt, ctrl) =
            response.ctx.input(|i| (i.modifiers.shift, i.modifiers.alt, i.modifiers.command));
        if response.drag_started_by(PointerButton::Primary)
            && let Some(pos) = response.interact_pointer_pos()
        {
            // Ctrl forces a selection rectangle even when starting over a piece.
            if ctrl {
                self.dragging = Some(Drag::Marquee { viewport: vi, start: pos, end: pos, additive: shift });
            } else if let Some((point, side)) = self.pick_handle(proj, pos) {
                self.checkpoint();
                self.dragging = Some(Drag::Handle { point, side });
            } else if let Some(hole) = self.pick_hole(proj, pos).filter(|_| self.pick_point(proj, pos).is_none()) {
                self.select_hole(hole);
                self.checkpoint();
                self.dragging = Some(Drag::Hole { hole });
            } else if let Some(r) = self.pick_point(proj, pos) {
                // Dragging an unselected point selects it (Shift adds it) first.
                if !self.selected_points.contains(&r) {
                    if shift {
                        self.selected_points.push(r);
                        self.selected_piece = Some(r.piece);
                    } else {
                        self.select_point(r, false);
                    }
                }
                self.checkpoint();
                let original = self.selected_points.iter().map(|&q| (q, q.get(&self.pattern).pos)).collect();
                self.dragging = Some(Drag::Points { grabbed: r, original });
            } else if self.tool == Tool::Curve
                && let Some((pi, seg, t, _)) = self.pick_outline(proj, pos)
            {
                self.checkpoint();
                self.select_segment(pi, seg, false);
                let start = self.pattern.pieces[pi].segment_handles(seg);
                let grab = proj.to_world(pos);
                self.dragging = Some(Drag::Bend { piece: pi, seg, t, grab, start });
            } else if self.tool == Tool::Select
                && let Some(pi) = self.pick_piece(proj, pos)
            {
                self.checkpoint();
                let start = proj.to_world(pos);
                self.dragging = Some(Drag::Piece { piece: pi, start, moved: Vec2::default() });
                if self.selected_piece != Some(pi) {
                    self.clear_selection();
                    self.selected_piece = Some(pi);
                }
            } else if self.pick_outline(proj, pos).is_none() {
                // Empty canvas (or a piece's fill in the curve tool): rectangle selection.
                self.dragging = Some(Drag::Marquee { viewport: vi, start: pos, end: pos, additive: shift });
            }
        }
        if response.dragged_by(PointerButton::Primary)
            && let Some(pos) = response.interact_pointer_pos()
        {
            if let Some(Drag::Marquee { end, .. }) = &mut self.dragging {
                *end = pos;
            }
            match &self.dragging {
                Some(Drag::Marquee { .. }) => {}
                Some(Drag::Points { grabbed, original }) => {
                    let start = original.iter().find(|(q, _)| q == grabbed).map(|(_, p)| *p);
                    if let Some(start) = start {
                        // Internal line points can also land on the outline.
                        let at = if grabbed.line.is_some() {
                            self.snap_line(proj, pos, Some(*grabbed))
                        } else {
                            self.snap(proj, pos, Some(*grabbed))
                        };
                        let d = at - start;
                        for &(q, o) in original {
                            q.get_mut(&mut self.pattern).pos = o + d;
                        }
                    }
                }
                &Some(Drag::Piece { piece, start, moved }) => {
                    let d = self.snap_offset(proj.to_world(pos) - start);
                    self.pattern.transform_piece(piece, &Isometry::translation(d - moved));
                    self.dragging = Some(Drag::Piece { piece, start, moved: d });
                }
                &Some(Drag::Handle { point, side }) => {
                    let path = point.path().get_mut(&mut self.pattern);
                    let offset = proj.to_world(pos) - path.points()[point.point].pos;
                    path.set_handle(point.point, side, offset, !alt);
                }
                &Some(Drag::Hole { hole: (pi, h) }) => {
                    let at = self.snap(proj, pos, None);
                    self.pattern.pieces[pi].drill_holes[h] = at;
                }
                &Some(Drag::Bend { piece, seg, t, grab, start }) => {
                    let delta = proj.to_world(pos) - grab;
                    self.pattern.pieces[piece].bend_segment(seg, t, start, delta);
                }
                None => {}
            }
        }
        if response.drag_stopped()
            && let Some(Drag::Marquee { start, end, additive, .. }) = self.dragging.take()
        {
            self.select_in_rect(proj, Rect::from_two_pos(start, end), additive);
        }
        if response.drag_stopped()
            && let Some(Drag::Points { grabbed, original }) = &self.dragging
            && original.len() == 1
        {
            self.join_dropped_end(*grabbed);
        }
        if response.drag_stopped() {
            self.dragging = None;
        }

        if response.double_clicked()
            && let Some(pos) = response.interact_pointer_pos()
            && self.pick_outline(proj, pos).is_none()
            && let Some((pi, li, seg, t)) = self.pick_internal(proj, pos)
        {
            // Double-clicking an internal line adds a point to it.
            self.checkpoint();
            let point = if self.tool == Tool::Curve {
                self.pattern.pieces[pi].internals[li].straighten_segment(seg);
                None
            } else {
                Some(self.pattern.insert_line_point(pi, li, seg, t))
            };
            match point {
                Some(point) => self.select_point(PointRef { piece: pi, line: Some(li), point }, false),
                None => self.select_line(pi, li),
            }
        } else if response.double_clicked()
            && let Some(pos) = response.interact_pointer_pos()
            && let Some((pi, seg, t, _)) = self.pick_outline(proj, pos)
        {
            self.checkpoint();
            if self.tool == Tool::Curve {
                // Double-clicking an edge in the curve tool removes its curvature.
                self.pattern.pieces[pi].straighten_segment(seg);
                self.select_segment(pi, seg, false);
            } else {
                let idx = self.pattern.insert_point(pi, seg, t);
                self.select_point(PointRef::outline(pi, idx), false);
            }
        } else if response.clicked_by(PointerButton::Primary)
            && let Some(pos) = response.interact_pointer_pos()
        {
            if let Some(r) = self.pick_point(proj, pos) {
                self.select_point(r, shift);
            } else if let Some(hole) = self.pick_hole(proj, pos) {
                self.select_hole(hole);
            } else if let Some((pi, seg, ..)) = self.pick_outline(proj, pos) {
                self.select_segment(pi, seg, shift);
            } else if let Some((pi, li, ..)) = self.pick_internal(proj, pos) {
                self.select_line(pi, li);
            } else if let Some(pi) = self.pick_piece(proj, pos) {
                if !shift {
                    self.clear_selection();
                }
                self.selected_piece = Some(pi);
            } else if !shift {
                self.clear_selection();
            }
        }
    }

    fn draw_tool(&mut self, response: &egui::Response, proj: Projection) {
        if !response.clicked_by(PointerButton::Primary) {
            return;
        }
        let Some(pos) = response.interact_pointer_pos() else { return };
        let hit = self.pick_point(proj, pos);

        if let Some(idx) = self.drawing.map(|d| d.piece) {
            let piece = &self.pattern.pieces[idx];
            let last = piece.points.len() - 1;
            // Clicking the first point of the piece being drawn closes it.
            let first = proj.to_screen(piece.points[0].pos);
            if piece.points.len() >= 3 && first.distance(pos) <= PICK_PX {
                self.checkpoint();
                self.finish_drawing(true);
                self.status = "Piece closed".into();
                return;
            }
            match hit {
                // A second click on the point just placed does nothing.
                Some(r) if r == (PointRef::outline(idx, last)) => return,
                // Clicking the end of another open line joins the two.
                Some(r) if r.piece != idx && r.line.is_none() && self.pattern.pieces[r.piece].is_open_end(r.point) => {
                    self.checkpoint();
                    self.drawing = None;
                    // The existing line keeps its name.
                    if let Some(joined) = self.pattern.join_ends((r.piece, r.point), (idx, last)) {
                        self.clear_selection();
                        self.selected_piece = Some(joined);
                        self.status = "Lines joined".into();
                    }
                    return;
                }
                _ => {}
            }
        } else if let Some(r) = hit
            && r.line.is_none()
            && self.pattern.pieces[r.piece].is_open_end(r.point)
        {
            // Clicking the end of an open line continues drawing from it.
            self.checkpoint();
            // Drawing adds points the mirror image can't follow.
            self.pattern.unlink(r.piece);
            if r.point == 0 {
                self.pattern.reverse_open(r.piece);
            }
            self.drawing = Some(PathRef::outline(r.piece));
            let last = self.pattern.pieces[r.piece].points.len() - 1;
            self.select_point(PointRef::outline(r.piece, last), false);
            self.status = format!("Continuing {}", self.pattern.pieces[r.piece].name);
            return;
        }

        let w = self.snap(proj, pos, None);
        self.checkpoint();
        let idx = self
            .drawing
            .get_or_insert_with(|| {
                let n = self.pattern.pieces.len() + 1;
                self.pattern.pieces.push(Piece::new(format!("Piece {n}")));
                PathRef::outline(self.pattern.pieces.len() - 1)
            })
            .piece;
        let piece = &mut self.pattern.pieces[idx];
        piece.points.push(Point::turn(w));
        let r = PointRef::outline(idx, piece.points.len() - 1);
        self.select_point(r, false);
    }

    fn line_tool(&mut self, response: &egui::Response, proj: Projection) {
        // Double-clicking turns the line just started into a drill hole.
        if response.double_clicked()
            && let Some(d) = self.drawing
            && let [p] = d.get(&self.pattern).points()
        {
            let at = p.pos;
            self.drawing = None;
            let piece = &mut self.pattern.pieces[d.piece];
            piece.internals.remove(d.line.expect("the line tool draws internal lines"));
            piece.drill_holes.push(at);
            let hole = piece.drill_holes.len() - 1;
            self.select_hole((d.piece, hole));
            self.status = "Drill hole added".into();
            return;
        }
        if !response.clicked_by(PointerButton::Primary) {
            return;
        }
        let Some(pos) = response.interact_pointer_pos() else { return };
        let w = self.snap_line(proj, pos, None);
        // The end of another open line under the click.
        let open_end = self.pick_point(proj, pos).filter(|r| {
            r.line.is_some_and(|li| self.pattern.pieces[r.piece].internals[li].is_open_end(r.point))
        });

        if let Some(d) = self.drawing {
            let pts = d.get(&self.pattern).points();
            // Clicking the first point of the line being drawn closes it.
            if pts.len() >= 3 && proj.to_screen(pts[0].pos).distance(pos) <= PICK_PX {
                self.checkpoint();
                self.finish_drawing(true);
                self.status = "Line closed".into();
                return;
            }
            // Clicking the end of another line on the piece joins the two;
            // the existing line keeps its kind.
            let drawn = d.line.expect("the line tool draws internal lines");
            if let Some(r) = open_end
                && r.piece == d.piece
                && let Some(li) = r.line.filter(|&li| li != drawn)
            {
                let last = pts.len() - 1;
                self.checkpoint();
                self.drawing = None;
                if let Some(joined) = self.pattern.join_line_ends(d.piece, (li, r.point), (drawn, last)) {
                    self.select_line(d.piece, joined);
                    self.status = "Lines joined".into();
                }
                return;
            }
            if pts.last().is_some_and(|p| (p.pos - w).length() < 1e-9) {
                return;
            }
            self.checkpoint();
            let pts = d.get_mut(&mut self.pattern).points_mut();
            pts.push(Point::turn(w));
            let r = PointRef { piece: d.piece, line: d.line, point: pts.len() - 1 };
            self.select_point(r, false);
            return;
        }

        // Clicking the end of an open line continues drawing from it.
        if let Some(r) = open_end {
            let li = r.line.expect("filtered to line ends");
            self.checkpoint();
            if r.point == 0 {
                self.pattern.reverse_line(r.piece, li);
            }
            self.drawing = Some(PathRef { piece: r.piece, line: Some(li) });
            let last = self.pattern.pieces[r.piece].internals[li].points.len() - 1;
            self.select_point(PointRef { piece: r.piece, line: Some(li), point: last }, false);
            self.status = "Continuing the line".into();
            return;
        }

        // Start a line inside the piece under the click.
        let Some(pi) = self.pick_point(proj, pos).map(|r| r.piece).or_else(|| self.pick_piece(proj, pos)) else {
            self.status = "Click on a piece to start an internal line".into();
            return;
        };
        self.checkpoint();
        let lines = &mut self.pattern.pieces[pi].internals;
        lines.push(InternalLine::new(vec![Point::turn(w)]));
        let d = PathRef { piece: pi, line: Some(lines.len() - 1) };
        self.drawing = Some(d);
        self.select_point(PointRef { piece: pi, line: d.line, point: 0 }, false);
    }

    fn add_point_tool(&mut self, response: &egui::Response, proj: Projection) {
        if response.clicked_by(PointerButton::Primary)
            && let Some(pos) = response.interact_pointer_pos()
            && let Some((pi, seg, t, _)) = self.pick_outline(proj, pos)
        {
            self.checkpoint();
            let idx = self.pattern.insert_point(pi, seg, t);
            self.select_point(PointRef::outline(pi, idx), false);
        }
    }

    fn sew_tool(&mut self, response: &egui::Response, proj: Projection) {
        if !response.clicked_by(PointerButton::Primary) {
            return;
        }
        let Some(pos) = response.interact_pointer_pos() else { return };
        let no_snap = response.ctx.input(|i| i.modifiers.alt);
        match self.sew {
            SewState::Idle | SewState::First(_) => {
                let Some(at) = self.pick_sew_pos(proj, pos) else { return };
                self.sew = match self.sew {
                    SewState::First(a) => SewState::SecondStart(a, at),
                    _ => SewState::FirstStart(at),
                };
            }
            SewState::FirstStart(start) | SewState::SecondStart(_, start) => {
                let Some((span, _)) = self.pending_span(proj, pos, no_snap) else {
                    if self.pick_sew_pos(proj, pos).is_some_and(|p| !p.same_path(&start)) {
                        self.status = "The end point must be on the same outline or internal line as the start".into();
                    }
                    return;
                };
                if let SewState::SecondStart(a, ..) = self.sew {
                    self.checkpoint();
                    self.pattern.seams.push(Seam { a, b: span });
                    self.selected_seams = vec![self.pattern.seams.len() - 1];
                    let [la, lb] = [a, span].map(|s| s.length(&self.pattern.pieces));
                    let u = self.settings.lengths();
                    self.status =
                        format!("Seam created: {} ↔ {} (Δ {})", u.format(la), u.format(lb), u.format(la - lb));
                    self.sew = SewState::Idle;
                } else {
                    self.sew = SewState::First(span);
                }
            }
        }
    }

    /// Ends on `start`'s outline or line where an edge from `start` would
    /// be exactly as long as `a`, one per walking direction.
    fn matching_ends(&self, a: &EdgeSpan, start: SewPos) -> Vec<EdgeSpan> {
        let len = a.length(&self.pattern.pieces);
        let Some(p) = start.path(&self.pattern.pieces) else { return Vec::new() };
        [true, false]
            .into_iter()
            .filter_map(|forward| p.pos_at_distance(start.at, len, forward).map(|end| start.to(end, forward)))
            .collect()
    }

    /// The edge span that clicking at `screen` would complete while sewing,
    /// and whether it snapped to the matching length.
    fn pending_span(&self, proj: Projection, screen: Pos2, no_snap: bool) -> Option<(EdgeSpan, bool)> {
        let (start, first) = match self.sew {
            SewState::FirstStart(s) => (s, None),
            SewState::SecondStart(a, s) => (s, Some(a)),
            _ => return None,
        };
        let pieces = &self.pattern.pieces;
        if let Some(a) = first
            && self.settings.snap_match
            && !no_snap
            && let Some((span, _)) = self
                .matching_ends(&a, start)
                .into_iter()
                .map(|sp| (sp, proj.to_screen(sp.eval(pieces, sp.end)).distance(screen)))
                .filter(|(_, d)| *d <= MATCH_SNAP_PX)
                .min_by(|x, y| x.1.total_cmp(&y.1))
        {
            return Some((span, true));
        }
        // Both ends on one path: the end's, or the start's (a line's end
        // can be on the outline too).
        let end = self.pick_sew_pos(proj, screen)?;
        let (start, end) = if end.same_path(&start) {
            (start, end)
        } else if let Some(s) = start.onto(pieces, &end) {
            (s, end)
        } else {
            (start, end.onto(pieces, &start)?)
        };
        if (end.pos(pieces) - start.pos(pieces)).length() < 1e-6 {
            return None;
        }
        Some((EdgeSpan::shortest(pieces, start.piece, start.line, start.at, end.at), false))
    }

    // -------------------------------------------------------------- painting

    fn paint(&self, vi: usize, painter: &egui::Painter, proj: Projection, hover: Option<Pos2>) {
        let rect = proj.rect;
        let painter = painter.with_clip_rect(rect);
        painter.rect_filled(rect, 0.0, theme::PAPER);
        self.paint_grid(&painter, proj);

        let to_screen = |p: Vec2| proj.to_screen(p);

        // Sewing mode dims the pieces and hides their points, leaving the
        // seams to stand out; pattern mode fades the seams instead.
        let sewing = self.mode() == Mode::Sewing;
        for (pi, piece) in self.pattern.pieces.iter().enumerate() {
            let selected = self.selected_piece == Some(pi) && !sewing;
            let color = if sewing { theme::MUTED } else { theme::INK };
            if self.settings.show_allowance {
                let mut cut = piece.cut_line();
                cut.pop(); // closing vertex
                if cut.len() >= 3 {
                    let fill = theme::ALLOWANCE;
                    let mut mesh = egui::Mesh::default();
                    for &p in &cut {
                        mesh.colored_vertex(to_screen(p), fill);
                    }
                    for [a, b, c] in triangulate(&cut) {
                        mesh.add_triangle(a as u32, b as u32, c as u32);
                    }
                    painter.add(mesh);
                    let line: Vec<Pos2> = cut.into_iter().map(to_screen).collect();
                    painter.add(egui::Shape::closed_line(line, Stroke::new(1.0, theme::CUT_LINE)));
                }
            }
            let (poly, tris) = piece.fill_triangles();
            if !tris.is_empty() {
                let fill = if selected { theme::SELECTED_FILL } else { theme::PAPER };
                let mut mesh = egui::Mesh::default();
                for p in poly {
                    mesh.colored_vertex(to_screen(p), fill);
                }
                for [a, b, c] in tris {
                    mesh.add_triangle(a as u32, b as u32, c as u32);
                }
                painter.add(mesh);
            }

            let line: Vec<Pos2> = piece.flatten().into_iter().map(to_screen).collect();
            if line.len() >= 2 {
                painter.line(line, Stroke::new(if selected { 2.0 } else { 1.5 }, color));
            }

            for (li, line) in piece.internals.iter().enumerate() {
                let pts: Vec<Pos2> = line.flatten().into_iter().map(to_screen).collect();
                let color = if self.selected_line == Some((pi, li)) { theme::ACCENT } else { color };
                paint_internal_line(&painter, &pts, line.kind, color);
            }
            for (h, &at) in piece.drill_holes.iter().enumerate() {
                let color = if self.selected_hole == Some((pi, h)) { theme::ACCENT } else { color };
                paint_drill_hole(&painter, to_screen(at), color);
            }

            // Diamonds are corners, circles are smooth points. Points on the
            // selected piece are drawn in the selection blue, filled when
            // selected; internal lines' points are smaller.
            let (stroke, size) = if selected { (theme::ACCENT, 4.5) } else { (theme::MUTED, 3.5) };
            let points = (piece.points.iter().enumerate().map(|(i, p)| (PointRef::outline(pi, i), p)))
                .chain(piece.internals.iter().enumerate().flat_map(|(li, line)| {
                    let at = move |(i, p)| (PointRef { piece: pi, line: Some(li), point: i }, p);
                    line.points.iter().enumerate().map(at)
                }));
            for (r, p) in points.filter(|_| !sewing) {
                let fill = if self.selected_points.contains(&r) { theme::ACCENT } else { theme::PAPER };
                let size = if r.line.is_some() { size * 0.75 } else { size };
                paint_point(&painter, to_screen(p.pos), p.kind, size, fill, Stroke::new(1.5, stroke));
            }

            // Name in the middle of the piece, clear of seam badges at its corners.
            if let (Some((lo, hi)), true) = (piece.bounds(), piece.closed || selected) {
                painter.text(
                    to_screen(lo.lerp(hi, 0.5)),
                    Align2::CENTER_CENTER,
                    &piece.name,
                    FontId::proportional(13.0),
                    color,
                );
            }
        }

        for &(pi, seg) in &self.selected_segments {
            let pts: Vec<Pos2> =
                self.pattern.pieces[pi].flatten_segment(seg).into_iter().map(to_screen).collect();
            painter.line(pts.clone(), Stroke::new(10.0, theme::ACCENT.gamma_multiply(0.16)));
            painter.line(pts, Stroke::new(2.5, theme::ACCENT));
        }
        if let Some(&(pi, seg)) = self.selected_segments.last() {
            let piece = &self.pattern.pieces[pi];
            let mid = to_screen(piece.eval_segment(seg, 0.5));
            let text = if self.selected_segments.len() > 1 {
                let total: f64 = self
                    .selected_segments
                    .iter()
                    .map(|&(p, s)| self.pattern.pieces[p].segment_length(s))
                    .sum();
                format!("{} segments · {}", self.selected_segments.len(), self.settings.lengths().format(total))
            } else {
                self.settings.lengths().format(piece.segment_length(seg))
            };
            paint_label(&painter, mid + egui::vec2(12.0, -14.0), &text, theme::ACCENT);
            if self.length_input_active() && !self.length_input.is_empty() {
                let note = format!("was {} · Enter to set", self.settings.lengths().format(piece.segment_length(seg)));
                self.paint_length_entry(&painter, proj, hover.unwrap_or(mid), &note);
            }
        }

        self.paint_symmetry(&painter, proj);
        self.paint_handles(&painter, proj);

        let hovered_seam = hover.filter(|_| self.tool == Tool::SelectSeam).and_then(|h| self.pick_seam(proj, h));
        for (i, seam) in self.pattern.seams.iter().enumerate() {
            let selected = self.selected_seams.contains(&i);
            let color = if sewing || selected { theme::seam(i) } else { theme::seam(i).gamma_multiply(0.45) };
            self.paint_seam(&painter, proj, seam, color, selected || hovered_seam == Some(i), Some(i + 1));
        }
        // After the seams, so their dotted connectors don't cross the labels.
        if self.settings.show_lengths {
            self.paint_segment_lengths(&painter, proj);
        }
        self.paint_spread_pivot(&painter, proj);
        self.paint_sewing_preview(&painter, proj, hover);
        self.paint_sew_many(&painter, proj, hover);
        if let Some(Drag::Marquee { viewport, start, end, .. }) = self.dragging
            && viewport == vi
        {
            let area = Rect::from_two_pos(start, end);
            painter.rect_filled(area, 0.0, theme::ACCENT.gamma_multiply(0.10));
            painter.rect_stroke(area, 0.0, Stroke::new(1.0, theme::ACCENT), egui::StrokeKind::Middle);
        }

        let Some(hover) = hover else { return };
        match self.tool {
            Tool::SelectSeam | Tool::Sew | Tool::SewMany => {}
            Tool::Dart => self.paint_dart_preview(&painter, proj, hover),
            Tool::Draw | Tool::Line => {
                let mut w =
                    if self.tool == Tool::Line { self.snap_line(proj, hover, None) } else { self.snap(proj, hover, None) };
                let typed = self.settings.units.parse(&self.length_input).filter(|l| *l > 0.0);
                let last = self.drawing.and_then(|d| d.get(&self.pattern).points().last().copied());
                if let (Some(len), Some(last)) = (typed, last) {
                    let cursor = proj.to_world(hover) - last.pos;
                    if cursor.length() > 1e-9 {
                        w = last.pos + cursor * (len / cursor.length());
                    }
                }
                let s = to_screen(w);
                if let Some(last) = last {
                    let dashed = egui::Shape::dashed_line(
                        &[to_screen(last.pos), s],
                        Stroke::new(1.0, theme::ACCENT),
                        6.0,
                        4.0,
                    );
                    painter.extend(dashed);
                    if self.length_input.is_empty() {
                        let text = self.settings.lengths().format((w - last.pos).length());
                        paint_label(&painter, s + egui::vec2(12.0, 14.0), &text, theme::INK);
                    } else {
                        self.paint_length_entry(&painter, proj, hover, "Enter to place · Esc to cancel");
                    }
                }
                painter.circle_stroke(s, 4.0, Stroke::new(1.5, theme::ACCENT));
            }
            Tool::AddPoint | Tool::Select | Tool::Curve => {
                if self.tool != Tool::AddPoint
                    && (self.pick_point(proj, hover).is_some() || self.pick_handle(proj, hover).is_some())
                {
                    return;
                }
                if let Some((_, _, _, pos)) = self.pick_outline(proj, hover) {
                    painter.circle_stroke(
                        to_screen(pos),
                        4.0,
                        Stroke::new(1.5, theme::ACCENT),
                    );
                }
            }
        }
    }

    /// The length being typed, as a field beside `at` (usually the cursor).
    fn paint_length_entry(&self, painter: &egui::Painter, proj: Projection, at: Pos2, note: &str) {
        let valid = self.settings.units.parse(&self.length_input).is_some_and(|l| l > 0.0);
        let unit = self.settings.units.suffix().trim();
        widgets::paint_length_entry(painter, at, proj.rect, &self.length_input, unit, note, valid);
    }

    /// Length label beside every segment long enough on screen to fit one,
    /// on the outside of closed pieces.
    fn paint_segment_lengths(&self, painter: &egui::Painter, proj: Projection) {
        let units = self.settings.lengths();
        let color = theme::MUTED;
        for piece in &self.pattern.pieces {
            // Outward is to the right of travel for counter-clockwise outlines.
            let side = if piece.closed && piece.area() < 0.0 { -1.0 } else { 1.0 };
            for seg in 0..piece.segment_count() {
                let (a, b) = piece.segment_ends(seg);
                let (pa, pb) = (piece.points[a].pos, piece.points[b].pos);
                if proj.to_screen(pa).distance(proj.to_screen(pb)) < 50.0 {
                    continue;
                }
                let mid = piece.eval_segment(seg, 0.5);
                // Direction of travel at the midpoint, from a nearby sample.
                let dir = piece.eval_segment(seg, 0.51) - piece.eval_segment(seg, 0.49);
                let len = dir.length();
                if len < 1e-12 {
                    continue;
                }
                // World Y is up and screen Y down, so the right-hand normal flips in y.
                let n = egui::vec2((dir.y / len * side) as f32, (dir.x / len * side) as f32);
                let pos = proj.to_screen(mid) + n * 8.0;
                // Anchor on the side facing the edge so the label never covers it.
                let anchor = if n.x > 0.5 {
                    Align2::LEFT_CENTER
                } else if n.x < -0.5 {
                    Align2::RIGHT_CENTER
                } else if n.y > 0.0 {
                    Align2::CENTER_TOP
                } else {
                    Align2::CENTER_BOTTOM
                };
                let text = units.format(piece.segment_length(seg));
                paint_label_at(painter, pos, anchor, 11.0, &text, color);
            }
        }
    }

    /// The dashed mirror line of every symmetry link, spanning its pieces,
    /// and a ring on the mirror image of each selected point.
    fn paint_symmetry(&self, painter: &egui::Painter, proj: Projection) {
        let pieces = &self.pattern.pieces;
        for s in &self.pattern.symmetries {
            let Some((o, d)) = s.axis() else { continue };
            let along = [s.a, s.b].into_iter().flat_map(|pi| pieces[pi].flatten()).map(|p| (p - o).dot(d));
            let (lo, hi) = along.fold((f64::MAX, f64::MIN), |(lo, hi), t| (lo.min(t), hi.max(t)));
            if lo > hi {
                continue;
            }
            let margin = 24.0 / proj.zoom();
            let ends = [o + d * (lo - margin), o + d * (hi + margin)].map(|p| proj.to_screen(p));
            let selected = self.selected_piece.is_some_and(|pi| s.touches(pi));
            let color = theme::MUTED;
            let stroke = if selected { Stroke::new(1.5, color) } else { Stroke::new(1.0, color.gamma_multiply(0.6)) };
            painter.extend(egui::Shape::dashed_line(&ends, stroke, 10.0, 6.0));
        }
        for r in &self.selected_points {
            for (piece, point) in self.pattern.mirror_images(r.piece, r.point) {
                if !self.selected_points.contains(&PointRef::outline(piece, point)) {
                    let s = proj.to_screen(pieces[piece].points[point].pos);
                    painter.circle_stroke(s, 7.0, Stroke::new(1.5, theme::ACCENT));
                }
            }
        }
    }

    /// Handles of the selected points / segment ends. Explicit handles are
    /// solid; automatic ones (curve points without handles) are dashed.
    fn paint_handles(&self, painter: &egui::Painter, proj: Projection) {
        let color = theme::ACCENT;
        for r in self.handle_points() {
            let path = r.path().get(&self.pattern);
            let point = &path.points()[r.point];
            let base = proj.to_screen(point.pos);
            let (hin, hout) = path.visible_handles(r.point);
            for (h, explicit) in [(hin, point.handle_in.is_some()), (hout, point.handle_out.is_some())] {
                let Some(h) = h else { continue };
                let tip = proj.to_screen(point.pos + h);
                if explicit {
                    painter.line_segment([base, tip], Stroke::new(1.0, color));
                } else {
                    painter.extend(egui::Shape::dashed_line(&[base, tip], Stroke::new(1.0, color), 4.0, 3.0));
                }
                painter.circle_filled(tip, 4.0, if explicit { color } else { theme::PAPER });
                painter.circle_stroke(tip, 4.0, Stroke::new(1.2, color));
            }
        }
    }

    /// Draw a span along its outline with a perpendicular notch at its start,
    /// and `badge` text in a disc beside the notch. Returns the span's screen
    /// polyline.
    fn paint_span(
        &self,
        painter: &egui::Painter,
        proj: Projection,
        span: &EdgeSpan,
        color: Color32,
        width: f32,
        badge: Option<&str>,
    ) -> Vec<Pos2> {
        let pts: Vec<Pos2> = span
            .polyline(&self.pattern.pieces)
            .into_iter()
            .map(|p| proj.to_screen(p))
            .collect();
        if pts.len() < 2 {
            return pts;
        }
        painter.line(pts.clone(), Stroke::new(width, color));
        // Notch: perpendicular tick through the start, along the first non-degenerate direction.
        if let Some(dir) =
            pts.windows(2).map(|w| w[1] - w[0]).find(|d| d.length() > 0.5).map(|d| d.normalized())
        {
            let n = egui::vec2(-dir.y, dir.x);
            painter.line_segment([pts[0] - n * 12.0, pts[0] + n * 12.0], Stroke::new(width, color));
            if let Some(text) = badge {
                let at = self.badge_pos(proj, span.piece, &pts);
                painter.circle_filled(at, 9.0, color);
                painter.text(at, Align2::CENTER_CENTER, text, FontId::proportional(9.5), theme::on(color));
            }
        }
        pts
    }

    /// Where to put a span's badge: a little way along it from the start,
    /// clear of the corner point and notch, on the inside of its piece.
    fn badge_pos(&self, proj: Projection, piece: usize, pts: &[Pos2]) -> Pos2 {
        const ALONG: f32 = 22.0;
        const ACROSS: f32 = 12.0;
        let total: f32 = pts.windows(2).map(|w| w[0].distance(w[1])).sum();
        let mut left = ALONG.min(total * 0.5);
        let (mut at, mut dir) = (pts[0], egui::Vec2::X);
        for w in pts.windows(2) {
            let d = w[0].distance(w[1]);
            if d < 1e-3 {
                continue;
            }
            dir = (w[1] - w[0]) / d;
            if d >= left {
                at = w[0] + dir * left;
                break;
            }
            left -= d;
            at = w[1];
        }
        let n = egui::vec2(-dir.y, dir.x);
        let piece = &self.pattern.pieces[piece];
        [at + n * ACROSS, at - n * ACROSS]
            .into_iter()
            .find(|&c| piece.closed && piece.contains(proj.to_world(c)))
            .unwrap_or(at + n * ACROSS)
    }

    /// Draw a seam: both spans, dotted connectors, and for a created seam
    /// (`number`, counting from 1) `nA`/`nB` badges at the span starts and a
    /// warning badge when the lengths differ by more than the tolerance.
    fn paint_seam(
        &self,
        painter: &egui::Painter,
        proj: Projection,
        seam: &Seam,
        color: Color32,
        selected: bool,
        number: Option<usize>,
    ) {
        let width = if selected { 4.0 } else { 2.5 };
        let [ba, bb] = ["A", "B"].map(|side| number.map(|n| format!("{n}{side}")));
        let a = self.paint_span(painter, proj, &seam.a, color, width, ba.as_deref());
        let b = self.paint_span(painter, proj, &seam.b, color, width, bb.as_deref());
        if a.len() < 2 || b.len() < 2 {
            return;
        }
        // Screen-space polylines as Vec2 so `point_at_fraction` can be reused.
        let as_vec2 = |pts: &[Pos2]| -> Vec<Vec2> {
            pts.iter().map(|p| Vec2::new(f64::from(p.x), f64::from(p.y))).collect()
        };
        let (wa, wb) = (as_vec2(&a), as_vec2(&b));
        let to_pos = |v: Vec2| Pos2::new(v.x as f32, v.y as f32);
        // Dotted connectors between corresponding points: start, middle and end.
        for f in [0.0, 0.5, 1.0] {
            let line = [to_pos(point_at_fraction(&wa, f)), to_pos(point_at_fraction(&wb, f))];
            painter.extend(egui::Shape::dotted_line(&line, color, 6.0, 1.3));
        }

        let [la, lb] = seam.spans().map(|s| s.length(&self.pattern.pieces));
        if number.is_some() && (la - lb).abs() > self.settings.seam_tolerance {
            let mid = to_pos(point_at_fraction(&wa, 0.5).lerp(point_at_fraction(&wb, 0.5), 0.5));
            painter.circle_filled(mid, 8.0, theme::WARN);
            painter.text(mid, Align2::CENTER_CENTER, "!", FontId::proportional(12.0), theme::PAPER);
            paint_label(painter, mid + egui::vec2(12.0, 0.0), &format!("Δ {}", self.settings.lengths().format(la - lb)), theme::WARN);
        }
    }

    fn paint_sewing_preview(&self, painter: &egui::Painter, proj: Projection, hover: Option<Pos2>) {
        if self.tool != Tool::Sew {
            return;
        }
        let pieces = &self.pattern.pieces;
        let u = self.settings.lengths();
        // A seam being made is in the selection blue; it takes its own color once created.
        let color = theme::ACCENT;
        let no_snap = painter.ctx().input(|i| i.modifiers.alt);
        let pending = hover.and_then(|h| self.pending_span(proj, h, no_snap));
        let marker = |at: SewPos| painter.circle_filled(proj.to_screen(at.pos(pieces)), 4.0, color);
        // Length readout next to the cursor.
        let mut readout: Option<(String, Color32)> = None;

        match self.sew {
            SewState::Idle => {}
            SewState::FirstStart(start) => {
                marker(start);
                if let Some((span, _)) = pending {
                    self.paint_span(painter, proj, &span, color.gamma_multiply(0.6), 2.5, None);
                    readout = Some((format!("A {}", u.format(span.length(pieces))), theme::INK));
                }
            }
            SewState::First(a) => {
                self.paint_span(painter, proj, &a, color, 2.5, None);
                readout = Some((format!("A {}", u.format(a.length(pieces))), theme::INK));
            }
            SewState::SecondStart(a, start) => {
                self.paint_span(painter, proj, &a, color, 2.5, None);
                marker(start);
                if self.settings.snap_match && !no_snap {
                    for end in self.matching_ends(&a, start) {
                        paint_match_mark(painter, proj.to_screen(end.eval(pieces, end.end)));
                    }
                }
                let la = a.length(pieces);
                readout = Some((format!("A {}", u.format(la)), theme::INK));
                if let Some((b, snapped)) = pending {
                    let seam = Seam { a, b };
                    self.paint_seam(painter, proj, &seam, color.gamma_multiply(0.6), false, None);
                    let lb = b.length(pieces);
                    let ok = (la - lb).abs() <= self.settings.seam_tolerance;
                    readout = Some((
                        format!(
                            "A {} · B {} · Δ {}{}",
                            u.format(la),
                            u.format(lb),
                            u.number(la - lb),
                            if snapped { "  (matched)" } else { "" }
                        ),
                        if ok { theme::OK } else { theme::WARN },
                    ));
                }
            }
        }

        let hovered = match pending {
            Some((span, _)) => Some(span.eval(pieces, span.end)),
            None => hover.and_then(|h| self.pick_sew_pos(proj, h)).map(|p| p.pos(pieces)),
        };
        if let Some(at) = hovered {
            painter.circle_stroke(proj.to_screen(at), 5.0, Stroke::new(1.5, color));
        }
        if let (Some(h), Some((text, c))) = (hover, readout) {
            paint_label(painter, h + egui::vec2(14.0, 14.0), &text, c);
        }
    }

    fn paint_grid(&self, painter: &egui::Painter, proj: Projection) {
        let rect = proj.rect;
        let (minor, major) = self.settings.units.grid_steps(proj.zoom(), 8.0);
        let lo = proj.to_world(rect.left_bottom());
        let hi = proj.to_world(rect.right_top());

        for (step, color) in [(minor, theme::GRID_MINOR), (major, theme::GRID_MAJOR)] {
            let stroke = Stroke::new(1.0, color);
            let mut x = (lo.x / step).floor() * step;
            while x <= hi.x {
                let sx = proj.to_screen(Vec2::new(x, 0.0)).x;
                painter.line_segment([Pos2::new(sx, rect.top()), Pos2::new(sx, rect.bottom())], stroke);
                x += step;
            }
            let mut y = (lo.y / step).floor() * step;
            while y <= hi.y {
                let sy = proj.to_screen(Vec2::new(0.0, y)).y;
                painter.line_segment([Pos2::new(rect.left(), sy), Pos2::new(rect.right(), sy)], stroke);
                y += step;
            }
        }

        let origin = proj.to_screen(Vec2::default());
        painter.line_segment(
            [Pos2::new(rect.left(), origin.y), Pos2::new(rect.right(), origin.y)],
            Stroke::new(1.0, theme::SEAMS[0].gamma_multiply(0.45)),
        );
        painter.line_segment(
            [Pos2::new(origin.x, rect.top()), Pos2::new(origin.x, rect.bottom())],
            Stroke::new(1.0, theme::OK.gamma_multiply(0.45)),
        );
    }

    // ------------------------------------------------------------------- UI

    fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        // Don't steal keys from focused text fields.
        if ctx.egui_wants_keyboard_input() {
            return;
        }
        if self.length_input_active() {
            self.handle_length_keys(ctx);
        }
        let cmd = Modifiers::COMMAND;
        let cmd_shift = Modifiers::COMMAND | Modifiers::SHIFT;
        let (redo_shift, undo, redo_y, save, open, tool, del, curve, enter, esc, fit, snap) =
            ctx.input_mut(|i| {
                let tool = if i.key_pressed(Key::V) {
                    Some(if self.mode() == Mode::Sewing { Tool::SelectSeam } else { Tool::Select })
                } else if i.key_pressed(Key::P) {
                    Some(Tool::Draw)
                } else if i.key_pressed(Key::I) {
                    Some(Tool::Line)
                } else if i.key_pressed(Key::T) {
                    Some(Tool::Dart)
                } else if i.key_pressed(Key::A) {
                    Some(Tool::AddPoint)
                } else if i.key_pressed(Key::E) {
                    Some(Tool::Curve)
                } else if i.key_pressed(Key::S) && !i.modifiers.command {
                    Some(Tool::Sew)
                } else if i.key_pressed(Key::M) && !i.modifiers.command {
                    Some(Tool::SewMany)
                } else {
                    None
                };
                // Ctrl+Shift+Z must be consumed before Ctrl+Z.
                (
                    i.consume_key(cmd_shift, Key::Z),
                    i.consume_key(cmd, Key::Z),
                    i.consume_key(cmd, Key::Y),
                    i.consume_key(cmd, Key::S),
                    i.consume_key(cmd, Key::O),
                    tool,
                    i.key_pressed(Key::Delete) || i.key_pressed(Key::Backspace),
                    i.key_pressed(Key::C).then_some(i.modifiers.shift),
                    i.key_pressed(Key::Enter),
                    i.key_pressed(Key::Escape),
                    i.key_pressed(Key::F),
                    i.key_pressed(Key::G),
                )
            });
        if undo {
            self.undo();
        }
        if redo_shift || redo_y {
            self.redo();
        }
        if save {
            self.save(false);
        }
        if open {
            self.open();
        }
        if let Some(t) = tool {
            self.set_tool(t);
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Tab)) {
            self.toggle_mode();
        }
        if del && self.tool == Tool::SewMany && !self.sew_many.is_empty() {
            self.sew_many_back();
        } else if del {
            self.delete_selection();
        }
        match curve {
            Some(true) => self.straighten_selected(),
            Some(false) => self.toggle_curve(),
            None => {}
        }
        if enter && self.tool == Tool::SewMany {
            self.sew_many_next();
        }
        // Enter closes a piece being drawn but ends an internal line open;
        // lines are closed by clicking their first point.
        if enter && let Some(d) = self.drawing {
            self.checkpoint();
            self.finish_drawing(d.line.is_none());
        }
        if esc {
            if !matches!(self.sew, SewState::Idle) {
                self.sew = SewState::Idle;
            } else if !self.sew_many.is_empty() {
                self.sew_many = SewMany::default();
            } else if self.dart.is_some() {
                self.dart = None;
            } else if self.drawing.is_some() {
                self.finish_drawing(false);
            } else {
                self.clear_selection();
            }
        }
        if fit {
            self.fit_active();
        }
        if self.tool == Tool::Select && self.dragging.is_none() {
            let (nudge, fine) = ctx.input(|i| {
                let mut d = Vec2::default();
                for (key, dx, dy) in [
                    (Key::ArrowLeft, -1.0, 0.0),
                    (Key::ArrowRight, 1.0, 0.0),
                    (Key::ArrowUp, 0.0, 1.0),
                    (Key::ArrowDown, 0.0, -1.0),
                ] {
                    if i.key_pressed(key) {
                        d = d + Vec2::new(dx, dy);
                    }
                }
                (d, i.modifiers.shift)
            });
            if nudge != Vec2::default() {
                // Arrows move one grid step (or the unit's nudge step without
                // snapping); Shift moves the fine step.
                let (normal, fine_step) = self.settings.units.nudge_steps();
                let step = if fine {
                    fine_step
                } else if self.settings.snap_grid {
                    self.settings.snap_step
                } else {
                    normal
                };
                self.nudge_selected(nudge * step);
            }
        }
        if snap {
            self.settings.snap_grid = !self.settings.snap_grid;
        }

        let (rotate, flip, unfold, mirrored, duplicate, lengths, drape, pause) = ctx.input_mut(|i| {
            let plain = !i.modifiers.command && !i.modifiers.alt;
            (
                (plain && i.key_pressed(Key::R)).then_some(if i.modifiers.shift { 90.0 } else { -90.0 }),
                (plain && i.key_pressed(Key::H)).then_some(!i.modifiers.shift),
                (plain && i.key_pressed(Key::U)).then_some(i.modifiers.shift),
                // Ctrl+Shift+D must be consumed before Ctrl+D.
                i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::D),
                i.consume_key(Modifiers::COMMAND, Key::D),
                plain && i.key_pressed(Key::L),
                plain && i.key_pressed(Key::D),
                plain && i.key_pressed(Key::Space),
            )
        });
        if drape {
            self.toggle_drape_view();
        }
        if pause {
            self.toggle_simulation();
        }
        if lengths {
            self.settings.show_lengths = !self.settings.show_lengths;
        }
        if let Some(deg) = rotate {
            self.rotate_selected(deg);
        }
        if let Some(horizontal) = flip {
            self.flip_selected(horizontal);
        }
        if let Some(symmetric) = unfold {
            self.unfold_selected(symmetric);
        }
        if mirrored || duplicate {
            self.duplicate_selected(mirrored);
        }
    }

    /// Typed digits build a length; Backspace edits it, Enter applies it and
    /// Esc discards it. Those keys are consumed only while a length is being
    /// typed, so they keep their usual meaning otherwise.
    fn handle_length_keys(&mut self, ctx: &egui::Context) {
        let typed: String = ctx.input(|i| {
            i.events
                .iter()
                .filter_map(|e| match e {
                    egui::Event::Text(t) => Some(t.as_str()),
                    _ => None,
                })
                .flat_map(str::chars)
                .filter(|c| c.is_ascii_digit() || matches!(c, '.' | '/' | ' '))
                .collect()
        });
        for c in typed.chars() {
            // Space and '/' only make sense after a number (`3 1/2`, `3/8`).
            if c.is_ascii_digit() || (!self.length_input.is_empty() && !self.length_input.ends_with(' ')) {
                self.length_input.push(c);
            }
        }
        if self.length_input.is_empty() {
            return;
        }
        let none = Modifiers::NONE;
        let (back, enter, esc) = ctx.input_mut(|i| {
            (
                i.consume_key(none, Key::Backspace),
                i.consume_key(none, Key::Enter),
                i.consume_key(none, Key::Escape),
            )
        });
        if back {
            self.length_input.pop();
        }
        if esc {
            self.length_input.clear();
        }
        if enter {
            self.apply_length_input();
        }
    }

    // -------------------------------------------------------- command palette

    /// Whether a command can run right now (others are listed greyed out).
    fn command_enabled(&self, cmd: Command) -> bool {
        let piece = self.selected_piece.is_some();
        match cmd {
            Command::ClosePiece => self.drawing.is_some(),
            Command::Undo => !self.undo.is_empty(),
            Command::CloseView => self.viewports.len() > 1,
            Command::ToggleSimulation | Command::ResetDrape => self.drape.is_some(),
            Command::Redo => !self.redo.is_empty(),
            Command::Delete => piece || !self.selected_seams.is_empty(),
            Command::ToggleCurve | Command::ClearHandles => !self.selected_points.is_empty(),
            Command::Straighten => !self.selected_segments.is_empty(),
            Command::RotateCw
            | Command::RotateCcw
            | Command::FlipH
            | Command::FlipV
            | Command::Duplicate
            | Command::DuplicateMirrored => piece,
            Command::Unfold | Command::UnfoldSymmetric => self.can_unfold(),
            Command::Unlink => self.selected_piece.is_some_and(|pi| self.pattern.is_linked(pi)),
            Command::AddAllowance => self.selected_piece.is_some_and(|pi| self.pattern.pieces[pi].closed),
            Command::RemoveAllowance => self.selected_piece.is_some_and(|pi| self.pattern.pieces[pi].has_allowance()),
            _ => true,
        }
    }

    fn run_command(&mut self, cmd: Command) {
        match cmd {
            Command::Tool(tool) => self.set_tool(tool),
            Command::ClosePiece => {
                self.checkpoint();
                self.finish_drawing(true);
            }
            Command::Undo => self.undo(),
            Command::Redo => self.redo(),
            Command::New => self.new_pattern(),
            Command::Open => self.open(),
            Command::Save => self.save(false),
            Command::SaveAs => self.save(true),
            Command::ExportDxf => self.export_dxf(),
            Command::Fit => self.fit_active(),
            Command::SplitView => self.split_view(),
            Command::DrapeView => self.toggle_drape_view(),
            Command::ToggleSimulation => self.toggle_simulation(),
            Command::ResetDrape => self.reset_drape(),
            Command::ToggleGravity => self.sim_settings.gravity = !self.sim_settings.gravity,
            Command::CloseView => self.close_view(),
            Command::ToggleGrid => self.settings.snap_grid = !self.settings.snap_grid,
            Command::ToggleSnapPoints => self.settings.snap_points = !self.settings.snap_points,
            Command::ToggleMatchSnap => self.settings.snap_match = !self.settings.snap_match,
            Command::ToggleLengths => self.settings.show_lengths = !self.settings.show_lengths,
            Command::ToggleAllowance => self.settings.show_allowance = !self.settings.show_allowance,
            Command::ToggleUnits => self.settings.toggle_units(),
            Command::Settings => self.show_settings = true,
            Command::Delete => self.delete_selection(),
            Command::ToggleCurve => self.toggle_curve(),
            Command::ClearHandles => self.clear_selected_handles(),
            Command::Straighten => self.straighten_selected(),
            Command::RotateCw => self.rotate_selected(-90.0),
            Command::RotateCcw => self.rotate_selected(90.0),
            Command::FlipH => self.flip_selected(true),
            Command::FlipV => self.flip_selected(false),
            Command::Duplicate => self.duplicate_selected(false),
            Command::DuplicateMirrored => self.duplicate_selected(true),
            Command::Unfold => self.unfold_selected(false),
            Command::UnfoldSymmetric => self.unfold_selected(true),
            Command::Unlink => self.unlink_selected(),
            Command::AddAllowance => {
                if let Some(pi) = self.selected_piece {
                    self.set_piece_allowance(pi, self.settings.seam_allowance);
                }
            }
            Command::RemoveAllowance => {
                if let Some(pi) = self.selected_piece {
                    self.set_piece_allowance(pi, 0.0);
                }
            }
        }
    }

    fn show_palette(&mut self, ctx: &egui::Context) {
        let entries: Vec<Entry> = COMMANDS
            .iter()
            .map(|&(cmd, label, shortcut)| Entry { label, shortcut, enabled: self.command_enabled(cmd) })
            .collect();
        if let Some(i) = self.palette.show(ctx, &entries) {
            self.run_command(COMMANDS[i].0);
        }
    }

    fn menu_bar(&mut self, ui: &mut egui::Ui) {
        egui::MenuBar::new().ui(ui, |ui| {
            ui.menu_button("File", |ui| {
                if ui.button("New").clicked() {
                    self.new_pattern();
                    ui.close();
                }
                if ui.button("Open…  (Ctrl+O)").clicked() {
                    self.open();
                    ui.close();
                }
                if ui.button("Save  (Ctrl+S)").clicked() {
                    self.save(false);
                    ui.close();
                }
                if ui.button("Save as…").clicked() {
                    self.save(true);
                    ui.close();
                }
                ui.separator();
                ui.add_enabled(false, egui::Button::new("Import DXF (AAMA/ASTM) — coming soon"));
                if ui.button("Export DXF (AAMA/ASTM)…").clicked() {
                    self.export_dxf();
                    ui.close();
                }
            });
            ui.menu_button("Edit", |ui| {
                if ui.add_enabled(!self.undo.is_empty(), egui::Button::new("Undo  (Ctrl+Z)")).clicked() {
                    self.undo();
                    ui.close();
                }
                if ui
                    .add_enabled(!self.redo.is_empty(), egui::Button::new("Redo  (Ctrl+Shift+Z)"))
                    .clicked()
                {
                    self.redo();
                    ui.close();
                }
                ui.separator();
                if ui.button("Delete selection  (Del)").clicked() {
                    self.delete_selection();
                    ui.close();
                }
                let curved = self.selected_segments.iter().any(|&(p, s)| self.pattern.pieces[p].segment_is_curved(s));
                if ui.add_enabled(curved, egui::Button::new("Remove curvature  (Shift+C)")).clicked() {
                    self.straighten_selected();
                    ui.close();
                }
                ui.separator();
                if ui.button("Settings…").clicked() {
                    self.show_settings = true;
                    ui.close();
                }
            });
            ui.menu_button("Piece", |ui| {
                let has = self.selected_piece.is_some();
                let item = |ui: &mut egui::Ui, enabled: bool, label: &str| {
                    let clicked = ui.add_enabled(enabled, egui::Button::new(label)).clicked();
                    if clicked {
                        ui.close();
                    }
                    clicked
                };
                if item(ui, has, "Rotate 90° clockwise  (R)") {
                    self.rotate_selected(-90.0);
                }
                if item(ui, has, "Rotate 90° counter-clockwise  (Shift+R)") {
                    self.rotate_selected(90.0);
                }
                if item(ui, has, "Flip horizontal  (H)") {
                    self.flip_selected(true);
                }
                if item(ui, has, "Flip vertical  (Shift+H)") {
                    self.flip_selected(false);
                }
                ui.separator();
                if item(ui, has, "Duplicate  (Ctrl+D)") {
                    self.duplicate_selected(false);
                }
                if item(ui, self.can_unfold(), "Unfold along selected edge  (U)") {
                    self.unfold_selected(false);
                }
                ui.separator();
                if item(ui, has, "Duplicate mirrored, linked  (Ctrl+Shift+D)") {
                    self.duplicate_selected(true);
                }
                if item(ui, self.can_unfold(), "Unfold symmetric, linked  (Shift+U)") {
                    self.unfold_selected(true);
                }
                let linked = self.selected_piece.is_some_and(|pi| self.pattern.is_linked(pi));
                if item(ui, linked, "Unlink symmetry") {
                    self.unlink_selected();
                }
            });
            ui.menu_button("View", |ui| {
                if ui.button("Command palette  (Ctrl+K)").clicked() {
                    self.palette.open();
                    ui.close();
                }
                widgets::checkbox(ui, &mut self.settings.show_lengths, "Segment lengths  (L)");
                widgets::checkbox(ui, &mut self.settings.show_allowance, "Seam allowance");
                ui.menu_button("Units", |ui| {
                    for units in [Units::Millimeters, Units::Inches] {
                        if widgets::radio(ui, self.settings.units == units, units.name()).clicked()
                            && self.settings.units != units
                        {
                            self.settings.toggle_units();
                        }
                    }
                });
                ui.separator();
                if ui.button("Split view").clicked() {
                    self.split_view();
                    ui.close();
                }
                let mut shown = self.viewports.iter().any(Viewport::is_drape);
                if widgets::checkbox(ui, &mut shown, "3D drape view  (D)").clicked() {
                    self.toggle_drape_view();
                    ui.close();
                }
                if ui.add_enabled(self.viewports.len() > 1, egui::Button::new("Close view")).clicked() {
                    self.close_view();
                    ui.close();
                }
                if ui.button("Fit to pattern  (F)").clicked() {
                    self.fit_active();
                    ui.close();
                }
            });
        });
    }

    /// Give the whole piece seam allowance `width` (0 removes it), dropping
    /// per-segment widths.
    fn set_piece_allowance(&mut self, pi: usize, width: f64) {
        self.checkpoint();
        let piece = &mut self.pattern.pieces[pi];
        piece.seam_allowance = width;
        piece.clear_allowance_overrides();
    }

    fn settings_window(&mut self, ctx: &egui::Context) {
        let mut open = self.show_settings;
        egui::Window::new("Settings").open(&mut open).resizable(false).collapsible(false).show(ctx, |ui| {
            let s = &mut self.settings;
            egui::Grid::new("settings").num_columns(2).spacing([16.0, 6.0]).show(ui, |ui| {
                ui.label("Units");
                ui.horizontal(|ui| {
                    for units in [Units::Millimeters, Units::Inches] {
                        if widgets::radio(ui, s.units == units, units.name()).clicked() && s.units != units {
                            s.toggle_units();
                        }
                    }
                });
                ui.end_row();

                ui.label("Inch lengths");
                egui::ComboBox::from_id_salt("inch_format")
                    .selected_text(s.inch_format.name())
                    .show_ui(ui, |ui| {
                        for f in InchFormat::ALL {
                            ui.selectable_value(&mut s.inch_format, f, f.name());
                        }
                    })
                    .response
                    .on_hover_text("How lengths are written when units are inches");
                ui.end_row();

                ui.label("Segment lengths");
                widgets::checkbox(ui, &mut s.show_lengths, "Label every segment (L)");
                ui.end_row();

                ui.label("Seam allowance");
                ui.vertical(|ui| {
                    widgets::checkbox(ui, &mut s.show_allowance, "Show cut line");
                    ui.horizontal(|ui| {
                        ui.label("Default width");
                        let units = s.lengths();
                        length_value(ui, &mut s.seam_allowance, units, 0.0..=500.0)
                            .on_hover_text("Width given to a piece by \"Add seam allowance\"");
                    });
                });
                ui.end_row();

                ui.label("Snapping");
                ui.vertical(|ui| {
                    widgets::checkbox(ui, &mut s.snap_points, "Snap to points");
                    ui.horizontal(|ui| {
                        widgets::checkbox(ui, &mut s.snap_grid, "Grid step");
                        let units = s.lengths();
                        length_value(ui, &mut s.snap_step, units, 0.1..=1000.0);
                    });
                });
                ui.end_row();

                ui.label("Sewing");
                ui.vertical(|ui| {
                    widgets::checkbox(ui, &mut s.snap_match, "Snap to matching length");
                    ui.horizontal(|ui| {
                        ui.label("Length tolerance");
                        let units = s.lengths();
                        length_value(ui, &mut s.seam_tolerance, units, 0.0..=50.0);
                    });
                });
                ui.end_row();

                ui.label("Segment length edits");
                ui.horizontal(|ui| {
                    widgets::radio_value(ui, &mut s.length_moves_start, false, "move end point");
                    widgets::radio_value(ui, &mut s.length_moves_start, true, "move start point");
                });
                ui.end_row();

                ui.label("AI agents (MCP)");
                ui.vertical(|ui| {
                    ui.horizontal(|ui| {
                        widgets::checkbox(ui, &mut s.mcp_enabled, "Serve on port");
                        ui.add(egui::DragValue::new(&mut s.mcp_port).range(1024..=65535));
                    });
                    match (&self.mcp, &self.mcp_error) {
                        (Some(server), _) => {
                            ui.horizontal(|ui| {
                                ui.monospace(server.url());
                                if ui.small_button("Copy").clicked() {
                                    ui.ctx().copy_text(server.url());
                                }
                            });
                        }
                        (None, Some(e)) => {
                            ui.colored_label(ui.visuals().warn_fg_color, e);
                        }
                        (None, None) => {}
                    }
                });
                ui.end_row();
            });
            ui.separator();
            ui.horizontal(|ui| {
                if ui.button("Reset to defaults").clicked() {
                    *s = Settings::default();
                }
                if let Some(path) = Settings::path() {
                    ui.weak(format!("Saved to {}", path.display()));
                }
            });
        });
        self.show_settings = open;
    }

    /// Write settings to disk if they changed since the last save.
    fn save_settings(&mut self) {
        if self.settings == self.saved_settings {
            return;
        }
        match self.settings.save() {
            Ok(()) => self.saved_settings = self.settings.clone(),
            Err(e) => self.status = format!("Couldn't save settings: {e}"),
        }
    }

    /// What clicks and keys do right now, for the hint bar: `(keys, action)`.
    fn hints(&self) -> Vec<(&'static str, &'static str)> {
        if self.length_input_active() && !self.length_input.is_empty() {
            let enter = match self.tool {
                Tool::Draw | Tool::Line => "Place point",
                Tool::Dart => "Set dart width",
                _ => "Set length",
            };
            return vec![("Enter", enter), ("Backspace", "Delete digit"), ("Esc", "Cancel")];
        }
        if self.viewports[self.active_viewport].is_drape() {
            return match self.drape_drag {
                Some(drape_view::DrapeDrag::Slide { .. }) => vec![("Scroll", "Turn piece"), ("Release", "Drop")],
                Some(drape_view::DrapeDrag::Pull { .. }) => vec![("Release", "Let go")],
                _ => vec![
                    ("Drag cloth", "Tug it"),
                    ("Alt drag", "Slide piece around body"),
                    ("Drag", "Orbit"),
                    ("Shift drag", "Pan"),
                    ("Scroll", "Zoom"),
                    ("Click", "Select piece"),
                    ("Space", "Pause simulation"),
                ],
            };
        }
        match self.dragging {
            Some(Drag::Handle { .. }) => return vec![("Alt", "Break smooth point into a corner")],
            Some(Drag::Marquee { .. }) if self.tool == Tool::SelectSeam => return vec![("Release", "Select seams inside")],
            Some(Drag::Marquee { .. }) => return vec![("Release", "Select points inside")],
            Some(Drag::Points { .. } | Drag::Piece { .. } | Drag::Hole { .. }) => {
                return vec![("G", "Grid snap on/off")];
            }
            Some(Drag::Bend { .. }) | None => {}
        }
        let mut hints = match self.tool {
            Tool::SelectSeam => {
                let mut h = vec![("Click seam", "Select"), ("Shift", "Add to selection"), ("Drag", "Select in box")];
                if !self.selected_seams.is_empty() {
                    h.push(("Del", "Delete seams"));
                }
                h.push(("Tab", "Pattern mode"));
                h
            }
            Tool::Select => {
                let mut h = vec![("Click", "Select"), ("Shift", "Add to selection"), ("Drag", "Move")];
                if self.single_segment().is_some() {
                    h.insert(0, ("0–9", "Type length"));
                } else {
                    h.push(("Ctrl drag", "Box select"));
                }
                if self.selected_piece.is_some() {
                    h.extend([("Arrows", "Nudge"), ("R", "Rotate"), ("H", "Flip")]);
                }
                h.push(("Double-click", "Insert point"));
                h
            }
            Tool::Draw if self.drawing.is_some() => vec![
                ("Click", "Place point"),
                ("Click line end", "Join"),
                ("0–9", "Type length"),
                ("Enter", "Close piece"),
                ("Esc", "Stop"),
            ],
            Tool::Draw => vec![("Click", "Place first point"), ("Click line end", "Continue line")],
            Tool::Line if self.drawing.is_some() => vec![
                ("Click", "Place point"),
                ("0–9", "Type length"),
                ("Click first point", "Close"),
                ("Click line end", "Join"),
                ("Enter", "End line"),
            ],
            Tool::Line => vec![
                ("Click on a piece", "Start line"),
                ("Click line end", "Continue line"),
                ("Double-click", "Drill hole"),
            ],
            Tool::Dart if self.dart.is_some() => vec![("Click", "Place tip"), ("0–9", "Type width"), ("Esc", "Cancel")],
            Tool::Dart => vec![("Click outline", "Where the dart opens")],
            Tool::AddPoint => vec![("Click outline", "Insert point")],
            Tool::Curve => vec![
                ("Drag edge", "Bend"),
                ("Double-click", "Straighten"),
                ("Drag handle", "Shape"),
                ("Alt", "Break smooth point"),
            ],
            Tool::Sew => match self.sew {
                SewState::Idle => vec![("Click edge", "Start of first edge")],
                SewState::FirstStart(..) => vec![("Click", "End of first edge"), ("Esc", "Cancel")],
                SewState::First(_) => vec![("Click edge", "Start of matching edge"), ("Esc", "Cancel")],
                SewState::SecondStart(..) => {
                    let mut h = vec![("Click", "End of matching edge")];
                    if self.settings.snap_match {
                        h.push(("Alt", "Place freely"));
                    }
                    h.push(("Esc", "Cancel"));
                    h
                }
            },
            Tool::SewMany => {
                let s = &self.sew_many;
                let side = if s.on_b { "B" } else { "A" };
                let mut h = vec![("Click edge", if s.on_b { "Add to side B" } else { "Add to side A" })];
                if !s.is_empty() {
                    h.push(("Click again", "Reverse"));
                }
                match (side, s.a.is_empty(), s.b.is_empty()) {
                    ("A", false, _) => h.push(("Enter", "On to side B")),
                    ("B", _, false) => h.push(("Enter", "Sew")),
                    _ => {}
                }
                if !s.is_empty() {
                    h.push(("Backspace", "Undo pick"));
                    h.push(("Esc", "Cancel"));
                }
                h
            }
        };
        hints.push(("Ctrl K", "Commands"));
        hints
    }

    /// Bottom bar: hints (or the latest status message) on the left; display
    /// toggles, units and zoom on the right.
    fn status_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if let Some(view) = self.viewports[self.active_viewport].camera() {
                    // Fixed width, so zooming doesn't shift the rest of the bar.
                    let zoom = egui::RichText::new(format!("{:.0}%", view.zoom * 100.0)).monospace().color(theme::MUTED);
                    ui.add_sized([52.0, ui.available_height()], egui::Label::new(zoom)).on_hover_text("Zoom");
                }
                let units = match self.settings.units {
                    Units::Millimeters => "mm",
                    Units::Inches => "in",
                };
                if widgets::toggle_chip(ui, units, false).on_hover_text("Units: click to switch").clicked() {
                    self.settings.toggle_units();
                }
                ui.separator();
                let s = &mut self.settings;
                for (label, on, tip) in [
                    ("SA", &mut s.show_allowance, "Show seam allowance"),
                    ("LENGTHS", &mut s.show_lengths, "Label segment lengths (L)"),
                    ("SNAP", &mut s.snap_points, "Snap to points"),
                    ("GRID", &mut s.snap_grid, "Snap to grid (G)"),
                ] {
                    if widgets::toggle_chip(ui, label, *on).on_hover_text(tip).clicked() {
                        *on = !*on;
                    }
                }
                if let Some(server) = &self.mcp {
                    ui.separator();
                    ui.label(egui::RichText::new("MCP").color(theme::MUTED))
                        .on_hover_text(format!("AI agents can connect at {}", server.url()));
                } else if let Some(e) = &self.mcp_error {
                    ui.separator();
                    ui.colored_label(theme::WARN, "MCP off").on_hover_text(e);
                }
                ui.separator();
                // The rest of the bar, left to right.
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    if !self.status.is_empty() {
                        ui.label(&self.status);
                        return;
                    }
                    for (keys, action) in self.hints() {
                        widgets::key_cap(ui, keys);
                        ui.label(action);
                        ui.add_space(6.0);
                    }
                });
            });
        });
    }
}

/// Add `item` to `list`; with `toggle`, remove it instead if already present.
fn toggle_in<T: PartialEq>(list: &mut Vec<T>, item: T, toggle: bool) {
    match list.iter().position(|x| *x == item) {
        Some(i) if toggle => {
            list.remove(i);
        }
        Some(_) => {}
        None => list.push(item),
    }
}

/// Text on a translucent white plate, readable over the grid and fills.
/// A point marker: a diamond for a corner, a circle for a smooth point.
/// Every point of the pattern: outlines and internal lines.
fn all_points(pattern: &Pattern) -> impl Iterator<Item = (PointRef, &Point)> {
    pattern.pieces.iter().enumerate().flat_map(|(pi, piece)| {
        let outline = piece.points.iter().enumerate().map(move |(i, p)| (PointRef::outline(pi, i), p));
        let lines = piece.internals.iter().enumerate().flat_map(move |(li, line)| {
            line.points.iter().enumerate().map(move |(i, p)| (PointRef { piece: pi, line: Some(li), point: i }, p))
        });
        outline.chain(lines)
    })
}

/// An internal line in the traditional style for its kind: marks thin and
/// dashed, stitch lines in short dashes, folds dash-dotted, and
/// lengthen/shorten lines as a solid double line.
fn paint_internal_line(painter: &egui::Painter, pts: &[Pos2], kind: LineKind, color: Color32) {
    if pts.len() < 2 {
        return;
    }
    let stroke = Stroke::new(1.25, color);
    match kind {
        LineKind::Mark => {
            painter.extend(egui::Shape::dashed_line(pts, Stroke::new(1.0, color.gamma_multiply(0.55)), 8.0, 4.0));
        }
        LineKind::Stitch => painter.extend(egui::Shape::dashed_line(pts, stroke, 4.0, 3.0)),
        LineKind::Fold { .. } => {
            painter.extend(egui::Shape::dashed_line_with_offset(pts, stroke, &[12.0, 2.0], &[3.0, 3.0], 0.0));
        }
        LineKind::LengthenShorten => {
            for side in [-2.0, 2.0] {
                painter.line(offset_polyline(pts, side), stroke);
            }
        }
    }
}

/// A drill hole: a small circle with a cross through it.
fn paint_drill_hole(painter: &egui::Painter, at: Pos2, color: Color32) {
    let stroke = Stroke::new(1.25, color);
    painter.circle_stroke(at, 4.0, stroke);
    painter.line_segment([at - egui::vec2(6.0, 0.0), at + egui::vec2(6.0, 0.0)], stroke);
    painter.line_segment([at - egui::vec2(0.0, 6.0), at + egui::vec2(0.0, 6.0)], stroke);
}

/// `pts` moved sideways by `d` screen pixels (to the left of its direction).
fn offset_polyline(pts: &[Pos2], d: f32) -> Vec<Pos2> {
    let normal = |a: Pos2, b: Pos2| {
        let v = (b - a).normalized();
        egui::vec2(-v.y, v.x)
    };
    (0..pts.len())
        .map(|i| {
            let before = (i > 0).then(|| normal(pts[i - 1], pts[i]));
            let after = (i + 1 < pts.len()).then(|| normal(pts[i], pts[i + 1]));
            let n = match (before, after) {
                (Some(a), Some(b)) => (a + b).normalized(),
                (a, b) => a.or(b).unwrap_or_default(),
            };
            pts[i] + n * d
        })
        .collect()
}

fn paint_point(painter: &egui::Painter, at: Pos2, kind: PointKind, size: f32, fill: Color32, stroke: Stroke) {
    match kind {
        PointKind::Turn => {
            let r = size * 1.25;
            let diamond = [(0.0, -r), (r, 0.0), (0.0, r), (-r, 0.0)].map(|(x, y)| at + egui::vec2(x, y)).to_vec();
            painter.add(egui::Shape::convex_polygon(diamond, fill, stroke));
        }
        PointKind::Curve => {
            painter.circle_filled(at, size, fill);
            painter.circle_stroke(at, size, stroke);
        }
    }
}

/// A green diamond where an edge would match the length it's sewn to.
fn paint_match_mark(painter: &egui::Painter, at: Pos2) {
    let diamond = [(0.0, -7.0), (7.0, 0.0), (0.0, 7.0), (-7.0, 0.0)].map(|(x, y)| at + egui::vec2(x, y)).to_vec();
    painter.add(egui::Shape::convex_polygon(diamond, theme::PAPER, Stroke::new(2.0, theme::OK)));
}

fn paint_label(painter: &egui::Painter, pos: Pos2, text: &str, color: Color32) {
    paint_label_at(painter, pos, Align2::LEFT_CENTER, 12.0, text, color);
}

fn paint_label_at(painter: &egui::Painter, pos: Pos2, anchor: Align2, size: f32, text: &str, color: Color32) {
    let galley = painter.layout_no_wrap(text.to_owned(), FontId::monospace(size), color);
    let rect = anchor.anchor_size(pos, galley.size());
    painter.rect_filled(rect.expand(2.0), 3.0, theme::PAPER);
    painter.galley(rect.min, galley, color);
}

/// Drag field for a length stored in mm, shown (as a fraction for inches,
/// if so set) and edited in `lengths`' units. Typed fractions are accepted.
fn length_value(
    ui: &mut egui::Ui,
    mm: &mut f64,
    lengths: Lengths,
    range_mm: std::ops::RangeInclusive<f64>,
) -> egui::Response {
    let units = lengths.units;
    let mut v = units.display_value(*mm);
    let resp = ui.add(
        egui::DragValue::new(&mut v)
            .speed(units.drag_speed())
            .custom_formatter(|v, _| lengths.number_display(v))
            .custom_parser(|s| lengths.parse(s).map(|mm| units.display_value(mm)))
            .suffix(units.suffix()),
    );
    if resp.changed() {
        *mm = units.to_mm(v).clamp(*range_mm.start(), *range_mm.end());
    }
    resp
}

// -------------------------------------------------------------------- MCP

impl App {
    /// Start, stop or move the MCP server when its settings change. A failed
    /// start isn't retried until they change again.
    fn sync_mcp_server(&mut self) {
        let want = (self.settings.mcp_enabled, self.settings.mcp_port);
        if self.mcp_applied == Some(want) {
            return;
        }
        self.mcp_applied = Some(want);
        self.mcp = None;
        self.mcp_error = None;
        let (Some(ctx), (true, port)) = (self.egui_ctx.clone(), want) else { return };
        match McpServer::start(port, ctx) {
            Ok(server) => self.mcp = Some(server),
            Err(e) => self.mcp_error = Some(e),
        }
    }

    fn run_mcp_jobs(&mut self) {
        let jobs = self.mcp.as_ref().map(McpServer::pending).unwrap_or_default();
        for job in jobs {
            job(self);
        }
    }

    pub(crate) fn pattern(&self) -> &Pattern {
        &self.pattern
    }

    pub(crate) fn mcp_units(&self) -> Units {
        self.settings.units
    }

    fn mcp_fmt(&self) -> mcp::Fmt {
        mcp::Fmt { units: self.settings.units }
    }

    /// Apply agent edits to a copy of the pattern; on success it replaces the
    /// pattern as one undo step, on failure nothing changes.
    pub(crate) fn mcp_edit(&mut self, label: &str, edits: &[mcp::Edit]) -> Result<mcp::Outcome, String> {
        let env = mcp::EditEnv { units: self.settings.units, length_moves_start: self.settings.length_moves_start };
        let mut next = self.pattern.clone();
        // Agent input reaches core code that indexes freely; never take the app down with it.
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            mcp::apply_edits(edits, &mut next, &env)
        }))
        .unwrap_or_else(|_| Err("internal error while editing; nothing was changed".into()))?;
        self.checkpoint();
        self.pattern = next;
        self.after_history_change();
        self.status = format!("AI agent: {label}");
        Ok(outcome)
    }

    pub(crate) fn mcp_outcome(&self, out: &mcp::Outcome) -> serde_json::Value {
        mcp::outcome_json(self.mcp_fmt(), &self.pattern, out, self.settings.seam_tolerance)
    }

    pub(crate) fn mcp_overview(&self) -> serde_json::Value {
        mcp::overview_json(self.mcp_fmt(), &self.pattern, self.settings.seam_tolerance)
    }

    pub(crate) fn mcp_piece(&self, piece: &mcp::PieceRef) -> Result<serde_json::Value, String> {
        mcp::piece_json(self.mcp_fmt(), &self.pattern, piece)
    }

    pub(crate) fn mcp_selection(&self) -> serde_json::Value {
        serde_json::json!({
            "piece": self.selected_piece,
            "points": self.selected_points.iter().map(|r| serde_json::json!({"piece": r.piece, "point": r.point})).collect::<Vec<_>>(),
            "segments": self.selected_segments.iter().map(|&(piece, segment)| serde_json::json!({"piece": piece, "segment": segment})).collect::<Vec<_>>(),
            "seams": self.selected_seams,
        })
    }

    /// Undo (or redo); `false` if there was nothing to do.
    /// Control the drape (reset, simulate or pause it; gravity on or off)
    /// and report its latest frame. Fails while no 3D view is open.
    pub(crate) fn mcp_drape(&mut self, action: Option<&str>, gravity: Option<bool>) -> Result<serde_json::Value, String> {
        if self.drape.is_none() {
            return Err("no 3D view is open; the drape runs only while one is".into());
        }
        if let Some(on) = gravity {
            self.sim_settings.gravity = on;
        }
        let f = self.mcp_fmt();
        let sim = self.drape.as_mut().unwrap();
        match action {
            None => {}
            Some("reset") => sim.reset(),
            Some("simulate") => sim.set_paused(false),
            Some("pause") => sim.set_paused(true),
            Some(other) => return Err(format!("unknown action {other:?}: use reset, simulate or pause")),
        }
        let frame = sim.frame();
        Ok(serde_json::json!({
            "units": f.name(),
            "paused": sim.paused(),
            "gravity": self.sim_settings.gravity,
            "time": frame.sim_time,
            "sewing": frame.sewing,
            "aligning": frame.aligning,
            "settled_after": frame.settled_after,
            "open_seams": frame.seam_gaps.iter().map(|g| serde_json::json!({
                "seam": g.seam,
                "widest": f.len(g.widest as f64 * 1e3),
                "twisted": g.twisted,
                "through_body": g.through_body,
            })).collect::<Vec<_>>(),
        }))
    }

    pub(crate) fn mcp_undo(&mut self, redo: bool) -> bool {
        let stack = if redo { &self.redo } else { &self.undo };
        if stack.is_empty() {
            return false;
        }
        if redo { self.redo() } else { self.undo() }
        self.status = format!("AI agent: {}", if redo { "redo" } else { "undo" });
        true
    }
}

impl eframe::App for App {
    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        eframe::set_value(storage, SESSION_KEY, &self.session());
        self.save_settings();
    }

    /// Save often so a crash loses little work (the default is 30 s).
    fn auto_save_interval(&self) -> std::time::Duration {
        std::time::Duration::from_secs(5)
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if self.render_state.is_none() {
            self.render_state = frame.wgpu_render_state().cloned();
        }
        if ctx.input(|i| i.pointer.any_click()) {
            self.status.clear();
        }
        self.run_mcp_jobs();
        // New and copied pieces get their ids before anything compares
        // patterns, so the drape can follow pieces through edits.
        self.pattern.assign_piece_ids();
        let frame_start = self.pattern.clone();
        if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::K)) {
            if self.palette.is_open() {
                self.palette.close();
            } else {
                self.palette.open();
            }
        }
        // While the palette is open, keys belong to it.
        if !self.palette.is_open() {
            self.handle_shortcuts(&ctx);
        }

        egui::Panel::top("menu").show(ui, |ui| self.menu_bar(ui));
        egui::Panel::bottom("status").show(ui, |ui| self.status_bar(ui));
        egui::Panel::right("inspector").default_size(300.0).show(ui, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| self.inspector(ui));
        });
        egui::CentralPanel::no_frame().show(ui, |ui| self.viewports(ui, &frame_start));
        self.retain_drape_targets();
        self.settings_window(&ctx);
        self.sync_mcp_server();
        self.show_palette(&ctx);
        // Edits made after the canvas was painted (e.g. from the palette).
        if self.mirror_edits(&frame_start) {
            ctx.request_repaint();
        }
        self.sync_drape(&ctx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_from_before_viewports_keeps_its_camera() {
        let old = "(pattern:(pieces:[],seams:[]),file:None,view:(center:(x:12.0,y:34.0),zoom:2.5))";
        let s: Session = ron::from_str(old).unwrap();
        let mut app = App::default();
        app.restore(s);
        assert_eq!(app.viewports.len(), 1);
        let view = app.viewports[0].camera().unwrap();
        assert_eq!((view.center.x, view.center.y, view.zoom), (12.0, 34.0, 2.5));
    }

    #[test]
    fn session_round_trips_viewports() {
        let mut app = App::default();
        app.split_view();
        let text = ron::to_string(&app.session()).unwrap();
        let mut restored = App::default();
        restored.restore(ron::from_str(&text).unwrap());
        assert_eq!(restored.viewports.len(), 2);
        assert_eq!(restored.active_viewport, 1);
    }

    fn keys(app: &App) -> Vec<&'static str> {
        app.hints().into_iter().map(|(k, _)| k).collect()
    }

    #[test]
    fn sewing_picks_spans_on_internal_lines() {
        use crate::model::{InternalLine, Point};
        let mut piece = Piece::new("front");
        piece.points = [(0.0, 0.0), (200.0, 0.0), (200.0, 200.0), (0.0, 200.0)].map(|(x, y)| Point::turn(Vec2::new(x, y))).to_vec();
        piece.closed = true;
        // A dart leg from the hem up to (100, 120).
        piece.internals.push(InternalLine::new(vec![Point::turn(Vec2::new(80.0, 0.0)), Point::turn(Vec2::new(100.0, 120.0))]));
        let mut app = App { tool: Tool::Sew, ..App::default() };
        app.pattern.pieces = vec![piece];
        app.pattern.assign_piece_ids();
        let id = app.pattern.pieces[0].internals[0].id;
        let proj = Projection { view: View::default(), rect: Rect::from_min_size(Pos2::ZERO, egui::vec2(800.0, 600.0)) };
        let at = |x: f64, y: f64| proj.to_screen(Vec2::new(x, y));
        // Partway up the line, it's the line that's picked.
        let mid = app.pick_sew_pos(proj, at(90.0, 60.0)).unwrap();
        assert_eq!((mid.piece, mid.line), (0, Some(id)));
        // Starting where the line meets the hem picks the outline, but an
        // edge from there up the line runs along the line.
        let foot = app.pick_sew_pos(proj, at(80.0, 0.0)).unwrap();
        app.sew = SewState::FirstStart(foot);
        let (span, _) = app.pending_span(proj, at(100.0, 120.0), true).unwrap();
        assert_eq!(span.line, Some(id));
        assert!((span.length(&app.pattern.pieces) - Vec2::new(20.0, 120.0).length()).abs() < 1e-6);
        // Along the hem, it's the outline.
        let (span, _) = app.pending_span(proj, at(150.0, 0.0), true).unwrap();
        assert_eq!(span.line, None);
    }

    #[test]
    fn hints_follow_the_sewing_steps() {
        let mut app = App { tool: Tool::Sew, ..App::default() };
        assert_eq!(app.hints()[0].1, "Start of first edge");
        let at = OutlinePos::new(0, 0.0);
        app.sew = SewState::FirstStart(SewPos { piece: 0, line: None, at });
        assert_eq!(keys(&app), ["Click", "Esc", "Ctrl K"]);
        let a = EdgeSpan { line: None, piece: 0, start: at, end: OutlinePos::new(1, 0.0), forward: true };
        app.sew = SewState::SecondStart(a, SewPos { piece: 1, line: None, at });
        assert_eq!(keys(&app), ["Click", "Alt", "Esc", "Ctrl K"]);
        // Alt only bypasses the length snap, so it isn't offered without it.
        app.settings.snap_match = false;
        assert_eq!(keys(&app), ["Click", "Esc", "Ctrl K"]);
    }

    #[test]
    fn hints_while_typing_a_length() {
        let mut app = App { tool: Tool::Select, ..App::default() };
        app.selected_segments = vec![(0, 0)];
        assert_eq!(keys(&app)[0], "0–9");
        app.length_input = "3 1/2".into();
        assert_eq!(app.hints(), [("Enter", "Set length"), ("Backspace", "Delete digit"), ("Esc", "Cancel")]);
    }

    #[test]
    fn close_view_keeps_one() {
        let mut app = App::default();
        app.split_view();
        app.close_view();
        app.close_view();
        assert_eq!(app.viewports.len(), 1);
        assert_eq!(app.active_viewport, 0);
    }
}
