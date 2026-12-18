//! The preview page of an imported GPX in both apps (spec 2.7 *GPX routes
//! for hosted rides*, stages 2 and 3): the shared state the menu draws
//! ([`GpxPreviewMenu`], the model `ocw_client::menu::gpx_preview`), the
//! name typed into its row ([`capture`]) and the rows' commands. What
//! needs the app – importing again with another *Trim near home*, keeping
//! and riding the route, dropping a running import – comes back to it as
//! [`GpxRequest`]s ([`GpxPreviewMenu::take_requests`]); the app fills the
//! phase ([`GpxPreviewMenu::set_phase`]) and opens the page
//! ([`open_page`]).

use bevy::input::keyboard::KeyboardInput;
use bevy::prelude::*;
use clap::{Arg, Command};
use ocw_client::menu::gpx_preview::{
    CANCEL_COMMAND, GpxPhase, GpxPreviewState, NAME_COMMAND, RIDE_COMMAND, TRIM_COMMAND,
};
use ocw_client::menu::join::TextField;
use ocw_client::menu::model::Action;
use ocw_client::menu::pages as sub;
use ocw_render::console::{ConsoleAppExt, ConsoleCommand, Permission};

use crate::join::{FieldEnd, ctrl_held, edit_field, pads_pressed};

/// What the app is asked to do.
#[derive(Debug, Clone, PartialEq)]
pub enum GpxRequest {
    /// Import the same GPX again with this *Trim near home* (G3).
    Reimport { trim_near_home: bool },
    /// Keep the route under `name` and ride it.
    Ride { name: String, trim_near_home: bool },
    /// Drop the import (a running one stops).
    Cancel,
}

/// The preview page's state, the name being typed and the requests.
#[derive(Resource, Default)]
pub struct GpxPreviewMenu {
    pub state: GpxPreviewState,
    /// The name the rider gave it (kept when it is imported again).
    edited_name: Option<String>,
    field: TextField,
    typing: bool,
    requests: Vec<GpxRequest>,
}

impl GpxPreviewMenu {
    /// The import's new phase (a finished import keeps the name the
    /// rider gave the one before).
    pub fn set_phase(&mut self, phase: GpxPhase) {
        self.state.phase = phase;
        if let (Some(n), GpxPhase::Ready(p)) = (&self.edited_name, &mut self.state.phase) {
            p.name.clone_from(n);
        }
    }

    /// A new import starts: no name edited yet, no note.
    pub fn start(&mut self, file: &str) {
        self.edited_name = None;
        self.typing = false;
        self.state.note = None;
        self.state.typing = None;
        self.state.phase = GpxPhase::Reading { file: file.into() };
    }

    pub fn take_requests(&mut self) -> Vec<GpxRequest> {
        std::mem::take(&mut self.requests)
    }

    /// The name is being typed.
    pub fn typing(&self) -> bool {
        self.typing
    }

    /// Sets the route's name.
    pub fn rename(&mut self, name: &str) -> Result<String, String> {
        let name = name.trim();
        if name.is_empty() {
            return Err("a route needs a name".into());
        }
        let p = self
            .state
            .preview_mut()
            .ok_or("no imported GPX to name (import one first)")?;
        p.name = name.to_string();
        self.edited_name = Some(name.to_string());
        Ok(format!("the imported route is called {name:?}"))
    }

    fn start_typing(&mut self) -> Result<String, String> {
        let name = self
            .state
            .preview()
            .map(|p| p.name.clone())
            .ok_or("no imported GPX to name (import one first)")?;
        self.field = TextField::new(&name);
        self.typing = true;
        self.state.typing = Some(self.field.shown(true, ""));
        Ok("typing the route's name: Enter keeps it, Esc cancels".into())
    }

    fn trim(&mut self, how: &str) -> Result<String, String> {
        let busy = self.state.busy();
        let p = self.state.preview_mut().ok_or(if busy {
            "the GPX is still being imported"
        } else {
            "no imported GPX (import one first)"
        })?;
        let on = match how {
            "on" => true,
            "off" => false,
            _ => !p.trim_near_home,
        };
        if on == p.trim_near_home {
            return Ok(format!(
                "trim near home is {} already",
                if on { "on" } else { "off" }
            ));
        }
        p.trim_near_home = on;
        self.requests
            .push(GpxRequest::Reimport { trim_near_home: on });
        Ok(format!(
            "trim near home {}: importing again",
            if on { "on" } else { "off" }
        ))
    }

    fn ride(&mut self) -> Result<String, String> {
        let p = self
            .state
            .preview()
            .ok_or("no imported GPX to ride (import one first)")?;
        let line = format!("keeping and riding {}", p.name);
        self.requests.push(GpxRequest::Ride {
            name: p.name.clone(),
            trim_near_home: p.trim_near_home,
        });
        Ok(line)
    }

    fn cancel(&mut self) -> String {
        self.typing = false;
        self.state = GpxPreviewState::default();
        self.edited_name = None;
        self.requests.push(GpxRequest::Cancel);
        "the GPX import was dropped".into()
    }
}

/// Opens the preview page (the app, when an import starts).
pub fn open_page(world: &mut World) {
    if let Some(mut m) = world.get_resource_mut::<crate::menu::MenuState>() {
        m.queue(Action::OpenSub(sub::Page::GpxPreview));
    }
}

#[derive(Resource, Default)]
struct NameCursor(bevy::ecs::message::MessageCursor<KeyboardInput>);

/// While the name is typed: this frame's input is the field's. `true`:
/// the input was taken.
pub fn capture(world: &mut World) -> bool {
    world.init_resource::<NameCursor>();
    let typed: Vec<KeyboardInput> = world.resource_scope(|world, mut c: Mut<NameCursor>| {
        world
            .get_resource::<Messages<KeyboardInput>>()
            .map(|m| c.0.read(m).cloned().collect())
            .unwrap_or_default()
    });
    if !world
        .get_resource::<GpxPreviewMenu>()
        .is_some_and(|m| m.typing)
    {
        return false;
    }
    let pads = pads_pressed(world);
    let ctrl = ctrl_held(world);
    let mut m = world.resource_mut::<GpxPreviewMenu>();
    let m = m.as_mut();
    let (_, end) = edit_field(&mut m.field, &typed, &pads, ctrl);
    m.state.typing = Some(m.field.shown(true, ""));
    match end {
        Some(FieldEnd::Enter) => {
            m.typing = false;
            m.state.typing = None;
            let text = m.field.text.clone();
            if let Err(e) = m.rename(&text) {
                m.state.note = Some(e);
            }
        }
        Some(FieldEnd::Escape) => {
            m.typing = false;
            m.state.typing = None;
        }
        None => {}
    }
    true
}

/// The rows' commands.
pub struct GpxPreviewPlugin;

impl Plugin for GpxPreviewPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<GpxPreviewMenu>()
            .console_command(ConsoleCommand::new(
                Permission::User,
                Command::new(NAME_COMMAND)
                    .about("Name the imported GPX route (without a name: type it in its row; Enter keeps it, Esc cancels)")
                    .arg(Arg::new("name").num_args(1..).help("The route's new name")),
                |world, m| {
                    let name: Vec<String> = m
                        .get_many::<String>("name")
                        .map(|v| v.cloned().collect())
                        .unwrap_or_default();
                    let mut menu = world.resource_mut::<GpxPreviewMenu>();
                    if name.is_empty() {
                        menu.start_typing()
                    } else {
                        menu.rename(&name.join(" "))
                    }
                },
            ))
            .console_command(ConsoleCommand::new(
                Permission::User,
                Command::new(TRIM_COMMAND)
                    .about("Trim the imported GPX near home (G3: an end on a residential street loses 500 m); changing it imports the GPX again")
                    .arg(
                        Arg::new("how")
                            .value_parser(["on", "off", "toggle"])
                            .default_value("toggle"),
                    ),
                |world, m| {
                    let how = m
                        .get_one::<String>("how")
                        .map_or("toggle", String::as_str)
                        .to_owned();
                    world.resource_mut::<GpxPreviewMenu>().trim(&how)
                },
            ))
            .console_command(ConsoleCommand::new(
                Permission::User,
                Command::new(RIDE_COMMAND)
                    .about("Keep the imported GPX route and ride it"),
                |world, _| world.resource_mut::<GpxPreviewMenu>().ride(),
            ))
            .console_command(ConsoleCommand::new(
                Permission::User,
                Command::new(CANCEL_COMMAND).about("Drop the imported GPX (a running import stops)"),
                |world, _| Ok(world.resource_mut::<GpxPreviewMenu>().cancel()),
            ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::input::ButtonState;
    use bevy::input::keyboard::Key;
    use ocw_client::menu::gpx_preview::GpxPreview;
    use ocw_render::console::{ConsoleCorePlugin, ConsoleState};

    fn preview() -> GpxPreview {
        GpxPreview {
            name: "Bea's hill loop".into(),
            file: "loop.gpx".into(),
            world: "Made-up valley".into(),
            length_m: 12_000.0,
            climb_m: 240.0,
            on_road_pct: 100.0,
            off_road_parts: 0,
            off_road_m: 0.0,
            cut: Vec::new(),
            trimmed: None,
            thinned: None,
            blocks: (1, 2),
            track: vec![[47.1, 9.5], [47.11, 9.51]],
            offroad: vec![false, false],
            outside: Vec::new(),
            trim_near_home: true,
        }
    }

    fn app() -> App {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, ConsoleCorePlugin, GpxPreviewPlugin))
            .add_message::<KeyboardInput>()
            .init_resource::<ButtonInput<KeyCode>>();
        app.update();
        app
    }

    fn run(app: &mut App, line: &str) {
        app.world_mut()
            .resource_mut::<ConsoleState>()
            .queue(line.to_string());
        app.update();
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

    #[test]
    fn the_rows_commands_rename_trim_ride_and_cancel() {
        let mut app = app();
        let mut m = app.world_mut().resource_mut::<GpxPreviewMenu>();
        m.start("loop.gpx");
        m.set_phase(GpxPhase::Ready(Box::new(preview())));
        run(&mut app, "gpx.name Morning loop");
        run(&mut app, "gpx.trim toggle");
        let mut m = app.world_mut().resource_mut::<GpxPreviewMenu>();
        assert_eq!(
            m.take_requests(),
            [GpxRequest::Reimport {
                trim_near_home: false
            }]
        );
        // The import comes again (without trimming): the name stays.
        m.set_phase(GpxPhase::Ready(Box::new(GpxPreview {
            trim_near_home: false,
            ..preview()
        })));
        assert_eq!(m.state.preview().unwrap().name, "Morning loop");
        run(&mut app, "gpx.ride");
        let mut m = app.world_mut().resource_mut::<GpxPreviewMenu>();
        assert_eq!(
            m.take_requests(),
            [GpxRequest::Ride {
                name: "Morning loop".into(),
                trim_near_home: false
            }]
        );
        run(&mut app, "gpx.cancel");
        let mut m = app.world_mut().resource_mut::<GpxPreviewMenu>();
        assert_eq!(m.take_requests(), [GpxRequest::Cancel]);
        assert_eq!(m.state.phase, GpxPhase::Idle);
    }

    #[test]
    fn the_name_is_typed_in_its_row() {
        let mut app = app();
        app.world_mut()
            .resource_mut::<GpxPreviewMenu>()
            .set_phase(GpxPhase::Ready(Box::new(preview())));
        assert!(!capture(app.world_mut()), "not typing");
        run(&mut app, "gpx.name");
        assert!(app.world().resource::<GpxPreviewMenu>().typing());
        for _ in 0..4 {
            key(&mut app, Key::Backspace, None);
        }
        for c in "ride".chars() {
            let t = c.to_string();
            key(&mut app, Key::Character(t.clone().into()), Some(&t));
        }
        assert_eq!(
            app.world()
                .resource::<GpxPreviewMenu>()
                .state
                .typing
                .as_deref(),
            Some("Bea's hill ride|")
        );
        key(&mut app, Key::Enter, None);
        let m = app.world().resource::<GpxPreviewMenu>();
        assert!(!m.typing() && m.state.typing.is_none());
        assert_eq!(m.state.preview().unwrap().name, "Bea's hill ride");
        // Esc keeps the name.
        run(&mut app, "gpx.name");
        key(&mut app, Key::Character("x".into()), Some("x"));
        key(&mut app, Key::Escape, None);
        let m = app.world().resource::<GpxPreviewMenu>();
        assert_eq!(m.state.preview().unwrap().name, "Bea's hill ride");
    }
}
