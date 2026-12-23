//! The bit-exact replay (realism plan O11): 60 s of a ride with 50 bots
//! – and with client riders who lean, brake, turn round and choose exits
//! – hashed bit by bit, every rider's state on every tick. An optimisation
//! of the simulation tick must not change one bit: print the digests
//! before and after it on the same machine and compare them
//! (`cargo test --release -p ocw-sim --test replay_digest -- --ignored
//! --nocapture`). They are not kept in the repository: `sin`, `exp` and
//! `atan2` differ in the last bit between C libraries.

use std::sync::Arc;

use ocw_core::{RiderId, RiderProfile};
use ocw_sim::freeride::TurnChoice;
use ocw_sim::weather::WeatherPhysics;
use ocw_sim::{FreeRideStart, RiderInput, Session};
use ocw_weather::Ground;
use ocw_world::graph::{Oneway, RoadClass};
use ocw_world::road_condition::Smoothness;
use ocw_world::road_feel::fixture;
use ocw_world::{RoadNetwork, Route, RoutePlan, Segment, Track};

const TICKS_PER_S: u64 = 50;

/// FNV-1a over 64-bit words.
struct Digest(u64);

impl Digest {
    fn add(&mut self, x: u64) {
        for b in x.to_le_bytes() {
            self.0 = (self.0 ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
        }
    }
}

fn splitmix(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9e37_79b9_7f4a_7c15);
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^ (x >> 31)
}

/// A varied road grid: 11 × 11 junctions 100 m apart with narrow and wide
/// roads, cycle paths, tunnels, one-way roads and hills; the straight road
/// at z = 500 is badly damaged.
fn network() -> Arc<RoadNetwork> {
    let mut g = ocw_world::bench_kit::grid(11, 100.0);
    for (k, e) in g.edges.iter_mut().enumerate() {
        e.width_m = 3.0 + (k % 6) as f64;
        e.tunnel = k % 11 == 3;
        if k % 13 == 5 {
            e.oneway = Oneway::Forward;
        }
        if k % 7 == 2 {
            e.class = RoadClass::Cycleway;
        }
        let (a, b) = (e.points[0], e.points[e.points.len() - 1]);
        let hill = |p: [f64; 2]| 300.0 + 6.0 * (p[0] / 70.0).sin() + 4.0 * (p[1] / 55.0).cos();
        e.profile = (0..=20)
            .map(|i| {
                let t = f64::from(i) / 20.0;
                hill([a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t])
            })
            .collect();
        if a[1] == 500.0 && b[1] == 500.0 {
            e.points = vec![a, b];
            e.class = RoadClass::Tertiary;
        }
    }
    let bad = fixture::map_of(vec![fixture::strip(
        RoadClass::Tertiary,
        Smoothness::Horrible,
        6.0,
        980.0,
    )]);
    Arc::new(RoadNetwork::new(g).with_road_feel(Some(Arc::new(bad))))
}

/// The edge from grid junction `a` to `b`, ridden that way.
fn seg(net: &RoadNetwork, a: u32, b: u32) -> Segment {
    (0..net.graph().edges.len())
        .find_map(|i| {
            let e = net.edge(i);
            match (e.from.0, e.to.0) {
                x if x == (a, b) => Some(Segment::whole(net, i, true)),
                x if x == (b, a) => Some(Segment::whole(net, i, false)),
                _ => None,
            }
        })
        .expect("neighbours")
}

/// Weather that changes every tick: a gusty storm on a wet road.
fn weather(t: f64) -> WeatherPhysics {
    let mut w = ocw_weather::presets::preset("storm").expect("a preset");
    w.temperature_c += (t * 0.1).sin() as f32;
    let ground = Ground::with_factors((0.5 + 0.5 * (t * 0.07).sin()) as f32, 0.3, 0.0);
    WeatherPhysics::at(&w, 7, t, &ground, 250.0)
}

struct Ride {
    s: Session,
    me: Vec<RiderId>,
    weather: bool,
    digest: Digest,
    /// Ticks of the client riders in a U-turn loop, down or off the
    /// centre line's band: the ride covers them.
    turning: u64,
    drafting: u64,
}

impl Ride {
    fn new(mut s: Session, bots: u32, clients: u32, weather: bool) -> Self {
        for i in 0..bots {
            s.add_bot(format!("Bot {i}"), 120.0 + f64::from(i % 12) * 20.0);
        }
        let me = (0..clients)
            .map(|i| {
                let profile = RiderProfile {
                    rider_mass_kg: 52.0 + f64::from(i) * 3.0,
                    ..Default::default()
                };
                s.add_rider(format!("Ada Rider {i}"), profile)
            })
            .collect();
        s.set_collisions(true);
        s.set_chaotic_bots(true);
        s.set_weather_physics(weather);
        Self {
            s,
            me,
            weather,
            digest: Digest(0xcbf2_9ce4_8422_2325),
            turning: 0,
            drafting: 0,
        }
    }

    /// The client riders' inputs: powers, leans, wild mode, the brake,
    /// exits and U-turns from fixed seeds.
    fn inputs(&mut self) {
        let tick = self.s.tick();
        if !tick.is_multiple_of(10) {
            return;
        }
        let seq = (tick / 10 + 1) as u32;
        for id in self.me.clone() {
            let r = splitmix((u64::from(id.0) << 32) ^ (tick / 100));
            let pick = |shift: u32, n: u64| (r >> shift) % n;
            self.s.apply_input(
                id,
                seq,
                RiderInput {
                    power_w: 80.0 + pick(0, 400) as f64,
                    brake: pick(9, 11) == 0,
                    ..Default::default()
                },
            );
            match pick(13, 4) {
                0 => {
                    self.s
                        .set_lean(id, seq, (pick(17, 61) as f64 - 30.0) / 100.0);
                }
                _ => {
                    self.s
                        .set_lateral_target(id, seq, pick(17, 5) as f64 * 0.4 - 0.8);
                }
            }
            self.s.set_wild(id, pick(23, 9) == 0);
            if tick.is_multiple_of(100) && pick(29, 6) == 0 {
                self.s.u_turn(id, None);
            }
            let choice = self.s.path(id).and_then(|p| {
                let (j, _) = p.next_junction()?;
                let e = &j.exits[pick(33, j.exits.len() as u64) as usize];
                Some(TurnChoice {
                    junction: j.vertex,
                    edge: e.edge,
                    forward: e.forward,
                })
            });
            if let Some(c) = choice {
                self.s.set_turn(id, seq, c.junction, Some(c));
            }
        }
    }

    fn tick(&mut self) {
        self.inputs();
        let t = self.s.time_s();
        self.s.set_weather(self.weather.then(|| weather(t)));
        self.s.step();
        for r in self.s.snapshot() {
            let st = r.state;
            for x in [
                st.distance,
                st.speed,
                st.lateral_offset,
                st.heading,
                st.turn_curvature,
                r.power_w,
            ] {
                self.digest.add(x.to_bits());
            }
            self.digest.add(u64::from(r.id.0));
            self.digest.add(u64::from(r.crash.is_some()));
            self.digest.add(self.s.hearts(r.id).into());
            if let Some(p) = self.s.path(r.id) {
                self.digest.add(p.first_index());
                self.digest.add(p.next_index());
                self.digest.add(p.end_m().to_bits());
                self.turning += u64::from(p.assisted(st.distance));
            }
        }
        let snap = self.s.snapshot();
        self.drafting += snap
            .windows(2)
            .filter(|w| (w[0].state.distance - w[1].state.distance).abs() < 15.0)
            .count() as u64;
    }

    fn run(&mut self, name: &str, seconds: u64) {
        for k in 1..=seconds * TICKS_PER_S {
            self.tick();
            if k.is_multiple_of(10 * TICKS_PER_S) {
                println!(
                    "DIGEST {name} {:>3} s {:016x}",
                    k / TICKS_PER_S,
                    self.digest.0
                );
            }
        }
    }
}

/// The rides: name, session, bots, clients, weather.
fn rides() -> Vec<(&'static str, Ride)> {
    let net = network();
    let start = |edge| FreeRideStart {
        edge,
        offset_m: 10.0,
        forward: true,
    };
    let row = 5 * 11;
    let loop_plan = RoutePlan::new(
        &net,
        "Round the block",
        [
            (row, row + 1),
            (row + 1, row + 2),
            (row + 2, row + 13),
            (row + 13, row + 12),
            (row + 12, row + 11),
            (row + 11, row),
        ]
        .map(|(a, b)| seg(&net, a, b))
        .to_vec(),
        true,
    )
    .expect("a loop");
    let free = |edge| Session::free_ride(net.clone(), start(edge));
    vec![
        ("free-50-bots", Ride::new(free(100), 50, 0, false)),
        ("free-50-bots-storm", Ride::new(free(100), 50, 0, true)),
        (
            "free-bots-and-riders-storm",
            Ride::new(free(110), 30, 20, true),
        ),
        (
            "route-loop",
            Ride::new(
                Session::route_ride(net.clone(), Arc::new(loop_plan)),
                40,
                10,
                true,
            ),
        ),
        (
            "test-hills",
            Ride::new(Session::new(Route::test_hills()), 50, 5, true),
        ),
    ]
}

/// The rides reach what the tick's fast paths touch: U-turn loops and
/// riders close behind each other; and the same ride twice is the same.
#[test]
fn the_replay_covers_turns_and_repeats_bit_for_bit() {
    let run = || {
        let (_, mut r) = rides().swap_remove(2);
        for _ in 0..12 * TICKS_PER_S {
            r.tick();
        }
        (r.digest.0, r.turning, r.drafting)
    };
    let (digest, turning, drafting) = run();
    assert!(turning > 50, "ticks in U-turns: {turning}");
    assert!(drafting > 500, "close pairs: {drafting}");
    assert_eq!(run().0, digest);
}

#[test]
#[ignore = "prints the digests to compare before and after a change"]
fn digests() {
    for (name, mut r) in rides() {
        r.run(name, 60);
        println!(
            "COVER {name}: {} rider ticks in turns, {} close pairs",
            r.turning, r.drafting
        );
    }
}
