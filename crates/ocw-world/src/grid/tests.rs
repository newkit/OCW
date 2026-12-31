//! The grid's names, zones, graph blocks and files (spec 4.7.4 S-3a), on
//! made-up roads.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use super::cut::{CUT_POINT, cut_graph, cut_package, heal, join_blocks, piece_id};
use super::files::{GridIndex, INDEX_FORMAT, grid_files, read_block, read_tile};
use super::*;
use crate::geo::{Projection, UtmFrame, UtmZone};
use crate::graph::{Edge, EdgeId, Oneway, RoadClass, RoadGraph, VertexId};
use crate::graph_route::{GraphRoute, RouteStep};
use crate::junction::section::{
    JunctionData, JunctionIndex, MiniRoundabouts, StoredRule, StripEdges,
};
use crate::network::RoadNetwork;
use crate::package::{RoadStrip, Tile, WorldPackage};
use crate::path::{RidePath, TurnReason};
use crate::places::{OsmElement, Place, PlaceKind, Places};
use crate::region::PackageRegion;
use crate::road_surface::RoadSurface;

fn z32() -> UtmZone {
    UtmZone::new(32, false).unwrap()
}

#[test]
fn tile_and_block_names() {
    let t = GridTile {
        zone: z32(),
        e_km: 456,
        n_km: 5427,
    };
    assert_eq!(t.name(), "32N/456/5427");
    assert_eq!(GridTile::parse("32N/456/5427"), Some(t));
    assert_eq!(t.path(), "tiles/32N/456/5427.ocwtile");
    for bad in [
        "32n/456/5427",
        "32N/456",
        "32N/456/5427/1",
        "99N/1/2",
        "32N/x/1",
    ] {
        assert_eq!(GridTile::parse(bad), None, "{bad}");
    }
    // The road blocks are 8 km (`OCWBLK03`, spec 4.7.5 E1) …
    let b = t.block();
    assert_eq!((b.e_km, b.n_km, b.size), (456, 5424, 8));
    assert_eq!(b.name(), "32N/456/5424/8");
    assert_eq!(GridBlock::parse("32N/456/5424/8"), Some(b));
    assert_eq!(
        GridBlock::parse("32N/452/5424/8"),
        None,
        "not on the 8 km lines"
    );
    assert_eq!(b.path(), "blocks/32N/456_5424_8.ocwblock");
    assert!(b.contains(&t));
    // … the 16 km blocks of older grids keep their names and paths.
    let old = t.block_of(16);
    assert_eq!(old.name(), "32N/448/5424/16");
    assert_eq!(GridBlock::parse("32N/448/5424/16"), Some(old));
    assert_eq!(
        GridBlock::parse("32N/450/5424/16"),
        None,
        "not on the 16 km lines"
    );
    assert_eq!(old.path(), "blocks/32N/448_5424.ocwblock");
    assert!(old.contains(&t));
    assert_eq!(GridBlock::parse("32N/448/5424/4"), None, "no 4 km blocks");
    // Negative kilometres (west of the false easting's origin) round down.
    let w = GridTile {
        zone: z32(),
        e_km: -1,
        n_km: 15,
    };
    assert_eq!((w.block().e_km, w.block().n_km), (-8, 8));
    assert_eq!((w.block_of(16).e_km, w.block_of(16).n_km), (-16, 0));
    // A UTM package's keys: x east from E0, z south from N0.
    let f = UtmFrame {
        zone: z32(),
        easting0: 456_000.0,
        northing0: 5_428_000.0,
    };
    assert_eq!(GridTile::of_key(&f, TileKey { x: 0, z: 0 }), Some(t));
    assert_eq!(t.key_in(&f), Some(TileKey { x: 0, z: 0 }));
    let k = TileKey { x: -9, z: 4 };
    assert_eq!(GridTile::of_key(&f, k).unwrap().key_in(&f), Some(k));
    // The block of a point and its square.
    assert_eq!(GridBlock::at(&f, [500.0, 500.0]), b);
    let (lo, hi) = b.rect_in(&f);
    assert_eq!((lo, hi), ([0.0, -4000.0], [8000.0, 4000.0]));
    assert_eq!(GridBlock::at_size(&f, [500.0, 500.0], 16), old);
    let (lo, hi) = old.rect_in(&f);
    assert_eq!((lo, hi), ([-8000.0, -12_000.0], [8000.0, 4000.0]));
    // Off the kilometre lines: not on the grid.
    let off = UtmFrame {
        easting0: 456_500.0,
        ..f
    };
    assert!(!on_grid(&off) && on_grid(&f));
    assert_eq!(GridTile::of_key(&off, k), None);
    // The tile's centre is in its zone; one beyond the border is overlap.
    assert_eq!(t.owner_zone(), z32());
    assert!(!t.is_overlap());
}

#[test]
fn zones_at_the_borders_and_the_overlap_band() {
    let z31 = UtmZone::new(31, false).unwrap();
    let z33 = UtmZone::new(33, false).unwrap();
    // 6 E: 750 m into 32N, 750 m into 31N, 3.7 km into 32N.
    assert_eq!(zones_for(47.5, 6.01), vec![z32(), z31]);
    assert_eq!(zones_for(47.5, 5.99), vec![z31, z32()]);
    assert_eq!(zones_for(47.5, 6.05), vec![z32()]);
    // 12 E likewise.
    assert_eq!(zones_for(47.5, 11.99), vec![z32(), z33]);
    assert_eq!(zones_for(47.5, 12.1), vec![z33]);
    // The band is 2 km along the parallel.
    let deg_per_km = 1.0 / (111.32 * 47.5f64.to_radians().cos());
    assert!(built_in_zone(z32(), 47.5, 6.0 - 1.9 * deg_per_km));
    assert!(!built_in_zone(z32(), 47.5, 6.0 - 2.1 * deg_per_km));
    let d = zone_border_distance_m(z32(), 47.5, 6.0 + deg_per_km);
    assert!((d - 1000.0).abs() < 5.0, "{d}");
    // A tile of each zone's band is built in both, and both clients use
    // the owner's copy.
    let lat = 47.5;
    assert_eq!(choose_zone((lat, 5.99)), z31);
    assert_eq!(choose_zone((lat, 6.01)), z32());
    // A 32N tile beyond 6 E's west side: overlap.
    let (e, n) = z32().forward(lat, 5.995);
    let t = GridTile {
        zone: z32(),
        e_km: (e / 1000.0).floor() as i32,
        n_km: (n / 1000.0).floor() as i32,
    };
    assert!(t.is_overlap(), "{}", t.name());
    assert_eq!(t.owner_zone(), z31);
}

/// A frame on the 16 km lines: x = 0 and z = 0 are block borders.
fn frame() -> UtmFrame {
    UtmFrame {
        zone: z32(),
        easting0: 448_000.0,
        northing0: 5_344_000.0,
    }
}

fn edge(id: u64, from: u32, to: u32, points: Vec<[f64; 2]>) -> Edge {
    let len: f64 = points
        .windows(2)
        .map(|w| (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1]))
        .sum();
    let n = (len / 5.0).ceil() as usize + 1;
    Edge {
        id: EdgeId(id),
        from: VertexId(from),
        to: VertexId(to),
        points,
        class: RoadClass::Secondary,
        name: Some(format!("Ada-Weg {id}")),
        width_m: 6.0,
        bridge: false,
        tunnel: false,
        dead_end_m: None,
        boundary: false,
        oneway: Oneway::No,
        bike: Default::default(),
        osm_way: id as i64 * 10,
        // Heights as f32 values (the package stores them so).
        profile: (0..n)
            .map(|i| f64::from(300.0f32 + i as f32 * 0.25))
            .collect(),
    }
}

/// Made-up roads over four blocks: an east–west road crossing x = 0, a
/// north–south one crossing z = 0, a diagonal through the corner (0, 0)
/// with a bend, a short road inside one block and a lone vertex.
fn roads() -> RoadGraph {
    let vertices = vec![
        [-1800.0, -500.0],
        [-500.0, -500.0],
        [1800.0, -500.0],
        [-500.0, 900.0],
        [-1500.0, -1500.0],
        [1500.0, 1500.0],
        [-1200.0, -1200.0],
        [1700.0, 1700.0],
    ];
    let edges = vec![
        edge(1, 0, 1, vec![[-1800.0, -500.0], [-500.0, -500.0]]),
        edge(
            2,
            1,
            2,
            vec![[-500.0, -500.0], [600.0, -480.0], [1800.0, -500.0]],
        ),
        edge(3, 1, 3, vec![[-500.0, -500.0], [-500.0, 900.0]]),
        edge(
            4,
            4,
            5,
            vec![[-1500.0, -1500.0], [-200.0, -300.0], [1500.0, 1500.0]],
        ),
        edge(5, 4, 6, vec![[-1500.0, -1500.0], [-1200.0, -1200.0]]),
    ];
    let mut g = RoadGraph {
        vertices,
        edges,
        boundary_vertices: BTreeSet::from([VertexId(0), VertexId(2)]),
    };
    g.edges[0].boundary = true;
    g.edges[1].boundary = true;
    g.edges[2].dead_end_m = Some(1400.0);
    g
}

#[test]
fn a_graph_cut_into_blocks_joins_back_exactly() {
    let g = roads();
    let f = frame();
    let blocks = cut_graph(&g, &f);
    assert_eq!(blocks.len(), 4, "{:?}", blocks.keys().collect::<Vec<_>>());
    // Every vertex once, by its place.
    let total: usize = blocks
        .values()
        .map(|b| b.info.vertices.iter().filter(|&&v| v != CUT_POINT).count())
        .sum();
    assert_eq!(total, g.vertices.len());
    // The cut points lie on a block line, in both blocks at the same spot.
    for b in blocks.values() {
        for (lv, &gv) in b.info.vertices.iter().enumerate() {
            if gv != CUT_POINT {
                continue;
            }
            let p = b.graph.vertices[lv];
            assert!(p[0] == 0.0 || p[1] == 0.0, "{p:?}");
            assert!(b.graph.boundary_vertices.contains(&VertexId(lv as u32)));
            let twins = blocks
                .values()
                .flat_map(|o| o.graph.vertices.iter())
                .filter(|q| **q == p)
                .count();
            assert!(twins >= 2, "{p:?}");
        }
        // Pieces carry the cut marker in their stable ids.
        for (le, &(ge, k, n)) in b.info.edges.iter().enumerate() {
            let e = &b.graph.edges[le];
            if n > 1 {
                assert_eq!(e.id, piece_id(g.edges[ge as usize].id, k));
                assert!(e.boundary);
                // The profile every 5 m with the last sample at the end.
                let len = e.length_m();
                assert_eq!(e.profile.len(), (len / 5.0).ceil() as usize + 1, "{len}");
            } else {
                assert_eq!(e.id, g.edges[ge as usize].id);
            }
        }
    }
    // The diagonal through the corner is cut into three (it touches the
    // corner's line twice), the east-west road into two.
    let pieces_of = |id: u64| {
        blocks
            .values()
            .flat_map(|b| b.info.edges.iter())
            .filter(|(ge, _, _)| g.edges[*ge as usize].id == EdgeId(id))
            .count()
    };
    assert_eq!(pieces_of(2), 2);
    assert_eq!(pieces_of(3), 2);
    assert!(pieces_of(4) >= 2);
    assert_eq!(pieces_of(5), 1);
    // Ids stable across cuts, unique within the cut.
    let again = cut_graph(&g, &f);
    assert_eq!(again, blocks);
    let mut ids = BTreeSet::new();
    for b in blocks.values() {
        for e in &b.graph.edges {
            assert!(ids.insert(e.id), "{:?} twice", e.id);
        }
    }
    // All the blocks: exactly the graph (fingerprint, ids, profiles).
    let all: Vec<_> = blocks.values().collect();
    let healed = heal(&all).expect("the whole area");
    assert_eq!(healed, g);
    assert_eq!(healed.fingerprint(), g.fingerprint());
    // In another order too.
    let rev: Vec<_> = blocks.values().rev().collect();
    assert_eq!(heal(&rev).unwrap(), g);
    // Through the section's encoding.
    for b in blocks.values() {
        let mut bytes = Vec::new();
        super::cut::write_cut(&b.info, &mut bytes);
        assert_eq!(super::cut::read_cut(&bytes).unwrap(), b.info);
    }
}

#[test]
fn a_part_of_the_blocks_joins_at_the_cut_ends_and_is_ridden_across() {
    let g = roads();
    let f = frame();
    let blocks = cut_graph(&g, &f);
    // The two southern blocks (z > 0 is south): the east-west road at
    // z = −500 is in the two northern ones.
    let north: Vec<_> = blocks
        .iter()
        .filter(|(b, _)| b.n_km == 5344)
        .map(|(_, b)| b)
        .collect();
    assert_eq!(north.len(), 2);
    assert!(heal(&north).is_none(), "a part is not the whole graph");
    let joined = join_blocks(&north, Projection::Utm(f)).unwrap();
    // The road from x = −1800 runs on across x = 0 to x = 1800: one path,
    // no U-turn at the block border.
    let net = Arc::new(RoadNetwork::new(joined.clone()));
    let start = joined
        .edges
        .iter()
        .position(|e| e.points[0] == [-1800.0, -500.0])
        .unwrap();
    let mut p = RidePath::start(net, start, 10.0, true, 0.0, 0);
    for d in [1000.0, 2000.0, 3000.0, 4000.0] {
        p.extend(d, &mut |j| {
            // Straight on: the arm towards +x.
            j.default
        });
    }
    let (at, reason) = p.turnaround_ahead(0.0).unwrap();
    assert_eq!(reason, TurnReason::Boundary);
    assert!(
        at > 3000.0,
        "rides across the block border to the east end: {at}"
    );
    // The cut ends were linked: no boundary vertex left on x = 0.
    let on_line = joined
        .boundary_vertices
        .iter()
        .filter(|v| {
            let p = joined.vertices[v.0 as usize];
            p[0] == 0.0 && p[1] < 0.0
        })
        .count();
    assert_eq!(on_line, 0, "the cut ends at x = 0 were joined");
}

fn tile(key: TileKey, h: f32) -> Tile {
    let mut road = RoadStrip {
        class: RoadClass::Secondary,
        width_m: 6.0,
        points: vec![[0.0, h, 0.0], [500.0, h, 10.0]],
        surface: RoadSurface::of_class(RoadClass::Secondary),
        dress: crate::road_dress::RoadDress::of_class(RoadClass::Secondary, 6.0),
        lit: crate::lamps::RoadLit::Unknown,
        condition: crate::road_condition::RoadCondition::UNKNOWN,
    };
    if key.x == 0 {
        // Another surface than the class's: the tile's RSRF record.
        road.surface = RoadSurface::Gravel;
        road.lit = crate::lamps::RoadLit::Yes;
    }
    Tile {
        key,
        heights: (0..9).map(|i| h + i as f32).collect(),
        roads: vec![road],
    }
}

fn place(name: &str, pos: [f32; 2], id: i64) -> Place {
    Place {
        kind: PlaceKind::Village,
        rank: 5,
        pos,
        name: name.into(),
        names: Vec::new(),
        population: Some(100 * id as u32),
        capital: None,
        area: false,
        element: OsmElement::Node,
        osm_id: id,
    }
}

/// A made-up UTM package on the grid: tiles over four blocks, the roads,
/// routes, places, junction rules and strip edges.
fn package() -> WorldPackage {
    let f = frame();
    let g = roads();
    let mut tiles = BTreeMap::new();
    for x in -2..=1 {
        for z in -2..=1 {
            let k = TileKey { x, z };
            tiles.insert(k, tile(k, 100.0 + (x * 10 + z) as f32));
        }
    }
    let fp = g.fingerprint();
    let routes = vec![
        GraphRoute {
            name: "Eastward".into(),
            steps: vec![
                RouteStep::Edge {
                    id: EdgeId(1),
                    from_m: 0.0,
                    to_m: 1300.0,
                },
                RouteStep::Edge {
                    id: EdgeId(2),
                    from_m: 0.0,
                    to_m: 2000.0,
                },
            ],
            is_loop: false,
            off_road: Default::default(),
        },
        GraphRoute {
            name: "Diagonal back".into(),
            steps: vec![RouteStep::Edge {
                id: EdgeId(4),
                from_m: 3000.0,
                to_m: 100.0,
            }],
            is_loop: false,
            off_road: Default::default(),
        },
    ];
    let mut p = WorldPackage {
        name: "Fictional Grid".into(),
        origin: f.origin(),
        tile_size_m: 1000.0,
        samples: 3,
        tiles,
        graph: Some(Arc::new(g)),
        landuse: None,
        buildings: None,
        bridges: None,
        routes,
        region: Some(PackageRegion::bbox(48.2, 7.9, 48.3, 8.1)),
        time_zone: Some("Europe/Berlin".into()),
        look: Default::default(),
        obstacles: None,
        places: Some(Places::new(vec![
            place("Ada Dorf", [-900.0, -700.0], 1),
            place("Bea Weiler", [900.0, 700.0], 2),
            place("Cleo Hof", [-100.0, 300.0], 3),
        ])),
        junctions: Some(Arc::new(JunctionData {
            index: Some(Arc::new(JunctionIndex {
                flags: 1,
                fingerprint: fp,
                vertex_count: 8,
                rules: vec![
                    (1, StoredRule::Mitre),
                    (4, StoredRule::Mitre),
                    (5, StoredRule::Mitre),
                ]
                .into(),
                places: Default::default(),
            })),
            strip_edges: Some(StripEdges {
                fingerprint: fp,
                tiles: BTreeMap::from([
                    (TileKey { x: -1, z: -1 }, vec![0]),
                    (TileKey { x: 0, z: 0 }, vec![1]),
                ]),
            }),
            mini_roundabouts: Some(MiniRoundabouts {
                vertex_count: 8,
                vertices: vec![1, 5],
            }),
            wire: None,
        })),
        traffic: None,
        aero: None,
        projection: None,
    };
    p.set_projection(Projection::Utm(f));
    p
}

#[test]
fn a_package_cut_into_grid_files_reads_back_exactly() {
    let pkg = WorldPackage::from_bytes(&package().to_bytes()).unwrap();
    // The 16 km blocks with the whole numbering (`OCWBLK02`, still read):
    // the package back byte for byte. `OCWBLK03`: `keyed::*`.
    let (zone, files) =
        super::files::grid_files_as(&pkg, super::cut::BlockFormat::V2Whole).unwrap();
    assert_eq!(zone.zone, "32N");
    assert_eq!(zone.tiles.len(), 16);
    assert_eq!(zone.blocks.len(), 4);
    let by_path: BTreeMap<&str, &[u8]> = files
        .iter()
        .map(|(p, b)| (p.as_str(), b.as_slice()))
        .collect();
    // Every tile file decodes to the package's tile with all its per-tile
    // parts (here: the road looks, the strip edges, the projection).
    for t in &zone.tiles {
        let bytes = by_path[t.path.as_str()];
        assert_eq!(crate::manifest::sha256(bytes), t.sha256);
        let (head, one) = read_tile(bytes).unwrap();
        assert_eq!(head.tile.name(), t.name);
        let key = head.tile.key_in(&zone.frame().unwrap()).unwrap();
        assert_eq!(one.tiles.len(), 1);
        assert_eq!(one.tiles[&key], pkg.tiles[&key], "{}", t.name);
        assert_eq!(one.projection, pkg.projection);
        // The tile file holds no name (the index has it), and its strip
        // edges by stable id (RDGI), not by the graph's indices.
        let mut want = super::cut::tile_package(&pkg, key);
        want.name.clear();
        let stored = want
            .junctions
            .take()
            .and_then(|j| j.strip_edges.clone())
            .map(|s| s.tiles[&key].clone());
        assert_eq!(one.to_bytes()[..], want.to_bytes()[..]);
        let ids = super::files::read_strip_edge_ids(bytes).unwrap();
        assert_eq!(ids.is_some(), stored.is_some(), "{}", t.name);
        if let (Some(ids), Some(stored)) = (ids, stored) {
            let g = pkg.graph.as_ref().unwrap();
            assert_eq!(super::files::strip_edges_in(&ids, g), stored);
        }
        // The record part is the package's tile chunk.
        assert_eq!(
            &bytes[t.record.offset as usize..(t.record.offset + t.record.size) as usize],
            &crate::package::tile_record(&pkg.tiles[&key])[..]
        );
    }
    // The blocks joined with all tiles give the package back, byte for byte.
    let blocks: Vec<Vec<u8>> = zone
        .blocks
        .iter()
        .map(|b| by_path[b.path.as_str()].to_vec())
        .collect();
    for (b, bytes) in zone.blocks.iter().zip(&blocks) {
        assert_eq!(read_block(bytes).unwrap().block.name(), b.name);
    }
    let a = assemble::assemble(&zone, &blocks).unwrap();
    assert!(a.whole_graph);
    assert!(
        a.details_in_tiles,
        "OCWBLK02: the tiles carry their details"
    );
    let back = stream_all(a.package, &zone, &by_path);
    assert_eq!(back.to_bytes(), pkg.to_bytes());
    // The routes kept their order, the junction rules fit the graph.
    assert_eq!(back.routes[0].name, "Eastward");
    let j = back.junctions.as_ref().unwrap().index.as_ref().unwrap();
    assert!(j.fits(back.graph.as_ref().unwrap()));
    // The index round trip.
    let index = GridIndex {
        format: INDEX_FORMAT,
        version: "test".into(),
        source: pkg.name.clone(),
        zones: vec![zone.clone()],
    };
    assert_eq!(GridIndex::parse(&index.to_json()).unwrap(), index);
    // Each block holds its area's parts only.
    let parts = cut_package(&pkg).unwrap();
    let places: usize = parts
        .iter()
        .map(|p| p.package.places.as_ref().unwrap().places.len())
        .sum();
    assert_eq!(places, 3);
    assert!(
        parts
            .iter()
            .all(|p| p.package.places.as_ref().unwrap().places.len() <= 1)
    );
    let routes: Vec<usize> = parts.iter().map(|p| p.package.routes.len()).collect();
    assert_eq!(routes.iter().sum::<usize>(), 2);
}

/// Every tile of `zone` arrives in `sp` as the stream fetches it (the
/// index's stream part: the record with the tile's details), then the
/// package of all of them.
fn stream_all(
    mut sp: crate::package::StreamedPackage,
    zone: &super::files::ZoneEntry,
    by_path: &BTreeMap<&str, &[u8]>,
) -> WorldPackage {
    let mut tiles = Vec::new();
    for t in &zone.tiles {
        let bytes = by_path[t.path.as_str()];
        let p = t.stream.expect("a stream part");
        let chunk = &bytes[p.offset as usize..(p.offset + p.size) as usize];
        assert_eq!(crate::manifest::sha256(chunk), p.sha256);
        tiles.push(sp.arrive_tile(chunk).unwrap());
    }
    sp.package(tiles)
}

/// The fixture with the tiles' own details: land use, a house and a
/// bollard in every tile.
fn package_with_details() -> WorldPackage {
    use crate::buildings::{Building, BuildingKind, Roof};
    use crate::landuse::{LandClass, LandUse, LandUseTile};
    use crate::obstacles::{ObstacleKind, Obstacles, PointObstacle, TileObstacles};
    let mut p = package();
    let keys: Vec<TileKey> = p.tiles.keys().copied().collect();
    let mut lu = BTreeMap::new();
    let mut houses = BTreeMap::new();
    let mut obst = BTreeMap::new();
    for (i, k) in keys.iter().enumerate() {
        let (x0, z0) = (k.x as f32 * 1000.0, k.z as f32 * 1000.0);
        lu.insert(
            *k,
            LandUseTile {
                classes: (0..16)
                    .map(|c| {
                        if (c + i) % 3 == 0 {
                            LandClass::Forest
                        } else {
                            LandClass::Meadow
                        }
                    })
                    .collect(),
                water: Vec::new(),
            },
        );
        houses.insert(
            *k,
            vec![Building {
                kind: BuildingKind::House,
                outline: vec![
                    [x0 + 300.0, z0 + 300.0],
                    [x0 + 312.0, z0 + 300.0],
                    [x0 + 312.0, z0 + 310.0],
                    [x0 + 300.0, z0 + 310.0],
                ],
                holes: vec![],
                base_y: 99.0,
                eave_y: 106.0 + i as f32,
                roof: Roof::Flat,
                tags: Default::default(),
                parts: Default::default(),
            }],
        );
        obst.insert(
            *k,
            TileObstacles {
                points: vec![PointObstacle {
                    kind: ObstacleKind::Bollard,
                    flags: 0,
                    pos: [x0 + 600.0, z0 + 650.0],
                    angle: 0.0,
                    width_m: 0.0,
                    height_m: 1.0,
                }],
                lines: Vec::new(),
                trees: Vec::new(),
            },
        );
    }
    p.landuse = Some(LandUse {
        cells: 4,
        tiles: lu,
    });
    p.buildings = Some(houses);
    p.obstacles = Some(Obstacles {
        tree_side: 125,
        tiles: obst,
    });
    WorldPackage::from_bytes(&p.to_bytes()).unwrap()
}

/// Spec 4.7.4 Q11 (a): a graph block keeps the road network, junction
/// rules, places and routes – nothing of a single tile; the tiles' details
/// are only in their tile files, and a block is smaller than one of S-3a's
/// transition that carried them.
#[test]
fn a_block_holds_no_tile_details() {
    use super::cut::cut_package_with_details;
    use super::files::write_block;
    let pkg = package_with_details();
    let parts = cut_package(&pkg).unwrap();
    for p in &parts {
        let b = &p.package;
        assert!(b.tiles.is_empty(), "{}", p.block.name());
        assert!(b.landuse.is_none() && b.buildings.is_none() && b.obstacles.is_none());
        assert!(b.look.seasons.is_none() && b.look.forest.is_none() && b.look.roofs.is_none());
        assert!(
            b.junctions.as_ref().is_none_or(|j| j.strip_edges.is_none()),
            "no strip edges: they are in the tiles (RDGI)"
        );
        assert!(!p.details);
        assert!(p.tiles > 0);
        let bytes = write_block(p).unwrap();
        assert!(bytes.starts_with(super::files::BLOCK_MAGIC));
        let f = read_block(&bytes).unwrap();
        assert!(!f.details);
    }
    // The road network, its rules, places and routes are all there.
    let rules: usize = parts
        .iter()
        .filter_map(|p| p.package.junctions.as_ref()?.index.as_ref())
        .map(|i| i.rules.len())
        .sum();
    assert_eq!(rules, 3);
    assert_eq!(
        parts.iter().map(|p| p.package.routes.len()).sum::<usize>(),
        2
    );
    // Smaller than the blocks with the details.
    let thin: usize = parts.iter().map(|p| write_block(p).unwrap().len()).sum();
    let fat_parts = cut_package_with_details(&pkg).unwrap();
    let fat: usize = fat_parts
        .iter()
        .map(|p| write_block(p).unwrap().len())
        .sum();
    assert!(thin < fat, "{thin} < {fat}");
    assert!(
        fat_parts
            .iter()
            .all(|p| p.details && !p.package.tiles.is_empty())
    );
}

/// Spec 4.7.4 Q11 (a): a tile decoded with its details – the stream's
/// chunk (record and sections) brings the tile's land use, building,
/// obstacles and strip edges into the base while the tile is there, and
/// they go with it.
#[test]
fn a_tile_streams_with_its_details() {
    let pkg = package_with_details();
    let (zone, files) = grid_files(&pkg).unwrap();
    let by_path: BTreeMap<&str, &[u8]> = files
        .iter()
        .map(|(p, b)| (p.as_str(), b.as_slice()))
        .collect();
    let blocks: Vec<Vec<u8>> = zone
        .blocks
        .iter()
        .map(|b| by_path[b.path.as_str()].to_vec())
        .collect();
    let a = assemble::assemble(&zone, &blocks).unwrap();
    let mut sp = a.package;
    assert!(sp.carries_tile_details());
    // The base: no details before any tile came.
    assert!(sp.base().buildings.is_none() && sp.land_use().is_none());
    let frame = zone.frame().unwrap();
    let chunk = |key: TileKey| -> Vec<u8> {
        let t = zone
            .tiles
            .iter()
            .find(|t| GridTile::parse(&t.name).unwrap().key_in(&frame) == Some(key))
            .unwrap();
        let p = t.stream.unwrap();
        by_path[t.path.as_str()][p.offset as usize..(p.offset + p.size) as usize].to_vec()
    };
    let k = TileKey { x: 0, z: 0 };
    // `read_tile` decodes the tile with its road looks and keeps nothing.
    let t = sp.read_tile(&chunk(k)).unwrap();
    assert_eq!(t, pkg.tiles[&k]);
    assert!(sp.base().buildings.is_none());
    // `arrive_tile` keeps its details.
    let t = sp.arrive_tile(&chunk(k)).unwrap();
    assert_eq!(t, pkg.tiles[&k]);
    let one = sp.package([t.clone()]);
    assert_eq!(
        one.buildings.as_ref().unwrap()[&k],
        pkg.buildings.as_ref().unwrap()[&k]
    );
    assert_eq!(
        one.landuse.as_ref().unwrap().tiles[&k],
        pkg.landuse.as_ref().unwrap().tiles[&k]
    );
    assert_eq!(
        one.obstacles.as_ref().unwrap().tiles[&k],
        pkg.obstacles.as_ref().unwrap().tiles[&k]
    );
    // Its strip edges, resolved against the joined graph: the package's
    // edges, or their pieces where an 8 km line cuts them (spec 4.7.5 E1).
    let g = one.graph.as_ref().unwrap();
    let j = one.junctions.as_ref().unwrap();
    let want = pkg.junctions.as_ref().unwrap();
    let got = &j.strip_edges_for(g).unwrap().tiles[&k];
    let want = &want.strip_edges.as_ref().unwrap().tiles[&k];
    assert_eq!(got.len(), want.len());
    let pg = pkg.graph.as_ref().unwrap();
    for (&a, &b) in got.iter().zip(want) {
        let (ga, pb) = (&g.edges[a as usize], &pg.edges[b as usize]);
        assert!(
            ga.id == pb.id || (0..8).any(|n| piece_id(pb.id, n) == ga.id),
            "strip edge {:?} for {:?}",
            ga.id,
            pb.id
        );
    }
    // The neighbour's details are not there until it comes.
    let n = TileKey { x: 1, z: 0 };
    assert!(!one.buildings.as_ref().unwrap().contains_key(&n));
    sp.arrive_tile(&chunk(n)).unwrap();
    // Arriving twice keeps one copy.
    sp.arrive_tile(&chunk(n)).unwrap();
    assert_eq!(sp.land_use().unwrap().len(), 2);
    // Dropped with the tile.
    sp.drop_tile_details(k);
    let after = sp.package([t]);
    assert!(!after.buildings.as_ref().unwrap().contains_key(&k));
    assert!(!after.landuse.as_ref().unwrap().tiles.contains_key(&k));
    let strips = sp.base().junctions.as_ref().unwrap();
    assert!(!strips.strip_edges.as_ref().unwrap().tiles.contains_key(&k));
    assert_eq!(sp.land_use().unwrap().len(), 1);
    // The far level's details: the land use of every tile, no buildings.
    let mut far = sp.clone();
    for t in &zone.tiles {
        let key = GridTile::parse(&t.name).unwrap().key_in(&frame).unwrap();
        far.add_far_details(&chunk(key)).unwrap();
    }
    assert_eq!(far.land_use().unwrap().len(), pkg.tiles.len());
    assert_eq!(
        far.base().buildings.as_ref().map_or(0, |b| b.len()),
        sp.base().buildings.as_ref().map_or(0, |b| b.len())
    );
}

/// Spec 4.7.4 Q11: a version cut before (`OCWBLK01` blocks carrying the
/// tiles' details, tile entries without the stream part) still loads –
/// the details come from its blocks as before; a zone mixing both kinds
/// of block is refused with a message.
#[test]
fn an_older_grid_with_details_in_its_blocks_still_loads() {
    use super::cut::cut_package_with_details;
    use super::files::{block_entry, write_block};
    let pkg = package_with_details();
    let (mut zone, files) = grid_files(&pkg).unwrap();
    let by_path: BTreeMap<&str, &[u8]> = files
        .iter()
        .map(|(p, b)| (p.as_str(), b.as_slice()))
        .collect();
    // The older version: fat blocks, no stream parts in the index.
    let fat = cut_package_with_details(&pkg).unwrap();
    let fat_bytes: Vec<Vec<u8>> = fat.iter().map(|p| write_block(p).unwrap()).collect();
    assert!(
        fat_bytes
            .iter()
            .all(|b| b.starts_with(super::files::BLOCK_MAGIC_V1))
    );
    let mut old = zone.clone();
    old.blocks = fat
        .iter()
        .zip(&fat_bytes)
        .map(|(p, b)| block_entry(p, b))
        .collect();
    for t in &mut old.tiles {
        t.stream = None;
    }
    let a = assemble::assemble(&old, &fat_bytes).unwrap();
    assert!(!a.details_in_tiles);
    assert!(!a.package.carries_tile_details());
    let back = a.package.package(pkg.tiles.values().cloned());
    assert_eq!(back.to_bytes(), pkg.to_bytes());
    // The records alone are the chunks then (no details after them).
    let t = &old.tiles[0];
    let file = by_path[t.path.as_str()];
    let rec = &file[t.record.offset as usize..(t.record.offset + t.record.size) as usize];
    a.package.read_tile(rec).unwrap();
    // Mixed: refused.
    let thin: Vec<Vec<u8>> = zone
        .blocks
        .iter()
        .map(|b| by_path[b.path.as_str()].to_vec())
        .collect();
    let mut mixed = fat_bytes.clone();
    mixed[0] = thin[0].clone();
    let e = assemble::assemble(&zone, &mixed).err().unwrap();
    assert!(e.contains("cut the version again"), "{e}");
    // Thin blocks with an index without stream parts: refused.
    for t in &mut zone.tiles {
        t.stream = None;
    }
    let e = assemble::assemble(&zone, &thin).err().unwrap();
    assert!(e.contains("no stream part"), "{e}");
}

/// The fixture package with a road added far from tile (0, 0) – at the
/// front of the edge list, so every edge index moves and the graph's
/// fingerprint changes – and its strip edges stored for the new graph.
fn package_with_a_new_road() -> WorldPackage {
    let mut p = package();
    let mut g = (**p.graph.as_ref().unwrap()).clone();
    let n = g.vertices.len() as u32;
    g.vertices.push([-1900.0, 1800.0]);
    g.vertices.push([-1700.0, 1900.0]);
    g.edges.insert(
        0,
        edge(9, n, n + 1, vec![[-1900.0, 1800.0], [-1700.0, 1900.0]]),
    );
    let fp = g.fingerprint();
    let mut j = (**p.junctions.as_ref().unwrap()).clone();
    j.strip_edges = Some(StripEdges {
        fingerprint: fp,
        tiles: BTreeMap::from([
            (TileKey { x: -1, z: -1 }, vec![1]),
            (TileKey { x: 0, z: 0 }, vec![2]),
        ]),
    });
    j.index = None;
    j.mini_roundabouts = None;
    p.junctions = Some(Arc::new(j));
    p.graph = Some(Arc::new(g));
    WorldPackage::from_bytes(&p.to_bytes()).unwrap()
}

#[test]
fn a_tile_file_does_not_change_with_a_road_far_away() {
    // Spec 4.7.4 S-3d: the tile files hold nothing of the whole graph (the
    // strip edges by stable id), so a road edit elsewhere keeps their hash.
    let a = WorldPackage::from_bytes(&package().to_bytes()).unwrap();
    let b = package_with_a_new_road();
    assert_ne!(
        a.graph.as_ref().unwrap().fingerprint(),
        b.graph.as_ref().unwrap().fingerprint()
    );
    let (za, fa) = grid_files(&a).unwrap();
    let (zb, fb) = grid_files(&b).unwrap();
    assert_eq!(za.tiles, zb.tiles, "every tile file the same");
    let files =
        |f: &[(String, Vec<u8>)]| -> BTreeMap<String, Vec<u8>> { f.iter().cloned().collect() };
    let (fa, fb) = (files(&fa), files(&fb));
    for t in &zb.tiles {
        assert_eq!(fa[&t.path], fb[&t.path], "{}", t.name);
    }
    // The strip edges still find their edges in the new graph.
    let k = zb
        .tiles
        .iter()
        .find(|t| t.name.ends_with("/448/5343"))
        .unwrap();
    let ids = super::files::read_strip_edge_ids(&fb[&k.path])
        .unwrap()
        .unwrap();
    // (Edge 2, or its piece in the tile's 8 km block: spec 4.7.5 E1.)
    let e2 = b.graph.as_ref().unwrap().edges[2].id;
    assert_eq!(ids.len(), 1);
    assert!(
        ids[0] == e2.0 || (0..8).any(|n| piece_id(e2, n).0 == ids[0]),
        "{ids:?}"
    );
    // The blocks (`OCWBLK03`, spec 4.7.5 E1) change only where the road
    // was added: `keyed::a_road_changed_in_one_block_changes_that_block_alone`.
    assert_ne!(za.blocks, zb.blocks);
}

#[test]
fn an_update_cuts_only_the_dirty_tiles_and_keeps_the_rest() {
    use super::files::grid_files_update;
    let a = WorldPackage::from_bytes(&package().to_bytes()).unwrap();
    let (prev, _) = grid_files(&a).unwrap();
    // The new build: one tile's ground raised.
    let mut b = package_with_a_new_road();
    let key = TileKey { x: 1, z: 1 };
    for h in &mut b.tiles.get_mut(&key).unwrap().heights {
        *h += 2.0;
    }
    let frame = super::cut::grid_frame(&b).unwrap();
    let dirty = BTreeSet::from([GridTile::of_key(&frame, key).unwrap()]);
    let all_blocks: BTreeSet<GridBlock> = prev
        .blocks
        .iter()
        .map(|x| GridBlock::parse(&x.name).unwrap())
        .collect();
    let (zone, cut, kept) = grid_files_update(&b, &prev, &dirty).unwrap();
    assert_eq!(cut.len(), 1 + all_blocks.len(), "one tile and the blocks");
    assert_eq!(kept.len(), prev.tiles.len() - 1);
    // The incremental version equals a full cut of the new build.
    let (full, _) = grid_files(&b).unwrap();
    assert_eq!(zone, full);
    // A dirty set that misses the changed tile keeps its old file: the
    // full cut tells (what `grid-update --verify` checks).
    let (zone, _, _) = grid_files_update(&b, &prev, &BTreeSet::new()).unwrap();
    let differ: Vec<&str> = zone
        .tiles
        .iter()
        .zip(&full.tiles)
        .filter(|(x, y)| x.sha256 != y.sha256)
        .map(|(x, _)| x.name.as_str())
        .collect();
    assert_eq!(
        differ,
        [GridTile::of_key(&frame, key).unwrap().name().as_str()]
    );
    // Another header (here: another name) is refused.
    let mut c = b.clone();
    c.name = "Another Grid".into();
    assert!(grid_files_update(&c, &prev, &dirty).is_err());
}

/// Spec 4.7.4 Q11: an update from a version cut before (blocks with the
/// tiles' details, tile entries without the stream part) cuts every block
/// and tile again – the new version is a full cut of the new build, and an
/// unchanged tile's file keeps its bytes.
#[test]
fn an_update_from_a_version_before_q11_cuts_everything_again() {
    use super::files::grid_files_update;
    let pkg = package_with_details();
    let (full, files) = grid_files(&pkg).unwrap();
    let mut prev = full.clone();
    for t in &mut prev.tiles {
        t.stream = None;
    }
    let (zone, cut, kept) = grid_files_update(&pkg, &prev, &BTreeSet::new()).unwrap();
    // Every tile entry anew; the blocks (their bytes unchanged) kept.
    assert_eq!(
        kept.len(),
        full.blocks.len(),
        "only the blocks kept: {kept:?}"
    );
    assert_eq!(cut.len(), full.tiles.len());
    assert_eq!(zone, full);
    assert!(zone.tiles.iter().all(|t| t.stream.is_some()));
    let before: BTreeMap<&String, &Vec<u8>> = files.iter().map(|(p, b)| (p, b)).collect();
    for (path, bytes) in &cut {
        if path.ends_with(".ocwtile") {
            assert_eq!(before[path], bytes, "{path}: the tile file keeps its bytes");
        }
    }
    // From a version cut with Q11 nothing undirty is cut.
    let (_, cut, kept) = grid_files_update(&pkg, &full, &BTreeSet::new()).unwrap();
    assert!(cut.is_empty());
    assert_eq!(kept.len(), full.tiles.len() + full.blocks.len());
}

#[test]
fn a_local_package_is_not_cut() {
    let mut pkg = package();
    pkg.projection = None;
    let e = cut_package(&pkg).unwrap_err();
    assert!(e.contains("local rule"), "{e}");
}

#[test]
fn damaged_or_foreign_files_are_refused() {
    let pkg = WorldPackage::from_bytes(&package().to_bytes()).unwrap();
    let (zone, files) = grid_files(&pkg).unwrap();
    let t = &zone.tiles[0];
    let mut bytes = files.iter().find(|(p, _)| *p == t.path).unwrap().1.clone();
    let at = t.record.offset as usize + 10;
    bytes[at] ^= 0xff;
    let e = read_tile(&bytes).unwrap_err();
    assert!(e.contains("SHA-256"), "{e}");
    assert!(
        read_tile(b"OCWTILE9........")
            .unwrap_err()
            .contains("update")
    );
    assert!(
        read_block(b"OCWBLK07........")
            .unwrap_err()
            .contains("update")
    );
    assert!(read_block(b"something else..").is_err());
    let mut j = GridIndex {
        format: 2,
        version: "x".into(),
        source: "y".into(),
        zones: vec![],
    }
    .to_json();
    assert!(GridIndex::parse(&j).unwrap_err().contains("update"));
    j.clear();
    assert!(GridIndex::parse("{").is_err());
}

// Spec 4.7.4 S-3c: the signed root and block manifests.
mod keyed;
mod tunnel_sections;
// Spec 4.7.5 E2: dropping blocks behind the rider.
mod drop;
mod refit;
mod root_manifests;
// Spec 4.7.5 E4b: the earth root.
mod earth;

/// The fixture with traffic rules on every edge, a signal, two bus stops
/// and a bus line, as a whole region's package.
fn region_package() -> WorldPackage {
    use crate::traffic::{
        Applies, BusRoute, BusStop, ControlKind, Country, EdgeRules, NodeControl, Side, TrafficData,
    };
    let mut p = package_with_details();
    let g = p.graph.clone().unwrap();
    let mut t = TrafficData {
        country: Country::De,
        edges: g
            .edges
            .iter()
            .map(|e| (e.id, EdgeRules::implied(e.class, Country::De, false)))
            .collect(),
        controls: vec![NodeControl {
            edge: EdgeId(2),
            along_m: 10.0,
            kind: ControlKind::Signals,
            applies: Applies::Both,
            at_junction: false,
            osm_node: 7,
        }],
        stops: vec![
            BusStop {
                osm_node: 11,
                pos: [-600.0, -450.0],
                name: "Ada Platz".into(),
                edge: Some(EdgeId(1)),
                along_m: 1200.0,
                side: Side::Right,
            },
            BusStop {
                osm_node: 12,
                pos: [700.0, -450.0],
                name: "Bea Halt".into(),
                edge: Some(EdgeId(2)),
                along_m: 1200.0,
                side: Side::Left,
            },
        ],
        bus_routes: vec![BusRoute {
            osm_relation: 99,
            reference: "1".into(),
            name: "Line 1".into(),
            legs: vec![(EdgeId(1), true), (EdgeId(2), true)],
            stops: vec![0, 1],
        }],
        parking: Vec::new(),
        blocks: Default::default(),
    };
    t.sort();
    p.traffic = Some(Arc::new(t));
    WorldPackage::from_bytes(&p.to_bytes()).unwrap()
}

/// A piece of `whole` as `package --roads FILE --bbox PIECE` builds it:
/// its own tiles (`own`) and one tile around them, the margin tiles made
/// differently (they are built without their own margin), and the
/// package-wide parts it does not own made differently too – the grid must
/// take neither.
fn piece_of(whole: &WorldPackage, name: &str, own: &dyn Fn(TileKey) -> bool) -> WorldPackage {
    let near = |k: &TileKey| {
        (-1..=1).any(|dx| {
            (-1..=1).any(|dz| {
                own(TileKey {
                    x: k.x + dx,
                    z: k.z + dz,
                })
            })
        })
    };
    let keep: BTreeSet<TileKey> = whole.tiles.keys().copied().filter(near).collect();
    let mut p = whole.cut(&keep);
    p.name = name.into();
    for (k, t) in p.tiles.iter_mut() {
        if !own(*k) {
            for h in &mut t.heights {
                *h += 0.25;
            }
        }
    }
    let owns = |q: [f32; 2]| {
        own(TileKey::containing(
            [f64::from(q[0]), f64::from(q[1])],
            1000.0,
        ))
    };
    if let Some(pl) = p.places.as_mut() {
        for x in &mut pl.places {
            if !owns(x.pos) {
                x.name.push_str(" (margin)");
            }
        }
    }
    let g = p.graph.clone().unwrap();
    if let Some(t) = p.traffic.as_mut() {
        let t = Arc::make_mut(t);
        for e in &g.edges {
            let (a, b) = (g.vertices[e.from.0 as usize], g.vertices[e.to.0 as usize]);
            let mid = [(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0];
            if !own(TileKey::containing(mid, 1000.0))
                && let Some(r) = t.edges.get_mut(&e.id)
            {
                r.urban = !r.urban;
            }
        }
        // A piece's own extract lists its stops in another order than the
        // whole region's.
        t.stops.reverse();
        t.bus_routes[0].stops = vec![1, 0];
    }
    WorldPackage::from_bytes(&p.to_bytes()).unwrap()
}

/// Spec 4.7.3 Q7 (C), pass 3: the grid of a region built in pieces on one
/// solved roads file is the whole region's grid, file for file and byte
/// for byte – each piece gives its own tiles, the blocks are cut once from
/// the roads file's graph and heal into exactly it, and each package-wide
/// part comes from the piece that owns it.
#[test]
fn a_region_in_pieces_gives_the_whole_regions_grid() {
    use super::cut::{BlockGraph, without_tile_details};
    use super::pieces::PieceGrid;
    let whole = region_package();
    let (want_zone, want_files) = grid_files(&whole).unwrap();
    // The roads file: the graph, junction rules, region, projection and
    // time zone, no tiles.
    let mut roads = whole.cut(&BTreeSet::new());
    without_tile_details(&mut roads);
    roads.places = None;
    roads.traffic = None;
    let west = |k: TileKey| k.x < 0;
    let east = |k: TileKey| k.x >= 0;
    let mut grid = PieceGrid::new(roads.clone(), None).unwrap();
    let mut files = Vec::new();
    for (name, own) in [
        ("Fictional Grid west", &west as &dyn Fn(TileKey) -> bool),
        ("Fictional Grid east", &east),
    ] {
        let piece = piece_of(&whole, name, own);
        assert!(piece.tiles.len() > piece.tiles.keys().filter(|k| own(**k)).count());
        let (f, report) = grid.add_piece(&piece, own).unwrap();
        assert_eq!(report.own_tiles, 8, "{name}");
        files.extend(f);
    }
    assert_eq!(grid.unowned(), [0, 0, 0, 0]);
    let (zone, blocks) = grid.finish().unwrap();
    files.extend(blocks);
    assert_eq!(zone, want_zone);
    let got: BTreeMap<String, Vec<u8>> = files.into_iter().collect();
    let want: BTreeMap<String, Vec<u8>> = want_files.into_iter().collect();
    assert_eq!(
        got.keys().collect::<Vec<_>>(),
        want.keys().collect::<Vec<_>>()
    );
    for (path, bytes) in &want {
        assert!(got[path] == *bytes, "{path} differs");
    }
    // The blocks heal into the roads file's graph (one fingerprint).
    let bgs: Vec<BlockGraph> = zone
        .blocks
        .iter()
        .map(|b| {
            let f = read_block(&got[&b.path]).unwrap();
            let mut bytes = f.header.to_vec();
            bytes.extend_from_slice(f.sections);
            let pkg = WorldPackage::from_bytes(&bytes).unwrap();
            BlockGraph {
                graph: pkg.graph.as_deref().cloned().unwrap_or_default(),
                info: f.cut,
            }
        })
        .collect();
    // The keyed blocks join into one whole graph: the roads file's roads,
    // cut at the 8 km lines (spec 4.7.5 E1).
    assert!(bgs.iter().all(|b| b.info.keyed.is_some()));
    let blocks: Vec<Vec<u8>> = zone.blocks.iter().map(|b| got[&b.path].clone()).collect();
    let a = assemble::assemble(&zone, &blocks).unwrap();
    assert!(a.whole_graph, "one graph");
    let joined = a.package.base().graph.clone().unwrap();
    let rg = roads.graph.as_deref().unwrap();
    assert!((joined.total_length_m() - rg.total_length_m()).abs() < 1e-6);
    assert!(joined.edges.len() >= rg.edges.len());
    // A tile owned by two pieces, or a piece of another graph, is refused.
    let mut grid = PieceGrid::new(roads.clone(), None).unwrap();
    let all = |_: TileKey| true;
    grid.add_piece(&piece_of(&whole, "a", &all), &all).unwrap();
    let e = grid
        .add_piece(&piece_of(&whole, "b", &west), &west)
        .unwrap_err();
    assert!(e.contains("owned by an earlier piece"), "{e}");
    let mut other = piece_of(&whole, "c", &west);
    let mut g = other.graph.as_deref().cloned().unwrap();
    g.vertices[7][0] += 1.0;
    other.graph = Some(Arc::new(g));
    let e = PieceGrid::new(roads, None)
        .unwrap()
        .add_piece(&other, &west)
        .unwrap_err();
    assert!(e.contains("is not the roads file's"), "{e}");
}

/// Spec 4.7.4 *The browser's lean grid ride*: a part of the blocks keeps
/// the whole graph's numbering beside its own, grows by appending (every
/// index made before stays) and is the whole graph's content once every
/// block is in.
#[test]
fn a_graph_part_keeps_the_whole_numbering_and_grows_by_appending() {
    use super::part::GraphPart;
    let g = roads();
    let blocks = cut_graph(&g, &frame());
    let order: Vec<_> = blocks.keys().copied().collect();
    let mut part = GraphPart::new();
    let mut before: Option<Arc<RoadGraph>> = None;
    for (n, b) in order.iter().enumerate() {
        assert!(part.add(*b, &blocks[b], None).unwrap());
        assert!(!part.add(*b, &blocks[b], None).unwrap(), "once");
        let pg = part.graph();
        let num = part.numbering();
        assert_eq!(num.fingerprint, g.fingerprint());
        // Every local vertex and edge is the whole graph's, by number.
        for (lv, p) in pg.vertices.iter().enumerate() {
            let w = num.wire_vertex(VertexId(lv as u32));
            assert_eq!(*p, g.vertices[w as usize]);
            assert_eq!(num.local_vertex(w), Some(VertexId(lv as u32)));
        }
        for (le, e) in pg.edges.iter().enumerate() {
            let w = &g.edges[num.wire_edge(le) as usize];
            assert_eq!(e.id, w.id);
            assert_eq!(e.points, w.points);
            assert_eq!(e.profile, w.profile);
            assert_eq!(num.wire_vertex(e.from), w.from.0);
            assert_eq!(num.wire_vertex(e.to), w.to.0);
            assert_eq!(num.local_edge(num.wire_edge(le)), Some(le));
        }
        // Appended: the vertices and edges of the blocks before keep
        // their places.
        if let Some(b0) = &before {
            assert_eq!(&pg.vertices[..b0.vertices.len()], &b0.vertices[..]);
            assert_eq!(&pg.edges[..b0.edges.len()], &b0.edges[..]);
        }
        // The far ends of the cut edges are boundary vertices until their
        // block comes.
        for v in part.frontier() {
            assert!(pg.boundary_vertices.contains(&v));
        }
        assert_eq!(part.is_whole(), n + 1 == order.len());
        before = Some(pg);
    }
    assert!(part.frontier().is_empty());
    let all = part.graph();
    assert_eq!(all.vertices.len(), g.vertices.len());
    assert_eq!(all.edges.len(), g.edges.len());
    let num = part.numbering();
    let ids: BTreeSet<EdgeId> = all.edges.iter().map(|e| e.id).collect();
    assert_eq!(ids, g.edges.iter().map(|e| e.id).collect());
    let boundary: BTreeSet<u32> = all
        .boundary_vertices
        .iter()
        .map(|v| num.wire_vertex(*v))
        .collect();
    assert_eq!(boundary, g.boundary_vertices.iter().map(|v| v.0).collect());
    // A block of another graph is refused.
    let mut other = roads();
    other.vertices[7][0] += 1.0;
    let foreign = cut_graph(&other, &frame());
    let mut part = GraphPart::new();
    part.add(order[0], &blocks[&order[0]], None).unwrap();
    let e = part.add(order[1], &foreign[&order[1]], None).unwrap_err();
    assert!(e.contains("another road graph"), "{e}");
}

/// The blocks' stored junction rules and mini-roundabouts follow the
/// part's numbering; a ride on a part turns at its frontier (the road
/// goes on in a block not loaded), and the network speaks the whole
/// graph's numbers on the wire.
#[test]
fn a_lean_base_grows_from_blocks_with_its_junction_rules_remapped() {
    use super::assemble::{grow_part, read_part_block};
    use super::part::GraphPart;
    let pkg = WorldPackage::from_bytes(&package().to_bytes()).unwrap();
    let whole = pkg.graph.as_deref().unwrap().clone();
    // The 16 km blocks with the whole numbering (`OCWBLK02`, still read);
    // the keyed blocks' rules by key: `keyed::junction_rules_are_stored_*`.
    let (zone, files) =
        super::files::grid_files_as(&pkg, super::cut::BlockFormat::V2Whole).unwrap();
    let by_path: BTreeMap<&str, &[u8]> = files
        .iter()
        .map(|(p, b)| (p.as_str(), b.as_slice()))
        .collect();
    let read = |i: usize| read_part_block(&zone, by_path[zone.blocks[i].path.as_str()]).unwrap();
    let mut part = GraphPart::new();
    let (base, fp) = grow_part(&zone, &mut part, None, vec![read(0)]).unwrap();
    let g = base.base().graph.clone().unwrap();
    assert_eq!(g.fingerprint(), fp);
    assert!(base.carries_tile_details());
    assert_eq!(base.head.tile_count, zone.tiles.len() as u32);
    assert!(base.base().traffic.is_none());
    let check = |base: &crate::package::StreamedPackage, part: &GraphPart| {
        let g = base.base().graph.clone().unwrap();
        let j = base.base().junctions.as_ref().unwrap();
        let ix = j.index_for(&g).expect("the remapped rules fit the part");
        let num = part.numbering();
        let wires: BTreeSet<u32> = ix
            .rules
            .iter()
            .map(|r| num.wire_vertex(VertexId(r.0)))
            .collect();
        // The records of the vertices the loaded blocks own (a frontier
        // vertex's come with its own block).
        let want: BTreeSet<u32> = [1u32, 4, 5].into_iter().filter(|w| part.owns(*w)).collect();
        assert_eq!(wires, want);
        let minis = j.mini_roundabouts_for(&g).unwrap();
        let mw: BTreeSet<u32> = minis
            .vertices
            .iter()
            .map(|v| num.wire_vertex(VertexId(*v)))
            .collect();
        let want: BTreeSet<u32> = [1u32, 5].into_iter().filter(|w| part.owns(*w)).collect();
        assert_eq!(mw, want);
    };
    check(&base, &part);
    let first = g.clone();
    let rest: Vec<_> = (1..zone.blocks.len()).map(read).collect();
    let (base, _) = grow_part(&zone, &mut part, Some(base), rest).unwrap();
    check(&base, &part);
    let g = base.base().graph.clone().unwrap();
    assert_eq!(&g.edges[..first.edges.len()], &first.edges[..]);
    assert_eq!(g.edges.len(), whole.edges.len());
    assert!(part.is_whole());
    // The network names the whole graph and speaks its vertex numbers.
    let net =
        RoadNetwork::new(g.clone()).with_wire_numbering(Some(Arc::new(part.numbering().clone())));
    assert_eq!(net.fingerprint(), whole.fingerprint());
    for v in 0..g.vertices.len() as u32 {
        let w = net.wire_vertex(VertexId(v));
        assert_eq!(net.local_vertex(w), Some(VertexId(v)));
        assert_eq!(g.vertices[v as usize], whole.vertices[w as usize]);
    }
    assert_eq!(net.local_vertex(9999), None);
}

/// Decision 2026-12-17 (spec 2.2.1): the bike signs at the ends of roads
/// closed for bikes (and of `bicycle=dismount` roads) reach the streamed
/// grid – they are in their tile's file (`OBST`), not in the graph block,
/// and come with the tile, kind and facing kept.
#[test]
fn bike_signs_stream_with_their_tiles() {
    use crate::obstacles::{ObstacleKind, Obstacles};
    let mut pkg = package();
    let g = pkg.graph.clone().unwrap();
    // The dead-end side road (index 2) closed for bikes, the road east
    // (index 1) "dismount": a sign each where they leave the junction
    // at (-500, -500); none at the dead end or the region's border.
    let mut signs = crate::bike_signs::place(&g, &[2]);
    signs.extend(crate::bike_signs::place_kind(
        &g,
        &[1],
        ObstacleKind::DismountSign,
    ));
    assert_eq!(signs.len(), 2, "{signs:?}");
    let mut o = Obstacles::new(1000.0);
    for p in &signs {
        o.add_point(*p, 1000.0);
    }
    pkg.obstacles = Some(o);
    let pkg = WorldPackage::from_bytes(&pkg.to_bytes()).unwrap();
    let (zone, files) = grid_files(&pkg).unwrap();
    let by_path: BTreeMap<&str, &[u8]> = files
        .iter()
        .map(|(p, b)| (p.as_str(), b.as_slice()))
        .collect();
    let blocks: Vec<Vec<u8>> = zone
        .blocks
        .iter()
        .map(|b| by_path[b.path.as_str()].to_vec())
        .collect();
    let a = assemble::assemble(&zone, &blocks).unwrap();
    let mut sp = a.package;
    assert!(sp.base().obstacles.is_none(), "not in the blocks");
    let frame = zone.frame().unwrap();
    let mut got = Vec::new();
    for t in &zone.tiles {
        let p = t.stream.unwrap();
        let chunk = &by_path[t.path.as_str()][p.offset as usize..(p.offset + p.size) as usize];
        let tile = sp.arrive_tile(chunk).unwrap();
        assert_eq!(
            Some(tile.key),
            GridTile::parse(&t.name).unwrap().key_in(&frame)
        );
    }
    let all = sp.package(pkg.tiles.values().cloned());
    for t in all.obstacles.as_ref().unwrap().tiles.values() {
        got.extend(t.points.iter().filter(|p| p.kind.is_bike_sign()).copied());
    }
    assert_eq!(got.len(), 2, "{got:?}");
    for s in &signs {
        let q = got
            .iter()
            .find(|q| q.kind == s.kind && (q.pos[0] - s.pos[0]).hypot(q.pos[1] - s.pos[1]) < 0.01)
            .unwrap_or_else(|| panic!("{s:?} in {got:?}"));
        let d = (q.angle - s.angle).rem_euclid(std::f32::consts::TAU);
        assert!(d.min(std::f32::consts::TAU - d) < 0.02, "{s:?} {q:?}");
    }
}

/// The globe's roads (spec 3.2.1 *Start point on the globe*): a block's
/// road graph read alone is the graph its package holds (the same edges
/// as the full read), and a file that is no block is refused.
#[test]
fn a_blocks_road_graph_reads_alone() {
    let pkg = WorldPackage::from_bytes(&package().to_bytes()).unwrap();
    let (zone, files) = grid_files(&pkg).unwrap();
    let by_path: BTreeMap<&str, &[u8]> = files
        .iter()
        .map(|(p, b)| (p.as_str(), b.as_slice()))
        .collect();
    let mut edges = 0;
    for b in &zone.blocks {
        let bytes = by_path[b.path.as_str()];
        let (block, graph) = super::files::block_graph(bytes).unwrap();
        assert_eq!(block.name(), b.name);
        let full = super::assemble::read_part_block(&zone, bytes).unwrap();
        assert_eq!(graph, full.graph.graph, "{}", b.name);
        edges += graph.edges.len();
    }
    assert!(edges > 0);
    assert!(super::files::block_graph(b"OCWTILE1 not a block").is_err());
}

/// The ground grid is data (spec 4.3 *Resolution decision*, 2026-12-18):
/// a zone cut on the 5 m grid (201 samples per side) and one on the
/// former 10 m grid (101) both read back from their tile files with their
/// own samples, and a tile of another grid than its zone's is refused.
#[test]
fn tile_files_carry_their_ground_grid() {
    for samples in [crate::grid::GRID_SAMPLES, 101] {
        let mut pkg = package();
        pkg.samples = samples;
        let n = samples as usize;
        for t in pkg.tiles.values_mut() {
            let h0 = t.heights[0];
            t.heights = (0..n * n).map(|j| h0 + (j % n) as f32 * 0.01).collect();
        }
        let pkg = WorldPackage::from_bytes(&pkg.to_bytes()).unwrap();
        let (zone, files) = grid_files(&pkg).unwrap();
        assert_eq!(zone.samples, samples);
        let by_path: BTreeMap<&str, &[u8]> = files
            .iter()
            .map(|(p, b)| (p.as_str(), b.as_slice()))
            .collect();
        for t in &zone.tiles {
            let (head, one) = read_tile(by_path[t.path.as_str()]).unwrap();
            assert_eq!((head.samples, one.samples), (samples, samples));
            let key = head.tile.key_in(&zone.frame().unwrap()).unwrap();
            assert_eq!(one.tiles[&key].heights, pkg.tiles[&key].heights);
            super::files::same_grid(&one, samples).unwrap();
            let other = if samples == 101 { 201 } else { 101 };
            let e = super::files::same_grid(&one, other).unwrap_err();
            assert!(e.contains("another grid"), "{e}");
        }
    }
}
