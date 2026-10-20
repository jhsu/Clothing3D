//! Pattern-making tools: the dart tool, and reshaping a piece along a line
//! from the line's inspector card (cut, lengthen or shorten, slash and
//! spread).

use super::*;

impl App {
    /// The dart tool: click the outline where the dart opens, then click its
    /// tip. The intake is the dart width setting; type a length to change it.
    pub(super) fn dart_tool(&mut self, response: &egui::Response, proj: Projection) {
        if !response.clicked_by(PointerButton::Primary) {
            return;
        }
        let Some(pos) = response.interact_pointer_pos() else { return };
        let Some((pi, at)) = self.dart else {
            let Some((pi, at)) = self.pick_dart_start(proj, pos) else {
                self.status = "Click a piece's outline where the dart opens".into();
                return;
            };
            if !self.pattern.pieces[pi].closed {
                self.status = "Darts go in closed pieces".into();
                return;
            }
            self.dart = Some((pi, at));
            return;
        };
        self.checkpoint();
        match self.pattern.add_dart(pi, at, proj.to_world(pos), self.settings.dart_width) {
            Ok([leg, _]) => {
                self.dart = None;
                self.select_line(pi, leg);
                let width = self.settings.lengths().format(self.settings.dart_width);
                self.status = format!("Dart added, {width} wide; its legs are sewn together");
            }
            Err(e) => {
                self.undo.pop();
                self.status = e.into();
            }
        }
    }

    /// Where on an outline a dart starts: a point under `screen`, else the
    /// nearest outline position.
    fn pick_dart_start(&self, proj: Projection, screen: Pos2) -> Option<(usize, OutlinePos)> {
        if let Some(r) = self.pick_point(proj, screen).filter(|r| r.line.is_none()) {
            return Some((r.piece, self.pattern.pieces[r.piece].point_pos(r.point)));
        }
        self.pick_outline(proj, screen).map(|(pi, seg, t, _)| (pi, OutlinePos::new(seg, t)))
    }

    /// The dart width being typed, else the setting.
    fn dart_width(&self) -> f64 {
        self.settings.units.parse(&self.length_input).filter(|w| *w > 0.0).unwrap_or(self.settings.dart_width)
    }

    /// The dart tool's preview: where it would start, then its legs to the cursor.
    pub(super) fn paint_dart_preview(&self, painter: &egui::Painter, proj: Projection, hover: Pos2) {
        let stroke = Stroke::new(1.0, theme::ACCENT);
        let Some((pi, at)) = self.dart else {
            if let Some((pi, at)) = self.pick_dart_start(proj, hover) {
                let s = proj.to_screen(self.pattern.pieces[pi].eval_pos(at));
                painter.circle_stroke(s, 4.0, Stroke::new(1.5, theme::ACCENT));
            }
            return;
        };
        let piece = &self.pattern.pieces[pi];
        let width = self.dart_width();
        for forward in [false, true] {
            if let Some(end) = piece.pos_at_distance(at, width * 0.5, forward) {
                let pts = [proj.to_screen(piece.eval_pos(end)), hover];
                painter.extend(egui::Shape::dashed_line(&pts, stroke, 6.0, 4.0));
            }
        }
        painter.circle_stroke(proj.to_screen(piece.eval_pos(at)), 3.0, stroke);
        if self.length_input.is_empty() {
            let text = format!("{} wide", self.settings.lengths().format(width));
            paint_label(painter, hover + egui::vec2(12.0, 14.0), &text, theme::INK);
        } else {
            self.paint_length_entry(painter, proj, hover, "Enter to set the width · Esc to cancel");
        }
    }

    /// Reshaping controls on an internal line's card, for open lines from
    /// the outline to the outline of a closed piece.
    pub(super) fn line_reshape(&mut self, ui: &mut egui::Ui, pi: usize, li: usize) {
        let piece = &self.pattern.pieces[pi];
        let line = &piece.internals[li];
        widgets::section_header(ui, "RESHAPE", None);
        if !piece.closed || line.closed || line.anchors.iter().any(Option::is_none) {
            ui.label(
                egui::RichText::new("A line from the outline to the outline can cut, lengthen or spread the piece")
                    .color(theme::MUTED),
            );
            return;
        }
        let units = self.settings.lengths();
        widgets::prop_row(ui, "Amount", |ui| {
            length_value(ui, &mut self.settings.reshape_amount, units, 0.0..=2000.0)
                .on_hover_text("How much to lengthen, shorten, spread or overlap by")
        });
        let amount = self.settings.reshape_amount;
        // What to do, and by how much: lengthen (`false`) or spread.
        let mut action: Option<(&str, bool, f64)> = None;
        widgets::prop_row(ui, "Length", |ui| {
            let tip = "Move the smaller side square away from the line; shortening overlaps the sides";
            if ui.button("Lengthen").on_hover_text(tip).clicked() {
                action = Some(("Lengthened", false, amount));
            }
            if ui.button("Shorten").on_hover_text(tip).clicked() {
                action = Some(("Shortened", false, -amount));
            }
        });
        widgets::prop_row(ui, "Pivot", |ui| {
            let chosen = widgets::segmented(ui, &["Start", "End"], Some(self.spread_pivot));
            if let Some(i) = chosen {
                self.spread_pivot = i;
            }
        });
        let pivot = self.spread_pivot;
        widgets::prop_row(ui, "Spread", |ui| {
            let tip = "Turn the smaller side about the pivot end (marked on the line), opening or overlapping the other end";
            if ui.button("Open").on_hover_text(tip).clicked() {
                action = Some(("Spread", true, amount));
            }
            if ui.button("Overlap").on_hover_text(tip).clicked() {
                action = Some(("Overlapped", true, -amount));
            }
        });
        let mut cut = false;
        widgets::prop_row(ui, "Cut", |ui| {
            cut = ui.button("Cut piece").on_hover_text("Cut the piece in two along the line").clicked();
            widgets::checkbox(ui, &mut self.settings.sew_cuts, "Sew back")
                .on_hover_text("Sew the two cut edges together");
        });
        if let Some((done, spread, by)) = action {
            self.checkpoint();
            let result = if spread { self.pattern.slash_spread(pi, li, pivot, by) } else { self.pattern.lengthen(pi, li, by) };
            match result {
                Ok(()) => self.status = format!("{done} by {}", units.format(amount)),
                Err(e) => {
                    self.undo.pop();
                    self.status = e.into();
                }
            }
        }
        if cut {
            self.checkpoint();
            match self.pattern.cut_along_line(pi, li, self.settings.sew_cuts) {
                Ok(new) => {
                    self.select_piece(new);
                    self.status = format!("Cut off {}", self.pattern.pieces[new].name);
                }
                Err(e) => {
                    self.undo.pop();
                    self.status = e.into();
                }
            }
        }
    }

    /// Mark the pivot end of the selected line while its card offers spreading.
    pub(super) fn paint_spread_pivot(&self, painter: &egui::Painter, proj: Projection) {
        let Some((pi, li)) = self.selected_line else { return };
        let Some(line) = self.pattern.pieces.get(pi).and_then(|p| p.internals.get(li)) else { return };
        if line.closed || line.anchors.iter().any(Option::is_none) || line.points.len() < 2 {
            return;
        }
        let end = if self.spread_pivot == 0 { 0 } else { line.points.len() - 1 };
        let at = proj.to_screen(line.points[end].pos);
        painter.circle_filled(at, 4.5, theme::INK);
        painter.circle_filled(at, 2.0, theme::PAPER);
    }
}
