//! Regression (user, 2026-11-30: "a network rider does not show his light
//! in my screen and vice-versa"; spec 14 Phase 9, 9I-S2 *Bike lights*):
//! two riders in one shared session at night, each seen from the other's
//! client the way both apps draw it (`ClientCore` → `view::fill` → the
//! renderer's riders and sky). The other rider's lamps exist, light the
//! road (a beam and a rear light within the light budget), follow its bike
//! and switch with the light state – on both screens.

use std::time::Duration;

use bevy::light::GlobalAmbientLight;
use bevy::prelude::*;
use ocw_client::client::ClientCore;
use ocw_core::{RiderId, RiderProfile};
use ocw_devices::DeviceEvent;
use ocw_render::RideView;
use ocw_render::riders::{Avatar, RidersPlugin};
use ocw_render::sky::{BikeLamp, LampKind, LightsMode, SkyPlugin, SkySettings};
use ocw_server::{ConnectionId, GameServer, ServerConfig};
use ocw_world::Route;

/// 2026-06-21 21:50 UTC: 23:50 in the default zone (Vaduz), deep night.
const NIGHT_MS: i64 = 1_782_078_600_000;

/// Two clients on one in-memory server, driven tick by tick.
struct Session {
    server: GameServer,
    conns: [ConnectionId; 2],
    clients: [ClientCore; 2],
    time_s: f64,
}

impl Session {
    fn new() -> Self {
        let mut server = GameServer::new(
            Route::test_loop(),
            ServerConfig {
                real_epoch_ms: Some(NIGHT_MS),
                ..Default::default()
            },
        );
        let clients = [
            ClientCore::new(Route::test_loop(), "Ada Rider", RiderProfile::default()),
            ClientCore::new(Route::test_loop(), "Bea Climber", RiderProfile::default()),
        ];
        let conns = [server.connect(), server.connect()];
        let mut s = Self {
            server,
            conns,
            clients,
            time_s: 0.0,
        };
        for i in 0..2 {
            let hello = s.clients[i].hello();
            s.send(i, &hello);
        }
        s
    }

    fn send(&mut self, i: usize, bytes: &[u8]) {
        for reply in self.server.handle(self.conns[i], bytes) {
            self.clients[i].on_server_message(&reply, self.time_s);
        }
    }

    /// Both ride (`watts` each) for `seconds`.
    fn ride(&mut self, watts: [f64; 2], seconds: f64) {
        let ticks = (seconds * f64::from(ocw_core::SIM_TICK_HZ)).round() as u32;
        for n in 0..ticks {
            if n % 12 == 0 {
                for (i, w) in watts.iter().enumerate() {
                    let event = DeviceEvent::Power {
                        watts: *w,
                        cadence_rpm: Some(90.0),
                        timestamp: Duration::from_secs_f64(self.time_s),
                    };
                    if let Some(sample) = self.clients[i].on_device_event(event) {
                        self.send(i, &sample);
                    }
                }
            }
            for msg in self.server.tick() {
                for c in &mut self.clients {
                    c.on_server_message(&msg, self.time_s);
                }
            }
            for (conn, msg) in self.server.take_directed() {
                if let Some(i) = self.conns.iter().position(|c| *c == conn) {
                    self.clients[i].on_server_message(&msg, self.time_s);
                }
            }
            for c in &mut self.clients {
                c.predict_step();
            }
            self.time_s += ocw_core::SIM_DT;
        }
    }

    /// Client `i`'s frame: its riders and its sky (the shared clock).
    fn view(&mut self, i: usize) -> RideView {
        let mut view = RideView::new(Route::test_loop());
        let now = self.time_s;
        ocw_client::view::fill(
            &mut view,
            &self.clients[i],
            now,
            now,
            0.0,
            Default::default(),
            false,
        );
        let (zone, _) = ocw_client::sky::place_zone(None, None);
        view.sky = ocw_client::sky::sky_view(&mut self.clients[i], now, &zone, None, 0.1);
        view
    }
}

/// The renderer of one client (headless): its riders and its sky.
fn screen(view: RideView) -> App {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, TransformPlugin, AssetPlugin::default()))
        .init_asset::<Mesh>()
        .init_asset::<StandardMaterial>()
        .init_asset::<ocw_render::gear::GearMaterial>()
        .insert_resource(bevy::time::TimeUpdateStrategy::ManualDuration(
            Duration::from_millis(20),
        ))
        .insert_resource(GlobalAmbientLight::default())
        .insert_resource(ClearColor::default())
        .insert_resource(view)
        .add_plugins(ocw_render::console::ConsoleCorePlugin)
        .add_plugins((RidersPlugin, SkyPlugin));
    app.world_mut().resource_mut::<SkySettings>().mode = ocw_render::sky::SkyMode::Simple;
    for _ in 0..3 {
        app.update();
    }
    app
}

/// The avatar entity of rider `id`.
fn avatar_of(app: &mut App, id: RiderId) -> Entity {
    let w = app.world_mut();
    w.query::<(Entity, &Avatar)>()
        .iter(w)
        .find(|(_, a)| a.id == id)
        .map(|(e, _)| e)
        .unwrap_or_else(|| panic!("no avatar of {id:?}"))
}

/// The lamps of `avatar`: (kind, shown, world position).
fn lamps_of(app: &mut App, avatar: Entity) -> Vec<(LampKind, bool, Vec3)> {
    let w = app.world_mut();
    w.query::<(&BikeLamp, &Visibility, &GlobalTransform)>()
        .iter(w)
        .filter(|(b, _, _)| b.avatar == avatar)
        .map(|(b, v, g)| (b.kind, *v != Visibility::Hidden, g.translation()))
        .collect()
}

fn position(app: &App, e: Entity) -> Vec3 {
    app.world().get::<GlobalTransform>(e).unwrap().translation()
}

#[test]
fn every_rider_in_a_shared_ride_shows_its_lights_on_the_others_screen() {
    let mut s = Session::new();
    s.ride([180.0, 260.0], 3.0);
    let ids = [
        s.clients[0].rider_id().expect("Ada joined"),
        s.clients[1].rider_id().expect("Bea joined"),
    ];
    for me in 0..2 {
        let other = 1 - me;
        let view = s.view(me);
        assert!(
            view.sky.as_ref().is_some_and(|k| k.sky.light.lights_on),
            "night on the shared clock"
        );
        assert_eq!(view.riders.len(), 2, "both riders in client {me}'s view");
        let mut app = screen(view);
        let theirs = avatar_of(&mut app, ids[other]);
        let lamps = lamps_of(&mut app, theirs);
        // The other rider's lamps: halos front and rear, a beam on the
        // road and a red rear light (near: within the light budget).
        for kind in [
            LampKind::FrontGlow,
            LampKind::RearGlow,
            LampKind::Beam,
            LampKind::RearLight,
        ] {
            assert!(
                lamps.iter().any(|l| l.0 == kind && l.1),
                "client {me}: the other rider's {kind:?} is shown: {lamps:?}"
            );
        }
        // They sit on its bike.
        let at = position(&app, theirs);
        for l in lamps.iter().filter(|l| l.0 != LampKind::Pool) {
            assert!(
                l.2.distance(at) < 2.0,
                "{:?} on the bike: {} vs {at}",
                l.0,
                l.2
            );
        }
        // … and follow it: both ride on, the other's lamps go with it.
        s.ride([180.0, 260.0], 2.0);
        let next = s.view(me);
        *app.world_mut().resource_mut::<RideView>() = next;
        for _ in 0..2 {
            app.update();
        }
        let moved = position(&app, theirs);
        assert!(moved.distance(at) > 5.0, "it rode on: {at} → {moved}");
        let beam = lamps_of(&mut app, theirs)
            .into_iter()
            .find(|l| l.0 == LampKind::Beam)
            .unwrap();
        assert!(
            beam.1 && beam.2.distance(moved) < 2.0,
            "{beam:?} at {moved}"
        );
        // The light state switches them: `display.bike_lights off`, then
        // auto again.
        app.world_mut().resource_mut::<SkySettings>().lights = LightsMode::Off;
        app.update();
        assert!(lamps_of(&mut app, theirs).iter().all(|l| !l.1), "off");
        app.world_mut().resource_mut::<SkySettings>().lights = LightsMode::Auto;
        app.update();
        assert!(
            lamps_of(&mut app, theirs)
                .iter()
                .any(|l| l.0 == LampKind::Beam && l.1),
            "on again"
        );
        // By day (the time machine's noon on the same clock) they are off.
        let mut day = app.world().resource::<RideView>().sky.clone().unwrap();
        let zone = ocw_sky::Zone::get("Europe/Vaduz").unwrap();
        let (noon, _) = zone.instant((2026, 6, 21), (13, 0, 0)).unwrap();
        day.sky = ocw_sky::Sky::at(noon, &zone, ocw_sky::zone::DEFAULT_PLACE, 0.1);
        app.world_mut().resource_mut::<RideView>().sky = Some(day);
        app.update();
        assert!(lamps_of(&mut app, theirs).iter().all(|l| !l.1), "day");
    }
}

/// A remote rider's avatar is built again when its look or parts arrive
/// or change (e.g. its light set after the join): the new avatar gets its
/// lamps, none are left behind from the old one (lead of the test-gap
/// analysis, 2026-11-30).
#[test]
fn a_rebuilt_remote_avatar_gets_its_lamps_again() {
    let mut s = Session::new();
    s.ride([180.0, 260.0], 3.0);
    let theirs_id = s.clients[1].rider_id().expect("Bea joined");
    let view = s.view(0);
    let mut app = screen(view);
    let before = avatar_of(&mut app, theirs_id);
    assert!(
        lamps_of(&mut app, before)
            .iter()
            .any(|l| l.0 == LampKind::Beam && l.1)
    );
    // Its light set arrives: another bike model, a new avatar.
    {
        let mut v = app.world_mut().resource_mut::<RideView>();
        let r = v.riders.iter_mut().find(|r| r.id == theirs_id).unwrap();
        r.parts.push("lights.set".into());
    }
    for _ in 0..3 {
        app.update();
    }
    let after = avatar_of(&mut app, theirs_id);
    assert_ne!(before, after, "rebuilt");
    let lamps = lamps_of(&mut app, after);
    for kind in [
        LampKind::FrontGlow,
        LampKind::RearGlow,
        LampKind::Beam,
        LampKind::RearLight,
    ] {
        assert!(
            lamps.iter().any(|l| l.0 == kind && l.1),
            "{kind:?} after the rebuild: {lamps:?}"
        );
    }
    let at = position(&app, after);
    assert!(
        lamps
            .iter()
            .filter(|l| l.0 != LampKind::Pool)
            .all(|l| l.2.distance(at) < 2.0)
    );
    // Nothing left of the old avatar's lamps.
    let w = app.world_mut();
    assert!(
        w.query::<&BikeLamp>().iter(w).all(|b| b.avatar != before),
        "no lamps of the old avatar"
    );
    // One set of lamps per avatar.
    assert_eq!(
        lamps.iter().filter(|l| l.0 == LampKind::Beam).count(),
        1,
        "{lamps:?}"
    );
}
