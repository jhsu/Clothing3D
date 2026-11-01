//! The editor driven through Rune's runtime: real pointer events, hit
//! testing and layout, no window and no drape thread.

use clothes3d_core::curves::CurveEdit;
use clothes3d_core::model::Polycurve;
use rune::{Env, KeyEvent, Runtime};

use super::*;

const SIZE: (f32, f32) = (1280.0, 800.0);

fn runtime() -> Runtime<State> {
    let mut rt = Runtime::new(State::new(), view, SIZE, Env { system_dark: false, scale: 2.0 });
    rt.on_key = Some(commands::on_key);
    // The first frame lays out; the second fits the pattern to its laid-out pane.
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);
    rt
}

/// Pattern pane 0's top-left corner in window points.
fn origin(rt: &Runtime<State>) -> [f32; 2] {
    let (r, _) = rt.presented("pattern-0").expect("pattern pane");
    [r[0], r[1]]
}

/// Where pattern point `p` shows in the window.
fn window_at(rt: &Runtime<State>, p: Vec2) -> (f32, f32) {
    let o = origin(rt);
    let q = rt.state.plan(0).to_screen(p);
    (o[0] + q[0], o[1] + q[1])
}

fn drag(rt: &mut Runtime<State>, from: (f32, f32), to: (f32, f32)) {
    rt.pointer_move(from.0, from.1);
    rt.pointer_down(from.0, from.1);
    for i in 1..=8 {
        let t = i as f32 / 8.0;
        rt.pointer_move(from.0 + (to.0 - from.0) * t, from.1 + (to.1 - from.1) * t);
        rt.frame(1.0 / 60.0);
    }
    rt.pointer_up(to.0, to.1);
    rt.frame(1.0 / 60.0);
}

fn outline(piece: usize, point: usize) -> PointRef {
    PointRef { piece, line: None, point }
}

#[test]
fn dragging_a_point_moves_it_onto_the_grid_and_selects_it() {
    let mut rt = runtime();
    let r = outline(0, 0);
    let start = r.get(&rt.state.pattern).pos;
    let from = window_at(&rt, start);
    drag(&mut rt, from, (from.0 + 37.0, from.1 + 23.0));
    let end = r.get(&rt.state.pattern).pos;
    assert!(end != start, "the point moved");
    assert_eq!(rt.state.sel.points, [r]);
    let step = rt.state.settings.snap_step;
    for v in [end.x, end.y] {
        assert!((v / step - (v / step).round()).abs() < 1e-9, "{v} is on the {step} mm grid");
    }
}

#[test]
fn a_point_dropped_near_another_lands_on_it() {
    let mut rt = runtime();
    let (a, b) = (outline(0, 0), outline(0, 1));
    let target = b.get(&rt.state.pattern).pos;
    let from = window_at(&rt, a.get(&rt.state.pattern).pos);
    let to = window_at(&rt, target);
    drag(&mut rt, from, (to.0 + 3.0, to.1 - 2.0));
    assert_eq!(a.get(&rt.state.pattern).pos, target);
}

#[test]
fn dragging_a_smooth_points_handle_reshapes_both_sides() {
    let mut rt = runtime();
    // The first smooth point on the outline.
    let r = (0..rt.state.pattern.pieces[0].points.len())
        .map(|i| outline(0, i))
        .find(|r| r.get(&rt.state.pattern).kind == PointKind::Curve)
        .expect("the sample has a smooth point");
    rt.state.sel.points = vec![r];
    rt.state.sel.piece = Some(0);
    rt.frame(1.0 / 60.0);
    let path = r.path(&rt.state.pattern);
    let pos = path.points()[r.point].pos;
    let (hin, hout) = path.visible_handles(r.point);
    let (hin, hout) = (hin.unwrap(), hout.unwrap());
    let from = window_at(&rt, pos + hout);
    drag(&mut rt, from, (from.0 + 20.0, from.1 - 25.0));
    let (hin2, hout2) = r.path(&rt.state.pattern).visible_handles(r.point);
    let (hin2, hout2) = (hin2.unwrap(), hout2.unwrap());
    assert!((hout2 - hout).length() > 1.0, "the dragged handle moved: {hout:?} → {hout2:?}");
    assert!((hin2 - hin).length() > 1.0, "its twin turned with it");
    let (a, b) = (hin2 * (1.0 / hin2.length()), hout2 * (1.0 / hout2.length()));
    assert!((a.x * b.x + a.y * b.y + 1.0).abs() < 1e-6, "and stays opposite, so the curve stays smooth");
}

#[test]
fn a_marquee_selects_the_points_inside_it() {
    let mut rt = runtime();
    let piece = &rt.state.pattern.pieces[0];
    let (lo, hi) = piece.points.iter().fold(([f32::MAX; 2], [f32::MIN; 2]), |(lo, hi), p| {
        let q = rt.state.plan(0).to_screen(p.pos);
        ([lo[0].min(q[0]), lo[1].min(q[1])], [hi[0].max(q[0]), hi[1].max(q[1])])
    });
    let o = origin(&rt);
    // From empty paper above-left of piece 0 to just past its far corner, short of piece 1.
    drag(&mut rt, (o[0] + lo[0] - 15.0, o[1] + lo[1] - 15.0), (o[0] + hi[0] + 5.0, o[1] + hi[1] + 5.0));
    let n = rt.state.pattern.pieces[0].points.len();
    assert_eq!(rt.state.sel.points.len(), n, "{:?}", rt.state.sel.points);
    assert!(rt.state.sel.points.iter().all(|r| r.piece == 0));
}

#[test]
fn the_column_bar_moves_space_between_the_panes() {
    let mut rt = runtime();
    let (x, y) = rt.find("right-0").expect("split button");
    click(&mut rt, (x, y));
    let before = rt.presented("pattern-0").unwrap().0[2];
    let (x, y) = rt.find("split-c0").expect("column bar");
    drag(&mut rt, (x, y), (x - 200.0, y));
    rt.frame(1.0 / 60.0);
    let after = rt.presented("pattern-0").unwrap().0[2];
    assert!((before - after - 200.0).abs() < 2.0, "pattern pane {before} → {after}");
}

#[test]
fn splitting_a_pane_adds_a_viewport_with_its_own_camera() {
    let mut rt = runtime();
    let (x, y) = rt.find("right-0").expect("split button");
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(1.0 / 60.0);
    rt.frame(1.0 / 60.0);
    let ids: Vec<usize> = rt.state.layout.panes().map(|p| p.id).collect();
    assert_eq!(ids.len(), 2);
    let new = rt.state.active;
    assert!(rt.presented(&format!("pattern-{new}")).is_some(), "the copy is laid out");
    // Zooming the copy leaves the original's camera alone.
    let original = rt.state.plan(0);
    let (cx, cy) = rt.find(&format!("pattern-{new}")).unwrap();
    rt.wheel_event(rune::WheelEvent::new(0.0, -120.0).at(cx, cy).precise(false));
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.plan(0), original);
    assert!(rt.state.plan(new).zoom > original.zoom * 1.2, "a mouse wheel notch zooms in: {} → {}", original.zoom, rt.state.plan(new).zoom);
}

/// Frame times on the stress pattern (2,560 points, 40 selected). Run with
/// `cargo test -p clothes3d-rune --release -- --ignored --nocapture stress`.
#[test]
#[ignore]
fn stress_frame_times() {
    use std::time::Instant;
    let mut state = State::new();
    stress(&mut state);
    let mut rt = Runtime::new(state, view, SIZE, Env { system_dark: false, scale: 2.0 });
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);
    let median = |mut v: Vec<f64>| {
        v.sort_by(f64::total_cmp);
        (v[v.len() / 2], v[v.len() * 95 / 100])
    };
    let run = |rt: &mut Runtime<State>, name: &str, step: &dyn Fn(&mut Runtime<State>, usize)| {
        let mut times = Vec::new();
        for i in 0..240 {
            let t = Instant::now();
            step(rt, i);
            rt.frame(1.0 / 60.0);
            times.push(t.elapsed().as_secs_f64() * 1000.0);
        }
        let (p50, p95) = median(times);
        println!("{name:<34} p50 {p50:6.2} ms   p95 {p95:6.2} ms");
    };

    let at = window_at(&rt, outline(0, 0).get(&rt.state.pattern).pos);
    run(&mut rt, "idle frames", &|_, _| {});
    run(&mut rt, "hover over empty paper (no change)", &|rt, i| rt.pointer_move(at.0 + 300.0 + (i % 7) as f32, at.1 + 300.0));
    rt.pointer_move(at.0, at.1);
    rt.pointer_down(at.0, at.1);
    run(&mut rt, "drag 40 selected points", &|rt, i| {
        let a = i as f32 * 0.05;
        rt.pointer_move(at.0 + 60.0 * a.sin(), at.1 + 40.0 * (a * 1.3).sin());
    });
    let (x, y) = rt.find("pattern-0").unwrap();
    rt.pointer_up(at.0, at.1);
    rt.frame(1.0 / 60.0);
    run(&mut rt, "mouse wheel zoom", &|rt, i| rt.wheel_event(rune::WheelEvent::new(0.0, if i % 2 == 0 { -10.0 } else { 10.0 }).at(x, y).precise(false)));
    rt.update(|s, _| drop(s.layout.split(0, true)));
    rt.frame(1.0 / 60.0);
    let (bx, by) = rt.find("split-c0").unwrap();
    rt.pointer_move(bx, by);
    rt.pointer_down(bx, by);
    run(&mut rt, "drag the column bar", &|rt, i| rt.pointer_move(bx - 100.0 * (i as f32 * 0.05).sin().abs(), by));
    rt.pointer_up(bx, by);

    // The pattern shape alone, which every pattern-changing event rebuilds.
    let size = rt.state.size("pattern-0");
    let t = Instant::now();
    for _ in 0..50 {
        std::hint::black_box(plan::shape(&rt.state, 0, rt.state.plan(0), size));
    }
    println!("{:<34} {:6.2} ms", "building the pattern shape", t.elapsed().as_secs_f64() * 1000.0 / 50.0);
}

fn click(rt: &mut Runtime<State>, at: (f32, f32)) {
    rt.pointer_move(at.0, at.1);
    rt.pointer_down(at.0, at.1);
    rt.pointer_up(at.0, at.1);
    rt.frame(1.0 / 60.0);
    // Past the double-click interval, so the next click is a click of its own.
    rt.frame(1.0);
}

fn key(rt: &mut Runtime<State>, key: rune::Key, mods: rune::Mods) {
    rt.on_key = Some(commands::on_key);
    rt.key(KeyEvent { key, mods });
    rt.frame(1.0 / 60.0);
}

fn tool(rt: &mut Runtime<State>, t: tools::Tool) {
    let (x, y) = rt.find(&format!("tool-{}", t.id())).expect("tool button");
    click(rt, (x, y));
    assert_eq!(rt.state.tool, t);
}

fn undo(rt: &mut Runtime<State>) {
    key(rt, rune::Key::Command('z'), rune::Mods { cmd: true, ..Default::default() });
}

/// The middle of piece `pi`'s longest outline segment, in pattern space.
fn longest_edge_middle(s: &State, pi: usize) -> Vec2 {
    let piece = &s.pattern.pieces[pi];
    let seg = (0..piece.segment_count()).max_by(|&a, &b| piece.segment_length(a).total_cmp(&piece.segment_length(b))).unwrap();
    piece.eval_segment(seg, 0.5)
}

#[test]
fn the_draw_tool_draws_a_closed_piece_and_undo_takes_it_back_step_by_step() {
    let mut rt = runtime();
    let before = rt.state.pattern.clone();
    key(&mut rt, rune::Key::Text("p".into()), rune::Mods::default());
    assert_eq!(rt.state.tool, tools::Tool::Draw, "P picks the Draw tool");
    let o = origin(&rt);
    let corners = [(30.0, 40.0), (130.0, 40.0), (80.0, 110.0)].map(|(x, y)| (o[0] + x, o[1] + y));
    for c in corners {
        click(&mut rt, c);
    }
    click(&mut rt, corners[0]);
    let piece = rt.state.pattern.pieces.last().unwrap();
    assert_eq!(rt.state.pattern.pieces.len(), before.pieces.len() + 1);
    assert!(piece.closed && piece.points.len() == 3, "{} points, closed {}", piece.points.len(), piece.closed);
    assert!(rt.state.drawing.is_none());
    // Three points and the close, each a step.
    for _ in 0..4 {
        undo(&mut rt);
    }
    assert_eq!(rt.state.pattern, before);
    key(&mut rt, rune::Key::Command('z'), rune::Mods { cmd: true, shift: true, ..Default::default() });
    assert_eq!(rt.state.pattern.pieces.len(), before.pieces.len() + 1, "redo brings the first point back");
}

#[test]
fn the_add_point_tool_inserts_a_point_on_the_outline() {
    let mut rt = runtime();
    let n = rt.state.pattern.pieces[0].points.len();
    tool(&mut rt, tools::Tool::AddPoint);
    let at = longest_edge_middle(&rt.state, 0);
    let w = window_at(&rt, at);
    click(&mut rt, w);
    assert_eq!(rt.state.pattern.pieces[0].points.len(), n + 1);
    let r = rt.state.sel.points[0];
    assert!((r.get(&rt.state.pattern).pos - at).length() < 1.0, "the new point is selected, where the click was");
}

#[test]
fn delete_removes_the_selected_point_and_a_drag_that_moves_nothing_leaves_no_undo_step() {
    let mut rt = runtime();
    let n = rt.state.pattern.pieces[0].points.len();
    let at = window_at(&rt, outline(0, 1).get(&rt.state.pattern).pos);
    click(&mut rt, at);
    assert_eq!(rt.state.sel.points, [outline(0, 1)]);
    assert!(!rt.state.history.can_undo(), "selecting is not an edit");
    key(&mut rt, rune::Key::Delete, rune::Mods::default());
    assert_eq!(rt.state.pattern.pieces[0].points.len(), n - 1);
    assert!(rt.state.sel.points.is_empty());
    undo(&mut rt);
    assert_eq!(rt.state.pattern.pieces[0].points.len(), n);
}

#[test]
fn the_dart_tool_adds_sewn_legs_from_the_outline_to_the_tip() {
    let mut rt = runtime();
    let pi = (0..rt.state.pattern.pieces.len()).find(|&i| rt.state.pattern.pieces[i].closed).expect("a closed piece");
    let (lines, seams) = (rt.state.pattern.pieces[pi].internals.len(), rt.state.pattern.seams.len());
    tool(&mut rt, tools::Tool::Dart);
    let edge = longest_edge_middle(&rt.state, pi);
    let center = rt.state.pattern.pieces[pi].center();
    let at = window_at(&rt, edge);
    click(&mut rt, at);
    assert!(rt.state.dart.is_some(), "the opening is placed");
    let at = window_at(&rt, edge.lerp(center, 0.4));
    click(&mut rt, at);
    assert!(rt.state.dart.is_none());
    assert_eq!(rt.state.pattern.pieces[pi].internals.len(), lines + 2, "two legs");
    assert_eq!(rt.state.pattern.seams.len(), seams + 1, "sewn together");
}

#[test]
fn the_line_tool_draws_an_internal_line_and_enter_ends_it() {
    let mut rt = runtime();
    let lines = rt.state.pattern.pieces[0].internals.len();
    tool(&mut rt, tools::Tool::Line);
    let c = rt.state.pattern.pieces[0].center();
    let at = window_at(&rt, c + Vec2::new(-20.0, 0.0));
    click(&mut rt, at);
    let at = window_at(&rt, c + Vec2::new(20.0, 10.0));
    click(&mut rt, at);
    key(&mut rt, rune::Key::Enter, rune::Mods::default());
    let piece = &rt.state.pattern.pieces[0];
    assert_eq!(piece.internals.len(), lines + 1);
    assert_eq!(piece.internals.last().unwrap().points.len(), 2);
    assert!(rt.state.drawing.is_none());
}

#[test]
fn double_clicking_a_point_toggles_it_between_corner_and_smooth() {
    let mut rt = runtime();
    let r = outline(0, 0);
    let kind = r.get(&rt.state.pattern).kind;
    let at = window_at(&rt, r.get(&rt.state.pattern).pos);
    rt.pointer_move(at.0, at.1);
    for _ in 0..2 {
        rt.pointer_down(at.0, at.1);
        rt.pointer_up(at.0, at.1);
        rt.frame(1.0 / 60.0);
    }
    assert_ne!(r.get(&rt.state.pattern).kind, kind);
    key(&mut rt, rune::Key::Text("c".into()), rune::Mods::default());
    assert_eq!(r.get(&rt.state.pattern).kind, kind, "C toggles it back");
}

fn ctrl(c: char) -> (rune::Key, rune::Mods) {
    (rune::Key::Command(c), rune::Mods { cmd: true, ctrl: true, ..Default::default() })
}

#[test]
fn the_palette_finds_and_runs_a_command() {
    let mut rt = runtime();
    rt.state.sel = Selection::piece(0);
    rt.frame(1.0 / 60.0);
    let before = rt.state.pattern.pieces[0].points[1].pos;
    let (k, m) = ctrl('k');
    key(&mut rt, k, m);
    assert!(rt.state.palette.open, "Ctrl+K opens the palette");
    rt.frame(1.0 / 60.0);
    for c in "rotate piece 90 clockwise".chars() {
        rt.key(KeyEvent { key: rune::Key::Text(c.to_string()), mods: rune::Mods::default() });
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(rt.state.palette.query.text, "rotate piece 90 clockwise", "typing goes to the palette, not the tool keys");
    key(&mut rt, rune::Key::Enter, rune::Mods::default());
    assert!(!rt.state.palette.open);
    assert_ne!(rt.state.pattern.pieces[0].points[1].pos, before, "the piece turned");
    assert_eq!(rt.state.tool, tools::Tool::Select, "R in the query didn't switch tools");
}

fn typed(rt: &mut Runtime<State>, text: &str) {
    for c in text.chars() {
        rt.key(KeyEvent { key: rune::Key::Text(c.to_string()), mods: rune::Mods::default() });
        rt.frame(1.0 / 60.0);
    }
}

fn press_key(rt: &mut Runtime<State>, k: &str) {
    let (x, y) = rt.find(k).unwrap_or_else(|| panic!("no {k}"));
    click(rt, (x, y));
}

/// Where segment `seg` of piece `pi` passes through at `t`, in the window.
fn on_edge(rt: &Runtime<State>, pi: usize, seg: usize, t: f64) -> (f32, f32) {
    window_at(rt, rt.state.pattern.pieces[pi].eval_segment(seg, t))
}

#[test]
fn free_sewing_takes_four_clicks_and_makes_a_seam() {
    let mut rt = runtime();
    let n = rt.state.pattern.seams.len();
    key(&mut rt, rune::Key::Text("s".into()), rune::Mods::default());
    assert_eq!(rt.state.tool, tools::Tool::Sew);
    for (pi, t) in [(0, 0.1), (0, 0.9), (1, 0.1), (1, 0.9)] {
        let at = on_edge(&rt, pi, 0, t);
        click(&mut rt, at);
    }
    assert_eq!(rt.state.pattern.seams.len(), n + 1);
    assert_eq!(rt.state.sel.seams, [n], "the new seam is selected");
}

#[test]
fn many_to_many_sewing_sews_side_a_to_side_b() {
    let mut rt = runtime();
    let n = rt.state.pattern.seams.len();
    key(&mut rt, rune::Key::Text("m".into()), rune::Mods::default());
    let at = on_edge(&rt, 0, 0, 0.5);
    click(&mut rt, at);
    key(&mut rt, rune::Key::Enter, rune::Mods::default());
    assert!(rt.state.sew_many.on_b);
    let at = on_edge(&rt, 1, 0, 0.5);
    click(&mut rt, at);
    key(&mut rt, rune::Key::Enter, rune::Mods::default());
    assert!(rt.state.pattern.seams.len() > n);
}

#[test]
fn a_seam_is_picked_by_its_stitches_and_deleted() {
    let mut rt = runtime();
    let n = rt.state.pattern.seams.len();
    assert!(n > 0, "the sample has seams");
    rt.update(|s, _| s.set_tool(tools::Tool::Sew));
    rt.frame(1.0 / 60.0);
    tool(&mut rt, tools::Tool::SelectSeam);
    let mid = {
        let seam = rt.state.pattern.seams[0];
        let pts = seam.a.polyline(&rt.state.pattern.pieces);
        pts[pts.len() / 2]
    };
    let at = window_at(&rt, mid);
    click(&mut rt, at);
    assert_eq!(rt.state.sel.seams, [0]);
    key(&mut rt, rune::Key::Delete, rune::Mods::default());
    assert_eq!(rt.state.pattern.seams.len(), n - 1);
}

#[test]
fn typing_a_length_with_an_edge_selected_resizes_it() {
    let mut rt = runtime();
    let at = on_edge(&rt, 0, 0, 0.5);
    click(&mut rt, at);
    assert_eq!(rt.state.sel.single_segment(), Some((0, 0)));
    typed(&mut rt, "123");
    key(&mut rt, rune::Key::Enter, rune::Mods::default());
    let len = rt.state.pattern.pieces[0].segment_length(0);
    assert!((len - 123.0).abs() < 1e-6, "{len}");
}

#[test]
fn the_inspector_renames_a_piece_and_sets_an_edge_length() {
    let mut rt = runtime();
    rt.update(|s, _| s.sel = Selection::piece(0));
    rt.frame(1.0 / 60.0);
    press_key(&mut rt, "piece-name");
    rt.frame(1.0 / 60.0);
    // The draft starts with the whole name selected, so typing replaces it.
    typed(&mut rt, "Bodice front");
    key(&mut rt, rune::Key::Enter, rune::Mods::default());
    assert_eq!(rt.state.pattern.pieces[0].name, "Bodice front");
    assert_eq!(rt.state.tool, tools::Tool::Select, "letters typed into the field didn't pick tools");
    press_key(&mut rt, "seg-len-0");
    rt.frame(1.0 / 60.0);
    typed(&mut rt, "200");
    key(&mut rt, rune::Key::Enter, rune::Mods::default());
    assert!((rt.state.pattern.pieces[0].segment_length(0) - 200.0).abs() < 1e-6);
}

#[test]
fn unfolding_across_the_centre_front_doubles_the_piece() {
    let mut rt = runtime();
    // The front's centre front: the straight edge along x = 0.
    let piece = &rt.state.pattern.pieces[0];
    let seg = (0..piece.segment_count()).find(|&s| {
        let (a, b) = piece.segment_ends(s);
        piece.points[a].pos.x == 0.0 && piece.points[b].pos.x == 0.0
    }).expect("a centre front edge");
    let n = piece.points.len();
    let at = on_edge(&rt, 0, seg, 0.5);
    click(&mut rt, at);
    key(&mut rt, rune::Key::Text("u".into()), rune::Mods::default());
    assert!(rt.state.pattern.pieces[0].points.len() > n, "{:?}", rt.state.status);
}

#[test]
fn a_line_across_a_piece_cuts_it_in_two() {
    let mut rt = runtime();
    let pieces = rt.state.pattern.pieces.len();
    tool(&mut rt, tools::Tool::Line);
    // Across the front at y = 100, outline to outline.
    let a = window_at(&rt, Vec2::new(0.0, 100.0));
    let b = window_at(&rt, Vec2::new(244.5, 100.0));
    click(&mut rt, a);
    click(&mut rt, b);
    key(&mut rt, rune::Key::Enter, rune::Mods::default());
    let li = rt.state.pattern.pieces[0].internals.len() - 1;
    assert_eq!(rt.state.pattern.pieces[0].internals[li].anchors.iter().filter(|a| a.is_some()).count(), 2, "both ends on the outline");
    rt.update(|s, _| s.sel.select_line(0, li));
    rt.frame(1.0 / 60.0);
    press_key(&mut rt, "cut");
    assert_eq!(rt.state.pattern.pieces.len(), pieces + 1, "{:?}", rt.state.status);
}

#[test]
fn tab_switches_between_pattern_and_sewing_tools() {
    let mut rt = runtime();
    key(&mut rt, rune::Key::Tab, rune::Mods::default());
    assert_eq!(rt.state.tool, tools::Tool::SelectSeam);
    key(&mut rt, rune::Key::Text("v".into()), rune::Mods::default());
    assert_eq!(rt.state.tool, tools::Tool::SelectSeam, "V stays in sewing mode");
    key(&mut rt, rune::Key::Tab, rune::Mods::default());
    assert_eq!(rt.state.tool, tools::Tool::Select);
}

#[test]
fn arrows_nudge_the_selection_a_grid_step_and_shift_a_fine_one() {
    let mut rt = runtime();
    let r = outline(0, 0);
    let at = window_at(&rt, r.get(&rt.state.pattern).pos);
    click(&mut rt, at);
    let start = r.get(&rt.state.pattern).pos;
    key(&mut rt, rune::Key::Right, rune::Mods::default());
    let step = rt.state.settings.snap_step;
    assert_eq!(r.get(&rt.state.pattern).pos, start + Vec2::new(step, 0.0));
    key(&mut rt, rune::Key::Up, rune::Mods { shift: true, ..Default::default() });
    let fine = rt.state.settings.units.nudge_steps().1;
    assert_eq!(r.get(&rt.state.pattern).pos, start + Vec2::new(step, fine));
}

#[test]
fn the_context_menu_inserts_a_point_on_the_edge_under_it() {
    let mut rt = runtime();
    let n = rt.state.pattern.pieces[0].points.len();
    let at = on_edge(&rt, 0, 0, 0.5);
    rt.pointer_move(at.0, at.1);
    rt.secondary_down(at.0, at.1);
    rt.secondary_up(at.0, at.1);
    rt.frame(1.0 / 60.0);
    assert!(rt.state.menu.is_some_and(|m| m.edge.is_some_and(|e| (e.0, e.1) == (0, 0))));
    let item = rt.elements().into_iter()
        .find(|e| !e.exiting && (e.label.as_deref() == Some("Insert point here") || e.text.as_deref() == Some("Insert point here")))
        .map(|e| (e.rect[0] + e.rect[2] / 2.0, e.rect[1] + e.rect[3] / 2.0))
        .expect("menu item");
    click(&mut rt, item);
    assert_eq!(rt.state.pattern.pieces[0].points.len(), n + 1);
    assert!(rt.state.menu.is_none());
}

#[test]
fn ctrl_shift_plus_and_minus_scale_the_interface_and_clicks_still_land() {
    let mut rt = runtime();
    let shift = rune::Mods { cmd: true, ctrl: true, shift: true, ..Default::default() };
    // Ctrl+Shift+= types '+'; Ctrl+Shift+- types '_'.
    key(&mut rt, rune::Key::Command('+'), shift);
    key(&mut rt, rune::Key::Command('+'), shift);
    assert_eq!(rt.state.settings.ui_scale, 1.2);
    rt.frame(1.0);
    let (r, _) = rt.presented("tool-p").expect("draw tool");
    assert!(r[3] > 32.0 * 1.15, "the toolbar draws larger: {r:?}");
    tool(&mut rt, tools::Tool::Draw);
    key(&mut rt, rune::Key::Command('_'), shift);
    assert!((rt.state.settings.ui_scale - 1.1).abs() < 1e-9);
    let (k, m) = ctrl('0');
    key(&mut rt, k, m);
    assert_eq!(rt.state.settings.ui_scale, 1.0);
}

#[test]
fn settings_show_until_the_selection_changes() {
    let mut rt = runtime();
    assert!(rt.find("seam-row-0").is_some(), "nothing selected: the pattern's seams");
    assert!(rt.find("snap-grid").is_none(), "settings stay out of the way");
    let (k, m) = ctrl(',');
    key(&mut rt, k, m);
    assert!(rt.find("snap-grid").is_some(), "Ctrl+, shows the settings");
    assert!(rt.find("seam-row-0").is_none());
    rt.update(|s, _| s.sel.select_point(outline(0, 5), false));
    rt.frame(1.0 / 60.0);
    assert!(rt.find("point-x").is_some(), "selecting something shows it");
    assert!(rt.find("snap-grid").is_none());
}

#[test]
fn a_point_card_lists_its_edges_and_matches_their_seams() {
    let mut rt = runtime();
    rt.update(|s, _| s.sel.select_point(outline(0, 5), false));
    rt.frame(1.0 / 60.0);
    assert!(rt.find("edge-len-4").is_some() && rt.find("edge-len-5").is_some(), "both edges at p5");
    let seam_off = |s: &State| {
        let [a, b] = s.pattern.seams[1].spans().map(|sp| sp.length(&s.pattern.pieces));
        (a - b).abs()
    };
    assert!(seam_off(&rt.state) > rt.state.settings.seam_tolerance, "the sample's second seam is off");
    let at = rt.find("here-match-1").expect("a Match button for the seam along s4");
    click(&mut rt, at);
    assert!(seam_off(&rt.state) < 1e-6, "matched");
    assert!(rt.find("here-match-1").is_none(), "nothing left to match");
}

#[test]
fn the_action_bar_acts_on_the_selection() {
    let mut rt = runtime();
    assert!(rt.find("action-bar").is_none(), "nothing selected, no bar");
    rt.update(|s, _| s.sel.select_point(outline(0, 5), false));
    rt.frame(1.0 / 60.0);
    let before = outline(0, 5).get(&rt.state.pattern).kind;
    let at = rt.find("bar-kind").expect("the point's bar");
    click(&mut rt, at);
    assert_ne!(outline(0, 5).get(&rt.state.pattern).kind, before, "toggled corner / smooth");

    rt.update(|s, _| s.sel = Selection::piece(1));
    rt.frame(1.0 / 60.0);
    let before = rt.state.pattern.pieces[1].points[0].pos;
    let at = rt.find("bar-rotate").expect("the piece's bar");
    click(&mut rt, at);
    assert_ne!(rt.state.pattern.pieces[1].points[0].pos, before, "rotated");
}

#[test]
fn pointing_at_a_seam_row_lights_the_seam() {
    let mut rt = runtime();
    let (x, y) = rt.find("seam-row-1").expect("seam row");
    rt.pointer_move(x, y);
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.seam_hover, Some(1));
    let (x, y) = rt.find("pattern-0").unwrap();
    rt.pointer_move(x, y);
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.seam_hover, None);
}

#[test]
fn double_clicking_a_length_label_types_a_new_length() {
    let mut rt = runtime();
    rt.update(|s, _| s.settings.show_lengths = true);
    rt.frame(1.0 / 60.0);
    let (x, y) = rt.find("length-0-0-4").expect("the label on s4");
    for _ in 0..2 {
        rt.pointer_move(x, y);
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(rt.state.sel.segments, [(0, 4)], "the label's edge is selected");
    assert!(ui::editing(&rt.state, "length-0-0-4"), "typing in place");
    typed(&mut rt, "150");
    key(&mut rt, rune::Key::Enter, rune::Mods::default());
    assert!((rt.state.pattern.pieces[0].segment_length(4) - 150.0).abs() < 1e-6);
    assert!(rt.find("length-0-0-4").is_some(), "back to a label");
}
