//! Buildings on the drawn road surfaces (a measure, report only; asked
//! 2026-12-09 before a rule "no building in a road" is decided): every
//! building – as drawn: its outline, or its `building:part`s where they
//! cover it – whose footprint overlaps a drawn carriageway, a sidewalk or
//! a junction surface (a W2c place with its sides, fillets and islands, or
//! an old JNCT patch no place took in), with
//!
//! - how deep it reaches into the surface (the deepest sample's distance
//!   from the surface's edge; a place's mouth rows are not edges) and the
//!   area on it (samples every [`STEP_M`], the outline every
//!   [`EDGE_STEP_M`]);
//! - what it overlaps (the deepest sample's surface);
//! - the road's width source (OSM `width`, `lanes` only, or the class
//!   default) and the width the road would need to clear the building,
//!   against a minimum of one lane each way without sidewalks
//!   ([`min_width_m`]);
//! - the building's kind: canopy (`building=roof|carport`), raised
//!   (`min_height` / `building:min_level`), parts raised over the road,
//!   `location=underground`, `layer`≠0, a `tunnel=building_passage` /
//!   `covered=yes` way under it, or ordinary.
//!
//! Bridges, bored tunnels and roads of another `layer` than the building
//! are left out (counted apart). Pure; the OSM facts are optional
//! ([`OsmFacts`]), without them the package's own (`BTAG`) are used.

use std::collections::HashMap;

use ocw_world::WorldPackage;
use ocw_world::buildings::{Building, BuildingUse, signed_area};
use ocw_world::graph::{Oneway, RoadClass};
use ocw_world::junction::place::PieceTag;
use ocw_world::junction::section::StoredRule;
use ocw_world::package::TileKey;
use ocw_world::road_dress::RoadDress;

/// Interior sample spacing (m).
pub const STEP_M: f64 = 0.5;
/// Outline sample spacing (m): shallow overlaps are caught on the walls.
pub const EDGE_STEP_M: f64 = 0.25;
/// Overlaps shallower than this (m) are noise (rounding of the outlines).
pub const MIN_DEPTH_M: f64 = 0.02;
/// Search grid cell (m).
const CELL_M: f64 = 16.0;

type P2 = [f64; 2];
/// A passage way's segment and its way id.
pub type Passage = (P2, P2, i64);

/// What a sample of a building stands on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, serde::Serialize)]
pub enum SurfaceKind {
    /// A carriageway strip.
    Road,
    /// A sidewalk beside a strip (only, no carriageway).
    Sidewalk,
    /// A W2c place, nearest edge a side (kerb line along a road).
    PlaceSide,
    /// A W2c place, nearest edge a fillet (a rounded corner).
    PlaceFillet,
    /// A W2c place, nearest edge an island's kerb.
    PlaceIsland,
    /// An old JNCT junction patch (no place took it in).
    Patch,
}

impl SurfaceKind {
    pub const ALL: [SurfaceKind; 6] = [
        Self::Road,
        Self::Sidewalk,
        Self::PlaceSide,
        Self::PlaceFillet,
        Self::PlaceIsland,
        Self::Patch,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Self::Road => "road strip",
            Self::Sidewalk => "sidewalk only",
            Self::PlaceSide => "place (side)",
            Self::PlaceFillet => "place (fillet/corner)",
            Self::PlaceIsland => "place (island edge)",
            Self::Patch => "old junction patch",
        }
    }
    pub fn is_junction(self) -> bool {
        matches!(
            self,
            Self::PlaceSide | Self::PlaceFillet | Self::PlaceIsland | Self::Patch
        )
    }
}

/// Where a road's drawn width comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, serde::Serialize)]
pub enum WidthSource {
    /// OSM `width` (a plain number of metres, 1 – 30).
    WidthTag,
    /// OSM `lanes` but no `width`: the class default is drawn.
    LanesOnly,
    /// The class default (no tag).
    Default,
    /// Unknown (no edge for the strip, or no OSM and the default width).
    Unknown,
}

impl WidthSource {
    pub const ALL: [WidthSource; 4] = [
        Self::WidthTag,
        Self::LanesOnly,
        Self::Default,
        Self::Unknown,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Self::WidthTag => "OSM width",
            Self::LanesOnly => "lanes tag, default width",
            Self::Default => "class default",
            Self::Unknown => "unknown",
        }
    }
}

/// What kind of building it is (first match wins).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, serde::Serialize)]
pub enum BuildingClass {
    /// `location=underground` (or a negative `layer`).
    Underground,
    /// `layer` > 0.
    Layer,
    /// `building=roof` / `carport` (drawn as a slab at the eaves).
    Canopy,
    /// The building's own `min_height` / `building:min_level`.
    Raised,
    /// Over the road only `building:part`s with `min_height` /
    /// `building:min_level` (or canopy parts).
    PartsRaised,
    /// A `tunnel=building_passage` / `covered=yes` way crosses it.
    Passage,
    Ordinary,
}

impl BuildingClass {
    pub const ALL: [BuildingClass; 7] = [
        Self::Underground,
        Self::Layer,
        Self::Canopy,
        Self::Raised,
        Self::PartsRaised,
        Self::Passage,
        Self::Ordinary,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Self::Underground => "location=underground / layer<0",
            Self::Layer => "layer>0",
            Self::Canopy => "roof/canopy/carport",
            Self::Raised => "min_height/min_level",
            Self::PartsRaised => "building:part raised",
            Self::Passage => "passage/covered way under it",
            Self::Ordinary => "ordinary building",
        }
    }
    /// Drawn above the road, under it, or with a mapped passage: raising
    /// or leaving it out of the ground would solve it.
    pub fn raisable(self) -> bool {
        !matches!(self, Self::Ordinary)
    }
}

/// Depth buckets (m).
pub const DEPTH_BUCKETS: [(f64, &str); 4] = [
    (0.25, "<0.25 m"),
    (1.0, "0.25-1 m"),
    (3.0, "1-3 m"),
    (f64::INFINITY, ">3 m"),
];

pub fn depth_bucket(d: f64) -> usize {
    DEPTH_BUCKETS
        .iter()
        .position(|(hi, _)| d < *hi)
        .unwrap_or(3)
}

/// The narrowest a road may be drawn: one lane each way (2.75 m) or one
/// lane one way (3 m) for roads with motor traffic, 3 m service roads,
/// 2.5 m tracks, 1.5 m cycleways and paths – no sidewalks.
pub fn min_width_m(class: RoadClass, oneway: bool) -> f64 {
    match class {
        RoadClass::Trunk
        | RoadClass::Primary
        | RoadClass::Secondary
        | RoadClass::Tertiary
        | RoadClass::Unclassified
        | RoadClass::Residential => {
            if oneway {
                3.0
            } else {
                5.5
            }
        }
        RoadClass::Service => 3.0,
        RoadClass::Track => 2.5,
        RoadClass::Cycleway | RoadClass::Path => 1.5,
    }
}

/// The OSM facts of a road way (by way id).
#[derive(Debug, Clone, Default)]
pub struct RoadFacts {
    pub width_tag: bool,
    pub lanes_tag: bool,
    pub layer: i32,
    /// `tunnel` other than `no` / `building_passage`: a bored tunnel.
    pub bored_tunnel: bool,
}

/// A building footprint of the OSM extract (projected).
#[derive(Debug, Clone)]
pub struct OsmBuilding {
    pub id: i64,
    pub tags: Vec<(String, String)>,
    pub area_m2: f64,
    pub centroid: P2,
}

impl OsmBuilding {
    pub fn tag(&self, k: &str) -> Option<&str> {
        self.tags
            .iter()
            .find(|(a, _)| a == k)
            .map(|(_, v)| v.as_str())
    }
    pub fn layer(&self) -> i32 {
        self.tag("layer")
            .and_then(|v| v.trim().parse().ok())
            .unwrap_or(0)
    }
}

/// The OSM facts the measure can use.
#[derive(Debug, Default)]
pub struct OsmFacts {
    pub roads: HashMap<i64, RoadFacts>,
    /// Building footprints by a 10 m grid of their centroid.
    pub buildings: Vec<OsmBuilding>,
    grid: HashMap<(i64, i64), Vec<u32>>,
    /// `tunnel=building_passage` / `covered=yes|arcade` highway segments.
    pub passages: Vec<Passage>,
    pgrid: HashMap<(i64, i64), Vec<u32>>,
    /// Fuel stations, shops and amenities (what a canopy belongs to).
    pub pois: Pois,
}

const MATCH_CELL: f64 = 10.0;

impl OsmFacts {
    pub fn new(
        roads: HashMap<i64, RoadFacts>,
        buildings: Vec<OsmBuilding>,
        passages: Vec<Passage>,
    ) -> Self {
        let mut grid: HashMap<(i64, i64), Vec<u32>> = HashMap::new();
        for (i, b) in buildings.iter().enumerate() {
            grid.entry(cell(b.centroid, MATCH_CELL))
                .or_default()
                .push(i as u32);
        }
        let mut pgrid: HashMap<(i64, i64), Vec<u32>> = HashMap::new();
        for (i, (a, b, _)) in passages.iter().enumerate() {
            let lo = [a[0].min(b[0]), a[1].min(b[1])];
            let hi = [a[0].max(b[0]), a[1].max(b[1])];
            for_cells(lo, hi, CELL_M, |c| {
                pgrid.entry(c).or_default().push(i as u32)
            });
        }
        Self {
            roads,
            buildings,
            grid,
            passages,
            pgrid,
            pois: Pois::default(),
        }
    }

    /// The OSM footprint of a drawn outline: the nearest centroid within
    /// 2 m with an area within 25 %.
    pub fn matching(&self, centroid: P2, area_m2: f64) -> Option<&OsmBuilding> {
        let c = cell(centroid, MATCH_CELL);
        let mut best: Option<(f64, &OsmBuilding)> = None;
        for dx in -1..=1 {
            for dz in -1..=1 {
                for &i in self.grid.get(&(c.0 + dx, c.1 + dz)).into_iter().flatten() {
                    let b = &self.buildings[i as usize];
                    let d = dist(b.centroid, centroid);
                    let r = b.area_m2 / area_m2.max(1e-6);
                    if d <= 2.0 && (0.8..=1.25).contains(&r) && best.is_none_or(|(bd, _)| d < bd) {
                        best = Some((d, b));
                    }
                }
            }
        }
        best.map(|(_, b)| b)
    }

    /// The passage way crossing `ring` (its id), if any.
    pub fn passage_through(&self, ring: &[P2]) -> Option<i64> {
        let (lo, hi) = bbox(ring);
        let mut seen = Vec::new();
        let mut hit = None;
        for_cells(lo, hi, CELL_M, |c| {
            for &i in self.pgrid.get(&c).into_iter().flatten() {
                if hit.is_some() || seen.contains(&i) {
                    continue;
                }
                seen.push(i);
                let (a, b, id) = self.passages[i as usize];
                if inside(ring, a) || inside(ring, b) || crosses_ring(ring, a, b) {
                    hit = Some(id);
                }
            }
        });
        hit
    }
}

fn cell(p: P2, size: f64) -> (i64, i64) {
    ((p[0] / size).floor() as i64, (p[1] / size).floor() as i64)
}

fn for_cells(lo: P2, hi: P2, size: f64, mut f: impl FnMut((i64, i64))) {
    let (a, b) = (cell(lo, size), cell(hi, size));
    for x in a.0..=b.0 {
        for z in a.1..=b.1 {
            f((x, z));
        }
    }
}

fn dist(a: P2, b: P2) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

fn bbox(ring: &[P2]) -> (P2, P2) {
    let (mut lo, mut hi) = ([f64::MAX; 2], [f64::MIN; 2]);
    for p in ring {
        lo = [lo[0].min(p[0]), lo[1].min(p[1])];
        hi = [hi[0].max(p[0]), hi[1].max(p[1])];
    }
    (lo, hi)
}

/// Distance from `p` to segment `a`–`b`, the parameter along it and the
/// side (> 0: left of `a → b` with x east, z south).
fn seg(p: P2, a: P2, b: P2) -> (f64, f64, f64) {
    let (dx, dz) = (b[0] - a[0], b[1] - a[1]);
    let l2 = dx * dx + dz * dz;
    let t = if l2 > 0.0 {
        (((p[0] - a[0]) * dx + (p[1] - a[1]) * dz) / l2).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let c = [a[0] + dx * t, a[1] + dz * t];
    // Left of +x is −z: the left normal is (dz, −dx).
    let side = (p[0] - a[0]) * dz - (p[1] - a[1]) * dx;
    (dist(p, c), t, side)
}

pub fn inside(ring: &[P2], p: P2) -> bool {
    let mut c = false;
    let n = ring.len();
    for i in 0..n {
        let (a, b) = (ring[i], ring[(i + n - 1) % n]);
        if (a[1] > p[1]) != (b[1] > p[1])
            && p[0] < (b[0] - a[0]) * (p[1] - a[1]) / (b[1] - a[1]) + a[0]
        {
            c = !c;
        }
    }
    c
}

fn crosses_ring(ring: &[P2], a: P2, b: P2) -> bool {
    let n = ring.len();
    let orient =
        |p: P2, q: P2, r: P2| (q[0] - p[0]) * (r[1] - p[1]) - (q[1] - p[1]) * (r[0] - p[0]);
    (0..n).any(|i| {
        let (c, d) = (ring[i], ring[(i + 1) % n]);
        let (o1, o2) = (orient(a, b, c), orient(a, b, d));
        let (o3, o4) = (orient(c, d, a), orient(c, d, b));
        o1 * o2 < 0.0 && o3 * o4 < 0.0
    })
}

/// A carriageway strip's facts.
#[derive(Debug, Clone)]
pub struct StripInfo {
    pub class: RoadClass,
    pub width_m: f64,
    pub dress: RoadDress,
    /// Graph edge index.
    pub edge: Option<u32>,
    pub osm_way: i64,
    pub oneway: bool,
    pub width_source: WidthSource,
    pub layer: i32,
    /// A bridge or a bored tunnel: never at the buildings' level.
    pub off_ground: bool,
}

#[derive(Debug, Clone, Copy)]
struct StripSeg {
    strip: u32,
    a: P2,
    b: P2,
    /// Strip-local arc length at `a`.
    along: f64,
}

/// A junction surface polygon.
#[derive(Debug, Clone)]
pub struct PolySurface {
    /// Place index, or `None` for an old patch.
    pub place: Option<usize>,
    /// Patch vertex / place centre.
    pub at: P2,
    pub outer: Vec<Vec<P2>>,
    /// Per outer ring point: the piece to the next point (places only).
    pub tags: Vec<Vec<Option<PieceTag>>>,
    pub holes: Vec<Vec<P2>>,
    lo: P2,
    hi: P2,
}

/// The drawn road surfaces of a package.
pub struct Surfaces {
    pub strips: Vec<StripInfo>,
    segs: Vec<StripSeg>,
    pub polys: Vec<PolySurface>,
    grid: HashMap<(i64, i64), (Vec<u32>, Vec<u32>)>,
    /// The widest reach of a segment (half width + sidewalk).
    reach: f64,
}

/// One sample's answer.
#[derive(Debug, Clone, Copy, Default)]
pub struct SampleHit {
    /// Deepest carriageway / junction hit: (depth, kind, strip).
    pub road: Option<(f64, SurfaceKind, Option<u32>)>,
    /// Sidewalk hit (depth into the band from its outer edge, strip).
    pub sidewalk: Option<(f64, u32)>,
    /// On a left-out surface (bridge, bored tunnel, another layer).
    pub excluded: bool,
    /// The deepest carriageway strip hit (junction surfaces apart).
    pub strip_hit: Option<StripHit>,
    /// The strip-local arc length of the deepest sidewalk hit.
    pub sw_along: f64,
}

/// A sample on a carriageway strip: how deep from the edge of its side.
#[derive(Debug, Clone, Copy)]
pub struct StripHit {
    pub depth: f64,
    pub strip: u32,
    /// 0: left of the strip's direction, 1: right.
    pub side: usize,
    /// Strip-local arc length.
    pub along: f64,
}

impl Surfaces {
    pub fn new(
        strips: Vec<StripInfo>,
        lines: Vec<(u32, Vec<P2>)>,
        polys: Vec<PolySurface>,
    ) -> Self {
        let mut segs = Vec::new();
        for (s, pts) in lines {
            let mut along = 0.0;
            for w in pts.windows(2) {
                segs.push(StripSeg {
                    strip: s,
                    a: w[0],
                    b: w[1],
                    along,
                });
                along += dist(w[0], w[1]);
            }
        }
        let mut reach = 0.0f64;
        let mut grid: HashMap<(i64, i64), (Vec<u32>, Vec<u32>)> = HashMap::new();
        for (i, sg) in segs.iter().enumerate() {
            let st = &strips[sg.strip as usize];
            let r =
                st.width_m / 2.0 + f64::from(st.dress.sidewalk_m[0].max(st.dress.sidewalk_m[1]));
            reach = reach.max(r);
            let lo = [sg.a[0].min(sg.b[0]) - r, sg.a[1].min(sg.b[1]) - r];
            let hi = [sg.a[0].max(sg.b[0]) + r, sg.a[1].max(sg.b[1]) + r];
            for_cells(lo, hi, CELL_M, |c| {
                grid.entry(c).or_default().0.push(i as u32)
            });
        }
        let mut polys = polys;
        for (i, p) in polys.iter_mut().enumerate() {
            let all: Vec<P2> = p.outer.iter().flatten().copied().collect();
            (p.lo, p.hi) = bbox(&all);
            for_cells(p.lo, p.hi, CELL_M, |c| {
                grid.entry(c).or_default().1.push(i as u32)
            });
        }
        Self {
            strips,
            segs,
            polys,
            grid,
            reach,
        }
    }

    /// Whether anything lies in the box.
    pub fn near(&self, lo: P2, hi: P2) -> bool {
        let mut any = false;
        for_cells(lo, hi, CELL_M, |c| any |= self.grid.contains_key(&c));
        any
    }

    /// What `p` stands on for a building of `layer`.
    pub fn at(&self, p: P2, layer: i32) -> SampleHit {
        let mut h = SampleHit::default();
        let Some((segs, polys)) = self.grid.get(&cell(p, CELL_M)) else {
            return h;
        };
        let road = |d: f64, k: SurfaceKind, s: Option<u32>, h: &mut SampleHit| {
            // Junction surfaces win over strips (the place is drawn there).
            let better = match h.road {
                None => true,
                Some((od, ok, _)) => {
                    (k.is_junction() && !ok.is_junction())
                        || (k.is_junction() == ok.is_junction() && d > od)
                }
            };
            if better {
                // Keep the deepest depth of all.
                let d = h.road.map_or(d, |(od, _, _)| d.max(od));
                h.road = Some((d, k, s));
            }
        };
        for &i in segs {
            let sg = self.segs[i as usize];
            let st = &self.strips[sg.strip as usize];
            let half = st.width_m / 2.0;
            let (d, t, side) = seg(p, sg.a, sg.b);
            let sw_side = if side > 0.0 { 0 } else { 1 };
            let along = sg.along + t * dist(sg.a, sg.b);
            let sw = f64::from(st.dress.kerb_at(sw_side, along as f32).0);
            if d >= half + sw {
                continue;
            }
            if st.off_ground || st.layer != layer {
                h.excluded = true;
                continue;
            }
            if d < half {
                road(half - d, SurfaceKind::Road, Some(sg.strip), &mut h);
                if h.strip_hit.is_none_or(|s| half - d > s.depth) {
                    h.strip_hit = Some(StripHit {
                        depth: half - d,
                        strip: sg.strip,
                        side: sw_side,
                        along,
                    });
                }
            } else {
                let dd = half + sw - d;
                if h.sidewalk.is_none_or(|(od, _)| dd > od) {
                    h.sidewalk = Some((dd, sg.strip));
                    h.sw_along = along;
                }
            }
        }
        for &i in polys {
            let pl = &self.polys[i as usize];
            if p[0] < pl.lo[0] || p[1] < pl.lo[1] || p[0] > pl.hi[0] || p[1] > pl.hi[1] {
                continue;
            }
            let n_in = pl.outer.iter().filter(|r| inside(r, p)).count();
            if n_in % 2 == 0 || pl.holes.iter().any(|r| inside(r, p)) {
                continue;
            }
            // Depth: to the nearest edge that is not a mouth row.
            let mut best = (f64::MAX, None);
            for (r, ring) in pl.outer.iter().enumerate() {
                let n = ring.len();
                for k in 0..n {
                    let tag = pl.tags.get(r).and_then(|t| t.get(k)).copied().flatten();
                    if matches!(tag, Some(PieceTag::Mouth(_))) {
                        continue;
                    }
                    let d = seg(p, ring[k], ring[(k + 1) % n]).0;
                    if d < best.0 {
                        best = (d, tag);
                    }
                }
            }
            for ring in &pl.holes {
                let n = ring.len();
                for k in 0..n {
                    let d = seg(p, ring[k], ring[(k + 1) % n]).0;
                    if d < best.0 {
                        best = (d, Some(PieceTag::Island));
                    }
                }
            }
            if best.0 == f64::MAX {
                continue;
            }
            let kind = match (pl.place, best.1) {
                (None, _) => SurfaceKind::Patch,
                (Some(_), Some(PieceTag::Fillet)) => SurfaceKind::PlaceFillet,
                (Some(_), Some(PieceTag::Island | PieceTag::Painted)) => SurfaceKind::PlaceIsland,
                (Some(_), _) => SurfaceKind::PlaceSide,
            };
            road(best.0, kind, None, &mut h);
        }
        h
    }

    pub fn reach(&self) -> f64 {
        self.reach
    }

    /// Whether a road's centre line (of `layer`, on the ground) runs
    /// through `ring`: an end or a vertex inside it, or a crossing.
    pub fn centreline_through(&self, ring: &[P2], layer: i32) -> bool {
        let (lo, hi) = bbox(ring);
        let mut seen = std::collections::HashSet::new();
        let mut hit = false;
        for_cells(lo, hi, CELL_M, |c| {
            for &i in self.grid.get(&c).map(|g| g.0.as_slice()).unwrap_or(&[]) {
                if hit || !seen.insert(i) {
                    continue;
                }
                let sg = self.segs[i as usize];
                let st = &self.strips[sg.strip as usize];
                if st.off_ground || st.layer != layer {
                    continue;
                }
                hit = inside(ring, sg.a) || inside(ring, sg.b) || crosses_ring(ring, sg.a, sg.b);
            }
        });
        hit
    }
}

/// The drawn surfaces of `pkg`, with the road facts of `osm`.
pub fn package_surfaces(pkg: &WorldPackage, osm: Option<&OsmFacts>) -> Surfaces {
    let g = pkg.graph.as_deref();
    let strip_edges = pkg
        .junctions
        .as_deref()
        .and_then(|j| j.strip_edges.as_ref());
    let mut strips = Vec::new();
    let mut lines = Vec::new();
    for (key, tile) in &pkg.tiles {
        let edges = strip_edges.and_then(|s| s.tile(*key, tile.roads.len()));
        for (i, st) in tile.roads.iter().enumerate() {
            let edge = edges
                .and_then(|e| e.get(i).copied())
                .filter(|&e| e != ocw_world::junction::section::NO_EDGE);
            let ge = edge.and_then(|e| g.and_then(|g| g.edges.get(e as usize)));
            let facts = ge.and_then(|e| osm.and_then(|o| o.roads.get(&e.osm_way)));
            let width = f64::from(st.width_m);
            let width_source = match (ge, facts) {
                (_, Some(f)) if f.width_tag => WidthSource::WidthTag,
                (_, Some(f)) if f.lanes_tag => WidthSource::LanesOnly,
                (Some(_), Some(_)) => WidthSource::Default,
                (Some(_), None) if (width - st.class.default_width_m()).abs() > 0.05 => {
                    WidthSource::WidthTag
                }
                _ => WidthSource::Unknown,
            };
            let off_ground =
                ge.is_some_and(|e| e.bridge || (e.tunnel && facts.is_none_or(|f| f.bored_tunnel)));
            strips.push(StripInfo {
                class: st.class,
                width_m: width,
                dress: st.dress.clone(),
                edge,
                osm_way: ge.map_or(0, |e| e.osm_way),
                oneway: ge.is_some_and(|e| e.oneway != Oneway::No),
                width_source,
                layer: facts.map_or(0, |f| f.layer),
                off_ground,
            });
            let pts = st
                .points
                .iter()
                .map(|p| [f64::from(p[0]), f64::from(p[2])])
                .collect();
            lines.push(((strips.len() - 1) as u32, pts));
        }
    }
    let mut polys = Vec::new();
    if let (Some(g), Some(index)) = (g, pkg.junctions.as_deref().and_then(|j| j.index.as_deref())) {
        let mut taken = std::collections::HashSet::new();
        for (pi, place) in index.places.iter().enumerate() {
            taken.extend(place.surfaces.iter().copied());
            let ring = |r: &ocw_world::junction::place::PlaceRing| -> Vec<P2> {
                r.pts.iter().map(|q| place.at(*q)).collect()
            };
            polys.push(PolySurface {
                place: Some(pi),
                at: place.centre,
                outer: place.outer.iter().map(ring).collect(),
                tags: place
                    .outer
                    .iter()
                    .map(|r| r.tags.iter().map(|t| Some(*t)).collect())
                    .collect(),
                holes: place.holes.iter().map(ring).collect(),
                lo: [0.0; 2],
                hi: [0.0; 2],
            });
        }
        if index.vertex_count as usize == g.vertices.len() {
            for (v, rule) in &index.rules {
                let StoredRule::Patch(p) = rule else { continue };
                if taken.contains(v) || p.outline.len() < 3 {
                    continue;
                }
                let Some(&at) = g.vertices.get(*v as usize) else {
                    continue;
                };
                let off = |d: [f32; 2]| [at[0] + f64::from(d[0]), at[1] + f64::from(d[1])];
                polys.push(PolySurface {
                    place: None,
                    at,
                    outer: vec![p.outline.iter().map(|q| off(q.d)).collect()],
                    tags: vec![vec![None; p.outline.len()]],
                    holes: p
                        .holes
                        .iter()
                        .map(|h| h.iter().map(|d| off(*d)).collect())
                        .collect(),
                    lo: [0.0; 2],
                    hi: [0.0; 2],
                });
            }
        }
    }
    Surfaces::new(strips, lines, polys)
}

/// One building on a road surface.
#[derive(Debug, Clone, serde::Serialize)]
pub struct Found {
    pub tile: [i32; 2],
    pub index: usize,
    pub at: P2,
    pub lat: f64,
    pub lon: f64,
    pub area_m2: f64,
    /// Deepest sample into a carriageway or junction surface (0: none).
    pub depth_m: f64,
    pub overlap_m2: f64,
    pub sidewalk_depth_m: f64,
    pub sidewalk_m2: f64,
    /// The surface of the deepest sample (a sidewalk only if nothing else).
    pub surface: SurfaceKind,
    pub class: BuildingClass,
    /// The road strip of the deepest sample (road strips and sidewalks).
    pub road_class: Option<String>,
    pub width_m: Option<f64>,
    pub width_source: Option<WidthSource>,
    pub osm_road: Option<i64>,
    /// The road's width that would clear the building (width − 2 × depth;
    /// for a sidewalk: the band dropped) and the minimum it may have.
    pub clear_width_m: Option<f64>,
    pub min_width_m: Option<f64>,
    pub place: Option<usize>,
    /// The matching OSM footprint and its tags.
    pub osm_id: Option<i64>,
    pub osm_tags: Vec<(String, String)>,
    pub passage_way: Option<i64>,
    pub height_m: f64,
    /// Foot of the walls (package metres).
    pub base_y: f64,
    pub excluded_m2: f64,
    /// The 1 m rule (spec 4.8.13) for this building.
    pub rule: RuleFacts,
    /// For a canopy-like building: what it is and where it stands.
    pub canopy: Option<CanopyFacts>,
}

/// The numbers the 1 m rule needs, measured on the deepest road strip.
#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct RuleFacts {
    /// How far the building reaches into the carriageway from the edge of
    /// the side it stands on (m).
    pub intrusion_m: f64,
    /// The side it stands on (0 left, 1 right).
    pub side: usize,
    /// The building's length along the strip (m); for a sidewalk-only
    /// building the sidewalk's.
    pub along_m: f64,
    /// The strip has a sidewalk on the deepest side there.
    pub sidewalk_there: bool,
    /// The strip's carriageway area under the building (m²).
    pub strip_area_m2: f64,
    /// Footprint area a cut back to the drawn edge takes off (m²); its
    /// depth is the deepest hit.
    pub cut_edge_m2: f64,
    /// The same for a cut back to the 1 m carriageway, and its depth (m).
    pub cut_1m_m2: f64,
    pub cut_1m_depth_m: f64,
}

/// Where OSM puts a canopy-like building relative to the road.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, serde::Serialize)]
pub enum Over {
    /// A `tunnel=building_passage` / `covered=yes` way runs under it.
    Passage,
    /// A road's centre line runs through its footprint.
    Centreline,
    /// Only the drawn width reaches it.
    Beside,
}

impl Over {
    pub fn label(self) -> &'static str {
        match self {
            Self::Passage => "over (passage way)",
            Self::Centreline => "over (centre line)",
            Self::Beside => "beside",
        }
    }
    pub fn is_over(self) -> bool {
        self != Self::Beside
    }
}

/// What a canopy belongs to (the best class within 30 m).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, serde::Serialize)]
pub enum Belongs {
    Fuel,
    Supermarket,
    Shop,
    Amenity,
    Nothing,
}

impl Belongs {
    pub const ALL: [Belongs; 5] = [
        Self::Fuel,
        Self::Supermarket,
        Self::Shop,
        Self::Amenity,
        Self::Nothing,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Self::Fuel => "fuel station",
            Self::Supermarket => "supermarket",
            Self::Shop => "other shop",
            Self::Amenity => "other amenity",
            Self::Nothing => "nothing",
        }
    }
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct CanopyFacts {
    /// See [`canopy_kind`].
    pub kind: String,
    pub over: Over,
    pub belongs: Belongs,
    /// The OSM id of what it belongs to (`n` + id for a node).
    pub belongs_id: Option<String>,
}

/// The counts of a package.
#[derive(Debug, Default)]
pub struct Measure {
    pub buildings: usize,
    pub matched_osm: usize,
    pub found: Vec<Found>,
    /// Buildings only on left-out surfaces (bridges, tunnels, other layers).
    pub only_excluded: usize,
}

fn ring64(r: &[[f32; 2]]) -> Vec<P2> {
    r.iter()
        .map(|p| [f64::from(p[0]), f64::from(p[1])])
        .collect()
}

fn centroid(r: &[P2]) -> (P2, f64) {
    let n = r.len();
    let (mut a, mut cx, mut cz) = (0.0, 0.0, 0.0);
    for i in 0..n {
        let (p, q) = (r[i], r[(i + 1) % n]);
        let c = p[0] * q[1] - q[0] * p[1];
        a += c;
        cx += (p[0] + q[0]) * c;
        cz += (p[1] + q[1]) * c;
    }
    if a.abs() < 1e-9 {
        let m = r.iter().fold([0.0, 0.0], |s, p| [s[0] + p[0], s[1] + p[1]]);
        return ([m[0] / n as f64, m[1] / n as f64], 0.0);
    }
    ([cx / (3.0 * a), cz / (3.0 * a)], (a / 2.0).abs())
}

/// The sample points of a footprint: a grid inside it and its outline.
pub fn samples(outer: &[P2], holes: &[Vec<P2>]) -> Vec<(P2, f64)> {
    let (lo, hi) = bbox(outer);
    let mut out = Vec::new();
    let ok = |p: P2| inside(outer, p) && !holes.iter().any(|h| inside(h, p));
    let mut z = lo[1] + STEP_M / 2.0;
    while z < hi[1] {
        let mut x = lo[0] + STEP_M / 2.0;
        while x < hi[0] {
            if ok([x, z]) {
                out.push(([x, z], STEP_M * STEP_M));
            }
            x += STEP_M;
        }
        z += STEP_M;
    }
    for ring in std::iter::once(outer).chain(holes.iter().map(Vec::as_slice)) {
        let n = ring.len();
        for i in 0..n {
            let (a, b) = (ring[i], ring[(i + 1) % n]);
            let k = (dist(a, b) / EDGE_STEP_M).ceil().max(1.0) as usize;
            for j in 0..k {
                let t = j as f64 / k as f64;
                out.push(([a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t], 0.0));
            }
        }
    }
    out
}

/// The 1 m rule's numbers from the strip samples of one building.
fn rule_facts(
    s: &Surfaces,
    strip_samples: &[(u32, usize, f64, f64, f64)],
    sw_samples: &[(u32, f64)],
) -> RuleFacts {
    let mut r = RuleFacts::default();
    // Samples of the building's deepest strip.
    let deepest = strip_samples
        .iter()
        .max_by(|a, b| a.2.total_cmp(&b.2))
        .map(|x| x.0);
    if let Some(ds) = deepest {
        let mine: Vec<_> = strip_samples.iter().filter(|x| x.0 == ds).collect();
        let st = &s.strips[ds as usize];
        let w = st.width_m;
        // The building stands on the side most of it lies on; how far it
        // reaches in from that side's edge: a sample on the other half is
        // `w − depth` from this side's edge.
        let on = |side: usize| mine.iter().filter(|x| x.1 == side).count();
        r.side = usize::from(on(1) > on(0));
        let reach = |x: &(u32, usize, f64, f64, f64)| if x.1 == r.side { x.2 } else { w - x.2 };
        r.intrusion_m = mine.iter().map(|x| reach(x)).fold(0.0, f64::max);
        let (lo, hi) = mine
            .iter()
            .fold((f64::MAX, f64::MIN), |(l, h), x| (l.min(x.4), h.max(x.4)));
        r.along_m = hi - lo + STEP_M;
        r.strip_area_m2 = mine.iter().map(|x| x.3).sum();
        let at = mine.iter().find(|x| x.1 == r.side).map_or(lo, |x| x.4);
        r.sidewalk_there = st.dress.kerb_at(r.side, at as f32).0 > 0.0;
        // Cut back to the drawn edge: everything on the carriageway.
        r.cut_edge_m2 = r.strip_area_m2;
        // Cut back to the 1 m carriageway: what reaches in beyond w − 1 m.
        let give = (w - MIN_CARRIAGEWAY_M).max(0.0);
        r.cut_1m_depth_m = (r.intrusion_m - give).max(0.0);
        r.cut_1m_m2 = mine.iter().filter(|x| reach(x) > give).map(|x| x.3).sum();
    } else if let Some(&(sw, _)) = sw_samples.first() {
        let mine: Vec<f64> = sw_samples
            .iter()
            .filter(|x| x.0 == sw)
            .map(|x| x.1)
            .collect();
        let (lo, hi) = mine
            .iter()
            .fold((f64::MAX, f64::MIN), |(l, h), a| (l.min(*a), h.max(*a)));
        r.along_m = hi - lo + STEP_M;
        r.sidewalk_there = true;
    }
    r
}

/// Measures one building (drawn: its outline, or its covering parts).
pub fn measure_building(
    s: &Surfaces,
    b: &Building,
    osm: Option<&OsmFacts>,
    proj: &ocw_world::geo::Projection,
    tile: TileKey,
    index: usize,
) -> (Option<Found>, bool) {
    if b.outline.len() < 3 {
        return (None, false);
    }
    let outer = ring64(&b.outline);
    let holes: Vec<Vec<P2>> = b.holes.iter().map(|h| ring64(h)).collect();
    let (lo, hi) = bbox(&outer);
    let r = s.reach();
    if !s.near([lo[0] - r, lo[1] - r], [hi[0] + r, hi[1] + r]) {
        return (None, false);
    }
    let (c, area) = centroid(&outer);
    let ob = osm.and_then(|o| o.matching(c, area));
    let layer_tag = ob.map_or(0, |o| o.layer());
    let underground = ob.is_some_and(|o| o.tag("location") == Some("underground")) || layer_tag < 0;
    let parts: Vec<(Vec<P2>, bool)> = b
        .parts
        .list
        .iter()
        .map(|p| {
            (
                ring64(&p.outline),
                p.tags.min_height_m.unwrap_or(0.0) > 0.0
                    || p.tags.building_use == Some(BuildingUse::Canopy),
            )
        })
        .collect();
    let mut depth = 0.0f64;
    let mut surf = None;
    let mut strip_hit: Option<u32> = None;
    let mut overlap = 0.0;
    let (mut sw_depth, mut sw_area, mut sw_strip) = (0.0f64, 0.0, None);
    let mut excluded = 0.0;
    let mut any_excluded = false;
    let mut all_raised = true;
    // Carriageway-strip samples: (strip, side, depth, area, along).
    let mut strip_samples: Vec<(u32, usize, f64, f64, f64)> = Vec::new();
    // Sidewalk samples: (strip, along).
    let mut sw_samples: Vec<(u32, f64)> = Vec::new();
    // Roads are matched to the building's layer (0 unless tagged).
    let layer = if underground {
        layer_tag.min(-1)
    } else {
        layer_tag
    };
    let road_layer = if underground || layer_tag != 0 {
        0
    } else {
        layer
    };
    for (p, w) in samples(&outer, &holes) {
        let raised = if b.parts.cover {
            let inp: Vec<bool> = parts
                .iter()
                .filter(|(r, _)| inside(r, p))
                .map(|(_, up)| *up)
                .collect();
            if inp.is_empty() && w > 0.0 {
                continue; // not drawn there
            }
            !inp.is_empty() && inp.iter().all(|u| *u)
        } else {
            false
        };
        let h = s.at(p, road_layer);
        if h.excluded {
            excluded += w;
            any_excluded = true;
        }
        if let Some(sh) = h.strip_hit
            && sh.depth > MIN_DEPTH_M
        {
            strip_samples.push((sh.strip, sh.side, sh.depth, w, sh.along));
        }
        if let Some((_, st)) = h.sidewalk
            && h.road.is_none()
        {
            sw_samples.push((st, h.sw_along));
        }
        if let Some((d, k, st)) = h.road
            && d > MIN_DEPTH_M
        {
            overlap += w;
            all_raised &= raised;
            if d > depth {
                depth = d;
                surf = Some(k);
                strip_hit = st;
            }
        } else if let Some((d, st)) = h.sidewalk
            && d > MIN_DEPTH_M
        {
            sw_area += w;
            all_raised &= raised;
            if d > sw_depth {
                sw_depth = d;
                sw_strip = Some(st);
            }
        }
    }
    if surf.is_none() && sw_strip.is_none() {
        return (None, any_excluded);
    }
    let class = if underground {
        BuildingClass::Underground
    } else if layer_tag > 0 {
        BuildingClass::Layer
    } else if b.tags.building_use == Some(BuildingUse::Canopy) {
        BuildingClass::Canopy
    } else if b.tags.min_height_m.unwrap_or(0.0) > 0.0 {
        BuildingClass::Raised
    } else if !parts.is_empty() && all_raised {
        BuildingClass::PartsRaised
    } else if osm.and_then(|o| o.passage_through(&outer)).is_some() {
        BuildingClass::Passage
    } else {
        BuildingClass::Ordinary
    };
    let passage_way = osm.and_then(|o| o.passage_through(&outer));
    let (surface, strip, d) = match surf {
        Some(k) => (k, strip_hit, depth),
        None => (SurfaceKind::Sidewalk, sw_strip, sw_depth),
    };
    let st = strip.map(|i| &s.strips[i as usize]);
    let (lat, lon) = proj.unproject(c);
    let rule = rule_facts(s, &strip_samples, &sw_samples);
    let osm_building = ob.and_then(|o| o.tag("building"));
    let osm_canopy = matches!(osm_building, Some("roof" | "canopy" | "carport"));
    let canopy = if !underground && (class.raisable() || osm_canopy) {
        let over = if passage_way.is_some() {
            Over::Passage
        } else if s.centreline_through(&outer, road_layer) {
            Over::Centreline
        } else {
            Over::Beside
        };
        let (belongs, belongs_id) = osm
            .map(|o| o.pois.belongs(&outer))
            .unwrap_or((Belongs::Nothing, None));
        Some(CanopyFacts {
            kind: canopy_kind(class, osm_building, passage_way.is_some()).to_string(),
            over,
            belongs,
            belongs_id,
        })
    } else {
        None
    };
    let clear = st.map(|st| {
        if surface == SurfaceKind::Sidewalk {
            st.width_m
        } else {
            st.width_m - 2.0 * d
        }
    });
    (
        Some(Found {
            tile: [tile.x, tile.z],
            index,
            at: c,
            lat,
            lon,
            area_m2: area,
            depth_m: if surf.is_some() { depth } else { 0.0 },
            overlap_m2: overlap,
            sidewalk_depth_m: sw_depth,
            sidewalk_m2: sw_area,
            surface,
            class,
            road_class: st.map(|s| format!("{:?}", s.class).to_lowercase()),
            width_m: st.map(|s| s.width_m),
            width_source: st.map(|s| s.width_source),
            osm_road: st.map(|s| s.osm_way).filter(|w| *w != 0),
            clear_width_m: clear,
            min_width_m: st.map(|s| min_width_m(s.class, s.oneway)),
            place: None,
            osm_id: ob.map(|o| o.id),
            osm_tags: ob.map(|o| o.tags.clone()).unwrap_or_default(),
            passage_way,
            height_m: f64::from(b.eave_y - b.base_y),
            base_y: f64::from(b.base_y),
            excluded_m2: excluded,
            rule,
            canopy,
        }),
        any_excluded,
    )
}

/// Measures every building of `pkg`.
pub fn measure_package(pkg: &WorldPackage, osm: Option<&OsmFacts>) -> Measure {
    let s = package_surfaces(pkg, osm);
    let proj = pkg.projection();
    let mut m = Measure::default();
    let Some(bs) = pkg.buildings.as_ref() else {
        return m;
    };
    let list: Vec<(TileKey, usize, &Building)> = bs
        .iter()
        .flat_map(|(k, v)| v.iter().enumerate().map(move |(i, b)| (*k, i, b)))
        .collect();
    m.buildings = list.len();
    let results: Vec<(Option<Found>, bool, bool)> =
        crate::par::map(&list, crate::par::threads(), |(k, i, b)| {
            let (f, ex) = measure_building(&s, b, osm, &proj, *k, *i);
            let matched = osm.is_some_and(|o| {
                let (c, a) = centroid(&ring64(&b.outline));
                b.outline.len() >= 3 && o.matching(c, a).is_some()
            });
            (f, ex, matched)
        });
    for (f, ex, matched) in results {
        m.matched_osm += usize::from(matched);
        match f {
            Some(mut f) => {
                // The place index of the deepest junction hit.
                if f.surface.is_junction() {
                    f.place = s
                        .polys
                        .iter()
                        .position(|p| p.place.is_some() && inside(&p.outer[0], f.at))
                        .and_then(|i| s.polys[i].place);
                }
                m.found.push(f)
            }
            None if ex => m.only_excluded += 1,
            None => {}
        }
    }
    m
}

/// Projected footprint facts from OSM `building` areas and `building:part`
/// areas (parts are matched like buildings).
pub fn osm_buildings(fps: &[crate::buildings::Footprint]) -> Vec<OsmBuilding> {
    fps.iter()
        .map(|fp| {
            let simple = crate::buildings::simplify(&fp.outer);
            let (c, a) = centroid(if simple.len() >= 3 {
                &simple
            } else {
                &fp.outer
            });
            let mut tags: Vec<(String, String)> = fp
                .tags
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect();
            tags.sort();
            OsmBuilding {
                id: fp.id,
                tags,
                area_m2: a,
                centroid: c,
            }
        })
        .collect()
}

/// The road facts of the extract's highways and the passage segments.
pub fn osm_roads(
    osm: &crate::osm::OsmData,
    proj: &ocw_world::geo::Projection,
) -> (HashMap<i64, RoadFacts>, Vec<Passage>) {
    let mut roads = HashMap::new();
    let mut passages = Vec::new();
    for w in &osm.ways {
        let tunnel = w.tag("tunnel");
        let passage = tunnel == Some("building_passage")
            || matches!(w.tag("covered"), Some("yes" | "arcade"));
        if let Some(class) = crate::filter::rideable(w) {
            let tagged = (crate::filter::width_m(w, class) - class.default_width_m()).abs() > 1e-9
                || w.tag("width")
                    .and_then(|v| v.trim_end_matches(" m").trim().parse::<f64>().ok())
                    .is_some_and(|v| (1.0..=30.0).contains(&v));
            roads.insert(
                w.id,
                RoadFacts {
                    width_tag: tagged,
                    lanes_tag: w.tag("lanes").is_some(),
                    layer: w
                        .tag("layer")
                        .and_then(|v| v.trim().parse().ok())
                        .unwrap_or(0),
                    bored_tunnel: tunnel.is_some_and(|t| !matches!(t, "no" | "building_passage")),
                },
            );
        }
        if passage {
            let pts: Vec<P2> = w
                .nodes
                .iter()
                .filter_map(|n| osm.nodes.get(n))
                .map(|&(lat, lon)| proj.project(lat, lon))
                .collect();
            for s in pts.windows(2) {
                passages.push((s[0], s[1], w.id));
            }
        }
    }
    (roads, passages)
}

/// The area of a ring (m²).
pub fn area_m2(r: &[P2]) -> f64 {
    signed_area(r).abs() / 2.0
}

// ---- canopies: what they belong to ----

/// Radius (m) within which a fuel station, shop or amenity counts as the
/// canopy's.
pub const BELONGS_M: f64 = 30.0;

/// A point of interest: a tagged node, or a tagged way's ring.
#[derive(Debug, Clone)]
pub struct Poi {
    pub id: i64,
    pub node: bool,
    pub belongs: Belongs,
    /// One point (a node) or a ring (an area).
    pub shape: Vec<P2>,
}

/// The fuel stations, shops and amenities of an extract, on a grid.
#[derive(Debug, Default)]
pub struct Pois {
    pub list: Vec<Poi>,
    grid: HashMap<(i64, i64), Vec<u32>>,
}

const POI_CELL: f64 = 32.0;

/// Amenities that are everywhere and say nothing about a canopy.
fn boring_amenity(v: &str) -> bool {
    v.starts_with("parking")
        || matches!(
            v,
            "bench"
                | "waste_basket"
                | "bicycle_parking"
                | "recycling"
                | "post_box"
                | "drinking_water"
                | "waste_disposal"
                | "grit_bin"
                | "bicycle_repair_station"
        )
}

/// The class of a tag set, if it is a fuel station, shop or amenity.
pub fn poi_class<'a>(tag: impl Fn(&str) -> Option<&'a str>) -> Option<Belongs> {
    if tag("amenity") == Some("fuel") {
        return Some(Belongs::Fuel);
    }
    match tag("shop") {
        Some("supermarket") => return Some(Belongs::Supermarket),
        Some("no") | None => {}
        Some(_) => return Some(Belongs::Shop),
    }
    match tag("amenity") {
        Some(a) if !boring_amenity(a) => Some(Belongs::Amenity),
        _ => None,
    }
}

impl Pois {
    pub fn new(list: Vec<Poi>) -> Self {
        let mut grid: HashMap<(i64, i64), Vec<u32>> = HashMap::new();
        for (i, p) in list.iter().enumerate() {
            let (lo, hi) = bbox(&p.shape);
            for_cells(
                [lo[0] - BELONGS_M, lo[1] - BELONGS_M],
                [hi[0] + BELONGS_M, hi[1] + BELONGS_M],
                POI_CELL,
                |c| grid.entry(c).or_default().push(i as u32),
            );
        }
        Self { list, grid }
    }

    /// What the building `ring` belongs to: the best class among the POIs
    /// within [`BELONGS_M`] of it (on it counts, distance 0).
    pub fn belongs(&self, ring: &[P2]) -> (Belongs, Option<String>) {
        let (c, _) = centroid(ring);
        let mut best: Option<(Belongs, String)> = None;
        for i in self.grid.get(&cell(c, POI_CELL)).into_iter().flatten() {
            let poi = &self.list[*i as usize];
            if best.as_ref().is_some_and(|(b, _)| *b <= poi.belongs) {
                continue;
            }
            if shape_distance(ring, &poi.shape) <= BELONGS_M {
                best = Some((
                    poi.belongs,
                    format!("{}/{}", if poi.node { "node" } else { "way" }, poi.id),
                ));
            }
        }
        best.map_or((Belongs::Nothing, None), |(b, id)| (b, Some(id)))
    }
}

/// The distance between a building ring and a POI shape (a point or a
/// ring): 0 when one reaches into the other.
pub fn shape_distance(ring: &[P2], shape: &[P2]) -> f64 {
    let n = shape.len();
    let m = ring.len();
    if n == 0 || m == 0 {
        return f64::MAX;
    }
    if shape.iter().any(|p| inside(ring, *p)) || ring.iter().any(|p| inside(shape, *p)) {
        return 0.0;
    }
    let mut d = f64::MAX;
    for p in shape {
        for i in 0..m {
            d = d.min(seg(*p, ring[i], ring[(i + 1) % m]).0);
        }
    }
    if n > 1 {
        for p in ring {
            for i in 0..n {
                d = d.min(seg(*p, shape[i], shape[(i + 1) % n]).0);
            }
        }
    }
    d
}

/// Reads the fuel stations, shops and amenities (nodes and ways) of the
/// extracts, projected.
pub fn read_pois(
    pbf: &[std::path::PathBuf],
    proj: &ocw_world::geo::Projection,
) -> Result<Pois, String> {
    use crate::osm::par_elements;
    let mut list = Vec::new();
    for path in pbf {
        let ways = par_elements(path, |el, out| {
            if let osmpbf::Element::Way(w) = el
                && let Some(b) = poi_class(|k| w.tags().find(|(a, _)| *a == k).map(|(_, v)| v))
            {
                out.push((w.id(), b, w.refs().collect::<Vec<i64>>()));
            }
        })
        .map_err(|e| e.to_string())?;
        let needed: std::collections::HashSet<i64> =
            ways.iter().flat_map(|w| w.2.iter().copied()).collect();
        let nodes = par_elements(path, |el, out| match el {
            osmpbf::Element::Node(n) => {
                let b = poi_class(|k| n.tags().find(|(a, _)| *a == k).map(|(_, v)| v));
                if b.is_some() || needed.contains(&n.id()) {
                    out.push((n.id(), n.lat(), n.lon(), b));
                }
            }
            osmpbf::Element::DenseNode(n) => {
                let b = poi_class(|k| n.tags().find(|(a, _)| *a == k).map(|(_, v)| v));
                if b.is_some() || needed.contains(&n.id()) {
                    out.push((n.id(), n.lat(), n.lon(), b));
                }
            }
            _ => {}
        })
        .map_err(|e| e.to_string())?;
        let coords: HashMap<i64, (f64, f64)> = nodes.iter().map(|n| (n.0, (n.1, n.2))).collect();
        for (id, lat, lon, b) in &nodes {
            if let Some(b) = b {
                list.push(Poi {
                    id: *id,
                    node: true,
                    belongs: *b,
                    shape: vec![proj.project(*lat, *lon)],
                });
            }
        }
        for (id, b, refs) in ways {
            let mut shape: Vec<P2> = refs
                .iter()
                .filter_map(|r| coords.get(r))
                .map(|&(la, lo)| proj.project(la, lo))
                .collect();
            if shape.len() > 3 && shape.first() == shape.last() {
                shape.pop();
            }
            if !shape.is_empty() {
                list.push(Poi {
                    id,
                    node: false,
                    belongs: b,
                    shape,
                });
            }
        }
    }
    Ok(Pois::new(list))
}

// ---- the 1 m rule (spec 4.8.13) ----

/// The narrowest carriageway left beside a building (m).
pub const MIN_CARRIAGEWAY_M: f64 = 1.0;
/// The taper before and after the narrowed length (m, each end).
pub const TAPER_M: f64 = 5.0;
/// Less than this share of a footprint left: left out entirely.
pub const LEFT_OUT_BELOW: f64 = 0.30;

/// What the rule does with a building.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, serde::Serialize)]
pub enum Fix {
    /// `location=underground` / `layer<0`: not a house in the road.
    Underground,
    /// A canopy-like building OSM shows over the road: drawn raised.
    RaisedCanopy,
    /// The road narrowed beside it, at least 1 m left; kerb and sidewalk
    /// of that side dropped there.
    Narrowed,
    /// Only a sidewalk is under it: kerb and sidewalk dropped there.
    SidewalkDropped,
    /// On a junction surface: cut back.
    CutOnPlace,
    /// On a strip, 1 m of carriageway is not enough: cut back.
    CutOnStrip,
}

impl Fix {
    pub const ALL: [Fix; 6] = [
        Self::Underground,
        Self::RaisedCanopy,
        Self::Narrowed,
        Self::SidewalkDropped,
        Self::CutOnPlace,
        Self::CutOnStrip,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Self::Underground => "underground / layer<0 (not in the road)",
            Self::RaisedCanopy => "canopy / passage OSM shows over the road (raised)",
            Self::Narrowed => "road narrowed beside it (>= 1 m left), kerb+sidewalk dropped",
            Self::SidewalkDropped => "sidewalk-only: kerb+sidewalk dropped there",
            Self::CutOnPlace => "on a junction place: house cut back",
            Self::CutOnStrip => "on a strip, < 1 m would be left: house cut back",
        }
    }
}

/// The carriageway left when the road is narrowed from the building's side
/// to its wall.
pub fn remaining_width_m(width: f64, intrusion: f64) -> f64 {
    width - intrusion
}

/// The rule's decision for a measured building.
pub fn classify(f: &Found) -> Fix {
    if f.class == BuildingClass::Underground {
        return Fix::Underground;
    }
    if f.canopy.as_ref().is_some_and(|c| c.over.is_over()) {
        return Fix::RaisedCanopy;
    }
    if f.surface == SurfaceKind::Sidewalk {
        return Fix::SidewalkDropped;
    }
    if f.surface.is_junction() {
        return Fix::CutOnPlace;
    }
    let w = f.width_m.unwrap_or(0.0);
    if remaining_width_m(w, f.rule.intrusion_m) >= MIN_CARRIAGEWAY_M - 1e-9 {
        Fix::Narrowed
    } else {
        Fix::CutOnStrip
    }
}

/// The share of the footprint left after a cut of `cut_m2`.
pub fn share_left(area_m2: f64, cut_m2: f64) -> f64 {
    if area_m2 <= 0.0 {
        0.0
    } else {
        (1.0 - cut_m2 / area_m2).max(0.0)
    }
}

/// The OSM kind of a canopy-like building (`None`: an ordinary one).
pub fn canopy_kind(
    class: BuildingClass,
    osm_building: Option<&str>,
    passage: bool,
) -> &'static str {
    match osm_building {
        Some("roof") => "building=roof",
        Some("canopy") => "building=canopy",
        Some("carport") => "building=carport",
        _ if class == BuildingClass::Canopy => "building=roof/carport (unmatched)",
        _ if class == BuildingClass::Layer => "layer>0",
        _ if passage => "passage / covered way",
        _ if class == BuildingClass::Raised => "min_height raised",
        _ => "parts raised",
    }
}

/// A top-down plan (SVG) of one building and the drawn road around it:
/// sidewalks, carriageways, centre lines, junction surfaces. 60 x 60 m
/// around the building, 10 px per metre, north up (z grows downward).
pub fn plan_svg(s: &Surfaces, b: &Building, f: &Found, title: &str, what: &str) -> String {
    const HALF: f64 = 30.0;
    const PX: f64 = 10.0;
    let c = f.at;
    let xy = |p: P2| ((p[0] - c[0] + HALF) * PX, (p[1] - c[1] + HALF) * PX);
    let pts = |ring: &[P2]| -> String {
        ring.iter()
            .map(|p| {
                let (x, y) = xy(*p);
                format!("{x:.1},{y:.1}")
            })
            .collect::<Vec<_>>()
            .join(" ")
    };
    let size = 2.0 * HALF * PX;
    let mut o = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{size}\" height=\"{}\" viewBox=\"0 0 {size} {}\" font-family=\"sans-serif\" font-size=\"14\">\n<rect width=\"{size}\" height=\"{}\" fill=\"#e8e6df\"/>\n<clipPath id=\"c\"><rect width=\"{size}\" height=\"{size}\"/></clipPath>\n<g clip-path=\"url(#c)\">\n",
        size + 70.0,
        size + 70.0,
        size + 70.0
    );
    let (lo, hi) = ([c[0] - HALF, c[1] - HALF], [c[0] + HALF, c[1] + HALF]);
    let mut segs: Vec<StripSeg> = Vec::new();
    for_cells(lo, hi, CELL_M, |cell| {
        for &i in s.grid.get(&cell).map(|g| g.0.as_slice()).unwrap_or(&[]) {
            let sg = s.segs[i as usize];
            if !segs.iter().any(|x| x.a == sg.a && x.b == sg.b) {
                segs.push(sg);
            }
        }
    });
    // Layers: sidewalks, carriageways, centre lines.
    for pass in 0..3 {
        for sg in &segs {
            let st = &s.strips[sg.strip as usize];
            if st.off_ground {
                continue;
            }
            let (a, b2) = (xy(sg.a), xy(sg.b));
            let line = |w: f64, col: &str, dash: &str| {
                format!(
                    "<line x1=\"{:.1}\" y1=\"{:.1}\" x2=\"{:.1}\" y2=\"{:.1}\" stroke=\"{col}\" stroke-width=\"{:.1}\" {dash}/>\n",
                    a.0,
                    a.1,
                    b2.0,
                    b2.1,
                    w * PX
                )
            };
            match pass {
                0 => {
                    let sw = f64::from(st.dress.sidewalk_m[0].max(st.dress.sidewalk_m[1]));
                    if sw > 0.0 {
                        o += &line(st.width_m + 2.0 * sw, "#c9c4b4", "");
                    }
                }
                1 => o += &line(st.width_m, "#6f7378", ""),
                _ => o += &line(0.12, "#f2f2f2", "stroke-dasharray=\"20 20\""),
            }
        }
    }
    for pl in &s.polys {
        if pl.at[0] < lo[0] - 40.0
            || pl.at[0] > hi[0] + 40.0
            || pl.at[1] < lo[1] - 40.0
            || pl.at[1] > hi[1] + 40.0
        {
            continue;
        }
        for r in &pl.outer {
            o += &format!(
                "<polygon points=\"{}\" fill=\"#5c6065\" opacity=\"0.9\"/>\n",
                pts(r)
            );
        }
    }
    let outer = ring64(&b.outline);
    let fill = if f.canopy.as_ref().is_some_and(|k| k.over.is_over()) {
        "#d9822b"
    } else {
        "#c0392b"
    };
    o += &format!(
        "<polygon points=\"{}\" fill=\"{fill}\" fill-opacity=\"0.55\" stroke=\"{fill}\" stroke-width=\"2\"/>\n</g>\n",
        pts(&outer)
    );
    let y = size + 20.0;
    o += &format!(
        "<text x=\"8\" y=\"{y}\" font-weight=\"bold\">{}</text>\n",
        esc(title)
    );
    o += &format!(
        "<text x=\"8\" y=\"{}\" font-size=\"12\">{}</text>\n",
        y + 20.0,
        esc(&format!(
            "osm {} | road {} {:.1} m, building {:.1} m deep, {:.0} m long, {:.0} m2",
            f.osm_id.map_or("-".to_string(), |i| i.to_string()),
            f.road_class.as_deref().unwrap_or("-"),
            f.width_m.unwrap_or(0.0),
            f.depth_m,
            f.rule.along_m,
            f.area_m2
        ))
    );
    o += &format!(
        "<text x=\"8\" y=\"{}\" font-size=\"12\">{}</text>\n",
        y + 38.0,
        esc(what)
    );
    o += &format!(
        "<text x=\"{}\" y=\"20\" font-size=\"11\" fill=\"#333\">10 m</text><line x1=\"{}\" y1=\"26\" x2=\"{}\" y2=\"26\" stroke=\"#333\" stroke-width=\"3\"/>\n</svg>\n",
        size - 60.0,
        size - 110.0,
        size - 10.0
    );
    o
}

fn esc(t: &str) -> String {
    t.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strip(class: RoadClass, width: f64, sidewalk: f32) -> StripInfo {
        let mut dress = RoadDress::of_class(class, width as f32);
        dress.sidewalk_m = [sidewalk, sidewalk];
        dress.junction_m = [0.0, 0.0];
        StripInfo {
            class,
            width_m: width,
            dress,
            edge: Some(0),
            osm_way: 7,
            oneway: false,
            width_source: WidthSource::Default,
            layer: 0,
            off_ground: false,
        }
    }

    fn rect(x0: f64, z0: f64, x1: f64, z1: f64) -> Vec<P2> {
        vec![[x0, z0], [x1, z0], [x1, z1], [x0, z1]]
    }

    fn one_road(sidewalk: f32) -> Surfaces {
        // A 6 m road along x at z = 0, from x = −50 to 50.
        Surfaces::new(
            vec![strip(RoadClass::Tertiary, 6.0, sidewalk)],
            vec![(0, vec![[-50.0, 0.0], [50.0, 0.0]])],
            vec![],
        )
    }

    #[test]
    fn depth_is_measured_from_the_carriageway_edge() {
        let s = one_road(0.0);
        let h = s.at([0.0, 2.0], 0);
        let (d, k, _) = h.road.unwrap();
        assert!((d - 1.0).abs() < 1e-9);
        assert_eq!(k, SurfaceKind::Road);
        assert!(s.at([0.0, 3.5], 0).road.is_none());
    }

    #[test]
    fn a_sidewalk_band_lies_beside_the_carriageway_on_both_sides() {
        let s = one_road(2.0);
        for z in [-4.0, 4.0] {
            let h = s.at([0.0, z], 0);
            assert!(h.road.is_none());
            let (d, _) = h.sidewalk.unwrap();
            assert!((d - 1.0).abs() < 1e-9, "{z}: {d}");
        }
        assert!(s.at([0.0, 5.5], 0).sidewalk.is_none());
    }

    #[test]
    fn a_bridge_or_another_layer_is_left_out() {
        let mut st = strip(RoadClass::Primary, 7.5, 0.0);
        st.off_ground = true;
        let s = Surfaces::new(vec![st], vec![(0, vec![[-50.0, 0.0], [50.0, 0.0]])], vec![]);
        let h = s.at([0.0, 0.0], 0);
        assert!(h.road.is_none() && h.excluded);
        let mut st = strip(RoadClass::Primary, 7.5, 0.0);
        st.layer = 1;
        let s = Surfaces::new(vec![st], vec![(0, vec![[-50.0, 0.0], [50.0, 0.0]])], vec![]);
        assert!(s.at([0.0, 0.0], 0).road.is_none());
        assert!(s.at([0.0, 0.0], 1).road.is_some());
    }

    #[test]
    fn a_place_measures_depth_from_its_sides_not_its_mouths() {
        // A 20 × 20 place; its west edge is a mouth row.
        let ring = rect(0.0, 0.0, 20.0, 20.0);
        let tags = vec![
            Some(PieceTag::Side(0)),
            Some(PieceTag::Fillet),
            Some(PieceTag::Side(1)),
            Some(PieceTag::Mouth(0)),
        ];
        let s = Surfaces::new(
            vec![],
            vec![],
            vec![PolySurface {
                place: Some(0),
                at: [10.0, 10.0],
                outer: vec![ring],
                tags: vec![tags],
                holes: vec![],
                lo: [0.0; 2],
                hi: [0.0; 2],
            }],
        );
        // 1 m from the mouth (x = 0), 10 m from the sides: 10 m deep.
        let (d, _, _) = s.at([1.0, 10.0], 0).road.unwrap();
        assert!((d - 10.0).abs() < 1e-9, "{d}");
        // Near the east edge (a fillet).
        let (d, k, _) = s.at([19.5, 10.0], 0).road.unwrap();
        assert!((d - 0.5).abs() < 1e-9);
        assert_eq!(k, SurfaceKind::PlaceFillet);
        let (_, k, _) = s.at([10.0, 0.5], 0).road.unwrap();
        assert_eq!(k, SurfaceKind::PlaceSide);
    }

    #[test]
    fn a_house_reaching_into_the_road_is_found_with_its_depth_and_area() {
        use ocw_world::buildings::{BuildingKind, Roof};
        let s = one_road(0.0);
        // House from z = 2 to 12: 1 m into the 3 m half width, 10 m long.
        let outline: Vec<[f32; 2]> = rect(0.0, 2.0, 10.0, 12.0)
            .iter()
            .map(|p| [p[0] as f32, p[1] as f32])
            .collect();
        let b = Building {
            kind: BuildingKind::House,
            outline,
            holes: vec![],
            base_y: 0.0,
            eave_y: 6.0,
            roof: Roof::Flat,
            tags: Default::default(),
            parts: Default::default(),
        };
        let proj = ocw_world::geo::Projection::local(28.3, -16.5);
        let (f, _) = measure_building(&s, &b, None, &proj, TileKey { x: 0, z: 0 }, 0);
        let f = f.unwrap();
        assert!((f.depth_m - 1.0).abs() < 0.01, "{}", f.depth_m);
        assert!((f.overlap_m2 - 10.0).abs() < 0.6, "{}", f.overlap_m2);
        assert_eq!(f.surface, SurfaceKind::Road);
        assert_eq!(f.class, BuildingClass::Ordinary);
        assert!((f.clear_width_m.unwrap() - 4.0).abs() < 0.02);
        assert_eq!(depth_bucket(f.depth_m), 2);
        // A canopy at the same place is classed as one.
        let mut c = b.clone();
        c.tags.building_use = Some(BuildingUse::Canopy);
        let (f, _) = measure_building(&s, &c, None, &proj, TileKey { x: 0, z: 0 }, 0);
        assert_eq!(f.unwrap().class, BuildingClass::Canopy);
        // Off the road: nothing.
        let mut far = b.clone();
        for p in &mut far.outline {
            p[1] += 5.0;
        }
        assert!(
            measure_building(&s, &far, None, &proj, TileKey { x: 0, z: 0 }, 0)
                .0
                .is_none()
        );
    }

    #[test]
    fn a_passage_way_under_a_building_is_found() {
        let o = OsmFacts::new(HashMap::new(), vec![], vec![([-5.0, 5.0], [15.0, 5.0], 42)]);
        assert_eq!(o.passage_through(&rect(0.0, 0.0, 10.0, 10.0)), Some(42));
        assert_eq!(o.passage_through(&rect(0.0, 20.0, 10.0, 30.0)), None);
    }

    #[test]
    fn the_minimum_width_is_one_lane_each_way() {
        assert_eq!(min_width_m(RoadClass::Residential, false), 5.5);
        assert_eq!(min_width_m(RoadClass::Residential, true), 3.0);
        assert_eq!(min_width_m(RoadClass::Path, false), 1.5);
    }

    fn house(z0: f64, z1: f64) -> Building {
        use ocw_world::buildings::{BuildingKind, Roof};
        let outline: Vec<[f32; 2]> = rect(0.0, z0, 10.0, z1)
            .iter()
            .map(|p| [p[0] as f32, p[1] as f32])
            .collect();
        Building {
            kind: BuildingKind::House,
            outline,
            holes: vec![],
            base_y: 0.0,
            eave_y: 6.0,
            roof: Roof::Flat,
            tags: Default::default(),
            parts: Default::default(),
        }
    }

    fn fix_of(s: &Surfaces, b: &Building) -> (Fix, Found) {
        let proj = ocw_world::geo::Projection::local(28.3, -16.5);
        let f = measure_building(s, b, None, &proj, TileKey { x: 0, z: 0 }, 0)
            .0
            .unwrap();
        (classify(&f), f)
    }

    #[test]
    fn a_house_one_metre_into_a_road_narrows_it_beside_the_house() {
        let s = one_road(0.0);
        let (fix, f) = fix_of(&s, &house(2.0, 12.0));
        assert_eq!(fix, Fix::Narrowed);
        // 1 m on one side only: 6 m -> 5 m, over the house's 10 m.
        let rem = remaining_width_m(6.0, f.rule.intrusion_m);
        assert!((rem - 5.0).abs() < 0.02, "{rem}");
        assert!((f.rule.along_m - 10.0).abs() < 1.0, "{}", f.rule.along_m);
    }

    #[test]
    fn a_house_in_the_middle_of_the_road_is_cut_back_not_narrowed() {
        let s = one_road(0.0);
        let (fix, f) = fix_of(&s, &house(-3.2, 12.0));
        assert_eq!(fix, Fix::CutOnStrip);
        assert!(remaining_width_m(6.0, f.rule.intrusion_m) < MIN_CARRIAGEWAY_M);
        // Cut to the drawn edge takes the carriageway part of it; to the
        // 1 m carriageway less than that, never more.
        assert!(f.rule.cut_edge_m2 > 0.0);
        assert!(f.rule.cut_1m_m2 <= f.rule.cut_edge_m2 + 1e-9);
        assert!(f.rule.cut_1m_depth_m > 0.0);
    }

    #[test]
    fn the_carriageway_may_shrink_to_exactly_one_metre() {
        // 6 m road, a wall 5 m in from the edge: 1 m left.
        assert!(remaining_width_m(6.0, 5.0) >= MIN_CARRIAGEWAY_M);
        assert!(remaining_width_m(6.0, 5.1) < MIN_CARRIAGEWAY_M);
    }

    #[test]
    fn a_house_on_a_sidewalk_only_drops_kerb_and_sidewalk() {
        let s = one_road(2.0);
        let (fix, f) = fix_of(&s, &house(3.5, 10.0));
        assert_eq!(fix, Fix::SidewalkDropped);
        assert!((f.rule.along_m - 10.0).abs() < 1.0, "{}", f.rule.along_m);
    }

    #[test]
    fn a_canopy_is_raised_only_where_the_road_runs_under_it() {
        let s = one_road(0.0);
        let mut over = house(-3.2, 12.0);
        over.tags.building_use = Some(BuildingUse::Canopy);
        let (fix, f) = fix_of(&s, &over);
        assert_eq!(fix, Fix::RaisedCanopy);
        assert_eq!(f.canopy.as_ref().unwrap().over, Over::Centreline);
        // The same canopy only touching the drawn width is an ordinary
        // building: the road is narrowed beside it.
        let mut beside = house(2.0, 12.0);
        beside.tags.building_use = Some(BuildingUse::Canopy);
        let (fix, f) = fix_of(&s, &beside);
        assert_eq!(f.canopy.as_ref().unwrap().over, Over::Beside);
        assert_eq!(fix, Fix::Narrowed);
    }

    #[test]
    fn a_building_on_a_place_is_cut_back() {
        let ring = rect(0.0, 0.0, 20.0, 20.0);
        let s = Surfaces::new(
            vec![],
            vec![],
            vec![PolySurface {
                place: Some(0),
                at: [10.0, 10.0],
                outer: vec![ring],
                tags: vec![vec![Some(PieceTag::Side(0)); 4]],
                holes: vec![],
                lo: [0.0; 2],
                hi: [0.0; 2],
            }],
        );
        let (fix, _) = fix_of(&s, &house(15.0, 25.0));
        assert_eq!(fix, Fix::CutOnPlace);
    }

    #[test]
    fn the_share_left_after_a_cut() {
        assert!((share_left(100.0, 60.0) - 0.4).abs() < 1e-9);
        assert!(share_left(100.0, 75.0) < LEFT_OUT_BELOW);
        assert_eq!(share_left(100.0, 150.0), 0.0);
    }

    #[test]
    fn a_canopy_belongs_to_the_best_class_within_30_m() {
        let pois = Pois::new(vec![
            Poi {
                id: 1,
                node: true,
                belongs: Belongs::Shop,
                shape: vec![[25.0, 5.0]],
            },
            Poi {
                id: 2,
                node: false,
                belongs: Belongs::Fuel,
                shape: rect(30.0, 0.0, 40.0, 10.0),
            },
            Poi {
                id: 3,
                node: true,
                belongs: Belongs::Fuel,
                shape: vec![[200.0, 5.0]],
            },
        ]);
        let canopy = rect(0.0, 0.0, 10.0, 10.0);
        // The shop is 15 m away, the fuel area 20 m: fuel wins.
        let (b, id) = pois.belongs(&canopy);
        assert_eq!(b, Belongs::Fuel);
        assert_eq!(id.as_deref(), Some("way/2"));
        // Beyond 30 m: nothing.
        assert_eq!(
            pois.belongs(&rect(100.0, 0.0, 110.0, 10.0)).0,
            Belongs::Nothing
        );
        // On it: a node inside the ring is at distance 0.
        assert_eq!(shape_distance(&canopy, &[[5.0, 5.0]]), 0.0);
    }

    #[test]
    fn poi_classes_come_from_the_tags() {
        let t = |k: &'static str, v: &'static str| move |q: &str| (q == k).then_some(v);
        assert_eq!(poi_class(t("amenity", "fuel")), Some(Belongs::Fuel));
        assert_eq!(
            poi_class(t("shop", "supermarket")),
            Some(Belongs::Supermarket)
        );
        assert_eq!(poi_class(t("shop", "bakery")), Some(Belongs::Shop));
        assert_eq!(poi_class(t("amenity", "cafe")), Some(Belongs::Amenity));
        assert_eq!(poi_class(t("amenity", "parking")), None);
        assert_eq!(poi_class(t("highway", "bus_stop")), None);
    }

    #[test]
    fn a_canopy_kind_follows_the_osm_tag() {
        assert_eq!(
            canopy_kind(BuildingClass::Layer, Some("roof"), false),
            "building=roof"
        );
        assert_eq!(
            canopy_kind(BuildingClass::Ordinary, Some("canopy"), false),
            "building=canopy"
        );
        assert_eq!(
            canopy_kind(BuildingClass::Layer, Some("yes"), false),
            "layer>0"
        );
        assert_eq!(
            canopy_kind(BuildingClass::Passage, None, true),
            "passage / covered way"
        );
    }
}
