//! Paths stay on their terrain across a barranco (spec 4.3 *Grade limits*,
//! the Tenerife test build of 2026-12-20): the road height pipeline as the
//! world builder runs it – DEM samples, profiles ([`add_profiles`]), the
//! bridge detection ([`detect_spans`]), the junction surface plan and the
//! joint height solve ([`surface_solve`]) – on a synthetic barranco: a V
//! gully 80 m deep with 80 % sides, three paths meeting at its floor (Los
//! Batanes, Anaga), a path crossing it between two tunnel paths through
//! ridges (Arafo) and a tertiary road beside them on a tagged bridge.
//!
//! With paths free of a grade limit their reference followed the gully
//! down, the Gaussian left its floor more than 10 m above the DEM, and the
//! gap detection made a straight bridge deck of it – no data term – while
//! the solve's 1 %-per-metre change-of-grade rows (weighted far above a
//! path's own profile) smoothed the rest: the paths came out 50 m and
//! more above the gully on thin decks on tall piers.

use ocw_world::graph::{Edge, EdgeId, Oneway, PROFILE_STEP_M, RoadClass, RoadGraph, VertexId};
use ocw_worldgen::bridges::{WaterTest, detect_spans};
use ocw_worldgen::crs::Crs;
use ocw_worldgen::dem::Dem;
use ocw_worldgen::dtm::GridTile;
use ocw_worldgen::profile::add_profiles;
use ocw_worldgen::projection::Projection;
use ocw_worldgen::surface_solve::{Deck, Inputs, Options, surface_solve};

const LAT0: f64 = 28.3;
const LON0: f64 = -16.45;
/// The gully's depth (m) and the grade of its sides.
const DEPTH: f64 = 80.0;
const SIDE: f64 = 0.8;

/// The terrain at local metres (x east, z south): a gentle slope up to
/// the north, the V gully along z at x = 0 and a ridge 60 m high around
/// |x| = 600 m that the tunnel paths pass through.
fn ground(p: [f64; 2]) -> f64 {
    let [x, z] = p;
    let gully = (DEPTH - SIDE * x.abs()).max(0.0);
    let ridge = 60.0 * (-((x.abs() - 600.0) / 60.0).powi(2)).exp();
    500.0 - 0.04 * z - gully + ridge
}

fn projection() -> Projection {
    Projection::local(LAT0, LON0)
}

/// The barranco as a 5 m DTM (UTM 28, like the island's mdt05), 2.4 ×
/// 1.6 km around the roads.
fn dem() -> Dem {
    let proj = projection();
    let utm = Crs::UtmNorth(28);
    let c = utm.forward(LAT0, LON0);
    let tile = 500.0;
    let (e0, n0) = (
        (c[0] / tile).floor() * tile - 1500.0,
        (c[1] / tile).floor() * tile + 1000.0,
    );
    let mut dem = Dem::from_hgt(Vec::new());
    for ti in 0..6 {
        for tj in 0..4 {
            let (x0, y0) = (e0 + f64::from(ti) * tile, n0 - f64::from(tj) * tile);
            let n = 100usize;
            let mut data = Vec::with_capacity(n * n);
            for j in 0..n {
                for i in 0..n {
                    let (lat, lon) =
                        utm.inverse(x0 + (i as f64 + 0.5) * 5.0, y0 - (j as f64 + 0.5) * 5.0);
                    data.push(ground(proj.project(lat, lon)) as f32);
                }
            }
            dem.add_grid(GridTile {
                crs: utm,
                cell: 5.0,
                x0,
                y0,
                nx: n,
                ny: n,
                data,
            })
            .unwrap();
        }
    }
    dem.finish();
    dem
}

fn edge(id: u64, from: u32, to: u32, a: [f64; 2], b: [f64; 2], class: RoadClass) -> Edge {
    Edge {
        id: EdgeId(id),
        from: VertexId(from),
        to: VertexId(to),
        points: vec![a, b],
        class,
        name: None,
        width_m: if class == RoadClass::Tertiary {
            6.0
        } else {
            2.0
        },
        bridge: false,
        tunnel: false,
        dead_end_m: None,
        boundary: false,
        oneway: Oneway::No,
        bike: Default::default(),
        osm_way: id as i64,
        profile: Vec::new(),
    }
}

/// The barranco's roads:
/// - 0, 1, 4: three paths meeting at the gully floor (vertex 1) – from the
///   west, to the east (up the eastern ridge's 45 % flank to a tunnel path,
///   2, 230.3 m long – a last interval of 0.3 m, like the canal tunnels of
///   Teno – and a path beyond, 3) and up the floor to the north;
/// - 5, 6, 7: a tertiary road 120 m south crossing the gully on a tagged
///   bridge (6);
/// - 8, 9, 10: a path 250 m north crossing the gully in one edge (8)
///   between two tunnel paths through the ridges (9, 10).
fn barranco() -> RoadGraph {
    let v = vec![
        [-500.0, 0.0],    // 0
        [0.0, 0.0],       // 1: the floor junction
        [520.0, 0.0],     // 2: the portal on the ridge's 45 % flank
        [750.3, 0.0],     // 3: 230.3 m on (a last interval of 0.3 m)
        [900.0, 0.0],     // 4
        [0.0, -200.0],    // 5
        [-500.0, 120.0],  // 6
        [-130.0, 120.0],  // 7
        [130.0, 120.0],   // 8
        [500.0, 120.0],   // 9
        [-750.0, -250.0], // 10
        [-450.0, -250.0], // 11
        [450.0, -250.0],  // 12
        [750.0, -250.0],  // 13
    ];
    let mut edges = vec![
        edge(1, 0, 1, v[0], v[1], RoadClass::Path),
        edge(2, 1, 2, v[1], v[2], RoadClass::Path),
        edge(3, 2, 3, v[2], v[3], RoadClass::Path),
        edge(4, 3, 4, v[3], v[4], RoadClass::Path),
        edge(5, 1, 5, v[1], v[5], RoadClass::Path),
        edge(6, 6, 7, v[6], v[7], RoadClass::Tertiary),
        edge(7, 7, 8, v[7], v[8], RoadClass::Tertiary),
        edge(8, 8, 9, v[8], v[9], RoadClass::Tertiary),
        edge(9, 11, 12, v[11], v[12], RoadClass::Path),
        edge(10, 10, 11, v[10], v[11], RoadClass::Path),
        edge(11, 12, 13, v[12], v[13], RoadClass::Path),
    ];
    edges[2].tunnel = true;
    edges[6].bridge = true;
    edges[9].tunnel = true;
    edges[10].tunnel = true;
    RoadGraph {
        vertices: v,
        edges,
        boundary_vertices: Default::default(),
    }
}

/// The paths' and the road's surface edges (no bridge, no tunnel).
const SURFACE_PATHS: [usize; 4] = [0, 1, 4, 8];

/// The pipeline: profiles, bridge detection, plan, solve. Returns the
/// graph, the profiles before the solve (each road's own profile) and the
/// detected spans.
fn built() -> (RoadGraph, Vec<Vec<f64>>, Vec<Deck>) {
    let mut g = barranco();
    add_profiles(&mut g, &dem(), &projection());
    let own: Vec<Vec<f64>> = g.edges.iter().map(|e| e.profile.clone()).collect();
    let water = WaterTest::new(&[], &[], &[]);
    let spans = detect_spans(&g, &water, &|p| Some(ground(p)));
    let decks: Vec<Deck> = spans
        .iter()
        .map(|s| Deck {
            edge: s.edge,
            from_m: s.from_m,
            to_m: s.to_m,
        })
        .collect();
    let plan = ocw_worldgen::surface_plan::of_graph(&g);
    let st = surface_solve(
        &mut g,
        &Inputs {
            plan: Some(&plan),
            decks: &decks,
            ..Default::default()
        },
        &Options::default(),
    );
    assert!(st.blocks.iter().all(|b| b.solved), "{}", st.summary());
    (g, own, decks)
}

fn at(e: &Edge, i: usize) -> [f64; 2] {
    let len = e.length_m();
    let s = (i as f64 * PROFILE_STEP_M).min(len) / len;
    let (a, b) = (e.points[0], e.points[1]);
    [a[0] + (b[0] - a[0]) * s, a[1] + (b[1] - a[1]) * s]
}

#[test]
fn paths_across_a_barranco_stay_on_their_terrain() {
    let (g, own, decks) = built();
    for &e in &SURFACE_PATHS {
        let edge = &g.edges[e];
        // Within 3 m of its own profile everywhere (the junction surface at
        // the floor and the change-of-grade rows move it a little) …
        let moved = edge
            .profile
            .iter()
            .zip(&own[e])
            .map(|(a, b)| a - b)
            .fold(0.0f64, |m, x| if x.abs() > m.abs() { x } else { m });
        assert!(
            moved.abs() < 3.0,
            "path {e} moved {moved:+.1} m from its own profile"
        );
        // … and so near the terrain: the Gaussian's few metres on the
        // slopes, at most its lift at the 80 % floor (about 0.8 × 30 m ×
        // 0.8 = 19 m) – never 50 m over the gully.
        for (i, h) in edge.profile.iter().enumerate() {
            let off = h - ground(at(edge, i));
            assert!(
                off.abs() < 25.0,
                "path {e} {off:+.1} m off its terrain at {:.0} m",
                i as f64 * PROFILE_STEP_M
            );
        }
    }
    // No path gets a bridge deck from a gap under its own profile: the
    // Gaussian's lift at a gully floor is no bridge.
    for d in &decks {
        assert_ne!(
            g.edges[d.edge].class,
            RoadClass::Path,
            "a detected deck on path {}: {:.0} – {:.0} m",
            d.edge,
            d.from_m,
            d.to_m
        );
    }
    // The tunnel paths stay inside the ridges they pass through, and in
    // one piece to their ends: no step to the end vertex (the short last
    // interval has no curvature row; the grade row ties it).
    for e in [2usize, 9, 10] {
        let edge = &g.edges[e];
        let len = edge.length_m();
        for i in 0..edge.profile.len() - 1 {
            let d = ((i + 1) as f64 * PROFILE_STEP_M).min(len) - i as f64 * PROFILE_STEP_M;
            let step = (edge.profile[i + 1] - edge.profile[i]).abs();
            assert!(
                step <= 0.5 * d + 0.05,
                "tunnel {e} steps {step:.1} m over {d:.1} m at {:.0} m",
                i as f64 * PROFILE_STEP_M
            );
        }
        let mid = edge.profile.len() / 2;
        let below = ground(at(edge, mid)) - edge.profile[mid];
        assert!(
            below > 20.0,
            "tunnel {e} only {below:.1} m under the ridge"
        );
    }
    // The tertiary's tagged bridge still crosses the gully high up: a
    // grade-limited road keeps its bridge.
    let bridge = &g.edges[6];
    let mid = bridge.profile.len() / 2;
    assert!(bridge.profile[mid] - ground(at(bridge, mid)) > 40.0);
}
