//! `world-builder walls-check`: no wall, railing or pillar on a rideable
//! road surface (the world-building rule of 2026-12-20). Two sources of
//! walls, each tested where it is made:
//!
//! - **the bridges' structures** – railings, truss sides, covered bridges'
//!   board walls and posts, abutments, piers, arches, suspension towers –
//!   by the test the world builder cuts them back with
//!   (`ocw_world::bridge_clip::structure_conflicts`, the road surface of
//!   the plant rule with the stored places): stored geometry, so a package
//!   built before the clip (no railing runs, section `BRRL`) needs a
//!   rebuild;
//! - **the road dress's walls** – the lips, skirts and retaining walls of
//!   the strips, junction surfaces and places – on the meshes both apps
//!   draw (`ocw_render::road_rules::walls`, the tiles meshed headless as
//!   for the holes, I14, and the road rules): a wall standing on another
//!   piece's carriageway, not hidden under a third road's surface.
//!
//! And the other way round, **the ways under other roads** (decision
//! 2026-12-23, spec 4.8.6 *Rule: a way under a road stays open*): the
//! clear profile of every way that passes under another road, swept
//! through everything drawn there (`ocw_render::passages::
//! measure_passages`: road dress, bridges, tunnels, terrain). A passage
//! with something standing in it fails; decks lower than the headroom,
//! roads lying on each other, forks and serpentines with one leg over the
//! other and twin tunnels standing in each other are listed.
//!
//! **The tunnels' portals** (decision 2026-12-24, spec 3.2 *Tunnels*, *The
//! portals close*): rays from the rider's eye round every portal, inside
//! and in front of it (`ocw_render::portal_rules`); one that leaves between
//! lining, frame, floor, walls and ground fails the package.
//!
//! And everything else (*Rule: nothing obstructs the road*, 2026-12-24):
//! the clear profile of every rideable way swept through all that is drawn
//! or collided there ([`crate::clear_cmd`]).
//!
//! Beside them, a count of the roads that cross without a shared OSM node
//! yet lie closer than the clearance (the lower way's headroom and the
//! upper structure, spec 4.8.10 B3, Q8 (c); `ocw_worldgen::clearance::
//! close_crossings`): by how the plan keeps them apart – separated by a
//! bridge, tunnel or layer but short, two bridges or tunnels on one layer,
//! untagged (the smaller way dipping under, 2026-12-21) – listed with
//! their places, never failing (the separated ones are the lint's
//! `crossing.clearance`, the untagged ones short of their headroom its
//! `crossing.short`).
//!
//! A package with a bridge structure on a road fails (exit 1), and so does
//! one with a road dress wall on a road where the rule of 4.8.6 *The wall
//! stands beside the lower road* gives the room for it
//! (`walls.on_road.beside`, [`Why::Open`]). Where that rule cannot – the
//! ways' lanes lie on each other, a square lies on a road, a junction's
//! mouth, a fork ([`Why`]) – the walls are listed by reason and fail only
//! with `--strict` ([`DRESS_PENDING`]). `check`, `verify` and `publish` run
//! the same test, and `package` ends with it (I25; [`check`]); the build
//! scripts run `walls-check` beside `plants-check`.
//!
//! And **no fence in a fence** (decision 2026-12-24): no barrier stands in or
//! on another one ([`crate::fences_cmd`]).

use std::collections::BTreeMap;
use std::path::Path;

use crate::clear_cmd::Clear;
use crate::fences_cmd::Fences;
use ocw_render::junction_mesh::PackageJunctions;
use ocw_render::passages::{CLOSED, FORK, LOW, NO_GAP, TUBES};
use ocw_render::portal_rules::{self, CROSSED, GAP, ON_ROAD, RIM};
use ocw_render::road_rules::{AllRules, RuleFinding, RuleReport, Who, measure_all, sweep_log};
use ocw_world::WorldPackage;
use ocw_world::bridge_clip::{StructureConflict, structure_conflicts};
use ocw_world::graph::{Edge, RoadGraph};
use ocw_world::junction::JunctionSet;
use ocw_world::junction::ledge::{ALONG_DEG, MAX_UP_M, Stretch};
use ocw_world::road_layers::RoadLayers;
use ocw_worldgen::clearance::{CloseCrossing, CloseKind};
use ocw_worldgen::lint::{Case, LintReport, Place};

/// The road dress's walls that no narrowing puts beside the road ([`Why`])
/// are measured and listed by reason but fail a package only with
/// `--strict` until this is decided.
pub const DRESS_PENDING: &str = "4.8.6 Q2";

/// Why a wall of the road dress still stands on a road.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Why {
    /// A square or a junction surface lies on or under a road: they are
    /// drawn whole.
    Surface,
    /// The two ways are mapped so close that their lanes lie on each other
    /// ([`ocw_world::junction::ledge::Need::no_room`]).
    NoRoom,
    /// Beside a junction surface's mouth or a square, where the road is
    /// drawn whole.
    Mouth,
    /// The upper road is [`MAX_UP_M`] or more above: a way under a road
    /// ([`NO_GAP`], [`FORK`]).
    Under,
    /// Two arms of one fork, or a way turning back on itself: their heights
    /// are wrong there, as at [`FORK`].
    Fork,
    /// The roads come level there: a kerb's height ([`LEVEL_M`]).
    Level,
    /// The ways cross.
    Cross,
    /// None of these: the wall should stand beside the road; fails.
    Open,
}

impl Why {
    pub fn label(self) -> &'static str {
        match self {
            Why::Surface => "a square or junction surface at another height",
            Why::NoRoom => "the ways' lanes lie on each other",
            Why::Mouth => "at a junction's mouth",
            Why::Under => "a way under a road without its headroom",
            Why::Fork => "arms of one fork or a way turning back",
            Why::Level => "roads coming level (a kerb's height)",
            Why::Cross => "crossing ways",
            Why::Open => "with room beside the road",
        }
    }
}

/// Near a mouth a road has not its full room yet (m).
const MOUTH_M: f64 = 10.0;
/// Up to this height the step between two roads is a low kerb (m).
const LEVEL_M: f64 = 0.2;
/// The heights of a fork's arms may be wrong this far from it (m).
const FORK_M: f64 = 40.0;
/// How far round a wall between two pieces their roads are looked for (m).
const JOINT_M: f64 = 6.0;

/// Why the wall `f` stands there, and how the roads lie (for the report).
fn why(g: &RoadGraph, set: &JunctionSet, f: &RuleFinding) -> (Why, String) {
    let p = [f.at[0], f.at[2]];
    let lower = f.other.and_then(|o| o.edge());
    if lower.is_none() || matches!(f.who, Who::Place(_) | Who::Patch(_)) {
        return (Why::Surface, String::new());
    }
    let lower = lower.unwrap_or_default();
    // A joint between pieces: the higher roads beside the lower one there.
    let uppers: Vec<usize> = match f.who.edge() {
        Some(e) => vec![e],
        None => (0..g.edges.len())
            .filter(|&e| e != lower && near(&g.edges[e], p, JOINT_M))
            .collect(),
    };
    let mut out = (Why::Open, String::new());
    for u in uppers {
        let (l, h) = (&g.edges[lower], &g.edges[u]);
        // The arms' common node, near the wall.
        let fork = u == lower
            || [l.from, l.to].into_iter().any(|v| {
                let c = g.vertices[v.0 as usize];
                (v == h.from || v == h.to) && (c[0] - p[0]).hypot(c[1] - p[1]) <= FORK_M
            });
        let Some(b) = set.beside_at(g, lower, u, p) else {
            if fork && out.0 > Why::Fork {
                out.0 = Why::Fork;
            }
            continue;
        };
        let needs = set.ledge_needs(g, lower);
        let n = needs.len().saturating_sub(1).max(1) as f64;
        let i = (b.s[0] / g.edges[lower].length_m().max(1e-9) * n).round() as usize;
        let none = |mouth: bool| {
            needs
                .iter()
                .skip(i.saturating_sub(3))
                .take(7)
                .flatten()
                .any(|x| x.other as usize == u && x.no_room() && x.mouth == mouth)
        };
        let w = if b.angle_deg > ALONG_DEG {
            Why::Cross
        } else if b.up_m >= MAX_UP_M {
            Why::Under
        } else if none(false) {
            Why::NoRoom
        } else if none(true) || b.mouth_m <= MOUTH_M {
            Why::Mouth
        } else if fork {
            Why::Fork
        } else if b.up_m.abs() <= LEVEL_M {
            Why::Level
        } else {
            Why::Open
        };
        let text = format!(
            "{:.2} m higher, {:.0}°, edges {:.2} m apart as mapped, {:.2} m as drawn, {:.1} m from a mouth",
            b.up_m, b.angle_deg, b.gap_m, b.drawn_m, b.mouth_m
        );
        if out.1.is_empty() || w < out.0 {
            out = (w, text);
        }
    }
    out
}

/// Whether `e` comes within `m` of `p`.
fn near(e: &Edge, p: [f64; 2], m: f64) -> bool {
    e.points.windows(2).any(|w| {
        let (dx, dz) = (w[1][0] - w[0][0], w[1][1] - w[0][1]);
        let (px, pz) = (p[0] - w[0][0], p[1] - w[0][1]);
        let t = ((px * dx + pz * dz) / (dx * dx + dz * dz).max(1e-9)).clamp(0.0, 1.0);
        (px - dx * t).hypot(pz - dz * t) <= m + 0.5 * e.width_m
    })
}

/// What the check found in a package.
pub struct Walls {
    pub structures: Vec<StructureConflict>,
    pub dress: RuleReport,
    /// The faces that are not road lying on a road surface (decision
    /// 2026-12-21: no concrete on a road; `concrete.on_road`): bridge
    /// decks as drawn and the road dress's verges, walls, kerbs and
    /// sidewalks – what is left lies on roads overlapping at different
    /// heights, pending with the walls ([`DRESS_PENDING`]).
    pub concrete: RuleReport,
    /// The ways passing under other roads: what stands in their clear
    /// profile, and how many there are.
    pub passages: RuleReport,
    pub passage_count: usize,
    /// The portals of tunnels with a gap between lining, frame, floor,
    /// walls and ground (decision 2026-12-24, `portal.gap`), and how many
    /// portals there are.
    pub portals: RuleReport,
    pub portal_count: usize,
    /// Bridges in the package, and whether any has stored railing runs
    /// (section `BRRL`: built with the railing clip of 2026-12-20).
    pub bridges: usize,
    pub clipped: bool,
    /// Crossings without a shared vertex closer than their clearance
    /// (report only), and how many crossings there are.
    pub close: Vec<CloseCrossing>,
    pub crossings: usize,
    /// Of the crossings: those without bridge, tunnel or layer, where the
    /// smaller way dips under (2026-12-21).
    pub untagged: usize,
    /// The roads beside each other at different heights, with the room made
    /// for the wall between them and what is missing (spec 4.8.6 *Rule: the
    /// wall stands beside the lower road*).
    pub beside: Vec<Stretch>,
    /// Why each of `dress`'s walls stands there, and how the roads lie …
    pub why: Vec<(Why, String)>,
    /// … and why each of `concrete`'s faces lies there.
    pub why_concrete: Vec<(Why, String)>,
    /// Barriers standing in or on another one (decision 2026-12-24).
    pub fences: Fences,
}

impl Walls {
    /// The road dress's walls on a road where there is room beside it.
    pub fn unexplained(&self) -> usize {
        self.why.iter().filter(|w| w.0 == Why::Open).count()
    }

    /// Whether the package fails: a bridge structure on a road, or a road
    /// dress wall with room beside the road, always; one without only with
    /// `strict` (pending, [`DRESS_PENDING`]).
    pub fn fails(&self, strict: bool) -> bool {
        !self.structures.is_empty()
            || self.unexplained() > 0
            || self.passages_of(CLOSED) > 0
            || PORTAL_GATES.iter().any(|k| self.portals_of(k) > 0)
            || !self.fences.read.is_empty()
            || (strict && (!self.dress.findings.is_empty() || !self.concrete.findings.is_empty()))
    }

    /// The tunnels' portals under `key`.
    fn portals_of(&self, key: &str) -> usize {
        self.portals
            .findings
            .iter()
            .filter(|f| f.key == key)
            .count()
    }

    /// The passages' findings of a kind.
    pub fn passages_of(&self, key: &str) -> usize {
        self.passages
            .findings
            .iter()
            .filter(|f| f.key == key)
            .count()
    }

    /// The places where a bridge deck as drawn lies on a road surface.
    pub fn decks_on_road(&self) -> usize {
        self.concrete
            .findings
            .iter()
            .filter(|f| matches!(f.who, Who::Bridge(_)))
            .count()
    }

    /// The places, and m², of the road dress lying on another road.
    pub fn dress_on_road(&self) -> (usize, f64) {
        self.concrete
            .findings
            .iter()
            .filter(|f| !matches!(f.who, Who::Bridge(_)))
            .fold((0, 0.0), |(n, a), f| (n + 1, a + f64::from(f.value)))
    }

    /// Structures on a road in a package without railing runs: built
    /// before the clip, a rebuild cures them.
    pub fn rebuild_needed(&self) -> bool {
        !self.structures.is_empty() && !self.clipped
    }

    /// The counts per kind: the bridges' parts by their label, the road
    /// dress's walls (places, metres).
    pub fn by_kind(&self, pkg: &WorldPackage) -> BTreeMap<String, (usize, f64)> {
        let mut out: BTreeMap<String, (usize, f64)> = BTreeMap::new();
        for c in &self.structures {
            let e = out
                .entry(format!("bridge {}", c.part.label(structure(pkg, c))))
                .or_default();
            e.0 += 1;
        }
        for f in &self.dress.findings {
            let e = out
                .entry(format!("road dress wall ({})", piece(f.who)))
                .or_default();
            e.0 += 1;
            e.1 += f64::from(f.value);
        }
        for f in &self.concrete.findings {
            let part = f.note.split(" of ").nth(1).unwrap_or("face");
            let e = out.entry(format!("{part} on a road")).or_default();
            e.0 += 1;
            e.1 += f64::from(f.value);
        }
        out
    }
}

fn structure(pkg: &WorldPackage, c: &StructureConflict) -> ocw_world::bridges::BridgeStructure {
    pkg.bridges
        .as_ref()
        .and_then(|b| b.get(&c.tile))
        .and_then(|l| l.get(c.index))
        .map_or(ocw_world::bridges::BridgeStructure::Beam, |b| b.structure)
}

/// Which piece drew a wall.
fn piece(w: Who) -> &'static str {
    match w {
        Who::Edge(_) | Who::Loose(..) => "strip",
        Who::Patch(_) => "junction surface",
        Who::Place(_) => "place",
        Who::Joint => "joint",
        Who::Bridge(_) => "bridge",
    }
}

/// A piece for the report: an edge's OSM way, class, width and height
/// there.
pub(crate) fn describe(pkg: &WorldPackage, w: Who) -> String {
    match w
        .edge()
        .and_then(|e| pkg.graph.as_deref().and_then(|g| g.edges.get(e)))
    {
        Some(e) => format!(
            "way {} {:?} {:.1} m{}{}",
            e.osm_way,
            e.class,
            e.width_m,
            if e.bridge { " bridge" } else { "" },
            if e.tunnel { " tunnel" } else { "" }
        ),
        None => match (w, pkg.graph.as_deref()) {
            (Who::Bridge(b), Some(g)) if g.edges.get(b as usize).is_some() => {
                format!("the bridge of way {}", g.edges[b as usize].osm_way)
            }
            _ => format!("{w:?}"),
        },
    }
}

/// What the surface under a structure is.
fn surface(c: &StructureConflict) -> String {
    match (c.hit.edge, c.hit.vertex, c.hit.place) {
        (Some(e), _, _) => format!("the carriageway of edge {e}"),
        (_, Some(v), _) => format!("the junction surface of vertex {v}"),
        (_, _, Some(p)) => format!("place {p}"),
        _ => "a road".into(),
    }
}

/// Measures `pkg`: the bridges' structures, then the road dress's walls.
pub fn measure(pkg: &WorldPackage) -> (Walls, Clear) {
    let bridges = pkg.bridges.as_ref();
    let AllRules {
        passages: (passages, passage_count),
        portals: (portals, portal_count),
        walls: dress,
        concrete,
        clear,
        beside,
    } = measure_all(pkg);
    // (After the sweeps: each has its own.)
    sweep_log("swept, now the reasons");
    let pj = PackageJunctions::new(pkg);
    let roads = pj.as_ref().zip(pkg.graph.as_deref());
    let reasons = |r: &RuleReport| {
        roads.map_or_else(Vec::new, |(pj, g)| {
            r.findings.iter().map(|f| why(g, &pj.set, f)).collect()
        })
    };
    let (why, why_concrete) = (reasons(&dress), reasons(&concrete));
    sweep_log("the bridges' structures");
    let structures = structure_conflicts(pkg);
    sweep_log("fences and crossings");
    let walls = Walls {
        passages,
        passage_count,
        portals,
        portal_count,
        structures,
        dress,
        why,
        why_concrete,
        concrete,
        bridges: bridges.map_or(0, |b| b.values().map(Vec::len).sum()),
        clipped: bridges.is_some_and(|b| b.values().flatten().any(|b| b.rails.is_some())),
        beside,
        fences: crate::fences_cmd::measure(pkg.obstacles.as_ref()),
        ..close_crossings(pkg)
    };
    sweep_log("done");
    (walls, Clear(clear))
}

/// The crossings of `pkg`'s roads without a shared vertex (separated by
/// the stored layers, section `RLYR`) and those closer than their
/// clearance (the lower way's headroom from the traffic rules).
pub fn close_crossings(pkg: &WorldPackage) -> Walls {
    let mut w = Walls {
        structures: Vec::new(),
        dress: RuleReport::default(),
        concrete: RuleReport::default(),
        passages: RuleReport::default(),
        passage_count: 0,
        portals: RuleReport::default(),
        portal_count: 0,
        bridges: 0,
        clipped: false,
        close: Vec::new(),
        crossings: 0,
        untagged: 0,
        beside: Vec::new(),
        why: Vec::new(),
        why_concrete: Vec::new(),
        fences: Fences::default(),
    };
    let Some(g) = pkg.graph.as_deref() else {
        return w;
    };
    let layers = pkg.look.road_layers.as_ref();
    let cs = ocw_world::junction::plan::crossings(g, |e| RoadLayers::of(layers, &g.edges[e]));
    let headroom = ocw_worldgen::clearance::of_package(g, pkg.traffic.as_deref());
    w.close = ocw_worldgen::clearance::close_crossings(g, &cs, &headroom);
    w.crossings = cs.len();
    w.untagged = cs
        .iter()
        .filter(|c| c.separation == ocw_world::junction::plan::Separation::Untagged)
        .count();
    w
}

/// The close crossings' counts by kind.
fn close_counts(close: &[CloseCrossing]) -> BTreeMap<CloseKind, usize> {
    let mut n = BTreeMap::new();
    for c in close {
        *n.entry(c.kind).or_default() += 1;
    }
    n
}

/// The line of the close crossings (and their counts by kind).
fn close_line(w: &Walls) -> String {
    let n = close_counts(&w.close);
    let by: Vec<String> = [
        CloseKind::Separated,
        CloseKind::SameLayer,
        CloseKind::Untagged,
    ]
    .iter()
    .map(|k| format!("{}: {}", k.label(), n.get(k).copied().unwrap_or(0)))
    .collect();
    let short = n.get(&CloseKind::Untagged).copied().unwrap_or(0);
    format!(
        "crossings closer than their clearance: {} of {} crossings without a shared node ({}); without bridge, tunnel or layer: {} – the smaller way dipping under, {} with its headroom, {} short",
        w.close.len(),
        w.crossings,
        by.join(", "),
        w.untagged,
        w.untagged.saturating_sub(short),
        short
    )
}

/// The line of the ways under other roads.
fn passages_line(w: &Walls) -> String {
    format!(
        "ways under roads: {} place(s) closed of {} passages; {} with a deck lower than the headroom, {} with the roads on each other, {} fork(s) or serpentine(s) with one arm over the other, {} tunnel(s) in each other (listed)",
        w.passages_of(CLOSED),
        w.passage_count,
        w.passages_of(LOW),
        w.passages_of(NO_GAP),
        w.passages_of(FORK),
        w.passages_of(TUBES)
    )
}

/// The line of the tunnels' portals.
fn portals_line(w: &Walls) -> String {
    let bare = (w.portals.findings.iter()).filter(|f| f.key == portal_rules::BARE);
    let (before, now, worst) = bare.fold((0, 0.0, 0.0f32), |a, f| {
        (a.0 + f.samples, a.1 + f.value, a.2.max(f.value))
    });
    format!(
        "tunnel portals: {} with a gap, {} with something over the road, {} whose earth ends in the air, {} with its roof out of the ground under a road, of {}; {} with another tunnel's tube in the road (listed); bare tube behind the frames: {now:.0} m² (at most {worst:.0} at one), {before} m² over the terrain alone",
        w.portals_of(GAP),
        w.portals_of(ON_ROAD),
        w.portals_of(RIM),
        w.portals_of(CROSSED),
        w.portal_count,
        w.portals_of(portal_rules::TUBES)
    )
}

/// The line of the roads beside each other at different heights.
fn beside_line(w: &Walls) -> String {
    let sum = |no_room: bool, mouth: bool| {
        let l = w.beside.iter();
        l.filter(|s| (s.no_room, s.no_room && s.mouth) == (no_room, mouth))
            .fold((0, 0.0), |(n, m), s| (n + 1, m + s.to_m - s.from_m))
    };
    let ((n, m), (k, none), (j, mouth)) = (sum(false, false), sum(true, false), sum(true, true));
    format!(
        "roads beside each other at different heights: {n} stretch(es) ({m:.0} m) with the wall beside the lower road, {k} ({none:.0} m) whose lanes lie on each other, {j} ({mouth:.0} m) at a junction's mouth"
    )
}

/// The report of `pkg` (named `name`): the counts by kind, then the first
/// `list` cases with their coordinates.
pub fn report_text(name: &str, pkg: &WorldPackage, w: &Walls, list: usize) -> String {
    use std::fmt::Write;
    let mut out = String::new();
    let _ = writeln!(
        out,
        "walls on roads: {} bridge structure(s) of {} bridges, {} road dress wall place(s) ({:.1} m) in {name} ({} tiles)",
        w.structures.len(),
        w.bridges,
        w.dress.findings.len(),
        w.dress
            .findings
            .iter()
            .map(|f| f64::from(f.value))
            .sum::<f64>(),
        pkg.tiles.len()
    );
    let (dn, da) = w.dress_on_road();
    let _ = writeln!(
        out,
        "concrete on roads: {} bridge deck place(s), {dn} road dress place(s) ({da:.1} m²) lying on a road surface",
        w.decks_on_road()
    );
    for (kind, (n, m)) in w.by_kind(pkg) {
        if kind.ends_with("on a road") {
            let _ = writeln!(out, "  {kind:<34} {n} ({m:.1} m²)");
        } else if m > 0.0 {
            let _ = writeln!(out, "  {kind:<34} {n} ({m:.1} m)");
        } else {
            let _ = writeln!(out, "  {kind:<34} {n}");
        }
    }
    if !w.dress.findings.is_empty() {
        let _ = writeln!(
            out,
            "  the road dress walls by reason: those with room beside the road fail, the others are pending ({DRESS_PENDING}) and fail only with --strict"
        );
    }
    for (what, unit, r, why) in [
        ("walls", "m", &w.dress, &w.why),
        ("verges and wall tops", "m²", &w.concrete, &w.why_concrete),
    ] {
        let mut by: BTreeMap<Why, (usize, f64)> = BTreeMap::new();
        for (f, (y, _)) in r.findings.iter().zip(why) {
            if !matches!(f.who, Who::Bridge(_)) {
                let e = by.entry(*y).or_default();
                *e = (e.0 + 1, e.1 + f64::from(f.value));
            }
        }
        for (y, (n, m)) in by {
            let fails = if y == Why::Open && what == "walls" {
                " – FAILS"
            } else {
                ""
            };
            let _ = writeln!(out, "    {what}, {}: {n} ({m:.1} {unit}){fails}", y.label());
        }
    }
    let _ = writeln!(out, "  {}", close_line(w));
    let _ = writeln!(out, "  {}", passages_line(w));
    let _ = writeln!(out, "  {}", portals_line(w));
    let _ = writeln!(out, "  {}", beside_line(w));
    let _ = writeln!(out, "  {}", w.fences.line());
    if w.rebuild_needed() {
        let _ = writeln!(
            out,
            "  the package has no railing runs (section BRRL): built before the railing clip of 2026-12-20 – rebuild it with this world-builder"
        );
    }
    out.push_str(&Fences::cases(pkg, &w.fences.read, list));
    let proj = pkg.projection();
    for c in w.structures.iter().take(list) {
        let (lat, lon) = proj.unproject([c.at[0], c.at[2]]);
        let _ = writeln!(
            out,
            "  x {:.1} z {:.1} ({lat:.6},{lon:.6}) tile {},{}: bridge {} (way {}) {} on {}, {:.2} m from its edge",
            c.at[0],
            c.at[2],
            c.tile.x,
            c.tile.z,
            c.index,
            c.osm_way,
            c.part.label(structure(pkg, c)),
            surface(c),
            c.hit.edge_m,
        );
    }
    for key in [CLOSED, NO_GAP, FORK, TUBES, LOW] {
        for f in w
            .passages
            .findings
            .iter()
            .filter(|f| f.key == key)
            .take(list)
        {
            let (lat, lon) = proj.unproject([f.at[0], f.at[2]]);
            let _ = writeln!(
                out,
                "  x {:.1} z {:.1} ({lat:.6},{lon:.6}) tile {},{}: {key}: {} – {}",
                f.at[0],
                f.at[2],
                f.tile.x,
                f.tile.z,
                f.note,
                describe(pkg, f.who)
            );
        }
    }
    // (What fails the build first.)
    let of = |key: &'static str| w.portals.findings.iter().filter(move |f| f.key == key);
    let keys = [
        GAP,
        ON_ROAD,
        RIM,
        CROSSED,
        portal_rules::TUBES,
        portal_rules::BARE,
    ];
    for f in keys.into_iter().flat_map(|k| of(k).take(list)) {
        let (lat, lon) = proj.unproject([f.at[0], f.at[2]]);
        let _ = writeln!(
            out,
            "  x {:.1} z {:.1} ({lat:.6},{lon:.6}) tile {},{}: {}: {}",
            f.at[0], f.at[2], f.tile.x, f.tile.z, f.key, f.note
        );
    }
    for (i, f) in w.dress.findings.iter().enumerate().take(list) {
        let (lat, lon) = proj.unproject([f.at[0], f.at[2]]);
        let _ = writeln!(
            out,
            "  x {:.1} z {:.1} ({lat:.6},{lon:.6}) tile {},{}: {:.2} m of {} wall: {} – {} on {}{}",
            f.at[0],
            f.at[2],
            f.tile.x,
            f.tile.z,
            f.value,
            piece(f.who),
            f.note,
            describe(pkg, f.who),
            f.other.map_or_else(String::new, |o| describe(pkg, o)),
            w.why
                .get(i)
                .map_or_else(String::new, |(y, t)| format!(" [{}; {t}]", y.label()))
        );
    }
    if let Some(g) = pkg.graph.as_deref() {
        for c in w.close.iter().take(list) {
            let (lat, lon) = proj.unproject(c.at);
            let (u, l) = (&g.edges[c.upper], &g.edges[c.lower]);
            let _ = writeln!(
                out,
                "  x {:.1} z {:.1} ({lat:.6},{lon:.6}): way {} {:?}{} over way {} {:?}{}: {:.2} m apart, {:.2} m needed – {}",
                c.at[0],
                c.at[1],
                u.osm_way,
                u.class,
                if u.bridge {
                    " bridge"
                } else if u.tunnel {
                    " tunnel"
                } else {
                    ""
                },
                l.osm_way,
                l.class,
                if l.bridge {
                    " bridge"
                } else if l.tunnel {
                    " tunnel"
                } else {
                    ""
                },
                c.gap_m,
                c.required_m,
                c.kind.label()
            );
        }
    }
    if !w.beside.is_empty() {
        for s in w.beside.iter().filter(|s| s.no_room && !s.mouth).take(list) {
            let (lat, lon) = proj.unproject(s.at);
            let of = |e: u32| describe(pkg, Who::Edge(e));
            let _ = writeln!(
                out,
                "  x {:.1} z {:.1} ({lat:.6},{lon:.6}): {} beside {} {:.2} m higher for {:.0} m: {:.2} m given, {:.2} m missing for the wall",
                s.at[0],
                s.at[1],
                of(s.lower),
                of(s.upper),
                s.up_m,
                s.to_m - s.from_m,
                s.given_m,
                s.short_m
            );
        }
    }
    for (i, f) in w.concrete.findings.iter().enumerate().take(list) {
        let (lat, lon) = proj.unproject([f.at[0], f.at[2]]);
        let _ = writeln!(
            out,
            "  x {:.1} z {:.1} ({lat:.6},{lon:.6}) tile {},{}: {} – {} on {}{}",
            f.at[0],
            f.at[2],
            f.tile.x,
            f.tile.z,
            f.note,
            describe(pkg, f.who),
            f.other.map_or_else(String::new, |o| describe(pkg, o)),
            w.why_concrete
                .get(i)
                .filter(|_| !matches!(f.who, Who::Bridge(_)))
                .map_or_else(String::new, |(y, t)| format!(" [{}; {t}]", y.label()))
        );
    }
    let n = w.structures.len() + w.dress.findings.len() + w.concrete.findings.len() + w.close.len();
    if n > 3 * list {
        let _ = writeln!(out, "  …");
    }
    out
}

/// `walls-check`: exits 1 when a bridge structure stands on a road, or
/// (`strict`) any wall (`report_only`: always 0).
pub fn run(world: &Path, list: usize, report_only: bool, strict: bool) {
    let pkg = crate::read_world(world);
    let t = std::time::Instant::now();
    let (w, clear) = measure(&pkg);
    print!(
        "{}",
        report_text(&world.display().to_string(), &pkg, &w, list)
    );
    print!("{}", clear.text(&pkg, list));
    println!("  checked in {:.1} s", t.elapsed().as_secs_f64());
    if report_only {
        return;
    }
    if clear.failing() > 0 {
        obstructed(world, &clear);
    }
    if w.fails(strict) {
        refuse(world, &w, strict);
    }
}

/// Refuses a package with something in a road's clear profile.
fn obstructed(world: &Path, clear: &Clear) -> ! {
    eprintln!(
        "{}: {} place(s) where something stands in a road's clear profile – nothing may obstruct a road (spec 4.8.6; world-builder walls-check)",
        world.display(),
        clear.failing()
    );
    std::process::exit(1);
}

/// What of the portals fails a package.
const PORTAL_GATES: [&str; 4] = [GAP, ON_ROAD, RIM, CROSSED];

fn refuse(world: &Path, w: &Walls, strict: bool) -> ! {
    eprintln!(
        "{}: {} place(s) where something stands in a way under a road, {} tunnel portal(s) with a gap or something over the road, {} wall(s) on a road, {} barrier(s) in another one – every way under a road stays open, no wall, railing or pillar may stand on a rideable road surface, and no fence in a fence (world-builder walls-check){}",
        world.display(),
        w.passages_of(CLOSED),
        (PORTAL_GATES.iter())
            .map(|k| w.portals_of(k))
            .sum::<usize>(),
        w.structures.len()
            + if strict {
                w.dress.findings.len() + w.concrete.findings.len()
            } else {
                w.unexplained()
            },
        w.fences.read.len(),
        if w.rebuild_needed() {
            "; rebuild needed: the package was built before the railing clip (no section BRRL)"
        } else {
            ""
        }
    );
    std::process::exit(1);
}

/// The test of `check`, `verify` and `publish`: a package with a wall on
/// a road is refused (exit 1) with its first cases.
pub fn enforce(world: &Path) {
    let pkg = crate::read_world(world);
    let (w, clear) = measure(&pkg);
    if clear.failing() > 0 {
        eprint!("{}", clear.text(&pkg, 10));
        obstructed(world, &clear);
    }
    print!("  {}", clear.text(&pkg, 0));
    if !w.fails(false) {
        println!(
            "  walls on roads: no bridge structure ({} bridges), no road dress wall with room beside the road; without (pending, {DRESS_PENDING}): {} places, {:.1} m in {} tiles; {}",
            w.bridges,
            w.dress.findings.len(),
            w.dress
                .findings
                .iter()
                .map(|f| f64::from(f.value))
                .sum::<f64>(),
            w.dress.tiles,
            close_line(&w)
        );
        println!("  {}", passages_line(&w));
        println!("  {}", portals_line(&w));
        println!("  {}", w.fences.line());
        let (dn, da) = w.dress_on_road();
        println!(
            "  concrete on roads (pending, {DRESS_PENDING}): bridge decks {} places, road dress {dn} places, {da:.1} m²",
            w.decks_on_road()
        );
        return;
    }
    // On stderr: the build scripts filter `check`'s output.
    eprint!(
        "{}",
        report_text(&world.display().to_string(), &pkg, &w, 10)
    );
    refuse(world, &w, false);
}

/// The walls on roads (I25) and the barriers in barriers (I23) as lint
/// findings, for the build's last check.
pub fn check(pkg: &WorldPackage, r: &mut LintReport) {
    let (w, clear) = measure(pkg);
    clear.lint(pkg, r);
    println!("{}", w.fences.line());
    w.fences.findings(r);
    // (A deck lower than the headroom is the heights' `crossing.clearance`
    // / `crossing.short`: not counted twice.)
    for f in w.passages.findings.iter().filter(|f| f.key != LOW) {
        r.found.push(ocw_worldgen::lint::Found {
            key: f.key.into(),
            amount: 1.0,
            case: Case {
                value: f64::from(f.value),
                at: [f.at[0], f.at[2]],
                osm: f
                    .other
                    .and_then(|o| o.edge())
                    .and_then(|e| pkg.graph.as_deref().and_then(|g| g.edges.get(e)))
                    .map_or(0, |e| e.osm_way),
                note: f.note.clone(),
            },
            place: Place::Point,
        });
    }
    for f in &w.portals.findings {
        r.found.push(ocw_worldgen::lint::Found {
            key: f.key.into(),
            amount: 1.0,
            case: Case {
                value: f64::from(f.value),
                at: [f.at[0], f.at[2]],
                osm: f
                    .who
                    .edge()
                    .and_then(|e| pkg.graph.as_deref().and_then(|g| g.edges.get(e)))
                    .map_or(0, |e| e.osm_way),
                note: f.note.clone(),
            },
            place: Place::Point,
        });
    }
    for c in &w.structures {
        r.found.push(ocw_worldgen::lint::Found {
            key: "walls.on_road".into(),
            amount: 1.0,
            case: Case {
                value: -c.hit.edge_m,
                at: [c.at[0], c.at[2]],
                osm: c.osm_way,
                note: format!(
                    "bridge {} on {}",
                    c.part.label(structure(pkg, c)),
                    surface(c)
                ),
            },
            place: Place::Point,
        });
    }
    for (i, f) in w.dress.findings.iter().enumerate() {
        let y = w.why.get(i).map_or(Why::Surface, |w| w.0);
        r.found.push(ocw_worldgen::lint::Found {
            key: if y == Why::Open {
                "walls.on_road.beside".into()
            } else {
                "walls.on_road.dress".into()
            },
            amount: f64::from(f.value),
            case: Case {
                value: f64::from(f.value),
                at: [f.at[0], f.at[2]],
                osm: f
                    .who
                    .edge()
                    .and_then(|e| pkg.graph.as_deref().and_then(|g| g.edges.get(e)))
                    .map_or(0, |e| e.osm_way),
                note: f.note.clone(),
            },
            place: match f.who {
                Who::Patch(v) => Place::Vertex(v),
                _ => Place::Point,
            },
        });
    }
    for f in &w.concrete.findings {
        let bridge = matches!(f.who, Who::Bridge(_));
        r.found.push(ocw_worldgen::lint::Found {
            key: if bridge {
                "concrete.on_road".into()
            } else {
                "concrete.on_road.dress".into()
            },
            amount: f64::from(f.value),
            case: Case {
                value: f64::from(f.value),
                at: [f.at[0], f.at[2]],
                osm: match f.who {
                    Who::Bridge(e) => pkg
                        .graph
                        .as_deref()
                        .and_then(|g| g.edges.get(e as usize))
                        .map_or(0, |e| e.osm_way),
                    w => w
                        .edge()
                        .and_then(|e| pkg.graph.as_deref().and_then(|g| g.edges.get(e)))
                        .map_or(0, |e| e.osm_way),
                },
                note: f.note.clone(),
            },
            place: match f.who {
                Who::Patch(v) => Place::Vertex(v),
                _ => Place::Point,
            },
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ocw_world::bridge_clip::StructurePart;
    use ocw_world::package::TileKey;
    use ocw_world::road_clear::SurfaceHit;

    fn railing_on_road() -> StructureConflict {
        StructureConflict {
            tile: TileKey { x: 0, z: 0 },
            index: 0,
            osm_way: 7,
            part: StructurePart::Railing(0),
            at: [1.0, 110.0, 2.0],
            hit: SurfaceHit {
                edge: Some(3),
                vertex: None,
                place: None,
                at: [1.0, 2.0],
                edge_m: -0.4,
                y: 110.0,
            },
        }
    }

    /// A package built before the railing clip (no runs stored, section
    /// `BRRL`) with a railing on a road says "rebuild needed"; one built
    /// with it fails plainly. A bridge structure always fails; a road
    /// dress wall without room beside the road only with `--strict` (pending,
    /// 4.8.6 Q2), one with room always.
    #[test]
    fn an_old_package_needs_a_rebuild_and_dress_walls_fail_only_strict() {
        let mut w = Walls {
            structures: vec![railing_on_road()],
            dress: RuleReport::default(),
            concrete: RuleReport::default(),
            passages: RuleReport::default(),
            passage_count: 0,
            portals: RuleReport::default(),
            portal_count: 0,
            bridges: 1,
            clipped: false,
            close: Vec::new(),
            crossings: 0,
            untagged: 0,
            beside: Vec::new(),
            why: Vec::new(),
            why_concrete: Vec::new(),
            fences: Fences::default(),
        };
        assert!(w.rebuild_needed());
        assert!(w.fails(false));
        w.clipped = true;
        assert!(!w.rebuild_needed());
        assert!(w.fails(false));
        let mut dress = RuleReport::default();
        dress.findings.push(ocw_render::road_rules::RuleFinding {
            key: "wall.on_road",
            at: [0.0, 1.0, 0.0],
            value: 2.0,
            samples: 8,
            tile: TileKey { x: 0, z: 0 },
            who: Who::Edge(1),
            other: Some(Who::Edge(2)),
            note: String::new(),
        });
        let mut w = Walls {
            structures: Vec::new(),
            dress,
            concrete: RuleReport::default(),
            passages: RuleReport::default(),
            passage_count: 0,
            portals: RuleReport::default(),
            portal_count: 0,
            bridges: 0,
            clipped: false,
            close: Vec::new(),
            crossings: 0,
            untagged: 0,
            beside: Vec::new(),
            why: Vec::new(),
            why_concrete: Vec::new(),
            fences: Fences::default(),
        };
        assert!(!w.rebuild_needed());
        w.why = vec![(Why::NoRoom, String::new())];
        assert!(!w.fails(false));
        assert!(w.fails(true));
        w.why = vec![(Why::Open, String::new())];
        assert!(w.fails(false));
    }

    /// No fence in a fence (decision 2026-12-24): a fence through a gate as
    /// the packages before the rule hold it passes – the apps open it when
    /// they read it – and is counted; one the readers leave fails the check
    /// and the build at its gate.
    #[test]
    fn a_fence_in_a_gate_fails_the_package() {
        use ocw_world::obstacles::{LineObstacle, ObstacleKind, Obstacles, PointObstacle};
        let mut pkg = ocw_world::passages::fixture::world(&Default::default());
        let mut o = Obstacles::new(pkg.tile_size_m);
        o.add_point(
            PointObstacle {
                kind: ObstacleKind::Gate,
                flags: 0,
                pos: [50.0, 900.0],
                angle: 0.4,
                width_m: 0.0,
                height_m: 1.2,
            },
            pkg.tile_size_m,
        );
        let t = o.tiles.values_mut().next().unwrap();
        t.lines.push(LineObstacle {
            kind: ObstacleKind::Fence,
            flags: 0,
            height_m: 1.2,
            points: vec![[20.0, 900.0], [80.0, 900.0]],
        });
        pkg.obstacles = Some(o);
        let (mut w, _) = measure(&pkg);
        assert_eq!((w.fences.read.len(), w.fences.stored.len()), (0, 1));
        assert!(!w.fails(false));
        assert!(report_text("w", &pkg, &w, 9).contains("1 (fence in gate 1) as stored"));
        w.fences.read = w.fences.stored.clone();
        assert!(w.fails(false));
        let mut r = LintReport {
            keep_all: true,
            ..Default::default()
        };
        w.fences.findings(&mut r);
        let c = ocw_worldgen::findings::check_report(
            "package",
            &pkg,
            &r,
            ocw_worldgen::findings::Mode::Fail,
        );
        let (class, text) = c.failure.expect("I23 fails the build");
        assert_eq!(class, "barrier_in_barrier");
        assert!(text.starts_with("I23"), "{text}");
        // Stored by the builder it holds none.
        let o = pkg.obstacles.as_mut().unwrap();
        ocw_world::obstacles::open_barriers(o, 1000.0);
        let f = crate::fences_cmd::measure(pkg.obstacles.as_ref());
        assert!(f.read.is_empty() && f.stored.is_empty());
    }

    /// The underpass beside a roundabout, made up as the one of the report
    /// of 2026-12-23: open, the package passes; something in its clear
    /// profile fails it, with the place and both ways in the report.
    #[test]
    fn a_closed_underpass_fails_the_package() {
        use ocw_world::passages::fixture::{Shape, world};
        let pkg = world(&Shape::default());
        let (mut w, _) = measure(&pkg);
        assert_eq!(w.passage_count, 1);
        assert!(!w.fails(false), "{}", report_text("w", &pkg, &w, 9));
        w.passages
            .findings
            .push(ocw_render::road_rules::RuleFinding {
                key: CLOSED,
                at: [500.0, 100.0, 500.0],
                value: 5.0,
                samples: 4,
                tile: TileKey { x: 0, z: 0 },
                who: Who::Edge(3),
                other: Some(Who::Edge(1)),
                note: "way 2 Residential tunnel under way 4: road dress wall".into(),
            });
        assert!(w.fails(false));
        let text = report_text("w", &pkg, &w, 9);
        assert!(text.contains("1 place(s) closed of 1 passages"), "{text}");
        assert!(text.contains("way 2 Residential tunnel under way 4"));
    }

    /// Concrete on a road (decision 2026-12-21): a bridge deck or a verge
    /// lying on a road surface is counted per part and fails only with
    /// `--strict` (what is left lies on overlapping roads, 4.8.6 Q2).
    #[test]
    fn concrete_on_a_road_is_counted_and_fails_only_strict() {
        let finding = |who, note: &str| ocw_render::road_rules::RuleFinding {
            key: "concrete.on_road",
            at: [0.0, 1.0, 0.0],
            value: 1.5,
            samples: 24,
            tile: TileKey { x: 0, z: 0 },
            who,
            other: Some(Who::Place(3)),
            note: note.into(),
        };
        let mut concrete = RuleReport::default();
        concrete.findings.push(finding(
            Who::Bridge(4),
            "1.50 m² of bridge deck of Bridge(4) on Place(3)",
        ));
        concrete.findings.push(finding(
            Who::Edge(2),
            "1.50 m² of verge of Edge(2) on Place(3)",
        ));
        let w = Walls {
            structures: Vec::new(),
            dress: RuleReport::default(),
            concrete,
            passages: RuleReport::default(),
            passage_count: 0,
            portals: RuleReport::default(),
            portal_count: 0,
            bridges: 1,
            clipped: true,
            close: Vec::new(),
            crossings: 0,
            untagged: 0,
            beside: Vec::new(),
            why: Vec::new(),
            why_concrete: Vec::new(),
            fences: Fences::default(),
        };
        assert_eq!(w.decks_on_road(), 1);
        assert_eq!(w.dress_on_road(), (1, 1.5));
        assert!(!w.fails(false));
        assert!(w.fails(true));
    }

    /// Two roads beside each other at different heights (Andorra la Vella's
    /// twin carriageways, made up): with room the wall stands beside the
    /// lower one and the package passes; mapped so close that the lanes lie
    /// on each other, the walls are listed with that reason, and one that
    /// had room fails.
    #[test]
    fn walls_between_roads_are_beside_them_or_listed_with_the_reason() {
        use ocw_world::junction::ledge::fixture::{Shape, world};
        let pkg = world(&Shape::default());
        let (w, _) = measure(&pkg);
        assert!(
            w.dress.findings.is_empty(),
            "{}",
            report_text("w", &pkg, &w, 9)
        );
        assert!(!w.fails(true), "{}", report_text("w", &pkg, &w, 9));
        assert!(w.beside.iter().any(|s| !s.no_room && s.given_m > 1.0));
        // Found tile by tile: the same as over the whole graph.
        let pj = PackageJunctions::new(&pkg).unwrap();
        let whole = pj.set.ledge_stretches(pkg.graph.as_deref().unwrap());
        assert_eq!(w.beside, whole);
        let close = Shape {
            apart_m: 3.0,
            ..Shape::default()
        };
        let pkg = world(&close);
        let (w, _) = measure(&pkg);
        let text = report_text("w", &pkg, &w, 9);
        assert!(!w.dress.findings.is_empty(), "{text}");
        assert!(w.why.iter().any(|w| w.0 == Why::NoRoom), "{text}");
        assert_eq!(w.unexplained(), 0, "{text}");
        assert!(!w.fails(false) && w.fails(true), "{text}");
        assert!(text.contains("the ways' lanes lie on each other"), "{text}");
        let mut r = LintReport::default();
        check(&pkg, &mut r);
        assert!(r.found.iter().any(|f| f.key == "walls.on_road.dress"));
        assert!(r.found.iter().all(|f| f.key != "walls.on_road.beside"));
    }
}
