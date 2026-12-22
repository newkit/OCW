//! World lint (spec §4.8.1): finds and counts what looks physically wrong
//! in a built world package – steps and kinks in the roads, roads floating
//! above or buried in the terrain, strips of neighbouring roads at different
//! heights, near-miss road ends, rivers flowing uphill, tilted lakes,
//! floating or buried buildings and land-use slivers. Pure: it reads only
//! the package (and, for the river and lake checks, the water bodies of the
//! OSM extract). `world-builder lint` prints the report.

use std::collections::BTreeMap;

use ocw_world::graph::{PROFILE_STEP_M, RoadGraph};
use ocw_world::landuse::LandClass;
use ocw_world::package::{TileKey, WorldPackage};

use crate::profile::grade_limit;
use crate::spatial::SegmentIndex;
use crate::water::WaterBodies;

/// Worst cases kept per check.
pub const WORST: usize = 8;
/// Sample spacing along roads (m).
pub const ROAD_STEP_M: f64 = 2.0;
/// A road floats where the terrain is more than this below its surface
/// anywhere across it (the builder leaves 0.3 m, spec §4.3).
pub const FLOAT_M: f64 = 0.8;
/// Strips that overlap with more than this height difference show a step.
pub const STEP_M: f64 = 0.25;
/// A dead end this close to another road was meant to join it.
pub const NEAR_MISS_M: f64 = 3.0;

/// One finding: how bad, where (package metres), which OSM object.
#[derive(Debug, Clone, PartialEq)]
pub struct Case {
    pub value: f64,
    pub at: [f64; 2],
    /// OSM way id (negative: relation), 0 if none.
    pub osm: i64,
    pub note: String,
}

/// Count, extent and worst cases of one check.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Tally {
    pub count: usize,
    /// Metres of road (or square metres of area, or cells) affected.
    pub amount: f64,
    pub worst: Vec<Case>,
}

impl Tally {
    pub fn add(&mut self, amount: f64, case: Case) {
        self.count += 1;
        self.amount += amount;
        if self.worst.len() < WORST || case.value > self.worst[WORST - 1].value {
            let at = self
                .worst
                .iter()
                .position(|c| c.value < case.value)
                .unwrap_or(self.worst.len());
            self.worst.insert(at, case);
            self.worst.truncate(WORST);
        }
    }
}

/// Where a finding lies in the road graph (spec 4.8.10 W1: the quality
/// level counts the road length a finding touches).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub enum Place {
    /// Somewhere off the graph (a building, a water cell, a tile).
    #[default]
    Point,
    /// A stretch of edge `edge` from `from_m` to `to_m` along it.
    Edge { edge: u32, from_m: f64, to_m: f64 },
    /// A junction: its arms count.
    Vertex(u32),
}

/// One finding with its place ([`LintReport::found`]).
#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    pub key: String,
    pub amount: f64,
    pub case: Case,
    pub place: Place,
}

/// The lint report: tallies by check name (`road.float.untagged.1-2m`, …).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LintReport {
    pub road_m: f64,
    pub bridge_m: f64,
    pub tallies: BTreeMap<String, Tally>,
    /// Keep every finding in [`Self::found`] (not only the worst of each
    /// check): [`lint_all`].
    pub keep_all: bool,
    pub found: Vec<Found>,
}

impl LintReport {
    fn add(&mut self, key: &str, amount: f64, case: Case) {
        self.add_at(key, amount, case, Place::Point);
    }

    /// Adds a finding at its place (each one kept in `found` with
    /// `keep_all`).
    pub fn add_at(&mut self, key: &str, amount: f64, case: Case, place: Place) {
        if self.keep_all {
            self.found.push(Found {
                key: key.to_string(),
                amount,
                case: case.clone(),
                place,
            });
        }
        self.tallies
            .entry(key.to_string())
            .or_default()
            .add(amount, case);
    }

    /// The tally of a check (empty if nothing was found).
    pub fn get(&self, key: &str) -> Tally {
        self.tallies.get(key).cloned().unwrap_or_default()
    }

    pub fn count(&self, key: &str) -> usize {
        self.tallies.get(key).map_or(0, |t| t.count)
    }

    /// Sum of the amounts of all checks starting with `prefix`.
    pub fn amount_with_prefix(&self, prefix: &str) -> f64 {
        self.tallies
            .iter()
            .filter(|(k, _)| k.starts_with(prefix))
            .map(|(_, t)| t.amount)
            .sum()
    }
}

/// Profile height at arc length `d` (as `Edge::height_at`, with the length
/// given).
fn profile_at(p: &[f64], len: f64, d: f64) -> f64 {
    if p.len() < 2 {
        return p.first().copied().unwrap_or(0.0);
    }
    let d = d.clamp(0.0, len);
    let i = ((d / PROFILE_STEP_M).floor() as usize).min(p.len() - 2);
    let seg = (len - i as f64 * PROFILE_STEP_M).clamp(1e-9, PROFILE_STEP_M);
    let t = ((d - i as f64 * PROFILE_STEP_M) / seg).clamp(0.0, 1.0);
    p[i] + (p[i + 1] - p[i]) * t
}

/// Points every `step` m along a polyline with arc length and direction.
fn walk(points: &[[f64; 2]], step: f64) -> Vec<([f64; 2], f64, [f64; 2])> {
    let mut out = Vec::new();
    let mut walked = 0.0;
    let mut next = step / 2.0;
    for w in points.windows(2) {
        let (a, b) = (w[0], w[1]);
        let len = (b[0] - a[0]).hypot(b[1] - a[1]);
        if len < 1e-9 {
            continue;
        }
        let dir = [(b[0] - a[0]) / len, (b[1] - a[1]) / len];
        while next <= walked + len {
            let t = (next - walked) / len;
            out.push((
                [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t],
                next,
                dir,
            ));
            next += step;
        }
        walked += len;
    }
    out
}

fn turn_deg(a: [f64; 2], b: [f64; 2], c: [f64; 2]) -> f64 {
    let (u, v) = ([b[0] - a[0], b[1] - a[1]], [c[0] - b[0], c[1] - b[1]]);
    let (lu, lv) = (u[0].hypot(u[1]), v[0].hypot(v[1]));
    if lu < 1e-9 || lv < 1e-9 {
        return 0.0;
    }
    ((u[0] * v[0] + u[1] * v[1]) / (lu * lv))
        .clamp(-1.0, 1.0)
        .acos()
        .to_degrees()
}

fn segments_cross(p1: [f64; 2], p2: [f64; 2], q1: [f64; 2], q2: [f64; 2]) -> bool {
    let c = |o: [f64; 2], a: [f64; 2], b: [f64; 2]| {
        (a[0] - o[0]) * (b[1] - o[1]) - (a[1] - o[1]) * (b[0] - o[0])
    };
    let (d1, d2) = (c(q1, q2, p1), c(q1, q2, p2));
    let (d3, d4) = (c(p1, p2, q1), c(p1, p2, q2));
    d1 * d2 < 0.0 && d3 * d4 < 0.0
}

/// A spike: an interior point where the line turns back (more than this)
/// with a leg shorter than [`SPIKE_LEG_M`].
pub const SPIKE_TURN_DEG: f64 = 150.0;
pub const SPIKE_LEG_M: f64 = 15.0;
/// Consecutive points closer than this are duplicates.
pub const DUPLICATE_M: f64 = 0.25;

/// Horizontal checks of one polyline: (duplicates, spike points, self-crossings).
pub fn polyline_faults(points: &[[f64; 2]]) -> (Vec<usize>, Vec<usize>, Vec<usize>) {
    let mut dups = Vec::new();
    for (i, w) in points.windows(2).enumerate() {
        if (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1]) < DUPLICATE_M {
            dups.push(i + 1);
        }
    }
    let mut spikes = Vec::new();
    for i in 1..points.len().saturating_sub(1) {
        let (a, b, c) = (points[i - 1], points[i], points[i + 1]);
        let (la, lc) = (
            (b[0] - a[0]).hypot(b[1] - a[1]),
            (c[0] - b[0]).hypot(c[1] - b[1]),
        );
        if la < DUPLICATE_M || lc < DUPLICATE_M {
            continue;
        }
        if turn_deg(a, b, c) > SPIKE_TURN_DEG && la.min(lc) < SPIKE_LEG_M {
            spikes.push(i);
        }
    }
    let mut crossings = Vec::new();
    if points.len() <= 400 {
        for i in 0..points.len().saturating_sub(1) {
            for j in i + 2..points.len() - 1 {
                if segments_cross(points[i], points[i + 1], points[j], points[j + 1]) {
                    crossings.push(i);
                }
            }
        }
    }
    (dups, spikes, crossings)
}

/// Height bands of floating roads (m of terrain below the road surface).
fn float_band(gap: f64) -> &'static str {
    match gap {
        g if g < 1.5 => "0.8-1.5m",
        g if g < 3.0 => "1.5-3m",
        g if g < 6.0 => "3-6m",
        _ => ">6m",
    }
}

/// Global terrain vertex → water level, for the cause of a floating road.
struct WaterVertices<'a> {
    pkg: &'a WorldPackage,
}

impl WaterVertices<'_> {
    /// Whether any corner of the terrain cell under `p` has a water level.
    fn near_water(&self, p: [f64; 2]) -> bool {
        let Some(lu) = &self.pkg.landuse else {
            return false;
        };
        let size = f64::from(self.pkg.tile_size_m);
        let key = TileKey::containing(p, size);
        let Some(t) = lu.tiles.get(&key) else {
            return false;
        };
        if t.water.is_empty() {
            return false;
        }
        let o = key.origin(size);
        let n = self.pkg.samples as usize;
        let sp = self.pkg.spacing_m();
        let (i, k) = (
            (((p[0] - o[0]) / sp) as usize).min(n - 2),
            (((p[1] - o[1]) / sp) as usize).min(n - 2),
        );
        [(0, 0), (1, 0), (0, 1), (1, 1)]
            .iter()
            .any(|&(di, dk)| t.water_level(((k + dk) * n + i + di) as u32).is_some())
    }
}

/// Bridge decks of the package (section `BRDG`) by 50 m bucket.
struct Decks<'a> {
    buckets: std::collections::HashMap<(i64, i64), Vec<&'a ocw_world::bridges::Bridge>>,
}

impl<'a> Decks<'a> {
    fn new(pkg: &'a WorldPackage) -> Self {
        let mut buckets: std::collections::HashMap<(i64, i64), Vec<&ocw_world::bridges::Bridge>> =
            Default::default();
        for b in pkg.bridges.iter().flat_map(|t| t.values()).flatten() {
            let mut keys: Vec<(i64, i64)> = b
                .points
                .iter()
                .map(|p| {
                    (
                        (f64::from(p[0]) / 50.0).floor() as i64,
                        (f64::from(p[2]) / 50.0).floor() as i64,
                    )
                })
                .collect();
            keys.sort_unstable();
            keys.dedup();
            for k in keys {
                for dx in -1..=1 {
                    for dz in -1..=1 {
                        buckets.entry((k.0 + dx, k.1 + dz)).or_default().push(b);
                    }
                }
            }
        }
        Self { buckets }
    }

    /// Whether a road point at height `y` lies on a bridge deck.
    fn on_deck(&self, p: [f64; 2], y: f64) -> bool {
        let k = ((p[0] / 50.0).floor() as i64, (p[1] / 50.0).floor() as i64);
        self.buckets.get(&k).is_some_and(|v| {
            v.iter().any(|b| {
                b.deck_near(p[0] as f32, p[1] as f32)
                    .is_some_and(|(d, dy)| {
                        d <= b.width_m / 2.0 + 0.5 && (f64::from(dy) - y).abs() < 0.3
                    })
            })
        })
    }
}

/// Runs every check on `pkg`; `water` adds the river and lake checks.
pub fn lint(pkg: &WorldPackage, water: Option<&WaterBodies>) -> LintReport {
    run(pkg, water, LintReport::default())
}

/// [`lint`], keeping every finding with its place ([`LintReport::found`]):
/// the input of the findings report and the quality level (spec 4.8.10
/// W1, `crate::findings`).
pub fn lint_all(pkg: &WorldPackage, water: Option<&WaterBodies>) -> LintReport {
    run(
        pkg,
        water,
        LintReport {
            keep_all: true,
            ..Default::default()
        },
    )
}

fn run(pkg: &WorldPackage, water: Option<&WaterBodies>, r: LintReport) -> LintReport {
    run_parts(pkg, water, r, Parts::ALL)
}

/// Which checks a lint runs ([`lint_parts`]): the checks after a build
/// stage run the parts that stage guarantees (spec 4.8.10 W1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Parts {
    /// Grades, kinks, steps, floating and buried roads, crossings, vertex
    /// heights (I5, I7 – I9).
    pub roads: bool,
    /// Junction surfaces, seams, sides, the junctions without a surface
    /// (I4, I6, I13).
    pub junctions: bool,
    /// Water levels (I10, I11).
    pub water: bool,
    pub buildings: bool,
    pub landuse: bool,
    /// Barriers, lamps and the occupancy map's objects on roads (I2, I3).
    pub objects: bool,
    /// Tunnels (I12).
    pub tunnels: bool,
    /// Tile borders (I16).
    pub borders: bool,
}

impl Parts {
    pub const ALL: Self = Self {
        roads: true,
        junctions: true,
        water: true,
        buildings: true,
        landuse: true,
        objects: true,
        tunnels: true,
        borders: true,
    };
    pub const NONE: Self = Self {
        roads: false,
        junctions: false,
        water: false,
        buildings: false,
        landuse: false,
        objects: false,
        tunnels: false,
        borders: false,
    };
}

/// The checks of `parts`, every finding kept (the build's checks after a
/// stage).
pub fn lint_parts(pkg: &WorldPackage, water: Option<&WaterBodies>, parts: Parts) -> LintReport {
    run_parts(
        pkg,
        water,
        LintReport {
            keep_all: true,
            ..Default::default()
        },
        parts,
    )
}

fn run_parts(
    pkg: &WorldPackage,
    water: Option<&WaterBodies>,
    mut r: LintReport,
    parts: Parts,
) -> LintReport {
    if let Some(g) = &pkg.graph {
        if parts.roads {
            lint_roads(pkg, g, &mut r);
        }
        if parts.junctions {
            lint_junctions(pkg, g, &mut r);
            lint_plan(pkg, g, &mut r);
        }
    }
    if parts.water {
        lint_water_grid(pkg, &mut r);
        if let Some(w) = water {
            lint_rivers_and_lakes(pkg, w, &mut r);
        }
    }
    if parts.buildings {
        lint_buildings(pkg, &mut r);
    }
    if parts.landuse {
        lint_landuse(pkg, &mut r);
    }
    if parts.objects {
        lint_obstacles(pkg, &mut r);
        lint_lamps(pkg, &mut r);
        lint_occupancy(pkg, &mut r);
    }
    if parts.tunnels {
        lint_tunnels(pkg, &mut r);
    }
    if parts.borders {
        lint_tile_borders(pkg, &mut r);
    }
    r
}

/// Tunnels in the terrain (spec 4.3 *Tunnels and bridges in the
/// terrain*): `tunnel.exposed` – a bored stretch whose tube sticks out of
/// the terrain by more than [`ocw_world::tunnels::EXPOSED_TOL_M`] (must
/// be 0; `world-builder tunnels` fails on it); `tunnel.bored`,
/// `tunnel.gallery`, `tunnel.open` – the sections' lengths.
fn lint_tunnels(pkg: &WorldPackage, r: &mut LintReport) {
    use ocw_world::tunnels::SectionKind;
    let Some(g) = &pkg.graph else {
        return;
    };
    let none = crate::tunnels::TunnelTags::new();
    for (way, a, b, w, at) in crate::tunnels::check(pkg, &none) {
        r.add(
            "tunnel.exposed",
            b - a + ocw_world::tunnels::STEP_M,
            case(at, w, way, format!("{a:.0}-{b:.0} m")),
        );
    }
    for e in g.edges.iter().filter(|e| e.tunnel) {
        let (_, secs) = crate::tunnels::edge_sections(pkg, e, None);
        for s in secs {
            let key = match s.kind {
                SectionKind::Bored => "tunnel.bored",
                SectionKind::Gallery { .. } => "tunnel.gallery",
                SectionKind::Open => "tunnel.open",
                SectionKind::Box => "tunnel.box",
            };
            r.add(
                key,
                s.to - s.from,
                case(e.points[0], s.to - s.from, e.osm_way, String::new()),
            );
        }
    }
}

/// Street lamps never stand in a road (the world look's *Street lamps*
/// rule of 2026-11-22), placed as both apps place them
/// ([`ocw_world::lamps::place_lamp`], every road of the graph and the
/// junction surfaces): `lamp.foot.in_carriageway` / `.in_junction` – a
/// placed pole touching a carriageway or a junction surface (must be 0);
/// `lamp.nominal.in_…` – the same for the regular row before the rule
/// (what the apps drew before); `lamp.placed`, `lamp.moved` (along the
/// road or to the kerb), `lamp.left_out` (no room).
fn lint_lamps(pkg: &WorldPackage, r: &mut LintReport) {
    use ocw_world::lamps::{self, LampSpace, POLE_R_M};
    let size = f64::from(pkg.tile_size_m);
    let graph = pkg.graph.as_deref();
    let tile_edges = graph
        .map(|g| ocw_world::junction::section::tile_edges(g, size))
        .unwrap_or_default();
    let js = graph.map(|g| {
        ocw_world::junction::JunctionSet::with_index(
            g,
            pkg.junctions.as_ref().and_then(|j| j.index_for(g)),
        )
    });
    let town = lamps::town_at(pkg);
    let none: &[u32] = &[];
    for (&key, tile) in &pkg.tiles {
        let edges = lamps::ring_edges(key, |k| tile_edges.get(&k).map_or(none, Vec::as_slice));
        let space = LampSpace::new(pkg, key, &edges, js.as_ref());
        let check = |prefix: &str, l: &lamps::Lamp, r: &mut LintReport| {
            let at = [f64::from(l.foot[0]), f64::from(l.foot[2])];
            if let Some((b, depth)) = space.road_at(at, f64::from(l.foot[1]), POLE_R_M, l.level) {
                let note = format!("{:?}, {:.1} m pole", b, l.height_m);
                r.add(
                    &format!("{prefix}.in_{}", b.label()),
                    1.0,
                    case(at, depth, 0, note),
                );
            }
        };
        for strip in &tile.roads {
            for n in lamps::nominal_lamps(strip, &town) {
                let at = [f64::from(n.lamp.foot[0]), f64::from(n.lamp.foot[2])];
                r.add("lamp.nominal", 1.0, case(at, 0.0, 0, String::new()));
                check("lamp.nominal", &n.lamp, r);
                match lamps::place_lamp(strip, &n, &space) {
                    Some((l, moved)) => {
                        let to = [f64::from(l.foot[0]), f64::from(l.foot[2])];
                        r.add("lamp.placed", 1.0, case(to, 0.0, 0, String::new()));
                        if moved {
                            let d = (to[0] - at[0]).hypot(to[1] - at[1]);
                            r.add("lamp.moved", d, case(to, d, 0, "m moved".into()));
                        }
                        check("lamp.foot", &l, r);
                    }
                    None => {
                        let why = space
                            .blocked(n.lamp.foot.map(f64::from), n.lamp.level)
                            .map_or("on a bridge without a deck", |b| b.label());
                        r.add("lamp.left_out", 1.0, case(at, 1.0, 0, why.to_string()));
                    }
                }
            }
        }
        // The lamps mapped in OSM (`highway=street_lamp`): where they
        // stand, how many were moved out of a road (an OSM node on the
        // carriageway) or left out, and the regular lamps skipped beside
        // them.
        for p in lamps::osm_nodes(pkg, key) {
            let at = [f64::from(p.pos[0]), f64::from(p.pos[1])];
            match lamps::osm_lamp(p, &space) {
                Some((l, moved)) => {
                    let to = [f64::from(l.foot[0]), f64::from(l.foot[2])];
                    r.add("lamp.osm.placed", 1.0, case(to, 0.0, 0, String::new()));
                    if moved > 0.01 {
                        r.add(
                            "lamp.osm.moved",
                            f64::from(moved),
                            case(to, f64::from(moved), 0, "m moved".into()),
                        );
                    }
                    check("lamp.foot", &l, r);
                }
                None => {
                    let far = space.nearest_road(at, lamps::OSM_REACH_M).is_none();
                    let (what, why) = if far {
                        ("lamp.osm.left_out.far", "no carriageway within 15 m")
                    } else {
                        ("lamp.osm.left_out.no_room", "no free spot beside the road")
                    };
                    r.add(what, 1.0, case(at, 1.0, 0, why.into()));
                }
            }
        }
        let (_, c) = lamps::tile_lamps_counted(pkg, key, &space);
        if c.rows_skipped > 0 {
            r.add(
                "lamp.row.skipped_near_osm",
                c.rows_skipped as f64,
                case(
                    key.origin(size),
                    c.rows_skipped as f64,
                    0,
                    "regular lamps beside a mapped one".into(),
                ),
            );
        }
    }
}

/// The drawn junction surfaces (spec §4.8.8 J2, [`crate::junctions::seams`]):
/// `junction.seam` – a junction with a surface (patch or mitre) whose
/// carriageways step by more than 2 cm (less the slope) where one road's
/// surface meets another's; `junction.overlap` – carriageways of two roads
/// lying on each other within 1 cm over more than 0.5 m² (z-fighting);
/// `junction.no_surface.REASON` – where two or more roads meet on the
/// ground without one (the overlapping strips of before: J3's work).
fn lint_junctions(pkg: &WorldPackage, g: &ocw_world::graph::RoadGraph, r: &mut LintReport) {
    use crate::junctions::{SEAM_M, VERGE_M2, ZFIGHT_M2, seams_all};
    let (found, without) = seams_all(pkg, g);
    let note = |s: &crate::junctions::Seam| {
        let owners: Vec<String> = s
            .seam_owners
            .iter()
            .map(|&o| match g.edges.get(o) {
                Some(e) => format!("edge {o} (w{})", e.osm_way),
                None => "the patch".to_string(),
            })
            .collect();
        format!(
            "vertex {}, {} roads, {}; worst at {:.1},{:.1} between {}",
            s.vertex,
            s.degree,
            if s.patch { "patch" } else { "mitre" },
            s.seam_at[0],
            s.seam_at[1],
            owners.join(" and ")
        )
    };
    for s in &found {
        let at = g.vertices[s.vertex];
        let here = Place::Vertex(s.vertex as u32);
        if s.seam_m > SEAM_M {
            r.add_at("junction.seam", 1.0, case(at, s.seam_m, 0, note(s)), here);
            // By cause: a side road too short for its blend, a mitre, the
            // rest.
            let cause = if s.short_side {
                "short_side_road"
            } else if !s.patch {
                "mitre"
            } else {
                "patch"
            };
            r.add(
                &format!("junction.seam.{cause}"),
                1.0,
                case(at, s.seam_m, 0, note(s)),
            );
        }
        if s.zfight_m2 > ZFIGHT_M2 {
            r.add_at(
                "junction.overlap",
                s.zfight_m2,
                case(at, s.zfight_m2, 0, note(s)),
                here,
            );
        }
    }
    // How many were measured (a count only: no cases).
    r.tallies
        .entry("junction.measured".to_string())
        .or_default()
        .count = found.len();
    // The sides of the junctions (4.8.8 Rule): listed also when none.
    for k in ["gap", "step", "kink", "corner"] {
        r.tallies.entry(format!("side.{k}")).or_default();
    }
    for f in crate::junctions::side_faults(pkg, g) {
        let unit = match f.kind {
            "kink" => "points",
            "corner" => "degrees",
            _ => "m",
        };
        r.add_at(
            &format!("side.{}", f.kind),
            1.0,
            case(
                f.at,
                f.value,
                0,
                format!("vertex {}, {:.2} {unit}", f.vertex, f.value),
            ),
            Place::Vertex(f.vertex as u32),
        );
    }
    // A side road's surface above the main road's at the mouth (Q7),
    // listed also when none is found.
    r.tallies
        .entry("junction.mouth.above_main".to_string())
        .or_default();
    for m in crate::junctions::mouths_above_main(pkg, g) {
        let note = format!(
            "vertex {}, {} {:.2} m above the main road",
            m.vertex,
            match g.edges.get(m.edge) {
                Some(e) => format!("edge {} (w{})", m.edge, e.osm_way),
                None => "the junction surface".to_string(),
            },
            m.above_m
        );
        r.add_at(
            "junction.mouth.above_main",
            1.0,
            case(m.at, m.above_m, 0, note.clone()),
            Place::Vertex(m.vertex as u32),
        );
        r.add(
            &format!("junction.mouth.above_main.{}", m.cause),
            1.0,
            case(m.at, m.above_m, 0, note),
        );
    }
    // The junctions without a surface (spec 4.8.10 W1): measured as drawn –
    // their square-ended strips' step, overlap and verge – so the lint is
    // no longer blind to them; also listed by reason (I4).
    for k in ["step", "overlap", "verge"] {
        r.tallies
            .entry(format!("junction.unsurfaced.{k}"))
            .or_default();
    }
    for (s, why) in &without {
        let v = s.vertex;
        let at = g.vertices[v];
        let here = Place::Vertex(v as u32);
        let n = format!("vertex {v}, {} roads, {why}", s.degree);
        if s.seam_m > SEAM_M {
            let worst = format!(
                "{n}; worst at {:.1},{:.1} between edges {} and {}",
                s.seam_at[0], s.seam_at[1], s.seam_owners[0], s.seam_owners[1]
            );
            r.add_at(
                "junction.unsurfaced.step",
                1.0,
                case(at, s.seam_m, 0, worst),
                here,
            );
        }
        if s.zfight_m2 > ZFIGHT_M2 {
            r.add_at(
                "junction.unsurfaced.overlap",
                s.zfight_m2,
                case(at, s.zfight_m2, 0, n.clone()),
                here,
            );
        }
        if s.verge_m2 > VERGE_M2 {
            r.add_at(
                "junction.unsurfaced.verge",
                s.verge_m2,
                case(at, s.verge_dh, 0, format!("{n}, {:.1} m²", s.verge_m2)),
                here,
            );
        }
    }
    for (s, why) in without {
        let v = s.vertex;
        let key: String = why
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
            .collect::<String>()
            .split('_')
            .filter(|w| !w.is_empty())
            .collect::<Vec<_>>()
            .join("_");
        r.add_at(
            &format!("junction.no_surface.{key}"),
            1.0,
            case(g.vertices[v], 0.0, 0, format!("vertex {v}")),
            Place::Vertex(v as u32),
        );
    }
}

/// The plan check (spec 4.8.10 B1, W2; [`crate::plan_check`]):
/// `plan.surface_overlap` – two junction surfaces on each other (m²);
/// `crossing.untagged` – two roads crossing without a shared vertex and
/// without a bridge, a tunnel or another OSM `layer` (one drawn through
/// the other); the separated crossings are counted
/// (`crossing.separated.{bridge,tunnel,layer}`, no finding).
fn lint_plan(pkg: &WorldPackage, g: &ocw_world::graph::RoadGraph, r: &mut LintReport) {
    use crate::plan_check::{crossing_counts, plan_crossings, surface_overlaps};
    use ocw_world::junction::plan::Separation;
    let js = match pkg.junctions.as_ref() {
        Some(j) => ocw_world::junction::JunctionSet::with_index(g, j.index_for(g)),
        None => crate::junctions::junction_set(g),
    };
    r.tallies
        .entry("plan.surface_overlap".to_string())
        .or_default();
    for o in surface_overlaps(g, &js) {
        r.add_at(
            "plan.surface_overlap",
            o.area_m2,
            case(
                o.at,
                o.area_m2,
                0,
                format!(
                    "the surfaces of vertices {} and {}, {:.1} m²",
                    o.vertices[0], o.vertices[1], o.area_m2
                ),
            ),
            Place::Vertex(o.vertices[0]),
        );
    }
    let cs = plan_crossings(g);
    let n = crossing_counts(&cs);
    for (k, name) in ["bridge", "tunnel", "layer"].iter().enumerate() {
        r.tallies
            .entry(format!("crossing.separated.{name}"))
            .or_default()
            .count = n[k];
    }
    r.tallies
        .entry("crossing.untagged".to_string())
        .or_default();
    for c in cs.iter().filter(|c| c.separation == Separation::Untagged) {
        let [(a, sa), (b, _)] = c.edges;
        let (ea, eb) = (&g.edges[a], &g.edges[b]);
        r.add_at(
            "crossing.untagged",
            1.0,
            case(
                c.at,
                1.0,
                ea.osm_way,
                format!(
                    "w{} crosses w{} without a shared node, bridge, tunnel or layer: the smaller way dips under",
                    ea.osm_way, eb.osm_way
                ),
            ),
            Place::Edge {
                edge: a as u32,
                from_m: (sa - 2.5).max(0.0),
                to_m: sa + 2.5,
            },
        );
    }
    // The clearance the height solve could not meet (I8; W2b (4)), with
    // the lower way's headroom from the package's traffic rules (Q8 (c)).
    // A crossing without a junction whose smaller way could not dip to
    // its headroom (2026-12-21): `crossing.short`, never failing.
    r.tallies
        .entry("crossing.clearance".to_string())
        .or_default();
    r.tallies.entry("crossing.short".to_string()).or_default();
    let headroom = crate::clearance::of_package(g, pkg.traffic.as_deref());
    for s in crate::clearance::shortfalls(g, &cs, &headroom) {
        let (eu, el) = (&g.edges[s.upper], &g.edges[s.lower]);
        let lower_at = s.lower_m;
        let key = if s.how == Separation::Untagged {
            "crossing.short"
        } else {
            "crossing.clearance"
        };
        r.add_at(
            key,
            s.short_m(),
            case(
                s.at,
                s.short_m(),
                el.osm_way,
                format!(
                    "w{} {:?} over w{}: {:.2} m apart, {:.2} m needed ({} m headroom and the structure)",
                    eu.osm_way,
                    s.how,
                    el.osm_way,
                    s.separation_m,
                    s.required_m,
                    s.headroom_m
                ),
            ),
            Place::Edge {
                edge: s.lower as u32,
                from_m: (lower_at - 2.5).max(0.0),
                to_m: lower_at + 2.5,
            },
        );
    }
}

/// Barriers on a carriageway (section `OBST`, spec §14 Phase 12 12H, Q7):
/// `obstacle.on_road.KIND`, and `obstacle.on_through_road.KIND` where the
/// road is not a dead end – a gate across a through road is a data error,
/// noted here and never solid.
fn lint_obstacles(pkg: &WorldPackage, r: &mut LintReport) {
    let Some(o) = &pkg.obstacles else {
        return;
    };
    let index = pkg
        .graph
        .as_ref()
        .map(|g| (g, SegmentIndex::new(g, 20.0, |_| true)));
    for t in o.tiles.values() {
        for p in t
            .points
            .iter()
            .filter(|p| p.flags & ocw_world::obstacles::ON_ROAD != 0)
        {
            let at = [f64::from(p.pos[0]), f64::from(p.pos[1])];
            let label = p.kind.label().replace(' ', "_");
            let through = index.as_ref().and_then(|(g, idx)| {
                let hit = idx
                    .near(g, at, 15.0)
                    .into_iter()
                    .min_by(|a, b| a.dist.total_cmp(&b.dist))?;
                let e = &g.edges[hit.edge];
                (e.dead_end_m.is_none()).then_some(e.osm_way)
            });
            r.add(
                &format!("obstacle.on_road.{label}"),
                1.0,
                case(at, 1.0, 0, format!("{} on the carriageway", p.kind.label())),
            );
            if let Some(way) = through {
                r.add(
                    &format!("obstacle.on_through_road.{label}"),
                    1.0,
                    case(
                        at,
                        1.0,
                        way,
                        format!("{} across a through road (not solid, Q7)", p.kind.label()),
                    ),
                );
            }
        }
    }
}

/// The kinds of stored point objects that must stand off the road surfaces
/// (I2): posts, pylons and signs. The barriers that stand on a way by
/// design (bollards, gates, lift gates, blocks, cycle barriers) are
/// excepted (I2's rule), mapped trees are plants (I1) and mapped street
/// lamps are checked where the lamp rule places them.
fn off_road_kind(k: ocw_world::obstacles::ObstacleKind) -> Option<&'static str> {
    use ocw_world::obstacles::ObstacleKind::*;
    match k {
        Post => Some("post"),
        Pylon => Some("pylon"),
        NoBikeSign | DismountSign => Some("sign"),
        _ => None,
    }
}

/// A finding of the occupancy map: what (`occupancy.on_road.KIND`,
/// `occupancy.building_on_road`), where, on what and how far in (m).
#[derive(Debug, Clone, PartialEq)]
pub struct OnRoad {
    pub key: String,
    pub at: [f64; 2],
    pub on: String,
    pub depth_m: f64,
}

/// Objects and buildings on the road surfaces, asked of the occupancy map
/// ([`ocw_world::occupancy`], spec 4.8.10 W1; I2 and I3): the street lamps
/// as both apps place them, the stored posts, pylons and signs, and the
/// buildings (outline corners and edge middles 1 m inside the walls, at
/// least 1 m on the surface). `plants-check --others` prints the same.
/// Also the totals tested: (lamps, points, buildings).
pub fn objects_on_roads(pkg: &WorldPackage) -> (Vec<OnRoad>, [usize; 3]) {
    use ocw_world::occupancy::OccupancyMap;
    let mut out = Vec::new();
    let mut totals = [0usize; 3];
    let map = OccupancyMap::new(pkg);
    let mut keys: Vec<TileKey> = pkg.tiles.keys().copied().collect();
    if let Some(b) = &pkg.buildings {
        keys.extend(b.keys().copied());
    }
    if let Some(o) = &pkg.obstacles {
        keys.extend(o.tiles.keys().copied());
    }
    keys.sort_unstable();
    keys.dedup();
    let lamps = ocw_world::lamps::package_lamps(pkg);
    for key in keys {
        let occ = map.tile(key);
        for l in lamps.get(&key).into_iter().flatten() {
            totals[0] += 1;
            let f = l.foot.map(f64::from);
            if let Some(h) = occ.on_road(f, 0.0) {
                out.push(OnRoad {
                    key: "occupancy.on_road.lamp".into(),
                    at: [f[0], f[2]],
                    on: h.kind.label(),
                    depth_m: h.depth_m,
                });
            }
        }
        if let Some(t) = pkg.obstacles.as_ref().and_then(|o| o.tiles.get(&key)) {
            for p in &t.points {
                let Some(what) = off_road_kind(p.kind) else {
                    continue;
                };
                totals[1] += 1;
                let at = [f64::from(p.pos[0]), f64::from(p.pos[1])];
                let Some(y) = pkg.height(at[0], at[1]) else {
                    continue;
                };
                if let Some(h) = occ.on_road([at[0], y, at[1]], 0.0) {
                    out.push(OnRoad {
                        key: format!("occupancy.on_road.{what}"),
                        at,
                        on: h.kind.label(),
                        depth_m: h.depth_m,
                    });
                }
            }
        }
        for b in pkg
            .buildings
            .as_ref()
            .and_then(|b| b.get(&key))
            .into_iter()
            .flatten()
        {
            totals[2] += 1;
            if let Some(f) = building_on_road(pkg, &occ, b) {
                out.push(f);
            }
        }
    }
    (out, totals)
}

/// A building standing on a road surface: an outline corner or edge middle,
/// 1 m inside the walls, at least 1 m on it.
fn building_on_road(
    pkg: &WorldPackage,
    occ: &ocw_world::occupancy::Occupancy,
    b: &ocw_world::buildings::Building,
) -> Option<OnRoad> {
    let n = b.outline.len();
    if n < 3 {
        return None;
    }
    let c = b
        .outline
        .iter()
        .fold([0.0, 0.0], |s, p| {
            [s[0] + f64::from(p[0]), s[1] + f64::from(p[1])]
        })
        .map(|v| v / n as f64);
    for i in 0..n {
        let a = b.outline[i].map(f64::from);
        let e = b.outline[(i + 1) % n].map(f64::from);
        for q in [a, [(a[0] + e[0]) / 2.0, (a[1] + e[1]) / 2.0]] {
            let d = (c[0] - q[0]).hypot(c[1] - q[1]);
            let t = if d > 1.0 { 1.0 / d } else { 0.0 };
            let p = [q[0] + (c[0] - q[0]) * t, q[1] + (c[1] - q[1]) * t];
            let Some(y) = pkg.height(p[0], p[1]) else {
                continue;
            };
            if let Some(h) = occ
                .on_road([p[0], y, p[1]], 0.0)
                .filter(|h| h.depth_m > 1.0)
            {
                return Some(OnRoad {
                    key: "occupancy.building_on_road".into(),
                    at: p,
                    on: h.kind.label(),
                    depth_m: h.depth_m,
                });
            }
        }
    }
    None
}

fn lint_occupancy(pkg: &WorldPackage, r: &mut LintReport) {
    r.tallies
        .entry("occupancy.on_road.lamp".to_string())
        .or_default();
    let (found, _) = objects_on_roads(pkg);
    for f in found {
        r.add(
            &f.key,
            1.0,
            case(
                f.at,
                f.depth_m,
                0,
                format!("on a {}, {:.2} m in", f.on, f.depth_m),
            ),
        );
    }
}

/// Tile borders (I16): the terrain vertices two tiles share (each tile
/// holds both its borders) must have one height – `seam.terrain` where they
/// differ by more than 1 mm.
fn lint_tile_borders(pkg: &WorldPackage, r: &mut LintReport) {
    r.tallies.entry("seam.terrain".to_string()).or_default();
    let n = pkg.samples as usize;
    if n < 2 {
        return;
    }
    let size = f64::from(pkg.tile_size_m);
    let sp = pkg.spacing_m();
    for (key, t) in &pkg.tiles {
        let o = key.origin(size);
        // East and south neighbours: this tile's last column / row is
        // their first.
        for (dx, dz) in [(1, 0), (0, 1)] {
            let nb = TileKey {
                x: key.x + dx,
                z: key.z + dz,
            };
            let Some(u) = pkg.tiles.get(&nb) else {
                continue;
            };
            let (mut worst, mut at) = (0.0f64, o);
            let mut count = 0usize;
            for j in 0..n {
                let (mine, theirs, p) = if dx == 1 {
                    (j * n + n - 1, j * n, [o[0] + size, o[1] + j as f64 * sp])
                } else {
                    ((n - 1) * n + j, j, [o[0] + j as f64 * sp, o[1] + size])
                };
                let (Some(&a), Some(&b)) = (t.heights.get(mine), u.heights.get(theirs)) else {
                    continue;
                };
                let d = f64::from((a - b).abs());
                if d > 1e-3 {
                    count += 1;
                    if d > worst {
                        (worst, at) = (d, p);
                    }
                }
            }
            if count > 0 {
                r.add(
                    "seam.terrain",
                    count as f64,
                    case(
                        at,
                        worst,
                        0,
                        format!(
                            "{count} border vertices differ between tiles {},{} and {},{}",
                            key.x, key.z, nb.x, nb.z
                        ),
                    ),
                );
            }
        }
    }
}

fn case(at: [f64; 2], value: f64, osm: i64, note: String) -> Case {
    Case {
        value,
        at,
        osm,
        note,
    }
}

/// The cause of every interval steeper than its class limit + 1 %
/// ([`crate::junctions::steep_intervals`], with the package's junction
/// surfaces and its bridge decks kept), by (edge, interval).
fn steep_causes(
    pkg: &WorldPackage,
    g: &RoadGraph,
) -> std::collections::HashMap<(usize, usize), crate::junctions::SteepCause> {
    use ocw_world::junction::JunctionSet;
    let js = match pkg.junctions.as_ref() {
        Some(j) => JunctionSet::with_index(g, j.index_for(g)),
        None => JunctionSet::new(g),
    };
    let decks = crate::junctions::bridge_spans(pkg, g);
    let keep = |e: usize, s: f64| {
        !decks
            .iter()
            .any(|d| d.0 == e && s >= d.1 - 1.0 && s <= d.2 + 1.0)
    };
    crate::junctions::steep_intervals(g, &js, &keep)
        .into_iter()
        .map(|s| ((s.edge, s.interval), s.cause))
        .collect()
}

/// Where each edge's junctions reach (spec §4.8.8): per edge and end the
/// reach of its junction surface (the mouth plus a side road's blend; a
/// mitre's corner; `None`: no surface there) and the points where a side
/// road leaves a main road's edge at its own grade (Q6 (d): a crease),
/// metres from the edge's `from` vertex – for the kinks by cause.
pub(crate) fn junction_reaches(
    pkg: &WorldPackage,
    g: &RoadGraph,
) -> Vec<([Option<f64>; 2], Vec<f64>)> {
    use ocw_world::junction::{EndRule, JunctionSet};
    let js = match pkg.junctions.as_ref() {
        Some(j) => JunctionSet::with_index(g, j.index_for(g)),
        None => JunctionSet::new(g),
    };
    (0..g.edges.len())
        .map(|ei| {
            let mut creases = Vec::new();
            let ends = js.ends(g, ei);
            let mut reach = [None; 2];
            for (k, end) in ends.iter().enumerate() {
                reach[k] = match end {
                    Some(EndRule::Patch(p, i)) => {
                        let a = &p.arms[*i];
                        if a.has_corner() {
                            creases.push(a.s_edge(a.edge_m));
                        }
                        Some(a.mouth_m + a.blend_m)
                    }
                    Some(EndRule::Mitre(m, _)) => Some(m.shift_m),
                    Some(EndRule::Inside(_)) => Some(g.edges[ei].length_m()),
                    None => None,
                };
            }
            (reach, creases)
        })
        .collect()
}

/// The cause of a kink at `s` metres along an edge of length `len`
/// (`road.vertical.kink.CAUSE`): `crease` – within one interval of a point
/// where a side road leaves the main road's edge at its own grade (Q6
/// (d)); `junction` – within 30 m beyond a junction surface's reach;
/// `other` – elsewhere.
fn kink_cause(reach: &([Option<f64>; 2], Vec<f64>), s: f64, len: f64) -> &'static str {
    if reach
        .1
        .iter()
        .any(|&c| (c - s).abs() <= PROFILE_STEP_M + 1e-6)
    {
        return "crease";
    }
    let near = |r: Option<f64>, m: f64| r.is_some_and(|r| m <= r + 30.0);
    if near(reach.0[0], s) || near(reach.0[1], len - s) {
        "junction"
    } else {
        "other"
    }
}

fn lint_roads(pkg: &WorldPackage, g: &RoadGraph, r: &mut LintReport) {
    let index = SegmentIndex::new(g, 20.0, |e| !g.edges[e].tunnel);
    let adj = g.adjacency();
    let lens: Vec<f64> = g.edges.iter().map(|e| e.length_m()).collect();
    let water = WaterVertices { pkg };
    let decks = Decks::new(pkg);
    for b in pkg.bridges.iter().flat_map(|t| t.values()).flatten() {
        r.add(
            &format!("bridge.{:?}.{:?}", b.source, b.structure).to_lowercase(),
            f64::from(b.length_m()),
            case(
                [f64::from(b.points[0][0]), f64::from(b.points[0][2])],
                f64::from(b.length_m()),
                b.osm_way,
                format!(
                    "{:?}, {} piers, {} arches",
                    b.material,
                    b.piers.len(),
                    b.arches.len()
                ),
            ),
        );
    }
    let max_half = g.edges.iter().map(|e| e.width_m / 2.0).fold(0.0, f64::max);
    let steep_cause = steep_causes(pkg, g);
    let reaches = junction_reaches(pkg, g);
    for (ei, e) in g.edges.iter().enumerate() {
        let len = lens[ei];
        if e.bridge {
            r.bridge_m += len;
        } else if !e.tunnel {
            r.road_m += len;
        }
        // Horizontal faults.
        let (dups, spikes, crossings) = polyline_faults(&e.points);
        for i in dups {
            r.add(
                "road.horizontal.duplicate_node",
                0.0,
                case(e.points[i], 1.0, e.osm_way, String::new()),
            );
        }
        for i in spikes {
            let (a, b, c) = (e.points[i - 1], e.points[i], e.points[i + 1]);
            let leg = (b[0] - a[0])
                .hypot(b[1] - a[1])
                .min((c[0] - b[0]).hypot(c[1] - b[1]));
            r.add(
                "road.horizontal.spike",
                leg,
                case(b, turn_deg(a, b, c), e.osm_way, format!("leg {leg:.1} m")),
            );
        }
        for i in crossings {
            r.add(
                "road.horizontal.self_crossing",
                0.0,
                case(e.points[i], 1.0, e.osm_way, String::new()),
            );
        }
        // Vertical: grade, steps and kinks of the profile.
        let p = &e.profile;
        let stretch = |a: f64, b: f64| Place::Edge {
            edge: ei as u32,
            from_m: a.max(0.0),
            to_m: b.min(len),
        };
        if p.len() >= 2 {
            // Paths and tracks have no grade limit (never over it).
            let max_grade = grade_limit(e.class).unwrap_or(f64::INFINITY);
            let d: Vec<f64> = (0..p.len())
                .map(|i| (i as f64 * PROFILE_STEP_M).min(len))
                .collect();
            let mut prev_g: Option<f64> = None;
            for i in 0..p.len() - 1 {
                let ds = d[i + 1] - d[i];
                if ds < 1.0 {
                    continue;
                }
                let grade = (p[i + 1] - p[i]) / ds;
                let at = point_at(&e.points, d[i]);
                if grade.abs() > max_grade + 0.01 && !e.bridge && !e.tunnel {
                    let c = || {
                        case(
                            at,
                            grade.abs() * 100.0,
                            e.osm_way,
                            format!("{:?}, limit {:.0} %", e.class, max_grade * 100.0),
                        )
                    };
                    r.add("road.vertical.grade_over_limit", ds, c());
                    // By cause (spec §4.8.8 J2b): the source data steeper
                    // than the limit between fixed heights, near a junction
                    // surface, elsewhere.
                    let cause = steep_cause.get(&(ei, i)).map_or("other", |c| c.key());
                    r.add_at(
                        &format!("road.vertical.grade_over_limit.{cause}"),
                        ds,
                        c(),
                        stretch(d[i], d[i + 1]),
                    );
                }
                if (p[i + 1] - p[i]).abs() > 1.0 && grade.abs() > max_grade + 0.05 {
                    r.add_at(
                        "road.vertical.step",
                        ds,
                        case(
                            at,
                            (p[i + 1] - p[i]).abs(),
                            e.osm_way,
                            format!("{:?}", e.class),
                        ),
                        stretch(d[i], d[i + 1]),
                    );
                }
                if let Some(pg) = prev_g
                    && (grade - pg).abs() > 0.08
                {
                    let c = || {
                        case(
                            at,
                            (grade - pg).abs() * 100.0,
                            e.osm_way,
                            format!("{:+.1} % → {:+.1} %", pg * 100.0, grade * 100.0),
                        )
                    };
                    r.add("road.vertical.kink", ds, c());
                    let cause = kink_cause(&reaches[ei], d[i], len);
                    r.add_at(
                        &format!("road.vertical.kink.{cause}"),
                        ds,
                        c(),
                        stretch(d[i] - ds, d[i + 1]),
                    );
                }
                prev_g = Some(grade);
            }
        }
        if e.tunnel || p.is_empty() {
            continue;
        }
        let half = e.width_m / 2.0;
        for (c, s, dir) in walk(&e.points, ROAD_STEP_M) {
            let y = profile_at(p, len, s);
            let on_bridge = e.bridge || decks.on_deck(c, y);
            let kind = if on_bridge { "bridge" } else { "untagged" };
            if on_bridge && !e.bridge {
                // A detected bridge: its length counts as bridge.
                r.bridge_m += ROAD_STEP_M;
                r.road_m -= ROAD_STEP_M;
            }
            // Surface against the terrain, across the road.
            let (mut max_gap, mut min_gap) = (f64::NEG_INFINITY, f64::INFINITY);
            for off in [-(half - 0.25).max(0.0), 0.0, (half - 0.25).max(0.0)] {
                let q = [c[0] - dir[1] * off, c[1] + dir[0] * off];
                if let Some(t) = pkg.surface_height(q[0], q[1]) {
                    max_gap = max_gap.max(y - t);
                    min_gap = min_gap.min(y - t);
                }
            }
            if max_gap.is_finite() {
                let here = stretch(s - ROAD_STEP_M / 2.0, s + ROAD_STEP_M / 2.0);
                if min_gap < -0.05 {
                    r.add_at(
                        &format!("road.buried.{kind}"),
                        ROAD_STEP_M,
                        case(c, -min_gap, e.osm_way, format!("{:?}", e.class)),
                        here,
                    );
                }
                if max_gap > FLOAT_M {
                    r.add_at(
                        &format!("road.float.{kind}.{}", float_band(max_gap)),
                        ROAD_STEP_M,
                        case(
                            c,
                            max_gap,
                            e.osm_way,
                            format!("{:?} {}", e.class, e.name.as_deref().unwrap_or("")),
                        ),
                        here,
                    );
                    if !on_bridge {
                        let cause = if water.near_water(c) {
                            "water"
                        } else if index.near(g, c, max_half + 15.0).iter().any(|h| {
                            let o = &g.edges[h.edge];
                            h.edge != ei
                                && !o.bridge
                                && h.dist <= o.width_m / 2.0 + 15.0
                                && !o.profile.is_empty()
                                && profile_at(&o.profile, lens[h.edge], h.along) < y - 0.5
                        }) {
                            "lower_road_nearby"
                        } else {
                            "other"
                        };
                        r.add(
                            &format!("road.float_cause.{cause}"),
                            ROAD_STEP_M,
                            case(c, max_gap, e.osm_way, String::new()),
                        );
                    }
                }
            }
            // Untagged road over water (a missing bridge).
            if !on_bridge
                && let Some(lu) = &pkg.landuse
                && lu.class_at(f64::from(pkg.tile_size_m), c[0], c[1]) == Some(LandClass::Water)
            {
                r.add(
                    "road.over_water_untagged",
                    ROAD_STEP_M,
                    case(c, 1.0, e.osm_way, format!("{:?}", e.class)),
                );
            }
            // Other strips under this point at a different height.
            for h in index.near(g, c, max_half) {
                let o = &g.edges[h.edge];
                if h.edge == ei
                    || o.tunnel
                    || o.profile.is_empty()
                    || h.dist > o.width_m / 2.0 - 0.25
                {
                    continue;
                }
                let dh = (profile_at(&o.profile, lens[h.edge], h.along) - y).abs();
                if dh <= STEP_M {
                    continue;
                }
                let shares = [e.from, e.to].iter().any(|v| *v == o.from || *v == o.to);
                // Two roads sharing a junction: the drawn junction surface
                // is measured by `junction.seam` (`lint_junctions`, spec
                // §4.8.8 J2; it replaced `junction.surface_step`).
                if !shares && !(e.bridge || o.bridge) {
                    r.add_at(
                        "road.crossing_step_untagged",
                        ROAD_STEP_M,
                        case(c, dh, e.osm_way, format!("over/under way {}", o.osm_way)),
                        stretch(s - ROAD_STEP_M / 2.0, s + ROAD_STEP_M / 2.0),
                    );
                }
            }
        }
    }
    // Junctions: the profile ends of all roads meeting there.
    let mm_js = match pkg.junctions.as_ref() {
        Some(j) => ocw_world::junction::JunctionSet::with_index(g, j.index_for(g)),
        None => ocw_world::junction::JunctionSet::new(g),
    };
    let mm_spans = crate::junctions::bridge_spans(pkg, g);
    for (v, edges) in adj.iter().enumerate() {
        let ends: Vec<f64> = edges
            .iter()
            .filter_map(|&ei| {
                let e = &g.edges[ei];
                let p = &e.profile;
                if p.is_empty() {
                    return None;
                }
                Some(if e.from.0 as usize == v {
                    p[0]
                } else {
                    p[p.len() - 1]
                })
            })
            .collect();
        if ends.len() >= 2 {
            let lo = ends.iter().copied().fold(f64::INFINITY, f64::min);
            let hi = ends.iter().copied().fold(f64::NEG_INFINITY, f64::max);
            if hi - lo > 0.05 {
                let (cause, odd) = mismatch_cause(g, &mm_js, &mm_spans, v, edges);
                let way = odd.map_or(0, |e| g.edges[e].osm_way);
                r.add_at(
                    "junction.height_mismatch",
                    0.0,
                    case(
                        g.vertices[v],
                        hi - lo,
                        way,
                        format!("vertex {v}, {} roads, cause: {cause}", edges.len()),
                    ),
                    Place::Vertex(v as u32),
                );
                r.add(
                    &format!("junction.height_mismatch.{cause}"),
                    0.0,
                    case(g.vertices[v], hi - lo, way, format!("vertex {v}")),
                );
            }
        }
        // Dead ends that nearly touch another road.
        if edges.len() == 1
            && !g
                .boundary_vertices
                .contains(&ocw_world::graph::VertexId(v as u32))
        {
            let own = &g.edges[edges[0]];
            let pv = g.vertices[v];
            let yv = if own.from.0 as usize == v {
                own.profile.first()
            } else {
                own.profile.last()
            };
            if let Some(h) = index.near(g, pv, NEAR_MISS_M).into_iter().find(|h| {
                let o = &g.edges[h.edge];
                h.edge != edges[0]
                    && o.from.0 as usize != v
                    && o.to.0 as usize != v
                    && h.dist > 0.05
            }) {
                let o = &g.edges[h.edge];
                let dh = match yv {
                    Some(&y) if !o.profile.is_empty() => {
                        (profile_at(&o.profile, lens[h.edge], h.along) - y).abs()
                    }
                    _ => 0.0,
                };
                r.add(
                    "road.near_miss_end",
                    0.0,
                    case(
                        pv,
                        h.dist,
                        own.osm_way,
                        format!(
                            "{:.1} m from way {}, {dh:.1} m apart in height",
                            h.dist, o.osm_way
                        ),
                    ),
                );
            }
        }
    }
}

/// The cause of a vertex whose roads end at different heights (spec 4.8.10
/// W1, `junction.height_mismatch.CAUSE`) and the edge farthest from the
/// others' median. On a built package the stage that wrote the profile
/// last is no longer known (the build's own check records it:
/// [`crate::findings::ProfileLedger`]); it is read from what that edge is:
/// `bridge_deck` (a bridge or a detected bridge span: `plan_span_profiles`),
/// `tunnel`, `region_border` (a profile taken from the context graph at the
/// border: `transfer_profiles`), `side_path` (a path drawn along a road,
/// J7), `no_surface` (three or more roads without a junction surface:
/// nothing reconciles them), `junction_surface` (a patch or mitre whose
/// arm was written after `reconcile_profiles`: the world patch or the
/// post-step `junctions`), else `other`.
fn mismatch_cause(
    g: &RoadGraph,
    js: &ocw_world::junction::JunctionSet,
    spans: &[(usize, f64, f64)],
    v: usize,
    edges: &[usize],
) -> (&'static str, Option<usize>) {
    let end = |ei: usize| {
        let e = &g.edges[ei];
        if e.from.0 as usize == v {
            e.profile.first().copied()
        } else {
            e.profile.last().copied()
        }
    };
    let mut hs: Vec<f64> = edges.iter().filter_map(|&e| end(e)).collect();
    hs.sort_by(f64::total_cmp);
    let median = hs.get(hs.len() / 2).copied().unwrap_or(0.0);
    let odd = edges
        .iter()
        .copied()
        .filter(|&e| end(e).is_some())
        .max_by(|&a, &b| {
            let da = (end(a).unwrap_or(median) - median).abs();
            let db = (end(b).unwrap_or(median) - median).abs();
            da.total_cmp(&db)
        });
    let Some(o) = odd else {
        return ("other", None);
    };
    let e = &g.edges[o];
    if e.bridge {
        return ("bridge_deck", odd);
    }
    if e.tunnel {
        return ("tunnel", odd);
    }
    if g.boundary_vertices
        .contains(&ocw_world::graph::VertexId(v as u32))
    {
        return ("region_border", odd);
    }
    let near_end = |s: f64| s <= 1.0 || s >= e.length_m() - 1.0;
    if spans
        .iter()
        .any(|&(se, a, b)| se == o && (near_end(a) || near_end(b)))
    {
        return ("bridge_deck", odd);
    }
    if js.side_paths().get(o).copied().unwrap_or(false) {
        return ("side_path", odd);
    }
    match js.rule(g, v) {
        Some(_) => ("junction_surface", odd),
        None if edges.len() >= 3 => ("no_surface", odd),
        None => ("other", odd),
    }
}

fn point_at(points: &[[f64; 2]], d: f64) -> [f64; 2] {
    let mut walked = 0.0;
    for w in points.windows(2) {
        let len = (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1]);
        if walked + len >= d && len > 0.0 {
            let t = ((d - walked) / len).clamp(0.0, 1.0);
            return [
                w[0][0] + (w[1][0] - w[0][0]) * t,
                w[0][1] + (w[1][1] - w[0][1]) * t,
            ];
        }
        walked += len;
    }
    *points.last().expect("non-empty")
}

/// Neighbouring water vertices whose levels differ visibly.
fn lint_water_grid(pkg: &WorldPackage, r: &mut LintReport) {
    let Some(lu) = &pkg.landuse else {
        return;
    };
    let n = pkg.samples as usize;
    let sp = pkg.spacing_m();
    let size = f64::from(pkg.tile_size_m);
    for (key, t) in &lu.tiles {
        if t.water.is_empty() {
            continue;
        }
        let o = key.origin(size);
        let levels: BTreeMap<u32, f32> = t.water.iter().copied().collect();
        for (&idx, &l) in &levels {
            let (i, k) = (idx as usize % n, idx as usize / n);
            for (di, dk) in [(1, 0), (0, 1)] {
                if i + di >= n || k + dk >= n {
                    continue;
                }
                let j = ((k + dk) * n + i + di) as u32;
                if let Some(&m) = levels.get(&j) {
                    let dl = f64::from((l - m).abs());
                    if dl > 0.5 {
                        r.add(
                            "water.level_step",
                            1.0,
                            case(
                                [o[0] + i as f64 * sp, o[1] + k as f64 * sp],
                                dl,
                                0,
                                String::new(),
                            ),
                        );
                    }
                }
            }
        }
    }
}

/// The water level stored at the grid vertex nearest to `p`.
fn level_near(pkg: &WorldPackage, p: [f64; 2]) -> Option<f64> {
    let lu = pkg.landuse.as_ref()?;
    let size = f64::from(pkg.tile_size_m);
    let key = TileKey::containing(p, size);
    let t = lu.tiles.get(&key)?;
    let o = key.origin(size);
    let n = pkg.samples as usize;
    let sp = pkg.spacing_m();
    let i = (((p[0] - o[0]) / sp).round() as usize).min(n - 1);
    let k = (((p[1] - o[1]) / sp).round() as usize).min(n - 1);
    t.water_level((k * n + i) as u32).map(f64::from)
}

fn lint_rivers_and_lakes(pkg: &WorldPackage, w: &WaterBodies, r: &mut LintReport) {
    for chain in crate::water::river_chains(&w.rivers) {
        let width = chain
            .iter()
            .map(|&i| w.rivers[i].width_m)
            .fold(0.0, f64::max);
        if width < crate::landuse::SURFACE_MIN_WIDTH_M {
            continue;
        }
        let mut line: Vec<[f64; 2]> = Vec::new();
        for &i in &chain {
            let skip = usize::from(!line.is_empty());
            line.extend_from_slice(&w.rivers[i].points[skip..]);
        }
        let osm = w.rivers[chain[0]].osm_way;
        let mut lowest = f64::INFINITY;
        let mut prev: Option<f64> = None;
        for p in crate::profile::resample(&line, crate::water::RIVER_STEP_M) {
            let Some(l) = level_near(pkg, p) else {
                prev = None;
                continue;
            };
            if l > lowest + 0.3 {
                r.add(
                    "water.river_uphill",
                    crate::water::RIVER_STEP_M,
                    case(p, l - lowest, osm, String::new()),
                );
            }
            if let Some(q) = prev
                && (l - q).abs() > 0.5
            {
                r.add(
                    "water.river_step",
                    crate::water::RIVER_STEP_M,
                    case(p, (l - q).abs(), osm, String::new()),
                );
            }
            lowest = lowest.min(l);
            prev = Some(l);
        }
    }
    let sp = pkg.spacing_m();
    for lake in &w.lakes {
        let b = lake.bbox;
        let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
        let mut at = [0.0, 0.0];
        let mut z = (b[1] / sp).ceil() * sp;
        while z <= b[3] {
            let mut x = (b[0] / sp).ceil() * sp;
            while x <= b[2] {
                if lake.contains([x, z])
                    && let Some(l) = level_near(pkg, [x, z])
                {
                    lo = lo.min(l);
                    if l > hi {
                        hi = l;
                        at = [x, z];
                    }
                }
                x += sp;
            }
            z += sp;
        }
        if hi - lo > 0.25 {
            r.add(
                "water.lake_not_level",
                1.0,
                case(at, hi - lo, lake.osm_id, String::new()),
            );
        }
    }
}

fn lint_buildings(pkg: &WorldPackage, r: &mut LintReport) {
    let Some(b) = &pkg.buildings else {
        return;
    };
    for bd in b.values().flatten() {
        let mut pts: Vec<[f64; 2]> = bd
            .outline
            .iter()
            .map(|p| [f64::from(p[0]), f64::from(p[1])])
            .collect();
        let n = pts.len().max(1) as f64;
        let c = pts
            .iter()
            .fold([0.0, 0.0], |a, p| [a[0] + p[0] / n, a[1] + p[1] / n]);
        pts.push(c);
        let hs: Vec<f64> = pts
            .iter()
            .filter_map(|p| pkg.surface_height(p[0], p[1]))
            .collect();
        if hs.is_empty() {
            continue;
        }
        let lo = hs.iter().copied().fold(f64::INFINITY, f64::min);
        let hi = hs.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        let (base, eave) = (f64::from(bd.base_y), f64::from(bd.eave_y));
        if lo < base - 0.02 {
            r.add(
                "building.floating",
                1.0,
                case(c, base - lo, 0, format!("{:?}", bd.kind)),
            );
        }
        if hi > base + 0.5 * (eave - base) {
            r.add(
                "building.half_buried",
                1.0,
                case(
                    c,
                    hi - base,
                    0,
                    format!("{:?}, wall {:.1} m", bd.kind, eave - base),
                ),
            );
        }
        if hi - lo > 3.0 {
            r.add(
                "building.on_steep_slope",
                1.0,
                case(c, hi - lo, 0, format!("{:?}", bd.kind)),
            );
        }
    }
}

/// Components up to this many cells count as slivers (5 m cells: 50 m²).
pub const SLIVER_CELLS: usize = 2;
/// Unclassified holes up to this many cells between areas count as gaps.
pub const GAP_CELLS: usize = 6;

/// Small connected components of one class in a cell grid (4-neighbour),
/// not touching the grid border: (class, cells, neighbour classes).
pub fn small_components(
    classes: &[LandClass],
    n: usize,
    max: usize,
) -> Vec<(LandClass, Vec<usize>, Vec<LandClass>)> {
    let mut seen = vec![false; classes.len()];
    let mut out = Vec::new();
    for start in 0..classes.len() {
        if seen[start] {
            continue;
        }
        let class = classes[start];
        let mut stack = vec![start];
        seen[start] = true;
        let mut cells = Vec::new();
        let mut border = false;
        let mut around: Vec<LandClass> = Vec::new();
        while let Some(c) = stack.pop() {
            cells.push(c);
            let (i, k) = (c % n, c / n);
            if i == 0 || k == 0 || i == n - 1 || k == n - 1 {
                border = true;
            }
            let mut nb = Vec::with_capacity(4);
            if i > 0 {
                nb.push(c - 1);
            }
            if i + 1 < n {
                nb.push(c + 1);
            }
            if k > 0 {
                nb.push(c - n);
            }
            if k + 1 < n {
                nb.push(c + n);
            }
            for d in nb {
                if classes[d] == class {
                    if !seen[d] {
                        seen[d] = true;
                        stack.push(d);
                    }
                } else if !around.contains(&classes[d]) {
                    around.push(classes[d]);
                }
            }
        }
        if !border && cells.len() <= max {
            out.push((class, cells, around));
        }
    }
    out
}

fn lint_landuse(pkg: &WorldPackage, r: &mut LintReport) {
    let Some(lu) = &pkg.landuse else {
        return;
    };
    let n = lu.cells as usize;
    let size = f64::from(pkg.tile_size_m);
    let cell = size / n as f64;
    for (key, t) in &lu.tiles {
        let o = key.origin(size);
        for (class, cells, around) in small_components(&t.classes, n, GAP_CELLS) {
            let c = cells[0];
            let at = [
                o[0] + ((c % n) as f64 + 0.5) * cell,
                o[1] + ((c / n) as f64 + 0.5) * cell,
            ];
            let area = cells.len() as f64 * cell * cell;
            if class == LandClass::Default {
                if around.len() == 1 {
                    r.add(
                        "landuse.gap",
                        area,
                        case(at, cells.len() as f64, 0, format!("in {:?}", around[0])),
                    );
                }
            } else if class != LandClass::Water && cells.len() <= SLIVER_CELLS {
                r.add(
                    "landuse.sliver",
                    area,
                    case(
                        at,
                        cells.len() as f64,
                        0,
                        format!("{class:?} in {around:?}"),
                    ),
                );
            }
        }
    }
}

/// Water drawn on land (`water.on_land`, spec 4.8.1): a grid vertex with a
/// water level above its terrain (the surface shows there) farther than
/// this many grid steps from every OSM water area (and the sea) and from
/// the mapped width of every river line outside them. The shore fit and
/// the level ring around the water reach 1.5 steps beyond an outline.
pub const ON_LAND_CELLS: f64 = 2.5;
/// Water shows where its level is this far above the terrain (m).
pub const ON_LAND_VISIBLE_M: f64 = 0.05;

/// Water drawn where OSM has land (the Rhine dike at Wörth, 2026-12-05:
/// the band of the river line's `width=200` flooded the meadow and a
/// factory beside the riverbank area). Every grid vertex of `pkg` whose
/// water level lies at least [`ON_LAND_VISIBLE_M`] above its terrain is
/// tested against the water areas of `areas` and `sea` (inside, or within
/// [`ON_LAND_CELLS`] grid steps of an outline) and the parts of the water
/// lines outside them ([`crate::landuse::uncovered_lines`], within half
/// their width plus the same margin). The rest is a case: its value the
/// distance (m) to the nearest water it may belong to (capped at 1 km),
/// its amount the cell area (m²). `world-builder package` refuses a
/// package with any case, `world-builder lint` lists them.
pub fn water_on_land(
    pkg: &WorldPackage,
    areas: &[crate::landuse::Area],
    sea: Option<&crate::landuse::Area>,
    lines: &[crate::landuse::WaterLine],
) -> Tally {
    let mut tally = Tally::default();
    let Some(lu) = &pkg.landuse else {
        return tally;
    };
    let n = pkg.samples as usize;
    let sp = pkg.spacing_m();
    let size = f64::from(pkg.tile_size_m);
    let tol = ON_LAND_CELLS * sp;
    let water: Vec<&crate::landuse::Area> = areas
        .iter()
        .chain(sea)
        .filter(|a| a.class == LandClass::Water)
        .collect();
    let pieces = crate::landuse::uncovered_lines(areas, sea, lines);
    let piece_box: Vec<[f64; 4]> = pieces
        .iter()
        .map(|piece| {
            let l = &piece.line;
            let (mut lo, mut hi) = ([f64::MAX; 2], [f64::MIN; 2]);
            for p in &l.points {
                lo = [lo[0].min(p[0]), lo[1].min(p[1])];
                hi = [hi[0].max(p[0]), hi[1].max(p[1])];
            }
            let h = l.width_m / 2.0;
            [lo[0] - h, lo[1] - h, hi[0] + h, hi[1] + h]
        })
        .collect();
    let within = |b: [f64; 4], p: [f64; 2], m: f64| {
        p[0] >= b[0] - m && p[0] <= b[2] + m && p[1] >= b[1] - m && p[1] <= b[3] + m
    };
    const FAR_M: f64 = 1000.0;
    // Distance (m) from `p` to the water it may belong to, 0 inside.
    let distance = |p: [f64; 2]| -> f64 {
        let mut best = FAR_M;
        for a in water.iter().filter(|a| within(a.bbox, p, FAR_M)) {
            if within(a.bbox, p, 0.0) && crate::areas::inside_rings(p, &a.rings) {
                return 0.0;
            }
            for ring in &a.rings {
                for j in 0..ring.len() {
                    let (s, e) = (ring[j], ring[(j + 1) % ring.len()]);
                    best = best.min(crate::spatial::foot_on_segment(p, s, e).0);
                }
            }
            if best <= tol {
                return best;
            }
        }
        for (l, b) in pieces.iter().zip(&piece_box) {
            if !within(*b, p, best) {
                continue;
            }
            if let Some(d) = l.distance(p) {
                best = best.min((d - l.line.width_m / 2.0).max(0.0));
            }
        }
        best
    };
    for (key, t) in &lu.tiles {
        let Some(tile) = pkg.tiles.get(key) else {
            continue;
        };
        let o = key.origin(size);
        for &(idx, level) in &t.water {
            let Some(&h) = tile.heights.get(idx as usize) else {
                continue;
            };
            // The sea's surface is the coastline's (its level fixed).
            if f64::from(level) - f64::from(h) < ON_LAND_VISIBLE_M
                || (sea.is_some() && f64::from(level) == crate::landuse::SEA_LEVEL_M)
            {
                continue;
            }
            let (i, k) = (idx as usize % n, idx as usize / n);
            let p = [o[0] + i as f64 * sp, o[1] + k as f64 * sp];
            let d = distance(p);
            if d > tol {
                tally.add(
                    sp * sp,
                    case(
                        p,
                        d,
                        0,
                        format!(
                            "water {:.1} m over the ground, {d:.0} m from the OSM water",
                            level - h
                        ),
                    ),
                );
            }
        }
    }
    tally
}

/// The projections of a set of packages that join (spec 4.7.3 KP, 2.2.2):
/// every member must map into the first one's metres – the local rule
/// around any origins, or UTM frames (of one zone by a shift, of two
/// zones by a rotation and a shift, spec 4.7.4 S-3a). A set mixing the
/// local rule and UTM is refused with the first misfit (the rider's world
/// set would refuse to join it as well). `members` are
/// (name, projection), the home package first.
pub fn set_projections(members: &[(String, ocw_world::geo::Projection)]) -> Result<String, String> {
    let Some((home_name, home)) = members.first() else {
        return Ok("projection: no packages".into());
    };
    for (name, p) in &members[1..] {
        ocw_world::world_set::Frame::between_projections(p, home)
            .map_err(|e| format!("projection: {name} does not join {home_name}: {e}"))?;
    }
    Ok(format!(
        "projection: {} package(s) in {} ({})",
        members.len(),
        home.kind().label(),
        home.describe()
    ))
}

/// The report as text: one line per check with count, amount and the worst
/// cases with latitude / longitude.
pub fn format_report(r: &LintReport, proj: ocw_world::geo::Projection) -> String {
    use std::fmt::Write;
    let mut s = String::new();
    let _ = writeln!(
        s,
        "roads: {:.1} km (+ {:.1} km bridges)",
        r.road_m / 1000.0,
        r.bridge_m / 1000.0
    );
    for (k, t) in &r.tallies {
        let amount = if k.starts_with("road.")
            || k.starts_with("junction.surface")
            || k.starts_with("water.river")
        {
            format!(", {:.0} m", t.amount)
        } else if k.starts_with("landuse") || k == "water.on_land" {
            format!(", {:.0} m²", t.amount)
        } else {
            String::new()
        };
        let share = if k.starts_with("road.float")
            || k.starts_with("road.buried")
            || k.starts_with("road.over_water")
        {
            let total = if k.contains(".bridge") {
                r.bridge_m
            } else {
                r.road_m
            };
            format!(
                " ({:.3} % of {})",
                100.0 * t.amount / total.max(1.0),
                if k.contains(".bridge") {
                    "bridges"
                } else {
                    "roads"
                }
            )
        } else {
            String::new()
        };
        let _ = writeln!(s, "{k}: {}{amount}{share}", t.count);
        for c in t.worst.iter().take(3) {
            let (lat, lon) = proj.unproject(c.at);
            let osm = if c.osm > 0 {
                format!(" way {}", c.osm)
            } else if c.osm < 0 {
                format!(" relation {}", -c.osm)
            } else {
                String::new()
            };
            let _ = writeln!(
                s,
                "    {:.2} at {:.0},{:.0} ({lat:.5},{lon:.5}){osm} {}",
                c.value, c.at[0], c.at[1], c.note
            );
        }
    }
    s
}

/// The floating-road measure of `world-builder check` (spec 4.3
/// *Resolution decision*): how much of the roads and of the paths lies
/// above the drawn ground under its tread – the share of samples (every
/// [`ROAD_STEP_M`] along, at the centre and 0.25 m inside both edges, the
/// highest gap of the three) more than 0.5 m and more than 1.5 m above it,
/// and those under it (the ground over the surface by more than 5 cm).
/// Bridges (tagged and detected decks) and tunnels are left out.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct FloatShare {
    /// Samples, over 0.5 m, over 1.5 m, buried: of paths (class `Path`,
    /// 1.8 m wide by default).
    pub path: [usize; 4],
    /// The same of tracks (class `Track`).
    pub track: [usize; 4],
    /// The same of every other road.
    pub road: [usize; 4],
}

impl FloatShare {
    /// One line for the check's output.
    pub fn line(&self) -> String {
        let part = |name: &str, c: &[usize; 4]| {
            let pc = |n: usize| 100.0 * n as f64 / c[0].max(1) as f64;
            format!(
                "{name} {} samples: {:.2} % > 0.5 m, {:.2} % > 1.5 m above the ground, {:.3} % under it",
                c[0],
                pc(c[1]),
                pc(c[2]),
                pc(c[3])
            )
        };
        format!(
            "floating roads: {}; {}; {}",
            part("roads", &self.road),
            part("tracks", &self.track),
            part("paths", &self.path)
        )
    }
}

/// [`FloatShare`] of `pkg` (its graph's profiles against the drawn ground,
/// [`WorldPackage::surface_height`]).
pub fn float_share(pkg: &WorldPackage) -> FloatShare {
    let mut out = FloatShare::default();
    let Some(g) = &pkg.graph else {
        return out;
    };
    let decks = Decks::new(pkg);
    for e in &g.edges {
        let p = &e.profile;
        if e.tunnel || e.bridge || p.is_empty() {
            continue;
        }
        let len = e.length_m();
        let half = e.width_m / 2.0;
        let c = match e.class {
            ocw_world::graph::RoadClass::Path => &mut out.path,
            ocw_world::graph::RoadClass::Track => &mut out.track,
            _ => &mut out.road,
        };
        for (at, s, dir) in walk(&e.points, ROAD_STEP_M) {
            let y = profile_at(p, len, s);
            if decks.on_deck(at, y) {
                continue;
            }
            let (mut max_gap, mut min_gap) = (f64::NEG_INFINITY, f64::INFINITY);
            for off in [-(half - 0.25).max(0.0), 0.0, (half - 0.25).max(0.0)] {
                let q = [at[0] - dir[1] * off, at[1] + dir[0] * off];
                if let Some(t) = pkg.surface_height(q[0], q[1]) {
                    max_gap = max_gap.max(y - t);
                    min_gap = min_gap.min(y - t);
                }
            }
            if !max_gap.is_finite() {
                continue;
            }
            c[0] += 1;
            c[1] += usize::from(max_gap > 0.5);
            c[2] += usize::from(max_gap > 1.5);
            c[3] += usize::from(min_gap < -0.05);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_set_of_joining_packages_shares_one_kind_of_projection() {
        use ocw_world::geo::{Projection, UtmFrame, UtmZone};
        let utm = Projection::utm_around(48.6, 8.2);
        let Projection::Utm(u) = utm else {
            unreachable!()
        };
        let north = Projection::Utm(UtmFrame {
            northing0: u.northing0 + 40_000.0,
            ..u
        });
        let ok = set_projections(&[("south".into(), utm), ("north".into(), north)]).unwrap();
        assert!(ok.contains("utm") && ok.contains("32N"), "{ok}");
        // Today's local sets: different origins still join (the frame).
        assert!(
            set_projections(&[
                ("a".into(), Projection::local(47.92, 7.96)),
                ("b".into(), Projection::local(48.3, 8.1)),
            ])
            .is_ok()
        );
        // Mixed kinds are refused, naming the misfit; two zones join by a
        // frame with a rotation since the grid (spec 4.7.4 S-3a).
        let e = set_projections(&[
            ("south".into(), utm),
            ("old".into(), Projection::local(47.92, 7.96)),
        ])
        .unwrap_err();
        assert!(e.contains("old does not join south"), "{e}");
        let other_zone = Projection::Utm(UtmFrame {
            zone: UtmZone::new(31, false).unwrap(),
            ..u
        });
        assert!(set_projections(&[("a".into(), utm), ("b".into(), other_zone)]).is_ok());
    }
    use ocw_world::buildings::{Building, BuildingKind, Roof};
    use ocw_world::graph::{Edge, EdgeId, Oneway, RoadClass, VertexId};
    use ocw_world::landuse::{LandUse, LandUseTile};
    use ocw_world::package::Tile;

    fn edge(
        points: Vec<[f64; 2]>,
        from: u32,
        to: u32,
        class: RoadClass,
        profile: Vec<f64>,
    ) -> Edge {
        Edge {
            id: EdgeId(u64::from(from) * 100 + u64::from(to)),
            from: VertexId(from),
            to: VertexId(to),
            points,
            class,
            name: None,
            width_m: class.default_width_m(),
            bridge: false,
            tunnel: false,
            dead_end_m: None,
            boundary: false,
            oneway: Oneway::No,
            bike: Default::default(),
            osm_way: i64::from(from) + 1,
            profile,
        }
    }

    /// Flat terrain at 100 m; a primary road along z = 500 at 100.3 m (as
    /// the builder leaves it), a side road rising 1 m in its first 5 m, a
    /// dead end 2 m short of the primary, a floating track and a profile
    /// with a 3 m step.
    fn pkg() -> WorldPackage {
        let n = 101usize;
        let key = TileKey { x: 0, z: 0 };
        let mut tiles = std::collections::BTreeMap::new();
        tiles.insert(
            key,
            Tile {
                key,
                heights: vec![100.0; n * n],
                roads: vec![],
            },
        );
        let main = edge(
            vec![[100.0, 500.0], [500.0, 500.0], [900.0, 500.0]],
            0,
            1,
            RoadClass::Primary,
            vec![100.3; 161],
        );
        let side = edge(
            vec![[500.0, 500.0], [500.0, 300.0]],
            1,
            2,
            RoadClass::Residential,
            (0..41)
                .map(|i| if i == 0 { 100.3 } else { 101.3 })
                .collect(),
        );
        let near_miss = edge(
            vec![[300.0, 502.0], [300.0, 700.0]],
            3,
            4,
            RoadClass::Residential,
            vec![100.3; 41],
        );
        let floating = edge(
            vec![[700.0, 800.0], [800.0, 800.0]],
            5,
            6,
            RoadClass::Track,
            vec![102.0; 21],
        );
        let mut step = vec![100.3; 21];
        for h in step.iter_mut().skip(10) {
            *h += 3.0;
        }
        let stepped = edge(
            vec![
                [100.0, 900.0],
                [150.0, 900.0],
                [150.05, 900.0],
                [200.0, 900.0],
            ],
            7,
            8,
            RoadClass::Residential,
            step,
        );
        let g = RoadGraph {
            vertices: vec![
                [100.0, 500.0],
                [500.0, 500.0],
                [500.0, 300.0],
                [300.0, 502.0],
                [300.0, 700.0],
                [700.0, 800.0],
                [800.0, 800.0],
                [100.0, 900.0],
                [200.0, 900.0],
            ],
            edges: vec![main, side, near_miss, floating, stepped],
            boundary_vertices: Default::default(),
        };
        let mut classes = vec![LandClass::Forest; 200 * 200];
        classes[50 * 200 + 50] = LandClass::Meadow;
        WorldPackage {
            name: "t".into(),
            origin: (47.0, 9.0),
            tile_size_m: 1000.0,
            samples: n as u32,
            tiles,
            graph: Some(g.into()),
            landuse: Some(LandUse {
                cells: 200,
                tiles: [(
                    key,
                    LandUseTile {
                        classes,
                        water: vec![],
                    },
                )]
                .into(),
            }),
            buildings: Some(
                [(
                    key,
                    vec![Building {
                        kind: BuildingKind::House,
                        outline: vec![
                            [600.0, 600.0],
                            [610.0, 600.0],
                            [610.0, 610.0],
                            [600.0, 610.0],
                        ],
                        holes: vec![],
                        base_y: 101.0,
                        eave_y: 107.0,
                        roof: Roof::Flat,
                        tags: Default::default(),
                        parts: Default::default(),
                    }],
                )]
                .into(),
            ),
            bridges: None,
            time_zone: None,
            routes: vec![],
            region: None,
            look: Default::default(),
            obstacles: None,
            places: None,
            junctions: None,
            traffic: None,
            aero: None,
            projection: None,
        }
    }

    #[test]
    fn the_lint_finds_what_looks_wrong() {
        let r = lint(&pkg(), None);
        // The track floats 2 m over 100 m.
        let f = r.get("road.float.untagged.1.5-3m");
        assert!((100.0..=106.0).contains(&f.amount), "{f:?}");
        assert!(r.get("road.float_cause.other").count >= f.count);
        // The side road floats too, beside the lower primary.
        assert!(r.count("road.float_cause.lower_road_nearby") > 0);
        assert_eq!(r.count("road.buried.untagged"), 0);
        // The 3 m step: over the limit, a step and two kinks (and the side
        // road's kink where it levels out).
        assert_eq!(r.count("road.vertical.step"), 1);
        assert!(r.count("road.vertical.grade_over_limit") >= 1);
        assert_eq!(r.count("road.vertical.kink"), 3);
        // The duplicate node at 150.05 and the dead end 2 m off the primary.
        assert_eq!(r.count("road.horizontal.duplicate_node"), 1);
        let nm = r.get("road.near_miss_end");
        assert_eq!(nm.count, 1);
        assert!((nm.worst[0].value - 2.0).abs() < 1e-6);
        // The side road's profile stands above the primary's near the
        // junction, but the drawn junction surface (J1 / J2) has no seam:
        // `junction.seam` measures what is drawn and replaced
        // `junction.surface_step`.
        assert_eq!(r.count("junction.surface_step"), 0);
        assert_eq!(r.count("junction.seam"), 0, "{:?}", r.get("junction.seam"));
        assert!(
            r.count("junction.measured") + r.amount_with_prefix("junction.no_surface") as usize
                >= 1
        );
        // The house floats 1 m over the ground; the meadow cell is a sliver.
        assert_eq!(r.count("building.floating"), 1);
        assert_eq!(r.count("landuse.sliver"), 1);
        let text = format_report(&r, ocw_world::geo::Projection::local(47.0, 9.0));
        assert!(text.contains("road.near_miss_end: 1"), "{text}");
    }

    /// The lamp lint: a lit T junction whose regular row puts a lamp on the
    /// side road; placed under the rule, none stands in a road.
    #[test]
    fn the_lint_finds_no_lamp_in_a_road() {
        use ocw_world::junction::fixtures::{self, Road};
        let v = [
            [500.0, 500.0],
            [409.0, 500.0],
            [620.0, 500.0],
            [500.0, 620.0],
        ];
        let g = fixtures::graph(
            &v,
            vec![
                Road::straight(&v, 1, 0, RoadClass::Primary, 7.5, |_| 0.0),
                Road::straight(&v, 0, 2, RoadClass::Primary, 7.5, |_| 0.0),
                Road::straight(&v, 0, 3, RoadClass::Residential, 5.0, |_| 0.0),
            ],
        );
        let roads = fixtures::strips(&g)
            .into_iter()
            .map(|(_, mut s)| {
                s.lit = ocw_world::RoadLit::Yes;
                s
            })
            .collect();
        let mut p = pkg();
        let key = TileKey { x: 0, z: 0 };
        p.tiles.get_mut(&key).unwrap().roads = roads;
        p.graph = Some(std::sync::Arc::new(g));
        p.buildings = None;
        let mut r = LintReport::default();
        lint_lamps(&p, &mut r);
        assert!(r.count("lamp.nominal.in_carriageway") >= 1, "{r:?}");
        assert_eq!(r.count("lamp.foot.in_carriageway"), 0);
        assert_eq!(r.count("lamp.foot.in_junction"), 0);
        assert!(r.count("lamp.moved") >= 1);
        assert_eq!(
            r.count("lamp.placed") + r.count("lamp.left_out"),
            r.count("lamp.nominal")
        );
        let text = format_report(&r, ocw_world::geo::Projection::local(47.0, 9.0));
        assert!(
            text.contains("lamp.foot") || text.contains("lamp.placed"),
            "{text}"
        );
    }

    #[test]
    fn tallies_keep_the_worst_cases_in_order() {
        let mut t = Tally::default();
        for v in [3.0, 1.0, 9.0, 4.0, 7.0, 2.0, 8.0, 5.0, 6.0, 0.5] {
            t.add(
                1.0,
                Case {
                    value: v,
                    at: [0.0, 0.0],
                    osm: 0,
                    note: String::new(),
                },
            );
        }
        assert_eq!(t.count, 10);
        assert_eq!(t.worst.len(), WORST);
        let v: Vec<f64> = t.worst.iter().map(|c| c.value).collect();
        assert_eq!(v, vec![9.0, 8.0, 7.0, 6.0, 5.0, 4.0, 3.0, 2.0]);
    }

    #[test]
    fn small_components_ignore_the_tile_edge() {
        let n = 5;
        let mut c = vec![LandClass::Forest; n * n];
        c[0] = LandClass::Meadow;
        c[2 * n + 2] = LandClass::Meadow;
        let small = small_components(&c, n, 2);
        assert_eq!(small.len(), 1);
        assert_eq!(small[0].1, vec![2 * n + 2]);
        assert_eq!(small[0].2, vec![LandClass::Forest]);
    }
}
