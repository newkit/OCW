//! The slim navigation bar through the app's layers (spec 3.2 *The slim
//! bar*): a free ride on the in-memory server past junctions, the shared
//! touch controls, settings and console, the HUD's layout and the bar's
//! nodes – on an upright phone, and on the windows where nothing changes.

use std::sync::Arc;
use std::time::Duration;

use bevy::input::touch::{TouchInput, TouchPhase};
use bevy::math::{Affine2, Rect};
use bevy::prelude::*;
use bevy::time::TimeUpdateStrategy;
use bevy::window::PrimaryWindow;
use ocw_client::client::ClientCore;
use ocw_render::RideView;
use ocw_render::console::{ConsoleCorePlugin, ConsoleState};
use ocw_render::hud_fit::{HudFitPlugin, HudLayout};
use ocw_render::navi_bar;
use ocw_render::navi_map::{self, MapAvoid, MapFitSet, NaviMapInfo, ShowMap};
use ocw_render::navi_screens::{NaviScreen, NaviScreens, NaviShown, update_screens};
use ocw_render::safe_area::SafeArea;
use ocw_render::touch_hud::{TouchHud, chevron_rects};
use ocw_server::local::FrameServer;
use ocw_world::RoadNetwork;

/// A straight road along x with crossroads at `at` (m), each with two side
/// roads, 900 m of road after the last.
fn road(at: &[f64]) -> Arc<RoadNetwork> {
    use ocw_world::graph::{Edge, EdgeId, Oneway, RoadClass, RoadGraph, VertexId};
    let mut vertices = vec![[0.0, 0.0]];
    let mut pairs = Vec::new();
    let mut last = 0;
    for x in at {
        let v = vertices.len();
        vertices.extend([[*x, 0.0], [*x, -400.0], [*x, 400.0]]);
        pairs.extend([(last, v), (v, v + 1), (v, v + 2)]);
        last = v;
    }
    pairs.push((last, vertices.len()));
    vertices.push([at.last().unwrap() + 900.0, 0.0]);
    let edges = pairs
        .iter()
        .enumerate()
        .map(|(k, &(a, b))| Edge {
            id: EdgeId(700 + k as u64),
            from: VertexId(a as u32),
            to: VertexId(b as u32),
            points: vec![vertices[a], vertices[b]],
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
    Arc::new(RoadNetwork::new(RoadGraph {
        edges,
        vertices,
        boundary_vertices: Default::default(),
    }))
}

#[derive(Resource)]
struct Ride {
    client: ClientCore,
    server: FrameServer,
}

/// The ride and its view, as the apps' connection glue does.
fn step_ride(time: Res<Time>, mut ride: ResMut<Ride>, mut view: ResMut<RideView>) {
    let now = time.elapsed_secs_f64();
    let Ride { client, server } = &mut *ride;
    if let Some(m) = client.on_device_event(ocw_devices::DeviceEvent::Power {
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
    view.riders = client.view(now, 0.0);
    view.paths = client.paths();
    view.junction = client.junction_view();
}

/// One of the touch chevrons' boxes.
#[derive(Component)]
struct ChevronBox(usize);

/// The chevrons as the HUD draws them (no UI layout runs here).
fn place_chevrons(
    layout: Res<HudLayout>,
    touch: Res<TouchHud>,
    mut boxes: Query<(
        &ChevronBox,
        &mut Node,
        &mut ComputedNode,
        &mut UiGlobalTransform,
    )>,
) {
    for (i, mut n, mut c, mut t) in &mut boxes {
        let r = chevron_rects(layout.ui_px)[i.0];
        n.display = if touch.hints() {
            Display::Flex
        } else {
            Display::None
        };
        c.size = r.size();
        c.inverse_scale_factor = 1.0;
        *t = UiGlobalTransform::from(Affine2::from_translation(r.center()));
    }
}

const UPRIGHT: SafeArea = SafeArea {
    top: 59.0,
    right: 0.0,
    bottom: 34.0,
    left: 0.0,
};

/// A ride at 50 frames a second towards the crossroads `at` in a window of
/// `w` × `h` logical px with the touch controls on, the Ride screen set to
/// cadence, power, gradient and speed.
fn app(w: f32, h: f32, safe: SafeArea, at: &[f64]) -> App {
    let net = road(at);
    let client = ClientCore::free_ride(net.clone(), "Ada Rider", Default::default());
    let mut server = FrameServer::new(
        ocw_server::Course::FreeRide {
            net,
            start: ocw_sim::FreeRideStart {
                edge: 0,
                offset_m: 50.0,
                forward: true,
            },
        },
        0,
        0.0,
    );
    server.send(&client.hello());
    let mut app = App::new();
    app.add_plugins((
        MinimalPlugins,
        bevy::input::InputPlugin,
        ConsoleCorePlugin,
        HudFitPlugin,
    ))
    .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_millis(
        20,
    )))
    .insert_resource(RideView::new(ocw_world::Route::test_loop()))
    .insert_resource(Ride { client, server })
    .insert_resource(safe)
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
    });
    navi_map::add_logic(&mut app);
    navi_map::add_fit(&mut app);
    app.add_systems(Startup, navi_bar::spawn)
        .add_systems(Update, step_ride.in_set(crate::RideViewSet))
        .add_systems(
            Update,
            (
                place_chevrons.before(MapFitSet),
                (update_screens, navi_bar::draw).chain().after(MapFitSet),
            ),
        )
        .add_plugins((
            crate::settings::SettingsPlugin,
            crate::touch::TouchSteerPlugin,
        ));
    let mut window = Window::default();
    window.resolution.set(w, h);
    app.world_mut().spawn((window, PrimaryWindow));
    for i in 0..2 {
        app.world_mut().spawn((
            Node::default(),
            InheritedVisibility::VISIBLE,
            ChevronBox(i),
            MapAvoid,
        ));
    }
    for line in [
        "set controls.touch_steer on",
        "set display.navi_auto off",
        "set display.navi_ride cadence,power,gradient,speed",
        "hud.navi ride",
    ] {
        app.world_mut()
            .resource_mut::<ConsoleState>()
            .queue(line.to_string());
    }
    for _ in 0..100 {
        app.update();
    }
    let ride = app.world().resource::<Ride>();
    assert!(ride.client.rider_id().is_some(), "joined");
    app
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Shows {
    Full,
    Bar,
    Nothing,
}

fn shows(app: &App) -> Shows {
    let i = app.world().resource::<NaviMapInfo>();
    match (i.rect, i.bar) {
        (Some(_), None) => Shows::Full,
        (None, Some(_)) => Shows::Bar,
        (None, None) => Shows::Nothing,
        both => panic!("the navi and its bar at once: {both:?}"),
    }
}

fn picker(app: &App) -> bool {
    app.world().resource::<RideView>().junction.is_some()
}

/// The texts of the bar's shown cells, as drawn.
fn drawn(app: &mut App) -> Vec<String> {
    let w = app.world_mut();
    let shown = w
        .query_filtered::<&Node, With<navi_bar::Bar>>()
        .single(w)
        .unwrap()
        .display
        == Display::Flex;
    if !shown {
        return Vec::new();
    }
    let mut out: Vec<(usize, String)> = w
        .query::<(&navi_bar::BarLabel, &Text)>()
        .iter(w)
        .map(|(l, t)| (l.0, t.0.clone()))
        .collect();
    out.sort();
    let cells = w.resource::<NaviShown>().bar.len();
    out.into_iter().take(cells).map(|(_, t)| t).collect()
}

/// Rides until `done`, at most `s` seconds.
fn ride_until(app: &mut App, s: f64, what: &str, done: impl Fn(&App) -> bool) {
    for _ in 0..(s * 50.0) as usize {
        if done(app) {
            return;
        }
        app.update();
    }
    panic!("{what}: not within {s} s");
}

/// An upright phone past three crossroads, the second 320 m after the
/// first and the third 185 m after the second: full navi, bar, full navi,
/// bar (one, over both close junctions, though the picker goes between
/// them), full navi – each for seconds, never nothing, the picker never
/// over the full navi.
#[test]
fn past_close_junctions_the_bar_and_the_navi_take_turns_calmly() {
    let mut app = app(430.0, 932.0, UPRIGHT, &[450.0, 770.0, 955.0]);
    let mut spans: Vec<(Shows, usize)> = Vec::new();
    let mut gap = 0;
    for _ in 0..(180 * 50) {
        app.update();
        let now = shows(&app);
        assert!(
            !(picker(&app) && now == Shows::Full),
            "the picker over the navi"
        );
        match spans.last_mut() {
            Some((s, n)) if *s == now => *n += 1,
            _ => spans.push((now, 1)),
        }
        let x = app
            .world()
            .resource::<RideView>()
            .local()
            .unwrap()
            .state
            .distance;
        if x > 700.0 && x < 900.0 && !picker(&app) {
            gap += 1;
        }
        if spans.len() == 5 && spans[4].1 > 100 {
            break;
        }
    }
    let kinds: Vec<Shows> = spans.iter().map(|s| s.0).collect();
    use Shows::{Bar, Full};
    assert_eq!(kinds, [Full, Bar, Full, Bar, Full], "{spans:?}");
    assert!(
        spans[..4].iter().all(|(_, n)| *n >= 5 * 50),
        "each at least 5 s: {spans:?}"
    );
    assert!(gap > 25, "the picker went between the close ones: {gap}");
}

/// The bar has the values of the rider's own Ride screen, in its place on
/// the window; a tap on it shows the next screen's values, as a tap on the
/// navi does, and does not steer; the screen is still there on the full
/// navi afterwards.
#[test]
fn the_bar_has_the_configured_values_and_a_tap_shows_the_next_screen() {
    let mut app = app(430.0, 932.0, UPRIGHT, &[450.0]);
    assert_eq!(shows(&app), Shows::Full);
    assert_eq!(drawn(&mut app), Vec::<String>::new());
    ride_until(&mut app, 90.0, "the bar", |a| shows(a) == Shows::Bar);
    app.update();
    assert_eq!(drawn(&mut app), ["Cadence", "Power", "Gradient"]);
    let shown = app.world().resource::<NaviShown>();
    assert_eq!(shown.screen, Some(NaviScreen::Ride));
    assert_eq!(shown.bar[1].value, "250");
    let [x, y, w, h] = app.world().resource::<NaviMapInfo>().bar.unwrap().screen;
    let r = Rect::new(x, y, x + w, y + h);
    assert!(r.max.x < 430.0 && r.max.y < 932.0 - 34.0, "{r:?}");
    let line = |a: &App| a.world().resource::<Ride>().client.line_target();
    let before = line(&app);
    for phase in [TouchPhase::Started, TouchPhase::Ended] {
        app.world_mut().write_message(TouchInput {
            phase,
            position: r.center(),
            window: Entity::PLACEHOLDER,
            force: None,
            id: 1,
        });
        app.update();
    }
    app.update();
    let next = app.world().resource::<NaviScreens>().shown(true);
    assert_eq!(next, Some(NaviScreen::Climb));
    // No climb ahead: the values of a screen without fields.
    assert_eq!(drawn(&mut app), ["Next turn", "Gradient", "Power"]);
    assert_eq!(line(&app), before, "the tap did not steer");
    ride_until(&mut app, 60.0, "the full navi", |a| shows(a) == Shows::Full);
    app.update();
    assert_eq!(
        app.world().resource::<NaviShown>().screen,
        Some(NaviScreen::Climb)
    );
}

/// Switched off with N the navi stays away: no bar at the junction either.
#[test]
fn no_bar_with_the_navi_switched_off() {
    let mut app = app(430.0, 932.0, UPRIGHT, &[450.0]);
    app.world_mut().resource_mut::<ShowMap>().0 = false;
    ride_until(&mut app, 90.0, "the picker", picker);
    for _ in 0..50 {
        app.update();
        assert_eq!(shows(&app), Shows::Nothing);
        assert!(drawn(&mut app).is_empty());
    }
}

/// A phone held sideways, a tablet and desktop windows: the same before,
/// at and after a junction, never a bar.
#[test]
fn other_windows_do_not_change_at_a_junction() {
    let side = SafeArea {
        top: 0.0,
        right: 59.0,
        bottom: 21.0,
        left: 59.0,
    };
    for (w, h, safe) in [
        (932.0, 430.0, side),
        (640.0, 360.0, SafeArea::default()),
        (820.0, 1180.0, SafeArea::default()),
        (1280.0, 720.0, SafeArea::default()),
        (1920.0, 1080.0, SafeArea::default()),
    ] {
        let mut app = app(w, h, safe, &[400.0]);
        let rect = |a: &App| a.world().resource::<NaviMapInfo>().rect;
        let before = rect(&app);
        // The navi stands beside the picker on tablets and desktops.
        assert_eq!(before.is_some(), h > 500.0, "{w}×{h}: {before:?}");
        assert!(!picker(&app));
        let same = |app: &App| {
            assert!(shows(app) != Shows::Bar, "{w}×{h}");
            assert_eq!(rect(app), before, "{w}×{h}");
        };
        ride_until(&mut app, 90.0, "the picker", |a| {
            same(a);
            picker(a)
        });
        ride_until(&mut app, 60.0, "past it", |a| {
            same(a);
            !picker(a)
        });
    }
}
