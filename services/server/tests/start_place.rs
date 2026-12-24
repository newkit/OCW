//! A start picked in a room (spec 4.7.5 *A start picked in a room*): a
//! joining rider names a place on the globe and starts on the road nearest
//! it, also where the server has to read the place's graph block first; a
//! place the room does not reach, a full room and older clients. Where the
//! riders are: whole server sessions with their messages, on a made-up
//! grid zone.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use ocw_core::RiderId;
use ocw_protocol::v1::{self, client_message::Msg as C, server_message::Msg as S};
use ocw_protocol::{client_message, decode_server, encode};
use ocw_server::worlds::{CourseRoute, StartPlace, load_course_from};
use ocw_server::{ConnectionId, Course, GameServer, ServerConfig};
use ocw_world::RoadNetwork;
use ocw_world::geo::Projection;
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

/// A room that starts at x = 1000 m and holds only that block.
fn room(dir: &Path, max_riders: Option<usize>) -> (GameServer, Arc<RoadNetwork>, Projection) {
    let root = write_grid(dir);
    let (course, _, origin) = load_course_from(
        root.to_str().unwrap(),
        CourseRoute::Free,
        &opts(dir),
        false,
        7,
        true,
        Some(StartPlace::Local(1000.0, 500.0)),
    )
    .unwrap();
    let net = net_of(&course);
    let s = GameServer::new(
        course,
        ServerConfig {
            bots: 0,
            max_riders,
            geo_projection: Some(origin),
            ..Default::default()
        },
    );
    (s, net, origin)
}

fn hello(name: &str, start_at: Option<v1::PlaceOnEarth>) -> Vec<u8> {
    encode(&client_message(C::Hello(v1::Hello {
        protocol_version: ocw_protocol::PROTOCOL_VERSION,
        display_name: name.into(),
        profile: Some(ocw_core::RiderProfile::default().into()),
        start_at,
        ..Default::default()
    })))
}

fn place(origin: &Projection, x: f64) -> v1::PlaceOnEarth {
    let (lat_deg, lon_deg) = origin.unproject([x, 510.0]);
    v1::PlaceOnEarth { lat_deg, lon_deg }
}

fn join(
    s: &mut GameServer,
    name: &str,
    start_at: Option<v1::PlaceOnEarth>,
) -> (ConnectionId, Result<v1::Welcome, v1::Reject>) {
    let conn = s.connect();
    let answer = s
        .handle(conn, &hello(name, start_at))
        .iter()
        .find_map(|b| match decode_server(b) {
            Ok(S::Welcome(w)) => Some(Ok(w)),
            Ok(S::Reject(r)) => Some(Err(r)),
            _ => None,
        })
        .expect("an answer");
    (conn, answer)
}

fn x_of(s: &GameServer, id: u32) -> f64 {
    let state = s.session().rider_state(RiderId(id)).expect("riding");
    let i = s
        .session()
        .snapshot()
        .iter()
        .position(|r| r.id == RiderId(id))
        .expect("in the snapshot");
    assert!(state.speed.is_finite());
    s.session().places()[i][0]
}

/// The directed `DevResult`s of the ticks until `done` (at most `secs` of
/// session time, real time left for the thread that reads the blocks).
fn tick_until(
    s: &mut GameServer,
    secs: u32,
    slow: bool,
    mut done: impl FnMut(&GameServer) -> bool,
) -> Vec<v1::DevCommandResult> {
    let mut said = Vec::new();
    for _ in 0..(50 * secs) {
        let _ = s.tick();
        said.extend(
            s.take_directed()
                .into_iter()
                .filter_map(|(_, b)| match decode_server(&b) {
                    Ok(S::DevResult(r)) => Some(r),
                    _ => None,
                }),
        );
        if done(s) {
            break;
        }
        if slow {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }
    said
}

/// A rider starts at the place they picked; one without a place (an older
/// client) and one who names a place the room does not reach start at the
/// room's start, the latter told why.
#[test]
fn a_joining_rider_starts_at_the_place_they_picked() {
    let tmp = tempfile::tempdir().unwrap();
    let (mut s, net, origin) = room(tmp.path(), None);
    net.tile_feed()
        .unwrap()
        .set_room_bound(ocw_world::grid::feed::RoomBound::Radius {
            centre: [1000.0, 500.0],
            radius_m: 9000.0,
        });
    let (_, ada) = join(&mut s, "Ada Rider", Some(place(&origin, 4000.0)));
    let ada = ada.expect("welcomed");
    assert!(ada.starts_at_place);
    assert!((x_of(&s, ada.rider_id) - 4000.0).abs() < 20.0);
    let (_, bea) = join(&mut s, "Bea Climber", None);
    assert!((x_of(&s, bea.unwrap().rider_id) - 1000.0).abs() < 60.0);
    assert!(tick_until(&mut s, 1, false, |_| false).is_empty());
    // Beyond the bound.
    let (_, cem) = join(&mut s, "Cem Rouleur", Some(place(&origin, 15_000.0)));
    assert!((x_of(&s, cem.unwrap().rider_id) - 1000.0).abs() < 60.0);
    let said = tick_until(&mut s, 1, false, |_| false);
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(
        !said[0].ok && said[0].message.contains("too far"),
        "{said:?}"
    );
    // No road within 3 km of the place: the start, and why.
    let (lat_deg, lon_deg) = origin.unproject([3000.0, 6000.0]);
    let (_, dan) = join(
        &mut s,
        "Dan Sprinter",
        Some(v1::PlaceOnEarth { lat_deg, lon_deg }),
    );
    assert!((x_of(&s, dan.unwrap().rider_id) - 1000.0).abs() < 60.0);
    let said = tick_until(&mut s, 1, false, |_| false);
    assert!(
        said.len() == 1 && ocw_protocol::is_place_note(&said[0].message),
        "{said:?}"
    );
}

/// The place lies in a block the server does not hold (nobody rode there):
/// the rider waits at the start, the block is read off the game loop, and
/// the rider is moved there.
#[test]
fn the_roads_of_a_picked_place_are_read_first() {
    let tmp = tempfile::tempdir().unwrap();
    let (mut s, net, origin) = room(tmp.path(), None);
    let feed = net.tile_feed().unwrap().clone();
    assert_eq!(feed.resident_blocks().len(), 1);
    let (_, w) = join(&mut s, "Ada Rider", Some(place(&origin, 20_000.0)));
    let id = w.unwrap().rider_id;
    assert!((x_of(&s, id) - 1000.0).abs() < 60.0, "waits at the start");
    let said = tick_until(&mut s, 19, true, |s| x_of(s, id) > 19_000.0);
    assert!((x_of(&s, id) - 20_000.0).abs() < 100.0, "{said:?}");
    assert!(said.is_empty(), "{said:?}");
    // The start's own block is not needed for it to go on.
    let _ = tick_until(&mut s, 2, false, |_| false);
    assert!((x_of(&s, id) - 20_000.0).abs() < 100.0);
}

/// Another place picked for the room ridden now: a Restart there; an older
/// client's Restart (no place) still goes to the start.
#[test]
fn a_restart_at_a_place_moves_the_rider_there() {
    let tmp = tempfile::tempdir().unwrap();
    let (mut s, _, origin) = room(tmp.path(), None);
    let (conn, w) = join(&mut s, "Ada Rider", None);
    let id = w.unwrap().rider_id;
    let p = place(&origin, 5000.0);
    let _ = s.handle(
        conn,
        &encode(&ocw_protocol::ride_restart_at(p.lat_deg, p.lon_deg)),
    );
    let _ = tick_until(&mut s, 1, false, |_| false);
    assert!((x_of(&s, id) - 5000.0).abs() < 20.0);
    let _ = s.handle(conn, &encode(&ocw_protocol::ride_restart()));
    let _ = tick_until(&mut s, 1, false, |_| false);
    assert!((x_of(&s, id) - 1000.0).abs() < 60.0);
}

/// A full room refuses the next rider and says so; when someone leaves
/// there is room again.
#[test]
fn a_full_room_refuses_a_rider() {
    let tmp = tempfile::tempdir().unwrap();
    let (mut s, _, _) = room(tmp.path(), Some(2));
    let (ada, a) = join(&mut s, "Ada Rider", None);
    assert!(a.is_ok());
    assert!(join(&mut s, "Bea Climber", None).1.is_ok());
    let r = join(&mut s, "Cem Rouleur", None).1.unwrap_err();
    assert!(r.full && r.reason.contains("full"), "{r:?}");
    s.disconnect(ada);
    // A lost rider's place is kept a while for them (spec 6.2 *Rejoin*).
    let _ = tick_until(&mut s, 120, false, |s| s.session().snapshot().len() < 2);
    assert!(join(&mut s, "Cem Rouleur", None).1.is_ok());
}
