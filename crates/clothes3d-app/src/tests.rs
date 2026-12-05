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
    // The app's own tweens step in poll.
    rt.poll = Some(poll);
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
/// `cargo test -p clothes3d --release -- --ignored --nocapture stress`.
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
    // A drape frame, a tween elsewhere, a status message: the view runs, the pattern view doesn't change.
    run(&mut rt, "view runs, pattern unchanged", &|rt, i| rt.update(move |s: &mut State, _: &mut Tx| s.status = Some(format!("tick {i}"))));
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
        std::hint::black_box(plan::base(&rt.state, 0, rt.state.plan(0), size));
    }
    println!("{:<34} {:6.2} ms", "building the pattern shape", t.elapsed().as_secs_f64() * 1000.0 / 50.0);
    let time = |name: &str, f: &dyn Fn()| {
        let t = Instant::now();
        for _ in 0..50 {
            f();
        }
        println!("{:<34} {:6.3} ms", name, t.elapsed().as_secs_f64() * 1000.0 / 50.0);
    };
    let st = &rt.state;
    time("the pane's plan (fit)", &|| { std::hint::black_box(st.plan(0)); });
    time("length labels", &|| { std::hint::black_box(plan::length_labels(st, st.plan(0), size)); });
    let labels = plan::length_labels(st, st.plan(0), size);
    time("action bar", &|| { std::hint::black_box(actions::view(st, 0, st.plan(0), size, &labels)); });
    time("pattern revision", &|| { std::hint::black_box(st.pattern_revision()); });
    // What a view pays to find every layer unchanged.
    time("every layer's version", &|| {
        let plan = st.plan(0);
        let n = st.pattern.pieces.len();
        let mut h = std::hash::DefaultHasher::new();
        std::hash::Hash::hash(&plan::grid_version(st, plan, size), &mut h);
        std::hash::Hash::hash(&plan::seams_version(st, 0, plan), &mut h);
        for pi in 0..n {
            std::hash::Hash::hash(&plan::piece_version(st, pi, plan), &mut h);
            std::hash::Hash::hash(&plan::points_version(st, 0, pi, plan), &mut h);
        }
        std::hint::black_box(std::hash::Hasher::finish(&h));
    });
    // The panels around the canvas, which every view builds again.
    for (name, f) in [("building the inspector", (|s: &State| inspector::view(s, &mut Vec::new())) as fn(&State) -> El), ("building the toolbar", |s: &State| toolbar(s, &mut Vec::new())), ("building the status bar", status)] {
        let t = Instant::now();
        for _ in 0..50 {
            std::hint::black_box(f(&rt.state));
        }
        println!("{:<34} {:6.2} ms", name, t.elapsed().as_secs_f64() * 1000.0 / 50.0);
    }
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
    // The first point as drawn: snapping may have moved it off the click.
    let first = window_at(&rt, rt.state.pattern.pieces.last().unwrap().points[0].pos);
    click(&mut rt, first);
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

#[test]
fn the_action_bar_keeps_clear_of_length_labels() {
    let mut rt = runtime();
    for r in [outline(0, 5), outline(0, 2), outline(1, 0)] {
        rt.update(move |s, _| s.sel.select_point(r, false));
        rt.frame(1.0 / 60.0);
        let (bar, _) = rt.presented("action-bar").expect("the point's bar");
        let plan = rt.state.plan(0);
        let size = rt.state.size("pattern-0");
        let (o, _) = rt.presented("pattern-0").unwrap();
        for l in plan::length_labels(&rt.state, plan, size) {
            let [w, h] = plan::tag_size(&l.text);
            let (x, y) = (o[0] + l.at[0] - w / 2.0, o[1] + l.at[1] - h / 2.0);
            let apart = x > bar[0] + bar[2] || x + w < bar[0] || y > bar[1] + bar[3] || y + h < bar[1];
            assert!(apart, "the bar for {r:?} covers {}", l.text);
        }
    }
}

#[test]
fn the_corner_bar_splits_and_closes_and_the_status_zoom_fits() {
    let mut rt = runtime();
    assert!(rt.find("close-0").is_none(), "the only pane can't close");
    let at = rt.find("right-0").expect("split right");
    click(&mut rt, at);
    let at = rt.find("close-0").expect("two panes, each closable");
    click(&mut rt, at);
    assert_eq!(rt.state.layout.panes().count(), 1);

    let id = rt.state.layout.panes().next().unwrap().id;
    rt.update(move |s, _| s.active = id);
    rt.frame(1.0 / 60.0);
    let fitted = rt.state.plan(id);
    rt.update(move |s, _| s.layout.set_plan(id, Plan { zoom: fitted.zoom * 2.0, ..fitted }));
    rt.frame(1.0 / 60.0);
    let at = rt.find("status-zoom").expect("zoom readout");
    click(&mut rt, at);
    assert!((rt.state.plan(id).zoom - fitted.zoom).abs() < 1e-9, "clicking the zoom fits the pattern again");
}

#[test]
fn agents_edit_through_the_host_as_one_undo_step() {
    use clothes3d_mcp::Host;
    let mut rt = runtime();
    let mut next = rt.state.pattern.clone();
    next.pieces[0].name = "Agent".into();
    Host::commit(&mut rt.state, "rename piece", next);
    assert_eq!(rt.state.pattern.pieces[0].name, "Agent");
    assert!(Host::undo(&mut rt.state, false));
    assert_ne!(rt.state.pattern.pieces[0].name, "Agent");
    assert!(Host::undo(&mut rt.state, true));
    assert_eq!(rt.state.pattern.pieces[0].name, "Agent");
    assert_eq!(Host::selection(&rt.state)["points"], serde_json::json!([]));
}

#[test]
fn the_window_title_marks_unsaved_changes_until_undone() {
    let mut rt = runtime();
    assert_eq!(rt.state.shown_title, "Untitled — clothes3d");
    let from = window_at(&rt, outline(0, 0).get(&rt.state.pattern).pos);
    drag(&mut rt, from, (from.0 + 37.0, from.1 + 23.0));
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.shown_title, "Untitled • — clothes3d");
    undo(&mut rt);
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.shown_title, "Untitled — clothes3d");
}


#[test]
fn fit_eases_the_view_and_the_length_labels_stay_on_their_edges() {
    let mut rt = runtime();
    let at = window_at(&rt, outline(0, 1).get(&rt.state.pattern).pos);
    click(&mut rt, at);
    let fit = rt.state.plan(0);
    rt.update(|s: &mut State, tx: &mut Tx| {
        tx.instant();
        s.layout.set_plan(0, Plan { top_left: fit.top_left + Vec2::new(-20.0, 5.0), zoom: fit.zoom * 0.6 });
    });
    rt.frame(1.0 / 60.0);
    let panned = rt.state.plan(0);
    key(&mut rt, rune::Key::Text("f".into()), rune::Mods::default());
    let size = rt.state.size("pattern-0");
    let o = origin(&rt);
    let mut seen = Vec::new();
    for _ in 0..30 {
        let plan = rt.state.plan(0);
        seen.push(plan.zoom);
        for l in plan::length_labels(&rt.state, plan, size) {
            let (r, _) = rt.presented(&format!("length-0-{}-{}", l.edge.0, l.edge.1)).expect("label drawn");
            let w = plan::tag_size(&l.text)[0];
            assert!((r[0] - (o[0] + l.at[0] - w / 2.0)).abs() < 0.5, "label off its edge mid-fit");
        }
        rt.frame(1.0 / 60.0);
    }
    assert!(seen[0] > panned.zoom && seen[0] < fit.zoom, "the first frame is part way");
    assert!(seen.windows(2).all(|w| w[1] >= w[0]), "zooming in steadily");
    // An ease-out: over half way in the first quarter of the time.
    let half = (panned.zoom * fit.zoom).sqrt();
    assert!(seen[4] > half, "{} by frame 4, half is {half}", seen[4]);
    assert_eq!(rt.state.plan(0), fit, "it lands on the fit");
    assert!(rt.state.fitting.is_empty());
}

#[test]
fn a_drape_camera_turns_to_a_preset_unless_a_hand_takes_it() {
    let mut rt = runtime();
    rt.update(|s: &mut State, _: &mut Tx| s.layout.set_kind(0, true));
    rt.frame(1.0 / 60.0);
    let yaw = |rt: &Runtime<State>| rt.state.layout.drapes().next().unwrap().1.yaw;
    let start = yaw(&rt);
    rt.update(|s: &mut State, _: &mut Tx| s.turn_camera(0, std::f32::consts::PI));
    rt.frame(1.0 / 60.0);
    let first = yaw(&rt);
    // The short way round, whichever that is, and moving from the first frame.
    let short = (std::f32::consts::PI - start).rem_euclid(std::f32::consts::TAU).min((start - std::f32::consts::PI).rem_euclid(std::f32::consts::TAU));
    assert!(first != start && (first - start).abs() < short, "part way round: {start} -> {first}");
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(yaw(&rt), std::f32::consts::PI, "lands on the preset exactly");
    assert!(rt.state.turning.is_empty());

    // Orbiting mid-turn keeps the orbit.
    rt.update(|s: &mut State, _: &mut Tx| s.turn_camera(0, 0.0));
    rt.frame(1.0 / 60.0);
    rt.update(|s: &mut State, _: &mut Tx| s.layout.cam_mut(0).unwrap().yaw = 1.0);
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(yaw(&rt), 1.0);
}

/// Each layer of the pattern drawing and its memo version, as the pane builds them.
fn layers(s: &State) -> Vec<(String, u64, rune::Shape)> {
    use std::hash::{Hash, Hasher};
    let hash = |v: &dyn Fn(&mut std::hash::DefaultHasher)| {
        let mut h = std::hash::DefaultHasher::new();
        v(&mut h);
        h.finish()
    };
    let (plan, size) = (s.plan(0), s.size("pattern-0"));
    let mut out = vec![("grid".into(), hash(&|h| plan::grid_version(s, plan, size).hash(h)), plan::grid(s, plan, size))];
    for pi in 0..s.pattern.pieces.len() {
        out.push((format!("piece-{pi}"), hash(&|h| plan::piece_version(s, pi, plan).hash(h)), plan::piece_layer(s, pi, plan)));
        out.push((format!("points-{pi}"), hash(&|h| plan::points_version(s, 0, pi, plan).hash(h)), plan::points_layer(s, 0, pi, plan)));
    }
    out.push(("seams".into(), hash(&|h| plan::seams_version(s, 0, plan).hash(h)), plan::seams_layer(s, 0, plan)));
    out
}

/// A memoised layer is drawn again only when its version changes, so any
/// input a layer reads but its version leaves out shows a stale drawing.
/// Through hovering, picking, dragging, nudging, sewing, settings and undo,
/// two moments with the same version must draw the same.
#[test]
fn every_layer_version_covers_what_the_layer_draws() {
    let mut rt = runtime();
    let mut seen: HashMap<(String, u64), rune::Shape> = HashMap::new();
    let mut moments = 0;
    let mut check = |rt: &Runtime<State>| {
        moments += 1;
        for (layer, version, shape) in layers(&rt.state) {
            match seen.get(&(layer.clone(), version)) {
                Some(before) => assert!(*before == shape, "{layer} drew differently under one version (moment {moments})"),
                None => drop(seen.insert((layer, version), shape)),
            }
        }
    };
    let [x0, y0] = origin(&rt);
    let [w, h] = rt.state.size("pattern-0");
    let sweep = |rt: &mut Runtime<State>, check: &mut dyn FnMut(&Runtime<State>)| {
        // Over points, edges, handles, seams, lines and paper alike.
        for j in 0..24 {
            for i in 0..36 {
                rt.pointer_move(x0 + w * (i as f32 + 0.5) / 36.0, y0 + h * (j as f32 + 0.5) / 24.0);
                rt.frame(1.0 / 60.0);
                check(rt);
            }
        }
        // And exactly onto every point.
        for (_, p) in edit::all_points(&rt.state.pattern.clone()) {
            let at = window_at(rt, p.pos);
            rt.pointer_move(at.0, at.1);
            rt.frame(1.0 / 60.0);
            check(rt);
        }
    };
    sweep(&mut rt, &mut check);
    // Pick things: a point, an edge (whose handles then show), a piece, a seam's row.
    let p = window_at(&rt, outline(0, 1).get(&rt.state.pattern).pos);
    click(&mut rt, p);
    check(&rt);
    sweep(&mut rt, &mut check);
    let e = on_edge(&rt, 1, 1, 0.5);
    click(&mut rt, e);
    check(&rt);
    sweep(&mut rt, &mut check);
    drag(&mut rt, p, (p.0 + 30.0, p.1 + 12.0));
    check(&rt);
    key(&mut rt, rune::Key::Right, rune::Mods::default());
    check(&rt);
    // The pattern's card lists the seams; pointing at a row lights its seam.
    rt.update(|s: &mut State, _: &mut Tx| s.sel = Selection::default());
    rt.frame(1.0 / 60.0);
    check(&rt);
    let (x, y) = rt.find("seam-row-1").expect("seam row");
    rt.pointer_move(x, y);
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.seam_hover, Some(1));
    check(&rt);
    rt.update(|s: &mut State, _: &mut Tx| s.settings.show_allowance = !s.settings.show_allowance);
    rt.frame(1.0 / 60.0);
    check(&rt);
    sweep(&mut rt, &mut check);
    undo(&mut rt);
    undo(&mut rt);
    check(&rt);
    // Sewing draws seams up front and hides points.
    key(&mut rt, rune::Key::Tab, rune::Mods::default());
    check(&rt);
    sweep(&mut rt, &mut check);
    assert!(seen.len() > 40, "only {} layer versions seen", seen.len());
}

/// Every pattern in `examples/test` opens, and through pointing, picking,
/// dragging, undo and sewing mode keeps drawing what its layer versions say.
#[test]
fn the_test_patterns_open_edit_and_draw_consistently() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/test");
    let mut files: Vec<_> = std::fs::read_dir(&dir).expect("examples/test").map(|e| e.unwrap().path()).collect();
    files.sort();
    assert!(files.len() >= 10, "only {} test patterns", files.len());
    for path in files {
        let name = path.file_stem().unwrap().to_string_lossy().into_owned();
        let mut rt = runtime();
        rt.update(|s: &mut State, _: &mut Tx| s.load(path.clone()));
        rt.frame(1.0 / 60.0);
        assert!(rt.state.file.is_some(), "{name} didn't open");
        let mut seen: HashMap<(String, u64), rune::Shape> = HashMap::new();
        let mut check = |rt: &Runtime<State>, what: &str| {
            for (layer, version, shape) in layers(&rt.state) {
                match seen.get(&(layer.clone(), version)) {
                    Some(before) => assert!(*before == shape, "{name}: {layer} drew differently under one version ({what})"),
                    None => drop(seen.insert((layer, version), shape)),
                }
            }
        };
        let [x0, y0] = origin(&rt);
        let [w, h] = rt.state.size("pattern-0");
        // Big patterns redraw slowly in a debug build: fewer stops on them.
        let big = edit::all_points(&rt.state.pattern).count() > 400;
        let (cols, rows, most) = if big { (4, 3, 12) } else { (12, 8, 100) };
        let sweep = |rt: &mut Runtime<State>, check: &mut dyn FnMut(&Runtime<State>, &str)| {
            for j in 0..rows {
                for i in 0..cols {
                    rt.pointer_move(x0 + w * (i as f32 + 0.5) / cols as f32, y0 + h * (j as f32 + 0.5) / rows as f32);
                    rt.frame(1.0 / 60.0);
                    check(rt, "sweep");
                }
            }
            // Onto points too, at most `most` or so of them.
            let pattern = rt.state.pattern.clone();
            let points: Vec<Vec2> = edit::all_points(&pattern).map(|(_, p)| p.pos).collect();
            for &p in points.iter().step_by(points.len() / most + 1) {
                let at = window_at(rt, p);
                rt.pointer_move(at.0, at.1);
                rt.frame(1.0 / 60.0);
                check(rt, "on a point");
            }
        };
        sweep(&mut rt, &mut check);
        // A point of the first piece picked and dragged, then an edge, then undone.
        let p = window_at(&rt, outline(0, 0).get(&rt.state.pattern).pos);
        click(&mut rt, p);
        check(&rt, "point picked");
        drag(&mut rt, p, (p.0 + 20.0, p.1 + 9.0));
        check(&rt, "point dragged");
        let e = on_edge(&rt, 0, 0, 0.5);
        click(&mut rt, e);
        check(&rt, "edge picked");
        sweep(&mut rt, &mut check);
        undo(&mut rt);
        check(&rt, "undone");
        key(&mut rt, rune::Key::Tab, rune::Mods::default());
        check(&rt, "sewing");
        sweep(&mut rt, &mut check);
    }
}



/// A keystroke: one letter, no modifiers.
fn letter(rt: &mut Runtime<State>, k: &str) {
    key(rt, rune::Key::Text(k.into()), rune::Mods::default());
}

/// The first seam joining two outlines, and the middle of its first side.
fn outline_seam(s: &State) -> (usize, Vec2) {
    let pieces = &s.pattern.pieces;
    let si = s.pattern.seams.iter().position(|m| m.spans().iter().all(|sp| sp.line.is_none())).expect("an outline seam");
    let side = s.pattern.seams[si].spans()[0];
    (si, clothes3d_core::sewing::point_at_fraction(&side.polyline(pieces), 0.37))
}

fn notches(s: &State) -> usize {
    s.pattern.pieces.iter().map(|p| p.notches.len()).sum()
}

#[test]
fn notching_a_sewn_edge_adds_its_match_and_delete_takes_both() {
    let mut rt = runtime();
    let (si, at) = outline_seam(&rt.state);
    let [a, b] = rt.state.pattern.seams[si].spans();
    letter(&mut rt, "n");
    assert_eq!(rt.state.tool, tools::Tool::Notch);
    let w = window_at(&rt, at);
    click(&mut rt, w);
    assert_eq!(rt.state.pattern.pieces[a.piece].notches.len(), 1);
    assert_eq!(rt.state.pattern.pieces[b.piece].notches.len(), 1, "the match on the other side");
    assert!(rt.state.pattern.unmatched_notches().is_empty());
    assert!(rt.state.sel.notch.is_some());
    assert!(rt.state.status.as_deref().is_some_and(|m| m.contains("match")), "{:?}", rt.state.status);
    key(&mut rt, rune::Key::Delete, rune::Mods::default());
    assert_eq!(notches(&rt.state), 0, "a notch and its match go together");
    undo(&mut rt);
    assert_eq!(notches(&rt.state), 2);
}

#[test]
fn dragging_a_notch_slides_it_along_and_its_match_follows() {
    let mut rt = runtime();
    let (si, at) = outline_seam(&rt.state);
    let a = rt.state.pattern.seams[si].spans()[0];
    rt.state.checkpoint();
    let pos = rt.state.pattern.pieces[a.piece].outline_pos_at(at).expect("on the outline");
    rt.state.pattern.add_notch(a.piece, pos);
    rt.state.send_pattern();
    letter(&mut rt, "v");
    let pieces = &rt.state.pattern.pieces;
    let to = clothes3d_core::sewing::point_at_fraction(&a.polyline(pieces), 0.6);
    let (from, to) = (window_at(&rt, at), window_at(&rt, to));
    drag(&mut rt, from, to);
    let p = &rt.state.pattern.pieces[a.piece];
    assert!((p.eval_pos(p.notches[0].at) - at).length() > 1.0, "the notch moved");
    assert!(rt.state.pattern.unmatched_notches().is_empty(), "its match came along");
    assert_eq!(rt.state.sel.notch, Some((a.piece, 0)));
}

#[test]
fn a_family_button_shows_the_tool_used_last_and_its_menu_switches_tools() {
    let mut rt = runtime();
    assert!(rt.find("tool-n").is_some() && rt.find("tool-d").is_none(), "Marks shows Notch first");
    letter(&mut rt, "d");
    assert_eq!(rt.state.tool, tools::Tool::DrillHole);
    assert!(rt.find("tool-d").is_some() && rt.find("tool-n").is_none(), "now it shows the drill hole");
    let chevron = rt.find("family-marks").expect("the Marks menu button");
    click(&mut rt, chevron);
    assert_eq!(rt.state.family_menu, Some("marks"));
    let item = rt.elements().into_iter()
        .find(|e| !e.exiting && (e.label.as_deref() == Some("Notch") || e.text.as_deref() == Some("Notch")))
        .map(|e| (e.rect[0] + e.rect[2] / 2.0, e.rect[1] + e.rect[3] / 2.0))
        .expect("the Notch item");
    click(&mut rt, item);
    assert_eq!(rt.state.tool, tools::Tool::Notch);
    assert_eq!(rt.state.family_menu, None);
    // Picking another family's tool leaves Marks showing the notch.
    letter(&mut rt, "p");
    assert!(rt.find("tool-n").is_some());
}

#[test]
fn a_dart_at_a_corner_is_refused_and_says_why() {
    let mut rt = runtime();
    let s = &rt.state;
    let (pi, k) = s.pattern.pieces.iter().enumerate().filter(|(_, p)| p.closed).find_map(|(pi, p)| {
        let n = p.points.len();
        (0..n).find(|&k| {
            let (a, b, c) = (p.points[(k + n - 1) % n].pos, p.points[k].pos, p.points[(k + 1) % n].pos);
            let (u, v) = (b - a, c - b);
            p.points[k].kind == clothes3d_core::model::PointKind::Turn && (u.x * v.y - u.y * v.x).abs() > 0.5 * u.length() * v.length()
        }).map(|k| (pi, k))
    }).expect("a sharp corner");
    letter(&mut rt, "t");
    let at = window_at(&rt, rt.state.pattern.pieces[pi].points[k].pos);
    rt.pointer_move(at.0, at.1);
    rt.frame(1.0 / 60.0);
    let plan = rt.state.plan(0);
    let o = origin(&rt);
    let note = tools::hover_note(&rt.state, plan, [at.0 - o[0], at.1 - o[1]]).expect("a note at the corner");
    assert!(note.blocks(), "{note:?}");
    click(&mut rt, at);
    assert!(rt.state.dart.is_none(), "nothing placed");
    assert!(rt.state.status.as_deref().is_some_and(|m| m.contains("corner")), "{:?}", rt.state.status);
}

#[test]
fn the_grain_line_turns_with_its_piece_and_its_card_sets_it() {
    let mut rt = runtime();
    let pi = (0..rt.state.pattern.pieces.len()).find(|&i| rt.state.pattern.pieces[i].closed).unwrap();
    assert!(rt.state.pattern.pieces[pi].grain.is_none());
    rt.update(move |s, _| s.sel = Selection::piece(pi));
    rt.frame(1.0 / 60.0);
    letter(&mut rt, "r");
    let angle = rt.state.pattern.pieces[pi].grain_line().angle();
    assert!((angle.abs() - 90.0).abs() < 1e-6, "turned with the piece: {angle}");
    rt.update(move |s, _| s.sel.select_grain(pi));
    rt.frame(1.0 / 60.0);
    let bias = rt.find("grain-bias").expect("the grain card");
    click(&mut rt, bias);
    assert!((rt.state.pattern.pieces[pi].grain_line().angle() - 45.0).abs() < 1e-6);
    // Delete leaves the piece and its grain alone.
    let n = rt.state.pattern.pieces.len();
    key(&mut rt, rune::Key::Delete, rune::Mods::default());
    assert_eq!(rt.state.pattern.pieces.len(), n);
}

#[test]
fn a_check_badge_marks_an_uneven_seam_and_selects_it() {
    let mut rt = runtime();
    let checks = notes::checks(&rt.state);
    let (i, seam) = checks.iter().enumerate().find_map(|(i, n)| match n.about {
        clothes3d_core::annotate::About::Seam(si) => Some((i, si)),
        _ => None,
    }).expect("the sample's uneven seam is flagged");
    let badge = rt.find(&format!("check-0-{i}")).expect("its badge on the pane");
    click(&mut rt, badge);
    assert_eq!(rt.state.sel.seams, [seam]);
    assert!(rt.state.status.as_deref().is_some_and(|m| m.contains("differ")), "{:?}", rt.state.status);
}

#[test]
fn the_inspector_cuts_a_piece_from_a_fabric_preset_and_undo_takes_it_back() {
    let mut rt = runtime();
    assert!(rt.state.pattern.pieces[0].closed, "the sample's first piece is closed");
    rt.update(|s, _| s.sel = Selection::piece(0));
    rt.frame(1.0 / 60.0);
    rt.frame(1.0);
    let trigger = rt.find("piece-fabric-trigger").expect("fabric picker");
    click(&mut rt, trigger);
    assert!(rt.state.fabric_select, "the list opened");
    // Default, then the presets in order: poplin, jersey, rib, linen, denim.
    let denim = rt.find("rows/option5").expect("the denim option");
    click(&mut rt, denim);
    assert!(!rt.state.fabric_select, "choosing closes the list");
    assert_eq!(rt.state.pattern.fabric_of(0).map(|f| f.name.as_str()), Some("Denim"));
    undo(&mut rt);
    assert!(rt.state.pattern.fabric_of(0).is_none() && rt.state.pattern.fabrics.is_empty());
}

/// Two 100-wide panels beside each other, the left 300 tall with notches
/// 100 and 200 up its right side, the right 320 tall with notches 110 and
/// 210 up its left side: the middle span matches, the outer ones don't.
fn walk_pattern() -> Pattern {
    use clothes3d_core::model::{Notch, Point};
    use clothes3d_core::sewing::OutlinePos;
    let rect = |name: &str, x: f64, h: f64| {
        let mut p = Piece::new(name);
        for (px, py) in [(x, 0.0), (x + 100.0, 0.0), (x + 100.0, h), (x, h)] {
            p.points.push(Point::turn(Vec2::new(px, py)));
        }
        p.closed = true;
        p
    };
    let mut a = rect("Back", 0.0, 300.0);
    a.notches = vec![Notch { at: OutlinePos::new(1, 1.0 / 3.0) }, Notch { at: OutlinePos::new(1, 2.0 / 3.0) }];
    let mut b = rect("Front", 200.0, 320.0);
    b.notches = vec![Notch { at: OutlinePos::new(3, 210.0 / 320.0) }, Notch { at: OutlinePos::new(3, 110.0 / 320.0) }];
    let mut pat = Pattern { pieces: vec![a, b], ..Pattern::default() };
    pat.assign_piece_ids();
    pat
}

fn with_pattern(pat: Pattern) -> Runtime<State> {
    let mut rt = runtime();
    rt.update(move |s, _| {
        s.pattern = pat;
        s.after_history();
    });
    rt.frame(1.0 / 60.0);
    rt.frame(1.0 / 60.0);
    rt
}

#[test]
fn walking_two_edges_shows_each_span_and_sews_one_seam_per_span() {
    let mut rt = with_pattern(walk_pattern());
    key(&mut rt, rune::Key::Text("w".into()), rune::Mods::default());
    assert_eq!(rt.state.tool, tools::Tool::Walk);
    // Up Back's right side, then up Front's left side (which runs down).
    for (pi, seg, t) in [(0, 1, 0.0), (0, 1, 1.0), (1, 3, 1.0), (1, 3, 0.0)] {
        let at = on_edge(&rt, pi, seg, t);
        click(&mut rt, at);
    }
    let w = rt.state.walk.clone().expect("walking");
    let walk = w.run(&rt.state);
    assert_eq!(walk.spans.len(), 3);
    assert!(walk.spans[1].within_tolerance && !walk.spans[0].within_tolerance, "{:?}", walk.spans);

    // Ease on the first span, match the last, then sew.
    press_key(&mut rt, "walk-ease-0");
    assert!(rt.state.walk.as_ref().unwrap().ease[0]);
    press_key(&mut rt, "walk-fix-a-2");
    let walk = rt.state.walk.as_ref().unwrap().run(&rt.state);
    assert!(walk.spans[2].within_tolerance, "{:?}", walk.spans[2]);
    assert!(walk.spans[1].within_tolerance, "the crown kept its length");
    key(&mut rt, rune::Key::Enter, rune::Mods::default());
    assert!(rt.state.walk.is_none());
    assert_eq!(rt.state.pattern.seams.len(), 3);
    assert!(rt.state.pattern.seams[0].ease);
    assert_eq!(rt.state.sel.seams.len(), 3);
}

#[test]
fn a_linked_lining_and_drafting_from_the_cut_line_from_the_piece_card() {
    let mut rt = with_pattern(walk_pattern());
    rt.update(|s, _| s.sel = Selection::piece(0));
    rt.frame(1.0 / 60.0);
    press_key(&mut rt, "linked-copy");
    assert_eq!(rt.state.pattern.pieces.len(), 3);
    assert_eq!(rt.state.pattern.symmetries.len(), 1);
    assert_eq!(rt.state.sel.piece, Some(2), "the lining is selected");

    // Drafted from its cut line, the lining's outline moves in; the
    // original follows (shapes are linked) but keeps no allowance.
    rt.frame(1.0 / 60.0);
    press_key(&mut rt, "inset");
    let p = &rt.state.pattern;
    let w = p.pieces[2].seam_allowance;
    assert!(w > 0.0);
    let lining_min = p.pieces[2].bounds().unwrap().0;
    assert!((p.pieces[0].bounds().unwrap().0 - Vec2::new(w, w)).length() < 1e-6, "the main piece follows the shape");
    assert_eq!(p.pieces[0].seam_allowance, 0.0, "but keeps its own allowance");
    assert!(lining_min.y > 0.0);
}

#[test]
fn a_mark_guide_is_made_on_one_strap_and_placed_on_the_other() {
    let mut pat = walk_pattern();
    pat.pieces[0].drill_holes = vec![Vec2::new(20.0, 280.0)];
    let mut rt = with_pattern(pat);
    // Back's left edge (segment 3, running down from the top).
    rt.update(|s, _| s.sel.select_segment(0, 3, false));
    rt.frame(1.0 / 60.0);
    press_key(&mut rt, "guide-new");
    assert_eq!(rt.state.pattern.guides.len(), 1);
    assert_eq!(rt.state.pattern.guides[0].holes.len(), 1);
    // Front's right edge runs up: place the guide from its top.
    rt.update(|s, _| s.sel.select_segment(1, 1, false));
    rt.frame(1.0 / 60.0);
    press_key(&mut rt, "guide-place-rev-0");
    let front = &rt.state.pattern.pieces[1];
    assert!(front.drill_holes.iter().any(|h| (*h - Vec2::new(280.0, 300.0)).length() < 1e-6), "{:?}", front.drill_holes);

    // Moving the hole on Back moves it on Front.
    rt.update(|s, _| {
        s.checkpoint();
        s.pattern.pieces[0].drill_holes[0] = Vec2::new(30.0, 270.0);
        s.edited();
    });
    let front = &rt.state.pattern.pieces[1];
    assert!(front.drill_holes.iter().any(|h| (*h - Vec2::new(270.0, 290.0)).length() < 1e-6), "{:?}", front.drill_holes);
}
