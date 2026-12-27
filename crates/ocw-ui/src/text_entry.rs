//! Typing into the menu's text fields in both apps (spec 3.2.1 *Text
//! fields*): the place search, Ride → Join's link and fingerprint, the
//! imported GPX route's name, the ANT+ network key and the sign-in code.
//! Each field keeps its own text and end handling (`places`, `join`,
//! `gpx_preview`, `key_entry`, `code_entry`); this is what they share:
//!
//! - **In-place letters** ([`ocw_client::menu::inplace`]): the text is
//!   edited right in its row, the cursor letter highlighted (the renderer's
//!   `RowMark::cursor`) and a one-line hint under the rows. ↑ / ↓ (keys,
//!   d-pad, left stick; held: faster and faster) turn the cursor letter
//!   through the field's alphabet, → confirms it and moves on, ← moves
//!   back (on the empty slot after the text: deletes), Y / Caps Lock turn
//!   its case, A / Enter submit, B / Esc leave, X / Tab leave into the
//!   rows under the field (the search's results). A keyboard still types
//!   its characters, Backspace, Delete, Home, End and Ctrl+V as usual, and
//!   its ← / → move the cursor as in any text field (no space or delete on
//!   the empty slot: it has Space and Backspace).
//! - **Never stuck.** While a field is typed into, a tap on another row,
//!   on *Back* or a right click leaves the field (its text kept, as Enter)
//!   and the menu takes the tap; Esc and the pad's B leave it (the first
//!   press: the next one goes back).
//! - **The phone's keyboard.** The browser ride app's page has a text
//!   input (`index.html`, the text bar) that a touch on a text field's row
//!   focuses in the touch's own handler – iOS and Android raise their
//!   keyboard only then – using [`TextRows`] (`window.ocw.menu()`); what is
//!   typed there comes as key events. [`TextEntry::phone_keyboard`] says
//!   such a page is there. Without it (the desktop app on a touch screen,
//!   the workshop app), a touch on a field shows four arrows, *Aa* and *OK*
//!   under it ([`TextEntry::touch_arrows`]).

use bevy::input::gamepad::{Gamepad, GamepadButton};
use bevy::input::keyboard::{Key, KeyboardInput};
use bevy::prelude::*;
use ocw_client::menu::inplace::{self, LetterRepeat, Letters};
use ocw_client::menu::join::TextField;
use ocw_client::menu::model::Action;
use ocw_render::menu::{GridCell, MenuGrid, MenuPointer, MenuPointerEvent, MenuView, RowMark};

use crate::join::FieldEnd;

/// What the last menu input came from (a touch without the phone keyboard
/// gets the on-screen arrows).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Source {
    #[default]
    Keyboard,
    Pointer,
    Pad,
}

/// The shared typing state.
#[derive(Resource, Debug, Default)]
pub struct TextEntry {
    /// The last menu input's source.
    pub source: Source,
    /// The page raises the phone's keyboard for a text field (the browser
    /// ride app's text bar): a touch gets no on-screen arrows.
    pub phone_keyboard: bool,
    /// The field was chosen by touch without the phone keyboard: the menu
    /// shows ↑ ↓ ← → *Aa* *OK* under it ([`TOUCH_KEYS`]).
    pub touch_arrows: bool,
    repeat: LetterRepeat,
    was_typing: bool,
    /// The field ended with a key last frame: the menu skips this frame's
    /// keys (a scripted or forwarded key reaches the held-key state a frame
    /// late; its Enter would start the field again).
    swallow: bool,
}

/// The on-screen keys under a field typed by touch without a keyboard.
pub const TOUCH_KEYS: [&str; 6] = ["↑", "↓", "←", "→", "Aa", "OK"];

/// The items of the open page that are text fields (indices into
/// `MenuView::items`): the browser's page focuses its text input on a
/// touch there.
#[derive(Resource, Debug, Default, Clone, PartialEq, Eq)]
pub struct TextRows(pub Vec<usize>);

/// What kind of text a field takes (the phone keyboard's layout).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FieldKind {
    /// A place name: the keyboard's Enter is *Search*.
    Search,
    /// A link (`inputmode=url`).
    Url,
    /// A name.
    Text,
    /// A code or a key: no suggestions.
    Code,
}

impl FieldKind {
    pub fn as_str(self) -> &'static str {
        match self {
            FieldKind::Search => "search",
            FieldKind::Url => "url",
            FieldKind::Text => "text",
            FieldKind::Code => "code",
        }
    }
}

/// The field being typed into.
#[derive(Debug, Clone, PartialEq)]
pub struct Active {
    pub label: &'static str,
    /// The text as its row shows it (a key masked but the cursor letter).
    pub shown: String,
    /// The cursor letter's place in `shown` (characters).
    pub cursor: usize,
    pub kind: FieldKind,
    /// The letters ↑ / ↓ turn through and the capitals rule.
    pub letters: Letters,
    /// What the text finds so far (the place search's first results).
    pub suggestions: Vec<String>,
}

/// The field typed into now, if any.
pub fn active(world: &World) -> Option<Active> {
    use ocw_client::menu::join::Field;
    let a = |label, f: &TextField, kind, letters| {
        let (shown, cursor) = f.shown_at(true, "");
        Some(Active {
            label,
            shown,
            cursor: cursor.unwrap_or(0),
            kind,
            letters,
            suggestions: Vec::new(),
        })
    };
    if let Some(p) = world
        .get_resource::<crate::places::PlacesMenu>()
        .filter(|p| p.typing)
    {
        let mut out = a(
            ocw_client::menu::places::SEARCH,
            &p.field,
            FieldKind::Search,
            Letters::Words,
        );
        if let Some(o) = &mut out {
            o.suggestions = p.results.iter().take(4).map(|r| r.name.clone()).collect();
        }
        return out;
    }
    if let Some(u) = world.get_resource::<crate::join::JoinUi>()
        && let Some(f) = u.info.typing
    {
        return match f {
            Field::Link => a("Link", &u.info.link, FieldKind::Url, Letters::Lower),
            Field::Fingerprint => a(
                "Fingerprint",
                &u.info.fingerprint,
                FieldKind::Code,
                Letters::HexLower,
            ),
        };
    }
    if let Some(m) = world
        .get_resource::<crate::gpx_preview::GpxPreviewMenu>()
        .filter(|m| m.typing())
    {
        return a("Route name", &m.field, FieldKind::Text, Letters::Words);
    }
    if let Some(k) = world
        .get_resource::<crate::key_entry::KeyEntry>()
        .filter(|k| k.typing)
    {
        let (shown, cursor) = k.shown_at(16);
        return Some(Active {
            label: "ANT+ network key",
            shown,
            cursor,
            kind: FieldKind::Code,
            letters: Letters::HexUpper,
            suggestions: Vec::new(),
        });
    }
    if let Some(c) = world
        .get_resource::<crate::code_entry::CodeEntry>()
        .filter(|c| c.typing)
    {
        return a("Sign-in code", &c.field, FieldKind::Code, Letters::Upper);
    }
    None
}

/// Whether a text field of the menu is typed into.
pub fn typing(world: &World) -> bool {
    active(world).is_some()
}

pub(crate) fn build(app: &mut App) {
    app.init_resource::<TextEntry>().init_resource::<TextRows>();
}

/// Each frame before the fields read their input: a field that just
/// started gets the on-screen arrows when it was chosen by touch without
/// the phone keyboard, and a fresh letter repeat; a field that ended drops
/// them. Then the frame's input source is noted.
pub fn observe(world: &mut World) {
    let now = typing(world);
    let touch = world
        .get_resource::<ocw_render::menu::MenuTouch>()
        .is_some_and(|t| t.0);
    let source = frame_source(world);
    let Some(mut e) = world.get_resource_mut::<TextEntry>() else {
        return;
    };
    if now && !e.was_typing {
        e.touch_arrows = e.source == Source::Pointer && touch && !e.phone_keyboard;
        e.repeat.reset();
    }
    if !now {
        e.touch_arrows = false;
    }
    e.was_typing = now;
    if let Some(s) = source {
        e.source = s;
    }
}

/// Where this frame's menu input comes from, if there is any.
fn frame_source(world: &mut World) -> Option<Source> {
    let pad = {
        let mut q = world.query::<&Gamepad>();
        q.iter(world).any(|p| p.get_just_pressed().next().is_some())
    };
    if pad {
        return Some(Source::Pad);
    }
    let pointer = world.get_resource::<MenuPointer>().is_some_and(|p| {
        p.0.iter()
            .any(|e| !matches!(e, MenuPointerEvent::Hover(_) | MenuPointerEvent::Aim(_)))
    });
    if pointer {
        return Some(Source::Pointer);
    }
    world
        .get_resource::<ButtonInput<KeyCode>>()
        .is_some_and(|k| k.get_just_pressed().next().is_some())
        .then_some(Source::Keyboard)
}

/// One frame's input for the field being typed into ([`frame`] →
/// [`Frame::edit`] → [`finish`]).
pub struct Frame {
    typed: Vec<KeyboardInput>,
    pads: Vec<GamepadButton>,
    /// The pad's confirm and back buttons (`controls.pad_confirm`).
    confirm: GamepadButton,
    cancel: GamepadButton,
    ctrl: bool,
    pointer: Vec<MenuPointerEvent>,
    letters: Letters,
    /// This frame's letter steps from ↑ / ↓ (+ up), with their repeat.
    steps: i32,
    touch_arrows: bool,
    /// The field was left by a tap: the menu takes this frame's input.
    pass: bool,
    /// X / Tab: the field was left for the rows under it.
    jump: bool,
    ended: bool,
}

/// This frame's keys `typed` (read by the field's own cursor), pad
/// buttons, menu taps and the letter steps of a held ↑ / ↓.
pub fn frame(world: &mut World, typed: Vec<KeyboardInput>) -> Frame {
    let swap = world
        .get_resource::<crate::settings::UserSettings>()
        .is_some_and(|u| u.value("controls.pad_confirm").to_string() == "east");
    let (confirm, cancel) = if swap {
        (GamepadButton::East, GamepadButton::South)
    } else {
        (GamepadButton::South, GamepadButton::East)
    };
    // ↑ / ↓: held on the keyboard, the d-pad or the left stick (with the
    // repeat), or tapped (a key event without a held key: the page's text
    // bar, `key.tap`).
    let pressed = {
        use ocw_client::menu::controls::{Pressed, dir, gamepad};
        let keys = world
            .get_resource::<ButtonInput<KeyCode>>()
            .map(|k| Pressed {
                held: dir(k.pressed(KeyCode::ArrowUp), k.pressed(KeyCode::ArrowDown)),
                ..Default::default()
            });
        let mut q = world.query::<&Gamepad>();
        q.iter(world).fold(keys.unwrap_or_default(), |p, pad| {
            p.merge(gamepad(crate::controls::pad_state(pad, swap)))
        })
    };
    let key_tap = typed
        .iter()
        .filter(|e| e.state.is_pressed() && !e.repeat)
        .map(|e| match named(e) {
            Some(Key::ArrowUp) => -1,
            Some(Key::ArrowDown) => 1,
            _ => 0,
        })
        .sum::<i32>()
        .signum();
    let dt = world
        .get_resource::<Time>()
        .map_or(0.0, |t| t.delta_secs_f64());
    let letters = active(world).map(|a| a.letters).unwrap_or_default();
    let (steps, touch_arrows) = world
        .get_resource_mut::<TextEntry>()
        .map(|mut e| {
            let tapped = (pressed.tapped + key_tap).signum();
            // The menu's −1 is up; a letter's +1 is up.
            (-e.repeat.update(pressed.held, tapped, dt), e.touch_arrows)
        })
        .unwrap_or_default();
    Frame {
        typed,
        pads: crate::join::pads_pressed(world),
        confirm,
        cancel,
        ctrl: crate::join::ctrl_held(world),
        pointer: world
            .get_resource::<MenuPointer>()
            .map(|p| p.0.clone())
            .unwrap_or_default(),
        letters,
        steps,
        touch_arrows,
        pass: false,
        jump: false,
        ended: false,
    }
}

/// The name of an arrow, Enter, Backspace, Tab, Esc or Caps Lock key (by
/// its logical key, else its key code: the page's text bar and `key.tap`
/// send some without one).
fn named(e: &KeyboardInput) -> Option<Key> {
    let by_code = match e.key_code {
        KeyCode::ArrowUp => Some(Key::ArrowUp),
        KeyCode::ArrowDown => Some(Key::ArrowDown),
        KeyCode::ArrowLeft => Some(Key::ArrowLeft),
        KeyCode::ArrowRight => Some(Key::ArrowRight),
        KeyCode::Enter | KeyCode::NumpadEnter => Some(Key::Enter),
        KeyCode::Backspace => Some(Key::Backspace),
        KeyCode::Tab => Some(Key::Tab),
        KeyCode::Escape => Some(Key::Escape),
        KeyCode::Delete => Some(Key::Delete),
        KeyCode::Home => Some(Key::Home),
        KeyCode::End => Some(Key::End),
        KeyCode::CapsLock => Some(Key::CapsLock),
        _ => None,
    };
    match &e.logical_key {
        k @ (Key::ArrowUp
        | Key::ArrowDown
        | Key::ArrowLeft
        | Key::ArrowRight
        | Key::Enter
        | Key::Backspace
        | Key::Tab
        | Key::Escape
        | Key::Delete
        | Key::Home
        | Key::End
        | Key::CapsLock) => Some(k.clone()),
        Key::Character(_) | Key::Space | Key::Paste => None,
        _ => by_code,
    }
}

impl Frame {
    /// Applies the frame to the field `f`: returns whether a paste was
    /// asked for (Ctrl+V / ⌘V) and how the typing ended, if it did.
    pub fn edit(&mut self, f: &mut TextField) -> (bool, Option<FieldEnd>) {
        let r = self.edit_inner(f);
        self.ended = r.1.is_some();
        r
    }

    fn edit_inner(&mut self, f: &mut TextField) -> (bool, Option<FieldEnd>) {
        let l = self.letters;
        // Taps: on the on-screen arrows they are keys; elsewhere (another
        // row, Back) they leave the field and the menu takes them.
        for e in std::mem::take(&mut self.pointer) {
            match e {
                MenuPointerEvent::Hover(_)
                | MenuPointerEvent::Aim(_)
                | MenuPointerEvent::Swipe(_) => {}
                // Back over the on-screen arrows: leaves the field only.
                MenuPointerEvent::Back if self.touch_arrows => {
                    return (false, Some(FieldEnd::Enter));
                }
                MenuPointerEvent::Click(i) if self.touch_arrows => match i {
                    0 => inplace::cycle(f, l, 1, 1),
                    1 => inplace::cycle(f, l, -1, 1),
                    2 => inplace::back(f),
                    3 => inplace::next(f),
                    4 => inplace::toggle_case(f, l),
                    5 => return (false, Some(FieldEnd::Enter)),
                    _ => {}
                },
                _ => {
                    self.pass = true;
                    return (false, Some(FieldEnd::Enter));
                }
            }
        }
        // ↑ / ↓ (with their repeat) first: a tap and → in one frame type
        // the letter, then move on.
        if self.steps != 0 {
            inplace::cycle(f, l, self.steps.signum(), self.steps.unsigned_abs());
        }
        let mut paste = false;
        for e in self.typed.iter().filter(|e| e.state.is_pressed()) {
            match named(e) {
                Some(Key::ArrowUp | Key::ArrowDown) => {}
                // A keyboard's ← / → move the cursor as in any text field
                // (it has Backspace and Space for the slot's delete and
                // space).
                Some(Key::ArrowLeft) => f.left(),
                Some(Key::ArrowRight) => f.right(),
                Some(Key::CapsLock) => inplace::toggle_case(f, l),
                Some(Key::Enter) => return (paste, Some(FieldEnd::Enter)),
                Some(Key::Escape) => return (paste, Some(FieldEnd::Escape)),
                Some(Key::Tab) => {
                    self.jump = true;
                    return (paste, Some(FieldEnd::Enter));
                }
                Some(k) => edit_key(f, &k),
                None => paste |= type_text(f, e, self.ctrl),
            }
        }
        for &b in &self.pads {
            match b {
                b if b == self.cancel => return (paste, Some(FieldEnd::Escape)),
                b if b == self.confirm => return (paste, Some(FieldEnd::Enter)),
                GamepadButton::Start => return (paste, Some(FieldEnd::Enter)),
                GamepadButton::DPadLeft => inplace::back(f),
                GamepadButton::DPadRight => inplace::next(f),
                GamepadButton::North => inplace::toggle_case(f, l),
                GamepadButton::West => {
                    self.jump = true;
                    return (paste, Some(FieldEnd::Enter));
                }
                _ => {}
            }
        }
        (paste, None)
    }
}

/// A named editing key into the field.
fn edit_key(f: &mut TextField, k: &Key) {
    match k {
        Key::Backspace => f.backspace(),
        Key::Delete => f.delete(),
        Key::Home => f.home(),
        Key::End => f.end(),
        _ => {}
    }
}

/// A typed character (or Ctrl+V / the paste key: `true`) into the field.
fn type_text(f: &mut TextField, e: &KeyboardInput, ctrl: bool) -> bool {
    match &e.logical_key {
        Key::Paste => true,
        Key::Character(c) if ctrl && c.eq_ignore_ascii_case("v") => true,
        Key::Character(_) if ctrl => false,
        Key::Space => {
            f.insert(" ");
            false
        }
        _ => {
            if let Some(t) = &e.text
                && !ctrl
            {
                f.insert(t);
            }
            false
        }
    }
}

/// After [`Frame::edit`]: X / Tab move on to the row under the field;
/// returns whether the field took the frame's input (`false`: the field
/// was left by a tap, and the menu takes it).
pub fn finish(world: &mut World, frame: Frame) -> bool {
    if frame.jump
        && let Some(mut m) = world.get_resource_mut::<crate::menu::MenuState>()
    {
        m.queue(Action::Down);
    }
    if frame.ended
        && !frame.pass
        && let Some(mut e) = world.get_resource_mut::<TextEntry>()
    {
        e.swallow = true;
    }
    !frame.pass
}

/// Whether the menu skips this frame's keys: the field ended with a key
/// last frame ([`finish`]).
pub fn take_swallow(world: &mut World) -> bool {
    world
        .get_resource_mut::<TextEntry>()
        .is_some_and(|mut e| std::mem::take(&mut e.swallow))
}

/// While a field is typed into: its row's cursor letter highlighted and
/// the controls' hint under the rows; typed by touch without a keyboard,
/// the field over the on-screen arrows instead of the page's rows.
pub fn apply_view(world: &World, view: &mut MenuView) {
    if !view.open {
        return;
    }
    let Some(e) = world.get_resource::<TextEntry>() else {
        return;
    };
    let Some(field) = active(world) else {
        return;
    };
    let search = field.kind == FieldKind::Search;
    // The phone's own keyboard types: no hint for the arrows.
    let phone = e.phone_keyboard && e.source == Source::Pointer;
    if !phone {
        view.hint = field.letters.hint(search);
    }
    if e.touch_arrows {
        let shown: String = field
            .shown
            .chars()
            .enumerate()
            .map(|(i, c)| {
                if i == field.cursor {
                    format!("[{c}]")
                } else {
                    c.to_string()
                }
            })
            .collect();
        view.emphasis = vec![format!("{}: {shown}", field.label)];
        view.text = if field.suggestions.is_empty() {
            Vec::new()
        } else {
            vec![format!("Found: {}", field.suggestions.join(", "))]
        };
        view.status = String::new();
        view.grid = Some(MenuGrid {
            columns: TOUCH_KEYS.len(),
            cells: TOUCH_KEYS
                .iter()
                .map(|l| GridCell {
                    label: (*l).into(),
                    ..Default::default()
                })
                .collect(),
        });
        view.items = TOUCH_KEYS.iter().map(|l| (*l).into()).collect();
        view.focused = TOUCH_KEYS.len() - 1;
        view.dimmed = Vec::new();
        view.marks = Vec::new();
        view.chart = None;
        view.map = None;
        view.calendar = None;
        view.side = false;
        view.dock_right = false;
        view.list = None;
        view.companion = None;
        return;
    }
    // The field's row: the focused one if it shows the text, else the
    // first that does.
    let ends = |l: &String| l.ends_with(&field.shown);
    let row = view
        .items
        .get(view.focused)
        .filter(|l| ends(l))
        .map(|_| view.focused)
        .or_else(|| view.items.iter().position(ends));
    if let Some(row) = row {
        let label = &view.items[row];
        let start = label[..label.len() - field.shown.len()].chars().count();
        if view.marks.len() <= row {
            view.marks.resize(row + 1, RowMark::default());
        }
        view.marks[row].cursor = Some(start + field.cursor);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::input::ButtonState;
    use ocw_client::menu::model::{Action, Page as MenuPage};
    use ocw_client::menu::pages::Page;
    use ocw_render::console::{ConsoleCorePlugin, ConsoleState};

    /// The menu alone with the place pages (as `menu.rs`'s tests).
    fn app() -> App {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, ConsoleCorePlugin))
            .init_resource::<ButtonInput<KeyCode>>()
            .add_message::<KeyboardInput>()
            .insert_resource(crate::UiPlatform(
                ocw_client::menu::model::Platform::Desktop,
            ))
            .insert_resource(ocw_render::RideView::new(ocw_world::Route::test_loop()))
            .insert_resource(crate::world_list::WorldListSource {
                kept: None,
                url: "https://h.invalid/worlds/catalogue.json".into(),
                fetch: std::sync::Arc::new(|_, _| {}),
                open: |_, spec, at| Ok(format!("opened {spec} {at:?}")),
            })
            .add_plugins((
                crate::settings::SettingsPlugin,
                crate::weather::WeatherPlugin,
                crate::timemachine::TimeMachinePlugin,
                crate::riders_page::RidersPagePlugin,
                crate::world_list::WorldListPlugin,
                crate::menu::MenuPlugin,
            ))
            .insert_resource(crate::menu::MenuHooks {
                rows: |w, p| (p == Page::Worlds).then(|| crate::places::where_rows(w)),
                ..Default::default()
            });
        app.update();
        app
    }

    fn view(app: &App) -> MenuView {
        app.world().resource::<MenuView>().clone()
    }

    /// Opens World → Where to ride and starts typing into the search row
    /// as a tap on it does (the row's command).
    fn search_focused(app: &mut App) {
        app.world_mut()
            .resource_mut::<crate::menu::MenuState>()
            .queue(Action::OpenSub(Page::Worlds));
        app.update();
        app.world_mut()
            .resource_mut::<crate::menu::MenuState>()
            .queue(Action::Click(0));
        app.update();
        app.update();
        assert!(typing(app.world()), "the search row is typed into");
    }

    fn page(app: &App) -> Option<MenuPage> {
        app.world().resource::<crate::menu::MenuState>().menu.page()
    }

    fn key(app: &mut App, code: KeyCode, logical: Key, text: Option<&str>) {
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(code);
        app.world_mut().write_message(KeyboardInput {
            key_code: code,
            logical_key: logical,
            state: ButtonState::Pressed,
            text: text.map(Into::into),
            repeat: false,
            window: Entity::PLACEHOLDER,
        });
        app.update();
        let mut k = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
        k.release(code);
        k.clear();
        app.update();
    }

    fn typed(app: &mut App, s: &str) {
        for c in s.chars() {
            key(
                app,
                KeyCode::KeyA,
                Key::Character(c.to_string().into()),
                Some(&c.to_string()),
            );
        }
    }

    fn pointer(app: &mut App, e: MenuPointerEvent) {
        app.world_mut().resource_mut::<MenuPointer>().0.push(e);
        app.update();
        app.update();
    }

    fn pad(app: &mut App, b: GamepadButton) {
        let id = app
            .world_mut()
            .query_filtered::<Entity, With<Gamepad>>()
            .iter(app.world())
            .next()
            .unwrap_or_else(|| app.world_mut().spawn(Gamepad::default()).id());
        app.world_mut()
            .get_mut::<Gamepad>(id)
            .unwrap()
            .digital_mut()
            .press(b);
        app.update();
        let mut g = app.world_mut().get_mut::<Gamepad>(id).unwrap();
        g.digital_mut().release(b);
        g.digital_mut().clear();
        app.update();
    }

    fn query(app: &App) -> String {
        app.world()
            .resource::<crate::places::PlacesMenu>()
            .query
            .clone()
    }

    /// Spec 11.4.3 T4 (the user on an iPhone, 2026-12-19: "I cannot get
    /// out of there"): while the search field was typed into, every tap
    /// was dropped, so a phone without a keyboard could not leave it. Now
    /// a tap on *Back* goes back, a tap on another row takes it, the text
    /// stays.
    #[test]
    fn a_tap_on_back_or_another_row_leaves_the_field() {
        let mut app = app();
        search_focused(&mut app);
        typed(&mut app, "mus");
        assert_eq!(query(&app), "mus");
        pointer(&mut app, MenuPointerEvent::Back);
        assert!(!typing(app.world()), "the tap left the field");
        assert_ne!(
            page(&app),
            Some(MenuPage::Sub(Page::Worlds)),
            "and went back"
        );
        assert_eq!(query(&app), "mus", "the text stays");

        let mut app = self::app();
        search_focused(&mut app);
        let featured = view(&app)
            .items
            .iter()
            .position(|l| l.starts_with(ocw_client::menu::places::FEATURED))
            .expect("the featured row");
        pointer(&mut app, MenuPointerEvent::Click(featured));
        assert!(!typing(app.world()));
        assert_eq!(page(&app), Some(MenuPage::Sub(Page::PlacesFeatured)));
    }

    /// Esc (and the pad's B) leave the field first, the next press goes
    /// back; Tab (and the pad's X) leave it into the row under it (the
    /// search's results).
    #[test]
    fn esc_b_leave_the_field_and_tab_x_jump_to_the_results() {
        let mut app = app();
        search_focused(&mut app);
        key(&mut app, KeyCode::Escape, Key::Escape, None);
        assert!(!typing(app.world()));
        assert_eq!(
            page(&app),
            Some(MenuPage::Sub(Page::Worlds)),
            "only left the field"
        );
        key(&mut app, KeyCode::Escape, Key::Escape, None);
        assert_ne!(
            page(&app),
            Some(MenuPage::Sub(Page::Worlds)),
            "the next Esc goes back"
        );

        let mut app = self::app();
        search_focused(&mut app);
        pad(&mut app, GamepadButton::East);
        assert!(!typing(app.world()), "B left the field");
        assert_eq!(page(&app), Some(MenuPage::Sub(Page::Worlds)));

        for jump in [true, false] {
            let mut app = self::app();
            search_focused(&mut app);
            typed(&mut app, "ka");
            if jump {
                key(&mut app, KeyCode::Tab, Key::Tab, None);
            } else {
                pad(&mut app, GamepadButton::West);
            }
            app.update();
            assert!(!typing(app.world()), "Tab / X left the field");
            assert_eq!(query(&app), "ka", "the text kept");
            assert_eq!(view(&app).focused, 1, "on the row under the field");
        }
    }

    /// Spec 3.2.1 *Text fields* (the user, 2026-12-19: "select letters by
    /// key up down and confirm with pressing right … it can also be
    /// controlled with a gamepad"): a field chosen with the pad is typed in
    /// place – ↑ / ↓ turn the cursor letter (from a, wrapping), → confirms
    /// and moves on, ← moves back and deletes on the empty slot, Y turns
    /// the case; the row shows the text with its cursor letter marked and
    /// the hint; A submits, the search follows. No grid, the page's rows
    /// stay.
    #[test]
    fn the_pad_types_letters_in_place() {
        let mut app = app();
        app.world_mut()
            .resource_mut::<crate::menu::MenuState>()
            .queue(Action::OpenSub(Page::Worlds));
        app.update();
        pad(&mut app, GamepadButton::South);
        app.update();
        assert!(typing(app.world()));
        let v = view(&app);
        assert!(v.grid.is_none(), "no on-screen keyboard");
        assert_eq!(v.items[0], "Search places:  _");
        assert_eq!(v.marks[0].cursor, Some(16), "the empty slot is marked");
        assert_eq!(
            v.hint,
            "↑↓ letter · → next · ← back · A search · B leave · X results · Y Aa"
        );
        // M: a, then up to m (12 more).
        for _ in 0..13 {
            pad(&mut app, GamepadButton::DPadUp);
        }
        assert_eq!(query(&app), "M", "a capital at the start of a place");
        pad(&mut app, GamepadButton::DPadRight);
        // u: from m, up 8.
        for _ in 0..9 {
            pad(&mut app, GamepadButton::DPadUp);
        }
        pad(&mut app, GamepadButton::DPadRight);
        // s: from u, down 2.
        for _ in 0..3 {
            pad(&mut app, GamepadButton::DPadDown);
        }
        assert_eq!(query(&app), "Mus");
        let v = view(&app);
        assert_eq!(v.items[0], "Search places:  Mus");
        assert_eq!(v.marks[0].cursor, Some(18), "the s is the cursor letter");
        assert!(typing(app.world()), "down turns letters, it does not leave");
        pad(&mut app, GamepadButton::North);
        assert_eq!(query(&app), "MuS", "Y: the other case");
        pad(&mut app, GamepadButton::North);
        // ← from the s moves back onto the u, ↑ turns it.
        pad(&mut app, GamepadButton::DPadLeft);
        assert_eq!(view(&app).marks[0].cursor, Some(17), "on the u");
        pad(&mut app, GamepadButton::DPadUp);
        assert_eq!(query(&app), "Mvs");
        // → → onto the empty slot, → adds a space, ← ← delete it and the s.
        for _ in 0..3 {
            pad(&mut app, GamepadButton::DPadRight);
        }
        assert_eq!(
            app.world()
                .resource::<crate::places::PlacesMenu>()
                .field
                .text,
            "Mvs "
        );
        pad(&mut app, GamepadButton::DPadLeft);
        pad(&mut app, GamepadButton::DPadLeft);
        assert_eq!(query(&app), "Mv");
        pad(&mut app, GamepadButton::South);
        assert!(!typing(app.world()), "A submits");
        assert_eq!(query(&app), "Mv");
        assert_eq!(page(&app), Some(MenuPage::Sub(Page::Worlds)));
        assert!(view(&app).marks.iter().all(|m| m.cursor.is_none()));
    }

    /// A held d-pad repeats, faster and faster (the left stick too).
    #[test]
    fn a_held_pad_races_through_the_letters() {
        let mut app = app();
        search_focused(&mut app);
        let id = app.world_mut().spawn(Gamepad::default()).id();
        app.world_mut()
            .get_mut::<Gamepad>(id)
            .unwrap()
            .digital_mut()
            .press(GamepadButton::DPadUp);
        let mut t = 0.0;
        let start = std::time::Instant::now();
        while t < 1.2 {
            app.update();
            app.world_mut()
                .get_mut::<Gamepad>(id)
                .unwrap()
                .digital_mut()
                .clear();
            std::thread::sleep(std::time::Duration::from_millis(10));
            t = start.elapsed().as_secs_f64();
        }
        let q = query(&app);
        let n = ocw_client::menu::inplace::TEXT
            .chars()
            .position(|c| q.to_lowercase().starts_with(c))
            .unwrap();
        assert!(n >= 6, "held 1.2 s: {q:?} (letter {n})");
        assert_eq!(q.chars().count(), 1, "one letter turned");
    }

    /// The keyboard: ↑ / ↓ turn, → / ← move the cursor, Caps Lock the
    /// case, typed text goes in at the cursor letter, Enter ends with the
    /// text kept.
    #[test]
    fn the_arrows_type_in_place() {
        let mut app = app();
        search_focused(&mut app);
        key(&mut app, KeyCode::ArrowUp, Key::ArrowUp, None);
        key(&mut app, KeyCode::ArrowUp, Key::ArrowUp, None);
        assert_eq!(query(&app), "B");
        key(&mut app, KeyCode::ArrowRight, Key::ArrowRight, None);
        key(&mut app, KeyCode::ArrowDown, Key::ArrowDown, None);
        key(&mut app, KeyCode::ArrowDown, Key::ArrowDown, None);
        assert_eq!(query(&app), "Ba", "from the b down to a, small");
        key(&mut app, KeyCode::ArrowRight, Key::ArrowRight, None);
        typed(&mut app, "d");
        // The keyboard's → on the empty slot adds nothing (Space does).
        key(&mut app, KeyCode::ArrowRight, Key::ArrowRight, None);
        typed(&mut app, " ");
        assert_eq!(
            app.world()
                .resource::<crate::places::PlacesMenu>()
                .field
                .text,
            "Bad ",
            "the space typed"
        );
        key(&mut app, KeyCode::ArrowUp, Key::ArrowUp, None);
        assert_eq!(
            app.world()
                .resource::<crate::places::PlacesMenu>()
                .field
                .text,
            "Bad D",
            "a new word: a capital, from the d"
        );
        key(&mut app, KeyCode::CapsLock, Key::CapsLock, None);
        assert_eq!(query(&app), "Bad d");
        key(&mut app, KeyCode::ArrowLeft, Key::ArrowLeft, None);
        key(&mut app, KeyCode::ArrowLeft, Key::ArrowLeft, None);
        key(&mut app, KeyCode::ArrowLeft, Key::ArrowLeft, None);
        typed(&mut app, "x");
        assert_eq!(query(&app), "Bxad d", "typed in before the cursor letter");
        key(&mut app, KeyCode::Backspace, Key::Backspace, None);
        key(&mut app, KeyCode::Enter, Key::Enter, None);
        assert!(!typing(app.world()), "Enter ended the typing");
        assert_eq!(query(&app), "Bad d");
        assert_eq!(page(&app), Some(MenuPage::Sub(Page::Worlds)));
    }

    /// The ANT+ network key turns through 0–9 A–F only, its cursor digit
    /// shown in clear, the rest masked; no Y in its hint.
    #[test]
    fn the_ant_key_field_is_hex_only() {
        let mut app = app();
        app.init_resource::<crate::key_entry::KeyEntry>();
        app.world_mut()
            .resource_mut::<crate::key_entry::KeyEntry>()
            .start();
        app.update();
        assert!(typing(app.world()));
        pad(&mut app, GamepadButton::DPadDown);
        pad(&mut app, GamepadButton::DPadDown);
        assert_eq!(
            app.world().resource::<crate::key_entry::KeyEntry>().text(),
            "F"
        );
        pad(&mut app, GamepadButton::DPadRight);
        pad(&mut app, GamepadButton::DPadUp);
        pad(&mut app, GamepadButton::DPadUp);
        let e = app.world().resource::<crate::key_entry::KeyEntry>();
        assert_eq!(e.text(), "F0", "from the F up, wrapping to 0");
        assert_eq!(e.shown(16), "*0  2 of 16");
        let a = active(app.world()).unwrap();
        assert_eq!(a.letters, Letters::HexUpper);
        assert!(!a.letters.hint(false).contains("Aa"));
    }

    /// `menu tap N` (the browser page's tap on a text field's row when the
    /// focus its keyboard needs took the app's own tap) starts typing as
    /// the tap does.
    #[test]
    fn menu_tap_starts_typing_as_a_tap() {
        let mut app = app();
        app.world_mut()
            .resource_mut::<crate::menu::MenuState>()
            .queue(Action::OpenSub(Page::Worlds));
        app.update();
        app.world_mut()
            .resource_mut::<ConsoleState>()
            .queue("menu tap 1");
        app.update();
        app.update();
        app.update();
        assert!(typing(app.world()));
    }

    /// A touch on a text field without the phone keyboard (the desktop on
    /// a touch screen, the workshop app) shows ↑ ↓ ← → Aa OK under it,
    /// and taps on them type; with the phone keyboard (the browser ride
    /// app) the page's rows stay and the page knows the field's row
    /// ([`TextRows`]); no arrows' hint there.
    #[test]
    fn a_touch_gets_the_arrows_only_without_the_phone_keyboard() {
        for phone in [false, true] {
            let mut app = app();
            app.insert_resource(ocw_render::menu::MenuTouch(true));
            app.world_mut().resource_mut::<TextEntry>().phone_keyboard = phone;
            app.world_mut()
                .resource_mut::<crate::menu::MenuState>()
                .queue(Action::OpenSub(Page::Worlds));
            app.update();
            assert_eq!(app.world().resource::<TextRows>().0, [0]);
            pointer(&mut app, MenuPointerEvent::Click(0));
            app.update();
            assert!(typing(app.world()));
            let v = view(&app);
            assert_eq!(v.grid.is_some(), !phone, "phone keyboard {phone}");
            if phone {
                assert!(!v.hint.contains("letter"), "{}", v.hint);
                continue;
            }
            assert_eq!(v.items, TOUCH_KEYS);
            for k in [0, 0, 3, 0] {
                pointer(&mut app, MenuPointerEvent::Click(k));
            }
            assert_eq!(query(&app), "Bb");
            assert_eq!(view(&app).emphasis, ["Search places: B[b]"]);
            pointer(&mut app, MenuPointerEvent::Click(5));
            assert!(!typing(app.world()), "OK ends");
            assert_eq!(query(&app), "Bb");
            assert!(view(&app).grid.is_none());
        }
    }
}
