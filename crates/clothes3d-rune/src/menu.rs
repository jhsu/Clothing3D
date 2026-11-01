//! The pattern pane's context menu: what to do with the edge under the
//! pointer, then whole-view actions. As the egui app's.

use clothes3d_core::curves::CurveEdit;
use clothes3d_core::model::Polycurve;
use rune::{El, PointerEvent, PointerPress, Tx, el};
use rune_kit::{MenuItem, context_menu};

use crate::commands::{self, Command};
use crate::edit::{PointRef, pick_outline};
use crate::{State, theme};

/// An open context menu: where it was asked for, and the edge under it.
#[derive(Clone, Copy, Debug)]
pub struct ContextMenu {
    pub at: PointerPress,
    /// `(piece, segment, t)` under the pointer.
    pub edge: Option<(usize, usize, f64)>,
}

/// A secondary press on pattern pane `pane` opens the menu there.
pub fn open(pane: usize) -> impl Fn(&mut State, PointerEvent, &mut Tx) {
    move |s, e, _| {
        let plan = s.plan(pane);
        let edge = pick_outline(&s.pattern, plan, [e.x, e.y]).map(|(pi, seg, t, _)| (pi, seg, t));
        // The menu mounts inside the scaled interface, so in its points.
        let (at, k) = (e.window(), s.ui_scale());
        s.menu = Some(ContextMenu { at: PointerPress { x: at.x / k, y: at.y / k }, edge });
    }
}

/// Seams that run along segment `seg` of piece `pi`.
fn seams_on(s: &State, pi: usize, seg: usize) -> Vec<usize> {
    let n = s.pattern.pieces[pi].segment_count();
    (0..s.pattern.seams.len())
        .filter(|&i| s.pattern.seams[i].spans().iter().any(|sp| sp.on_outline_of(pi) && sp.covers_segment(n, seg)))
        .collect()
}

/// The open menu, as overlay layers to mount over the window.
pub fn view(s: &State) -> Vec<El> {
    let Some(m) = s.menu else { return Vec::new() };
    let mut menu = context_menu("context-menu", el(), Some(m.at)).on_close(|s: &mut State| s.menu = None).min_width(220.0);
    if let Some((pi, seg, t)) = m.edge.filter(|&(pi, seg, _)| s.pattern.pieces.get(pi).is_some_and(|p| seg < p.segment_count())) {
        let curved = s.pattern.pieces[pi].segment_is_curved(seg);
        let seams = seams_on(s, pi, seg);
        menu = menu
            .group_label(format!("{} · s{seg}", s.pattern.pieces[pi].name))
            .item(MenuItem::new("Remove curvature").disabled(!curved).on_select(move |s: &mut State| {
                s.menu = None;
                s.edit(|p| p.pieces[pi].straighten_segment(seg));
                s.sel.select_segment(pi, seg, false);
            }))
            .item(MenuItem::new("Insert point here").on_select(move |s: &mut State| {
                s.menu = None;
                s.checkpoint();
                let point = s.pattern.insert_point(pi, seg, t);
                s.sel.select_point(PointRef { piece: pi, line: None, point }, false);
                s.edited();
            }))
            .item(MenuItem::new("Select edge").on_select(move |s: &mut State| {
                s.menu = None;
                s.sel.select_segment(pi, seg, false);
            }))
            .item(MenuItem::new(format!("Delete seams on this edge ({})", seams.len())).disabled(seams.is_empty()).on_select(move |s: &mut State| {
                s.menu = None;
                s.sel = Default::default();
                s.sel.seams = seams_on(s, pi, seg);
                s.delete_selection();
            }))
            .separator();
    }
    let run = |cmd: Command| move |s: &mut State, tx: &mut Tx| {
        s.menu = None;
        commands::run(s, cmd, tx);
    };
    menu = menu
        .item(MenuItem::new("Delete selection").shortcut("Del").disabled(!commands::enabled(s, Command::Delete)).on_select_tx(run(Command::Delete)))
        .item(MenuItem::new("Fit to pattern").shortcut("F").on_select_tx(run(Command::Fit)))
        .item(MenuItem::new("Command palette…").shortcut("Ctrl+K").on_select(|s: &mut State| {
            s.menu = None;
            commands::open_palette(s);
        }));
    let mut layer = Vec::new();
    // The trigger is an empty anchor; the menu opens at the press.
    let anchor = menu.build(theme::kit(), &mut layer);
    layer.push(anchor.absolute(0.0, 0.0).inert());
    layer
}
