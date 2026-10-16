//! Viewports: windows onto the open pattern. Each has its own kind of view
//! and camera; the pattern, selection and tool are shared by all of them.

use eframe::egui::{Rect, pos2};
use serde::{Deserialize, Serialize};

use crate::drape::OrbitCamera;
use crate::view::View;

/// What a viewport shows and how.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub enum ViewKind {
    /// The flat pattern, through a 2D camera.
    Pattern(View),
    /// The garment draped in 3D, through an orbit camera.
    Drape(OrbitCamera),
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Viewport {
    pub kind: ViewKind,
    /// Frame the pattern the next time this viewport is laid out.
    #[serde(skip)]
    pub fit_requested: bool,
    /// Width relative to the other viewports'.
    #[serde(default = "default_share")]
    pub share: f32,
}

fn default_share() -> f32 {
    1.0
}

impl Viewport {
    pub fn pattern(view: View) -> Self {
        Self { kind: ViewKind::Pattern(view), fit_requested: false, share: 1.0 }
    }

    pub fn drape() -> Self {
        Self { kind: ViewKind::Drape(OrbitCamera::default()), fit_requested: false, share: 1.0 }
    }

    pub fn is_drape(&self) -> bool {
        matches!(self.kind, ViewKind::Drape(_))
    }

    /// The 2D camera, for viewports that show the flat pattern.
    pub fn camera(&self) -> Option<View> {
        match self.kind {
            ViewKind::Pattern(view) => Some(view),
            ViewKind::Drape(_) => None,
        }
    }

    pub fn camera_mut(&mut self) -> Option<&mut View> {
        match &mut self.kind {
            ViewKind::Pattern(view) => Some(view),
            ViewKind::Drape(_) => None,
        }
    }

    /// The orbit camera, for drape viewports.
    pub fn orbit_mut(&mut self) -> Option<&mut OrbitCamera> {
        match &mut self.kind {
            ViewKind::Drape(cam) => Some(cam),
            ViewKind::Pattern(_) => None,
        }
    }
}

impl Default for Viewport {
    fn default() -> Self {
        Self::pattern(View::default())
    }
}

/// Gap between side-by-side viewports, in screen pixels.
pub const GAP: f32 = 2.0;

/// Narrowest a viewport can be dragged, in screen pixels.
pub const MIN_WIDTH: f32 = 120.0;

/// Width of the grab area over each gap between viewports.
const HANDLE_WIDTH: f32 = 8.0;

/// Split `area` into columns separated by [`GAP`], one per share, each as
/// wide as its share of the total.
pub fn layout(area: Rect, shares: &[f32]) -> Vec<Rect> {
    let n = shares.len().max(1);
    let width = (area.width() - GAP * (n - 1) as f32).max(0.0);
    let total: f32 = shares.iter().map(|s| s.max(0.0)).sum();
    let mut left = area.left();
    (0..n)
        .map(|i| {
            let fraction = if total > 0.0 { shares[i].max(0.0) / total } else { 1.0 / n as f32 };
            let right = if i + 1 == n { area.right() } else { left + width * fraction };
            let rect = Rect::from_min_max(pos2(left, area.top()), pos2(right, area.bottom()));
            left = right + GAP;
            rect
        })
        .collect()
}

/// Grab area for the divider between `left` and the viewport to its right.
pub fn divider(left: Rect) -> Rect {
    let x = left.right() + GAP / 2.0;
    Rect::from_min_max(pos2(x - HANDLE_WIDTH / 2.0, left.top()), pos2(x + HANDLE_WIDTH / 2.0, left.bottom()))
}

/// Move the divider after column `i` by `dx` screen pixels, trading width
/// between its two neighbors and keeping each at least [`MIN_WIDTH`] wide
/// (or as wide as it already is). `width` is the columns' total width.
pub fn resize(shares: &mut [f32], i: usize, dx: f32, width: f32) {
    let total: f32 = shares.iter().sum();
    if i + 1 >= shares.len() || total <= 0.0 || width <= 0.0 {
        return;
    }
    let px = width / total;
    let (a, b) = (shares[i] * px, shares[i + 1] * px);
    let dx = dx.clamp(-(a - MIN_WIDTH.min(a)), b - MIN_WIDTH.min(b));
    shares[i] = (a + dx) / px;
    shares[i + 1] = (b - dx) / px;
}

/// Share the width of columns `i` and `i + 1` equally between them.
pub fn even_out(shares: &mut [f32], i: usize) {
    if i + 1 < shares.len() {
        let mean = (shares[i] + shares[i + 1]) / 2.0;
        shares[i] = mean;
        shares[i + 1] = mean;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_splits_into_columns() {
        let area = Rect::from_min_max(pos2(10.0, 0.0), pos2(212.0, 100.0));
        let rects = layout(area, &[1.0, 1.0]);
        assert_eq!(rects.len(), 2);
        assert_eq!(rects[0].left(), 10.0);
        assert_eq!(rects[1].right(), 212.0);
        assert_eq!(rects[1].left() - rects[0].right(), GAP);
        assert_eq!(rects[0].width(), rects[1].width());
        assert_eq!(layout(area, &[1.0]), vec![area]);
    }

    #[test]
    fn layout_follows_shares() {
        let area = Rect::from_min_max(pos2(0.0, 0.0), pos2(302.0, 100.0));
        let rects = layout(area, &[1.0, 2.0]);
        assert_eq!(rects[0].width(), 100.0);
        assert_eq!(rects[1].width(), 200.0);
        assert_eq!(rects[1].right(), 302.0);
    }

    #[test]
    fn resize_trades_width_between_neighbors() {
        let mut shares = [1.0, 1.0, 1.0];
        resize(&mut shares, 0, 50.0, 600.0);
        assert_eq!(shares, [1.25, 0.75, 1.0]);
        // Stops short of squeezing the neighbor below the minimum width.
        resize(&mut shares, 0, 1000.0, 600.0);
        assert!((shares[1] * 200.0 - MIN_WIDTH).abs() < 1e-3);
        assert!((shares.iter().sum::<f32>() - 3.0).abs() < 1e-5);
        even_out(&mut shares, 0);
        assert_eq!(shares[0], shares[1]);
    }
}
