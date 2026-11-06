//! The viewports: columns of panes, each a 2D pattern view or a 3D drape
//! view with its own camera, split and resized by dragging the bars between
//! them. Document, selection and tool state are shared; cameras, hover and
//! drags are per pane.

use clothes3d_core::model::Polycurve;
use clothes3d_drape::OrbitCamera;
use clothes3d_drape::glam::{Vec2, Vec3};
use rune::tok::type_;
use rune::{Curve, Cursor, Cx, Drag, El, Phase, PointerButton, Tx, canvas, col, effect, el, memo, row, text};

use crate::plan::Plan;
use crate::tools::Tool;
use crate::{DRAPE_MARK, State, drape_key, edit, motion, plan, scene, theme};

/// Smallest share a pane or column can be dragged down to.
const MIN_SHARE: f32 = 0.08;
const BAR: f32 = 5.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    /// A pattern view; `None` frames every piece until first panned or zoomed.
    Pattern(Option<Plan>),
    Drape(OrbitCamera),
}

#[derive(Clone, Debug)]
pub struct Pane {
    /// Stable for the pane's life: element keys and effect marks use it.
    pub id: usize,
    pub kind: Kind,
    pub share: f32,
}

#[derive(Clone, Debug)]
pub struct Column {
    pub id: usize,
    pub share: f32,
    pub panes: Vec<Pane>,
}

#[derive(Clone, Debug)]
pub struct Layout {
    pub cols: Vec<Column>,
    next: usize,
}

impl Layout {
    /// One pattern pane; split it or switch a pane to 3D for the drape.
    pub fn new() -> Self {
        let mut l = Layout { cols: Vec::new(), next: 0 };
        let pattern = l.pane(Kind::Pattern(None));
        let id = l.id();
        l.cols = vec![Column { id, share: 1.0, panes: vec![pattern] }];
        l
    }

    fn id(&mut self) -> usize {
        self.next += 1;
        self.next - 1
    }

    fn pane(&mut self, kind: Kind) -> Pane {
        Pane { id: self.id(), kind, share: 1.0 }
    }

    pub fn panes(&self) -> impl Iterator<Item = &Pane> {
        self.cols.iter().flat_map(|c| &c.panes)
    }

    pub fn get(&self, id: usize) -> Option<&Pane> {
        self.panes().find(|p| p.id == id)
    }

    fn get_mut(&mut self, id: usize) -> Option<&mut Pane> {
        self.cols.iter_mut().flat_map(|c| &mut c.panes).find(|p| p.id == id)
    }

    /// Every drape pane and its camera.
    pub fn drapes(&self) -> impl Iterator<Item = (usize, &OrbitCamera)> {
        self.panes().filter_map(|p| match &p.kind {
            Kind::Drape(cam) => Some((p.id, cam)),
            Kind::Pattern(_) => None,
        })
    }

    /// Pattern pane `id` frames every piece again.
    pub fn reset_plan(&mut self, id: usize) {
        if let Some(Pane { kind: Kind::Pattern(p), .. }) = self.get_mut(id) {
            *p = None;
        }
    }

    pub fn set_plan(&mut self, id: usize, plan: Plan) {
        if let Some(Pane { kind: Kind::Pattern(p), .. }) = self.get_mut(id) {
            *p = Some(plan);
        }
    }

    pub fn cam_mut(&mut self, id: usize) -> Option<&mut OrbitCamera> {
        match self.get_mut(id) {
            Some(Pane { kind: Kind::Drape(cam), .. }) => Some(cam),
            _ => None,
        }
    }

    /// Switch pane `id` between pattern and drape, starting from a fresh camera.
    pub fn set_kind(&mut self, id: usize, drape: bool) {
        if let Some(p) = self.get_mut(id) {
            match (&p.kind, drape) {
                (Kind::Pattern(_), true) => p.kind = Kind::Drape(OrbitCamera::default()),
                (Kind::Drape(_), false) => p.kind = Kind::Pattern(None),
                _ => {}
            }
        }
    }

    /// A copy of pane `id` beside it (`right`) or below it, sharing its space.
    pub fn split(&mut self, id: usize, right: bool) -> Option<usize> {
        let ci = self.cols.iter().position(|c| c.panes.iter().any(|p| p.id == id))?;
        let pi = self.cols[ci].panes.iter().position(|p| p.id == id)?;
        let mut copy = self.cols[ci].panes[pi].clone();
        copy.id = self.id();
        let new = copy.id;
        if right {
            let share = self.cols[ci].share / 2.0;
            self.cols[ci].share = share;
            copy.share = 1.0;
            let cid = self.id();
            self.cols.insert(ci + 1, Column { id: cid, share, panes: vec![copy] });
        } else {
            let pane = &mut self.cols[ci].panes[pi];
            pane.share /= 2.0;
            copy.share = pane.share;
            self.cols[ci].panes.insert(pi + 1, copy);
        }
        Some(new)
    }

    /// Close pane `id`, unless it's the last one.
    pub fn close(&mut self, id: usize) {
        if self.panes().count() <= 1 {
            return;
        }
        for c in &mut self.cols {
            c.panes.retain(|p| p.id != id);
        }
        self.cols.retain(|c| !c.panes.is_empty());
    }
}

/// A splitter drag: which bar, and the shares on either side at the press.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SplitDrag {
    /// `None`: between columns `index` and `index + 1`; `Some(ci)`: between
    /// panes `index` and `index + 1` of column `ci`.
    pub col: Option<usize>,
    pub index: usize,
    pub shares: (f32, f32),
}

/// Moves one bar: `d` travel along an axis `extent` points long, holding
/// `total` shares.
fn resize(a: f32, b: f32, travel: f32, extent: f32, total: f32) -> (f32, f32) {
    let sum = a + b;
    let min = MIN_SHARE * total;
    let a = (a + travel / extent.max(1.0) * total).clamp(min, (sum - min).max(min));
    (a, sum - a)
}

fn split_drag(col: Option<usize>, index: usize) -> impl Fn(&mut State, &mut Drag, &mut Tx) {
    move |s, d, _| {
        let shares = |s: &State| match col {
            None => (s.layout.cols[index].share, s.layout.cols[index + 1].share),
            Some(ci) => (s.layout.cols[ci].panes[index].share, s.layout.cols[ci].panes[index + 1].share),
        };
        if d.phase == Phase::Down {
            s.split = Some(SplitDrag { col, index, shares: shares(s) });
            return;
        }
        let Some(drag) = s.split else { return };
        let (a, b) = drag.shares;
        match col {
            None => {
                let total = s.layout.cols.iter().map(|c| c.share).sum();
                let extent = s.size("columns")[0] - BAR * (s.layout.cols.len() - 1) as f32;
                let (a, b) = resize(a, b, d.dx, extent, total);
                (s.layout.cols[index].share, s.layout.cols[index + 1].share) = (a, b);
            }
            Some(ci) => {
                let c = &s.layout.cols[ci];
                let total = c.panes.iter().map(|p| p.share).sum();
                let extent = s.size(&format!("col-{}", c.id))[1] - BAR * (c.panes.len() - 1) as f32;
                let (a, b) = resize(a, b, d.dy, extent, total);
                let c = &mut s.layout.cols[ci];
                (c.panes[index].share, c.panes[index + 1].share) = (a, b);
            }
        }
        if d.phase == Phase::Up {
            s.split = None;
        }
    }
}

fn bar(key: String, vertical: bool, on: impl Fn(&mut State, &mut Drag, &mut Tx) + 'static) -> El {
    let e = el().key(&key).role("separator").fill(theme::line()).hover(theme::grid_major());
    let e = if vertical { e.w(BAR).h_full().cursor(Cursor::ResizeColumn) } else { e.h(BAR).w_full().cursor(Cursor::ResizeRow) };
    e.on_drag(on)
}

pub fn view(s: &State, cx: &mut Cx<State>) -> El {
    s.note_size(cx, "columns");
    let mut columns = row().key("columns").w(0.0).grow(1.0).h_full().fill(theme::line());
    for (ci, c) in s.layout.cols.iter().enumerate() {
        if ci > 0 {
            columns = columns.child(bar(format!("split-c{}", ci - 1), true, split_drag(None, ci - 1)));
        }
        let key = format!("col-{}", c.id);
        s.note_size(cx, &key);
        let mut column = col().key(&key).w(0.0).grow(c.share).h_full();
        for (pi, p) in c.panes.iter().enumerate() {
            if pi > 0 {
                column = column.child(bar(format!("split-c{ci}-r{}", pi - 1), false, split_drag(Some(ci), pi - 1)));
            }
            column = column.child(pane(s, cx, p));
        }
        columns = columns.child(column);
    }
    columns
}

/// A pane: its canvas edge to edge, its controls floating in the top-right
/// corner. With several panes, the active one has an accent outline.
fn pane(s: &State, cx: &mut Cx<State>, p: &Pane) -> El {
    let id = p.id;
    let body = match p.kind {
        Kind::Pattern(_) => pattern_body(s, cx, id),
        Kind::Drape(cam) => drape_body(s, cx, id, &cam),
    };
    let several = s.layout.panes().nth(1).is_some();
    let outline = if several && s.active == id { theme::accent() } else { theme::with_alpha(theme::accent(), 0.0) };
    col().key(&format!("pane-{id}")).w_full().h(0.0).grow(p.share).fill(theme::table())
        .on_hover_change(move |s: &mut State, on, _| {
            if on {
                s.pane_hover = Some(id);
            } else if s.pane_hover == Some(id) {
                s.pane_hover = None;
            }
        })
        .child(body)
        .child(el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)).inert().border(1.5, outline))
        .child(corner_bar(s, p))
}

/// 2D/3D, framing (Fit, or the drape's Front/Side/Back), split and close,
/// in a small bar over the canvas's top-right corner. Faint until the pane
/// is the active one or the pointer is over it.
fn corner_bar(s: &State, p: &Pane) -> El {
    let id = p.id;
    let drape = matches!(p.kind, Kind::Drape(_));
    let lit = s.active == id || s.pane_hover == Some(id);
    let mut bar = row().key(&format!("pane-bar-{id}")).pin(None, Some(8.0), Some(8.0), None).h(34.0).items_center().gap(2.0).px(4.0)
        .radius(theme::RADIUS + 2.0).fill(theme::with_alpha(theme::panel(), 0.92)).border(1.0, theme::line())
        .opacity(if lit { 1.0 } else { 0.45 })
        .opacity_motion(Curve::tween(0.18, motion::EASE_OUT))
        .child(chip(format!("2d-{id}"), "2D", "Pattern view", !drape, move |s| s.layout.set_kind(id, false)))
        .child(chip(format!("3d-{id}"), "3D", "Drape view", drape, move |s| s.layout.set_kind(id, true)))
        .child(divider());
    if drape {
        for (name, yaw) in [("Front", 0.0), ("Side", std::f32::consts::FRAC_PI_2), ("Back", std::f32::consts::PI)] {
            bar = bar.child(chip(format!("{}-{id}", name.to_lowercase()), name, &format!("Look from the {}", name.to_lowercase()), false, move |s| {
                s.turn_camera(id, yaw);
            }));
        }
    } else {
        bar = bar.child(chip(format!("fit-{id}"), "Fit", "Fit the pattern in view", false, move |s| s.ease_fit(id)));
    }
    bar = bar.child(divider())
        .child(chip(format!("right-{id}"), "→", "Split right", false, move |s| s.active = s.layout.split(id, true).unwrap_or(id)))
        .child(chip(format!("below-{id}"), "↓", "Split below", false, move |s| s.active = s.layout.split(id, false).unwrap_or(id)));
    if s.layout.panes().nth(1).is_some() {
        bar = bar.child(chip(format!("close-{id}"), "×", "Close this view", false, move |s| s.layout.close(id)));
    }
    bar
}

fn divider() -> El {
    el().w(1.0).h(16.0).mx(2.0).fill(theme::line())
}

fn chip(key: String, label: &str, help: &str, on: bool, f: impl Fn(&mut State) + 'static) -> El {
    let (fill, ink) = if on { (theme::raised_hover(), theme::ink()) } else { (theme::with_alpha(theme::panel(), 0.0), theme::muted()) };
    el().key(&key).role("button").label(help).help(help).px(9.0).py(4.0).radius(6.0).fill(fill)
        .hover(theme::raised())
        .on_press(f)
        .child(text(label).font(type_::LABEL).color(ink))
}

fn pattern_body(s: &State, cx: &mut Cx<State>, id: usize) -> El {
    let key = format!("pattern-{id}");
    let size = s.note_size(cx, &key);
    let plan = s.plan(id);
    let cursor = match (&s.drag, s.hover) {
        (Some(edit::EditDrag::Pan { .. }), _) if s.active == id => Cursor::Grabbing,
        (Some(edit::EditDrag::Points { .. } | edit::EditDrag::Piece { .. }), _) if s.active == id => Cursor::Move,
        _ if s.tool != crate::tools::Tool::Select => Cursor::Crosshair,
        (_, Some((h, edit::Hit::Point(_) | edit::Hit::Handle(..)))) if h == id => Cursor::Crosshair,
        _ => Cursor::Default,
    };
    // The drawing, in layers each built again only when what it shows
    // changes: the view runs far more often (drape frames, typing, menus,
    // tweens), and a drag or a hover touches one piece.
    let layer = |shape: rune::Shape| canvas(shape).pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)).inert();
    let n = s.pattern.pieces.len();
    let mut layers = vec![memo(format!("{key}-grid"), plan::grid_version(s, plan, size), || layer(plan::grid(s, plan, size)))];
    layers.extend((0..n).map(|pi| memo(format!("{key}-piece-{pi}"), plan::piece_version(s, id, pi, plan), || layer(plan::piece_layer(s, id, pi, plan)))));
    layers.push(memo(format!("{key}-seams"), plan::seams_version(s, id, plan), || layer(plan::seams_layer(s, id, plan))));
    layers.extend((0..n).map(|pi| memo(format!("{key}-points-{pi}"), plan::points_version(s, id, pi, plan), || layer(plan::points_layer(s, id, pi, plan)))));
    // A clip applies to an element's children, not its own shape: the body clips the canvas.
    // Over the drawing, what follows the pointer, and the pane's input.
    let mut body = el().w_full().grow(1.0).clip_soft(0.0)
        .children(layers)
        .child(canvas(plan::overlay(s, id, plan)).key(&key).w_full().h_full().cursor(cursor)
            .pointer_buttons([PointerButton::Middle])
            .on_drag(edit::pane_drag(id))
            .on_pointer_move_local(edit::pane_hover(id))
            .on_wheel(edit::pane_wheel(id))
            .on_magnify(edit::pane_magnify(id))
            .on_secondary_press_local(crate::menu::open(id)));
    let labels = plan::length_labels(s, plan, size);
    // The bar keeps clear of the labels.
    let bar = crate::actions::view(s, id, plan, size, &labels);
    for l in labels {
        body = body.child(length_label(s, id, l));
    }
    if let Some(bar) = bar {
        body = body.child(bar);
    }
    // What's being measured or typed, beside the pointer.
    if let Some((_, at)) = s.pointer.filter(|p| p.0 == id) {
        let readout = if !s.typed.is_empty() {
            Some((format!("{}  ⏎", s.typed), theme::accent()))
        } else if s.tool.sewing() {
            crate::sew::readout(s, plan, at)
        } else if s.tool == crate::tools::Tool::Dart && s.dart.is_some() {
            Some((format!("{} wide", s.settings.lengths().format(s.settings.dart_width)), theme::muted()))
        } else {
            None
        };
        if let Some((t, c)) = readout {
            body = body.child(tag([at[0] + 14.0, at[1] + 14.0], t, c));
        }
    }
    body
}

/// An edge's length on the canvas: a click selects the edge, a double-click
/// types a new length in place (Enter sets it, Esc cancels).
fn length_label(s: &State, pane: usize, l: plan::LengthLabel) -> El {
    let (pi, seg) = l.edge;
    let key = key_for(pane, pi, seg);
    if crate::ui::editing(s, &key) {
        const W: f32 = 112.0;
        let field = crate::ui::length(s, &key, s.pattern.pieces[pi].segment_length(seg), move |s, v| s.set_segment_length(pi, seg, v));
        return el().key(&format!("{key}-edit")).absolute(l.at[0] - W / 2.0, l.at[1] - 14.0).w(W).child(field)
            .instant_changes().transition(motion::pop(true));
    }
    let [w, h] = plan::tag_size(&l.text);
    // Drawing tools click through labels onto the canvas.
    if !matches!(s.tool, Tool::Select | Tool::Curve | Tool::SelectSeam) {
        return tag([l.at[0] - w / 2.0, l.at[1] - h / 2.0], l.text, l.ink);
    }
    let raw = s.settings.lengths().number(s.pattern.pieces[pi].segment_length(seg));
    el().key(&key).role("button").label(&l.text).absolute(l.at[0] - w / 2.0, l.at[1] - h / 2.0)
        .instant_changes().transition(motion::fade())
        .px(5.0).py(1.0).radius(4.0).fill(theme::with_alpha(theme::chrome(), 0.85)).hover(theme::raised())
        .help("Double-click to type a length")
        .on_press_tx(move |s: &mut State, tx| s.sel.select_segment(pi, seg, tx.mods().shift))
        .on_double_press(move |s: &mut State| {
            s.sel.select_segment(pi, seg, false);
            crate::ui::start_edit(s, &key_for(pane, pi, seg), &raw);
        })
        .child(text(l.text).font(crate::MONO_SMALL).color(l.ink))
}

fn key_for(pane: usize, pi: usize, seg: usize) -> String {
    format!("length-{pane}-{pi}-{seg}")
}

/// A small label with its top-left corner at `p`, ignoring the pointer.
fn tag(p: [f32; 2], label: String, ink: rune::Color) -> El {
    el().absolute(p[0], p[1]).inert().instant_changes().transition(motion::fade()).px(5.0).py(1.0).radius(4.0).fill(theme::with_alpha(theme::chrome(), 0.85))
        .child(text(label).font(crate::MONO_SMALL).color(ink))
}

/// Drag orbits (shift or middle drag pans); a click picks the piece under it.
fn drape_drag(id: usize) -> impl Fn(&mut State, &mut Drag, &mut Tx) {
    move |s, d, tx| {
        s.active = id;
        if d.phase == Phase::Down {
            s.orbit_seen = [0.0; 2];
            return;
        }
        let (dx, dy) = (d.dx - s.orbit_seen[0], d.dy - s.orbit_seen[1]);
        s.orbit_seen = [d.dx, d.dy];
        let pan = tx.mods().shift || tx.button() == PointerButton::Middle;
        let Some(cam) = s.layout.cam_mut(id) else { return };
        if pan {
            cam.pan(dx, dy, d.h);
        } else {
            cam.orbit(dx, dy);
        }
        let cam = *cam;
        if d.phase == Phase::Up && d.dx.hypot(d.dy) < 3.0 && !d.cancelled() {
            let picked = scene::pick(&s.frame, &cam, Vec2::new(d.w, d.h), Vec2::new(d.x, d.y));
            s.sel.clear();
            s.sel.piece = picked;
        }
    }
}

fn drape_body(s: &State, cx: &mut Cx<State>, id: usize, cam: &OrbitCamera) -> El {
    let key = drape_key(id);
    let size = s.note_size(cx, &key);
    let slot = effect(DRAPE_MARK + id as u32).key(&key).w_full().h_full()
        .pointer_buttons([PointerButton::Middle])
        .on_drag(drape_drag(id))
        .on_wheel(move |s: &mut State, e, _| {
            if let Some(cam) = s.layout.cam_mut(id) {
                cam.zoom((-e.dy * 0.004).exp());
            }
            true
        });
    let mut body = el().w_full().grow(1.0).clip_soft(0.0).child(slot);
    for label in labels(s, cam, Vec2::from(size)) {
        body = body.child(label);
    }
    body
}

/// Labels pinned to the garment: each piece's name at its middle, and the
/// width of each seam still open at its widest stitch. Pieces facing away
/// fade. They ignore the pointer, so the viewport under them still orbits.
fn labels(s: &State, cam: &OrbitCamera, size: Vec2) -> Vec<El> {
    let f = &s.frame;
    let mut out = Vec::new();
    if f.positions.is_empty() || size.x < 1.0 || size.y < 1.0 {
        return out;
    }
    let eye = cam.eye();
    let mut sums = vec![(Vec3::ZERO, Vec3::ZERO, 0u32); s.pattern.pieces.len()];
    for t in &f.triangles {
        let [a, b, c] = t.map(|i| f.positions[i as usize]);
        let piece = f.vertex_piece[t[0] as usize] as usize;
        if let Some(sum) = sums.get_mut(piece) {
            sum.0 += a + b + c;
            sum.1 += (b - a).cross(c - a);
            sum.2 += 3;
        }
    }
    for (pi, &(pos, normal, n)) in sums.iter().enumerate() {
        if n == 0 {
            continue;
        }
        let at = pos / n as f32;
        let Some(p) = cam.project(Vec2::ZERO, size, at) else { continue };
        let facing = normal.dot(eye - at) >= 0.0;
        let selected = s.sel.piece == Some(pi);
        let ink = if selected { theme::accent() } else { theme::ink() };
        out.push(pin(p, ink, &s.pattern.pieces[pi].name, ink).opacity(if facing { 1.0 } else { 0.4 }));
    }
    for gap in &f.seam_gaps {
        let Some(&(a, b)) = gap.pairs.get(gap.pairs.len() / 2) else { continue };
        let at = (f.positions[a as usize] + f.positions[b as usize]) * 0.5;
        let Some(p) = cam.project(Vec2::ZERO, size, at) else { continue };
        let color = theme::seam(gap.seam);
        let note = if gap.trouble() { " ⚠" } else { "" };
        out.push(pin(p, color, &format!("{:.0} mm{note}", gap.widest * 1000.0), theme::ink()));
    }
    out
}

/// A dot at `p` with a label beside it.
fn pin(p: Vec2, dot: rune::Color, label: &str, ink: rune::Color) -> El {
    el().absolute(p.x - 4.0, p.y - 10.0).inert().instant_changes().transition(motion::fade()).items_center().gap(4.0)
        .child(el().size(8.0, 8.0).radius(4.0).fill(dot).border(1.5, theme::chrome()))
        .child(el().px(6.0).py(3.0).radius(5.0).fill(theme::panel()).border(1.0, theme::line_strong())
            .child(text(label).font(type_::LABEL).color(ink)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splitting_and_closing_keep_shares_and_at_least_one_pane() {
        let mut l = Layout::new();
        let pattern = l.cols[0].panes[0].id;
        let new = l.split(pattern, true).unwrap();
        assert_eq!(l.cols.len(), 2);
        assert!((l.cols[0].share - 0.5).abs() < 1e-6 && (l.cols[1].share - 0.5).abs() < 1e-6);
        assert!(matches!(l.get(new).unwrap().kind, Kind::Pattern(None)));
        let below = l.split(new, false).unwrap();
        assert_eq!(l.cols[1].panes.len(), 2);
        assert_eq!(l.cols[1].panes[1].id, below);
        let ids: Vec<usize> = l.panes().map(|p| p.id).collect();
        for &id in &ids {
            l.close(id);
        }
        assert_eq!(l.panes().map(|p| p.id).collect::<Vec<_>>(), [*ids.last().unwrap()], "the last pane stays");
        assert_eq!(l.cols.len(), 1, "emptied columns go");
    }

    #[test]
    fn a_bar_moves_share_between_its_neighbours_and_stops_short() {
        let (a, b) = resize(0.5, 0.5, 100.0, 1000.0, 1.0);
        assert!((a - 0.6).abs() < 1e-6 && (b - 0.4).abs() < 1e-6);
        let (a, b) = resize(0.5, 0.5, -5000.0, 1000.0, 1.0);
        assert!((a - MIN_SHARE).abs() < 1e-6 && (a + b - 1.0).abs() < 1e-6);
    }
}
