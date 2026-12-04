//! The inspector: one card about whatever is selected, or the whole pattern
//! when nothing is, with the seam list pinned underneath.

use super::*;

/// What the inspector card describes. Follows the selection; the most
/// specific selected thing wins.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Subject {
    Pattern,
    /// The piece, also while some of its segments are selected: they're
    /// shown in its segment table.
    Piece(usize),
    /// Exactly one segment (and no points).
    Segment(usize, usize),
    /// An internal line `(piece, line)`.
    Line(usize, usize),
    /// A drill hole `(piece, hole)`.
    Hole(usize, usize),
    Point(PointRef),
    Points,
    Seam(usize),
    Seams,
}

impl App {
    pub(super) fn subject(&self) -> Subject {
        if let [i] = self.selected_seams[..] {
            Subject::Seam(i)
        } else if !self.selected_seams.is_empty() {
            Subject::Seams
        } else if let Some((pi, seg)) = self.single_segment() {
            Subject::Segment(pi, seg)
        } else if let Some((pi, li)) = self.selected_line {
            Subject::Line(pi, li)
        } else if let Some((pi, h)) = self.selected_hole {
            Subject::Hole(pi, h)
        } else if let Some(r) = self.single_point() {
            Subject::Point(r)
        } else if self.selected_points.len() > 1 {
            Subject::Points
        } else if let Some(pi) = self.selected_piece {
            Subject::Piece(pi)
        } else {
            Subject::Pattern
        }
    }

    /// Select just piece `pi`, e.g. from a breadcrumb or the piece list.
    pub(super) fn select_piece(&mut self, pi: usize) {
        self.clear_selection();
        self.selected_piece = Some(pi);
    }

    /// The inspector panel, right of the canvas: the card for the current subject, then snapping and
    /// sewing preferences; the seam list stays pinned at the bottom.
    pub(super) fn inspector(&mut self, ui: &mut egui::Ui) {
        // In sewing mode the seam list leads instead, under the card.
        let sewing = self.mode() == Mode::Sewing;
        if !self.pattern.seams.is_empty() && !sewing {
            let fit = 64.0 + 30.0 * self.pattern.seams.len() as f32;
            egui::Panel::bottom("seam list")
                .resizable(true)
                .default_size(fit.min(260.0))
                .min_size(90.0)
                .frame(egui::Frame::new().inner_margin(egui::Margin { top: 4, ..Default::default() }))
                .show(ui, |ui| {
                    egui::ScrollArea::vertical().id_salt("seams").show(ui, |ui| self.seam_list(ui));
                });
        }
        egui::ScrollArea::vertical().id_salt("card").show(ui, |ui| {
            match self.subject() {
                Subject::Pattern if sewing => {}
                Subject::Pattern => self.pattern_card(ui),
                Subject::Piece(pi) => self.piece_card(ui, pi),
                Subject::Segment(pi, seg) => self.segment_card(ui, pi, seg),
                Subject::Line(pi, li) => self.line_card(ui, pi, li),
                Subject::Hole(pi, h) => self.hole_card(ui, pi, h),
                Subject::Point(r) => self.point_card(ui, r),
                Subject::Points => self.points_card(ui),
                Subject::Seam(i) => self.seam_card(ui, i),
                Subject::Seams => self.seams_card(ui),
            }
            if sewing {
                if self.pattern.seams.is_empty() {
                    widgets::section_header(ui, "SEAMS", None);
                    ui.label(egui::RichText::new("No seams yet. Sew edges with free sewing (S) or M:N sewing (M).").color(theme::MUTED));
                } else {
                    self.seam_list(ui);
                }
                ui.add_space(8.0);
            }
            if self.drape.is_some() {
                self.drape_settings(ui);
            }
            self.drafting_settings(ui);
        });
    }

    /// Nothing selected: the pattern's totals and its pieces.
    fn pattern_card(&mut self, ui: &mut egui::Ui) {
        widgets::card_header(ui, "PATTERN", &[]);
        let title = (self.file.as_ref().and_then(|f| f.file_stem()))
            .map_or_else(|| "Untitled".to_owned(), |s| s.to_string_lossy().into_owned());
        widgets::title(ui, &title);
        let pieces = &self.pattern.pieces;
        let closed = pieces.iter().filter(|p| p.closed).count();
        let subtitle = match pieces.len() - closed {
            0 => format!("{} pieces", pieces.len()),
            open => format!("{} pieces · {open} open", pieces.len()),
        };
        widgets::subtitle(ui, &subtitle);
        if closed > 0 {
            let area: f64 = pieces.iter().filter(|p| p.closed).map(|p| p.area().abs()).sum();
            let area = self.settings.units.format_area(area);
            widgets::prop_row(ui, "Total area", |ui| widgets::value_text(ui, &area));
        }
        let to_check = self.seams_to_check();
        let seams = match to_check {
            0 => self.pattern.seams.len().to_string(),
            n => format!("{} · {n} to check", self.pattern.seams.len()),
        };
        widgets::prop_row(ui, "Seams", |ui| {
            let color = if to_check > 0 { theme::WARN } else { theme::INK };
            ui.label(egui::RichText::new(seams).color(color));
        });

        widgets::section_header(ui, "PIECES", Some(&self.pattern.pieces.len().to_string()));
        if self.pattern.pieces.is_empty() {
            ui.label(egui::RichText::new("Draw a piece with the pen (P)").color(theme::MUTED));
        }
        let mut clicked = None;
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            for (i, piece) in self.pattern.pieces.iter().enumerate() {
                let row = widgets::PieceRow {
                    name: &piece.name,
                    points: piece.points.len(),
                    closed: piece.closed,
                    linked: self.pattern.is_linked(i),
                    selected: false,
                };
                if widgets::piece_row(ui, &row).on_hover_text("Inspect this piece").clicked() {
                    clicked = Some(i);
                }
            }
        });
        if let Some(i) = clicked {
            self.select_piece(i);
        }
    }

    /// One segment: its length, shape and seam allowance, and the seams it's
    /// sewn into, with a button to match their lengths.
    fn segment_card(&mut self, ui: &mut egui::Ui, pi: usize, seg: usize) {
        let piece = &self.pattern.pieces[pi];
        let name = piece.name.clone();
        match widgets::card_header(ui, "SEGMENT", &["Pattern", &name, &format!("s{seg}")]) {
            Some(0) => return self.clear_selection(),
            Some(_) => return self.select_piece(pi),
            None => {}
        }
        let (a, b) = piece.segment_ends(seg);
        let curved = piece.segment_is_curved(seg);
        widgets::title(ui, &format!("s{seg}"));
        widgets::subtitle(ui, &format!("{name} · p{a} to p{b}"));

        let units = self.settings.lengths();
        let mut len = piece.segment_length(seg);
        let mut begin_edit = false;
        let len_changed = widgets::prop_row(ui, "Length", |ui| {
            let resp = length_value(ui, &mut len, units, 0.1..=100_000.0)
                .on_hover_text("Or just type the length and press Enter");
            begin_edit |= resp.drag_started() || resp.gained_focus();
            resp.changed()
        });
        widgets::prop_row(ui, "Edits move", |ui| {
            widgets::radio_value(ui, &mut self.settings.length_moves_start, true, "start");
            widgets::radio_value(ui, &mut self.settings.length_moves_start, false, "end");
        });
        let shape = widgets::prop_row(ui, "Shape", |ui| {
            widgets::segmented(ui, &["Straight", "Curve"], Some(usize::from(curved)))
        })
        .filter(|&k| k != usize::from(curved));

        let mut allowance = None;
        if piece.closed {
            let own = piece.points[seg].allowance.is_some();
            let mut width = piece.segment_allowance(seg);
            widgets::prop_row(ui, "Allowance", |ui| {
                if own {
                    let text = egui::RichText::new("own ↺").size(11.0).color(theme::ACCENT);
                    if ui.add(egui::Button::new(text).frame(false)).on_hover_text("Use the piece's seam allowance").clicked() {
                        begin_edit = true;
                        allowance = Some(None);
                    }
                } else {
                    ui.label(egui::RichText::new("from piece").size(11.0).color(theme::MUTED));
                }
                let resp = length_value(ui, &mut width, units, 0.0..=500.0)
                    .on_hover_text("Give this segment its own seam allowance; 0 for none");
                begin_edit |= resp.drag_started() || resp.gained_focus();
                if resp.changed() {
                    allowance = Some(Some(width));
                }
            });
        }

        let matched = self.sewn_to(ui, pi, seg);

        if begin_edit || shape.is_some() || matched.is_some() {
            self.checkpoint();
        }
        let moves_start = self.settings.length_moves_start;
        let piece = &mut self.pattern.pieces[pi];
        if len_changed {
            piece.set_segment_length(seg, len, moves_start);
        }
        if let Some(width) = allowance {
            piece.points[seg].allowance = width;
        }
        match shape {
            Some(0) => piece.straighten_segment(seg),
            Some(_) => bend_outward(piece, seg),
            None => {}
        }
        if let Some((si, side)) = matched
            && !self.pattern.match_seam_length(si, side, seg, moves_start)
        {
            self.undo.pop();
            let other = if moves_start { "end" } else { "start" };
            self.status = format!("No length of s{seg} matches; try moving its {other} point instead");
        }
    }

    /// The SEWN TO section of the segment card: each seam along segment
    /// `seg` of piece `pi`, its two edge lengths and how far apart they are.
    /// Returns `(seam, side)` if Match was clicked for one.
    fn sewn_to(&mut self, ui: &mut egui::Ui, pi: usize, seg: usize) -> Option<(usize, usize)> {
        let pieces = &self.pattern.pieces;
        let n = pieces[pi].segment_count();
        let seams: Vec<(usize, usize)> = (self.pattern.seams.iter().enumerate())
            .flat_map(|(si, seam)| {
                (seam.spans().into_iter().enumerate())
                    .filter(|(_, span)| span.on_outline_of(pi) && span.covers_segment(n, seg))
                    .map(move |(side, _)| (si, side))
            })
            .collect();
        widgets::section_header(ui, "SEWN TO", (!seams.is_empty()).then(|| seams.len().to_string()).as_deref());
        if seams.is_empty() {
            ui.label(egui::RichText::new("Not sewn yet. Sew it to another edge with the sewing tool (S).").color(theme::MUTED));
            return None;
        }
        let units = self.settings.lengths();
        let mut matched = None;
        let mut open_seam = None;
        for (si, side) in seams {
            let spans = self.pattern.seams[si].spans();
            let (mine, theirs) = (spans[side], spans[1 - side]);
            let (lm, lt) = (mine.length(pieces), theirs.length(pieces));
            let [tag_m, tag_t] = [side, 1 - side].map(|s| format!("{}{}", si + 1, ["A", "B"][s]));
            let other = &pieces[theirs.piece].name;
            ui.horizontal(|ui| {
                ui.set_min_height(widgets::ROW_HEIGHT);
                widgets::pill(ui, &(si + 1).to_string(), theme::seam(si));
                let link = egui::Button::new(egui::RichText::new(format!("{other} · seam {}", si + 1)).color(theme::INK)).frame(false);
                if ui.add(link).on_hover_text("Inspect this seam").clicked() {
                    open_seam = Some(si);
                }
            });
            widgets::prop_row(ui, &format!("This edge  {tag_m}"), |ui| widgets::value_text(ui, &units.format(lm)));
            widgets::prop_row(ui, &format!("{other}  {tag_t}"), |ui| widgets::value_text(ui, &units.format(lt)));
            let diff = lm - lt;
            let over = diff.abs() > self.settings.seam_tolerance;
            widgets::prop_row(ui, "Difference", |ui| {
                let color = if over { theme::WARN } else { theme::OK };
                ui.label(egui::RichText::new(units.number(diff)).monospace().color(color));
            });
            if diff.abs() > 1e-6 {
                ui.horizontal(|ui| {
                    let label = format!("Match to {}", units.format(lt));
                    let tip = format!("Resize s{seg} so this edge is as long as the {other} edge");
                    if widgets::primary_button(ui, &label).on_hover_text(tip).clicked() {
                        matched = Some((si, side));
                    }
                });
            }
            ui.add_space(6.0);
        }
        if let Some(si) = open_seam {
            self.clear_selection();
            self.selected_seams = vec![si];
        }
        matched
    }

    /// Seams whose edge lengths differ by more than the tolerance.
    fn seams_to_check(&self) -> usize {
        let pieces = &self.pattern.pieces;
        (self.pattern.seams.iter())
            .filter(|seam| {
                let [la, lb] = seam.spans().map(|s| s.length(pieces));
                (la - lb).abs() > self.settings.seam_tolerance
            })
            .count()
    }

    /// One seam: its two edges, how far apart their lengths are, and ways to
    /// re-route or remove it.
    fn seam_card(&mut self, ui: &mut egui::Ui, i: usize) {
        if widgets::card_header(ui, "SEAM", &["Pattern", &format!("Seam {}", i + 1)]) == Some(0) {
            return self.clear_selection();
        }
        let seam = self.pattern.seams[i];
        let pieces = &self.pattern.pieces;
        let u = self.settings.lengths();
        widgets::title(ui, &format!("{} ↔ {}", pieces[seam.a.piece].name, pieces[seam.b.piece].name));
        widgets::subtitle(ui, &format!("Seam {}", i + 1));
        let [la, lb] = seam.spans().map(|s| s.length(pieces));
        for (label, span, len) in [("Edge A", seam.a, la), ("Edge B", seam.b, lb)] {
            let p = &pieces[span.piece];
            let on = match span.line.and_then(|id| p.line_index(id)) {
                Some(li) => format!("{} line {}", p.name, li + 1),
                None => p.name.clone(),
            };
            widgets::prop_row(ui, &format!("{label} · {on}"), |ui| widgets::value_text(ui, &u.format(len)));
        }
        let over = (la - lb).abs() > self.settings.seam_tolerance;
        widgets::prop_row(ui, "Difference", |ui| {
            let color = if over { theme::WARN } else { theme::OK };
            ui.label(egui::RichText::new(u.number(la - lb)).monospace().color(color)).on_hover_text(format!(
                "A minus B; flagged beyond the {} tolerance",
                u.format(self.settings.seam_tolerance)
            ));
        });
        let b_closed = pieces[seam.b.piece].closed;
        let (flip, other_way) = widgets::prop_row(ui, "Edge B", |ui| {
            let other_way = ui
                .add_enabled(b_closed, egui::Button::new("Other way"))
                .on_hover_text("Take the other way around piece B")
                .clicked();
            let flip = ui.button("Flip").on_hover_text("Reverse direction of edge B").clicked();
            (flip, other_way)
        });
        ui.add_space(6.0);
        let delete = ui.button("Delete seam").clicked();
        if flip || other_way || delete {
            self.checkpoint();
        }
        if flip {
            self.pattern.seams[i].b = seam.b.reversed();
        }
        if other_way {
            self.pattern.seams[i].b.forward = !seam.b.forward;
        }
        if delete {
            self.pattern.seams.remove(i);
            self.selected_seams.clear();
        }
    }

    /// Several seams selected: each, the edge lengths on either side in
    /// all, and ways to turn or remove them together.
    fn seams_card(&mut self, ui: &mut egui::Ui) {
        let n = self.selected_seams.len();
        if widgets::card_header(ui, "SEAMS", &["Pattern", &format!("{n} seams")]) == Some(0) {
            return self.clear_selection();
        }
        widgets::title(ui, &format!("{n} seams"));
        let pieces = &self.pattern.pieces;
        let u = self.settings.lengths();
        let mut totals = [0.0; 2];
        for &i in &self.selected_seams {
            let seam = &self.pattern.seams[i];
            let [la, lb] = seam.spans().map(|s| s.length(pieces));
            totals[0] += la;
            totals[1] += lb;
            let label = format!("{} ↔ {}", pieces[seam.a.piece].name, pieces[seam.b.piece].name);
            ui.horizontal(|ui| {
                ui.set_min_height(widgets::ROW_HEIGHT);
                widgets::pill(ui, &(i + 1).to_string(), theme::seam(i));
                ui.label(egui::RichText::new(label).color(theme::INK));
            });
        }
        widgets::prop_row(ui, "Edges A", |ui| widgets::value_text(ui, &u.format(totals[0])));
        widgets::prop_row(ui, "Edges B", |ui| widgets::value_text(ui, &u.format(totals[1])));
        let over = (totals[0] - totals[1]).abs() > self.settings.seam_tolerance;
        widgets::prop_row(ui, "Difference", |ui| {
            let color = if over { theme::WARN } else { theme::OK };
            ui.label(egui::RichText::new(u.number(totals[0] - totals[1])).monospace().color(color))
        });
        ui.add_space(6.0);
        let (flip, swap, delete) = ui
            .horizontal(|ui| {
                let flip = ui.button("Flip B").on_hover_text("Reverse direction of each seam's edge B").clicked();
                let swap = ui.button("Swap A/B").on_hover_text("Make each seam's edge B its edge A").clicked();
                let delete = ui.button(format!("Delete {n} seams")).on_hover_text("Delete (Del)").clicked();
                (flip, swap, delete)
            })
            .inner;
        if flip || swap {
            self.checkpoint();
            for &i in &self.selected_seams {
                let seam = &mut self.pattern.seams[i];
                if flip {
                    seam.b = seam.b.reversed();
                } else {
                    std::mem::swap(&mut seam.a, &mut seam.b);
                }
            }
        }
        if delete {
            self.delete_selection();
        }
    }

    /// Snapping and sewing preferences, below the card.
    fn drafting_settings(&mut self, ui: &mut egui::Ui) {
        let units = self.settings.lengths();
        widgets::section_header(ui, "SNAPPING", None);
        widgets::checkbox(ui, &mut self.settings.snap_points, "Snap to points");
        ui.horizontal(|ui| {
            widgets::checkbox(ui, &mut self.settings.snap_grid, "Grid (G)");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_enabled_ui(self.settings.snap_grid, |ui| {
                    length_value(ui, &mut self.settings.snap_step, units, 0.1..=1000.0);
                });
            });
        });

        widgets::section_header(ui, "SEWING", None);
        widgets::checkbox(ui, &mut self.settings.snap_match, "Snap to matching length")
            .on_hover_text("While sewing the second edge, snap its end to where its length equals the first edge. Hold Alt to bypass.");
        widgets::prop_row(ui, "Tolerance", |ui| {
            length_value(ui, &mut self.settings.seam_tolerance, units, 0.0..=50.0)
                .on_hover_text("Seams whose edge lengths differ by more than this are flagged");
        });
    }

    /// The selected piece: editable name, measurements, symmetry, seam
    /// allowance, drape arrangement and whole-piece transforms, as
    /// inspector rows.
    fn piece_card(&mut self, ui: &mut egui::Ui, pi: usize) {
        let units = self.settings.lengths();
        let piece = &self.pattern.pieces[pi];
        let summary = format!("{} points · {}", piece.points.len(), if piece.closed { "closed" } else { "open" });
        if widgets::card_header(ui, "PIECE", &["Pattern", &piece.name]) == Some(0) {
            self.clear_selection();
            return;
        }
        let mut name = self.pattern.pieces[pi].name.clone();
        let r = widgets::title_edit(ui, &mut name).on_hover_text("Rename the piece");
        if r.gained_focus() {
            self.checkpoint();
        }
        let piece = &mut self.pattern.pieces[pi];
        piece.name = name;
        widgets::subtitle(ui, &summary);
        if piece.closed {
            let area = self.settings.units.format_area(piece.area().abs());
            widgets::prop_row(ui, "Area", |ui| widgets::value_text(ui, &area));
        }
        let perimeter = units.format(piece.perimeter());
        widgets::prop_row(ui, "Perimeter", |ui| widgets::value_text(ui, &perimeter));
        self.symmetry_panel(ui, pi);
        if self.pattern.pieces[pi].closed {
            self.allowance_panel(ui, pi);
            self.arrangement_panel(ui, pi);
        }
        self.transform_panel(ui);
        self.segments_panel(ui, pi);
    }

    /// One internal line: what it marks, a fold's angle, and its length.
    fn line_card(&mut self, ui: &mut egui::Ui, pi: usize, li: usize) {
        let piece = &self.pattern.pieces[pi];
        let name = piece.name.clone();
        let title = format!("Line {}", li + 1);
        match widgets::card_header(ui, "INTERNAL LINE", &["Pattern", &name, &title]) {
            Some(0) => return self.clear_selection(),
            Some(_) => return self.select_piece(pi),
            None => {}
        }
        let line = &piece.internals[li];
        let shape = if line.closed { "closed" } else { "open" };
        widgets::title(ui, &title);
        widgets::subtitle(ui, &format!("{name} · {} points · {shape}", line.points.len()));
        let length = self.settings.lengths().format(line.perimeter());
        widgets::prop_row(ui, "Length", |ui| widgets::value_text(ui, &length));
        if !line.closed {
            let ends = match line.anchors {
                [Some(_), Some(_)] => "both on the outline",
                [Some(_), None] => "start on the outline",
                [None, Some(_)] => "end on the outline",
                [None, None] => "free",
            };
            widgets::prop_row(ui, "Ends", |ui| {
                ui.label(egui::RichText::new(ends).color(theme::MUTED))
                    .on_hover_text("Ends on the outline stay attached to it when the outline changes")
            });
        }

        let current = line.kind;
        let mut kind = current;
        widgets::prop_row(ui, "Marks", |ui| {
            egui::ComboBox::from_id_salt(("line kind", pi, li)).selected_text(current.label()).show_ui(ui, |ui| {
                let kinds = [
                    (LineKind::Mark, "A reference marking; no effect on the garment"),
                    (LineKind::Stitch, "Where to stitch or place something: dart legs, topstitching, a pocket"),
                    (LineKind::DEFAULT_FOLD, "A crease pressed into the fabric"),
                    (LineKind::LengthenShorten, "Where to cut and spread or overlap to change the length"),
                    (LineKind::Cutout, "A closed hole cut out of the cloth (die-cut handle, zipper window)"),
                ];
                for (k, tip) in kinds {
                    let same = std::mem::discriminant(&k) == std::mem::discriminant(&current);
                    if ui.selectable_label(same, k.label()).on_hover_text(tip).clicked() && !same {
                        kind = k;
                    }
                }
            });
        });
        let mut closed = line.closed;
        let can_close = line.points.len() >= 3;
        widgets::prop_row(ui, "Shape", |ui| {
            ui.add_enabled_ui(can_close, |ui| widgets::checkbox(ui, &mut closed, "Closed"))
                .inner
                .on_hover_text("Join the last point back to the first, e.g. for a pocket outline")
                .on_disabled_hover_text("A closed line needs at least 3 points")
        });
        let mut begin_edit = kind != current || closed != line.closed;
        if let LineKind::Fold { angle } = &mut kind {
            widgets::prop_row(ui, "Fold angle", |ui| {
                let r = ui
                    .add(egui::DragValue::new(angle).range(0.0..=360.0).suffix("°"))
                    .on_hover_text("Angle between the two sides: 180° is flat, below folds towards the front, above towards the back");
                begin_edit |= r.drag_started() || r.gained_focus();
            });
        }
        if begin_edit {
            self.checkpoint();
        }
        let line = &mut self.pattern.pieces[pi].internals[li];
        line.kind = kind;
        line.closed = closed;
        let delete = widgets::prop_row(ui, "", |ui| ui.button("Delete line").clicked());
        if delete {
            return self.delete_selection();
        }
        self.line_reshape(ui, pi, li);
    }

    /// One drill hole: its position.
    fn hole_card(&mut self, ui: &mut egui::Ui, pi: usize, h: usize) {
        let name = self.pattern.pieces[pi].name.clone();
        match widgets::card_header(ui, "DRILL HOLE", &["Pattern", &name, &format!("Hole {}", h + 1)]) {
            Some(0) => return self.clear_selection(),
            Some(_) => return self.select_piece(pi),
            None => {}
        }
        widgets::title(ui, &format!("Hole {}", h + 1));
        widgets::subtitle(ui, &format!("A drill hole in {name}"));
        let mut at = self.pattern.pieces[pi].drill_holes[h];
        let mut begin_edit = false;
        let units = self.settings.lengths();
        for (label, v) in [("X", &mut at.x), ("Y", &mut at.y)] {
            widgets::prop_row(ui, label, |ui| {
                let resp = length_value(ui, v, units, f64::MIN..=f64::MAX);
                begin_edit |= resp.drag_started() || resp.gained_focus();
            });
        }
        if begin_edit {
            self.checkpoint();
        }
        self.pattern.pieces[pi].drill_holes[h] = at;
        if widgets::prop_row(ui, "", |ui| ui.button("Delete hole").clicked()) {
            self.delete_selection();
        }
    }

    /// Several points selected: set their type or clear their handles.
    fn points_card(&mut self, ui: &mut egui::Ui) {
        let count = format!("{} points", self.selected_points.len());
        let piece = self.selected_points[0].piece;
        let one_piece = self.selected_points.iter().all(|r| r.piece == piece);
        let name = self.pattern.pieces[piece].name.clone();
        let crumbs: &[&str] = if one_piece { &["Pattern", &name, &count] } else { &["Pattern", &count] };
        match widgets::card_header(ui, "POINTS", crumbs) {
            Some(0) => return self.clear_selection(),
            Some(_) => return self.select_piece(piece),
            None => {}
        }
        widgets::title(ui, &count);
        widgets::subtitle(ui, if one_piece { &name } else { "on several pieces" });
        let kinds: Vec<PointKind> =
            self.selected_points.iter().map(|r| r.get(&self.pattern).kind).collect();
        let chosen = match kinds[..] {
            [first, ..] if kinds.iter().all(|&k| k == first) => Some(usize::from(first == PointKind::Curve)),
            _ => None,
        };
        let pick = widgets::prop_row(ui, "Type", |ui| widgets::segmented(ui, &["Turn", "Curve"], chosen));
        match pick {
            Some(0) => self.set_point_kind(PointKind::Turn),
            Some(_) => self.set_point_kind(PointKind::Curve),
            None => {}
        }
        let any_handles =
            self.selected_points.iter().any(|r| r.get(&self.pattern).has_handles());
        let clear = widgets::prop_row(ui, "Handles", |ui| {
            ui.add_enabled(any_handles, egui::Button::new("Clear"))
                .on_hover_text("Remove explicit handles (curve points go back to automatic smoothing)")
                .on_disabled_hover_text("None of the selected points has handles")
                .clicked()
        });
        if clear {
            self.clear_selected_handles();
        }
    }

    /// One point: position, type and handles.
    fn point_card(&mut self, ui: &mut egui::Ui, r: PointRef) {
        let name = self.pattern.pieces[r.piece].name.clone();
        match widgets::card_header(ui, "POINT", &["Pattern", &name, &format!("p{}", r.point)]) {
            Some(0) => return self.clear_selection(),
            Some(_) => return self.select_piece(r.piece),
            None => {}
        }
        let kind = match r.get(&self.pattern).kind {
            PointKind::Turn => "corner",
            PointKind::Curve => "curve point",
        };
        widgets::title(ui, &format!("p{}", r.point));
        let on = match r.line {
            Some(li) => format!("internal line {} of {name}", li + 1),
            None => name.clone(),
        };
        widgets::subtitle(ui, &format!("A {kind} of {on}"));
        let mut p = *r.get(&self.pattern);
        let mut begin_edit = false;
        let units = self.settings.lengths();
        for (label, v) in [("X", &mut p.pos.x), ("Y", &mut p.pos.y)] {
            widgets::prop_row(ui, label, |ui| {
                let resp = length_value(ui, v, units, f64::MIN..=f64::MAX);
                begin_edit |= resp.drag_started() || resp.gained_focus();
            });
        }
        let chosen = usize::from(p.kind == PointKind::Curve);
        let kind = widgets::prop_row(ui, "Type", |ui| widgets::segmented(ui, &["Turn", "Curve"], Some(chosen)))
            .filter(|&k| k != chosen)
            .map(|k| if k == 0 { PointKind::Turn } else { PointKind::Curve });
        let clear_handles = widgets::prop_row(ui, "Handles", |ui| {
            if p.has_handles() {
                ui.button("Clear")
                    .on_hover_text("Remove explicit handles (curve points go back to automatic smoothing)")
                    .clicked()
            } else {
                let auto = if p.kind == PointKind::Curve { "automatic" } else { "none" };
                ui.label(egui::RichText::new(auto).color(theme::MUTED));
                false
            }
        });
        if begin_edit || kind.is_some() || clear_handles {
            self.checkpoint();
        }
        let path = r.path().get_mut(&mut self.pattern);
        path.points_mut()[r.point].pos = p.pos;
        if let Some(kind) = kind {
            path.set_point_kind(r.point, kind);
        }
        if clear_handles {
            path.clear_handles(r.point);
        }
    }

    /// What piece `pi` is symmetrically linked with, and a button to unlink it.
    fn symmetry_panel(&mut self, ui: &mut egui::Ui, pi: usize) {
        let pieces = &self.pattern.pieces;
        let links: Vec<String> = (self.pattern.symmetries.iter().filter(|s| s.touches(pi)))
            .map(|s| {
                let other = &pieces[if s.a == pi { s.b } else { s.a }].name;
                match (s.is_halves(), s.axis().is_some()) {
                    (true, _) => "Linked halves".to_owned(),
                    (false, true) => format!("Mirrors {other}"),
                    (false, false) => format!("Copy of {other}"),
                }
            })
            .collect();
        if links.is_empty() {
            return;
        }
        let unlink = widgets::prop_row(ui, "Symmetry", |ui| {
            let unlink = ui
                .add(egui::Button::new(egui::RichText::new("Unlink").color(theme::ACCENT)).frame(false))
                .on_hover_text("Edit the sides independently from now on")
                .clicked();
            ui.add(egui::Label::new(format!("↔ {}", links.join(", "))).truncate())
                .on_hover_text("Edits to one side are mirrored onto the other");
            unlink
        });
        if unlink {
            self.unlink_selected();
        }
    }

    /// Whole-piece seam allowance: add, edit or remove it, and reset
    /// per-segment widths back to it.
    fn allowance_panel(&mut self, ui: &mut egui::Ui, pi: usize) {
        let units = self.settings.lengths();
        let piece = &self.pattern.pieces[pi];
        let overrides = piece.points.iter().filter(|p| p.allowance.is_some()).count();
        let has = piece.has_allowance();
        let mut width = piece.seam_allowance;
        let mut begin_edit = false;
        let mut changed = false;
        let mut set = None;
        let mut reset = false;
        widgets::prop_row(ui, "Allowance", |ui| {
            if !has {
                let label = format!("Add {}", units.format(self.settings.seam_allowance));
                if ui.button(label).on_hover_text("Add seam allowance around the whole piece").clicked() {
                    set = Some(self.settings.seam_allowance);
                }
                return;
            }
            let remove = egui::Button::new(egui::RichText::new("Remove").color(theme::MUTED)).frame(false);
            if ui.add(remove).on_hover_text("Remove the seam allowance from every segment").clicked() {
                set = Some(0.0);
            }
            let resp = length_value(ui, &mut width, units, 0.0..=500.0)
                .on_hover_text("Allowance of every segment that doesn't have its own");
            begin_edit |= resp.drag_started() || resp.gained_focus();
            changed |= resp.changed();
        });
        if overrides > 0 {
            let text = if overrides == 1 { "1 segment has its own".to_owned() } else { format!("{overrides} segments have their own") };
            widgets::prop_row(ui, "", |ui| {
                let button = egui::Button::new(egui::RichText::new("Reset ↺").color(theme::ACCENT)).frame(false);
                reset = ui.add(button).on_hover_text("Give every segment the piece's seam allowance").clicked();
                ui.label(egui::RichText::new(text).size(11.5).color(theme::MUTED));
            });
        }
        if begin_edit {
            self.checkpoint();
        }
        if changed {
            self.pattern.pieces[pi].seam_allowance = width;
        }
        if let Some(w) = set {
            self.set_piece_allowance(pi, w);
        }
        if reset {
            self.checkpoint();
            self.pattern.pieces[pi].clear_allowance_overrides();
        }
    }

    /// Set (or with `None`, reset to the piece default) the seam allowance
    /// of every selected segment.
    fn set_selected_allowance(&mut self, width: Option<f64>) {
        for &(pi, seg) in &self.selected_segments {
            self.pattern.pieces[pi].points[seg].allowance = width;
        }
    }

    fn transform_panel(&mut self, ui: &mut egui::Ui) {
        use widgets::Icon;
        // Right-to-left rows: the last-added part is leftmost.
        widgets::prop_row(ui, "Rotate", |ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            if widgets::icon_button(ui, Icon::RotateCw, "Rotate 90° clockwise (R)").clicked() {
                self.rotate_selected(-90.0);
            }
            if widgets::icon_button(ui, Icon::RotateCcw, "Rotate 90° counter-clockwise (Shift+R)").clicked() {
                self.rotate_selected(90.0);
            }
            ui.add_space(6.0);
            if ui.button("Apply").on_hover_text("Rotate by this angle").clicked() {
                self.rotate_selected(self.rotate_angle);
            }
            ui.add_space(4.0);
            ui.add(egui::DragValue::new(&mut self.rotate_angle).range(-360.0..=360.0).suffix("°"))
                .on_hover_text("Counter-clockwise; negative is clockwise");
        });
        widgets::prop_row(ui, "Flip", |ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            if widgets::icon_button(ui, Icon::FlipV, "Flip vertical (Shift+H)").clicked() {
                self.flip_selected(false);
            }
            if widgets::icon_button(ui, Icon::FlipH, "Flip horizontal (H)").clicked() {
                self.flip_selected(true);
            }
        });
        widgets::prop_row(ui, "Copy", |ui| {
            if ui
                .button("Mirrored")
                .on_hover_text(
                    "Duplicate, flip horizontally and link the two pieces: edits to either are mirrored \
                     onto the other (Ctrl+Shift+D)",
                )
                .clicked()
            {
                self.duplicate_selected(true);
            }
            if ui.button("Duplicate").on_hover_text("Ctrl+D").clicked() {
                self.duplicate_selected(false);
            }
        });
        let can = self.can_unfold();
        let disabled = "Select a straight edge of a closed piece first";
        widgets::prop_row(ui, "Unfold", |ui| {
            if ui
                .add_enabled(can, egui::Button::new("Symmetric"))
                .on_hover_text(
                    "Unfold and keep the halves linked across the fold: edits to one half are mirrored \
                     onto the other (Shift+U)",
                )
                .on_disabled_hover_text(disabled)
                .clicked()
            {
                self.unfold_selected(true);
            }
            if ui
                .add_enabled(can, egui::Button::new("Unfold"))
                .on_hover_text("Mirror the piece across the selected straight edge and merge the halves (U)")
                .on_disabled_hover_text(disabled)
                .clicked()
            {
                self.unfold_selected(false);
            }
        });
    }

    fn segments_panel(&mut self, ui: &mut egui::Ui, pi: usize) {
        let piece = &self.pattern.pieces[pi];
        // (length, allowance, has its own allowance)
        let rows: Vec<(f64, f64, bool)> = (0..piece.segment_count())
            .map(|seg| {
                let own = piece.points[seg].allowance.is_some();
                (piece.segment_length(seg), piece.segment_allowance(seg), own)
            })
            .collect();
        let allowances = piece.closed;
        if rows.is_empty() {
            return;
        }
        let additive = ui.input(|i| i.modifiers.shift);
        let units = self.settings.lengths();
        let mut select = None;
        let mut begin_edit = false;
        let mut change = None;
        let mut allowance_change = None;
        widgets::section_header(ui, "SEGMENTS", Some(&rows.len().to_string()));
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("Length edits move").color(theme::MUTED));
            widgets::radio_value(ui, &mut self.settings.length_moves_start, false, "end");
            widgets::radio_value(ui, &mut self.settings.length_moves_start, true, "start");
        });
        // Fixed lanes so every row's values line up.
        const LENGTH_W: f32 = 84.0;
        const ALLOWANCE_W: f32 = 104.0;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            widgets::column_title(ui, "SEG", widgets::SEG_LANE, egui::Align::Min);
            widgets::column_title(ui, "LENGTH", LENGTH_W, egui::Align::Min);
            if allowances {
                widgets::column_title(ui, "ALLOWANCE", ALLOWANCE_W, egui::Align::Min);
            }
            widgets::column_title(ui, "SEAM", ui.available_width(), egui::Align::Max);
        });
        // Seams that run along each segment, as (badge text, color).
        let piece = &self.pattern.pieces[pi];
        let n = piece.segment_count();
        let badges: Vec<Vec<(String, Color32)>> = (0..n)
            .map(|seg| {
                let mut out = Vec::new();
                for (si, seam) in self.pattern.seams.iter().enumerate() {
                    for (side, span) in ["A", "B"].into_iter().zip(seam.spans()) {
                        if span.on_outline_of(pi) && span.covers_segment(n, seg) {
                            out.push((format!("{}{side}", si + 1), theme::seam(si)));
                        }
                    }
                }
                out
            })
            .collect();
        let curved: Vec<bool> = (0..n).map(|seg| piece.segment_is_curved(seg)).collect();
        for (seg, &(len, width, own)) in rows.iter().enumerate() {
            let selected = self.selected_segments.contains(&(pi, seg));
            // Reserve the background so it can be drawn under the row once its size is known.
            let bg = ui.painter().add(egui::Shape::Noop);
            let row = ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                ui.set_min_height(widgets::ROW_HEIGHT);
                if widgets::segment_label(ui, seg, curved[seg], selected)
                    .on_hover_text("Select (Shift adds)")
                    .clicked()
                {
                    select = Some(seg);
                }
                let lane = |w: f32| (egui::vec2(w, widgets::ROW_HEIGHT), egui::Layout::left_to_right(egui::Align::Center));
                let (size, layout) = lane(LENGTH_W);
                ui.allocate_ui_with_layout(size, layout, |ui| {
                    ui.set_min_width(LENGTH_W);
                    let mut v = len;
                    let resp = length_value(ui, &mut v, units, 0.1..=100_000.0);
                    begin_edit |= resp.drag_started() || resp.gained_focus();
                    if resp.changed() {
                        change = Some((seg, v));
                    }
                });
                if allowances {
                    let (size, layout) = lane(ALLOWANCE_W);
                    ui.allocate_ui_with_layout(size, layout, |ui| {
                        ui.set_min_width(ALLOWANCE_W);
                        ui.spacing_mut().item_spacing.x = 4.0;
                        let mut w = width;
                        let resp = length_value(ui, &mut w, units, 0.0..=500.0).on_hover_text(if own {
                            "This segment's own seam allowance"
                        } else {
                            "The piece's seam allowance; edit to give this segment its own"
                        });
                        begin_edit |= resp.drag_started() || resp.gained_focus();
                        if resp.changed() {
                            allowance_change = Some((seg, Some(w)));
                        }
                        // Where the value comes from; the segment's own value can be reset.
                        if own {
                            let text = if width > 0.0 { "own ↺" } else { "none ↺" };
                            let reset = egui::Button::new(egui::RichText::new(text).size(11.0).color(theme::ACCENT)).frame(false);
                            if ui.add(reset).on_hover_text("Use the piece's seam allowance").clicked() {
                                begin_edit = true;
                                allowance_change = Some((seg, None));
                            }
                        } else {
                            ui.label(egui::RichText::new("piece").size(11.0).color(theme::MUTED));
                        }
                    });
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 3.0;
                    for (text, color) in badges[seg].iter().rev() {
                        widgets::pill(ui, text, *color);
                    }
                });
            });
            let rect = row.response.rect;
            if selected {
                let bar = egui::Rect::from_min_size(rect.min, egui::vec2(3.0, rect.height()));
                ui.painter().set(bg, egui::Shape::rect_filled(rect, 0.0, theme::ACCENT.gamma_multiply(0.08)));
                ui.painter().rect_filled(bar, 0.0, theme::ACCENT);
            }
        }
        let any_curved = self.selected_segments.iter().any(|&(p, s)| self.pattern.pieces[p].segment_is_curved(s));
        if !self.selected_segments.is_empty()
            && ui
                .add_enabled(any_curved, egui::Button::new("Remove curvature"))
                .on_hover_text("Make the selected segments straight; neighbors keep their shape (Shift+C)")
                .on_disabled_hover_text("The selected segments are already straight")
                .clicked()
        {
            self.straighten_selected();
        }
        if let Some(seg) = select {
            self.select_segment(pi, seg, additive);
        }
        if begin_edit {
            self.checkpoint();
        }
        if let Some((seg, len)) = change {
            self.pattern.pieces[pi].set_segment_length(seg, len, self.settings.length_moves_start);
        }
        if let Some((seg, width)) = allowance_change {
            self.pattern.pieces[pi].points[seg].allowance = width;
        }
        if allowances {
            self.selected_allowance_row(ui);
        }
    }

    /// Seam allowance for all selected segments at once.
    fn selected_allowance_row(&mut self, ui: &mut egui::Ui) {
        let Some(&(p0, s0)) = self.selected_segments.first() else { return };
        if !self.selected_segments.iter().all(|&(p, _)| self.pattern.pieces[p].closed) {
            return;
        }
        let units = self.settings.lengths();
        let mut width = self.pattern.pieces[p0].segment_allowance(s0);
        let any_own = self.selected_segments.iter().any(|&(p, s)| self.pattern.pieces[p].points[s].allowance.is_some());
        let mut begin_edit = false;
        let mut set = None;
        ui.horizontal(|ui| {
            ui.label(format!("Allowance of {} selected", self.selected_segments.len()));
            let resp = length_value(ui, &mut width, units, 0.0..=500.0)
                .on_hover_text("Type or drag to set the seam allowance of every selected segment; 0 for none");
            begin_edit |= resp.drag_started() || resp.gained_focus();
            if resp.changed() {
                set = Some(Some(width));
            }
            if ui
                .add_enabled(any_own, egui::Button::new("Piece default"))
                .on_hover_text("Use the piece's seam allowance on the selected segments")
                .clicked()
            {
                begin_edit = true;
                set = Some(None);
            }
        });
        if begin_edit {
            self.checkpoint();
        }
        if let Some(width) = set {
            self.set_selected_allowance(width);
        }
    }

    fn seam_list(&mut self, ui: &mut egui::Ui) {
        if self.pattern.seams.is_empty() {
            return;
        }
        let pieces = &self.pattern.pieces;
        let tol = self.settings.seam_tolerance;
        let to_check = self.seams_to_check();
        let summary = match to_check {
            0 => self.pattern.seams.len().to_string(),
            n => format!("{} · {n} to check", self.pattern.seams.len()),
        };
        widgets::section_header(ui, "SEAMS", Some(&summary));
        let mut clicked = None;
        for (i, seam) in self.pattern.seams.iter().enumerate() {
            let [la, lb] = seam.spans().map(|s| s.length(pieces));
            let mismatch = (la - lb).abs() > tol;
            let label = format!("{} ↔ {}", pieces[seam.a.piece].name, pieces[seam.b.piece].name);
            let delta = self.settings.lengths().number(la - lb);
            let resp = widgets::seam_row(
                ui,
                &SeamRow {
                    number: i + 1,
                    color: theme::seam(i),
                    label: &label,
                    delta: &delta,
                    over_tolerance: mismatch,
                    selected: self.selected_seams.contains(&i),
                },
            );
            if resp.clicked() {
                clicked = Some((i, ui.input(|inp| inp.modifiers.shift)));
            }
            if mismatch {
                resp.on_hover_text(format!(
                    "Edge lengths differ by more than the {} tolerance",
                    self.settings.lengths().format(self.settings.seam_tolerance)
                ));
            }
        }
        if let Some((i, shift)) = clicked {
            self.select_seam(i, shift);
        }
    }
}

/// Curve a straight segment gently outward: its middle bows out by an
/// eighth of its length, away from the inside of a closed piece.
fn bend_outward(piece: &mut Piece, seg: usize) {
    let (a, b) = piece.segment_ends(seg);
    let chord = piece.points[b].pos - piece.points[a].pos;
    // The right-hand normal points outward on counter-clockwise outlines.
    let side = if piece.closed && piece.area() < 0.0 { -1.0 } else { 1.0 };
    let outward = Vec2::new(chord.y, -chord.x) * (side / 8.0);
    let handles = piece.segment_handles(seg);
    piece.bend_segment(seg, 0.5, handles, outward);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_card_follows_the_most_specific_selection() {
        let mut app = App::default();
        assert_eq!(app.subject(), Subject::Pattern);
        app.selected_piece = Some(0);
        app.selected_segments = vec![(0, 1)];
        assert_eq!(app.subject(), Subject::Segment(0, 1));
        app.selected_segments.push((0, 2));
        assert_eq!(app.subject(), Subject::Piece(0));
        let p = PointRef::outline(0, 2);
        app.selected_points = vec![p];
        assert_eq!(app.subject(), Subject::Point(p));
        app.selected_points.push(PointRef::outline(0, 3));
        assert_eq!(app.subject(), Subject::Points);
        app.selected_seams = vec![1];
        assert_eq!(app.subject(), Subject::Seam(1));
        app.selected_seams.push(0);
        assert_eq!(app.subject(), Subject::Seams);
        app.clear_selection();
        assert_eq!(app.subject(), Subject::Pattern);
    }
}
