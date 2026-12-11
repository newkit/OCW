//! Roads that only touch (spec 4.8.10 part 6, *Roads that only touch*,
//! decided 2026-12-11): which two roads may be merged.
//!
//! - Roads **connected in OSM** – a shared vertex ([`joined`]: also a plain
//!   way split, one road going on), a dead end of one inside the other's
//!   band (snapped there or not), or both part of one junction surface (the
//!   caller knows the surfaces) – are levelled and merged as before: their
//!   bands touch within 1 m and the gap is closed with road surface (R11).
//! - Roads that **only touch** are never levelled artificially. They are
//!   merged only if the elevation data has them at one height (within
//!   [`LOOSE_DH_M`]), their carriageway bands come within [`LOOSE_GAP_M`]
//!   of each other, their kinds may merge ([`kinds_apart`]) and no mapped
//!   island, kerb, fence or wall lies between them (the world builder's
//!   knowledge: the client has no OSM separators).
//! - Everything else stays separate: the terrain fills the gap.
//!
//! One definition for the world builder (the place grouping, the junction
//! heights), the drawing (roads side by side outside places) and the road
//! rules' detectors. Pure and wasm-safe.

use crate::graph::{Edge, Oneway, RoadClass, RoadGraph};

/// Roads that only touch are merged where their bands are at most this far
/// apart (m).
pub const LOOSE_GAP_M: f64 = 0.3;
/// … and differ by at most this in height there (m).
pub const LOOSE_DH_M: f64 = 0.3;
/// A dead end within this of the other road's band (m) joins it.
pub const END_REACH_M: f64 = 1.0;

/// Whether the rule is applied (`OCW_TOUCH_RULE=off` treats every pair of
/// touching roads as connected, as before it: for before / after
/// comparisons only).
pub fn enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("OCW_TOUCH_RULE").map_or(true, |v| v != "off" && v != "0"))
}

/// A way for walkers and cyclists, not a road.
pub fn is_path(c: RoadClass) -> bool {
    matches!(c, RoadClass::Cycleway | RoadClass::Path)
}

/// Why two roads that only touch are never merged, by what they are.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Kinds {
    /// A path or cycleway and a road.
    PathAndRoad,
    /// Two one-way carriageways of one road (both one-way, one class, not
    /// two different names).
    Carriageways,
}

/// Why `a` and `b`, only touching, are not merged by their kinds (`None`:
/// they may be).
pub fn kinds_apart(a: &Edge, b: &Edge) -> Option<Kinds> {
    if is_path(a.class) != is_path(b.class) {
        return Some(Kinds::PathAndRoad);
    }
    let one_way = |e: &Edge| e.oneway != Oneway::No;
    let other_name = matches!((&a.name, &b.name), (Some(x), Some(y)) if x != y);
    (one_way(a) && one_way(b) && a.class == b.class && !other_name).then_some(Kinds::Carriageways)
}

fn dist_to(points: &[[f64; 2]], p: [f64; 2]) -> f64 {
    points
        .windows(2)
        .map(|w| {
            let d = [w[1][0] - w[0][0], w[1][1] - w[0][1]];
            let l2 = d[0] * d[0] + d[1] * d[1];
            let t = if l2 < 1e-12 {
                0.0
            } else {
                (((p[0] - w[0][0]) * d[0] + (p[1] - w[0][1]) * d[1]) / l2).clamp(0.0, 1.0)
            };
            (p[0] - w[0][0] - d[0] * t).hypot(p[1] - w[0][1] - d[1] * t)
        })
        .fold(f64::INFINITY, f64::min)
}

/// Whether edges `a` and `b` are joined by their own ends: a shared vertex,
/// or a dead end (`degree` 1) of one within [`END_REACH_M`] of the other's
/// band. (Both in one junction surface is the other way to be connected.)
pub fn joined(g: &RoadGraph, degree: &[usize], a: usize, b: usize) -> bool {
    let (ea, eb) = (&g.edges[a], &g.edges[b]);
    if [ea.from, ea.to]
        .iter()
        .any(|v| *v == eb.from || *v == eb.to)
    {
        return true;
    }
    [(ea, eb), (eb, ea)].into_iter().any(|(x, y)| {
        [x.from, x.to].into_iter().any(|v| {
            let v = v.0 as usize;
            degree.get(v) == Some(&1)
                && dist_to(&y.points, g.vertices[v]) <= y.width_m / 2.0 + END_REACH_M
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::junction::fixtures::{Road, graph};

    fn road(v: &[[f64; 2]], a: u32, b: u32, class: RoadClass) -> Road {
        Road::straight(v, a, b, class, 4.0, |_| 10.0)
    }

    #[test]
    fn a_shared_vertex_or_a_dead_end_in_the_band_joins() {
        // 0: along x; 1: leaves its end; 2: parallel 5 m off; 3: ends 2.5 m
        // off road 0 (in its band + 1 m); 4: ends 4 m off.
        let v = [
            [0.0, 0.0],
            [100.0, 0.0],
            [160.0, 40.0],
            [0.0, 5.0],
            [100.0, 5.0],
            [30.0, -60.0],
            [30.0, -2.5],
            [70.0, -60.0],
            [70.0, -4.0],
        ];
        let g = graph(
            &v,
            vec![
                road(&v, 0, 1, RoadClass::Primary),
                road(&v, 1, 2, RoadClass::Primary),
                road(&v, 3, 4, RoadClass::Primary),
                road(&v, 5, 6, RoadClass::Residential),
                road(&v, 7, 8, RoadClass::Residential),
            ],
        );
        let d: Vec<usize> = g.adjacency().iter().map(Vec::len).collect();
        assert!(joined(&g, &d, 0, 1), "shared vertex");
        assert!(!joined(&g, &d, 0, 2), "side by side");
        assert!(joined(&g, &d, 0, 3), "dead end in the band");
        assert!(joined(&g, &d, 3, 0), "both ways");
        assert!(!joined(&g, &d, 0, 4), "dead end 4 m off");
    }

    #[test]
    fn paths_and_carriageways_keep_to_themselves() {
        let v = [[0.0, 0.0], [100.0, 0.0], [0.0, 5.0], [100.0, 5.0]];
        let pair =
            |a: RoadClass, b: RoadClass| graph(&v, vec![road(&v, 0, 1, a), road(&v, 2, 3, b)]);
        let kinds = |g: &RoadGraph| kinds_apart(&g.edges[0], &g.edges[1]);
        for p in [RoadClass::Cycleway, RoadClass::Path] {
            assert_eq!(
                kinds(&pair(p, RoadClass::Primary)),
                Some(Kinds::PathAndRoad)
            );
            assert_eq!(kinds(&pair(RoadClass::Track, p)), Some(Kinds::PathAndRoad));
        }
        assert_eq!(kinds(&pair(RoadClass::Path, RoadClass::Cycleway)), None);
        assert_eq!(kinds(&pair(RoadClass::Primary, RoadClass::Service)), None);
        let mut g = pair(RoadClass::Primary, RoadClass::Primary);
        assert_eq!(kinds(&g), None, "two-way roads");
        g.edges[0].oneway = Oneway::Forward;
        assert_eq!(kinds(&g), None, "one one-way");
        g.edges[1].oneway = Oneway::Backward;
        assert_eq!(kinds(&g), Some(Kinds::Carriageways));
        g.edges[0].name = Some("Ada-Strasse".into());
        assert_eq!(kinds(&g), Some(Kinds::Carriageways), "one unnamed");
        g.edges[1].name = Some("Bea-Weg".into());
        assert_eq!(kinds(&g), None, "two different roads");
        g.edges[1].name = g.edges[0].name.clone();
        assert_eq!(kinds(&g), Some(Kinds::Carriageways));
        g.edges[1].class = RoadClass::Secondary;
        assert_eq!(kinds(&g), None, "another class");
    }
}
