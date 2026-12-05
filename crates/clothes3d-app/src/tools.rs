//! The pattern tools (drawing pieces and internal lines, inserting points,
//! adding darts, bending edges), their previews, typed lengths, and the
//! history every edit goes through. The sewing tools are in [`crate::sew`]
//! and [`crate::walk`].

use clothes3d_core::annotate::{About, Annotation, SpotName, Tone};
use clothes3d_core::curves::CurveEdit;
use clothes3d_core::model::{InternalLine, Pattern, Piece, Point, PointKind, Polycurve, Vec2};
use clothes3d_core::sewing::{OutlinePos, polyline_length};
use rune::{LineCap, Shape};

use crate::State;
use crate::edit::{PICK, PointRef, Selection, distance, pick_internal, pick_outline, pick_point, snap};
use crate::plan::{Plan, piece_at};
use crate::theme;

const UNDO_LIMIT: usize = 100;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Select,
    Curve,
    Draw,
    AddPoint,
    Line,
    Dart,
    Notch,
    DrillHole,
    SelectSeam,
    Sew,
    SewMany,
    Walk,
}

impl Tool {
    pub const PATTERN: [Tool; 8] = [Tool::Select, Tool::Curve, Tool::Draw, Tool::AddPoint, Tool::Line, Tool::Dart, Tool::Notch, Tool::DrillHole];
    pub const SEWING: [Tool; 4] = [Tool::SelectSeam, Tool::Sew, Tool::SewMany, Tool::Walk];

    pub fn sewing(self) -> bool {
        Tool::SEWING.contains(&self)
    }

    pub fn label(self) -> &'static str {
        match self {
            Tool::Select => "Select",
            Tool::Curve => "Curve",
            Tool::Draw => "Draw",
            Tool::AddPoint => "Add point",
            Tool::Line => "Line",
            Tool::Dart => "Dart",
            Tool::Notch => "Notch",
            Tool::DrillHole => "Drill hole",
            Tool::SelectSeam => "Seams",
            Tool::Sew => "Sew",
            Tool::SewMany => "Sew M:N",
            Tool::Walk => "Walk",
        }
    }

    /// The key that picks the tool (Select and the seam selector share V:
    /// it picks whichever belongs to the current mode).
    pub fn shortcut(self) -> &'static str {
        match self {
            Tool::Select | Tool::SelectSeam => "v",
            Tool::Curve => "e",
            Tool::Draw => "p",
            Tool::AddPoint => "a",
            Tool::Line => "i",
            Tool::Dart => "t",
            Tool::Notch => "n",
            Tool::DrillHole => "d",
            Tool::Sew => "s",
            Tool::SewMany => "m",
            Tool::Walk => "w",
        }
    }

    /// Key for element ids: unique where `shortcut` isn't.
    pub fn id(self) -> &'static str {
        match self {
            Tool::SelectSeam => "seams",
            t => t.shortcut(),
        }
    }

    /// What to do next, for the status bar.
    pub fn hint(self, s: &State) -> &'static str {
        match self {
            Tool::Select if s.sel.single_segment().is_some() => "Type a length and Enter to resize the edge · drag to move the piece · Shift adds",
            Tool::Select => "Drag points, handles or pieces · double-click an edge to add a point, a point to toggle smooth · Ctrl+drag selects",
            Tool::Curve => "Drag an edge to bend it · double-click it to straighten · drag handles to shape (Alt breaks a smooth point)",
            Tool::Draw if s.drawing.is_some() => "Click or type a length + Enter · click the first point or Enter to close · Esc leaves it open",
            Tool::Draw => "Click to place the first point · click the end of an open line to continue it",
            Tool::Line if s.drawing.is_some() => "Click or type a length + Enter · click the first point to close · Enter or Esc ends the line",
            Tool::Line => "Click on a piece to start a line inside it · double-click for a drill hole",
            Tool::AddPoint => "Click an outline or internal line to insert a point",
            Tool::Dart if s.dart.is_some() => "Click the dart's tip · type a width + Enter · Esc cancels",
            Tool::Dart => "Click a closed piece's outline where the dart opens",
            Tool::Notch => "Click an outline to notch it; where it's sewn, the matching notch goes on too · click a notch to pick it",
            Tool::DrillHole => "Click inside a piece to mark a drill hole",
            Tool::SelectSeam => "Click a seam to select it (Shift adds) · drag a box across seams · Del removes",
            Tool::Sew => crate::sew::hint(s),
            Tool::SewMany => crate::sew::many_hint(s),
            Tool::Walk => crate::walk::hint(s),
        }
    }
}

/// Tools that share a toolbar button. The button shows the one used last;
/// its menu lists them all. A tool's key picks it straight away.
pub struct Family {
    pub id: &'static str,
    pub label: &'static str,
    pub tools: &'static [Tool],
}

impl Family {
    pub const PATTERN: &'static [Family] = &[
        Family { id: "select", label: "Select", tools: &[Tool::Select] },
        Family { id: "pen", label: "Pen", tools: &[Tool::Draw] },
        Family { id: "points", label: "Points", tools: &[Tool::AddPoint] },
        Family { id: "lines", label: "Lines", tools: &[Tool::Line, Tool::Curve] },
        Family { id: "darts", label: "Darts", tools: &[Tool::Dart] },
        Family { id: "marks", label: "Marks", tools: &[Tool::Notch, Tool::DrillHole] },
    ];
    pub const SEWING: &'static [Family] = &[
        Family { id: "seams", label: "Seams", tools: &[Tool::SelectSeam] },
        Family { id: "sew", label: "Sew", tools: &[Tool::Sew, Tool::SewMany, Tool::Walk] },
    ];

    /// The families of the current mode's toolbar.
    pub fn of_mode(sewing: bool) -> &'static [Family] {
        if sewing { Self::SEWING } else { Self::PATTERN }
    }

    /// The tool the button shows: the active one if it's here, else the
    /// one used last, else the first.
    pub fn shown(&self, s: &State) -> Tool {
        if self.tools.contains(&s.tool) {
            return s.tool;
        }
        s.recent.iter().copied().find(|t| self.tools.contains(t)).unwrap_or(self.tools[0])
    }
}

/// The path being drawn: a piece's outline (`line: None`) or one of its internal lines.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Drawing {
    pub piece: usize,
    pub line: Option<usize>,
}

impl Drawing {
    pub fn path(self, pattern: &Pattern) -> &dyn Polycurve {
        PointRef { piece: self.piece, line: self.line, point: 0 }.path(pattern)
    }

    fn last(self, pattern: &Pattern) -> PointRef {
        PointRef { piece: self.piece, line: self.line, point: self.path(pattern).points().len() - 1 }
    }
}

#[derive(Default)]
pub struct History {
    undo: Vec<Pattern>,
    redo: Vec<Pattern>,
}

impl History {
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }
}

impl State {
    /// Snapshot the pattern before changing it.
    pub fn checkpoint(&mut self) {
        let h = &mut self.history;
        h.undo.push(self.pattern.clone());
        if h.undo.len() > UNDO_LIMIT {
            h.undo.remove(0);
        }
        h.redo.clear();
    }

    /// Drop the last snapshot if nothing changed since (a click that moved nothing).
    pub fn drop_unchanged_checkpoint(&mut self) {
        if self.history.undo.last() == Some(&self.pattern) {
            self.history.undo.pop();
        }
    }

    /// Forget the last snapshot: the edit it was taken for failed.
    pub fn abandon_checkpoint(&mut self) {
        self.history.undo.pop();
    }

    pub fn undo(&mut self) {
        if let Some(prev) = self.history.undo.pop() {
            self.history.redo.push(std::mem::replace(&mut self.pattern, prev));
            self.after_history();
        }
    }

    pub fn redo(&mut self) {
        if let Some(next) = self.history.redo.pop() {
            self.history.undo.push(std::mem::replace(&mut self.pattern, next));
            self.after_history();
        }
    }

    pub fn after_history(&mut self) {
        self.synced = self.pattern.clone();
        (self.drawing, self.dart, self.drag, self.snapped) = (None, None, None, None);
        self.sew = Default::default();
        self.sew_many = Default::default();
        self.walk = None;
        self.sel.validate(&self.pattern);
        self.send_pattern();
    }

    pub fn set_tool(&mut self, tool: Tool) {
        if tool != self.tool {
            self.finish_drawing(false);
        }
        self.tool = tool;
        self.recent.retain(|&t| t != tool);
        self.recent.insert(0, tool);
        self.family_menu = None;
        self.dart = None;
        self.typed.clear();
        self.sew = Default::default();
        self.sew_many = Default::default();
        if tool != Tool::Walk {
            self.walk = None;
        }
    }

    /// End the path being drawn, closing it if asked and it has 3+ points;
    /// one with a single point is discarded.
    pub fn finish_drawing(&mut self, close: bool) {
        let Some(d) = self.drawing.take() else { return };
        let n = d.path(&self.pattern).points().len();
        let piece = &mut self.pattern.pieces[d.piece];
        if n < 2 {
            match d.line {
                Some(li) => drop(piece.internals.remove(li)),
                None => self.pattern.remove_piece(d.piece),
            }
            self.sel.clear();
        } else if close && n >= 3 {
            match d.line {
                Some(li) => piece.internals[li].closed = true,
                None => piece.closed = true,
            }
            self.message(if d.line.is_some() { "Line closed" } else { "Piece closed" });
        }
        self.send_pattern();
    }

    /// Whether typed digits go to [`State::typed`]: a length for the next
    /// point, the dart's width, or the selected edge.
    pub fn takes_length(&self) -> bool {
        match self.tool {
            Tool::Draw | Tool::Line => self.drawing.is_some(),
            Tool::Dart => self.dart.is_some(),
            Tool::Select | Tool::Curve => self.sel.single_segment().is_some(),
            _ => false,
        }
    }

    /// Apply the typed length.
    pub fn apply_typed(&mut self) {
        let text = std::mem::take(&mut self.typed);
        let Some(len) = self.settings.units.parse(&text).filter(|l| *l > 0.0) else {
            self.message(format!("Not a length: {text}"));
            return;
        };
        let u = self.settings.lengths();
        if self.tool == Tool::Dart {
            self.settings.dart_width = len;
            self.message(format!("Darts are now {} wide", u.format(len)));
            return;
        }
        if let Some((pi, seg)) = self.sel.single_segment().filter(|_| self.drawing.is_none()) {
            self.checkpoint();
            if !self.pattern.pieces[pi].set_segment_length(seg, len, self.settings.length_moves_start) {
                self.abandon_checkpoint();
                self.message("Can't set the length of a zero-length segment");
            }
            self.send_pattern();
            return;
        }
        let Some(d) = self.drawing else { return };
        let pts = d.path(&self.pattern).points();
        let last = pts[pts.len() - 1].pos;
        // Toward the pointer; else on along the previous segment, else +X.
        let toward = self.pointer.map(|(pane, at)| self.plan(pane).to_world(at) - last);
        let previous = (pts.len() >= 2).then(|| last - pts[pts.len() - 2].pos);
        let dir = [toward, previous].into_iter().flatten().find(|d| d.length() > 1e-9).unwrap_or(Vec2::new(1.0, 0.0));
        self.checkpoint();
        PointRef { piece: d.piece, line: d.line, point: 0 }.path_mut(&mut self.pattern).points_mut().push(Point::turn(last + dir * (len / dir.length())));
        let r = d.last(&self.pattern);
        self.sel.select_point(r, false);
        self.send_pattern();
    }
}

/// Where a dart opens for a click at `at`: a point under it, else the
/// outline spot there (snapping to a notch or an edge's middle).
fn dart_spot(pattern: &Pattern, plan: Plan, at: [f32; 2]) -> Option<(usize, OutlinePos, Option<SpotName>)> {
    if let Some(r) = pick_point(pattern, plan, at, None).filter(|r| r.line.is_none()) {
        let piece = &pattern.pieces[r.piece];
        let name = if piece.points[r.point].kind == PointKind::Turn { SpotName::Corner } else { SpotName::SmoothPoint };
        return Some((r.piece, piece.point_pos(r.point), Some(name)));
    }
    outline_spot(pattern, plan, at)
}

fn near(plan: Plan, p: Vec2, at: [f32; 2]) -> bool {
    distance(plan.to_screen(p), at) <= PICK
}

/// A press with a drawing or marking tool.
pub fn press(s: &mut State, plan: Plan, at: [f32; 2], clicks: u32) {
    s.typed.clear();
    // A spot the tool can't use: say why rather than act.
    if let Some(note) = hover_note(s, plan, at).filter(Annotation::blocks) {
        s.message(note.text);
        return;
    }
    match s.tool {
        Tool::Draw => draw_click(s, plan, at),
        Tool::Line => line_click(s, plan, at, clicks),
        Tool::AddPoint => drop(add_point(s, plan, at)),
        Tool::Dart => dart_click(s, plan, at),
        Tool::Notch => notch_click(s, plan, at),
        Tool::DrillHole => hole_click(s, plan, at),
        _ => {}
    }
}

/// How far (mm) a click reaches to snap onto a named spot.
fn reach(plan: Plan) -> f64 {
    f64::from(PICK) / plan.zoom
}

/// The outline spot a click at `at` lands on: `(piece, position, name)`.
fn outline_spot(pattern: &Pattern, plan: Plan, at: [f32; 2]) -> Option<(usize, OutlinePos, Option<SpotName>)> {
    let (pi, seg, t, _) = pick_outline(pattern, plan, at)?;
    let (pos, name) = pattern.pieces[pi].snap_spot(OutlinePos::new(seg, t), reach(plan));
    Some((pi, pos, name))
}

/// What a click with the active tool at `at` would do, as an annotation:
/// the spot it lands on, a measurement, or why it can't go there (a click
/// there then says so instead of acting).
pub fn hover_note(s: &State, plan: Plan, at: [f32; 2]) -> Option<Annotation> {
    let p = &s.pattern;
    let u = s.settings.lengths();
    match s.tool {
        Tool::Notch => {
            let (pi, pos, name) = outline_spot(p, plan, at)?;
            let piece = &p.pieces[pi];
            let text = match name {
                Some(SpotName::Notch) => "Notch · click to pick it".to_string(),
                Some(n) => n.label().to_string(),
                None => format!("{} along", u.format(polyline_length(&piece.walk(OutlinePos::new(pos.seg, 0.0), pos)))),
            };
            Some(Annotation::new(Tone::Neutral, piece.eval_pos(pos), text, About::Spot))
        }
        Tool::Dart => match s.dart {
            None => {
                let (pi, pos, name) = dart_spot(p, plan, at)?;
                let w = s.settings.dart_width;
                let there = p.pieces[pi].eval_pos(pos);
                Some(match p.dart_check(pi, pos, w, None) {
                    Err(why) => Annotation::invalid(there, why),
                    Ok(_) => Annotation::new(Tone::Neutral, there, name.map_or_else(|| format!("{} wide", u.format(w)), |n| n.label().to_string()), About::Spot),
                })
            }
            Some((pi, start)) => {
                let tip = plan.to_world(at);
                let w = s.settings.dart_width;
                Some(match p.dart_check(pi, start, w, Some(tip)) {
                    Err(why) => Annotation::invalid(tip, why),
                    Ok(_) => {
                        let long = (tip - p.pieces[pi].eval_pos(start)).length();
                        Annotation::new(Tone::Neutral, tip, format!("{} long · {} wide", u.format(long), u.format(w)), About::Spot)
                    }
                })
            }
        },
        Tool::DrillHole => {
            let w = plan.to_world(at);
            piece_at(p, w).map(|_| Annotation::new(Tone::Neutral, w, "Drill hole", About::Spot))
        }
        Tool::Sew | Tool::SewMany | Tool::Walk => crate::sew::readout(s, plan, at).map(|(text, tone)| Annotation::new(tone, plan.to_world(at), text, About::Spot)),
        _ => None,
    }
}

/// A click with the Notch tool: on a notch, pick it; elsewhere on an
/// outline, notch it and wherever it is sewn to.
fn notch_click(s: &mut State, plan: Plan, at: [f32; 2]) {
    let Some((pi, pos, name)) = outline_spot(&s.pattern, plan, at) else {
        s.message("Click a piece's outline to notch it");
        return;
    };
    let piece = &s.pattern.pieces[pi];
    if name == Some(SpotName::Notch)
        && let Some(i) = piece.notch_near(piece.eval_pos(pos), None)
    {
        s.sel.select_notch(pi, i);
        return;
    }
    s.checkpoint();
    let added = s.pattern.add_notch(pi, pos);
    let (_, i) = added[0];
    s.sel.select_notch(pi, i);
    let names: Vec<String> = added[1..].iter().map(|&(pj, _)| s.pattern.pieces[pj].name.clone()).collect();
    s.message(if names.is_empty() { "Notch added".to_string() } else { format!("Notch added, with its match on {}", names.join(", ")) });
    s.send_pattern();
}

/// A click with the Drill hole tool: a hole where it lands, inside a piece.
fn hole_click(s: &mut State, plan: Plan, at: [f32; 2]) {
    let w = snap(s, plan, at, &[], false).0;
    let Some(pi) = piece_at(&s.pattern, w).or_else(|| piece_at(&s.pattern, plan.to_world(at))) else {
        s.message("Click inside a piece to mark a drill hole");
        return;
    };
    s.checkpoint();
    let holes = &mut s.pattern.pieces[pi].drill_holes;
    holes.push(w);
    let h = holes.len() - 1;
    s.sel.select_hole(pi, h);
    s.message("Drill hole added");
    s.send_pattern();
}

/// Insert a point on the outline or internal line under `at`.
fn add_point(s: &mut State, plan: Plan, at: [f32; 2]) -> bool {
    if let Some((pi, seg, t, _)) = pick_outline(&s.pattern, plan, at) {
        s.checkpoint();
        let point = s.pattern.insert_point(pi, seg, t);
        s.sel.select_point(PointRef { piece: pi, line: None, point }, false);
    } else if let Some((pi, li, seg, t)) = pick_internal(&s.pattern, plan, at) {
        s.checkpoint();
        let point = s.pattern.insert_line_point(pi, li, seg, t);
        s.sel.select_point(PointRef { piece: pi, line: Some(li), point }, false);
    } else {
        return false;
    }
    s.send_pattern();
    true
}

/// A double-click with Select or Curve. Select: on a point, toggle it
/// smooth; on an edge or line, insert a point. Curve: straighten the edge.
pub fn double_click(s: &mut State, plan: Plan, at: [f32; 2]) {
    if s.tool == crate::tools::Tool::Curve {
        if let Some((pi, seg, ..)) = pick_outline(&s.pattern, plan, at) {
            s.checkpoint();
            s.pattern.pieces[pi].straighten_segment(seg);
            s.sel.select_segment(pi, seg, false);
            s.edited();
        } else if let Some((pi, li, seg, _)) = pick_internal(&s.pattern, plan, at) {
            s.checkpoint();
            s.pattern.pieces[pi].internals[li].straighten_segment(seg);
            s.sel.select_line(pi, li);
            s.edited();
        }
        return;
    }
    if let Some(r) = pick_point(&s.pattern, plan, at, None) {
        s.sel.select_point(r, false);
        s.toggle_kind();
    } else {
        add_point(s, plan, at);
    }
}

fn draw_click(s: &mut State, plan: Plan, at: [f32; 2]) {
    let hit = pick_point(&s.pattern, plan, at, None);
    if let Some(d) = s.drawing {
        let piece = &s.pattern.pieces[d.piece];
        // Clicking the first point closes the piece.
        if piece.points.len() >= 3 && near(plan, piece.points[0].pos, at) {
            s.checkpoint();
            s.finish_drawing(true);
            return;
        }
        let last = d.last(&s.pattern);
        match hit {
            Some(r) if r == last => return,
            // The end of another open outline: join the two; the existing one keeps its name.
            Some(r) if r.piece != d.piece && r.line.is_none() && s.pattern.pieces[r.piece].is_open_end(r.point) => {
                s.checkpoint();
                s.drawing = None;
                if let Some(joined) = s.pattern.join_ends((r.piece, r.point), (d.piece, last.point)) {
                    s.sel = Selection::piece(joined);
                    s.message("Lines joined");
                }
                s.send_pattern();
                return;
            }
            _ => {}
        }
    } else if let Some(r) = hit
        && r.line.is_none()
        && s.pattern.pieces[r.piece].is_open_end(r.point)
    {
        // The end of an open outline: continue drawing from it.
        s.checkpoint();
        s.pattern.unlink(r.piece);
        if r.point == 0 {
            s.pattern.reverse_open(r.piece);
        }
        let d = Drawing { piece: r.piece, line: None };
        s.drawing = Some(d);
        s.sel.select_point(d.last(&s.pattern), false);
        s.message(format!("Continuing {}", s.pattern.pieces[r.piece].name));
        return;
    }
    let w = snap(s, plan, at, &[], false).0;
    s.checkpoint();
    let d = *s.drawing.get_or_insert_with(|| {
        let n = s.pattern.pieces.len() + 1;
        s.pattern.pieces.push(Piece::new(format!("Piece {n}")));
        Drawing { piece: s.pattern.pieces.len() - 1, line: None }
    });
    s.pattern.pieces[d.piece].points.push(Point::turn(w));
    s.sel.select_point(d.last(&s.pattern), false);
    s.send_pattern();
}

fn line_click(s: &mut State, plan: Plan, at: [f32; 2], clicks: u32) {
    // A double-click on a line just started makes it a drill hole instead.
    if clicks >= 2
        && let Some(d) = s.drawing
        && let [p] = d.path(&s.pattern).points()
    {
        let hole = p.pos;
        s.drawing = None;
        let piece = &mut s.pattern.pieces[d.piece];
        piece.internals.remove(d.line.expect("the line tool draws internal lines"));
        piece.drill_holes.push(hole);
        let h = piece.drill_holes.len() - 1;
        s.sel.select_hole(d.piece, h);
        s.message("Drill hole added");
        s.send_pattern();
        return;
    }
    let w = snap(s, plan, at, &[], true).0;
    let open_end = pick_point(&s.pattern, plan, at, None)
        .filter(|r| r.line.is_some_and(|li| s.pattern.pieces[r.piece].internals[li].is_open_end(r.point)));

    if let Some(d) = s.drawing {
        let drawn = d.line.expect("the line tool draws internal lines");
        let pts = d.path(&s.pattern).points();
        if pts.len() >= 3 && near(plan, pts[0].pos, at) {
            s.checkpoint();
            s.finish_drawing(true);
            return;
        }
        // The end of another line on the piece: join them; the existing one keeps its kind.
        if let Some(r) = open_end
            && r.piece == d.piece
            && let Some(li) = r.line.filter(|&li| li != drawn)
        {
            let last = pts.len() - 1;
            s.checkpoint();
            s.drawing = None;
            if let Some(joined) = s.pattern.join_line_ends(d.piece, (li, r.point), (drawn, last)) {
                s.sel.select_line(d.piece, joined);
                s.message("Lines joined");
            }
            s.send_pattern();
            return;
        }
        if pts.last().is_some_and(|p| (p.pos - w).length() < 1e-9) {
            return;
        }
        s.checkpoint();
        s.pattern.pieces[d.piece].internals[drawn].points.push(Point::turn(w));
        s.sel.select_point(d.last(&s.pattern), false);
        s.send_pattern();
        return;
    }
    if let Some(r) = open_end {
        let li = r.line.unwrap();
        s.checkpoint();
        if r.point == 0 {
            s.pattern.reverse_line(r.piece, li);
        }
        let d = Drawing { piece: r.piece, line: Some(li) };
        s.drawing = Some(d);
        s.sel.select_point(d.last(&s.pattern), false);
        s.message("Continuing the line");
        return;
    }
    let pi = pick_point(&s.pattern, plan, at, None).map(|r| r.piece)
        .or_else(|| pick_outline(&s.pattern, plan, at).map(|o| o.0))
        .or_else(|| piece_at(&s.pattern, plan.to_world(at)));
    let Some(pi) = pi else {
        s.message("Click on a piece to start an internal line");
        return;
    };
    s.checkpoint();
    let lines = &mut s.pattern.pieces[pi].internals;
    lines.push(InternalLine::new(vec![Point::turn(w)]));
    let d = Drawing { piece: pi, line: Some(lines.len() - 1) };
    s.drawing = Some(d);
    s.sel.select_point(d.last(&s.pattern), false);
}

fn dart_click(s: &mut State, plan: Plan, at: [f32; 2]) {
    let Some((pi, start)) = s.dart else {
        match dart_spot(&s.pattern, plan, at) {
            Some((pi, pos, _)) => s.dart = Some((pi, pos)),
            None => s.message("Click a piece's outline where the dart opens"),
        }
        return;
    };
    s.checkpoint();
    let width = s.settings.dart_width;
    match s.pattern.add_dart(pi, start, plan.to_world(at), width) {
        Ok([leg, _]) => {
            s.dart = None;
            s.sel.select_line(pi, leg);
            s.message(format!("Dart added, {} wide; its legs are sewn together", s.settings.lengths().format(width)));
            s.send_pattern();
        }
        // Too close to a corner, or a tip outside the piece: try another tip.
        Err(e) => {
            s.abandon_checkpoint();
            s.message(e);
        }
    }
}

/// After dragging point `r` on its own: if it's the end of an open line and
/// was dropped onto another open end, join the two, closing the line if
/// both ends are its own.
pub fn join_dropped_end(s: &mut State, r: PointRef) {
    let at = r.get(&s.pattern).pos;
    let same = |p: Vec2| (p - at).length() < 1e-6;
    if let Some(li) = r.line {
        let lines = &s.pattern.pieces[r.piece].internals;
        if !lines[li].is_open_end(r.point) {
            return;
        }
        let target = lines.iter().enumerate().find_map(|(lj, l)| {
            (0..l.points.len()).find(|&j| (lj, j) != (li, r.point) && l.is_open_end(j) && same(l.points[j].pos)).map(|j| (lj, j))
        });
        if let Some(target) = target
            && let Some(joined) = s.pattern.join_line_ends(r.piece, target, (li, r.point))
        {
            s.sel.select_line(r.piece, joined);
            s.message(if target.0 == li { "Line closed" } else { "Lines joined" });
        }
        return;
    }
    let pieces = &s.pattern.pieces;
    if !pieces[r.piece].is_open_end(r.point) {
        return;
    }
    let target = pieces.iter().enumerate().find_map(|(pi, p)| {
        (0..p.points.len()).find(|&i| (pi, i) != (r.piece, r.point) && p.is_open_end(i) && same(p.points[i].pos)).map(|i| (pi, i))
    });
    if let Some(target) = target
        && let Some(joined) = s.pattern.join_ends((r.piece, r.point), target)
    {
        s.sel = Selection::piece(joined);
        s.message(if target.0 == r.piece { "Piece closed" } else { "Lines joined" });
    }
}

/// Whether the tool draws something that follows the pointer.
pub fn previews(s: &State) -> bool {
    !matches!(s.tool, Tool::Select | Tool::Curve | Tool::SelectSeam)
}

pub fn ring(shape: Shape, c: [f32; 2], r: f32) -> Shape {
    shape.stroke_with(circle(c, r), true, 1.5, LineCap::Round, theme::accent())
}

pub fn circle(c: [f32; 2], r: f32) -> Vec<[f32; 2]> {
    (0..16).map(|i| {
        let a = std::f32::consts::TAU * i as f32 / 16.0;
        [c[0] + r * a.cos(), c[1] + r * a.sin()]
    }).collect()
}

/// The active tool's preview at the pointer in pane `pane`.
pub fn preview(s: &State, pane: usize, plan: Plan, mut shape: Shape) -> Shape {
    let Some((_, at)) = s.pointer.filter(|p| p.0 == pane) else { return shape };
    let p = &s.pattern;
    match s.tool {
        Tool::Draw | Tool::Line => {
            let cursor = plan.to_screen(snap(s, plan, at, &[], s.tool == Tool::Line).0);
            if let Some(d) = s.drawing {
                let pts = d.path(p).points();
                let last = plan.to_screen(pts[pts.len() - 1].pos);
                shape = shape.line(last, cursor, 1.0, LineCap::Round, theme::accent());
                if pts.len() >= 3 && near(plan, pts[0].pos, at) {
                    return ring(shape, plan.to_screen(pts[0].pos), 8.0);
                }
            }
            shape = ring(shape, cursor, 4.0);
        }
        Tool::AddPoint => {
            let pos = pick_outline(p, plan, at).map(|o| o.3).or_else(|| {
                pick_internal(p, plan, at).map(|(pi, li, seg, t)| p.pieces[pi].internals[li].eval_segment(seg, t))
            });
            if let Some(pos) = pos {
                shape = ring(shape, plan.to_screen(pos), 4.0);
            }
        }
        Tool::Dart => match s.dart {
            None => {
                if let Some((pi, o, _)) = dart_spot(p, plan, at).filter(|&(pi, ..)| p.pieces[pi].closed) {
                    shape = ring(shape, plan.to_screen(p.pieces[pi].eval_pos(o)), 4.0);
                }
            }
            Some((pi, o)) => {
                let piece = &p.pieces[pi];
                for forward in [false, true] {
                    if let Some(end) = piece.pos_at_distance(o, s.settings.dart_width * 0.5, forward) {
                        shape = shape.line(plan.to_screen(piece.eval_pos(end)), at, 1.0, LineCap::Round, theme::accent());
                    }
                }
                shape = ring(shape, plan.to_screen(piece.eval_pos(o)), 3.0);
            }
        },
        Tool::Notch => {
            if let Some((pi, pos, _)) = outline_spot(p, plan, at) {
                let piece = &p.pieces[pi];
                let (a, b) = piece.notch_cut(pos);
                shape = shape.line(plan.to_screen(a), plan.to_screen(b), 2.0, LineCap::Round, theme::accent());
                shape = ring(shape, plan.to_screen(piece.eval_pos(pos)), 4.0);
            }
        }
        Tool::DrillHole => {
            let c = plan.to_screen(snap(s, plan, at, &[], false).0);
            shape = ring(shape, c, 4.0);
        }
        Tool::Sew | Tool::SewMany => shape = crate::sew::preview(s, plan, at, shape),
        Tool::Walk if s.walk.is_some() => shape = crate::walk::preview(s, plan, shape),
        Tool::Walk => shape = crate::sew::preview(s, plan, at, shape),
        Tool::Select | Tool::Curve | Tool::SelectSeam => {}
    }
    // A spot the tool can't use is ringed in amber.
    if let Some(note) = hover_note(s, plan, at).filter(Annotation::blocks) {
        shape = shape.stroke_with(circle(plan.to_screen(note.at), 7.0), true, 1.5, LineCap::Round, theme::warn());
    }
    shape
}
