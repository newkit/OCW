//! The preview page of an imported GPX in both apps (spec 2.7 *GPX routes
//! for hosted rides*, stages 2 and 3): the shared state the menu draws
//! ([`GpxPreviewMenu`], the model `ocw_client::menu::gpx_preview`), the
//! name typed into its row ([`capture`]) and the rows' commands. What
//! needs the app – importing again with another *Trim near home* or
//! another answer to *After a gap* (spec 4.7.5 Q5 (c)), keeping
//! and riding the route, dropping a running import – comes back to it as
//! [`GpxRequest`]s ([`GpxPreviewMenu::take_requests`]); the app fills the
//! phase ([`GpxPreviewMenu::set_phase`]) and opens the page
//! ([`open_page`]).

use bevy::input::keyboard::KeyboardInput;
use bevy::prelude::*;
use clap::{Arg, Command};
use ocw_client::menu::gpx_preview::{
    CANCEL_COMMAND, GAP_COMMAND, GpxPhase, GpxPreviewState, NAME_COMMAND, RIDE_COMMAND,
    TRIM_COMMAND,
};
use ocw_client::menu::join::TextField;
use ocw_client::menu::model::Action;
use ocw_client::menu::pages as sub;
use ocw_render::console::{ConsoleAppExt, ConsoleCommand, Permission};
use ocw_world::gpx_import::GapChoice;

use crate::join::FieldEnd;

/// What the app is asked to do.
#[derive(Debug, Clone, PartialEq)]
pub enum GpxRequest {
    /// Import the same GPX again with this *Trim near home* (G3) and this
    /// answer for its gaps (spec 4.7.5 Q5 (c)).
    Reimport {
        trim_near_home: bool,
        gap: GapChoice,
    },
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
    pub(crate) field: TextField,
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
        self.requests.push(GpxRequest::Reimport {
            trim_near_home: on,
            gap: p.gap,
        });
        Ok(format!(
            "trim near home {}: importing again",
            if on { "on" } else { "off" }
        ))
    }

    /// `gpx.gap ride-on|end|part N|next|prev`: the host's answer for a
    /// track that leaves the built world and comes back (spec 4.7.5 Q5
    /// (c)); a new answer imports again.
    fn gap(&mut self, how: &str) -> Result<String, String> {
        let busy = self.state.busy();
        let p = self.state.preview_mut().ok_or(if busy {
            "the GPX is still being imported"
        } else {
            "no imported GPX (import one first)"
        })?;
        if !p.asks_gap() {
            return Err("this GPX does not leave the built world and come back".into());
        }
        let n = p.parts.len();
        let choice = match how {
            "next" => p.gap.step(n, true),
            "prev" => p.gap.step(n, false),
            w => GapChoice::parse(w)
                .ok_or_else(|| format!("{w:?}: ride-on, end, part N, next or prev"))?,
        };
        if let GapChoice::Part(k) = choice
            && k >= n
        {
            return Err(format!("this GPX has {n} parts in the built world"));
        }
        if choice == p.gap {
            return Ok(format!("after a gap: {} already", choice.label(n)));
        }
        p.gap = choice;
        self.requests.push(GpxRequest::Reimport {
            trim_near_home: p.trim_near_home,
            gap: choice,
        });
        Ok(format!("after a gap: {}; importing again", choice.label(n)))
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
    let mut frame = crate::text_entry::frame(world, typed);
    let mut m = world.resource_mut::<GpxPreviewMenu>();
    let m = m.as_mut();
    let (_, end) = frame.edit(&mut m.field);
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
    crate::text_entry::finish(world, frame)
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
                Command::new(GAP_COMMAND)
                    .about("What the imported GPX does after it leaves the built world and comes back: ride on over the built roads, end there, or ride one part only (spec 4.7.5 Q5); changing it imports the GPX again")
                    .arg(
                        Arg::new("how")
                            .num_args(1..=2)
                            .default_value("next")
                            .help("ride-on, end, part N, next or prev"),
                    ),
                |world, m| {
                    let how: Vec<String> = m
                        .get_many::<String>("how")
                        .map(|v| v.cloned().collect())
                        .unwrap_or_default();
                    world.resource_mut::<GpxPreviewMenu>().gap(&how.join(" "))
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
            units: Default::default(),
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
            parts: Vec::new(),
            gap: GapChoice::RideOn,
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
                trim_near_home: false,
                gap: GapChoice::RideOn,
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

    /// Spec 4.7.5 Q5 (c): the host is asked what a GPX that leaves the
    /// built world and comes back rides – the row's lines step through
    /// the answers, each imports again with the trim kept; a part past
    /// the last and a GPX without a gap are refused.
    #[test]
    fn the_gap_row_asks_and_imports_again() {
        let mut app = app();
        let gappy = GpxPreview {
            parts: vec!["0 – 1.2 km".into(), "1.8 – 3.0 km".into()],
            ..preview()
        };
        app.world_mut()
            .resource_mut::<GpxPreviewMenu>()
            .set_phase(GpxPhase::Ready(Box::new(gappy.clone())));
        // The row's Enter line, as the menu sends it.
        let rows =
            ocw_client::menu::gpx_preview::rows(&app.world().resource::<GpxPreviewMenu>().state);
        let row = rows.iter().find(|r| r.label == "After a gap").unwrap();
        let Some(ocw_client::menu::pages::Activate::Command(line)) = row.confirm.clone() else {
            panic!("{row:?}")
        };
        assert_eq!(line, "gpx.gap end");
        run(&mut app, &line);
        run(&mut app, "gpx.gap part 2");
        run(&mut app, "gpx.gap part 3");
        let mut m = app.world_mut().resource_mut::<GpxPreviewMenu>();
        assert_eq!(
            m.take_requests(),
            [
                GpxRequest::Reimport {
                    trim_near_home: true,
                    gap: GapChoice::EndAtGap
                },
                GpxRequest::Reimport {
                    trim_near_home: true,
                    gap: GapChoice::Part(1)
                },
            ]
        );
        assert_eq!(m.state.preview().unwrap().gap, GapChoice::Part(1));
        // The trim row keeps the answer.
        run(&mut app, "gpx.trim off");
        let mut m = app.world_mut().resource_mut::<GpxPreviewMenu>();
        assert_eq!(
            m.take_requests(),
            [GpxRequest::Reimport {
                trim_near_home: false,
                gap: GapChoice::Part(1)
            }]
        );
        // Without a gap there is nothing to ask.
        m.set_phase(GpxPhase::Ready(Box::new(preview())));
        run(&mut app, "gpx.gap end");
        assert!(
            app.world_mut()
                .resource_mut::<GpxPreviewMenu>()
                .take_requests()
                .is_empty()
        );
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
            Some("Bea's hill ride_")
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
