//! clothes3d on Rune: the pattern editor with any number of 2D pattern
//! panes and 3D drape panes ([`panes`]) over one document and selection.
//! Pattern tools ([`tools`], [`edit`]), sewing ([`sew`]), commands and the
//! palette ([`commands`]), and the inspector ([`inspector`]) follow the
//! egui app. The drape renders with the same wgpu renderer, through a Rune
//! compositor ([`gfx`]) that copies each drape pane's picture into its
//! effect slot.
//!
//! `cargo run -p clothes3d-rune [pattern.json]`; without a file it opens
//! `examples/sewing.json`. Headless: `-- --snap out.png [--scene stress]`.

mod commands;
mod edit;
mod gfx;
mod inspector;
mod menu;
mod ops;
mod panes;
mod plan;
mod scene;
mod sew;
mod theme;
mod tools;
mod ui;

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use clothes3d_core::model::{Pattern, Piece, Point, PointKind, Vec2};
use clothes3d_core::settings::Settings;
use clothes3d_drape::{DrapeFrame, DrapeSim, FabricPreset, SimSettings};
use rune::tok::type_;
use rune::{AppSpec, Cx, El, TextStyle, Tx, Waker, col, el, row, spacer, text};

use commands::{Command, Palette};
use edit::{EditDrag, Hit, PointRef, Selection};
use panes::{Kind, Layout, SplitDrag};
use plan::Plan;
use sew::{SewMany, SewState};
use tools::{Drawing, History, Tool};

/// Effect slot marks: drape pane `id` is `DRAPE_MARK + id`.
pub const DRAPE_MARK: u32 = 0xD0;
const SAMPLE: &str = include_str!("../../../examples/sewing.json");
pub const MONO: TextStyle = TextStyle::new(12.5, 400.0).mono();
pub const MONO_SMALL: TextStyle = TextStyle::new(11.0, 400.0).mono();

pub fn drape_key(id: usize) -> String {
    format!("drape-{id}")
}

pub struct State {
    pattern: Pattern,
    /// Where the pattern was opened from or last saved to.
    file: Option<PathBuf>,
    settings: Settings,
    /// Write settings changes to the user's settings file (off in tests).
    settings_persist: bool,
    layout: Layout,
    /// Laid-out sizes of keyed elements, for handlers whose events don't
    /// carry them (wheel zoom, splitter drags), as of the last view.
    sizes: RefCell<HashMap<String, [f32; 2]>>,
    /// The pane last used: a dot in its header.
    active: usize,
    sel: Selection,
    tool: Tool,
    /// The piece outline or internal line the Draw or Line tool is adding to.
    drawing: Option<Drawing>,
    /// Where a dart being placed opens, until its tip is clicked.
    dart: Option<(usize, clothes3d_core::sewing::OutlinePos)>,
    sew: SewState,
    sew_many: SewMany,
    /// A length being typed for the next point, a dart or an edge.
    typed: String,
    /// The pointer over a pattern pane, in its local points, for tool previews.
    pointer: Option<(usize, [f32; 2])>,
    history: History,
    hover: Option<(usize, Hit)>,
    drag: Option<EditDrag>,
    split: Option<SplitDrag>,
    /// The point a dragged point is snapping onto.
    snapped: Option<PointRef>,
    /// The inspector field being typed into.
    field: ui::FieldEdit,
    palette: Palette,
    menu: Option<menu::ContextMenu>,
    /// The last thing that happened, in the status bar.
    status: Option<String>,
    /// The inspector's rotate-by angle (degrees, counter-clockwise).
    rotate_angle: f64,
    /// Which end of a line slash-and-spread turns about: 0 start, 1 end.
    spread_pivot: usize,
    /// Pointer travel already applied to a drape camera in this drag.
    orbit_seen: [f32; 2],
    show_strain: bool,
    fabric: FabricPreset,
    sim_settings: SimSettings,
    /// No drape thread (the stress scene, for clean frame timings).
    sim_off: bool,
    sim: Option<DrapeSim>,
    frame: Arc<DrapeFrame>,
    /// The pattern as of the last [`State::send_pattern`].
    synced: Pattern,
}

impl State {
    /// The pattern file on the command line, else the bundled sample, with
    /// the user's settings.
    fn from_args() -> Self {
        let mut s = State::new();
        let args: Vec<String> = std::env::args().skip(1).collect();
        // Headless runs read the user's settings but never write them or the session.
        let headless = args.iter().any(|a| a == "--snap" || a == "--script" || a == "--scene");
        let (settings, error) = Settings::load();
        (s.settings, s.settings_persist, s.status) = (settings, !headless, error);
        // A pattern file comes first, before Rune's own flags (`--script x.json` is not one).
        // Without one, and outside headless runs, the last session comes back.
        if let Some(path) = args.first().filter(|a| !a.starts_with('-')) {
            let text = std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{path}: {e}"));
            s.pattern = serde_json::from_str(&text).unwrap_or_else(|e| panic!("{path}: {e}"));
            s.file = Some(path.into());
        } else if !headless {
            s.restore_session();
        }
        s.pattern.assign_piece_ids();
        s.synced = s.pattern.clone();
        s
    }

    /// The bundled sample with default settings, which it never saves.
    fn new() -> Self {
        let mut pattern: Pattern = serde_json::from_str(SAMPLE).expect("bundled sample");
        // Ids from the start, so undo never sees them appear.
        pattern.assign_piece_ids();
        State {
            synced: pattern.clone(),
            pattern,
            file: None,
            settings: Settings::default(),
            settings_persist: false,
            layout: Layout::new(),
            sizes: RefCell::default(),
            active: 0,
            sel: Selection::default(),
            tool: Tool::Select,
            drawing: None,
            dart: None,
            sew: SewState::default(),
            sew_many: SewMany::default(),
            typed: String::new(),
            pointer: None,
            history: History::default(),
            hover: None,
            drag: None,
            split: None,
            snapped: None,
            field: ui::FieldEdit::default(),
            palette: Palette::default(),
            menu: None,
            status: None,
            rotate_angle: 15.0,
            spread_pivot: 0,
            orbit_seen: [0.0; 2],
            show_strain: false,
            fabric: FabricPreset::default(),
            sim_settings: SimSettings::default(),
            sim_off: false,
            sim: None,
            frame: Arc::default(),
        }
    }

    /// Size of the element keyed `key` as last laid out.
    fn size(&self, key: &str) -> [f32; 2] {
        self.sizes.borrow().get(key).copied().unwrap_or([600.0, 500.0])
    }

    /// Reads `key`'s size for this view and keeps it for handlers.
    fn note_size(&self, cx: &mut Cx<State>, key: &str) -> [f32; 2] {
        let size = cx.layout_size(key).unwrap_or_else(|| self.size(key));
        self.sizes.borrow_mut().insert(key.to_string(), size);
        size
    }

    /// Pattern pane `pane`'s camera, framing every piece until it's moved.
    fn plan(&self, pane: usize) -> Plan {
        match self.layout.get(pane).map(|p| p.kind) {
            Some(Kind::Pattern(Some(plan))) => plan,
            _ => Plan::fit(&self.pattern, self.size(&format!("pattern-{pane}"))),
        }
    }

    /// After any edit: keep linked symmetric pieces and anchored line ends
    /// in step with what changed since the last edit, as the egui app does
    /// every frame, then hand the pattern to the drape.
    fn send_pattern(&mut self) {
        self.pattern.assign_piece_ids();
        let before = std::mem::take(&mut self.synced);
        if self.pattern.mirror_changes(&before, None) | self.pattern.follow_anchors(&before) {
            self.sel.validate(&self.pattern);
        }
        self.synced = self.pattern.clone();
        self.save_session();
        if let Some(sim) = &mut self.sim {
            sim.update_pattern(&self.pattern);
        }
    }
}

/// Starts the drape thread, waking the window whenever a frame is ready.
fn setup(s: &mut State, wake: Waker) {
    if s.sim_off {
        return;
    }
    let mut sim = DrapeSim::new(move || wake(), s.fabric, s.sim_settings);
    sim.update_pattern(&s.pattern);
    s.sim = Some(sim);
}

/// Takes the newest drape frame; true when there was one.
fn poll(s: &mut State, _: f64, _: &mut Tx) -> bool {
    let Some(sim) = &s.sim else { return false };
    let frame = sim.frame();
    let fresh = !Arc::ptr_eq(&frame, &s.frame);
    s.frame = frame;
    fresh
}

fn view(s: &State, cx: &mut Cx<State>) -> El {
    let base = col().w_full().h_full().fill(theme::chrome())
        .child(toolbar(s))
        .child(row().w_full().grow(1.0).min_h(0.0).gap(1.0).fill(theme::line())
            .child(panes::view(s, cx))
            .child(inspector::view(s)))
        .child(status(s));
    let mut overlays = menu::view(s);
    overlays.extend(commands::palette(s));
    rune_kit::root(base, overlays)
}

fn toolbar(s: &State) -> El {
    let sewing = s.tool.sewing();
    let mode = ui::segmented("mode", &["Pattern", "Sewing"], Some(usize::from(sewing)), |s, i| {
        if (i == 1) != s.tool.sewing() {
            s.set_tool(if i == 1 { Tool::SelectSeam } else { Tool::Select });
        }
    });
    let mut tools = row().items_center().gap(2.0).padding(3.0).radius(theme::RADIUS + 2.0).fill(theme::chrome());
    for tool in if sewing { &Tool::SEWING[..] } else { &Tool::PATTERN[..] } {
        tools = tools.child(tool_button(s, *tool));
    }
    row().w_full().h(theme::TOOLBAR_H).items_center().gap(theme::PAD).px(theme::PAD).fill(theme::panel())
        .child(row().items_center().gap(theme::GAP)
            .child(text("clothes3d").font(type_::TITLE).color(theme::ink()))
            .child(text(s.title()).font(MONO).color(theme::faint())))
        .child(mode)
        .child(tools)
        .child(spacer())
        .child(ui::action("undo", "Undo", s.history.can_undo(), "Ctrl+Z", State::undo))
        .child(ui::action("redo", "Redo", s.history.can_redo(), "Ctrl+Shift+Z", State::redo))
        .child(el().w(1.0).h(24.0).fill(theme::line()))
        .child(ui::button_tx("open", "Open", |s, tx| commands::run(s, Command::Open, tx)))
        .child(ui::button_tx("save", "Save", |s, tx| commands::run(s, Command::Save, tx)))
        .child(ui::button_tx("commands", "Commands  Ctrl+K", |s, _| {
            s.palette = Palette { open: true, ..Palette::default() };
            s.palette.query.focused = true;
        }))
}

fn tool_button(s: &State, tool: Tool) -> El {
    let on = s.tool == tool;
    let (fill, ink, key_ink) = if on { (theme::accent(), theme::on_accent(), theme::on_accent()) } else { (theme::with_alpha(theme::chrome(), 0.0), theme::ink(), theme::faint()) };
    let label = format!("{} ({})", tool.label(), tool.shortcut().to_uppercase());
    row().key(&format!("tool-{}", tool.id())).role("button").label(&label).h(32.0).px(12.0).gap(6.0).items_center().radius(theme::RADIUS).fill(fill)
        .hover(if on { theme::accent() } else { theme::raised() })
        .help(tool.hint(s))
        .on_press(move |s: &mut State| s.set_tool(tool))
        .child(text(tool.label()).font(type_::LABEL).color(ink))
        .child(text(tool.shortcut().to_uppercase()).font(MONO_SMALL).color(key_ink))
}

fn status(s: &State) -> El {
    let f = &s.frame;
    let drape = match () {
        _ if s.sim.is_none() => "off".to_string(),
        _ if s.sim.as_ref().is_some_and(DrapeSim::paused) => "paused".into(),
        _ if f.positions.is_empty() => "meshing…".into(),
        _ if f.aligning => "aligning pieces".into(),
        _ if f.sewing => "sewing".into(),
        _ => match f.settled_after {
            Some(t) => format!("settled after {t:.1} s"),
            None => "settling".into(),
        },
    };
    let u = s.settings.lengths();
    let selected = match (s.sel.points.len(), s.sel.piece.and_then(|i| s.pattern.pieces.get(i))) {
        _ if !s.sel.seams.is_empty() => format!("{} seam{}", s.sel.seams.len(), if s.sel.seams.len() == 1 { "" } else { "s" }),
        (0, None) => "nothing selected".to_string(),
        (0, Some(p)) => p.name.clone(),
        (1, _) => {
            let p = s.sel.points[0].get(&s.pattern).pos;
            format!("point at {}, {}", u.format(p.x), u.format(p.y))
        }
        (n, _) => format!("{n} points"),
    };
    let mut r = row().w_full().h(theme::STATUS_H).items_center().gap(theme::PAD + 4.0).px(theme::PAD).fill(theme::panel())
        .child(text(format!("drape: {drape}")).font(MONO_SMALL).color(theme::faint()))
        .child(text(s.tool.hint(s)).font(type_::LABEL).color(theme::muted()).truncate());
    if let Some(m) = &s.status {
        r = r.child(text(m.clone()).font(type_::LABEL).color(theme::accent()).truncate());
    }
    r.child(spacer()).child(text(selected).font(MONO_SMALL).color(theme::ink()))
}

/// A heavy pattern for timing the editor: a grid of 64 wobbly pieces with 40
/// smooth points each (2,560 points), with no drape thread running.
fn stress(s: &mut State) {
    let mut pieces = Vec::new();
    for i in 0..64 {
        let (cx, cy) = ((i % 8) as f64 * 260.0, (i / 8) as f64 * 260.0);
        let mut piece = Piece::new(format!("Piece {}", i + 1));
        piece.closed = true;
        piece.points = (0..40)
            .map(|k| {
                let a = std::f64::consts::TAU * k as f64 / 40.0;
                let r = 100.0 + 12.0 * (a * 5.0 + i as f64).sin();
                Point { kind: PointKind::Curve, ..Point::turn(Vec2::new(cx + r * a.cos(), cy + r * a.sin())) }
            })
            .collect();
        pieces.push(piece);
    }
    s.pattern = Pattern { pieces, ..Pattern::default() };
    s.file = Some("stress.json".into());
    s.sim_off = true;
    // Select a whole piece's points, so its handles show and a drag moves 40 points.
    s.sel.piece = Some(0);
    s.sel.points = (0..40).map(|point| PointRef { piece: 0, line: None, point }).collect();
}

fn main() {
    const FONTS: &[&[u8]] = &[theme::UI_FONT, theme::MONO_FONT];
    rune::run_with(
        AppSpec::<State> {
            fonts: FONTS,
            families: ("Inter Tight", "IBM Plex Mono"),
            setup: Some(setup),
            poll: Some(poll),
            on_key: Some(commands::on_key),
            scenes: &[("stress", stress)],
            ..AppSpec::new("clothes3d (Rune)", (1440.0, 900.0), State::from_args, view)
        },
        gfx::Gfx::default(),
    );
}

#[cfg(test)]
mod tests;
