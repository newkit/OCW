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
//! - **Without a junction, the smaller way dips under** (decided in chat
//!   2026-12-21; spec 4.8.6 *Rule: crossings without a junction*): two
//!   ways crossing without a shared node and without `bridge`, `tunnel`
//!   or `layer` ([`Separation::Untagged`]) never meet at one height. The
//!   order [`over_rank`] decides which passes over – motorway and main
//!   roads, then the other roads, then tracks, then cycle and foot paths
//!   (OSM's tags win wherever they separate the two) – and the lower way
//!   gets a *dip* row ([`Clearance::dip`]): its headroom and the
//!   underpass deck's depth ([`underpass_depth_m`]) under the upper road,
//!   at the crossing and under both edges of the upper carriageway. The
//!   height solve lowers the lower way with gentle ramps (cycle and foot
//!   paths at most [`crate::surface_solve::DIP_GRADE`]) and lets the
//!   upper road rise only within its cap; the builder draws the upper
//!   road on a short deck over the opening ([`underpass_spans`]) – a
//!   tunnel only where the natural terrain covers the lower way over the
//!   whole width ([`dip_kind`]). What cannot reach its headroom is
//!   listed (`crossing.short`), never faked.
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

use crate::bridges::{ABUTMENT_M, choose_structure, deck_thickness_m, max_span_m};
use crate::osm::{OsmData, Way};
use crate::profile::MAX_GRADE;
use crate::surface_solve::{Clearance, DIP_GRADE, DIP_STEEPER, MAIN_CAP_M};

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
    deck_depth_m(edge.class, edge.length_m())
}

/// The depth under the surface of a deck `len` metres long carrying a
/// road of `class` without bridge tags, as [`crate::bridges::make_bridges`]
/// builds it (m).
pub fn deck_depth_m(class: RoadClass, len: f64) -> f64 {
    let len = len.max(1.0);
    let (structure, material, _) = choose_structure(None, class, len);
    let bays = (len / max_span_m(structure, material)).ceil().max(1.0);
    deck_thickness_m(structure, material, len / bays)
        + f64::from(ocw_world::bridges::DECK_TOP_BELOW_M)
}

// --- crossings without a junction: the smaller way dips under ---------------

/// The order of the ways at a crossing without a junction (decided
/// 2026-12-21, rule 2): the group – motorway and main roads (3), the
/// other roads (2), tracks (1), cycle and foot paths (0) – then the class
/// inside it. The higher passes over.
pub fn over_rank(c: RoadClass) -> (u8, u8) {
    use RoadClass::*;
    let group = match c {
        Trunk | Primary | Secondary | Tertiary => 3,
        Unclassified | Residential | Service => 2,
        Track => 1,
        Cycleway | Path => 0,
    };
    let class = match c {
        Trunk => 9,
        Primary => 8,
        Secondary => 7,
        Tertiary => 6,
        Unclassified => 5,
        Residential => 4,
        Service => 3,
        Track => 2,
        Cycleway => 1,
        Path => 0,
    };
    (group, class)
}

/// The sine of the angle between edges `a` and `b` at `sa` and `sb`
/// metres along them (1: at right angles; at least [`MIN_SIN`]).
pub fn crossing_sin(g: &RoadGraph, (a, sa): (usize, f64), (b, sb): (usize, f64)) -> f64 {
    let dir = |e: usize, s: f64| {
        let pts = &g.edges[e].points;
        let len = g.edges[e].length_m();
        let p = crate::surface_solve::point_along(pts, (s - 1.0).clamp(0.0, len));
        let q = crate::surface_solve::point_along(pts, (s + 1.0).clamp(0.0, len));
        let (dx, dz) = (q[0] - p[0], q[1] - p[1]);
        let l = dx.hypot(dz).max(1e-9);
        [dx / l, dz / l]
    };
    let (u, v) = (dir(a, sa), dir(b, sb));
    (u[0] * v[1] - u[1] * v[0]).abs().max(MIN_SIN)
}

/// The most oblique crossing an underpass is planned for (sin 15°): the
/// opening of a more oblique one is as long as at 15°.
pub const MIN_SIN: f64 = 0.26;
/// The opening reaches this far beyond the lower way's conformed corridor
/// on each side, before the abutment (m; the terrain cut of a clean build).
pub const OPENING_MARGIN_M: f64 = 0.5;
/// An underpass deck is at most this long (m): longer, it is listed as
/// the deck the builder would need (a very oblique crossing).
pub const MAX_UNDERPASS_M: f64 = 60.0;

/// The half length of the underpass deck along the upper road: the lower
/// way's carriageway and the corridor the terrain is conformed to
/// ([`crate::package::conform_m`]) and [`OPENING_MARGIN_M`], across the
/// upper road at the crossing's angle, and an abutment beyond
/// ([`ABUTMENT_M`]).
pub fn underpass_half_m(g: &RoadGraph, upper: (usize, f64), lower: (usize, f64)) -> f64 {
    let low = &g.edges[lower.0];
    let (shoulder, _) = crate::package::conform_m(low.class);
    let open = low.width_m / 2.0 + shoulder + OPENING_MARGIN_M;
    (open / crossing_sin(g, upper, lower) + ABUTMENT_M).min(MAX_UNDERPASS_M / 2.0)
}

/// The depth of the underpass deck the upper road crosses on (m).
pub fn underpass_depth_m(g: &RoadGraph, upper: (usize, f64), lower: (usize, f64)) -> f64 {
    deck_depth_m(
        g.edges[upper.0].class,
        2.0 * underpass_half_m(g, upper, lower),
    )
}

/// How the lower way passes under at a crossing without a junction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum DipKind {
    /// Under a short deck (or culvert) with walls: the upper road's opening.
    Underpass,
    /// Under terrain that covers it over the whole width of the upper road
    /// (a hill, rock or an embankment): a tunnel is allowed there.
    Tunnel,
}

/// The cover a tunnel needs over the lower way's headroom (m): the roof
/// slab.
pub const TUNNEL_COVER_M: f64 = SLAB_M;

/// Whether the lower way at a dip crossing may be a tunnel (rule 6 of
/// 2026-12-21): only where the **natural ground** (`ground`: the DEM, not
/// a deck or the roads' conformed terrain) lies at least its headroom and
/// [`TUNNEL_COVER_M`] above the lower way's surface over the whole
/// opening under the upper road (every metre of the lower way within
/// [`underpass_half_m`] of the crossing). A bridge deck alone is no
/// cover: under it the ground is the ground beneath.
pub fn dip_kind(
    g: &RoadGraph,
    upper: (usize, f64),
    lower: (usize, f64),
    headroom_m: f64,
    ground: impl Fn([f64; 2]) -> Option<f64>,
) -> DipKind {
    let low = &g.edges[lower.0];
    let up = &g.edges[upper.0];
    let sin = crossing_sin(g, upper, lower);
    let half = (up.width_m / 2.0 + OPENING_MARGIN_M) / sin;
    let len = low.length_m();
    let steps = (2.0 * half).ceil().max(1.0) as usize;
    for k in 0..=steps {
        let s = lower.1 - half + 2.0 * half * k as f64 / steps as f64;
        if !(0.0..=len).contains(&s) {
            continue;
        }
        let p = crate::surface_solve::point_along(&low.points, s);
        let (Some(gr), Some(h)) = (ground(p), low.height_at(s)) else {
            return DipKind::Underpass;
        };
        if gr < h + headroom_m + TUNNEL_COVER_M {
            return DipKind::Underpass;
        }
    }
    DipKind::Tunnel
}

/// A dip gets its deck only where the two ways lie this far apart at
/// least (m: the slab and a metre of opening); closer, the roads are
/// drawn as solved and the crossing is listed short.
pub const MIN_OPENING_M: f64 = SLAB_M + 1.0;

/// The stretches of upper road the builder puts on an underpass deck,
/// one per dip crossing of `crossings` whose separation on `g`'s
/// (solved) heights leaves an opening (at least [`SLAB_M`] and a metre):
/// `(edge, from m, to m)`, [`underpass_half_m`] each side of the crossing
/// – continued onto the next edge where the upper road is split at a
/// vertex of two edges, cut at a junction.
pub fn underpass_spans(g: &RoadGraph, crossings: &[PlannedCrossing]) -> Vec<(usize, f64, f64)> {
    let adj = g.adjacency();
    let mut out: Vec<(usize, f64, f64)> = Vec::new();
    for c in crossings
        .iter()
        .filter(|c| c.separation == Separation::Untagged)
    {
        let Some((up, low)) = upper_lower(g, c) else {
            continue;
        };
        let (Some(hu), Some(hl)) = (
            g.edges[up.0].height_at(up.1),
            g.edges[low.0].height_at(low.1),
        ) else {
            continue;
        };
        if hu - hl < MIN_OPENING_M {
            continue;
        }
        let half = underpass_half_m(g, up, low);
        let len = g.edges[up.0].length_m();
        out.push((up.0, (up.1 - half).max(0.0), (up.1 + half).min(len)));
        // Beyond a plain split of the upper road: on along the next edge.
        for (over, at_from) in [(half - up.1, true), (up.1 + half - len, false)] {
            if over <= 0.5 {
                continue;
            }
            let e = &g.edges[up.0];
            let v = if at_from { e.from } else { e.to };
            let list = &adj[v.0 as usize];
            if list.len() != 2 {
                continue;
            }
            let Some(&next) = list.iter().find(|&&o| o != up.0) else {
                continue;
            };
            let n = &g.edges[next];
            if n.bridge || n.tunnel {
                continue;
            }
            let nl = n.length_m();
            if n.from == v {
                out.push((next, 0.0, over.min(nl)));
            } else {
                out.push((next, (nl - over).max(0.0), nl));
            }
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)));
    out
}

/// The separation a crossing needs (m): the lower way's headroom and the
/// upper structure – the deck of a bridge, the slab of a tunnel's roof or
/// a layer, the underpass deck where the lower way dips.
fn need_m(g: &RoadGraph, c: &PlannedCrossing, up: (usize, f64), low: (usize, f64), h: f64) -> f64 {
    if c.separation == Separation::Untagged {
        h + underpass_depth_m(g, up, low)
    } else {
        required_m(g, up.0, h)
    }
}

/// The surface-to-surface separation a crossing needs (m): the lower
/// way's headroom and the upper road's structure.
pub fn required_m(g: &RoadGraph, upper: usize, headroom_m: f64) -> f64 {
    headroom_m + structure_depth_m(g, upper)
}

/// The crossing's (upper, lower) ends, each (edge, metres along it).
/// Without a junction and without tags the order of [`over_rank`] decides
/// (a tie: the higher, as below). Two bridges (or two tunnels) on one OSM layer have no upper road in
/// the plan ([`PlannedCrossing::upper`] `None`), yet one of them passes
/// over the other: the one whose surface is higher there on `g`'s heights
/// (the reference profiles before the solve, the solved ones after it;
/// on a tie the heavier class, then the lower edge index) – so the solve
/// keeps them the clearance apart instead of letting them meet, and the
/// measurement asks the same of the finished graph.
pub fn upper_lower(g: &RoadGraph, c: &PlannedCrossing) -> Option<((usize, f64), (usize, f64))> {
    let u = match (c.separation, c.upper) {
        // No junction and no tags: the order of 2026-12-21.
        (Separation::Untagged, _) => {
            let [(a, _), (b, _)] = c.edges;
            let (ra, rb) = (over_rank(g.edges[a].class), over_rank(g.edges[b].class));
            match ra.cmp(&rb) {
                std::cmp::Ordering::Greater => a,
                std::cmp::Ordering::Less => b,
                std::cmp::Ordering::Equal => higher_of(g, c),
            }
        }
        (_, Some(u)) => u,
        (_, None) => higher_of(g, c),
    };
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
    /// Neither bridge, tunnel nor layer (`crossing.untagged`): the smaller
    /// way dips under (2026-12-21); close, it could not reach its headroom
    /// (`crossing.short`).
    Untagged,
}

impl CloseKind {
    pub fn label(self) -> &'static str {
        match self {
            CloseKind::Separated => "separated (bridge, tunnel or layer)",
            CloseKind::SameLayer => "two bridges or tunnels on one layer",
            CloseKind::Untagged => "untagged, the smaller way dipping under (crossing.short)",
        }
    }
}

/// A crossing without a shared vertex whose surfaces are closer than the
/// lower way's headroom and the upper structure ([`close_crossings`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CloseCrossing {
    pub at: [f64; 2],
    /// The upper and the lower edge (untagged: by [`over_rank`]).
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
        let Some(((up, su), (low, sl))) = upper_lower(g, c) else {
            continue;
        };
        let (Some(hu), Some(hl)) = (g.edges[up].height_at(su), g.edges[low].height_at(sl)) else {
            continue;
        };
        let need = need_m(g, c, (up, su), (low, sl), headroom[low]);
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

/// One clearance row per crossing without a shared vertex – separated by
/// OSM (the upper road from the tags, or the higher of two bridges or
/// tunnels on one layer) or untagged (a dip: the order of [`over_rank`],
/// three rows: the crossing and both edges of the upper carriageway);
/// `headroom` by edge index ([`of_osm`], [`of_package`], [`by_class`]).
pub fn of_crossings(
    g: &RoadGraph,
    crossings: &[PlannedCrossing],
    headroom: &[f64],
) -> Vec<Clearance> {
    let mut out = Vec::new();
    for c in crossings {
        let Some((upper, lower)) = upper_lower(g, c) else {
            continue;
        };
        let min_m = need_m(g, c, upper, lower, headroom[lower.0]);
        let dip = c.separation == Separation::Untagged;
        // A dip that its ramps cannot reach (the two ways meet at a shared
        // vertex a few metres away) gets no rows: it is listed short as it
        // is (`crossing.short`), and the solve is not pulled at for nothing.
        if dip && dip_reach_m(g, upper, lower) < min_m {
            continue;
        }
        out.push(Clearance {
            upper,
            lower,
            min_m,
            dip,
        });
        // A dip keeps its headroom under both edges of the upper
        // carriageway too (the opening's floor, not only its middle).
        if dip {
            let off =
                (g.edges[upper.0].width_m / 2.0 + OPENING_MARGIN_M) / crossing_sin(g, upper, lower);
            let len = g.edges[lower.0].length_m();
            for s in [lower.1 - off, lower.1 + off] {
                if (0.0..=len).contains(&s) {
                    out.push(Clearance {
                        upper,
                        lower: (lower.0, s),
                        min_m,
                        dip,
                    });
                }
            }
        }
    }
    out
}

/// All rows of a graph: of its crossings, and of the decks over the side of
/// a way they do not cross.
pub fn rows(g: &RoadGraph, crossings: &[PlannedCrossing], headroom: &[f64]) -> Vec<Clearance> {
    let mut out = of_crossings(g, crossings, headroom);
    out.extend(of_overhangs(g, crossings, headroom));
    out
}

/// A way beside a bridge is looked at this far apart, and the bridge (m) …
const SIDE_LOOK_M: f64 = 4.0;
const SIDE_DECK_M: f64 = 1.0;
/// … where the two carriageways lie nearer to each other than this (m) in
/// plan: the deck is wider than its lanes by its edge beam.
const SIDE_BEAM_M: f64 = 0.5;
/// The row lifts the two ways apart by at most this much more than they
/// are (m): a bridge that begins beside a road is no crossing.
pub const SIDE_LIFT_M: f64 = 1.5;
/// … but at least to this (m): a rider under the deck
/// (`ocw_render::passages::RIDER_M`, 1.9 m, and the deck's own depth).
pub const SIDE_ROOM_M: f64 = 3.1;
/// A bridge this much over the way beside it (m) lies over it: lower it
/// begins there.
const SIDE_GAP_M: f64 = 1.5;

/// Rows for every bridge whose deck hangs over the side of a way it does not
/// cross (the middles never meet, so no crossing asks for a clearance): the
/// deck's underside was 1.5 m over the lane (Andorra, way 182549282 under
/// way 173168849; way 23925255 beside way 173168854, 1.3 m). Only ways that
/// lie under it already ([`SIDE_GAP_M`]), and at most [`SIDE_LIFT_M`] more
/// than now or [`SIDE_ROOM_M`].
pub fn of_overhangs(
    g: &RoadGraph,
    crossings: &[PlannedCrossing],
    headroom: &[f64],
) -> Vec<Clearance> {
    const CELL_M: f64 = 16.0;
    let cell = |p: [f64; 2]| p.map(|v| (v / CELL_M).floor() as i64);
    let looks = |e: usize, step: f64| {
        let len = g.edges[e].length_m();
        let n = (len / step).ceil().max(1.0) as usize;
        (0..=n).map(move |k| len * k as f64 / n as f64)
    };
    /// A bridge's edge, the metres along it and the point there.
    type Look = (usize, f64, [f64; 2]);
    let mut decks: HashMap<[i64; 2], Vec<Look>> = HashMap::new();
    for (i, e) in g.edges.iter().enumerate() {
        if !e.bridge || e.points.len() < 2 || e.profile.is_empty() {
            continue;
        }
        for s in looks(i, SIDE_DECK_M) {
            let p = crate::surface_solve::point_along(&e.points, s);
            decks.entry(cell(p)).or_default().push((i, s, p));
        }
    }
    if decks.is_empty() {
        return Vec::new();
    }
    let crossed: std::collections::HashSet<[usize; 2]> = crossings
        .iter()
        .map(|c| {
            let (a, b) = (c.edges[0].0, c.edges[1].0);
            [a.min(b), a.max(b)]
        })
        .collect();
    let mut out = Vec::new();
    for (l, e) in g.edges.iter().enumerate() {
        if e.bridge || e.tunnel || e.points.len() < 2 || e.profile.is_empty() {
            continue;
        }
        for sl in looks(l, SIDE_LOOK_M) {
            // The nearest place of each bridge.
            let mut nearest: std::collections::BTreeMap<usize, (f64, f64)> = Default::default();
            let q = crate::surface_solve::point_along(&e.points, sl);
            let c = cell(q);
            for d in (-1..=1).flat_map(|i| (-1..=1).map(move |k| [c[0] + i, c[1] + k])) {
                for &(u, su, p) in decks.get(&d).into_iter().flatten() {
                    let up = &g.edges[u];
                    let off = (p[0] - q[0]).hypot(p[1] - q[1]);
                    let ends = [up.from, up.to];
                    if off > (up.width_m + e.width_m) / 2.0 + SIDE_BEAM_M
                        || ends.contains(&e.from)
                        || ends.contains(&e.to)
                        || crossed.contains(&[u.min(l), u.max(l)])
                    {
                        continue;
                    }
                    let w = nearest.entry(u).or_insert((off, su));
                    if off < w.0 {
                        *w = (off, su);
                    }
                }
            }
            for (u, (_, su)) in nearest {
                let (Some(hu), Some(hl)) = (g.edges[u].height_at(su), e.height_at(sl)) else {
                    continue;
                };
                let gap = hu - hl;
                let min_m = required_m(g, u, headroom[l]).min(SIDE_ROOM_M.max(gap + SIDE_LIFT_M));
                if gap >= SIDE_GAP_M && min_m > gap + TOLERANCE_M {
                    out.push(Clearance {
                        upper: (u, su),
                        lower: (l, sl),
                        min_m,
                        dip: false,
                    });
                }
            }
        }
    }
    out
}

/// The most two ways crossing without a junction can be apart at the
/// crossing where they also share a vertex: each rising from it at its
/// steepest ramp – a cycle or foot path at [`DIP_GRADE`] (or its own
/// grade there and [`DIP_STEEPER`]), the others at their class limit
/// ([`MAX_GRADE`]); the upper road no more than twice its cap at the dip.
/// Infinite where they share none.
pub fn dip_reach_m(g: &RoadGraph, upper: (usize, f64), lower: (usize, f64)) -> f64 {
    let (eu, el) = (&g.edges[upper.0], &g.edges[lower.0]);
    let ramp = |e: usize, from: bool, d: f64| {
        let edge = &g.edges[e];
        if !matches!(edge.class, RoadClass::Path | RoadClass::Cycleway) {
            return MAX_GRADE * d;
        }
        let len = edge.length_m();
        let (a, b) = if from { (0.0, d) } else { (len - d, len) };
        let own = match (edge.height_at(a), edge.height_at(b)) {
            (Some(ha), Some(hb)) if d > 0.0 => ((hb - ha) / d).abs(),
            _ => 0.0,
        };
        DIP_GRADE.max(own + DIP_STEEPER) * d
    };
    let mut best = f64::INFINITY;
    for (vu, fu) in [(eu.from, true), (eu.to, false)] {
        for (vl, fl) in [(el.from, true), (el.to, false)] {
            if vu != vl {
                continue;
            }
            let du = if fu { upper.1 } else { eu.length_m() - upper.1 };
            let dl = if fl { lower.1 } else { el.length_m() - lower.1 };
            // The upper road is capped at the dip ([`MAIN_CAP_M`] within
            // [`crate::surface_solve::DIP_CAP_M`]): it gives at most the
            // cap at the crossing and the cap at the shared vertex.
            let up = ramp(upper.0, fu, du.max(0.0)).min(2.0 * MAIN_CAP_M);
            best = best.min(up + ramp(lower.0, fl, dl.max(0.0)));
        }
    }
    best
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
        let need = need_m(g, c, up, low, headroom[low.0]);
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

    /// 2026-12-21: an untagged crossing is a dip – the primary passes
    /// over the street, which needs its 4.5 m and the underpass deck;
    /// three dip rows (the crossing and both edges of the carriageway);
    /// 3 m apart it is short (`crossing.short`).
    #[test]
    fn untagged_crossings_are_dips_by_the_order() {
        let mut g = over(3.0);
        g.edges[0].bridge = false;
        let c = crossings(&g, |_| 0);
        assert_eq!(c[0].separation, Separation::Untagged);
        let h = by_class(&g);
        let rows = of_crossings(&g, &c, &h);
        assert_eq!(rows.len(), 3, "{rows:?}");
        let need = CLEARANCE_M + underpass_depth_m(&g, (0, 100.0), (1, 100.0));
        for r in &rows {
            assert!(r.dip);
            assert_eq!((r.upper.0, r.lower.0), (0, 1));
            assert!((r.min_m - need).abs() < 1e-9);
        }
        let s = shortfalls(&g, &c, &h);
        assert_eq!(s.len(), 1);
        assert_eq!(s[0].how, Separation::Untagged);
        assert!((s[0].short_m() - (need - 3.0)).abs() < 1e-6);
        // The order, not the heights: the street 3 m above the primary
        // still passes under it.
        let mut h2 = g.clone();
        h2.edges[1].profile.fill(6.0);
        let rows = of_crossings(&h2, &c, &h);
        assert_eq!((rows[0].upper.0, rows[0].lower.0), (0, 1));
        // The underpass deck: the street's corridor and the abutments.
        let spans = underpass_spans(&g, &c);
        assert_eq!(spans.len(), 1);
        let half = underpass_half_m(&g, (0, 100.0), (1, 100.0));
        assert!((spans[0].2 - spans[0].1 - 2.0 * half).abs() < 1e-9);
        assert!((half - (2.5 + 4.0 + OPENING_MARGIN_M + ABUTMENT_M)).abs() < 1e-9);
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

    /// Andorra, 42.5184 N 1.5557 E (2026-12-26): a slip road's bridge runs
    /// along the side of a street 3 m lower, its deck 1.5 m over the lane.
    /// The middles never meet, so nothing asked for a clearance.
    #[test]
    fn a_deck_over_the_side_of_a_way_asks_for_room() {
        let v = [
            [0.0, 0.0],
            [40.0, 0.0],
            [0.0, 5.0],
            [40.0, 5.0],
            [0.0, 30.0],
            [40.0, 30.0],
        ];
        let lane = |h: f64, a, b| Road::straight(&v, a, b, RoadClass::Primary, 7.5, move |_| h);
        let world = |h: f64| {
            let mut g = graph(&v, vec![lane(3.0, 0, 1), lane(h, 2, 3), lane(h, 4, 5)]);
            g.edges[0].bridge = true;
            g
        };
        // (As the build asks for them.)
        let rows = |g: &RoadGraph| rows(g, &crossings(g, |_| 0), &by_class(g));
        let r = rows(&world(0.0));
        // All along it, as it hangs over all of it.
        assert_eq!(r.len(), 11, "{r:?}");
        assert_eq!((r[0].upper.0, r[0].lower.0, r[0].dip), (0, 1, false));
        assert!((r[0].min_m - (3.0 + SIDE_LIFT_M)).abs() < 1e-9, "{r:?}");
        // Hardly over it: a rider's room at least.
        let r = rows(&world(1.4));
        assert!((r[0].min_m - SIDE_ROOM_M).abs() < 1e-9, "{r:?}");
        // The lanes just clear of each other, the deck's beam not.
        let mut g = world(0.0);
        for p in g.edges[1].points.iter_mut() {
            p[1] = 7.9;
        }
        assert_eq!(rows(&g).len(), 11);
        for p in g.edges[1].points.iter_mut() {
            p[1] = 8.1;
        }
        assert!(rows(&g).is_empty());
        // Beside each other at one height, or far above: nothing.
        assert!(rows(&world(2.5)).is_empty());
        assert!(rows(&world(-4.0)).is_empty());
    }
}
