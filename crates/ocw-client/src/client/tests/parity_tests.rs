//! Remote parity (spec 11.4.3 T1 (a), L2m): two clients on one in-memory
//! server. For every per-rider attribute, rider A's own view of A and
//! rider B's view of A must agree – or, for an attribute only its owner
//! may see (the Echo rider), B must not see it. The table below lists
//! every row with the wire fields it covers;
//! `every_per_rider_wire_field_has_a_parity_row` fails when
//! `RiderUpdate`, `RiderBuild` or `RiderLook` gets a field that has
//! neither a row nor a reason in [`NOT_SEEN`] (the field lists come from
//! the compiled schema, `ocw_protocol::testkit::fields`).
//!
//! The render side – that a remote avatar gets the same lamps, lenses and
//! parts as the own one, also after it is rebuilt – is T1 (b),
//! `crates/ocw-render/tests/remote_parity.rs`. The photographer and the
//! voice speaking indicator are not `RiderUpdate` fields: they have their
//! own L2m / L3 tests (`another_rider_sees_the_photographer_at_the_same_
//! place_and_time`, `the_lips_move_while_heard_speaking`).

use std::collections::BTreeSet;

use ocw_protocol::testkit::{Rng, fields, random_look};
use ocw_sim::offroad::test_world::world as off_road_world;

use super::*;

/// One client of the pair.
struct Side {
    client: ClientCore,
    conn: ocw_server::ConnectionId,
    /// The last snapshot this client received (wire-level rows).
    snapshot: Option<v1::Snapshot>,
}

impl Side {
    fn deliver(&mut self, bytes: &[u8], t: f64) {
        if let Ok(S::Snapshot(s)) = ocw_protocol::decode_server(bytes) {
            self.snapshot = Some(s);
        }
        self.client.on_server_message(bytes, t);
    }

    fn id(&self) -> RiderId {
        self.client.rider_id().expect("joined")
    }

    /// The rider `of` as this client draws it at `t`.
    fn sees(&self, of: RiderId, t: f64) -> Option<RiderView> {
        self.client.view(t, 1.0).into_iter().find(|r| r.id == of)
    }
}

/// Rider A ("Ada Rider", the host: the first to join) and rider B ("Bea
/// Climber") on one server, both riding.
struct Parity {
    server: GameServer,
    a: Side,
    b: Side,
    t: f64,
    watts: f64,
}

impl Parity {
    fn new(mut server: GameServer, a: ClientCore, b: ClientCore) -> Self {
        let join = |server: &mut GameServer, client: ClientCore| {
            let conn = server.connect();
            let mut side = Side {
                client,
                conn,
                snapshot: None,
            };
            for r in server.handle(conn, &side.client.hello()) {
                side.deliver(&r, 0.0);
            }
            side
        };
        let a = join(&mut server, a);
        let b = join(&mut server, b);
        let mut p = Self {
            server,
            a,
            b,
            t: 0.0,
            watts: 230.0,
        };
        p.run(1.0);
        p
    }

    /// The test loop with dev commands (and `config` changes).
    fn on_route(config: impl FnOnce(&mut ServerConfig)) -> Self {
        let mut c = ServerConfig {
            allow_dev_commands: true,
            start_m: 0.0,
            allow_local_events: true,
            voice: None,
            ..Default::default()
        };
        config(&mut c);
        Self::new(
            GameServer::new(route(), c),
            ClientCore::new(route(), "Ada Rider", RiderProfile::default()),
            ClientCore::new(route(), "Bea Climber", RiderProfile::default()),
        )
    }

    /// Free ride on `net` from its first edge, `offset_m` along.
    fn free(net: Arc<RoadNetwork>, edge: usize, offset_m: f64) -> Self {
        let server = GameServer::new(
            ocw_server::Course::FreeRide {
                net: net.clone(),
                start: ocw_sim::FreeRideStart {
                    edge,
                    offset_m,
                    forward: true,
                },
            },
            ServerConfig {
                allow_dev_commands: true,
                start_m: 0.0,
                voice: None,
                ..Default::default()
            },
        );
        Self::new(
            server,
            ClientCore::free_ride(net.clone(), "Ada Rider", RiderProfile::default())
                .with_geo_origin((47.14, 9.52)),
            ClientCore::free_ride(net, "Bea Climber", RiderProfile::default())
                .with_geo_origin((47.14, 9.52)),
        )
    }

    /// A's message to the server; the replies go to A.
    fn send_a(&mut self, bytes: &[u8]) {
        for r in self.server.handle(self.a.conn, bytes) {
            self.a.deliver(&r, self.t);
        }
    }

    /// `seconds` at the real rates: 50 Hz server and prediction, 4 Hz
    /// trainer samples from both riders; A's unicorn flies on (hovering)
    /// while A is in god mode.
    fn run(&mut self, seconds: f64) {
        let ticks = (seconds * f64::from(ocw_core::SIM_TICK_HZ)).round() as u32;
        let flat = |_: f64, _: f64| Some(0.0);
        for _ in 0..ticks {
            let t = self.t;
            if (t * 4.0).fract() < 1e-9 {
                for side in [&mut self.a, &mut self.b] {
                    if let Some(sample) = side.client.on_device_event(power(self.watts, t)) {
                        for r in self.server.handle(side.conn, &sample) {
                            side.deliver(&r, t);
                        }
                    }
                }
            }
            if self.a.client.god().flying() {
                self.a.client.god_mut().step(
                    &ocw_sim::god::FlightInput::default(),
                    (0.0, 0.0),
                    0.0,
                    ocw_core::SIM_DT,
                    t,
                    &flat,
                    None,
                );
                if let Some(m) = self.a.client.god_mut().pose_message(t) {
                    self.send_a(&m);
                }
            }
            let out = self.server.tick();
            let directed = self.server.take_directed();
            for side in [&mut self.a, &mut self.b] {
                for m in &out {
                    side.deliver(m, t);
                }
                for (to, m) in &directed {
                    if *to == side.conn {
                        side.deliver(m, t);
                    }
                }
                side.client.predict_step();
            }
            self.t = ((t + ocw_core::SIM_DT) * 1000.0).round() / 1000.0;
        }
    }

    /// A as A draws itself, and A as B draws it.
    fn both(&self) -> (RiderView, RiderView) {
        let a = self.a.id();
        let own = self.a.sees(a, self.t).expect("A draws itself");
        assert!(own.is_local);
        let seen = self.b.sees(a, self.t).expect("B draws A");
        assert!(!seen.is_local);
        (own, seen)
    }
}

/// A row of the parity table: the attribute, the wire fields it covers
/// ("Message.field") and its test.
struct Row {
    attribute: &'static str,
    test: &'static str,
    wire: &'static [&'static str],
}

/// The fields of the three messages that are no attribute another rider
/// sees, each with the reason.
const NOT_SEEN: &[(&str, &str)] = &[
    ("RiderUpdate.rider_id", "the key of every row"),
    ("RiderBuild.rider_id", "the key of every row"),
    (
        "RiderUpdate.animation_state",
        "never set by the server (always 0); the client animates from speed, power and cues",
    ),
    (
        "RiderUpdate.last_input_seq",
        "the own reconciliation only (prediction), nothing another rider draws",
    ),
    (
        "RiderUpdate.input_client_tick",
        "the own reconciliation's input ack (spec 6.2.1 O2), nothing another rider draws",
    ),
    (
        "RiderUpdate.inputs_missed",
        "the own inputs the server never got (spec 6.2.1 N12: the overlay, the longer repeats), nothing another rider draws",
    ),
    (
        "RiderUpdate.account_id",
        "the voice blocks' key, never drawn; needs a signing accounts backend – \
         ocw-server `accounts_in_snapshots_and_blocks_by_account`",
    ),
];

/// The table: every row is a test of its own (named in `test`).
macro_rules! parity_rows {
    ($($test:ident : $attribute:literal, [$($field:literal),* $(,)?] => $check:path;)*) => {
        const ROWS: &[Row] = &[$(Row {
            attribute: $attribute,
            test: stringify!($test),
            wire: &[$($field),*],
        }),*];
        $(
            #[test]
            fn $test() {
                $check()
            }
        )*
    };
}

parity_rows! {
    parity_position_speed_heading: "position, speed, heading",
        ["RiderUpdate.distance_cm", "RiderUpdate.speed_mm_s", "RiderUpdate.lateral_offset_cm",
         "RiderUpdate.heading_mrad", "RiderUpdate.turn_curvature_e4"] => position;
    parity_power: "power", ["RiderUpdate.power_w"] => power_row;
    parity_name: "display name", ["RiderUpdate.display_name"] => name;
    parity_bike_and_parts: "bike model, parts and their effect",
        ["RiderUpdate.bike_profile", "RiderUpdate.build_hash", "RiderBuild.build_hash",
         "RiderBuild.bike_profile", "RiderBuild.parts", "RiderBuild.flat_gain_e4",
         "RiderBuild.climb_gain_e4", "RiderBuild.bike_mass_g", "RiderBuild.capped"] => bike_and_parts;
    parity_lights: "bike lights (from the parts)", [] => lights;
    parity_look_character_kit: "look: kit colours, character (face, hairline, …), kit design",
        ["RiderUpdate.look", "RiderBuild.look",
         "RiderLook.frame_rgb", "RiderLook.jersey_rgb", "RiderLook.helmet_rgb",
         "RiderLook.kit_pattern", "RiderLook.height_cm", "RiderLook.body_build", "RiderLook.skin",
         "RiderLook.face", "RiderLook.hair", "RiderLook.hair_rgb", "RiderLook.glasses",
         "RiderLook.kit_second_rgb", "RiderLook.kit_third_rgb", "RiderLook.race_number",
         "RiderLook.helmet_pattern", "RiderLook.shorts_rgb", "RiderLook.socks_rgb",
         "RiderLook.shoes_rgb", "RiderLook.gloves_rgb", "RiderLook.helmet_finish",
         "RiderLook.shoe_finish", "RiderLook.body_type", "RiderLook.appearance_age",
         "RiderLook.moustache", "RiderLook.beard", "RiderLook.facial_hair_rgb",
         "RiderLook.greying", "RiderLook.eye_colour", "RiderLook.body_shape",
         "RiderLook.skin_tone", "RiderLook.face_shape", "RiderLook.hairline",
         "RiderLook.lens_rgb", "RiderLook.body_kind", "RiderLook.kit_cut",
         "RiderLook.face_slider", "RiderLook.lip_makeup", "RiderLook.eyeliner",
         "RiderLook.hair_style", "RiderLook.fringe", "RiderLook.hair_tie",
         "RiderLook.glasses_frame_rgb"] => look;
    parity_crash_and_down: "crash / down", ["RiderUpdate.crash"] => crash;
    parity_bump_wobble: "soft bump (wobble)", ["RiderUpdate.bump"] => bump;
    parity_damage: "damage drawn on bike and rider", ["RiderUpdate.damage"] => damage;
    parity_status_signs: "status signs (menu phone, VR, muted, in voice)",
        ["RiderUpdate.status"] => status;
    parity_hearts: "hearts", ["RiderUpdate.hearts"] => hearts;
    parity_restart: "restart (a teleport to the start)", ["RiderUpdate.restarts"] => restart;
    parity_unicorn: "unicorn (god mode)", ["RiderUpdate.mode", "RiderUpdate.god"] => unicorn;
    parity_echo_only_for_its_owner: "Echo rider: only its owner sees it",
        ["RiderUpdate.echo"] => echo;
    parity_off_road_pose: "off-road pose on the terrain", ["RiderUpdate.off_road"] => off_road;
    parity_wild_position: "wild rider on a road", ["RiderUpdate.wild"] => wild_position;
    parity_reverse: "reverse: negative power, backwards",
        ["RiderUpdate.backwards", "RiderUpdate.power_negative"] => reverse;
}

/// The table is complete: every field of the per-rider messages has a
/// row or a reason, and the table names no field the schema lacks.
#[test]
fn every_per_rider_wire_field_has_a_parity_row() {
    let covered: BTreeSet<&str> = ROWS
        .iter()
        .flat_map(|r| r.wire.iter().copied())
        .chain(NOT_SEEN.iter().map(|(f, _)| *f))
        .collect();
    let mut schema = BTreeSet::new();
    for message in ["RiderUpdate", "RiderBuild", "RiderLook"] {
        let names = fields(message);
        assert!(!names.is_empty(), "{message} is in the schema");
        for f in names {
            schema.insert(format!("{message}.{f}"));
        }
    }
    let missing: Vec<&String> = schema
        .iter()
        .filter(|f| !covered.contains(f.as_str()))
        .collect();
    assert!(
        missing.is_empty(),
        "per-rider wire fields without a parity row (add a row to parity_tests.rs, \
         or a reason to NOT_SEEN): {missing:?}"
    );
    let stale: Vec<&&str> = covered.iter().filter(|f| !schema.contains(**f)).collect();
    assert!(
        stale.is_empty(),
        "rows name fields the schema lacks: {stale:?}"
    );
    let tests: BTreeSet<&str> = ROWS.iter().map(|r| r.test).collect();
    assert_eq!(tests.len(), ROWS.len(), "one test per row");
    assert!(ROWS.iter().all(|r| !r.attribute.is_empty()));
}

fn position() {
    let mut p = Parity::on_route(|_| {});
    p.run(15.0);
    for _ in 0..10 {
        p.run(0.37);
        let (own, seen) = p.both();
        let (o, s) = (own.state, seen.state);
        // B draws the others slightly in the past (the interpolation).
        let behind = o.distance - s.distance;
        let lag = o.speed * (INTERPOLATION_DELAY_S + 0.25) + 1.0;
        assert!((-0.5..lag).contains(&behind), "{behind} m behind (≤ {lag})");
        assert!(
            (o.speed - s.speed).abs() < 0.3,
            "{} vs {}",
            o.speed,
            s.speed
        );
        assert!(
            (o.lateral_offset - s.lateral_offset).abs() < 0.15,
            "{o:?} {s:?}"
        );
        assert!((o.heading - s.heading).abs() < 0.05, "{o:?} {s:?}");
        assert!(
            (o.turn_curvature - s.turn_curvature).abs() < 0.01,
            "{o:?} {s:?}"
        );
    }
}

fn power_row() {
    let mut p = Parity::on_route(|_| {});
    p.run(5.0);
    let (own, seen) = p.both();
    assert!(
        (own.power_w - seen.power_w).abs() < 5.0,
        "{} vs {}",
        own.power_w,
        seen.power_w
    );
}

/// Rider A at -100 W (spec 3.2 *Negative watts reverse*): B sees A
/// backing at the same speed with the same negative power, the signs on
/// the wire.
fn reverse() {
    let mut p = Parity::on_route(|_| {});
    p.run(20.0);
    // The trainer's 230 W and the keys' -330 W: -100 W in all.
    let m = p.a.client.override_key_power(-330.0).expect("sent at once");
    p.send_a(&m);
    p.run(15.0);
    let (own, seen) = p.both();
    assert!(own.power_w < -99.0, "{}", own.power_w);
    assert!(
        (own.power_w - seen.power_w).abs() < 1.0,
        "{} vs {}",
        own.power_w,
        seen.power_w
    );
    assert!(own.state.speed < -1.0, "{:?}", own.state);
    assert!(
        (own.state.speed - seen.state.speed).abs() < 0.1,
        "{} vs {}",
        own.state.speed,
        seen.state.speed
    );
    let a = p.a.id();
    let u =
        p.b.snapshot
            .as_ref()
            .unwrap()
            .riders
            .iter()
            .find(|u| u.rider_id == a.0)
            .unwrap();
    assert!(u.backwards && u.power_negative, "{u:?}");
}

fn name() {
    let mut p = Parity::on_route(|_| {});
    p.run(1.0);
    let (own, seen) = p.both();
    assert_eq!(own.name, "Ada Rider");
    assert_eq!(seen.name, own.name);
}

fn bike_and_parts() {
    let mut p = Parity::on_route(|_| {});
    let parts: Vec<String> = UPGRADES.map(String::from).to_vec();
    let m =
        p.a.client
            .change_bike("road", ProfileId::Road, RiderLook::default(), &parts);
    p.send_a(&m);
    p.run(1.0);
    let (own, seen) = p.both();
    assert!(!own.parts.is_empty());
    assert_eq!((seen.bike, &seen.parts), (own.bike, &own.parts));
    let a = p.a.id();
    let effect = p.a.client.own_effect().expect("the server's word").clone();
    let told = p.b.client.builds.get(&a).expect("B knows A's build");
    assert_eq!(told.effect, effect.effect);
    assert_eq!(told.hash, effect.hash);
    // Another frame and no parts.
    let m =
        p.a.client
            .change_bike("gravel", ProfileId::Gravel, RiderLook::default(), &[]);
    p.send_a(&m);
    p.run(1.0);
    let (own, seen) = p.both();
    assert_eq!(own.bike, ProfileId::Gravel);
    assert_eq!((seen.bike, &seen.parts), (own.bike, &own.parts));
}

fn lights() {
    let mut p = Parity::on_route(|_| {});
    for parts in [vec!["lights.set".to_string()], Vec::new()] {
        let m =
            p.a.client
                .change_bike("road", ProfileId::Road, RiderLook::default(), &parts);
        p.send_a(&m);
        p.run(1.0);
        let (own, seen) = p.both();
        let lamps = |r: &RiderView| ocw_render::sky::bike_lights(r.bike, &r.parts);
        assert_eq!(lamps(&seen), lamps(&own), "{parts:?}");
        assert_eq!(
            ocw_render::sky::fitted_lights(&seen.parts).is_some(),
            !parts.is_empty()
        );
    }
}

fn look() {
    let mut p = Parity::on_route(|_| {});
    let mut r = Rng::new(0x7171);
    let mut last = RiderLook::default();
    for i in 0..40 {
        let look = random_look(&mut r);
        let m = p.a.client.change_bike("road", ProfileId::Road, look, &[]);
        p.send_a(&m);
        p.run(0.3);
        let (own, seen) = p.both();
        assert_eq!(own.look, Some(look), "look {i}: A's own");
        assert_eq!(seen.look, own.look, "look {i}: as B sees A");
        last = look;
    }
    // A newcomer gets the whole look with its welcome.
    let conn = p.server.connect();
    let mut late = ClientCore::new(route(), "Cleo Sprinter", RiderProfile::default());
    for m in p.server.handle(conn, &late.hello()) {
        late.on_server_message(&m, p.t);
    }
    for m in (0..10).flat_map(|_| p.server.tick()) {
        late.on_server_message(&m, p.t);
    }
    let a = p.a.id();
    assert_eq!(late.rider_character(a), Some(last.character));
    assert_eq!(late.rider_design(a), Some(last.design));
}

fn crash() {
    let mut p = Parity::new(
        GameServer::new(route(), local_config_fixed(0, 3)),
        ClientCore::new(route(), "Ada Rider", RiderProfile::default()),
        ClientCore::new(route(), "Bea Climber", RiderProfile::default()),
    );
    p.run(5.0);
    p.send_a(&ClientCore::stage_message(true));
    p.run(0.6);
    let (own, seen) = p.both();
    let (o, s) = (
        own.crash.expect("A is down"),
        seen.crash.expect("B sees A down"),
    );
    assert_eq!((o.kind, o.by), (s.kind, s.by));
    assert!((o.elapsed_s - s.elapsed_s).abs() < 0.3, "{o:?} vs {s:?}");
    // Up again on both screens.
    p.run(15.0);
    let (own, seen) = p.both();
    assert!(own.crash.is_none() && seen.crash.is_none());
}

fn bump() {
    let mut p = Parity::new(
        GameServer::new(route(), local_config_fixed(0, 5)),
        ClientCore::new(route(), "Ada Rider", RiderProfile::default()),
        ClientCore::new(route(), "Bea Climber", RiderProfile::default()),
    );
    p.run(5.0);
    p.send_a(&ClientCore::stage_message(false));
    let (mut own_max, mut seen_max) = (0.0f64, 0.0f64);
    for _ in 0..100 {
        p.run(0.02);
        let (own, seen) = p.both();
        own_max = own_max.max(own.wobble.abs());
        seen_max = seen_max.max(seen.wobble.abs());
    }
    assert!(own_max > 1e-3, "A wobbles: {own_max}");
    assert!(seen_max > 1e-3, "B sees A wobble: {seen_max}");
    assert!(
        (own_max - seen_max).abs() < 0.5 * own_max.max(seen_max),
        "{own_max} vs {seen_max}"
    );
}

fn damage() {
    let mut p = Parity::new(
        GameServer::new(route(), local_config_fixed(0, 7)),
        ClientCore::new(route(), "Ada Rider", RiderProfile::default()),
        ClientCore::new(route(), "Bea Climber", RiderProfile::default()),
    );
    p.send_a(&ClientCore::damage_rules_message(true));
    p.run(1.0);
    p.send_a(&ClientCore::stage_damage_message("frame", 0.4));
    p.send_a(&ClientCore::stage_damage_message("front_wheel", 0.5));
    p.run(1.5);
    let (own, seen) = p.both();
    let o = own.damage.expect("A's bike shows damage");
    assert_eq!(seen.damage, Some(o), "B sees the same marks");
}

fn status() {
    let mut p = Parity::on_route(|_| {});
    for st in [
        v1::RiderStatus {
            in_menu: true,
            voice_muted: true,
            in_voice: true,
            ..Default::default()
        },
        v1::RiderStatus {
            in_vr: true,
            in_voice: true,
            ..Default::default()
        },
        v1::RiderStatus::default(),
    ] {
        let m = p.a.client.set_status(st.clone()).expect("a change");
        p.send_a(&m);
        p.run(1.0);
        let (own, seen) = p.both();
        let shown = |s: &ocw_render::Signs| (s.in_menu, s.voice_muted, s.in_vr);
        assert_eq!(shown(&seen.signs), shown(&own.signs), "{st:?}");
        assert_eq!(shown(&own.signs), (st.in_menu, st.voice_muted, st.in_vr));
    }
}

fn hearts() {
    let mut p = Parity::on_route(|_| {});
    p.watts = 400.0;
    p.run(40.0);
    let a = p.a.id();
    let own = p.a.client.server_hearts();
    assert!(own >= 1, "A earned hearts: {own}");
    // No view draws another rider's hearts (they are the rider's wallet,
    // the own HUD shows them): B gets them on the wire, the same number.
    let of = |s: &Side| {
        s.snapshot
            .as_ref()
            .and_then(|x| x.riders.iter().find(|u| u.rider_id == a.0))
            .map(|u| u.hearts)
    };
    assert_eq!(of(&p.b), Some(own));
    assert_eq!(of(&p.a), Some(own));
}

fn restart() {
    let mut p = Parity::on_route(|_| {});
    p.run(30.0);
    let (own, seen) = p.both();
    assert!(own.state.distance > 100.0 && seen.state.distance > 100.0);
    let m =
        p.a.client
            .restart_message()
            .expect("restart on this server");
    p.send_a(&m);
    p.run(1.0);
    let (own, seen) = p.both();
    assert!(own.state.distance < 30.0, "A at the start: {:?}", own.state);
    assert!(
        seen.state.distance < 30.0,
        "B sees A at the start: {:?}",
        seen.state
    );
}

fn unicorn() {
    let net = Arc::new(RoadNetwork::new(grid()));
    let edge = (0..net.graph().edges.len())
        .find(|&e| net.edge(e).from.0 == 1 && net.edge(e).to.0 == 2)
        .unwrap();
    let mut p = Parity::free(net, edge, 50.0);
    let m =
        p.a.client
            .god_mut()
            .request_enter(p.t)
            .expect("the host may");
    p.send_a(&m);
    p.run(2.0);
    let a = p.a.id();
    let own: Vec<_> = p.a.client.unicorns(p.t);
    let seen: Vec<_> = p.b.client.unicorns(p.t);
    let own = own.iter().find(|u| u.id == a).expect("A's own unicorn");
    let seen = seen.iter().find(|u| u.id == a).expect("B sees A's unicorn");
    assert!(own.is_local && !seen.is_local);
    assert_eq!(seen.name, own.name);
    let d = (own.pos[0] - seen.pos[0]).hypot(own.pos[2] - seen.pos[2]);
    assert!(d < 5.0, "{d} m apart: {:?} vs {:?}", own.pos, seen.pos);
}

fn echo() {
    let mut p = Parity::on_route(|c| c.allow_echo_bot = true);
    p.send_a(&ClientCore::echo_request_message(true, false));
    p.run(5.0);
    let echo = p.a.client.echo_rider().expect("A's Echo rider");
    assert!(p.a.sees(echo, p.t).is_some(), "A draws its Echo rider");
    assert_eq!(p.b.client.echo_rider(), None);
    assert!(
        p.b.sees(echo, p.t).is_none(),
        "B must not see A's Echo rider"
    );
    let view = p.b.client.view(p.t, 1.0);
    assert_eq!(view.len(), 2, "B draws A and itself only: {view:?}");
    assert!(
        p.b.snapshot
            .as_ref()
            .unwrap()
            .riders
            .iter()
            .all(|u| u.rider_id != echo.0),
        "not even on B's wire"
    );
}

fn wild_position() {
    let mut p = Parity::free(off_road_world(), 0, 100.0);
    let id = p.a.id();
    let paths = p.b.client.stats().path_updates;
    p.a.client.set_wild(true);
    let steer = p.a.client.steer_message(p.t).unwrap();
    p.send_a(&steer);
    p.run(3.0);
    let (own, seen) = p.both();
    for side in [&p.a, &p.b] {
        let riders = &side.snapshot.as_ref().unwrap().riders;
        let pos = riders
            .iter()
            .find(|r| r.rider_id == id.0)
            .unwrap()
            .wild
            .unwrap();
        assert!(pos.edge_id.is_some() && pos.forward && pos.offset_cm > 10_000);
        assert!(
            riders
                .iter()
                .find(|r| r.rider_id == p.b.id().0)
                .unwrap()
                .wild
                .is_none()
        );
    }
    let track = &p.b.client.free.as_ref().unwrap().others[&id];
    let a = p.a.client.track().sample(own.state.distance);
    let b = track.sample(seen.state.distance);
    assert!(close(
        a.position,
        b.position,
        own.state.speed * (INTERPOLATION_DELAY_S + 0.25) + 2.0
    ));
    assert_eq!(p.b.client.stats().path_updates, paths);
    assert!(p.a.client.wild() && !p.b.client.wild());
}

fn off_road() {
    let mut p = Parity::free(off_road_world(), 0, 100.0);
    // A flies over the meadow north of the road and lands there.
    let m = p.a.client.god_mut().request_enter(p.t).unwrap();
    p.send_a(&m);
    p.a.client
        .god_mut()
        .teleport([900.0, 80.0, 800.0], Some(0.0), None);
    p.run(0.2);
    let spot = p.a.client.landing(900.0, 800.0, 0.0).unwrap();
    assert!(spot.allowed(), "{spot:?}");
    p.a.client.god_mut().set_landing_at(Some(spot));
    let m = p.a.client.god_mut().request_leave(false, p.t).unwrap();
    p.send_a(&m);
    p.run(4.0);
    let a = p.a.id();
    assert!(
        p.server.session().off_road(a).is_some(),
        "A is off the road"
    );
    p.run(6.0);
    let place = |side: &Side| {
        let tracks = side.client.off_road_tracks(p.t);
        let track = tracks.get(&a).expect("A's terrain track");
        let r = side.sees(a, p.t).unwrap();
        let at = track
            .sample(r.state.distance)
            .offset_position(r.state.lateral_offset);
        (at, r.state.speed)
    };
    let (own, speed) = place(&p.a);
    let (seen, _) = place(&p.b);
    let d = (own[0] - seen[0]).hypot(own[2] - seen[2]);
    assert!(
        d < speed * (INTERPOLATION_DELAY_S + 0.25) + 2.0,
        "{d} m apart: {own:?} vs {seen:?}"
    );
}
