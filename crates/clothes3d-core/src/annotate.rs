//! Annotations: notes a front end shows on the pattern. Each is about one
//! thing, sits at one place and has a tone, so every kind of note is drawn,
//! colored and acted on the same way:
//!
//! - the name of the spot a tool would snap to ("Middle of edge"),
//! - a spot a tool can't use, and why ("Darts go in closed pieces"); a
//!   click there says so instead of acting,
//! - a readout that is within or outside a limit (a seam's two lengths),
//! - something to check on the pattern itself ([`Pattern::check`]): seams
//!   whose sides differ, notches with no match where they are sewn.

use crate::model::{Pattern, Piece, PointKind, Polycurve, Vec2};
use crate::sewing::OutlinePos;

/// How an annotation reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Tone {
    /// Information: a name, a measurement.
    Neutral,
    /// Within a limit, or as it should be.
    Good,
    /// Worth checking, but allowed.
    Warning,
    /// Not allowed here: a click says why instead of acting.
    Invalid,
}

/// What an annotation is about, for selecting it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum About {
    /// A place, not a thing: what a tool would do there.
    Spot,
    Piece(usize),
    /// Outline segment `(piece, segment)`.
    Segment(usize, usize),
    /// Notch `(piece, notch)`.
    Notch(usize, usize),
    Seam(usize),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Annotation {
    pub tone: Tone,
    /// Where it sits, in pattern space (mm).
    pub at: Vec2,
    pub text: String,
    pub about: About,
}

impl Annotation {
    pub fn new(tone: Tone, at: Vec2, text: impl Into<String>, about: About) -> Self {
        Self { tone, at, text: text.into(), about }
    }

    /// A spot a tool can't use: `why` it can't.
    pub fn invalid(at: Vec2, why: impl Into<String>) -> Self {
        Self::new(Tone::Invalid, at, why, About::Spot)
    }

    /// Whether a click here should say why rather than act.
    pub fn blocks(&self) -> bool {
        self.tone == Tone::Invalid
    }
}

/// A named place on an outline that tools snap to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SpotName {
    Corner,
    SmoothPoint,
    Middle,
    Notch,
}

impl SpotName {
    pub fn label(self) -> &'static str {
        match self {
            Self::Corner => "Corner",
            Self::SmoothPoint => "Point",
            Self::Middle => "Middle of edge",
            Self::Notch => "Notch",
        }
    }
}

impl Piece {
    /// The place on the outline a click near `at` lands: within `reach` mm,
    /// a notch, else a point, else the middle of the segment; otherwise `at`
    /// itself, unnamed.
    pub fn snap_spot(&self, at: OutlinePos, reach: f64) -> (OutlinePos, Option<SpotName>) {
        let pos = self.eval_pos(at);
        let near = |p: Vec2| (p - pos).length() <= reach;
        if let Some(n) = self.notches.iter().filter(|n| near(self.eval_pos(n.at))).min_by(|a, b| {
            (self.eval_pos(a.at) - pos).length().total_cmp(&(self.eval_pos(b.at) - pos).length())
        }) {
            return (n.at, Some(SpotName::Notch));
        }
        let n = self.segment_count();
        for (i, end) in [(at.seg, 0.0), ((at.seg + 1) % self.points.len().max(1), 1.0)] {
            if i < self.points.len() && near(self.points[i].pos) {
                let name = if self.points[i].kind == PointKind::Turn { SpotName::Corner } else { SpotName::SmoothPoint };
                return (OutlinePos::new(at.seg, end), Some(name));
            }
        }
        if at.seg < n {
            let mid = self.pos_on_segment(at.seg, self.segment_length(at.seg) * 0.5);
            if near(self.eval_pos(mid)) {
                return (mid, Some(SpotName::Middle));
            }
        }
        (at, None)
    }
}

impl Pattern {
    /// What to check on the pattern: seams whose two sides differ by more
    /// than `tolerance` mm, and notches with no match where they are sewn.
    /// `len` formats a length for the text.
    pub fn check(&self, tolerance: f64, len: impl Fn(f64) -> String) -> Vec<Annotation> {
        let pieces = &self.pieces;
        let mut out = Vec::new();
        for (si, seam) in self.seams.iter().enumerate() {
            if seam.ease {
                continue;
            }
            let [a, b] = seam.spans();
            let d = a.length(pieces) - b.length(pieces);
            if d.abs() > tolerance {
                let pts = a.polyline(pieces);
                let at = crate::sewing::point_at_fraction(&pts, 0.5);
                out.push(Annotation::new(Tone::Warning, at, format!("Seam {}: sides differ by {}", si + 1, len(d.abs())), About::Seam(si)));
            }
        }
        for (pi, i, partner) in self.unmatched_notches() {
            let p = &pieces[pi];
            let text = format!("No matching notch on {}", pieces[partner.piece].name);
            out.push(Annotation::new(Tone::Warning, p.eval_pos(p.notches[i].at), text, About::Notch(pi, i)));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Notch, Point};
    use crate::sewing::{EdgeSpan, Seam};

    fn square(x: f64) -> Piece {
        let mut p = Piece::new("sq");
        for (px, py) in [(x, 0.0), (x + 100.0, 0.0), (x + 100.0, 100.0), (x, 100.0)] {
            p.points.push(Point::turn(Vec2::new(px, py)));
        }
        p.closed = true;
        p
    }

    #[test]
    fn clicks_snap_to_notches_corners_and_middles() {
        let mut p = square(0.0);
        assert_eq!(p.snap_spot(OutlinePos::new(0, 0.52), 3.0), (OutlinePos::new(0, 0.5), Some(SpotName::Middle)));
        assert_eq!(p.snap_spot(OutlinePos::new(0, 0.98), 3.0), (OutlinePos::new(0, 1.0), Some(SpotName::Corner)));
        assert_eq!(p.snap_spot(OutlinePos::new(0, 0.3), 3.0), (OutlinePos::new(0, 0.3), None));
        p.notches.push(Notch { at: OutlinePos::new(0, 0.49) });
        assert_eq!(p.snap_spot(OutlinePos::new(0, 0.5), 3.0).1, Some(SpotName::Notch));
    }

    #[test]
    fn the_check_finds_uneven_seams_and_lone_notches() {
        let mut short = square(200.0);
        short.points[2].pos.y = 50.0; // its right side is 50 long
        let span = |piece, seg| EdgeSpan { piece, line: None, start: OutlinePos::new(seg, 0.0), end: OutlinePos::new(seg, 1.0), forward: true };
        let mut pat = Pattern { pieces: vec![square(0.0), short], seams: vec![Seam::new(span(0, 1), span(1, 1))], ..Pattern::default() };
        let mm = |v: f64| format!("{v:.0} mm");
        let notes = pat.check(1.0, mm);
        assert_eq!(notes.len(), 1);
        assert_eq!((notes[0].tone, notes[0].about), (Tone::Warning, About::Seam(0)));
        assert!(notes[0].text.contains("differ by"), "{}", notes[0].text);
        pat.pieces[0].notches.push(Notch { at: OutlinePos::new(1, 0.5) });
        assert!(pat.check(1.0, mm).iter().any(|n| n.about == About::Notch(0, 0)));
        assert!(pat.check(100.0, mm).iter().all(|n| n.about != About::Seam(0)));
    }
}
