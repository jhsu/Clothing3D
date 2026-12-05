//! JSON descriptions of the pattern for MCP replies, in display units.

use serde_json::{Value, json};

use clothes3d_core::model::{DrapeForm, LineKind, Pattern, Piece, Point, PointKind, Polycurve, Vec2};
use clothes3d_core::sewing::EdgeSpan;
use clothes3d_core::walk::EdgeWalk;
use clothes3d_core::units::Units;

/// Converts mm to the reply's units, rounded to keep replies short.
#[derive(Clone, Copy)]
pub struct Fmt {
    pub units: Units,
}

impl Fmt {
    pub fn len(self, mm: f64) -> f64 {
        let v = self.units.display_value(mm);
        let scale = match self.units {
            Units::Millimeters => 1e3,
            Units::Inches => 1e4,
        };
        let r = (v * scale).round() / scale;
        if r == 0.0 { 0.0 } else { r } // no "-0"
    }

    pub fn area(self, mm2: f64) -> f64 {
        let s = self.units.display_value(1.0);
        self.len(mm2 * s) // one factor here, one in `len`
    }

    pub fn xy(self, v: Vec2) -> Value {
        json!({ "x": self.len(v.x), "y": self.len(v.y) })
    }

    pub fn name(self) -> &'static str {
        match self.units {
            Units::Millimeters => "mm",
            Units::Inches => "in",
        }
    }
}

fn bounds(f: Fmt, piece: &Piece) -> Value {
    piece.bounds().map_or(Value::Null, |(lo, hi)| json!({ "min": f.xy(lo), "max": f.xy(hi) }))
}

fn piece_seams(pattern: &Pattern, piece: usize) -> Vec<usize> {
    (0..pattern.seams.len())
        .filter(|&s| pattern.seams[s].spans().iter().any(|sp| sp.piece == piece))
        .collect()
}

/// One line per piece, for the pattern overview.
pub fn piece_summary(f: Fmt, pattern: &Pattern, i: usize) -> Value {
    let p = &pattern.pieces[i];
    json!({
        "index": i,
        "name": p.name,
        "closed": p.closed,
        "points": p.points.len(),
        "segments": p.segment_count(),
        "perimeter": f.len(p.perimeter()),
        "area": if p.closed { f.area(p.area().abs()) } else { 0.0 },
        "seam_allowance": f.len(p.seam_allowance),
        "bounds": bounds(f, p),
        "internal_lines": p.internals.len(),
        "drill_holes": p.drill_holes.len(),
        "notches": p.notches.len(),
        "pins": p.pins.len(),
        "quantity": p.quantity,
    })
}

fn point(f: Fmt, j: usize, pt: &Point) -> Value {
    let mut v = json!({
        "index": j,
        "x": f.len(pt.pos.x),
        "y": f.len(pt.pos.y),
        "kind": match pt.kind { PointKind::Turn => "turn", PointKind::Curve => "curve" },
    });
    if !pt.corner.is_auto() {
        v["cut_corner"] = pt.corner.label().to_lowercase().into();
    }
    if let Some(h) = pt.handle_in {
        v["handle_in"] = f.xy(h);
    }
    if let Some(h) = pt.handle_out {
        v["handle_out"] = f.xy(h);
    }
    v
}

/// Everything about one piece: points, handles and segment lengths.
pub fn piece_detail(f: Fmt, pattern: &Pattern, i: usize) -> Value {
    let p = &pattern.pieces[i];
    let points: Vec<Value> = p.points.iter().enumerate().map(|(j, pt)| point(f, j, pt)).collect();
    let segments: Vec<Value> = (0..p.segment_count())
        .map(|s| {
            let (a, b) = p.segment_ends(s);
            let mut v = json!({
                "index": s,
                "from": a,
                "to": b,
                "length": f.len(p.segment_length(s)),
                "curved": p.segment_is_curved(s),
                "allowance": f.len(p.segment_allowance(s)),
            });
            if p.points[s].allowance.is_some() {
                v["own_allowance"] = true.into();
            }
            v
        })
        .collect();
    let mut v = piece_summary(f, pattern, i);
    v["points"] = points.into();
    v["segments"] = segments.into();
    v["seams"] = piece_seams(pattern, i).into();
    let lines: Vec<Value> = (p.internals.iter().enumerate())
        .map(|(li, line)| {
            let (kind, angle) = match line.kind {
                LineKind::Mark => ("mark", None),
                LineKind::Stitch => ("stitch", None),
                LineKind::Fold { angle } => ("fold", Some(angle)),
                LineKind::LengthenShorten => ("lengthen_shorten", None),
                LineKind::Cutout => ("cutout", None),
            };
            let mut v = json!({
                "index": li,
                "kind": kind,
                "closed": line.closed,
                "length": f.len(line.perimeter()),
                "points": line.points.iter().enumerate().map(|(j, pt)| point(f, j, pt)).collect::<Vec<_>>(),
            });
            if let Some(a) = angle {
                v["fold_angle"] = a.into();
            }
            // Ends attached to the outline, as the outline segment they're on.
            let ends: Vec<Value> = line.anchors.iter().map(|a| a.map_or(Value::Null, |a| a.seg.into())).collect();
            if ends.iter().any(|e| !e.is_null()) {
                v["ends_on_segments"] = ends.into();
            }
            v
        })
        .collect();
    v["internal_lines"] = lines.into();
    v["drill_holes"] = p.drill_holes.iter().enumerate().map(|(h, &at)| {
        let mut v = f.xy(at);
        v["index"] = h.into();
        v
    }).collect::<Vec<_>>().into();
    v["notches"] = (0..p.notches.len()).map(|n| notch(f, pattern, i, n)).collect::<Vec<_>>().into();
    let g = p.grain_line();
    v["grain"] = json!({
        "angle": (g.angle() * 10.0).round() / 10.0,
        "start": f.xy(g.start),
        "end": f.xy(g.end),
        "own": p.grain.is_some(),
    });
    if let Some(a) = &p.arrangement {
        v["arrangement"] = json!({
            "point": a.point,
            "offset": f.xy(a.offset),
            "rotation": a.rotation,
            "flipped": a.flipped,
            "clearance": f.len(a.clearance),
        });
    }
    if let Some(pl) = &p.placement {
        v["placement"] = json!({
            "position": { "x": f.len(pl.position[0]), "y": f.len(pl.position[1]), "z": f.len(pl.position[2]) },
            "rotation": pl.rotation,
            "flipped": pl.flipped,
        });
    }
    if !p.pins.is_empty() {
        v["pins"] = p
            .pins
            .iter()
            .map(|pin| json!({ "segment": pin.seg, "t": (pin.t * 1e4).round() / 1e4 }))
            .collect::<Vec<_>>()
            .into();
    }
    if let Some(pd) = p.particle_distance {
        v["particle_distance"] = f.len(pd).into();
    }
    v
}

/// Notch `n` of piece `i`: where it is, and the pieces it is sewn to that
/// have (or lack) a matching notch.
fn notch(f: Fmt, pattern: &Pattern, i: usize, n: usize) -> Value {
    let p = &pattern.pieces[i];
    let at = p.notches[n].at;
    let (mut matched, mut missing) = (Vec::new(), Vec::new());
    for partner in pattern.notch_partners(i, n) {
        let other = &pattern.pieces[partner.piece];
        let list = if other.notch_near(other.eval_pos(partner.at), None).is_some() { &mut matched } else { &mut missing };
        list.push(other.name.clone());
    }
    let pos = p.eval_pos(at);
    json!({
        "index": n,
        "segment": at.seg,
        "distance": f.len(p.notch_distance(n)),
        "x": f.len(pos.x),
        "y": f.len(pos.y),
        "matched_on": matched,
        "missing_on": missing,
    })
}

fn span(f: Fmt, pattern: &Pattern, s: &EdgeSpan) -> Value {
    let pos = |p: clothes3d_core::sewing::OutlinePos| json!({ "segment": p.seg, "t": (p.t * 1e4).round() / 1e4 });
    let mut v = json!({
        "piece": s.piece,
        "piece_name": pattern.pieces[s.piece].name,
        "start": pos(s.start),
        "end": pos(s.end),
        "forward": s.forward,
        "length": f.len(s.length(&pattern.pieces)),
    });
    // On an internal line, by its index; segments are the line's.
    if let Some(id) = s.line {
        v["line"] = pattern.pieces[s.piece].line_index(id).into();
    }
    v
}

/// Seam `i` with both edge lengths and whether they match within `tolerance` (mm).
pub fn seam(f: Fmt, pattern: &Pattern, i: usize, tolerance: f64) -> Value {
    let s = &pattern.seams[i];
    let [la, lb] = s.spans().map(|sp| sp.length(&pattern.pieces));
    let mut v = json!({
        "index": i,
        "a": span(f, pattern, &s.a),
        "b": span(f, pattern, &s.b),
        "difference": f.len(la - lb),
        "within_tolerance": (la - lb).abs() <= tolerance,
    });
    if s.ease {
        v["ease"] = true.into();
    }
    v
}

/// A notch-by-notch walk of two edges: each span between paired notches
/// with both lengths and their difference.
pub fn walk(f: Fmt, pattern: &Pattern, w: &EdgeWalk) -> Value {
    json!({
        "units": f.name(),
        "a": span(f, pattern, &w.a),
        "b": span(f, pattern, &w.b),
        "notch_pairs": w.pairs.iter().map(|&(x, y)| [x, y]).collect::<Vec<_>>(),
        "unpaired_notches_a": w.unpaired_a,
        "unpaired_notches_b": w.unpaired_b,
        "spans": w.spans.iter().map(|s| json!({
            "index": s.index,
            "length_a": f.len(s.length_a),
            "length_b": f.len(s.length_b),
            "difference": f.len(s.delta),
            "within_tolerance": s.within_tolerance,
        })).collect::<Vec<_>>(),
        "total_difference": f.len(w.total_delta),
    })
}

/// Seams on any of `pieces` whose edges differ by more than `tolerance` mm.
pub fn seam_warnings(f: Fmt, pattern: &Pattern, pieces: &[usize], tolerance: f64) -> Vec<Value> {
    (0..pattern.seams.len())
        .filter(|&i| {
            let s = &pattern.seams[i];
            let [la, lb] = s.spans().map(|sp| sp.length(&pattern.pieces));
            !s.ease && (la - lb).abs() > tolerance && s.spans().iter().any(|sp| pieces.contains(&sp.piece))
        })
        .map(|i| seam(f, pattern, i, tolerance))
        .collect()
}

pub fn overview(f: Fmt, pattern: &Pattern, tolerance: f64) -> Value {
    let mut v = json!({
        "units": f.name(),
        "form": match pattern.form { DrapeForm::DressForm => "dress_form", DrapeForm::None => "none" },
        "seam_tolerance": f.len(tolerance),
        "pieces": (0..pattern.pieces.len()).map(|i| piece_summary(f, pattern, i)).collect::<Vec<_>>(),
        "seams": (0..pattern.seams.len()).map(|i| seam(f, pattern, i, tolerance)).collect::<Vec<_>>(),
        // Edits to one side of a link are mirrored onto the other.
        "symmetries": pattern.symmetries.iter().map(|s| json!({
            "pieces": if s.is_halves() { vec![s.a] } else { vec![s.a, s.b] },
            "kind": if s.is_halves() { "halves" } else if s.axis().is_some() { "mirrored pieces" } else { "linked copies" },
            "own_allowance": s.own_allowance,
        })).collect::<Vec<_>>(),
    });
    if !pattern.guides.is_empty() {
        v["guides"] = pattern.guides.iter().enumerate().map(|(g, guide)| json!({
            "index": g,
            "name": guide.name,
            // Marks as {x: along the edge, y: in from it}.
            "holes": guide.holes.iter().map(|&h| f.xy(h)).collect::<Vec<_>>(),
            "lines": guide.lines.iter().map(|l| l.iter().map(|&p| f.xy(p)).collect::<Vec<_>>()).collect::<Vec<_>>(),
            "placements": guide.placements.iter().map(|pl| {
                let piece = pattern.pieces.iter().position(|p| p.id == pl.piece);
                json!({
                    "piece": piece,
                    "start": { "segment": pl.start.seg, "t": (pl.start.t * 1e4).round() / 1e4 },
                    "end": { "segment": pl.end.seg, "t": (pl.end.t * 1e4).round() / 1e4 },
                })
            }).collect::<Vec<_>>(),
        })).collect::<Vec<_>>().into();
    }
    // Notches whose sewn-to place on another piece has no notch.
    let unmatched = pattern.unmatched_notches();
    if !unmatched.is_empty() {
        v["unmatched_notches"] = unmatched.iter().map(|&(pi, n, partner)| json!({
            "piece": pi,
            "piece_name": pattern.pieces[pi].name,
            "notch": n,
            "seam": partner.seam,
            "missing_on": partner.piece,
            "missing_on_name": pattern.pieces[partner.piece].name,
        })).collect::<Vec<_>>().into();
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rounding_and_area() {
        let mm = Fmt { units: Units::Millimeters };
        let inch = Fmt { units: Units::Inches };
        assert_eq!(mm.len(12.345_678), 12.346);
        assert_eq!(inch.len(25.4), 1.0);
        assert_eq!(inch.area(25.4 * 25.4 * 2.0), 2.0);
        assert_eq!(mm.len(-1e-9), 0.0);
    }
}
