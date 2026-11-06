//! Small building blocks for the inspector and toolbars, on rune-kit's
//! components: labelled rows, section headers, buttons, segmented choices,
//! switches, and value fields you click to type into.

use rune::tok::type_;
use rune::{Color, El, TextEdit, Tx, col, el, row, spacer, text};
use rune_kit::{Button, ButtonVariant, ControlSize, SegmentedControl, Switch, TextInput};

use crate::{MONO, State, theme};

/// The value field being typed into: which one, and its draft.
#[derive(Default)]
pub struct FieldEdit {
    pub key: Option<String>,
    pub edit: TextEdit,
}

pub fn title(t: impl Into<String>) -> El {
    text(t.into()).font(type_::TITLE).color(theme::ink())
}

pub fn subtitle(t: impl Into<String>) -> El {
    text(t.into()).font(type_::BODY).color(theme::muted())
}

pub fn note(t: impl Into<String>) -> El {
    text(t.into()).font(type_::LABEL).color(theme::muted()).wrap()
}

/// A small caps section header with an optional count.
pub fn section(name: &str, count: Option<String>) -> El {
    let mut r = row().w_full().items_center().gap(theme::GAP).pt(theme::PAD + 2.0).pb(2.0)
        .child(text(name).font(type_::LABEL).color(theme::faint()));
    if let Some(c) = count {
        r = r.child(text(c).font(type_::LABEL).color(theme::faint()));
    }
    r
}

/// A label in the label column, its value just right of it.
pub fn prop(label: &str, value: El) -> El {
    row().w_full().min_h(theme::ROW_H).items_center().gap(theme::GAP)
        .child(text(label).font(type_::BODY).color(theme::muted()).w(theme::LABEL_W).truncate())
        .child(value)
}

/// Read-only value text.
pub fn value(t: impl Into<String>) -> El {
    text(t.into()).font(MONO).color(theme::ink())
}

pub fn colored(t: impl Into<String>, c: Color) -> El {
    text(t.into()).font(MONO).color(c)
}

pub fn hstack(items: impl IntoIterator<Item = El>) -> El {
    let mut r = row().items_center().gap(6.0);
    for e in items {
        r = r.child(e);
    }
    r
}

pub fn button(key: &str, label: &str, f: impl Fn(&mut State) + 'static) -> El {
    Button::new(label).control_size(ControlSize::Small).on_press(f).build(theme::kit()).key(key)
}

pub fn button_tx(key: &str, label: &str, f: impl Fn(&mut State, &mut Tx) + 'static) -> El {
    Button::new(label).control_size(ControlSize::Small).on_press_tx(f).build(theme::kit()).key(key)
}

/// A button that can be off, with a tooltip.
pub fn action(key: &str, label: &str, on: bool, help: &str, f: impl Fn(&mut State) + 'static) -> El {
    Button::new(label).control_size(ControlSize::Small).disabled(!on).help(help).on_press(f).build(theme::kit()).key(key)
}

pub fn primary(key: &str, label: &str, f: impl Fn(&mut State) + 'static) -> El {
    Button::new(label).variant(ButtonVariant::Submit).control_size(ControlSize::Small).on_press(f).build(theme::kit()).key(key)
}

/// A quiet text button, for links such as Unlink or Reset.
pub fn link(key: &str, label: &str, f: impl Fn(&mut State) + 'static) -> El {
    Button::new(label).variant(ButtonVariant::Ghost).control_size(ControlSize::Small).on_press(f).build(theme::kit()).key(key)
}

pub fn segmented(key: &str, labels: &[&str], chosen: Option<usize>, f: impl Fn(&mut State, usize) + Clone + 'static) -> El {
    SegmentedControl::new(labels, chosen)
        .fit()
        .on_pick(move |s: &mut State, i, _: &mut Tx| f(s, i))
        .build(theme::kit())
        .key(key)
}

pub fn switch(key: &str, label: &str, on: bool, f: impl Fn(&mut State) + 'static) -> El {
    let toggle = Switch::new(on).label(label).hide_label().control_size(ControlSize::Small).on_toggle(f).build(theme::kit()).key(key);
    row().w_full().min_h(theme::ROW_H).items_center().gap(theme::GAP)
        .child(text(label).font(type_::BODY).color(theme::ink()))
        .child(spacer())
        .child(toggle)
}

/// A colored pill with a seam's number or tag.
pub fn pill(t: impl Into<String>, c: Color) -> El {
    el().px(6.0).py(2.0).radius(9.0).fill(theme::with_alpha(c, 0.22)).border(1.0, c)
        .child(text(t.into()).font(type_::LABEL).color(theme::ink()))
}

/// A field showing `shown`; a click turns it into a text input holding
/// `raw`, and Enter hands the typed text to `apply` (Esc or clicking away
/// cancels).
pub fn field(s: &State, key: &str, shown: String, raw: String, width: f32, apply: impl Fn(&mut State, &str) + 'static) -> El {
    if editing(s, key) {
        return TextInput::new(&s.field.edit)
            .width(Some(width))
            .height(26.0)
            .text_style(MONO)
            .on_edit(|s: &mut State| &mut s.field.edit)
            .on_submit(move |s: &mut State, tx: &mut Tx| {
                let typed = std::mem::take(&mut s.field.edit.text);
                s.field.key = None;
                tx.blur();
                apply(s, typed.trim());
            })
            .on_key(|s: &mut State, e: &rune::KeyEvent, tx: &mut Tx| {
                if e.key != rune::Key::Escape {
                    return false;
                }
                s.field.key = None;
                tx.blur();
                true
            })
            .build(theme::kit())
            .key(key);
    }
    let key_owned = key.to_string();
    el().key(key).role("button").label(&shown).w(width).h(26.0).px(10.0).radius(6.0).items_center()
        .fill(theme::raised()).border(1.0, theme::line()).hover(theme::raised_hover())
        .on_press(move |s: &mut State| start_edit(s, &key_owned, &raw))
        .child(text(shown).font(MONO).color(theme::ink()).truncate())
}

/// Starts typing into field `key`, holding `raw` all selected.
pub fn start_edit(s: &mut State, key: &str, raw: &str) {
    let mut edit = TextEdit::new(raw.to_string());
    (edit.anchor, edit.focus, edit.focused) = (0, raw.len(), true);
    s.field = FieldEdit { key: Some(key.to_string()), edit };
}

/// Whether field `key` is being typed into.
pub fn editing(s: &State, key: &str) -> bool {
    s.field.key.as_deref() == Some(key) && s.field.edit.focused
}

/// A length field in the user's units.
pub fn length(s: &State, key: &str, mm: f64, apply: impl Fn(&mut State, f64) + 'static) -> El {
    let u = s.settings.lengths();
    field(s, key, u.format(mm), u.number(mm), 112.0, move |s, t| match s.settings.units.parse(t) {
        Some(v) => apply(s, v),
        None => s.message(format!("Not a length: {t}")),
    })
}

/// A plain number field with a suffix (degrees, counts).
pub fn number(s: &State, key: &str, v: f64, suffix: &str, apply: impl Fn(&mut State, f64) + 'static) -> El {
    let shown = format!("{}{suffix}", trim(v));
    field(s, key, shown, trim(v), 64.0, move |s, t| match t.trim_end_matches(|c: char| !c.is_ascii_digit()).parse::<f64>() {
        Ok(v) => apply(s, v),
        Err(_) => s.message(format!("Not a number: {t}")),
    })
}

fn trim(v: f64) -> String {
    let t = format!("{v:.2}");
    t.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// A text field (a piece's name).
pub fn text_field(s: &State, key: &str, current: &str, apply: impl Fn(&mut State, &str) + 'static) -> El {
    field(s, key, current.to_string(), current.to_string(), 200.0, apply)
}

/// A card: breadcrumbs over a column of rows.
pub fn card(crumbs: Vec<El>, body: Vec<El>) -> El {
    let mut c = col().w_full().gap(2.0);
    let mut trail = row().items_center().gap(4.0).pb(theme::GAP);
    for (i, crumb) in crumbs.into_iter().enumerate() {
        if i > 0 {
            trail = trail.child(text("›").font(type_::LABEL).color(theme::faint()));
        }
        trail = trail.child(crumb);
    }
    c = c.child(trail);
    for b in body {
        c = c.child(b);
    }
    c
}

/// A breadcrumb: a quiet link back up the selection.
pub fn crumb(key: &str, label: &str, f: impl Fn(&mut State) + 'static) -> El {
    el().key(key).role("link").label(label).px(4.0).py(2.0).radius(4.0).hover(theme::raised()).on_press(f)
        .child(text(label).font(type_::LABEL).color(theme::muted()))
}

pub fn here(label: &str) -> El {
    text(label).font(type_::LABEL).color(theme::ink())
}
