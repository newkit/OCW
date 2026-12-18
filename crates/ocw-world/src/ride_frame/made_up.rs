//! A made-up world across the UTM zone seam at 12 E (32N / 33N; spec
//! 4.7.5 E3): one road along 47.5 N from 8 km west of the meridian to
//! 8 km east of it, cut at the meridian (one boundary vertex on it, every
//! edge in one zone), the west half a package in 32N, the east half one in
//! 33N, joined as a [`WorldSet`] through the rotated frame. Test data for
//! the ride frame's rebase in this crate and in the apps' and server's
//! tests; never a real place (the names are made up).

use std::collections::BTreeMap;
use std::sync::Arc;

use crate::geo::{Projection, UtmFrame, UtmZone};
use crate::graph::{Edge, EdgeId, Oneway, RoadClass, RoadGraph, VertexId};
use crate::package::{Tile, TileKey, WorldPackage};
use crate::region::PackageRegion;
use crate::world_set::WorldSet;

/// A graph of straight edges between vertex positions (x, z).
fn graph(vertices: &[[f64; 2]], edges: &[(u32, u32)]) -> RoadGraph {
    RoadGraph {
        vertices: vertices.to_vec(),
        edges: edges
            .iter()
            .map(|&(a, b)| Edge {
                id: EdgeId(0),
                from: VertexId(a),
                to: VertexId(b),
                points: vec![vertices[a as usize], vertices[b as usize]],
                class: RoadClass::Secondary,
                name: Some("Ada-Landstrasse".into()),
                width_m: 6.0,
                bridge: false,
                tunnel: false,
                dead_end_m: None,
                boundary: false,
                oneway: Oneway::No,
                osm_way: 0,
                profile: Vec::new(),
                bike: Default::default(),
            })
            .collect(),
        boundary_vertices: Default::default(),
    }
}

pub const LAT: f64 = 47.5;
pub const SEAM: f64 = 12.0;
/// The road runs this far (m) on each side of the seam.
pub const HALF_M: f64 = 8000.0;

pub fn zone(n: u8) -> UtmZone {
    UtmZone::new(n, false).unwrap()
}

pub fn west_proj() -> Projection {
    Projection::Utm(UtmFrame::around_in(zone(32), LAT, SEAM - 0.05))
}

pub fn east_proj() -> Projection {
    Projection::Utm(UtmFrame::around_in(zone(33), LAT, SEAM + 0.05))
}

/// Metres east of the seam along the parallel → longitude.
pub fn lon_at(east_m: f64) -> f64 {
    SEAM + east_m / (crate::geo::prime_vertical_radius(LAT) * LAT.to_radians().cos()) * 180.0
        / std::f64::consts::PI
}

/// Tiles of `proj` covering the box from `w` to `e` m east of the seam,
/// 1 km north and south.
fn tiles(proj: &Projection, w: f64, e: f64) -> BTreeMap<TileKey, Tile> {
    let size = 1000.0;
    let mut t = BTreeMap::new();
    let corners = [(w, -1500.0), (e, -1500.0), (w, 1500.0), (e, 1500.0)];
    let pts: Vec<[f64; 2]> = corners
        .iter()
        .map(|&(x, n)| proj.project(LAT + n / 111_200.0, lon_at(x)))
        .collect();
    let lo = |i: usize| pts.iter().map(|p| p[i]).fold(f64::MAX, f64::min);
    let hi = |i: usize| pts.iter().map(|p| p[i]).fold(f64::MIN, f64::max);
    for x in (lo(0) / size).floor() as i32..=(hi(0) / size).floor() as i32 {
        for z in (lo(1) / size).floor() as i32..=(hi(1) / size).floor() as i32 {
            let key = TileKey { x, z };
            t.insert(
                key,
                Tile {
                    key,
                    heights: vec![500.0; 9],
                    roads: vec![],
                },
            );
        }
    }
    t
}

fn pkg(
    name: &str,
    proj: Projection,
    region: PackageRegion,
    graph: RoadGraph,
    tiles: BTreeMap<TileKey, Tile>,
) -> Arc<WorldPackage> {
    let mut p = WorldPackage {
        name: name.into(),
        origin: proj.origin(),
        tile_size_m: 1000.0,
        samples: 3,
        tiles,
        graph: Some(graph.into()),
        landuse: None,
        buildings: None,
        bridges: None,
        routes: vec![],
        region: Some(region),
        time_zone: None,
        look: Default::default(),
        obstacles: None,
        places: None,
        junctions: None,
        traffic: None,
        aero: None,
        projection: None,
    };
    p.set_projection(proj);
    Arc::new(p)
}

/// A made-up road along 47.5 N from 8 km west of 12 E to 8 km east of it,
/// cut at the meridian (one boundary vertex on it, every edge in one
/// zone): the west half in 32N (home), the east half in 33N. Points every
/// 1 km.
pub fn seam_world() -> WorldSet {
    let road = |proj: &Projection, from: f64, to: f64| -> Vec<[f64; 2]> {
        let n = ((to - from) / 1000.0).round() as usize;
        (0..=n)
            .map(|i| proj.project(LAT, lon_at(from + (to - from) * i as f64 / n as f64)))
            .collect()
    };
    let chain = |n: usize| -> Vec<(u32, u32)> { (0..n as u32 - 1).map(|i| (i, i + 1)).collect() };
    let (wp, ep) = (west_proj(), east_proj());
    let wv = road(&wp, -HALF_M, 0.0);
    let mut a = graph(&wv, &chain(wv.len()));
    for (i, e) in a.edges.iter_mut().enumerate() {
        e.osm_way = 4711;
        e.id = EdgeId(1000 + i as u64);
    }
    let last = a.edges.len() - 1;
    a.edges[last].boundary = true;
    a.boundary_vertices.insert(VertexId(wv.len() as u32 - 1));
    let ev = road(&ep, 0.0, HALF_M);
    let mut b = graph(&ev, &chain(ev.len()));
    for (i, e) in b.edges.iter_mut().enumerate() {
        e.osm_way = 4711;
        e.id = EdgeId(2000 + i as u64);
    }
    b.edges[0].boundary = true;
    b.boundary_vertices.insert(VertexId(0));
    // Its east end is the edge of what is built (a region border).
    let last = b.edges.len() - 1;
    b.edges[last].boundary = true;
    b.boundary_vertices.insert(VertexId(ev.len() as u32 - 1));
    let (s, n) = (LAT - 0.02, LAT + 0.02);
    let west = pkg(
        "Made-up West 32N",
        wp,
        PackageRegion::bbox(s, lon_at(-HALF_M - 1000.0), n, SEAM),
        a,
        tiles(&wp, -HALF_M - 1000.0, 2000.0),
    );
    let east = pkg(
        "Made-up East 33N",
        ep,
        PackageRegion::bbox(s, SEAM, n, lon_at(HALF_M + 1000.0)),
        b,
        tiles(&ep, -2000.0, HALF_M + 1000.0),
    );
    let mut set = WorldSet::new("test/west-32n", west);
    assert_eq!(set.add_neighbour("test/east-33n", east), Ok(1));
    set
}
