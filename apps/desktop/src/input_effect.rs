//! The input → effect table of the desktop app (spec 11.4.3 T2): every
//! bindable action × keyboard / gamepad / touch, pressed through the
//! desktop's real glue – `connection.rs` (the session, `send_steer`),
//! `input.rs`, the restart, video, monitor, Strava and voice systems, the
//! shared `ocw_ui` plugins – on the app's own stepped server (the
//! `--capture` link: the server ticks with the client's fixed steps, so
//! the rows are exact and the server's state can be read); each row
//! checks the effect on the server where there is one and back in the
//! client's view. The cells come from `ocw_ui::input_effect::cells`: a
//! new action, or a device an action gains, fails
//! [`every_action_has_a_row_on_every_device`] until it has its row here
//! (the browser's table is `apps/web/src/input_effect.rs`).

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use bevy::input::mouse::{AccumulatedMouseMotion, AccumulatedMouseScroll};
use bevy::prelude::*;
use bevy::time::TimeUpdateStrategy;
use bevy::window::{Monitor, PrimaryWindow, WindowMode};
use clap::Parser;
use ocw_client::bindings::Action;
use ocw_client::client::ClientCore;
use ocw_render::RideView;
use ocw_render::console::{ConsoleCorePlugin, ConsoleState, Permission};
use ocw_server::GameServer;
use ocw_ui::input_effect::{self as ie, Glue, Via};
use ocw_world::{RoadNetwork, Route, RoutePlan, Segment};

use crate::connection::{ClientState, FreeRideSetup, Link, ServerLink};

/// What a row rides on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fixture {
    /// The test loop (a route).
    Route,
    /// A route on the test grid (`ocw_world::plan::test_grid`): east
    /// along the row z = 200 m from 100 m before the crossroads at
    /// (200, 200) – exits left (north), straight (the route) and right
    /// (south).
    Graph,
    /// The off-road test world (`ocw_sim::offroad::test_world`): a free
    /// ride on its road, a meadow with a 40 % ramp beside it.
    OffRoad,
}

fn fixture(a: Action) -> Fixture {
    match a {
        Action::UTurn | Action::Rejoin | Action::ExitLeft | Action::ExitRight => Fixture::Graph,
        _ => Fixture::Route,
    }
}

/// The edge from vertex `a` to `b` of the grid.
fn edge(net: &RoadNetwork, a: u32, b: u32) -> usize {
    (0..net.graph().edges.len())
        .find(|&e| net.edge(e).from.0 == a && net.edge(e).to.0 == b)
        .expect("a grid edge")
}

/// The graph fixture: the network and the route along row 1.
pub(crate) fn grid_route() -> (Arc<RoadNetwork>, Arc<RoutePlan>) {
    let net = Arc::new(ocw_world::plan::test_grid());
    let steps = vec![
        Segment::Edge {
            edge: edge(&net, 4, 5),
            from_m: 100.0,
            to_m: 200.0,
        },
        Segment::whole(&net, edge(&net, 5, 6), true),
        Segment::whole(&net, edge(&net, 6, 7), true),
    ];
    let plan = RoutePlan::new(&net, "Grid row", steps, false).expect("a continuous route");
    (net, Arc::new(plan))
}

struct Rig {
    app: App,
    dir: PathBuf,
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Rig {
    /// The desktop's ride glue on its stepped server, 20 ms a frame,
    /// joined.
    fn new(f: Fixture, name: &str) -> Self {
        Self::new_with(f, name, &["--virtual", "--power", "250"])
    }

    /// [`Self::new`] with the power arguments `power_args` (e.g. the show
    /// mode's `--virtual --power 500`, or none: no remembered devices,
    /// the virtual trainer at its default).
    fn new_with(f: Fixture, name: &str, power_args: &[&str]) -> Self {
        let dir =
            std::env::temp_dir().join(format!("ocw-input-effect-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a temp dir");
        let d = |s: &str| dir.join(s).to_string_lossy().into_owned();
        let (frames, videos, devices) = (d("frames"), d("videos"), d("devices.toml"));
        // No remembered devices (never the machine's file: a build
        // machine may remember a real trainer).
        let mut argv = vec!["ocw-desktop", "--bots", "0", "--devices-file", &devices];
        argv.extend_from_slice(power_args);
        argv.extend(["--capture", &frames, "--video-dir", &videos]);
        let args = crate::Args::parse_from(argv);
        let route = Route::test_loop();
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, ConsoleCorePlugin))
            .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_millis(
                20,
            )))
            .insert_resource(Time::<Fixed>::from_hz(f64::from(ocw_core::SIM_TICK_HZ)))
            .add_message::<AppExit>()
            .init_resource::<ButtonInput<KeyCode>>()
            .init_resource::<ButtonInput<MouseButton>>()
            .init_resource::<AccumulatedMouseMotion>()
            .init_resource::<AccumulatedMouseScroll>()
            .init_resource::<ocw_render::stamp::MediaNow>()
            .insert_resource(args)
            .insert_resource(RideView::new(route.clone()))
            .insert_resource(crate::connection::Ghosts(None))
            // The default settings, never the machine's file.
            .insert_resource(ocw_ui::settings::UserSettings {
                settings: Default::default(),
                store: None,
            })
            .insert_resource(crate::recording::Recording {
                recorder: ocw_client::recording::RideRecorder::new("Loop"),
                dir: Some(dir.join("rides")),
                enabled: true,
                hearts_start: None,
                workout: None,
                virtual_s: Vec::new(),
            });
        ie::add_touches(&mut app);
        if f == Fixture::Graph {
            let (net, plan) = grid_route();
            app.insert_resource(FreeRideSetup {
                net,
                start: ocw_sim::FreeRideStart {
                    edge: 0,
                    offset_m: 0.0,
                    forward: true,
                },
                projection: ocw_world::geo::Projection::local(47.0, 9.5),
                plan: Some(plan),
            });
        }
        if f == Fixture::OffRoad {
            app.insert_resource(FreeRideSetup {
                net: ocw_sim::offroad::test_world::world(),
                start: ocw_sim::FreeRideStart {
                    edge: 0,
                    offset_m: 100.0,
                    forward: true,
                },
                projection: ocw_world::geo::Projection::local(47.14, 9.52),
                plan: None,
            });
        }
        // The window and a screen (fullscreen), the camera (its reset).
        app.world_mut().spawn((Window::default(), PrimaryWindow));
        app.world_mut().spawn(Monitor {
            name: Some("Test screen".into()),
            physical_height: 1080,
            physical_width: 1920,
            physical_position: IVec2::ZERO,
            refresh_rate_millihertz: Some(60_000),
            scale_factor: 1.0,
            video_modes: Vec::new(),
        });
        app.add_plugins(crate::settings::SettingsPlugin)
            .add_plugins((
                crate::connection::ConnectionPlugin { route },
                crate::devices::DevicesPlugin,
                crate::input::InputPlugin,
                crate::god::GodPlugin,
                crate::monitor::MonitorPlugin,
                crate::restart::RestartPlugin,
                crate::video::VideoPlugin,
                crate::strava::StravaPlugin {
                    config_dir: Some(dir.join("config")),
                    ignore_env: true,
                    fake_strava: true,
                },
                crate::voice::VoicePlugin,
                ocw_ui::bindings::BindingsPlugin,
                ocw_ui::touch::TouchSteerPlugin,
                ocw_render::camera::CameraPlugin,
            ));
        app.world_mut().resource_mut::<ConsoleState>().permission = Permission::Dev;
        let mut rig = Self { app, dir };
        for _ in 0..500 {
            rig.app.update();
            if rig.client().rider_id().is_some() && !rig.view().riders.is_empty() {
                break;
            }
        }
        assert!(rig.client().rider_id().is_some(), "joined");
        rig.frames(10);
        rig
    }

    fn frames(&mut self, n: usize) {
        for _ in 0..n {
            self.app.update();
        }
    }

    /// Runs frames until `done` (at most `max`); whether it came.
    fn until(&mut self, max: usize, done: impl Fn(&Self) -> bool) -> bool {
        for _ in 0..max {
            if done(self) {
                return true;
            }
            self.app.update();
        }
        done(self)
    }

    /// Runs frames until `done`, waiting real time between them (at most
    /// `max_s` seconds): the virtual trainer is a thread that sends its
    /// samples by the wall clock, not by the frames' game time.
    fn until_wall(&mut self, max_s: f64, done: impl Fn(&Self) -> bool) -> bool {
        let end = std::time::Instant::now() + Duration::from_secs_f64(max_s);
        while std::time::Instant::now() < end {
            if done(self) {
                return true;
            }
            self.app.update();
            std::thread::sleep(Duration::from_millis(10));
        }
        done(self)
    }

    fn client(&self) -> &ClientCore {
        &self.app.world().resource::<ClientState>().0
    }

    fn client_mut(&mut self) -> Mut<'_, ClientCore> {
        self.app
            .world_mut()
            .resource_mut::<ClientState>()
            .map_unchanged(|c| &mut c.0)
    }

    fn view(&self) -> &RideView {
        self.app.world().resource::<RideView>()
    }

    fn own(&self) -> ocw_core::RiderId {
        self.client().rider_id().expect("joined")
    }

    /// Reads the stepped server.
    fn server<R>(&self, f: impl FnOnce(&GameServer) -> R) -> R {
        let link = self.app.world().resource::<Link>();
        let guard = link.server.lock().expect("not poisoned");
        match &*guard {
            ServerLink::Stepped(s) => f(s.server()),
            _ => panic!("the rows ride on the stepped server"),
        }
    }

    /// The own rider on the server: its snapshot row.
    fn on_server(&self) -> ocw_sim::RiderSnapshot {
        let own = self.own();
        self.server(|s| {
            s.session()
                .snapshot()
                .into_iter()
                .find(|r| r.id == own)
                .expect("the own rider on the server")
        })
    }

    /// The own rider's place on the server (x, z).
    fn server_xz(&self) -> [f64; 2] {
        let own = self.own();
        self.server(|s| {
            let d = s.session().rider_state(own).expect("riding").distance;
            let p = s.session().track(own).sample(d).position;
            [p[0], p[2]]
        })
    }

    /// The own rider as the client's view draws it (x, z).
    fn view_xz(&self) -> [f64; 2] {
        let own = self.own();
        let r = self
            .view()
            .riders
            .iter()
            .find(|r| r.id == own)
            .expect("the own rider in the view");
        let p = self.client().track().sample(r.state.distance).position;
        [p[0], p[2]]
    }

    /// The server and the client's view agree on where the rider is.
    fn assert_view_follows_server(&self) {
        let (s, v) = (self.server_xz(), self.view_xz());
        assert!(
            (s[0] - v[0]).hypot(s[1] - v[1]) < 3.0,
            "server {s:?} vs view {v:?}"
        );
    }

    fn log(&self) -> String {
        self.app.world().resource::<ConsoleState>().log().join("\n")
    }

    fn press(&mut self, a: Action, via: Via, hold: usize) {
        ie::press(&mut self.app, a, via, hold);
    }
}

/// The Stop row: the soft lock at 0 W (spec 3.2 *Soft lock at 0 W*,
/// decided 2026-12-21) through the app's glue by `via` (the key, the
/// pad's left trigger, a finger on the bottom zone): held from the ride's
/// power ↓ ends at 0 W and the rider coasts (the HUD's hint says how to
/// brake) – never the brake, never the reverse; let go and put down
/// again it brakes on the server to a stop; held on it stays standing
/// (the hint says how to reverse); let go and put down again at the
/// standstill it reverses on the server at walking pace; Faster rides
/// forward again at once.
macro_rules! soft_lock_row {
    ($r:expr, $via:expr) => {{
        use ocw_client::input::{HINT_BRAKE, HINT_REVERSE};
        use ocw_sim::physics::REVERSE_MAX_MPS;
        let (r, via) = (&mut $r, $via);
        r.frames(300);
        assert!(r.on_server().state.speed > 2.0, "{:?}", r.on_server().state);
        // Held: down to 0 W and it stays there.
        ie::stop_down(&mut r.app, via);
        for _ in 0..100 {
            ie::held_frame(&mut r.app);
            assert!(r.client().power_w() >= 0.0, "never below 0 W");
            assert!(!r.client().braking(), "never the brake while held");
        }
        assert_eq!(r.client().power_w(), 0.0, "0 W");
        assert_eq!(r.client().key_hint(), Some(HINT_BRAKE));
        assert!(r.client().power_status(false).contains(HINT_BRAKE));
        assert!(r.on_server().power_w == 0.0, "the server rides 0 W");
        assert!(r.on_server().state.speed > 0.5, "coasting");
        ie::stop_up(&mut r.app, via);
        r.frames(2);
        assert_eq!(r.client().key_hint(), None);
        // Put down again: the brake, to a stop, and standing while held.
        ie::stop_down(&mut r.app, via);
        let mut braked = false;
        for _ in 0..800 {
            ie::held_frame(&mut r.app);
            braked |= r.client().braking();
            assert!(r.on_server().state.speed >= 0.0, "never backing while held");
            if braked && r.on_server().state.speed == 0.0 && r.client().state().speed < 0.05 {
                break;
            }
        }
        assert!(braked, "the brake");
        assert_eq!(r.on_server().state.speed, 0.0, "stopped on the server");
        for _ in 0..50 {
            ie::held_frame(&mut r.app);
            assert_eq!(r.on_server().state.speed, 0.0, "standing, no reverse");
        }
        assert!(r.client().braking());
        assert_eq!(r.client().key_hint(), Some(HINT_REVERSE));
        assert_eq!(r.client().power_w(), 0.0);
        ie::stop_up(&mut r.app, via);
        r.frames(2);
        assert!(!r.client().braking(), "let go: no brake");
        // Put down again at the standstill: the reverse.
        ie::stop_down(&mut r.app, via);
        for _ in 0..40 {
            ie::held_frame(&mut r.app);
        }
        ie::stop_up(&mut r.app, via);
        r.frames(2);
        assert!(r.client().power_w() < 0.0, "{}", r.client().power_w());
        let mut backed = false;
        for _ in 0..300 {
            r.frames(1);
            let v = r.on_server().state.speed;
            assert!(v >= -REVERSE_MAX_MPS - 1e-9, "walking pace at most: {v}");
            backed |= v < -0.3;
        }
        assert!(backed, "backing on the server");
        // Faster: forward at once.
        r.press(Action::Faster, via, 1);
        r.frames(2);
        assert!(r.client().power_w() > 0.0, "{}", r.client().power_w());
        r.frames(400);
        // Riding forward (one step's watts: slowly).
        assert!(r.on_server().state.speed > 0.1, "{:?}", r.on_server().state);
    }};
}

/// One row: `a` pressed by `via` in the desktop's glue does what it does.
fn row(a: Action, via: Via) {
    let mut r = Rig::new(fixture(a), &format!("{}-{via:?}", a.def().id));
    match a {
        Action::Faster => {
            r.client_mut().set_virtual_device(true);
            r.frames(30);
            let before = r.on_server().power_w;
            let key = r.client().clone_power().0;
            r.press(a, via, 1);
            r.frames(30);
            assert!(r.client().clone_power().0 > key, "the key power rose");
            let after = r.on_server().power_w;
            assert!(after > before + 5.0, "server power {before} → {after}");
        }
        Action::Stop => {
            r.client_mut().set_virtual_device(true);
            r.frames(30);
            assert!(r.on_server().power_w > 0.0);
            soft_lock_row!(r, via);
        }
        Action::SteerLeft | Action::SteerRight => {
            let sign = if a == Action::SteerLeft { -1.0 } else { 1.0 };
            assert!(r.client().autodrive(), "autodrive at the start");
            r.client_mut().steer_to(0.0);
            r.frames(100);
            let line = r.client().line_target().unwrap_or(0.0);
            let before = r.on_server().state.lateral_offset;
            r.press(a, via, 25);
            let moved = r.client().line_target().unwrap_or(0.0) - line;
            assert!(moved * sign > 0.3, "the line moved {moved}");
            assert!(
                r.until(200, |r| (r.on_server().state.lateral_offset - before)
                    * sign
                    > 0.3),
                "the server's offset: {before} → {}",
                r.on_server().state.lateral_offset
            );
        }
        Action::Autodrive => {
            assert!(r.client().autodrive());
            r.press(a, via, 1);
            assert!(!r.client().autodrive(), "off");
            assert!(r.client().steering_status().starts_with("manual"));
            r.press(a, via, 1);
            assert!(r.client().autodrive(), "on again");
        }
        Action::Wild => {
            assert!(!r.client().wild());
            r.press(a, via, 1);
            assert!(r.client().wild(), "wild mode on");
            assert!(!r.client().autodrive(), "wild mode ends autodrive");
            assert!(r.client().steering_status().contains("WILD"));
            assert!(r.until(50, |r| r.on_server().wild.is_some() && r.view().wild));
            assert!(r.view().route_to_go_m.is_none() && r.view().route_lap.is_none());
            assert!(r.view().junction.is_none() && r.view().route_status.is_none());
        }
        Action::UTurn => {
            r.frames(150);
            let x0 = r.server_xz()[0];
            r.press(a, via, 1);
            // The loop, then back west on the server's path.
            assert!(
                r.until(1500, |r| {
                    let own = r.own();
                    r.server(|s| {
                        let d = s.session().rider_state(own).unwrap().distance;
                        s.session().track(own).sample(d).direction[0] < -0.9
                    }) && r.server_xz()[0] < x0
                }),
                "the server turned the rider round: {:?}",
                r.server_xz()
            );
            r.assert_view_follows_server();
        }
        Action::Rejoin => {
            // Off the route at the crossroads (right, south), then back
            // onto it: the server's path leads to the route again and the
            // rider rides it east.
            let on_route = |r: &Rig| {
                let own = r.own();
                r.server(|s| {
                    let d = s.session().rider_state(own).unwrap().distance;
                    s.session().path(own).is_some_and(|p| p.on_route_at(d))
                })
            };
            let east = |r: &Rig| {
                let own = r.own();
                r.server(|s| {
                    let d = s.session().rider_state(own).unwrap().distance;
                    s.session().track(own).sample(d).direction[0] > 0.9
                })
            };
            ie::press(&mut r.app, Action::ExitRight, Via::Key, 1);
            assert!(
                r.until(2000, |r| r.server_xz()[1] > 240.0),
                "off the route: {:?}",
                r.server_xz()
            );
            assert!(!on_route(&r));
            assert_eq!(r.client().on_route(), Some(false));
            r.press(a, via, 1);
            assert!(
                r.until(6000, |r| on_route(r) && east(r)),
                "back on the route: {:?}",
                r.server_xz()
            );
            r.assert_view_follows_server();
        }
        Action::ExitLeft | Action::ExitRight => {
            let left = a == Action::ExitLeft;
            assert!(
                r.until(200, |r| r.view().junction.is_some()),
                "the crossroads ahead"
            );
            r.press(a, via, 1);
            // Through the crossroads (100 m ahead) and on.
            assert!(
                r.until(2500, |r| {
                    let z = r.server_xz()[1];
                    if left { z < 160.0 } else { z > 240.0 }
                }),
                "the server took the chosen exit ({}): {:?}",
                if left { "north" } else { "south" },
                r.server_xz()
            );
            r.frames(20);
            r.assert_view_follows_server();
        }
        Action::Camera => {
            use ocw_render::camera::CameraOrbit;
            r.app.world_mut().insert_resource(CameraOrbit {
                yaw: 1.0,
                pitch: 0.4,
                distance: 12.0,
            });
            r.frames(2);
            r.press(a, via, 1);
            // Eased home over 0.4 s (spec 3.2.6).
            r.frames(25);
            let o = *r.app.world().resource::<CameraOrbit>();
            let home = CameraOrbit::default();
            assert!(
                ocw_client::camera_stick::short_way(o.yaw, home.yaw).abs() < 1e-3
                    && (o.pitch - home.pitch).abs() < 1e-3
                    && (o.distance - home.distance).abs() < 1e-2,
                "the camera reset: {o:?}"
            );
        }
        Action::Photo => {
            r.press(a, via, 1);
            r.frames(2);
            assert!(
                r.log().contains("screenshot"),
                "the photo's screenshot: {}",
                r.log()
            );
        }
        Action::Video => {
            r.press(a, via, 1);
            let rec = |r: &Rig| {
                r.app
                    .world()
                    .resource::<crate::video::VideoRecorder>()
                    .is_recording()
            };
            let said = r.view().app_message.clone().unwrap_or_default();
            // Recording, or – without ffmpeg on the machine – the reason.
            assert!(rec(&r) || said.starts_with("Video:"), "{said}");
            if rec(&r) {
                r.press(a, via, 1);
                assert!(!rec(&r), "stopped again");
            }
        }
        Action::Fullscreen => {
            r.press(a, via, 1);
            let mode = r
                .app
                .world_mut()
                .query_filtered::<&Window, With<PrimaryWindow>>()
                .single(r.app.world())
                .expect("the window")
                .mode;
            assert!(
                matches!(mode, WindowMode::BorderlessFullscreen(_)),
                "{mode:?}"
            );
        }
        Action::Restart => {
            r.press(a, via, 1);
            assert!(
                !r.app.world().resource::<Messages<AppExit>>().is_empty(),
                "the app exits to start again"
            );
            assert!(crate::restart::requested());
        }
        Action::GodMode => {
            r.press(a, via, 1);
            assert!(
                r.until(300, |r| r.client().god().flying()),
                "unicorn mode: {:?}",
                r.client().god().phase()
            );
            assert!(r.on_server().god.is_some(), "the server flies the unicorn");
        }
        Action::Strava => {
            r.press(a, via, 1);
            r.frames(2);
            assert!(r.view().strava_s.is_some(), "{:?}", r.view().strava_message);
        }
        Action::MuteMic | Action::MuteVoices => {
            let state = |r: &Rig| {
                let m = r
                    .app
                    .world()
                    .resource::<crate::voice::Voice>()
                    .0
                    .lock()
                    .unwrap()
                    .mute();
                (m.mic_muted, m.speaker_muted)
            };
            let before = state(&r);
            r.press(a, via, 1);
            r.frames(2);
            let after = state(&r);
            if a == Action::MuteMic {
                assert_ne!(before.0, after.0, "the microphone switched");
                assert_eq!(before.1, after.1);
            } else {
                assert_ne!(before.1, after.1, "the voices switched");
                assert_eq!(before.0, after.0);
            }
        }
        Action::EchoTest => {
            // Shift+E (or its bound pad button) asks for the echo test page
            // (spec 7.1.14) through the console's `menu echo-test`.
            r.press(a, via, 1);
            r.frames(2);
            assert!(
                r.log().contains("> menu echo-test"),
                "the echo test page asked for: {}",
                r.log()
            );
        }
        Action::Map => {
            // The navi's next screen (spec 3.2 H2): five presses go
            // through all of them and hide it, the sixth starts again.
            use ocw_render::navi_screens::{NaviScreen, NaviScreens};
            let shown = |r: &Rig| {
                let w = r.app.world();
                w.resource::<NaviScreens>()
                    .shown(w.resource::<ocw_render::navi_map::ShowMap>().0)
            };
            assert_eq!(shown(&r), Some(NaviScreen::Map));
            for want in [
                Some(NaviScreen::Ride),
                Some(NaviScreen::Climb),
                Some(NaviScreen::Totals),
                Some(NaviScreen::Status),
                None,
                Some(NaviScreen::Map),
            ] {
                r.press(a, via, 1);
                r.frames(2);
                assert_eq!(shown(&r), want, "{via:?}");
            }
        }
        Action::MapZoom => {
            let zoom = |r: &Rig| r.app.world().resource::<ocw_render::navi_map::MapZoom>().0;
            let before = zoom(&r);
            r.press(a, via, 1);
            r.frames(2);
            assert_ne!(zoom(&r), before, "the zoom stepped");
        }
        Action::RiderPowerUp | Action::RiderPowerDown => {
            // Only in unicorn flight (spec 3.2 *The rider's watts in
            // flight*); on the ground the key does nothing.
            r.client_mut().override_key_power(200.0);
            r.press(a, via, 1);
            r.frames(5);
            assert_eq!(r.client().key_power_w(), 200.0, "not in the ride");
            ie::press(&mut r.app, Action::GodMode, Via::Key, 1);
            assert!(r.until(300, |r| r.client().god().flying()), "flying");
            r.press(a, via, 1);
            r.frames(5);
            let d = r.client().key_power_w() - 200.0;
            let sign = if a == Action::RiderPowerUp { 1.0 } else { -1.0 };
            assert!((25.0..=40.0).contains(&(d * sign)), "{d}");
            assert!(!r.client().braking());
            let want = r.client().power_w();
            assert!(
                r.until(100, |r| (r.on_server().power_w - want).abs() < 0.5),
                "the server has {} W, not {want}",
                r.on_server().power_w
            );
        }
    }
}

/// The rows: `name: Action, Via;` – each a test, and the list
/// [`ROWS`] the completeness test compares with the cells.
macro_rules! rows {
    ($($(#[$m:meta])* $name:ident: $a:ident, $v:ident;)*) => {
        const ROWS: &[(Action, Via)] = &[$((Action::$a, Via::$v)),*];
        $(
            #[test]
            $(#[$m])*
            fn $name() {
                row(Action::$a, Via::$v);
            }
        )*
    };
}

rows! {
    faster_by_key: Faster, Key;
    faster_by_pad: Faster, Pad;
    faster_by_touch: Faster, Touch;
    stop_by_key: Stop, Key;
    stop_by_pad: Stop, Pad;
    stop_by_touch: Stop, Touch;
    steer_left_by_key: SteerLeft, Key;
    steer_left_by_pad: SteerLeft, Pad;
    steer_left_by_touch: SteerLeft, Touch;
    steer_right_by_key: SteerRight, Key;
    steer_right_by_pad: SteerRight, Pad;
    steer_right_by_touch: SteerRight, Touch;
    autodrive_by_key: Autodrive, Key;
    autodrive_by_pad: Autodrive, Pad;
    wild_by_key: Wild, Key;
    wild_by_pad: Wild, Pad;
    u_turn_by_key: UTurn, Key;
    u_turn_by_pad: UTurn, Pad;
    rejoin_by_key: Rejoin, Key;
    rejoin_by_pad: Rejoin, Pad;
    exit_left_by_key: ExitLeft, Key;
    exit_left_by_pad: ExitLeft, Pad;
    exit_left_by_touch: ExitLeft, Touch;
    exit_right_by_key: ExitRight, Key;
    exit_right_by_pad: ExitRight, Pad;
    exit_right_by_touch: ExitRight, Touch;
    camera_by_key: Camera, Key;
    camera_by_pad: Camera, Pad;
    camera_by_touch: Camera, Touch;
    photo_by_key: Photo, Key;
    photo_by_pad: Photo, Pad;
    video_by_key: Video, Key;
    video_by_pad: Video, Pad;
    fullscreen_by_key: Fullscreen, Key;
    fullscreen_by_pad: Fullscreen, Pad;
    restart_by_key: Restart, Key;
    restart_by_pad: Restart, Pad;
    god_by_key: GodMode, Key;
    god_by_pad: GodMode, Pad;
    strava_by_key: Strava, Key;
    strava_by_pad: Strava, Pad;
    mute_mic_by_key: MuteMic, Key;
    mute_mic_by_pad: MuteMic, Pad;
    mute_voices_by_key: MuteVoices, Key;
    mute_voices_by_pad: MuteVoices, Pad;
    echo_test_by_key: EchoTest, Key;
    echo_test_by_pad: EchoTest, Pad;
    map_by_key: Map, Key;
    map_by_pad: Map, Pad;
    map_by_touch: Map, Touch;
    map_zoom_by_key: MapZoom, Key;
    map_zoom_by_pad: MapZoom, Pad;
    rider_power_up_by_key: RiderPowerUp, Key;
    rider_power_up_by_pad: RiderPowerUp, Pad;
    rider_power_down_by_key: RiderPowerDown, Key;
    rider_power_down_by_pad: RiderPowerDown, Pad;
}

/// A camera row (spec 3.2.6): orbit or zoom by `via` through the app's
/// real glue moves the chase orbit.
fn camera_row(m: ie::CameraMove, via: Via) {
    use ocw_render::camera::CameraOrbit;
    let mut r = Rig::new(Fixture::Route, &format!("camera-{m:?}-{via:?}"));
    let before = *r.app.world().resource::<CameraOrbit>();
    ie::press_camera(&mut r.app, m, via, 10);
    let after = *r.app.world().resource::<CameraOrbit>();
    match m {
        ie::CameraMove::Orbit => assert!(
            ocw_client::camera_stick::short_way(before.yaw, after.yaw).abs() > 0.1,
            "orbited by {via:?}: {before:?} → {after:?}"
        ),
        ie::CameraMove::Zoom => assert!(
            after.distance < before.distance - 0.2,
            "closer by {via:?}: {before:?} → {after:?}"
        ),
    }
}

/// The camera rows: `name: Move, Via;`.
macro_rules! camera_rows {
    ($($name:ident: $m:ident, $v:ident;)*) => {
        const CAMERA_ROWS: &[(ie::CameraMove, Via)] = &[$((ie::CameraMove::$m, Via::$v)),*];
        $(
            #[test]
            fn $name() {
                camera_row(ie::CameraMove::$m, Via::$v);
            }
        )*
    };
}

camera_rows! {
    camera_orbit_by_key: Orbit, Key;
    camera_orbit_by_pad: Orbit, Pad;
    camera_orbit_by_touch: Orbit, Touch;
    camera_zoom_by_key: Zoom, Key;
    camera_zoom_by_pad: Zoom, Pad;
    camera_zoom_by_touch: Zoom, Touch;
}

// ------------------------------- pinch per view (the user, 2026-12-01:
// "touch gestures: implement pinch and zoom")

/// The pinch rows: every view a pinch zooms has one.
const PINCH_ROWS: &[ie::PinchView] = &[
    ie::PinchView::RideCamera,
    ie::PinchView::NaviMap,
    ie::PinchView::Workshop,
];

/// The ride: spread = the chase camera closer, together = farther; the
/// pinch neither steers, nor changes the power, nor opens the menu.
#[test]
fn pinch_zooms_the_chase_camera_and_nothing_else() {
    use ocw_render::camera::CameraOrbit;
    let mut r = Rig::new(Fixture::Route, "pinch-camera");
    let lean = r.client().lean();
    let target = r.client().lateral_target();
    let power = r.client().key_power_w();
    let d0 = r.app.world().resource::<CameraOrbit>().distance;
    // Above the middle (no faster / slower zone at its top or bottom).
    ie::pinch(&mut r.app, Vec2::new(640.0, 330.0), true, 10);
    let d1 = r.app.world().resource::<CameraOrbit>().distance;
    assert!(d1 < d0 - 0.2, "spread: closer, {d0} → {d1}");
    ie::pinch(&mut r.app, Vec2::new(640.0, 330.0), false, 10);
    let d2 = r.app.world().resource::<CameraOrbit>().distance;
    assert!(d2 > d1 + 0.2, "together: farther, {d1} → {d2}");
    assert_eq!(r.client().lean(), lean, "no steering");
    assert_eq!(r.client().lateral_target(), target, "no line change");
    assert_eq!(r.client().key_power_w(), power, "no power change");
    assert!(
        !r.app
            .world()
            .get_resource::<ocw_render::menu::MenuView>()
            .is_some_and(|m| m.open),
        "no menu"
    );
}

/// A pinch over the navigation map steps the map's zoom, not the camera.
#[test]
fn pinch_on_the_map_zooms_the_map_not_the_camera() {
    use ocw_render::camera::CameraOrbit;
    use ocw_render::navi_map::{MapZoom, NaviMapInfo};
    let mut r = Rig::new(Fixture::Route, "pinch-map");
    r.app.insert_resource(NaviMapInfo {
        rect: Some([980.0, 420.0, 280.0, 280.0]),
        level: 3,
        ..Default::default()
    });
    let d0 = r.app.world().resource::<CameraOrbit>().distance;
    let z0 = r.app.world().resource::<MapZoom>().0;
    ie::pinch(&mut r.app, Vec2::new(1120.0, 560.0), true, 12);
    r.frames(2);
    let z1 = r.app.world().resource::<MapZoom>().0;
    assert_ne!(z1, z0, "the map zoomed");
    let level: usize = z1.label().parse().expect("a fixed level");
    assert!(level < 3, "spread: closer than the shown 3, {level}");
    let d1 = r.app.world().resource::<CameraOrbit>().distance;
    assert!((d1 - d0).abs() < 1e-3, "the camera stays: {d0} → {d1}");
}

/// The workshop: the stand's orbit and the room zoom by pinch.
#[test]
fn pinch_zooms_the_workshop() {
    // The desktop's workshop app (the ride rig has no workshop).
    let mut app = crate::workshop::tests::app();
    ie::workshop_pinch_row(&mut app, Vec2::new(1280.0, 720.0));
}

/// Every pinch view has its row.
#[test]
fn every_pinch_view_has_a_row() {
    assert_eq!(ie::pinch_missing(PINCH_ROWS), Vec::<String>::new());
}

/// Every camera move has its rows (spec 3.2.6 C2).
#[test]
fn every_camera_move_has_a_row_on_every_device() {
    assert_eq!(ie::camera_missing(CAMERA_ROWS), Vec::<String>::new());
}

/// Exhaustive by construction (spec 11.4.3 *Structural safeguards*): a
/// new action, or a touch control an action gains, fails here until the
/// table has its row.
#[test]
fn every_action_has_a_row_on_every_device() {
    assert_eq!(ie::missing(Glue::Desktop, ROWS), Vec::<String>::new());
}

/// A pad binding works exactly like the key (spec 3.2.5): no pad row may
/// be ignored – an ignored one hides an action system that reads only the
/// key (the camera reset, unicorn mode, video, fullscreen and restart did
/// until v7.89).
#[test]
fn no_pad_row_is_ignored() {
    assert_eq!(
        ie::ignored_pad_rows(include_str!("input_effect.rs")),
        Vec::<String>::new()
    );
}

/// A trainer's power sample through the desktop's path (the client, then
/// the link to the server), as `devices::poll_devices` passes a KICKR's.
fn trainer_sample(r: &mut Rig, watts: f64, t: f64) {
    let sample = {
        let mut c = r.client_mut();
        c.set_virtual_device(false);
        c.on_device_event(ocw_devices::DeviceEvent::Power {
            watts,
            cadence_rpm: Some(85.0),
            timestamp: Duration::from_secs_f64(t),
        })
    };
    if let Some(s) = sample {
        r.app.world().resource::<Link>().send_bytes(s);
    }
}

/// The user's ride of 2026-12-12 (spec 3.2 *Power source and the power
/// keys*): in the show mode on the KICKR "the up key to increase the
/// watts does not work". Now the keys' power is added to the trainer's:
/// the KICKR's 100 W and four ↑ ride at 200 W on the server; the virtual
/// trainer's 250 W are not mixed in; ↓ steps back to the legs' 100 W and
/// never brakes.
#[test]
fn up_adds_to_a_trainers_power_on_the_server() {
    let mut r = Rig::new(Fixture::Route, "keys-on-trainer");
    let mut t = 0.0;
    let mut ride = |r: &mut Rig, watts: f64, frames: usize| {
        for _ in 0..frames / 12 {
            trainer_sample(r, watts, t);
            t += 0.25;
            r.frames(12);
        }
    };
    ride(&mut r, 100.0, 120);
    assert_eq!(
        r.client().power_w(),
        100.0,
        "the legs alone, no virtual 250 W"
    );
    assert!(r.until_wall(5.0, |r| (r.on_server().power_w - 100.0).abs() < 0.5));
    for _ in 0..4 {
        r.press(Action::Faster, Via::Key, 1);
        r.frames(8);
    }
    ride(&mut r, 100.0, 60);
    // Four presses: 25 W each and the ramp of the frame each was held.
    let keys = r.client().key_power_w();
    assert!((100.0..=130.0).contains(&keys), "{keys}");
    assert_eq!(r.client().power_w(), 100.0 + keys, "the legs + the keys");
    assert_eq!(
        r.client().own_power_w(),
        100.0,
        "the workouts count the legs"
    );
    assert_eq!(r.view().key_power_w, keys, "the HUD's (+N keys)");
    assert!(
        r.until_wall(5.0, |r| (r.on_server().power_w - (100.0 + keys)).abs()
            < 0.5),
        "the server rides {}",
        r.on_server().power_w
    );
    // ↓ until the keys' part is gone: the press that crosses 0 W stops
    // there (below it the keys would reverse, v9.77).
    for _ in 0..8 {
        if r.client().key_power_w() <= 0.0 {
            break;
        }
        r.press(Action::Stop, Via::Key, 1);
        r.frames(8);
        assert!(!r.client().braking(), "↓ never brakes");
    }
    ride(&mut r, 100.0, 60);
    assert_eq!(r.client().power_w(), 100.0, "back to the legs' power");
    assert!(r.until_wall(5.0, |r| (r.on_server().power_w - 100.0).abs() < 0.5));
}

/// The test ride of 2026-12-13 (v9.77): "the Up key doesn't raise the
/// watts; Down works". Up through the desktop's key path raises the power
/// – in the show mode (the virtual trainer at 500 W, also after Down
/// lowered it) and in a normal ride (no remembered devices: the virtual
/// trainer at its default) – on the client, in the HUD's number and on the
/// server.
#[test]
fn up_raises_the_watts_in_the_show_mode_and_a_normal_ride() {
    for (name, args, start) in [
        ("up-show", &["--virtual", "--power", "500"][..], 500.0),
        ("up-normal", &[][..], 200.0),
    ] {
        let mut r = Rig::new_with(Fixture::Route, name, args);
        assert!(
            r.until_wall(5.0, |r| (r.client().power_w() - start).abs() < 0.5),
            "{name}: the virtual trainer's {start} W, not {}",
            r.client().power_w()
        );
        // Down first (it worked on the ride): the virtual trainer's power.
        r.press(Action::Stop, Via::Key, 1);
        r.frames(8);
        let low = r.client().power_w();
        assert!(low < start - 5.0, "{name}: {low}");
        // Up three times: up again, and on beyond.
        for _ in 0..3 {
            r.press(Action::Faster, Via::Key, 1);
            r.frames(8);
        }
        let up = r.client().power_w();
        assert!(up > low + 60.0, "{name}: {low} -> {up}");
        let own = r.own();
        let hud = r
            .view()
            .riders
            .iter()
            .find(|v| v.id == own)
            .unwrap()
            .power_w;
        assert_eq!(hud, up, "{name}: the HUD's number");
        // A virtual trainer sample later it holds.
        r.until_wall(0.6, |_| false);
        assert_eq!(r.client().power_w(), up, "{name}: kept");
        assert!(
            r.until_wall(5.0, |r| (r.on_server().power_w - up).abs() < 0.5),
            "{name}: the server rides {}",
            r.on_server().power_w
        );
    }
}

/// A trainer whose link drops and comes back (a flaky Bluetooth link,
/// marge's KICKR) keeps what Up added: before v9.77 each reconnect set the
/// keys' part back to 0 W, so Up looked dead while Down still went down.
#[test]
fn up_survives_a_trainer_reconnect() {
    let mut r = Rig::new(Fixture::Route, "keys-reconnect");
    let mut t = 0.0;
    for _ in 0..8 {
        trainer_sample(&mut r, 120.0, t);
        t += 0.25;
        r.frames(12);
    }
    for _ in 0..3 {
        r.press(Action::Faster, Via::Key, 1);
        r.frames(8);
    }
    let keys = r.client().key_power_w();
    assert!(keys > 70.0, "{keys}");
    for _ in 0..3 {
        // Lost (as poll_devices on a failed link), then sending again.
        let lost = r.client_mut().power_source_lost();
        if let Some(s) = lost {
            r.app.world().resource::<Link>().send_bytes(s);
        }
        r.frames(12);
        trainer_sample(&mut r, 120.0, t);
        t += 0.25;
        r.frames(12);
        assert_eq!(r.client().key_power_w(), keys, "the keys' part kept");
        assert_eq!(r.client().power_w(), 120.0 + keys);
    }
    assert!(
        r.until_wall(5.0, |r| (r.on_server().power_w - (120.0 + keys)).abs()
            < 0.5)
    );
}

/// Negative watts reverse (spec 3.2, v9.77) through the desktop's keys:
/// Down held takes the virtual trainer's power to 0 W (the soft lock),
/// pressed again it brakes to a stop, pressed again the keys' part goes
/// to -100 W; the rider backs on the server at walking pace, the client's
/// view with it.
#[test]
fn down_below_zero_reverses_on_the_server() {
    use ocw_sim::physics::{MIN_POWER_W, REVERSE_MAX_MPS};
    let mut r = Rig::new_with(Fixture::Route, "reverse", &["--virtual", "--power", "150"]);
    assert!(r.until_wall(5.0, |r| (r.client().power_w() - 150.0).abs() < 0.5));
    // Far enough from the start that backing never reaches it.
    r.frames(1500);
    assert!(r.on_server().state.speed > 2.0);
    // The soft lock first (spec 3.2 *Soft lock at 0 W*): ↓ held to 0 W,
    // pressed again to brake to a stop, then presses at the standstill.
    ie::stop_down(&mut r.app, Via::Key);
    for _ in 0..200 {
        ie::held_frame(&mut r.app);
    }
    ie::stop_up(&mut r.app, Via::Key);
    ie::stop_down(&mut r.app, Via::Key);
    for _ in 0..600 {
        ie::held_frame(&mut r.app);
    }
    ie::stop_up(&mut r.app, Via::Key);
    assert_eq!(r.on_server().state.speed, 0.0, "braked to a stop");
    for _ in 0..40 {
        r.press(Action::Stop, Via::Key, 1);
        r.frames(3);
    }
    assert_eq!(r.client().power_w(), MIN_POWER_W);
    assert_eq!(
        r.client().device_power_w(),
        0.0,
        "the virtual trainer at 0 W"
    );
    let own = r.own();
    let hud = r
        .view()
        .riders
        .iter()
        .find(|v| v.id == own)
        .unwrap()
        .power_w;
    assert_eq!(hud, MIN_POWER_W, "the HUD's number");
    let before = r.on_server().state.distance;
    // A virtual trainer sample at 0 W does not undo it.
    r.until_wall(0.6, |_| false);
    assert_eq!(r.client().power_w(), MIN_POWER_W);
    r.frames(600);
    let st = r.on_server().state;
    assert!((st.speed + REVERSE_MAX_MPS).abs() < 1e-6, "{st:?}");
    assert!(st.distance < before - 3.0, "{before} -> {st:?}");
    assert!(
        (r.client().state().speed - st.speed).abs() < 0.05,
        "{:?} vs {st:?}",
        r.client().state()
    );
    r.assert_view_follows_server();
}

/// Autodrive turned on in wild mode (the test ride's bug, v9.77: "once in
/// wild mode, i can't turn autodrive back on") through the desktop's A key
/// and the pad's South: wild mode ends and the rider comes back onto the
/// road on the server.
#[test]
fn autodrive_from_wild_mode_rejoins_the_road() {
    for via in [Via::Key, Via::Pad] {
        let mut r = Rig::new(Fixture::Route, &format!("wild-autodrive-{via:?}"));
        r.frames(150);
        r.press(Action::Wild, Via::Key, 1);
        assert!(r.client().wild() && !r.client().autodrive());
        // Lean off the road for a while.
        r.press(Action::SteerLeft, Via::Key, 60);
        r.frames(150);
        let limit = ocw_sim::physics::lateral_limit(Route::test_loop().road_width_m());
        let off = r.on_server().state.lateral_offset;
        assert!(off.abs() > limit + 1.0, "{via:?}: off the road at {off}");
        r.press(Action::Autodrive, via, 1);
        assert!(r.client().autodrive(), "{via:?}: autodrive on");
        assert!(!r.client().wild(), "{via:?}: wild mode off");
        assert!(
            r.until(2500, |r| r.on_server().state.lateral_offset.abs()
                <= limit + 0.05),
            "{via:?}: back on the road ({:?}; client {:?}, autodrive {}, wild {})",
            r.on_server(),
            r.client().state(),
            r.client().autodrive(),
            r.client().wild()
        );
        r.frames(100);
        assert!(r.client().autodrive() && !r.client().wild());
        assert!(r.on_server().state.lateral_offset.abs() <= limit + 0.05);
        r.assert_view_follows_server();
    }
}

/// `sim.power` below 0 W (the scenes' way to reverse): the console takes
/// a negative number (clap read "-100" as a flag before) and the keys'
/// part makes the total negative with the virtual trainer at 0 W.
#[test]
fn sim_power_below_zero_reverses() {
    let mut r = Rig::new_with(
        Fixture::Route,
        "sim-power",
        &["--virtual", "--power", "150"],
    );
    assert!(r.until_wall(5.0, |r| (r.client().power_w() - 150.0).abs() < 0.5));
    // Far enough from the start that backing never reaches it.
    r.frames(1500);
    assert_eq!(
        ocw_render::console::check_line(r.app.world(), "sim.power -60"),
        Ok(())
    );
    r.app
        .world_mut()
        .resource_mut::<ConsoleState>()
        .queue("sim.power -60");
    assert!(r.until_wall(3.0, |r| (r.client().power_w() + 60.0).abs() < 0.5));
    assert_eq!(r.client().device_power_w(), 0.0);
    r.frames(600);
    assert!(r.on_server().state.speed < 0.0, "{:?}", r.on_server().state);
}

/// The typed tests' rig (the same tests as the browser's).
fn rig(name: &str) -> Rig {
    Rig::new(Fixture::Route, name)
}

fn off_road_rig(name: &str) -> Rig {
    Rig::new(Fixture::OffRoad, name)
}

fn send(r: &mut Rig, bytes: Vec<u8>) {
    r.app.world().resource::<Link>().send_bytes(bytes);
}

/// The workshop takes the keys (this rig has no menu); what the log says.
fn take_the_keys(r: &mut Rig) -> &'static str {
    r.app
        .insert_resource(ocw_render::menu::InputContext::Workshop);
    "no change: the workshop has the keys"
}

/// Types through the window's own events (`ie::real_input`).
fn type_n(r: &mut Rig, code: KeyCode, n: usize) {
    for _ in 0..n {
        ie::type_key(&mut r.app, code, 1);
        r.frames(6);
    }
}

fn last_power_line(r: &Rig) -> String {
    r.app
        .world()
        .get_resource::<ocw_ui::power_keys::LastPowerKey>()
        .map(|l| l.0.clone())
        .unwrap_or_default()
}

/// The report of 2026-12-26 ("the up/down keys work [neither] in unicorn
/// mode nor in ride mode", a KICKR connected): the window's key events on
/// a trainer whose rider does not pedal (0 W), after a link drop too. ↑
/// makes the power the server rides with and moves the rider, ↓ takes it
/// back to the legs' own and stops there, saying how to brake.
#[test]
fn typed_up_and_down_work_on_an_idle_trainer_and_after_a_drop() {
    let mut r = rig("typed-idle");
    ie::real_input(&mut r.app);
    r.client_mut().override_key_power(0.0);
    trainer_sample(&mut r, 0.0, 0.0);
    r.frames(400);
    assert_eq!(r.client().power_w(), 0.0);
    for round in 0..2 {
        let t = 10.0 + 10.0 * f64::from(round);
        let slow = r.on_server().state.speed;
        type_n(&mut r, KeyCode::ArrowUp, 6);
        trainer_sample(&mut r, 0.0, t);
        let keys = r.client().key_power_w();
        assert!(keys >= 150.0, "{keys}");
        assert_eq!(r.view().key_power_w, keys, "the HUD's (+N keys)");
        r.frames(300);
        assert!((r.on_server().power_w - keys).abs() < 0.5);
        let fast = r.on_server().state.speed;
        assert!(fast > slow + 0.5, "round {round}: {slow} -> {fast} m/s");
        assert!(last_power_line(&r).contains("key ArrowUp"));
        // The link drops and comes back: the keys' part stays.
        if let Some(s) = r.client_mut().power_source_lost() {
            send(&mut r, s);
        }
        r.frames(20);
        trainer_sample(&mut r, 0.0, t + 1.0);
        r.frames(20);
        assert_eq!(r.client().key_power_w(), keys);
        // Down to the legs' own, and no lower however long it is held.
        ie::key_event(
            &mut r.app,
            KeyCode::ArrowDown,
            bevy::input::keyboard::Key::ArrowDown,
            true,
        );
        r.frames(120);
        assert_eq!(r.client().power_w(), 0.0, "the legs' own");
        assert!(!r.client().braking());
        assert_eq!(
            r.view().notice.as_deref(),
            Some(ocw_client::input::HINT_BRAKE),
            "said on the screen"
        );
        ie::key_event(
            &mut r.app,
            KeyCode::ArrowDown,
            bevy::input::keyboard::Key::ArrowDown,
            false,
        );
        r.frames(400);
        assert_eq!(r.on_server().power_w, 0.0);
    }
}

/// The unicorn's own speed on ↑ / ↓ and the rider's watts on O / K while
/// flying, through the window's events; after the landing the rider rides
/// on with the watts set in the air and ↑ sets them again.
#[test]
fn in_flight_the_arrows_set_the_speed_and_o_k_the_riders_watts() {
    let mut r = rig("typed-flight");
    ie::real_input(&mut r.app);
    r.client_mut().override_key_power(0.0);
    trainer_sample(&mut r, 100.0, 0.0);
    r.frames(100);
    type_n(&mut r, KeyCode::KeyG, 1);
    assert!(r.until(300, |r| r.client().god().flying()), "flying");
    r.frames(60);
    let speed = |r: &Rig| r.client().god().flight().speed();
    let v0 = speed(&r);
    ie::type_key(&mut r.app, KeyCode::ArrowUp, 60);
    let v1 = speed(&r);
    assert!(v1 > v0 + 1.0, "up: {v0} -> {v1} m/s");
    assert!(
        last_power_line(&r).contains("key ArrowUp released"),
        "{}",
        last_power_line(&r)
    );
    ie::type_key(&mut r.app, KeyCode::ArrowDown, 60);
    let v2 = speed(&r);
    assert!(v2 < v1 - 1.0, "down: {v1} -> {v2} m/s");
    assert_eq!(r.client().key_power_w(), 0.0, "the arrows are the flight's");
    // The rider's watts: O up, K down to the legs' and no lower.
    type_n(&mut r, KeyCode::KeyO, 4);
    let keys = r.client().key_power_w();
    assert!(keys >= 100.0, "{keys}");
    let f = r.view().flight.clone().expect("flying");
    assert!(f.keys.contains("O/K: the rider's watts"), "{}", f.keys);
    assert_eq!(
        f.rider,
        format!("rider {:.0} W ({keys:+.0} keys)", 100.0 + keys)
    );
    type_n(&mut r, KeyCode::KeyK, 12);
    assert_eq!(r.client().power_w(), 100.0, "the legs' own");
    assert!(!r.client().braking(), "no brake and no reverse in the air");
    type_n(&mut r, KeyCode::KeyO, 4);
    let keys = r.client().key_power_w();
    type_n(&mut r, KeyCode::KeyG, 1);
    assert!(
        r.until(1500, |r| !r.client().god().active()),
        "landed: {:?}",
        r.client().god().phase()
    );
    trainer_sample(&mut r, 100.0, 60.0);
    r.frames(300);
    assert!((r.on_server().power_w - (100.0 + keys)).abs() < 0.5);
    assert!(r.on_server().state.speed > 1.0, "rides on with them");
    type_n(&mut r, KeyCode::ArrowUp, 2);
    assert!(r.client().key_power_w() >= keys + 50.0, "up after landing");
}

/// A gamepad whose sticks rest at their end from the first event (a
/// wireless keyboard's receiver that offers a gamepad it does not have):
/// it holds neither the power in the ride nor the speed and the view in
/// flight. Before, a stick at −1 held "stop" and took every ↑ back.
#[test]
fn a_gamepad_resting_at_its_end_does_not_take_the_keys() {
    for end in [-1.0, 1.0] {
        let mut r = rig(&format!("resting-pad-{end}"));
        ie::real_input(&mut r.app);
        r.client_mut().override_key_power(0.0);
        trainer_sample(&mut r, 100.0, 0.0);
        let pad = ie::connect_pad(&mut r.app, "2.4G Wireless Device");
        r.frames(5);
        for axis in [
            GamepadAxis::LeftStickX,
            GamepadAxis::LeftStickY,
            GamepadAxis::RightStickX,
            GamepadAxis::RightStickY,
        ] {
            ie::raw_axis(&mut r.app, pad, axis, end);
        }
        r.frames(50);
        assert_eq!(r.client().power_w(), 100.0, "{end}: nothing held");
        type_n(&mut r, KeyCode::ArrowUp, 4);
        let keys = r.client().key_power_w();
        assert!((100.0..=130.0).contains(&keys), "{end}: up adds {keys}");
        // In flight: the course, the view and the speed are the keys'.
        type_n(&mut r, KeyCode::KeyG, 1);
        assert!(r.until(300, |r| r.client().god().flying()));
        r.frames(60);
        let at = |r: &Rig| {
            let f = r.client().god().flight();
            (f.speed(), f.yaw, f.view_pitch())
        };
        let (v0, yaw0, pitch0) = at(&r);
        r.frames(60);
        let (v1, yaw1, pitch1) = at(&r);
        assert!((v1 - v0).abs() < 0.5, "{end}: speed {v0} -> {v1}");
        assert!((yaw1 - yaw0).abs() < 1e-3, "{end}: yaw {yaw0} -> {yaw1}");
        assert!(
            (pitch1 - pitch0).abs() < 1e-3,
            "{end}: {pitch0} -> {pitch1}"
        );
        ie::type_key(&mut r.app, KeyCode::ArrowUp, 60);
        assert!(at(&r).0 > v1 + 1.0, "{end}: up in flight");
        // A real stick that comes away from its end counts from then on.
        ie::raw_axis(&mut r.app, pad, GamepadAxis::RightStickX, 0.0);
        r.frames(2);
        let yaw = r.client().god().flight().view_yaw();
        ie::raw_axis(&mut r.app, pad, GamepadAxis::RightStickX, 0.6);
        r.frames(20);
        let turned = r.client().god().flight().view_yaw() - yaw;
        assert!(turned.abs() > 0.05, "{end}: {turned}");
    }
}

/// Every press leaves a line that says what came of it, or why nothing
/// did: the next log answers "the up key does not work".
#[test]
fn a_press_that_does_nothing_says_why_in_the_log() {
    let mut r = rig("power-log");
    ie::real_input(&mut r.app);
    r.client_mut().override_key_power(0.0);
    trainer_sample(&mut r, 120.0, 0.0);
    r.frames(20);
    let press = |r: &mut Rig, code, key| {
        ie::key_event(&mut r.app, code, key, true);
        r.frames(1);
        let line = last_power_line(r);
        ie::key_event(&mut r.app, code, bevy::input::keyboard::Key::ArrowUp, false);
        r.frames(1);
        line
    };
    use bevy::input::keyboard::Key;
    let line = press(&mut r, KeyCode::ArrowUp, Key::ArrowUp);
    assert!(
        line.contains("key ArrowUp pressed: power: trainer: 120 W + keys")
            && !line.contains("no change"),
        "{line}"
    );
    // A keypad's 8 with Num Lock off types an arrow, but is not bound.
    let line = press(&mut r, KeyCode::Numpad8, Key::ArrowUp);
    assert!(
        line.contains("Numpad8") && line.contains("bound to nothing"),
        "{line}"
    );
    let why = take_the_keys(&mut r);
    let watts = r.client().key_power_w();
    let line = press(&mut r, KeyCode::ArrowUp, Key::ArrowUp);
    assert!(line.contains(why), "{line}");
    assert_eq!(r.client().key_power_w(), watts);
}

/// The same for the triggers and the D-pad, which come as buttons: at half
/// or full from the first event on they neither take ↑ back nor add watts
/// by themselves, in the ride and in flight. Found so at the connection,
/// all at once later, or alone (which only its never moving tells).
#[test]
fn a_gamepad_trigger_resting_pulled_does_not_take_the_keys() {
    use GamepadButton as B;
    const LT: B = B::LeftTrigger2;
    const RT: B = B::RightTrigger2;
    // (frames after the connection, what rests, how far, frames to wait)
    let cases: [(usize, &[B], f32, usize); 8] = [
        (5, &[LT], 0.5, 20),
        (5, &[LT], 1.0, 20),
        (5, &[RT], 0.5, 20),
        (5, &[RT], 1.0, 20),
        (5, &[B::DPadUp], 1.0, 20),
        (200, &[LT, RT], 1.0, 20),
        (200, &[LT], 1.0, 450),
        (200, &[LT], 0.5, 450),
    ];
    for (n, (after, rest, value, wait)) in cases.into_iter().enumerate() {
        let what = format!("{rest:?} at {value} after {after} frames");
        let mut r = rig(&format!("resting-trigger-{n}"));
        ie::real_input(&mut r.app);
        r.client_mut().override_key_power(0.0);
        trainer_sample(&mut r, 100.0, 0.0);
        let pad = ie::connect_pad(&mut r.app, "2.4G Wireless Device");
        r.frames(after);
        for b in rest {
            ie::raw_button(&mut r.app, pad, *b, value);
        }
        r.frames(wait);
        trainer_sample(&mut r, 100.0, 60.0);
        assert_eq!(r.client().power_w(), 100.0, "{what}: nothing held");
        type_n(&mut r, KeyCode::ArrowUp, 4);
        let keys = r.client().key_power_w();
        assert!((100.0..=130.0).contains(&keys), "{what}: up adds {keys}");
        r.frames(100);
        assert_eq!(r.client().key_power_w(), keys, "{what}: and they stay");
        // In flight the triggers climb and descend.
        type_n(&mut r, KeyCode::KeyG, 1);
        assert!(r.until(300, |r| r.client().god().flying()));
        r.frames(100);
        let height = |r: &Rig| r.client().god().flight().pos[1];
        let h0 = height(&r);
        r.frames(60);
        assert!((height(&r) - h0).abs() < 0.5, "{what}: height {h0}");
    }
}

/// A real pad whose stick, trigger or D-pad goes to its end in one event (a
/// digital stick, a quick flick) counts from the first push on.
#[test]
fn the_first_full_push_of_a_real_gamepad_counts() {
    let mut r = rig("first-push");
    ie::real_input(&mut r.app);
    r.client_mut().override_key_power(0.0);
    trainer_sample(&mut r, 100.0, 0.0);
    let pad = ie::connect_pad(&mut r.app, "Digital pad");
    r.frames(100);
    let mut before = 0.0;
    for push in 0..3 {
        for on in [1.0, 0.0] {
            match push {
                0 => ie::raw_axis(&mut r.app, pad, GamepadAxis::LeftStickY, on),
                1 => ie::raw_button(&mut r.app, pad, GamepadButton::RightTrigger2, on),
                _ => ie::raw_button(&mut r.app, pad, GamepadButton::DPadUp, on),
            }
            r.frames(20);
        }
        let keys = r.client().key_power_w();
        assert!(keys >= before + 25.0, "push {push}: {before} -> {keys}");
        before = keys;
    }
}

/// The recording of 2026-12-26: off the road in wild mode, standing on a
/// steep meadow, a trainer nobody pedals. ↑ adds watts, the HUD shows them,
/// the server rides with them, and from the first press on the rider moves
/// – slowly, and the screen says that the slope is why.
#[test]
fn typed_up_works_off_the_road_on_a_steep_slope() {
    use ocw_client::input::HINT_STEEP;
    let mut r = off_road_rig("typed-off-road");
    ie::real_input(&mut r.app);
    r.client_mut().override_key_power(0.0);
    trainer_sample(&mut r, 0.0, 0.0);
    r.frames(20);
    // Onto the 40 % ramp, facing up it.
    type_n(&mut r, KeyCode::KeyG, 1);
    assert!(r.until(300, |r| r.client().god().flying()));
    r.client_mut()
        .god_mut()
        .teleport([500.0, 130.0, 250.0], Some(0.0), None);
    r.frames(20);
    type_n(&mut r, KeyCode::KeyG, 1);
    assert!(r.until(1500, |r| !r.client().god().active()), "landed");
    r.frames(50);
    assert!(r.client().off_road_now(), "on the meadow");
    let grade = |r: &Rig| {
        let c = r.client();
        c.track().sample(c.state().distance).grade
    };
    assert!((grade(&r) - 0.4).abs() < 0.05, "{}", grade(&r));
    assert!(r.on_server().state.speed < 0.1);
    let mut last = 0.0;
    for press in 1..=4 {
        type_n(&mut r, KeyCode::ArrowUp, 1);
        let keys = r.client().key_power_w();
        assert_eq!(r.view().key_power_w, keys, "the HUD's (+N keys)");
        assert_eq!(
            r.view().notice.as_deref(),
            Some(HINT_STEEP),
            "press {press}: said on the screen"
        );
        r.frames(100);
        assert!((r.on_server().power_w - keys).abs() < 0.5);
        let v = r.on_server().state.speed;
        assert!(v > last + 0.02, "press {press}: {last} -> {v} m/s");
        last = v;
    }
    assert!(last < 1.0, "{last} m/s: a crawl");
    // Enough of them: faster than walking pace, and no hint.
    type_n(&mut r, KeyCode::ArrowUp, 26);
    r.frames(300);
    assert!(r.on_server().state.speed > 1.0);
    type_n(&mut r, KeyCode::ArrowUp, 1);
    assert_ne!(r.view().notice.as_deref(), Some(HINT_STEEP));
}

/// ↑ at the cap and at the start of a race that holds the rider: the reason
/// stands on the screen for a moment and in the log.
#[test]
fn up_says_the_cap_and_the_held_start() {
    use ocw_client::input::HINT_MAX;
    let mut r = rig("up-says-why");
    ie::real_input(&mut r.app);
    trainer_sample(&mut r, 100.0, 0.0);
    r.client_mut().override_key_power(990.0);
    r.frames(5);
    type_n(&mut r, KeyCode::ArrowUp, 1);
    assert_eq!(r.view().notice.as_deref(), Some(HINT_MAX));
    r.frames(200);
    assert_eq!(r.view().notice, None, "for a moment only");
    // At the cap already: the log says why nothing changes.
    ie::key_event(
        &mut r.app,
        KeyCode::ArrowUp,
        bevy::input::keyboard::Key::ArrowUp,
        true,
    );
    r.frames(1);
    let line = last_power_line(&r);
    assert!(line.contains(HINT_MAX), "{line}");
    ie::key_event(
        &mut r.app,
        KeyCode::ArrowUp,
        bevy::input::keyboard::Key::ArrowUp,
        false,
    );
    r.client_mut().override_key_power(0.0);
    r.frames(200);
    let race = ocw_sim::EventSpec::Race {
        laps: None,
        length_m: Some(300.0),
    };
    send(&mut r, ClientCore::event_start_message(&race, Some(60)));
    assert!(
        r.until(200, |r| r.client().power_held_note().is_some()),
        "held at the start: {}",
        r.log()
    );
    type_n(&mut r, KeyCode::ArrowUp, 1);
    let said = r.view().notice.clone().unwrap_or_default();
    assert!(said.starts_with("held at the start"), "{said}");
    assert!(r.client().key_power_w() >= 25.0, "they count later");
}

/// The log file of a Linux start (spec 11.3 *Log file*): the line of a
/// typed ↑ is in it, so it is there after an AppImage started from the
/// desktop, whose stderr nobody sees.
#[cfg(not(any(target_os = "macos", windows)))]
#[test]
fn a_typed_power_key_is_in_the_log_file() {
    use bevy::log::tracing_subscriber::{layer::SubscriberExt, registry};
    let mut r = rig("log-file");
    ie::real_input(&mut r.app);
    trainer_sample(&mut r, 120.0, 0.0);
    let (layer, path) = crate::logfile::file::layer(&[r.dir.join("logs")]).expect("a file");
    bevy::log::tracing::subscriber::with_default(registry().with(layer), || {
        type_n(&mut r, KeyCode::ArrowUp, 1);
    });
    let log = std::fs::read_to_string(path).expect("the log file");
    assert!(
        log.contains("power keys: key ArrowUp pressed: power: trainer: 120 W + keys"),
        "{log}"
    );
}
