//! Edits on the selection and the document as a whole: deleting, point
//! types, piece transforms, symmetry, seam allowance, and files (open, save,
//! DXF export) through Rune's native file dialogs.

use std::path::PathBuf;

use clothes3d_core::curves::CurveEdit;
use clothes3d_core::dxf;
use clothes3d_core::model::{Pattern, PointKind, Polycurve};
use rune::{FileDialogOptions, Tx};

use crate::State;
use crate::motion;
use crate::panes::Kind;
use crate::edit::{PointRef, Selection};

impl State {
    /// Show `text` in the status bar until the next message.
    pub fn message(&mut self, text: impl Into<String>) {
        self.status = Some(text.into());
    }

    /// After an edit made from a drag: drop the undo step if nothing
    /// changed, tidy the selection and tell the drape.
    pub fn edited(&mut self) {
        self.drop_unchanged_checkpoint();
        self.sel.validate(&self.pattern);
        self.send_pattern();
    }

    /// Checkpoint, apply `f`, then [`State::edited`].
    pub fn edit(&mut self, f: impl FnOnce(&mut Pattern)) {
        self.checkpoint();
        f(&mut self.pattern);
        self.edited();
    }

    /// Delete the selected seams, else points (internal line points first,
    /// which never shifts piece indices), else the hole, line or piece.
    pub fn delete_selection(&mut self) {
        if self.drawing.is_some() {
            return;
        }
        let sel = std::mem::take(&mut self.sel);
        self.checkpoint();
        if !sel.seams.is_empty() {
            let mut seams = sel.seams;
            seams.sort_unstable();
            seams.dedup();
            for i in seams.into_iter().rev() {
                self.pattern.seams.remove(i);
            }
        } else if !sel.points.is_empty() {
            let mut on_lines: Vec<PointRef> = sel.points.iter().filter(|r| r.line.is_some()).copied().collect();
            on_lines.sort_by_key(|r| std::cmp::Reverse((r.piece, r.line, r.point)));
            for r in on_lines {
                self.pattern.remove_line_point(r.piece, r.line.unwrap(), r.point);
            }
            let outline: Vec<(usize, usize)> = sel.points.iter().filter(|r| r.line.is_none()).map(|r| (r.piece, r.point)).collect();
            self.pattern.remove_points(&outline);
        } else if let Some((pi, h)) = sel.hole {
            self.pattern.pieces[pi].drill_holes.remove(h);
        } else if sel.grain.is_some() {
            self.abandon_checkpoint();
            self.sel = sel;
            self.message("A grain line can be turned, not deleted");
            return;
        } else if let Some((pi, i)) = sel.notch {
            // A notch and its matches are one alignment mark: they go together.
            let others = self.pattern.remove_notch_and_matches(pi, i);
            if !others.is_empty() {
                let names: Vec<String> = others.iter().map(|&p| self.pattern.pieces[p].name.clone()).collect();
                self.message(format!("Notch removed, with its match on {}", names.join(", ")));
            }
        } else if let Some((pi, li)) = sel.line {
            self.pattern.remove_internal_line(pi, li);
        } else if let Some(pi) = sel.piece {
            self.pattern.remove_piece(pi);
        } else {
            self.abandon_checkpoint();
            self.sel = sel;
            return;
        }
        self.hover = None;
        self.edited();
    }

    /// Switch the selected points between corner and smooth; all follow the first.
    pub fn toggle_kind(&mut self) {
        let Some(&first) = self.sel.points.first() else { return };
        let kind = match first.get(&self.pattern).kind {
            PointKind::Turn => PointKind::Curve,
            PointKind::Curve => PointKind::Turn,
        };
        self.set_point_kind(kind);
    }

    pub fn set_point_kind(&mut self, kind: PointKind) {
        let points = self.sel.points.clone();
        self.edit(|p| {
            for r in points {
                r.path_mut(p).set_point_kind(r.point, kind);
            }
        });
    }

    pub fn clear_handles(&mut self) {
        let points = self.sel.points.clone();
        self.edit(|p| {
            for r in points {
                r.path_mut(p).clear_handles(r.point);
            }
        });
    }

    /// Remove the curvature of the selected segments.
    pub fn straighten(&mut self) {
        if self.sel.segments.is_empty() {
            return self.message("Select the edges to straighten");
        }
        let segs = self.sel.segments.clone();
        self.edit(|p| {
            for (pi, seg) in segs {
                p.pieces[pi].straighten_segment(seg);
            }
        });
    }

    pub fn rotate(&mut self, degrees: f64) {
        let Some(pi) = self.sel.piece else { return };
        self.edit(|p| {
            let iso = p.pieces[pi].rotation(degrees);
            p.transform_piece(pi, &iso);
        });
    }

    pub fn flip(&mut self, horizontal: bool) {
        let Some(pi) = self.sel.piece else { return };
        self.edit(|p| {
            let iso = p.pieces[pi].flipping(horizontal);
            p.transform_piece(pi, &iso);
        });
    }

    /// Copy the selected piece; `mirrored` flips the copy and links the two.
    pub fn duplicate(&mut self, mirrored: bool) {
        let Some(pi) = self.sel.piece else { return };
        self.checkpoint();
        let copy = if mirrored { self.pattern.duplicate_mirrored(pi) } else { self.pattern.duplicate_piece(pi) };
        self.sel = Selection::piece(copy);
        if mirrored {
            self.message("Mirrored copy linked: edits to either piece are mirrored onto the other");
        }
        self.edited();
    }

    /// A linked copy of piece `pi` for a lining (or, `mirrored`, the other side).
    pub fn duplicate_linked(&mut self, pi: usize, mirrored: bool) {
        self.checkpoint();
        let copy = self.pattern.duplicate_linked(pi, mirrored, true);
        self.sel = Selection::piece(copy);
        self.message("Linked copy: shape, notches and marks follow the original; its fabric, allowance and 3D place are its own");
        self.edited();
    }

    /// Link piece `a` to `b`, a copy of the same shape.
    pub fn link_to(&mut self, a: usize, b: usize) {
        let mut next = self.pattern.clone();
        match next.link_pieces(a, b, true, 0.05) {
            Ok(()) => {
                self.checkpoint();
                self.pattern = next;
                let name = self.pattern.pieces[b].name.clone();
                self.message(format!("Linked to {name}: edits to either shape carry over"));
                self.edited();
            }
            Err(e) => self.message(e),
        }
    }

    /// Draft piece `pi` from its cut line: inset its outline by `width`.
    pub fn inset_to_sew_line(&mut self, pi: usize, width: f64) {
        use clothes3d_core::allowance::InsetCorners;
        let corners = [InsetCorners::Keep, InsetCorners::Auto, InsetCorners::Bevel][self.inset_corners.min(2)];
        let mut next = self.pattern.clone();
        match next.inset_to_sew_line(pi, width, corners) {
            Ok(r) => {
                self.checkpoint();
                self.pattern = next;
                let u = self.settings.lengths();
                let sharp = if r.sharp_corners > 0 { format!(" · {} sharp corners kept", r.sharp_corners) } else { String::new() };
                self.message(format!("Sew line drafted: the cut line stays within {} of the drawn outline{sharp}", u.format(r.max_deviation.max(0.01))));
                self.edited();
            }
            Err(e) => self.message(e),
        }
    }

    /// A mark guide from the marks along piece `pi`'s outline from `start` to `end`.
    pub fn new_guide(&mut self, pi: usize, start: clothes3d_core::sewing::OutlinePos, end: clothes3d_core::sewing::OutlinePos) {
        let name = format!("Guide {}", self.pattern.guides.len() + 1);
        let mut next = self.pattern.clone();
        match next.guide_from_edge(name.clone(), pi, start, end, 50.0) {
            Ok(g) => {
                self.checkpoint();
                self.pattern = next;
                let guide = &self.pattern.guides[g];
                let (h, l) = (guide.holes.len(), guide.lines.len());
                self.message(format!("{name}: {h} holes and {l} mark lines along this edge; place it on other edges from their inspector"));
                self.sel = Selection::piece(pi);
                self.edited();
            }
            Err(e) => self.message(e),
        }
    }

    /// Place guide `g` along piece `pi`'s outline from `start` to `end`.
    pub fn place_guide(&mut self, g: usize, pi: usize, start: clothes3d_core::sewing::OutlinePos, end: clothes3d_core::sewing::OutlinePos) {
        let mut next = self.pattern.clone();
        match next.place_guide(g, pi, start, end) {
            Ok(()) => {
                self.checkpoint();
                self.pattern = next;
                let name = self.pattern.guides[g].name.clone();
                self.message(format!("{name} placed: its marks follow the guide"));
                self.sel = Selection::piece(pi);
                self.edited();
            }
            Err(e) => self.message(e),
        }
    }

    pub fn unlink(&mut self) {
        let Some(pi) = self.sel.piece.filter(|&pi| self.pattern.is_linked(pi)) else { return };
        self.edit(|p| p.unlink(pi));
        self.message("Symmetry unlinked: the sides are now edited independently");
    }

    /// Piece and segments of the segment selection, if all on one piece.
    fn fold_selection(&self) -> Option<(usize, Vec<usize>)> {
        let &(pi, _) = self.sel.segments.first()?;
        self.sel.segments.iter().all(|&(p, _)| p == pi).then(|| (pi, self.sel.segments.iter().map(|&(_, s)| s).collect()))
    }

    pub fn can_unfold(&self) -> bool {
        self.fold_selection().is_some_and(|(pi, segs)| {
            let p = &self.pattern.pieces[pi];
            p.closed && segs.iter().all(|&s| !p.segment_is_curved(s))
        })
    }

    /// Unfold across the selected straight edges; `symmetric` keeps the halves linked.
    pub fn unfold(&mut self, symmetric: bool) {
        let Some((pi, segs)) = self.fold_selection() else {
            return self.message("Select the straight edges of one closed piece to unfold along (Shift+click for several)");
        };
        self.checkpoint();
        let result = if symmetric { self.pattern.unfold_symmetric(pi, &segs) } else { self.pattern.unfold(pi, &segs) };
        match result {
            Ok(()) => {
                self.sel = Selection::piece(pi);
                self.message(if symmetric { "Unfolded symmetric: edits to one half are mirrored onto the other" } else { "Piece unfolded" });
                self.edited();
            }
            Err(e) => {
                self.abandon_checkpoint();
                self.message(e);
            }
        }
    }

    /// Seam allowance `width` around piece `pi`, every segment following it.
    pub fn set_allowance(&mut self, pi: usize, width: f64) {
        self.edit(|p| {
            let piece = &mut p.pieces[pi];
            piece.seam_allowance = width;
            piece.clear_allowance_overrides();
        });
    }

    pub fn set_segment_length(&mut self, pi: usize, seg: usize, len: f64) {
        self.checkpoint();
        if len <= 0.0 || !self.pattern.pieces[pi].set_segment_length(seg, len, self.settings.length_moves_start) {
            self.abandon_checkpoint();
            return self.message("Can't set that length");
        }
        self.edited();
    }

    /// Resize segment `seg` so its side of seam `si` is as long as the other.
    pub fn match_seam(&mut self, si: usize, side: usize, seg: usize) {
        let moves_start = self.settings.length_moves_start;
        self.checkpoint();
        if !self.pattern.match_seam_length(si, side, seg, moves_start) {
            self.abandon_checkpoint();
            let other = if moves_start { "end" } else { "start" };
            return self.message(format!("No length of s{seg} matches; try moving its {other} point instead"));
        }
        self.edited();
    }

    /// Lengthen or shorten (`spread: false`), or spread or overlap, piece
    /// `pi` along line `li` by the reshape amount times `sign`.
    pub fn reshape(&mut self, pi: usize, li: usize, spread: bool, sign: f64) {
        let by = self.settings.reshape_amount * sign;
        self.checkpoint();
        let result = if spread { self.pattern.slash_spread(pi, li, self.spread_pivot, by) } else { self.pattern.lengthen(pi, li, by) };
        match result {
            Ok(()) => {
                let done = match (spread, sign > 0.0) {
                    (false, true) => "Lengthened",
                    (false, false) => "Shortened",
                    (true, true) => "Spread",
                    (true, false) => "Overlapped",
                };
                self.message(format!("{done} by {}", self.settings.lengths().format(by.abs())));
                self.edited();
            }
            Err(e) => {
                self.abandon_checkpoint();
                self.message(e);
            }
        }
    }

    /// Cut piece `pi` in two along line `li`.
    pub fn cut(&mut self, pi: usize, li: usize) {
        self.checkpoint();
        match self.pattern.cut_along_line(pi, li, self.settings.sew_cuts) {
            Ok(new) => {
                self.sel = Selection::piece(new);
                self.message(format!("Cut off {}", self.pattern.pieces[new].name));
                self.edited();
            }
            Err(e) => {
                self.abandon_checkpoint();
                self.message(e);
            }
        }
    }

    pub fn set_fabric(&mut self, fabric: clothes3d_drape::FabricPreset) {
        self.fabric = fabric;
        if let Some(sim) = &mut self.sim {
            sim.set_fabric(fabric);
        }
    }

    /// Keep the settings for next time; a failure only says so.
    pub fn save_settings(&mut self) {
        if !self.settings_persist {
            return;
        }
        if let Err(e) = self.settings.save() {
            self.message(format!("Settings not saved: {e}"));
        }
    }

    /// Sets how large the interface draws, within [`crate::MIN_SCALE`] and
    /// [`crate::MAX_SCALE`], and keeps it for next time.
    pub fn set_scale(&mut self, k: f64) {
        let k = (k.clamp(crate::MIN_SCALE, crate::MAX_SCALE) * 20.0).round() / 20.0;
        if k == self.settings.ui_scale {
            return;
        }
        self.settings.ui_scale = k;
        self.message(format!("Interface size {:.0}%", k * 100.0));
        self.save_settings();
    }

    /// Move the selected points, else the hole, else the piece, by `d`.
    pub fn nudge(&mut self, d: clothes3d_core::model::Vec2) {
        let sel = self.sel.clone();
        // A notch stays on its outline: arrows don't move it off.
        if sel.points.is_empty() && sel.hole.is_none() && sel.piece.is_none() || sel.notch.is_some() {
            return;
        }
        self.edit(|p| {
            if let Some(pi) = sel.grain {
                let piece = &mut p.pieces[pi];
                let g = piece.grain_line();
                piece.grain = Some(clothes3d_core::model::GrainLine { start: g.start + d, end: g.end + d });
            } else if !sel.points.is_empty() {
                for r in &sel.points {
                    let pos = &mut r.path_mut(p).points_mut()[r.point].pos;
                    *pos = *pos + d;
                }
            } else if let Some((pi, h)) = sel.hole {
                let at = &mut p.pieces[pi].drill_holes[h];
                *at = *at + d;
            } else if let Some(pi) = sel.piece {
                p.transform_piece(pi, &clothes3d_core::model::Isometry::translation(d));
            }
        });
    }

    /// Fit every pattern pane to the pattern.
    pub fn fit_all(&mut self) {
        let ids: Vec<usize> = self.layout.panes().map(|p| p.id).collect();
        for id in ids {
            self.layout.reset_plan(id);
        }
    }

    /// Ease pattern pane `id` from where it is to framing every piece.
    pub fn ease_fit(&mut self, id: usize) {
        let from = self.plan(id);
        self.layout.reset_plan(id);
        self.fitting.remove(&id);
        let to = self.plan(id);
        if to != from {
            // `plan` eases toward the fit as it is each frame, should the pattern change.
            self.fitting.insert(id, motion::Tween::new(from, to, self.now));
        }
    }

    /// [`State::ease_fit`] every pattern pane.
    pub fn ease_fit_all(&mut self) {
        let ids: Vec<usize> = self.layout.panes().filter(|p| matches!(p.kind, Kind::Pattern(_))).map(|p| p.id).collect();
        for id in ids {
            self.ease_fit(id);
        }
    }

    /// Turn drape pane `id`'s camera to look from `yaw`, level.
    pub fn turn_camera(&mut self, id: usize, yaw: f32) {
        let Some(cam) = self.layout.cam_mut(id) else { return };
        let from = *cam;
        let mut to = from;
        to.look_from(yaw);
        if to != from {
            self.turning.insert(id, (motion::Tween::new(from, to, self.now), from));
        }
    }

    /// One frame of the framing and camera tweens: true while any runs, and
    /// then asks for the next frame. A pane panned, zoomed or orbited by hand
    /// meanwhile keeps where the hand put it.
    pub fn step_tweens(&mut self, tx: &mut Tx) -> bool {
        if self.fitting.is_empty() && self.turning.is_empty() {
            return false;
        }
        let now = self.now;
        let layout = &mut self.layout;
        // A pane with a plan of its own was panned or zoomed: framing gave way.
        self.fitting.retain(|&id, t| !t.done(now) && matches!(layout.get(id).map(|p| p.kind), Some(Kind::Pattern(None))));
        self.turning.retain(|&id, (t, wrote)| {
            let Some(cam) = layout.cam_mut(id) else { return false };
            if *cam != *wrote {
                return false;
            }
            *cam = motion::lerp_camera(t.from, t.to, t.progress(now));
            *wrote = *cam;
            !t.done(now)
        });
        tx.wake_after(std::time::Duration::ZERO);
        // This frame shows the step; the next poll ends what finished.
        true
    }

    pub fn new_pattern(&mut self) {
        self.checkpoint();
        self.pattern = Pattern::default();
        self.synced = Pattern::default();
        self.saved = Pattern::default();
        self.file = None;
        self.sel.clear();
        self.fit_all();
        self.send_pattern();
    }

    pub fn load(&mut self, path: PathBuf) {
        match read_pattern(&path) {
            Ok(p) => {
                self.checkpoint();
                self.saved = p.clone();
                self.pattern = p;
                self.synced = self.pattern.clone();
                self.sel.clear();
                (self.drawing, self.dart) = (None, None);
                self.message(format!("Opened {}", path.display()));
                self.file = Some(path);
                self.fit_all();
                self.send_pattern();
            }
            Err(e) => self.message(format!("Open failed: {e}")),
        }
    }

    fn write(&mut self, path: PathBuf) {
        let result = serde_json::to_string_pretty(&self.pattern)
            .map_err(|e| e.to_string())
            .and_then(|s| std::fs::write(&path, s).map_err(|e| e.to_string()));
        match result {
            Ok(()) => {
                self.message(format!("Saved {}", path.display()));
                self.saved = self.pattern.clone();
                self.file = Some(path);
            }
            Err(e) => self.message(format!("Save failed: {e}")),
        }
    }

    /// The window title: the file's name, marked while it has unsaved changes.
    pub fn window_title(&self) -> String {
        let unsaved = if self.pattern != self.saved { " •" } else { "" };
        format!("{}{unsaved} — clothes3d", self.title())
    }

    /// The open file's name without its extension, else "Untitled".
    pub fn title(&self) -> String {
        self.file.as_ref().and_then(|f| f.file_stem()).map_or_else(|| "Untitled".into(), |s| s.to_string_lossy().into_owned())
    }

    fn export(&mut self, path: PathBuf) {
        let export = dxf::export_aama(&self.pattern, &self.title());
        let n = self.pattern.pieces.len() - export.skipped.len();
        let text = match std::fs::write(&path, export.text) {
            Ok(()) if export.skipped.is_empty() => format!("Exported {n} piece(s) to {}", path.display()),
            Ok(()) => format!("Exported {n} piece(s) to {}; skipped open piece(s): {}", path.display(), export.skipped.join(", ")),
            Err(e) => format!("Export failed: {e}"),
        };
        self.message(text);
    }
}

impl State {
    fn export_gltf_to(&mut self, path: PathBuf) {
        let base_dir = self.file.as_deref().and_then(std::path::Path::parent);
        let text = clothes3d_drape::gltf::export_to(&path, &self.pattern, &self.frame, self.fabric.def(), base_dir)
            .unwrap_or_else(|e| e);
        self.message(text);
    }
}

/// What comes back next launch: the pattern, its file and the drape setup.
#[derive(serde::Serialize, serde::Deserialize)]
struct Session {
    pattern: Pattern,
    file: Option<PathBuf>,
    fabric: clothes3d_drape::FabricPreset,
    sim: clothes3d_drape::SimSettings,
}

/// `$XDG_DATA_HOME/clothes3d/rune-session.json` (named from when a second,
/// egui front end kept its own session beside it).
fn session_path() -> Option<PathBuf> {
    let data = std::env::var_os("XDG_DATA_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))?;
    Some(data.join("clothes3d").join("rune-session.json"))
}

impl State {
    /// Keep the session for next launch; quietly, as it happens after every edit.
    pub fn save_session(&self) {
        if !self.settings_persist {
            return;
        }
        let Some(path) = session_path() else { return };
        let session = Session { pattern: self.pattern.clone(), file: self.file.clone(), fabric: self.fabric, sim: self.sim_settings };
        if let (Some(dir), Ok(text)) = (path.parent(), serde_json::to_string(&session)) {
            let _ = std::fs::create_dir_all(dir).and_then(|()| std::fs::write(&path, text));
        }
    }

    /// Whether there was a session to bring back.
    pub fn restore_session(&mut self) -> bool {
        let Some(text) = session_path().and_then(|p| std::fs::read_to_string(p).ok()) else { return false };
        let Ok(mut session) = serde_json::from_str::<Session>(&text) else { return false };
        session.pattern.assign_piece_ids();
        (self.pattern, self.file, self.fabric, self.sim_settings) = (session.pattern, session.file, session.fabric, session.sim);
        true
    }
}

/// A pattern file, with piece ids assigned.
pub fn read_pattern(path: &std::path::Path) -> Result<Pattern, String> {
    let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    let mut p: Pattern = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    p.assign_piece_ids();
    Ok(p)
}

fn answer(f: fn(&mut State, PathBuf)) -> impl FnOnce(&mut State, rune::FileDialogResult, &mut Tx) {
    move |s, result, _| match result {
        Ok(Some(path)) => f(s, path),
        Ok(None) => {}
        Err(e) => s.message(format!("No file dialog: {e}")),
    }
}

pub fn open(tx: &mut Tx) {
    let options = FileDialogOptions { title: "Open pattern".into(), ..Default::default() }.filter("Pattern", &["json"]);
    tx.open_file(options, answer(State::load));
}

pub fn save(s: &mut State, tx: &mut Tx, save_as: bool) {
    match (&s.file, save_as) {
        (Some(path), false) => s.write(path.clone()),
        _ => {
            let options = FileDialogOptions { title: "Save pattern".into(), file_name: Some(format!("{}.json", s.title())), ..Default::default() }
                .filter("Pattern", &["json"]);
            tx.save_file(options, answer(State::write));
        }
    }
}

/// The drape as it stands, for Blender: a `.glb` with a material per fabric.
pub fn export_gltf(s: &State, tx: &mut Tx) {
    let options = FileDialogOptions { title: "Export for Blender (glTF)".into(), file_name: Some(format!("{}.glb", s.title())), ..Default::default() }
        .filter("glTF binary", &["glb"]);
    tx.save_file(options, answer(State::export_gltf_to));
}

pub fn export_dxf(s: &State, tx: &mut Tx) {
    let options = FileDialogOptions { title: "Export DXF (AAMA/ASTM)".into(), file_name: Some(format!("{}.dxf", s.title())), ..Default::default() }
        .filter("DXF", &["dxf"]);
    tx.save_file(options, answer(State::export));
}
