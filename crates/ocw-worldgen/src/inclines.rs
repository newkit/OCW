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

/// The incline rows of `g`'s edges from their OSM ways' tags: bridges,
/// tunnels and the edges that touch one of their vertices, each with the
/// direction of its way's tag as the edge runs (`project`: lat, lon →
/// local metres).
pub fn of_osm(
    g: &RoadGraph,
    osm: &OsmData,
    project: impl Fn(f64, f64) -> [f64; 2],
) -> Vec<Incline> {
    let ways: HashMap<i64, &Way> = osm
        .ways
        .iter()
        .filter(|w| w.tag("incline").is_some())
        .map(|w| (w.id, w))
        .collect();
    if ways.is_empty() {
        return Vec::new();
    }
    let mut structure_v = vec![false; g.vertices.len()];
    for e in g.edges.iter().filter(|e| e.bridge || e.tunnel) {
        structure_v[e.from.0 as usize] = true;
        structure_v[e.to.0 as usize] = true;
    }
    let mut out = Vec::new();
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
        out.push(Incline {
            edge: i,
            rising: up == same,
        });
    }
    out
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
