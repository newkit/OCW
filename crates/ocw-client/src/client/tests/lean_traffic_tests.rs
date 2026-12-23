//! Spec 4.7.5 *Road traffic on a lean network*, where the rider sees it:
//! a game server that holds only the road blocks around its riders, and
//! apps that hold others, in another order, and change them during the
//! ride. Cars are there all the way, none comes or goes in sight, none
//! leaves the road, and everybody sees the same ones.

use std::collections::BTreeMap;

use super::room_bound_tests::tempfile_dir;
use super::*;
use ocw_core::traffic::RoadTraffic;
use ocw_render::traffic::VehicleView;
use ocw_world::WorldPackage;
use ocw_world::graph::{Edge, EdgeId, Oneway, RoadClass, RoadGraph, VertexId};
use ocw_world::package::{RoadStrip, StreamedPackage, Tile, TileKey};
use ocw_worldstore::stream::file::{OpenParams, grid_spec, open_grid_lean_at};
use ocw_worldstore::stream::grid::LeanAt;
use ocw_worldstore::stream::lean_ride::{LeanRide, source_of};

/// Wednesday 10 June 2026, 17:30 (the evening peak).
const PEAK_MS: i64 = 1_781_105_400_000;
/// 40 km east – west: five 8 km blocks.
const KM: i32 = 40;
/// The main road (z) and the village street beside it.
const MAIN_Z: f64 = 500.0;
const SIDE_Z: f64 = 750.0;
/// Nothing may come or go nearer than this to a rider (m; the sim keeps
/// 600 m, the riders move between two pictures).
const SIGHT_M: f64 = 550.0;

/// A made-up valley: a secondary road along it, a tertiary street with
/// parked cars beside it, a link between them every kilometre. Roads cross
/// every block line.
fn valley() -> WorldPackage {
    use ocw_world::geo::{Projection, UtmFrame, UtmZone};
    use ocw_world::traffic::{
        Country, EdgeRules, Parking, ParkingOrientation, ParkingPlace, TrafficData,
    };
    let mut tiles = BTreeMap::new();
    for x in 0..KM {
        let key = TileKey { x, z: 0 };
        let x0 = f64::from(x) * 1000.0;
        let class = RoadClass::Secondary;
        tiles.insert(
            key,
            Tile {
                key,
                heights: vec![400.0; 25],
                roads: vec![RoadStrip {
                    class,
                    width_m: 6.5,
                    points: (0..=10)
                        .map(|i| [(x0 + f64::from(i) * 100.0) as f32, 400.0, MAIN_Z as f32])
                        .collect(),
                    surface: ocw_world::RoadSurface::of_class(class),
                    dress: ocw_world::RoadDress::of_class(class, 6.5),
                    lit: ocw_world::RoadLit::Unknown,
                    condition: Default::default(),
                }],
            },
        );
    }
    let xs: Vec<f64> = (0..KM).map(|i| 500.0 + f64::from(i) * 1000.0).collect();
    let vertices: Vec<[f64; 2]> = [MAIN_Z, SIDE_Z]
        .iter()
        .flat_map(|&z| xs.iter().map(move |&x| [x, z]))
        .collect();
    let n = xs.len() as u32;
    let mut ends: Vec<(u32, u32, RoadClass)> = Vec::new();
    for i in 0..n {
        if i + 1 < n {
            ends.push((i, i + 1, RoadClass::Secondary));
            ends.push((n + i, n + i + 1, RoadClass::Tertiary));
        }
        ends.push((i, n + i, RoadClass::Tertiary));
    }
    let edges: Vec<Edge> = ends
        .iter()
        .enumerate()
        .map(|(i, &(a, b, class))| {
            let (p, q) = (vertices[a as usize], vertices[b as usize]);
            let len = (q[0] - p[0]).hypot(q[1] - p[1]);
            Edge {
                id: EdgeId(3000 + i as u64),
                from: VertexId(a),
                to: VertexId(b),
                points: vec![p, q],
                class,
                name: Some("Dee-Rouleur-Strasse".into()),
                width_m: 6.5,
                bridge: false,
                tunnel: false,
                dead_end_m: None,
                boundary: false,
                oneway: Oneway::No,
                bike: Default::default(),
                osm_way: 100 + i as i64,
                profile: vec![400.0; (len / 5.0).ceil() as usize + 1],
            }
        })
        .collect();
    let mut traffic = TrafficData {
        country: Country::De,
        ..Default::default()
    };
    for e in &edges {
        let mut r = EdgeRules::implied(e.class, Country::De, e.class == RoadClass::Tertiary);
        if e.class == RoadClass::Tertiary {
            r.parking = [Parking {
                place: ParkingPlace::Lane,
                orientation: ParkingOrientation::Parallel,
            }; 2];
        }
        traffic.edges.insert(e.id, r);
    }
    traffic.sort();
    let mut pkg = WorldPackage {
        name: "Lean traffic valley".into(),
        origin: (47.2, 9.5),
        tile_size_m: 1000.0,
        samples: 5,
        tiles,
        graph: Some(Arc::new(RoadGraph {
            vertices,
            edges,
            boundary_vertices: Default::default(),
        })),
        landuse: None,
        buildings: None,
        bridges: None,
        routes: Vec::new(),
        region: None,
        time_zone: Some("Europe/Berlin".into()),
        look: Default::default(),
        obstacles: None,
        places: None,
        junctions: None,
        traffic: Some(Arc::new(traffic)),
        aero: None,
        projection: None,
    };
    pkg.set_projection(Projection::Utm(UtmFrame {
        zone: UtmZone::new(32, false).unwrap(),
        easting0: 768_000.0,
        northing0: 5_232_000.0,
    }));
    WorldPackage::from_bytes(&pkg.to_bytes()).unwrap()
}

/// The valley's grid in `dir`; its `--world` spec.
fn write_grid(dir: &std::path::Path) -> String {
    use ocw_world::grid::files::{GridIndex, INDEX_FILE, INDEX_FORMAT, grid_files};
    let pkg = valley();
    let (zone, files) = grid_files(&pkg).unwrap();
    let root = dir.join("grid");
    for (path, bytes) in &files {
        let p = root.join(path);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, bytes).unwrap();
    }
    let index = GridIndex {
        format: INDEX_FORMAT,
        version: "test".into(),
        source: pkg.name.clone(),
        zones: vec![zone],
    };
    std::fs::write(root.join(INDEX_FILE), index.to_json()).unwrap();
    format!("{}#32N", root.join(INDEX_FILE).display())
}

fn opts(dir: &std::path::Path) -> ocw_worldstore::LoadOptions {
    ocw_worldstore::LoadOptions {
        allow_unsigned: true,
        ..ocw_worldstore::LoadOptions::new(
            Default::default(),
            ocw_worldstore::WorldCache::new(dir.join("cache")),
        )
    }
}

/// An app on the valley: its own blocks, opened around its start, read and
/// dropped by its own lean ride.
struct App {
    conn: ocw_server::ConnectionId,
    core: ClientCore,
    base: StreamedPackage,
    ride: LeanRide,
    /// The place its rider is taken to every tick.
    x: f64,
    /// Networks it took.
    changes: u32,
    /// What it drew last, for the sight checks.
    drawn: Option<BTreeMap<u32, VehicleView>>,
    fewest: usize,
}

impl App {
    fn open(
        conn: ocw_server::ConnectionId,
        spec: &str,
        dir: &std::path::Path,
        name: &str,
        x: f64,
    ) -> Self {
        let lean = open_grid_lean_at(
            &grid_spec(spec).unwrap(),
            &opts(dir),
            OpenParams::default(),
            LeanAt::Local([x, MAIN_Z]),
            ocw_world::grid::feed::KEEP_REACH_M,
            &mut |_| {},
        )
        .unwrap();
        let base = lean.opened.base.package;
        let graph = base.base().graph.clone().unwrap();
        let numbering = Arc::new(lean.part.numbering().clone());
        let mut ride = LeanRide::new(
            &lean.blocks.zone.clone(),
            lean.part,
            source_of(lean.blocks),
            4,
        )
        .unwrap();
        ride.check_s = 0.0;
        ride.set_rules(0.0, 4);
        let feed: Arc<dyn ocw_world::network::TileFeed> = ride.feed();
        let net = Arc::new(
            RoadNetwork::new(graph)
                .with_package_junctions(base.base())
                .with_traffic_of(base.base())
                .with_wire_numbering(Some(numbering))
                .with_tile_feed(Some(feed)),
        );
        let core = ClientCore::free_ride(net, name, RiderProfile::default());
        Self {
            conn,
            core,
            base,
            ride,
            x,
            changes: 0,
            drawn: None,
            fewest: usize::MAX,
        }
    }

    /// The app's own look at the blocks, its answer waited for (a real
    /// frame never waits).
    fn blocks(&mut self, now_s: f64) {
        let net = self.core.free_network().unwrap().clone();
        let mut used = self.core.edges_in_use();
        used.extend(net.nearest_open([self.x, MAIN_Z]).map(|n| n.0));
        self.ride.step(now_s, &[[self.x, MAIN_Z]], &used);
        while self.ride.busy() {
            if let Some(n) = self.ride.apply(&mut self.base, &net) {
                assert!(self.core.grow_network(n), "the client takes the network");
                self.changes += 1;
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }

    /// Nothing appeared, vanished or jumped in sight since the last
    /// picture, and every vehicle is on a road.
    fn check(&mut self, t: f64) {
        let me = [self.x, MAIN_Z];
        let view: BTreeMap<u32, VehicleView> = self
            .core
            .vehicles_view(t)
            .into_iter()
            .map(|v| (v.id, v))
            .collect();
        let far = |v: &VehicleView| (v.pos[0] - me[0]).hypot(v.pos[2] - me[1]);
        for v in view.values() {
            let on_road = [MAIN_Z, SIDE_Z].iter().any(|z| (v.pos[2] - z).abs() < 4.0)
                || ((v.pos[0] - 500.0).rem_euclid(1000.0) - 500.0).abs() > 496.0;
            assert!(on_road, "{t:.2} s: off the road: {v:?}");
        }
        if let Some(old) = &self.drawn {
            for v in view.values() {
                match old.get(&v.id) {
                    None => assert!(
                        far(v) > SIGHT_M,
                        "{t:.2} s: appeared {:.0} m away: {v:?}",
                        far(v)
                    ),
                    Some(o) => {
                        let moved = (v.pos[0] - o.pos[0]).hypot(v.pos[2] - o.pos[2]);
                        assert!(
                            far(v) > SIGHT_M || moved < 0.1 * 45.0 + 1.0,
                            "{t:.2} s: jumped {moved:.1} m, {:.0} m away",
                            far(v)
                        );
                    }
                }
            }
            for o in old.values().filter(|o| !view.contains_key(&o.id)) {
                assert!(
                    far(o) > SIGHT_M,
                    "{t:.2} s: vanished {:.0} m away: {o:?}",
                    far(o)
                );
            }
            self.fewest = self.fewest.min(view.len());
        }
        self.drawn = Some(view);
    }

    /// The vehicles it draws within `r` of its rider, by id.
    fn near(&self, r: f64) -> BTreeMap<u32, [f64; 2]> {
        self.drawn
            .iter()
            .flatten()
            .map(|(id, v)| (*id, [v.pos[0], v.pos[2]]))
            .filter(|(_, p)| (p[0] - self.x).hypot(p[1] - MAIN_Z) < r)
            .collect()
    }
}

/// A room on the valley: the server opened around `start` (or whole) and
/// its apps.
struct Room {
    server: GameServer,
    apps: Vec<App>,
    t: f64,
    spec: String,
    dir: std::path::PathBuf,
}

impl Room {
    fn new(name: &str, start: Option<f64>) -> Self {
        let dir = tempfile_dir(name);
        let spec = write_grid(&dir);
        let (course, _, _) = ocw_server::worlds::load_course_from(
            &spec,
            ocw_server::worlds::CourseRoute::Free,
            &opts(&dir),
            false,
            1,
            true,
            start.map(|x| ocw_server::worlds::StartPlace::Local(x, MAIN_Z)),
        )
        .unwrap();
        let server = GameServer::new(
            course,
            ServerConfig {
                road_traffic: RoadTraffic::Busy,
                real_epoch_ms: Some(PEAK_MS),
                bots: 0,
                voice: None,
                ..Default::default()
            },
        );
        Self {
            server,
            apps: Vec::new(),
            t: 0.0,
            spec,
            dir,
        }
    }

    /// `name` joins with an app opened around `x`; `newer`: it finds the
    /// roads by their ids.
    fn join(&mut self, name: &str, x: f64, newer: bool) -> usize {
        let conn = self.server.connect();
        let mut app = App::open(conn, &self.spec, &self.dir, name, x);
        let mut hello = ocw_protocol::decode_client(&app.core.hello()).unwrap();
        if let C::Hello(h) = &mut hello {
            assert!(h.traffic_edge_ids, "this app says so");
            h.traffic_edge_ids = newer;
        }
        let hello = ocw_protocol::encode(&ocw_protocol::client_message(hello));
        for r in self.server.handle(app.conn, &hello) {
            app.core.on_server_message(&r, self.t);
        }
        assert!(app.core.rider_id().is_some(), "{name} joined");
        self.apps.push(app);
        self.apps.len() - 1
    }

    /// Whether the server has the road at every rider and 3 km around. Its
    /// reader works in real time, these rides run far faster.
    fn has_land(&self) -> bool {
        let net = self.server.session().network().unwrap();
        self.apps.iter().all(|a| {
            [-3000.0, 0.0, 3000.0].iter().all(|d| {
                let p = [(a.x + d).clamp(600.0, 39_400.0), MAIN_Z];
                net.nearest_open(p).is_some_and(|(e, s)| {
                    let q = net.geometry(e).point_at(s);
                    (q[0] - p[0]).hypot(q[2] - p[1]) < 5.0
                })
            })
        })
    }

    /// One tick, every rider `v` m/s further east.
    fn tick(&mut self, v: f64) {
        for a in &mut self.apps {
            a.x += v * ocw_core::SIM_DT;
            let id = a.core.rider_id().unwrap();
            assert!(
                self.server
                    .session_mut_for_tests()
                    .teleport_to(id, a.x, MAIN_Z)
            );
        }
        let out = self.server.tick();
        let directed = self.server.take_directed();
        for a in &mut self.apps {
            for b in &out {
                a.core.on_server_message(b, self.t);
            }
            for (_, b) in directed.iter().filter(|(to, _)| *to == a.conn) {
                a.core.on_server_message(b, self.t);
            }
        }
        self.t += ocw_core::SIM_DT;
    }

    /// Rides `seconds` on, looking at the blocks and the cars ten times a
    /// second.
    fn ride(&mut self, seconds: f64, v: f64) {
        for k in 0..(seconds * 50.0) as u32 {
            if !self.has_land() {
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            self.tick(v);
            if k % 5 == 4 {
                for a in &mut self.apps {
                    a.blocks(self.t);
                    a.check(self.t);
                }
            }
        }
    }

    /// Three seconds for the land around a rider who just came: the
    /// server reads its blocks, the cars are there; the checks start new.
    fn settle(&mut self) {
        let mut left = 150;
        for k in 0..20_000 {
            self.tick(0.0);
            if k % 5 == 4 {
                for a in &mut self.apps {
                    a.blocks(self.t);
                }
            }
            if self.has_land() {
                left -= 1;
            } else {
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            if left == 0 {
                break;
            }
        }
        assert_eq!(left, 0, "the land around the riders came");
        for a in &mut self.apps {
            a.drawn = None;
        }
    }

    /// The server's vehicles now.
    fn positions(&self) -> BTreeMap<u32, [f64; 2]> {
        let net = self.server.session().network().unwrap();
        let sim = self.server.traffic_sim().expect("road traffic");
        sim.views(net).iter().map(|v| (v.id, v.xz)).collect()
    }

    /// App `i` draws every vehicle the server has near its rider, where
    /// the server has it.
    fn agrees(&self, i: usize) {
        let a = &self.apps[i];
        let mine = a.near(1000.0);
        assert!(mine.len() >= 3, "only {} cars near rider {i}", mine.len());
        let server = self.positions();
        for (id, p) in &mine {
            let s = server.get(id).expect("a vehicle of the server");
            let d = (p[0] - s[0]).hypot(p[1] - s[1]);
            // One broadcast's age and the lane's offset.
            assert!(d < 8.0, "vehicle {id}: {p:?} here, {s:?} on the server");
        }
        for (id, s) in &server {
            let near = (s[0] - a.x).hypot(s[1] - MAIN_Z) < 900.0;
            assert!(
                !near || mine.contains_key(id),
                "vehicle {id} at {s:?} not drawn"
            );
        }
    }
}

/// 17 km across two block lines, both sides reading blocks ahead and the
/// far one behind going: cars all the way, none comes or goes in sight.
#[test]
fn a_long_lean_ride_has_cars_all_the_way() {
    let mut r = Room::new("lean-traffic-long", Some(5000.0));
    let ada = r.join("Ada Rider", 5000.0, true);
    let feed = r
        .server
        .session()
        .network()
        .unwrap()
        .tile_feed()
        .unwrap()
        .clone();
    let first = feed.resident_blocks();
    r.settle();
    for _ in 0..19 {
        r.ride(30.0, 30.0);
        r.agrees(ada);
    }
    let a = &r.apps[ada];
    assert!(a.changes >= 2, "the app's blocks changed: {}", a.changes);
    assert!(a.fewest >= 5, "at one time only {} cars", a.fewest);
    assert_ne!(first, feed.resident_blocks(), "the server's blocks changed");
    let (grown, ms) = r.server.traffic_grown();
    assert!(
        grown >= 1,
        "the server's traffic went on on a grown network"
    );
    eprintln!("grown {grown} times, the longest took {ms:.2} ms");
    let _ = std::fs::remove_dir_all(&r.dir);
}

/// Two riders 30 km apart in one room, each app with its own blocks in its
/// own order: both have cars; then one comes to the other, and both see
/// the same cars.
#[test]
fn riders_far_apart_and_together_see_the_servers_cars() {
    let mut r = Room::new("lean-traffic-two", Some(4000.0));
    let ada = r.join("Ada Rider", 4000.0, true);
    let bea = r.join("Bea Climber", 34_000.0, true);
    r.settle();
    r.ride(40.0, 10.0);
    r.agrees(ada);
    r.agrees(bea);
    let slots = |r: &Room, i: usize| {
        let net = r.apps[i].core.free_network().unwrap().clone();
        net.graph().edges.iter().map(|e| e.id).collect::<Vec<_>>()
    };
    assert_ne!(slots(&r, ada), slots(&r, bea), "other roads, another order");
    // Bea jumps to Ada (the app loads the land there).
    r.apps[bea].x = r.apps[ada].x + 60.0;
    r.settle();
    r.ride(20.0, 10.0);
    r.agrees(ada);
    r.agrees(bea);
    let (a, b) = (r.apps[ada].near(800.0), r.apps[bea].near(1000.0));
    for (id, p) in &a {
        let q = b.get(id).expect("both see it");
        assert!((p[0] - q[0]).hypot(p[1] - q[1]) < 0.5, "{id}: {p:?} {q:?}");
    }
    let _ = std::fs::remove_dir_all(&r.dir);
}

/// An older app does not find roads by their ids: from a server that holds
/// only the blocks around its start it gets no cars – never cars on wrong
/// roads –, from one that opened the whole zone by index.
#[test]
fn an_older_app_gets_no_cars_on_wrong_roads() {
    let mut r = Room::new("lean-traffic-old", Some(4000.0));
    let old = r.join("Cy Older", 4000.0, false);
    let new = r.join("Ada Rider", 4000.0, true);
    r.settle();
    r.ride(5.0, 5.0);
    assert!(r.apps[old].near(1500.0).is_empty());
    assert!(!r.apps[new].near(1500.0).is_empty());
    let _ = std::fs::remove_dir_all(&r.dir);
    // The whole zone on the server: the indices are the zone's, but this
    // app holds a part of it in its own order, and says so to itself.
    let mut r = Room::new("lean-traffic-old-whole", None);
    let old = r.join("Cy Older", 20_000.0, false);
    r.ride(5.0, 5.0);
    assert!(r.apps[old].near(1500.0).is_empty());
    assert!(r.apps[old].core.vehicles().stats().foreign > 0);
    let _ = std::fs::remove_dir_all(&r.dir);
}

/// The parked cars stand where they stood when blocks come and go, and are
/// the same whichever blocks are held: a server opened at its start
/// against one that opened the whole zone.
#[test]
fn parked_cars_stay_and_do_not_depend_on_the_blocks() {
    use ocw_sim::traffic::parked::ParkedCars;
    let mut lean = Room::new("lean-parked", Some(3000.0));
    let whole = Room::new("lean-parked-whole", None);
    lean.join("Ada Rider", 3000.0, true);
    lean.tick(0.0);
    let place = [3000.0, SIDE_Z];
    let net = lean.server.session().network().unwrap().clone();
    let before = ParkedCars::new(net.clone())
        .expect("traffic data")
        .near(place, 400.0);
    assert!(before.len() > 10, "{} parked cars", before.len());
    let held = ParkedCars::new(net.clone()).unwrap();
    let _ = held.near(place, 400.0);
    for _ in 0..11 {
        lean.ride(20.0, 30.0);
    }
    let grown = lean.server.session().network().unwrap().clone();
    let changed = grown.changed_edges(&net);
    assert!(!changed.is_empty(), "blocks came");
    let after = held.regrown(grown.clone(), &changed).unwrap();
    assert!(after.cells_placed().0 > 0, "the placed cells are kept");
    let key =
        |c: &ocw_sim::traffic::parked::ParkedCar| (c.id, c.pos.map(|v| (v * 100.0).round() as i64));
    let keys = |c: &[ocw_sim::traffic::parked::ParkedCar]| c.iter().map(key).collect::<Vec<_>>();
    assert_eq!(
        keys(&before),
        keys(&after.near_drawn(place, 400.0, 0)),
        "nobody moved"
    );
    // The whole zone's, at the rider's place and at the start.
    let all = whole.server.session().network().unwrap().clone();
    all.tile_feed()
        .unwrap()
        .around(&[place, [lean.apps[0].x, SIDE_Z]]);
    let all = ParkedCars::new(all).unwrap();
    assert_eq!(keys(&before), keys(&all.near(place, 400.0)), "at the start");
    let here = [lean.apps[0].x, SIDE_Z];
    grown.tile_feed().unwrap().around(&[here]);
    let mine = after.near(here, 400.0);
    assert!(
        mine.len() > 10,
        "{} parked cars in the new block",
        mine.len()
    );
    assert_eq!(
        keys(&mine),
        keys(&all.near(here, 400.0)),
        "in the new block"
    );
    for d in [&lean.dir, &whole.dir] {
        let _ = std::fs::remove_dir_all(d);
    }
}
