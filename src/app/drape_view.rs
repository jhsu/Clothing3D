//! Drape viewports: orbiting and picking in 3D views, drawing the draped
//! garment, the overlay controls, and the drape section of the inspector.

use super::*;
use crate::drape::render::Scene;
use crate::drape::{CameraInRect, DrapeFrame, DrapeRenderer, DrapeSim, FabricPreset, OrbitCamera, SeamGap, SimSettings, body, vertex};
use crate::model::Arrangement;
use clothes3d_sim::glam::Vec3;

/// Cloth color when the strain map is off: unbleached cotton.
const CLOTH: Color32 = Color32::from_rgb(0xFA, 0xF8, 0xF2);
/// Strain map stops: no stretch, half scale, full scale.
const STRAIN_STOPS: [(f32, Color32); 3] = [
    (0.0, Color32::from_rgb(0xF6, 0xEF, 0xDF)),
    (0.06, Color32::from_rgb(0xE6, 0xB0, 0x4E)),
    (0.12, Color32::from_rgb(0xD6, 0x45, 0x3A)),
];
/// Width of seam lines on the garment (m), and how far they float above
/// it towards the viewer so the cloth doesn't hide them.
const SEAM_WIDTH: f32 = 0.003;
const SEAM_LIFT: f32 = 0.0015;
/// Width of the lines across a seam still open (m), and how many are drawn
/// along each seam at most.
const GAP_WIDTH: f32 = 0.002;
/// Width of internal lines and drill hole marks on the cloth (m).
const LINE_WIDTH: f32 = 0.0015;
/// Drill hole marks' arm length (m).
const HOLE_SIZE: f32 = 0.004;
const GAP_LINES: usize = 12;
/// Camera directions offered as buttons: name and yaw.
const VIEWS: [(&str, f32); 3] = [("Front", 0.0), ("Side", std::f32::consts::FRAC_PI_2), ("Back", std::f32::consts::PI)];

fn strain_color(strain: f32) -> Color32 {
    let s = strain.max(0.0);
    for w in STRAIN_STOPS.windows(2) {
        let ((a, ca), (b, cb)) = (w[0], w[1]);
        if s <= b {
            return ca.lerp_to_gamma(cb, (s - a) / (b - a));
        }
    }
    STRAIN_STOPS[STRAIN_STOPS.len() - 1].1
}

/// A drag in a drape viewport.
#[derive(Clone)]
pub(super) enum DrapeDrag {
    Orbit,
    /// Sliding `piece` around its arrangement surface: where it was
    /// grabbed, measured as an arrangement offset (mm), and the piece's
    /// offset then.
    Slide { piece: usize, grab: Vec2, start: Vec2 },
    /// Tugging the cloth grabbed at `anchor` across the plane through it
    /// facing the camera: each grabbed vertex, its offset from the grab
    /// point and how firmly it's held.
    Pull { grab: Vec<(u32, Vec3, f32)>, anchor: Vec3, normal: Vec3 },
}

/// Where a ray met the garment.
struct Hit {
    piece: usize,
    /// The hit triangle's vertex nearest the hit point.
    vertex: u32,
    point: Vec3,
}

/// Radius of the patch of cloth a drag grabs (m); it's held firmly in the
/// middle, fading to [`GRAB_EDGE`] at the rim, so it tugs like fabric
/// pinched between fingers rather than pulling one point.
const GRAB_RADIUS: f32 = 0.03;
const GRAB_EDGE: f32 = 0.25;

/// The cloth within [`GRAB_RADIUS`] of `point` on piece `piece` (always
/// including `vertex`): vertices, offsets from `point` and weights.
fn grab_patch(frame: &DrapeFrame, piece: usize, vertex: u32, point: Vec3) -> Vec<(u32, Vec3, f32)> {
    let mut grab: Vec<(u32, Vec3, f32)> = frame
        .positions
        .iter()
        .enumerate()
        .filter(|&(i, p)| frame.vertex_piece[i] as usize == piece && (*p - point).length() < GRAB_RADIUS)
        .map(|(i, &p)| {
            let t = (p - point).length() / GRAB_RADIUS;
            (i as u32, p - point, 1.0 - (1.0 - GRAB_EDGE) * t)
        })
        .collect();
    if !grab.iter().any(|g| g.0 == vertex) {
        grab.push((vertex, frame.positions[vertex as usize] - point, 1.0));
    }
    grab
}

/// Degrees a piece turns per scroll step while sliding it.
const TURN_PER_SCROLL: f32 = 0.1;
/// How near (points) a click must be to an arrangement point's dot.
const DOT_REACH: f32 = 14.0;

/// First triangle hit by the ray from `origin` along `dir`.
fn pick(frame: &DrapeFrame, origin: Vec3, dir: Vec3) -> Option<Hit> {
    let mut best: Option<(f32, usize)> = None;
    for (ti, t) in frame.triangles.iter().enumerate() {
        let [a, b, c] = t.map(|i| frame.positions[i as usize]);
        // Möller–Trumbore.
        let (e1, e2) = (b - a, c - a);
        let p = dir.cross(e2);
        let det = e1.dot(p);
        if det.abs() < 1e-12 {
            continue;
        }
        let s = origin - a;
        let u = s.dot(p) / det;
        let q = s.cross(e1);
        let v = dir.dot(q) / det;
        let dist = e2.dot(q) / det;
        if u >= 0.0 && v >= 0.0 && u + v <= 1.0 && dist > 0.0 && best.is_none_or(|(d, _)| dist < d) {
            best = Some((dist, ti));
        }
    }
    best.map(|(dist, ti)| {
        let point = origin + dir * dist;
        let t = frame.triangles[ti];
        let near = |v: u32| (frame.positions[v as usize] - point).length_squared();
        let vertex = t.into_iter().min_by(|&a, &b| near(a).total_cmp(&near(b))).unwrap_or(t[0]);
        Hit { piece: frame.vertex_piece[t[0] as usize] as usize, vertex, point }
    })
}

impl App {
    /// Run the simulation while some viewport shows the drape, draping the
    /// current pattern; stop it otherwise.
    pub(super) fn sync_drape(&mut self, ctx: &egui::Context) {
        if self.viewports.iter().any(Viewport::is_drape) {
            let (fabric, settings) = (self.fabric, self.sim_settings);
            let sim = self.drape.get_or_insert_with(|| DrapeSim::new({ let ctx = ctx.clone(); move || ctx.request_repaint() }, fabric, settings));
            sim.set_settings(settings);
            sim.update_pattern(&self.pattern);
        } else {
            self.drape = None;
        }
    }

    /// Show the drape in a viewport of its own beside the others, or close it.
    pub(super) fn toggle_drape_view(&mut self) {
        if let Some(vi) = self.viewports.iter().position(Viewport::is_drape) {
            if self.viewports.len() > 1 {
                self.active_viewport = vi;
                self.close_view();
            } else {
                self.viewports[0] = Viewport { fit_requested: true, ..Viewport::default() };
            }
        } else {
            let share = self.viewports.iter().map(|v| v.share).sum::<f32>() / self.viewports.len() as f32;
            self.viewports.push(Viewport { share, ..Viewport::drape() });
            self.active_viewport = self.viewports.len() - 1;
        }
    }

    pub(super) fn toggle_simulation(&mut self) {
        if let Some(sim) = &mut self.drape {
            let paused = !sim.paused();
            sim.set_paused(paused);
        }
    }

    /// Put the pieces back where they start out, seams open, and hold them
    /// there until simulated again.
    pub(super) fn reset_drape(&mut self) {
        if let Some(sim) = &mut self.drape {
            sim.reset();
        }
    }

    pub(super) fn set_fabric(&mut self, fabric: FabricPreset) {
        self.fabric = fabric;
        if let Some(sim) = &mut self.drape {
            sim.set_fabric(fabric);
        }
    }

    /// Input in drape viewport `vi`: orbit, pan and zoom; click to select
    /// a piece (or, arranging, to place it on a point); drag the cloth to
    /// tug it; Alt-drag a piece to slide its arrangement around the body.
    pub(super) fn drape_input(&mut self, vi: usize, response: &egui::Response) {
        let rect = response.rect;
        if response.hovered() {
            self.active_viewport = vi;
        }
        let (shift, alt, scroll, pinch, press) =
            response.ctx.input(|i| (i.modifiers.shift, i.modifiers.alt, i.smooth_scroll_delta.y, i.zoom_delta(), i.pointer.press_origin()));
        let Some(cam) = self.viewports[vi].orbit_mut().map(|c| *c) else { return };
        let frame = self.drape.as_ref().map(DrapeSim::frame).unwrap_or_default();

        if response.drag_started_by(PointerButton::Primary) && !shift {
            let hit = press.and_then(|p| {
                let (origin, dir) = cam.ray_in(rect, p);
                pick(&frame, origin, dir).map(|h| (h, origin, dir))
            });
            self.drape_drag = Some(match hit {
                Some((h, origin, dir)) if alt => self.start_slide(&h, origin, dir).unwrap_or(DrapeDrag::Orbit),
                Some((h, origin, _)) => {
                    if h.piece < self.pattern.pieces.len() {
                        self.clear_selection();
                        self.selected_piece = Some(h.piece);
                    }
                    let grab = grab_patch(&frame, h.piece, h.vertex, h.point);
                    DrapeDrag::Pull { grab, anchor: h.point, normal: (origin - h.point).normalize() }
                }
                None => DrapeDrag::Orbit,
            });
        }
        let pointer = response.interact_pointer_pos().or(response.hover_pos());
        match &self.drape_drag {
            &Some(DrapeDrag::Slide { piece: pi, grab, start }) if response.dragged_by(PointerButton::Primary) => {
                if let Some(pos) = pointer {
                    let (origin, dir) = cam.ray_in(rect, pos);
                    self.slide(pi, grab, start, origin, dir, scroll);
                }
            }
            Some(DrapeDrag::Pull { grab, anchor, normal }) if response.dragged_by(PointerButton::Primary) => {
                if let (Some(pos), Some(sim)) = (pointer, &mut self.drape) {
                    let (origin, dir) = cam.ray_in(rect, pos);
                    let along = dir.dot(*normal);
                    if along.abs() > 1e-6 {
                        let target = origin + dir * ((*anchor - origin).dot(*normal) / along);
                        sim.pull(grab.iter().map(|&(v, offset, w)| (v, target + offset, w)).collect());
                    }
                }
            }
            _ => {}
        }
        if response.drag_stopped() {
            if matches!(self.drape_drag, Some(DrapeDrag::Pull { .. }))
                && let Some(sim) = &mut self.drape
            {
                sim.pull(Vec::new());
            }
            self.drape_drag = None;
        }

        let sliding = matches!(self.drape_drag, Some(DrapeDrag::Slide { .. } | DrapeDrag::Pull { .. }));
        let Some(cam) = self.viewports[vi].orbit_mut() else { return };
        if response.hovered() && !sliding {
            let factor = pinch * (scroll * 0.002).exp();
            if factor != 1.0 {
                cam.zoom(factor);
            }
        }
        let d = response.drag_delta();
        let panning = response.dragged_by(PointerButton::Middle)
            || response.dragged_by(PointerButton::Secondary)
            || (shift && response.dragged_by(PointerButton::Primary) && !sliding);
        if panning {
            cam.pan(d.x, d.y, rect.height());
        } else if response.dragged_by(PointerButton::Primary) && matches!(self.drape_drag, Some(DrapeDrag::Orbit) | None) {
            cam.orbit(d.x, d.y);
        }
        let cam = *cam;
        if response.clicked()
            && let Some(pos) = response.interact_pointer_pos()
        {
            if self.arranging
                && let Some(pi) = self.selected_piece
                && let Some(point) = self.arrangement_point_at(rect, cam, pos)
            {
                self.arrange_on(pi, point);
                return;
            }
            let (origin, dir) = cam.ray_in(rect, pos);
            match pick(&frame, origin, dir) {
                Some(h) if h.piece < self.pattern.pieces.len() => {
                    self.clear_selection();
                    self.selected_piece = Some(h.piece);
                }
                _ => self.clear_selection(),
            }
        }
    }

    /// Start sliding the piece under `hit`: select it and, if it isn't
    /// arranged yet, arrange it on the nearest point.
    fn start_slide(&mut self, hit: &Hit, origin: Vec3, dir: Vec3) -> Option<DrapeDrag> {
        let pi = hit.piece;
        if !self.pattern.pieces.get(pi)?.closed {
            return None;
        }
        self.checkpoint();
        self.clear_selection();
        self.selected_piece = Some(pi);
        let piece = &mut self.pattern.pieces[pi];
        if piece.arrangement.is_none() {
            let at = hit.point.as_dvec3();
            let nearest = body::arrangement_points().into_iter().min_by(|a, b| {
                (a.position().0 - at).length().total_cmp(&(b.position().0 - at).length())
            })?;
            piece.arrangement = Some(Arrangement::at(nearest.id));
        }
        let a = piece.arrangement.as_ref()?;
        let point = body::arrangement_point(&a.point)?;
        let on = point.ray_hit(a.clearance, origin.as_dvec3(), dir.as_dvec3()).unwrap_or(hit.point.as_dvec3());
        Some(DrapeDrag::Slide { piece: pi, grab: point.surface_offset(a.clearance, on), start: a.offset })
    }

    /// Move a sliding piece so its grab point follows the ray, and turn it
    /// by the scroll.
    fn slide(&mut self, pi: usize, grab: Vec2, start: Vec2, origin: Vec3, dir: Vec3, scroll: f32) {
        let Some(a) = self.pattern.pieces.get_mut(pi).and_then(|p| p.arrangement.as_mut()) else { return };
        let Some(point) = body::arrangement_point(&a.point) else { return };
        if let Some(on) = point.ray_hit(a.clearance, origin.as_dvec3(), dir.as_dvec3()) {
            let offset = start + (point.surface_offset(a.clearance, on) - grab);
            a.offset = Vec2::new(offset.x.round(), offset.y.round());
        }
        if scroll != 0.0 {
            a.rotation = (a.rotation + (scroll * TURN_PER_SCROLL) as f64).rem_euclid(360.0);
            if a.rotation > 180.0 {
                a.rotation -= 360.0;
            }
        }
    }

    /// Arrangement point whose dot is under `pos`, while arranging.
    fn arrangement_point_at(&self, rect: Rect, cam: OrbitCamera, pos: Pos2) -> Option<&'static str> {
        body::arrangement_points()
            .into_iter()
            .filter_map(|p| Some((p.id, cam.project_in(rect, p.position().0.as_vec3())?.distance(pos))))
            .filter(|&(_, d)| d < DOT_REACH)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(id, _)| id)
    }

    /// Start piece `pi` on arrangement point `id`, keeping how it's turned
    /// and flipped.
    pub(super) fn arrange_on(&mut self, pi: usize, id: &str) {
        let current = self.pattern.pieces[pi].arrangement.clone();
        let next = Some(Arrangement { point: id.into(), offset: Vec2::default(), ..current.clone().unwrap_or_default() });
        if next != current {
            self.checkpoint();
            self.pattern.pieces[pi].arrangement = next;
        }
    }

    /// Render drape viewport `vi` into `rect`, then its overlay controls.
    pub(super) fn paint_drape(&mut self, ui: &mut egui::Ui, painter: &egui::Painter, vi: usize, rect: Rect) {
        let Some(cam) = self.viewports[vi].orbit_mut().copied() else { return };
        let frame = self.drape.as_ref().map(DrapeSim::frame).unwrap_or_default();
        let Some(rs) = self.render_state.clone() else {
            painter.text(rect.center(), Align2::CENTER_CENTER, "The 3D view needs the wgpu renderer", FontId::proportional(14.0), theme::MUTED);
            return;
        };
        let scene = self.drape_scene(&frame, &cam);
        let show_form = self.pattern.form == crate::model::DrapeForm::DressForm;
        let renderer = self.drape_renderer.get_or_insert_with(|| DrapeRenderer::new(&rs));
        renderer.set_show_form(show_form);
        let ppp = ui.ctx().pixels_per_point();
        let size = [(rect.width() * ppp).round() as u32, (rect.height() * ppp).round() as u32];
        let texture = renderer.render(&rs, vi, size, &cam, &scene);
        let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
        painter.image(texture, rect, uv, Color32::WHITE);
        self.drape_overlay(ui, vi, rect, &frame, cam);
    }

    /// Free render targets of viewports that no longer show the drape.
    pub(super) fn retain_drape_targets(&mut self) {
        if let (Some(renderer), Some(rs)) = (&mut self.drape_renderer, &self.render_state) {
            let viewports = &self.viewports;
            renderer.retain(rs, |k| viewports.get(k).is_some_and(Viewport::is_drape));
        }
    }

    /// The garment's triangles, colored by strain or plain, with the
    /// selected piece tinted, and its seams, internal lines and drill holes
    /// as ribbons facing the camera.
    fn drape_scene(&self, frame: &DrapeFrame, cam: &OrbitCamera) -> Scene {
        let n = frame.positions.len();
        let mut normals = vec![Vec3::ZERO; n];
        for t in &frame.triangles {
            let [a, b, c] = t.map(|i| frame.positions[i as usize]);
            let normal = (b - a).cross(c - a);
            for &i in t {
                normals[i as usize] += normal;
            }
        }
        let mut scene = Scene::default();
        scene.vertices.reserve(n);
        for (((&p, normal), &strain), &piece) in frame.positions.iter().zip(&normals).zip(&frame.strain).zip(&frame.vertex_piece) {
            let mut color = if self.show_strain { strain_color(strain) } else { CLOTH };
            if self.selected_piece == Some(piece as usize) {
                color = color.lerp_to_gamma(theme::ACCENT, 0.35);
            }
            scene.vertices.push(vertex(p, normal.normalize_or(Vec3::Y), color));
        }
        scene.indices.extend(frame.triangles.iter().flatten());

        let eye = cam.eye();
        let at = |v: u32| frame.positions[v as usize];
        if self.show_internal_lines {
            for line in &frame.lines {
                let selected = self.selected_line == Some((line.piece, line.line));
                let color = if selected { theme::ACCENT } else { theme::INK };
                let pts: Vec<Vec3> = line.vertices.iter().map(|&v| at(v)).collect();
                // Dashes as in the 2D view, in metres along the cloth.
                let (dash, gap, color) = match line.kind {
                    LineKind::Mark => (0.008, 0.004, if selected { color } else { color.gamma_multiply(0.55) }),
                    LineKind::Stitch => (0.004, 0.003, color),
                    LineKind::Fold { .. } | LineKind::LengthenShorten | LineKind::Cutout => (f32::INFINITY, 0.0, color),
                };
                for (p, q) in dashes(&pts, dash, gap) {
                    ribbon(&mut scene, eye, p, q, LINE_WIDTH, color);
                }
            }
            let up = Vec3::Y;
            for &(piece, h, v) in &frame.drill_holes {
                let color = if self.selected_hole == Some((piece, h)) { theme::ACCENT } else { theme::INK };
                let p = at(v);
                let right = up.cross(eye - p).normalize_or_zero() * HOLE_SIZE;
                let over = (eye - p).cross(right).normalize_or_zero() * HOLE_SIZE;
                ribbon(&mut scene, eye, p - right, p + right, LINE_WIDTH, color);
                ribbon(&mut scene, eye, p - over, p + over, LINE_WIDTH, color);
            }
        }
        if self.show_seam_lines {
            for &(seam, a, b) in &frame.seam_edges {
                ribbon(&mut scene, eye, at(a), at(b), SEAM_WIDTH, theme::seam(seam));
            }
            // Open seams: lines across to where each side will be sewn,
            // heavy and dark where the seam would close badly (no seam is
            // colored ink, while amber and red are seam colors too).
            for gap in &frame.seam_gaps {
                let (color, width) = if self.selected_seams.contains(&gap.seam) {
                    (theme::ACCENT, GAP_WIDTH)
                } else if gap.trouble() {
                    (theme::INK, GAP_WIDTH * 2.0)
                } else {
                    (theme::seam(gap.seam), GAP_WIDTH)
                };
                let n = gap.pairs.len();
                let lines = n.min(GAP_LINES);
                for k in 0..lines {
                    let i = if lines > 1 { k * (n - 1) / (lines - 1) } else { 0 };
                    let (a, b) = gap.pairs[i];
                    ribbon(&mut scene, eye, at(a), at(b), width, color);
                }
            }
        }
        scene
    }

    /// Status and controls over drape viewport `vi`: what's happening top
    /// left; view directions and pause top right; strain scale and particle
    /// count along the bottom.
    fn drape_overlay(&mut self, ui: &mut egui::Ui, vi: usize, rect: Rect, frame: &DrapeFrame, cam: OrbitCamera) {
        let inner = rect.shrink(12.0);
        let paused = self.drape.as_ref().is_some_and(DrapeSim::paused);
        let header = Rect::from_min_size(inner.min, egui::vec2(inner.width(), 26.0));
        let builder = egui::UiBuilder::new().id_salt(("drape overlay", vi)).max_rect(header);
        let mut top = ui.new_child(builder.layout(egui::Layout::left_to_right(egui::Align::Center)));
        top.label(egui::RichText::new("DRAPE").size(11.0).strong().extra_letter_spacing(1.1).color(theme::MUTED));
        top.label(egui::RichText::new(self.drape_status(frame, paused)).color(theme::INK));
        top.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let label = if paused { "Simulate" } else { "Pause" };
            if widgets::primary_button(ui, label).on_hover_text("Pause or resume the simulation (Space)").clicked() {
                self.toggle_simulation();
            }
            ui.add_space(4.0);
            if ui.button("Reset").on_hover_text("Put the pieces back where they start out, seams open, ready to simulate").clicked() {
                self.reset_drape();
            }
            ui.add_space(4.0);
            let tip = "Off leaves pieces floating where they're sewn instead of falling";
            if widgets::toggle_chip(ui, "Gravity", self.sim_settings.gravity).on_hover_text(tip).clicked() {
                self.sim_settings.gravity = !self.sim_settings.gravity;
            }
            ui.add_space(4.0);
            let tip = "Show the form's arrangement points; click one to start the selected piece there";
            if widgets::toggle_chip(ui, "Arrange", self.arranging).on_hover_text(tip).clicked() {
                self.arranging = !self.arranging;
            }
            ui.add_space(4.0);
            let names: Vec<&str> = VIEWS.iter().map(|v| v.0).collect();
            let level = (cam.pitch - OrbitCamera::default().pitch).abs() < 1e-3;
            let chosen = VIEWS.iter().position(|v| level && (v.1 - cam.yaw).rem_euclid(std::f32::consts::TAU) < 1e-3);
            if let Some(i) = widgets::segmented(ui, &names, chosen)
                && let Some(cam) = self.viewports[vi].orbit_mut()
            {
                cam.look_from(VIEWS[i].1);
            }
        });

        if frame.positions.is_empty() {
            return;
        }
        self.paint_arrangement_points(ui, rect, cam);
        // The strain scale and seam trouble under the header, clear of the
        // tool dock below.
        let below = Rect::from_min_max(header.left_bottom() + egui::vec2(0.0, 10.0), inner.max);
        let builder = egui::UiBuilder::new().id_salt(("drape legend", vi)).max_rect(below);
        let mut legend = ui.new_child(builder.layout(egui::Layout::top_down(egui::Align::Min)));
        if self.show_strain {
            strain_legend(&mut legend);
            legend.add_space(8.0);
        }
        if self.show_seam_lines {
            self.seam_trouble(&mut legend, frame);
        }
        let text = format!("{} particles · {:.0} ms/step", frame.positions.len(), frame.step_ms);
        ui.painter().text(
            inner.right_bottom(),
            Align2::RIGHT_BOTTOM,
            text,
            FontId::monospace(11.0),
            theme::MUTED,
        );
    }

    /// Mark the selected piece's arrangement point, or while arranging
    /// every point: a dot with a tick pointing out from the body, faint
    /// when it's on the far side.
    fn paint_arrangement_points(&self, ui: &egui::Ui, rect: Rect, cam: OrbitCamera) {
        if self.pattern.form == crate::model::DrapeForm::None {
            return;
        }
        let painter = ui.painter();
        let selected = self
            .selected_piece
            .and_then(|pi| self.pattern.pieces.get(pi)?.arrangement.as_ref())
            .map(|a| a.point.as_str());
        let hovered = ui.ctx().pointer_hover_pos().filter(|p| rect.contains(*p)).and_then(|p| self.arrangement_point_at(rect, cam, p));
        for point in body::arrangement_points() {
            let chosen = selected == Some(point.id);
            if !chosen && !self.arranging {
                continue;
            }
            let (at, out) = point.position();
            let (at, out) = (at.as_vec3(), out.as_vec3());
            let (Some(dot), Some(tip)) = (cam.project_in(rect, at), cam.project_in(rect, at + out * 0.06)) else { continue };
            let facing = out.dot(cam.eye() - at) > 0.0;
            let lit = chosen || (self.arranging && hovered == Some(point.id));
            let base = if lit { theme::ACCENT } else { theme::INK };
            let color = if facing { base } else { base.gamma_multiply(0.35) };
            painter.line_segment([dot, tip], Stroke::new(1.5, color));
            let fill = if chosen { theme::ACCENT } else { theme::PAPER };
            painter.circle(dot, if lit { 5.5 } else { 4.5 }, fill, Stroke::new(2.0, color));
            painter.text(tip + egui::vec2(6.0, 0.0), Align2::LEFT_CENTER, point.name, FontId::proportional(11.5), color);
        }
        if self.arranging {
            let text = match self.selected_piece.and_then(|pi| self.pattern.pieces.get(pi)) {
                Some(p) => format!("Click a point to start {} there", p.name),
                None => "Select a piece, then click a point to start it there".into(),
            };
            let at = rect.center_bottom() - egui::vec2(0.0, 64.0);
            painter.text(at, Align2::CENTER_CENTER, text, FontId::proportional(13.0), theme::INK);
        }
    }

    /// Open seams that would close badly, each a link to its seam card
    /// (where Flip turns a twisted one round).
    fn seam_trouble(&mut self, ui: &mut egui::Ui, frame: &DrapeFrame) {
        let trouble: Vec<&SeamGap> = frame.seam_gaps.iter().filter(|g| g.trouble()).collect();
        if trouble.is_empty() {
            return;
        }
        egui::Frame::new()
            .fill(theme::PAPER)
            .stroke(Stroke::new(1.0, theme::LINE))
            .corner_radius(8.0)
            .inner_margin(10.0)
            .show(ui, |ui| {
                ui.label(egui::RichText::new("SEAMS TO CHECK").size(11.0).strong().extra_letter_spacing(1.1).color(theme::MUTED));
                for gap in trouble {
                    let problem = match (gap.twisted, gap.through_body) {
                        (true, true) => "twisted, and closes through the form",
                        (true, false) => "twisted: its sides run opposite ways",
                        _ => "closes through the form",
                    };
                    let text = egui::RichText::new(format!("Seam {} · {problem}", gap.seam + 1)).color(theme::WARN);
                    let tip = if gap.twisted {
                        "Select the seam; Flip on its card reverses one side"
                    } else {
                        "Select the seam; move a piece around the form so its sides meet outside it"
                    };
                    if ui.add(egui::Label::new(text).sense(Sense::click())).on_hover_text(tip).clicked() {
                        self.clear_selection();
                        self.selected_seams = vec![gap.seam];
                    }
                }
            });
    }

    fn drape_status(&self, frame: &DrapeFrame, paused: bool) -> String {
        if frame.positions.is_empty() {
            return if frame.unmeshed > 0 {
                "Pieces must be closed, without crossing edges, to drape".into()
            } else {
                "Draw a closed piece to drape it".into()
            };
        }
        let fabric = self.fabric.name();
        let t = frame.sim_time;
        let mut s = if paused && t == 0.0 {
            format!("{fabric} · ready")
        } else if paused {
            format!("{fabric} · paused at {t:.1} s")
        } else if frame.aligning {
            format!("{fabric} · bringing pieces together {t:.1} s")
        } else if frame.sewing {
            format!("{fabric} · sewing seams {t:.1} s")
        } else if let Some(at) = frame.settled_after {
            format!("{fabric} · settled in {at:.1} s")
        } else if t >= 60.0 {
            format!("{fabric} · stopped after {t:.0} s")
        } else {
            format!("{fabric} · simulating {t:.1} s")
        };
        if frame.unmeshed > 0 {
            s += &format!(" · {} pieces not draped", frame.unmeshed);
        }
        s
    }

    /// Where piece `pi` starts out on the form for draping: an arrangement
    /// point, or automatic, and how it sits there.
    pub(super) fn arrangement_panel(&mut self, ui: &mut egui::Ui, pi: usize) {
        let units = self.settings.lengths();
        let points = body::arrangement_points();
        let current = self.pattern.pieces[pi].arrangement.clone();
        let name = match &current {
            None => "Automatic",
            Some(a) => points.iter().find(|p| p.id == a.point).map_or("Unknown point", |p| p.name),
        };
        let mut chosen = None;
        widgets::prop_row(ui, "Arrange", |ui| {
            egui::ComboBox::from_id_salt(("arrangement", pi))
                .selected_text(name)
                .show_ui(ui, |ui| {
                    let auto = ui.selectable_label(current.is_none(), "Automatic");
                    if auto.on_hover_text("Wrapped around the form as laid out in 2D").clicked() {
                        chosen = Some(None);
                    }
                    for p in &points {
                        if ui.selectable_label(current.as_ref().is_some_and(|a| a.point == p.id), p.name).clicked() {
                            chosen = Some(Some(p.id));
                        }
                    }
                })
                .response
                .on_hover_text("Where the piece starts out on the form for draping");
        });
        match chosen {
            Some(Some(id)) => return self.arrange_on(pi, id),
            Some(None) if current.is_some() => {
                self.checkpoint();
                self.pattern.pieces[pi].arrangement = None;
                return;
            }
            _ => {}
        }
        let Some(mut a) = current else { return };
        let mut begin_edit = false;
        let mut changed = false;
        // Right-to-left rows: the last-added part is leftmost.
        widgets::prop_row(ui, "Offset", |ui| {
            for (v, tip) in [(&mut a.offset.y, "Up"), (&mut a.offset.x, "Around the body, towards the piece's right")] {
                let r = length_value(ui, v, units, -2000.0..=2000.0).on_hover_text(tip);
                begin_edit |= r.drag_started() || r.gained_focus();
                changed |= r.changed();
            }
        });
        widgets::prop_row(ui, "Turn", |ui| {
            let r = ui
                .add(egui::DragValue::new(&mut a.rotation).range(-360.0..=360.0).suffix("°"))
                .on_hover_text("Counter-clockwise, as seen from outside");
            begin_edit |= r.drag_started() || r.gained_focus();
            changed |= r.changed();
        });
        widgets::prop_row(ui, "Clearance", |ui| {
            let r = length_value(ui, &mut a.clearance, units, 0.0..=300.0)
                .on_hover_text("Extra distance out from the arrangement surface");
            begin_edit |= r.drag_started() || r.gained_focus();
            changed |= r.changed();
        });
        let mut flipped = a.flipped;
        widgets::prop_row(ui, "", |ui| {
            let r = widgets::checkbox(ui, &mut flipped, "Back side out").on_hover_text("Mirror the piece on the form");
            if r.changed() {
                begin_edit = true;
                changed = true;
            }
        });
        a.flipped = flipped;
        if begin_edit {
            self.checkpoint();
        }
        if changed {
            self.pattern.pieces[pi].arrangement = Some(a);
        }
    }

    /// Inspector section while the drape is shown: fabric, simulation and
    /// display.
    pub(super) fn drape_settings(&mut self, ui: &mut egui::Ui) {
        widgets::section_header(ui, "FABRIC", None);
        for fabric in FabricPreset::ALL {
            let text = format!("{}  ·  {}", fabric.name(), fabric.description());
            if widgets::radio(ui, self.fabric == fabric, &text).clicked() {
                self.set_fabric(fabric);
            }
        }
        self.simulation_settings(ui);
        widgets::section_header(ui, "DRAPE", None);
        let mut show_form = self.pattern.form == crate::model::DrapeForm::DressForm;
        if widgets::checkbox(ui, &mut show_form, "Dress form").changed() {
            self.checkpoint();
            self.pattern.form = if show_form {
                crate::model::DrapeForm::DressForm
            } else {
                crate::model::DrapeForm::None
            };
        }
        widgets::checkbox(ui, &mut self.show_strain, "Strain map");
        widgets::checkbox(ui, &mut self.show_seam_lines, "Seam lines");
        widgets::checkbox(ui, &mut self.show_internal_lines, "Internal lines");
        ui.horizontal(|ui| {
            if ui.button("Reset").on_hover_text("Put the pieces back where they start out, seams open, ready to simulate").clicked() {
                self.reset_drape();
            }
        });
    }
}

impl App {
    /// How finely and how hard the drape is simulated.
    fn simulation_settings(&mut self, ui: &mut egui::Ui) {
        let points = self.drape.as_ref().map(|sim| sim.frame().positions.len()).unwrap_or(0);
        let count = format!("{points} points");
        widgets::section_header(ui, "SIMULATION", Some(&count));
        let units = self.settings.lengths();
        let s = &mut self.sim_settings;
        widgets::prop_row(ui, "Particle distance", |ui| {
            length_value(ui, &mut s.particle_distance, units, SimSettings::PARTICLE_DISTANCE).on_hover_text(
                "Distance between simulation points. Larger is faster but coarser; changing it remeshes the garment",
            )
        });
        widgets::prop_row(ui, "Iterations", |ui| {
            ui.add(egui::DragValue::new(&mut s.iterations).range(SimSettings::ITERATIONS))
                .on_hover_text("Solver sweeps per sub-step. More stretch less but run slower")
        });
        widgets::prop_row(ui, "Sub-steps", |ui| {
            ui.add(egui::DragValue::new(&mut s.substeps).range(SimSettings::SUBSTEPS))
                .on_hover_text("Steps per frame. More handle fast motion and stiff fabric better but run slower")
        });
        widgets::prop_row(ui, "", |ui| {
            widgets::checkbox(ui, &mut s.self_collision, "Self-collision")
                .on_hover_text("Keep the cloth from passing through itself. Off is faster, for single layers")
        });
        widgets::prop_row(ui, "", |ui| {
            widgets::checkbox(ui, &mut s.align, "Align pieces first")
                .on_hover_text("Move pieces as solid sheets towards the pieces they're sewn to before closing seams, so they meet without bending into place")
        });
        widgets::prop_row(ui, "", |ui| {
            widgets::checkbox(ui, &mut s.gravity, "Gravity")
                .on_hover_text("Off leaves pieces floating where they're sewn instead of falling")
        });
        if *s != SimSettings::default() && ui.button("Reset simulation settings").clicked() {
            *s = SimSettings::default();
        }
    }
}

/// A flat strip from `p` to `q` facing `eye`, nudged towards it so the
/// cloth doesn't hide it.
/// The stretches of polyline `pts` drawn as dashes `dash` long with `gap`
/// between them, measured along it; an infinite dash draws it whole.
fn dashes(pts: &[Vec3], dash: f32, gap: f32) -> Vec<(Vec3, Vec3)> {
    let mut out = Vec::new();
    // Distance along the current dash-and-gap period.
    let mut phase = 0.0;
    for w in pts.windows(2) {
        let (p, q) = (w[0], w[1]);
        let len = (q - p).length();
        let mut s = 0.0;
        while s < len {
            let (on, left) = if phase < dash { (true, dash - phase) } else { (false, dash + gap - phase) };
            let step = left.min(len - s);
            if on {
                out.push((p.lerp(q, s / len), p.lerp(q, (s + step) / len)));
            }
            s += step;
            phase = (phase + step) % (dash + gap);
        }
    }
    out
}

fn ribbon(scene: &mut Scene, eye: Vec3, p: Vec3, q: Vec3, width: f32, color: Color32) {
    let to_eye = (eye - (p + q) * 0.5).normalize();
    let side = (q - p).cross(to_eye).normalize_or_zero() * (width * 0.5);
    let lift = to_eye * SEAM_LIFT;
    let base = scene.vertices.len() as u32;
    for corner in [p - side, p + side, q + side, q - side] {
        scene.vertices.push(vertex(corner + lift, Vec3::ZERO, color));
    }
    scene.indices.extend([base, base + 1, base + 2, base, base + 2, base + 3]);
}

/// Strain scale card: the color ramp with its 0, 6 and 12% marks.
fn strain_legend(ui: &mut egui::Ui) {
    egui::Frame::new()
        .fill(theme::PAPER)
        .stroke(Stroke::new(1.0, theme::LINE))
        .corner_radius(8.0)
        .inner_margin(10.0)
        .show(ui, |ui| {
            ui.label(egui::RichText::new("STRAIN").size(11.0).strong().extra_letter_spacing(1.1).color(theme::MUTED));
            let (bar, _) = ui.allocate_exact_size(egui::vec2(170.0, 8.0), Sense::hover());
            let steps = 34;
            for k in 0..steps {
                let x0 = bar.left() + bar.width() * k as f32 / steps as f32;
                let x1 = bar.left() + bar.width() * (k + 1) as f32 / steps as f32;
                let s = STRAIN_STOPS[2].0 * (k as f32 + 0.5) / steps as f32;
                ui.painter().rect_filled(Rect::from_x_y_ranges(x0..=x1, bar.y_range()), 0.0, strain_color(s));
            }
            ui.horizontal(|ui| {
                ui.set_width(170.0);
                let mark = |t: &str| egui::RichText::new(t).monospace().size(10.5).color(theme::MUTED);
                ui.label(mark("0%"));
                ui.add_space(ui.available_width() / 2.0 - 18.0);
                ui.label(mark("6%"));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| ui.label(mark("12%")));
            });
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Point;

    #[test]
    fn strain_colors_run_from_cloth_to_red() {
        assert_eq!(strain_color(-0.1), STRAIN_STOPS[0].1);
        assert_eq!(strain_color(0.06), STRAIN_STOPS[1].1);
        assert_eq!(strain_color(0.5), STRAIN_STOPS[2].1);
    }

    #[test]
    fn picking_finds_the_nearest_piece() {
        let frame = DrapeFrame {
            positions: vec![
                Vec3::new(-1.0, -1.0, 0.0),
                Vec3::new(1.0, -1.0, 0.0),
                Vec3::new(0.0, 1.0, 0.0),
                Vec3::new(-1.0, -1.0, 1.0),
                Vec3::new(1.0, -1.0, 1.0),
                Vec3::new(0.0, 1.0, 1.0),
            ],
            triangles: vec![[0, 1, 2], [3, 4, 5]],
            vertex_piece: vec![0, 0, 0, 1, 1, 1],
            ..Default::default()
        };
        let front = pick(&frame, Vec3::new(0.05, 0.8, 5.0), Vec3::NEG_Z).unwrap();
        assert_eq!((front.piece, front.vertex), (1, 5));
        assert!((front.point - Vec3::new(0.05, 0.8, 1.0)).length() < 1e-5);
        assert_eq!(pick(&frame, Vec3::new(0.0, 0.0, -5.0), Vec3::Z).map(|h| h.piece), Some(0));
        assert!(pick(&frame, Vec3::new(5.0, 0.0, 5.0), Vec3::NEG_Z).is_none());
    }

    #[test]
    fn a_drag_grabs_a_patch_of_its_piece_fading_outwards() {
        // A row of vertices 10 mm apart on piece 0, and one of piece 1 right
        // by the grab point.
        let mut positions: Vec<Vec3> = (0..6).map(|i| Vec3::new(i as f32 * 0.01, 0.0, 0.0)).collect();
        positions.push(Vec3::new(0.0, 0.0, 0.005));
        let frame = DrapeFrame { positions, vertex_piece: vec![0, 0, 0, 0, 0, 0, 1], ..Default::default() };
        let grab = grab_patch(&frame, 0, 0, Vec3::ZERO);
        let ids: Vec<u32> = grab.iter().map(|g| g.0).collect();
        assert_eq!(ids, [0, 1, 2]);
        assert_eq!(grab[0].2, 1.0);
        assert!(grab[1].2 > grab[2].2 && grab[2].2 > GRAB_EDGE);
        assert!((grab[2].1 - Vec3::new(0.02, 0.0, 0.0)).length() < 1e-6);
    }

    #[test]
    fn toggling_the_drape_view_adds_and_removes_it() {
        let mut app = App::default();
        app.toggle_drape_view();
        assert_eq!(app.viewports.len(), 2);
        assert!(app.viewports[1].is_drape());
        app.toggle_drape_view();
        assert_eq!(app.viewports.len(), 1);
        assert!(!app.viewports[0].is_drape());
    }


    /// An app with one closed 300 mm square piece.
    fn app_with_square(arrangement: Option<Arrangement>) -> App {
        let mut piece = Piece::new("Square");
        for (x, y) in [(0.0, 0.0), (300.0, 0.0), (300.0, 300.0), (0.0, 300.0)] {
            piece.points.push(Point::turn(Vec2::new(x, y)));
        }
        piece.closed = true;
        piece.arrangement = arrangement;
        let mut app = App::default();
        app.pattern.pieces = vec![piece];
        app
    }

    /// A ray from in front of the form, level, at height `y` and across `x`.
    fn ray_at(x: f32, y: f32) -> (Vec3, Vec3) {
        (Vec3::new(x, y, 3.0), Vec3::NEG_Z)
    }

    #[test]
    fn dragging_a_piece_slides_and_turns_it() {
        let mut app = app_with_square(Some(Arrangement::at("front")));
        let (origin, dir) = ray_at(0.0, 1.4);
        let hit = Hit { piece: 0, vertex: 0, point: Vec3::new(0.0, 1.4, 0.16) };
        let Some(DrapeDrag::Slide { piece, grab, start }) = app.start_slide(&hit, origin, dir) else { panic!("not sliding") };
        assert_eq!((piece, start), (0, Vec2::default()));
        assert_eq!(app.selected_piece, Some(0));
        // 50 mm up, and over to the form's left; then a scroll turns it.
        let (origin, dir) = ray_at(0.05, 1.45);
        app.slide(0, grab, start, origin, dir, 100.0);
        let a = app.pattern.pieces[0].arrangement.clone().unwrap();
        assert_eq!(a.offset.y, 50.0);
        assert!((45.0..60.0).contains(&a.offset.x), "{:?}", a.offset);
        assert!((a.rotation - 10.0).abs() < 1e-9);
        // One undo puts it back.
        app.undo();
        assert_eq!(app.pattern.pieces[0].arrangement, Some(Arrangement::at("front")));
    }

    #[test]
    fn dragging_an_automatic_piece_arranges_it_on_the_nearest_point() {
        let mut app = app_with_square(None);
        let hit = Hit { piece: 0, vertex: 0, point: Vec3::new(0.0, 1.3, -0.17) };
        let (origin, dir) = (Vec3::new(0.0, 1.3, -3.0), Vec3::Z);
        assert!(matches!(app.start_slide(&hit, origin, dir), Some(DrapeDrag::Slide { .. })));
        assert_eq!(app.pattern.pieces[0].arrangement.as_ref().unwrap().point, "back");
    }

    #[test]
    fn clicking_a_point_while_arranging_keeps_turn_and_flip() {
        let turned = Arrangement { rotation: 30.0, flipped: true, offset: Vec2::new(10.0, 20.0), ..Arrangement::at("front") };
        let mut app = app_with_square(Some(turned));
        let rect = Rect::from_min_size(Pos2::ZERO, egui::vec2(800.0, 600.0));
        let cam = OrbitCamera::default();
        let front = body::arrangement_point("front").unwrap().position().0.as_vec3();
        let at = cam.project_in(rect, front).unwrap();
        assert_eq!(app.arrangement_point_at(rect, cam, at), Some("front"));
        assert_eq!(app.arrangement_point_at(rect, cam, at + egui::vec2(40.0, 40.0)), None);
        app.arrange_on(0, "back");
        let a = app.pattern.pieces[0].arrangement.clone().unwrap();
        assert_eq!((a.point.as_str(), a.rotation, a.flipped, a.offset), ("back", 30.0, true, Vec2::default()));
    }

    #[test]
    fn dashes_run_on_across_corners() {
        let pts = [Vec3::ZERO, Vec3::X * 0.005, Vec3::new(0.005, 0.005, 0.0)];
        let d = dashes(&pts, 0.003, 0.001);
        // On 0–3, off 3–4, on 4–5 | 5–7, off 7–8, on 8–10 (mm).
        let lens: Vec<f32> = d.iter().map(|(p, q)| ((q - p).length() * 1e4).round()).collect();
        assert_eq!(lens, [30.0, 10.0, 20.0, 20.0]);
        assert_eq!(dashes(&pts, f32::INFINITY, 0.0).len(), 2);
    }
}
