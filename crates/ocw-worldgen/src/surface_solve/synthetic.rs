//! A synthetic road network for the height solve's determinism test and
//! its benchmark (spec 4.8.10 W3): a jittered grid of roads of mixed
//! classes over a hilly height field, with junction surfaces at every
//! vertex of three or more roads. Made with integer hashing and `+ - * /
//! sqrt` only, so it is the same on every machine (no `sin`, `exp` or
//! `atan2`, whose last bits differ between the C libraries).

use std::collections::BTreeSet;

use ocw_world::graph::{Edge, EdgeId, Oneway, PROFILE_STEP_M, RoadClass, RoadGraph, VertexId};

use crate::surface_plan::{ArmPlan, JunctionPlan, SurfaceKind, SurfacePlan};

/// A 64-bit mix (splitmix64's finaliser).
fn mix(mut x: u64) -> u64 {
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^ (x >> 31)
}

/// A value in [−1, 1) from integers.
fn noise(seed: u64, a: i64, b: i64) -> f64 {
    let h = mix(seed ^ mix((a as u64).wrapping_mul(0x9e37_79b9) ^ mix(b as u64)));
    (h >> 11) as f64 / (1u64 << 52) as f64 - 1.0
}

/// Smooth value noise on a lattice of `cell` metres.
fn value_noise(seed: u64, x: f64, z: f64, cell: f64) -> f64 {
    let (fx, fz) = (x / cell, z / cell);
    let (ix, iz) = (fx.floor(), fz.floor());
    let (tx, tz) = (fx - ix, fz - iz);
    let s = |t: f64| t * t * (3.0 - 2.0 * t);
    let (sx, sz) = (s(tx), s(tz));
    let (ix, iz) = (ix as i64, iz as i64);
    let n00 = noise(seed, ix, iz);
    let n10 = noise(seed, ix + 1, iz);
    let n01 = noise(seed, ix, iz + 1);
    let n11 = noise(seed, ix + 1, iz + 1);
    let a = n00 + (n10 - n00) * sx;
    let b = n01 + (n11 - n01) * sx;
    a + (b - a) * sz
}

/// The synthetic ground height at (x, z): hills of 1.2 km and 300 m and
/// a little roughness of 40 m (0.5 m).
pub fn ground(seed: u64, x: f64, z: f64) -> f64 {
    400.0
        + 80.0 * value_noise(seed, x, z, 1200.0)
        + 12.0 * value_noise(seed ^ 0x55, x, z, 300.0)
        + 0.5 * value_noise(seed ^ 0xaa, x, z, 40.0)
}

/// The network: `cols × rows` vertices `spacing` metres apart, jittered;
/// a road between grid neighbours (some left out), bent at its middle; the
/// classes by row and column; the profiles from [`ground`] every 5 m
/// (three-sample mean), one height per vertex; and a plan with a junction
/// surface at every vertex of three or more roads (mouths 5 – 9 m, the
/// highest-ranked straight pair as the through road).
pub fn network(cols: usize, rows: usize, spacing: f64, seed: u64) -> (RoadGraph, SurfacePlan) {
    let id = |c: usize, r: usize| (r * cols + c) as u32;
    let mut vertices = Vec::with_capacity(cols * rows);
    for r in 0..rows {
        for c in 0..cols {
            let jx = 0.15 * spacing * noise(seed ^ 1, c as i64, r as i64);
            let jz = 0.15 * spacing * noise(seed ^ 2, c as i64, r as i64);
            vertices.push([c as f64 * spacing + jx, r as f64 * spacing + jz]);
        }
    }
    let class_of = |line: usize, k: usize| -> RoadClass {
        if line.is_multiple_of(8) {
            RoadClass::Primary
        } else if line.is_multiple_of(4) {
            RoadClass::Tertiary
        } else if line.is_multiple_of(2) {
            RoadClass::Residential
        } else {
            match mix(seed ^ ((line as u64) << 20) ^ k as u64) % 4 {
                0 => RoadClass::Track,
                1 => RoadClass::Service,
                2 => RoadClass::Path,
                _ => RoadClass::Unclassified,
            }
        }
    };
    let mut edges = Vec::new();
    let mut add = |a: u32, b: u32, class: RoadClass, salt: u64| {
        let (pa, pb) = (vertices[a as usize], vertices[b as usize]);
        let bend = 0.08 * spacing * noise(seed ^ 3, salt as i64, 7);
        let (dx, dz) = (pb[0] - pa[0], pb[1] - pa[1]);
        let l = (dx * dx + dz * dz).sqrt();
        let mid = [
            0.5 * (pa[0] + pb[0]) - dz / l * bend,
            0.5 * (pa[1] + pb[1]) + dx / l * bend,
        ];
        let k = edges.len();
        edges.push(Edge {
            id: EdgeId(k as u64 + 1),
            from: VertexId(a),
            to: VertexId(b),
            points: vec![pa, mid, pb],
            class,
            name: None,
            width_m: class.default_width_m(),
            bridge: false,
            tunnel: false,
            dead_end_m: None,
            boundary: false,
            oneway: Oneway::No,
            bike: Default::default(),
            osm_way: k as i64 + 1,
            profile: Vec::new(),
        });
    };
    for r in 0..rows {
        for c in 0..cols {
            let salt = (r * cols + c) as u64;
            // Main lines always; others sometimes left out.
            if c + 1 < cols {
                let cl = class_of(r, c);
                if r.is_multiple_of(2) || !mix(seed ^ salt ^ 0x11).is_multiple_of(5) {
                    add(id(c, r), id(c + 1, r), cl, salt * 2);
                }
            }
            if r + 1 < rows {
                let cl = class_of(c, r + 1000);
                if c.is_multiple_of(2) || !mix(seed ^ salt ^ 0x22).is_multiple_of(5) {
                    add(id(c, r), id(c, r + 1), cl, salt * 2 + 1);
                }
            }
        }
    }
    let mut g = RoadGraph {
        vertices,
        edges,
        boundary_vertices: BTreeSet::new(),
    };
    // Profiles: the ground every 5 m, smoothed like `add_profiles` (two
    // passes of a 45 m mean instead of its Gaussian), the vertex heights
    // exact at both ends.
    for e in &mut g.edges {
        let pts = crate::profile::resample(&e.points, PROFILE_STEP_M);
        let mut p: Vec<f64> = pts.iter().map(|p| ground(seed, p[0], p[1])).collect();
        let n = p.len();
        let (first, last) = (p[0], p[n - 1]);
        for _ in 0..2 {
            p = (0..n)
                .map(|i| {
                    let (a, b) = (i.saturating_sub(4), (i + 4).min(n - 1));
                    p[a..=b].iter().sum::<f64>() / (b - a + 1) as f64
                })
                .collect();
        }
        // Ends exact, blended in over the first and last 20 m.
        for (i, h) in p.iter_mut().enumerate() {
            let w0 = (1.0 - i as f64 / 4.0).max(0.0);
            let w1 = (1.0 - (n - 1 - i) as f64 / 4.0).max(0.0);
            *h += w0 * (first - *h) + w1 * (last - *h);
        }
        e.profile = p;
    }
    let plan = plan_of(&g);
    (g, plan)
}

fn rank(c: RoadClass) -> u8 {
    match c {
        RoadClass::Trunk => 9,
        RoadClass::Primary => 8,
        RoadClass::Secondary => 7,
        RoadClass::Tertiary => 6,
        RoadClass::Unclassified => 5,
        RoadClass::Residential => 4,
        RoadClass::Service => 3,
        RoadClass::Cycleway => 2,
        RoadClass::Track => 1,
        RoadClass::Path => 0,
    }
}

/// A plane surface at every vertex with three or more roads.
pub fn plan_of(g: &RoadGraph) -> SurfacePlan {
    let adj = g.adjacency();
    let mut junctions = Vec::new();
    for (v, edges) in adj.iter().enumerate() {
        if edges.len() < 3 {
            continue;
        }
        let arms: Vec<ArmPlan> = edges
            .iter()
            .map(|&e| {
                let edge = &g.edges[e];
                let at_from = edge.from.0 as usize == v;
                let o = g.vertices[v];
                let q = if at_from {
                    edge.points[1]
                } else {
                    edge.points[edge.points.len() - 2]
                };
                let (dx, dz) = (q[0] - o[0], q[1] - o[1]);
                let l = (dx * dx + dz * dz).sqrt();
                let mouth = 5.0 + 4.0 * (mix(e as u64 ^ v as u64) % 100) as f64 / 100.0;
                ArmPlan {
                    edge: e,
                    at_from,
                    mouth_m: mouth + 0.5 * edge.width_m,
                    dir: [dx / l, dz / l],
                }
            })
            .collect();
        let mut through = None;
        let mut best = (0u8, 0u8);
        for a in 0..arms.len() {
            for b in a + 1..arms.len() {
                let c = arms[a].dir[0] * arms[b].dir[0] + arms[a].dir[1] * arms[b].dir[1];
                if c > -0.7 {
                    continue;
                }
                let (ra, rb) = (
                    rank(g.edges[arms[a].edge].class),
                    rank(g.edges[arms[b].edge].class),
                );
                let key = (ra.min(rb), ra.max(rb));
                if through.is_none() || key > best {
                    best = key;
                    through = Some([a, b]);
                }
            }
        }
        // A through road only where it outranks the rest.
        if let Some([a, b]) = through {
            let lo = best.0;
            if (0..arms.len()).any(|k| k != a && k != b && rank(g.edges[arms[k].edge].class) >= lo)
            {
                through = None;
            }
        }
        junctions.push(JunctionPlan {
            vertex: v as u32,
            members: vec![v as u32],
            inner: Vec::new(),
            arms,
            through,
            kind: SurfaceKind::Plane,
        });
    }
    SurfacePlan { junctions }
}

/// FNV-1a over the profiles in millimetres: the determinism hash.
pub fn profile_hash(g: &RoadGraph) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for e in &g.edges {
        for &y in &e.profile {
            let mm = (y * 1000.0).round() as i64;
            for b in mm.to_le_bytes() {
                h ^= u64::from(b);
                h = h.wrapping_mul(0x0000_0100_0000_01b3);
            }
        }
    }
    h
}
