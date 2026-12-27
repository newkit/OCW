//! Regression (user, 2026-12-21: riders and cars "bump out of nothing" on
//! a road that looks flat, one rider rides smoothly and another one jumps;
//! spec 4.8.8 *What rides stands on what is drawn*): two riders and the
//! road traffic on the hilly roads of a made-up town, each seen from both
//! clients the way the apps draw them (`ClientCore` → `view::fill` → the
//! renderer's transforms) and compared with the road surface the renderer
//! draws under them.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

use bevy::math::Vec2;
use ocw_client::client::ClientCore;
use ocw_core::traffic::{DriverManners, RoadTraffic};
use ocw_core::{ProfileId, RiderProfile};
use ocw_devices::DeviceEvent;
use ocw_render::junction_mesh::PackageJunctions;
use ocw_render::riders::avatar_transform_on;
use ocw_render::road_mesh::Kind;
use ocw_render::road_rules::{TileRoads, tile_roads};
use ocw_render::{Ground, ROAD_SURFACE_LIFT_M, RideView};
use ocw_server::{ConnectionId, GameServer, ServerConfig};
use ocw_world::graph::{Edge, EdgeId, Oneway, PROFILE_STEP_M, RoadClass, RoadGraph, VertexId};
use ocw_world::junction::JunctionSet;
use ocw_world::junction::place::{PLACE_SOLVED, PieceTag, PlaceMember, PlaceRing, StoredPlace};
use ocw_world::junction::section::{JunctionData, JunctionIndex};
use ocw_world::package::{RoadStrip, Tile, TileKey};
use ocw_world::{RoadCondition, RoadDress, RoadLit, RoadNetwork, RoadSurface, Route, WorldPackage};

/// Wednesday 10 June 2026, 17:30 in Vaduz (the evening peak).
const PEAK_MS: i64 = 1_781_105_400_000;
/// Streets each way and the length of a block (m; not a multiple of the
/// profile's 5 m).
const N: u32 = 13;
const BLOCK: f64 = 163.0;
/// How far a drawn thing may be off the drawn road (m), and in the corner
/// scene, whose paved surface has a crease between the wheels.
const NEAR_M: f64 = 0.03;
const NEAR_CREASE_M: f64 = 0.05;

/// The town's hills: grades up to about 9 %.
fn hill(p: [f64; 2]) -> f64 {
    3.0 * (p[0] / 47.0).sin() + 2.5 * (p[1] / 39.0).cos()
}

/// The terrain mesh below the roads: anywhere from 5 cm to 60 cm below
/// them, in facets of 5 m, as in the streamed worlds.
fn terrain(x: f64, z: f64) -> Option<f64> {
    let k = |v: f64| (v / 5.0).floor() as i64;
    let bump = ((k(x) * 7 + k(z) * 13).rem_euclid(5)) as f64 / 5.0;
    Some(hill([x, z]) - 0.05 - 0.55 * bump)
}

/// An edge along `points` with the profile `height(s)`.
fn edge(
    k: usize,
    ends: [u32; 2],
    points: Vec<[f64; 2]>,
    (class, width_m): (RoadClass, f64),
    height: impl Fn(f64) -> f64,
) -> Edge {
    let mut e = Edge {
        id: EdgeId(7000 + k as u64),
        from: VertexId(ends[0]),
        to: VertexId(ends[1]),
        points,
        class,
        name: Some(format!("Ada Street {k}")),
        width_m,
        bridge: false,
        tunnel: false,
        dead_end_m: None,
        boundary: false,
        oneway: Oneway::No,
        bike: Default::default(),
        osm_way: k as i64,
        profile: Vec::new(),
    };
    let len = e.length_m();
    let n = (len / PROFILE_STEP_M).ceil() as usize;
    e.profile = (0..=n)
        .map(|i| height((i as f64 * PROFILE_STEP_M).min(len)))
        .collect();
    e
}

/// The town: a grid of streets that bend a little within their blocks,
/// with their profiles.
fn town() -> WorldPackage {
    let at = |i: u32| [f64::from(i % N) * BLOCK, f64::from(i / N) * BLOCK];
    let mut edges: Vec<Edge> = Vec::new();
    let mut add = |a: u32, b: u32, major: bool| {
        let (p, q) = (at(a), at(b));
        // A bend 61 m along, 2 m to the side.
        let t = 61.0 / BLOCK;
        let d = [(q[0] - p[0]) / BLOCK, (q[1] - p[1]) / BLOCK];
        let bend = [
            p[0] + (q[0] - p[0]) * t - d[1] * 2.0,
            p[1] + (q[1] - p[1]) * t + d[0] * 2.0,
        ];
        let l0 = (bend[0] - p[0]).hypot(bend[1] - p[1]);
        let l1 = (q[0] - bend[0]).hypot(q[1] - bend[1]);
        let along = |s: f64| {
            let (a, b, t) = if s <= l0 {
                (p, bend, s / l0)
            } else {
                (bend, q, (s - l0) / l1)
            };
            [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
        };
        let kind = if major {
            (RoadClass::Secondary, 7.5)
        } else {
            (RoadClass::Tertiary, 6.0)
        };
        let k = edges.len();
        edges.push(edge(k, [a, b], vec![p, bend, q], kind, |s| hill(along(s))));
    };
    for row in 0..N {
        for col in 0..N {
            let i = row * N + col;
            if col + 1 < N {
                add(i, i + 1, row % 4 == 0);
            }
            if row + 1 < N {
                add(i, i + N, col % 4 == 0);
            }
        }
    }
    let graph = RoadGraph {
        vertices: (0..N * N).map(at).collect(),
        edges,
        boundary_vertices: Default::default(),
    };
    package(graph, vec![])
}

/// A street climbing 9.5 % along x and at (0, 0) a lane turning back to
/// the right (100°) and climbing 5 %, their junction a stored place – as
/// the corner in Liechtenstein (47.1194, 9.5441) where the rider turning
/// into the lane jumped by half a metre and the one riding on did not.
fn corner() -> WorldPackage {
    const STREET: f64 = 0.095;
    const LANE: f64 = 0.05;
    let (sin, cos) = 80f64.to_radians().sin_cos();
    let v = [
        [-120.0, 0.0],
        [0.0, 0.0],
        [120.0, 0.0],
        [-120.0 * cos, 120.0 * sin],
    ];
    let street = (RoadClass::Residential, 5.0);
    let lane = (RoadClass::Service, 3.5);
    let edges = vec![
        edge(0, [0, 1], vec![v[0], v[1]], street, |s| {
            STREET * (s - 120.0)
        }),
        edge(1, [1, 2], vec![v[1], v[2]], street, |s| STREET * s),
        edge(2, [1, 3], vec![v[1], v[3]], lane, |s| LANE * s),
    ];
    let graph = RoadGraph {
        vertices: v.to_vec(),
        edges,
        boundary_vertices: Default::default(),
    };
    let member = |edge: u32, s0: f32, s1: f32| PlaceMember {
        edge,
        s0,
        s1,
        inner: false,
        open: [false, false],
    };
    // The paved surface: the street from 5.5 m before the corner to 6 m
    // after it and the first 5.5 m of the lane.
    let ring = PlaceRing {
        pts: vec![
            [-5.5, -2.5],
            [6.0, -2.5],
            [6.0, 2.5],
            [1.3, 2.5],
            [0.77, 5.72],
            [-2.68, 5.11],
            [-3.1, 2.5],
            [-5.5, 2.5],
        ],
        tags: vec![PieceTag::Side(0); 8],
    };
    let mut place = StoredPlace {
        flags: PLACE_SOLVED,
        centre: [0.0, 0.0],
        arms: 3,
        members: vec![
            member(0, 114.5, 120.0),
            member(1, 0.0, 6.0),
            member(2, 0.0, 5.5),
        ],
        outer: vec![ring],
        ..Default::default()
    };
    // On the street its slope; the lane adds its climb.
    place.heights = place
        .points()
        .iter()
        .map(|q| (STREET * q[0] + LANE * (q[1] - 2.5).max(0.0) * 1.8) as f32)
        .collect();
    package(graph, vec![place])
}

/// A road climbing 4 % along x, and at (0, 0) a gravel track leaving it at
/// only 35°, 6 cm lower a little further on: for some 7 m the track runs on
/// the tarmac (the fields south of Karlsruhe, 2026-12-26: "the smaller
/// gravel paths, that are built on top of a tarmac road").
fn track_off_a_road() -> WorldPackage {
    const ROAD: f64 = 0.04;
    let (sin, cos) = 35f64.to_radians().sin_cos();
    let v = [
        [-120.0, 0.0],
        [0.0, 0.0],
        [150.0, 0.0],
        [150.0 * cos, 150.0 * sin],
    ];
    let road = (RoadClass::Residential, 5.5);
    let edges = vec![
        edge(0, [0, 1], vec![v[0], v[1]], road, |s| ROAD * (s - 120.0)),
        edge(1, [1, 2], vec![v[1], v[2]], road, |s| ROAD * s),
        edge(2, [1, 3], vec![v[1], v[3]], (RoadClass::Track, 3.0), |s| {
            ROAD * s - 0.06 * (s / 15.0).min(1.0)
        }),
    ];
    package(
        RoadGraph {
            vertices: v.to_vec(),
            edges,
            boundary_vertices: Default::default(),
        },
        vec![],
    )
}

/// A package of one tile with the roads of `graph` and its stored places.
fn package(graph: RoadGraph, places: Vec<StoredPlace>) -> WorldPackage {
    let junctions = (!places.is_empty()).then(|| {
        let mut index = JunctionIndex::of_set(&graph, &JunctionSet::new(&graph), 0);
        index.places = places.into();
        Arc::new(JunctionData {
            index: Some(Arc::new(index)),
            ..Default::default()
        })
    });
    // The strips as the world builder stores them: the way's points and
    // one every 5 m, at the profile's height.
    let net = RoadNetwork::new(graph.clone());
    let roads = graph
        .edges
        .iter()
        .enumerate()
        .map(|(i, e)| {
            let mut points: Vec<[f64; 2]> = Vec::new();
            let mut s = 0.0;
            for w in e.points.windows(2) {
                let l = (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1]);
                let mut d = (s / PROFILE_STEP_M).ceil() * PROFILE_STEP_M;
                points.push(w[0]);
                while d < s + l {
                    if d > s {
                        let t = (d - s) / l;
                        points.push([
                            w[0][0] + (w[1][0] - w[0][0]) * t,
                            w[0][1] + (w[1][1] - w[0][1]) * t,
                        ]);
                    }
                    d += PROFILE_STEP_M;
                }
                s += l;
            }
            points.push(*e.points.last().expect("points"));
            let mut s = 0.0;
            let points: Vec<[f32; 3]> = points
                .iter()
                .enumerate()
                .map(|(k, p)| {
                    if k > 0 {
                        let q = points[k - 1];
                        s += (p[0] - q[0]).hypot(p[1] - q[1]);
                    }
                    let y = e.height_at(s).expect("a profile");
                    [p[0] as f32, y as f32, p[1] as f32]
                })
                .collect();
            let mut dress = RoadDress::of_class(e.class, e.width_m as f32);
            dress.edge_m = net.geometry(i).length() as f32;
            RoadStrip {
                class: e.class,
                width_m: e.width_m as f32,
                points,
                surface: RoadSurface::of_class(e.class),
                dress,
                lit: RoadLit::Unknown,
                condition: RoadCondition::UNKNOWN,
            }
        })
        .collect();
    let key = TileKey { x: 0, z: 0 };
    let mut tiles = BTreeMap::new();
    tiles.insert(
        key,
        Tile {
            key,
            heights: vec![-20.0; 101 * 101],
            roads,
        },
    );
    WorldPackage {
        name: "Ada Hills".into(),
        origin: (47.14, 9.52),
        tile_size_m: 4000.0,
        samples: 101,
        tiles,
        graph: Some(Arc::new(graph)),
        landuse: None,
        buildings: None,
        bridges: None,
        routes: vec![],
        region: None,
        time_zone: None,
        look: Default::default(),
        obstacles: None,
        places: None,
        junctions,
        traffic: None,
        aero: None,
        projection: None,
    }
}

/// The highest drawn carriageway within 1.5 m of `y` at `p` (without the
/// road's lift), if one is drawn there.
fn drawn(roads: &TileRoads, p: [f64; 2], y: f64) -> Option<f64> {
    let mut best: Option<f64> = None;
    roads
        .index
        .each_at(Vec2::new(p[0] as f32, p[1] as f32), |t, h| {
            let h = f64::from(h - ROAD_SURFACE_LIFT_M);
            if t.kind == Kind::Surface as u8 && (h - y).abs() < 1.5 {
                best = Some(best.map_or(h, |b| b.max(h)));
            }
        });
    best
}

/// What one kind of drawn thing did over the ride.
#[derive(Default)]
struct Seen {
    samples: usize,
    covered: usize,
    /// The largest distance from the drawn road (m) and where.
    worst: f64,
    at: [f64; 2],
}

impl Seen {
    /// A thing at `p` with its axles `half` metres ahead and behind along
    /// `dir`, its middle drawn at height `y`.
    fn add(&mut self, roads: &TileRoads, p: [f64; 2], y: f64, dir: [f64; 2], half: f64) {
        self.samples += 1;
        let axle = |a: f64| drawn(roads, [p[0] + dir[0] * a, p[1] + dir[1] * a], y);
        let (Some(f), Some(r)) = (axle(half), axle(-half)) else {
            return;
        };
        let h = 0.5 * (f + r);
        self.covered += 1;
        if (y - h).abs() > self.worst.abs() {
            (self.worst, self.at) = (y - h, p);
        }
    }

    fn check(&self, what: &str, covered_pct: usize, near_m: f64) {
        println!(
            "{what}: {} samples, worst {:+.3} m",
            self.samples, self.worst
        );
        assert!(self.samples > 100, "{what}: {} samples", self.samples);
        assert!(
            self.covered * 100 >= self.samples * covered_pct,
            "{what}: on the drawn road {} of {}",
            self.covered,
            self.samples
        );
        assert!(
            self.worst.abs() < near_m,
            "{what}: {:+.3} m off the drawn road at {:?}",
            self.worst,
            self.at
        );
    }
}

struct Session {
    net: Arc<RoadNetwork>,
    server: GameServer,
    clients: Vec<(ConnectionId, ClientCore)>,
    t: f64,
    tick: u32,
}

impl Session {
    fn new(pkg: &WorldPackage, edge: usize, offset_m: f64) -> Self {
        let net = Arc::new(
            RoadNetwork::new(pkg.graph.clone().expect("a graph"))
                .with_package_junctions(pkg)
                .with_package_name("Ada Hills"),
        );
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
                road_traffic: RoadTraffic::Busy,
                driver_manners: DriverManners::Polite,
                real_epoch_ms: Some(PEAK_MS),
                air_seed: Some(77),
                ..Default::default()
            },
        );
        let mut s = Self {
            net,
            server,
            clients: Vec::new(),
            t: 0.0,
            tick: 0,
        };
        for name in ["Ada Rider", "Bea Climber"] {
            let c = ClientCore::free_ride(s.net.clone(), name, RiderProfile::default());
            let conn = s.server.connect();
            let hello = c.hello();
            s.clients.push((conn, c));
            s.send(s.clients.len() - 1, &hello);
        }
        s
    }

    fn send(&mut self, i: usize, bytes: &[u8]) {
        for reply in self.server.handle(self.clients[i].0, bytes) {
            self.clients[i].1.on_server_message(&reply, self.t);
        }
    }

    /// Bea takes the exit `dir` at every junction, Ada rides on.
    fn step(&mut self, dir: &str) {
        if self.tick.is_multiple_of(12) {
            for i in 0..self.clients.len() {
                let event = DeviceEvent::Power {
                    watts: [260.0, 230.0][i],
                    cadence_rpm: Some(90.0),
                    timestamp: Duration::from_secs_f64(self.t),
                };
                if let Some(m) = self.clients[i].1.on_device_event(event) {
                    self.send(i, &m);
                }
            }
        }
        if self.tick.is_multiple_of(100) {
            self.clients[1].1.choose_direction(dir);
            if let Some(m) = self.clients[1].1.turn_message() {
                self.send(1, &m);
            }
        }
        for m in self.server.tick() {
            for (_, c) in &mut self.clients {
                c.on_server_message(&m, self.t);
            }
        }
        for (conn, m) in self.server.take_directed() {
            for (to, c) in &mut self.clients {
                if *to == conn {
                    c.on_server_message(&m, self.t);
                }
            }
        }
        for (_, c) in &mut self.clients {
            c.predict_step();
        }
        self.tick += 1;
        self.t = f64::from(self.tick) * ocw_core::SIM_DT;
    }

    /// Client `i`'s frame.
    fn view(&self, i: usize) -> RideView {
        let mut view = RideView::new(Route::test_loop());
        let (now, c) = (self.t, &self.clients[i].1);
        ocw_client::view::fill(&mut view, c, now, now, 0.0, Default::default(), false);
        view
    }
}

/// What was seen on both screens over a ride.
#[derive(Default)]
struct Ridden {
    own: Seen,
    other: Seen,
    cars: Seen,
    /// The edges Bea rode.
    turned: BTreeSet<usize>,
    /// How far apart the same car stood on the two screens (m), and how
    /// often it was on both.
    apart: f64,
    both: usize,
}

/// Rides `seconds` in `pkg` from `offset_m` along edge `start`: Ada
/// straight on, Bea taking the exits `turn` says for each tick.
fn ride(
    pkg: &WorldPackage,
    ground: &Ground,
    (start, offset_m): (usize, f64),
    seconds: u32,
    turn: impl Fn(u32) -> &'static str,
) -> Ridden {
    let pj = PackageJunctions::new(pkg);
    let roads = tile_roads(pkg, pj.as_ref(), TileKey { x: 0, z: 0 });
    let mut s = Session::new(pkg, start, offset_m);
    let rig = ocw_assets::shipped::bike_rig(ProfileId::default());
    let mut out = Ridden::default();
    for n in 0..(seconds * 50) {
        s.step(turn(n));
        if n < 250 || n % 5 != 0 {
            continue;
        }
        let views = [s.view(0), s.view(1)];
        for v in &views {
            for r in &v.riders {
                let t = avatar_transform_on(v.track(r.id), &r.state, Some(ground), None, &rig);
                let y = f64::from(t.translation.y - ROAD_SURFACE_LIFT_M);
                let p = [f64::from(t.translation.x), f64::from(t.translation.z)];
                let f = t.forward();
                let dir = ocw_world::network::unit([f64::from(f.x), f64::from(f.z)]);
                let seen = if r.is_local {
                    &mut out.own
                } else {
                    &mut out.other
                };
                seen.add(&roads, p, y, dir, 0.5 * f64::from(rig.wheelbase));
            }
            for c in &v.vehicles {
                let on = c.road.expect("a driving vehicle knows its road");
                let half = on.reach_m;
                let y = f64::from(on.tilt(c.pos[1], half, -half).mid_y - ROAD_SURFACE_LIFT_M);
                out.cars
                    .add(&roads, [c.pos[0], c.pos[2]], y, c.heading, half.into());
            }
        }
        // The same car on both screens at the same moment.
        for a in &views[0].vehicles {
            if let Some(b) = views[1].vehicles.iter().find(|b| b.id == a.id)
                && (a.pos[0] - b.pos[0]).hypot(a.pos[2] - b.pos[2]) < 0.05
            {
                out.apart = out.apart.max((a.pos[1] - b.pos[1]).abs());
                out.both += 1;
            }
        }
        let b = views[1].local().expect("Bea");
        if let Some((e, ..)) = s.clients[1].1.paths()[&b.id].locate(b.state.distance) {
            out.turned.insert(e);
        }
    }
    out
}

#[test]
fn riders_and_cars_stand_on_the_drawn_road_for_both_clients() {
    let pkg = town();
    let start = pkg
        .graph
        .as_ref()
        .expect("a graph")
        .edges
        .iter()
        .position(|e| {
            e.class == RoadClass::Secondary
                && e.from == VertexId(4 * N + 4)
                && e.to == VertexId(4 * N + 5)
        })
        .expect("the start");
    let ground = Ground(Arc::new(terrain));
    let r = ride(&pkg, &ground, (start, 10.0), 150, |n| {
        if n % 4000 < 2000 { "right" } else { "left" }
    });
    assert!(r.turned.len() >= 5, "Bea rode {:?}", r.turned);
    r.own.check("the own rider", 95, NEAR_M);
    r.other.check("the other rider", 95, NEAR_M);
    r.cars.check("the cars", 95, NEAR_M);
    assert!(r.both > 100, "{}", r.both);
    assert!(
        r.apart < 0.02,
        "a car {:.3} m apart on the two screens",
        r.apart
    );
}

/// "For one rider it's fine, for the other one it jumps": one rides on,
/// the other one turns into a road that climbs away; both stand on the
/// drawn road, on their own screen and on the other's.
#[test]
fn a_rider_turning_into_a_climbing_road_does_not_jump() {
    let pkg = corner();
    let ground = Ground(Arc::new(|_, _| Some(-30.0)));
    let r = ride(&pkg, &ground, (0, 60.0), 30, |_| "right");
    assert!(r.turned.contains(&2), "Bea rode {:?}", r.turned);
    // (Bea's line cuts the corner between the roads for a moment.)
    r.own.check("the own rider", 90, NEAR_CREASE_M);
    r.other.check("the other rider", 90, NEAR_CREASE_M);
}

/// One road surface (spec 4.8.10 R3, v-next) under the riders' wheels: Ada
/// rides on along the road, Bea takes the track that leaves it at a slant.
/// Where the track runs on the road there is only the road, and Bea stands
/// on it – and on the track after it –, on her own screen and on Ada's.
#[test]
fn a_rider_leaving_a_road_on_a_track_rides_the_road_as_long_as_it_is_there() {
    let pkg = track_off_a_road();
    let r = ocw_render::road_rules::measure_package(&pkg, None, &[]);
    let twice: Vec<_> = (r.findings.iter())
        .filter(|f| f.key == "road.overlap")
        .collect();
    assert!(twice.is_empty(), "{twice:?}");
    let ground = Ground(Arc::new(|_, _| Some(-30.0)));
    let r = ride(&pkg, &ground, (0, 60.0), 30, |_| "right");
    assert!(r.turned.contains(&2), "Bea rode {:?}", r.turned);
    r.own.check("the own rider", 95, NEAR_M);
    r.other.check("the other rider", 95, NEAR_M);
}
