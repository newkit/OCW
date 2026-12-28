//! How much a tile's build holds at once (spec 10G *Where a phone's memory
//! goes*): the browser's memory never shrinks, so the most a build ever
//! needed stays the page's size. A town's tile whose junction surfaces were
//! kept to the end took as much again for them (Liechtenstein, 2026-12-23:
//! 130 MB for one tile, 74 of them junctions).

use std::alloc::System;
use std::sync::Arc;

use ocw_heap_map::Peak;
use ocw_render::package::{TileLook, build_now, build_tile_meshes_with};
use ocw_world::graph::RoadClass;
use ocw_world::junction::JunctionSet;
use ocw_world::junction::fixtures::{self, Road};
use ocw_world::junction::section::{FLAG_SETTLED, JunctionData, JunctionIndex, strip_edges_of};
use ocw_world::package::Tile;
use ocw_world::{TileKey, WorldPackage};

#[global_allocator]
static HEAP: Peak<System> = Peak::new(System);

/// A town's streets in one tile: `N` x `N` crossings.
const N: u32 = 11;

fn town() -> WorldPackage {
    let v: Vec<[f64; 2]> = (0..N * N)
        .map(|i| [f64::from(i % N), f64::from(i / N)].map(|a| 60.0 + 85.0 * a))
        .collect();
    let mut streets = Vec::new();
    for i in 0..N * N {
        let mut street = |to: u32| {
            streets.push(Road::straight(
                &v,
                i,
                to,
                RoadClass::Residential,
                6.0,
                |_| 0.0,
            ));
        };
        if i % N + 1 < N {
            street(i + 1);
        }
        if i / N + 1 < N {
            street(i + N);
        }
    }
    let g = fixtures::graph(&v, streets);
    let key = TileKey { x: 0, z: 0 };
    let tile = Tile {
        key,
        heights: vec![0.0; 4],
        roads: fixtures::strips(&g).into_iter().map(|(_, s)| s).collect(),
    };
    let mut pkg = WorldPackage {
        name: "Town".into(),
        origin: (47.0, 9.0),
        tile_size_m: 1000.0,
        samples: 2,
        tiles: [(key, tile)].into_iter().collect(),
        graph: Some(Arc::new(g.clone())),
        landuse: None,
        buildings: None,
        bridges: None,
        routes: vec![],
        region: None,
        time_zone: None,
        look: Default::default(),
        obstacles: None,
        places: None,
        junctions: None,
        traffic: None,
        aero: None,
        projection: None,
    };
    let index = JunctionIndex::of_set(&g, &JunctionSet::new(&g), FLAG_SETTLED);
    pkg.junctions = Some(Arc::new(JunctionData {
        index: Some(Arc::new(index)),
        strip_edges: Some(strip_edges_of(&pkg, &g)),
        mini_roundabouts: None,
        wire: None,
    }));
    pkg
}

#[test]
fn a_tile_s_build_lets_the_junction_surfaces_go_before_the_rest() {
    let pkg = Arc::new(town());
    let set = ocw_world::WorldSet::new("town", pkg.clone());
    let look = TileLook::default();
    let key = TileKey { x: 0, z: 0 };
    // What is made once for the package is there before the measuring.
    drop(build_now(&set, (0, key), &look).expect("built"));
    let (tile, left, peak) = HEAP.during(|| build_now(&set, (0, key), &look).expect("built"));
    let ((whole, junctions), held, _) = HEAP.during(|| {
        let j = ocw_render::junction_mesh::work_junctions(&pkg);
        let t = build_tile_meshes_with(&pkg, key, None, &look, j.as_ref()).expect("built");
        (t, j)
    });
    assert_eq!(tile.roads.positions, whole.roads.positions);
    assert_eq!(tile.terrain.positions, whole.terrain.positions);
    assert!(junctions.is_some());
    println!("the tile {left} bytes, at most {peak}; with its junctions {held}");
    assert!(left > 0 && left < held, "{left} {held}");
    // The arrays have no room to spare: they are what the tile holds.
    for m in [&tile.roads, &tile.overlays, &tile.roads_far] {
        assert_eq!(m.positions.capacity(), m.positions.len());
        assert_eq!(m.indices.capacity(), m.indices.len());
    }
    // Making the roads needs their surfaces; nothing may need twice that.
    assert!(peak < 2 * held, "at most {peak} bytes for {left}");
}
