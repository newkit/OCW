//! The server's lean world load (spec 4.7.4 *The server's lean world
//! load*): a game server riding a grid zone keeps only the tiles around
//! its riders, and the ride is the ride on the whole zone, bit for bit –
//! tested where the rider sees it: a server session with bots and a
//! client rider, ticked side by side on a lean and a whole load.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use ocw_protocol::v1::{self, client_message::Msg as C};
use ocw_protocol::{client_message, encode};
use ocw_server::worlds::{CourseRoute, load_course_as};
use ocw_server::{Course, GameServer, ServerConfig};
use ocw_world::RoadNetwork;
use ocw_world::package::{RoadStrip, Tile, TileKey};
use ocw_world::{RoadDress, RoadSurface, WorldPackage};
use ocw_worldstore::{LoadOptions, WorldCache};

/// Tiles along x (the road runs along all of them) and across.
const TILES_X: i32 = 9;
const TILES_Z: i32 = 3;
const SAMPLES: u32 = 9;

/// A made-up grid world on UTM 32N's kilometre lines: one long road
/// across all columns (with a bend, so it crosses tile rows too), rolling
/// terrain, land use with forest (leaves, trees off the road) and a house
/// in every tile (obstacles, the ground's buildings).
fn grid_world() -> WorldPackage {
    use ocw_world::geo::{Projection, UtmFrame, UtmZone};
    use ocw_world::graph::{Edge, EdgeId, Oneway, RoadClass, RoadGraph, VertexId};
    let class = RoadClass::Secondary;
    let road_y = |x: f64| 400.0 + 20.0 * (x / 900.0).sin();
    let road_z = |x: f64| 1500.0 + 300.0 * (x / 2500.0).sin();
    let mut tiles = std::collections::BTreeMap::new();
    let n = SAMPLES as usize;
    for x in 0..TILES_X {
        for z in 0..TILES_Z {
            let key = TileKey { x, z };
            let (x0, z0) = (f64::from(x) * 1000.0, f64::from(z) * 1000.0);
            let heights = (0..n * n)
                .map(|i| {
                    let (px, pz) = (x0 + (i % n) as f64 * 125.0, z0 + (i / n) as f64 * 125.0);
                    (road_y(px) + 0.01 * (pz - road_z(px)).abs()) as f32
                })
                .collect();
            let roads = (z == 1)
                .then(|| RoadStrip {
                    class,
                    width_m: 6.0,
                    points: (0..=10)
                        .map(|i| {
                            let px = x0 + f64::from(i) * 100.0;
                            [px as f32, road_y(px) as f32, road_z(px) as f32]
                        })
                        .collect(),
                    surface: RoadSurface::of_class(class),
                    dress: RoadDress::of_class(class, 6.0),
                    lit: ocw_world::RoadLit::Unknown,
                    condition: Default::default(),
                })
                .into_iter()
                .collect();
            tiles.insert(
                key,
                Tile {
                    key,
                    heights,
                    roads,
                },
            );
        }
    }
    let points: Vec<[f64; 2]> = (0..=78)
        .map(|i| {
            let x = 100.0 + f64::from(i) * 110.0;
            [x, road_z(x)]
        })
        .collect();
    let len: f64 = points
        .windows(2)
        .map(|w| (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1]))
        .sum();
    let graph = RoadGraph {
        vertices: vec![points[0], *points.last().unwrap()],
        edges: vec![Edge {
            id: EdgeId(7),
            from: VertexId(0),
            to: VertexId(1),
            points: points.clone(),
            class,
            name: Some("Ada-Strasse".into()),
            width_m: 6.0,
            bridge: false,
            tunnel: false,
            dead_end_m: None,
            boundary: false,
            oneway: Oneway::No,
            bike: Default::default(),
            osm_way: 70,
            profile: (0..=(len / 5.0).ceil() as usize)
                .map(|i| {
                    // The profile by distance; near enough to x for a test.
                    road_y(100.0 + i as f64 * 5.0)
                })
                .collect(),
        }],
        boundary_vertices: Default::default(),
    };
    let mut lu = std::collections::BTreeMap::new();
    let mut houses = std::collections::BTreeMap::new();
    for (i, k) in tiles.keys().enumerate() {
        let (x0, z0) = (k.x as f32 * 1000.0, k.z as f32 * 1000.0);
        lu.insert(
            *k,
            ocw_world::landuse::LandUseTile {
                classes: (0..16)
                    .map(|c| {
                        if (c + i) % 3 == 0 {
                            ocw_world::landuse::LandClass::Forest
                        } else {
                            ocw_world::landuse::LandClass::Meadow
                        }
                    })
                    .collect(),
                water: Vec::new(),
            },
        );
        houses.insert(
            *k,
            vec![ocw_world::buildings::Building {
                kind: ocw_world::buildings::BuildingKind::House,
                outline: vec![
                    [x0 + 300.0, z0 + 300.0],
                    [x0 + 312.0, z0 + 300.0],
                    [x0 + 312.0, z0 + 310.0],
                    [x0 + 300.0, z0 + 310.0],
                ],
                holes: vec![],
                base_y: 399.0,
                eave_y: 406.0 + i as f32,
                roof: ocw_world::buildings::Roof::Flat,
                tags: Default::default(),
                parts: Default::default(),
            }],
        );
    }
    let mut pkg = WorldPackage {
        name: "Lean test".into(),
        origin: (47.15, 9.52),
        tile_size_m: 1000.0,
        samples: SAMPLES,
        tiles,
        graph: Some(Arc::new(graph)),
        landuse: Some(ocw_world::landuse::LandUse {
            cells: 4,
            tiles: lu,
        }),
        buildings: Some(houses),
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
    pkg.set_projection(Projection::Utm(UtmFrame {
        zone: UtmZone::new(32, false).unwrap(),
        easting0: 766_000.0,
        northing0: 5_232_000.0,
    }));
    WorldPackage::from_bytes(&pkg.to_bytes()).unwrap()
}

/// Cuts the world into grid files in `dir/grid`; the folder's spec.
fn write_grid(dir: &Path) -> PathBuf {
    let pkg = grid_world();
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

/// A server on the grid, loaded lean or whole, with bots and one client
/// rider; its network and the client's connection.
fn server(
    spec: &str,
    dir: &Path,
    lean: bool,
) -> (GameServer, Arc<RoadNetwork>, ocw_server::ConnectionId) {
    let (course, _, origin) =
        load_course_as(spec, CourseRoute::Free, &opts(dir), false, 7, lean).unwrap();
    let net = net_of(&course);
    let mut s = GameServer::new(
        course,
        ServerConfig {
            bots: 4,
            collisions: true,
            // Autumn: wet leaves on the roads count.
            real_epoch_ms: Some(1_793_440_800_000),
            weather_seed: Some(3),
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
    (s, net, conn)
}

/// Spec 4.7.4 *The server's lean world load*: the same ride – bots, a
/// client rider at 320 W, riders moved across the zone – on a lean and a
/// whole load of the grid gives the same riders bit for bit, while the
/// lean server holds only the tiles near its riders and drops the others.
#[test]
fn a_ride_on_a_lean_grid_is_the_ride_on_the_whole_zone() {
    let tmp = tempfile::tempdir().unwrap();
    let root = write_grid(tmp.path());
    let spec = root.to_str().unwrap();
    let (mut whole, whole_net, wc) = server(spec, tmp.path(), false);
    let (mut lean, lean_net, lc) = server(spec, tmp.path(), true);
    assert!(whole_net.tile_feed().is_none(), "loaded whole");
    let feed = lean_net.tile_feed().expect("loaded lean").clone();
    let all = (TILES_X * TILES_Z) as usize;
    assert_eq!(whole_net.ground().unwrap().tile_count(), all);
    let bots = whole.session().bots();
    assert_eq!(bots, lean.session().bots());
    let mut most = 0;
    for tick in 0..3000u32 {
        // Riders moved across the zone (a teleport, as the dev command).
        if tick % 600 == 300 {
            let i = (tick / 600) as usize % bots.len();
            let to = 600.0 + f64::from(tick / 600) * 1700.0;
            for s in [&mut whole, &mut lean] {
                s.session_mut_for_tests().teleport(bots[i], to);
            }
        }
        let seq = tick + 1;
        let sample = encode(&client_message(C::Sample(v1::SensorSample {
            seq,
            power_w: Some(320.0),
            cadence_rpm: Some(90.0),
            ..Default::default()
        })));
        let _ = whole.handle(wc, &sample);
        let _ = lean.handle(lc, &sample);
        let _ = whole.tick();
        let _ = lean.tick();
        let (a, b) = (whole.session().snapshot(), lean.session().snapshot());
        assert_eq!(a.len(), b.len());
        for (x, y) in a.iter().zip(&b) {
            // Every field, bit for bit (f64 debug output round-trips).
            assert_eq!(
                format!("{x:?}"),
                format!("{y:?}"),
                "tick {tick}: rider {:?} differs between the whole and the lean load",
                x.id
            );
        }
        assert_eq!(whole.session().places(), lean.session().places());
        let held = feed.resident().len();
        most = most.max(held);
    }
    // Lean: never the whole zone, and tiles came and went.
    assert!(most < all, "at most {most} of {all} tiles resident");
    let resident = feed.resident();
    let places = lean.session().places();
    for p in &places {
        let k = TileKey::containing(*p, 1000.0);
        assert!(resident.contains(&k), "the tile under every rider is there");
    }
    assert!(
        resident.len() < all,
        "{} of {all} tiles still resident",
        resident.len()
    );
}

/// The maps a rider reads near them are those of the whole zone: ground
/// heights, leaves, obstacles and the trunks off the road at every point
/// of the tiles around a rider (the comparison of the ride above, point by
/// point).
#[test]
fn the_lean_maps_near_a_rider_are_the_whole_zones() {
    let tmp = tempfile::tempdir().unwrap();
    let root = write_grid(tmp.path());
    let spec = root.to_str().unwrap();
    let o = opts(tmp.path());
    let whole = net_of(
        &load_course_as(spec, CourseRoute::Free, &o, false, 7, false)
            .unwrap()
            .0,
    );
    let lean = net_of(
        &load_course_as(spec, CourseRoute::Free, &o, false, 7, true)
            .unwrap()
            .0,
    );
    let feed = lean.tile_feed().unwrap().clone();
    for at in [[4500.0, 1500.0], [500.0, 1200.0], [8200.0, 1700.0]] {
        feed.around(&[at]);
        let centre = TileKey::containing(at, 1000.0);
        for dz in -1..=1 {
            for dx in -1..=1 {
                let k = TileKey {
                    x: centre.x + dx,
                    z: centre.z + dz,
                };
                if !(0..TILES_X).contains(&k.x) || !(0..TILES_Z).contains(&k.z) {
                    continue;
                }
                let o = [f64::from(k.x) * 1000.0, f64::from(k.z) * 1000.0];
                for i in 0..=20 {
                    for j in 0..=20 {
                        let (x, z) = (o[0] + f64::from(i) * 49.9, o[1] + f64::from(j) * 49.9);
                        let (g1, g2) = (whole.ground().unwrap(), lean.ground().unwrap());
                        assert_eq!(g1.height(x, z), g2.height(x, z), "ground at {x},{z}");
                        assert_eq!(g1.cover(x, z), g2.cover(x, z), "ground cover at {x},{z}");
                        assert_eq!(
                            whole.leaves().unwrap().code_at(x, z),
                            lean.leaves().unwrap().code_at(x, z),
                            "leaves at {x},{z}"
                        );
                    }
                }
                let solids = |net: &RoadNetwork| {
                    let mut out = Vec::new();
                    if let Some(i) = net.obstacles().and_then(|ob| ob.tile_index(k)) {
                        i.query(o, [o[0] + 1000.0, o[1] + 1000.0], &mut out);
                    }
                    let mut s: Vec<String> = out
                        .iter()
                        .map(|s| format!("{:?} {:?} {:?}", s.kind, s.shape, s.y))
                        .collect();
                    s.sort();
                    s
                };
                assert_eq!(solids(&whole), solids(&lean), "obstacles of {k:?}");
                let line = [[o[0] + 100.0, o[1] + 100.0], [o[0] + 900.0, o[1] + 900.0]];
                assert_eq!(
                    ocw_world::track_trees::trunks_near(&whole, &line, 30.0),
                    ocw_world::track_trees::trunks_near(&lean, &line, 30.0),
                    "trunks near {k:?}"
                );
            }
        }
    }
}
