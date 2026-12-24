//! Crossings without a junction, after the height solve (decided in chat
//! 2026-12-21; spec 4.8.6 *Rule: crossings without a junction*): where two
//! ways cross without a shared OSM node and without `bridge`, `tunnel` or
//! `layer`, the smaller way has dipped under the other in the solve
//! ([`crate::clearance`], the dip rows). This stage plans what the builder
//! draws there and counts it:
//!
//! - **an underpass** – the upper road crosses the opening on a short deck
//!   with abutments ([`crate::clearance::underpass_spans`]: a detected
//!   bridge span, so the bridge code draws deck, parapets and walls and the
//!   terrain is cut under it, not pulled up);
//! - **a tunnel by terrain cover** – where the natural ground covers the
//!   lower way over the whole width of the upper road
//!   ([`crate::clearance::dip_kind`]), a tunnel is allowed; it is counted
//!   and still gets the deck over the cut (a culvert through the
//!   embankment: an untagged way has no tunnel section of its own);
//! - **short** – a dip that could not reach its headroom within its ramps
//!   and the upper road's cap (`crossing.short`, listed with its place and
//!   OSM ways; never faked, never failing).

use ocw_world::graph::RoadGraph;
use ocw_world::junction::plan::Separation;

use crate::clearance::{self, DipKind, Shortfall};
use crate::osm::OsmData;

/// One dip: where, which ways, and how far apart they came out.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Dip {
    pub at: [f64; 2],
    pub upper: usize,
    pub lower: usize,
    /// The upper road's surface over the lower way's (m).
    pub gap_m: f64,
}

/// What the stage planned and found.
#[derive(Debug, Clone, Default)]
pub struct Dips {
    /// Crossings without a junction and without tags (each a dip).
    pub dipped: usize,
    /// Of them: under a deck, and under terrain cover.
    pub underpasses: usize,
    pub tunnels: usize,
    /// Of them: left without an opening for a deck (the ways less than
    /// the slab and a metre apart; all short).
    pub no_opening: usize,
    /// Of them: short of their headroom.
    pub short: Vec<Shortfall>,
    /// The upper roads' decks: (edge, from m, to m).
    pub spans: Vec<(usize, f64, f64)>,
    /// Every dip, the widest gap first.
    pub list: Vec<Dip>,
}

impl Dips {
    /// One line for the build log.
    pub fn summary(&self) -> String {
        format!(
            "crossings without a junction: {} dipped (the smaller way under), {} underpass(es) on a deck, {} tunnel(s) by terrain cover, {} without an opening, {} short of their headroom (crossing.short); {} deck span(s)",
            self.dipped,
            self.underpasses,
            self.tunnels,
            self.no_opening,
            self.short.len(),
            self.spans.len()
        )
    }
}

/// The dips of `g` (solved) with the build's crossings (the kept OSM
/// layers, [`crate::plan_check::plan_crossings`]) and headroom (the OSM
/// ways' tags); `ground` is the natural ground (the DEM).
pub fn plan(g: &RoadGraph, osm: &OsmData, ground: &impl Fn([f64; 2]) -> Option<f64>) -> Dips {
    let cs = crate::plan_check::plan_crossings(g);
    let headroom = clearance::of_osm(g, osm);
    of_crossings(g, &cs, &headroom, ground)
}

/// [`plan`] with the crossings and the headroom given.
pub fn of_crossings(
    g: &RoadGraph,
    cs: &[ocw_world::junction::plan::PlannedCrossing],
    headroom: &[f64],
    ground: &impl Fn([f64; 2]) -> Option<f64>,
) -> Dips {
    let mut d = Dips::default();
    let untagged: Vec<_> = cs
        .iter()
        .filter(|c| c.separation == Separation::Untagged)
        .cloned()
        .collect();
    d.dipped = untagged.len();
    d.short = clearance::shortfalls(g, &untagged, headroom);
    d.spans = clearance::underpass_spans(g, &untagged);
    for c in &untagged {
        let Some((up, low)) = clearance::upper_lower(g, c) else {
            continue;
        };
        let gap = g.edges[up.0].height_at(up.1).unwrap_or(0.0)
            - g.edges[low.0].height_at(low.1).unwrap_or(0.0);
        d.list.push(Dip {
            at: crate::surface_solve::point_along(&g.edges[low.0].points, low.1),
            upper: up.0,
            lower: low.0,
            gap_m: gap,
        });
        if gap < clearance::MIN_OPENING_M {
            d.no_opening += 1;
            continue;
        }
        match clearance::dip_kind(g, up, low, headroom[low.0], ground) {
            DipKind::Underpass => d.underpasses += 1,
            DipKind::Tunnel => d.tunnels += 1,
        }
    }
    d.list.sort_by(|a, b| {
        b.gap_m
            .total_cmp(&a.gap_m)
            .then((a.lower, a.upper).cmp(&(b.lower, b.upper)))
    });
    d
}
