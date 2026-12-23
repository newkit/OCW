//! A ride of many riders whose every message is compared: riders join
//! and leave, pass each other, crash, stand on the same spot, ride far
//! from the others, fly, ask for an Echo rider; old and new apps in one
//! room; the clock and the weather change.

use sha2::Digest;

use crate::*;
use ocw_protocol::{client_message, decode_server};

/// The digest of everything sent, to whom and in which order.
#[derive(Default)]
pub(super) struct Sent {
    digest: sha2::Sha256,
    pub messages: usize,
    pub bytes: usize,
    /// The most parts a snapshot was split into.
    pub parts: u32,
    /// Updates of riders in a crash, of Echo riders and of flying ones, and
    /// riders gone.
    pub crashes: usize,
    pub echoes: usize,
    pub flying: usize,
    pub left: usize,
}

impl Sent {
    fn add(&mut self, conn: u64, bytes: &[u8]) {
        self.digest.update(conn.to_le_bytes());
        self.digest.update((bytes.len() as u64).to_le_bytes());
        self.digest.update(bytes);
        self.messages += 1;
        self.bytes += bytes.len();
        match decode_server(bytes) {
            Ok(S::Snapshot(s)) => {
                self.parts = self.parts.max(s.parts);
                self.crashes += s.riders.iter().filter(|u| u.crash.is_some()).count();
                self.echoes += s.riders.iter().filter(|u| u.echo).count();
                self.flying += s.riders.iter().filter(|u| u.god.is_some()).count();
            }
            Ok(S::RiderInfo(i)) => self.left += usize::from(i.left),
            _ => {}
        }
    }

    pub fn tick(&mut self, server: &mut GameServer) {
        for b in server.tick() {
            self.add(u64::MAX, &b);
        }
        for (c, b) in server.take_directed() {
            self.add(c.0, &b);
        }
    }

    pub fn hex(&self) -> String {
        self.digest
            .clone()
            .finalize()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }
}

fn config(bots: u32) -> ServerConfig {
    ServerConfig {
        bots,
        collisions: true,
        chaotic_bots: true,
        damage: true,
        allow_dev_commands: true,
        allow_echo_bot: true,
        clock_access: ClockAccess::Anyone,
        weather_access: ClockAccess::Anyone,
        god_access: ClockAccess::Anyone,
        real_epoch_ms: Some(1_750_000_000_000),
        weather_seed: Some(7),
        air_seed: Some(11),
        ..Default::default()
    }
}

/// One app: every fourth is an older one (full snapshots).
struct App {
    conn: ConnectionId,
    rider: RiderId,
    seq: u32,
}

fn join(server: &mut GameServer, i: u32, compact: bool) -> App {
    let conn = server.connect();
    let hello = encode(&client_message(C::Hello(v1::Hello {
        protocol_version: PROTOCOL_VERSION,
        display_name: format!("Ada Rider {}", i + 1),
        compact_snapshots: compact,
        weather_cells: i.is_multiple_of(3),
        route_tracks: true,
        rides_earth: true,
        ..Default::default()
    })));
    let replies = server.handle(conn, &hello);
    let rider = replies
        .iter()
        .find_map(|b| match decode_server(b) {
            Ok(S::Welcome(w)) => Some(RiderId(w.rider_id)),
            _ => None,
        })
        .expect("a welcome");
    App {
        conn,
        rider,
        seq: 0,
    }
}

/// The ride: `most` apps and `bots` bots for `seconds`.
pub(super) fn ride(most: usize, bots: u32, seconds: u64, sent: &mut Sent) -> GameServer {
    let net =
        Arc::new(RoadNetwork::new(ocw_world::bench_kit::grid(12, 200.0)).with_package_name("Grid"));
    let start = FreeRideStart {
        edge: net.graph().edges.len() / 2,
        offset_m: 10.0,
        forward: true,
    };
    let mut server = GameServer::new(Course::FreeRide { net, start }, config(bots));
    let mut apps: Vec<App> = Vec::new();
    let mut joined_so_far = 0;
    for tick in 0..seconds * u64::from(SIM_TICK_HZ) {
        // One more app every 0.2 s; every 3 s one leaves, its place is
        // taken by a new one.
        if tick.is_multiple_of(10) && apps.len() < most {
            apps.push(join(&mut server, joined_so_far, joined_so_far % 4 != 3));
            joined_so_far += 1;
        }
        if tick % 150 == 149 && apps.len() > 4 {
            let gone = apps.remove(tick as usize / 150 * 7 % apps.len());
            server.disconnect(gone.conn);
        }
        let n = apps.len();
        for (i, a) in apps.iter_mut().enumerate() {
            if i as u64 % 5 != tick % 5 {
                continue;
            }
            a.seq += 1;
            // Strong and weak riders: they pass each other. Every ninth
            // stands: riders of one start row are equally far from it.
            let power_w = if i % 9 == 8 {
                0.0
            } else {
                80.0 + (a.rider.0 * 37 % 330) as f32
            };
            let sample = encode(&client_message(C::Sample(v1::SensorSample {
                seq: a.seq,
                client_time_us: tick * 20_000,
                client_tick: if i % 5 == 4 { 0 } else { tick + 7 },
                power_w: Some(power_w),
                cadence_rpm: Some(85.0),
                ..Default::default()
            })));
            server.handle(a.conn, &sample);
        }
        let mut ask = |i: usize, m: v1::ClientMessage| {
            if let Some(a) = apps.get(i % n.max(1)) {
                server.handle(a.conn, &encode(&m));
            }
        };
        match tick {
            t if t % 200 == 120 => {
                ask(t as usize / 200, ocw_protocol::stage_contact(true));
            }
            t if t % 500 == 260 => {
                ask(
                    t as usize / 500 * 3 + 1,
                    ocw_protocol::echo_request(true, false),
                );
            }
            700 => ask(5, ocw_protocol::god_enter()),
            900 => ask(
                0,
                ocw_protocol::clock_request(ocw_sky::ClockChange::Speed(60.0)),
            ),
            1100 => ask(
                1,
                ocw_protocol::weather_request(&ocw_protocol::WeatherChange {
                    target: ocw_weather::presets::preset("thunderstorm"),
                    transition_s: 2.0,
                    ..Default::default()
                }),
            ),
            _ => {}
        }
        // Some ride far from the bunch, two of them on one spot.
        if tick % 400 == 390 {
            for (k, a) in apps.iter().enumerate().filter(|(k, _)| k % 6 == 1) {
                let spot = (k / 12) as f64;
                server.session_mut_for_tests().teleport_to(
                    a.rider,
                    300.0 + spot * 350.0,
                    1900.0 - spot * 280.0,
                );
            }
        }
        sent.tick(&mut server);
    }
    server
}

/// Whole rides with every broadcast compared byte for byte with the
/// reference ([`super::reference`]; `GameServer` does it in tests): a room
/// of many riders, split for everyone, and a small one that also fits one
/// piece. Prints the digest of everything sent: the same before and after
/// a change on one machine (`-- --nocapture`).
#[test]
fn a_ride_of_many_riders_sends_the_bytes_of_the_reference() {
    for (most, bots, seconds) in [(48, 40, 40), (6, 4, 40)] {
        let mut sent = Sent::default();
        let server = ride(most, bots, seconds, &mut sent);
        let c = server.fanout.checked;
        println!(
            "REPLAY {most} apps, {bots} bots, {seconds} s: {} messages, {} bytes, up to {} parts, {c:?}, {}",
            sent.messages,
            sent.bytes,
            sent.parts,
            sent.hex()
        );
        assert_eq!(c.broadcasts as u64, seconds * 10, "every broadcast");
        assert!(c.messages > most * 100, "{c:?}");
        assert!(
            sent.crashes > 0 && sent.echoes > 0 && sent.flying > 0 && sent.left > 0,
            "crashes {}, Echo riders {}, flying {}, riders gone {}",
            sent.crashes,
            sent.echoes,
            sent.flying,
            sent.left
        );
        assert_eq!(sent.parts > 1, most > 10, "split when large");
    }
}

/// Only new apps, no Echo rider: one message for everyone while it fits.
#[test]
fn a_small_room_of_new_apps_gets_one_message_for_everyone() {
    let mut server = GameServer::new(Route::test_loop(), config(3));
    for i in 0..3 {
        join(&mut server, i, true);
    }
    for _ in 0..500 {
        Sent::default().tick(&mut server);
    }
    let c = server.fanout.checked;
    assert_eq!((c.broadcasts, c.common), (100, 100), "{c:?}");
}
