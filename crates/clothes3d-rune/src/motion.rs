//! How things move: quick and ease-out everywhere, so a change lands on the
//! first frames and settles without overshoot.
//!
//! Rune animates presence (entering and leaving) on springs; a spring with no
//! bounce starts at full speed and eases into place, which is an ease-out.
//! What the app animates itself (framing a pattern, turning a drape camera)
//! tweens on [`EASE_OUT`].

use clothes3d_drape::OrbitCamera;
use rune::{Easing, Effect, Spring, SpringPair, Transition, Vec2};

use crate::plan::Plan;

/// A strong ease-out: most of the way there in the first third.
pub const EASE_OUT: Easing = Easing::cubic(0.16, 1.0, 0.3, 1.0);

/// Layout and colour changes across the app (Rune's default takes 0.3 s).
pub const QUICK: Spring = Spring::new(0.2, 0.0);
/// Controls changing state: a switch's thumb, a segment's indicator.
pub const CONTROL: Spring = Spring::new(0.18, 0.0);
/// Things appearing, and leaving a little faster.
pub const ENTER: Spring = Spring::new(0.22, 0.0);
const EXIT: Spring = Spring::new(0.14, 0.0);

fn effect(opacity: f32, scale: f32, anchor: Vec2, offset: Vec2) -> Effect {
    Effect { opacity, scale, anchor, offset, ..Effect::IDENTITY }
}

fn presence(insertion: Effect, removal: Effect) -> Transition {
    Transition { insertion, removal, ..Transition::opacity() }.springs(SpringPair::new(ENTER, EXIT))
}

/// Rises a few points into place as it fades in; fades out where it is.
pub fn rise() -> Transition {
    presence(effect(0.0, 1.0, Vec2::new(0.5, 0.5), Vec2::new(0.0, 6.0)), Effect::opacity(0.0))
}

/// Drops in from just above, a touch small, as a dialog over the window does.
pub fn drop_in() -> Transition {
    let shown = effect(0.0, 0.97, Vec2::new(0.5, 0.0), Vec2::new(0.0, -8.0));
    presence(shown, effect(0.0, 0.98, Vec2::new(0.5, 0.0), Vec2::ZERO))
}

/// Grows out of the edge facing what it belongs to (`below`: it sits under
/// it, so it grows from its top).
pub fn pop(below: bool) -> Transition {
    let anchor = Vec2::new(0.5, if below { 0.0 } else { 1.0 });
    let nudge = Vec2::new(0.0, if below { -4.0 } else { 4.0 });
    presence(effect(0.0, 0.94, anchor, nudge), effect(0.0, 0.97, anchor, Vec2::ZERO))
}

/// A plain fade, at the app's pace.
pub fn fade() -> Transition {
    presence(Effect::opacity(0.0), Effect::opacity(0.0))
}

/// Content replacing other content in the same place: the new rises in
/// while the old is gone at once, so the two never overlap.
pub fn replace() -> Transition {
    rise().springs(SpringPair::new(ENTER, Spring::NONE))
}

/// How long the app's own tweens take.
const TWEEN: f64 = 0.32;

/// One frame at 60 Hz: a tween's first frame already shows this much of it.
const FRAME: f64 = 1.0 / 60.0;

/// A tween from `from` to `to` on the frame clock (s).
#[derive(Clone, Copy, Debug)]
pub struct Tween<T> {
    pub from: T,
    pub to: T,
    start: f64,
}

impl<T> Tween<T> {
    /// Begun at `now`, the frame clock as a handler sees it (Rune polls
    /// before a frame's handlers), and drawn a frame along on the frame
    /// it begins, so it moves at once.
    pub fn new(from: T, to: T, now: f64) -> Self {
        Tween { from, to, start: now - FRAME }
    }

    fn elapsed(&self, now: f64) -> f64 {
        now - self.start
    }

    /// Eased progress at `now`, 0 to 1.
    pub fn progress(&self, now: f64) -> f64 {
        let t = (self.elapsed(now) / TWEEN).clamp(0.0, 1.0);
        f64::from(EASE_OUT.eval(t as f32))
    }

    pub fn done(&self, now: f64) -> bool {
        self.elapsed(now) >= TWEEN
    }
}

/// `a` to `b` by `t` in a view `size` points across: the view's centre
/// travels straight and the zoom changes by ratio, so the pattern grows at
/// an even rate without swinging about a corner.
pub fn lerp_plan(a: Plan, b: Plan, size: [f32; 2], t: f64) -> Plan {
    let half = [f64::from(size[0]) / 2.0, f64::from(size[1]) / 2.0];
    let (ca, cb) = (a.to_world([half[0] as f32, half[1] as f32]), b.to_world([half[0] as f32, half[1] as f32]));
    let zoom = a.zoom * (b.zoom / a.zoom).powf(t);
    let centre = ca + (cb - ca) * t;
    let top_left = centre + clothes3d_core::model::Vec2::new(-half[0] / zoom, half[1] / zoom);
    Plan { top_left, zoom }
}

/// `a` to `b` by `t`, turning the short way round.
pub fn lerp_camera(a: OrbitCamera, b: OrbitCamera, t: f64) -> OrbitCamera {
    let t = t as f32;
    let tau = std::f32::consts::TAU;
    let turn = (b.yaw - a.yaw + std::f32::consts::PI).rem_euclid(tau) - std::f32::consts::PI;
    if t >= 1.0 {
        return b;
    }
    OrbitCamera { yaw: a.yaw + turn * t, pitch: a.pitch + (b.pitch - a.pitch) * t, ..b }
}
