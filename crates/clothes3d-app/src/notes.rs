//! Annotations on a pattern pane ([`clothes3d_core::annotate`]): the active
//! tool's note beside the pointer (the spot it would snap to, a measurement,
//! or in amber why it can't go there), and the pattern's checks as badges
//! on what they're about. Every kind is colored by its tone, the same way.

use clothes3d_core::annotate::{About, Annotation, Tone};
use rune::{Color, El, el, text};

use crate::plan::Plan;
use crate::{State, motion, theme};

pub fn color(tone: Tone) -> Color {
    match tone {
        Tone::Neutral => theme::muted(),
        Tone::Good => theme::ok(),
        Tone::Warning | Tone::Invalid => theme::warn(),
    }
}

/// What goes beside the pointer in pane `pane`: a length being typed, else
/// the active tool's note.
pub fn pointer_note(s: &State, pane: usize, plan: Plan) -> Option<(String, Color)> {
    let (_, at) = s.pointer.filter(|p| p.0 == pane)?;
    if !s.typed.is_empty() {
        return Some((format!("{}  ⏎", s.typed), theme::accent()));
    }
    let note = crate::tools::hover_note(s, plan, at)?;
    let text = if note.blocks() { format!("⊘ {}", note.text) } else { note.text };
    Some((text, color(note.tone)))
}

/// The pattern's checks: seams whose sides differ by more than the
/// tolerance, notches with no match where they're sewn.
pub fn checks(s: &State) -> Vec<Annotation> {
    let u = s.settings.lengths();
    s.pattern.check(s.settings.seam_tolerance, |v| u.format(v))
}

/// A badge for each check on pane `pane`: hovering says what's wrong, a
/// press selects what it's about.
pub fn badges(s: &State, pane: usize, plan: Plan, size: [f32; 2]) -> Vec<El> {
    let mut out = Vec::new();
    for (i, note) in checks(s).into_iter().enumerate() {
        let p = plan.to_screen(note.at);
        if p[0] < -20.0 || p[1] < -20.0 || p[0] > size[0] + 20.0 || p[1] > size[1] + 20.0 {
            continue;
        }
        let about = note.about;
        let ink = color(note.tone);
        // Up and to the right of the spot, clear of the line it marks.
        out.push(
            el().key(&format!("check-{pane}-{i}")).role("button").label(&note.text).help(&note.text)
                .absolute(p[0] + 4.0, p[1] - 20.0).size(16.0, 16.0).items_center().justify_center().radius(8.0)
                .fill(theme::with_alpha(ink, 0.18)).border(1.0, ink).hover(theme::with_alpha(ink, 0.35))
                .instant_changes().transition(motion::fade())
                .on_press(move |s: &mut State| select(s, about))
                .child(text("!").font(crate::MONO_SMALL).color(ink)),
        );
    }
    out
}

/// Select what an annotation is about, and say what it says.
fn select(s: &mut State, about: About) {
    let text = checks(s).into_iter().find(|n| n.about == about).map(|n| n.text);
    match about {
        About::Seam(i) => s.sel.select_seam(i, false),
        About::Notch(pi, i) => s.sel.select_notch(pi, i),
        About::Segment(pi, seg) => s.sel.select_segment(pi, seg, false),
        About::Piece(pi) => s.sel = crate::edit::Selection::piece(pi),
        About::Spot => {}
    }
    if let Some(text) = text {
        s.message(text);
    }
}
