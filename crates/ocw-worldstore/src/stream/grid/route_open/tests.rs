use super::*;
use crate::stream::cache::ready;
use crate::stream::{MemoryFetch, MemoryStore, made_up};
use ocw_world::grid::files::{GridIndex, INDEX_FILE, INDEX_FORMAT, grid_files};
use ocw_world::manifest::{TrustStore, UnsignedPolicy};

const SITE: &str = "https://files.invalid/g/v1/";

/// The made-up strip (seven blocks in a row) with "Ada's Mile" – 10 km
/// through its middle, there and back – and "Bea's Mile" near its west end.
fn site() -> (MemoryFetch, ZoneEntry) {
    let mut pkg = made_up::package(400.0, 1);
    let g = pkg.graph.clone().unwrap();
    let ride = |name: &str, edges: std::ops::Range<usize>| {
        let there = g.edges[edges.clone()].iter().map(|e| RouteStep::Edge {
            id: e.id,
            from_m: 0.0,
            to_m: e.length_m(),
        });
        let back = g.edges[edges].iter().rev().map(|e| RouteStep::Edge {
            id: e.id,
            from_m: e.length_m(),
            to_m: 0.0,
        });
        GraphRoute {
            name: name.into(),
            steps: there.chain([RouteStep::Turnaround]).chain(back).collect(),
            is_loop: false,
            off_road: Default::default(),
        }
    };
    pkg.routes = vec![ride("Bea's Mile", 2..6), ride("Ada's Mile", 50..75)];
    let (zone, files) = grid_files(&pkg).unwrap();
    let index = GridIndex {
        format: INDEX_FORMAT,
        version: "v1".into(),
        source: pkg.name.clone(),
        zones: vec![zone.clone()],
    };
    let mut all: Vec<(String, Vec<u8>)> = files
        .into_iter()
        .map(|(p, b)| (format!("{SITE}{p}"), b))
        .collect();
    all.push((format!("{SITE}{INDEX_FILE}"), index.to_json().into_bytes()));
    (MemoryFetch::with(all), zone)
}

fn open(fetch: &MemoryFetch, route: &str) -> (RouteOpened, Vec<BlockProgress>) {
    let params = IndexParams {
        trust: TrustStore::new([]),
        now_unix_s: 0,
        policy: UnsignedPolicy::Warn,
    };
    let mut seen = Vec::new();
    let o = ready(open_route(
        fetch,
        &format!("{SITE}{INDEX_FILE}"),
        &params,
        None::<&MemoryStore>,
        None,
        Some(route),
        1500.0,
        &mut |p| seen.push(p.clone()),
    ))
    .unwrap();
    (o, seen)
}

/// The phone's Tenerife ride of 2026-12-23: a route ride read all 64 graph
/// blocks. It reads those its route runs through; the route rides on them
/// as on the whole zone.
#[test]
fn a_route_ride_reads_its_routes_blocks_only() {
    let (fetch, zone) = site();
    assert!(zone.blocks.len() >= 6, "{}", zone.blocks.len());
    let (o, seen) = open(&fetch, "ada-s-mile");
    let (_, part, name) = o.lean.expect("the route's blocks");
    assert_eq!(name.as_deref(), Some("Ada's Mile"));
    let n = part.blocks().len();
    assert!((2..=3).contains(&n), "10 km run through two or three: {n}");
    let read = fetch
        .requests()
        .iter()
        .filter(|(u, _)| u.ends_with(".ocwblock"))
        .count();
    assert_eq!(read, n, "no other block fetched");
    // The loading screen's count ends full.
    let last = seen.last().unwrap();
    assert_eq!((last.done, last.done_bytes), (n, last.wanted_bytes));
    let base = o.grid.base.package.base();
    let net = |b: &ocw_world::WorldPackage| {
        ocw_world::RoadNetwork::new(b.graph.clone().unwrap()).with_package_junctions(b)
    };
    let plan = |b: &ocw_world::WorldPackage| {
        let n = net(b);
        let r = b.routes.iter().find(|r| r.name == "Ada's Mile").unwrap();
        let p = r.resolve(&n).expect("rides");
        (p.points(&n, 100.0), n.fingerprint())
    };
    let params = IndexParams {
        trust: TrustStore::new([]),
        now_unix_s: 0,
        policy: UnsignedPolicy::Warn,
    };
    let whole = ready(open_base(
        &fetch,
        &format!("{SITE}{INDEX_FILE}"),
        &params,
        None::<&MemoryStore>,
    ))
    .unwrap();
    assert_eq!(plan(base), plan(whole.base.package.base()));
}

/// A route the zone's list does not have (a library route): the whole
/// zone, as before.
#[test]
fn an_unlisted_route_reads_the_whole_zone() {
    let (fetch, zone) = site();
    let (o, seen) = open(&fetch, "strip/cleo");
    assert!(o.lean.is_none());
    assert_eq!(seen.last().unwrap().done, zone.blocks.len());
    assert_eq!(o.grid.base.package.base().routes.len(), 2);
    assert_eq!(
        listed_route(&zone, None),
        Some(
            zone.routes
                .iter()
                .position(|r| r.name == "Ada's Mile")
                .unwrap()
        )
    );
}
