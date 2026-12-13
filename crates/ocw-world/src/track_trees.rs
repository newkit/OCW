//! The tree trunks beside an off-road part of a route (spec 2.7 *Off-road
//! parts of a route*, Q2 (c)): the trunks the riders' collisions know – the
//! stored road-side trees and mapped / planted trees of `OBST` and the
//! woods' trees made on demand from the drawn ones ([`crate::woods`]) –
//! near a line, stored with the route ([`crate::graph_route::StoredTrunk`])
//! so every rider bends round the same ones without loading the woods.

use std::collections::BTreeSet;

use crate::graph_route::StoredTrunk;
use crate::network::RoadNetwork;
use crate::obstacles::{ObstacleKind, Shape};
use crate::woods::{Stored, WoodCell};

/// Distance (m) from `c` to the polyline `line`.
fn distance(line: &[[f64; 2]], c: [f64; 2]) -> f64 {
    if line.len() == 1 {
        return (c[0] - line[0][0]).hypot(c[1] - line[0][1]);
    }
    line.windows(2)
        .map(|w| {
            let (a, b) = (w[0], w[1]);
            let (dx, dz) = (b[0] - a[0], b[1] - a[1]);
            let l2 = dx * dx + dz * dz;
            let t = if l2 > 0.0 {
                (((c[0] - a[0]) * dx + (c[1] - a[1]) * dz) / l2).clamp(0.0, 1.0)
            } else {
                0.0
            };
            (c[0] - a[0] - t * dx).hypot(c[1] - a[1] - t * dz)
        })
        .fold(f64::INFINITY, f64::min)
}

/// The trunks within `within` metres (plus their radius) of `line` (x, z),
/// sorted and rounded as the route text stores them (centimetres, radius
/// millimetres), each once. `None` when the network's world has no trees
/// to look at there: neither woods nor obstacles, or a woods tile under
/// the line not loaded yet (the stored trunks stay then).
pub fn trunks_near(net: &RoadNetwork, line: &[[f64; 2]], within: f64) -> Option<Vec<StoredTrunk>> {
    if line.is_empty() || (net.obstacles().is_none() && net.woods().is_none()) {
        return None;
    }
    let reach = within + crate::woods::MAX_TRUNK_RADIUS_M;
    let lo = line.iter().fold([f64::INFINITY; 2], |a, p| {
        [a[0].min(p[0] - reach), a[1].min(p[1] - reach)]
    });
    let hi = line.iter().fold([f64::NEG_INFINITY; 2], |a, p| {
        [a[0].max(p[0] + reach), a[1].max(p[1] + reach)]
    });
    let mut found: Vec<([f64; 2], f64)> = Vec::new();
    let obstacles = net.obstacles();
    if let Some(o) = obstacles {
        let size = f64::from(o.tile_size_m());
        let (a, b) = (
            crate::TileKey::containing(lo, size),
            crate::TileKey::containing(hi, size),
        );
        let mut solids = Vec::new();
        for z in a.z..=b.z {
            for x in a.x..=b.x {
                if let Some(index) = o.tile_index(crate::TileKey { x, z }) {
                    index.query(lo, hi, &mut solids);
                }
            }
        }
        for s in solids {
            if let (ObstacleKind::Tree | ObstacleKind::PlantedTree, Shape::Circle { c, r }) =
                (s.kind, s.shape)
            {
                found.push((c, r));
            }
        }
    }
    if let Some(woods) = net.woods() {
        let size = woods.tile_size_m();
        let cells = WoodCell::covering(lo, hi, size);
        let tiles: BTreeSet<_> = cells.iter().map(|c| c.tile).collect();
        for tile in tiles {
            if !woods.has_tile(tile) {
                return None;
            }
            let stored = Stored {
                cells: obstacles.and_then(|w| w.tile_tree_cells(tile)),
                planted: obstacles
                    .map(|w| w.tile_planted_feet(tile))
                    .unwrap_or_default(),
            };
            let planted = woods.planted_trunks(tile, &stored)?;
            found.extend(planted.iter().map(|t| (t.c, t.r)));
            for cell in cells.iter().filter(|c| c.tile == tile) {
                let trunks = woods.grid_trunks(*cell, &stored)?;
                found.extend(trunks.iter().map(|t| (t.c, t.r)));
            }
        }
    }
    let round = |v: f64, k: f64| (v * k).round() / k;
    let mut out: Vec<StoredTrunk> = found
        .into_iter()
        .filter(|(c, r)| *r > 0.0 && distance(line, *c) <= within + r)
        .map(|(c, r)| StoredTrunk {
            x: round(c[0], 100.0),
            z: round(c[1], 100.0),
            r: round(r, 1000.0),
        })
        .collect();
    out.sort_by(|a, b| a.x.total_cmp(&b.x).then(a.z.total_cmp(&b.z)));
    out.dedup_by(|a, b| (a.x - b.x).abs() < 0.01 && (a.z - b.z).abs() < 0.01);
    Some(out)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::woods::{Woods, fixture};

    /// The woods' trunks near a line through the fixture's forest, the
    /// same as the ones the collisions make there.
    #[test]
    fn the_trunks_near_a_line_through_a_forest() {
        let pkg = Arc::new(fixture::wood_package());
        let woods = Arc::new(Woods::new(pkg.clone()));
        let net =
            RoadNetwork::new(crate::network::tests::crossroads()).with_woods(Some(woods.clone()));
        let line = [[600.0, 300.0], [700.0, 340.0]];
        let t = trunks_near(&net, &line, 3.0).expect("the forest is loaded");
        assert!(!t.is_empty(), "a forest has trees");
        for k in &t {
            assert!(distance(&line, [k.x, k.z]) <= 3.0 + k.r + 0.01, "{k:?}");
            assert!(k.r > 0.05 && k.r < 1.0, "{k:?}");
        }
        // Each trunk the collisions make near the line is there.
        let cells = WoodCell::covering([597.0, 297.0], [703.0, 343.0], 1000.0);
        for c in cells {
            for g in woods.grid_trunks(c, &Stored::default()).unwrap() {
                if distance(&line, g.c) <= 2.9 {
                    assert!(
                        t.iter()
                            .any(|k| (k.x - g.c[0]).abs() < 0.01 && (k.z - g.c[1]).abs() < 0.01),
                        "{g:?}"
                    );
                }
            }
        }
        // No trees to look at: nothing to say.
        let bare = RoadNetwork::new(crate::network::tests::crossroads());
        assert_eq!(trunks_near(&bare, &line, 3.0), None);
    }
}
