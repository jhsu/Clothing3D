//! The action bar: a few buttons floating over the selection in the active
//! pattern pane, for the things most often done to what's selected. The
//! inspector has the rest.

use clothes3d_core::model::{PointKind, Polycurve, Vec2};
use rune::{El, row};

use crate::edit::PointRef;
use crate::inspector::{Subject, bend_outward, subject};
use crate::plan::Plan;
use crate::tools::Tool;
use crate::{State, motion, theme, ui};

const HEIGHT: f32 = 40.0;
/// Distances from the selection the bar tries, nearest first, above and
/// then below it, taking the first clear of every length label.
const GAPS: [f32; 4] = [14.0, 34.0, 58.0, 90.0];

/// The bar for pattern pane `id` (drawn with `plan`, `size` points), when
/// there's a selection to act on and nothing else going on.
pub fn view(s: &State, id: usize, plan: Plan, size: [f32; 2], labels: &[crate::plan::LengthLabel]) -> Option<El> {
    let quiet = s.drag.is_none() && s.menu.is_none() && s.drawing.is_none() && !s.palette.open;
    if s.active != id || !quiet || !matches!(s.tool, Tool::Select | Tool::Curve | Tool::SelectSeam) {
        return None;
    }
    let buttons = buttons(s)?;
    let (lo, hi) = bounds(s)?;
    let (a, b) = (plan.to_screen(lo), plan.to_screen(hi));
    let (left, right, top, bottom) = (a[0].min(b[0]), a[0].max(b[0]), a[1].min(b[1]), a[1].max(b[1]));
    let width: f32 = buttons.iter().map(|(_, label, _)| label.chars().count() as f32 * 7.5 + 26.0).sum::<f32>()
        + 4.0 * (buttons.len() as f32 - 1.0) + 10.0;
    if right < 0.0 || left > size[0] || bottom < 0.0 || top > size[1] {
        return None;
    }
    // Centered over the selection, inside the pane, as close as it goes
    // without covering a length label; above it if there's room.
    let x = ((left + right - width) / 2.0).clamp(8.0, (size[0] - width - 8.0).max(8.0));
    let labels: Vec<[f32; 4]> = labels.iter()
        .map(|l| {
            let [w, h] = crate::plan::tag_size(&l.text);
            [l.at[0] - w / 2.0, l.at[1] - h / 2.0, w, h]
        })
        .collect();
    let clear = |y: f32| labels.iter().all(|r| r[0] > x + width || r[0] + r[2] < x || r[1] > y + HEIGHT || r[1] + r[3] < y);
    let fits = |y: f32| y >= 8.0 && y + HEIGHT <= size[1] - 8.0;
    let above = GAPS.map(|g| top - g - HEIGHT);
    let below = GAPS.map(|g| bottom + g);
    let y = above.iter().chain(&below).copied().find(|&y| fits(y) && clear(y))
        .or_else(|| above.iter().chain(&below).copied().find(|&y| fits(y)))
        .unwrap_or((bottom + GAPS[0]).min(size[1] - HEIGHT - 8.0));
    // It moves with the selection exactly, and grows out of the side facing it.
    let mut bar = row().key("action-bar").absolute(x, y).h(HEIGHT).items_center().gap(4.0).px(5.0).radius(theme::RADIUS + 2.0)
        .fill(theme::raised()).border(1.0, theme::line_strong())
        .instant_changes().transition(motion::pop(y > top));
    for (key, label, f) in buttons {
        bar = bar.child(ui::button(key, &label, f));
    }
    Some(bar)
}

type Action = (&'static str, String, Box<dyn Fn(&mut State)>);

fn act(key: &'static str, label: impl Into<String>, f: impl Fn(&mut State) + 'static) -> Action {
    (key, label.into(), Box::new(f))
}

/// What the bar offers for the selection, or nothing for no selection.
fn buttons(s: &State) -> Option<Vec<Action>> {
    let delete = || act("bar-delete", "Delete", State::delete_selection);
    Some(match subject(&s.sel) {
        Subject::Pattern => return None,
        Subject::Point(_) | Subject::Points => {
            let smooth = s.sel.points.iter().all(|r| r.get(&s.pattern).kind == PointKind::Curve);
            vec![act("bar-kind", if smooth { "Corner" } else { "Smooth" }, State::toggle_kind), delete()]
        }
        Subject::Segment(pi, seg) => {
            let curved = s.pattern.pieces[pi].segment_is_curved(seg);
            let mut v = vec![
                if curved {
                    act("bar-shape", "Straighten", State::straighten)
                } else {
                    act("bar-shape", "Curve", move |s| s.edit(|p| bend_outward(&mut p.pieces[pi], seg)))
                },
                act("bar-split", "Add point", move |s| {
                    s.checkpoint();
                    let point = s.pattern.insert_point(pi, seg, 0.5);
                    s.sel.select_point(PointRef { piece: pi, line: None, point }, false);
                    s.edited();
                }),
            ];
            if s.can_unfold() {
                v.push(act("bar-unfold", "Unfold", |s| s.unfold(false)));
            }
            v
        }
        Subject::Piece(_) => vec![
            act("bar-rotate", "Rotate ↻", |s| s.rotate(-90.0)),
            act("bar-flip", "Flip", |s| s.flip(true)),
            act("bar-duplicate", "Duplicate", |s| s.duplicate(false)),
            delete(),
        ],
        Subject::Seam(_) | Subject::Seams => vec![
            act("bar-seam-flip", "Flip", |s| {
                let sel = s.sel.seams.clone();
                s.edit(|p| sel.iter().for_each(|&i| p.seams[i].b = p.seams[i].b.reversed()));
            }),
            delete(),
        ],
        Subject::Line(..) | Subject::Hole(..) => vec![delete()],
        Subject::Notch(pi, i) => {
            let missing = s.pattern.notch_partners(pi, i).len() > s.pattern.matched_notches(pi, i).len();
            let mut v = Vec::new();
            if missing {
                v.push(act("bar-match", "Match", move |s| s.edit(|p| drop(p.match_notch(pi, i)))));
            }
            v.push(delete());
            v
        }
        Subject::Grain(pi) => vec![
            act("bar-grain-straight", "Straight", move |s| s.edit(|p| p.pieces[pi].grain = Some(p.pieces[pi].grain_line().at_angle(0.0)))),
            act("bar-grain-bias", "Bias", move |s| s.edit(|p| p.pieces[pi].grain = Some(p.pieces[pi].grain_line().at_angle(45.0)))),
        ],
    })
}

/// The selection's extent in pattern space.
fn bounds(s: &State) -> Option<(Vec2, Vec2)> {
    let pieces = &s.pattern.pieces;
    let mut pts: Vec<Vec2> = Vec::new();
    match subject(&s.sel) {
        Subject::Pattern => return None,
        Subject::Point(_) | Subject::Points => pts.extend(s.sel.points.iter().map(|r| r.get(&s.pattern).pos)),
        Subject::Segment(..) => {
            for &(pi, seg) in &s.sel.segments {
                pts.extend((0..=8).map(|i| pieces[pi].eval_segment(seg, f64::from(i) / 8.0)));
            }
        }
        Subject::Piece(pi) => return pieces[pi].bounds(),
        Subject::Line(pi, li) => return pieces[pi].internals[li].bounds(),
        Subject::Hole(pi, h) => pts.push(pieces[pi].drill_holes[h]),
        Subject::Notch(pi, i) => {
            let (a, b) = pieces[pi].notch_cut(pieces[pi].notches[i].at);
            pts.extend([a, b]);
        }
        Subject::Grain(pi) => {
            let g = pieces[pi].grain_line();
            pts.extend([g.start, g.end]);
        }
        Subject::Seam(_) | Subject::Seams => {
            for &i in &s.sel.seams {
                for span in s.pattern.seams[i].spans() {
                    pts.extend(span.polyline(pieces));
                }
            }
        }
    }
    let first = *pts.first()?;
    Some(pts.iter().fold((first, first), |(lo, hi), p| (Vec2::new(lo.x.min(p.x), lo.y.min(p.y)), Vec2::new(hi.x.max(p.x), hi.y.max(p.y)))))
}
