//! Typing into the menu's text fields in both apps (spec 3.2.1 *Text
//! fields*): the place search, Ride → Join's link and fingerprint, the
//! imported GPX route's name, the ANT+ network key and the sign-in code.
//! Each field keeps its own text and end handling (`places`, `join`,
//! `gpx_preview`, `key_entry`, `code_entry`); this is what they share:
//!
//! - **Never stuck.** While a field is typed into, a tap on another row,
//!   on *Back* or a right click leaves the field (its text kept, as Enter)
//!   and the menu takes the tap; ↑ / ↓ (d-pad too) leave it and move on to
//!   the rows above or under it; Esc and the pad's B leave it (the first
//!   press: the next one goes back).
//! - **The letter grid** ([`ocw_client::menu::letter_grid`]): when a field
//!   is chosen with a gamepad, by touch without the browser's phone
//!   keyboard, or with `text.grid`, the menu shows the on-screen letter
//!   grid instead of the page's rows ([`apply_view`]): the field over it,
//!   the search's suggestions, the keys (touch and click on them too).
//!   Any pad button but B, ↑ and ↓ while typing opens it.
//! - **The phone's keyboard.** The browser ride app's page has a text
//!   input (`index.html`, the text bar) that a touch on a text field's row
//!   focuses in the touch's own handler – iOS and Android raise their
//!   keyboard only then – using [`TextRows`] (`window.ocw.menu()`); what is
//!   typed there comes as key events. [`TextEntry::phone_keyboard`] says
//!   such a page is there (no grid on touch then).

use bevy::input::gamepad::{Gamepad, GamepadButton};
use bevy::input::keyboard::{Key, KeyboardInput};
use bevy::prelude::*;
use clap::{Arg, Command};
use ocw_client::menu::join::TextField;
use ocw_client::menu::letter_grid::{Edge, GridEnd, LetterGrid};
use ocw_render::console::{ConsoleAppExt, ConsoleCommand, Permission};
use ocw_render::menu::{GridCell, MenuGrid, MenuPointer, MenuPointerEvent, MenuView};

use crate::join::FieldEnd;

/// What the last menu input came from (the grid opens for a pad, and for
/// a touch without the phone keyboard).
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
    /// The letter grid, while it is open.
    pub grid: Option<LetterGrid>,
    /// The last menu input's source.
    pub source: Source,
    /// The page raises the phone's keyboard for a text field (the browser
    /// ride app's text bar): a touch opens no grid.
    pub phone_keyboard: bool,
    /// `text.grid on`: the next field starts with the grid.
    want_grid: bool,
    was_typing: bool,
}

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
    /// The text as its row shows it, with the cursor (a key masked).
    pub shown: String,
    pub kind: FieldKind,
    /// What the text finds so far (the place search's first results).
    pub suggestions: Vec<String>,
}

/// The field typed into now, if any.
pub fn active(world: &World) -> Option<Active> {
    use ocw_client::menu::join::Field;
    let a = |label, shown, kind| {
        Some(Active {
            label,
            shown,
            kind,
            suggestions: Vec::new(),
        })
    };
    if let Some(p) = world
        .get_resource::<crate::places::PlacesMenu>()
        .filter(|p| p.typing)
    {
        return Some(Active {
            label: ocw_client::menu::places::SEARCH,
            shown: p.field.shown(true, ""),
            kind: FieldKind::Search,
            suggestions: p.results.iter().take(4).map(|r| r.name.clone()).collect(),
        });
    }
    if let Some(u) = world.get_resource::<crate::join::JoinUi>()
        && let Some(f) = u.info.typing
    {
        return match f {
            Field::Link => a("Link", u.info.link.shown(true, ""), FieldKind::Url),
            Field::Fingerprint => a(
                "Fingerprint",
                u.info.fingerprint.shown(true, ""),
                FieldKind::Code,
            ),
        };
    }
    if let Some(m) = world
        .get_resource::<crate::gpx_preview::GpxPreviewMenu>()
        .filter(|m| m.typing())
    {
        return a(
            "Route name",
            m.state.typing.clone().unwrap_or_default(),
            FieldKind::Text,
        );
    }
    if let Some(k) = world
        .get_resource::<crate::key_entry::KeyEntry>()
        .filter(|k| k.typing)
    {
        return a("ANT+ network key", k.shown(16), FieldKind::Code);
    }
    if let Some(c) = world
        .get_resource::<crate::code_entry::CodeEntry>()
        .filter(|c| c.typing)
    {
        return a(
            "Sign-in code",
            c.shown().unwrap_or_default(),
            FieldKind::Code,
        );
    }
    None
}

/// Whether a text field of the menu is typed into.
pub fn typing(world: &World) -> bool {
    active(world).is_some()
}

pub(crate) fn build(app: &mut App) {
    app.init_resource::<TextEntry>()
        .init_resource::<TextRows>()
        .console_command(ConsoleCommand::new(
            Permission::User,
            Command::new("text.grid")
                .about("The menu's on-screen letter grid for its text fields (gamepads, no keyboard): on opens it now or for the next field, off closes it")
                .arg(Arg::new("state").value_parser(["on", "off"]).default_value("on")),
            |world, m| {
                let on = m.get_one::<String>("state").is_some_and(|s| s == "on");
                let now = typing(world);
                let mut e = world.resource_mut::<TextEntry>();
                if !on {
                    e.grid = None;
                    e.want_grid = false;
                    return Ok("letter grid closed".into());
                }
                if now {
                    e.grid.get_or_insert_with(LetterGrid::new);
                    Ok("letter grid open".into())
                } else {
                    e.want_grid = true;
                    Ok("the next text field opens the letter grid".into())
                }
            },
        ));
}

/// Each frame before the fields read their input: a field that just
/// started opens the grid when it was chosen with a pad, by touch without
/// the phone keyboard, or after `text.grid on`; a field that ended closes
/// it. Then the frame's input source is noted.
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
        let grid = e.want_grid
            || e.source == Source::Pad
            || (e.source == Source::Pointer && touch && !e.phone_keyboard);
        if grid {
            e.grid = Some(LetterGrid::new());
        }
        e.want_grid = false;
    }
    if !now {
        e.grid = None;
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
    let pointer = world
        .get_resource::<MenuPointer>()
        .is_some_and(|p| p.0.iter().any(|e| !matches!(e, MenuPointerEvent::Hover(_))));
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
    grid: Option<LetterGrid>,
    /// The field was left by a move or a tap: the menu takes this frame's
    /// input.
    pass: bool,
    ended: bool,
}

/// This frame's keys `typed` (read by the field's own cursor), pad
/// buttons, menu taps and the grid.
pub fn frame(world: &mut World, typed: Vec<KeyboardInput>) -> Frame {
    let swap = world
        .get_resource::<crate::settings::UserSettings>()
        .is_some_and(|u| u.value("controls.pad_confirm").to_string() == "east");
    let (confirm, cancel) = if swap {
        (GamepadButton::East, GamepadButton::South)
    } else {
        (GamepadButton::South, GamepadButton::East)
    };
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
        grid: world
            .get_resource_mut::<TextEntry>()
            .and_then(|mut e| e.grid.take()),
        pass: false,
        ended: false,
    }
}

/// The name of an arrow, Enter, Backspace, Tab or Esc key (by its logical
/// key, else its key code: the page's text bar and `key.tap` send some
/// without one).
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
        | Key::End) => Some(k.clone()),
        Key::Character(_) | Key::Space | Key::Paste => None,
        _ => by_code,
    }
}

impl Frame {
    /// Applies the frame to the field `f`: returns whether a paste was
    /// asked for (Ctrl+V / ⌘V) and how the typing ended, if it did.
    pub fn edit(&mut self, f: &mut TextField) -> (bool, Option<FieldEnd>) {
        let r = if self.grid.is_some() {
            self.edit_grid(f)
        } else {
            self.edit_plain(f)
        };
        self.ended = r.1.is_some();
        r
    }

    /// Without the grid: the keyboard types; a tap, ↑ / ↓ leave (the menu
    /// takes them), Esc / B leave, other pad buttons open the grid.
    fn edit_plain(&mut self, f: &mut TextField) -> (bool, Option<FieldEnd>) {
        if self
            .pointer
            .iter()
            .any(|e| !matches!(e, MenuPointerEvent::Hover(_) | MenuPointerEvent::Swipe(_)))
        {
            self.pass = true;
            return (false, Some(FieldEnd::Enter));
        }
        let mut paste = false;
        for e in self.typed.iter().filter(|e| e.state.is_pressed()) {
            match named(e) {
                Some(Key::ArrowUp | Key::ArrowDown) => {
                    self.pass = true;
                    return (paste, Some(FieldEnd::Enter));
                }
                Some(Key::Enter) => return (paste, Some(FieldEnd::Enter)),
                Some(Key::Escape) => return (paste, Some(FieldEnd::Escape)),
                Some(k) => edit_key(f, &k),
                None => paste |= type_text(f, e, self.ctrl),
            }
        }
        if let Some(&b) = self.pads.first() {
            match b {
                b if b == self.cancel => return (paste, Some(FieldEnd::Escape)),
                GamepadButton::DPadUp | GamepadButton::DPadDown => {
                    self.pass = true;
                    return (paste, Some(FieldEnd::Enter));
                }
                _ => {
                    self.grid = Some(LetterGrid::new());
                    return (paste, None);
                }
            }
        }
        (paste, None)
    }

    /// With the grid: taps and clicks type its keys, the arrows / d-pad
    /// move (off its top or bottom the menu moves on), Enter / A type,
    /// Backspace / B delete (and close on an empty field), Tab / Y turn
    /// the page, Start ends; typed text still goes in.
    fn edit_grid(&mut self, f: &mut TextField) -> (bool, Option<FieldEnd>) {
        let mut g = self.grid.take().expect("the grid");
        let end = |e: GridEnd| match e {
            GridEnd::Ok => FieldEnd::Enter,
            GridEnd::Close => FieldEnd::Escape,
        };
        let mut paste = false;
        let mut out = None;
        let leave = |pass: &mut bool, edge: Option<Edge>| {
            edge.map(|_| {
                *pass = true;
                FieldEnd::Enter
            })
        };
        for e in std::mem::take(&mut self.pointer) {
            match e {
                MenuPointerEvent::Click(i) => out = out.or(g.press_at(i, f).map(end)),
                MenuPointerEvent::Back => out = out.or(Some(FieldEnd::Enter)),
                _ => {}
            }
        }
        for e in self.typed.iter().filter(|e| e.state.is_pressed()) {
            if out.is_some() {
                break;
            }
            out = match named(e) {
                Some(Key::ArrowUp) => leave(&mut self.pass, g.step(0, -1)),
                Some(Key::ArrowDown) => leave(&mut self.pass, g.step(0, 1)),
                Some(Key::ArrowLeft) => leave(&mut self.pass, g.step(-1, 0)),
                Some(Key::ArrowRight) => leave(&mut self.pass, g.step(1, 0)),
                Some(Key::Enter) => g.press(f).map(end),
                Some(Key::Backspace) => g.back(f).map(end),
                Some(Key::Tab) => {
                    g.next_page();
                    None
                }
                Some(Key::Escape) => Some(FieldEnd::Escape),
                Some(k) => {
                    edit_key(f, &k);
                    None
                }
                None => {
                    paste |= type_text(f, e, self.ctrl);
                    None
                }
            };
        }
        for &b in &self.pads {
            if out.is_some() {
                break;
            }
            out = match b {
                GamepadButton::DPadUp => leave(&mut self.pass, g.step(0, -1)),
                GamepadButton::DPadDown => leave(&mut self.pass, g.step(0, 1)),
                GamepadButton::DPadLeft => leave(&mut self.pass, g.step(-1, 0)),
                GamepadButton::DPadRight => leave(&mut self.pass, g.step(1, 0)),
                b if b == self.confirm => g.press(f).map(end),
                b if b == self.cancel => g.back(f).map(end),
                GamepadButton::North => {
                    g.next_page();
                    None
                }
                GamepadButton::West => {
                    f.insert(" ");
                    None
                }
                GamepadButton::LeftTrigger => {
                    f.left();
                    None
                }
                GamepadButton::RightTrigger => {
                    f.right();
                    None
                }
                GamepadButton::Start => Some(FieldEnd::Enter),
                _ => None,
            };
        }
        self.grid = Some(g);
        (paste, out)
    }
}

/// A named editing key into the field.
fn edit_key(f: &mut TextField, k: &Key) {
    match k {
        Key::Backspace => f.backspace(),
        Key::Delete => f.delete(),
        Key::ArrowLeft => f.left(),
        Key::ArrowRight => f.right(),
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

/// After [`Frame::edit`]: the grid back (closed when the field ended);
/// returns whether the field took the frame's input (`false`: the field
/// was left by a tap or a move, and the menu takes them).
pub fn finish(world: &mut World, frame: Frame) -> bool {
    if let Some(mut e) = world.get_resource_mut::<TextEntry>() {
        e.grid = if frame.ended { None } else { frame.grid };
    }
    !frame.pass
}

/// While the grid is open, the menu shows it in place of the page's rows:
/// the field (label and text) large over it, the suggestions, the keys as
/// a grid and their controls as the hint.
pub fn apply_view(world: &World, view: &mut MenuView) {
    if !view.open {
        return;
    }
    let Some(g) = world
        .get_resource::<TextEntry>()
        .and_then(|e| e.grid.as_ref())
    else {
        return;
    };
    let Some(field) = active(world) else {
        return;
    };
    let labels = g.labels();
    view.emphasis = vec![format!("{}: {}", field.label, field.shown)];
    view.text = if field.suggestions.is_empty() {
        Vec::new()
    } else {
        vec![format!(
            "Found: {} (down: choose)",
            field.suggestions.join(", ")
        )]
    };
    view.status = String::new();
    view.grid = Some(MenuGrid {
        columns: ocw_client::menu::letter_grid::COLUMNS,
        cells: labels
            .iter()
            .map(|l| GridCell {
                label: l.clone(),
                ..Default::default()
            })
            .collect(),
    });
    view.items = labels;
    view.focused = g.focus;
    view.dimmed = Vec::new();
    view.marks = Vec::new();
    view.chart = None;
    view.map = None;
    view.calendar = None;
    view.side = false;
    // The grid takes the panel's normal place (no globe beside it).
    view.dock_right = false;
    view.hint = g.hint().into();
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
    /// back; ↓ (and the d-pad) leave it and move to the next row.
    #[test]
    fn esc_b_and_down_leave_the_field() {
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
        key(&mut app, KeyCode::ArrowDown, Key::ArrowDown, None);
        assert!(!typing(app.world()));
        assert_eq!(view(&app).focused, 1, "down moved on to the next row");

        let mut app = self::app();
        search_focused(&mut app);
        pad(&mut app, GamepadButton::East);
        assert!(!typing(app.world()), "B left the field");
        assert_eq!(page(&app), Some(MenuPage::Sub(Page::Worlds)));

        let mut app = self::app();
        search_focused(&mut app);
        pad(&mut app, GamepadButton::DPadDown);
        assert!(!typing(app.world()));
        assert_eq!(view(&app).focused, 1);
    }

    /// A field chosen with the pad opens the letter grid: the d-pad moves,
    /// A types, Y turns the page, B deletes, the search follows; down from
    /// the bottom row leaves into the rows under the field. A tap types a
    /// key too, and B on an empty field closes the grid.
    #[test]
    fn the_pad_types_with_the_letter_grid() {
        let mut app = app();
        app.world_mut()
            .resource_mut::<crate::menu::MenuState>()
            .queue(Action::OpenSub(Page::Worlds));
        app.update();
        pad(&mut app, GamepadButton::South);
        app.update();
        assert!(typing(app.world()));
        let v = view(&app);
        assert!(v.grid.is_some(), "the grid opened for the pad");
        assert_eq!(v.items[0], "a");
        assert_eq!(v.emphasis, ["Search places: |"]);
        // m (row 1, column 2), u (row 2, column 0), s (row 1, column 8).
        pad(&mut app, GamepadButton::DPadDown);
        pad(&mut app, GamepadButton::DPadRight);
        pad(&mut app, GamepadButton::DPadRight);
        pad(&mut app, GamepadButton::South);
        assert_eq!(query(&app), "m");
        pointer(&mut app, MenuPointerEvent::Click(20));
        pointer(&mut app, MenuPointerEvent::Click(18));
        assert_eq!(query(&app), "mus", "taps type the grid's keys");
        assert!(view(&app).emphasis[0].starts_with("Search places: mus"));
        pad(&mut app, GamepadButton::North);
        assert_eq!(view(&app).items[0], "ä", "Y turns the page");
        pad(&mut app, GamepadButton::East);
        assert_eq!(query(&app), "mu", "B deletes");
        for _ in 0..5 {
            pad(&mut app, GamepadButton::DPadDown);
        }
        assert!(!typing(app.world()), "down from the bottom row leaves");
        assert!(view(&app).grid.is_none());
        assert_eq!(query(&app), "mu");
        assert!(view(&app).focused >= 1, "into the rows under the field");

        // B on an empty field closes the grid; the page stays.
        let mut app = self::app();
        app.world_mut()
            .resource_mut::<crate::menu::MenuState>()
            .queue(Action::OpenSub(Page::Worlds));
        app.update();
        pad(&mut app, GamepadButton::South);
        app.update();
        pad(&mut app, GamepadButton::East);
        assert!(!typing(app.world()));
        assert_eq!(page(&app), Some(MenuPage::Sub(Page::Worlds)));
    }

    /// The keyboard drives the grid too (`text.grid on`, the desktop's
    /// arrows): arrows move, Enter types, Tab turns the page, typed text
    /// goes in, Start / OK ends with the text kept.
    #[test]
    fn the_arrows_drive_the_grid() {
        let mut app = app();
        app.world_mut()
            .resource_mut::<ConsoleState>()
            .queue("text.grid on");
        app.update();
        search_focused(&mut app);
        assert!(view(&app).grid.is_some());
        key(&mut app, KeyCode::ArrowRight, Key::ArrowRight, None);
        key(&mut app, KeyCode::Enter, Key::Enter, None);
        assert_eq!(query(&app), "b");
        typed(&mut app, "ad");
        key(&mut app, KeyCode::Tab, Key::Tab, None);
        key(&mut app, KeyCode::ArrowLeft, Key::ArrowLeft, None);
        key(&mut app, KeyCode::Enter, Key::Enter, None);
        assert_eq!(query(&app), "badä");
        key(&mut app, KeyCode::Backspace, Key::Backspace, None);
        assert_eq!(query(&app), "bad");
        // To OK (the bottom row's last key) and Enter.
        for _ in 0..4 {
            key(&mut app, KeyCode::ArrowDown, Key::ArrowDown, None);
        }
        assert!(typing(app.world()));
        key(&mut app, KeyCode::ArrowLeft, Key::ArrowLeft, None);
        key(&mut app, KeyCode::Enter, Key::Enter, None);
        assert!(!typing(app.world()), "OK ended the typing");
        assert_eq!(query(&app), "bad");
        assert_eq!(page(&app), Some(MenuPage::Sub(Page::Worlds)));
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

    /// A touch on a text field without the phone keyboard (the desktop, the
    /// workshop app) opens the grid; with it (the browser ride app) it
    /// does not, and the page knows the field's row ([`TextRows`]).
    #[test]
    fn a_touch_opens_the_grid_only_without_the_phone_keyboard() {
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
            assert_eq!(view(&app).grid.is_some(), !phone, "phone keyboard {phone}");
        }
    }
}
