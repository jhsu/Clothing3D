//! The inspector, right of the panes. Its Selection side is one card about
//! whatever is selected (the most specific part wins), or the whole pattern
//! when nothing is, and only the seams that concern it. Units, snapping,
//! drafting and drape settings sit on the Settings side.

use clothes3d_core::curves::CurveEdit;
use clothes3d_core::model::{CutCorner, DrapeForm, LineKind, Pattern, Piece, Placement3d, PointKind, Polycurve, Vec2};
use clothes3d_core::sewing::OutlinePos;
use clothes3d_drape::FabricPreset;
use rune::{El, ScrollSpec, col, el, row, spacer, text};
use rune::tok::type_;

use crate::edit::{PointRef, Selection};
use crate::ui::{self, action, button, colored, crumb, hstack, length, link, note, number, prop, section, segmented, subtitle, switch, title, value};
use crate::{State, theme};

/// What the card describes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Subject {
    Pattern,
    Piece(usize),
    Segment(usize, usize),
    Line(usize, usize),
    Hole(usize, usize),
    Notch(usize, usize),
    Grain(usize),
    Point(PointRef),
    Points,
    Seam(usize),
    Seams,
}

pub fn subject(sel: &Selection) -> Subject {
    if let [i] = sel.seams[..] {
        Subject::Seam(i)
    } else if !sel.seams.is_empty() {
        Subject::Seams
    } else if let Some((pi, seg)) = sel.single_segment() {
        Subject::Segment(pi, seg)
    } else if let Some((pi, li)) = sel.line {
        Subject::Line(pi, li)
    } else if let Some((pi, h)) = sel.hole {
        Subject::Hole(pi, h)
    } else if let Some((pi, i)) = sel.notch {
        Subject::Notch(pi, i)
    } else if let Some(pi) = sel.grain {
        Subject::Grain(pi)
    } else if let Some(r) = sel.single_point() {
        Subject::Point(r)
    } else if sel.points.len() > 1 {
        Subject::Points
    } else if let Some(pi) = sel.piece {
        Subject::Piece(pi)
    } else {
        Subject::Pattern
    }
}

pub fn view(s: &State, overlays: &mut Vec<El>) -> El {
    let now = subject(&s.sel);
    let settings = s.settings_for == Some(now);
    // Keyed by what it shows, so a new selection's card rises in.
    let shown = if settings { "settings".to_string() } else { format!("{now:?}") };
    let mut body = col().key(&format!("inspector-{shown}")).w_full().padding(theme::PAD + 4.0).gap(2.0).transition(crate::motion::replace());
    if settings {
        body = body.child(drafting(s)).child(drape(s)).child(agents(s));
    } else if s.walk.is_some() && s.tool == crate::tools::Tool::Walk {
        body = body.child(crate::walk::card(s));
    } else {
        body = body.child(match now {
            Subject::Pattern => pattern_card(s),
            Subject::Piece(pi) => piece_card(s, pi, overlays),
            Subject::Segment(pi, seg) => segment_card(s, pi, seg),
            Subject::Line(pi, li) => line_card(s, pi, li),
            Subject::Hole(pi, h) => hole_card(s, pi, h),
            Subject::Notch(pi, i) => notch_card(s, pi, i),
            Subject::Grain(pi) => grain_card(s, pi),
            Subject::Point(r) => point_card(s, r),
            Subject::Points => points_card(s),
            Subject::Seam(i) => seam_card(s, i),
            Subject::Seams => seams_card(s),
        });
        // Every seam for the pattern, seams and sewing; a piece's own; none
        // where the card already lists the seams along its edges.
        body = body.child(match now {
            _ if s.tool.sewing() => seam_list(s, None),
            Subject::Pattern | Subject::Seam(_) | Subject::Seams => seam_list(s, None),
            Subject::Piece(pi) => seam_list(s, Some(pi)),
            _ => col(),
        });
    }
    let tabs = ui::segmented("inspector-tab", &["Selection", "Settings"], Some(usize::from(settings)), move |s, i| {
        s.settings_for = (i == 1).then(|| subject(&s.sel));
    });
    col().key("inspector").w(theme::INSPECTOR_W).h_full().min_h(0.0).fill(theme::panel())
        .child(row().w_full().px(theme::PAD + 4.0).pt(theme::PAD).pb(4.0).child(tabs))
        .child(el().w_full().grow(1.0).min_h(0.0).scroll(ScrollSpec { stick_bottom: false }).child(body))
}

/// Show the settings, or back to the selection.
pub fn toggle_settings(s: &mut State) {
    let now = subject(&s.sel);
    s.settings_for = if s.settings_for == Some(now) { None } else { Some(now) };
}

fn pattern_crumb() -> El {
    crumb("crumb-pattern", "Pattern", |s: &mut State| s.sel.clear())
}

fn piece_crumb(s: &State, pi: usize) -> El {
    crumb("crumb-piece", &s.pattern.pieces[pi].name, move |s: &mut State| s.sel = Selection::piece(pi))
}

fn seams_to_check(s: &State) -> usize {
    (0..s.pattern.seams.len()).filter(|&i| over_tolerance(s, i)).count()
}

/// Seam `i`'s two sides differ by more than the tolerance.
fn over_tolerance(s: &State, i: usize) -> bool {
    let seam = &s.pattern.seams[i];
    let [la, lb] = seam.spans().map(|sp| sp.length(&s.pattern.pieces));
    !seam.ease && (la - lb).abs() > s.settings.seam_tolerance
}

fn diff_color(s: &State, d: f64) -> rune::Color {
    if d.abs() > s.settings.seam_tolerance { theme::warn() } else { theme::ok() }
}

/// Nothing selected: the pattern's totals and its pieces.
fn pattern_card(s: &State) -> El {
    let pieces = &s.pattern.pieces;
    let closed = pieces.iter().filter(|p| p.closed).count();
    let sub = match pieces.len() - closed {
        0 => format!("{} pieces", pieces.len()),
        open => format!("{} pieces · {open} open", pieces.len()),
    };
    let mut body = vec![title(s.title()), subtitle(sub)];
    if closed > 0 {
        let area: f64 = pieces.iter().filter(|p| p.closed).map(|p| p.area().abs()).sum();
        body.push(prop("Total area", value(s.settings.units.format_area(area))));
    }
    let check = seams_to_check(s);
    let seams = match check {
        0 => s.pattern.seams.len().to_string(),
        n => format!("{} · {n} to check", s.pattern.seams.len()),
    };
    body.push(prop("Seams", colored(seams, if check > 0 { theme::warn() } else { theme::ink() })));
    body.push(section("PIECES", Some(pieces.len().to_string())));
    if pieces.is_empty() {
        body.push(note("Draw a piece with the pen (P)"));
    }
    for (i, p) in pieces.iter().enumerate() {
        let detail = format!("{} pts{}{}", p.points.len(), if p.closed { "" } else { " · open" }, if s.pattern.is_linked(i) { " · linked" } else { "" });
        body.push(
            row().key(&format!("piece-row-{i}")).role("button").label(&p.name).w_full().h(theme::ROW_H).px(8.0).items_center().gap(theme::GAP).radius(6.0)
                .hover(theme::raised())
                .on_press(move |s: &mut State| s.sel = Selection::piece(i))
                .child(el().size(10.0, 10.0).radius(3.0).fill(theme::paper()).border(1.0, theme::muted()))
                .child(text(p.name.clone()).font(type_::BODY).color(theme::ink()))
                .child(spacer())
                .child(text(detail).font(type_::LABEL).color(theme::faint())),
        );
    }
    ui::card(vec![ui::here("Pattern")], body)
}

/// The selected piece: name, measurements, symmetry, seam allowance,
/// transforms and its segment table.
fn piece_card(s: &State, pi: usize, overlays: &mut Vec<El>) -> El {
    let u = s.settings.lengths();
    let piece = &s.pattern.pieces[pi];
    let mut body = vec![
        ui::text_field(s, "piece-name", &piece.name, move |s, t| {
            if !t.is_empty() {
                let name = t.to_string();
                s.edit(|p| p.pieces[pi].name = name);
            }
        }),
        subtitle(format!("{} points · {}", piece.points.len(), if piece.closed { "closed" } else { "open" })),
    ];
    if piece.closed {
        body.push(prop("Area", value(s.settings.units.format_area(piece.area().abs()))));
    }
    body.push(prop("Perimeter", value(u.format(piece.perimeter()))));
    if piece.closed {
        let g = piece.grain_line();
        body.push(prop("Grain", hstack([value(format!("{:.1}°", g.angle())), link("edit-grain", "Edit", move |s| s.sel.select_grain(pi))])));
    }
    if !piece.notches.is_empty() {
        body.push(prop("Notches", value(piece.notches.len().to_string())));
    }
    if piece.closed {
        body.extend(fabric(s, pi, overlays));
        body.push(prop("Quantity", number(s, "piece-qty", f64::from(piece.quantity.max(1)), "", move |s, v| {
            let q = v.round().clamp(1.0, 999.0) as u32;
            s.edit(|p| p.pieces[pi].quantity = q);
        })));
        let pd = piece.particle_distance.unwrap_or(s.sim_settings.particle_distance);
        let mut pd_ctl = length(s, "piece-pd", pd, move |s, v| s.edit(|p| p.pieces[pi].particle_distance = Some(v.clamp(2.0, 200.0))));
        if piece.particle_distance.is_some() {
            pd_ctl = hstack([link("reset-pd", "Auto", move |s| s.edit(|p| p.pieces[pi].particle_distance = None)), pd_ctl]);
        }
        body.push(prop("Mesh edge", pd_ctl));
        if s.pattern.form == DrapeForm::None || piece.placement.is_some() {
            body.extend(placement_section(s, pi));
        }
    }
    body.extend(symmetry(s, pi));
    if piece.closed {
        body.extend(allowance(s, pi));
    }
    body.extend(guides(s, pi));
    body.extend(transform(s));
    body.extend(segments(s, pi));
    ui::card(vec![pattern_crumb(), ui::here(&piece.name)], body)
}

/// What the piece is cut from: the drape's default fabric, a preset, or a
/// fabric of the pattern's own.
fn fabric(s: &State, pi: usize, overlays: &mut Vec<El>) -> Vec<El> {
    /// A choice in the list, and what choosing it does.
    enum Choice {
        Default,
        Preset(&'static str),
        Own(u64),
    }
    let presets = clothes3d_core::fabric::presets();
    let default = format!("Default · {}", s.fabric.name());
    let mut choices: Vec<(String, Option<String>, Choice)> = vec![(default, None, Choice::Default)];
    for p in &presets {
        choices.push((p.name.to_string(), Some(p.description.to_string()), Choice::Preset(p.slug)));
    }
    // Fabrics not from a preset, as an agent or a hand-edited file made them.
    for f in s.pattern.fabrics.iter().filter(|f| f.preset.as_deref().and_then(clothes3d_core::fabric::preset).is_none()) {
        choices.push((format!("{} (own)", f.name), None, Choice::Own(f.id)));
    }
    let current = match s.pattern.fabric_of(pi) {
        None => 0,
        Some(f) => choices.iter().position(|(_, _, c)| match c {
            Choice::Preset(slug) => f.preset.as_deref() == Some(*slug),
            Choice::Own(id) => *id == f.id,
            Choice::Default => false,
        }).unwrap_or(0),
    };
    let labels: Vec<String> = choices.iter().map(|(l, _, _)| l.clone()).collect();
    let details: Vec<Option<String>> = choices.iter().map(|(_, d, _)| d.clone()).collect();
    let picks: std::rc::Rc<Vec<(String, Choice)>> = std::rc::Rc::new(choices.into_iter().map(|(l, _, c)| (l, c)).collect());
    let select = rune_kit::Select::new("piece-fabric", &labels)
        .details(&details)
        .label("Fabric")
        .width(180.0)
        .current(Some(&labels[current]))
        .open(s.fabric_select)
        .on_toggle(|s: &mut State| s.fabric_select = !s.fabric_select)
        .on_close(|s: &mut State| s.fabric_select = false)
        .on_choose(move |s: &mut State, label: &str, _| {
            s.fabric_select = false;
            let Some((_, choice)) = picks.iter().find(|(l, _)| l == label) else { return };
            match *choice {
                Choice::Default => s.edit(|p| {
                    p.set_piece_fabric(pi, None);
                }),
                Choice::Preset(slug) => s.edit(|p| {
                    p.set_piece_fabric(pi, Some(slug));
                }),
                Choice::Own(id) => s.edit(|p| {
                    p.pieces[pi].fabric = Some(id);
                    p.drop_unused_fabrics();
                }),
            }
        })
        .build(theme::kit(), overlays);
    let mut out = vec![prop("Fabric", select)];
    if let Some(f) = s.pattern.fabric_of(pi) {
        let gsm = f.physics.density * 1000.0;
        out.push(note(format!("{} · {gsm:.0} gsm · {}", f.look.weave.name(), f.look.color.to_hex_string())));
    }
    out
}

/// Free 3D placement controls for bags and off-body pieces.
fn placement_section(s: &State, pi: usize) -> Vec<El> {
    let piece = &s.pattern.pieces[pi];
    let mut out = vec![section("3D PLACEMENT", None)];
    let Some(pl) = piece.placement else {
        out.push(prop("Pose", button("place-front", "Place in 3D", move |s| {
            s.edit(|p| p.pieces[pi].placement = Some(Placement3d::new([0.0, 200.0, 0.0], [0.0, 0.0, 0.0])));
        })));
        return out;
    };
    let poses = [
        ("pose-front", "Front", [0.0, 0.0, 0.0]),
        ("pose-back", "Back", [0.0, 180.0, 0.0]),
        ("pose-base", "Base", [90.0, 0.0, 0.0]),
    ];
    let presets = poses.into_iter().map(|(id, label, rot)| {
        button(id, label, move |s| s.edit(|p| if let Some(pl) = &mut p.pieces[pi].placement { pl.rotation = rot; }))
    }).chain([link("pose-clear", "Auto", move |s| s.edit(|p| p.pieces[pi].placement = None))]);
    out.push(prop("Preset", hstack(presets)));
    for (axis, label, id) in [(0, "Pos X", "pos-x"), (1, "Pos Y", "pos-y"), (2, "Pos Z", "pos-z")] {
        out.push(prop(label, length(s, id, pl.position[axis], move |s, v| {
            s.edit(|p| if let Some(pl) = &mut p.pieces[pi].placement { pl.position[axis] = v; });
        })));
    }
    for (axis, label, id) in [(0, "Rot X", "rot-x"), (1, "Rot Y", "rot-y"), (2, "Rot Z", "rot-z")] {
        out.push(prop(label, number(s, id, pl.rotation[axis], "°", move |s, v| {
            s.edit(|p| if let Some(pl) = &mut p.pieces[pi].placement { pl.rotation[axis] = v; });
        })));
    }
    out.push(switch("pose-flip", "Back side out", pl.flipped, move |s| {
        s.edit(|p| if let Some(pl) = &mut p.pieces[pi].placement { pl.flipped = !pl.flipped; });
    }));
    out
}

/// Links to other pieces (linked copies, mirror images) and halves; making
/// a linked lining or linking to a piece of the same shape.
fn symmetry(s: &State, pi: usize) -> Vec<El> {
    let pieces = &s.pattern.pieces;
    let mut out = Vec::new();
    for (k, m) in s.pattern.symmetries.iter().enumerate().filter(|(_, m)| m.touches(pi)) {
        let other = &pieces[if m.a == pi { m.b } else { m.a }].name;
        let what = match (m.is_halves(), m.axis().is_some()) {
            (true, _) => "Linked halves".to_owned(),
            (false, true) => format!("Mirrors {other}"),
            (false, false) => format!("Copy of {other}"),
        };
        out.push(prop("Linked", value(what).truncate()));
        if !m.is_halves() {
            let own = m.own_allowance;
            out.push(switch(&format!("own-allowance-{k}"), "Own seam allowance", own, move |s| {
                s.edit(|p| p.symmetries[k].own_allowance = !own);
            }));
        }
    }
    if s.pattern.is_linked(pi) {
        out.push(prop("", link("unlink", "Unlink to edit apart", State::unlink)));
    }
    if pieces[pi].closed {
        out.push(prop("Linked copy", hstack([
            button("linked-copy", "Lining", move |s| s.duplicate_linked(pi, false)),
            button("linked-mirror", "Mirrored", move |s| s.duplicate_linked(pi, true)),
        ])));
        // Pieces of the same shape it could be linked to.
        let n = pieces[pi].points.len();
        let same: Vec<usize> = (0..pieces.len())
            .filter(|&j| j != pi && pieces[j].closed && pieces[j].points.len() == n && s.pattern.link_between(pi, j).is_none())
            .take(4)
            .collect();
        if !same.is_empty() {
            out.push(prop("Link to", hstack(same.into_iter().map(|j| {
                link(&format!("link-to-{j}"), &s.pattern.pieces[j].name, move |s| s.link_to(pi, j))
            }))));
        }
    }
    out
}

fn allowance(s: &State, pi: usize) -> Vec<El> {
    let u = s.settings.lengths();
    let piece = &s.pattern.pieces[pi];
    let mut out = Vec::new();
    let inset_w = if piece.seam_allowance > 0.0 { piece.seam_allowance } else { s.settings.seam_allowance };
    let draft = prop("From cut line", hstack([
        segmented("inset-corners", &["Keep", "Auto", "Bevel"], Some(s.inset_corners), |s, i| s.inset_corners = i),
        ui::action("inset", &format!("Inset {}", u.format(inset_w)), true, "Take the outline as drawn to be the cut line: move it in by the allowance to make the sew line", move |s| s.inset_to_sew_line(pi, inset_w)),
    ]));
    if !piece.has_allowance() {
        let w = s.settings.seam_allowance;
        out.push(prop("Allowance", button("add-allowance", &format!("Add {}", u.format(w)), move |s| s.set_allowance(pi, w))));
        out.push(draft);
        return out;
    }
    out.push(prop("Allowance", hstack([
        link("remove-allowance", "Remove", move |s| s.set_allowance(pi, 0.0)),
        length(s, "piece-allowance", piece.seam_allowance, move |s, v| s.edit(|p| p.pieces[pi].seam_allowance = v.max(0.0))),
    ])));
    let own = piece.points.iter().filter(|p| p.allowance.is_some()).count();
    if own > 0 {
        let t = if own == 1 { "1 segment has its own".to_string() } else { format!("{own} segments have their own") };
        out.push(prop(&t, link("reset-allowance", "Reset ↺", move |s| s.edit(|p| p.pieces[pi].clear_allowance_overrides()))));
    }
    out.push(draft);
    out
}

fn transform(s: &State) -> Vec<El> {
    let can = s.can_unfold();
    let fold = "Select a straight edge of a closed piece first";
    vec![
        section("TRANSFORM", None),
        prop("Rotate", hstack([
            button("rot-cw", "↻", |s| s.rotate(-90.0)),
            button("rot-ccw", "↺", |s| s.rotate(90.0)),
            number(s, "rotate-angle", s.rotate_angle, "°", |s, v| s.rotate_angle = v),
            button("rot-apply", "Apply", |s| s.rotate(s.rotate_angle)),
        ])),
        prop("Flip", hstack([button("flip-h", "Horizontal", |s| s.flip(true)), button("flip-v", "Vertical", |s| s.flip(false))])),
        prop("Copy", hstack([button("duplicate", "Duplicate", |s| s.duplicate(false)), button("mirrored", "Mirrored", |s| s.duplicate(true))])),
        prop("Unfold", hstack([
            action("unfold", "Unfold", can, if can { "Mirror across the selected straight edge and merge (U)" } else { fold }, |s| s.unfold(false)),
            action("unfold-sym", "Symmetric", can, if can { "Unfold and keep the halves linked (Shift+U)" } else { fold }, |s| s.unfold(true)),
        ])),
    ]
}

/// Mark guides placed on piece `pi`: each one's marks, editable (every
/// placement follows), and the placement's direction.
fn guides(s: &State, pi: usize) -> Vec<El> {
    let placed = s.pattern.guides_on(pi);
    if placed.is_empty() {
        return Vec::new();
    }
    let mut out = vec![section("MARK GUIDES", Some(placed.len().to_string()))];
    for (g, k) in placed {
        let guide = &s.pattern.guides[g];
        let others = guide.placements.len() - 1;
        out.push(row().w_full().min_h(theme::ROW_H).items_center().gap(6.0)
            .child(text(guide.name.clone()).font(type_::BODY).color(theme::ink()))
            .child(text(if others == 0 { "here only".to_string() } else { format!("+{others} more") }).font(type_::LABEL).color(theme::faint()))
            .child(spacer())
            .child(link(&format!("guide-flip-{g}-{k}"), "Flip", move |s| s.edit(|p| {
                let pl = &mut p.guides[g].placements[k];
                std::mem::swap(&mut pl.start, &mut pl.end);
            })))
            .child(link(&format!("guide-off-{g}-{k}"), "Remove", move |s| s.edit(|p| p.remove_guide_placement(g, k, false)))));
        for (j, h) in guide.holes.iter().enumerate() {
            out.push(prop(&format!("Hole {}", j + 1), hstack([
                length(s, &format!("guide-{g}-hole-{j}-x"), h.x, move |s, v| s.edit(|p| p.guides[g].holes[j].x = v)),
                length(s, &format!("guide-{g}-hole-{j}-y"), h.y, move |s, v| s.edit(|p| p.guides[g].holes[j].y = v)),
            ])));
        }
        for (j, l) in guide.lines.iter().enumerate() {
            let Some(&first) = l.first() else { continue };
            out.push(prop(&format!("Line {}", j + 1), hstack([
                length(s, &format!("guide-{g}-line-{j}-x"), first.x, move |s, v| s.edit(|p| shift_line(&mut p.guides[g].lines[j], Vec2::new(v - first.x, 0.0)))),
                length(s, &format!("guide-{g}-line-{j}-y"), first.y, move |s, v| s.edit(|p| shift_line(&mut p.guides[g].lines[j], Vec2::new(0.0, v - first.y)))),
            ])));
        }
    }
    out.push(note("Along the edge, then in from it. Moving a guide's mark on any piece moves it everywhere."));
    out
}

fn shift_line(line: &mut [Vec2], d: Vec2) {
    for p in line {
        *p = *p + d;
    }
}

/// Mark guides along segment `seg` of piece `pi`: make one from the marks
/// beside it, or place one here.
fn guide_edge(s: &State, pi: usize, seg: usize) -> Vec<El> {
    let (start, end) = (OutlinePos::new(seg, 0.0), OutlinePos::new(seg, 1.0));
    let mut out = vec![section("MARK GUIDE", None)];
    out.push(prop("New", button("guide-new", "From marks here", move |s| s.new_guide(pi, start, end))));
    for (g, guide) in s.pattern.guides.iter().enumerate() {
        out.push(prop(&guide.name, hstack([
            button(&format!("guide-place-{g}"), "Place →", move |s| s.place_guide(g, pi, start, end)),
            button(&format!("guide-place-rev-{g}"), "← Place", move |s| s.place_guide(g, pi, end, start)),
        ])));
    }
    out
}

/// Seam badges `(tag, seam)` along segment `seg` of piece `pi`.
fn badges(s: &State, pi: usize, seg: usize) -> Vec<(String, usize)> {
    let n = s.pattern.pieces[pi].segment_count();
    let mut out = Vec::new();
    for (si, seam) in s.pattern.seams.iter().enumerate() {
        for (side, span) in ["A", "B"].into_iter().zip(seam.spans()) {
            if span.on_outline_of(pi) && span.covers_segment(n, seg) {
                out.push((format!("{}{side}", si + 1), si));
            }
        }
    }
    out
}

fn segments(s: &State, pi: usize) -> Vec<El> {
    let piece = &s.pattern.pieces[pi];
    let n = piece.segment_count();
    if n == 0 {
        return Vec::new();
    }
    let mut out = vec![
        section("SEGMENTS", Some(n.to_string())),
        prop("Lengths move", segmented("moves", &["End", "Start"], Some(usize::from(s.settings.length_moves_start)), |s, i| {
            s.settings.length_moves_start = i == 1;
            s.save_settings();
        })),
    ];
    for seg in 0..n {
        let tag = segment_tag(s, pi, seg);
        let mut r = row().w_full().min_h(theme::ROW_H).items_center().gap(6.0)
            .child(tag)
            .child(length(s, &format!("seg-len-{seg}"), piece.segment_length(seg), move |s, v| s.set_segment_length(pi, seg, v)));
        if piece.closed {
            let own = piece.points[seg].allowance.is_some();
            r = r.child(text(if own { "own" } else { "" }).font(type_::LABEL).color(theme::accent()));
        }
        r = r.child(spacer());
        for (t, si) in badges(s, pi, seg) {
            r = r.child(ui::pill(t, theme::seam(si)));
        }
        out.push(r);
    }
    if !s.sel.segments.is_empty() {
        let any_curved = s.sel.segments.iter().any(|&(p, sg)| s.pattern.pieces[p].segment_is_curved(sg));
        out.push(row().pt(6.0).child(action("straighten", "Remove curvature", any_curved, "Make the selected edges straight (Shift+C)", State::straighten)));
    }
    out
}

/// One edge: its length, shape and allowance, and the seams along it.
fn segment_card(s: &State, pi: usize, seg: usize) -> El {
    let piece = &s.pattern.pieces[pi];
    let (a, b) = piece.segment_ends(seg);
    let curved = piece.segment_is_curved(seg);
    let mut body = vec![
        title(format!("s{seg}")),
        subtitle(format!("{} · p{a} to p{b}", piece.name)),
        prop("Length", length(s, "segment-length", piece.segment_length(seg), move |s, v| s.set_segment_length(pi, seg, v))),
        prop("Edits move", segmented("edit-moves", &["End", "Start"], Some(usize::from(s.settings.length_moves_start)), |s, i| {
            s.settings.length_moves_start = i == 1;
            s.save_settings();
        })),
        prop("Shape", segmented("seg-shape", &["Straight", "Curve"], Some(usize::from(curved)), move |s, i| {
            if i == 0 {
                s.edit(|p| p.pieces[pi].straighten_segment(seg));
            } else {
                s.edit(|p| bend_outward(&mut p.pieces[pi], seg));
            }
        })),
    ];
    if piece.closed {
        let own = piece.points[seg].allowance.is_some();
        let mut items = vec![];
        if own {
            items.push(link("seg-allowance-reset", "own ↺", move |s| s.edit(|p| p.pieces[pi].points[seg].allowance = None)));
        } else {
            items.push(text("from piece").font(type_::LABEL).color(theme::faint()));
        }
        items.push(length(s, "segment-allowance", piece.segment_allowance(seg), move |s, v| s.edit(|p| p.pieces[pi].points[seg].allowance = Some(v.max(0.0)))));
        body.push(prop("Allowance", hstack(items)));
    }
    body.extend(sewn_to(s, pi, seg));
    if piece.closed {
        body.extend(guide_edge(s, pi, seg));
    }
    ui::card(vec![pattern_crumb(), piece_crumb(s, pi), ui::here(&format!("s{seg}"))], body)
}

/// Seams along segment `seg` of piece `pi`, with which side of each it is.
fn along(s: &State, pi: usize, seg: usize) -> Vec<(usize, usize)> {
    let n = s.pattern.pieces[pi].segment_count();
    s.pattern.seams.iter().enumerate().flat_map(|(si, seam)| {
        seam.spans().into_iter().enumerate().filter(|(_, sp)| sp.on_outline_of(pi) && sp.covers_segment(n, seg)).map(move |(side, _)| (si, side))
    }).collect()
}

fn sewn_to(s: &State, pi: usize, seg: usize) -> Vec<El> {
    let pieces = &s.pattern.pieces;
    let seams = along(s, pi, seg);
    let mut out = vec![section("SEWN TO", (!seams.is_empty()).then(|| seams.len().to_string()))];
    if seams.is_empty() {
        out.push(note("Not sewn yet. Sew it to another edge with the sewing tool (S)."));
        return out;
    }
    let u = s.settings.lengths();
    for (si, side) in seams {
        let spans = s.pattern.seams[si].spans();
        let (mine, theirs) = (spans[side], spans[1 - side]);
        let (lm, lt) = (mine.length(pieces), theirs.length(pieces));
        let other = pieces[theirs.piece].name.clone();
        out.push(
            row().key(&format!("sewn-{si}")).role("button").label(&other).h(theme::ROW_H).items_center().gap(theme::GAP).on_press(move |s: &mut State| s.sel.select_seam(si, false))
                .on_hover_change(light(si))
                .child(ui::pill((si + 1).to_string(), theme::seam(si)))
                .child(text(format!("{other} · seam {}", si + 1)).font(type_::BODY).color(theme::ink())),
        );
        out.push(prop("This edge", value(u.format(lm))));
        out.push(prop(&other, value(u.format(lt))));
        out.push(prop("Difference", colored(u.number(lm - lt), diff_color(s, lm - lt))));
        if (lm - lt).abs() > 1e-6 {
            out.push(row().pb(6.0).child(ui::primary(&format!("match-{si}"), &format!("Match to {}", u.format(lt)), move |s| s.match_seam(si, side, seg))));
        }
    }
    out
}

/// Curve a straight segment gently outward: its middle bows out by an
/// eighth of its length, away from the inside of a closed piece.
pub fn bend_outward(piece: &mut Piece, seg: usize) {
    let (a, b) = piece.segment_ends(seg);
    let chord = piece.points[b].pos - piece.points[a].pos;
    let side = if piece.closed && piece.area() < 0.0 { -1.0 } else { 1.0 };
    let outward = Vec2::new(chord.y, -chord.x) * (side / 8.0);
    let handles = piece.segment_handles(seg);
    piece.bend_segment(seg, 0.5, handles, outward);
}

const KINDS: [(LineKind, &str); 5] = [
    (LineKind::Mark, "Mark"),
    (LineKind::Stitch, "Stitch"),
    (LineKind::DEFAULT_FOLD, "Fold"),
    (LineKind::LengthenShorten, "L/S"),
    (LineKind::Cutout, "Cut"),
];

/// One internal line: what it marks, a fold's angle, its length, and the
/// reshaping it allows.
fn line_card(s: &State, pi: usize, li: usize) -> El {
    let piece = &s.pattern.pieces[pi];
    let line = &piece.internals[li];
    let name = format!("Line {}", li + 1);
    let mut body = vec![
        title(&name),
        subtitle(format!("{} · {} points · {}", piece.name, line.points.len(), if line.closed { "closed" } else { "open" })),
        prop("Length", value(s.settings.lengths().format(line.perimeter()))),
    ];
    if !line.closed {
        let ends = match line.anchors {
            [Some(_), Some(_)] => "both on the outline",
            [Some(_), None] => "start on the outline",
            [None, Some(_)] => "end on the outline",
            [None, None] => "free",
        };
        body.push(prop("Ends", text(ends).font(type_::BODY).color(theme::muted())));
    }
    let chosen = KINDS.iter().position(|(k, _)| std::mem::discriminant(k) == std::mem::discriminant(&line.kind));
    let labels: Vec<&str> = KINDS.iter().map(|k| k.1).collect();
    body.push(prop("Marks", segmented("line-kind", &labels, chosen, move |s, i| {
        s.edit(|p| p.pieces[pi].internals[li].kind = KINDS[i].0);
    })));
    if let LineKind::Fold { angle } = line.kind {
        body.push(prop("Fold angle", number(s, "fold-angle", angle, "°", move |s, v| {
            s.edit(|p| p.pieces[pi].internals[li].kind = LineKind::Fold { angle: v.clamp(0.0, 360.0) });
        })));
    }
    if line.points.len() >= 3 {
        body.push(switch("line-closed", "Closed", line.closed, move |s| s.edit(|p| {
            let l = &mut p.pieces[pi].internals[li];
            l.closed = !l.closed;
        })));
    }
    body.push(row().pt(6.0).child(button("delete-line", "Delete line", State::delete_selection)));
    body.extend(reshape(s, pi, li));
    ui::card(vec![pattern_crumb(), piece_crumb(s, pi), ui::here(&name)], body)
}

/// Cut, lengthen or spread the piece along a line from outline to outline.
fn reshape(s: &State, pi: usize, li: usize) -> Vec<El> {
    let piece = &s.pattern.pieces[pi];
    let line = &piece.internals[li];
    let mut out = vec![section("RESHAPE", None)];
    if !piece.closed || line.closed || line.anchors.iter().any(Option::is_none) {
        out.push(note("A line from the outline to the outline can cut, lengthen or spread the piece"));
        return out;
    }
    out.push(prop("Amount", length(s, "reshape-amount", s.settings.reshape_amount, |s, v| {
        s.settings.reshape_amount = v.max(0.0);
        s.save_settings();
    })));
    out.push(prop("Length", hstack([
        button("lengthen", "Lengthen", move |s| s.reshape(pi, li, false, 1.0)),
        button("shorten", "Shorten", move |s| s.reshape(pi, li, false, -1.0)),
    ])));
    out.push(prop("Pivot", segmented("pivot", &["Start", "End"], Some(s.spread_pivot), |s, i| s.spread_pivot = i)));
    out.push(prop("Spread", hstack([
        button("spread", "Open", move |s| s.reshape(pi, li, true, 1.0)),
        button("overlap", "Overlap", move |s| s.reshape(pi, li, true, -1.0)),
    ])));
    out.push(switch("sew-cuts", "Sew cut edges back together", s.settings.sew_cuts, |s| {
        s.settings.sew_cuts = !s.settings.sew_cuts;
        s.save_settings();
    }));
    out.push(row().pt(4.0).child(button("cut", "Cut piece along line", move |s| s.cut(pi, li))));
    out
}

fn hole_card(s: &State, pi: usize, h: usize) -> El {
    let at = s.pattern.pieces[pi].drill_holes[h];
    let name = format!("Hole {}", h + 1);
    let body = vec![
        title(&name),
        subtitle(format!("A drill hole in {}", s.pattern.pieces[pi].name)),
        prop("X", length(s, "hole-x", at.x, move |s, v| s.edit(|p| p.pieces[pi].drill_holes[h].x = v))),
        prop("Y", length(s, "hole-y", at.y, move |s, v| s.edit(|p| p.pieces[pi].drill_holes[h].y = v))),
        row().pt(6.0).child(button("delete-hole", "Delete hole", State::delete_selection)),
    ];
    ui::card(vec![pattern_crumb(), piece_crumb(s, pi), ui::here(&name)], body)
}

/// One notch: where it is along its edge, and where it's sewn to.
fn notch_card(s: &State, pi: usize, i: usize) -> El {
    let u = s.settings.lengths();
    let piece = &s.pattern.pieces[pi];
    let at = piece.notches[i].at;
    let name = format!("Notch {}", i + 1);
    let mut body = vec![
        title(&name),
        subtitle(format!("On {} · edge s{}, {} long", piece.name, at.seg, u.format(piece.segment_length(at.seg)))),
        prop("Distance", length(s, "notch-distance", piece.notch_distance(i), move |s, v| {
            s.edit(|p| {
                let to = p.pieces[pi].pos_on_segment(at.seg, v);
                p.move_notch(pi, i, to);
            });
        })),
    ];
    let partners = s.pattern.notch_partners(pi, i);
    if partners.is_empty() {
        body.push(note("Not on a seam: nothing to match"));
    } else {
        body.push(section("SEWN TO", Some(partners.len().to_string())));
        let mut missing = false;
        for m in &partners {
            let other = &s.pattern.pieces[m.piece];
            let matched = other.notch_near(other.eval_pos(m.at), (m.piece == pi).then_some(i)).is_some();
            missing |= !matched;
            let state = if matched { colored("matched", theme::ok()) } else { colored("no match", theme::warn()) };
            body.push(prop(&format!("{} · seam {}", other.name, m.seam + 1), state));
        }
        if missing {
            body.push(row().pt(4.0).child(button("match-notch", "Add matching notches", move |s| s.edit(|p| drop(p.match_notch(pi, i))))));
        }
    }
    body.push(row().pt(6.0).child(button("delete-notch", "Delete notch", State::delete_selection)));
    ui::card(vec![pattern_crumb(), piece_crumb(s, pi), ui::here(&name)], body)
}

/// The grain line: the way the warp runs, which the drape follows.
fn grain_card(s: &State, pi: usize) -> El {
    let piece = &s.pattern.pieces[pi];
    let g = piece.grain_line();
    let set = move |deg: f64| move |s: &mut State| s.edit(|p| {
        let piece = &mut p.pieces[pi];
        piece.grain = Some(piece.grain_line().at_angle(deg));
    });
    let body = vec![
        title("Grain line"),
        subtitle(format!("{} · the warp runs along it in the drape", piece.name)),
        prop("Angle", number(s, "grain-angle", g.angle(), "°", move |s, v| set(v)(s))),
        prop("Set", hstack([button("grain-straight", "Straight", set(0.0)), button("grain-bias", "Bias", set(45.0)), button("grain-cross", "Cross", set(90.0))])),
        prop("Length", value(s.settings.lengths().format(g.length()))),
        note(if piece.grain.is_some() { "Drag its ends to move it" } else { "Straight up the table until you turn it or the piece" }),
    ];
    ui::card(vec![pattern_crumb(), piece_crumb(s, pi), ui::here("Grain line")], body)
}

fn kind_choice(kinds: &[PointKind]) -> Option<usize> {
    match kinds {
        [first, ..] if kinds.iter().all(|k| k == first) => Some(usize::from(*first == PointKind::Curve)),
        _ => None,
    }
}

fn points_card(s: &State) -> El {
    let n = s.sel.points.len();
    let piece = s.sel.points[0].piece;
    let one = s.sel.points.iter().all(|r| r.piece == piece);
    let kinds: Vec<PointKind> = s.sel.points.iter().map(|r| r.get(&s.pattern).kind).collect();
    let any_handles = s.sel.points.iter().any(|r| r.get(&s.pattern).has_handles());
    let body = vec![
        title(format!("{n} points")),
        subtitle(if one { s.pattern.pieces[piece].name.clone() } else { "on several pieces".into() }),
        prop("Type", segmented("points-kind", &["Corner", "Smooth"], kind_choice(&kinds), |s, i| {
            s.set_point_kind(if i == 0 { PointKind::Turn } else { PointKind::Curve })
        })),
        prop("Handles", action("clear-handles", "Clear", any_handles, "Back to automatic smoothing", State::clear_handles)),
    ];
    let mut crumbs = vec![pattern_crumb()];
    if one {
        crumbs.push(piece_crumb(s, piece));
    }
    crumbs.push(ui::here(&format!("{n} points")));
    ui::card(crumbs, body)
}

/// Try a fallible pattern edit on a copy; commit with a checkpoint on success,
/// or show the error in the status bar.
fn try_edit<E: Into<String>>(s: &mut State, f: impl FnOnce(&mut Pattern) -> Result<(), E>) {
    let mut next = s.pattern.clone();
    match f(&mut next) {
        Ok(()) => {
            s.checkpoint();
            s.pattern = next;
            s.edited();
        }
        Err(e) => s.message(e),
    }
}

fn point_card(s: &State, r: PointRef) -> El {
    let p = *r.get(&s.pattern);
    let piece = &s.pattern.pieces[r.piece];
    let on = match r.line {
        Some(li) => format!("internal line {} of {}", li + 1, piece.name),
        None => piece.name.clone(),
    };
    let kind = if p.kind == PointKind::Curve { "smooth point" } else { "corner" };
    let set = move |s: &mut State, f: &dyn Fn(&mut Vec2, f64), v: f64| {
        let before = s.pattern.clone();
        s.checkpoint();
        f(&mut r.path_mut(&mut s.pattern).points_mut()[r.point].pos, v);
        if r.line.is_none() {
            s.pattern.mirror_changes(&before, Some((r.piece, r.point)));
        }
        s.pattern.follow_anchors(&before);
        s.edited();
    };
    let handles = if p.has_handles() {
        button("clear-handle", "Clear", State::clear_handles)
    } else {
        text(if p.kind == PointKind::Curve { "automatic" } else { "none" }).font(type_::BODY).color(theme::muted())
    };
    let mut body = vec![
        title(format!("p{}", r.point)),
        subtitle(format!("A {kind} of {on}")),
        prop("X", length(s, "point-x", p.pos.x, move |s, v| set(s, &|pos, v| pos.x = v, v))),
        prop("Y", length(s, "point-y", p.pos.y, move |s, v| set(s, &|pos, v| pos.y = v, v))),
        prop("Type", segmented("point-kind", &["Corner", "Smooth"], Some(usize::from(p.kind == PointKind::Curve)), |s, i| {
            s.set_point_kind(if i == 0 { PointKind::Turn } else { PointKind::Curve })
        })),
        prop("Handles", handles),
    ];
    if r.line.is_none() {
        if piece.closed && p.kind == PointKind::Turn {
            let chosen = CutCorner::ALL.iter().position(|&c| c == p.corner);
            body.push(prop("Cut corner", segmented("cut-corner", &["Auto", "Sharp", "Bevel"], chosen, move |s, i| {
                s.edit(|pat| pat.pieces[r.piece].points[r.point].corner = CutCorner::ALL[i]);
            })));
            let radius = s.settings.reshape_amount.max(5.0);
            body.push(prop("Corner", hstack([
                button("fillet-corner", "Fillet", move |s| try_edit(s, |p| p.fillet_corner(r.piece, r.point, radius))),
                button("box-corner", "Box cut", move |s| try_edit(s, |p| p.box_corner(r.piece, r.point, radius, radius, true))),
            ])));
        }
        body.extend(point_edges(s, r.piece, r.point));
    }
    ui::card(vec![pattern_crumb(), piece_crumb(s, r.piece), ui::here(&format!("p{}", r.point))], body)
}

/// The outline edges meeting at point `point`, their lengths, and the
/// seams along them with how far each is off.
fn point_edges(s: &State, pi: usize, point: usize) -> Vec<El> {
    let piece = &s.pattern.pieces[pi];
    let n = piece.segment_count();
    let before = if piece.closed { Some((point + n - 1) % n) } else { point.checked_sub(1) };
    let after = (point < n).then_some(point);
    let edges: Vec<usize> = before.into_iter().chain(after).filter(|&seg| seg < n).collect();
    if edges.is_empty() {
        return Vec::new();
    }
    let mut out = vec![section("EDGES", None)];
    let mut seams = Vec::new();
    for &seg in &edges {
        let (a, b) = piece.segment_ends(seg);
        let other = if a == point { b } else { a };
        let mut r = row().w_full().min_h(theme::ROW_H).items_center().gap(6.0)
            .child(segment_tag(s, pi, seg))
            .child(text(format!("to p{other}")).font(type_::LABEL).color(theme::faint()))
            .child(spacer());
        for (t, si) in badges(s, pi, seg) {
            r = r.child(ui::pill(t, theme::seam(si)));
        }
        out.push(r.child(length(s, &format!("edge-len-{seg}"), piece.segment_length(seg), move |s, v| s.set_segment_length(pi, seg, v))));
        seams.extend(along(s, pi, seg).into_iter().map(|(si, side)| (si, side, seg)));
    }
    if seams.is_empty() {
        return out;
    }
    out.push(section("SEAMS HERE", Some(seams.len().to_string())));
    let (pieces, u) = (&s.pattern.pieces, s.settings.lengths());
    for (si, side, seg) in seams {
        let spans = s.pattern.seams[si].spans();
        let (lm, lt) = (spans[side].length(pieces), spans[1 - side].length(pieces));
        let other = &pieces[spans[1 - side].piece].name;
        let mut r = row().key(&format!("here-{si}")).role("button").label(&format!("Seam {}", si + 1)).w_full().min_h(theme::ROW_H).px(4.0).items_center().gap(theme::GAP).radius(6.0)
            .hover(theme::raised())
            .on_press(move |s: &mut State| s.sel.select_seam(si, false))
            .on_hover_change(light(si))
            .child(ui::pill((si + 1).to_string(), theme::seam(si)))
            .child(text(format!("s{seg} ↔ {other}")).font(type_::BODY).color(theme::ink()).truncate())
            .child(spacer())
            .child(colored(u.number(lm - lt), diff_color(s, lm - lt)));
        if (lm - lt).abs() > s.settings.seam_tolerance {
            r = r.child(ui::button(&format!("here-match-{si}"), "Match", move |s| s.match_seam(si, side, seg)));
        }
        out.push(r);
    }
    out
}

/// A segment's tag; a click selects it, Shift adds it.
fn segment_tag(s: &State, pi: usize, seg: usize) -> El {
    let selected = s.sel.segments.contains(&(pi, seg));
    let curved = s.pattern.pieces[pi].segment_is_curved(seg);
    el().key(&format!("seg-{seg}")).role("button").label(&format!("s{seg}")).w(44.0).h(26.0).radius(5.0).items_center().justify_center()
        .fill(if selected { theme::accent() } else { theme::raised() })
        .hover(if selected { theme::accent() } else { theme::raised_hover() })
        .on_press_tx(move |s: &mut State, tx| s.sel.select_segment(pi, seg, tx.mods().shift))
        .child(text(format!("s{seg}{}", if curved { "~" } else { "" })).font(crate::MONO).color(if selected { theme::on_accent() } else { theme::ink() }))
}

fn seam_card(s: &State, i: usize) -> El {
    let seam = s.pattern.seams[i];
    let pieces = &s.pattern.pieces;
    let u = s.settings.lengths();
    let [la, lb] = seam.spans().map(|sp| sp.length(pieces));
    let mut body = vec![
        hstack([ui::pill((i + 1).to_string(), theme::seam(i)), title(format!("{} ↔ {}", pieces[seam.a.piece].name, pieces[seam.b.piece].name))]),
        subtitle(format!("Seam {}", i + 1)),
    ];
    for (label, sp, len) in [("Edge A", seam.a, la), ("Edge B", seam.b, lb)] {
        let p = &pieces[sp.piece];
        let on = match sp.line.and_then(|id| p.line_index(id)) {
            Some(li) => format!("{} line {}", p.name, li + 1),
            None => p.name.clone(),
        };
        body.push(prop(&format!("{label} · {on}"), value(u.format(len))));
    }
    body.push(prop("Difference", colored(u.number(la - lb), if seam.ease { theme::muted() } else { diff_color(s, la - lb) })));
    body.push(switch("seam-ease", "Intentional ease", seam.ease, move |s| s.edit(|p| p.seams[i].ease = !p.seams[i].ease)));
    body.push(prop("Notches", button("seam-walk", "Walk this seam", move |s| {
        let seam = s.pattern.seams[i];
        s.set_tool(crate::tools::Tool::Walk);
        s.walk = Some(crate::walk::Walk { replaces: Some(i), ..crate::walk::Walk::new(seam.a, seam.b) });
    })));
    let b_closed = pieces[seam.b.piece].closed;
    body.push(prop("Edge B", hstack([
        button("seam-flip", "Flip", move |s| s.edit(|p| p.seams[i].b = p.seams[i].b.reversed())),
        action("seam-other", "Other way", b_closed, "Take the other way around piece B", move |s| s.edit(|p| p.seams[i].b.forward = !p.seams[i].b.forward)),
    ])));
    body.push(row().pt(6.0).child(button("delete-seam", "Delete seam", State::delete_selection)));
    ui::card(vec![pattern_crumb(), ui::here(&format!("Seam {}", i + 1))], body)
}

fn seams_card(s: &State) -> El {
    let n = s.sel.seams.len();
    let pieces = &s.pattern.pieces;
    let u = s.settings.lengths();
    let mut totals = [0.0; 2];
    let mut body = vec![title(format!("{n} seams"))];
    for &i in &s.sel.seams {
        let seam = &s.pattern.seams[i];
        let [la, lb] = seam.spans().map(|sp| sp.length(pieces));
        totals[0] += la;
        totals[1] += lb;
        body.push(row().h(theme::ROW_H).items_center().gap(theme::GAP)
            .child(ui::pill((i + 1).to_string(), theme::seam(i)))
            .child(text(format!("{} ↔ {}", pieces[seam.a.piece].name, pieces[seam.b.piece].name)).font(type_::BODY).color(theme::ink())));
    }
    body.push(prop("Edges A", value(u.format(totals[0]))));
    body.push(prop("Edges B", value(u.format(totals[1]))));
    body.push(prop("Difference", colored(u.number(totals[0] - totals[1]), diff_color(s, totals[0] - totals[1]))));
    body.push(row().pt(6.0).gap(6.0)
        .child(button("seams-flip", "Flip B", |s| {
            let sel = s.sel.seams.clone();
            s.edit(|p| sel.iter().for_each(|&i| p.seams[i].b = p.seams[i].b.reversed()));
        }))
        .child(button("seams-swap", "Swap A/B", |s| {
            let sel = s.sel.seams.clone();
            s.edit(|p| sel.iter().for_each(|&i| {
                let seam = &mut p.seams[i];
                std::mem::swap(&mut seam.a, &mut seam.b);
            }));
        }))
        .child(button("seams-delete", &format!("Delete {n}"), State::delete_selection)));
    ui::card(vec![pattern_crumb(), ui::here(&format!("{n} seams"))], body)
}

/// Pointing at a seam's row lights the seam on the canvas.
fn light(i: usize) -> impl Fn(&mut State, bool, &mut rune::Tx) + 'static {
    move |s, inside, _| {
        if inside {
            s.seam_hover = Some(i);
        } else if s.seam_hover == Some(i) {
            s.seam_hover = None;
        }
    }
}

/// Seam `i` is under the pointer on a canvas.
fn lit(s: &State, i: usize) -> bool {
    matches!(s.hover, Some((_, crate::edit::Hit::Seam(h))) if h == i)
}

/// Every seam (or only piece `only`'s), its pieces and length difference;
/// a click selects it.
fn seam_list(s: &State, only: Option<usize>) -> El {
    let mut c = col().w_full().gap(2.0);
    let shown: Vec<usize> = (0..s.pattern.seams.len())
        .filter(|&i| only.is_none_or(|pi| s.pattern.seams[i].spans().iter().any(|sp| sp.piece == pi)))
        .collect();
    if shown.is_empty() {
        if only.is_some() {
            return c.child(section("SEAMS", None)).child(note("Not sewn to anything yet. Sew its edges with the sewing tool (S)."));
        }
        if s.tool.sewing() {
            c = c.child(section("SEAMS", None)).child(note("No seams yet. Sew edges with free sewing (S) or M:N sewing (M)."));
        }
        return c;
    }
    let pieces = &s.pattern.pieces;
    let check = shown.iter().filter(|&&i| over_tolerance(s, i)).count();
    let summary = match check {
        0 => shown.len().to_string(),
        n => format!("{} · {n} to check", shown.len()),
    };
    c = c.child(section("SEAMS", Some(summary)));
    let u = s.settings.lengths();
    for i in shown {
        let seam = &s.pattern.seams[i];
        let [la, lb] = seam.spans().map(|sp| sp.length(pieces));
        let selected = s.sel.seams.contains(&i);
        c = c.child(
            row().key(&format!("seam-row-{i}")).role("button").label(&format!("Seam {}", i + 1)).w_full().h(theme::ROW_H).px(6.0).items_center().gap(theme::GAP).radius(6.0)
                .fill(if selected { theme::selected_fill() } else if lit(s, i) { theme::raised() } else { theme::with_alpha(theme::panel(), 0.0) })
                .hover(theme::raised())
                .on_press_tx(move |s: &mut State, tx| s.sel.select_seam(i, tx.mods().shift))
                .on_hover_change(light(i))
                .child(ui::pill((i + 1).to_string(), theme::seam(i)))
                .child(text(format!("{} ↔ {}", pieces[seam.a.piece].name, pieces[seam.b.piece].name)).font(type_::BODY).color(theme::ink()).truncate())
                .child(spacer())
                .child(colored(u.number(la - lb), if seam.ease { theme::muted() } else { diff_color(s, la - lb) })),
        );
    }
    c
}

/// Snapping, units, display and drafting defaults.
fn drafting(s: &State) -> El {
    let st = &s.settings;
    let mut c = col().w_full().gap(2.0)
        .child(section("UNITS & DISPLAY", None))
        .child(prop("Units", segmented("units", &["mm", "in"], Some(usize::from(st.units != clothes3d_core::units::Units::Millimeters)), |s, i| {
            if usize::from(s.settings.units != clothes3d_core::units::Units::Millimeters) != i {
                s.settings.toggle_units();
                s.save_settings();
            }
        })))
        .child(switch("show-lengths", "Edge lengths (L)", st.show_lengths, |s| toggle(s, |st| &mut st.show_lengths)))
        .child(switch("show-allowance", "Seam allowance", st.show_allowance, |s| toggle(s, |st| &mut st.show_allowance)))
        .child(section("SNAPPING", None))
        .child(switch("snap-points", "Snap to points", st.snap_points, |s| toggle(s, |st| &mut st.snap_points)))
        .child(switch("snap-grid", "Snap to grid (G)", st.snap_grid, |s| toggle(s, |st| &mut st.snap_grid)));
    if st.snap_grid {
        c = c.child(prop("Grid step", length(s, "snap-step", st.snap_step, |s, v| {
            s.settings.snap_step = v.max(0.1);
            s.save_settings();
        })));
    }
    c.child(section("SEWING", None))
        .child(switch("snap-match", "Snap to matching length", st.snap_match, |s| toggle(s, |st| &mut st.snap_match)))
        .child(prop("Tolerance", length(s, "tolerance", st.seam_tolerance, |s, v| {
            s.settings.seam_tolerance = v.max(0.0);
            s.save_settings();
        })))
        .child(section("DRAFTING", None))
        .child(prop("New allowance", length(s, "default-allowance", st.seam_allowance, |s, v| {
            s.settings.seam_allowance = v.max(0.0);
            s.save_settings();
        })))
        .child(prop("Dart width", length(s, "dart-width", st.dart_width, |s, v| {
            s.settings.dart_width = v.max(0.1);
            s.save_settings();
        })))
}

fn toggle(s: &mut State, f: impl Fn(&mut clothes3d_core::settings::Settings) -> &mut bool) {
    let b = f(&mut s.settings);
    *b = !*b;
    s.save_settings();
}

/// The MCP server AI agents edit the pattern through.
fn agents(s: &State) -> El {
    let st = &s.settings;
    let mut c = col().w_full().gap(2.0)
        .child(section("AI AGENTS", None))
        .child(switch("mcp-enabled", "Serve MCP", st.mcp_enabled, |s| {
            toggle(s, |st| &mut st.mcp_enabled);
            s.sync_agent(None);
        }));
    if !st.mcp_enabled {
        return c.child(note("Agents can't reach clothes3d."));
    }
    c = c.child(prop("Port", number(s, "mcp-port", f64::from(st.mcp_port), "", |s, v| {
        s.settings.mcp_port = v.round().clamp(1024.0, 65535.0) as u16;
        s.save_settings();
        s.sync_agent(None);
    })));
    match (&s.agent.server, &s.agent.error) {
        (Some(server), _) => {
            let url = server.url();
            c.child(row().w_full().min_h(theme::ROW_H).items_center().gap(theme::GAP)
                .child(value(url.clone()).truncate())
                .child(spacer())
                .child(ui::button_tx("mcp-copy", "Copy", move |s, tx| {
                    tx.copy(url.clone());
                    s.message("Copied the MCP address");
                })))
                .child(note("Agents connected here see and edit this pattern; each change is one undo step."))
        }
        (None, Some(e)) => c.child(colored(e.clone(), theme::warn()).wrap()),
        (None, None) => c.child(note("Starts with the window.")),
    }
}

/// Fabric and simulation.
fn drape(s: &State) -> El {
    let chosen = FabricPreset::ALL.iter().position(|f| *f == s.fabric);
    // Short names, so the choices fit beside their label; the note under them says more.
    let short: Vec<String> = FabricPreset::ALL.iter().map(|f| {
        let name = f.name().trim_start_matches("Cotton ");
        name[..1].to_uppercase() + &name[1..]
    }).collect();
    let labels: Vec<&str> = short.iter().map(String::as_str).collect();
    let paused = s.sim.as_ref().is_some_and(|sim| sim.paused());
    col().w_full().gap(2.0)
        .child(section("DRAPE", None))
        .child(switch("dress-form", "Dress form", s.pattern.form == DrapeForm::DressForm, |s| {
            let next = if s.pattern.form == DrapeForm::DressForm { DrapeForm::None } else { DrapeForm::DressForm };
            s.edit(|p| p.form = next);
        }))
        .child(prop("Fabric", segmented("fabric", &labels, chosen, |s, i| s.set_fabric(FabricPreset::ALL[i]))))
        .child(note(s.fabric.description()))
        .child(switch("gravity", "Gravity", s.sim_settings.gravity, |s| {
            s.sim_settings.gravity = !s.sim_settings.gravity;
            if let Some(sim) = &mut s.sim {
                sim.set_settings(s.sim_settings);
            }
        }))
        .child(switch("strain", "Strain map", s.show_strain, |s| s.show_strain = !s.show_strain))
        .child(row().pt(6.0).gap(6.0)
            .child(button(if paused { "resume" } else { "pause" }, if paused { "Resume" } else { "Pause" }, |s| {
                if let Some(sim) = &mut s.sim {
                    sim.set_paused(!sim.paused());
                }
            }))
            .child(button("restart", "Restart drape", |s| {
                if let Some(sim) = &mut s.sim {
                    sim.reset();
                }
            })))
}
