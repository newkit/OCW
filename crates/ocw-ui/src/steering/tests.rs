//! The steering plate through the apps' glue (spec 3.4.3, 11.4.3 T4: at
//! the layer the rider sees it): plate angles into the ride client as the
//! device layer delivers them (`dev.steer`, the simulated plate), the
//! apps' per-frame `send_steer` (`apply_steering_device`, then the
//! intents to the in-memory server) – a lean intent comes out, a lost
//! plate straightens the rider, the settings reach the client, and a held
//! steer takes the junction's exit on the server too.

use std::time::Duration;

use bevy::time::TimeUpdateStrategy;
use ocw_client::client::ClientCore;
use ocw_protocol::v1::client_message::Msg as C;
use ocw_render::console::{ConsoleCorePlugin, ConsoleState};
use ocw_server::local::FrameServer;
use ocw_world::Route;

use super::*;

#[derive(Resource)]
struct Ride {
    client: ClientCore,
    server: FrameServer,
    /// The lean intents sent (mrad).
    leans: Vec<i32>,
    /// Log lines `apply_steering_device` returned.
    said: Vec<String>,
}

/// The trainer at 250 W, the server stepped, the prediction.
fn step_ride(time: Res<Time>, mut ride: ResMut<Ride>) {
    let now = time.elapsed_secs_f64();
    let Ride { client, server, .. } = &mut *ride;
    if let Some(m) = client.on_device_event(DeviceEvent::Power {
        watts: 250.0,
        cadence_rpm: Some(90.0),
        timestamp: Duration::from_secs_f64(now),
    }) {
        server.send(&m);
    }
    server.advance(time.delta_secs_f64());
    for m in server.drain() {
        let _ = client.on_server_message(&m, now);
    }
    client.predict_step();
}

/// What the apps' `send_steer` does each frame.
fn send_steer(time: Res<Time>, mut ride: ResMut<Ride>) {
    let now = time.elapsed_secs_f64();
    let Ride {
        client,
        server,
        leans,
        said,
    } = &mut *ride;
    if let Some(line) = client.apply_steering_device(now) {
        said.push(line);
    }
    if let Some(m) = client.steer_message(now) {
        if let Ok(C::Steer(s)) = ocw_protocol::decode_client(&m)
            && s.lean_steering
        {
            leans.push(s.lean_mrad);
        }
        server.send(&m);
    }
    if let Some(m) = client.turn_message() {
        server.send(&m);
    }
    if let Some(m) = client.heartbeat() {
        server.send(&m);
    }
}

fn app_with(core: ClientCore, server: FrameServer) -> App {
    let mut server = server;
    server.send(&core.hello());
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, ConsoleCorePlugin))
        .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_millis(
            20,
        )))
        .insert_resource(Ride {
            client: core,
            server,
            leans: Vec::new(),
            said: Vec::new(),
        })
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
        .add_systems(
            Update,
            (step_ride, send_steer).chain().in_set(crate::RideViewSet),
        )
        .add_plugins((crate::settings::SettingsPlugin, SteeringPlugin));
    app.world_mut().resource_mut::<ConsoleState>().permission = Permission::Dev;
    for _ in 0..200 {
        app.update();
        if client(&app).rider_id().is_some() {
            break;
        }
    }
    assert!(client(&app).rider_id().is_some(), "joined");
    app
}

fn client(app: &App) -> &ClientCore {
    &app.world().resource::<Ride>().client
}

fn run(app: &mut App, line: &str) {
    app.world_mut().resource_mut::<ConsoleState>().queue(line);
    app.update();
}

fn ride(app: &mut App, s: f64) {
    for _ in 0..(s * 50.0).round() as usize {
        app.update();
    }
}

/// Bug class of 11.4.3 T4: the plate's angle must reach the server as a
/// lean, not only the pure core's number.
#[test]
fn a_plate_angle_goes_out_as_a_lean_intent_and_a_lost_plate_straightens() {
    let route = Route::test_loop();
    let core = ClientCore::new(route.clone(), "Ada Rider", Default::default());
    let mut app = app_with(core, FrameServer::new(route, 0, 0.0));
    ride(&mut app, 3.0);
    assert!(client(&app).autodrive(), "autodrive before the plate");
    // Bars 12° right, held (not auto-centred: 12° is off the stored 0).
    run(&mut app, "dev.steer 12");
    ride(&mut app, 1.5);
    let c = client(&app);
    assert!(c.plate_steers() && !c.autodrive(), "the plate steers");
    let speed = c.state().speed;
    let want = ocw_client::steering::lean_for(12.0 - 1.5 * 2.5, speed);
    let lean = c.lean().unwrap();
    assert!((lean - want).abs() < 0.02, "lean {lean} vs {want}");
    let sent = *app.world().resource::<Ride>().leans.last().unwrap();
    assert!(sent > 0, "a right lean went out: {sent}");
    assert!(
        (f64::from(sent) / 1000.0 - lean).abs() < 0.05,
        "{sent} mrad vs {lean}"
    );
    // The server rides the curve: heading to the right.
    let own = c.rider_id().unwrap();
    let st = app
        .world()
        .resource::<Ride>()
        .server
        .server()
        .session()
        .rider_state(own)
        .unwrap();
    assert!(st.heading > 0.02 || st.lateral_offset > 0.5, "{st:?}");
    // Sensitivity through the setting's command reaches the client.
    run(&mut app, "steer.sensitivity 200");
    app.update();
    assert_eq!(client(&app).steerer().settings().sensitivity_pct, 200.0);
    // The plate stops: held, then straight and lost; the keys steer.
    run(&mut app, "dev.steer off");
    ride(&mut app, 2.0);
    let c = client(&app);
    assert!(!c.plate_steers());
    assert_eq!(c.lean(), Some(0.0));
    assert_eq!(*app.world().resource::<Ride>().leans.last().unwrap(), 0);
    let said = &app.world().resource::<Ride>().said;
    assert!(said.iter().any(|l| l == "Steering lost"), "{said:?}");
    // steer.status says so.
    run(&mut app, "steer.status");
}

/// A crossroads with 300 m arms: west (edge 0, towards the centre), east
/// (1), north (2, −z) and south (3, +z); the free ride starts on the west
/// arm heading east.
fn crossroads() -> std::sync::Arc<ocw_world::RoadNetwork> {
    use ocw_world::graph::{Edge, EdgeId, Oneway, RoadClass, RoadGraph, VertexId};
    let vertices = vec![
        [0.0, 0.0],
        [300.0, 0.0],
        [600.0, 0.0],
        [300.0, -300.0],
        [300.0, 300.0],
    ];
    let edges = [(0u32, 1u32), (1, 2), (1, 3), (1, 4)]
        .iter()
        .enumerate()
        .map(|(k, &(a, b))| Edge {
            id: EdgeId(900 + k as u64),
            from: VertexId(a),
            to: VertexId(b),
            points: vec![vertices[a as usize], vertices[b as usize]],
            class: RoadClass::Tertiary,
            name: Some(format!("Test road {k}")),
            width_m: 6.0,
            bridge: false,
            tunnel: false,
            dead_end_m: None,
            boundary: false,
            oneway: Oneway::No,
            bike: Default::default(),
            osm_way: k as i64,
            profile: Vec::new(),
        })
        .collect();
    std::sync::Arc::new(ocw_world::RoadNetwork::new(RoadGraph {
        edges,
        vertices,
        boundary_vertices: Default::default(),
    }))
}

/// Spec 2.2.1 with a plate: a held steer to the right while the junction
/// is ahead chooses its right exit, and the rider takes it on the client
/// and the server.
#[test]
fn steering_into_the_right_exit_takes_it() {
    let net = crossroads();
    let core = ClientCore::free_ride(net.clone(), "Ada Rider", Default::default());
    let server = FrameServer::new(
        ocw_server::Course::FreeRide {
            net,
            start: ocw_sim::FreeRideStart {
                edge: 0,
                offset_m: 150.0,
                forward: true,
            },
        },
        0,
        0.0,
    );
    let mut app = app_with(core, server);
    // The plate straight: it takes over and centres.
    run(&mut app, "dev.steer 0.3");
    let mut fan = false;
    for _ in 0..(40 * 50) {
        app.update();
        if client(&app).junction_active() {
            fan = true;
            break;
        }
    }
    assert!(fan, "the junction comes up");
    assert!(client(&app).plate_steers());
    // A short steer right, then straight again.
    run(&mut app, "dev.steer 12");
    ride(&mut app, 0.6);
    run(&mut app, "dev.steer 0.3");
    let said = app.world().resource::<Ride>().said.clone();
    assert!(
        said.iter().any(|l| l.starts_with("next junction")),
        "{said:?}"
    );
    // Through the junction and along the exit.
    for _ in 0..(60 * 50) {
        if client(&app).junction_view().is_none() {
            break;
        }
        app.update();
    }
    ride(&mut app, 4.0);
    let c = client(&app);
    let own = c.rider_id().unwrap();
    let dir = c.track().sample(c.state().distance).direction;
    let r = app.world().resource::<Ride>();
    let sd = r
        .server
        .server()
        .session()
        .rider_state(own)
        .unwrap()
        .distance;
    let sdir = r.server.server().session().track(own).sample(sd).direction;
    // South (+z) is right of east.
    assert!(dir[1] > 0.9, "client heads {dir:?}");
    assert!(sdir[1] > 0.9, "server heads {sdir:?}");
}

/// Devices → Steering through the glue (one Devices menu, 2026-12-11;
/// 11.4.3 T4): the simulated plate's angle on the page, and the page's
/// lines – Calibrate, Cancel, Centre now, a setting, Disconnect and
/// forget – reach the ride client.
#[test]
fn the_steering_page_shows_the_plate_and_its_rows_reach_the_client() {
    use ocw_client::menu::pages::{Activate, Page, Row};
    let route = Route::test_loop();
    let core = ClientCore::new(route.clone(), "Bea Climber", Default::default());
    let mut app = app_with(core, FrameServer::new(route, 0, 0.0));
    let page = |app: &App| {
        let s = app
            .world()
            .resource::<crate::settings::UserSettings>()
            .settings
            .clone();
        ocw_client::menu::devices::page_rows(
            Page::Steering,
            &crate::menu::devices_info(app.world()),
            &s,
        )
    };
    let line = |rows: &[Row], label: &str| match rows
        .iter()
        .find(|r| r.label == label)
        .and_then(|r| r.confirm.clone())
    {
        Some(Activate::Command(l)) => l,
        other => panic!("{label}: {other:?} in {rows:?}"),
    };
    // No plate: the search and the settings.
    let rows = page(&app);
    assert_eq!(rows[0].label, "No steering device");
    assert!(rows.iter().any(|r| r.label == "Sensitivity (%)"));
    // The simulated plate at 10° right: its angle on the page.
    run(&mut app, "dev.steer 10");
    ride(&mut app, 0.5);
    let rows = page(&app);
    assert_eq!(rows[0].label, "Steering plate");
    assert_eq!(rows[0].value.as_deref(), Some("steering"));
    let angle = rows.iter().find(|r| r.label == "Angle").unwrap();
    assert!(
        angle.value.as_deref().unwrap().starts_with('+'),
        "{angle:?}"
    );
    let home = crate::menu::devices_info(app.world());
    assert!(
        ocw_client::menu::steering::summary(&home.steering)
            .starts_with("Steering plate, connected, +")
    );
    // Calibrate starts the wizard; the row then cancels it.
    run(&mut app, &line(&rows, "Calibrate"));
    assert!(client(&app).steerer().calibrating());
    let rows = page(&app);
    run(&mut app, &line(&rows, "Cancel the calibration"));
    assert!(!client(&app).steerer().calibrating());
    // Centre now: the bars as they are are straight.
    let l = line(&page(&app), "Centre now");
    run(&mut app, &l);
    assert!((client(&app).steerer().centre() - 10.0).abs() < 0.5);
    // Invert (a setting row) reaches the client.
    let l = line(&page(&app), "Invert");
    run(&mut app, &l);
    app.update();
    assert!(client(&app).steerer().settings().invert);
    // Disconnect and forget: no plate any more.
    let l = line(&page(&app), "Disconnect and forget");
    run(&mut app, &l);
    ride(&mut app, 0.2);
    assert_eq!(page(&app)[0].label, "No steering device");
}
