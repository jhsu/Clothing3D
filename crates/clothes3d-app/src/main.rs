//! The clothes3d desktop app, on Rune: the pattern editor with any number
//! of 2D pattern panes and 3D drape panes ([`panes`]) over one document and
//! selection. Pattern tools ([`tools`], [`edit`]), sewing ([`sew`]) and
//! walking edges notch by notch ([`walk`]), commands and the palette
//! ([`commands`]), and the inspector ([`inspector`]). The drape renders
//! through a Rune compositor ([`gfx`]) that copies each drape pane's
//! picture into its effect slot.
//!
//! `cargo run [pattern.json]`; without a file it reopens the last session,
//! else `examples/sewing.json`. Headless (with `--features rune/tooling`):
//! `-- --snap out.png [--scene stress]`.

mod actions;
mod commands;
mod edit;
mod gfx;
mod icons;
mod inspector;
mod mcp;
mod menu;
mod motion;
mod notes;
mod ops;
mod panes;
mod plan;
mod scene;
mod sew;
mod theme;
mod tools;
mod ui;
mod walk;

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use clothes3d_core::model::{Pattern, Piece, Point, PointKind, Vec2};
use clothes3d_core::settings::Settings;
use clothes3d_drape::{DrapeFrame, DrapeSim, FabricPreset, OrbitCamera, SimSettings};
use rune::tok::type_;
use rune::{AppSpec, Cx, El, TextStyle, Tx, Waker, col, el, row, spacer, text};

use commands::{Command, Palette};
use edit::{EditDrag, Hit, PointRef, Selection};
use panes::{Kind, Layout, SplitDrag};
use plan::{Bounds, Plan};
use sew::{SewMany, SewState};
use tools::{Drawing, Family, History, Tool};

/// Effect slot marks: drape pane `id` is `DRAPE_MARK + id`.
pub const DRAPE_MARK: u32 = 0xD0;
const SAMPLE: &str = include_str!("../../../examples/sewing.json");
pub const MONO: TextStyle = TextStyle::new(12.5, 400.0).mono();
/// Interface size bounds and the step Ctrl+Shift+Plus / Minus moves by.
pub const MIN_SCALE: f64 = 0.7;
pub const MAX_SCALE: f64 = 2.0;
pub const SCALE_STEP: f64 = 0.1;
pub const MONO_SMALL: TextStyle = TextStyle::new(11.0, 400.0).mono();

pub fn drape_key(id: usize) -> String {
    format!("drape-{id}")
}

pub struct State {
    pattern: Pattern,
    /// Where the pattern was opened from or last saved to.
    file: Option<PathBuf>,
    /// The pattern as it is in `file`, or as an untitled one started: any
    /// difference is unsaved, marked in the window title.
    saved: Pattern,
    /// The window title last set.
    shown_title: String,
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
    /// Tools used, latest first: a family's button shows its latest.
    recent: Vec<Tool>,
    /// The family whose tool menu is open, by [`Family::id`].
    family_menu: Option<&'static str>,
    /// The inspector's fabric list is open.
    fabric_select: bool,
    /// The piece outline or internal line the Draw or Line tool is adding to.
    drawing: Option<Drawing>,
    /// Where a dart being placed opens, until its tip is clicked.
    dart: Option<(usize, clothes3d_core::sewing::OutlinePos)>,
    sew: SewState,
    sew_many: SewMany,
    /// Two edges being walked notch by notch with the walk tool.
    walk: Option<walk::Walk>,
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
    /// Corners for drafting from the cut line: 0 keep, 1 auto, 2 bevel.
    inset_corners: usize,
    /// Which end of a line slash-and-spread turns about: 0 start, 1 end.
    spread_pivot: usize,
    /// Pointer travel already applied to a drape camera in this drag.
    orbit_seen: [f32; 2],
    show_strain: bool,
    /// The inspector shows settings while the selection is still what it
    /// was when they were opened; selecting something else shows it.
    settings_for: Option<inspector::Subject>,
    /// The seam whose inspector row the pointer is over, lit on the canvas.
    seam_hover: Option<usize>,
    /// The pane the pointer is over: its corner bar shows in full.
    pane_hover: Option<usize>,
    fabric: FabricPreset,
    sim_settings: SimSettings,
    /// No drape thread (the stress scene, for clean frame timings).
    sim_off: bool,
    sim: Option<DrapeSim>,
    frame: Arc<DrapeFrame>,
    /// The pattern as of the last [`State::send_pattern`].
    synced: Pattern,
    /// The MCP server for AI agents.
    agent: mcp::Agent,
    /// The pattern as of the last [`State::pattern_revision`], and its number.
    revision: RefCell<(Pattern, u64)>,
    /// Each piece as of the last [`State::piece_revision`], with its number,
    /// and the last number given.
    piece_revisions: RefCell<(Vec<(Piece, u64)>, u64)>,
    /// [`plan::pattern_bounds`] as of a pattern revision, for framing.
    bounds: RefCell<Option<(u64, Option<Bounds>)>>,
    /// The frame clock as of the last poll (s), for the tweens below.
    now: f64,
    /// Pattern panes easing into framing every piece: from where they were.
    fitting: HashMap<usize, motion::Tween<Plan>>,
    /// Drape panes' cameras turning to a preset view.
    turning: HashMap<usize, (motion::Tween<OrbitCamera>, OrbitCamera)>,
}

impl State {
    /// The pattern file on the command line, else the bundled sample, with
    /// the user's settings.
    fn from_args() -> Self {
        let mut s = State::new();
        let args: Vec<String> = std::env::args().skip(1).collect();
        // Headless runs read the user's settings but never write them or the session.
        // Nor do windowed scenes (fixtures) or `--native --script` runs, which Rune
        // counts as windowed.
        let headless = rune::is_headless() || args.iter().any(|a| a == "--scene" || a == "--script");
        let (settings, error) = Settings::load();
        (s.settings, s.settings_persist, s.status) = (settings, !headless, error);
        // A pattern file comes first, before Rune's own flags (`--script x.json` is not one).
        // Without one, and outside headless runs, the last session comes back.
        if let Some(path) = args.first().filter(|a| !a.starts_with('-')) {
            s.pattern = ops::read_pattern(path.as_ref()).unwrap_or_else(|e| panic!("{path}: {e}"));
            s.saved = s.pattern.clone();
            s.file = Some(path.into());
        } else if !headless && s.restore_session() {
            // Unsaved edits may have come back with it: compare against its file
            // as it is on disk (an untitled session is all unsaved).
            s.saved = s.file.as_deref().and_then(|f| ops::read_pattern(f).ok()).unwrap_or_default();
        }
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
            saved: pattern.clone(),
            shown_title: String::new(),
            agent: mcp::Agent::default(),
            pattern,
            file: None,
            settings: Settings::default(),
            settings_persist: false,
            layout: Layout::new(),
            sizes: RefCell::default(),
            active: 0,
            sel: Selection::default(),
            tool: Tool::Select,
            recent: Vec::new(),
            family_menu: None,
            fabric_select: false,
            drawing: None,
            dart: None,
            sew: SewState::default(),
            sew_many: SewMany::default(),
            walk: None,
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
            inset_corners: 0,
            spread_pivot: 0,
            orbit_seen: [0.0; 2],
            show_strain: false,
            settings_for: None,
            seam_hover: None,
            pane_hover: None,
            fabric: FabricPreset::default(),
            sim_settings: SimSettings::default(),
            sim_off: false,
            sim: None,
            frame: Arc::default(),
            now: 0.0,
            revision: RefCell::default(),
            piece_revisions: RefCell::default(),
            bounds: RefCell::default(),
            fitting: HashMap::new(),
            turning: HashMap::new(),
        }
    }

    /// How large the interface draws.
    pub fn ui_scale(&self) -> f32 {
        self.settings.ui_scale.clamp(MIN_SCALE, MAX_SCALE) as f32
    }

    /// A number that changes whenever the pattern does, for [`rune::memo`]
    /// versions. Edits change the pattern in many places, so it's found by
    /// comparing with the pattern last seen.
    pub fn pattern_revision(&self) -> u64 {
        let mut seen = self.revision.borrow_mut();
        if seen.0 != self.pattern {
            seen.0.clone_from(&self.pattern);
            seen.1 += 1;
        }
        seen.1
    }

    /// [`plan::pattern_bounds`], worked out again only when the pattern changes.
    fn pattern_bounds(&self) -> Option<Bounds> {
        let revision = self.pattern_revision();
        let mut cached = self.bounds.borrow_mut();
        match *cached {
            Some((r, bounds)) if r == revision => bounds,
            _ => {
                let bounds = plan::pattern_bounds(&self.pattern);
                *cached = Some((revision, bounds));
                bounds
            }
        }
    }

    /// [`State::pattern_revision`] for piece `pi` alone: a new number when it
    /// changes, or a different piece comes to be at `pi`.
    pub fn piece_revision(&self, pi: usize) -> u64 {
        let Some(piece) = self.pattern.pieces.get(pi) else { return 0 };
        let (seen, last) = &mut *self.piece_revisions.borrow_mut();
        if seen.len() <= pi {
            seen.resize_with(pi + 1, || (Piece::new(String::new()), 0));
        }
        if seen[pi].1 == 0 || seen[pi].0 != *piece {
            *last += 1;
            seen[pi] = (piece.clone(), *last);
        }
        seen[pi].1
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
            _ => {
                let size = self.size(&format!("pattern-{pane}"));
                let fit = Plan::fit(self.pattern_bounds(), size);
                match self.fitting.get(&pane) {
                    Some(t) => motion::lerp_plan(t.from, fit, size, t.progress(self.now)),
                    None => fit,
                }
            }
        }
    }

    /// After any edit: keep linked symmetric pieces and anchored line ends
    /// and mark guides in step with what changed since the last edit, then
    /// hand the pattern to the drape.
    fn send_pattern(&mut self) {
        self.pattern.assign_piece_ids();
        let before = std::mem::take(&mut self.synced);
        // Guide marks follow before anchored lines do, so a mark line
        // re-placed by its guide re-anchors where it now is.
        if self.pattern.mirror_changes(&before, None) | self.pattern.sync_guides(&before) | self.pattern.follow_anchors(&before) {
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
    s.sync_agent(Some(wake.clone()));
    if s.sim_off {
        return;
    }
    let mut sim = DrapeSim::new(move || wake(), s.fabric, s.sim_settings);
    sim.update_pattern(&s.pattern);
    s.sim = Some(sim);
}

/// Runs agents' tool calls and takes the newest drape frame; true when
/// either changed anything.
fn poll(s: &mut State, now: f64, tx: &mut Tx) -> bool {
    s.now = now;
    let agents = s.run_agent_jobs() | s.step_tweens(tx);
    // Poll starts every frame, so this follows edits, saves and opens made in the last one.
    let title = s.window_title();
    if title != s.shown_title {
        tx.set_title(title.clone());
        s.shown_title = title;
    }
    let Some(sim) = &s.sim else { return agents };
    let frame = sim.frame();
    if Arc::ptr_eq(&frame, &s.frame) {
        return agents;
    }
    // Every new frame moves the cloth in the drape panes (drawn by `gfx`, which
    // Rune's idle check can't see). With none open, only the status line shows
    // the drape, and only when its phase changes.
    let phase = drape_phase(s);
    s.frame = frame;
    s.layout.drapes().next().is_some() || drape_phase(s) != phase || agents
}

fn view(s: &State, cx: &mut Cx<State>) -> El {
    // The window's size first: the toolbar fits itself to it. Unknown until
    // the first layout.
    if let Some(size) = cx.layout_size("window") {
        s.sizes.borrow_mut().insert("window".into(), size);
    }
    let mut overlays = Vec::new();
    let base = col().w_full().h_full().fill(theme::chrome()).motion(motion::QUICK)
        .child(toolbar(s, &mut overlays))
        .child(row().w_full().grow(1.0).min_h(0.0).gap(1.0).fill(theme::line())
            .child(panes::view(s, cx))
            .child(inspector::view(s, &mut overlays)))
        .child(status(s));
    overlays.extend(menu::view(s));
    overlays.extend(commands::palette(s));
    scaled(s, rune_kit::root(base, overlays))
}

/// The interface at the user's size: laid out in a window's worth of points
/// divided by the scale, then drawn that much larger from the top left.
/// Pointer handlers still get their own layout points.
fn scaled(s: &State, ui: El) -> El {
    let k = s.ui_scale();
    let [w, h] = s.size("window");
    let window = el().key("window").w_full().h_full();
    if k == 1.0 {
        return window.child(ui);
    }
    window.child(el().w(w / k).h(h / k).origin(0.0, 0.0).scale(k).child(ui))
}

fn toolbar(s: &State, overlays: &mut Vec<El>) -> El {
    let sewing = s.tool.sewing();
    let mode = ui::segmented("mode", &["Pattern", "Sewing"], Some(usize::from(sewing)), |s, i| {
        if (i == 1) != s.tool.sewing() {
            s.set_tool(if i == 1 { Tool::SelectSeam } else { Tool::Select });
        }
    });
    let mut tools = row().items_center().gap(2.0).padding(3.0).radius(theme::RADIUS + 2.0).fill(theme::chrome());
    // Width in interface points: a larger interface, or a narrow window,
    // drops the file name and shortcut keys, then the title, tool names,
    // Open and Save (their keys and the palette still have them).
    // Before the first layout the width isn't known: assume it's wide.
    let width = s.sizes.borrow().get("window").map_or(f32::INFINITY, |w| w[0]) / s.ui_scale();
    let (compact, tight) = (width < 1280.0, width < 960.0);
    for family in Family::of_mode(sewing) {
        tools = tools.child(family_button(s, family, !tight, !compact, overlays));
    }
    let history = row().items_center().gap(2.0)
        .child(icon_button("undo", &icons::UNDO, "Undo (Ctrl+Z)", s.history.can_undo(), State::undo))
        .child(icon_button("redo", &icons::REDO, "Redo (Ctrl+Shift+Z)", s.history.can_redo(), State::redo));
    let mut bar = row().w_full().h(theme::TOOLBAR_H).items_center().gap(theme::PAD).px(theme::PAD).fill(theme::panel());
    if !tight {
        let mut name = row().items_center().gap(theme::GAP).child(text("clothes3d").font(type_::TITLE).color(theme::ink()));
        if !compact {
            name = name.child(text(s.title()).font(MONO).color(theme::faint()));
        }
        bar = bar.child(name);
    }
    bar = bar.child(mode).child(tools).child(history).child(spacer());
    if !tight {
        bar = bar
            .child(ui::button_tx("open", "Open", |s, tx| commands::run(s, Command::Open, tx)))
            .child(ui::button_tx("save", "Save", |s, tx| commands::run(s, Command::Save, tx)));
    }
    let mut commands = row().key("commands").role("button").label("Commands (Ctrl+K)").h(32.0).px(12.0).gap(8.0).items_center()
        .radius(theme::RADIUS).fill(theme::raised()).hover(theme::raised_hover())
        .on_press(|s: &mut State| {
            s.palette = Palette { open: true, ..Palette::default() };
            s.palette.query.focused = true;
        })
        .child(text("Commands").font(type_::LABEL).color(theme::ink()));
    if !compact {
        commands = commands.child(keycap("Ctrl K", false));
    }
    bar.child(commands)
}

/// A family's button: the tool it shows, and when the family has more than
/// one, a chevron opening a menu of them all.
fn family_button(s: &State, family: &'static Family, name: bool, shortcut: bool, overlays: &mut Vec<El>) -> El {
    let shown = family.shown(s);
    let button = tool_button(s, shown, name, shortcut);
    if family.tools.len() < 2 {
        return button;
    }
    let on = family.tools.contains(&s.tool);
    let ink = if on { theme::on_accent() } else { theme::muted() };
    let open = s.family_menu == Some(family.id);
    let chevron = el().key(&format!("family-{}", family.id)).role("button").label(&format!("{} tools", family.label)).help(&format!("{} tools", family.label))
        .size(16.0, 32.0).items_center().justify_center().radius(theme::RADIUS)
        .fill(if on { theme::accent() } else { theme::with_alpha(theme::chrome(), 0.0) })
        .hover(if on { theme::accent() } else { theme::raised() })
        .on_press(move |s: &mut State| s.family_menu = if s.family_menu == Some(family.id) { None } else { Some(family.id) })
        .child(rune::icon(&icons::CHEVRON, 12.0).color(ink));
    let trigger = row().items_center().gap(0.0).child(button).child(chevron);
    let mut menu = rune_kit::Menu::new(format!("family-menu-{}", family.id)).trigger(trigger).open(open).min_width(200.0)
        .on_close(|s: &mut State| s.family_menu = None)
        .group_label(family.label);
    for &tool in family.tools {
        menu = menu.item(rune_kit::MenuItem::new(tool.label()).icon(icons::tool(tool)).shortcut(tool.shortcut().to_uppercase()).checked(tool == shown)
            .on_select(move |s: &mut State| s.set_tool(tool)));
    }
    menu.build(theme::kit(), overlays)
}

/// A tool: its icon, then its name and shortcut key when there's room.
fn tool_button(s: &State, tool: Tool, name: bool, shortcut: bool) -> El {
    let on = s.tool == tool;
    let (fill, ink) = if on { (theme::accent(), theme::on_accent()) } else { (theme::with_alpha(theme::chrome(), 0.0), theme::ink()) };
    let label = format!("{} ({})", tool.label(), tool.shortcut().to_uppercase());
    let mut b = row().key(&format!("tool-{}", tool.id())).role("button").label(&label).h(32.0).px(if name { 10.0 } else { 8.0 }).gap(7.0).items_center().radius(theme::RADIUS).fill(fill)
        .hover(if on { theme::accent() } else { theme::raised() })
        .help(tool.hint(s))
        .on_press(move |s: &mut State| s.set_tool(tool))
        .child(rune::icon(icons::tool(tool), 18.0).color(ink));
    if name {
        b = b.child(text(tool.label()).font(type_::LABEL).color(ink));
    }
    if shortcut {
        b = b.child(keycap(&tool.shortcut().to_uppercase(), on));
    }
    b
}

/// A key's letter in a small outlined cap.
fn keycap(key: &str, on: bool) -> El {
    let ink = if on { theme::with_alpha(theme::on_accent(), 0.8) } else { theme::faint() };
    row().h(18.0).min_w(18.0).px(4.0).items_center().justify_center().radius(4.0).border(1.0, theme::with_alpha(ink, 0.5))
        .child(text(key).font(MONO_SMALL).color(ink))
}

fn icon_button(key: &str, i: &'static rune::Icon, help: &str, enabled: bool, f: fn(&mut State)) -> El {
    let ink = if enabled { theme::ink() } else { theme::faint() };
    let b = row().key(key).role("button").label(help).help(help).size(32.0, 32.0).items_center().justify_center().radius(theme::RADIUS)
        .child(rune::icon(i, 18.0).color(ink));
    if enabled { b.hover(theme::raised()).on_press(f) } else { b }
}

/// What the drape is doing, as the status line says it.
fn drape_phase(s: &State) -> String {
    let f = &s.frame;
    match () {
        _ if s.sim.is_none() => "off".to_string(),
        _ if s.sim.as_ref().is_some_and(DrapeSim::paused) => "paused".into(),
        _ if f.positions.is_empty() => "meshing…".into(),
        _ if f.aligning => "aligning pieces".into(),
        _ if f.sewing => "sewing".into(),
        _ => match f.settled_after {
            Some(t) => format!("settled after {t:.1} s"),
            None => "settling".into(),
        },
    }
}

fn status(s: &State) -> El {
    let drape = drape_phase(s);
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
        // Keyed by the message, so each new one rises in.
        r = r.child(text(m.clone()).key(&format!("status-{m}")).font(type_::LABEL).color(theme::accent()).truncate()
            .transition(motion::rise()));
    }
    r = r.child(spacer()).child(text(selected).font(MONO_SMALL).color(theme::ink()));
    // The active pattern pane's grid and zoom; snapping; the agent server.
    let id = s.active;
    if matches!(s.layout.get(id).map(|p| p.kind), Some(Kind::Pattern(_))) {
        let zoom = s.plan(id).zoom;
        let (step, _) = s.settings.units.grid_steps(zoom, 8.0);
        r = r.child(text(format!("grid {}", u.format(step))).font(MONO_SMALL).color(theme::faint()))
            .child(status_chip("status-zoom", format!("{:.0}%", zoom * 100.0), "Fit the pattern in view (F)", theme::muted(), move |s| s.ease_fit(id)));
    }
    let snap = if s.settings.snap_grid { format!("snap {}", u.format(s.settings.snap_step)) } else { "snap off".into() };
    r = r.child(status_chip("status-snap", snap, "Snap to grid (G)", if s.settings.snap_grid { theme::ink() } else { theme::faint() }, |s| {
        s.settings.snap_grid = !s.settings.snap_grid;
        s.save_settings();
    }));
    let (agent, ink, help) = match (&s.agent.server, &s.agent.error) {
        (Some(server), _) => ("MCP", theme::muted(), format!("AI agents can connect at {}", server.url())),
        (None, Some(e)) => ("MCP off", theme::warn(), e.clone()),
        (None, None) => return r,
    };
    r.child(status_chip("status-mcp", agent.into(), &help, ink, inspector::toggle_settings))
}

/// A clickable status bar readout.
fn status_chip(key: &str, label: String, help: &str, ink: rune::Color, f: impl Fn(&mut State) + 'static) -> El {
    el().key(key).role("button").label(help).help(help).px(6.0).py(2.0).radius(5.0).hover(theme::raised())
        .on_press(f)
        .child(text(label).font(MONO_SMALL).color(ink))
}

/// The sample with a point selected beside an uneven seam, for looking at
/// the point card and the labels on its edges.
fn point(s: &mut State) {
    s.sim_off = true;
    s.sel.select_point(PointRef { piece: 0, line: None, point: 5 }, false);
}

/// The sample with its first piece selected, for the piece card.
fn piece(s: &mut State) {
    s.sim_off = true;
    s.sel.piece = Some(0);
}

/// The sample with the inspector showing settings.
fn settings(s: &mut State) {
    s.sim_off = true;
    s.settings_for = Some(inspector::subject(&s.sel));
}

/// The sample with its uneven seam's inspector row pointed at.
fn seam_hover(s: &mut State) {
    s.sim_off = true;
    s.seam_hover = Some(1);
}

/// The sample with a notch on its first outline seam (and so its match),
/// the first closed piece's grain line selected, and the Notch tool in
/// hand: notches, the grain card and the check badges.
fn marks(s: &mut State) {
    s.sim_off = true;
    let seam = s.pattern.seams.iter().position(|m| m.spans().iter().all(|sp| sp.line.is_none()));
    if let Some(side) = seam.map(|i| s.pattern.seams[i].spans()[0]) {
        let at = clothes3d_core::sewing::point_at_fraction(&side.polyline(&s.pattern.pieces), 0.4);
        if let Some(pos) = s.pattern.pieces[side.piece].outline_pos_at(at) {
            s.pattern.add_notch(side.piece, pos);
        }
    }
    if let Some(pi) = s.pattern.pieces.iter().position(|p| p.closed) {
        let piece = &mut s.pattern.pieces[pi];
        piece.grain = Some(piece.grain_line().at_angle(20.0));
        s.sel.select_grain(pi);
    }
    s.set_tool(Tool::Notch);
}

/// The first seam with notches inside both its edges, walked with the walk
/// tool: the walk card and the spans on the canvas.
fn walk_scene(s: &mut State) {
    s.sim_off = true;
    let pieces = &s.pattern.pieces;
    let seam = s.pattern.seams.iter().position(|m| m.spans().iter().all(|sp| !sp.interior_notches(pieces).is_empty()));
    s.set_tool(Tool::Walk);
    if let Some(i) = seam {
        let m = s.pattern.seams[i];
        s.walk = Some(walk::Walk { replaces: Some(i), ..walk::Walk::new(m.a, m.b) });
    }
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
            scenes: &[("stress", stress), ("point", point), ("seam-hover", seam_hover), ("piece", piece), ("settings", settings), ("marks", marks), ("walk", walk_scene)],
            ..AppSpec::new("clothes3d", (1440.0, 900.0), State::from_args, view)
        },
        gfx::Gfx::default(),
    );
}

#[cfg(test)]
mod tests;
