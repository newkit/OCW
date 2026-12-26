//! The exit of a roundabout a rider in free ride takes who presses nothing
//! (spec 2.2.1 *Off the roundabout*), shared by both apps: the setting
//! `ride.roundabout_exit` and its console command, and the messages that
//! keep the server's rider on the same rule as the prediction.

use bevy::prelude::*;
use clap::{Arg, Command};
use ocw_render::console::{ConsoleAppExt, ConsoleCommand, Permission};
use ocw_world::network::ring::RingExit;

/// The choice of the console command (the setting applies through it), for
/// the next session too.
#[derive(Resource, Debug, Clone, Copy)]
struct Chosen(RingExit);

pub struct RoundaboutPlugin;

impl Plugin for RoundaboutPlugin {
    fn build(&self, app: &mut App) {
        register_commands(app);
        app.add_systems(Update, send_changes);
    }
}

pub fn register_commands(app: &mut App) {
    app.console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("ride.roundabout_exit")
            .about("The exit of a roundabout you take in a free ride when you press nothing: straight on, the main road, the first exit or a random one; from the next roundabout on")
            .arg(
                Arg::new("exit")
                    .required(true)
                    .value_parser(RingExit::ALL.map(RingExit::id)),
            ),
        |world, m| {
            let id = m.get_one::<String>("exit").expect("required");
            let exit = RingExit::from_id(id).ok_or("no such exit")?;
            world.insert_resource(Chosen(exit));
            if let Some(mut c) = crate::client_mut(world) {
                c.set_roundabout_exit(exit);
            }
            Ok(format!("roundabout exit with no key: {}", exit.label()))
        },
    ));
}

/// The rider's choice for a new session's hello: the console command's,
/// else the saved setting's.
pub fn exit_at_start(world: &World) -> RingExit {
    if let Some(c) = world.get_resource::<Chosen>() {
        return c.0;
    }
    world
        .get_resource::<crate::settings::UserSettings>()
        .and_then(|s| RingExit::from_id(&s.value("ride.roundabout_exit").to_string()))
        .unwrap_or_default()
}

/// Sends what the client has to say about the setting (a change, a new
/// path).
fn send_changes(world: &mut World) {
    while let Some(m) = crate::client_mut(world).and_then(|mut c| c.roundabout_message()) {
        if !crate::send(world, m) {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use ocw_client::client::ClientCore;
    use ocw_render::console::{ConsoleCorePlugin, ConsoleState};
    use ocw_server::local::FrameServer;
    use ocw_world::RoadNetwork;
    use ocw_world::graph::{Edge, EdgeId, Oneway, RoadClass, RoadGraph, VertexId};

    use super::*;

    #[derive(Resource)]
    struct Ride {
        client: ClientCore,
        server: FrameServer,
    }

    /// A straight road of 2 km.
    fn road() -> Arc<RoadNetwork> {
        let vertices = vec![[0.0, 0.0], [2000.0, 0.0]];
        Arc::new(RoadNetwork::new(RoadGraph {
            edges: vec![Edge {
                id: EdgeId(1),
                from: VertexId(0),
                to: VertexId(1),
                points: vertices.clone(),
                class: RoadClass::Residential,
                name: None,
                width_m: 6.0,
                bridge: false,
                tunnel: false,
                dead_end_m: None,
                boundary: false,
                oneway: Oneway::No,
                bike: Default::default(),
                osm_way: 1,
                profile: Vec::new(),
            }],
            vertices,
            boundary_vertices: Default::default(),
        }))
    }

    fn step(world: &mut World) {
        let mut ride = world.resource_mut::<Ride>();
        let Ride { client, server } = &mut *ride;
        server.advance(0.02);
        for m in server.drain() {
            let _ = client.on_server_message(&m, 0.0);
        }
        client.predict_step();
    }

    fn app(exit: RingExit) -> App {
        let net = road();
        let mut client = ClientCore::free_ride(net.clone(), "Ada Rider", Default::default());
        client.set_roundabout_exit(exit);
        let start = ocw_sim::FreeRideStart {
            edge: 0,
            offset_m: 100.0,
            forward: true,
        };
        let mut server = FrameServer::with_config(
            ocw_server::Course::FreeRide { net, start },
            ocw_server::local::local_config(0, 0.0),
        );
        server.send(&client.hello());
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, ConsoleCorePlugin))
            .insert_resource(Ride { client, server })
            .insert_resource(crate::RideAccess {
                client: |w| w.get_resource::<Ride>().map(|r| &r.client),
                client_mut: |w| {
                    w.get_resource_mut::<Ride>()
                        .map(|r| r.map_unchanged(|r| &mut r.client))
                },
                send: |w, bytes| {
                    if let Some(mut r) = w.get_resource_mut::<Ride>() {
                        r.server.send(&bytes);
                    }
                },
            })
            .add_systems(PreUpdate, step)
            .add_plugins((crate::settings::SettingsPlugin, RoundaboutPlugin));
        for _ in 0..20 {
            app.update();
        }
        app
    }

    /// What the server takes the rider off a roundabout by.
    fn on_server(app: &App) -> Option<RingExit> {
        let r = app.world().resource::<Ride>();
        r.server
            .server()
            .session()
            .roundabout_exit(r.client.rider_id()?)
    }

    fn command(app: &mut App, line: &str) {
        app.world_mut().resource_mut::<ConsoleState>().queue(line);
        app.update();
        app.update();
    }

    /// The menu's line reaches the client and the server's rider, and the
    /// next session's hello.
    #[test]
    fn the_setting_reaches_the_client_and_the_server() {
        let mut app = app(RingExit::default());
        assert_eq!(on_server(&app), Some(RingExit::Straight));
        assert_eq!(exit_at_start(app.world()), RingExit::Straight);
        for exit in [RingExit::First, RingExit::Random, RingExit::MainRoad] {
            command(&mut app, &format!("set ride.roundabout_exit {}", exit.id()));
            let c = &app.world().resource::<Ride>().client;
            assert_eq!(c.roundabout_exit(), exit);
            assert_eq!(on_server(&app), Some(exit));
            assert_eq!(exit_at_start(app.world()), exit);
        }
        command(&mut app, "ride.roundabout_exit left");
        assert_eq!(on_server(&app), Some(RingExit::MainRoad), "refused");
    }

    #[test]
    fn a_saved_choice_goes_with_the_hello() {
        assert_eq!(on_server(&app(RingExit::First)), Some(RingExit::First));
        let mut world = World::new();
        let mut s = crate::settings::UserSettings::load(None).0;
        s.settings.set("ride.roundabout_exit", "random").unwrap();
        world.insert_resource(s);
        assert_eq!(exit_at_start(&world), RingExit::Random);
    }

    /// One row in both apps, within the six of a page.
    #[test]
    fn both_apps_have_the_row() {
        use ocw_client::menu::pages::{Page, rows};
        let s = ocw_client::settings::Settings::default();
        let page = rows(Page::RidingAids, &s, &Default::default());
        assert!(page.len() <= 6, "the ten-foot rule");
        let row = page
            .iter()
            .find(|r| r.label.starts_with("Roundabout exit"))
            .unwrap();
        assert_eq!(row.value.as_deref(), Some("straight on"));
        // One line for every choice ("Proximity arrow and bell: < off >" is
        // the longest that is known to fit): a second line takes the room of
        // the page's note, which says what the setting does.
        for exit in RingExit::ALL {
            let chars = row.label.len() + exit.label().len();
            assert!(chars <= "Proximity arrow and bell".len() + 3, "{exit:?}");
        }
        for p in [crate::Platform::Desktop, crate::Platform::Browser] {
            assert!(ocw_client::settings::applies("ride.roundabout_exit", p));
        }
    }
}
