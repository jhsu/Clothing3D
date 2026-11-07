//! Writes the test patterns in `examples/test/`, each made to exercise one
//! part of the editor: real garments, edge cases, and sizes that stress
//! drawing. Built through the core API so links, darts and anchors are as
//! the app would make them.
//!
//! `cargo run -p clothes3d-core --example test_patterns`

use std::f64::consts::{FRAC_PI_2, PI, TAU};
use std::path::Path;

use clothes3d_core::model::{InternalLine, Isometry, LineKind, Pattern, Piece, Point, PointKind, Vec2};
use clothes3d_core::sewing::{EdgeSpan, OutlinePos, Seam, sew_proportionally};

fn v(x: f64, y: f64) -> Vec2 {
    Vec2::new(x, y)
}

fn turn(x: f64, y: f64) -> Point {
    Point::turn(v(x, y))
}

fn curve(x: f64, y: f64) -> Point {
    Point { pos: v(x, y), kind: PointKind::Curve, ..Point::default() }
}

/// A smooth point with its outgoing handle `(dx, dy)` and the incoming one opposite.
fn smooth(x: f64, y: f64, dx: f64, dy: f64) -> Point {
    Point { handle_in: Some(v(-dx, -dy)), handle_out: Some(v(dx, dy)), ..curve(x, y) }
}

fn piece(name: &str, points: Vec<Point>) -> Piece {
    Piece {
        id: 0,
        name: name.into(),
        points,
        closed: true,
        seam_allowance: 0.0,
        arrangement: None,
        internals: Vec::new(),
        drill_holes: Vec::new(),
    }
}

fn rect(name: &str, x: f64, y: f64, w: f64, h: f64) -> Piece {
    piece(name, vec![turn(x, y), turn(x + w, y), turn(x + w, y + h), turn(x, y + h)])
}

fn moved(mut p: Piece, dx: f64, dy: f64) -> Piece {
    p.transform(&Isometry::translation(v(dx, dy)));
    p
}

fn add(pat: &mut Pattern, p: Piece) -> usize {
    pat.pieces.push(p);
    pat.pieces.len() - 1
}

/// Index of the outline point of `piece` at `at`.
fn point_at(pat: &Pattern, piece: usize, at: Vec2) -> usize {
    let pts = &pat.pieces[piece].points;
    pts.iter()
        .position(|p| (p.pos - at).length() < 1e-6)
        .unwrap_or_else(|| panic!("no point at ({}, {}) on {}", at.x, at.y, pat.pieces[piece].name))
}

/// The shorter stretch of `piece`'s outline from the point at `from` to the point at `to`.
fn span(pat: &Pattern, piece: usize, from: Vec2, to: Vec2) -> EdgeSpan {
    let (a, b) = (point_at(pat, piece, from), point_at(pat, piece, to));
    EdgeSpan::shortest(&pat.pieces, piece, None, OutlinePos::new(a, 0.0), OutlinePos::new(b, 0.0))
}

/// Sew `a` to `b`, `b` walked the other way, as two facing edges are.
fn sew(a: EdgeSpan, b: EdgeSpan) -> Seam {
    Seam { a, b: b.reversed() }
}

fn sew_edges(pat: &mut Pattern, (pa, a0, a1): (usize, Vec2, Vec2), (pb, b0, b1): (usize, Vec2, Vec2)) {
    let (a, b) = (span(pat, pa, a0, a1), span(pat, pb, b0, b1));
    pat.seams.push(Seam { a, b });
}

/// An open internal line anchored by whichever of its ends lie on the outline.
fn anchored(p: &Piece, points: Vec<Point>, kind: LineKind) -> InternalLine {
    let ends = [points[0].pos, points[points.len() - 1].pos];
    let mut line = InternalLine { kind, ..InternalLine::new(points) };
    line.anchors = ends.map(|e| p.outline_pos_at(e));
    assert!(line.anchors.iter().any(Option::is_some), "line off {}'s outline", p.name);
    line
}

fn free(points: Vec<Point>, kind: LineKind, closed: bool) -> InternalLine {
    InternalLine { kind, closed, ..InternalLine::new(points) }
}

// ------------------------------------------------------------- garments

/// A T-shirt: fronts and backs cut on the fold and unfolded into linked
/// halves, a mirrored pair of sleeves, and a neckband folded lengthwise.
fn tshirt() -> Pattern {
    let mut pat = Pattern::default();
    // Half front, centre front on x = 0, hem at y = 0.
    let half = |name: &str, neck: f64| {
        piece(name, vec![
            turn(0.0, 0.0),
            turn(260.0, 0.0),
            turn(260.0, 420.0),
            curve(212.0, 505.0),
            turn(190.0, 610.0),
            turn(75.0, 640.0),
            curve(36.0, neck + 18.0),
            turn(0.0, neck),
        ])
    };
    let front = add(&mut pat, half("Front", 575.0));
    let back = add(&mut pat, moved(half("Back", 618.0), 650.0, 0.0));
    pat.unfold_symmetric(front, &[7]).unwrap();
    pat.unfold_symmetric(back, &[7]).unwrap();

    let sleeve = add(&mut pat, moved(piece("Sleeve", vec![
        turn(20.0, 0.0),
        turn(320.0, 0.0),
        turn(340.0, 250.0),
        curve(275.0, 320.0),
        curve(170.0, 365.0),
        curve(65.0, 320.0),
        turn(0.0, 250.0),
    ]), 1200.0, 0.0));
    let other = pat.duplicate_mirrored(sleeve);
    pat.pieces[sleeve].name = "Sleeve right".into();
    pat.pieces[other].name = "Sleeve left".into();

    let band = add(&mut pat, rect("Neckband", 0.0, -200.0, 480.0, 50.0));
    let fold = anchored(&pat.pieces[band], vec![turn(0.0, -175.0), turn(480.0, -175.0)], LineKind::Fold { angle: 0.0 });
    pat.pieces[band].internals.push(fold);

    let (f, b) = (v(0.0, 0.0), v(650.0, 0.0));
    for side in [1.0, -1.0] {
        let at = |o: Vec2, x: f64, y: f64| o + v(side * x, y);
        // Shoulder and side seams.
        let seam = sew(span(&pat, front, at(f, 190.0, 610.0), at(f, 75.0, 640.0)), span(&pat, back, at(b, 190.0, 610.0), at(b, 75.0, 640.0)));
        pat.seams.push(seam);
        let seam = sew(span(&pat, front, at(f, 260.0, 0.0), at(f, 260.0, 420.0)), span(&pat, back, at(b, 260.0, 0.0), at(b, 260.0, 420.0)));
        pat.seams.push(seam);
    }
    // Each sleeve: its underarm closed, its cap set into both armholes.
    for (s, side) in [(sleeve, 1.0), (other, -1.0)] {
        let p = |i: usize| pat.pieces[s].points[i].pos;
        let (hem_a, hem_b, under_a, top, under_b) = (p(0), p(1), p(2), p(4), p(6));
        let seam = sew(span(&pat, s, hem_b, under_a), span(&pat, s, hem_a, under_b));
        pat.seams.push(seam);
        let at = |o: Vec2, x: f64, y: f64| o + v(side * x, y);
        let armholes = [
            span(&pat, front, at(f, 260.0, 420.0), at(f, 190.0, 610.0)),
            span(&pat, back, at(b, 190.0, 610.0), at(b, 260.0, 420.0)),
        ];
        let cap = [span(&pat, s, under_a, top), span(&pat, s, top, under_b)];
        let seams = sew_proportionally(&pat.pieces, &cap, &armholes);
        pat.seams.extend(seams);
    }
    // The band around the neckline, front then back.
    let necks = [span(&pat, front, v(75.0, 640.0), v(-75.0, 640.0)), span(&pat, back, v(575.0, 640.0), v(725.0, 640.0))];
    let edge = [span(&pat, band, v(0.0, -200.0), v(480.0, -200.0))];
    let seams = sew_proportionally(&pat.pieces, &necks, &edge);
    pat.seams.extend(seams);
    pat
}

/// An A-line skirt: waist darts (sewn legs, drill holes just short of the
/// tips), a waistband with its fold, and lengthen/shorten lines.
fn skirt() -> Pattern {
    let mut pat = Pattern::default();
    let panel = |name: &str, dx: f64| {
        moved(piece(name, vec![turn(0.0, 0.0), turn(680.0, 0.0), turn(590.0, 600.0), curve(340.0, 612.0), turn(90.0, 600.0)]), dx, 0.0)
    };
    let front = add(&mut pat, panel("Skirt front", 0.0));
    let back = add(&mut pat, panel("Skirt back", 780.0));
    for (pi, dx, depth) in [(front, 0.0, 110.0), (back, 780.0, 150.0)] {
        for (seg, t) in [(2, 0.45), (3, 0.55)] {
            // The tip straight below where the dart opens, so its legs match.
            let pts = &pat.pieces[pi].points;
            let x = pts[seg].pos.lerp(pts[seg + 1].pos, t).x;
            let tip = v(x, 605.0 - depth);
            pat.add_dart(pi, OutlinePos::new(seg, t), tip, 22.0).unwrap();
            pat.pieces[pi].drill_holes.push(tip + v(0.0, 10.0));
        }
        let p = &pat.pieces[pi];
        let ls = anchored(p, vec![turn(dx + 33.0, 220.0), turn(dx + 647.0, 220.0)], LineKind::LengthenShorten);
        let centre = anchored(p, vec![turn(dx + 340.0, 0.0), turn(dx + 340.0, 612.0)], LineKind::Mark);
        pat.pieces[pi].internals.extend([ls, centre]);
    }
    sew_edges(&mut pat, (front, v(680.0, 0.0), v(590.0, 600.0)), (back, v(870.0, 600.0), v(780.0, 0.0)));
    sew_edges(&mut pat, (front, v(90.0, 600.0), v(0.0, 0.0)), (back, v(1460.0, 0.0), v(1370.0, 600.0)));

    let band = add(&mut pat, rect("Waistband", 0.0, 700.0, 1060.0, 80.0));
    let fold = anchored(&pat.pieces[band], vec![turn(0.0, 740.0), turn(1060.0, 740.0)], LineKind::Fold { angle: 0.0 });
    pat.pieces[band].internals.push(fold);
    pat.pieces[band].drill_holes.extend([v(30.0, 720.0), v(1030.0, 720.0)]);
    pat
}

/// A bodice whose front is two linked halves and whose back is a linked
/// mirrored pair, with curves set by hand-placed handles.
fn bodice() -> Pattern {
    let mut pat = Pattern::default();
    let front = add(&mut pat, piece("Bodice front", vec![
        turn(0.0, 0.0),
        turn(230.0, 0.0),
        turn(245.0, 250.0),
        smooth(200.0, 330.0, -12.0, 40.0),
        turn(175.0, 420.0),
        turn(70.0, 450.0),
        smooth(40.0, 400.0, -22.0, -18.0),
        turn(0.0, 385.0),
    ]));
    pat.unfold_symmetric(front, &[7]).unwrap();
    let back = add(&mut pat, piece("Bodice back", vec![
        turn(400.0, 0.0),
        turn(630.0, 0.0),
        turn(630.0, 440.0),
        smooth(590.0, 455.0, -18.0, -3.0),
        turn(530.0, 460.0),
        turn(415.0, 430.0),
        smooth(390.0, 330.0, 10.0, -45.0),
        turn(385.0, 250.0),
    ]));
    let mirror = pat.duplicate_mirrored(back);
    pat.pieces[mirror].name = "Bodice back left".into();
    pat.pieces[back].name = "Bodice back right".into();
    let dart = anchored(&pat.pieces[back], vec![turn(470.0, 0.0), curve(500.0, 120.0), turn(530.0, 0.0)], LineKind::Stitch);
    pat.pieces[back].internals.push(dart);
    // Centre back between the pair, shoulder and side on the right.
    let cb = |pat: &Pattern, pi: usize| {
        let p = &pat.pieces[pi].points;
        (pi, p[1].pos, p[2].pos)
    };
    let (a, b) = (cb(&pat, back), cb(&pat, mirror));
    sew_edges(&mut pat, a, (b.0, b.2, b.1));
    let seam = sew(span(&pat, front, v(175.0, 420.0), v(70.0, 450.0)), span(&pat, back, v(415.0, 430.0), v(530.0, 460.0)));
    pat.seams.push(seam);
    let seam = sew(span(&pat, front, v(230.0, 0.0), v(245.0, 250.0)), span(&pat, back, v(400.0, 0.0), v(385.0, 250.0)));
    pat.seams.push(seam);
    pat
}

// ------------------------------------------------------------ edge cases

/// Seams whose sides don't match: a hair over, inches over, sewn twisted,
/// and part of an edge to the whole of another.
fn mismatched() -> Pattern {
    let mut pat = Pattern::default();
    let mut pair = |name: &str, y: f64, a: f64, b: f64| {
        let pa = add(&mut pat, rect(&format!("{name} A"), 0.0, y, 160.0, a));
        let pb = add(&mut pat, rect(&format!("{name} B"), 240.0, y, 160.0, b));
        (pa, pb)
    };
    let close = pair("3 mm over", 0.0, 300.0, 303.0);
    let far = pair("50 mm over", 400.0, 300.0, 350.0);
    let twisted = pair("Twisted", 850.0, 300.0, 300.0);
    let part = pair("Part edge", 1250.0, 300.0, 300.0);
    for (pa, pb) in [close, far] {
        let e = |pat: &Pattern, p: usize, i: usize| pat.pieces[p].points[i].pos;
        let a = span(&pat, pa, e(&pat, pa, 1), e(&pat, pa, 2));
        let b = span(&pat, pb, e(&pat, pb, 0), e(&pat, pb, 3));
        pat.seams.push(Seam { a, b });
    }
    // Up A's right edge and down B's left: the seam crosses itself.
    let (pa, pb) = twisted;
    let a = EdgeSpan { piece: pa, line: None, start: OutlinePos::new(1, 0.0), end: OutlinePos::new(1, 1.0), forward: true };
    let b = EdgeSpan { piece: pb, line: None, start: OutlinePos::new(3, 0.0), end: OutlinePos::new(3, 1.0), forward: true };
    pat.seams.push(Seam { a, b });
    let (pa, pb) = part;
    let a = EdgeSpan { piece: pa, line: None, start: OutlinePos::new(1, 0.2), end: OutlinePos::new(1, 0.8), forward: true };
    let b = EdgeSpan { piece: pb, line: None, start: OutlinePos::new(3, 1.0), end: OutlinePos::new(3, 0.0), forward: false };
    pat.seams.push(Seam { a, b });
    pat
}

/// Curves only: a quarter circle skirt with exact arc handles, a collar of
/// auto-smooth points, a teardrop with a cusp, and an S-bend.
fn curves() -> Pattern {
    let mut pat = Pattern::default();
    // A quarter ring, arcs of 4 Bézier segments each.
    let arc = |r: f64, from: f64, to: f64, n: usize| -> Vec<Point> {
        let step = (to - from) / n as f64;
        let k = 4.0 / 3.0 * (step / 4.0).tan() * r;
        (0..=n)
            .map(|i| {
                let a = from + step * i as f64;
                let (s, c) = a.sin_cos();
                let tangent = v(-s, c) * k;
                let mut p = Point { kind: PointKind::Curve, ..turn(r * c, r * s) };
                p.handle_out = (i < n).then_some(tangent);
                p.handle_in = (i > 0).then_some(tangent * -1.0);
                if i == 0 || i == n {
                    p.kind = PointKind::Turn;
                }
                p
            })
            .collect()
    };
    let mut ring = arc(650.0, 0.0, FRAC_PI_2, 4);
    ring.extend(arc(150.0, FRAC_PI_2, 0.0, 2));
    add(&mut pat, piece("Quarter circle skirt", ring));

    let collar = (0..=8)
        .map(|i| {
            let a = PI * i as f64 / 8.0;
            curve(900.0 + 220.0 * a.cos(), 300.0 + 140.0 * a.sin())
        })
        .chain((0..=8).map(|i| {
            let a = PI - PI * i as f64 / 8.0;
            curve(900.0 + 150.0 * a.cos(), 300.0 + 70.0 * a.sin())
        }))
        .collect::<Vec<_>>();
    let mut collar = piece("Collar", collar);
    for i in [0, 8, 9, 17] {
        collar.points[i].kind = PointKind::Turn;
    }
    add(&mut pat, collar);

    // A cusp: a turn point whose handles leave in different directions.
    let mut tip = turn(1300.0, 260.0);
    tip.handle_in = Some(v(60.0, -60.0));
    tip.handle_out = Some(v(60.0, 60.0));
    add(&mut pat, piece("Teardrop", vec![tip, smooth(1450.0, 260.0, 0.0, 90.0), curve(1400.0, 420.0)]));

    add(&mut pat, piece("S-bend strip", vec![
        turn(0.0, 800.0),
        smooth(300.0, 860.0, 120.0, 0.0),
        turn(600.0, 800.0),
        turn(600.0, 860.0),
        smooth(300.0, 920.0, -120.0, 0.0),
        turn(0.0, 860.0),
    ]));
    pat
}

/// Seam allowance: a piece default, edges with their own (a fold at 0, a
/// deep hem), a curved piece, and a notch narrower than the allowance.
fn allowance() -> Pattern {
    let mut pat = Pattern::default();
    let mut p = rect("Overrides", 0.0, 0.0, 300.0, 400.0);
    p.seam_allowance = 15.0;
    p.points[0].allowance = Some(40.0);
    p.points[3].allowance = Some(0.0);
    add(&mut pat, p);
    let mut round = piece("Curved", (0..10).map(|i| {
        let a = TAU * i as f64 / 10.0;
        curve(600.0 + 150.0 * a.cos(), 200.0 + 180.0 * a.sin())
    }).collect());
    round.seam_allowance = 10.0;
    add(&mut pat, round);
    let mut notched = piece("Narrow notch", vec![
        turn(900.0, 0.0),
        turn(1200.0, 0.0),
        turn(1200.0, 400.0),
        turn(1055.0, 400.0),
        turn(1050.0, 250.0),
        turn(1045.0, 400.0),
        turn(900.0, 400.0),
    ]);
    notched.seam_allowance = 12.0;
    add(&mut pat, notched);
    add(&mut pat, rect("No allowance", 1400.0, 0.0, 200.0, 200.0));
    pat
}

/// Every kind of internal line, anchored and free, open and closed, and a
/// pocket sewn onto its placement line.
fn internal_lines() -> Pattern {
    let mut pat = Pattern::default();
    let panel = add(&mut pat, rect("Panel", 0.0, 0.0, 600.0, 800.0));
    let p = &pat.pieces[panel];
    let lines = vec![
        free(vec![turn(60.0, 740.0), turn(200.0, 700.0)], LineKind::Mark, false),
        anchored(p, vec![turn(0.0, 650.0), turn(600.0, 650.0)], LineKind::Stitch),
        anchored(p, vec![turn(150.0, 800.0), turn(150.0, 450.0)], LineKind::Fold { angle: 90.0 }),
        anchored(p, vec![turn(450.0, 800.0), turn(450.0, 450.0)], LineKind::Fold { angle: 270.0 }),
        anchored(p, vec![turn(0.0, 400.0), turn(600.0, 400.0)], LineKind::LengthenShorten),
        anchored(p, vec![turn(0.0, 100.0), smooth(300.0, 180.0, 120.0, 0.0), turn(600.0, 100.0)], LineKind::Stitch),
        free(vec![turn(200.0, 200.0), turn(400.0, 200.0), turn(400.0, 340.0), turn(200.0, 340.0)], LineKind::Stitch, true),
    ];
    pat.pieces[panel].internals = lines;
    pat.pieces[panel].drill_holes = vec![v(210.0, 330.0), v(390.0, 330.0), v(300.0, 560.0)];
    let pocket = add(&mut pat, rect("Pocket", 700.0, 200.0, 200.0, 140.0));
    pat.assign_piece_ids();
    // The pocket's sides and bottom onto the same three sides of the closed
    // placement line, both walked the same way: the pocket lies on top of it.
    let line = Some(pat.pieces[panel].internals[6].id);
    let a = EdgeSpan { piece: pocket, line: None, start: OutlinePos::new(3, 0.0), end: OutlinePos::new(2, 0.0), forward: true };
    let b = EdgeSpan { piece: panel, line, start: OutlinePos::new(3, 0.0), end: OutlinePos::new(2, 0.0), forward: true };
    pat.seams.push(Seam { a, b });
    pat
}

/// Shapes the editor and mesher must survive: open, self-crossing,
/// repeated points, a sliver, two points, and an edge a hundredth of a mm long.
fn broken() -> Pattern {
    let mut pat = Pattern::default();
    let mut open = piece("Open outline", vec![turn(0.0, 0.0), turn(200.0, 0.0), curve(260.0, 150.0), turn(200.0, 300.0)]);
    open.closed = false;
    add(&mut pat, open);
    add(&mut pat, piece("Figure eight", vec![turn(400.0, 0.0), turn(600.0, 300.0), turn(600.0, 0.0), turn(400.0, 300.0)]));
    add(&mut pat, piece("Repeated point", vec![turn(800.0, 0.0), turn(1000.0, 0.0), turn(1000.0, 0.0), turn(1000.0, 300.0), turn(800.0, 300.0)]));
    add(&mut pat, piece("Sliver", vec![turn(1200.0, 0.0), turn(1400.0, 0.0), turn(1300.0, 0.0001)]));
    add(&mut pat, piece("Two points", vec![turn(0.0, 500.0), turn(200.0, 600.0)]));
    add(&mut pat, piece("Tiny edge", vec![turn(400.0, 500.0), turn(600.0, 500.0), turn(600.0, 700.0), turn(600.01, 700.0), turn(400.0, 700.0)]));
    let mut hairpin = piece("Hairpin curve", vec![turn(800.0, 500.0), smooth(1000.0, 520.0, 0.0, 400.0), turn(810.0, 500.0)]);
    hairpin.seam_allowance = 10.0;
    add(&mut pat, hairpin);
    pat
}

// ---------------------------------------------------------- big and small

/// A 14 × 14 patchwork of squares, each sewn to its neighbours.
fn quilt() -> Pattern {
    const N: usize = 14;
    const SIDE: f64 = 60.0;
    const PITCH: f64 = 80.0;
    let mut pat = Pattern::default();
    for j in 0..N {
        for i in 0..N {
            add(&mut pat, rect(&format!("Patch {}{}", (b'A' + j as u8) as char, i + 1), i as f64 * PITCH, j as f64 * PITCH, SIDE, SIDE));
        }
    }
    let at = |i: usize, j: usize| j * N + i;
    for j in 0..N {
        for i in 0..N {
            // Right edge (seg 1) to the next one's left (seg 3); top (seg 2) to the bottom (seg 0) above.
            let edge = |p: usize, seg: usize, forward: bool| {
                let (s, e) = if forward { (0.0, 1.0) } else { (1.0, 0.0) };
                EdgeSpan { piece: p, line: None, start: OutlinePos::new(seg, s), end: OutlinePos::new(seg, e), forward }
            };
            if i + 1 < N {
                pat.seams.push(Seam { a: edge(at(i, j), 1, true), b: edge(at(i + 1, j), 3, false) });
            }
            if j + 1 < N {
                pat.seams.push(Seam { a: edge(at(i, j), 2, true), b: edge(at(i, j + 1), 0, false) });
            }
        }
    }
    pat
}

/// One piece with 1,200 points around a scalloped flower.
fn huge_piece() -> Pattern {
    let n = 1200;
    let points = (0..n)
        .map(|i| {
            let a = TAU * i as f64 / n as f64;
            let r = 500.0 + 40.0 * (12.0 * a).sin();
            let p = v(r * a.cos(), r * a.sin());
            if i % 3 == 0 { Point::turn(p) } else { Point { pos: p, kind: PointKind::Curve, ..Point::default() } }
        })
        .collect();
    let mut p = piece("Scalloped flower", points);
    p.seam_allowance = 8.0;
    p.internals.push(free(vec![turn(-200.0, 0.0), turn(200.0, 0.0)], LineKind::Mark, false));
    p.drill_holes.push(v(0.0, 0.0));
    let mut pat = Pattern::default();
    add(&mut pat, p);
    pat
}

/// Pieces of very different sizes far apart: a 2 m panel, a 2 cm tab
/// sewn to it from across the layout, and a narrow strap.
fn spread() -> Pattern {
    let mut pat = Pattern::default();
    let panel = add(&mut pat, rect("Panel 2 m", 0.0, 0.0, 2000.0, 1500.0));
    let tab = add(&mut pat, rect("Tab 2 cm", 5000.0, 3000.0, 20.0, 20.0));
    add(&mut pat, rect("Strap", -3000.0, -2000.0, 6.0, 900.0));
    add(&mut pat, rect("Medium", 2400.0, 0.0, 300.0, 300.0));
    let a = EdgeSpan { piece: panel, line: None, start: OutlinePos::new(2, 0.495), end: OutlinePos::new(2, 0.505), forward: true };
    let b = EdgeSpan { piece: tab, line: None, start: OutlinePos::new(0, 1.0), end: OutlinePos::new(0, 0.0), forward: false };
    pat.seams.push(Seam { a, b });
    pat
}

/// Makes one test pattern.
type Maker = fn() -> Pattern;

fn main() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/test");
    std::fs::create_dir_all(&dir).unwrap();
    let all: [(&str, Maker); 11] = [
        ("tshirt", tshirt),
        ("skirt", skirt),
        ("bodice-linked", bodice),
        ("mismatched-seams", mismatched),
        ("curves", curves),
        ("allowance", allowance),
        ("internal-lines", internal_lines),
        ("broken", broken),
        ("quilt", quilt),
        ("huge-piece", huge_piece),
        ("spread", spread),
    ];
    for (name, make) in all {
        let mut pat = make();
        pat.assign_piece_ids();
        pat.validate_symmetries();
        let path = dir.join(format!("{name}.json"));
        std::fs::write(&path, serde_json::to_string(&pat).unwrap() + "\n").unwrap();
        println!("{name}: {} pieces, {} seams, {} links", pat.pieces.len(), pat.seams.len(), pat.symmetries.len());
    }
}
