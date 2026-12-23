//! The server's block feed (spec 4.7.5 E2): a game server riding an
//! `OCWBLK03` grid zone keeps only the graph blocks near its riders – a
//! block no rider has been within 10 km of for 2 minutes is dropped, one a
//! rider nears again is read back (off the game loop) into its old slots –
//! and the riders ride on through every change. Tested where the riders
//! are: a server session with a client rider and a bot far apart, ticked.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use ocw_protocol::v1::{self, client_message::Msg as C};
use ocw_protocol::{client_message, encode};
use ocw_server::worlds::{CourseRoute, load_course_as, with_start};
use ocw_server::{Course, GameServer, ServerConfig};
use ocw_world::RoadNetwork;
use ocw_world::grid::GridBlock;
use ocw_world::package::{RoadStrip, Tile, TileKey};
use ocw_world::{RoadDress, RoadSurface, WorldPackage};
use ocw_worldstore::{LoadOptions, WorldCache};

/// 40 km of road along x in a row of 1 km tiles: five 8 km blocks.
const TILES_X: i32 = 40;
const SAMPLES: u32 = 5;

fn long_world() -> WorldPackage {
    use ocw_world::geo::{Projection, UtmFrame, UtmZone};
    use ocw_world::graph::{Edge, EdgeId, Oneway, RoadClass, RoadGraph, VertexId};
    let class = RoadClass::Secondary;
    let mut tiles = std::collections::BTreeMap::new();
    for x in 0..TILES_X {
        let key = TileKey { x, z: 0 };
        let x0 = f64::from(x) * 1000.0;
        tiles.insert(
            key,
            Tile {
                key,
                heights: vec![400.0; (SAMPLES * SAMPLES) as usize],
                roads: vec![RoadStrip {
                    class,
                    width_m: 6.0,
                    points: (0..=10)
                        .map(|i| [(x0 + f64::from(i) * 100.0) as f32, 400.0, 500.0])
                        .collect(),
                    surface: RoadSurface::of_class(class),
                    dress: RoadDress::of_class(class, 6.0),
                    lit: ocw_world::RoadLit::Unknown,
                    condition: Default::default(),
                }],
            },
        );
    }
    // A vertex every 2 km from x = 50 to 39,950.
    let xs: Vec<f64> = (0..=20)
        .map(|i| (50.0 + f64::from(i) * 1995.0).min(39_950.0))
        .collect();
    let edges = xs
        .windows(2)
        .enumerate()
        .map(|(i, w)| {
            let len = w[1] - w[0];
            Edge {
                id: EdgeId(1000 + i as u64),
                from: VertexId(i as u32),
                to: VertexId(i as u32 + 1),
                points: vec![[w[0], 500.0], [w[1], 500.0]],
                class,
                name: Some("Bea-Climber-Strasse".into()),
                width_m: 6.0,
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
    let graph = RoadGraph {
        vertices: xs.iter().map(|&x| [x, 500.0]).collect(),
        edges,
        boundary_vertices: Default::default(),
    };
    let mut pkg = WorldPackage {
        name: "Block feed test".into(),
        origin: (47.2, 9.5),
        tile_size_m: 1000.0,
        samples: SAMPLES,
        tiles,
        graph: Some(Arc::new(graph)),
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
        traffic: None,
        aero: None,
        projection: None,
    };
    // On the 8 km lines: blocks 768, 776, 784, 792 and 800 km east.
    pkg.set_projection(Projection::Utm(UtmFrame {
        zone: UtmZone::new(32, false).unwrap(),
        easting0: 768_000.0,
        northing0: 5_232_000.0,
    }));
    WorldPackage::from_bytes(&pkg.to_bytes()).unwrap()
}

fn write_grid(dir: &Path) -> PathBuf {
    let pkg = long_world();
    let (zone, files) = ocw_world::grid::files::grid_files(&pkg).unwrap();
    let root = dir.join("grid");
    for (path, bytes) in &files {
        let p = root.join(path);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, bytes).unwrap();
    }
    let index = ocw_world::grid::files::GridIndex {
        format: ocw_world::grid::files::INDEX_FORMAT,
        version: "test".into(),
        source: pkg.name.clone(),
        zones: vec![zone],
    };
    std::fs::write(
        root.join(ocw_world::grid::files::INDEX_FILE),
        index.to_json(),
    )
    .unwrap();
    root
}

fn opts(dir: &Path) -> LoadOptions {
    LoadOptions {
        allow_unsigned: true,
        ..LoadOptions::new(
            ocw_world::manifest::TrustStore::default(),
            WorldCache::new(dir.join("cache")),
        )
    }
}

fn net_of(course: &Course) -> Arc<RoadNetwork> {
    match course {
        Course::FreeRide { net, .. } | Course::RouteRide { net, .. } => net.clone(),
        Course::Route(_) => panic!("a world course"),
    }
}

fn east_km(b: &GridBlock) -> i32 {
    b.e_km
}

/// Spec 4.7.5 E2 (rider layer, 11.4.3 T4): a client rider at the west end
/// and a bot 34 km east – the block between them (16 – 24 km) nobody is
/// within 10 km of goes after 2 minutes, the others stay; the bot moved
/// next to it brings it back, read off the game loop, into its old slots;
/// both riders ride on through every change.
#[test]
fn the_server_holds_the_blocks_near_its_riders() {
    let tmp = tempfile::tempdir().unwrap();
    let root = write_grid(tmp.path());
    let spec = root.to_str().unwrap();
    let (course, _, origin) =
        load_course_as(spec, CourseRoute::Free, &opts(tmp.path()), false, 7, true).unwrap();
    let course = with_start(course, (1000.0, 500.0)).unwrap();
    let net0 = net_of(&course);
    let feed = net0.tile_feed().expect("lean").clone();
    let all = feed.resident_blocks();
    assert_eq!(
        all.iter().map(east_km).collect::<Vec<_>>(),
        vec![768, 776, 784, 792, 800],
        "opened with every block"
    );
    let edges0 = net0.graph().edges.len();
    let mut s = GameServer::new(
        course,
        ServerConfig {
            bots: 1,
            geo_projection: Some(origin),
            ..Default::default()
        },
    );
    let conn = s.connect();
    let hello = encode(&client_message(C::Hello(v1::Hello {
        protocol_version: ocw_protocol::PROTOCOL_VERSION,
        display_name: "Ada Rider".into(),
        profile: Some(ocw_core::RiderProfile::default().into()),
        ..Default::default()
    })));
    let _ = s.handle(conn, &hello);
    let bot = s.session().bots()[0];
    assert!(s.session_mut_for_tests().teleport_to(bot, 34_000.0, 500.0));
    let mut tick = 0u32;
    let mut step = |s: &mut GameServer, power: f32| {
        tick += 1;
        let sample = encode(&client_message(C::Sample(v1::SensorSample {
            seq: tick,
            power_w: Some(power),
            cadence_rpm: Some(80.0),
            ..Default::default()
        })));
        let _ = s.handle(conn, &sample);
        let _ = s.tick();
        let net = s.session().network().unwrap().clone();
        for p in s.session().places() {
            assert!(p[0].is_finite() && p[1].is_finite());
            assert!((p[1] - 500.0).abs() < 10.0, "on the road: {p:?}");
        }
        assert!(
            s.session()
                .edges_in_use()
                .iter()
                .all(|&e| !net.edge(e).is_tombstone()),
            "no rider on a dropped road"
        );
    };
    // 2 minutes and a bit at a gentle 120 W.
    for _ in 0..(50 * 130) {
        step(&mut s, 120.0);
    }
    let held: Vec<i32> = feed.resident_blocks().iter().map(east_km).collect();
    assert!(
        !held.contains(&784),
        "the block nobody is near went: {held:?}"
    );
    assert!(held.contains(&768) && held.contains(&800), "{held:?}");
    let net1 = s.session().network().unwrap().clone();
    assert!(!Arc::ptr_eq(&net0, &net1), "the network changed");
    assert_eq!(net1.graph().edges.len(), edges0, "every slot kept");
    assert!(net1.graph().edges.iter().any(|e| e.is_tombstone()));
    let line = feed.status_line().unwrap();
    assert!(line.contains("dropped"), "{line}");
    // The bot right beside the dropped block: it comes back.
    assert!(s.session_mut_for_tests().teleport_to(bot, 25_000.0, 500.0));
    let mut back = false;
    for _ in 0..(50 * 30) {
        step(&mut s, 120.0);
        if feed.resident_blocks().iter().any(|b| b.e_km == 784) {
            back = true;
            break;
        }
        // Real time for the thread that reads it.
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(
        back,
        "block 784 read again: {}",
        feed.status_line().unwrap()
    );
    // One more tick: the network on the grown graph, in the old slots.
    step(&mut s, 120.0);
    let net2 = s.session().network().unwrap().clone();
    assert_eq!(net2.graph().edges.len(), edges0);
    let live = |n: &RoadNetwork| n.graph().edges.iter().filter(|e| !e.is_tombstone()).count();
    assert_eq!(live(&net2), live(&net0), "every road back");
    for (a, b) in net0.graph().edges.iter().zip(&net2.graph().edges) {
        assert_eq!(a.id, b.id, "the same road in every slot");
    }
}

/// Spec 4.7.5 E2 part 2: the server knows the start place before the load
/// (`--start`, a globe pick, a room's `start {lat, lon}`) and reads only
/// the graph blocks within 4 km of it – here the first of five – and the
/// ride starts on the road nearest it; a rider (the bot) who rides on
/// toward the next block gets it read off the game loop, and both ride
/// on. The same by latitude and longitude.
#[test]
fn the_server_opens_only_the_blocks_around_its_start() {
    use ocw_server::worlds::{StartPlace, load_course_from};
    let tmp = tempfile::tempdir().unwrap();
    let root = write_grid(tmp.path());
    let spec = root.to_str().unwrap();
    let (course, _, origin) = load_course_from(
        spec,
        CourseRoute::Free,
        &opts(tmp.path()),
        false,
        7,
        true,
        Some(StartPlace::Local(1000.0, 500.0)),
    )
    .unwrap();
    let Course::FreeRide { net, start } = &course else {
        panic!("a free ride");
    };
    let p = net.geometry(start.edge).point_at(start.offset_m);
    assert!((p[0] - 1000.0).abs() < 1.0, "starts at --start: {p:?}");
    let feed = net.tile_feed().expect("lean").clone();
    assert_eq!(
        feed.resident_blocks()
            .iter()
            .map(east_km)
            .collect::<Vec<_>>(),
        vec![768],
        "only the start's block read"
    );
    assert!(net.wire_numbering().is_some(), "named as the zone's graph");
    let world_id = ocw_protocol::world_id(net);
    // By latitude and longitude: the same blocks, the same start.
    let (lat, lon) = origin.unproject([1000.0, 500.0]);
    let (by_ll, _, _) = load_course_from(
        spec,
        CourseRoute::Free,
        &opts(tmp.path()),
        false,
        7,
        true,
        Some(StartPlace::LatLon(lat, lon)),
    )
    .unwrap();
    let Course::FreeRide { net: n2, start: s2 } = &by_ll else {
        panic!("a free ride");
    };
    assert_eq!(n2.tile_feed().unwrap().resident_blocks().len(), 1);
    assert_eq!((s2.edge, s2.forward), (start.edge, start.forward));
    assert!((s2.offset_m - start.offset_m).abs() < 0.5);
    // The whole zone's graph names the same world (fingerprint): a client
    // that loaded more blocks rides with this server.
    let (whole, _, _) =
        load_course_as(spec, CourseRoute::Free, &opts(tmp.path()), false, 7, false).unwrap();
    assert_eq!(
        ocw_protocol::world_id(&net_of(&whole)).graph_hash,
        world_id.graph_hash
    );
    // Riding: the bot 2 km from the next block's line brings it.
    let mut s = GameServer::new(
        course,
        ServerConfig {
            bots: 1,
            geo_projection: Some(origin),
            ..Default::default()
        },
    );
    let conn = s.connect();
    let hello = encode(&client_message(C::Hello(v1::Hello {
        protocol_version: ocw_protocol::PROTOCOL_VERSION,
        display_name: "Bea Climber".into(),
        profile: Some(ocw_core::RiderProfile::default().into()),
        ..Default::default()
    })));
    let _ = s.handle(conn, &hello);
    let bot = s.session().bots()[0];
    assert!(s.session_mut_for_tests().teleport_to(bot, 6000.0, 500.0));
    let mut came = false;
    // The block is read by another thread: the ticks leave it real time (up
    // to 30 s), else a fast machine is through them before the file is read
    // (Windows, 2026-12-23).
    for tick in 0..(50 * 60) {
        let sample = encode(&client_message(C::Sample(v1::SensorSample {
            seq: tick + 1,
            power_w: Some(150.0),
            cadence_rpm: Some(80.0),
            ..Default::default()
        })));
        let _ = s.handle(conn, &sample);
        let _ = s.tick();
        if feed.resident_blocks().iter().any(|b| b.e_km == 776) {
            came = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(came, "block 776 read: {}", feed.status_line().unwrap());
    let _ = s.tick();
    let net1 = s.session().network().unwrap().clone();
    assert!(
        net1.nearest_open([9000.0, 500.0])
            .is_some_and(|(e, a)| (net1.geometry(e).point_at(a)[0] - 9000.0).abs() < 5.0),
        "the next block's road is ridden on"
    );
    for p in s.session().places() {
        assert!((p[1] - 500.0).abs() < 10.0, "on the road: {p:?}");
    }
}

/// Spec 4.7.5 E2 part 2: a rider who rides out of the room's bound gets a
/// `RoomBoundNotice` (outside, with the line) – once – and one more when
/// back in; the other rider gets none.
#[test]
fn a_rider_out_of_the_rooms_bound_is_told() {
    use ocw_protocol::decode_server;
    use ocw_protocol::v1::server_message::Msg as S;
    use ocw_server::worlds::{StartPlace, load_course_from};
    use ocw_world::grid::feed::{RoomBound, TOO_FAR_TEXT};
    let tmp = tempfile::tempdir().unwrap();
    let root = write_grid(tmp.path());
    let (course, _, origin) = load_course_from(
        root.to_str().unwrap(),
        CourseRoute::Free,
        &opts(tmp.path()),
        false,
        7,
        true,
        Some(StartPlace::Local(1000.0, 500.0)),
    )
    .unwrap();
    net_of(&course)
        .tile_feed()
        .unwrap()
        .set_room_bound(RoomBound::Radius {
            centre: [1000.0, 500.0],
            radius_m: 3000.0,
        });
    let mut s = GameServer::new(
        course,
        ServerConfig {
            bots: 0,
            geo_projection: Some(origin),
            ..Default::default()
        },
    );
    let hello = |name: &str| {
        encode(&client_message(C::Hello(v1::Hello {
            protocol_version: ocw_protocol::PROTOCOL_VERSION,
            display_name: name.into(),
            profile: Some(ocw_core::RiderProfile::default().into()),
            ..Default::default()
        })))
    };
    let ada = s.connect();
    let ada_id = s
        .handle(ada, &hello("Ada Rider"))
        .iter()
        .find_map(|b| match decode_server(b) {
            Ok(S::Welcome(w)) => Some(ocw_core::RiderId(w.rider_id)),
            _ => None,
        })
        .expect("welcomed");
    let bea = s.connect();
    let _ = s.handle(bea, &hello("Bea Climber"));
    let notices = |s: &mut GameServer| -> Vec<(ocw_server::ConnectionId, v1::RoomBoundNotice)> {
        s.take_directed()
            .into_iter()
            .filter_map(|(c, b)| match decode_server(&b) {
                Ok(S::RoomBound(n)) => Some((c, n)),
                _ => None,
            })
            .collect()
    };
    let run = |s: &mut GameServer, secs: u32| {
        let mut out = Vec::new();
        for _ in 0..(50 * secs) {
            let _ = s.tick();
            out.extend(notices(s));
        }
        out
    };
    assert!(run(&mut s, 2).is_empty(), "both within the bound");
    assert!(s.session_mut_for_tests().teleport_to(ada_id, 6500.0, 500.0));
    let got = run(&mut s, 3);
    assert_eq!(got.len(), 1, "once: {got:?}");
    assert_eq!(got[0].0, ada);
    assert!(got[0].1.outside);
    assert_eq!(got[0].1.text, TOO_FAR_TEXT);
    assert!(got[0].1.beyond_m > 2000.0, "{:?}", got[0].1);
    assert!(s.session_mut_for_tests().teleport_to(ada_id, 1200.0, 500.0));
    let got = run(&mut s, 2);
    assert_eq!(got.len(), 1, "{got:?}");
    assert!(!got[0].1.outside);
}
