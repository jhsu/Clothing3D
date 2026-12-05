//! Toolbar icons: thin chalk strokes on a 20-point grid, tinted by `.color()`.

use rune::Icon;

use crate::tools::Tool;

macro_rules! icon {
    ($id:ident, $name:literal, $($body:literal),+) => {
        pub static $id: Icon = Icon { name: $name, view: 20.0, body: concat!($($body),+) };
    };
}

// An arrow pointer.
icon!(SELECT, "c3d-select", r#"<path d="M5 3.5L5 15.5L8.4 12.4L10.6 17L12.6 16.1L10.4 11.5L15 11.2Z" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linejoin="round"/>"#);
// A curve with a handle.
icon!(CURVE, "c3d-curve", r#"<path d="M3 16C5 7 11 5 17 5" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"/>"#,
    r#"<line x1="5" y1="10" x2="11" y2="4" stroke="currentColor" stroke-width="1.2" stroke-linecap="round" stroke-opacity="0.6"/>"#,
    r#"<circle cx="5" cy="10" r="1.6" fill="currentColor"/><circle cx="11" cy="4" r="1.6" fill="currentColor"/>"#);
// A polygon being drawn, point by point.
icon!(DRAW, "c3d-draw", r#"<path d="M4 15L6 5L15 7L13 15" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"/>"#,
    r#"<rect x="2.5" y="13.5" width="3" height="3" fill="currentColor"/><rect x="4.5" y="3.5" width="3" height="3" fill="currentColor"/><rect x="13.5" y="5.5" width="3" height="3" fill="currentColor"/>"#);
// A point added on a line.
icon!(ADD_POINT, "c3d-add-point", r#"<line x1="2" y1="14" x2="18" y2="14" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"/>"#,
    r#"<circle cx="10" cy="14" r="2.2" fill="currentColor"/>"#,
    r#"<path d="M10 3V8M7.5 5.5H12.5" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"/>"#);
// A dashed line inside an outline.
icon!(LINE, "c3d-line", r#"<rect x="3" y="3" width="14" height="14" rx="1.5" fill="none" stroke="currentColor" stroke-width="1.4" stroke-opacity="0.55"/>"#,
    r#"<path d="M6 14L14 6" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"/>"#);
// A dart: two legs meeting at a tip.
icon!(DART, "c3d-dart", r#"<line x1="2" y1="16" x2="18" y2="16" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-opacity="0.55"/>"#,
    r#"<path d="M6.5 16L10 4L13.5 16" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"/>"#);
// Two edges and the stitches between them.
icon!(SEAM, "c3d-seam", r#"<path d="M4 3V17M16 3V17" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"/>"#,
    r#"<path d="M7.5 6H12.5M7.5 10H12.5M7.5 14H12.5" fill="none" stroke="currentColor" stroke-width="1.3" stroke-linecap="round"/>"#);
// A needle and thread.
icon!(SEW, "c3d-sew", r#"<path d="M4 16L15 5" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"/>"#,
    r#"<ellipse cx="15.5" cy="4.5" rx="1.6" ry="1.6" fill="none" stroke="currentColor" stroke-width="1.2"/>"#,
    r#"<path d="M15 6C12 12 8 9 6 14" fill="none" stroke="currentColor" stroke-width="1.1" stroke-linecap="round" stroke-opacity="0.6"/>"#);
// Several edges to several.
icon!(SEW_MANY, "c3d-sew-many", r#"<path d="M4 3V9M4 11V17M16 3V17" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"/>"#,
    r#"<path d="M6.5 6L13.5 5M6.5 14L13.5 15" fill="none" stroke="currentColor" stroke-width="1.2" stroke-linecap="round" stroke-opacity="0.7"/>"#);
// Two edges walked notch to notch.
icon!(WALK, "c3d-walk", r#"<path d="M4 3V17M16 3V17" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"/>"#,
    r#"<path d="M4 7.5H6.5M13.5 7.5H16M4 12.5H6.5M13.5 12.5H16" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"/>"#,
    r#"<path d="M7.5 7.5H12.5M7.5 12.5H12.5" fill="none" stroke="currentColor" stroke-width="1" stroke-linecap="round" stroke-dasharray="1.5 1.5" stroke-opacity="0.7"/>"#);
// An edge with a notch cut into it.
icon!(NOTCH, "c3d-notch", r#"<path d="M2 13H8.5L10 8.5L11.5 13H18" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"/>"#,
    r#"<line x1="2" y1="16" x2="18" y2="16" stroke="currentColor" stroke-width="1.2" stroke-linecap="round" stroke-opacity="0.5"/>"#);
// A drill hole: a crossed dot inside an outline.
icon!(DRILL_HOLE, "c3d-drill-hole", r#"<rect x="3" y="3" width="14" height="14" rx="1.5" fill="none" stroke="currentColor" stroke-width="1.4" stroke-opacity="0.55"/>"#,
    r#"<path d="M7.5 7.5L12.5 12.5M12.5 7.5L7.5 12.5" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"/>"#);
// A small chevron, for a button's menu of tools.
icon!(CHEVRON, "c3d-chevron", r#"<path d="M6 8L10 12L14 8" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/>"#);
icon!(UNDO, "c3d-undo", r#"<path d="M7 5L3.5 8.5L7 12" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"/>"#,
    r#"<path d="M4 8.5H12.5A4 4 0 0 1 12.5 16.5H9" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"/>"#);
icon!(REDO, "c3d-redo", r#"<path d="M13 5L16.5 8.5L13 12" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"/>"#,
    r#"<path d="M16 8.5H7.5A4 4 0 0 0 7.5 16.5H11" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"/>"#);

pub fn tool(t: Tool) -> &'static Icon {
    match t {
        Tool::Select => &SELECT,
        Tool::Curve => &CURVE,
        Tool::Draw => &DRAW,
        Tool::AddPoint => &ADD_POINT,
        Tool::Line => &LINE,
        Tool::Dart => &DART,
        Tool::Notch => &NOTCH,
        Tool::DrillHole => &DRILL_HOLE,
        Tool::SelectSeam => &SEAM,
        Tool::Sew => &SEW,
        Tool::SewMany => &SEW_MANY,
        Tool::Walk => &WALK,
    }
}
