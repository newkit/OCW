//! Bridges (spec §4.8.6): which stretches of road are bridges, their planned
//! deck profile, and the structure built for them.
//!
//! 1. [`detect_spans`] finds the bridges OSM does not tag: an untagged road
//!    crossing water (a water area or a river / canal line at least
//!    [`MIN_BRIDGE_WATER_M`] wide, with water on both sides of the road), a
//!    road inside a `man_made=bridge` outline, or a road of a class with a
//!    grade limit running more than [`GAP_M`] above the natural ground for
//!    [`GAP_MIN_M`]–[`GAP_MAX_M`] (a gap or a narrow valley the elevation
//!    filter bridged; paths and tracks follow their terrain, spec 4.3
//!    *Grade limits*, so they get no such span). Each span
//!    reaches [`ABUTMENT_M`] beyond the obstacle on both sides.
//! 2. [`plan_span_profiles`] makes the deck of each detected span a straight
//!    line between its abutments (tagged bridges are planned so by the
//!    elevation filter already, spec §4.3).
//! 3. [`make_bridges`] chooses the structure from the OSM tags
//!    (`bridge=covered|viaduct|…`, `bridge:structure`, `bridge:material`,
//!    else by road class and span) and builds deck, railings, piers,
//!    abutments and arches on the finished terrain (section `BRDG`), then
//!    cuts the railings back where they would enter another road's
//!    carriageway or a junction surface and leaves out abutments and piers
//!    on a road ([`ocw_world::bridge_clip`], section `BRRL`; decision
//!    2026-12-20).

use std::collections::HashMap;

use ocw_world::bridges::{
    Arch, Bridge, BridgeMaterial, BridgeSource, BridgeStructure, Bridges, DECK_TOP_BELOW_M, Pier,
    Railing, without_doubles,
};
use ocw_world::graph::{PROFILE_STEP_M, RoadClass, RoadGraph};
use ocw_world::landuse::LandClass;
use ocw_world::package::{TileKey, WorldPackage};

use crate::areas::inside_rings;
use crate::clean::point_at;
use crate::landuse::{Area, WaterLine};
use crate::osm::Tags;
use crate::profile::sample_along;

/// Rivers and canals at least this wide get a bridge; narrower streams
/// pass under the road in a culvert.
pub const MIN_BRIDGE_WATER_M: f64 = 3.0;
/// A detected bridge reaches this far beyond the water or gap (m).
pub const ABUTMENT_M: f64 = 3.0;
/// An abutment's foot goes at most this much deeper than the ground at the
/// road's middle, where the ground falls away beside it (m).
const ABUTMENT_DEEPER_M: f64 = 3.0;
/// A road this far above the natural ground is over a gap (m) …
pub const GAP_M: f64 = 5.0;
/// … somewhere at least this high (m) …
pub const GAP_PEAK_M: f64 = 10.0;
/// … over a stretch this long (m); longer stretches are embankments.
pub const GAP_MIN_M: f64 = 8.0;
pub const GAP_MAX_M: f64 = 150.0;
/// Water stretches longer than this along a road are mapping overlaps
/// (a road along a shore), not crossings.
pub const WATER_MAX_M: f64 = 250.0;

/// A stretch of one edge that is a bridge.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Span {
    pub edge: usize,
    pub from_m: f64,
    pub to_m: f64,
    pub source: BridgeSource,
}

/// Water for the crossing test: areas and lines in bucket grids.
pub struct WaterTest<'a> {
    areas: Vec<&'a Area>,
    lines: Vec<&'a WaterLine>,
    outlines: &'a [Vec<Vec<[f64; 2]>>],
    area_buckets: HashMap<(i64, i64), Vec<u32>>,
    line_buckets: HashMap<(i64, i64), Vec<(u32, u32)>>,
    outline_buckets: HashMap<(i64, i64), Vec<u32>>,
}

const BUCKET_M: f64 = 50.0;

fn bucket(p: [f64; 2]) -> (i64, i64) {
    (
        (p[0] / BUCKET_M).floor() as i64,
        (p[1] / BUCKET_M).floor() as i64,
    )
}

fn fill_box(b: [f64; 4], mut f: impl FnMut((i64, i64))) {
    let (lo, hi) = (bucket([b[0], b[1]]), bucket([b[2], b[3]]));
    for x in lo.0..=hi.0 {
        for z in lo.1..=hi.1 {
            f((x, z));
        }
    }
}

fn ring_box<'a>(pts: impl Iterator<Item = &'a [f64; 2]>) -> [f64; 4] {
    let mut b = [
        f64::INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NEG_INFINITY,
    ];
    for p in pts {
        b = [
            b[0].min(p[0]),
            b[1].min(p[1]),
            b[2].max(p[0]),
            b[3].max(p[1]),
        ];
    }
    b
}

impl<'a> WaterTest<'a> {
    /// Water areas, waterway lines and `man_made=bridge` outlines (rings).
    pub fn new(
        areas: &'a [Area],
        lines: &'a [WaterLine],
        outlines: &'a [Vec<Vec<[f64; 2]>>],
    ) -> Self {
        let areas: Vec<&Area> = areas
            .iter()
            .filter(|a| a.class == LandClass::Water)
            .collect();
        let lines: Vec<&WaterLine> = lines
            .iter()
            .filter(|l| l.width_m >= MIN_BRIDGE_WATER_M)
            .collect();
        let mut area_buckets: HashMap<(i64, i64), Vec<u32>> = HashMap::new();
        for (i, a) in areas.iter().enumerate() {
            fill_box(a.bbox, |k| {
                area_buckets.entry(k).or_default().push(i as u32)
            });
        }
        let mut line_buckets: HashMap<(i64, i64), Vec<(u32, u32)>> = HashMap::new();
        for (i, l) in lines.iter().enumerate() {
            let h = l.width_m / 2.0;
            for (s, w) in l.points.windows(2).enumerate() {
                let b = ring_box(w.iter());
                fill_box([b[0] - h, b[1] - h, b[2] + h, b[3] + h], |k| {
                    line_buckets
                        .entry(k)
                        .or_default()
                        .push((i as u32, s as u32));
                });
            }
        }
        let mut outline_buckets: HashMap<(i64, i64), Vec<u32>> = HashMap::new();
        for (i, o) in outlines.iter().enumerate() {
            fill_box(ring_box(o.iter().flatten()), |k| {
                outline_buckets.entry(k).or_default().push(i as u32);
            });
        }
        Self {
            areas,
            lines,
            outlines,
            area_buckets,
            line_buckets,
            outline_buckets,
        }
    }

    pub fn is_water(&self, p: [f64; 2]) -> bool {
        let k = bucket(p);
        if let Some(v) = self.line_buckets.get(&k) {
            for &(i, s) in v {
                let l = self.lines[i as usize];
                let (a, b) = (l.points[s as usize], l.points[s as usize + 1]);
                if crate::spatial::foot_on_segment(p, a, b).0 <= l.width_m / 2.0 {
                    return true;
                }
            }
        }
        self.area_buckets.get(&k).is_some_and(|v| {
            v.iter().any(|&i| {
                let a = self.areas[i as usize];
                p[0] >= a.bbox[0]
                    && p[0] <= a.bbox[2]
                    && p[1] >= a.bbox[1]
                    && p[1] <= a.bbox[3]
                    && inside_rings(p, &a.rings)
            })
        })
    }

    pub fn in_outline(&self, p: [f64; 2]) -> bool {
        self.outline_buckets.get(&bucket(p)).is_some_and(|v| {
            v.iter()
                .any(|&i| inside_rings(p, &self.outlines[i as usize]))
        })
    }
}

/// The `man_made=bridge` outlines of an extract (rings in local metres).
pub fn bridge_outlines(
    data: &crate::areas::AreaData,
    proj: &crate::projection::Projection,
) -> Vec<Vec<Vec<[f64; 2]>>> {
    data.areas()
        .into_iter()
        .filter(|a| a.tags.get("man_made").map(String::as_str) == Some("bridge"))
        .map(|a| {
            a.outer
                .iter()
                .chain(&a.inner)
                .map(|r| r.iter().map(|&(lat, lon)| proj.project(lat, lon)).collect())
                .collect()
        })
        .collect()
}

/// Runs of `true` in samples at `step` m: (from, to) metres.
fn runs(flags: &[bool], step: f64) -> Vec<(f64, f64)> {
    let mut out = Vec::new();
    let mut k = 0;
    while k < flags.len() {
        if !flags[k] {
            k += 1;
            continue;
        }
        let a = k;
        while k < flags.len() && flags[k] {
            k += 1;
        }
        out.push((a as f64 * step, (k - 1) as f64 * step));
    }
    out
}

/// Finds the untagged bridges of `graph` (see the module docs). `ground` is
/// the natural DEM; the graph must have its profiles.
pub fn detect_spans(
    graph: &RoadGraph,
    water: &WaterTest,
    ground: &(impl Fn([f64; 2]) -> Option<f64> + Sync),
) -> Vec<Span> {
    let adj = graph.adjacency();
    // Each edge on its own, on all cores; spans in edge order (crate::par).
    let edges: Vec<usize> = (0..graph.edges.len()).collect();
    let per_edge = crate::par::map(&edges, crate::par::threads(), |&ei| {
        let e = &graph.edges[ei];
        if e.bridge || e.tunnel || e.profile.is_empty() {
            return Vec::new();
        }
        let len = e.length_m();
        let half = e.width_m / 2.0;
        let step = 1.0;
        let n = (len / step).floor() as usize + 1;
        let mut found: Vec<(f64, f64, BridgeSource)> = Vec::new();
        // Water and outlines.
        let (mut wet, mut outl) = (vec![false; n], vec![false; n]);
        for k in 0..n {
            let s = k as f64 * step;
            let p = point_at(&e.points, s);
            wet[k] = water.is_water(p);
            outl[k] = water.in_outline(p);
        }
        for (a, b) in runs(&outl, step) {
            found.push((a, b, BridgeSource::Outline));
        }
        for (a, b) in runs(&wet, step) {
            if b - a > WATER_MAX_M {
                continue;
            }
            // A crossing has water on both sides of the road.
            let m = (a + b) / 2.0;
            let c = point_at(&e.points, m);
            let d = {
                let (p, q) = (
                    point_at(&e.points, (m - 1.0).max(0.0)),
                    point_at(&e.points, (m + 1.0).min(len)),
                );
                let l = (q[0] - p[0]).hypot(q[1] - p[1]).max(1e-9);
                [(q[0] - p[0]) / l, (q[1] - p[1]) / l]
            };
            let off = half + 2.0;
            let sides =
                [-1.0, 1.0].map(|s| water.is_water([c[0] - d[1] * off * s, c[1] + d[0] * off * s]));
            if sides[0] && sides[1] && !found.iter().any(|f| f.0 <= b && a <= f.1) {
                found.push((a, b, BridgeSource::Water));
            }
        }
        // Deep gaps under the road – only on the classes with a grade
        // limit: there the limit bridges a narrow valley. A path or track
        // follows its terrain (spec 4.3 *Grade limits*); a gap under its
        // own profile is the Gaussian's lift at a gully floor, and a
        // straight deck there (no pull to the terrain) carried paths 50 m
        // over Tenerife's barrancos (test build of 2026-12-20). Tagged
        // bridges, water and bridge outlines still count.
        if crate::profile::grade_limit(e.class).is_none() {
            return finish_spans(graph, &adj, ei, len, found);
        }
        let gstep = 2.0;
        let gn = (len / gstep).floor() as usize + 1;
        let gaps: Vec<f64> = (0..gn)
            .map(|k| {
                let s = k as f64 * gstep;
                let y = e.height_at(s).unwrap_or(0.0);
                ground(point_at(&e.points, s)).map_or(0.0, |g| y - g)
            })
            .collect();
        let high: Vec<bool> = gaps.iter().map(|&g| g > GAP_M).collect();
        for (a, b) in runs(&high, gstep) {
            let peak = gaps[(a / gstep) as usize..=(b / gstep) as usize]
                .iter()
                .copied()
                .fold(0.0, f64::max);
            let l = b - a;
            if peak >= GAP_PEAK_M
                && (GAP_MIN_M..=GAP_MAX_M).contains(&l)
                && !found.iter().any(|f| f.0 <= b && a <= f.1)
            {
                found.push((a, b, BridgeSource::Gap));
            }
        }
        finish_spans(graph, &adj, ei, len, found)
    });
    per_edge.into_iter().flatten().collect()
}

/// The spans of edge `ei` from its obstacles `found` (from, to, source):
/// with their abutments, merged where they nearly touch.
fn finish_spans(
    graph: &RoadGraph,
    adj: &[Vec<usize>],
    ei: usize,
    len: f64,
    mut found: Vec<(f64, f64, BridgeSource)>,
) -> Vec<Span> {
    let e = &graph.edges[ei];
    // Abutments; skip ends where a tagged bridge already starts (OSM
    // bridges are often drawn a little short).
    let bridge_at = |v: u32| {
        adj[v as usize]
            .iter()
            .any(|&o| o != ei && graph.edges[o].bridge)
    };
    found.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut spans: Vec<Span> = Vec::new();
    for (a, b, source) in found {
        let (from, to) = ((a - ABUTMENT_M).max(0.0), (b + ABUTMENT_M).min(len));
        if (from <= 0.5 && bridge_at(e.from.0)) || (to >= len - 0.5 && bridge_at(e.to.0)) {
            continue;
        }
        if to - from < 2.0 {
            continue;
        }
        match spans.last_mut() {
            Some(last) if from - last.to_m < 8.0 => last.to_m = last.to_m.max(to),
            _ => spans.push(Span {
                edge: ei,
                from_m: from,
                to_m: to,
                source,
            }),
        }
    }
    spans
}

/// Makes the deck of each detected span straight between its abutments
/// (the profile samples strictly inside it are replaced by the line between
/// the heights at its ends; the class gradient holds, as the line is the
/// mean gradient of a limited profile). Returns the samples changed.
pub fn plan_span_profiles(graph: &mut RoadGraph, spans: &[Span]) -> usize {
    let mut changed = 0;
    for s in spans {
        let e = &mut graph.edges[s.edge];
        let (Some(ha), Some(hb)) = (e.height_at(s.from_m), e.height_at(s.to_m)) else {
            continue;
        };
        let len = e.length_m();
        for (i, h) in e.profile.iter_mut().enumerate() {
            let d = (i as f64 * PROFILE_STEP_M).min(len);
            if d > s.from_m + 1e-6 && d < s.to_m - 1e-6 {
                *h = ha + (hb - ha) * (d - s.from_m) / (s.to_m - s.from_m).max(1e-9);
                changed += 1;
            }
        }
    }
    changed
}

/// The bridge spans of a graph: every tagged bridge edge whole, plus the
/// detected spans.
pub fn all_spans(graph: &RoadGraph, detected: &[Span]) -> Vec<Span> {
    let mut v: Vec<Span> = graph
        .edges
        .iter()
        .enumerate()
        .filter(|(_, e)| e.bridge && !e.tunnel)
        .map(|(i, e)| Span {
            edge: i,
            from_m: 0.0,
            to_m: e.length_m(),
            source: BridgeSource::Tagged,
        })
        .collect();
    v.extend_from_slice(detected);
    v
}

/// The structure of a bridge from its OSM tags, road class and length.
pub fn choose_structure(
    tags: Option<&Tags>,
    class: RoadClass,
    length_m: f64,
) -> (BridgeStructure, BridgeMaterial, Railing) {
    let t = |k: &str| tags.and_then(|t| t.get(k)).map(String::as_str);
    let mut structure = match t("bridge:structure") {
        Some("arch" | "humpback") => Some(BridgeStructure::Arch),
        Some("truss") => Some(BridgeStructure::Truss),
        Some("suspension" | "simple-suspension" | "cable-stayed") => {
            Some(BridgeStructure::Suspension)
        }
        Some(_) => Some(BridgeStructure::Beam),
        None => None,
    };
    // `covered=yes` only on bridge ways: on others it means a passage
    // under a building (a road inside a bridge outline, e.g.).
    let on_bridge_way = t("bridge").is_some_and(|b| b != "no");
    if t("bridge") == Some("covered") || (on_bridge_way && t("covered") == Some("yes")) {
        structure = Some(BridgeStructure::Covered);
    }
    let material = match t("bridge:material").or(t("material")) {
        Some("stone" | "masonry" | "brick" | "granite" | "sandstone") => {
            Some(BridgeMaterial::Stone)
        }
        Some("wood" | "timber") => Some(BridgeMaterial::Wood),
        Some("steel" | "metal" | "iron" | "aluminium") => Some(BridgeMaterial::Steel),
        Some(m) if m.contains("concrete") => Some(BridgeMaterial::Concrete),
        _ => None,
    };
    let path = matches!(class, RoadClass::Path | RoadClass::Cycleway);
    // Short stone bridges are arches unless tagged otherwise.
    if structure.is_none() && material == Some(BridgeMaterial::Stone) && length_m <= 40.0 {
        structure = Some(BridgeStructure::Arch);
    }
    let structure = structure.unwrap_or(BridgeStructure::Beam);
    let material = material.unwrap_or(match structure {
        BridgeStructure::Covered => BridgeMaterial::Wood,
        BridgeStructure::Truss | BridgeStructure::Suspension => BridgeMaterial::Steel,
        BridgeStructure::Arch => BridgeMaterial::Stone,
        BridgeStructure::Beam if class == RoadClass::Path && length_m <= 25.0 => {
            BridgeMaterial::Wood
        }
        BridgeStructure::Beam if path => BridgeMaterial::Steel,
        BridgeStructure::Beam => BridgeMaterial::Concrete,
    });
    let railing = match material {
        BridgeMaterial::Stone => Railing::Parapet,
        BridgeMaterial::Concrete if !path => Railing::Parapet,
        _ => Railing::Rail,
    };
    (structure, material, railing)
}

/// Longest span between two supports (m) for a structure and material.
pub fn max_span_m(structure: BridgeStructure, material: BridgeMaterial) -> f64 {
    match (structure, material) {
        (BridgeStructure::Suspension, _) => f64::INFINITY,
        (BridgeStructure::Truss, _) => 60.0,
        (BridgeStructure::Arch, BridgeMaterial::Stone) => 18.0,
        (BridgeStructure::Arch, _) => 50.0,
        (BridgeStructure::Covered, _) => 30.0,
        (_, BridgeMaterial::Wood) => 12.0,
        (_, BridgeMaterial::Stone) => 15.0,
        (_, BridgeMaterial::Steel) => 45.0,
        (_, BridgeMaterial::Concrete) => 35.0,
    }
}

/// Deck thickness (m) for a structure and the span between supports.
pub fn deck_thickness_m(structure: BridgeStructure, material: BridgeMaterial, span: f64) -> f64 {
    match structure {
        BridgeStructure::Arch => 0.45,
        BridgeStructure::Truss => 0.6,
        BridgeStructure::Suspension => 0.8,
        BridgeStructure::Covered => 0.5,
        BridgeStructure::Beam if material == BridgeMaterial::Wood => (span / 25.0).clamp(0.3, 0.8),
        BridgeStructure::Beam => (span / 18.0).clamp(0.45, 2.5),
    }
}

/// What [`make_bridges`] built.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct BridgeStats {
    pub by_source: [usize; 4],
    pub by_structure: [usize; 5],
    pub piers: usize,
    pub arches: usize,
    pub length_m: f64,
    /// Railings cut back at junctions, abutments and piers on a road left
    /// out (decision 2026-12-20, [`ocw_world::bridge_clip`]).
    pub clip: ocw_world::bridge_clip::ClipStats,
}

/// Builds the bridge structures of `spans` on the finished terrain of
/// `pkg` (its graph is the one the spans index). `tags` gives a way's OSM
/// tags. Tagged bridge edges that meet only other bridge edges at a vertex
/// (a bridge split into several ways) share their piers' rhythm and get an
/// abutment only at the real ends.
pub fn make_bridges(
    pkg: &mut WorldPackage,
    spans: &[Span],
    tags: &impl Fn(i64) -> Option<Tags>,
) -> BridgeStats {
    let mut stats = BridgeStats::default();
    let Some(graph) = pkg.graph.as_ref() else {
        return stats;
    };
    let adj = graph.adjacency();
    let size = f64::from(pkg.tile_size_m);
    let ground = |p: [f64; 2]| pkg.surface_height(p[0], p[1]);
    let mut out = Bridges::new();
    for s in spans {
        let e = &graph.edges[s.edge];
        let len = s.to_m - s.from_m;
        if len < 1.0 || e.profile.is_empty() {
            continue;
        }
        // Points of the deck: the same as the road strip's (5 m and every
        // vertex), within the span.
        let mut pts: Vec<[f32; 3]> = Vec::new();
        let mut push = |d: f64| {
            let p = point_at(&e.points, d);
            let y = e.height_at(d).unwrap_or(0.0);
            pts.push([p[0] as f32, y as f32, p[1] as f32]);
        };
        push(s.from_m);
        for (_, d) in sample_along(&e.points, PROFILE_STEP_M, true) {
            if d > s.from_m + 0.05 && d < s.to_m - 0.05 {
                push(d);
            }
        }
        push(s.to_m);
        let pts = without_doubles(pts);
        let way_tags = tags(e.osm_way);
        let (structure, material, railing) = choose_structure(way_tags.as_ref(), e.class, len);
        // An end continues on another bridge edge: no abutment there.
        let continues = |v: u32, at_end: bool| {
            s.source == BridgeSource::Tagged
                && ((at_end && s.to_m >= e.length_m() - 0.01) || (!at_end && s.from_m <= 0.01))
                && adj[v as usize]
                    .iter()
                    .any(|&o| o != s.edge && graph.edges[o].bridge)
        };
        let deck_top = |d: f64| e.height_at(d).unwrap_or(0.0);
        let max_span = max_span_m(structure, material);
        let bays = (len / max_span).ceil().max(1.0) as usize;
        let bay = len / bays as f64;
        let deck_m = deck_thickness_m(structure, material, bay);
        let bottom = |d: f64| deck_top(d) - f64::from(DECK_TOP_BELOW_M) - deck_m;
        let mut piers = Vec::new();
        for k in 1..bays {
            let d = bay * k as f64;
            let p = point_at(&e.points, s.from_m + d);
            if let Some(g) = ground(p)
                && bottom(s.from_m + d) - g > 1.0
            {
                piers.push(Pier {
                    along_m: d as f32,
                    foot_y: g as f32,
                });
            }
        }
        // Abutment feet: the ground just outside each end (none where the
        // bridge continues on the next edge: the foot is the deck then).
        let end_foot = |d: f64, outward: f64, cont: bool| -> f32 {
            if cont {
                return (deck_top(d) + 1.0) as f32;
            }
            let p = point_at(&e.points, (d + outward).clamp(0.0, e.length_m()));
            let Some(g) = ground(p) else {
                return (deck_top(d) - 2.0) as f32;
            };
            // Down to the lowest ground under the block: on a slope across
            // the road its side stood clear of the ground.
            let (c, n) = (point_at(&e.points, d), pts.len());
            let (a, z) = if outward < 0.0 {
                (pts[1], pts[0])
            } else {
                (pts[n - 2], pts[n - 1])
            };
            let v = [f64::from(z[0] - a[0]), f64::from(z[2] - a[2])];
            let l = v[0].hypot(v[1]).max(1e-6);
            let v = [v[0] / l, v[1] / l];
            let wide = e.width_m / 2.0 + f64::from(ocw_world::bridges::ABUTMENT_HALF_MORE_M);
            let [inner, outer] = ocw_world::bridges::ABUTMENT_ALONG_M.map(f64::from);
            let mut low = g;
            for along in [-inner, 0.0, outer] {
                for side in [-wide, 0.0, wide] {
                    let q = [
                        c[0] + v[0] * along - v[1] * side,
                        c[1] + v[1] * along + v[0] * side,
                    ];
                    low = ground(q).map_or(low, |h| low.min(h));
                }
            }
            low.max(g - ABUTMENT_DEEPER_M).min(bottom(d)) as f32
        };
        let abutment_foot_y = [
            end_foot(s.from_m, -1.0, continues(e.from.0, false)),
            end_foot(s.to_m, 1.0, continues(e.to.0, true)),
        ];
        // Arches between the supports.
        let mut arches = Vec::new();
        let mut structure = structure;
        if structure == BridgeStructure::Arch {
            let mut supports: Vec<f64> = vec![0.0];
            supports.extend(piers.iter().map(|p| f64::from(p.along_m)));
            supports.push(len);
            for w in supports.windows(2) {
                let (a, b) = (w[0], w[1]);
                let span = b - a;
                let foot = |d: f64| ground(point_at(&e.points, s.from_m + d));
                let low = match (foot(a), foot(b)) {
                    (Some(x), Some(y)) => x.min(y),
                    _ => continue,
                };
                let crown = bottom(s.from_m + (a + b) / 2.0) - 0.35;
                let spring = low.max(crown - span / 2.0);
                if crown - spring >= 0.8 {
                    arches.push(Arch {
                        from_m: a as f32,
                        to_m: b as f32,
                        spring_y: spring as f32,
                        crown_y: crown as f32,
                    });
                }
            }
            if arches.is_empty() {
                // Too low for an arch: a slab.
                structure = BridgeStructure::Beam;
            }
        }
        stats.by_source[usize::from(s.source.code())] += 1;
        stats.by_structure[usize::from(structure.code())] += 1;
        stats.piers += piers.len();
        stats.arches += arches.len();
        stats.length_m += len;
        let mid = point_at(&e.points, (s.from_m + s.to_m) / 2.0);
        out.entry(TileKey::containing(mid, size))
            .or_default()
            .push(Bridge {
                edge: e.id,
                osm_way: e.osm_way,
                structure,
                material,
                source: s.source,
                railing,
                width_m: e.width_m as f32,
                deck_m: deck_m as f32,
                points: pts,
                abutment_foot_y,
                piers,
                arches,
                rails: None,
                sides: Default::default(),
            });
    }
    pkg.bridges = Some(out);
    // No wall, railing or pillar on a road surface (decision 2026-12-20):
    // the railings stop at the junctions' carriageways.
    stats.clip = ocw_world::bridge_clip::clip_bridges(pkg);
    stats
}

#[cfg(test)]
mod tests {
    use super::*;
    use ocw_world::graph::{Edge, EdgeId, Oneway, VertexId};

    fn road(points: Vec<[f64; 2]>, profile: Vec<f64>) -> Edge {
        Edge {
            id: EdgeId(1),
            from: VertexId(0),
            to: VertexId(1),
            points,
            class: RoadClass::Tertiary,
            name: None,
            width_m: 6.0,
            bridge: false,
            tunnel: false,
            dead_end_m: None,
            boundary: false,
            oneway: Oneway::No,
            bike: Default::default(),
            osm_way: 99,
            profile,
        }
    }

    fn graph(e: Edge) -> RoadGraph {
        RoadGraph {
            vertices: vec![e.points[0], *e.points.last().unwrap()],
            edges: vec![e],
            boundary_vertices: Default::default(),
        }
    }

    /// A 200 m road along x, over a 20 m wide river crossing at x = 100.
    #[test]
    fn untagged_river_crossings_become_bridges() {
        let g = graph(road(vec![[0.0, 0.0], [200.0, 0.0]], vec![400.0; 41]));
        let lines = vec![WaterLine {
            points: vec![[100.0, -500.0], [100.0, 500.0]],
            width_m: 20.0,
        }];
        let w = WaterTest::new(&[], &lines, &[]);
        let spans = detect_spans(&g, &w, &|_| Some(399.0));
        assert_eq!(spans.len(), 1, "{spans:?}");
        let s = spans[0];
        assert_eq!(s.source, BridgeSource::Water);
        assert!((s.from_m - (90.0 - ABUTMENT_M)).abs() < 1.01, "{s:?}");
        assert!((s.to_m - (110.0 + ABUTMENT_M)).abs() < 1.01, "{s:?}");
        // A stream (2 m, a culvert) is not a bridge.
        let lines = vec![WaterLine {
            points: vec![[100.0, -500.0], [100.0, 500.0]],
            width_m: 2.0,
        }];
        let w = WaterTest::new(&[], &lines, &[]);
        assert!(detect_spans(&g, &w, &|_| Some(399.0)).is_empty());
        // A road along the shore (water on one side only) is not a bridge.
        let lake = Area::new(
            LandClass::Water,
            vec![vec![[0.0, 1.0], [200.0, 1.0], [200.0, 300.0], [0.0, 300.0]]],
        );
        let areas = [lake];
        let w = WaterTest::new(&areas, &[], &[]);
        let g2 = graph(road(vec![[50.0, 1.5], [150.0, 1.5]], vec![400.0; 21]));
        assert!(detect_spans(&g2, &w, &|_| Some(399.0)).is_empty());
    }

    #[test]
    fn deep_gaps_become_bridges_and_long_embankments_do_not() {
        // The road stays at 400 m; the ground drops to 390 m for 40 m.
        let g = graph(road(vec![[0.0, 0.0], [200.0, 0.0]], vec![400.0; 41]));
        let w = WaterTest::new(&[], &[], &[]);
        let valley = |p: [f64; 2]| {
            Some(if (80.0..120.0).contains(&p[0]) {
                390.0
            } else {
                399.7
            })
        };
        let spans = detect_spans(&g, &w, &valley);
        assert_eq!(spans.len(), 1);
        assert_eq!(spans[0].source, BridgeSource::Gap);
        // 180 m lower: an embankment, no bridge.
        let wide = |p: [f64; 2]| {
            Some(if (10.0..190.0).contains(&p[0]) {
                390.0
            } else {
                399.7
            })
        };
        assert!(detect_spans(&g, &w, &wide).is_empty());
    }

    #[test]
    fn detected_decks_are_straight_between_their_abutments() {
        let profile: Vec<f64> = (0..41)
            .map(|i| 400.0 - if (16..=24).contains(&i) { 3.0 } else { 0.0 })
            .collect();
        let mut g = graph(road(vec![[0.0, 0.0], [200.0, 0.0]], profile));
        let span = Span {
            edge: 0,
            from_m: 75.0,
            to_m: 125.0,
            source: BridgeSource::Water,
        };
        assert_eq!(plan_span_profiles(&mut g, &[span]), 9);
        for i in 15..=25 {
            assert!((g.edges[0].profile[i] - 400.0).abs() < 1e-9, "{i}");
        }
    }

    #[test]
    fn structures_follow_the_tags() {
        let tags = |pairs: &[(&str, &str)]| -> Tags {
            pairs
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect()
        };
        let c = |t: Tags, class, len| choose_structure(Some(&t), class, len);
        // The usual tagging of the Alte Rheinbrücke Vaduz – Sevelen.
        assert_eq!(
            c(
                tags(&[("bridge", "yes"), ("covered", "yes")]),
                RoadClass::Cycleway,
                135.0
            )
            .0,
            BridgeStructure::Covered
        );
        assert_eq!(
            c(tags(&[("covered", "yes")]), RoadClass::Path, 20.0).0,
            BridgeStructure::Beam,
            "a passage under a building, not a covered bridge"
        );
        assert_eq!(
            c(tags(&[("bridge", "covered")]), RoadClass::Path, 60.0),
            (
                BridgeStructure::Covered,
                BridgeMaterial::Wood,
                Railing::Rail
            )
        );
        assert_eq!(
            c(
                tags(&[("bridge:material", "stone")]),
                RoadClass::Track,
                12.0
            ),
            (
                BridgeStructure::Arch,
                BridgeMaterial::Stone,
                Railing::Parapet
            )
        );
        assert_eq!(
            c(
                tags(&[("bridge:material", "stone")]),
                RoadClass::Track,
                80.0
            )
            .0,
            BridgeStructure::Beam
        );
        assert_eq!(
            c(
                tags(&[("bridge:structure", "truss")]),
                RoadClass::Primary,
                100.0
            ),
            (BridgeStructure::Truss, BridgeMaterial::Steel, Railing::Rail)
        );
        assert_eq!(
            choose_structure(None, RoadClass::Primary, 120.0),
            (
                BridgeStructure::Beam,
                BridgeMaterial::Concrete,
                Railing::Parapet
            )
        );
        assert_eq!(
            choose_structure(None, RoadClass::Path, 10.0).1,
            BridgeMaterial::Wood
        );
        assert_eq!(
            deck_thickness_m(BridgeStructure::Beam, BridgeMaterial::Concrete, 35.0),
            35.0 / 18.0
        );
    }

    /// A tagged 60 m bridge 10 m over a valley: piers every ≤ 35 m,
    /// abutments on the ground, the deck on the road profile.
    #[test]
    fn bridges_are_built_on_the_terrain() {
        use ocw_world::package::Tile;
        let mut e = road(vec![[200.0, 500.0], [260.0, 500.0]], vec![110.0; 13]);
        e.bridge = true;
        let g = graph(e);
        let n = 101usize;
        let mut tiles = std::collections::BTreeMap::new();
        let key = TileKey { x: 0, z: 0 };
        tiles.insert(
            key,
            Tile {
                key,
                heights: vec![100.0; n * n],
                roads: vec![],
            },
        );
        let mut pkg = WorldPackage {
            name: "t".into(),
            origin: (47.0, 9.0),
            tile_size_m: 1000.0,
            samples: n as u32,
            tiles,
            graph: Some(g.clone().into()),
            landuse: None,
            buildings: None,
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
        };
        let stats = make_bridges(&mut pkg, &all_spans(&g, &[]), &|_| None);
        assert_eq!(stats.by_source[0], 1);
        let b = &pkg.bridges.as_ref().unwrap()[&key][0];
        assert_eq!(b.structure, BridgeStructure::Beam);
        assert_eq!(b.piers.len(), 1);
        assert!((b.piers[0].along_m - 30.0).abs() < 1e-4);
        assert_eq!(b.piers[0].foot_y, 100.0);
        assert_eq!(b.abutment_foot_y, [100.0, 100.0]);
        assert!(b.points.iter().all(|p| p[1] == 110.0));
        assert!((b.length_m() - 60.0).abs() < 1e-3);
    }

    // --- No railing, abutment or pier on a road surface (decision
    // 2026-12-20): the junction layouts of the Andorra finding, checked on
    // the built mesh and the collision walls the rider meets.

    /// An edge `id` from vertex `from` to `to` at height `y` (flat profile).
    fn edge(id: u64, from: u32, to: u32, points: Vec<[f64; 2]>, width: f64, y: f64) -> Edge {
        let mut e = road(points, Vec::new());
        e.id = EdgeId(id);
        e.from = VertexId(from);
        e.to = VertexId(to);
        e.width_m = width;
        e.osm_way = id as i64;
        let n = (e.length_m() / PROFILE_STEP_M).ceil() as usize + 1;
        e.profile = vec![y; n];
        e
    }

    /// A package of one 1 km tile whose ground lies at `ground`.
    fn package(g: RoadGraph, ground: f32) -> WorldPackage {
        use ocw_world::package::Tile;
        let n = 101usize;
        let key = TileKey::containing(g.vertices.first().copied().unwrap_or_default(), 1000.0);
        let tiles = std::collections::BTreeMap::from([(
            key,
            Tile {
                key,
                heights: vec![ground; n * n],
                roads: vec![],
            },
        )]);
        WorldPackage {
            name: "t".into(),
            origin: (42.5, 1.5),
            tile_size_m: 1000.0,
            samples: n as u32,
            tiles,
            graph: Some(g.into()),
            landuse: None,
            buildings: None,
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

    const CENTRE: [f64; 2] = [500.0, 500.0];
    const RING_R: f64 = 16.0;

    /// A roundabout at 110 m: a ring of eight short edges (7 m wide; each
    /// an arc of four pieces, 12.5 m) and four 60 m arms (6 m wide) at
    /// every second ring vertex – the Andorra CG3 roundabout's shape.
    /// `tagged`: the ring edges are OSM bridges (Escaldes). Ring edges are
    /// 0–7, the arms 8–11.
    fn roundabout(tagged: bool) -> RoadGraph {
        let at = |a: f64, r: f64| [CENTRE[0] + r * a.cos(), CENTRE[1] + r * a.sin()];
        let step = std::f64::consts::TAU / 8.0;
        let mut vertices: Vec<[f64; 2]> = (0..8).map(|k| at(k as f64 * step, RING_R)).collect();
        let mut edges = Vec::new();
        for k in 0..8u32 {
            let pts = (0..=4)
                .map(|j| at((f64::from(k) + f64::from(j) / 4.0) * step, RING_R))
                .collect();
            let mut e = edge(u64::from(k), k, (k + 1) % 8, pts, 7.0, 110.0);
            e.bridge = tagged;
            edges.push(e);
        }
        for (i, k) in [0u32, 2, 4, 6].into_iter().enumerate() {
            let a = f64::from(k) * step;
            let v = 8 + i as u32;
            vertices.push(at(a, RING_R + 60.0));
            edges.push(edge(
                u64::from(v),
                k,
                v,
                vec![at(a, RING_R), at(a, RING_R + 60.0)],
                6.0,
                110.0,
            ));
        }
        RoadGraph {
            vertices,
            edges,
            boundary_vertices: Default::default(),
        }
    }

    /// The bridges of `g` built on ground at `ground` (detected over
    /// `natural`), as the world builder makes them.
    fn built(
        g: RoadGraph,
        ground: f32,
        natural: &(impl Fn([f64; 2]) -> Option<f64> + Sync),
    ) -> WorldPackage {
        let spans = detect_spans(&g, &WaterTest::new(&[], &[], &[]), natural);
        let spans = all_spans(&g, &spans);
        let mut pkg = package(g, ground);
        make_bridges(&mut pkg, &spans, &|_| None);
        pkg
    }

    fn polyline_dist(p: [f64; 2], pts: &[[f64; 2]]) -> f64 {
        pts.windows(2)
            .map(|w| {
                let (a, b) = (w[0], w[1]);
                let (dx, dz) = (b[0] - a[0], b[1] - a[1]);
                let l2 = dx * dx + dz * dz;
                let t = if l2 > 0.0 {
                    (((p[0] - a[0]) * dx + (p[1] - a[1]) * dz) / l2).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                (p[0] - a[0] - dx * t).hypot(p[1] - a[1] - dz * t)
            })
            .fold(f64::INFINITY, f64::min)
    }

    /// Asserts that no railing, abutment or pier of the built package –
    /// its mesh as drawn and its collision walls – lies on the carriageway
    /// of a road other than its own and the ones `joins(own, other)` names
    /// (the bridge edge continuing it); returns the railing length drawn.
    fn assert_off_carriageways(pkg: &WorldPackage, joins: &dyn Fn(usize, usize) -> bool) -> f64 {
        use ocw_world::bridges::{BridgePart, bridge_mesh};
        let g = pkg.graph.as_deref().unwrap();
        let index = |b: &Bridge| g.edges.iter().position(|e| e.id == b.edge).unwrap();
        // A foreign carriageway at (x, z), at a height from `lo` to `hi`.
        let on_road = |own: usize, p: [f64; 2], lo: f64, hi: f64, margin: f64| {
            g.edges.iter().enumerate().find(|(o, e)| {
                *o != own
                    && !joins(own, *o)
                    && polyline_dist(p, &e.points) < e.width_m / 2.0 + margin
                    && (lo..=hi).contains(&e.profile[0])
            })
        };
        let mut drawn = 0.0;
        for b in pkg.bridges.as_ref().unwrap().values().flatten() {
            let own = index(b);
            let m = bridge_mesh(b);
            let (mut lo, mut hi) = (f32::INFINITY, f32::NEG_INFINITY);
            for (p, part) in m.positions.iter().zip(&m.parts) {
                if matches!(part, BridgePart::Abutment | BridgePart::Pier) {
                    lo = lo.min(p[1]);
                    hi = hi.max(p[1]);
                }
            }
            for (p, part) in m.positions.iter().zip(&m.parts) {
                let xz = [f64::from(p[0]), f64::from(p[2])];
                let hit = match part {
                    // A railing standing on a road at its level.
                    BridgePart::Railing => {
                        on_road(own, xz, f64::from(p[1]) - 2.0, f64::from(p[1]) + 0.5, 0.15)
                    }
                    // A block reaching up through a road surface.
                    BridgePart::Abutment | BridgePart::Pier => {
                        on_road(own, xz, f64::from(lo) - 0.5, f64::from(hi), 0.15)
                    }
                    _ => None,
                };
                assert!(
                    hit.is_none(),
                    "{part:?} of the bridge on edge {own} at {p:?} lies on edge {:?}",
                    hit.map(|h| h.0)
                );
            }
            for side in 0..2 {
                drawn += b
                    .rail_runs(side)
                    .iter()
                    .map(|r| f64::from(r[1] - r[0]))
                    .sum::<f64>();
            }
        }
        // The rider's walls: the collision railings follow the same runs.
        let w = ocw_world::obstacles::WorldObstacles::from_package(pkg).unwrap();
        let idx = w.tile_index(TileKey { x: 0, z: 0 }).unwrap();
        for s in idx.solids() {
            if s.kind != ocw_world::obstacles::ObstacleKind::Railing {
                continue;
            }
            let ocw_world::obstacles::Shape::Segment { a, b, half } = s.shape else {
                continue;
            };
            for t in [0.0, 0.25, 0.5, 0.75, 1.0] {
                let p = [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
                let hit = g.edges.iter().enumerate().find(|(o, e)| {
                    let own_like = pkg.bridges.as_ref().unwrap().values().flatten().any(|br| {
                        let i = index(br);
                        (i == *o || joins(i, *o))
                            && br.points.iter().any(|q| {
                                (f64::from(q[0]) - p[0]).hypot(f64::from(q[2]) - p[1])
                                    < br.width_m as f64
                            })
                    });
                    // A rider on that road would meet it (a road below the
                    // deck passes under the railing).
                    !own_like
                        && s.reaches(e.profile[0])
                        && polyline_dist(p, &e.points) < e.width_m / 2.0 + half + 0.15
                });
                assert!(
                    hit.is_none(),
                    "collision railing at {p:?} on edge {:?}",
                    hit.map(|h| h.0)
                );
            }
        }
        drawn
    }

    /// Ring edges `a` and `b` (0–7) follow each other.
    fn ring_neighbours(a: usize, b: usize) -> bool {
        a < 8 && b < 8 && ((a + 1) % 8 == b || (b + 1) % 8 == a)
    }

    /// (a) A level ring of short edges 10 m above the valley floor with
    /// four arms: every ring edge and the arms' inner stretches become
    /// detected bridges; their railings stop at the arms' and the ring's
    /// carriageways, and the ring's railings between the arms stay.
    #[test]
    fn detected_ring_bridges_keep_their_railings_off_the_arms() {
        let natural = |p: [f64; 2]| {
            Some(if (p[0] - CENTRE[0]).hypot(p[1] - CENTRE[1]) < 45.0 {
                99.0
            } else {
                109.7
            })
        };
        let pkg = built(roundabout(false), 99.0, &natural);
        let bridges: Vec<&Bridge> = pkg.bridges.as_ref().unwrap().values().flatten().collect();
        assert_eq!(bridges.len(), 12, "{bridges:?}");
        assert!(bridges.iter().all(|b| b.source == BridgeSource::Gap));
        // The ring edges at an arm and every arm are cut; the ring edges
        // keep their inner railing whole.
        let cut = bridges.iter().filter(|b| b.rails.is_some()).count();
        assert_eq!(cut, 12, "{bridges:?}");
        let drawn = assert_off_carriageways(&pkg, &ring_neighbours);
        assert!(drawn > 8.0 * 2.0 * 9.0, "{drawn}");
        assert!(ocw_world::bridge_clip::structure_conflicts(&pkg).is_empty());
        // Without the cut the mesh would cross the arms (the finding).
        let mut raw = pkg.clone();
        for b in raw.bridges.as_mut().unwrap().values_mut().flatten() {
            b.rails = None;
        }
        assert!(!ocw_world::bridge_clip::structure_conflicts(&raw).is_empty());
    }

    /// (b) A roundabout whose ring edges are all tagged bridges (Escaldes,
    /// Andorra): the outer railings stop at the four arms' mouths, the
    /// inner ones run round whole, no abutment between ring edges.
    #[test]
    fn tagged_ring_railings_stop_at_the_arms() {
        let pkg = built(roundabout(true), 99.0, &|_| Some(109.7));
        let bridges: Vec<&Bridge> = pkg.bridges.as_ref().unwrap().values().flatten().collect();
        assert_eq!(bridges.len(), 8);
        assert!(bridges.iter().all(|b| b.source == BridgeSource::Tagged));
        let drawn = assert_off_carriageways(&pkg, &ring_neighbours);
        assert!(ocw_world::bridge_clip::structure_conflicts(&pkg).is_empty());
        // Without the cut (a package built before it: no runs) the build
        // check finds the outer railings on the arms (walls-check).
        let mut raw = pkg.clone();
        for b in raw.bridges.as_mut().unwrap().values_mut().flatten() {
            b.rails = None;
        }
        let found = ocw_world::bridge_clip::structure_conflicts(&raw);
        assert!(found.len() >= 4, "{found:?}");
        // The ring runs with the growing angle (atan2(z, x)): its right
        // railing (frame right: (−dz, dx)) is the inner one. The inner
        // railings stay whole; each outer one is cut at the one arm at its
        // start or end, by half the arm's width plus the railing's half
        // thickness and the clearance (3.475 m at the railing's radius).
        for b in &bridges {
            let len = b.length_m();
            let inner: f32 = b.rail_runs(1).iter().map(|r| r[1] - r[0]).sum();
            let outer: f32 = b.rail_runs(0).iter().map(|r| r[1] - r[0]).sum();
            assert!((inner - len).abs() < 0.01, "{inner} of {len}");
            assert!(
                outer < len - 2.0 && outer > len - 4.5,
                "{outer} of {len}: {:?}",
                b.rails
            );
        }
        assert!(drawn > 8.0 * 12.0);
        // Abutments only where no bridge edge continues: none on the ring.
        let m: usize = bridges
            .iter()
            .map(|b| {
                ocw_world::bridges::bridge_mesh(b)
                    .parts
                    .iter()
                    .filter(|p| **p == ocw_world::bridges::BridgePart::Abutment)
                    .count()
            })
            .sum();
        assert_eq!(m, 0);
    }

    /// (c) A straight bridge with no junction keeps both railings full
    /// length (no `BRRL` record) – also where its road goes on, wider,
    /// past both abutments (the continuing edge is not in its way).
    #[test]
    fn a_bridge_without_junctions_keeps_full_railings() {
        for road_on in [false, true] {
            let mut e = edge(1, 0, 1, vec![[200.0, 500.0], [260.0, 500.0]], 6.0, 110.0);
            e.bridge = true;
            let mut g = graph(e);
            if road_on {
                g.vertices.extend([[150.0, 500.0], [310.0, 500.0]]);
                g.edges.push(edge(
                    2,
                    2,
                    0,
                    vec![[150.0, 500.0], [200.0, 500.0]],
                    8.0,
                    110.0,
                ));
                g.edges.push(edge(
                    3,
                    1,
                    3,
                    vec![[260.0, 500.0], [310.0, 500.0]],
                    8.0,
                    110.0,
                ));
            }
            let pkg = built(g, 100.0, &|_| Some(109.0));
            let b = &pkg.bridges.as_ref().unwrap()[&TileKey { x: 0, z: 0 }][0];
            assert_eq!(b.rails, None, "{road_on}");
            let joins = |x: usize, y: usize| x == 0 || y == 0;
            let drawn = assert_off_carriageways(&pkg, &joins);
            assert!((drawn - 120.0).abs() < 0.01, "{drawn}");
            assert!(ocw_world::bridge_clip::structure_conflicts(&pkg).is_empty());
            let mut bytes = Vec::new();
            assert!(!ocw_world::bridges::write_bridge_rails(
                pkg.bridges.as_ref().unwrap(),
                &mut bytes
            ));
        }
    }

    /// (d) A T-junction on a bridge deck: the deck's two edges continue
    /// each other (their railings join), the side road's mouth cuts the
    /// railing on its side; a side road that is a bridge too has its
    /// railings stop at the deck's carriageway.
    #[test]
    fn a_t_junction_on_a_deck_cuts_the_railing_at_its_mouth() {
        for side_bridge in [false, true] {
            let mut a = edge(0, 0, 1, vec![[200.0, 500.0], [240.0, 500.0]], 7.0, 110.0);
            let mut b = edge(1, 1, 2, vec![[240.0, 500.0], [280.0, 500.0]], 7.0, 110.0);
            let mut c = edge(2, 1, 3, vec![[240.0, 500.0], [240.0, 540.0]], 6.0, 110.0);
            a.bridge = true;
            b.bridge = true;
            c.bridge = side_bridge;
            let g = RoadGraph {
                vertices: vec![
                    [200.0, 500.0],
                    [240.0, 500.0],
                    [280.0, 500.0],
                    [240.0, 540.0],
                ],
                edges: vec![a, b, c],
                boundary_vertices: Default::default(),
            };
            let pkg = built(g, 100.0, &|_| Some(109.7));
            let joins = |x: usize, y: usize| x < 2 && y < 2;
            let drawn = assert_off_carriageways(&pkg, &joins);
            assert!(ocw_world::bridge_clip::structure_conflicts(&pkg).is_empty());
            let list = &pkg.bridges.as_ref().unwrap()[&TileKey { x: 0, z: 0 }];
            // +x deck: the side road leaves to +z, the deck's right.
            for br in list.iter().filter(|br| br.edge.0 < 2) {
                let left: f32 = br.rail_runs(0).iter().map(|r| r[1] - r[0]).sum();
                let right: f32 = br.rail_runs(1).iter().map(|r| r[1] - r[0]).sum();
                assert!((left - 40.0).abs() < 0.01, "{left}");
                assert!(
                    right < 40.0 - 3.0 && right > 40.0 - 4.5,
                    "{right}: {:?}",
                    br.rails
                );
            }
            if side_bridge {
                let br = list.iter().find(|br| br.edge.0 == 2).unwrap();
                for side in 0..2 {
                    let runs = br.rail_runs(side);
                    assert_eq!(runs.len(), 1);
                    // Off the deck's carriageway (3.5 m) by the clearance.
                    assert!(runs[0][0] > 3.5 + 0.3 && runs[0][0] < 4.5, "{runs:?}");
                }
            }
            assert!(drawn > 100.0, "{drawn}");
        }
    }

    /// A pier that would stand on a road passing under the bridge is left
    /// out (the deck spans on).
    #[test]
    fn no_pier_on_the_road_below() {
        let mut deck = edge(0, 0, 1, vec![[200.0, 500.0], [260.0, 500.0]], 6.0, 110.0);
        deck.bridge = true;
        let under = edge(1, 2, 3, vec![[230.0, 450.0], [230.0, 550.0]], 6.0, 100.0);
        let g = RoadGraph {
            vertices: vec![
                [200.0, 500.0],
                [260.0, 500.0],
                [230.0, 450.0],
                [230.0, 550.0],
            ],
            edges: vec![deck, under],
            boundary_vertices: Default::default(),
        };
        // The same bridge alone gets its pier at 30 m (above).
        let pkg = built(g, 100.0, &|_| Some(100.0));
        let b = &pkg.bridges.as_ref().unwrap()[&TileKey { x: 0, z: 0 }][0];
        assert!(b.piers.is_empty(), "{:?}", b.piers);
        assert_eq!(b.rails, None);
        assert_off_carriageways(&pkg, &|_, _| false);
        assert!(ocw_world::bridge_clip::structure_conflicts(&pkg).is_empty());
    }

    /// The OSM tags `k=v` of every way.
    fn tagged(kv: &[(&str, &str)]) -> impl Fn(i64) -> Option<Tags> {
        let t: Tags = kv
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        move |_| Some(t.clone())
    }

    /// A truss or a covered bridge's sides stand on the railing's line:
    /// on a tagged ring they stop at the arms with the railings (decision
    /// 2026-12-20: no wall on a road surface) – the drawn frame and board
    /// walls too, not only the railing.
    #[test]
    fn truss_and_covered_sides_stop_at_the_arms() {
        use ocw_world::bridges::{BridgePart, BridgeStructure, bridge_mesh};
        for kind in ["truss", "covered"] {
            let tags = if kind == "truss" {
                tagged(&[("bridge", "yes"), ("bridge:structure", "truss")])
            } else {
                tagged(&[("bridge", "covered")])
            };
            let g = roundabout(true);
            let spans = detect_spans(&g, &WaterTest::new(&[], &[], &[]), &|_| Some(109.7));
            let spans = all_spans(&g, &spans);
            let mut pkg = package(g, 99.0);
            make_bridges(&mut pkg, &spans, &tags);
            let list: Vec<&Bridge> = pkg.bridges.as_ref().unwrap().values().flatten().collect();
            assert!(
                list.iter().all(|b| matches!(
                    b.structure,
                    BridgeStructure::Truss | BridgeStructure::Covered
                )),
                "{kind}"
            );
            let found = ocw_world::bridge_clip::structure_conflicts(&pkg);
            assert!(found.is_empty(), "{kind}: {found:?}");
            // The drawn frame and walls: nothing on an arm's carriageway.
            let g = pkg.graph.as_deref().unwrap();
            for b in &list {
                let m = bridge_mesh(b);
                for (p, part) in m.positions.iter().zip(&m.parts) {
                    if !matches!(part, BridgePart::Frame | BridgePart::Railing) {
                        continue;
                    }
                    let xz = [f64::from(p[0]), f64::from(p[2])];
                    for (o, e) in g.edges.iter().enumerate().skip(8) {
                        assert!(
                            polyline_dist(xz, &e.points) >= e.width_m / 2.0 + 0.05,
                            "{kind}: {part:?} of ring edge {:?} at {p:?} on arm {o}",
                            b.edge
                        );
                    }
                }
            }
            // Without the cut the sides stand on the arms.
            let mut raw = pkg.clone();
            for b in raw.bridges.as_mut().unwrap().values_mut().flatten() {
                b.rails = None;
            }
            assert!(
                !ocw_world::bridge_clip::structure_conflicts(&raw).is_empty(),
                "{kind}"
            );
        }
    }

    /// An arch bridge over a road: the pier that would stand on the road
    /// is left out, and the two arches springing from it are joined (or
    /// left out) – no arch is left standing on the dropped pier, on the
    /// road. An arch springing on the road is what the check finds.
    #[test]
    fn no_arch_springs_on_the_road_below() {
        use ocw_world::bridge_clip::{StructurePart, structure_conflicts};
        let mut deck = edge(0, 0, 1, vec![[200.0, 500.0], [260.0, 500.0]], 6.0, 110.0);
        deck.bridge = true;
        let under = edge(1, 2, 3, vec![[230.0, 450.0], [230.0, 550.0]], 6.0, 100.0);
        let g = RoadGraph {
            vertices: vec![
                [200.0, 500.0],
                [260.0, 500.0],
                [230.0, 450.0],
                [230.0, 550.0],
            ],
            edges: vec![deck, under],
            boundary_vertices: Default::default(),
        };
        let spans = detect_spans(&g, &WaterTest::new(&[], &[], &[]), &|_| Some(100.0));
        let spans = all_spans(&g, &spans);
        let mut pkg = package(g, 100.0);
        let st = make_bridges(
            &mut pkg,
            &spans,
            &tagged(&[("bridge", "yes"), ("bridge:structure", "arch")]),
        );
        let b = &pkg.bridges.as_ref().unwrap()[&TileKey { x: 0, z: 0 }][0];
        assert!(
            b.piers.iter().all(|p| (p.along_m - 30.0).abs() > 4.0),
            "{b:?}"
        );
        assert!(
            st.clip.piers_dropped > 0 && st.clip.arches_merged + st.clip.arches_dropped > 0,
            "{:?}",
            st.clip
        );
        for a in &b.arches {
            assert!(
                (a.from_m - 30.0).abs() > 4.0 && (a.to_m - 30.0).abs() > 4.0,
                "{:?}",
                b.arches
            );
        }
        assert!(structure_conflicts(&pkg).is_empty());
        // An arch springing at the road (as before the fix) is found.
        let mut raw = pkg.clone();
        let rb = &mut raw
            .bridges
            .as_mut()
            .unwrap()
            .get_mut(&TileKey { x: 0, z: 0 })
            .unwrap()[0];
        rb.arches = vec![ocw_world::bridges::Arch {
            from_m: 0.0,
            to_m: 30.0,
            spring_y: 100.0,
            crown_y: 108.5,
        }];
        let found = structure_conflicts(&raw);
        assert!(
            found.iter().any(|c| c.part == StructurePart::Arch(0)),
            "{found:?}"
        );
    }

    /// A railing on a square: a place (a square drawn as one surface,
    /// section `JNCT`) beside a bridge's end, level with its deck, takes in
    /// the railing's line – the build check finds the railing on it, and
    /// the clip cuts the railing back where the square's surface is.
    #[test]
    fn a_railing_on_a_square_is_caught_and_cut() {
        use ocw_world::junction::place::{PlaceRing, StoredPlace};
        use ocw_world::junction::section::{JunctionData, JunctionIndex};
        let mut e = edge(1, 0, 1, vec![[200.0, 500.0], [260.0, 500.0]], 6.0, 110.0);
        e.bridge = true;
        let g = graph(e);
        // The left railing's line (+x deck: left is −z) at z 496.6; the
        // square from x 240 to 270, z 480 to 497.5, at the deck's height.
        let ring = vec![[-15.0f32, -10.0], [15.0, -10.0], [15.0, 7.5], [-15.0, 7.5]];
        let place = StoredPlace {
            centre: [255.0, 490.0],
            outer: vec![PlaceRing {
                pts: ring,
                tags: Vec::new(),
            }],
            heights: vec![110.0; 4],
            ..Default::default()
        };
        let junctions = JunctionData {
            index: Some(std::sync::Arc::new(JunctionIndex {
                flags: 0,
                fingerprint: 0,
                vertex_count: g.vertices.len() as u32,
                rules: Default::default(),
                places: vec![place].into(),
            })),
            ..Default::default()
        };
        // Built without the square: full railings; the square added later
        // is caught by the check.
        let mut pkg = built(g.clone(), 100.0, &|_| Some(109.0));
        let b = &pkg.bridges.as_ref().unwrap()[&TileKey { x: 0, z: 0 }][0];
        assert_eq!(b.rails, None);
        pkg.junctions = Some(std::sync::Arc::new(junctions.clone()));
        let found = ocw_world::bridge_clip::structure_conflicts(&pkg);
        assert!(
            found.iter().any(
                |c| c.part == ocw_world::bridge_clip::StructurePart::Railing(0)
                    && c.hit.place == Some(0)
            ),
            "{found:?}"
        );
        // Built with it: the left railing stops before the square.
        let spans = detect_spans(&g, &WaterTest::new(&[], &[], &[]), &|_| Some(109.0));
        let spans = all_spans(&g, &spans);
        let mut pkg = package(g, 100.0);
        pkg.junctions = Some(std::sync::Arc::new(junctions));
        make_bridges(&mut pkg, &spans, &|_| None);
        assert!(ocw_world::bridge_clip::structure_conflicts(&pkg).is_empty());
        let b = &pkg.bridges.as_ref().unwrap()[&TileKey { x: 0, z: 0 }][0];
        let left = b.rail_runs(0);
        assert!(left.iter().all(|r| r[1] < 40.0 - 0.3 + 0.01), "{left:?}");
        let right: f32 = b.rail_runs(1).iter().map(|r| r[1] - r[0]).sum();
        assert!((right - 60.0).abs() < 0.01, "{right}");
    }

    /// A cycle path dipping under a primary without a junction (2026-12-21,
    /// rule 5): the primary crosses the opening on a short deck with
    /// abutments – a beam bridge over the path, its underside the path's
    /// headroom over it – and no railing, abutment or pier stands on the
    /// path or the primary (walls-check, I25).
    #[test]
    fn a_dip_is_drawn_as_an_underpass_with_a_deck_and_walls() {
        use crate::clearance::{PATH_CLEARANCE_M, underpass_depth_m, underpass_spans, upper_lower};
        use ocw_world::bridges::{BridgePart, BridgeStructure, bridge_mesh};
        use ocw_world::junction::fixtures::{Road, graph};
        use ocw_world::junction::plan::crossings;
        let v = [
            [200.0, 500.0],
            [800.0, 500.0],
            [500.0, 200.0],
            [500.0, 800.0],
        ];
        let probe = graph(
            &v,
            vec![
                Road::straight(&v, 0, 1, RoadClass::Primary, 7.5, |_| 100.0),
                Road::straight(&v, 2, 3, RoadClass::Cycleway, 2.5, |_| 100.0),
            ],
        );
        let cs = crossings(&probe, |_| 0);
        let (up, low) = upper_lower(&probe, &cs[0]).unwrap();
        assert_eq!((up.0, low.0), (0, 1));
        let need = PATH_CLEARANCE_M + underpass_depth_m(&probe, up, low);
        // As solved: the primary at 100 m on its embankment, the path in
        // the ground its headroom and the deck under it.
        let path_y = 100.0 - need - 0.02;
        let g = graph(
            &v,
            vec![
                Road::straight(&v, 0, 1, RoadClass::Primary, 7.5, |_| 100.0),
                Road::straight(&v, 2, 3, RoadClass::Cycleway, 2.5, move |_| path_y),
            ],
        );
        let spans: Vec<Span> = underpass_spans(&g, &cs)
            .into_iter()
            .map(|(edge, from_m, to_m)| Span {
                edge,
                from_m,
                to_m,
                source: BridgeSource::Gap,
            })
            .collect();
        assert_eq!(spans.len(), 1, "{spans:?}");
        assert_eq!(spans[0].edge, 0);
        let len = spans[0].to_m - spans[0].from_m;
        assert!((10.0..20.0).contains(&len), "a short deck: {len}");
        let mut pkg = package(g, path_y as f32);
        make_bridges(&mut pkg, &spans, &|_| None);
        let list: Vec<&Bridge> = pkg.bridges.as_ref().unwrap().values().flatten().collect();
        assert_eq!(list.len(), 1);
        let b = list[0];
        assert_eq!(b.structure, BridgeStructure::Beam);
        assert_eq!(b.railing, Railing::Parapet);
        assert!(b.piers.is_empty(), "no pier on the path: {:?}", b.piers);
        let depth = f64::from(b.deck_m + DECK_TOP_BELOW_M);
        assert!((depth - (need - PATH_CLEARANCE_M)).abs() < 1e-3, "{depth}");
        // Walls: the parapets and both abutments down to the ground.
        let m = bridge_mesh(b);
        assert!(m.parts.contains(&BridgePart::Abutment));
        assert!(m.parts.contains(&BridgePart::Railing));
        assert!(
            b.abutment_foot_y
                .iter()
                .all(|&y| f64::from(y) < path_y + 0.5)
        );
        // The underside keeps the path's headroom over it.
        assert!(100.0 - depth - path_y >= PATH_CLEARANCE_M - 0.01);
        assert_off_carriageways(&pkg, &|_, _| false);
        assert!(ocw_world::bridge_clip::structure_conflicts(&pkg).is_empty());
    }

    /// Noflerstrasse, Liechtenstein (47.2458 N 9.5394 E; test build of
    /// 2026-12-29): the road's bridge and the footway's beside it, moved
    /// into the test tile, `apart` metres farther from each other than on
    /// the map (there 0.42 – 0.76 m lie between them).
    fn road_and_footway(apart: f64) -> RoadGraph {
        let at = |x: f64, z: f64| [x + 1700.0, z + 10_070.0];
        let foot = |x: f64, z: f64| {
            let p = at(x, z);
            [p[0] - 0.36 * apart, p[1] + 0.93 * apart]
        };
        let road: [&[[f64; 2]]; 3] = [
            &[
                at(-1149.84, -9547.22),
                at(-1179.80, -9563.20),
                at(-1189.14, -9567.79),
            ],
            &[
                at(-1189.14, -9567.79),
                at(-1192.52, -9569.32),
                at(-1196.35, -9570.85),
                at(-1200.81, -9572.43),
            ],
            &[
                at(-1200.81, -9572.43),
                at(-1210.46, -9574.84),
                at(-1224.62, -9576.71),
            ],
        ];
        let path: [&[[f64; 2]]; 3] = [
            &[foot(-1160.0, -9547.66), foot(-1190.95, -9563.59)],
            &[foot(-1190.95, -9563.59), foot(-1198.70, -9566.47)],
            &[foot(-1198.70, -9566.47), foot(-1218.71, -9570.62)],
        ];
        let (mut vertices, mut edges) = (Vec::new(), Vec::new());
        for (ways, width, y) in [(road, 6.5, 110.0), (path, 1.8, 110.04)] {
            for (k, pts) in ways.into_iter().enumerate() {
                if k == 0 {
                    vertices.push(pts[0]);
                }
                vertices.push(pts[pts.len() - 1]);
                let v = vertices.len() as u32 - 1;
                let mut e = edge(edges.len() as u64, v - 1, v, pts.to_vec(), width, y);
                e.class = if width > 3.0 {
                    RoadClass::Secondary
                } else {
                    RoadClass::Path
                };
                e.bridge = k == 1;
                edges.push(e);
            }
        }
        RoadGraph {
            vertices,
            edges,
            boundary_vertices: Default::default(),
        }
    }

    fn road_and_footway_bridges(pkg: &WorldPackage) -> [Bridge; 2] {
        let all = || pkg.bridges.as_ref().unwrap().values().flatten();
        [1, 4].map(|e| all().find(|b| b.edge.0 == e).expect("bridge").clone())
    }

    /// Between a road and a footway on one bridge stands one whole barrier
    /// in the free strip, off both ways – no stub, and none of the
    /// footbridge's own beside it. The road's parapet stood on the footway
    /// there and was cut to 2.9 of 12.6 m, the footway's railing was cut
    /// away, and its planks lay bare over the road's kerb.
    #[test]
    fn one_whole_barrier_stands_between_a_road_and_a_footway() {
        for (apart, railing) in [(0.0, Railing::Rail), (0.3, Railing::Parapet)] {
            let g = road_and_footway(apart);
            let pkg = built(g.clone(), 107.0, &|_| Some(109.7));
            let [road, foot] = road_and_footway_bridges(&pkg);
            // The footway runs on the road's left (its heading: −x).
            let walls = road.barriers(0);
            assert_eq!(walls.len(), 1, "{apart}: {walls:?}");
            assert_eq!(walls[0].railing, railing, "{apart}");
            let len = road.length_m();
            assert!(
                walls[0].from_m() < 0.3 && walls[0].to_m() > len - 0.3,
                "{apart}: {walls:?} of {len}"
            );
            let t = f64::from(ocw_world::bridges::railing_half_and_inset(railing).0);
            for p in road.barrier_line(&walls[0]) {
                for e in &g.edges {
                    let d = polyline_dist([p[0].into(), p[2].into()], &e.points);
                    let clear = d - e.width_m / 2.0 - t;
                    assert!(clear > 0.12, "{apart}: {clear} from edge {:?}", e.id);
                }
            }
            // The road's other side as ever.
            assert_eq!(road.barriers(1).len(), 1);
            assert_eq!(road.barriers(1)[0].railing, Railing::Parapet);
            // The footway: a railing outside, none beside the road's.
            assert_eq!(foot.barriers(0).len(), 1, "{:?}", foot.rails);
            assert!(foot.barriers(1).is_empty(), "{:?}", foot.barriers(1));
            // Its deck ends where the road's begins.
            for k in 0..=8 {
                let s = foot.length_m() * k as f32 / 8.0;
                let p = foot.side_point(s, 0.9 + foot.reach_at(1, s));
                let (d, _) = road.deck_near(p[0], p[2]).unwrap();
                let edge = road.width_m / 2.0 + ocw_world::bridges::KERB_M;
                assert!(
                    d > edge - 0.05 || foot.reach_at(1, s) < 0.03,
                    "{apart}: the decks overlap at {s}: {d} of {edge}"
                );
                assert_eq!(foot.reach_at(0, s), ocw_world::bridges::KERB_M);
            }
            assert!(ocw_world::bridge_clip::structure_conflicts(&pkg).is_empty());
            // What a rider hits stands off both ways too.
            let w = ocw_world::obstacles::WorldObstacles::from_package(&pkg).unwrap();
            let idx = w.tile_index(TileKey { x: 0, z: 0 }).unwrap();
            let mut rails = 0;
            for s in idx.solids() {
                let ocw_world::obstacles::Shape::Segment { a, b, half } = s.shape else {
                    continue;
                };
                rails += 1;
                for p in [a, b] {
                    for e in &g.edges {
                        let d = polyline_dist(p, &e.points) - e.width_m / 2.0;
                        assert!(d > half, "{apart}: {d} at {p:?}");
                    }
                }
            }
            assert!(rails >= 3);
        }
    }

    /// Where the strip is too narrow for a railing nothing stands in it: no
    /// stub, no second deck in the first.
    #[test]
    fn a_strip_too_narrow_for_a_railing_stays_clean() {
        let pkg = built(road_and_footway(-0.5), 107.0, &|_| Some(109.7));
        let [road, foot] = road_and_footway_bridges(&pkg);
        for b in [road.barriers(0), foot.barriers(1)] {
            assert!(
                b.iter().all(|b| b.to_m() - b.from_m() >= 3.0),
                "a stub: {b:?}"
            );
        }
        assert!(foot.barriers(1).is_empty());
        assert!(foot.sides.reach[1].iter().any(|r| r[1] < 0.02));
        assert!(ocw_world::bridge_clip::structure_conflicts(&pkg).is_empty());
        // With room for two bridges each has its own railings, whole.
        let pkg = built(road_and_footway(2.0), 107.0, &|_| Some(109.7));
        for b in road_and_footway_bridges(&pkg) {
            assert_eq!((b.rails, b.sides), (None, Default::default()));
        }
    }

    /// Two ways side by side along +x on bridges of their own, not joined:
    /// a road 6 m wide at 110 m and one `width` wide on its right.
    fn beside_a_road(width: f64, centre: &[[f64; 2]], height: &dyn Fn(f64) -> f64) -> [Bridge; 2] {
        beside_a_road_at(500.0, width, centre, height)
    }

    fn beside_a_road_at(
        z: f64,
        width: f64,
        centre: &[[f64; 2]],
        height: &dyn Fn(f64) -> f64,
    ) -> [Bridge; 2] {
        let (x0, x1) = (centre[0][0], centre[centre.len() - 1][0]);
        let mut road = edge(0, 0, 1, vec![[x0, z], [x1, z]], 6.0, 110.0);
        road.class = RoadClass::Primary;
        let mut other = edge(1, 2, 3, centre.to_vec(), width, 110.0);
        other.class = RoadClass::Service;
        for (k, y) in other.profile.iter_mut().enumerate() {
            *y = height(k as f64 * PROFILE_STEP_M);
        }
        road.bridge = true;
        other.bridge = true;
        let g = RoadGraph {
            vertices: vec![[x0, z], [x1, z], centre[0], centre[centre.len() - 1]],
            edges: vec![road, other],
            boundary_vertices: Default::default(),
        };
        let pkg = built(g, 100.0, &|_| Some(109.7));
        assert!(ocw_world::bridge_clip::structure_conflicts(&pkg).is_empty());
        let all = || pkg.bridges.as_ref().unwrap().values().flatten();
        [0, 1].map(|e| all().find(|b| b.edge.0 == e).expect("bridge").clone())
    }

    // The full 15 cm must remain on each side, even at the exact
    // changeover between a narrow rail and the wider parapet.
    #[test]
    fn strip_barriers_fit_both_edges_at_the_width_limits() {
        for (gap, expected) in [
            (0.395, None),
            (0.399, None),
            (0.400, Some(Railing::Rail)),
            (0.405, Some(Railing::Rail)),
            (0.649, Some(Railing::Rail)),
            (0.650, Some(Railing::Parapet)),
        ] {
            // The probe point rounds to a different world coordinate
            // far from the origin. That must not change the choice.
            for z in [500.0, 16384.0, -32768.0] {
                let path = [[400.0, z + 4.0 + gap], [430.0, z + 4.0 + gap]];
                let [road, foot] = beside_a_road_at(z, 2.0, &path, &|_| 110.0);
                let walls = road.barriers(1);
                assert!(
                    foot.barriers(0).is_empty(),
                    "z={z}, gap={gap}: {:?}",
                    foot.barriers(0)
                );
                assert_eq!(
                    walls.len(),
                    usize::from(expected.is_some()),
                    "z={z}, gap={gap}: {walls:?}"
                );
                if let Some(kind) = expected {
                    let b = &walls[0];
                    assert_eq!(b.railing, kind, "z={z}, gap={gap}");
                    let thickness = f64::from(ocw_world::bridges::railing_half_and_inset(kind).0);
                    let centre = f64::from(b.off_at(15.0)) - 3.0;
                    for clear in [centre - thickness, gap - centre - thickness] {
                        assert!(clear >= 0.15 - 1e-5, "z={z}, gap={gap}: {clear}");
                    }
                }
            }
        }
    }

    #[test]
    fn a_tapered_strip_keeps_the_clearance_at_its_narrowest_point() {
        let path = [[400., 504.42], [415., 504.40], [430., 504.42]];
        let [road, foot] = beside_a_road(2.0, &path, &|_| 110.0);
        let walls = road.barriers(1);
        assert!(foot.barriers(0).is_empty());
        assert_eq!(walls.len(), 1, "{walls:?}");
        assert_eq!(walls[0].railing, Railing::Rail);
        assert!(
            walls[0].from_m() < 0.01 && walls[0].to_m() > 29.99,
            "{walls:?}"
        );
        for k in 0..=300 {
            let s = k as f32 * 0.1;
            let gap = 0.4 + (s - 15.0).abs() * 0.02 / 15.0;
            let centre = walls[0].off_at(s) - 3.0;
            for clear in [centre - 0.05, gap - centre - 0.05] {
                assert!(clear >= 0.15 - 1e-5, "s={s}: {clear}");
            }
        }
    }

    /// Where a bus lane joins a trunk road on a bridge (Andorra, 42.51402 N
    /// 1.55280 E) the lanes lie in each other, part for some metres and come
    /// together again: a block of parapet 6 m long stood in the middle of
    /// the road, one of each bridge.
    #[test]
    fn lanes_that_part_for_a_moment_get_no_wall_between_them() {
        for apart in [5.45, 5.7, 6.2] {
            let lane = [
                [400.0, 504.0],
                [417.0, 504.3],
                [421.0, 500.0 + apart],
                [427.0, 500.0 + apart],
                [431.0, 504.3],
                [445.0, 504.0],
            ];
            let [road, lane] = beside_a_road(3.5, &lane, &|_| 110.0);
            assert!(
                road.barriers(1).is_empty(),
                "{apart}: {:?}",
                road.barriers(1)
            );
            assert!(
                lane.barriers(0).is_empty(),
                "{apart}: {:?}",
                lane.barriers(0)
            );
            // The outer sides are whole.
            for (b, side) in [(&road, 0), (&lane, 1)] {
                let r = b.barriers(side);
                assert_eq!(r.len(), 1);
                assert!(r[0].from_m() < 0.01 && r[0].to_m() > b.length_m() - 0.01);
            }
        }
        // Lanes that lie apart for the most part and join at the end: the
        // barrier between them stands along that part, in one piece.
        let lane = [
            [400.0, 505.4],
            [430.0, 505.4],
            [434.0, 504.3],
            [440.0, 504.0],
        ];
        let [road, lane] = beside_a_road(3.5, &lane, &|_| 110.0);
        let r = road.barriers(1);
        assert_eq!(r.len(), 1, "{r:?}");
        assert!(r[0].from_m() < 0.01 && r[0].to_m() > 28.0, "{r:?}");
        assert!(lane.barriers(0).is_empty(), "{:?}", lane.barriers(0));
    }

    /// A footway that climbs (Andorra, 42.47464 N 1.49052 E) or falls beside
    /// the road: one barrier between the two, the higher way's, whole – the
    /// road's parapet had the footway's railing on top of it for 7.5 m.
    #[test]
    fn of_two_ways_at_different_heights_the_higher_ones_barrier_stands() {
        let path = [[400.0, 504.5], [430.0, 504.5]];
        for (end, owner) in [(1.2, 1), (0.8, 1), (0.3, 0), (-0.3, 0), (-1.2, 0)] {
            let [road, path] = beside_a_road(2.0, &path, &|s| {
                110.0 + end * ((s - 15.0) / 15.0).clamp(0.0, 1.0)
            });
            let between = [road.barriers(1), path.barriers(0)];
            assert!(between[1 - owner].is_empty(), "{end}: {between:?}");
            let r = &between[owner];
            assert_eq!(r.len(), 1, "{end}: {between:?}");
            assert!(r[0].from_m() < 0.01 && r[0].to_m() > 29.9, "{end}: {r:?}");
        }
    }

    /// What a cut leaves of a railing.
    #[test]
    fn a_cut_leaves_no_stubs() {
        use ocw_world::bridge_clip::strips::without_stubs;
        let cut = |r: Vec<[f32; 2]>, len, joined| without_stubs(r, len, joined);
        assert!(cut(vec![[9.7, 12.57]], 12.57, [false; 2]).is_empty());
        assert_eq!(cut(vec![[9.0, 12.57]], 12.57, [false; 2]).len(), 1);
        // Most of a short bridge's side stays, a whole one always.
        assert_eq!(cut(vec![[0.0, 2.2]], 4.0, [false; 2]).len(), 1);
        assert_eq!(cut(vec![[0.0, 1.5]], 1.5, [false; 2]).len(), 1);
        // (A parapet of 1.8 m on a bridge of 2.7 m, Liechtenstein, 47.11147 N
        // 9.53304 E: gone on one side only.)
        assert_eq!(cut(vec![[0.0, 1.8]], 2.7, [false; 2]).len(), 1);
        // Where the railing goes on on the next deck it is no stub.
        let ring = vec![[0.0, 1.0], [4.0, 5.0]];
        assert_eq!(cut(ring.clone(), 5.0, [true, false]), vec![[0.0, 1.0]]);
        assert!(cut(ring, 5.0, [false; 2]).is_empty());
    }

    /// The footbridge near Steg (47.13684 N 9.57420 E): the ground falls
    /// away across the path, and the abutment, founded at the height in the
    /// path's middle, stood clear of it on one side.
    #[test]
    fn an_abutment_reaches_the_ground_on_both_sides() {
        let mut e = edge(1, 0, 1, vec![[200.0, 500.0], [212.0, 500.0]], 1.8, 110.0);
        e.bridge = true;
        e.class = RoadClass::Path;
        let g = graph(e);
        let mut pkg = package(g.clone(), 100.0);
        // Falling by 0.6 m per metre to +z, at the path's height under it.
        let n = 101;
        for t in pkg.tiles.values_mut() {
            for (i, h) in t.heights.iter_mut().enumerate() {
                *h = 110.0 - ((i / n) as f32 * 10.0 - 500.0) * 0.6;
            }
        }
        make_bridges(&mut pkg, &all_spans(&g, &[]), &|_| None);
        let b = &pkg.bridges.as_ref().unwrap()[&TileKey { x: 0, z: 0 }][0];
        let half = 0.9 + ocw_world::bridges::ABUTMENT_HALF_MORE_M;
        for foot in b.abutment_foot_y {
            assert!(
                foot < 110.0 - half * 0.6 + 0.02,
                "{foot}: over the ground beside the path"
            );
            assert!(foot > 106.0);
        }
    }
}
