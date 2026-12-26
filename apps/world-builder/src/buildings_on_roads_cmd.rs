//! `world-builder buildings-on-roads`: the measurement before the buildings
//! are taken out of the roads (spec 4.8.13, 4.8.6 *Rule: nothing obstructs
//! the road* stage 2; report only). `ocw_render::road_rules::clear::
//! buildings` finds and measures them on the package as both apps draw it;
//! here they are matched to their OSM objects, sorted into the rule's cases
//! and counted: `NAME-buildings.csv` (one row per building),
//! `NAME-roads.csv` (one per building and road), `NAME-summary.csv` (the
//! counts as section, label, value) and `NAME.md` (the same as tables, with
//! the hardest places).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write;
use std::path::{Path, PathBuf};

use ocw_render::road_rules::clear::buildings::{
    Case, Cut, Found, MIN_LEFT_M, OnStrip, Report, measure_buildings, stretch_m,
};
use ocw_world::WorldPackage;
use ocw_world::buildings::{BuildingKind, BuildingUse};
use ocw_world::graph::{Edge, RoadClass, RoadGraph};
use ocw_world::junction::ledge::LANE_M;
use ocw_world::road_dress::{SidewalkTag, sidewalk_tags};
use ocw_worldgen::buildings::{Footprint, footprints};
use ocw_worldgen::buildings_over::{Facts, Raised, is_passage, is_underground};
use ocw_worldgen::osm::{Tags, Way};

/// A fuel station this near makes a roof its canopy (m).
const FUEL_M: f64 = 25.0;
/// A shop's building this near makes a roof its canopy (m).
const SHOP_M: f64 = 2.0;
/// A footprint is a building's when their boxes' middles lie this near (m).
const MATCH_M: f64 = 3.0;
/// Large buildings: from this footprint (m²) …
const LARGE_M2: f64 = 500.0;
/// … or this length (m; a terrace, a hall).
const LONG_M: f64 = 40.0;
/// How much narrower default widths are tried (m).
const LESS_M: [f64; 6] = [0.5, 1.0, 1.5, 2.0, 2.5, 3.0];
/// Two cars pass each other, slowly, on this much carriageway (m).
const PASS_M: f64 = 4.0;
/// Two whole lanes (m).
const TWO_LANES_M: f64 = 2.0 * LANE_M;
/// A building this near is beside a road (m).
const BESIDE_M: f64 = 8.0;
/// Roads are looked at this fine along for it (m).
const BESIDE_STEP_M: f64 = 10.0;

/// The kind of way for the tables.
fn group(c: RoadClass) -> &'static str {
    match c {
        RoadClass::Track => "track",
        RoadClass::Cycleway | RoadClass::Path => "path",
        _ => "road",
    }
}

const CLASSES: [RoadClass; 10] = [
    RoadClass::Trunk,
    RoadClass::Primary,
    RoadClass::Secondary,
    RoadClass::Tertiary,
    RoadClass::Unclassified,
    RoadClass::Residential,
    RoadClass::Service,
    RoadClass::Track,
    RoadClass::Cycleway,
    RoadClass::Path,
];

/// A found building with what OSM says.
struct Row {
    f: Found,
    osm: i64,
    tags: Tags,
    raised: Option<Raised>,
    /// OSM shows it over the road: one of the kinds, and the way runs
    /// through its footprint.
    over: bool,
    case: Case,
}

impl Row {
    fn special(&self) -> Option<&'static str> {
        let t = |k: &str| self.tags.get(k).map(String::as_str);
        if self.f.kind == BuildingKind::Religious
            || matches!(
                self.f.building_use,
                Some(BuildingUse::Church | BuildingUse::Chapel)
            )
            || t("amenity") == Some("place_of_worship")
        {
            Some("church or chapel")
        } else if t("building") == Some("train_station")
            || t("railway") == Some("station")
            || t("public_transport") == Some("station")
        {
            Some("station")
        } else if self.f.kind == BuildingKind::Public {
            Some("public building")
        } else if self.f.building_use == Some(BuildingUse::Terrace) || self.f.long_m >= LONG_M {
            Some("terrace or long building (from 40 m)")
        } else if self.f.area_m2 >= LARGE_M2 {
            Some("large building (from 500 m²)")
        } else {
            None
        }
    }

    /// The road that is left narrowest.
    fn worst(&self) -> Option<&OnStrip> {
        self.f
            .strips
            .iter()
            .min_by(|a, b| a.left_m.total_cmp(&b.left_m))
    }

    /// What has to go after the narrowing.
    fn cut(&self) -> Cut {
        self.f.narrowed
    }
}

/// Finds the OSM object of each building: the footprint whose box lies on
/// the building's, of about its size.
struct Finder<'a> {
    all: &'a [Footprint],
    cells: HashMap<(i32, i32), Vec<Spot>>,
}

/// A footprint's index, the middle of its box and its area (m²).
type Spot = (u32, [f64; 2], f64);

/// Even-odd.
fn inside(ring: &[[f64; 2]], p: [f64; 2]) -> bool {
    ocw_worldgen::areas::inside_rings(p, std::slice::from_ref(&ring.to_vec()))
}

fn cell(v: f64) -> i32 {
    (v / 10.0).floor() as i32
}

/// A ring's box: (lowest, highest corner).
fn ring_box(r: &[[f64; 2]]) -> ([f64; 2], [f64; 2]) {
    r.iter()
        .fold(([f64::MAX; 2], [f64::MIN; 2]), |(lo, hi), p| {
            (
                [lo[0].min(p[0]), lo[1].min(p[1])],
                [hi[0].max(p[0]), hi[1].max(p[1])],
            )
        })
}

impl<'a> Finder<'a> {
    fn new(all: &'a [Footprint]) -> Self {
        let mut cells: HashMap<_, Vec<_>> = HashMap::new();
        for (i, f) in all.iter().enumerate() {
            let (lo, hi) = ring_box(&f.outer);
            let mid = [0, 1].map(|k| 0.5 * (lo[k] + hi[k]));
            let area = ocw_world::buildings::signed_area(&f.outer).abs() / 2.0;
            cells
                .entry((cell(mid[0]), cell(mid[1])))
                .or_default()
                .push((i as u32, mid, area));
        }
        Self { all, cells }
    }

    fn near(&self, p: [f64; 2]) -> impl Iterator<Item = &Spot> {
        let (x, z) = (cell(p[0]), cell(p[1]));
        (x - 1..=x + 1)
            .flat_map(move |x| (z - 1..=z + 1).map(move |z| (x, z)))
            .filter_map(|c| self.cells.get(&c))
            .flatten()
    }

    fn find(&self, mid: [f64; 2], area: f64) -> Option<&'a Footprint> {
        self.near(mid)
            .filter(|(_, m, a)| {
                (m[0] - mid[0]).hypot(m[1] - mid[1]) <= MATCH_M && (0.6..1.7).contains(&(a / area))
            })
            .min_by(|a, b| {
                let far = |x: &([f64; 2], f64)| {
                    (x.0[0] - mid[0]).hypot(x.0[1] - mid[1]) + (x.1 / area).ln().abs()
                };
                far(&(a.1, a.2)).total_cmp(&far(&(b.1, b.2)))
            })
            .map(|(i, ..)| &self.all[*i as usize])
    }
}

/// Whether two rings come within `r` of each other (corner to wall).
fn touch(a: &[[f64; 2]], b: &[[f64; 2]], r: f64) -> bool {
    let near = |a: &[[f64; 2]], b: &[[f64; 2]]| {
        a.iter().any(|p| {
            (0..b.len()).any(|i| {
                ocw_world::obstacles::segment_distance(*p, b[i], b[(i + 1) % b.len()]) <= r
            })
        })
    };
    near(a, b) || near(b, a)
}

fn quantile(v: &mut [f64], q: f64) -> f64 {
    if v.is_empty() {
        return f64::NAN;
    }
    v.sort_by(f64::total_cmp);
    v[((v.len() - 1) as f64 * q).round() as usize]
}

/// "median / 90 % / most".
fn spread(mut v: Vec<f64>) -> String {
    if v.is_empty() {
        return "–".into();
    }
    let (m, n) = (quantile(&mut v, 0.5), quantile(&mut v, 0.9));
    format!("{m:.1} / {n:.1} / {:.1}", v[v.len() - 1])
}

fn share(n: usize, of: usize) -> String {
    if of == 0 {
        return n.to_string();
    }
    format!("{n} ({:.0} %)", 100.0 * n as f64 / of as f64)
}

/// The counts: (section, label, value).
#[derive(Default)]
struct Sheet(Vec<(String, String, String)>);

impl Sheet {
    fn add(&mut self, section: &str, label: impl Into<String>, value: impl ToString) {
        self.0
            .push((section.into(), label.into(), value.to_string()));
    }

    fn csv(&self) -> String {
        let q = |s: &str| format!("\"{}\"", s.replace('"', "\"\""));
        let mut out = String::from("section,label,value\n");
        for (a, b, c) in &self.0 {
            let _ = writeln!(out, "{},{},{}", q(a), q(b), q(c));
        }
        out
    }

    fn md(&self, name: &str) -> String {
        let mut out = String::new();
        let mut last = "";
        for (a, b, c) in &self.0 {
            if a != last {
                let _ = write!(out, "\n## {a}\n\n| | {name} |\n|---|---|\n");
                last = a;
            }
            let _ = writeln!(out, "| {b} | {c} |");
        }
        out
    }
}

/// The world's roads with their OSM tags.
struct Roads<'a> {
    g: &'a RoadGraph,
    tags: &'a HashMap<i64, Tags>,
}

impl Roads<'_> {
    fn edge(&self, s: &OnStrip) -> &Edge {
        &self.g.edges[s.edge as usize]
    }

    fn way(&self, e: &Edge) -> Way {
        Way {
            id: e.osm_way,
            nodes: Vec::new(),
            tags: self.tags.get(&e.osm_way).cloned().unwrap_or_default(),
        }
    }

    /// Whether OSM gives its width.
    fn mapped(&self, e: &Edge) -> bool {
        ocw_worldgen::filter::mapped_width_m(&self.way(e)).is_some()
    }

    /// Whether OSM shows a sidewalk on one of the sides the building
    /// stands on.
    fn sidewalk(&self, s: &OnStrip) -> bool {
        let w = self.way(self.edge(s));
        let t = sidewalk_tags(|k| w.tag(k));
        (0..2).any(|k| s.sides[k] && matches!(t[k], SidewalkTag::Yes(_) | SidewalkTag::Separate))
    }
}

/// The world round its roads: what the found buildings are compared with.
#[derive(Default)]
struct Around {
    /// Per class: metres of road with a building beside it, by the width
    /// OSM gives (none: the default).
    beside: Vec<(RoadClass, Option<f64>, f64)>,
    /// Roofs in the world with a way under them that stand clear of it.
    clear_roofs: usize,
}

/// The points of an edge every `step` metres, from the middle of the first
/// step.
fn along(e: &Edge, step: f64) -> Vec<[f64; 2]> {
    let (mut out, mut cum, mut next) = (Vec::new(), 0.0, 0.5 * step);
    for w in e.points.windows(2) {
        let len = (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1]);
        while next < cum + len {
            let t = (next - cum) / len;
            out.push([0, 1].map(|k| w[0][k] + (w[1][k] - w[0][k]) * t));
            next += step;
        }
        cum += len;
    }
    out
}

impl Around {
    fn new(pkg: &WorldPackage, roads: &Roads<'_>, finder: &Finder<'_>, found: &[Row]) -> Self {
        let mut out = Self::default();
        // The walls near each cell, and the roofs over each cell.
        let mut walls: HashMap<(i32, i32), Vec<[[f64; 2]; 2]>> = HashMap::new();
        let mut roofs: Vec<(&Footprint, bool)> = Vec::new();
        let mut over: HashMap<(i32, i32), Vec<usize>> = HashMap::new();
        let known: HashSet<i64> = found.iter().map(|r| r.osm).collect();
        for b in pkg.buildings.iter().flat_map(|b| b.values()).flatten() {
            let ring: Vec<[f64; 2]> = b.outline.iter().map(|p| p.map(f64::from)).collect();
            for i in 0..ring.len() {
                let w = [ring[i], ring[(i + 1) % ring.len()]];
                let (lo, hi) = ring_box(&w);
                for x in cell(lo[0] - BESIDE_M)..=cell(hi[0] + BESIDE_M) {
                    for z in cell(lo[1] - BESIDE_M)..=cell(hi[1] + BESIDE_M) {
                        walls.entry((x, z)).or_default().push(w);
                    }
                }
            }
            let (lo, hi) = ring_box(&ring);
            let mid = [0, 1].map(|k| 0.5 * (lo[k] + hi[k]));
            let area = ocw_world::buildings::signed_area(&ring).abs() / 2.0;
            let Some(f) = finder.find(mid, area).filter(|f| {
                Raised::of(&f.tags, false, false).is_some_and(Raised::is_roof)
                    && !known.contains(&f.id)
            }) else {
                continue;
            };
            for x in cell(lo[0])..=cell(hi[0]) {
                for z in cell(lo[1])..=cell(hi[1]) {
                    over.entry((x, z)).or_default().push(roofs.len());
                }
            }
            roofs.push((f, false));
        }
        for e in &roads.g.edges {
            if e.bridge || (e.tunnel && roads.way(e).tag("tunnel") != Some("building_passage")) {
                continue;
            }
            let near = along(e, BESIDE_STEP_M)
                .into_iter()
                .filter(|p| {
                    walls.get(&(cell(p[0]), cell(p[1]))).is_some_and(|l| {
                        l.iter().any(|w| {
                            ocw_world::obstacles::segment_distance(*p, w[0], w[1]) <= BESIDE_M
                        })
                    })
                })
                .count();
            if near > 0 {
                let width = ocw_worldgen::filter::mapped_width_m(&roads.way(e));
                out.beside
                    .push((e.class, width, near as f64 * BESIDE_STEP_M));
            }
            for p in along(e, 1.0) {
                for i in over.get(&(cell(p[0]), cell(p[1]))).into_iter().flatten() {
                    roofs[*i].1 |= inside(&roofs[*i].0.outer, p);
                }
            }
        }
        out.clear_roofs = roofs.iter().filter(|r| r.1).count();
        out
    }
}

/// What the narrowing does to the roads beside `rows`.
fn road_rows(t: &mut Sheet, s: &str, rows: &[&Row], roads: &Roads<'_>) {
    let n = rows.len();
    let strips = || rows.iter().flat_map(|r| &r.f.strips);
    let any =
        |f: &dyn Fn(&OnStrip) -> bool| rows.iter().filter(|r| r.f.strips.iter().any(f)).count();
    let km = |f: &dyn Fn(&OnStrip) -> bool| stretch_m(strips().filter(|s| f(s))) / 1000.0;
    t.add(s, "buildings", n);
    t.add(
        s,
        "road narrowed in all (km, without the tapers)",
        format!("{:.1}", km(&|_| true)),
    );
    t.add(
        s,
        "a house opposite takes room too",
        share(any(&|s| s.opposite), n),
    );
    t.add(
        s,
        "only a neighbour on the same side takes more",
        share(
            rows.iter()
                .filter(|r| {
                    let l = &r.f.strips;
                    l.iter().any(|s| s.both) && !l.iter().any(|s| s.opposite)
                })
                .count(),
            n,
        ),
    );
    let cars = any(&|s| s.cars);
    t.add(s, "on a road with cars", share(cars, n));
    let below = |s: &OnStrip, m: f64| s.cars && s.left_m + 0.05 < m;
    let pass = |s: &OnStrip, m: f64| s.two_way && s.width_m + 0.05 >= m && below(s, m);
    for (l, f) in [
        (
            "… two-way, two cars can pass today (4 m or more), under 4 m left: one car at a time",
            &(|s: &OnStrip| pass(s, PASS_M)) as &dyn Fn(&OnStrip) -> bool,
        ),
        (
            "… two-way, two whole lanes today (5.5 m or more), under 5.5 m left",
            &|s: &OnStrip| pass(s, TWO_LANES_M),
        ),
        (
            "… under one lane left (2.75 m): no car fits",
            &|s: &OnStrip| below(s, LANE_M),
        ),
    ] {
        t.add(s, l, share(any(f), cars));
        t.add(s, "… … km of road", format!("{:.1}", km(f)));
    }
    t.add(
        s,
        "under 1 m left",
        share(any(&|s| s.left_m + 1e-3 < MIN_LEFT_M), n),
    );
    t.add(
        s,
        "a rider's line runs through a house today",
        share(any(&|s| s.line_blocked), n),
    );
    let shifts: Vec<f64> = rows
        .iter()
        .map(|r| {
            r.f.strips
                .iter()
                .map(|s| s.line_shift_m)
                .fold(0.0, f64::max)
        })
        .filter(|v| *v > 0.05)
        .collect();
    t.add(s, "a rider's line has to move", share(shifts.len(), n));
    t.add(s, "… by (m; median / 90 % / most)", spread(shifts));
    t.add(
        s,
        "OSM has a sidewalk on that side (kerb and sidewalk go there)",
        share(any(&|s| roads.sidewalk(s)), n),
    );
}

/// The counts of the rule's cases.
fn sheet(r: &Report, rows: &[Row], roads: &Roads<'_>, around: &Around) -> Sheet {
    let mut t = Sheet::default();
    let total = rows.len();
    let of = |c: Case| rows.iter().filter(move |r| r.case == c);

    let s = "1 Buildings in the roads' clear profile";
    t.add(s, "buildings in the world", r.buildings);
    t.add(s, "kilometres of road", format!("{:.0}", r.km));
    t.add(s, "buildings found", total);
    t.add(
        s,
        "places as walls-check counts them",
        format!("{} ({:.0} m²)", r.places, r.m2),
    );
    for (c, l) in [
        (Case::Narrow, "cleared by narrowing the road beside them"),
        (Case::CutBack, "on a road, less than 1 m left: cut back"),
        (Case::Junction, "on a junction surface or place: cut back"),
        (Case::Over, "OSM shows them over the road"),
        (
            Case::Edge,
            "walls beside the road, only a doorstep, balcony, roof edge or post in it",
        ),
        (
            Case::Structure,
            "only in a bridge's or tunnel's profile (stages 4, 7)",
        ),
        (
            Case::Underground,
            "OSM has them under the ground: not to be drawn above it",
        ),
    ] {
        t.add(s, l, share(of(c).count(), total));
        if c == Case::Edge {
            t.add(
                s,
                "… a doorstep or post (from under 1 m)",
                of(c).filter(|r| r.f.up_m < 1.0).count(),
            );
        }
    }
    t.add(
        s,
        "without an OSM object found",
        rows.iter().filter(|r| r.osm == 0).count(),
    );
    // A way is one footprint: found again on the spot, it is there twice.
    let mut once: HashMap<i64, [f64; 2]> = HashMap::new();
    let twice = rows
        .iter()
        .filter(|r| {
            r.osm > 0
                && once
                    .insert(r.osm, r.f.mid)
                    .is_some_and(|m| (m[0] - r.f.mid[0]).hypot(m[1] - r.f.mid[1]) < 1.0)
        })
        .count();
    t.add(
        s,
        "in the world twice on the same spot (counted twice)",
        twice,
    );

    // Narrowing. The numbers of a building: over all its roads.
    let s = "2 Cleared by narrowing";
    let narrow: Vec<&Row> = of(Case::Narrow).collect();
    let n = narrow.len();
    let most = |r: &Row| r.f.strips.iter().map(|s| s.narrow_m).fold(0.0, f64::max);
    t.add(
        s,
        "narrowed by (m; median / 90 % / most)",
        spread(narrow.iter().map(|r| most(r)).collect()),
    );
    t.add(
        s,
        "narrowed by 0.3 m or less",
        share(narrow.iter().filter(|r| most(r) <= 0.3 + 1e-3).count(), n),
    );
    let left: Vec<f64> = narrow.iter().map(|r| r.f.left_m()).collect();
    let within = |a: f64, b: f64| left.iter().filter(|l| (a..b).contains(*l)).count();
    let one = MIN_LEFT_M - 1e-3;
    t.add(s, "carriageway left 1 – 2 m", share(within(one, 2.0), n));
    t.add(s, "carriageway left 2 – 3 m", share(within(2.0, 3.0), n));
    t.add(
        s,
        "carriageway left 3 m or more",
        share(within(3.0, 1e9), n),
    );
    t.add(
        s,
        "length beside one building (m; median / 90 % / most)",
        spread(narrow.iter().map(|r| stretch_m(&r.f.strips)).collect()),
    );
    t.add(
        s,
        "left under 1.2 m (a rider's room, 0.6 m each side)",
        share(left.iter().filter(|l| **l < 1.2 - 1e-3).count(), n),
    );
    road_rows(&mut t, s, &narrow, roads);
    let s = "2b The roads beside every house that stays or is cut back";
    let beside: Vec<&Row> = rows
        .iter()
        .filter(|r| {
            matches!(r.case, Case::Narrow | Case::CutBack | Case::Junction)
                && !r.f.strips.is_empty()
        })
        .collect();
    road_rows(&mut t, s, &beside, roads);

    // Cut back.
    for (c, s) in [
        (Case::CutBack, "3 Cut back: on a road, not 1 m left"),
        (Case::Junction, "4 Cut back: on a junction surface or place"),
    ] {
        let l: Vec<&Row> = of(c).collect();
        let n = l.len();
        t.add(s, "buildings", n);
        if c == Case::Junction {
            t.add(
                s,
                "… also on a road's strip",
                share(l.iter().filter(|r| !r.f.strips.is_empty()).count(), n),
            );
            t.add(
                s,
                "… where narrowing would not leave 1 m",
                share(
                    l.iter()
                        .filter(|r| !r.f.strips.is_empty() && r.f.left_m() < one)
                        .count(),
                    n,
                ),
            );
            t.add(
                s,
                "only on the filling between the roads, on no road's own width",
                share(l.iter().filter(|r| on_filling(&r.f)).count(), n),
            );
            t.add(
                s,
                "… left out by the cut and only on the filling",
                l.iter()
                    .filter(|r| r.f.narrowed.gone() && on_filling(&r.f))
                    .count(),
            );
            t.add(
                s,
                "less than 1 m² on these surfaces",
                share(l.iter().filter(|r| r.f.square_m2 < 1.0).count(), n),
            );
            let sum = |f: &dyn Fn(&Found) -> f64| l.iter().map(|r| f(&r.f)).sum::<f64>();
            t.add(
                s,
                "footprints on these surfaces (m²), of it on the filling",
                format!("{:.0}, {:.0}", sum(&|f| f.square_m2), sum(&|f| f.fill_m2)),
            );
        } else {
            let by = |f: &dyn Fn(&OnStrip) -> bool| {
                l.iter().filter(|r| r.f.strips.iter().any(f)).count()
            };
            t.add(
                s,
                "fits alone, not with the house opposite",
                share(
                    l.iter()
                        .filter(|r| r.f.strips.iter().all(|s| s.alone_m >= one))
                        .count(),
                    n,
                ),
            );
            t.add(
                s,
                "the road's centre line runs through the house",
                share(l.iter().filter(|r| !r.f.through.is_empty()).count(), n),
            );
            t.add(
                s,
                "nothing of the road is left free",
                share(by(&|s| s.left_m < 0.05), n),
            );
        }
        for (what, cut) in CUTS {
            let cuts: Vec<Cut> = l.iter().map(|r| cut(&r.f)).collect();
            let some = || cuts.iter().filter(|c| c.removed_m2 > 0.0);
            t.add(
                s,
                format!("{what}: area cut off (m²; median / 90 % / most)"),
                spread(some().map(|c| c.removed_m2).collect()),
            );
            t.add(
                s,
                format!("{what}: walls moved back (m; median / 90 % / most)"),
                spread(some().filter(|c| !c.gone()).map(|c| c.depth_m).collect()),
            );
            t.add(
                s,
                format!("{what}: left out, almost nothing left"),
                share(some().filter(|c| c.gone()).count(), n),
            );
            t.add(
                s,
                format!("{what}: cut in two or more pieces"),
                share(some().filter(|c| !c.gone() && c.pieces > 1).count(), n),
            );
        }
        let mut special: BTreeMap<&str, usize> = BTreeMap::new();
        for r in &l {
            if let Some(k) = r.special() {
                *special.entry(k).or_default() += 1;
            }
        }
        t.add(
            s,
            "large or special buildings",
            share(special.values().sum(), n),
        );
        for k in [
            "church or chapel",
            "station",
            "public building",
            "terrace or long building (from 40 m)",
            "large building (from 500 m²)",
        ] {
            t.add(s, format!("… {k}"), special.get(k).copied().unwrap_or(0));
        }
    }

    // Room for a car instead of 1 m.
    let s = "4b If roads with cars keep one lane (2.75 m), the others 1 m";
    let more: Vec<Cut> = narrow
        .iter()
        .map(|r| r.f.lane)
        .filter(|c| c.removed_m2 > 0.0)
        .collect();
    t.add(
        s,
        "of the buildings cleared by narrowing: now cut back",
        share(more.len(), narrow.len()),
    );
    t.add(
        s,
        "… area cut off (m²; median / 90 % / most)",
        spread(more.iter().map(|c| c.removed_m2).collect()),
    );
    t.add(
        s,
        "… walls moved back (m; median / 90 % / most)",
        spread(more.iter().map(|c| c.depth_m).collect()),
    );
    t.add(
        s,
        "… left out, almost nothing left",
        more.iter().filter(|c| c.gone()).count(),
    );
    t.add(
        s,
        "… cut in two or more pieces",
        more.iter().filter(|c| !c.gone() && c.pieces > 1).count(),
    );

    // Over the road.
    let s = "5 Canopies, raised buildings and passages";
    t.add(
        s,
        "kind",
        "over the road (OSM's way runs under it) / over its side only",
    );
    for k in Raised::ALL {
        let n = |over: bool| {
            rows.iter()
                .filter(|r| {
                    r.raised == Some(k)
                        && r.over == over
                        && !matches!(r.case, Case::Structure | Case::Underground)
                })
                .count()
        };
        t.add(s, k.name(), format!("{} / {}", n(true), n(false)));
    }
    let side = |c: &[Case]| {
        rows.iter()
            .filter(|r| r.raised.is_some() && !r.over && c.contains(&r.case))
            .count()
    };
    t.add(
        s,
        "over its side only: the road narrowed / the building cut back like a house / only an edge in it",
        format!(
            "{} / {} / {}",
            side(&[Case::Narrow]),
            side(&[Case::CutBack, Case::Junction]),
            side(&[Case::Edge])
        ),
    );
    t.add(
        s,
        "roofs over a way that stand clear of it already (not counted here)",
        around.clear_roofs,
    );
    let over: Vec<&Row> = of(Case::Over).collect();
    let n = over.len();
    let past = |r: &Row| {
        let on = [0, 1].map(|k| r.f.strips.iter().any(|s| s.past[k]));
        if r.f.strips.is_empty() {
            // On a junction surface: what of the footprint lies off it.
            r.f.whole.pieces.min(2)
        } else {
            usize::from(on[0]) + usize::from(on[1])
        }
    };
    t.add(s, "over the road in all", n);
    for (k, l) in [
        (2, "… room for posts or walls on both sides of the road"),
        (1, "… on one side only"),
        (0, "… on no side"),
    ] {
        t.add(s, l, share(over.iter().filter(|r| past(r) == k).count(), n));
    }
    t.add(
        s,
        "… its roof under the headroom + 0.5 m: has to be drawn higher",
        share(
            over.iter()
                .filter(|r| {
                    let head =
                        r.f.through
                            .iter()
                            .map(|(e, _)| {
                                ocw_world::passages::headroom_m(roads.g.edges[*e as usize].class)
                            })
                            .fold(0.0, f64::max);
                    r.f.height_m < head + 0.5
                })
                .count(),
            n,
        ),
    );
    let house = rows
        .iter()
        .filter(|r| {
            !r.over && !r.f.through.is_empty() && matches!(r.case, Case::CutBack | Case::Junction)
        })
        .count();
    t.add(
        s,
        "ordinary buildings with a way running through them, nothing in OSM says how",
        house,
    );

    // By kind of way.
    let s = "6 By the kind of way (the one left narrowest)";
    t.add(
        s,
        "way, width in OSM or class default",
        "cleared by narrowing / cut back",
    );
    for grp in ["road", "track", "path"] {
        for mapped in [true, false] {
            let n = |c: Case| {
                of(c)
                    .filter(|r| {
                        r.worst().is_some_and(|w| {
                            let e = roads.edge(w);
                            group(e.class) == grp && roads.mapped(e) == mapped
                        })
                    })
                    .count()
            };
            let l = if mapped {
                "width mapped"
            } else {
                "default width"
            };
            t.add(
                s,
                format!("{grp}, {l}"),
                format!("{} / {}", n(Case::Narrow), n(Case::CutBack)),
            );
        }
    }
    for c in CLASSES {
        let n = |k: Case| {
            of(k)
                .filter(|r| r.worst().is_some_and(|w| roads.edge(w).class == c))
                .count()
        };
        t.add(
            s,
            format!("{c:?}"),
            format!("{} / {}", n(Case::Narrow), n(Case::CutBack)),
        );
    }

    // Smaller default widths.
    let s = "7 If the default widths were smaller";
    let on_roads: Vec<&Row> = rows
        .iter()
        .filter(|r| matches!(r.case, Case::Narrow | Case::CutBack))
        .collect();
    let default = |s: &OnStrip| !roads.mapped(roads.edge(s));
    let plain: Vec<&&Row> = on_roads
        .iter()
        .filter(|r| r.f.strips.iter().all(default))
        .collect();
    t.add(s, "buildings on roads (cases 2 and 3)", on_roads.len());
    t.add(
        s,
        "… all of their roads at the default width",
        share(plain.len(), on_roads.len()),
    );
    for less in LESS_M {
        let n = plain
            .iter()
            .filter(|r| {
                r.f.strips
                    .iter()
                    .all(|s| 2.0 * s.half_free_m + 0.05 >= roads.edge(s).width_m - less)
            })
            .count();
        t.add(
            s,
            format!("… clear with {less:.1} m less"),
            share(n, on_roads.len()),
        );
    }
    for c in CLASSES {
        let mut need: Vec<f64> = plain
            .iter()
            .flat_map(|r| &r.f.strips)
            .filter(|s| roads.edge(s).class == c)
            .map(|s| 2.0 * s.half_free_m)
            .collect();
        let n = need.len();
        // The width that clears half and three quarters of them.
        let v = if n == 0 {
            "–".into()
        } else {
            format!(
                "{:.1} / {:.1} m ({n} cases)",
                quantile(&mut need, 0.5),
                quantile(&mut need, 0.25)
            )
        };
        t.add(
            s,
            format!(
                "{c:?} (default {:.1} m): width that clears half / three quarters",
                c.default_width_m()
            ),
            v,
        );
    }

    // How often OSM gives a width at all, and which.
    let s = "8 Widths in OSM on roads beside buildings (within 8 m)";
    let road = |c: RoadClass| group(c) == "road";
    let km = |mapped: bool| {
        around
            .beside
            .iter()
            .filter(|b| road(b.0) && b.1.is_some() == mapped)
            .map(|b| b.2)
            .sum::<f64>()
            / 1000.0
    };
    // A road once per building on it.
    let on = |mapped: bool| {
        rows.iter()
            .filter(|r| matches!(r.case, Case::Narrow | Case::CutBack | Case::Junction))
            .flat_map(|r| &r.f.strips)
            .map(|s| roads.edge(s))
            .filter(|e| road(e.class) && roads.mapped(e) == mapped)
            .count()
    };
    t.add(
        s,
        "roads (no tracks, no paths), km: width in OSM / class default",
        format!("{:.1} / {:.1}", km(true), km(false)),
    );
    t.add(
        s,
        "buildings on them per km: width in OSM / class default",
        format!(
            "{:.1} / {:.1}",
            on(true) as f64 / km(true),
            on(false) as f64 / km(false)
        ),
    );
    for c in CLASSES {
        let mut l: Vec<(f64, f64)> = around
            .beside
            .iter()
            .filter(|b| b.0 == c)
            .filter_map(|b| Some((b.1?, b.2)))
            .collect();
        l.sort_by(|a, b| a.0.total_cmp(&b.0));
        let all: f64 = l.iter().map(|v| v.1).sum();
        let at = |q: f64| {
            let mut sum = 0.0;
            l.iter()
                .find(|v| {
                    sum += v.1;
                    sum >= q * all
                })
                .map_or(f64::NAN, |v| v.0)
        };
        let v = if l.is_empty() {
            "–".into()
        } else {
            format!(
                "{:.1} / {:.1} / {:.1} m ({:.1} km)",
                at(0.25),
                at(0.5),
                at(0.75),
                all / 1000.0
            )
        };
        t.add(
            s,
            format!(
                "{c:?} (default {:.1} m): mapped widths, quarter / half / three quarters of the length",
                c.default_width_m()
            ),
            v,
        );
    }

    let s = "9 In bridges' and tunnels' profiles (stages 4 and 7)";
    let kind = |tunnel: bool| {
        rows.iter()
            .filter(|r| {
                r.f.structures
                    .iter()
                    .any(|e| roads.g.edges[*e as usize].tunnel == tunnel)
            })
            .count()
    };
    t.add(s, "buildings in a bridge's profile", kind(false));
    t.add(s, "buildings in a tunnel's profile", kind(true));
    t
}

/// The cuts of the rule's two readings, and with a lane kept for cars.
type CutOf = fn(&Found) -> Cut;
const CUTS: [(&str, CutOf); 3] = [
    ("roads narrowed to 1 m first", |f| f.narrowed),
    ("roads with cars narrowed to 2.75 m, others to 1 m", |f| {
        f.lane
    }),
    ("roads at their whole width", |f| f.whole),
];

/// Whether what of a building stands on a junction surface stands only on
/// the filling between the roads.
fn on_filling(f: &Found) -> bool {
    f.square_m2 > 0.0 && f.fill_m2 >= 0.95 * f.square_m2
}

/// What a way is, for the lists.
fn way_text(roads: &Roads<'_>, e: &Edge) -> String {
    format!(
        "way {} {:?} {:.1} m{}",
        e.osm_way,
        e.class,
        e.width_m,
        if roads.mapped(e) { "" } else { " default" }
    )
}

fn osm_text(id: i64) -> String {
    match id {
        0 => "–".into(),
        i if i < 0 => format!("relation {}", -i),
        i => format!("way {i}"),
    }
}

/// The roads a building stands on, for the lists.
fn on_text(roads: &Roads<'_>, f: &Found) -> String {
    let mut l: Vec<String> = Vec::new();
    if let Some(w) = f.junction {
        l.push(format!(
            "{w:?} ({:.0} m², {:.0} on the filling)",
            f.square_m2, f.fill_m2
        ));
    }
    for s in &f.strips {
        l.push(format!(
            "{} (left {:.1} m)",
            way_text(roads, roads.edge(s)),
            s.left_m
        ));
    }
    l.join("; ")
}

/// The hardest: the most to cut off after the narrowing.
fn hardest(rows: &[Row]) -> Vec<&Row> {
    let mut l: Vec<&Row> = rows
        .iter()
        .filter(|r| matches!(r.case, Case::CutBack | Case::Junction))
        .collect();
    l.sort_by(|a, b| b.cut().removed_m2.total_cmp(&a.cut().removed_m2));
    l
}

fn hard_table(pkg: &WorldPackage, roads: &Roads<'_>, rows: &[Row], top: usize) -> String {
    let proj = pkg.projection();
    let mut out = String::from(
        "\n## The hardest places (most to cut off once the roads are narrowed)\n\n| x, z | lat, lon | building | what | on | cut (m²) | of (m²) | left out |\n|---|---|---|---|---|---|---|---|\n",
    );
    for r in hardest(rows).into_iter().take(top) {
        let (lat, lon) = proj.unproject(r.f.mid);
        let _ = writeln!(
            out,
            "| {:.0},{:.0} | {lat:.6},{lon:.6} | {} | {}{} | {} | {:.0} | {:.0} | {} |",
            r.f.mid[0],
            r.f.mid[1],
            osm_text(r.osm),
            r.tags.get("building").map_or("building", String::as_str),
            r.tags
                .get("name")
                .map_or_else(String::new, |n| format!(" ({n})")),
            on_text(roads, &r.f),
            r.cut().removed_m2,
            r.f.area_m2,
            if r.cut().gone() { "yes" } else { "no" },
        );
    }
    out
}

/// One row per building.
fn buildings_csv(pkg: &WorldPackage, rows: &[Row]) -> String {
    let proj = pkg.projection();
    let mut out = String::from(
        "tile_x,tile_z,x,z,lat,lon,osm,building,kind,special,case,raised,over_road,underground,area_m2,long_m,height_m,hit_m2,from_up_m,left_m,narrow_m,length_m,junction,junction_m2,filling_m2,through_m,cut_narrowed_m2,cut_narrowed_depth_m,gone_narrowed,pieces_narrowed,cut_lane_m2,cut_lane_depth_m,gone_lane,pieces_lane,cut_whole_m2,cut_whole_depth_m,gone_whole,pieces_whole\n",
    );
    for r in rows {
        let f = &r.f;
        let (lat, lon) = proj.unproject(f.mid);
        let strips = !f.strips.is_empty();
        let num = |v: f64| {
            if strips {
                format!("{v:.2}")
            } else {
                String::new()
            }
        };
        let most = f.strips.iter().map(|s| s.narrow_m).fold(0.0, f64::max);
        let cut = |c: &Cut| {
            format!(
                "{:.2},{:.2},{},{}",
                c.removed_m2,
                c.depth_m,
                u8::from(c.gone()),
                c.pieces
            )
        };
        let _ = writeln!(
            out,
            "{},{},{:.1},{:.1},{lat:.6},{lon:.6},{},{},{:?},{},{},{},{},{},{:.1},{:.1},{:.1},{:.2},{:.2},{},{},{},{},{:.2},{:.2},{:.1},{},{},{}",
            f.tile.x,
            f.tile.z,
            f.mid[0],
            f.mid[1],
            r.osm,
            r.tags
                .get("building")
                .map_or(String::new(), |v| v.replace([',', '"', '\n'], " ")),
            f.kind,
            r.special().unwrap_or(""),
            r.case.name(),
            r.raised.map_or("", Raised::name),
            u8::from(r.over),
            u8::from(is_underground(&r.tags)),
            f.area_m2,
            f.long_m,
            f.height_m,
            f.hit_m2,
            f.up_m,
            num(f.left_m()),
            num(most),
            num(stretch_m(&f.strips)),
            f.junction.map_or_else(String::new, |w| format!("{w:?}")),
            f.square_m2,
            f.fill_m2,
            f.through.iter().map(|t| t.1).sum::<f64>(),
            cut(&f.narrowed),
            cut(&f.lane),
            cut(&f.whole),
        );
    }
    out
}

/// One row per building and road.
fn roads_csv(rows: &[Row], roads: &Roads<'_>) -> String {
    let mut out = String::from(
        "building_osm,x,z,case,way,class,width_m,width_mapped,drawn_m,cars,lanes_m,narrow_m,alone_left_m,left_m,both,opposite,two_way,left_side,right_side,length_m,needs_width_m,line_blocked,line_shift_m,sidewalk\n",
    );
    for r in rows {
        for s in &r.f.strips {
            let e = roads.edge(s);
            let _ = writeln!(
                out,
                "{},{:.1},{:.1},{},{},{:?},{:.2},{},{:.2},{},{:.2},{:.2},{:.2},{:.2},{},{},{},{},{},{:.1},{:.2},{},{:.2},{}",
                r.osm,
                r.f.mid[0],
                r.f.mid[1],
                r.case.name(),
                e.osm_way,
                e.class,
                e.width_m,
                u8::from(roads.mapped(e)),
                s.width_m,
                u8::from(s.cars),
                s.lanes_m,
                s.narrow_m,
                s.alone_m,
                s.left_m,
                u8::from(s.both),
                u8::from(s.opposite),
                u8::from(s.two_way),
                u8::from(s.sides[0]),
                u8::from(s.sides[1]),
                stretch_m([s]),
                2.0 * s.half_free_m,
                u8::from(s.line_blocked),
                s.line_shift_m,
                u8::from(roads.sidewalk(s)),
            );
        }
    }
    out
}

fn fail(e: impl std::fmt::Display) -> ! {
    eprintln!("error: {e}");
    std::process::exit(1);
}

/// The found buildings with their OSM objects and cases.
fn rows(
    found: Vec<Found>,
    fps: &[Footprint],
    finder: &Finder<'_>,
    pbf: &[PathBuf],
    g: &RoadGraph,
    ways: &Facts,
    to_local: &dyn Fn((f64, f64)) -> [f64; 2],
) -> Vec<Row> {
    let of: Vec<Option<&Footprint>> = found
        .iter()
        .map(|f| finder.find(f.mid, f.area_m2))
        .collect();
    let wanted: HashSet<i64> = of.iter().flatten().map(|f| f.id).collect();
    let facts = Facts::read(pbf, &wanted).unwrap_or_else(|e| fail(e));
    let fuel: Vec<[f64; 2]> = facts.fuel.iter().map(|p| to_local(*p)).collect();
    let none = Tags::new();
    found
        .into_iter()
        .zip(of)
        .map(|(f, fp)| {
            let tags = fp.map_or(&none, |p| facts.tags.get(&p.id).unwrap_or(&p.tags));
            let by_fuel = fp.is_some_and(|p| {
                let (lo, hi) = ring_box(&p.outer);
                fuel.iter()
                    .any(|q| (0..2).all(|k| q[k] >= lo[k] - FUEL_M && q[k] <= hi[k] + FUEL_M))
            });
            let by_shop = fp.is_some_and(|p| {
                let reach = f.long_m / 2.0 + 60.0;
                fps.iter()
                    .filter(|o| facts.shops.contains(&o.id) && o.id != p.id)
                    .any(|o| {
                        let q = o.outer[0];
                        (q[0] - f.mid[0]).hypot(q[1] - f.mid[1]) < reach
                            && touch(&p.outer, &o.outer, SHOP_M)
                    })
            });
            let own = Raised::of(tags, by_fuel, by_shop);
            let passage = f.through.iter().any(|(e, _)| {
                ways.tags
                    .get(&g.edges[*e as usize].osm_way)
                    .is_some_and(is_passage)
            });
            let raised = own.or(passage.then_some(Raised::Passage));
            let over = raised.is_some() && !f.through.is_empty();
            Row {
                case: if is_underground(tags) {
                    Case::Underground
                } else {
                    f.case(over)
                },
                osm: fp.map_or(0, |p| p.id),
                tags: tags.clone(),
                raised,
                over,
                f,
            }
        })
        .collect()
}

pub fn run(world: &Path, pbf: &[PathBuf], name: &str, out: &Path, top: usize) {
    let t = std::time::Instant::now();
    let pkg = crate::lod_cmd::read_world(world).unwrap_or_else(|e| fail(e));
    let Some(g) = pkg.graph.clone() else {
        fail("the package has no road graph");
    };
    let ids: HashSet<i64> = g.edges.iter().map(|e| e.osm_way).collect();
    let ways = Facts::read(pbf, &ids).unwrap_or_else(|e| fail(e));
    println!(
        "{}: {} of {} ways found in the extracts, {:.0} s",
        world.display(),
        ways.tags.len(),
        ids.len(),
        t.elapsed().as_secs_f64()
    );
    let passages: HashSet<i64> = ways
        .tags
        .iter()
        .filter(|(_, t)| t.get("tunnel").is_some_and(|v| v == "building_passage"))
        .map(|(id, _)| *id)
        .collect();
    let mut report = measure_buildings(&pkg, &passages);
    println!(
        "{} buildings found in the clear profiles, {:.0} s",
        report.found.len(),
        t.elapsed().as_secs_f64()
    );
    // The extracts round the package.
    let proj = pkg.projection();
    let size = f64::from(pkg.tile_size_m);
    let mut near = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
    for k in pkg.tiles.keys() {
        let o = k.origin(size);
        for c in [o, [o[0] + size, o[1] + size]] {
            let (lat, lon) = proj.unproject(c);
            near = (
                near.0.min(lat - 0.01),
                near.1.min(lon - 0.01),
                near.2.max(lat + 0.01),
                near.3.max(lon + 0.01),
            );
        }
    }
    let data = ocw_worldgen::areas::AreaData::read_pbfs_near(pbf, near).unwrap_or_else(|e| fail(e));
    let fps = footprints(&data, &proj);
    drop(data);
    let local = |(lat, lon): (f64, f64)| proj.project(lat, lon);
    let found = std::mem::take(&mut report.found);
    let finder = Finder::new(&fps);
    let rows = rows(found, &fps, &finder, pbf, &g, &ways, &local);
    let roads = Roads {
        g: &g,
        tags: &ways.tags,
    };
    let around = Around::new(&pkg, &roads, &finder, &rows);
    let counts = sheet(&report, &rows, &roads, &around);
    let md = format!(
        "# Buildings standing in the roads: {name}\n\n{}\n{}{}",
        world.file_name().unwrap_or_default().to_string_lossy(),
        counts.md(name),
        hard_table(&pkg, &roads, &rows, top)
    );
    std::fs::create_dir_all(out).unwrap_or_else(|e| fail(e));
    for (file, text) in [
        (format!("{name}-buildings.csv"), buildings_csv(&pkg, &rows)),
        (format!("{name}-roads.csv"), roads_csv(&rows, &roads)),
        (format!("{name}-summary.csv"), counts.csv()),
        (format!("{name}.md"), md.clone()),
    ] {
        std::fs::write(out.join(file), text).unwrap_or_else(|e| fail(e));
    }
    println!("{md}\nin {:.0} s", t.elapsed().as_secs_f64());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn square(id: i64, x: f64, z: f64, a: f64) -> Footprint {
        Footprint {
            id,
            tags: Tags::new(),
            outer: vec![[x, z], [x + a, z], [x + a, z + a], [x, z + a]],
            holes: vec![],
        }
    }

    #[test]
    fn a_building_is_matched_by_place_and_size() {
        let l = [
            square(1, 0.0, 0.0, 10.0),
            square(2, 3.0, 3.0, 4.0),
            square(3, 30.0, 0.0, 10.0),
        ];
        let f = Finder::new(&l);
        assert_eq!(f.find([5.2, 5.0], 100.0).map(|f| f.id), Some(1));
        assert_eq!(f.find([5.0, 5.2], 16.0).map(|f| f.id), Some(2));
        assert_eq!(f.find([35.0, 5.0], 110.0).map(|f| f.id), Some(3));
        assert!(f.find([60.0, 5.0], 100.0).is_none());
        assert!(touch(&l[0].outer, &square(4, 11.0, 2.0, 3.0).outer, 2.0));
        assert!(!touch(&l[0].outer, &l[2].outer, 2.0));
    }

    #[test]
    fn points_along_a_road() {
        let g = ocw_world::junction::fixtures::graph;
        let v = [[0.0, 0.0], [25.0, 0.0]];
        let road = ocw_world::junction::fixtures::Road::straight(
            &v,
            0,
            1,
            RoadClass::Service,
            3.5,
            |_| 0.0,
        );
        let e = &g(&v, vec![road]).edges[0];
        let x: Vec<f64> = along(e, 10.0).iter().map(|p| p[0]).collect();
        assert_eq!(x, vec![5.0, 15.0]);
        assert!(inside(&square(1, 0.0, 0.0, 10.0).outer, [5.0, 5.0]));
        assert!(!inside(&square(1, 0.0, 0.0, 10.0).outer, [15.0, 5.0]));
    }

    #[test]
    fn spreads_and_shares() {
        let v: Vec<f64> = (0..=10).map(f64::from).collect();
        assert_eq!(spread(v), "5.0 / 9.0 / 10.0");
        assert_eq!(spread(vec![]), "–");
        assert_eq!(share(1, 4), "1 (25 %)");
    }
}
