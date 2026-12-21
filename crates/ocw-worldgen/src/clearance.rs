//! The clearance at grade-separated crossings (spec 4.8.10 I8, B3; W2b
//! (4), Q8 (c)): where two roads cross without a shared vertex and are
//! separated by a bridge, a tunnel or their OSM `layer`
//! ([`ocw_world::junction::plan::crossings`]), the lower road keeps its
//! headroom under the upper road's structure: the lower way's OSM
//! `maxheight` where it is tagged, otherwise by its class
//! ([`headroom_m`]: [`CLEARANCE_M`] under roads for motor traffic,
//! [`TRACK_CLEARANCE_M`] under tracks, [`PATH_CLEARANCE_M`] under
//! cycleways, footways, paths, bridleways, steps and pedestrian streets).
//!
//! - **Enforced:** [`of_crossings`] makes one [`Clearance`] row per such
//!   crossing for the joint height solve (`surface_solve`): the upper
//!   road's surface at least the lower way's headroom plus the upper
//!   structure's depth ([`structure_depth_m`]) above the lower road's. The
//!   row is elastic with the heavier road's weight, so the solve raises
//!   the deck (no data term on a bridge: its approaches follow within
//!   their grades) or lowers the road under it, whichever costs less, and
//!   never fails.
//! - **Measured:** [`shortfalls`] reads the clearance off the finished
//!   graph with the same headroom; every crossing short of it by more than
//!   [`TOLERANCE_M`] is a finding (`crossing.clearance`, I8, metres
//!   short), listed with its place – what the solve could not meet (fixed
//!   heights, a road too short to climb out of its way within its grade).
//!
//! The headroom of every edge comes from its traffic rules
//! ([`ocw_world::traffic::EdgeRules`]: `maxheight`, and whether a street
//! admits motor vehicles): read from the OSM ways during the build
//! ([`of_osm`]) and from the package's `TRFC` section afterwards
//! ([`of_package`]), so the solve and the finding use the same value.

use std::collections::HashMap;

use ocw_world::graph::{RoadClass, RoadGraph};
use ocw_world::junction::plan::{PlannedCrossing, Separation};
use ocw_world::traffic::{Country, EdgeContext, EdgeRules, TrafficData};

use crate::bridges::{choose_structure, deck_thickness_m, max_span_m};
use crate::osm::{OsmData, Way};
use crate::surface_solve::Clearance;

/// The headroom under a road over a road for motor traffic (m; 4.8.10
/// B3: "clearance at grade-separated crossings (4.5 m)").
pub const CLEARANCE_M: f64 = 4.5;
/// The headroom over a track (m; agricultural vehicles; Q8 (c)).
pub const TRACK_CLEARANCE_M: f64 = 3.0;
/// The headroom over a cycleway, footway, path, bridleway, steps or a
/// pedestrian street (m; Q8 (c)).
pub const PATH_CLEARANCE_M: f64 = 2.5;
/// The depth of an upper road's structure that is no bridge – the roof of
/// the tunnel under it, the slab of an untagged overpass (m).
pub const SLAB_M: f64 = 0.5;
/// A clearance short by no more than this is met (m).
pub const TOLERANCE_M: f64 = 0.01;

/// The headroom a lower way of `class` with the traffic rules `rules`
/// needs (m; Q8 (c)): its `maxheight` where tagged (to the centimetre, as
/// `TRFC` stores it; [`ocw_world::traffic::parse_maxheight`]), otherwise
/// 4.5 m under roads for motor traffic (motorway to service, living
/// streets), 3.0 m under tracks and 2.5 m under cycleways and paths – and
/// under streets that admit no motor vehicle (`highway=pedestrian`, which
/// the graph keeps as a residential street, or a street closed to them).
pub fn headroom_m(class: RoadClass, rules: Option<&EdgeRules>) -> f64 {
    if let Some(h) = rules.and_then(|r| r.maxheight_m) {
        return (f64::from(h) * 100.0).round() / 100.0;
    }
    match class {
        RoadClass::Track => TRACK_CLEARANCE_M,
        RoadClass::Cycleway | RoadClass::Path => PATH_CLEARANCE_M,
        RoadClass::Residential if rules.is_some_and(|r| !r.has_traffic()) => PATH_CLEARANCE_M,
        _ => CLEARANCE_M,
    }
}

/// Every edge's headroom by class alone (no rules known).
pub fn by_class(g: &RoadGraph) -> Vec<f64> {
    g.edges.iter().map(|e| headroom_m(e.class, None)).collect()
}

/// Every edge's headroom from the package's traffic rules (`TRFC`); by
/// class where there are none.
pub fn of_package(g: &RoadGraph, traffic: Option<&TrafficData>) -> Vec<f64> {
    g.edges
        .iter()
        .map(|e| headroom_m(e.class, traffic.and_then(|t| t.get(e.id))))
        .collect()
}

/// Every edge's headroom from its OSM way's tags, read as `TRFC` will
/// store them ([`EdgeRules::from_osm`]; the country, the town and the
/// direction change neither the access nor the `maxheight`).
pub fn of_osm(g: &RoadGraph, osm: &OsmData) -> Vec<f64> {
    let ways: HashMap<i64, &Way> = osm.ways.iter().map(|w| (w.id, w)).collect();
    g.edges
        .iter()
        .map(|e| {
            let rules = ways.get(&e.osm_way).map(|w| {
                let cx = EdgeContext {
                    class: e.class,
                    reversed: false,
                    country: Country::Other,
                    urban: false,
                    width_m: e.width_m,
                };
                EdgeRules::from_osm(&cx, |k| w.tag(k))
            });
            headroom_m(e.class, rules.as_ref())
        })
        .collect()
}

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

/// The surface-to-surface separation a crossing needs (m): the lower
/// way's headroom and the upper road's structure.
pub fn required_m(g: &RoadGraph, upper: usize, headroom_m: f64) -> f64 {
    headroom_m + structure_depth_m(g, upper)
}

/// The crossing's (upper, lower) ends, each (edge, metres along it).
/// Two bridges (or two tunnels) on one OSM layer have no upper road in
/// the plan ([`PlannedCrossing::upper`] `None`), yet one of them passes
/// over the other: the one whose surface is higher there on `g`'s heights
/// (the reference profiles before the solve, the solved ones after it;
/// on a tie the heavier class, then the lower edge index) – so the solve
/// keeps them the clearance apart instead of letting them meet, and the
/// measurement asks the same of the finished graph.
fn upper_lower(g: &RoadGraph, c: &PlannedCrossing) -> Option<((usize, f64), (usize, f64))> {
    if c.separation == Separation::Untagged {
        return None;
    }
    let u = c.upper.or_else(|| Some(higher_of(g, c)))?;
    Some(if c.edges[0].0 == u {
        (c.edges[0], c.edges[1])
    } else {
        (c.edges[1], c.edges[0])
    })
}

/// The edge of crossing `c` whose surface is higher there (ties: the
/// heavier class, then the first edge).
fn higher_of(g: &RoadGraph, c: &PlannedCrossing) -> usize {
    let [(a, sa), (b, sb)] = c.edges;
    let ha = g.edges[a].height_at(sa).unwrap_or(0.0);
    let hb = g.edges[b].height_at(sb).unwrap_or(0.0);
    let wa = crate::surface_solve::class_weight(g.edges[a].class);
    let wb = crate::surface_solve::class_weight(g.edges[b].class);
    if hb > ha + TOLERANCE_M || ((hb - ha).abs() <= TOLERANCE_M && wb > wa) {
        b
    } else {
        a
    }
}

/// How a crossing closer than its clearance is kept apart in the plan
/// ([`close_crossings`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum CloseKind {
    /// Separated by a bridge, a tunnel or the layer with an upper road:
    /// the solve's clearance row could not be met.
    Separated,
    /// Two bridges (or two tunnels) on one layer: the upper one is the
    /// higher ([`upper_lower`]); before 2026-12-21 the solve had no row
    /// for them.
    SameLayer,
    /// Neither bridge, tunnel nor layer (`crossing.untagged`, a data
    /// error): drawn at whatever height the roads have.
    Untagged,
}

impl CloseKind {
    pub fn label(self) -> &'static str {
        match self {
            CloseKind::Separated => "separated (bridge, tunnel or layer)",
            CloseKind::SameLayer => "two bridges or tunnels on one layer",
            CloseKind::Untagged => "untagged (no bridge, tunnel or layer)",
        }
    }
}

/// A crossing without a shared vertex whose surfaces are closer than the
/// lower way's headroom and the upper structure ([`close_crossings`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CloseCrossing {
    pub at: [f64; 2],
    /// The upper and the lower edge (untagged: the higher one is upper).
    pub upper: usize,
    pub lower: usize,
    /// The surfaces' separation there (m; negative: the upper road lies
    /// under the lower one).
    pub gap_m: f64,
    /// What it needs (m).
    pub required_m: f64,
    pub kind: CloseKind,
}

/// Every crossing of `crossings` (two edges without a shared vertex)
/// whose surfaces on `g`'s heights are closer than the clearance – the
/// lower way's headroom (`headroom` by edge index) and the upper road's
/// structure – by more than [`TOLERANCE_M`], whatever keeps them apart
/// in the plan: the whole class of roads meeting at one height where
/// OSM does not join them (`world-builder walls-check`).
pub fn close_crossings(
    g: &RoadGraph,
    crossings: &[PlannedCrossing],
    headroom: &[f64],
) -> Vec<CloseCrossing> {
    let mut out = Vec::new();
    for c in crossings {
        let kind = match (c.separation, c.upper) {
            (Separation::Untagged, _) => CloseKind::Untagged,
            (_, None) => CloseKind::SameLayer,
            _ => CloseKind::Separated,
        };
        let ((up, su), (low, sl)) = match upper_lower(g, c) {
            Some(x) => x,
            None => {
                let u = higher_of(g, c);
                if c.edges[0].0 == u {
                    (c.edges[0], c.edges[1])
                } else {
                    (c.edges[1], c.edges[0])
                }
            }
        };
        let (Some(hu), Some(hl)) = (g.edges[up].height_at(su), g.edges[low].height_at(sl)) else {
            continue;
        };
        let need = required_m(g, up, headroom[low]);
        if hu - hl < need - TOLERANCE_M {
            out.push(CloseCrossing {
                at: c.at,
                upper: up,
                lower: low,
                gap_m: hu - hl,
                required_m: need,
                kind,
            });
        }
    }
    out
}

/// One clearance row per separated crossing with an upper road; `headroom`
/// by edge index ([`of_osm`], [`of_package`], [`by_class`]).
pub fn of_crossings(
    g: &RoadGraph,
    crossings: &[PlannedCrossing],
    headroom: &[f64],
) -> Vec<Clearance> {
    crossings
        .iter()
        .filter_map(|c| {
            let (upper, lower) = upper_lower(g, c)?;
            Some(Clearance {
                upper,
                lower,
                min_m: required_m(g, upper.0, headroom[lower.0]),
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
    /// The lower way's headroom in it (m).
    pub headroom_m: f64,
    pub how: Separation,
}

impl Shortfall {
    pub fn short_m(&self) -> f64 {
        self.required_m - self.separation_m
    }
}

/// The crossings of `crossings` short of their clearance on `g`'s heights
/// by more than [`TOLERANCE_M`]; `headroom` by edge index as for
/// [`of_crossings`].
pub fn shortfalls(
    g: &RoadGraph,
    crossings: &[PlannedCrossing],
    headroom: &[f64],
) -> Vec<Shortfall> {
    let mut out = Vec::new();
    for c in crossings {
        let Some((up, low)) = upper_lower(g, c) else {
            continue;
        };
        let (Some(hu), Some(hl)) = (
            g.edges[up.0].height_at(up.1),
            g.edges[low.0].height_at(low.1),
        ) else {
            continue;
        };
        let need = required_m(g, up.0, headroom[low.0]);
        if hu - hl < need - TOLERANCE_M {
            out.push(Shortfall {
                at: c.at,
                upper: up.0,
                lower: low.0,
                lower_m: low.1,
                separation_m: hu - hl,
                required_m: need,
                headroom_m: headroom[low.0],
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

    /// A primary on a 200 m bridge over a way of class `lower`.
    fn over_class(bridge_h: f64, lower: RoadClass) -> RoadGraph {
        let v = [[-100.0, 0.0], [100.0, 0.0], [0.0, -100.0], [0.0, 100.0]];
        let mut g = graph(
            &v,
            vec![
                Road::straight(&v, 0, 1, RoadClass::Primary, 7.0, move |_| bridge_h),
                Road::straight(&v, 2, 3, lower, 5.0, |_| 0.0),
            ],
        );
        g.edges[0].bridge = true;
        g
    }

    /// A primary on a bridge over a residential street.
    fn over(bridge_h: f64) -> RoadGraph {
        over_class(bridge_h, RoadClass::Residential)
    }

    /// The rules of a way with these tags.
    fn rules(class: RoadClass, tags: &[(&str, &str)]) -> EdgeRules {
        let cx = EdgeContext {
            class,
            reversed: false,
            country: Country::De,
            urban: true,
            width_m: 4.0,
        };
        EdgeRules::from_osm(&cx, |k| {
            tags.iter().find(|(tk, _)| *tk == k).map(|(_, v)| *v)
        })
    }

    #[test]
    fn a_road_bridge_needs_its_deck_and_the_headroom() {
        let g = over(3.0);
        let h = by_class(&g);
        assert_eq!(h[1], CLEARANCE_M);
        // 200 m of concrete beam: 6 bays of 33.3 m, 1.85 m deep, + 1 cm.
        let d = structure_depth_m(&g, 0);
        assert!((d - (200.0 / 6.0 / 18.0 + 0.01)).abs() < 1e-9, "{d}");
        assert_eq!(structure_depth_m(&g, 1), SLAB_M);
        let c = crossings(&g, |_| 0);
        assert_eq!(c.len(), 1);
        assert_eq!(c[0].upper, Some(0));
        let rows = of_crossings(&g, &c, &h);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].upper.0, 0);
        assert_eq!(rows[0].lower.0, 1);
        assert!((rows[0].min_m - (CLEARANCE_M + d)).abs() < 1e-9);
        // 3 m over the street: short by 3.36 m.
        let s = shortfalls(&g, &c, &h);
        assert_eq!(s.len(), 1, "{s:?}");
        assert_eq!(s[0].headroom_m, CLEARANCE_M);
        assert!((s[0].short_m() - (CLEARANCE_M + d - 3.0)).abs() < 1e-6);
        // High enough: none.
        assert!(shortfalls(&over(CLEARANCE_M + d), &c, &h).is_empty());
    }

    #[test]
    fn untagged_crossings_have_no_clearance_row() {
        let mut g = over(3.0);
        g.edges[0].bridge = false;
        let c = crossings(&g, |_| 0);
        assert_eq!(c[0].separation, Separation::Untagged);
        let h = by_class(&g);
        assert!(of_crossings(&g, &c, &h).is_empty());
        assert!(shortfalls(&g, &c, &h).is_empty());
    }

    /// Q8 (c): the headroom by the lower way's class – 4.5 m under a
    /// street, 3.0 m under a track, 2.5 m under a cycleway, a path and a
    /// pedestrian street; a living street is a street.
    #[test]
    fn headroom_by_the_lower_ways_class() {
        use RoadClass::*;
        for (class, tags, want) in [
            (Residential, &[("highway", "residential")][..], CLEARANCE_M),
            (
                Residential,
                &[("highway", "living_street")][..],
                CLEARANCE_M,
            ),
            (Trunk, &[("highway", "motorway")][..], CLEARANCE_M),
            (Service, &[("highway", "service")][..], CLEARANCE_M),
            (Primary, &[("highway", "primary")][..], CLEARANCE_M),
            (Track, &[("highway", "track")][..], TRACK_CLEARANCE_M),
            (Cycleway, &[("highway", "cycleway")][..], PATH_CLEARANCE_M),
            (
                Path,
                &[("highway", "footway"), ("bicycle", "yes")][..],
                PATH_CLEARANCE_M,
            ),
            (Path, &[("highway", "path")][..], PATH_CLEARANCE_M),
            (Path, &[("highway", "bridleway")][..], PATH_CLEARANCE_M),
            (Path, &[("highway", "steps")][..], PATH_CLEARANCE_M),
            (
                Residential,
                &[("highway", "pedestrian"), ("bicycle", "yes")][..],
                PATH_CLEARANCE_M,
            ),
        ] {
            let r = rules(class, tags);
            assert_eq!(headroom_m(class, Some(&r)), want, "{tags:?}");
        }
        // Without rules: by class alone.
        assert_eq!(headroom_m(Residential, None), CLEARANCE_M);
        assert_eq!(headroom_m(Track, None), TRACK_CLEARANCE_M);
        assert_eq!(headroom_m(Cycleway, None), PATH_CLEARANCE_M);
    }

    /// Q8 (c): a tagged `maxheight` wins over the class, in metres or feet
    /// and inches; `default`, `none`, `below_default` and nonsense count as
    /// untagged.
    #[test]
    fn a_tagged_maxheight_wins() {
        use RoadClass::*;
        let h = |class, v: &str| headroom_m(class, Some(&rules(class, &[("maxheight", v)])));
        assert_eq!(h(Cycleway, "2.8"), 2.8);
        assert_eq!(h(Residential, "3.8 m"), 3.8);
        assert_eq!(h(Track, "3.2"), 3.2);
        assert_eq!(h(Primary, "12'6\""), 3.81);
        assert_eq!(h(Path, "7'"), 2.13);
        for bad in ["default", "none", "below_default", "zwei Meter", "-1", "0"] {
            assert_eq!(h(Cycleway, bad), PATH_CLEARANCE_M, "{bad}");
            assert_eq!(h(Track, bad), TRACK_CLEARANCE_M, "{bad}");
            assert_eq!(h(Residential, bad), CLEARANCE_M, "{bad}");
        }
    }

    /// The solve's row and the finding use the lower way's headroom: a
    /// cycleway 3.5 m under a bridge's deck is short of a street's 4.5 m
    /// but meets its own 2.5 m; a tagged underpass of 3.8 m asks 3.8 m.
    #[test]
    fn rows_and_findings_use_the_lower_ways_headroom() {
        let g = over_class(0.0, RoadClass::Cycleway);
        let d = structure_depth_m(&g, 0);
        let mut g = over_class(3.5 + d, RoadClass::Cycleway);
        let c = crossings(&g, |_| 0);
        let h = by_class(&g);
        let rows = of_crossings(&g, &c, &h);
        assert!((rows[0].min_m - (PATH_CLEARANCE_M + d)).abs() < 1e-9);
        assert!(shortfalls(&g, &c, &h).is_empty());
        // The old 4.5 m for every way: short by 1 m.
        let all = vec![CLEARANCE_M; g.edges.len()];
        let s = shortfalls(&g, &c, &all);
        assert!((s[0].short_m() - 1.0).abs() < 1e-6, "{s:?}");
        // From the package's traffic rules: a 3.8 m sign on the cycleway.
        let mut t = TrafficData::default();
        t.edges.insert(
            g.edges[1].id,
            rules(
                RoadClass::Cycleway,
                &[("highway", "cycleway"), ("maxheight", "3.8")],
            ),
        );
        let h = of_package(&g, Some(&t));
        assert_eq!(h[1], 3.8);
        assert_eq!(h[0], CLEARANCE_M);
        let s = shortfalls(&g, &c, &h);
        assert_eq!(s.len(), 1);
        assert!((s[0].short_m() - 0.3).abs() < 1e-6, "{s:?}");
        assert_eq!(s[0].headroom_m, 3.8);
        // Raised to it: met.
        for p in &mut g.edges[0].profile {
            *p += 0.3;
        }
        assert!(shortfalls(&g, &c, &h).is_empty());
    }

    /// The build reads the same headroom from the OSM way's tags.
    #[test]
    fn of_osm_reads_the_ways_tags() {
        use crate::osm::Way;
        let mut g = over_class(6.0, RoadClass::Cycleway);
        g.edges[0].osm_way = 10;
        g.edges[1].osm_way = 11;
        let way = |id: i64, tags: &[(&str, &str)]| Way {
            id,
            nodes: Vec::new(),
            tags: tags
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
        };
        let osm = OsmData {
            ways: vec![
                way(10, &[("highway", "primary")]),
                way(11, &[("highway", "cycleway"), ("maxheight", "9'")]),
            ],
            ..Default::default()
        };
        let h = of_osm(&g, &osm);
        assert_eq!(h, vec![CLEARANCE_M, 2.74]);
        // A way not in the data: by class.
        g.edges[1].osm_way = 99;
        assert_eq!(of_osm(&g, &osm)[1], PATH_CLEARANCE_M);
    }
}
