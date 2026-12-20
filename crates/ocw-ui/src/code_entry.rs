//! The account page's one-time sign-in code typed into Settings → Account
//! → *Sign in with a code* (spec 9.2 *Sign-in from the account page*: a
//! kiosk or another device), in both apps. While typing, this frame's keys
//! are the field's (as Ride → Join's fields: [`crate::text_entry`]; a
//! gamepad chooses its letters in place); the row shows the code as typed.
//! Enter or Esc ends; the app reads how ([`CodeEntry::take_end`]) and
//! exchanges the code or drops it.

use bevy::input::keyboard::KeyboardInput;
use bevy::prelude::*;
use ocw_client::menu::join::TextField;

use crate::join::FieldEnd;

/// The field and whether it is being typed into.
#[derive(Resource, Default)]
pub struct CodeEntry {
    pub field: TextField,
    pub typing: bool,
    end: Option<FieldEnd>,
    paste: bool,
}

impl CodeEntry {
    /// Starts typing into an empty field.
    pub fn start(&mut self) {
        self.field.clear();
        self.typing = true;
        self.end = None;
        self.paste = false;
    }

    /// Stops typing; the text is dropped.
    pub fn cancel(&mut self) {
        self.field.clear();
        self.typing = false;
        self.end = None;
    }

    /// How the typing ended since the last call (Enter: sign in; Esc:
    /// drop).
    pub fn take_end(&mut self) -> Option<FieldEnd> {
        self.end.take()
    }

    /// Ctrl+V while typing (the app pastes its clipboard).
    pub fn take_paste(&mut self) -> bool {
        std::mem::take(&mut self.paste)
    }

    /// The code as typed.
    pub fn text(&self) -> &str {
        &self.field.text
    }

    /// The row's value while typing (`None`: not typing).
    pub fn shown(&self) -> Option<String> {
        self.typing.then(|| self.field.shown(true, ""))
    }
}

#[derive(Resource, Default)]
struct CodeEntryCursor(bevy::ecs::message::MessageCursor<KeyboardInput>);

/// While the code is typed: this frame's input is the field's. `true`:
/// the input was taken.
pub fn capture(world: &mut World) -> bool {
    world.init_resource::<CodeEntryCursor>();
    let typed: Vec<KeyboardInput> = world.resource_scope(|world, mut c: Mut<CodeEntryCursor>| {
        world
            .get_resource::<Messages<KeyboardInput>>()
            .map(|m| c.0.read(m).cloned().collect())
            .unwrap_or_default()
    });
    if !world.get_resource::<CodeEntry>().is_some_and(|k| k.typing) {
        return false;
    }
    let mut frame = crate::text_entry::frame(world, typed);
    {
        let mut entry = world.resource_mut::<CodeEntry>();
        let (paste, end) = frame.edit(&mut entry.field);
        if paste {
            entry.paste = true;
        }
        if let Some(e) = end {
            entry.typing = false;
            entry.end = Some(e);
        }
    }
    crate::text_entry::finish(world, frame)
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::input::ButtonState;
    use bevy::input::keyboard::Key;

    fn app() -> App {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .add_message::<KeyboardInput>()
            .init_resource::<ButtonInput<KeyCode>>()
            .init_resource::<CodeEntry>();
        app.update();
        app
    }

    fn key(app: &mut App, key: Key, text: Option<&str>) {
        app.world_mut().write_message(KeyboardInput {
            key_code: KeyCode::KeyA,
            logical_key: key,
            state: ButtonState::Pressed,
            text: text.map(Into::into),
            repeat: false,
            window: Entity::PLACEHOLDER,
        });
        capture(app.world_mut());
    }

    /// A kiosk's keyboard: the code typed with its dash, shown as typed,
    /// Backspace, Enter ends (the app signs in), Esc drops.
    #[test]
    fn the_code_is_typed_shown_and_ended() {
        let mut app = app();
        assert!(!capture(app.world_mut()), "not typing");
        app.world_mut().resource_mut::<CodeEntry>().start();
        for c in "bcdf-ghjkx".chars() {
            let t = c.to_string();
            key(&mut app, Key::Character(t.clone().into()), Some(&t));
        }
        key(&mut app, Key::Backspace, None);
        let e = app.world().resource::<CodeEntry>();
        assert_eq!(e.text(), "bcdf-ghjk");
        assert_eq!(e.shown().as_deref(), Some("bcdf-ghjk_"));
        key(&mut app, Key::Enter, None);
        let mut e = app.world_mut().resource_mut::<CodeEntry>();
        assert!(!e.typing && e.shown().is_none());
        assert_eq!(e.take_end(), Some(FieldEnd::Enter));
        assert_eq!(e.text(), "bcdf-ghjk", "kept for the app to send");
        e.start();
        key(&mut app, Key::Character("q".into()), Some("q"));
        key(&mut app, Key::Escape, None);
        let mut e = app.world_mut().resource_mut::<CodeEntry>();
        assert_eq!(e.take_end(), Some(FieldEnd::Escape));
        e.cancel();
        assert_eq!(e.text(), "");
    }
}
