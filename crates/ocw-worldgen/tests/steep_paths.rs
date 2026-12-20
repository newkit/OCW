//! Paths and tracks follow their own terrain (spec 4.3 *Grade limits*,
//! decided 2026-12-20 after the Liechtenstein test build; every other class
//! may climb up to 30 %): the road height
//! pipeline as the world builder runs it – DEM samples, profiles
//! ([`add_profiles`]), the junction surface plan and the joint height solve
//! ([`surface_solve`], checkerboard blocks) – on a synthetic mountainside.
//!
//! Before, a path or track got the cycling grade limit (25 % + 1 %): one
//! falling 35 % over 2 km had its climb spread over its length, so it ran
//! tens of metres off the terrain, and a gentle track meeting it at a
//! vertex was dragged along (Malbun: a 6 % track lifted 48 m).

use ocw_world::graph::{Edge, EdgeId, Oneway, PROFILE_STEP_M, RoadClass, RoadGraph, VertexId};
use ocw_worldgen::dem::{Dem, HgtTile};
use ocw_worldgen::profile::{add_profiles, grade_limit};
use ocw_worldgen::projection::Projection;
use ocw_worldgen::surface_solve::{GRADE_ALLOWANCE, Inputs, Options, surface_solve};

const LAT0: f64 = 47.5;
const LON0: f64 = 9.5;
/// The mountainside's grade (east up) and its gentle cross fall (north).
const STEEP: f64 = 0.35;
const CROSS: f64 = 0.03;

/// The terrain at local metres (x east, z south): 35 % up to the east
/// between x = -1 km and 3 km, 3 % along z.
fn ground(p: [f64; 2]) -> f64 {
    500.0 + STEEP * p[0].clamp(-1000.0, 3000.0) - CROSS * p[1]
}

fn projection() -> Projection {
    Projection::local(LAT0, LON0)
}

/// The mountainside as an SRTM tile (N47E009; whole metres like the real
/// data).
fn dem() -> Dem {
    let proj = projection();
    let n = 3601usize;
    let mut bytes = Vec::with_capacity(n * n * 2);
    for row in 0..n {
        let lat = 48.0 - row as f64 / (n - 1) as f64;
        for col in 0..n {
            let lon = 9.0 + col as f64 / (n - 1) as f64;
            let h = ground(proj.project(lat, lon));
            bytes.extend((h.round() as i16).to_be_bytes());
        }
    }
    Dem::from_hgt(vec![HgtTile::from_bytes(47, 9, &bytes).unwrap()])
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
            2.5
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

/// The mountainside's roads:
/// - 0, 1: a path straight up the 35 % slope, 2 km, split at its middle
///   (vertex 1) where
/// - 2: a gentle track (3 %) leaves it along the contour, 1 km north;
/// - 3: a track straight up the slope, 2 km;
/// - 4: a tertiary road straight up the slope, 2 km (still limited).
fn mountainside() -> RoadGraph {
    let v = vec![
        [0.0, 0.0],
        [1000.0, 0.0],
        [2000.0, 0.0],
        [1000.0, -1000.0],
        [0.0, 1500.0],
        [2000.0, 1500.0],
        [0.0, 3000.0],
        [2000.0, 3000.0],
    ];
    let edges = vec![
        edge(1, 0, 1, v[0], v[1], RoadClass::Path),
        edge(2, 1, 2, v[1], v[2], RoadClass::Path),
        edge(3, 1, 3, v[1], v[3], RoadClass::Track),
        edge(4, 4, 5, v[4], v[5], RoadClass::Track),
        edge(5, 6, 7, v[6], v[7], RoadClass::Tertiary),
    ];
    RoadGraph {
        vertices: v,
        edges,
        boundary_vertices: Default::default(),
    }
}

/// The road height pipeline: profiles from the DEM, then the solve.
fn built() -> (RoadGraph, ocw_worldgen::surface_solve::Stats) {
    let mut g = mountainside();
    add_profiles(&mut g, &dem(), &projection());
    let plan = ocw_worldgen::surface_plan::of_graph(&g);
    let st = surface_solve(
        &mut g,
        &Inputs {
            plan: Some(&plan),
            ..Default::default()
        },
        &Options::default(),
    );
    assert!(st.blocks.iter().all(|b| b.solved), "{}", st.summary());
    (g, st)
}

/// Every sample's distance from the terrain under it (m).
fn off_terrain(e: &Edge) -> Vec<f64> {
    let len = e.length_m();
    let n = e.profile.len();
    let (a, b) = (e.points[0], e.points[1]);
    (0..n)
        .map(|i| {
            let s = (i as f64 * PROFILE_STEP_M).min(len) / len;
            let p = [a[0] + (b[0] - a[0]) * s, a[1] + (b[1] - a[1]) * s];
            e.profile[i] - ground(p)
        })
        .collect()
}

fn worst(v: &[f64]) -> f64 {
    v.iter().fold(0.0f64, |m, x| m.max(x.abs()))
}

fn mean_abs(v: &[f64]) -> f64 {
    v.iter().map(|x| x.abs()).sum::<f64>() / v.len() as f64
}

fn steepest(e: &Edge) -> f64 {
    let len = e.length_m();
    let n = e.profile.len();
    (0..n - 1)
        .map(|i| {
            let d = ((i + 1) as f64 * PROFILE_STEP_M).min(len) - i as f64 * PROFILE_STEP_M;
            ((e.profile[i + 1] - e.profile[i]) / d).abs()
        })
        .fold(0.0, f64::max)
}

#[test]
fn paths_and_tracks_have_no_grade_limit() {
    assert_eq!(grade_limit(RoadClass::Path), None);
    assert_eq!(grade_limit(RoadClass::Track), None);
    for c in [
        RoadClass::Trunk,
        RoadClass::Primary,
        RoadClass::Secondary,
        RoadClass::Tertiary,
        RoadClass::Unclassified,
        RoadClass::Residential,
        RoadClass::Cycleway,
        RoadClass::Service,
    ] {
        assert!(grade_limit(c).is_some(), "{c:?}");
    }
}

#[test]
fn steep_paths_and_tracks_follow_their_terrain_and_drag_nothing() {
    let (g, st) = built();
    // The steep path (35 % over 2 km) and the steep track stay on their
    // terrain: within a metre and a half more than 250 m from their ends,
    // within the smoothing's few metres near a dead end (the Gaussian's
    // edge on a 35 % slope: about 4 m, faded out over 200 m; every class
    // has it) – before, the climb was spread at 26 %, tens of metres off.
    for (e, what) in [(0, "path"), (1, "path"), (3, "track")] {
        let off = off_terrain(&g.edges[e]);
        let inner = &off[50..off.len() - 50];
        assert!(
            worst(inner) < 1.5 && worst(&off) < 6.0 && mean_abs(&off) < 1.0,
            "steep {what} {e}: up to {:.1} m inside, {:.1} m at its ends (mean {:.2} m) off its terrain",
            worst(inner),
            worst(&off),
            mean_abs(&off)
        );
        assert!(steepest(&g.edges[e]) > 0.33, "{what} {e} keeps its 35 %");
    }
    // The gentle track meeting the steep path at its middle keeps its own
    // profile: no pull from the path through their shared vertex (the
    // Malbun case).
    let track = off_terrain(&g.edges[2]);
    assert!(
        worst(&track) < 1.0,
        "the gentle track is dragged {:.2} m off its terrain",
        worst(&track)
    );
    // Paths and tracks are never listed as steeper than their class.
    for s in &st.source_steep {
        let c = g.edges[s.edge].class;
        assert!(
            grade_limit(c).is_some(),
            "{c:?} listed as steeper than its class"
        );
    }
    // Every other class keeps its limit: the tertiary road on the same
    // 35 % slope is listed and held near 30 % + 1 % (the grade rows are
    // elastic: against the main road's 0.3 m cap they give up to two
    // points, counted in `violated`) – far below its source.
    let tertiary = &g.edges[4];
    assert!(
        st.source_steep.iter().any(|s| s.edge == 4),
        "{}",
        st.summary()
    );
    let lim = grade_limit(RoadClass::Tertiary).unwrap() + GRADE_ALLOWANCE;
    assert!(
        steepest(tertiary) <= lim + 0.02,
        "tertiary at {:.1} %\n{}",
        steepest(tertiary) * 100.0,
        st.summary()
    );
}
