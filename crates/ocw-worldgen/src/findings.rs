//! Findings, the quality level and the invariants of a world build (spec
//! 4.8.10 W1, decision Q4 (a) with the quality level, 2026-12-05).
//!
//! - **Classes.** Every lint check ([`crate::lint`]) belongs to an
//!   invariant of 4.8.10 part 7 ([`classify`]): a **safety** class (I1,
//!   I2, I4, I5, I9 buried, I10 – I12, I14, I16 – I24) fails the build at
//!   its first finding, a **quality** class (I3, I6 – I9 floating, I13,
//!   I15) is documented and counted against the world's quality level.
//!   Until the stage that owns a safety class is built (W2c, W4, W5) the class
//!   is *pending* ([`Gate::Pending`]): measured and reported as a safety
//!   finding, failing only with `--strict` – today's pipeline cannot hold
//!   it, and no world is built with it (Q1 (a)). I4 and I14 fail since W2
//!   (the road surface plan: every junction a surface, or reported), I5
//!   since W3 (the joint height solve: one height per vertex by
//!   construction), the road rules at 0 on the test builds (I20's open
//!   islands, I21's notches, I23, I16 across zone borders) since W2c (7);
//!   the other road rules wait for 4.8.10 Q11 ([`ROAD_RULES_OPEN`]).
//! - **Findings.** [`records`] turns a lint with every finding kept
//!   ([`crate::lint::lint_all`]) into one [`Record`] per finding: class,
//!   invariant, place (lat / lon, tile), size and unit, the road or
//!   junction with its OSM ways, the stage that caused it. `world-builder`
//!   writes them as `findings.jsonl`, one line each, per build.
//! - **The quality level** ([`quality_level`]): the share of the road
//!   length free of quality findings – a finding on a road marks its
//!   stretch, one at a junction the junction's arms (each to its junction
//!   surface's reach, at least [`JUNCTION_ARM_M`]), one off the roads (a
//!   building on a road) the nearest road ±[`POINT_REACH_M`] – per world
//!   and per class.
//! - **Acceptance** ([`accept`]): a world is accepted at its `quality_min`
//!   ([`check_quality_min`]: at least [`QUALITY_MIN_FLOOR`] %, default
//!   [`QUALITY_MIN_DEFAULT`] %), with no failing safety class, and no class
//!   below the last published version's level (the ratchet).
//! - **The profile ledger** ([`ProfileLedger`]): which stage wrote each
//!   road's profile last – the cause of `junction.height_mismatch` when the
//!   build checks it after every road-height stage ([`vertex_heights`]).

use std::collections::{BTreeMap, HashMap};

use ocw_world::geo::Projection;
use ocw_world::graph::RoadGraph;
use ocw_world::package::{TileKey, WorldPackage};
use serde::{Deserialize, Serialize};

use crate::lint::{Found, LintReport, Place};
use crate::spatial::SegmentIndex;

/// The lowest `quality_min` a world may set (%; Q4: "set the min. req. to
/// 80%").
pub const QUALITY_MIN_FLOOR: f64 = 80.0;
/// The default `quality_min` (%).
pub const QUALITY_MIN_DEFAULT: f64 = 80.0;
/// A finding at a junction marks each arm at least this far (m).
pub const JUNCTION_ARM_M: f64 = 10.0;
/// A finding off the roads marks the nearest road this far each side (m),
/// if one lies within [`POINT_NEAR_M`].
pub const POINT_REACH_M: f64 = 5.0;
pub const POINT_NEAR_M: f64 = 15.0;
/// Two levels closer than this count as equal in the ratchet (%).
pub const RATCHET_TOL_PCT: f64 = 0.01;

/// Safety or quality (Q4 (a)).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Safety,
    Quality,
}

/// Whether a safety class fails today's build.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gate {
    /// Fails the build at its first finding.
    Fail,
    /// Measured and reported; fails only with `--strict` until the named
    /// milestone of 4.8.10 builds the stage that owns it.
    Pending(&'static str),
}

/// What a lint check is (spec 4.8.10 part 7).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Class {
    /// The invariant (`I1` … `I23`).
    pub invariant: &'static str,
    /// The class name (one per invariant and kind of finding).
    pub name: &'static str,
    pub severity: Severity,
    /// The unit of a finding's size.
    pub unit: &'static str,
    /// The stage of today's pipeline that causes it (4.8.10 part 2).
    pub stage: &'static str,
    /// Safety classes: whether the build fails today.
    pub gate: Gate,
}

const fn safety(
    invariant: &'static str,
    name: &'static str,
    unit: &'static str,
    stage: &'static str,
    gate: Gate,
) -> Class {
    Class {
        invariant,
        name,
        severity: Severity::Safety,
        unit,
        stage,
        gate,
    }
}

const fn quality(
    invariant: &'static str,
    name: &'static str,
    unit: &'static str,
    stage: &'static str,
) -> Class {
    Class {
        invariant,
        name,
        severity: Severity::Quality,
        unit,
        stage,
        gate: Gate::Fail,
    }
}

const HEIGHTS: &str = "road heights (surface_solve, B3)";
const OUTLINES: &str = "junction outlines (ocw_world::junction)";
const TERRAIN: &str = "terrain (GraphTerrain, settle, smooth-terrain)";
const STRIPS: &str = "road strips and junction surfaces (separate pieces, W2c (2))";
/// The kerb classes of I20 (`kerb.on_road`, `kerb.end`, `island.open`) are
/// kept here but never measured while kerbs are off
/// (`ocw_world::road_dress::KERBS_ENABLED`, spec 4.8.10 W2d,
/// `ocw_render::road_rules::KERB_KEYS`): no build fails or reports on them.
/// So is `sidewalk.on_road` while sidewalks are off
/// (`ocw_world::road_dress::SIDEWALKS_ENABLED`,
/// `ocw_render::road_rules::SIDEWALK_KEYS`).
const DRESS: &str = "kerbs and sidewalks (per road piece, W2c (3))";
const MARKINGS: &str = "markings and crossings (per road piece, W2c (4))";

/// The road rules' lint keys (I16 across zone borders, I18 – I23) that
/// are not gates yet: not 0 on the test builds of W2c (7) (Liechtenstein,
/// Andorra, the Black Forest north cut), reported as pending safety classes
/// until 4.8.10 Q11 is decided. Every other road rule fails the build at
/// its first finding (W2c (7)).
pub const ROAD_RULES_OPEN: &[&str] = &[
    "junction.mouth_step",
    "road.end_step",
    "kerb.on_road",
    "sidewalk.on_road",
    "kerb.end",
    "surface.outline.spike",
    "marking.on_foreign_road",
    "crossing.cut",
    "crossing.twin",
];

/// What the open road rules wait for.
pub const ROAD_RULES_PENDING: &str = "4.8.10 Q11";

/// A road rule's class (W2c (7)): a gate, or pending while its key is in
/// [`ROAD_RULES_OPEN`].
fn road_rule(
    key: &str,
    invariant: &'static str,
    name: &'static str,
    unit: &'static str,
    stage: &'static str,
) -> Class {
    let gate = if ROAD_RULES_OPEN.contains(&key) {
        Gate::Pending(ROAD_RULES_PENDING)
    } else {
        Gate::Fail
    };
    safety(invariant, name, unit, stage, gate)
}

/// The classes of the general check *nothing obstructs the road* (4.8.6,
/// decided 2026-12-24; `ocw_render::road_rules::clear`) that are listed
/// only, with the stage they wait for; every other one fails the build.
pub const CLEAR_OPEN: &[(&str, &str)] = &[
    ("clear.building", "4.8.13 (buildings in the road, stage 2)"),
    ("clear.dress", "4.8.6 stage 4 (own verges, tubes, railings)"),
    (
        "clear.tunnel",
        "4.8.6 stage 4 (own verges, tubes, railings)",
    ),
    (
        "clear.bridge",
        "4.8.6 stage 4 (own verges, tubes, railings)",
    ),
    ("clear.in_tunnel", "4.8.6 stage 7 (the insides of tunnels)"),
    ("clear.post", "4.8.6 stage 5 (posts, hedges, lamps)"),
    ("clear.line", "4.8.6 stage 5 (posts, hedges, lamps)"),
    ("clear.lamp", "4.8.6 stage 5 (posts, hedges, lamps)"),
    ("clear.verge", "4.8.6 stage 5 (posts, hedges, lamps)"),
    ("clear.narrowed", "4.8.6 stage 6 (ways too close together)"),
    ("clear.vehicle", "4.8.6 Q3 (parked vehicles)"),
];

/// The class of a lint check key, `None` for keys that are no finding
/// (counts, lengths, a cause's breakdown of a parent key that is the
/// finding itself).
pub fn classify(key: &str) -> Option<Class> {
    use Gate::*;
    let k = key;
    Some(match k {
        "plants.on_road" => safety("I1", "plant_on_road", "m", "vegetation (road_clear)", Fail),
        // Nothing generated reaches into a tunnel's clear profile (decision
        // 2026-12-24, `ocw_world::tunnels::space`).
        "plants.in_tunnel" => safety(
            "I1",
            "plant_in_tunnel",
            "m",
            "vegetation (road_clear)",
            Fail,
        ),
        // No generated plant stands in a stream or pond with a bed (section
        // `WDET`; mapped trees stay where they are).
        "plants.in_water" => safety(
            "I1",
            "plant_in_water",
            "plant",
            "vegetation (road_clear)",
            Fail,
        ),
        // Lining, frame, floor, walls and ground close at every portal
        // (decision 2026-12-24, `ocw_render::portal_rules`).
        "portal.gap" => safety("I25", "portal_gap", "place", "tunnels (tunnel_mesh)", Fail),
        // … and nothing of it lies on the road in front of it.
        "portal.on_road" => safety("I25", "portal_on_road", "m", "tunnels (tunnel_mesh)", Fail),
        // Another tunnel's tube there: twin tunnels mapped in each other.
        "portal.tubes" => safety(
            "I25",
            "portal_tubes",
            "place",
            "tunnels (tunnel_mesh)",
            Pending("4.8.6 Q2"),
        ),
        // The earth over a portal ends on the ground, never in the air.
        "portal.rim" => safety("I25", "portal_rim", "m", "tunnels (portal_earth)", Fail),
        // A tube bare on the slope behind its portal although the hill is
        // closed there (`ocw_render::portal_earth`): another road over it
        // or right beside it leaves the earth no room.
        "portal.bare" => safety(
            "I25",
            "portal_bare",
            "m²",
            "tunnels (portal_earth)",
            Pending("4.8.6 Q2"),
        ),
        // No wall, railing or pillar on a road surface (decision
        // 2026-12-20, `world-builder walls-check`).
        "walls.on_road" => safety("I25", "wall_on_road", "m", "bridges (bridge_clip)", Fail),
        // Every way under another road stays open (decision 2026-12-23,
        // `ocw_render::passages`): something stands in its clear profile.
        "passage.closed" => safety(
            "I25",
            "passage_closed",
            "place",
            "openings (ocw-render passages)",
            Fail,
        ),
        // … or the two roads lie on each other where they cross: the
        // heights' part of the rule, not the openings'.
        "passage.no_gap" => safety(
            "I25",
            "passage_no_gap",
            "place",
            "heights (surface_solve, clearance)",
            Pending("4.8.6 Q2"),
        ),
        // … or two arms of one fork lie over each other.
        "passage.fork" => safety(
            "I25",
            "passage_fork",
            "place",
            "heights (surface_solve)",
            Pending("4.8.6 Q2"),
        ),
        // … or the tube of a twin tunnel stands in a tunnel.
        "passage.tubes" => safety(
            "I25",
            "passage_tubes",
            "place",
            "tunnels (tunnel_mesh)",
            Pending("4.8.6 Q2"),
        ),
        // Anything else in a road's clear profile (decision 2026-12-24).
        _ if k.starts_with("clear.") => safety(
            "I25",
            "road_obstructed",
            "m²",
            "what stands there (ocw-render road_rules::clear)",
            CLEAR_OPEN
                .iter()
                .find(|(c, _)| *c == k)
                .map_or(Fail, |(_, s)| Pending(s)),
        ),
        // A wall between two roads at different heights standing on the
        // lower one although there is room beside it (4.8.6 *Rule: the
        // wall stands beside the lower road*).
        "walls.on_road.beside" => safety(
            "I25",
            "wall_beside_on_road",
            "m",
            "road dress (ocw_world junction::ledge)",
            Fail,
        ),
        // The road dress's walls on another road without room for them:
        // lanes lying on each other at different heights (I18), squares,
        // mouths, forks – pending until 4.8.6 Q2.
        "walls.on_road.dress" => safety(
            "I25",
            "dress_wall_on_road",
            "m",
            "road dress (ocw-render road_rules::walls)",
            Pending("4.8.6 Q2"),
        ),
        // No concrete on a road surface (decision 2026-12-21): what is
        // left of the bridge decks as drawn and the road dress's verges,
        // walls, kerbs and sidewalks on a road lies on roads overlapping
        // at different heights – pending with the walls until 4.8.6 Q2.
        "concrete.on_road" => safety(
            "I25",
            "deck_on_road",
            "m²",
            "bridge decks (ocw-render bridges::settled_deck)",
            Pending("4.8.6 Q2"),
        ),
        "concrete.on_road.dress" => safety(
            "I25",
            "dress_on_road",
            "m²",
            "road dress (ocw-render road_rules::concrete)",
            Pending("4.8.6 Q2"),
        ),
        _ if k.starts_with("occupancy.on_road.") || k.starts_with("lamp.foot.in_") => safety(
            "I2",
            "object_on_road",
            "m",
            "placement (lamps, posts: occupancy)",
            Pending("W4"),
        ),
        "occupancy.building_on_road" => quality("I3", "building_on_road", "m", "buildings"),
        _ if k.starts_with("junction.no_surface.")
            && k != "junction.no_surface.a_straight_way_split" =>
        {
            safety("I4", "junction_without_surface", "", OUTLINES, Fail)
        }
        "junction.height_mismatch" => safety("I5", "vertex_height_mismatch", "m", HEIGHTS, Fail),
        "junction.seam" => quality("I6", "junction_seam", "m", HEIGHTS),
        "junction.overlap" => quality("I6", "junction_overlap", "m²", OUTLINES),
        "junction.mouth.above_main" => quality("I6", "mouth_above_main", "m", HEIGHTS),
        "road.vertical.kink.crease" | "road.vertical.kink.junction" => {
            quality("I6", "junction_kink", "points", HEIGHTS)
        }
        "junction.unsurfaced.step" => quality(
            "I6",
            "unsurfaced_step",
            "m",
            "junction outlines (no surface)",
        ),
        "junction.unsurfaced.overlap" => quality(
            "I6",
            "unsurfaced_overlap",
            "m²",
            "junction outlines (no surface)",
        ),
        "junction.unsurfaced.verge" => quality(
            "I6",
            "unsurfaced_verge",
            "m",
            "junction outlines (no surface)",
        ),
        _ if k.starts_with("road.steep.") => quality("I7", "steep_road", "%", HEIGHTS),
        _ if k.starts_with("road.vertical.grade_over_limit.") => {
            quality("I7", "grade_over_limit", "%", HEIGHTS)
        }
        "road.vertical.kink.other" => quality("I7", "kink", "points", HEIGHTS),
        "road.vertical.step" => quality("I7", "step", "m", HEIGHTS),
        "plan.surface_overlap" => quality("I6", "surface_overlap", "m²", OUTLINES),
        "crossing.untagged" => quality(
            "I8",
            "crossing_untagged",
            "",
            "road graph (crossings without layer / bridge / tunnel)",
        ),
        "crossing.clearance" => quality(
            "I8",
            "crossing_clearance",
            "m",
            "road heights at grade-separated crossings (surface_solve, B3)",
        ),
        "crossing.short" => quality(
            "I8",
            "crossing_short",
            "m",
            "crossings without a junction: the smaller way's dip (surface_solve, B3)",
        ),
        "road.crossing_step_untagged" => quality(
            "I8",
            "crossing_untagged",
            "m",
            "road graph (crossings without layer / bridge / tunnel)",
        ),
        _ if k.starts_with("road.buried.") => {
            safety("I9", "road_buried", "m", TERRAIN, Pending("W4"))
        }
        _ if k.starts_with("road.float.untagged.") => quality("I9", "road_floating", "m", TERRAIN),
        "road.over_water_untagged" => quality(
            "I9",
            "over_water_untagged",
            "",
            "bridge detection (bridges)",
        ),
        "water.on_land" | "water.missing" => {
            safety("I10", "water_vs_land", "", "water levels", Fail)
        }
        "water.river_uphill" | "water.lake_not_level" => {
            safety("I11", "water_level", "m", "water levels", Fail)
        }
        "tunnel.exposed" => safety("I12", "tunnel_exposed", "m", "tunnels", Fail),
        _ if k.starts_with("side.") => quality("I13", "junction_side", "", "junction sides"),
        "road.holes" => safety("I14", "road_hole", "m²", "road strips", Fail),
        "object.foot_off_ground" => quality("I15", "object_foot", "m", "placement"),
        // Buildings on slopes (spec 4.8.11 (d)): windows and doors of the
        // drawn houses under the drawn ground; the target is zero. A buried
        // window or door fails the build (none left in any world since the
        // window guard (c) and the door's shared ground reading).
        "building.window_buried" => safety(
            "I15",
            "window_buried",
            "m",
            "house drawing (ocw-render house_site)",
            Fail,
        ),
        "building.door_buried" => safety(
            "I15",
            "door_buried",
            "m",
            "house drawing (ocw-render house_site)",
            Fail,
        ),
        // The base per side (4.8.11, decision 2026-12-25): a plain base
        // taller than one storey and the plinth on a drawn wall.
        "building.base_over_storey" => safety(
            "I15",
            "base_over_storey",
            "m",
            "house drawing (ocw-render house_site)",
            Fail,
        ),
        _ if k.starts_with("seam.") => {
            safety("I16", "tile_seam", "m", "package tiles", Pending("W5"))
        }
        // The road rules R1 – R10 (4.8.10 part 6; W2c (0) counts them,
        // W2c (7) makes them gates): the classes at 0 on the test builds of
        // today's pipeline fail the build like I1 and I14; the others stay
        // reported until 4.8.10 Q11 is decided ([`ROAD_RULES_OPEN`]).
        "road.holes.zone_border" => road_rule(
            k,
            "I16",
            "zone_border_gap",
            "m",
            "UTM-zone borders (package cut)",
        ),
        "road.overlap" => road_rule(k, "I18", "road_overlap", "m²", STRIPS),
        // Ways over each other with less than a way's headroom between them.
        "road.overlap.apart" => safety(
            "I18",
            "road_overlap_apart",
            "m²",
            STRIPS,
            Pending("4.8.6 Q2"),
        ),
        "road.sliver" => safety("I24", "road_sliver", "m²", STRIPS, Pending("W2c")),
        "junction.mouth_step" => road_rule(k, "I19", "mouth_step", "m", HEIGHTS),
        "road.end_step" => road_rule(k, "I19", "end_step", "m", HEIGHTS),
        "kerb.on_road" => road_rule(k, "I20", "kerb_on_road", "m²", DRESS),
        "sidewalk.on_road" => road_rule(k, "I20", "sidewalk_on_road", "m²", DRESS),
        "island.open" => road_rule(k, "I20", "island_open", "m", DRESS),
        "kerb.end" => road_rule(k, "I20", "kerb_end", "m", DRESS),
        "surface.outline.spike" => road_rule(k, "I21", "outline_spike", "°", OUTLINES),
        "surface.outline.notch" => road_rule(k, "I21", "outline_notch", "m", OUTLINES),
        "marking.on_foreign_road" => road_rule(k, "I22", "marking_on_foreign_road", "m", MARKINGS),
        "crossing.cut" => road_rule(k, "I22", "crossing_cut", "m²", MARKINGS),
        "crossing.twin" => road_rule(k, "I22", "crossing_twin", "m", MARKINGS),
        "occupancy.barrier_on_road" => road_rule(
            k,
            "I23",
            "barrier_on_road",
            "m",
            "placement (barriers: occupancy)",
        ),
        "occupancy.barrier_on_sidewalk" => road_rule(
            k,
            "I23",
            "barrier_on_sidewalk",
            "m",
            "placement (barriers: occupancy)",
        ),
        // No fence in a fence (decision 2026-12-24): a barrier standing in
        // or on another one, as the apps take the obstacles.
        "occupancy.barrier_in_barrier" => safety(
            "I23",
            "barrier_in_barrier",
            "m",
            "placement (ocw_world obstacles::openings)",
            Fail,
        ),
        _ => return None,
    })
}

/// One finding as `findings.jsonl` writes it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Record {
    pub class: String,
    pub invariant: String,
    pub severity: Severity,
    /// The lint check (`road.vertical.kink.junction`, …).
    pub key: String,
    pub lat: f64,
    pub lon: f64,
    /// Package metres (x, z).
    pub x: f64,
    pub z: f64,
    /// The tile [x, z] it lies in.
    pub tile: [i32; 2],
    /// How bad: the kink's change of grade, the seam's step, …
    pub size: f64,
    pub unit: String,
    /// The road length (m) or area it covers, where the check has one.
    pub amount: f64,
    /// The road's or the junction arms' OSM ways.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub osm_ways: Vec<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edge: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vertex: Option<u32>,
    /// The stage that caused it.
    pub stage: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
}

/// The stage of a height mismatch by its cause (the lint's
/// `junction.height_mismatch` note: `cause: …`).
fn mismatch_stage(note: &str) -> Option<&'static str> {
    let cause = note.split("cause: ").nth(1)?.trim();
    Some(match cause {
        "bridge_deck" => "bridge decks (plan_span_profiles)",
        "tunnel" => "profiles (tunnel)",
        "region_border" => "transfer_profiles (context graph)",
        "side_path" => "reconcile_profiles (side paths)",
        "no_surface" => "reconcile_profiles (no junction surface)",
        "junction_surface" => "world patch heights / post-step junctions",
        _ => return None,
    })
}

/// Every classified finding of `r` (made with [`crate::lint::lint_all`]).
pub fn records(pkg: &WorldPackage, r: &LintReport) -> Vec<Record> {
    let proj = pkg.projection();
    let size = f64::from(pkg.tile_size_m);
    let g = pkg.graph.as_deref();
    r.found
        .iter()
        .filter_map(|f| record(f, &proj, size, g))
        .collect()
}

fn record(f: &Found, proj: &Projection, size: f64, g: Option<&RoadGraph>) -> Option<Record> {
    let c = classify(&f.key)?;
    let (lat, lon) = proj.unproject(f.case.at);
    let tile = TileKey::containing(f.case.at, size);
    let (mut ways, mut edge, mut vertex) = (Vec::new(), None, None);
    match f.place {
        Place::Edge { edge: e, .. } => {
            edge = Some(e);
            if let Some(e) = g.and_then(|g| g.edges.get(e as usize)) {
                ways.push(e.osm_way);
            }
        }
        Place::Vertex(v) => {
            vertex = Some(v);
            if let Some(g) = g {
                for e in &g.edges {
                    if (e.from.0 == v || e.to.0 == v) && !ways.contains(&e.osm_way) {
                        ways.push(e.osm_way);
                    }
                }
            }
        }
        Place::Point => {}
    }
    if ways.is_empty() && f.case.osm != 0 {
        ways.push(f.case.osm);
    }
    let stage = if c.invariant == "I5" {
        mismatch_stage(&f.case.note).unwrap_or(c.stage)
    } else {
        c.stage
    };
    Some(Record {
        class: c.name.to_string(),
        invariant: c.invariant.to_string(),
        severity: c.severity,
        key: f.key.clone(),
        lat,
        lon,
        x: f.case.at[0],
        z: f.case.at[1],
        tile: [tile.x, tile.z],
        size: f.case.value,
        unit: c.unit.to_string(),
        amount: f.amount,
        osm_ways: ways,
        edge,
        vertex,
        stage: stage.to_string(),
        note: f.case.note.clone(),
    })
}

/// The records as JSON lines.
pub fn jsonl(records: &[Record]) -> String {
    let mut s = String::new();
    for r in records {
        s.push_str(&serde_json::to_string(r).expect("record to JSON"));
        s.push('\n');
    }
    s
}

/// One class's level.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ClassLevel {
    pub invariant: String,
    pub severity: Option<Severity>,
    pub findings: usize,
    /// Road length touched by its findings (m).
    pub affected_m: f64,
    /// Share of the road length free of them (%).
    pub level_pct: f64,
}

/// Findings of one tile (the dashboard's map layer).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct TileCount {
    pub tile: [i32; 2],
    pub lat: f64,
    pub lon: f64,
    pub safety: usize,
    pub quality: usize,
}

/// The quality level of a world (`quality.json`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct QualityLevel {
    /// The road length the level is measured on (m; every edge but
    /// tunnels).
    pub road_m: f64,
    /// Share of that length free of quality findings (%).
    pub level_pct: f64,
    /// Per class (quality and safety classes alike; the level counts the
    /// quality classes only).
    pub classes: BTreeMap<String, ClassLevel>,
    /// Safety findings per class.
    pub safety: BTreeMap<String, usize>,
    pub tiles: Vec<TileCount>,
}

impl QualityLevel {
    pub fn safety_total(&self) -> usize {
        self.safety.values().sum()
    }
}

/// Merged length of intervals.
fn union_len(mut v: Vec<(f64, f64)>) -> f64 {
    v.retain(|i| i.1 > i.0);
    v.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut total = 0.0;
    let mut cur: Option<(f64, f64)> = None;
    for (a, b) in v {
        match cur {
            Some((ca, cb)) if a <= cb => cur = Some((ca, cb.max(b))),
            Some((ca, cb)) => {
                total += cb - ca;
                cur = Some((a, b));
            }
            None => cur = Some((a, b)),
        }
    }
    if let Some((a, b)) = cur {
        total += b - a;
    }
    total
}

/// How far each edge's ends belong to their junction (m; [from, to]): the
/// junction surface's mouth plus blend where there is one, at least
/// [`JUNCTION_ARM_M`], at most the edge.
fn arm_reach(pkg: &WorldPackage, g: &RoadGraph) -> Vec<[f64; 2]> {
    let reaches = crate::lint::junction_reaches(pkg, g);
    g.edges
        .iter()
        .zip(reaches)
        .map(|(e, (r, _))| {
            let len = e.length_m();
            r.map(|x| x.unwrap_or(0.0).max(JUNCTION_ARM_M).min(len))
        })
        .collect()
}

/// The stretches (from, to in m) of each edge a set of findings touches.
type Stretches = HashMap<usize, Vec<(f64, f64)>>;

/// The quality level of `pkg` from its findings (spec 4.8.10 Q4 (a)).
pub fn quality_level(pkg: &WorldPackage, r: &LintReport) -> QualityLevel {
    let mut q = QualityLevel::default();
    let proj = pkg.projection();
    let size = f64::from(pkg.tile_size_m);
    let Some(g) = pkg.graph.as_deref() else {
        q.level_pct = 100.0;
        return q;
    };
    let lens: Vec<f64> = g.edges.iter().map(|e| e.length_m()).collect();
    let counted = |e: usize| !g.edges[e].tunnel;
    q.road_m = (0..g.edges.len())
        .filter(|&e| counted(e))
        .map(|e| lens[e])
        .sum();
    let reach = arm_reach(pkg, g);
    let adj = g.adjacency();
    let index = SegmentIndex::new(g, 20.0, counted);
    // Marks per class and edge, and all quality marks per edge.
    let mut marks: BTreeMap<&'static str, Stretches> = BTreeMap::new();
    let mut all: Stretches = HashMap::new();
    let mut tiles: BTreeMap<(i32, i32), (usize, usize)> = BTreeMap::new();
    for f in &r.found {
        let Some(c) = classify(&f.key) else { continue };
        // This is a list of actual slopes, including mountain paths that
        // follow their terrain. None of those observations alone is a
        // defect. Existing grade limits, kinks and steps still count.
        if c.name == "steep_road" {
            continue;
        }
        let entry = q
            .classes
            .entry(c.name.to_string())
            .or_insert_with(|| ClassLevel {
                invariant: c.invariant.to_string(),
                severity: Some(c.severity),
                ..Default::default()
            });
        entry.findings += 1;
        let t = TileKey::containing(f.case.at, size);
        let tc = tiles.entry((t.x, t.z)).or_default();
        if c.severity == Severity::Safety {
            *q.safety.entry(c.name.to_string()).or_default() += 1;
            tc.0 += 1;
        } else {
            tc.1 += 1;
        }
        let mut stretches: Vec<(usize, f64, f64)> = Vec::new();
        match f.place {
            Place::Edge { edge, from_m, to_m } => stretches.push((edge as usize, from_m, to_m)),
            Place::Vertex(v) => {
                for &e in adj.get(v as usize).into_iter().flatten() {
                    let ed = &g.edges[e];
                    if ed.from.0 == v {
                        stretches.push((e, 0.0, reach[e][0]));
                    }
                    if ed.to.0 == v {
                        stretches.push((e, lens[e] - reach[e][1], lens[e]));
                    }
                }
            }
            Place::Point => {
                if let Some(h) = index
                    .near(g, f.case.at, POINT_NEAR_M)
                    .into_iter()
                    .min_by(|a, b| a.dist.total_cmp(&b.dist))
                {
                    stretches.push((h.edge, h.along - POINT_REACH_M, h.along + POINT_REACH_M));
                }
            }
        }
        for (e, a, b) in stretches {
            if e >= g.edges.len() || !counted(e) {
                continue;
            }
            let iv = (a.max(0.0), b.min(lens[e]));
            marks
                .entry(c.name)
                .or_default()
                .entry(e)
                .or_default()
                .push(iv);
            if c.severity == Severity::Quality {
                all.entry(e).or_default().push(iv);
            }
        }
    }
    let total = q.road_m.max(1e-9);
    let level =
        |m: HashMap<usize, Vec<(f64, f64)>>| -> f64 { m.into_values().map(union_len).sum::<f64>() };
    for (name, m) in marks {
        let affected = level(m);
        if let Some(cl) = q.classes.get_mut(name) {
            cl.affected_m = affected;
            cl.level_pct = 100.0 * (1.0 - affected / total).max(0.0);
        }
    }
    for cl in q.classes.values_mut() {
        if cl.affected_m == 0.0 {
            cl.level_pct = 100.0;
        }
    }
    q.level_pct = 100.0 * (1.0 - level(all) / total).max(0.0);
    q.tiles = tiles
        .into_iter()
        .map(|((x, z), (s, k))| {
            let o = TileKey { x, z }.origin(size);
            let (lat, lon) = proj.unproject([o[0] + size / 2.0, o[1] + size / 2.0]);
            TileCount {
                tile: [x, z],
                lat,
                lon,
                safety: s,
                quality: k,
            }
        })
        .collect();
    q
}

/// A world's `quality_min` checked (Q4 (a): at least 80 %, at most 100 %).
pub fn check_quality_min(v: f64) -> Result<f64, String> {
    if !v.is_finite() || v > 100.0 {
        return Err(format!(
            "quality_min {v} %: must be a share of at most 100 %"
        ));
    }
    if v < QUALITY_MIN_FLOOR {
        return Err(format!(
            "quality_min {v} % is refused: a world needs at least {QUALITY_MIN_FLOOR} % of its road length free of quality findings (spec 4.8.10 Q4)"
        ));
    }
    Ok(v)
}

/// How strictly the safety classes are applied.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Mode {
    /// The classes with [`Gate::Fail`] fail; pending ones are reported.
    #[default]
    Fail,
    /// Every safety class fails, pending ones too.
    Strict,
    /// Nothing fails (`--report-only`: to measure).
    Report,
}

impl std::str::FromStr for Mode {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        match s {
            "fail" => Ok(Self::Fail),
            "strict" => Ok(Self::Strict),
            "report" | "report-only" => Ok(Self::Report),
            _ => Err(format!("{s}: fail, strict or report")),
        }
    }
}

/// Whether a safety finding of class `c` fails a build in `mode`.
pub fn fails(c: &Class, mode: Mode) -> bool {
    c.severity == Severity::Safety
        && match mode {
            Mode::Report => false,
            Mode::Strict => true,
            Mode::Fail => c.gate == Gate::Fail,
        }
}

/// The verdict on a world (Q4 (a)).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Acceptance {
    pub quality_min: f64,
    pub level_pct: f64,
    /// Safety classes that fail (class, findings).
    pub safety_failures: Vec<(String, usize)>,
    /// Safety classes reported but pending (class, findings, milestone).
    pub safety_pending: Vec<(String, usize, String)>,
    /// Classes below the last published version (class, then %, now %).
    pub ratchet_failures: Vec<(String, f64, f64)>,
    pub accepted: bool,
}

/// Whether a world with level `q` is accepted at `quality_min`, in `mode`,
/// never worse than `published` (the last published version's level).
pub fn accept(
    q: &QualityLevel,
    quality_min: f64,
    published: Option<&QualityLevel>,
    mode: Mode,
) -> Acceptance {
    let mut a = Acceptance {
        quality_min,
        level_pct: q.level_pct,
        ..Default::default()
    };
    for (name, &n) in &q.safety {
        if n == 0 {
            continue;
        }
        let Some(c) = class_by_name(name) else {
            continue;
        };
        if fails(&c, mode) {
            a.safety_failures.push((name.clone(), n));
        } else if let Gate::Pending(m) = c.gate {
            a.safety_pending.push((name.clone(), n, m.to_string()));
        }
    }
    if let Some(p) = published {
        for (name, then) in &p.classes {
            if then.severity != Some(Severity::Quality) {
                continue;
            }
            let now = q.classes.get(name).map_or(100.0, |c| c.level_pct);
            if now + RATCHET_TOL_PCT < then.level_pct {
                a.ratchet_failures.push((name.clone(), then.level_pct, now));
            }
        }
        if q.level_pct + RATCHET_TOL_PCT < p.level_pct {
            a.ratchet_failures
                .push(("(all)".into(), p.level_pct, q.level_pct));
        }
    }
    a.accepted = a.safety_failures.is_empty()
        && a.ratchet_failures.is_empty()
        && q.level_pct + 1e-9 >= quality_min;
    a
}

/// Every class name with its class (for [`accept`]).
const KEYS: &[&str] = &[
    "clear.detail",
    "clear.tunnel.other",
    "plants.on_road",
    "plants.in_tunnel",
    "plants.in_water",
    "portal.gap",
    "portal.on_road",
    "portal.tubes",
    "portal.bare",
    "portal.rim",
    "walls.on_road",
    "passage.closed",
    "passage.no_gap",
    "passage.fork",
    "passage.tubes",
    "walls.on_road.beside",
    "walls.on_road.dress",
    "concrete.on_road",
    "concrete.on_road.dress",
    "occupancy.on_road.lamp",
    "occupancy.building_on_road",
    "junction.no_surface.x",
    "junction.height_mismatch",
    "junction.seam",
    "junction.overlap",
    "junction.mouth.above_main",
    "road.vertical.kink.junction",
    "junction.unsurfaced.step",
    "junction.unsurfaced.overlap",
    "junction.unsurfaced.verge",
    "road.steep.profile",
    "road.vertical.grade_over_limit.other",
    "road.vertical.kink.other",
    "road.vertical.step",
    "road.crossing_step_untagged",
    "road.buried.untagged",
    "road.float.untagged.x",
    "road.over_water_untagged",
    "water.on_land",
    "water.river_uphill",
    "tunnel.exposed",
    "side.gap",
    "road.holes",
    "object.foot_off_ground",
    "building.window_buried",
    "building.door_buried",
    "building.base_over_storey",
    "seam.terrain",
    "lamp.foot.in_carriageway",
    "water.missing",
    "water.lake_not_level",
    "road.vertical.kink.crease",
    "plan.surface_overlap",
    "crossing.clearance",
    "crossing.short",
    "road.holes.zone_border",
    "road.overlap",
    "road.overlap.apart",
    "junction.mouth_step",
    "road.end_step",
    "kerb.on_road",
    "sidewalk.on_road",
    "island.open",
    "kerb.end",
    "surface.outline.spike",
    "surface.outline.notch",
    "marking.on_foreign_road",
    "crossing.cut",
    "crossing.twin",
    "occupancy.barrier_on_road",
    "occupancy.barrier_on_sidewalk",
    "occupancy.barrier_in_barrier",
    "road.sliver",
];

/// The class of a class name.
pub fn class_by_name(name: &str) -> Option<Class> {
    KEYS.iter()
        .filter_map(|k| classify(k))
        .find(|c| c.name == name)
}

/// The quality minimum of a world: `--quality-min` over the recipe's over
/// the default, checked.
pub fn quality_min(given: Option<f64>, recipe: Option<f64>) -> Result<f64, String> {
    check_quality_min(given.or(recipe).unwrap_or(QUALITY_MIN_DEFAULT))
}

// --- the build's own checks ------------------------------------------------

/// Which stage wrote each road's profile last (spec 4.8.10 W1: the cause
/// of a height mismatch). [`ProfileLedger::record`] after every stage that
/// may write road heights.
#[derive(Debug, Clone, Default)]
pub struct ProfileLedger {
    prints: Vec<u64>,
    last: Vec<&'static str>,
}

fn profile_print(p: &[f64]) -> u64 {
    // FNV-1a over the bits: deterministic everywhere.
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for v in p {
        for b in v.to_bits().to_le_bytes() {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
    }
    h
}

impl ProfileLedger {
    pub fn new() -> Self {
        Self::default()
    }

    /// Notes `stage` as the writer of every profile that changed since the
    /// last record (all of them the first time); the number changed.
    pub fn record(&mut self, stage: &'static str, g: &RoadGraph) -> usize {
        let mut changed = 0;
        if self.prints.len() != g.edges.len() {
            self.prints = vec![0; g.edges.len()];
            self.last = vec![""; g.edges.len()];
        }
        for (i, e) in g.edges.iter().enumerate() {
            let p = profile_print(&e.profile);
            if p != self.prints[i] || self.last[i].is_empty() {
                self.prints[i] = p;
                self.last[i] = stage;
                changed += 1;
            }
        }
        changed
    }

    /// The stage that wrote edge `e`'s profile last.
    pub fn last(&self, e: usize) -> Option<&'static str> {
        self.last.get(e).copied().filter(|s| !s.is_empty())
    }
}

/// A vertex whose roads end at different heights (I5), with the stage
/// that wrote the farthest one last.
#[derive(Debug, Clone, PartialEq)]
pub struct Mismatch {
    pub vertex: usize,
    pub at: [f64; 2],
    pub spread_m: f64,
    pub edge: usize,
    pub osm_way: i64,
    pub stage: Option<&'static str>,
}

/// Height tolerance at a vertex (m; the lint's).
pub const VERTEX_TOL_M: f64 = 0.05;

/// I5 on a graph: every vertex where the profile ends of its roads (no
/// tunnels) differ by more than [`VERTEX_TOL_M`], with the stage from the
/// ledger.
pub fn vertex_heights(g: &RoadGraph, ledger: Option<&ProfileLedger>) -> Vec<Mismatch> {
    let adj = g.adjacency();
    let mut out = Vec::new();
    for (v, edges) in adj.iter().enumerate() {
        let ends: Vec<(usize, f64)> = edges
            .iter()
            .filter_map(|&ei| {
                let e = &g.edges[ei];
                let y = if e.from.0 as usize == v {
                    e.profile.first()
                } else {
                    e.profile.last()
                };
                y.map(|&y| (ei, y))
            })
            .collect();
        if ends.len() < 2 {
            continue;
        }
        let lo = ends.iter().map(|e| e.1).fold(f64::INFINITY, f64::min);
        let hi = ends.iter().map(|e| e.1).fold(f64::NEG_INFINITY, f64::max);
        if hi - lo <= VERTEX_TOL_M {
            continue;
        }
        let mut hs: Vec<f64> = ends.iter().map(|e| e.1).collect();
        hs.sort_by(f64::total_cmp);
        let median = hs[hs.len() / 2];
        let odd = ends
            .iter()
            .max_by(|a, b| (a.1 - median).abs().total_cmp(&(b.1 - median).abs()))
            .map_or(edges[0], |e| e.0);
        out.push(Mismatch {
            vertex: v,
            at: g.vertices[v],
            spread_m: hi - lo,
            edge: odd,
            osm_way: g.edges[odd].osm_way,
            stage: ledger.and_then(|l| l.last(odd)),
        });
    }
    out
}

/// The roads whose profile a stage other than the joint height solve
/// wrote last (spec 4.8.10 Q2 (b): "do the roads only once" – nothing
/// writes a road height after B3): (edge, that stage).
pub fn written_after_b3(ledger: &ProfileLedger, edges: usize) -> Vec<(usize, &'static str)> {
    (0..edges)
        .filter_map(|e| {
            let s = ledger.last(e)?;
            (!crate::surface_solve::is_b3(s)).then_some((e, s))
        })
        .collect()
}

/// The check that B3 wrote every road last, after `stage`: a road written
/// later fails the build (except with [`Mode::Report`]).
pub fn check_b3_last(stage: &str, g: &RoadGraph, ledger: &ProfileLedger, mode: Mode) -> StageCheck {
    let mut c = StageCheck {
        stage: stage.to_string(),
        ..Default::default()
    };
    let after = written_after_b3(ledger, g.edges.len());
    if let Some(&(e, by)) = after.first() {
        c.counts
            .insert("heights_written_after_b3".into(), after.len());
        if mode != Mode::Report {
            let edge = &g.edges[e];
            c.failure = Some((
                "heights_written_after_b3".into(),
                format!(
                    "Q2 (b): {} road profiles written after the height solve, the first by {by} (edge {e}, way {}) – the roads are made once",
                    after.len(),
                    edge.osm_way
                ),
            ));
        }
    }
    c
}

/// The result of the checks after one stage.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct StageCheck {
    pub stage: String,
    /// Findings per class.
    pub counts: BTreeMap<String, usize>,
    /// The first finding of a class that fails (its class and text).
    pub failure: Option<(String, String)>,
}

impl StageCheck {
    pub fn summary(&self) -> String {
        if self.counts.is_empty() {
            return format!("invariants after {}: clean", self.stage);
        }
        let list: Vec<String> = self
            .counts
            .iter()
            .map(|(k, n)| format!("{k} {n}"))
            .collect();
        format!("invariants after {}: {}", self.stage, list.join(", "))
    }
}

/// I5 after a road-height stage (the graph of the build).
pub fn check_graph(stage: &str, g: &RoadGraph, ledger: &ProfileLedger, mode: Mode) -> StageCheck {
    let mut c = StageCheck {
        stage: stage.to_string(),
        ..Default::default()
    };
    let class = classify("junction.height_mismatch").expect("I5");
    for m in vertex_heights(g, Some(ledger)) {
        *c.counts.entry(class.name.to_string()).or_default() += 1;
        if c.failure.is_none() && fails(&class, mode) {
            c.failure = Some((
                class.name.to_string(),
                format!(
                    "I5: vertex {} at {:.1},{:.1}: roads end {:.2} m apart (way {}, profile written last by {})",
                    m.vertex,
                    m.at[0],
                    m.at[1],
                    m.spread_m,
                    m.osm_way,
                    m.stage.unwrap_or("?")
                ),
            ));
        }
    }
    c
}

/// The checks of a lint (whole or a part) after a stage.
pub fn check_report(stage: &str, pkg: &WorldPackage, r: &LintReport, mode: Mode) -> StageCheck {
    let mut c = StageCheck {
        stage: stage.to_string(),
        ..Default::default()
    };
    let proj = pkg.projection();
    for f in &r.found {
        let Some(class) = classify(&f.key) else {
            continue;
        };
        if class.severity != Severity::Safety {
            continue;
        }
        *c.counts.entry(class.name.to_string()).or_default() += 1;
        if c.failure.is_none() && fails(&class, mode) {
            let (lat, lon) = proj.unproject(f.case.at);
            c.failure = Some((
                class.name.to_string(),
                format!(
                    "{}: {} at {lat:.5},{lon:.5} ({:.1},{:.1}): {:.2} {} {}",
                    class.invariant,
                    f.key,
                    f.case.at[0],
                    f.case.at[1],
                    f.case.value,
                    class.unit,
                    f.case.note
                ),
            ));
        }
    }
    c
}

#[cfg(test)]
mod tests;
