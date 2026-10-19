//! M:N sewing: whole edges picked on any pieces for one side, then for the
//! other, sewn together in proportion to their lengths. Edges are outline
//! segments or segments of internal lines.

use super::*;
use crate::sewing::sew_proportionally;

/// Edges picked with the M:N sewing tool: whole segments, each directed,
/// for side A and then side B.
#[derive(Clone, Debug, Default)]
pub(super) struct SewMany {
    pub a: Vec<EdgeSpan>,
    pub b: Vec<EdgeSpan>,
    /// Picking side B.
    pub on_b: bool,
}

impl SewMany {
    pub fn is_empty(&self) -> bool {
        self.a.is_empty() && self.b.is_empty()
    }

    fn side_mut(&mut self) -> &mut Vec<EdgeSpan> {
        if self.on_b { &mut self.b } else { &mut self.a }
    }
}

/// Segment `seg` of piece `piece`'s outline, or of its line `line`, as a
/// span, forward or backward.
fn segment_span(piece: usize, line: Option<u32>, seg: usize, forward: bool) -> EdgeSpan {
    let span = EdgeSpan { line, piece, start: OutlinePos::new(seg, 0.0), end: OutlinePos::new(seg, 1.0), forward: true };
    if forward { span } else { span.reversed() }
}

/// Whether `a` and `b` run along the same segment, either way.
fn same_segment(a: &EdgeSpan, b: &EdgeSpan) -> bool {
    (a.piece, a.line) == (b.piece, b.line) && (a.start.seg, a.end.seg) == (b.start.seg, b.start.seg)
}

impl App {
    /// Clicks with the M:N sewing tool pick or reverse edges.
    pub(super) fn sew_many_tool(&mut self, response: &egui::Response, proj: Projection) {
        if !response.clicked_by(PointerButton::Primary) {
            return;
        }
        let Some(pos) = response.interact_pointer_pos() else { return };
        let Some(span) = self.sew_many_pick(proj, pos) else { return };
        let other = if self.sew_many.on_b { &self.sew_many.a } else { &self.sew_many.b };
        if other.iter().any(|s| same_segment(s, &span)) {
            self.status = format!("That edge is already on side {}", if self.sew_many.on_b { "A" } else { "B" });
            return;
        }
        let side = self.sew_many.side_mut();
        match side.iter_mut().find(|s| same_segment(s, &span)) {
            Some(picked) => *picked = picked.reversed(),
            None => side.push(span),
        }
    }

    /// The edge a click at `screen` would pick: the outline or internal
    /// line segment under it, running on from the last edge picked on this
    /// side if it joins it, else starting at the end nearer the click.
    fn sew_many_pick(&self, proj: Projection, screen: Pos2) -> Option<EdgeSpan> {
        let at = self.pick_path(proj, screen)?;
        let pieces = &self.pattern.pieces;
        let (seg, t) = (at.at.seg, at.at.t);
        let span = segment_span(at.piece, at.line, seg, true);
        let side = if self.sew_many.on_b { &self.sew_many.b } else { &self.sew_many.a };
        let joins = |pos: OutlinePos| {
            side.last()
                .filter(|last| last.piece == at.piece && !same_segment(last, &span))
                .is_some_and(|last| (last.eval(pieces, last.end) - span.eval(pieces, pos)).length() < 1e-6)
        };
        let forward = if joins(OutlinePos::new(seg, 0.0)) {
            true
        } else if joins(OutlinePos::new(seg, 1.0)) {
            false
        } else {
            t < 0.5
        };
        Some(segment_span(at.piece, at.line, seg, forward))
    }

    /// Enter: on to side B, or sew.
    pub(super) fn sew_many_next(&mut self) {
        let s = &self.sew_many;
        if !s.on_b {
            if !s.a.is_empty() {
                self.sew_many.on_b = true;
            }
            return;
        }
        let seams = sew_proportionally(&self.pattern.pieces, &s.a, &s.b);
        if seams.is_empty() {
            return;
        }
        let [la, lb] = [&s.a, &s.b].map(|side| side.iter().map(|e| e.length(&self.pattern.pieces)).sum::<f64>());
        self.checkpoint();
        let first = self.pattern.seams.len();
        let count = seams.len();
        self.pattern.seams.extend(seams);
        self.clear_selection();
        self.selected_seams = vec![first];
        let u = self.settings.lengths();
        self.status = format!(
            "{count} seam{} created: {} ↔ {} (Δ {})",
            if count == 1 { "" } else { "s" },
            u.format(la),
            u.format(lb),
            u.format(la - lb)
        );
        self.sew_many = SewMany::default();
    }

    /// Where side A's length runs out along side B: along the edges picked
    /// for B, then `next` (the edge a click would add), then on round the
    /// outline or line past the last of them. `None` before side B, or if
    /// an open outline or line ends first.
    fn a_end_on_b(&self, next: Option<EdgeSpan>) -> Option<Vec2> {
        let s = &self.sew_many;
        let pieces = &self.pattern.pieces;
        if !s.on_b || s.a.is_empty() {
            return None;
        }
        let mut path = s.b.clone();
        path.extend(next.filter(|n| !s.b.iter().any(|b| same_segment(b, n))));
        let mut left: f64 = s.a.iter().map(|e| e.length(pieces)).sum();
        let along = |span: &EdgeSpan, from: OutlinePos, d: f64| {
            let at = span.path(pieces)?.pos_at_distance(from, d, span.forward)?;
            Some(span.eval(pieces, at))
        };
        for span in &path {
            let len = span.length(pieces);
            if left <= len {
                return along(span, span.start, left);
            }
            left -= len;
        }
        let last = path.last()?;
        along(last, last.end, left)
    }

    /// Backspace: drop the last edge picked    /// Backspace: drop the last edge picked, back to side A once B is empty.
    pub(super) fn sew_many_back(&mut self) {
        let s = &mut self.sew_many;
        if s.on_b && s.b.is_empty() {
            s.on_b = false;
        } else {
            s.side_mut().pop();
        }
    }

    /// The picked edges, numbered A1, A2, … and B1, …; the edge a click
    /// would pick; and once both sides have edges, the seams they'd make.
    pub(super) fn paint_sew_many(&self, painter: &egui::Painter, proj: Projection, hover: Option<Pos2>) {
        if self.tool != Tool::SewMany {
            return;
        }
        let pieces = &self.pattern.pieces;
        let s = &self.sew_many;
        let u = self.settings.lengths();
        if !s.a.is_empty() && !s.b.is_empty() {
            for seam in sew_proportionally(pieces, &s.a, &s.b) {
                self.paint_seam(painter, proj, &seam, theme::ACCENT.gamma_multiply(0.45), false, None);
            }
        }
        for (name, side, current) in [("A", &s.a, !s.on_b), ("B", &s.b, s.on_b)] {
            let color = if current { theme::ACCENT } else { theme::ACCENT.gamma_multiply(0.6) };
            for (k, span) in side.iter().enumerate() {
                let pts = self.paint_span(painter, proj, span, color, 3.0, Some(&format!("{name}{}", k + 1)));
                paint_arrowhead(painter, &pts, color);
            }
        }
        let pick = hover.and_then(|h| self.sew_many_pick(proj, h));
        if let Some(span) = pick {
            let pts = self.paint_span(painter, proj, &span, theme::ACCENT.gamma_multiply(0.5), 2.0, None);
            paint_arrowhead(painter, &pts, theme::ACCENT.gamma_multiply(0.5));
        }
        if let Some(at) = self.a_end_on_b(pick) {
            let mark = proj.to_screen(at);
            paint_match_mark(painter, mark);
            paint_label_at(painter, mark + egui::vec2(10.0, -10.0), Align2::LEFT_BOTTOM, 11.0, "A ends", theme::OK);
        }
        let Some(h) = hover else { return };
        let total = |side: &[EdgeSpan]| side.iter().map(|e| e.length(pieces)).sum::<f64>();
        let count = |n: usize| format!("{n} edge{}", if n == 1 { "" } else { "s" });
        let (text, color) = match (s.a.len(), s.b.len()) {
            (0, _) => return,
            (na, 0) => (format!("A {} · {}", count(na), u.format(total(&s.a))), theme::INK),
            (na, nb) => {
                let (la, lb) = (total(&s.a), total(&s.b));
                let ok = (la - lb).abs() <= self.settings.seam_tolerance;
                let text = format!("A {} · {}  ↔  B {} · {} · Δ {}", count(na), u.format(la), count(nb), u.format(lb), u.number(la - lb));
                (text, if ok { theme::OK } else { theme::WARN })
            }
        };
        paint_label(painter, h + egui::vec2(14.0, 14.0), &text, color);
    }
}

/// An arrowhead at the end of a screen polyline, pointing along it.
fn paint_arrowhead(painter: &egui::Painter, pts: &[Pos2], color: Color32) {
    let Some(&tip) = pts.last() else { return };
    let Some(dir) = pts.windows(2).rev().map(|w| w[1] - w[0]).find(|d| d.length() > 0.5).map(|d| d.normalized()) else {
        return;
    };
    let side = egui::vec2(-dir.y, dir.x);
    let back = tip - dir * 10.0;
    painter.add(egui::Shape::convex_polygon(vec![tip, back + side * 5.0, back - side * 5.0], color, Stroke::NONE));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Point;

    /// An app with two squares, 100 and 200 mm.
    fn app() -> App {
        let square = |x: f64, size: f64| {
            let mut p = Piece::new("sq");
            for (px, py) in [(0.0, 0.0), (size, 0.0), (size, size), (0.0, size)] {
                p.points.push(Point::turn(Vec2::new(x + px, py)));
            }
            p.closed = true;
            p
        };
        let mut app = App { tool: Tool::SewMany, ..App::default() };
        app.pattern.pieces = vec![square(0.0, 100.0), square(300.0, 200.0)];
        app
    }

    #[test]
    fn picks_start_near_the_click_and_run_on_along_a_chain() {
        let mut app = app();
        let proj = Projection { view: View::default(), rect: Rect::from_min_size(Pos2::ZERO, egui::vec2(800.0, 600.0)) };
        let at = |x: f64, y: f64| proj.to_screen(Vec2::new(x, y));
        // The bottom edge clicked near its right end runs right to left.
        let bottom = app.sew_many_pick(proj, at(80.0, 0.0)).unwrap();
        assert_eq!((bottom.piece, bottom.start.seg, bottom.forward), (0, 0, false));
        app.sew_many.a.push(bottom);
        // The left side, clicked near its top, still runs on from the
        // bottom-left corner, upwards.
        let left = app.sew_many_pick(proj, at(0.0, 90.0)).unwrap();
        assert_eq!((left.start.seg, left.forward), (3, false));
        assert_eq!(app.pattern.pieces[0].eval_pos(left.start), Vec2::new(0.0, 0.0));
        // On the other piece there's nothing to run on from.
        let other = app.sew_many_pick(proj, at(320.0, 0.0)).unwrap();
        assert_eq!((other.piece, other.forward), (1, true));
    }

    #[test]
    fn side_a_length_is_marked_along_side_b() {
        let mut app = app();
        // A: two 100 mm edges of the small square.
        app.sew_many.a = vec![segment_span(0, None, 0, true), segment_span(0, None, 1, true)];
        assert_eq!(app.a_end_on_b(None), None, "not on side B yet");
        app.sew_many.on_b = true;
        let big = &app.pattern.pieces[1];
        // Hovering the big square's bottom: 200 mm, just as long.
        let end = app.a_end_on_b(Some(segment_span(1, None, 0, true))).unwrap();
        assert!((end - big.points[1].pos).length() < 1e-6);
        // Its right side picked, walked downwards: 200 mm, ending there too.
        app.sew_many.b = vec![segment_span(1, None, 1, false)];
        let end = app.a_end_on_b(None).unwrap();
        assert!((end - app.pattern.pieces[1].points[1].pos).length() < 1e-6);
        // Half its top, walked right to left: runs on round the corner,
        // 100 mm down the left side.
        app.sew_many.b = vec![EdgeSpan { line: None, piece: 1, start: OutlinePos::new(2, 0.5), end: OutlinePos::new(2, 1.0), forward: true }];
        let end = app.a_end_on_b(None).unwrap();
        assert!((end - Vec2::new(300.0, 100.0)).length() < 1e-6, "{end:?}");
    }

    #[test]
    fn enter_moves_to_side_b_then_sews_in_proportion() {
        let mut app = app();
        app.sew_many_next();
        assert!(!app.sew_many.on_b, "nothing picked yet");
        // Two 100 mm edges of the small square to one 200 mm edge.
        app.sew_many.a = vec![segment_span(0, None, 0, true), segment_span(0, None, 1, true)];
        app.sew_many_next();
        assert!(app.sew_many.on_b);
        app.sew_many_back();
        assert!(!app.sew_many.on_b && app.sew_many.a.len() == 2, "back to A");
        app.sew_many_next();
        app.sew_many.b = vec![segment_span(1, None, 0, true)];
        app.sew_many_next();
        assert_eq!(app.pattern.seams.len(), 2);
        assert!(app.sew_many.is_empty() && !app.sew_many.on_b);
        let pieces = &app.pattern.pieces;
        for seam in &app.pattern.seams {
            let [la, lb] = seam.spans().map(|s| s.length(pieces));
            assert!((la - 100.0).abs() < 1e-6 && (lb - 100.0).abs() < 1e-6, "{la} {lb}");
        }
        // One undo takes both seams away.
        app.undo();
        assert!(app.pattern.seams.is_empty());
    }
}
