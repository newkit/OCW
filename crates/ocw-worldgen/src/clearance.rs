//! The clearance at grade-separated crossings (spec 4.8.10 I8, B3; W2b
//! (4)): where two roads cross without a shared vertex and are separated
//! by a bridge, a tunnel or their OSM `layer`
//! ([`ocw_world::junction::plan::crossings`]), the lower road keeps
//! [`CLEARANCE_M`] of headroom under the upper road's structure.
//!
//! - **Enforced:** [`of_crossings`] makes one [`Clearance`] row per such
//!   crossing for the joint height solve (`surface_solve`): the upper
//!   road's surface at least the clearance plus its structure's depth
//!   ([`structure_depth_m`]) above the lower road's. The row is elastic
//!   with the heavier road's weight, so the solve raises the deck (no data
//!   term on a bridge: its approaches follow within their grades) or lowers
//!   the road under it, whichever costs less, and never fails.
//! - **Measured:** [`shortfalls`] reads the clearance off the finished
//!   graph; every crossing short of it by more than [`TOLERANCE_M`] is a
//!   finding (`crossing.clearance`, I8, metres short), listed with its
//!   place – what the solve could not meet (fixed heights, a road too
//!   short to climb out of its way within its grade).

use ocw_world::graph::RoadGraph;
use ocw_world::junction::plan::{PlannedCrossing, Separation};

use crate::bridges::{choose_structure, deck_thickness_m, max_span_m};
use crate::surface_solve::Clearance;

/// The headroom under a road over another (m; 4.8.10 B3: "clearance at
/// grade-separated crossings (4.5 m)").
pub const CLEARANCE_M: f64 = 4.5;
/// The depth of an upper road's structure that is no bridge – the roof of
/// the tunnel under it, the slab of an untagged overpass (m).
pub const SLAB_M: f64 = 0.5;
/// A clearance short by no more than this is met (m).
pub const TOLERANCE_M: f64 = 0.01;

/// The depth of edge `e`'s structure under its surface (m): a bridge's
/// deck as 4.8.6 builds it for its class and length without tags (roads
/// concrete beams, paths wood or steel; the span divided into bays of the
/// structure's longest span) plus the 1 cm the deck lies under the strip;
/// any other road [`SLAB_M`].
pub fn structure_depth_m(g: &RoadGraph, e: usize) -> f64 {
    let edge = &g.edges[e];
    if !edge.bridge {
        return SLAB_M;
    }
    let len = edge.length_m().max(1.0);
    let (structure, material, _) = choose_structure(None, edge.class, len);
    let bays = (len / max_span_m(structure, material)).ceil().max(1.0);
    deck_thickness_m(structure, material, len / bays)
        + f64::from(ocw_world::bridges::DECK_TOP_BELOW_M)
}

/// The surface-to-surface separation a crossing needs (m).
pub fn required_m(g: &RoadGraph, upper: usize) -> f64 {
    CLEARANCE_M + structure_depth_m(g, upper)
}

/// One clearance row per separated crossing with an upper road.
pub fn of_crossings(g: &RoadGraph, crossings: &[PlannedCrossing]) -> Vec<Clearance> {
    crossings
        .iter()
        .filter(|c| c.separation != Separation::Untagged)
        .filter_map(|c| {
            let u = c.upper?;
            let (upper, lower) = if c.edges[0].0 == u {
                (c.edges[0], c.edges[1])
            } else {
                (c.edges[1], c.edges[0])
            };
            Some(Clearance {
                upper,
                lower,
                min_m: required_m(g, u),
            })
        })
        .collect()
}

/// A crossing whose clearance is short.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shortfall {
    pub at: [f64; 2],
    pub upper: usize,
    pub lower: usize,
    /// The crossing's distance along the lower road (m).
    pub lower_m: f64,
    /// The separation of the two surfaces there (m).
    pub separation_m: f64,
    /// What it needs (m).
    pub required_m: f64,
    pub how: Separation,
}

impl Shortfall {
    pub fn short_m(&self) -> f64 {
        self.required_m - self.separation_m
    }
}

/// The crossings of `crossings` short of their clearance on `g`'s heights
/// by more than [`TOLERANCE_M`].
pub fn shortfalls(g: &RoadGraph, crossings: &[PlannedCrossing]) -> Vec<Shortfall> {
    let mut out = Vec::new();
    for c in crossings {
        if c.separation == Separation::Untagged {
            continue;
        }
        let Some(u) = c.upper else {
            continue;
        };
        let (up, low) = if c.edges[0].0 == u {
            (c.edges[0], c.edges[1])
        } else {
            (c.edges[1], c.edges[0])
        };
        let (Some(hu), Some(hl)) = (
            g.edges[up.0].height_at(up.1),
            g.edges[low.0].height_at(low.1),
        ) else {
            continue;
        };
        let need = required_m(g, u);
        if hu - hl < need - TOLERANCE_M {
            out.push(Shortfall {
                at: c.at,
                upper: up.0,
                lower: low.0,
                lower_m: low.1,
                separation_m: hu - hl,
                required_m: need,
                how: c.separation,
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use ocw_world::graph::RoadClass;
    use ocw_world::junction::fixtures::{Road, graph};
    use ocw_world::junction::plan::crossings;

    /// A primary on a 40 m bridge over a residential street.
    fn over(bridge_h: f64) -> RoadGraph {
        let v = [[-100.0, 0.0], [100.0, 0.0], [0.0, -100.0], [0.0, 100.0]];
        let mut g = graph(
            &v,
            vec![
                Road::straight(&v, 0, 1, RoadClass::Primary, 7.0, move |_| bridge_h),
                Road::straight(&v, 2, 3, RoadClass::Residential, 5.0, |_| 0.0),
            ],
        );
        g.edges[0].bridge = true;
        g
    }

    #[test]
    fn a_road_bridge_needs_its_deck_and_the_headroom() {
        let g = over(3.0);
        // 200 m of concrete beam: 6 bays of 33.3 m, 1.85 m deep, + 1 cm.
        let d = structure_depth_m(&g, 0);
        assert!((d - (200.0 / 6.0 / 18.0 + 0.01)).abs() < 1e-9, "{d}");
        assert_eq!(structure_depth_m(&g, 1), SLAB_M);
        let c = crossings(&g, |_| 0);
        assert_eq!(c.len(), 1);
        assert_eq!(c[0].upper, Some(0));
        let rows = of_crossings(&g, &c);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].upper.0, 0);
        assert_eq!(rows[0].lower.0, 1);
        assert!((rows[0].min_m - (CLEARANCE_M + d)).abs() < 1e-9);
        // 3 m over the street: short by 3.36 m.
        let s = shortfalls(&g, &c);
        assert_eq!(s.len(), 1, "{s:?}");
        assert!((s[0].short_m() - (CLEARANCE_M + d - 3.0)).abs() < 1e-6);
        // High enough: none.
        assert!(shortfalls(&over(CLEARANCE_M + d), &c).is_empty());
    }

    #[test]
    fn untagged_crossings_have_no_clearance_row() {
        let mut g = over(3.0);
        g.edges[0].bridge = false;
        let c = crossings(&g, |_| 0);
        assert_eq!(c[0].separation, Separation::Untagged);
        assert!(of_crossings(&g, &c).is_empty());
        assert!(shortfalls(&g, &c).is_empty());
    }
}
