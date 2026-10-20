//! Edit modes: pattern mode edits outlines and points; sewing mode edits
//! seams, with its own tools, seams drawn bold and the pieces dimmed. The
//! seam selection tool picks seams by their lines and badges.

use super::*;

/// What the canvas edits: outlines, or seams.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Mode {
    Pattern,
    Sewing,
}

impl Mode {
    pub const ALL: [Mode; 2] = [Mode::Pattern, Mode::Sewing];

    pub fn name(self) -> &'static str {
        match self {
            Mode::Pattern => "Pattern",
            Mode::Sewing => "Sewing",
        }
    }

    pub fn tools(self) -> &'static [Tool] {
        match self {
            Mode::Pattern => &[Tool::Select, Tool::Draw, Tool::Line, Tool::Dart, Tool::AddPoint, Tool::Curve],
            Mode::Sewing => &[Tool::SelectSeam, Tool::Sew, Tool::SewMany],
        }
    }
}

/// How near (points) a click must be to a seam's line to pick it.
const SEAM_REACH: f32 = 8.0;
/// Fractions along a seam edge tested against a selection rectangle.
const RECT_SAMPLES: usize = 16;

impl App {
    pub(super) fn mode(&self) -> Mode {
        self.tool.mode()
    }

    /// Switch modes, back to the tool last used in the other one.
    pub(super) fn set_mode(&mut self, mode: Mode) {
        if mode != self.mode() {
            let tool = match mode {
                Mode::Pattern => self.pattern_tool,
                Mode::Sewing => self.sewing_tool,
            };
            self.set_tool(tool);
        }
    }

    pub(super) fn toggle_mode(&mut self) {
        self.set_mode(match self.mode() {
            Mode::Pattern => Mode::Sewing,
            Mode::Sewing => Mode::Pattern,
        });
    }

    /// Both edges of seam `i` as screen polylines.
    fn seam_lines(&self, proj: Projection, i: usize) -> [Vec<Pos2>; 2] {
        self.pattern.seams[i].spans().map(|s| s.polyline(&self.pattern.pieces).into_iter().map(|p| proj.to_screen(p)).collect())
    }

    /// The seam whose edge or badge is nearest `screen`, within reach.
    pub(super) fn pick_seam(&self, proj: Projection, screen: Pos2) -> Option<usize> {
        let mut best: Option<(f32, usize)> = None;
        for i in 0..self.pattern.seams.len() {
            let spans = self.pattern.seams[i].spans();
            for (span, line) in spans.iter().zip(self.seam_lines(proj, i)) {
                if line.len() < 2 {
                    continue;
                }
                let along = line.windows(2).map(|w| distance_to_segment(screen, w[0], w[1])).fold(f32::MAX, f32::min);
                let badge = self.badge_pos(proj, span.piece, &line).distance(screen) - 4.0;
                let d = along.min(badge);
                if d <= SEAM_REACH && best.is_none_or(|(b, _)| d < b) {
                    best = Some((d, i));
                }
            }
        }
        best.map(|(_, i)| i)
    }

    /// Seams with either edge passing through screen rectangle `area`.
    fn seams_in_rect(&self, proj: Projection, area: Rect) -> Vec<usize> {
        (0..self.pattern.seams.len())
            .filter(|&i| {
                self.seam_lines(proj, i).iter().any(|line| {
                    let pts: Vec<Vec2> = line.iter().map(|p| Vec2::new(f64::from(p.x), f64::from(p.y))).collect();
                    (0..=RECT_SAMPLES).any(|k| {
                        let p = point_at_fraction(&pts, k as f64 / RECT_SAMPLES as f64);
                        area.contains(Pos2::new(p.x as f32, p.y as f32))
                    })
                })
            })
            .collect()
    }

    /// The seam selection tool: click a seam (Shift for several), or drag a
    /// rectangle across seams.
    pub(super) fn select_seam_tool(&mut self, vi: usize, response: &egui::Response, proj: Projection) {
        let shift = response.ctx.input(|i| i.modifiers.shift);
        if response.drag_started_by(PointerButton::Primary)
            && let Some(pos) = response.interact_pointer_pos()
        {
            self.dragging = Some(Drag::Marquee { viewport: vi, start: pos, end: pos, additive: shift });
        }
        if response.dragged_by(PointerButton::Primary)
            && let (Some(pos), Some(Drag::Marquee { end, .. })) = (response.interact_pointer_pos(), &mut self.dragging)
        {
            *end = pos;
        }
        if response.drag_stopped() {
            if let Some(Drag::Marquee { start, end, additive, .. }) = self.dragging.take() {
                let inside = self.seams_in_rect(proj, Rect::from_two_pos(start, end));
                let mut seams = if additive { std::mem::take(&mut self.selected_seams) } else { Vec::new() };
                seams.extend(inside.into_iter().filter(|i| !seams.contains(i)).collect::<Vec<_>>());
                self.clear_selection();
                self.selected_seams = seams;
            }
            self.dragging = None;
        }
        if response.clicked_by(PointerButton::Primary)
            && let Some(pos) = response.interact_pointer_pos()
        {
            match self.pick_seam(proj, pos) {
                Some(i) => self.select_seam(i, shift),
                None if !shift => self.clear_selection(),
                None => {}
            }
        }
    }

    /// Seams with an edge along segment `seg` of piece `pi`.
    pub(super) fn seams_on_segment(&self, pi: usize, seg: usize) -> Vec<usize> {
        let n = self.pattern.pieces[pi].segment_count();
        (self.pattern.seams.iter().enumerate())
            .filter(|(_, seam)| seam.spans().iter().any(|s| s.on_outline_of(pi) && s.covers_segment(n, seg)))
            .map(|(i, _)| i)
            .collect()
    }

    /// Mode switch, Pattern | Sewing, at the left of the tool dock.
    pub(super) fn mode_switch(&mut self, ui: &mut egui::Ui) {
        let names: Vec<&str> = Mode::ALL.iter().map(|m| m.name()).collect();
        let chosen = Mode::ALL.iter().position(|&m| m == self.mode());
        let resp = ui.scope(|ui| widgets::segmented(ui, &names, chosen));
        resp.response.on_hover_text("Edit outlines and points, or seams (Tab)");
        if let Some(i) = resp.inner {
            self.set_mode(Mode::ALL[i]);
        }
    }
}

/// Distance from `p` to the segment `a`–`b`.
fn distance_to_segment(p: Pos2, a: Pos2, b: Pos2) -> f32 {
    let ab = b - a;
    let t = ((p - a).dot(ab) / ab.length_sq().max(1e-6)).clamp(0.0, 1.0);
    p.distance(a + ab * t)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Point;

    /// Two 100 mm squares, the first's right side sewn to the second's
    /// left, and the first's top to the second's top.
    fn app() -> (App, Projection) {
        let square = |x: f64| {
            let mut p = Piece::new("sq");
            for (px, py) in [(0.0, 0.0), (100.0, 0.0), (100.0, 100.0), (0.0, 100.0)] {
                p.points.push(Point::turn(Vec2::new(x + px, py)));
            }
            p.closed = true;
            p
        };
        let seg = |piece: usize, seg: usize| EdgeSpan {
            piece,
            line: None,
            start: OutlinePos::new(seg, 0.0),
            end: OutlinePos::new(seg, 1.0),
            forward: true,
        };
        let mut app = App::default();
        app.pattern.pieces = vec![square(0.0), square(300.0)];
        app.pattern.seams = vec![Seam { a: seg(0, 1), b: seg(1, 3).reversed() }, Seam { a: seg(0, 2), b: seg(1, 2) }];
        let proj = Projection { view: View::default(), rect: Rect::from_min_size(Pos2::ZERO, egui::vec2(800.0, 600.0)) };
        (app, proj)
    }

    #[test]
    fn modes_switch_tools_and_remember_the_last_one() {
        let (mut app, _) = app();
        assert_eq!(app.mode(), Mode::Pattern);
        app.set_tool(Tool::Curve);
        app.toggle_mode();
        assert_eq!(app.tool, Tool::SelectSeam);
        app.set_tool(Tool::SewMany);
        app.toggle_mode();
        assert_eq!(app.tool, Tool::Curve);
        app.toggle_mode();
        assert_eq!(app.tool, Tool::SewMany);
        // A sewing tool's shortcut switches mode with it.
        app.set_tool(Tool::Select);
        app.set_tool(Tool::Sew);
        assert_eq!(app.mode(), Mode::Sewing);
    }

    #[test]
    fn seams_are_picked_by_their_lines_and_rectangles() {
        let (app, proj) = app();
        let at = |x: f64, y: f64| proj.to_screen(Vec2::new(x, y));
        assert_eq!(app.pick_seam(proj, at(100.0, 50.0)), Some(0));
        assert_eq!(app.pick_seam(proj, at(350.0, 100.0)), Some(1));
        assert_eq!(app.pick_seam(proj, at(50.0, 50.0)), None);
        let area = Rect::from_two_pos(at(80.0, 40.0), at(120.0, 60.0));
        assert_eq!(app.seams_in_rect(proj, area), [0]);
        let area = Rect::from_two_pos(at(-10.0, -10.0), at(500.0, 110.0));
        assert_eq!(app.seams_in_rect(proj, area), [0, 1]);
        assert_eq!(app.seams_on_segment(0, 2), [1]);
        assert_eq!(app.seams_on_segment(1, 3), [0]);
        assert!(app.seams_on_segment(0, 0).is_empty());
    }

    #[test]
    fn shift_adds_seams_and_delete_removes_them_all() {
        let (mut app, _) = app();
        app.select_seam(0, false);
        app.select_seam(1, true);
        assert_eq!(app.selected_seams, [0, 1]);
        app.select_seam(0, true);
        assert_eq!(app.selected_seams, [1]);
        app.select_seam(0, true);
        app.delete_selection();
        assert!(app.pattern.seams.is_empty() && app.selected_seams.is_empty());
        app.undo();
        assert_eq!(app.pattern.seams.len(), 2);
    }
}
