//! Everything the app can do, as commands: run from the command palette
//! (Ctrl+K), from keyboard shortcuts, and from the toolbar and inspector.

use rune::tok::type_;
use rune::{El, Key, KeyEvent, TextEdit, Tx, col, el, row, spacer, text};
use rune_kit::TextInput;

use crate::tools::Tool;
use crate::{State, ops, theme};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    Tool(Tool),
    ClosePiece,
    Undo,
    Redo,
    New,
    Open,
    Save,
    SaveAs,
    ExportDxf,
    ExportGltf,
    Fit,
    ToggleMode,
    ToggleGrid,
    ToggleSnapPoints,
    ToggleMatchSnap,
    ToggleLengths,
    ToggleAllowance,
    ToggleUnits,
    Delete,
    ToggleCurve,
    ClearHandles,
    Straighten,
    RotateCw,
    RotateCcw,
    FlipH,
    FlipV,
    Duplicate,
    DuplicateMirrored,
    Unfold,
    UnfoldSymmetric,
    Unlink,
    AddAllowance,
    RemoveAllowance,
    ToggleSimulation,
    ResetDrape,
    ToggleGravity,
    ScaleUp,
    ScaleDown,
    ScaleReset,
    Settings,
}

/// Palette rows: command, label, shortcut. Tools first, the most common use.
pub const COMMANDS: &[(Command, &str, &str)] = &[
    (Command::Tool(Tool::Select), "Select tool", "V"),
    (Command::Tool(Tool::Curve), "Edit curve tool", "E"),
    (Command::Tool(Tool::Draw), "Draw piece tool", "P"),
    (Command::Tool(Tool::AddPoint), "Add point tool", "A"),
    (Command::Tool(Tool::Line), "Internal line tool", "I"),
    (Command::Tool(Tool::Dart), "Dart tool", "T"),
    (Command::Tool(Tool::Notch), "Notch tool", "N"),
    (Command::Tool(Tool::DrillHole), "Drill hole tool", "D"),
    (Command::Tool(Tool::SelectSeam), "Select seam tool", "V"),
    (Command::Tool(Tool::Sew), "Free sewing tool", "S"),
    (Command::Tool(Tool::SewMany), "M:N sewing tool", "M"),
    (Command::Tool(Tool::Walk), "Walk edges notch by notch", "W"),
    (Command::ToggleMode, "Switch pattern / sewing mode", "Tab"),
    (Command::ClosePiece, "Close piece or line being drawn", "Enter"),
    (Command::Undo, "Undo", "Ctrl+Z"),
    (Command::Redo, "Redo", "Ctrl+Shift+Z"),
    (Command::New, "New pattern", ""),
    (Command::Open, "Open pattern…", "Ctrl+O"),
    (Command::Save, "Save pattern", "Ctrl+S"),
    (Command::SaveAs, "Save pattern as…", "Ctrl+Shift+S"),
    (Command::ExportDxf, "Export DXF (AAMA/ASTM)…", ""),
    (Command::ExportGltf, "Export draped garment for Blender (glTF)…", ""),
    (Command::Fit, "Fit view to pattern", "F"),
    (Command::ToggleGrid, "Toggle grid snapping", "G"),
    (Command::ToggleSnapPoints, "Toggle snap to points", ""),
    (Command::ToggleMatchSnap, "Toggle snap to matching seam length", ""),
    (Command::ToggleLengths, "Toggle segment length labels", "L"),
    (Command::ToggleAllowance, "Toggle seam allowance display", ""),
    (Command::ToggleUnits, "Toggle units (mm / inches)", ""),
    (Command::Delete, "Delete selection", "Del"),
    (Command::ToggleCurve, "Toggle corner / smooth point", "C"),
    (Command::ClearHandles, "Clear point handles", ""),
    (Command::Straighten, "Remove curvature from selected edges", "Shift+C"),
    (Command::RotateCw, "Rotate piece 90° clockwise", "R"),
    (Command::RotateCcw, "Rotate piece 90° counter-clockwise", "Shift+R"),
    (Command::FlipH, "Flip piece horizontally", "H"),
    (Command::FlipV, "Flip piece vertically", "Shift+H"),
    (Command::Duplicate, "Duplicate piece", "Ctrl+D"),
    (Command::DuplicateMirrored, "Duplicate piece mirrored (linked)", "Ctrl+Shift+D"),
    (Command::Unfold, "Unfold piece along selected edges", "U"),
    (Command::UnfoldSymmetric, "Unfold piece symmetric (linked halves)", "Shift+U"),
    (Command::Unlink, "Unlink symmetric piece", ""),
    (Command::AddAllowance, "Add seam allowance around piece", ""),
    (Command::RemoveAllowance, "Remove seam allowance from piece", ""),
    (Command::ToggleSimulation, "Pause / resume drape", "Space"),
    (Command::ResetDrape, "Restart drape", ""),
    (Command::ToggleGravity, "Toggle gravity", ""),
    (Command::ScaleUp, "Make interface larger", "Ctrl+Shift++"),
    (Command::ScaleDown, "Make interface smaller", "Ctrl+Shift+-"),
    (Command::ScaleReset, "Reset interface size", "Ctrl+0"),
    (Command::Settings, "Show settings", "Ctrl+,"),
];

pub fn enabled(s: &State, cmd: Command) -> bool {
    let piece = s.sel.piece.is_some();
    match cmd {
        Command::ClosePiece => s.drawing.is_some(),
        Command::Undo => s.history.can_undo(),
        Command::Redo => s.history.can_redo(),
        Command::Delete => !s.sel.is_empty(),
        Command::ToggleCurve | Command::ClearHandles => !s.sel.points.is_empty(),
        Command::Straighten => !s.sel.segments.is_empty(),
        Command::RotateCw | Command::RotateCcw | Command::FlipH | Command::FlipV | Command::Duplicate | Command::DuplicateMirrored => piece,
        Command::Unfold | Command::UnfoldSymmetric => s.can_unfold(),
        Command::Unlink => s.sel.piece.is_some_and(|pi| s.pattern.is_linked(pi)),
        Command::AddAllowance => s.sel.piece.is_some_and(|pi| s.pattern.pieces[pi].closed),
        Command::RemoveAllowance => s.sel.piece.is_some_and(|pi| s.pattern.pieces[pi].has_allowance()),
        Command::ToggleSimulation | Command::ResetDrape | Command::ToggleGravity => s.sim.is_some(),
        Command::ExportGltf => !s.frame.positions.is_empty(),
        Command::ScaleUp => s.settings.ui_scale < crate::MAX_SCALE - 1e-3,
        Command::ScaleDown => s.settings.ui_scale > crate::MIN_SCALE + 1e-3,
        Command::ScaleReset => s.settings.ui_scale != 1.0,
        _ => true,
    }
}

/// Whether a two-state command is on now, for toggles.
pub fn checked(s: &State, cmd: Command) -> Option<bool> {
    let st = &s.settings;
    match cmd {
        Command::ToggleGrid => Some(st.snap_grid),
        Command::ToggleSnapPoints => Some(st.snap_points),
        Command::ToggleMatchSnap => Some(st.snap_match),
        Command::ToggleLengths => Some(st.show_lengths),
        Command::ToggleAllowance => Some(st.show_allowance),
        Command::ToggleGravity => Some(s.sim_settings.gravity),
        _ => None,
    }
}

pub fn run(s: &mut State, cmd: Command, tx: &mut Tx) {
    if !enabled(s, cmd) {
        return;
    }
    let st = &mut s.settings;
    match cmd {
        Command::Tool(tool) => s.set_tool(tool),
        Command::ToggleMode => s.set_tool(if s.tool.sewing() { Tool::Select } else { Tool::SelectSeam }),
        Command::ClosePiece => {
            s.checkpoint();
            s.finish_drawing(true);
        }
        Command::Undo => s.undo(),
        Command::Redo => s.redo(),
        Command::New => s.new_pattern(),
        Command::Open => ops::open(tx),
        Command::Save => ops::save(s, tx, false),
        Command::SaveAs => ops::save(s, tx, true),
        Command::ExportDxf => ops::export_dxf(s, tx),
        Command::ExportGltf => ops::export_gltf(s, tx),
        Command::Fit => s.ease_fit_all(),
        Command::ToggleGrid => st.snap_grid = !st.snap_grid,
        Command::ToggleSnapPoints => st.snap_points = !st.snap_points,
        Command::ToggleMatchSnap => st.snap_match = !st.snap_match,
        Command::ToggleLengths => st.show_lengths = !st.show_lengths,
        Command::ToggleAllowance => st.show_allowance = !st.show_allowance,
        Command::ToggleUnits => st.toggle_units(),
        Command::Delete => s.delete_selection(),
        Command::ToggleCurve => s.toggle_kind(),
        Command::ClearHandles => s.clear_handles(),
        Command::Straighten => s.straighten(),
        Command::RotateCw => s.rotate(-90.0),
        Command::RotateCcw => s.rotate(90.0),
        Command::FlipH => s.flip(true),
        Command::FlipV => s.flip(false),
        Command::Duplicate => s.duplicate(false),
        Command::DuplicateMirrored => s.duplicate(true),
        Command::Unfold => s.unfold(false),
        Command::UnfoldSymmetric => s.unfold(true),
        Command::Unlink => s.unlink(),
        Command::AddAllowance => {
            let w = s.settings.seam_allowance;
            s.set_allowance(s.sel.piece.unwrap(), w);
        }
        Command::RemoveAllowance => s.set_allowance(s.sel.piece.unwrap(), 0.0),
        Command::ToggleSimulation => {
            if let Some(sim) = &mut s.sim {
                sim.set_paused(!sim.paused());
            }
        }
        Command::ResetDrape => {
            if let Some(sim) = &mut s.sim {
                sim.reset();
            }
        }
        Command::ToggleGravity => {
            s.sim_settings.gravity = !s.sim_settings.gravity;
            if let Some(sim) = &mut s.sim {
                sim.set_settings(s.sim_settings);
            }
        }
        Command::ScaleUp => {
            let k = st.ui_scale + crate::SCALE_STEP;
            s.set_scale(k);
        }
        Command::ScaleDown => {
            let k = st.ui_scale - crate::SCALE_STEP;
            s.set_scale(k);
        }
        Command::ScaleReset => s.set_scale(1.0),
        Command::Settings => crate::inspector::toggle_settings(s),
    }
    if checked(s, cmd).is_some() || cmd == Command::ToggleUnits {
        s.save_settings();
    }
}

/// The command a key chord runs, outside text fields.
fn shortcut(s: &State, e: &KeyEvent) -> Option<Command> {
    let m = e.mods;
    let cmd = |c: char| e.is_command(c);
    if m.cmd {
        return match () {
            _ if cmd('z') && m.shift => Some(Command::Redo),
            _ if cmd('z') => Some(Command::Undo),
            _ if cmd('y') => Some(Command::Redo),
            _ if cmd('o') => Some(Command::Open),
            _ if cmd('s') && m.shift => Some(Command::SaveAs),
            _ if cmd('s') => Some(Command::Save),
            _ if cmd('d') && m.shift => Some(Command::DuplicateMirrored),
            _ if cmd('d') => Some(Command::Duplicate),
            // Shift or not: Ctrl+Shift+= arrives as '+' and Ctrl+Shift+- as '_'.
            _ if cmd('+') || cmd('=') => Some(Command::ScaleUp),
            _ if cmd('-') || cmd('_') => Some(Command::ScaleDown),
            _ if cmd('0') => Some(Command::ScaleReset),
            _ if cmd(',') => Some(Command::Settings),
            _ => None,
        };
    }
    if m.alt || m.ctrl {
        return None;
    }
    match &e.key {
        Key::Delete | Key::Backspace => Some(Command::Delete),
        Key::Tab => Some(Command::ToggleMode),
        Key::Text(t) if t == " " => Some(Command::ToggleSimulation),
        Key::Text(t) => {
            let shift = m.shift || t.chars().any(char::is_uppercase);
            Some(match (t.to_lowercase().as_str(), shift) {
                ("v", _) => Command::Tool(if s.tool.sewing() { Tool::SelectSeam } else { Tool::Select }),
                ("c", true) => Command::Straighten,
                ("c", false) => Command::ToggleCurve,
                ("r", false) => Command::RotateCw,
                ("r", true) => Command::RotateCcw,
                ("h", false) => Command::FlipH,
                ("h", true) => Command::FlipV,
                ("u", false) => Command::Unfold,
                ("u", true) => Command::UnfoldSymmetric,
                ("f", _) => Command::Fit,
                ("g", _) => Command::ToggleGrid,
                ("l", _) => Command::ToggleLengths,
                (k, _) => Command::Tool(Tool::PATTERN.into_iter().chain(Tool::SEWING).find(|t| t.shortcut() == k)?),
            })
        }
        _ => None,
    }
}

/// The window's keys, when no text field has focus.
pub fn on_key(s: &mut State, e: &KeyEvent, tx: &mut Tx) -> bool {
    if e.is_command('k') || (e.is_command('p') && e.mods.shift) {
        open_palette(s);
        return true;
    }
    // A length being typed: digits, a decimal point, units and fractions.
    if s.takes_length() && !e.mods.cmd {
        match &e.key {
            Key::Text(t) if typed_char(&s.typed, t) => {
                s.typed.push_str(t);
                return true;
            }
            Key::Backspace if !s.typed.is_empty() => {
                s.typed.pop();
                return true;
            }
            Key::Enter if !s.typed.is_empty() => {
                s.apply_typed();
                return true;
            }
            Key::Escape if !s.typed.is_empty() => {
                s.typed.clear();
                return true;
            }
            _ => {}
        }
    }
    match &e.key {
        Key::Escape => {
            if s.drawing.is_some() {
                s.finish_drawing(false);
            } else if s.dart.is_some() {
                s.dart = None;
            } else if !matches!(s.sew, crate::sew::SewState::Idle) || !s.sew_many.is_empty() || s.walk.is_some() {
                s.sew = Default::default();
                s.sew_many = Default::default();
                s.walk = None;
            } else {
                s.sel.clear();
            }
            return true;
        }
        Key::Enter if s.drawing.is_some() => {
            s.checkpoint();
            s.finish_drawing(s.tool == Tool::Draw);
            s.drop_unchanged_checkpoint();
            return true;
        }
        Key::Enter if s.tool == Tool::Walk && s.walk.is_some() => {
            crate::walk::sew(s);
            return true;
        }
        Key::Enter if s.tool == Tool::SewMany => {
            crate::sew::many_next(s);
            return true;
        }
        Key::Backspace if s.tool == Tool::SewMany && !s.sew_many.is_empty() => {
            crate::sew::many_back(s);
            return true;
        }
        _ => {}
    }
    if let Some(d) = arrow(&e.key)
        && matches!(s.tool, Tool::Select | Tool::Curve)
        && s.drag.is_none()
        && !e.mods.cmd
    {
        // One grid step (or the unit's nudge step without snapping); Shift for the fine step.
        let (normal, fine) = s.settings.units.nudge_steps();
        let step = if e.mods.shift { fine } else if s.settings.snap_grid { s.settings.snap_step } else { normal };
        s.nudge(d * step);
        return true;
    }
    match shortcut(s, e) {
        Some(c) => {
            run(s, c, tx);
            true
        }
        None => false,
    }
}

fn arrow(k: &Key) -> Option<clothes3d_core::model::Vec2> {
    let v = clothes3d_core::model::Vec2::new;
    match k {
        Key::Left => Some(v(-1.0, 0.0)),
        Key::Right => Some(v(1.0, 0.0)),
        Key::Up => Some(v(0.0, 1.0)),
        Key::Down => Some(v(0.0, -1.0)),
        _ => None,
    }
}

/// Whether `t` continues a typed length: digits and a decimal point to
/// start, then fractions (`1 1/2`) and an inch mark too.
fn typed_char(typed: &str, t: &str) -> bool {
    let starts = |c: char| c.is_ascii_digit() || c == '.';
    let more = |c: char| starts(c) || matches!(c, ' ' | '/' | '"');
    !t.is_empty() && if typed.is_empty() { t.chars().all(starts) } else { t.chars().all(more) }
}

/// The command palette's state.
#[derive(Default)]
pub struct Palette {
    pub open: bool,
    pub query: TextEdit,
    pub index: usize,
}

pub fn open_palette(s: &mut State) {
    s.palette = Palette { open: true, query: TextEdit::default(), index: 0 };
    s.palette.query.focused = true;
}

/// Commands matching the palette's query: every word somewhere in the label.
fn matches(s: &State) -> Vec<usize> {
    let q = s.palette.query.text.to_lowercase();
    let words: Vec<&str> = q.split_whitespace().collect();
    (0..COMMANDS.len())
        .filter(|&i| {
            let label = COMMANDS[i].1.to_lowercase();
            words.iter().all(|w| label.contains(w))
        })
        .collect()
}

fn palette_key(s: &mut State, e: &KeyEvent, tx: &mut Tx) -> bool {
    let n = matches(s).len();
    match e.key {
        Key::Down if n > 0 => s.palette.index = (s.palette.index + 1) % n,
        Key::Up if n > 0 => s.palette.index = (s.palette.index + n - 1) % n,
        Key::Enter => {
            let pick = matches(s).get(s.palette.index).copied();
            close_palette(s, tx);
            if let Some(i) = pick {
                run(s, COMMANDS[i].0, tx);
            }
        }
        Key::Escape => close_palette(s, tx),
        _ => return false,
    }
    true
}

fn close_palette(s: &mut State, tx: &mut Tx) {
    s.palette.open = false;
    s.palette.query.focused = false;
    tx.blur();
}

/// The palette, over everything: a search field and the matching commands
/// with their shortcuts; disabled ones are faint.
pub fn palette(s: &State) -> Option<El> {
    if !s.palette.open {
        return None;
    }
    let k = theme::kit();
    let found = matches(s);
    let index = s.palette.index.min(found.len().saturating_sub(1));
    let input = TextInput::new(&s.palette.query)
        .placeholder("Type a command")
        .leading_icon(&rune_kit::glyphs::SEARCH)
        .width(Some(560.0 - 2.0 * theme::PAD))
        .on_edit(|s: &mut State| &mut s.palette.query)
        .on_change(|s: &mut State, _| s.palette.index = 0)
        .on_key(palette_key)
        .build(k)
        .key("palette-query");
    let mut list = col().w_full().gap(2.0);
    for (row_i, &i) in found.iter().enumerate().take(12) {
        let (cmd, label, keys) = COMMANDS[i];
        let on = enabled(s, cmd);
        let ink = if on { theme::ink() } else { theme::faint() };
        let mut r = row().key(&format!("cmd-{i}")).role("button").label(label).w_full().h(theme::ROW_H).items_center().gap(theme::GAP).px(theme::PAD).radius(6.0)
            .child(text(label).font(type_::BODY).color(ink));
        if let Some(c) = checked(s, cmd) {
            r = r.child(text(if c { "on" } else { "off" }).font(type_::LABEL).color(if c { theme::accent() } else { theme::faint() }));
        }
        r = r.child(spacer()).child(text(keys).font(crate::MONO).color(theme::faint()));
        if row_i == index {
            r = r.fill(theme::raised_hover());
        }
        list = list.child(r.hover(theme::raised()).on_press_tx(move |s: &mut State, tx| {
            close_palette(s, tx);
            run(s, cmd, tx);
        }));
    }
    if found.is_empty() {
        list = list.child(el().padding(theme::PAD).child(text("No command matches").font(type_::BODY).color(theme::muted())));
    }
    let card = col().key("palette").w(560.0).padding(theme::PAD).gap(theme::GAP).radius(12.0).fill(theme::panel())
        .border(1.0, theme::line_strong())
        .child(input)
        .child(list);
    // A scrim that closes the palette, with the card near the top.
    Some(
        col().key("palette-scrim").absolute(0.0, 0.0).w_full().h_full().items_center().pt(96.0).fill(theme::with_alpha(theme::chrome(), 0.55))
            .transition(crate::motion::fade())
            .on_press_tx(close_palette)
            .child(card.transition(crate::motion::drop_in()).on_press(|_: &mut State| {})),
    )
}
