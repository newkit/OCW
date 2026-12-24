//! OSM's `incline` on ramps to and from bridges and tunnels (spec 4.3
//! *Grade limits*, 4.8.10 B3): `incline=up|down` or a signed grade
//! (`10%`, `-8%`, `5°`) says which way a way climbs, from its first node to
//! its last. The DEM tells that on the ground; on a bridge deck, in a
//! tunnel and on the ramps that join them it sees the valley, the dyke's
//! slope or the hill instead – so there the tag becomes a row of the joint
//! height solve ([`crate::surface_solve::Incline`]): every sample of the
//! edge no lower (rising) or no higher (falling) than the one before it.
//!
//! The case that asked for it (Liechtenstein, 2026-12-21): the cycle ramps
//! of the Haag – Bendern Rhine bridge (ways 1509686710, 1509686711,
//! 1565600403, then 788762368 and 355233685, all `incline=down` from the
//! bridge) join the deck at the node where the primary's two bridge ways
//! meet (node 1686303369: a real junction, at grade on the deck) and run
//! down to the dyke's crest. The deck's height there came from the
//! inverse-length mean of the short ramps' feet, 3 m under the crest, so
//! the ramps climbed from the road to the dyke on both sides – a grey deck
//! crossing the main road at its height and rising away from it.
//!
//! Only edges that are a bridge or a tunnel, or touch a vertex of one, get
//! the row: elsewhere paths and tracks follow their terrain (the DEM sees
//! them), and a wrong tag there must not pull a way off it.

//! **The terrain decides where it contradicts the tag by metres**
//! ([`DOUBT_M`]): the tag corrects a ramp whose feet the DEM or the deck's
//! interpolated height puts a few metres wrong, not a hillside. A path
//! tagged as rising that comes down a cliff by 127 m beside the Teno
//! tunnels (Tenerife, way 1032365503, drawn the other way round) was held
//! level by its row, and lifted the coast path by 54 m and lowered the
//! footpath through the tunnels by 81 m (2026-12-22).

use std::collections::HashMap;

use ocw_world::graph::RoadGraph;

use crate::osm::{OsmData, Way};
use crate::surface_solve::Incline;

/// Which way an OSM `incline` value climbs along the way: `Some(true)`
/// rising from the first node, `Some(false)` falling, `None` without a
/// direction (`yes`, `no`, `0%`, nonsense).
pub fn parse(v: &str) -> Option<bool> {
    let v = v.trim().to_ascii_lowercase();
    match v.as_str() {
        "up" => return Some(true),
        "down" => return Some(false),
        _ => {}
    }
    let num = v.trim_end_matches(['%', '°']).trim();
    let x: f64 = num.parse().ok()?;
    if !x.is_finite() || x == 0.0 {
        return None;
    }
    Some(x > 0.0)
}

/// A tag that the way's own profile contradicts by more than this (m of
/// climb against it) is taken as wrong – mapped the other way round, or
/// for another part of the way – and gives no row.
pub const DOUBT_M: f64 = 5.0;

/// How far `profile` runs against an incline (m): the largest climb of a
/// way tagged as falling, or fall of one tagged as rising, from any sample
/// to any later one.
pub fn against_m(profile: &[f64], rising: bool) -> f64 {
    let mut best = f64::NEG_INFINITY;
    let mut worst = 0.0f64;
    for &h in profile {
        let h = if rising { h } else { -h };
        best = best.max(h);
        worst = worst.max(best - h);
    }
    worst
}

/// Whether edge `points` run the way's direction (first node to last):
/// by the way nodes nearest to the edge's two ends (`None`: both ends
/// nearest to one node – a closed way or a way of one node).
fn along_way(points: &[[f64; 2]], nodes: &[[f64; 2]]) -> Option<bool> {
    let nearest = |p: [f64; 2]| {
        nodes
            .iter()
            .enumerate()
            .map(|(i, q)| (i, (q[0] - p[0]).powi(2) + (q[1] - p[1]).powi(2)))
            .min_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)))
            .map(|(i, _)| i)
    };
    let (a, b) = (nearest(*points.first()?)?, nearest(*points.last()?)?);
    (a != b).then_some(a < b)
}

/// The incline rows of `g`'s edges ([`checked_of_osm`]).
pub fn of_osm(
    g: &RoadGraph,
    osm: &OsmData,
    project: impl Fn(f64, f64) -> [f64; 2],
) -> Vec<Incline> {
    checked_of_osm(g, osm, project).0
}

/// The incline rows of `g`'s edges from their OSM ways' tags: bridges,
/// tunnels and the edges that touch one of their vertices, each with the
/// direction of its way's tag as the edge runs (`project`: lat, lon →
/// local metres) – and the tags left out because the edge's own profile
/// runs against them by more than [`DOUBT_M`], each with by how much (m).
pub fn checked_of_osm(
    g: &RoadGraph,
    osm: &OsmData,
    project: impl Fn(f64, f64) -> [f64; 2],
) -> (Vec<Incline>, Vec<(Incline, f64)>) {
    let ways: HashMap<i64, &Way> = osm
        .ways
        .iter()
        .filter(|w| w.tag("incline").is_some())
        .map(|w| (w.id, w))
        .collect();
    if ways.is_empty() {
        return (Vec::new(), Vec::new());
    }
    let mut structure_v = vec![false; g.vertices.len()];
    for e in g.edges.iter().filter(|e| e.bridge || e.tunnel) {
        structure_v[e.from.0 as usize] = true;
        structure_v[e.to.0 as usize] = true;
    }
    let (mut out, mut doubted) = (Vec::new(), Vec::new());
    for (i, e) in g.edges.iter().enumerate() {
        let near_structure =
            e.bridge || e.tunnel || structure_v[e.from.0 as usize] || structure_v[e.to.0 as usize];
        if !near_structure {
            continue;
        }
        let Some(w) = ways.get(&e.osm_way) else {
            continue;
        };
        let Some(up) = w.tag("incline").and_then(parse) else {
            continue;
        };
        let nodes: Vec<[f64; 2]> = w
            .nodes
            .iter()
            .filter_map(|n| osm.nodes.get(n).map(|&(la, lo)| project(la, lo)))
            .collect();
        let Some(same) = along_way(&e.points, &nodes) else {
            continue;
        };
        let row = Incline {
            edge: i,
            rising: up == same,
        };
        let against = against_m(&e.profile, row.rising);
        if against > DOUBT_M {
            doubted.push((row, against));
        } else {
            out.push(row);
        }
    }
    (out, doubted)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_direction() {
        assert_eq!(parse("up"), Some(true));
        assert_eq!(parse("Down"), Some(false));
        assert_eq!(parse("10%"), Some(true));
        assert_eq!(parse("-8 %"), Some(false));
        assert_eq!(parse("-5°"), Some(false));
        for none in ["yes", "no", "0%", "steep", ""] {
            assert_eq!(parse(none), None, "{none}");
        }
    }

    /// The Teno path (way 1032365503): `incline=up` on a way that comes
    /// down a cliff from a tunnel's portal. The terrain decides; a ramp the
    /// profile puts 3 m wrong (Haag – Bendern) keeps its row.
    #[test]
    fn a_hillside_against_the_tag_gives_no_row() {
        use ocw_world::graph::RoadClass;
        use ocw_world::junction::fixtures::{Road, graph};
        let v = [[-30.0, 0.0], [0.0, 0.0], [180.0, 0.0]];
        let rows = |fall: f64| {
            let mut g = graph(
                &v,
                vec![
                    Road::straight(&v, 0, 1, RoadClass::Path, 2.0, |_| 200.0),
                    Road::straight(&v, 1, 2, RoadClass::Path, 2.0, move |s| {
                        200.0 - fall * s / 180.0
                    }),
                ],
            );
            g.edges[0].tunnel = true;
            g.edges[1].osm_way = 7;
            let mut osm = OsmData::default();
            osm.nodes.insert(1, (0.0, 0.0));
            osm.nodes.insert(2, (0.0, 180.0));
            osm.ways.push(Way {
                id: 7,
                nodes: vec![1, 2],
                tags: [("incline".to_string(), "up".to_string())]
                    .into_iter()
                    .collect(),
            });
            checked_of_osm(&g, &osm, |la, lo| [lo, la])
        };
        let (kept, doubted) = rows(127.0);
        assert!(kept.is_empty(), "{kept:?}");
        assert!((doubted[0].1 - 127.0).abs() < 1e-6, "{doubted:?}");
        let (kept, doubted) = rows(3.0);
        assert_eq!(kept.len(), 1);
        assert!(kept[0].rising && doubted.is_empty());
        // Against a falling tag: the climb counts.
        assert_eq!(against_m(&[0.0, 4.0, 2.0, 9.0], false), 9.0);
        assert_eq!(against_m(&[0.0, 4.0, 2.0, 9.0], true), 2.0);
    }

    #[test]
    fn direction_by_the_nearest_way_nodes() {
        let nodes = [[0.0, 0.0], [10.0, 0.0], [20.0, 0.0], [30.0, 0.0]];
        // An edge of the way's middle part, as the way runs and reversed.
        assert_eq!(along_way(&[[10.0, 0.1], [20.0, 0.0]], &nodes), Some(true));
        assert_eq!(along_way(&[[20.0, 0.0], [10.0, 0.0]], &nodes), Some(false));
        // Both ends at one node: no direction.
        assert_eq!(along_way(&[[0.0, 0.0], [0.4, 0.0]], &nodes), None);
    }
}
