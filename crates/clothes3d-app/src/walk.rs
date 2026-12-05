//! The walk tool (W): check two edges notch by notch before sewing them.
//! Pick the two edges like free sewing (start and end of each, no length
//! snap); the inspector then lists every span between paired notches with
//! both lengths, and the canvas marks each span's difference. A span can be
//! marked as intentional ease, or reshaped to match the other edge with its
//! ends held; Enter sews the edges one seam per span.

use clothes3d_core::annotate::Tone;
use clothes3d_core::sewing::EdgeSpan;
use clothes3d_core::walk::EdgeWalk;
use rune::{El, LineCap, Shape, row, spacer, text};
use rune::tok::type_;

use crate::plan::Plan;
use crate::ui::{self, button, colored, link, note, primary, prop, section, subtitle, title};
use crate::{State, theme};

/// Two edges being walked, and the choices made about their spans.
#[derive(Clone, Debug, PartialEq)]
pub struct Walk {
    pub a: EdgeSpan,
    pub b: EdgeSpan,
    /// Notch pairs `(on a, on b)`; `None` pairs them in order.
    pub pairs: Option<Vec<(usize, usize)>>,
    /// Spans marked as intentional ease, by index.
    pub ease: Vec<bool>,
    /// The seam being walked again, replaced when the walk is sewn.
    pub replaces: Option<usize>,
}

impl Walk {
    pub fn new(a: EdgeSpan, b: EdgeSpan) -> Self {
        Self { a, b, pairs: None, ease: Vec::new(), replaces: None }
    }

    pub fn run(&self, s: &State) -> EdgeWalk {
        s.pattern.walk_edges(self.a, self.b, self.pairs.as_deref(), &self.ease, s.settings.seam_tolerance)
    }
}

pub fn hint(s: &State) -> &'static str {
    if s.walk.is_some() {
        return "Check the spans in the inspector · Enter sews one seam per span · Esc starts over";
    }
    match s.sew {
        crate::sew::SewState::Idle => "Click where the first edge to walk starts",
        crate::sew::SewState::FirstStart(_) => "Click where it ends",
        crate::sew::SewState::First(_) => "Click where the edge it's sewn to starts (the end sewn to the first's start)",
        crate::sew::SewState::SecondStart(..) => "Click where that edge ends",
    }
}

/// `d` without a minus sign on a difference that rounds to nothing.
fn tidy(d: f64) -> f64 {
    if d.abs() < 0.005 { 0.0 } else { d }
}

/// Tone of a span's difference.
fn tone(span: &clothes3d_core::walk::WalkSpan) -> Tone {
    if span.ease {
        Tone::Neutral
    } else if span.within_tolerance {
        Tone::Good
    } else {
        Tone::Warning
    }
}

fn ink(t: Tone) -> rune::Color {
    match t {
        Tone::Good => theme::ok(),
        Tone::Warning => theme::warn(),
        _ => theme::muted(),
    }
}

/// The walk on the canvas: each span on both edges in its tone, a tick
/// joining each pair of notches.
pub fn preview(s: &State, plan: Plan, mut shape: Shape) -> Shape {
    let Some(w) = &s.walk else { return shape };
    let walk = w.run(s);
    let pieces = &s.pattern.pieces;
    for span in &walk.spans {
        let c = ink(tone(span));
        for side in [span.a, span.b] {
            shape = crate::sew::span(shape, pieces, plan, &side, 4.0, theme::with_alpha(c, 0.85));
        }
    }
    for (na, nb) in walk.notches_a.iter().zip(&walk.notches_b) {
        if walk.pairs.contains(&(na.index, nb.index)) {
            shape = shape.line(plan.to_screen(na.pos), plan.to_screen(nb.pos), 1.0, LineCap::Round, theme::with_alpha(theme::ink(), 0.4));
        }
    }
    shape
}

/// Each span's difference beside it on the canvas: `(where, text, ink)`.
pub fn tags(s: &State, plan: Plan) -> Vec<([f32; 2], String, rune::Color)> {
    let Some(w) = &s.walk else { return Vec::new() };
    let walk = w.run(s);
    let u = s.settings.lengths();
    let pieces = &s.pattern.pieces;
    walk.spans
        .iter()
        .map(|span| {
            let pts = span.a.polyline(pieces);
            let mid = pts.get(pts.len() / 2).copied().unwrap_or_default();
            let label = if span.ease { format!("ease {}", u.number(tidy(span.delta))) } else { format!("Δ {}", u.number(tidy(span.delta))) };
            let [w, h] = crate::plan::tag_size(&label);
            let p = plan.to_screen(mid);
            ([p[0] - w / 2.0, p[1] - h - 6.0], label, ink(tone(span)))
        })
        .collect()
}

/// The inspector card for the walk.
pub fn card(s: &State) -> El {
    let Some(w) = s.walk.clone() else { return ui::card(vec![], vec![]) };
    let walk = w.run(s);
    let pieces = &s.pattern.pieces;
    let u = s.settings.lengths();
    let name = |sp: &EdgeSpan| pieces[sp.piece].name.clone();
    let total_ok = walk.total_delta.abs() <= s.settings.seam_tolerance;
    let mut body = vec![
        title(format!("{} ↔ {}", name(&w.a), name(&w.b))),
        subtitle(format!("{} notch pair{} · A {} · B {}", walk.pairs.len(), if walk.pairs.len() == 1 { "" } else { "s" }, u.format(walk.total_a), u.format(walk.total_b))),
        prop("Difference", colored(u.number(tidy(walk.total_delta)), if total_ok { theme::ok() } else { theme::warn() })),
        section("SPANS", Some(walk.spans.len().to_string())),
    ];
    let n = walk.spans.len();
    for span in &walk.spans {
        let i = span.index;
        let from = if i == 0 { "start".to_string() } else { format!("n{i}") };
        let to = if i + 1 == n { "end".to_string() } else { format!("n{}", i + 1) };
        let ease = span.ease;
        let mut r = row().key(&format!("walk-span-{i}")).w_full().min_h(theme::ROW_H).items_center().gap(6.0)
            .child(text(format!("{from}→{to}")).font(type_::BODY).color(theme::ink()))
            .child(text(format!("{} · {}", u.number(span.length_a), u.number(span.length_b))).font(crate::MONO_SMALL).color(theme::muted()))
            .child(spacer())
            .child(colored(u.number(tidy(span.delta)), ink(tone(span))))
            .child(link(&format!("walk-ease-{i}"), if ease { "eased ✓" } else { "ease" }, move |s| {
                if let Some(w) = &mut s.walk {
                    w.ease.resize(n.max(w.ease.len()), false);
                    w.ease[i] = !ease;
                }
            }));
        if !span.within_tolerance {
            r = r.child(link(&format!("walk-fix-a-{i}"), "fix A", move |s| adjust(s, i, 0)))
                .child(link(&format!("walk-fix-b-{i}"), "fix B", move |s| adjust(s, i, 1)));
        }
        body.push(r);
    }
    if !walk.unpaired_a.is_empty() || !walk.unpaired_b.is_empty() {
        body.push(note(format!(
            "Unpaired notches: {} on A, {} on B. Notches pair in order along each edge.",
            walk.unpaired_a.len(),
            walk.unpaired_b.len()
        )));
    }
    if !walk.pairs.is_empty() {
        let mut pairs = row().w_full().gap(6.0).pt(4.0).child(text("Pairs").font(type_::LABEL).color(theme::muted()));
        for (k, &p) in walk.pairs.iter().enumerate() {
            pairs = pairs.child(link(&format!("walk-unpair-{k}"), &format!("Unpair {}", k + 1), move |s| unpair(s, p)));
        }
        if w.pairs.is_some() {
            pairs = pairs.child(link("walk-pair-all", "Pair all", |s| {
                if let Some(w) = &mut s.walk {
                    w.pairs = None;
                }
            }));
        }
        body.push(pairs);
    }
    body.push(note("Ease marks a difference as intended. Fix A (or B) reshapes that edge's part of the span to the other's length; its notches and every other span stay put."));
    body.push(row().pt(8.0).gap(6.0)
        .child(primary("walk-sew", &format!("Sew {} seam{}", n, if n == 1 { "" } else { "s" }), sew))
        .child(button("walk-cancel", "Cancel", |s| s.walk = None)));
    ui::card(vec![ui::here("Walk")], body)
}

/// Take pair `p` out of the walk's pairing.
fn unpair(s: &mut State, p: (usize, usize)) {
    let Some(w) = &s.walk else { return };
    let walk = w.run(s);
    let pairs: Vec<(usize, usize)> = walk.pairs.into_iter().filter(|&q| q != p).collect();
    if let Some(w) = &mut s.walk {
        w.pairs = Some(pairs);
        w.ease.clear();
    }
}

/// Reshape side `side`'s part of span `i` to the other side's length.
fn adjust(s: &mut State, i: usize, side: usize) {
    let Some(w) = s.walk.clone() else { return };
    let walk = w.run(s);
    let Some(span) = walk.spans.get(i) else { return };
    let target = if side == 0 { span.length_b } else { span.length_a };
    s.checkpoint();
    match s.pattern.adjust_walk_span(&walk, i, side, target) {
        Ok((a, b)) => {
            s.walk = Some(Walk { a, b, ..w });
            let u = s.settings.lengths();
            s.message(format!("Span reshaped to {} with its ends held", u.format(target)));
            s.edited();
        }
        Err(e) => {
            s.abandon_checkpoint();
            s.message(e);
        }
    }
}

/// Sew the walk: one seam per span, eased spans marked.
pub fn sew(s: &mut State) {
    let Some(w) = s.walk.take() else { return };
    let walk = w.run(s);
    s.checkpoint();
    if let Some(old) = w.replaces.filter(|&i| i < s.pattern.seams.len()) {
        s.pattern.seams.remove(old);
    }
    let made = s.pattern.sew_walked(&walk);
    if made.is_empty() {
        s.abandon_checkpoint();
        return s.message("Nothing to sew: the edges have no length");
    }
    s.sel.clear();
    for &i in &made {
        s.sel.select_seam(i, true);
    }
    let eased = walk.spans.iter().filter(|sp| sp.ease).count();
    s.message(format!("{} seams created along the notches{}", made.len(), if eased > 0 { format!(", {eased} eased") } else { String::new() }));
    s.edited();
}
