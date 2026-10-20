//! Custom-drawn widgets from the component sheets: key caps, toggle chips,
//! section headers, the tool dock and seam list rows.

use eframe::egui::{self, Align2, Color32, FontId, Pos2, Rect, Sense, Shape, Stroke, pos2, vec2};

use crate::theme;

/// A key or mouse action drawn as a key cap, for the hint bar.
/// Drawn at its text's size, so it doesn't stretch to a taller row.
pub fn key_cap(ui: &mut egui::Ui, keys: &str) {
    let font = FontId::proportional(11.0);
    let galley = ui.painter().layout_no_wrap(keys.to_owned(), font, theme::INK);
    let (rect, _) = ui.allocate_exact_size(galley.size() + vec2(10.0, 4.0), Sense::hover());
    let painter = ui.painter();
    painter.rect(rect, 3.0, theme::PAPER, Stroke::new(1.0, theme::CUT_LINE), egui::StrokeKind::Inside);
    painter.galley(rect.center() - galley.size() / 2.0, galley, theme::INK);
}

/// Small caps chip for a display toggle: blue while on.
pub fn toggle_chip(ui: &mut egui::Ui, label: &str, on: bool) -> egui::Response {
    let (fill, text) = if on {
        (theme::ACCENT.gamma_multiply(0.12), theme::ACCENT)
    } else {
        (Color32::TRANSPARENT, theme::MUTED)
    };
    let text = egui::RichText::new(label).size(10.5).strong().extra_letter_spacing(0.8).color(text);
    ui.scope(|ui| {
        ui.spacing_mut().button_padding = vec2(6.0, 2.0);
        ui.add(egui::Button::new(text).fill(fill).stroke(Stroke::NONE).corner_radius(3.0))
    })
    .inner
}

/// Small caps section title, with optional muted text on the right. Starts
/// a new section: a hairline above it unless it's the first thing in the panel.
pub fn section_header(ui: &mut egui::Ui, title: &str, trailing: Option<&str>) {
    if ui.min_rect().height() > 1.0 {
        ui.add_space(8.0);
        let w = ui.available_width();
        let (rect, _) = ui.allocate_exact_size(vec2(w, 1.0), Sense::hover());
        ui.painter().hline(rect.x_range(), rect.center().y, Stroke::new(1.0, theme::LINE));
        ui.add_space(8.0);
    }
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(title).size(11.0).strong().extra_letter_spacing(1.1).color(theme::MUTED));
        if let Some(text) = trailing {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(egui::RichText::new(text).size(12.0).color(theme::MUTED));
            });
        }
    });
    ui.add_space(2.0);
}

/// Glyphs for the tool dock.
#[derive(Clone, Copy, Debug)]
pub enum ToolIcon {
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

/// One tool in the dock: a 40 px square with the tool's glyph and its
/// shortcut letter in the corner, blue while active.
pub fn tool_button(ui: &mut egui::Ui, icon: ToolIcon, letter: &str, active: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(40.0, 40.0), Sense::click());
    let painter = ui.painter();
    let fill = if active {
        theme::ACCENT
    } else if resp.hovered() {
        theme::CHROME
    } else {
        Color32::TRANSPARENT
    };
    painter.rect_filled(rect, 8.0, fill);
    let ink = if active { theme::PAPER } else { theme::INK };
    paint_tool_icon(painter, rect.center(), icon, ink, fill);
    let letter_color = if active { theme::PAPER } else { theme::MUTED };
    painter.text(rect.right_bottom() + vec2(-4.0, -2.0), Align2::RIGHT_BOTTOM, letter, FontId::proportional(9.0), letter_color);
    resp
}

/// Draw `icon` in an 18 px box centered on `c`. `bg` fills hollow parts.
fn paint_tool_icon(painter: &egui::Painter, c: Pos2, icon: ToolIcon, ink: Color32, bg: Color32) {
    // Points in the 18 × 18 icon grid, origin at the top left.
    let p = |x: f32, y: f32| c + vec2(x - 9.0, y - 9.0);
    let stroke = Stroke::new(1.5, ink);
    match icon {
        ToolIcon::Select => {
            // The arrow isn't convex: fill its head and tail separately.
            painter.add(Shape::convex_polygon(vec![p(4.0, 2.0), p(4.0, 15.0), p(7.5, 11.5), p(14.0, 10.6)], ink, Stroke::NONE));
            painter.add(Shape::convex_polygon(vec![p(7.5, 11.5), p(10.0, 16.5), p(12.0, 15.5), p(9.6, 10.6)], ink, Stroke::NONE));
        }
        ToolIcon::Draw => {
            let pen = [(3.0, 15.0), (5.0, 9.0), (12.0, 2.0), (16.0, 6.0), (9.0, 13.0)];
            painter.add(Shape::closed_line(pen.iter().map(|&(x, y)| p(x, y)).collect(), stroke));
            painter.line_segment([p(3.0, 15.0), p(7.0, 11.0)], stroke);
        }
        ToolIcon::Line => {
            // A piece with a dashed line across it.
            let piece = [(2.0, 3.0), (16.0, 3.0), (16.0, 15.0), (2.0, 15.0)];
            painter.add(Shape::closed_line(piece.iter().map(|&(x, y)| p(x, y)).collect(), stroke));
            painter.extend(Shape::dashed_line(&[p(5.0, 12.0), p(13.0, 6.0)], stroke, 2.5, 2.0));
        }
        ToolIcon::Dart => {
            // An edge with a dart's legs meeting at a point inside.
            painter.line_segment([p(1.0, 3.0), p(17.0, 3.0)], stroke);
            painter.extend(Shape::dashed_line(&[p(6.0, 3.0), p(9.0, 15.0), p(12.0, 3.0)], stroke, 2.5, 2.0));
        }
        ToolIcon::AddPoint => {
            painter.add(egui::epaint::QuadraticBezierShape::from_points_stroke(
                [p(1.0, 14.0), p(9.0, 6.0), p(17.0, 14.0)],
                false,
                Color32::TRANSPARENT,
                stroke,
            ));
            painter.line_segment([p(12.0, 1.0), p(12.0, 7.0)], stroke);
            painter.line_segment([p(9.0, 4.0), p(15.0, 4.0)], stroke);
        }
        ToolIcon::Curve => {
            painter.add(egui::epaint::CubicBezierShape::from_points_stroke(
                [p(2.0, 15.0), p(4.0, 4.0), p(14.0, 4.0), p(16.0, 15.0)],
                false,
                Color32::TRANSPARENT,
                stroke,
            ));
            painter.circle(p(9.0, 6.8), 2.0, bg, stroke);
        }
        ToolIcon::SelectSeam => {
            // A stitched edge with a small arrow on it.
            painter.extend(Shape::dashed_line(&[p(1.0, 5.0), p(17.0, 5.0)], stroke, 2.5, 2.0));
            painter.add(Shape::convex_polygon(vec![p(7.0, 7.0), p(7.0, 17.0), p(9.6, 14.4), p(13.5, 13.8)], ink, Stroke::NONE));
        }
        ToolIcon::Sew => {
            painter.line_segment([p(2.0, 4.0), p(16.0, 4.0)], stroke);
            painter.line_segment([p(2.0, 14.0), p(16.0, 14.0)], stroke);
            for x in [5.0, 9.0, 13.0] {
                painter.extend(Shape::dashed_line(&[p(x, 4.0), p(x, 14.0)], stroke, 2.0, 2.0));
            }
        }
        ToolIcon::SewMany => {
            // Two edges above sewn to one below.
            painter.line_segment([p(2.0, 4.0), p(8.0, 4.0)], stroke);
            painter.line_segment([p(10.0, 4.0), p(16.0, 4.0)], stroke);
            painter.line_segment([p(2.0, 14.0), p(16.0, 14.0)], stroke);
            for x in [4.0, 9.0, 14.0] {
                painter.extend(Shape::dashed_line(&[p(x, 4.0), p(x, 14.0)], stroke, 2.0, 2.0));
            }
        }
    }
}

/// What a seam row shows.
pub struct SeamRow<'a> {
    pub number: usize,
    pub color: Color32,
    pub label: &'a str,
    /// Length difference, already formatted.
    pub delta: &'a str,
    pub over_tolerance: bool,
    pub selected: bool,
}

/// A clickable seam list row: number badge in the seam's color, label, Δ in
/// a right-aligned lane, and a status mark (green dot, or amber warning).
pub fn seam_row(ui: &mut egui::Ui, row: &SeamRow) -> egui::Response {
    const HEIGHT: f32 = 30.0;
    const DELTA_W: f32 = 64.0;
    const STATUS_W: f32 = 18.0;
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), HEIGHT), Sense::click());
    let painter = ui.painter();
    if row.selected {
        painter.rect_filled(rect, 0.0, theme::ACCENT.gamma_multiply(0.08));
        let bar = Rect::from_min_size(rect.min, vec2(3.0, rect.height()));
        painter.rect_filled(bar, 0.0, theme::ACCENT);
    } else if resp.hovered() {
        painter.rect_filled(rect, 0.0, theme::LINE.gamma_multiply(0.5));
    }
    let y = rect.center().y;
    let badge = pos2(rect.left() + 18.0, y);
    painter.circle_filled(badge, 10.0, row.color);
    painter.text(badge, Align2::CENTER_CENTER, row.number.to_string(), FontId::proportional(10.0), theme::on(row.color));

    let status = pos2(rect.right() - STATUS_W / 2.0 - 4.0, y);
    let delta_right = rect.right() - STATUS_W - 10.0;
    let label_left = rect.left() + 36.0;
    let label_rect = Rect::from_x_y_ranges(label_left..=delta_right - DELTA_W - 6.0, rect.y_range());
    let galley = painter.layout_no_wrap(row.label.to_owned(), FontId::proportional(13.0), theme::INK);
    painter.with_clip_rect(label_rect).galley(pos2(label_left, y - galley.size().y / 2.0), galley, theme::INK);

    let delta_color = if row.over_tolerance { theme::WARN } else { theme::MUTED };
    painter.text(pos2(delta_right, y), Align2::RIGHT_CENTER, row.delta, FontId::monospace(12.0), delta_color);
    if row.over_tolerance {
        let tri = vec![status + vec2(0.0, -5.5), status + vec2(6.0, 4.5), status + vec2(-6.0, 4.5)];
        painter.add(Shape::convex_polygon(tri, theme::WARN, Stroke::NONE));
        painter.text(status + vec2(0.0, 1.0), Align2::CENTER_CENTER, "!", FontId::proportional(9.0), theme::PAPER);
    } else {
        painter.circle_filled(status, 3.5, theme::OK);
    }
    resp
}

/// Segment name (`s3`) with a small straight or curved glyph, clickable as
/// one; blue when selected.
pub fn segment_label(ui: &mut egui::Ui, seg: usize, curved: bool, selected: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(SEG_LANE, ROW_HEIGHT), Sense::click());
    let painter = ui.painter();
    let color = if selected { theme::ACCENT } else { theme::MUTED };
    painter.text(pos2(rect.left() + 2.0, rect.center().y), Align2::LEFT_CENTER, format!("s{seg}"), FontId::monospace(12.0), color);
    let c = pos2(rect.right() - 12.0, rect.center().y);
    let stroke = Stroke::new(1.5, color);
    if curved {
        painter.add(egui::epaint::CubicBezierShape::from_points_stroke(
            [c + vec2(-7.0, 4.0), c + vec2(-4.0, -5.0), c + vec2(4.0, -5.0), c + vec2(7.0, 4.0)],
            false,
            Color32::TRANSPARENT,
            stroke,
        ));
    } else {
        painter.line_segment([c + vec2(-7.0, 3.0), c + vec2(7.0, -3.0)], stroke);
    }
    resp
}

/// Width of the segment table's name column, and its row height.
pub const SEG_LANE: f32 = 50.0;
pub const ROW_HEIGHT: f32 = 26.0;

/// A small rounded pill, e.g. a seam badge `1B` in the seam's color.
pub fn pill(ui: &mut egui::Ui, text: &str, fill: Color32) -> egui::Response {
    let font = FontId::proportional(10.0);
    let galley = ui.painter().layout_no_wrap(text.to_owned(), font, theme::on(fill));
    let (rect, resp) = ui.allocate_exact_size(galley.size() + vec2(10.0, 4.0), Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, rect.height() / 2.0, fill);
    painter.galley(rect.center() - galley.size() / 2.0, galley, theme::on(fill));
    resp
}

/// Small caps column title in a fixed-width slot.
pub fn column_title(ui: &mut egui::Ui, title: &str, width: f32, align: egui::Align) {
    let layout = egui::Layout::left_to_right(egui::Align::Center).with_main_align(align);
    ui.allocate_ui_with_layout(vec2(width, 16.0), layout, |ui| {
        ui.set_min_width(width);
        ui.label(egui::RichText::new(title).size(10.5).strong().extra_letter_spacing(1.0).color(theme::MUTED));
    });
}

/// A checkbox: chalk blue with a paper check while on, an outlined paper
/// box while off.
pub fn checkbox(ui: &mut egui::Ui, on: &mut bool, label: &str) -> egui::Response {
    let mut resp = choice_row(ui, label, *on, |painter, c, on, hovered| {
        let rect = Rect::from_center_size(c, vec2(14.0, 14.0));
        if on {
            painter.rect_filled(rect, 3.0, theme::ACCENT);
            let tick = [c + vec2(-3.5, 0.2), c + vec2(-1.0, 2.8), c + vec2(3.8, -2.6)];
            painter.add(Shape::line(tick.to_vec(), Stroke::new(1.8, theme::PAPER)));
        } else {
            let border = if hovered { theme::ACCENT } else { theme::CUT_LINE };
            painter.rect(rect, 3.0, theme::PAPER, Stroke::new(1.0, border), egui::StrokeKind::Inside);
        }
    });
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    resp
}

/// A radio button: a chalk blue ring around a paper dot while chosen.
pub fn radio(ui: &mut egui::Ui, chosen: bool, label: &str) -> egui::Response {
    choice_row(ui, label, chosen, |painter, c, on, hovered| {
        if on {
            painter.circle_filled(c, 7.0, theme::ACCENT);
            painter.circle_filled(c, 2.8, theme::PAPER);
        } else {
            let border = if hovered { theme::ACCENT } else { theme::CUT_LINE };
            painter.circle(c, 6.5, theme::PAPER, Stroke::new(1.0, border));
        }
    })
}

/// Radio for `value` of `current`; sets it when clicked.
pub fn radio_value<T: PartialEq>(ui: &mut egui::Ui, current: &mut T, value: T, label: &str) -> egui::Response {
    let mut resp = radio(ui, *current == value, label);
    if resp.clicked() && *current != value {
        *current = value;
        resp.mark_changed();
    }
    resp
}

/// A 16 px mark (drawn by `mark` around its center) followed by a label,
/// clickable as one.
fn choice_row(
    ui: &mut egui::Ui,
    label: &str,
    on: bool,
    mark: impl FnOnce(&egui::Painter, Pos2, bool, bool),
) -> egui::Response {
    let font = egui::TextStyle::Body.resolve(ui.style());
    let galley = ui.painter().layout_no_wrap(label.to_owned(), font, theme::INK);
    let gap = if label.is_empty() { 0.0 } else { 6.0 };
    let size = vec2(16.0 + gap + galley.size().x, ui.spacing().interact_size.y.max(galley.size().y));
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let painter = ui.painter();
    let enabled = ui.is_enabled();
    let c = pos2(rect.left() + 8.0, rect.center().y);
    mark(painter, c, on, resp.hovered() && enabled);
    let color = if enabled { theme::INK } else { theme::MUTED };
    painter.galley(pos2(c.x + 8.0 + gap, rect.center().y - galley.size().y / 2.0), galley, color);
    resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Checkbox, enabled, on, label));
    resp
}

/// Segmented choice (`Straight | Curve`): the chosen option sits raised on
/// paper. `chosen` is `None` when the selection is mixed. Returns the option
/// clicked this frame.
pub fn segmented(ui: &mut egui::Ui, options: &[&str], chosen: Option<usize>) -> Option<usize> {
    let font = FontId::proportional(12.5);
    let galleys: Vec<_> = (options.iter())
        .map(|o| ui.painter().layout_no_wrap((*o).to_owned(), font.clone(), theme::INK))
        .collect();
    let cell = galleys.iter().map(|g| g.size().x).fold(0.0, f32::max) + 20.0;
    let size = vec2(cell * options.len() as f32 + 4.0, 26.0);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    ui.painter().rect_filled(rect, 6.0, CONTROL);
    let mut clicked = None;
    for (i, galley) in galleys.into_iter().enumerate() {
        let r = Rect::from_min_size(rect.min + vec2(2.0 + cell * i as f32, 2.0), vec2(cell, rect.height() - 4.0));
        let resp = ui.interact(r, ui.id().with(("segmented", options[i])), Sense::click());
        let on = chosen == Some(i);
        let painter = ui.painter();
        if on {
            painter.rect(r, 4.0, theme::PAPER, Stroke::new(1.0, theme::LINE), egui::StrokeKind::Inside);
        } else if resp.hovered() {
            painter.rect_filled(r, 4.0, theme::LINE);
        }
        let color = if on { theme::INK } else { theme::MUTED };
        painter.galley(r.center() - galley.size() / 2.0, galley, color);
        if resp.clicked() {
            clicked = Some(i);
        }
    }
    clicked
}

/// Fill of fields and segmented controls.
const CONTROL: Color32 = Color32::from_rgb(0xE7, 0xE7, 0xE3);

/// Inspector row: a muted label on the left, the value on the right. The
/// value is laid out right to left, so add its parts last first.
pub fn prop_row<R>(ui: &mut egui::Ui, label: &str, value: impl FnOnce(&mut egui::Ui) -> R) -> R {
    ui.horizontal(|ui| {
        ui.set_min_height(ROW_HEIGHT);
        ui.label(egui::RichText::new(label).color(theme::MUTED));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), value).inner
    })
    .inner
}

/// A measurement shown in an inspector row: mono, graphite.
pub fn value_text(ui: &mut egui::Ui, text: &str) -> egui::Response {
    ui.label(egui::RichText::new(text).monospace().color(theme::INK))
}

/// Big editable title, e.g. the piece name; a hairline shows it's editable
/// on hover, chalk blue while editing.
pub fn title_edit(ui: &mut egui::Ui, text: &mut String) -> egui::Response {
    let resp = ui.add(
        egui::TextEdit::singleline(text)
            .frame(egui::Frame::new().inner_margin(egui::Margin::symmetric(0, 2)))
            .font(FontId::proportional(20.0))
            .text_color(theme::INK)
            .desired_width(f32::INFINITY),
    );
    let line = if resp.has_focus() {
        Some(theme::ACCENT)
    } else {
        resp.hovered().then_some(theme::CUT_LINE)
    };
    if let Some(color) = line {
        ui.painter().hline(resp.rect.x_range(), resp.rect.bottom(), Stroke::new(1.0, color));
    }
    resp
}

/// Glyphs for small icon buttons.
#[derive(Clone, Copy, Debug)]
pub enum Icon {
    RotateCcw,
    RotateCw,
    FlipH,
    FlipV,
}

/// A quiet 26 px icon button; its tooltip says what it does.
pub fn icon_button(ui: &mut egui::Ui, icon: Icon, tip: &str) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(26.0, 26.0), Sense::click());
    let painter = ui.painter();
    if resp.hovered() {
        painter.rect_filled(rect, 6.0, CONTROL);
    }
    let c = rect.center();
    let stroke = Stroke::new(1.4, theme::INK);
    match icon {
        Icon::RotateCcw | Icon::RotateCw => {
            // A 3/4 arc with an arrowhead at its open end.
            let dir = if matches!(icon, Icon::RotateCw) { 1.0 } else { -1.0 };
            let r = 5.5;
            let at = |a: f32| c + vec2(a.cos(), a.sin()) * r;
            let start = -std::f32::consts::FRAC_PI_2;
            let arc: Vec<Pos2> = (0..=20).map(|i| at(start + dir * 1.5 * std::f32::consts::PI * i as f32 / 20.0)).collect();
            painter.add(Shape::line(arc, stroke));
            let tip_pt = at(start);
            painter.add(Shape::convex_polygon(
                vec![tip_pt + vec2(-dir * 3.5, -3.2), tip_pt + vec2(-dir * 3.5, 3.2), tip_pt + vec2(dir * 1.2, 0.0)],
                theme::INK,
                Stroke::NONE,
            ));
        }
        Icon::FlipH | Icon::FlipV => {
            // Two triangles mirrored across a dashed axis.
            let (along, across) = if matches!(icon, Icon::FlipH) { (vec2(0.0, 1.0), vec2(1.0, 0.0)) } else { (vec2(1.0, 0.0), vec2(0.0, 1.0)) };
            painter.extend(Shape::dashed_line(&[c - along * 7.0, c + along * 7.0], Stroke::new(1.0, theme::MUTED), 2.0, 2.0));
            painter.add(Shape::convex_polygon(
                vec![c - across * 2.0 - along * 5.0, c - across * 2.0 + along * 5.0, c - across * 7.0 + along * 5.0],
                theme::INK,
                Stroke::NONE,
            ));
            painter.add(Shape::closed_line(
                vec![c + across * 2.0 - along * 5.0, c + across * 2.0 + along * 5.0, c + across * 7.0 + along * 5.0],
                stroke,
            ));
        }
    }
    resp.on_hover_text(tip)
}

/// What a piece list row shows.
pub struct PieceRow<'a> {
    pub name: &'a str,
    pub points: usize,
    pub closed: bool,
    pub linked: bool,
    pub selected: bool,
}

/// A clickable piece list row: name, link and open marks, point count in a
/// right-aligned lane.
pub fn piece_row(ui: &mut egui::Ui, row: &PieceRow) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::click());
    let painter = ui.painter();
    if row.selected {
        painter.rect_filled(rect, 0.0, theme::ACCENT.gamma_multiply(0.08));
        painter.rect_filled(Rect::from_min_size(rect.min, vec2(3.0, rect.height())), 0.0, theme::ACCENT);
    } else if resp.hovered() {
        painter.rect_filled(rect, 0.0, theme::LINE.gamma_multiply(0.5));
    }
    let y = rect.center().y;
    // Outline glyph: closed square or open bracket.
    let g = pos2(rect.left() + 16.0, y);
    let color = if row.selected { theme::ACCENT } else { theme::MUTED };
    let stroke = Stroke::new(1.3, color);
    let corners = [g + vec2(-5.0, -5.0), g + vec2(5.0, -5.0), g + vec2(5.0, 5.0), g + vec2(-5.0, 5.0)];
    if row.closed {
        painter.add(Shape::closed_line(corners.to_vec(), stroke));
    } else {
        painter.add(Shape::line(corners.to_vec(), stroke));
    }

    let count = format!("{} pts", row.points);
    let count_rect = painter.text(pos2(rect.right() - 8.0, y), Align2::RIGHT_CENTER, count, FontId::monospace(11.0), theme::MUTED);
    let mut tags = String::new();
    if !row.closed {
        tags.push_str("open ");
    }
    if row.linked {
        tags.push('↔');
    }
    let mut right = count_rect.left() - 8.0;
    if !tags.is_empty() {
        let r = painter.text(pos2(right, y), Align2::RIGHT_CENTER, tags.trim_end(), FontId::proportional(11.0), theme::MUTED);
        right = r.left() - 8.0;
    }
    let left = rect.left() + 30.0;
    let galley = painter.layout_no_wrap(row.name.to_owned(), FontId::proportional(13.0), theme::INK);
    let clip = Rect::from_x_y_ranges(left..=right, rect.y_range());
    painter.with_clip_rect(clip).galley(pos2(left, y - galley.size().y / 2.0), galley, theme::INK);
    resp
}

/// A length being typed, drawn as a field beside the cursor: the digits so
/// far with a caret and the unit, a note underneath (`was 22 7/8 · Enter to
/// set`). Red when the digits don't parse yet. Kept inside `bounds`.
pub fn paint_length_entry(painter: &egui::Painter, at: Pos2, bounds: Rect, typed: &str, unit: &str, note: &str, valid: bool) {
    let value = painter.layout_no_wrap(typed.to_owned(), FontId::monospace(14.0), theme::INK);
    let unit = painter.layout_no_wrap(unit.to_owned(), FontId::monospace(11.0), theme::MUTED);
    let note = painter.layout_no_wrap(note.to_owned(), FontId::proportional(11.5), theme::MUTED);
    let field_w = (value.size().x + unit.size().x + 34.0).max(96.0);
    let total = vec2(field_w.max(note.size().x), 30.0 + 4.0 + note.size().y);
    // Below and right of the cursor, flipped to stay on screen.
    let mut min = at + vec2(16.0, 18.0);
    if min.x + total.x > bounds.right() - 4.0 {
        min.x = at.x - 16.0 - total.x;
    }
    if min.y + total.y > bounds.bottom() - 4.0 {
        min.y = at.y - 18.0 - total.y;
    }
    let field = Rect::from_min_size(min, vec2(field_w, 30.0));
    let border = if valid { theme::ACCENT } else { theme::SEAMS[0] };
    painter.rect(field.expand(2.0), 8.0, border.gamma_multiply(0.15), Stroke::NONE, egui::StrokeKind::Outside);
    painter.rect(field, 6.0, theme::PAPER, Stroke::new(1.0, border), egui::StrokeKind::Inside);
    let y = field.center().y;
    let text_min = pos2(field.left() + 10.0, y - value.size().y / 2.0);
    let caret_x = text_min.x + value.size().x + 3.0;
    painter.galley(text_min, value, theme::INK);
    painter.vline(caret_x, (y - 8.0)..=(y + 8.0), Stroke::new(1.5, border));
    painter.galley(pos2(field.right() - 10.0 - unit.size().x, y - unit.size().y / 2.0), unit, theme::MUTED);
    let note_min = pos2(field.left() + 2.0, field.bottom() + 4.0);
    painter.rect_filled(Rect::from_min_size(note_min, note.size()).expand(2.0), 3.0, theme::PAPER);
    painter.galley(note_min, note, theme::MUTED);
}

/// Top of the inspector card: small caps kind on the left, the breadcrumb
/// trail (`Pattern › Back › p2`) on the right. Every crumb but the last is a
/// link; returns the index of the one clicked.
pub fn card_header(ui: &mut egui::Ui, kind: &str, crumbs: &[&str]) -> Option<usize> {
    let mut clicked = None;
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(kind).size(11.0).strong().extra_letter_spacing(1.1).color(theme::MUTED));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            for (i, crumb) in crumbs.iter().enumerate().rev() {
                let text = egui::RichText::new(*crumb).size(12.0);
                if i + 1 == crumbs.len() {
                    ui.add(egui::Label::new(text.color(theme::MUTED)).truncate());
                    continue;
                }
                ui.label(egui::RichText::new("›").size(12.0).color(theme::MUTED));
                let link = ui.add(egui::Button::new(text.color(theme::ACCENT)).frame(false));
                if link.on_hover_text(format!("Back to {crumb}")).clicked() {
                    clicked = Some(i);
                }
            }
        });
    });
    clicked
}

/// The card's title, e.g. the pattern's file name.
pub fn title(ui: &mut egui::Ui, text: &str) {
    ui.add(egui::Label::new(egui::RichText::new(text).size(20.0).color(theme::INK)).truncate());
}

/// Muted line under a card's title.
pub fn subtitle(ui: &mut egui::Ui, text: &str) {
    ui.label(egui::RichText::new(text).color(theme::MUTED));
    ui.add_space(4.0);
}

/// The panel's one primary action: graphite with paper text.
pub fn primary_button(ui: &mut egui::Ui, text: &str) -> egui::Response {
    ui.add(egui::Button::new(egui::RichText::new(text).color(theme::PAPER)).fill(theme::INK).stroke(Stroke::NONE))
}
