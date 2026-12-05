//! The area index from OSM's administrative boundaries (spec 4.7.4, R-1):
//! `world-builder areas-index`.
//!
//! [`BoundaryData`] reads the `boundary=administrative` relations (and
//! `place=island` multipolygons, Spain's island level) from PBF extracts
//! and OSM XML files (e.g. a relation's `…/relation/ID/full` from the OSM
//! API where an extract cuts a large boundary), joined by id. Their member
//! ways are assembled into rings ([`BoundaryData::boundaries`]); a relation
//! whose rings do not close (cut by its extract) is reported, never guessed.
//!
//! [`build_index`] then measures every boundary of the countries and levels
//! of the level table ([`AreaLevels`]) against the built worlds:
//!
//! - the boundary is projected into each world's local metres and clipped
//!   to its tiles (Sutherland–Hodgman against axis-aligned rectangles, by
//!   halving the tile range, so a 300,000-point border costs little);
//! - a tile belongs to the area when the area touches the tile's **built**
//!   part (inside the world's region box, and its rings where it has them,
//!   measured by sampling at 25 m) by more than [`TOUCH_M2`];
//! - the built area is the sum of those parts; the area's own size is its
//!   spherical area; the share is their ratio;
//! - the margin is every further tile of the world within `margin_m` of the
//!   area;
//! - the outline is simplified (Douglas–Peucker, 100 m) for the globe.
//!
//! Parents follow the level table: each area's parent is the nearest built
//! area of a higher level of its country whose boundary holds the area's
//! interior point (a level a parent does not have is skipped).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

use ocw_world::area_index::{
    AREA_INDEX_FORMAT, Area, AreaIndex, AreaLevels, AreaTiles, IndexedWorld, Polygon, ReadyRegion,
    TileRuns,
};
use ocw_world::geo::Projection;
use ocw_world::manifest::{Attribution, Bounds};
use ocw_world::region::PackageRegion;

use crate::areas::{Relation, Role, assemble};
use crate::osm::{OsmError, Tags, par_elements, parse_osm_xml_raw};

/// A tile is in an area when they share more than this (m²): borders that
/// run along a tile edge leave numerical slivers.
pub const TOUCH_M2: f64 = 100.0;
/// Mean earth radius (m), for spherical areas.
const R_M: f64 = 6_371_008.8;
/// Douglas–Peucker tolerance of the rings used for measuring (m).
const MEASURE_TOLERANCE_M: f64 = 5.0;
/// Sampling step inside tiles a region's ring crosses (m).
const REGION_SAMPLE_M: f64 = 25.0;

/// Tags kept on boundary relations.
const KEPT_TAGS: [&str; 10] = [
    "type",
    "boundary",
    "admin_level",
    "place",
    "name",
    "name:en",
    "ISO3166-1",
    "ISO3166-1:alpha2",
    "ISO3166-2",
    "int_name",
];

fn wanted(tags: &Tags) -> bool {
    let t = tags.get("type").map(String::as_str);
    if !matches!(t, Some("boundary" | "multipolygon")) {
        return false;
    }
    (tags.get("boundary").is_some_and(|b| b == "administrative")
        && tags.contains_key("admin_level"))
        || tags.get("place").is_some_and(|p| p == "island")
}

fn keep_tags<'a>(tags: impl Iterator<Item = (&'a str, &'a str)>) -> Tags {
    tags.filter(|(k, _)| KEPT_TAGS.contains(k))
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

/// Boundary relations with their member ways and nodes.
#[derive(Debug, Clone, Default)]
pub struct BoundaryData {
    pub nodes: HashMap<i64, (f64, f64)>,
    pub ways: HashMap<i64, Vec<i64>>,
    pub relations: BTreeMap<i64, Relation>,
}

/// An assembled boundary: rings in (lat, lon), without the closing point.
#[derive(Debug, Clone, PartialEq)]
pub struct Boundary {
    pub relation: i64,
    pub tags: Tags,
    pub outer: Vec<Vec<(f64, f64)>>,
    pub holes: Vec<Vec<(f64, f64)>>,
}

impl Boundary {
    pub fn tag(&self, k: &str) -> Option<&str> {
        self.tags.get(k).map(String::as_str)
    }

    pub fn name(&self) -> &str {
        self.tag("name").unwrap_or("?")
    }

    pub fn admin_level(&self) -> Option<u8> {
        if self.tag("boundary") != Some("administrative") {
            return None;
        }
        self.tag("admin_level")?.trim().parse().ok()
    }

    /// Even-odd over all rings.
    pub fn contains(&self, p: (f64, f64)) -> bool {
        self.outer
            .iter()
            .chain(&self.holes)
            .filter(|r| ocw_world::region::in_ring(r, p))
            .count()
            % 2
            == 1
    }

    /// (south, west, north, east).
    pub fn bbox(&self) -> [f64; 4] {
        let mut b = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
        for &(lat, lon) in self.outer.iter().flatten() {
            b[0] = b[0].min(lat);
            b[1] = b[1].min(lon);
            b[2] = b[2].max(lat);
            b[3] = b[3].max(lon);
        }
        b
    }

    /// Spherical area, m².
    pub fn area_m2(&self) -> f64 {
        let s = |rings: &[Vec<(f64, f64)>]| rings.iter().map(|r| spherical_area_m2(r)).sum::<f64>();
        (s(&self.outer) - s(&self.holes)).max(0.0)
    }

    /// A point inside: the middle of the widest stretch of a scan line
    /// across the largest outer ring that is not in a hole.
    pub fn interior_point(&self) -> Option<(f64, f64)> {
        let ring = self
            .outer
            .iter()
            .max_by(|a, b| spherical_area_m2(a).total_cmp(&spherical_area_m2(b)))?;
        let (s, n) = ring
            .iter()
            .fold((f64::MAX, f64::MIN), |(s, n), p| (s.min(p.0), n.max(p.0)));
        for f in [0.5, 0.37, 0.63, 0.25, 0.75, 0.13, 0.87] {
            // Off any vertex latitude by a hair.
            let lat = s + (n - s) * f + 1.234_567e-9;
            let mut xs: Vec<f64> = Vec::new();
            let k = ring.len();
            for i in 0..k {
                let (a, b) = (ring[i], ring[(i + 1) % k]);
                if (a.0 > lat) != (b.0 > lat) {
                    xs.push(a.1 + (lat - a.0) / (b.0 - a.0) * (b.1 - a.1));
                }
            }
            xs.sort_by(f64::total_cmp);
            let mut best: Option<(f64, f64)> = None;
            for &[a, b] in xs.as_chunks::<2>().0 {
                let w = b - a;
                let p = (lat, (a + b) / 2.0);
                if best.is_none_or(|(bw, _)| w > bw) && self.contains(p) {
                    best = Some((w, p.1));
                }
            }
            if let Some((_, lon)) = best {
                return Some((lat, lon));
            }
        }
        None
    }
}

/// A relation that could not be assembled.
#[derive(Debug, Clone, PartialEq)]
pub struct Incomplete {
    pub relation: i64,
    pub tags: Tags,
    pub name: String,
    pub admin_level: String,
    pub missing_ways: usize,
    pub open_chains: usize,
    /// (south, west, north, east) of the nodes that are there.
    pub bbox: Option<[f64; 4]>,
    /// Up to 64 of those nodes, spread over them.
    pub sample: Vec<(f64, f64)>,
}

impl Incomplete {
    /// Worth fetching whole for an index of `levels` over the worlds in
    /// `boxes` ((south, west, north, east)): a listed country's border, or
    /// a boundary of a listed level near a world whose nodes lie mostly
    /// inside one of the listed countries' complete borders in `countries`
    /// (not of another country by its ISO 3166-2 code or its nodes).
    pub fn wanted(&self, levels: &AreaLevels, boxes: &[[f64; 4]], countries: &[&Boundary]) -> bool {
        let Ok(al) = self.admin_level.trim().parse::<u8>() else {
            return false;
        };
        if al == 2 {
            return self
                .tags
                .get("ISO3166-1")
                .or_else(|| self.tags.get("ISO3166-1:alpha2"))
                .is_some_and(|iso| levels.country(iso.trim()).is_some());
        }
        let listed_level = levels
            .countries
            .iter()
            .any(|c| c.levels.iter().any(|l| l.admin_level == al));
        let other_country = self
            .tags
            .get("ISO3166-2")
            .and_then(|c| c.split('-').next())
            .is_some_and(|iso| levels.country(iso).is_none());
        let near = self.bbox.is_some_and(|b| {
            boxes
                .iter()
                .any(|w| b[0] <= w[2] && b[2] >= w[0] && b[1] <= w[3] && b[3] >= w[1])
        });
        // Mostly inside one listed country, and a level of that country
        // (a French arrondissement along the Rhine shares Germany's border
        // ways, but Germany has no level 7).
        let in_country = countries.iter().any(|c| {
            let inside = self.sample.iter().filter(|p| c.contains(**p)).count();
            let level_of_it = c
                .tag("ISO3166-1")
                .or_else(|| c.tag("ISO3166-1:alpha2"))
                .and_then(|iso| levels.country(iso.trim()))
                .is_some_and(|t| t.levels.iter().any(|l| l.admin_level == al));
            !self.sample.is_empty() && inside * 2 > self.sample.len() && level_of_it
        });
        listed_level && !other_country && near && in_country
    }
}

impl BoundaryData {
    /// Reads the boundary relations of a PBF extract in three passes
    /// (relations, their ways, the ways' nodes).
    pub fn read_pbf(path: &Path) -> Result<Self, OsmError> {
        let relations = par_elements(path, |el, out| {
            if let osmpbf::Element::Relation(r) = el {
                let tags = keep_tags(r.tags());
                if !wanted(&tags) {
                    return;
                }
                let members = r
                    .members()
                    .filter(|m| m.member_type == osmpbf::RelMemberType::Way)
                    .map(|m| {
                        let role = if m.role().unwrap_or("") == "inner" {
                            Role::Inner
                        } else {
                            Role::Outer
                        };
                        (m.member_id, role)
                    })
                    .collect();
                out.push(Relation {
                    id: r.id(),
                    tags,
                    members,
                });
            }
        })?;
        let members: HashSet<i64> = relations
            .iter()
            .flat_map(|r| r.members.iter().map(|m| m.0))
            .collect();
        let ways = par_elements(path, |el, out| {
            if let osmpbf::Element::Way(w) = el
                && members.contains(&w.id())
            {
                out.push((w.id(), w.refs().collect::<Vec<i64>>()));
            }
        })?;
        let needed: HashSet<i64> = ways.iter().flat_map(|w| w.1.iter().copied()).collect();
        let nodes = par_elements(path, |el, out| match el {
            osmpbf::Element::Node(n) if needed.contains(&n.id()) => {
                out.push((n.id(), (n.lat(), n.lon())));
            }
            osmpbf::Element::DenseNode(n) if needed.contains(&n.id()) => {
                out.push((n.id(), (n.lat(), n.lon())));
            }
            _ => {}
        })?;
        Ok(Self {
            nodes: nodes.into_iter().collect(),
            ways: ways.into_iter().collect(),
            relations: relations.into_iter().map(|r| (r.id, r)).collect(),
        })
    }

    /// Reads OSM XML (an API `relation/ID/full` answer, a fixture).
    pub fn parse_osm_xml(text: &str) -> Result<Self, String> {
        let raw = parse_osm_xml_raw(text)?;
        let mut out = Self {
            nodes: raw.nodes,
            ways: raw.ways.into_iter().map(|w| (w.id, w.nodes)).collect(),
            relations: BTreeMap::new(),
        };
        for r in raw.relations {
            let tags = keep_tags(r.tags.iter().map(|(k, v)| (k.as_str(), v.as_str())));
            if !wanted(&tags) {
                continue;
            }
            let members = r
                .members
                .iter()
                .filter(|m| m.0 == "way")
                .map(|m| {
                    (
                        m.1,
                        if m.2 == "inner" {
                            Role::Inner
                        } else {
                            Role::Outer
                        },
                    )
                })
                .collect();
            out.relations.insert(
                r.id,
                Relation {
                    id: r.id,
                    tags,
                    members,
                },
            );
        }
        Ok(out)
    }

    /// Reads `.osm.pbf` and `.osm` (XML) files and joins them.
    pub fn read_files(paths: &[std::path::PathBuf]) -> Result<Self, String> {
        let mut out = Self::default();
        for p in paths {
            let is_xml = p
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("osm") || e.eq_ignore_ascii_case("xml"));
            let d = if is_xml {
                let text =
                    std::fs::read_to_string(p).map_err(|e| format!("{}: {e}", p.display()))?;
                Self::parse_osm_xml(&text).map_err(|e| format!("{}: {e}", p.display()))?
            } else {
                Self::read_pbf(p).map_err(|e| format!("{}: {e}", p.display()))?
            };
            out.merge(d);
        }
        Ok(out)
    }

    /// Joins another read by id, the later read winning: relations
    /// fetched whole (read after the extracts) replace the extracts'
    /// copies with their ways and nodes of the same date, so an extract's
    /// older version of a relation never mixes with a newer download.
    pub fn merge(&mut self, other: Self) {
        self.nodes.extend(other.nodes);
        self.ways.extend(other.ways);
        self.relations.extend(other.relations);
    }

    /// The assembled boundaries, and the relations that could not be.
    pub fn boundaries(&self) -> (Vec<Boundary>, Vec<Incomplete>) {
        let mut ok = Vec::new();
        let mut bad = Vec::new();
        for r in self.relations.values() {
            let mut missing = 0;
            let mut rings = |role: Role| -> (Vec<Vec<(f64, f64)>>, usize) {
                let parts: Vec<&[i64]> = r
                    .members
                    .iter()
                    .filter(|m| m.1 == role)
                    .filter_map(|m| {
                        let w = self.ways.get(&m.0);
                        if w.is_none() {
                            missing += 1;
                        }
                        w.map(Vec::as_slice)
                    })
                    .collect();
                let (closed, open) = assemble(&parts);
                let mut out = Vec::new();
                let mut open_n = open.len();
                for ring in closed {
                    match ring.iter().map(|n| self.nodes.get(n).copied()).collect() {
                        Some(c) => out.push(c),
                        None => open_n += 1,
                    }
                }
                (out, open_n)
            };
            let (outer, open_o) = rings(Role::Outer);
            let (holes, open_i) = rings(Role::Inner);
            if missing > 0 || open_o + open_i > 0 || outer.is_empty() {
                let mut bbox: Option<[f64; 4]> = None;
                let present: Vec<(f64, f64)> = r
                    .members
                    .iter()
                    .filter_map(|m| self.ways.get(&m.0))
                    .flatten()
                    .filter_map(|n| self.nodes.get(n).copied())
                    .collect();
                let step = present.len().div_ceil(64).max(1);
                let sample = present.iter().step_by(step).copied().collect();
                for &(lat, lon) in &present {
                    let b = bbox.get_or_insert([lat, lon, lat, lon]);
                    b[0] = b[0].min(lat);
                    b[1] = b[1].min(lon);
                    b[2] = b[2].max(lat);
                    b[3] = b[3].max(lon);
                }
                bad.push(Incomplete {
                    relation: r.id,
                    tags: r.tags.clone(),
                    name: r.tags.get("name").cloned().unwrap_or_default(),
                    admin_level: r.tags.get("admin_level").cloned().unwrap_or_default(),
                    missing_ways: missing,
                    open_chains: open_o + open_i,
                    bbox,
                    sample,
                });
                continue;
            }
            ok.push(Boundary {
                relation: r.id,
                tags: r.tags.clone(),
                outer,
                holes,
            });
        }
        (ok, bad)
    }
}

/// Spherical area of a (lat, lon) ring, m² (Chamberlain & Duquette).
pub fn spherical_area_m2(ring: &[(f64, f64)]) -> f64 {
    let n = ring.len();
    if n < 3 {
        return 0.0;
    }
    let mut s = 0.0;
    for i in 0..n {
        let (a, b) = (ring[i], ring[(i + 1) % n]);
        let mut dl = (b.1 - a.1).to_radians();
        // Across the antimeridian.
        if dl > std::f64::consts::PI {
            dl -= 2.0 * std::f64::consts::PI;
        } else if dl < -std::f64::consts::PI {
            dl += 2.0 * std::f64::consts::PI;
        }
        s += dl * (a.0.to_radians().sin() + b.0.to_radians().sin());
    }
    (s * R_M * R_M / 2.0).abs()
}

// ---------------------------------------------------------------------
// Planar geometry in a world's local metres (x east, z south)
// ---------------------------------------------------------------------

type Ring = Vec<[f64; 2]>;

/// A ring of a clipped boundary, and whether it is a hole.
#[derive(Debug, Clone)]
struct Piece {
    ring: Ring,
    hole: bool,
}

fn ring_area(r: &[[f64; 2]]) -> f64 {
    let n = r.len();
    if n < 3 {
        return 0.0;
    }
    let mut s = 0.0;
    for i in 0..n {
        let (a, b) = (r[i], r[(i + 1) % n]);
        s += a[0] * b[1] - b[0] * a[1];
    }
    (s / 2.0).abs()
}

fn net_area(pieces: &[Piece]) -> f64 {
    pieces
        .iter()
        .map(|p| {
            if p.hole {
                -ring_area(&p.ring)
            } else {
                ring_area(&p.ring)
            }
        })
        .sum::<f64>()
        .max(0.0)
}

/// Sutherland–Hodgman against `[x0, z0, x1, z1]` (convex window: the
/// clipped area is exact also for concave rings).
fn clip_ring(ring: &[[f64; 2]], rect: [f64; 4]) -> Ring {
    let mut cur: Ring = ring.to_vec();
    for edge in 0..4 {
        if cur.is_empty() {
            break;
        }
        let inside = |p: [f64; 2]| match edge {
            0 => p[0] >= rect[0],
            1 => p[0] <= rect[2],
            2 => p[1] >= rect[1],
            _ => p[1] <= rect[3],
        };
        let cut = |a: [f64; 2], b: [f64; 2]| -> [f64; 2] {
            let (axis, v) = match edge {
                0 => (0, rect[0]),
                1 => (0, rect[2]),
                2 => (1, rect[1]),
                _ => (1, rect[3]),
            };
            let t = (v - a[axis]) / (b[axis] - a[axis]);
            let mut p = [a[0] + t * (b[0] - a[0]), a[1] + t * (b[1] - a[1])];
            p[axis] = v;
            p
        };
        let input = std::mem::take(&mut cur);
        let n = input.len();
        for i in 0..n {
            let (a, b) = (input[(i + n - 1) % n], input[i]);
            match (inside(a), inside(b)) {
                (true, true) => cur.push(b),
                (true, false) => cur.push(cut(a, b)),
                (false, true) => {
                    cur.push(cut(a, b));
                    cur.push(b);
                }
                (false, false) => {}
            }
        }
    }
    cur
}

fn clip_pieces(pieces: &[Piece], rect: [f64; 4]) -> Vec<Piece> {
    pieces
        .iter()
        .filter(|p| {
            // Bounding-box test first: most rings miss most rectangles.
            let (mut x0, mut z0, mut x1, mut z1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
            for q in &p.ring {
                x0 = x0.min(q[0]);
                z0 = z0.min(q[1]);
                x1 = x1.max(q[0]);
                z1 = z1.max(q[1]);
            }
            x1 > rect[0] && x0 < rect[2] && z1 > rect[1] && z0 < rect[3]
        })
        .filter_map(|p| {
            let ring = clip_ring(&p.ring, rect);
            (ring.len() >= 3 && ring_area(&ring) > 0.0).then_some(Piece { ring, hole: p.hole })
        })
        .collect()
}

fn in_pieces(pieces: &[Piece], p: [f64; 2]) -> bool {
    let mut inside = false;
    for piece in pieces {
        let r = &piece.ring;
        let n = r.len();
        for i in 0..n {
            let (a, b) = (r[i], r[(i + n - 1) % n]);
            if (a[1] > p[1]) != (b[1] > p[1])
                && p[0] < (b[0] - a[0]) * (p[1] - a[1]) / (b[1] - a[1]) + a[0]
            {
                inside = !inside;
            }
        }
    }
    inside
}

/// Douglas–Peucker over a closed ring; keeps at least three points.
fn simplify_ring_idx(pts: &[[f64; 2]], tol: f64) -> Vec<usize> {
    let n = pts.len();
    if n <= 3 {
        return (0..n).collect();
    }
    let d2 = |a: [f64; 2], b: [f64; 2]| (a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2);
    let far = (1..n)
        .max_by(|&i, &j| d2(pts[0], pts[i]).total_cmp(&d2(pts[0], pts[j])))
        .expect("n > 3");
    let mut keep = vec![false; n];
    keep[0] = true;
    keep[far] = true;
    // Spans (a, b) of ring indices, b may be n (= 0 again).
    let mut stack = vec![(0usize, far), (far, n)];
    let at = |i: usize| pts[i % n];
    while let Some((a, b)) = stack.pop() {
        if b <= a + 1 {
            continue;
        }
        let (pa, pb) = (at(a), at(b));
        let (dx, dz) = (pb[0] - pa[0], pb[1] - pa[1]);
        let len2 = dx * dx + dz * dz;
        let mut best = (0.0, a);
        for i in a + 1..b {
            let p = at(i);
            let d = if len2 == 0.0 {
                d2(p, pa).sqrt()
            } else {
                ((p[0] - pa[0]) * dz - (p[1] - pa[1]) * dx).abs() / len2.sqrt()
            };
            if d > best.0 {
                best = (d, i);
            }
        }
        if best.0 > tol {
            keep[best.1] = true;
            stack.push((a, best.1));
            stack.push((best.1, b));
        }
    }
    let mut out: Vec<usize> = (0..n).filter(|&i| keep[i]).collect();
    if out.len() < 3 {
        // A ring smaller than the tolerance: its widest triangle.
        let third = (0..n)
            .filter(|i| !out.contains(i))
            .max_by(|&i, &j| {
                (d2(pts[i], pts[out[0]]) + d2(pts[i], pts[out[1]]))
                    .total_cmp(&(d2(pts[j], pts[out[0]]) + d2(pts[j], pts[out[1]])))
            })
            .expect("n > 3");
        out.push(third);
        out.sort_unstable();
    }
    out
}

/// A (lat, lon) ring simplified to `tol_m` (sinusoidal metres around its
/// mean longitude), rounded to 1e-5° (about a metre).
pub fn simplify_latlon(ring: &[(f64, f64)], tol_m: f64) -> Vec<[f64; 2]> {
    if ring.is_empty() {
        return Vec::new();
    }
    let lon0 = ring.iter().map(|p| p.1).sum::<f64>() / ring.len() as f64;
    let deg = R_M.to_radians();
    let xy: Vec<[f64; 2]> = ring
        .iter()
        .map(|&(lat, lon)| [(lon - lon0) * deg * lat.to_radians().cos(), lat * deg])
        .collect();
    let round = |v: f64| (v * 1e5).round() / 1e5;
    simplify_ring_idx(&xy, tol_m)
        .into_iter()
        .map(|i| [round(ring[i].0), round(ring[i].1)])
        .collect()
}

// ---------------------------------------------------------------------
// Worlds
// ---------------------------------------------------------------------

/// A built world as the index sees it (from a package and its manifest).
#[derive(Debug, Clone, PartialEq)]
pub struct WorldInput {
    pub id: String,
    pub name: String,
    pub version: u64,
    pub origin: (f64, f64),
    /// The package's metres (the local rule, or UTM since 4.7.3 KP).
    pub projection: Projection,
    pub tile_size_m: f64,
    pub region: PackageRegion,
    pub file_bytes: u64,
    /// Header and package-wide sections.
    pub base_bytes: u64,
    /// Every tile `(x, z)` and its chunk's bytes.
    pub tiles: Vec<((i32, i32), u64)>,
}

/// A world prepared for measuring.
struct WorldPrep<'a> {
    input: &'a WorldInput,
    proj: Projection,
    s: f64,
    /// Tile range `[x0, z0, x1, z1)`.
    range: [i32; 4],
    /// Prefix sums of the tile grid (count of tiles in a range).
    prefix: Vec<u32>,
    tiles: HashSet<(i32, i32)>,
    /// The region box in local metres `[x0, z0, x1, z1]`.
    region_rect: [f64; 4],
    /// The region's rings in local metres (empty: the box only).
    region_rings: Vec<Piece>,
    /// Whether a ring of the region crosses the tile.
    region_partial: HashMap<(i32, i32), bool>,
}

impl<'a> WorldPrep<'a> {
    fn new(input: &'a WorldInput) -> Self {
        let proj = input.projection;
        let s = input.tile_size_m;
        let tiles: HashSet<(i32, i32)> = input.tiles.iter().map(|t| t.0).collect();
        let mut range = [i32::MAX, i32::MAX, i32::MIN, i32::MIN];
        for &(x, z) in &tiles {
            range[0] = range[0].min(x);
            range[1] = range[1].min(z);
            range[2] = range[2].max(x + 1);
            range[3] = range[3].max(z + 1);
        }
        if tiles.is_empty() {
            range = [0, 0, 0, 0];
        }
        let w = (range[2] - range[0]).max(0) as usize;
        let h = (range[3] - range[1]).max(0) as usize;
        let mut prefix = vec![0u32; (w + 1) * (h + 1)];
        for j in 0..h {
            for i in 0..w {
                let here = u32::from(tiles.contains(&(range[0] + i as i32, range[1] + j as i32)));
                prefix[(j + 1) * (w + 1) + i + 1] =
                    here + prefix[j * (w + 1) + i + 1] + prefix[(j + 1) * (w + 1) + i]
                        - prefix[j * (w + 1) + i];
            }
        }
        let r = &input.region;
        // The local rule maps a latitude / longitude box onto an
        // axis-aligned rectangle; UTM does not: there the box is a ring
        // too (measured by sampling where it crosses a tile), inside the
        // rectangle that holds its corners.
        let corners = [
            proj.project(r.north, r.west),
            proj.project(r.north, r.east),
            proj.project(r.south, r.east),
            proj.project(r.south, r.west),
        ];
        let region_rect = [
            corners.iter().map(|c| c[0]).fold(f64::MAX, f64::min),
            corners.iter().map(|c| c[1]).fold(f64::MAX, f64::min),
            corners.iter().map(|c| c[0]).fold(f64::MIN, f64::max),
            corners.iter().map(|c| c[1]).fold(f64::MIN, f64::max),
        ];
        let box_ring: Vec<Vec<(f64, f64)>> =
            if r.outer.is_empty() && matches!(proj, Projection::Utm(_)) {
                // Densified every ~1/64 of an edge (UTM bends its edges).
                let n = 64;
                let mut ring = Vec::new();
                let edges = [
                    ((r.south, r.west), (r.south, r.east)),
                    ((r.south, r.east), (r.north, r.east)),
                    ((r.north, r.east), (r.north, r.west)),
                    ((r.north, r.west), (r.south, r.west)),
                ];
                for (a, b) in edges {
                    for i in 0..n {
                        let t = f64::from(i) / f64::from(n);
                        ring.push((a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t));
                    }
                }
                vec![ring]
            } else {
                Vec::new()
            };
        let to_local = |ring: &Vec<(f64, f64)>, hole| Piece {
            ring: ring
                .iter()
                .map(|&(lat, lon)| proj.project(lat, lon))
                .collect(),
            hole,
        };
        let region_rings: Vec<Piece> = r
            .outer
            .iter()
            .chain(&box_ring)
            .map(|g| to_local(g, false))
            .chain(r.holes.iter().map(|g| to_local(g, true)))
            .collect();
        let mut region_partial = HashMap::new();
        if !region_rings.is_empty() {
            for &t in &tiles {
                let a = net_area(&clip_pieces(&region_rings, tile_rect(t, s)));
                region_partial.insert(t, a > 0.0 && a < s * s * (1.0 - 1e-9));
            }
        }
        Self {
            input,
            proj,
            s,
            range,
            prefix,
            tiles,
            region_rect,
            region_rings,
            region_partial,
        }
    }

    fn count(&self, [x0, z0, x1, z1]: [i32; 4]) -> u32 {
        let w = (self.range[2] - self.range[0]) as usize + 1;
        let cl = |v: i32, lo: i32, hi: i32| (v.clamp(lo, hi) - lo) as usize;
        let (a, b) = (
            cl(x0, self.range[0], self.range[2]),
            cl(x1, self.range[0], self.range[2]),
        );
        let (c, d) = (
            cl(z0, self.range[1], self.range[3]),
            cl(z1, self.range[1], self.range[3]),
        );
        if a >= b || c >= d {
            return 0;
        }
        self.prefix[d * w + b] + self.prefix[c * w + a]
            - self.prefix[c * w + b]
            - self.prefix[d * w + a]
    }

    /// (south, west, north, east) of the tiles, degrees.
    fn latlon_box(&self, pad_m: f64) -> [f64; 4] {
        let s = self.s;
        let corners = [
            [
                f64::from(self.range[0]) * s - pad_m,
                f64::from(self.range[1]) * s - pad_m,
            ],
            [
                f64::from(self.range[2]) * s + pad_m,
                f64::from(self.range[3]) * s + pad_m,
            ],
        ];
        let pts = [
            corners[0],
            [corners[1][0], corners[0][1]],
            corners[1],
            [corners[0][0], corners[1][1]],
        ]
        .map(|c| self.proj.unproject(c));
        [
            pts.iter().map(|p| p.0).fold(f64::MAX, f64::min),
            pts.iter().map(|p| p.1).fold(f64::MAX, f64::min),
            pts.iter().map(|p| p.0).fold(f64::MIN, f64::max),
            pts.iter().map(|p| p.1).fold(f64::MIN, f64::max),
        ]
    }

    /// The built part (m²) of a fragment of an area clipped to tile `t`.
    fn built_m2(&self, t: (i32, i32), frag: &[Piece]) -> f64 {
        let rect = tile_rect(t, self.s);
        let r = self.region_rect;
        let inter = [
            rect[0].max(r[0]),
            rect[1].max(r[1]),
            rect[2].min(r[2]),
            rect[3].min(r[3]),
        ];
        if inter[0] >= inter[2] || inter[1] >= inter[3] {
            return 0.0;
        }
        let in_box = clip_pieces(frag, inter);
        let a = net_area(&in_box);
        if a <= 0.0 || self.region_rings.is_empty() {
            return a;
        }
        match self.region_partial.get(&t) {
            Some(false) => {
                // The region's rings either hold the whole tile or miss it.
                let c = [(rect[0] + rect[2]) / 2.0, (rect[1] + rect[3]) / 2.0];
                if in_pieces(&self.region_rings, c) {
                    a
                } else {
                    0.0
                }
            }
            _ => {
                // Sample the fragment: the share of it inside the rings.
                let (mut inf, mut inr) = (0u32, 0u32);
                let n = (self.s / REGION_SAMPLE_M).ceil() as i32;
                for j in 0..n {
                    for i in 0..n {
                        let p = [
                            inter[0] + (f64::from(i) + 0.5) * REGION_SAMPLE_M,
                            inter[1] + (f64::from(j) + 0.5) * REGION_SAMPLE_M,
                        ];
                        if p[0] > inter[2] || p[1] > inter[3] || !in_pieces(&in_box, p) {
                            continue;
                        }
                        inf += 1;
                        if in_pieces(&self.region_rings, p) {
                            inr += 1;
                        }
                    }
                }
                if inf == 0 {
                    let p = in_box[0].ring[0];
                    if in_pieces(&self.region_rings, p) {
                        a
                    } else {
                        0.0
                    }
                } else {
                    a * f64::from(inr) / f64::from(inf)
                }
            }
        }
    }
}

fn tile_rect((x, z): (i32, i32), s: f64) -> [f64; 4] {
    [
        f64::from(x) * s,
        f64::from(z) * s,
        f64::from(x + 1) * s,
        f64::from(z + 1) * s,
    ]
}

/// Splits the tile range in halves, clipping the pieces to each, down to
/// single tiles; fills `out` with each tile's fragment of the area.
fn quad(
    w: &WorldPrep<'_>,
    pieces: Vec<Piece>,
    range: [i32; 4],
    out: &mut Vec<((i32, i32), Vec<Piece>)>,
) {
    if pieces.is_empty() || w.count(range) == 0 {
        return;
    }
    let s = w.s;
    let rect = [
        f64::from(range[0]) * s,
        f64::from(range[1]) * s,
        f64::from(range[2]) * s,
        f64::from(range[3]) * s,
    ];
    let full = (rect[2] - rect[0]) * (rect[3] - rect[1]);
    if net_area(&pieces) >= full * (1.0 - 1e-9) {
        // The whole range is inside the area.
        for z in range[1]..range[3] {
            for x in range[0]..range[2] {
                if w.tiles.contains(&(x, z)) {
                    let ring = {
                        let r = tile_rect((x, z), s);
                        vec![[r[0], r[1]], [r[2], r[1]], [r[2], r[3]], [r[0], r[3]]]
                    };
                    out.push(((x, z), vec![Piece { ring, hole: false }]));
                }
            }
        }
        return;
    }
    let (dx, dz) = (range[2] - range[0], range[3] - range[1]);
    if dx == 1 && dz == 1 {
        out.push(((range[0], range[1]), pieces));
        return;
    }
    let halves = if dx >= dz {
        let m = range[0] + dx / 2;
        [
            [range[0], range[1], m, range[3]],
            [m, range[1], range[2], range[3]],
        ]
    } else {
        let m = range[1] + dz / 2;
        [
            [range[0], range[1], range[2], m],
            [range[0], m, range[2], range[3]],
        ]
    };
    for h in halves {
        let r = [
            f64::from(h[0]) * s,
            f64::from(h[1]) * s,
            f64::from(h[2]) * s,
            f64::from(h[3]) * s,
        ];
        quad(w, clip_pieces(&pieces, r), h, out);
    }
}

/// What an area takes of a world.
#[derive(Debug, Clone, Default, PartialEq)]
struct Coverage {
    tiles: Vec<(i32, i32)>,
    margin: Vec<(i32, i32)>,
    built_m2: f64,
}

fn coverage(b: &Boundary, bbox: [f64; 4], w: &WorldPrep<'_>, margin_m: f64) -> Coverage {
    let wb = w.latlon_box(margin_m + w.s);
    if bbox[0] > wb[2] || bbox[2] < wb[0] || bbox[1] > wb[3] || bbox[3] < wb[1] {
        return Coverage::default();
    }
    let to_local = |ring: &Vec<(f64, f64)>, hole: bool| {
        let pts: Ring = ring
            .iter()
            .map(|&(lat, lon)| w.proj.project(lat, lon))
            .collect();
        let keep = simplify_ring_idx(&pts, MEASURE_TOLERANCE_M);
        Piece {
            ring: keep.into_iter().map(|i| pts[i]).collect(),
            hole,
        }
    };
    let pieces: Vec<Piece> = b
        .outer
        .iter()
        .map(|r| to_local(r, false))
        .chain(b.holes.iter().map(|r| to_local(r, true)))
        .collect();
    let s = w.s;
    let ext = [
        f64::from(w.range[0]) * s - margin_m,
        f64::from(w.range[1]) * s - margin_m,
        f64::from(w.range[2]) * s + margin_m,
        f64::from(w.range[3]) * s + margin_m,
    ];
    let near = clip_pieces(&pieces, ext);
    if near.is_empty() {
        return Coverage::default();
    }
    let mut frags = Vec::new();
    let inner = [
        f64::from(w.range[0]) * s,
        f64::from(w.range[1]) * s,
        f64::from(w.range[2]) * s,
        f64::from(w.range[3]) * s,
    ];
    quad(w, clip_pieces(&near, inner), w.range, &mut frags);
    let mut out = Coverage::default();
    for (t, frag) in &frags {
        let built = w.built_m2(*t, frag);
        if built > TOUCH_M2 {
            out.tiles.push(*t);
            out.built_m2 += built;
        }
    }
    // The margin: further tiles within margin_m of the area.
    let rings = (margin_m / s).ceil() as i32;
    let have: HashSet<(i32, i32)> = out.tiles.iter().copied().collect();
    let mut seen = HashSet::new();
    for &(x, z) in &out.tiles {
        for dz in -rings..=rings {
            for dx in -rings..=rings {
                let t = (x + dx, z + dz);
                if have.contains(&t) || !w.tiles.contains(&t) || !seen.insert(t) {
                    continue;
                }
                let r = tile_rect(t, s);
                let grown = [
                    r[0] - margin_m,
                    r[1] - margin_m,
                    r[2] + margin_m,
                    r[3] + margin_m,
                ];
                if net_area(&clip_pieces(&near, grown)) > TOUCH_M2 {
                    out.margin.push(t);
                }
            }
        }
    }
    out
}

// ---------------------------------------------------------------------
// The index
// ---------------------------------------------------------------------

/// How the index is built.
#[derive(Debug, Clone, PartialEq)]
pub struct IndexOptions {
    pub world_version: String,
    pub created_unix_s: i64,
    pub generator: String,
    /// The full-detail margin around an area (m; 4.7.4: 2 km).
    pub margin_m: f64,
    /// Outline simplification for the globe (m; 4.7.4: 100 m).
    pub outline_tolerance_m: f64,
    /// An area built less than this (km²) is not listed: slivers along
    /// borders that run with a world's edge, and a package's border buffer
    /// reaching into a neighbour (Andorra's region holds 8 km² of
    /// Catalonia). Their tiles stay in the areas that are listed.
    pub min_built_km2: f64,
}

impl Default for IndexOptions {
    fn default() -> Self {
        Self {
            world_version: String::new(),
            created_unix_s: 0,
            generator: String::new(),
            margin_m: 2000.0,
            outline_tolerance_m: 100.0,
            min_built_km2: 10.0,
        }
    }
}

/// The estimated bytes per tile: the chunk plus its share of the package-
/// wide sections (in proportion to the chunks); they add up to the file.
fn tile_estimates(w: &WorldInput) -> Vec<((i32, i32), u64)> {
    let chunks: u64 = w.tiles.iter().map(|t| t.1).sum();
    let n = w.tiles.len() as u64;
    let rest = w.file_bytes.saturating_sub(chunks);
    let mut v: Vec<((i32, i32), u64)> = w
        .tiles
        .iter()
        .map(|&(t, c)| {
            let share = if chunks > 0 {
                (u128::from(rest) * u128::from(c) / u128::from(chunks)) as u64
            } else {
                rest / n.max(1)
            };
            (t, c + share)
        })
        .collect();
    v.sort_by_key(|&((x, z), _)| (z, x));
    v
}

fn indexed_world(w: &WorldInput) -> IndexedWorld {
    let est = tile_estimates(w);
    let tiles = TileRuns::from_tiles(est.iter().map(|t| t.0));
    let mut bytes: HashMap<(i32, i32), u64> = HashMap::new();
    for (t, b) in &est {
        *bytes.entry(*t).or_default() += b;
    }
    let tile_bytes = tiles.iter().map(|t| bytes[&t]).collect();
    IndexedWorld {
        id: w.id.clone(),
        name: w.name.clone(),
        version: w.version,
        origin: [w.origin.0, w.origin.1],
        utm: match w.projection {
            Projection::Utm(f) => Some(f),
            Projection::Local(_) => None,
        },
        tile_size_m: w.tile_size_m,
        bounds: Bounds {
            south: w.region.south,
            west: w.region.west,
            north: w.region.north,
            east: w.region.east,
        },
        file_bytes: w.file_bytes,
        base_bytes: w.base_bytes,
        tiles,
        tile_bytes,
    }
}

fn outline(b: &Boundary, tol: f64) -> Vec<Polygon> {
    // Each outer ring with the holes whose first point it holds.
    b.outer
        .iter()
        .map(|o| Polygon {
            outer: simplify_latlon(o, tol),
            holes: b
                .holes
                .iter()
                .filter(|h| h.first().is_some_and(|p| ocw_world::region::in_ring(o, *p)))
                .map(|h| simplify_latlon(h, tol))
                .collect(),
        })
        .collect()
}

fn region_outline(r: &PackageRegion) -> Vec<Polygon> {
    if r.outer.is_empty() {
        return vec![Polygon {
            outer: vec![
                [r.south, r.west],
                [r.south, r.east],
                [r.north, r.east],
                [r.north, r.west],
            ],
            holes: vec![],
        }];
    }
    r.outer
        .iter()
        .map(|o| Polygon {
            outer: simplify_latlon(o, 100.0),
            holes: r
                .holes
                .iter()
                .filter(|h| h.first().is_some_and(|p| ocw_world::region::in_ring(o, *p)))
                .map(|h| simplify_latlon(h, 100.0))
                .collect(),
        })
        .collect()
}

fn country_iso(b: &Boundary) -> Option<&str> {
    if b.admin_level() != Some(2) {
        return None;
    }
    b.tag("ISO3166-1")
        .or_else(|| b.tag("ISO3166-1:alpha2"))
        .map(str::trim)
}

/// A candidate area while the index is built.
struct Candidate<'a> {
    b: &'a Boundary,
    country: String,
    /// 0 = country, 1.. = the table's levels.
    level: u8,
    point: (f64, f64),
    cov: Vec<(String, Coverage)>,
    built_km2: f64,
}

/// Builds the area index of `worlds` from `boundaries` with the level
/// table; returns it and notes for the log (left-out countries, areas
/// without built land, slivers).
pub fn build_index(
    levels: &AreaLevels,
    boundaries: &[Boundary],
    worlds: &[WorldInput],
    opts: &IndexOptions,
) -> Result<(AreaIndex, Vec<String>), String> {
    let mut notes = Vec::new();
    let preps: Vec<WorldPrep<'_>> = worlds.iter().map(WorldPrep::new).collect();
    let measure = |b: &Boundary| -> (Vec<(String, Coverage)>, f64) {
        let bbox = b.bbox();
        let mut cov = Vec::new();
        let mut built = 0.0;
        for w in &preps {
            let c = coverage(b, bbox, w, opts.margin_m);
            if !c.tiles.is_empty() {
                built += c.built_m2;
                cov.push((w.input.id.clone(), c));
            }
        }
        (cov, built / 1e6)
    };

    // Countries of the table that the worlds touch.
    let mut cands: Vec<Candidate<'_>> = Vec::new();
    for b in boundaries {
        let Some(iso) = country_iso(b) else { continue };
        if levels.country(iso).is_none() {
            continue;
        }
        let (cov, built) = measure(b);
        if built < opts.min_built_km2 {
            continue;
        }
        let Some(point) = b.interior_point() else {
            notes.push(format!("{iso}: no interior point, left out"));
            continue;
        };
        cands.push(Candidate {
            b,
            country: iso.to_string(),
            level: 0,
            point,
            cov,
            built_km2: built,
        });
    }
    for c in levels.countries.iter() {
        if !cands.iter().any(|k| k.country == c.iso) {
            notes.push(format!(
                "{} ({}): no built land or no complete boundary",
                c.name_en, c.iso
            ));
        }
    }
    // Areas of the levels, by country.
    let countries: Vec<(String, &Boundary)> =
        cands.iter().map(|c| (c.country.clone(), c.b)).collect();
    let mut unbuilt = 0usize;
    let mut slivers = Vec::new();
    for b in boundaries {
        if country_iso(b).is_some() {
            continue;
        }
        let Some(point) = b.interior_point() else {
            continue;
        };
        let Some((iso, _)) = countries.iter().find(|(_, cb)| cb.contains(point)) else {
            continue;
        };
        let table = levels.country(iso).expect("listed");
        let level = match b.admin_level() {
            Some(al) => table.levels.iter().position(|l| l.admin_level == al),
            None => b.tag("place").and_then(|p| {
                table
                    .levels
                    .iter()
                    .position(|l| l.place.as_deref() == Some(p))
            }),
        };
        let Some(level) = level else { continue };
        let (cov, built) = measure(b);
        if cov.is_empty() {
            unbuilt += 1;
            continue;
        }
        if built < opts.min_built_km2 {
            slivers.push(format!("{} ({built:.2} km²)", b.name()));
            continue;
        }
        cands.push(Candidate {
            b,
            country: iso.clone(),
            level: level as u8 + 1,
            point,
            cov,
            built_km2: built,
        });
    }
    if !slivers.is_empty() {
        notes.push(format!(
            "left out, built less than {} km²: {}",
            opts.min_built_km2,
            slivers.join(", ")
        ));
    }
    notes.push(format!(
        "{unbuilt} boundaries of the listed countries hold no built tile"
    ));
    // A place-level area (an island by `place=`) only where no admin
    // boundary of the same level holds it.
    let admin_at: Vec<(String, u8, usize)> = cands
        .iter()
        .enumerate()
        .filter(|(_, c)| c.b.admin_level().is_some())
        .map(|(i, c)| (c.country.clone(), c.level, i))
        .collect();
    let drop: HashSet<usize> = cands
        .iter()
        .enumerate()
        .filter(|(_, c)| c.b.admin_level().is_none())
        .filter(|(_, c)| {
            admin_at.iter().any(|(iso, l, j)| {
                *iso == c.country && *l == c.level && cands[*j].b.contains(c.point)
            })
        })
        .map(|(i, _)| i)
        .collect();
    let cands: Vec<Candidate<'_>> = cands
        .into_iter()
        .enumerate()
        .filter(|(i, _)| !drop.contains(i))
        .map(|(_, c)| c)
        .collect();

    // A level limited to some areas (`only_in`: Spain's islands are
    // admin_level 7 in the Canaries, where elsewhere 7 is a comarca).
    let keep: Vec<bool> = cands
        .iter()
        .map(|c| {
            let Some(def) = levels
                .country(&c.country)
                .and_then(|t| t.levels.get(usize::from(c.level).wrapping_sub(1)))
            else {
                return true;
            };
            let Some(only) = &def.only_in else {
                return true;
            };
            cands.iter().any(|p| {
                let id = p.b.tag("ISO3166-2").map(str::trim);
                let osm = format!("osm-r{}", p.b.relation);
                (id.is_some_and(|i| only.iter().any(|o| o == i)) || only.contains(&osm))
                    && p.b.contains(c.point)
            })
        })
        .collect();
    let mut keep = keep.into_iter();
    let cands: Vec<Candidate<'_>> = cands
        .into_iter()
        .filter(|_| keep.next().unwrap_or(true))
        .collect();

    // Ids: ISO codes where OSM has them, else the relation.
    let mut ids: Vec<String> = Vec::new();
    let mut used = HashSet::new();
    for c in &cands {
        let iso = if c.level == 0 {
            Some(c.country.clone())
        } else {
            c.b.tag("ISO3166-2").map(|s| s.trim().to_string())
        };
        let id = match iso {
            Some(i) if !i.is_empty() && !used.contains(&i) => i,
            _ => format!("osm-r{}", c.b.relation),
        };
        used.insert(id.clone());
        ids.push(id);
    }
    // Parents: the nearest higher level of the country holding the point.
    let mut parents: Vec<Option<String>> = Vec::new();
    for c in &cands {
        if c.level == 0 {
            parents.push(None);
            continue;
        }
        let mut found = None;
        for l in (0..c.level).rev() {
            if let Some(j) = cands
                .iter()
                .position(|p| p.country == c.country && p.level == l && p.b.contains(c.point))
            {
                found = Some(ids[j].clone());
                break;
            }
        }
        parents.push(found);
    }

    let indexed: Vec<IndexedWorld> = worlds.iter().map(indexed_world).collect();
    let bytes_of = |world: &str, tiles: &TileRuns| -> u64 {
        indexed
            .iter()
            .find(|w| w.id == world)
            .map_or(0, |w| tiles.iter().map(|t| w.bytes_of(t)).sum())
    };
    let mut areas = Vec::new();
    for (i, c) in cands.iter().enumerate() {
        let table = levels.country(&c.country).expect("listed");
        let tiles: Vec<AreaTiles> = c
            .cov
            .iter()
            .map(|(world, cov)| AreaTiles {
                world: world.clone(),
                tiles: TileRuns::from_tiles(cov.tiles.iter().copied()),
                margin: TileRuns::from_tiles(cov.margin.iter().copied()),
            })
            .collect();
        let bytes = tiles
            .iter()
            .map(|t| bytes_of(&t.world, &t.tiles) + bytes_of(&t.world, &t.margin))
            .sum();
        let name = c.b.tag("name").unwrap_or("?").to_string();
        let name_en = if c.level == 0 {
            Some(table.name_en.clone())
        } else {
            c.b.tag("name:en")
                .filter(|e| *e != name)
                .map(str::to_string)
        };
        let admin_level = c.b.admin_level().unwrap_or(0);
        areas.push(Area {
            id: ids[i].clone(),
            country: c.country.clone(),
            level: c.level,
            admin_level,
            osm_relation: Some(c.b.relation),
            parent: parents[i].clone(),
            name,
            name_en,
            outline: outline(c.b, opts.outline_tolerance_m),
            area_km2: c.b.area_m2() / 1e6,
            built_km2: c.built_km2,
            tiles,
            bytes,
        });
    }
    areas.sort_by(|a, b| {
        let key = |x: &Area| {
            let country = areas_country_name(levels, &x.country);
            (country, x.level, x.display_name())
        };
        key(a).cmp(&key(b))
    });

    let mut ready_made = Vec::new();
    for r in &levels.ready {
        let ws: Vec<&WorldInput> = r
            .worlds
            .iter()
            .filter_map(|id| worlds.iter().find(|w| w.id == *id))
            .collect();
        if ws.len() < r.worlds.len() {
            let missing: Vec<&String> = r
                .worlds
                .iter()
                .filter(|id| !worlds.iter().any(|w| w.id == **id))
                .collect();
            notes.push(format!(
                "ready-made {}: worlds not given: {missing:?}",
                r.id
            ));
        }
        if ws.is_empty() {
            continue;
        }
        let tiles: Vec<AreaTiles> = ws
            .iter()
            .map(|w| AreaTiles {
                world: w.id.clone(),
                tiles: TileRuns::from_tiles(w.tiles.iter().map(|t| t.0)),
                margin: TileRuns::default(),
            })
            .collect();
        let bytes = tiles.iter().map(|t| bytes_of(&t.world, &t.tiles)).sum();
        ready_made.push(ReadyRegion {
            id: r.id.clone(),
            name: r.name.clone(),
            name_en: r.name_en.clone(),
            outline: ws.iter().flat_map(|w| region_outline(&w.region)).collect(),
            tiles,
            bytes,
        });
    }

    let index = AreaIndex {
        format: AREA_INDEX_FORMAT,
        world_version: opts.world_version.clone(),
        created_unix_s: opts.created_unix_s,
        generator: opts.generator.clone(),
        attribution: vec![Attribution {
            source: "OpenStreetMap".into(),
            licence: "ODbL-1.0".into(),
            notice: "Boundaries © OpenStreetMap contributors. The area outlines are derived from \
                     OpenStreetMap's administrative boundaries under the Open Database License \
                     1.0 and offered with the world's ODbL source."
                .into(),
            url: Some("https://www.openstreetmap.org/copyright".into()),
        }],
        margin_km: opts.margin_m / 1000.0,
        countries: levels.countries.clone(),
        worlds: indexed,
        areas,
        ready_made,
    };
    index.check()?;
    Ok((index, notes))
}

fn areas_country_name(levels: &AreaLevels, iso: &str) -> String {
    levels
        .country(iso)
        .map_or_else(|| iso.to_string(), |c| c.name_en.clone())
}

/// The index as a tree for the log: per country its areas with share and
/// size, indented by level.
pub fn summary(index: &AreaIndex) -> String {
    use ocw_world::area_index::{format_size, share_percent};
    let mut out = String::new();
    fn walk(index: &AreaIndex, parent: Option<&str>, depth: usize, out: &mut String) {
        for a in index.children(parent) {
            let share = if a.fully_built() {
                "built".to_string()
            } else {
                format!("{} % built", share_percent(a.built_share()))
            };
            let tiles: usize = a.tiles.iter().map(|t| t.tiles.len()).sum();
            let margin: usize = a.tiles.iter().map(|t| t.margin.len()).sum();
            out.push_str(&format!(
                "{}{} [{}] – {share}, {} ({:.0} of {:.0} km², {tiles} tiles + {margin} margin)\n",
                "  ".repeat(depth),
                a.display_name(),
                a.id,
                format_size(a.bytes),
                a.built_km2,
                a.area_km2,
            ));
            walk(index, Some(&a.id), depth + 1, out);
        }
    }
    walk(index, None, 0, &mut out);
    if !index.ready_made.is_empty() {
        out.push_str("Ready-made regions:\n");
        for r in &index.ready_made {
            let tiles: usize = r.tiles.iter().map(|t| t.tiles.len()).sum();
            out.push_str(&format!(
                "  {} [{}] – {}, {tiles} tiles\n",
                r.display_name(),
                r.id,
                format_size(r.bytes)
            ));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Fictionia, a made-up country on a 0.1° lattice near 10 N 10 E: two
    /// states (Nordland, Südland), Nordland with a Regierungsbezirk-like
    /// level skipped, five districts – Ahorn, Birke (half of it beyond the
    /// built world), Ceder, Douglasie (not built), Eibe – a lake hole in
    /// Ahorn and an island by `place=island` in Südland.
    fn fictionia_xml() -> String {
        let mut nodes = String::new();
        let mut node_id = HashMap::new();
        let mut next = 1i64;
        let mut node = |lat: f64, lon: f64, nodes: &mut String| -> i64 {
            let key = ((lat * 1e6).round() as i64, (lon * 1e6).round() as i64);
            if let Some(id) = node_id.get(&key) {
                return *id;
            }
            let id = next;
            next += 1;
            node_id.insert(key, id);
            nodes.push_str(&format!(
                "<node id=\"{id}\" lat=\"{lat}\" lon=\"{lon}\"/>\n"
            ));
            id
        };
        let mut ways = String::new();
        let mut rels = String::new();
        let mut way_id = 1000i64;
        let mut ring_way = |pts: &[(f64, f64)], nodes: &mut String, ways: &mut String| -> i64 {
            way_id += 1;
            let mut s = format!("<way id=\"{way_id}\">");
            let mut ids: Vec<i64> = pts.iter().map(|&(a, b)| node(a, b, nodes)).collect();
            ids.push(ids[0]);
            for id in ids {
                s.push_str(&format!("<nd ref=\"{id}\"/>"));
            }
            s.push_str("</way>\n");
            ways.push_str(&s);
            way_id
        };
        let rect = |s: f64, w: f64, n: f64, e: f64| vec![(s, w), (s, e), (n, e), (n, w)];
        let mut rel = |id: i64,
                       tags: &[(&str, &str)],
                       outer: Vec<Vec<(f64, f64)>>,
                       inner: Vec<Vec<(f64, f64)>>,
                       nodes: &mut String,
                       ways: &mut String,
                       rels: &mut String| {
            let mut s = format!("<relation id=\"{id}\">");
            for o in outer {
                let w = ring_way(&o, nodes, ways);
                s.push_str(&format!(
                    "<member type=\"way\" ref=\"{w}\" role=\"outer\"/>"
                ));
            }
            for i in inner {
                let w = ring_way(&i, nodes, ways);
                s.push_str(&format!(
                    "<member type=\"way\" ref=\"{w}\" role=\"inner\"/>"
                ));
            }
            s.push_str("<member type=\"node\" ref=\"1\" role=\"admin_centre\"/>");
            for (k, v) in tags {
                s.push_str(&format!("<tag k=\"{k}\" v=\"{v}\"/>"));
            }
            s.push_str("</relation>\n");
            rels.push_str(&s);
        };
        let b = |lvl: &'static str| {
            [
                ("type", "boundary"),
                ("boundary", "administrative"),
                ("admin_level", lvl),
            ]
        };
        let (n, w, r) = (&mut nodes, &mut ways, &mut rels);
        let tags = |extra: &[(&'static str, &'static str)], lvl: &'static str| {
            let mut v: Vec<(&str, &str)> = b(lvl).to_vec();
            v.extend_from_slice(extra);
            v
        };
        // The country: 10.0 – 10.4 N, 10.0 – 10.6 E (and a neighbour).
        rel(
            1,
            &tags(&[("name", "Fiktionien"), ("ISO3166-1", "FX")], "2"),
            vec![rect(10.0, 10.0, 10.4, 10.6)],
            vec![],
            n,
            w,
            r,
        );
        rel(
            2,
            &tags(&[("name", "Nachbarland"), ("ISO3166-1", "NX")], "2"),
            vec![rect(10.0, 10.6, 10.4, 11.0)],
            vec![],
            n,
            w,
            r,
        );
        // States: Nordland north of 10.2, Südland south.
        rel(
            10,
            &tags(
                &[
                    ("name", "Nordland"),
                    ("name:en", "Northland"),
                    ("ISO3166-2", "FX-NO"),
                ],
                "4",
            ),
            vec![rect(10.2, 10.0, 10.4, 10.6)],
            vec![],
            n,
            w,
            r,
        );
        rel(
            11,
            &tags(&[("name", "Südland"), ("ISO3166-2", "FX-SU")], "4"),
            vec![rect(10.0, 10.0, 10.2, 10.6)],
            vec![],
            n,
            w,
            r,
        );
        // Districts of Nordland.
        rel(
            20,
            &tags(&[("name", "Kreis Ahorn")], "6"),
            vec![rect(10.2, 10.0, 10.4, 10.2)],
            vec![rect(10.25, 10.05, 10.3, 10.1)],
            n,
            w,
            r,
        );
        rel(
            21,
            &tags(&[("name", "Kreis Birke"), ("name:en", "Kreis Birke")], "6"),
            vec![rect(10.2, 10.2, 10.4, 10.4)],
            vec![],
            n,
            w,
            r,
        );
        rel(
            22,
            &tags(&[("name", "Kreis Ceder")], "6"),
            vec![rect(10.2, 10.4, 10.4, 10.6)],
            vec![],
            n,
            w,
            r,
        );
        // Districts of Südland.
        rel(
            23,
            &tags(&[("name", "Kreis Douglasie")], "6"),
            vec![rect(10.0, 10.3, 10.2, 10.6)],
            vec![],
            n,
            w,
            r,
        );
        rel(
            24,
            &tags(&[("name", "Kreis Eibe")], "6"),
            vec![rect(10.0, 10.0, 10.2, 10.3)],
            vec![],
            n,
            w,
            r,
        );
        // A district of the neighbour (not listed).
        rel(
            25,
            &tags(&[("name", "Nachbarkreis")], "6"),
            vec![rect(10.0, 10.6, 10.4, 11.0)],
            vec![],
            n,
            w,
            r,
        );
        // An island by place (level 7 has no admin boundary here).
        rel(
            30,
            &[
                ("type", "multipolygon"),
                ("place", "island"),
                ("name", "Insel Fichte"),
            ],
            vec![rect(10.05, 10.05, 10.1, 10.1)],
            vec![],
            n,
            w,
            r,
        );
        // Admin level 7 outside Südland means something else (a comarca):
        // the island level applies only in FX-SU.
        rel(
            31,
            &tags(&[("name", "Comarca Ulme")], "7"),
            vec![rect(10.3, 10.12, 10.38, 10.19)],
            vec![],
            n,
            w,
            r,
        );
        format!("<?xml version=\"1.0\"?>\n<osm version=\"0.6\">\n{nodes}{ways}{rels}</osm>\n")
    }

    fn levels() -> AreaLevels {
        AreaLevels::parse(
            r#"
[[country]]
iso = "FX"
name_en = "Fictionia"
levels = [
  { admin_level = 4, name = "Land", name_en = "State" },
  { admin_level = 5, name = "Bezirk" },
  { admin_level = 6, name = "Kreis", name_en = "District" },
  { admin_level = 7, name = "Insel", name_en = "Island", place = "island", only_in = ["FX-SU"] },
]
[[ready]]
id = "fictionia"
name = "Fiktionien"
name_en = "Fictionia"
worlds = ["fx/world"]
"#,
        )
        .unwrap()
    }

    /// A built world: 10.0 – 10.4 N, 10.0 – 10.3 E (Birke half built,
    /// Ceder and Douglasie not), 1 km tiles, every chunk 100 kB.
    fn world() -> WorldInput {
        world_in(Projection::local(10.2, 10.15))
    }

    /// The world in a given projection: every tile touching the region box.
    fn world_in(projection: Projection) -> WorldInput {
        let region = PackageRegion::bbox(10.0, 10.0, 10.4, 10.3);
        let origin = (10.2, 10.15);
        let c = [
            projection.project(region.north, region.west),
            projection.project(region.north, region.east),
            projection.project(region.south, region.east),
            projection.project(region.south, region.west),
        ];
        let (x0, x1) = (
            c.iter().map(|p| p[0]).fold(f64::MAX, f64::min),
            c.iter().map(|p| p[0]).fold(f64::MIN, f64::max),
        );
        let (z0, z1) = (
            c.iter().map(|p| p[1]).fold(f64::MAX, f64::min),
            c.iter().map(|p| p[1]).fold(f64::MIN, f64::max),
        );
        let mut tiles = Vec::new();
        for z in (z0 / 1000.0).floor() as i32..(z1 / 1000.0).ceil() as i32 {
            for x in (x0 / 1000.0).floor() as i32..(x1 / 1000.0).ceil() as i32 {
                tiles.push(((x, z), 100_000));
            }
        }
        let n = tiles.len() as u64;
        WorldInput {
            id: "fx/world".into(),
            name: "Fictionia".into(),
            version: 1,
            origin,
            projection,
            tile_size_m: 1000.0,
            region,
            file_bytes: n * 100_000 * 3,
            base_bytes: n * 100_000 * 2,
            tiles,
        }
    }

    fn built() -> (AreaIndex, Vec<String>) {
        let data = BoundaryData::parse_osm_xml(&fictionia_xml()).unwrap();
        let (bs, bad) = data.boundaries();
        assert!(bad.is_empty(), "{bad:?}");
        let opts = IndexOptions {
            world_version: "2026.12.05".into(),
            created_unix_s: 1_780_000_000,
            generator: "test".into(),
            ..IndexOptions::default()
        };
        build_index(&levels(), &bs, &[world()], &opts).unwrap()
    }

    #[test]
    fn the_tree_follows_the_level_table() {
        let (idx, notes) = built();
        let ids: Vec<&str> = idx.areas.iter().map(|a| a.id.as_str()).collect();
        // The neighbour and its district are not listed; Douglasie and
        // Ceder hold no built tile.
        assert!(!ids.contains(&"NX"));
        assert!(idx.areas.iter().all(|a| a.name != "Nachbarkreis"));
        assert!(
            idx.areas
                .iter()
                .all(|a| a.name != "Kreis Douglasie" && a.name != "Kreis Ceder")
        );
        let fx = idx.area("FX").unwrap();
        assert_eq!((fx.level, fx.parent.as_deref()), (0, None));
        assert_eq!(fx.display_name(), "Fictionia");
        let no = idx.area("FX-NO").unwrap();
        assert_eq!(
            (no.level, no.parent.as_deref(), no.admin_level),
            (1, Some("FX"), 4)
        );
        // The skipped level 5: the districts hang on the state.
        let ahorn = idx.areas.iter().find(|a| a.name == "Kreis Ahorn").unwrap();
        assert_eq!((ahorn.level, ahorn.parent.as_deref()), (3, Some("FX-NO")));
        assert_eq!(ahorn.id, "osm-r20");
        let eibe = idx.areas.iter().find(|a| a.name == "Kreis Eibe").unwrap();
        assert_eq!(eibe.parent.as_deref(), Some("FX-SU"));
        // The island by place=island, below its district.
        let fichte = idx.areas.iter().find(|a| a.name == "Insel Fichte").unwrap();
        assert_eq!(
            (fichte.level, fichte.parent.as_deref(), fichte.admin_level),
            (4, Some("osm-r24"), 0)
        );
        assert!(notes.iter().any(|n| n.contains("hold no built tile")));
        assert!(idx.areas.iter().all(|a| a.name != "Comarca Ulme"));
        // Südland's single district and its single island are folded.
        let c = idx.cascade(Some("FX-SU"));
        assert_eq!(
            c.path_line(),
            "Fictionia › Südland › Kreis Eibe › Insel Fichte"
        );
        // Nordland: "All" first, then Ahorn and Birke.
        let c = idx.cascade(Some("FX-NO"));
        let d = c.dropdowns.last().unwrap();
        assert_eq!(d.title, "Kreis");
        assert_eq!(d.options[0], ocw_world::area_index::Choice::All);
        assert_eq!(d.options.len(), 3);
    }

    #[test]
    fn names_local_and_english() {
        let (idx, _) = built();
        assert_eq!(
            idx.area("FX-NO").unwrap().display_name(),
            "Nordland (Northland)"
        );
        assert_eq!(idx.area("FX-SU").unwrap().display_name(), "Südland");
        // name:en equal to name is not repeated.
        let birke = idx.areas.iter().find(|a| a.name == "Kreis Birke").unwrap();
        assert_eq!(birke.name_en, None);
        assert_eq!(
            idx.area("FX-NO").unwrap().name_en.as_deref(),
            Some("Northland")
        );
        assert!(
            idx.attribution[0]
                .notice
                .contains("OpenStreetMap contributors")
        );
    }

    #[test]
    fn built_shares_and_tiles_match_the_hand_check() {
        let (idx, _) = built();
        let area = |name: &str| idx.areas.iter().find(|a| a.name == name).unwrap();
        // Kreis Birke is 10.2 – 10.4 E; the world ends at 10.3 E: half.
        let birke = area("Kreis Birke");
        assert!(
            (birke.built_share() - 0.5).abs() < 0.01,
            "{}",
            birke.built_share()
        );
        assert!(birke.label().contains("50 % built"), "{}", birke.label());
        // Its size by hand: 0.2° × 0.1° at 10.3 N.
        let km2 = 0.2 * 111.195 * 0.2 * 111.195 * 10.3f64.to_radians().cos();
        assert!(
            (birke.area_km2 - km2).abs() / km2 < 0.005,
            "{} vs {km2}",
            birke.area_km2
        );
        // Ahorn: fully built, its lake not counted.
        let ahorn = area("Kreis Ahorn");
        assert!(ahorn.fully_built());
        let lake = 0.05 * 111.195 * 0.05 * 111.195 * 10.275f64.to_radians().cos();
        assert!((ahorn.area_km2 - (km2 - lake)).abs() / km2 < 0.005);
        assert!((ahorn.built_km2 - ahorn.area_km2).abs() / ahorn.area_km2 < 0.01);
        // Fictionia is half built (10.0 – 10.3 of 10.0 – 10.6 E).
        assert!((idx.area("FX").unwrap().built_share() - 0.5).abs() < 0.01);
        // Birke's tiles reach the world's east edge; its margin lies in
        // Ahorn (west of it, within 2 km), never beyond the world.
        let w = &idx.worlds[0];
        let t = &birke.tiles[0];
        assert!(t.tiles.iter().all(|k| w.tiles.contains(k)));
        assert!(
            t.margin
                .iter()
                .all(|k| w.tiles.contains(k) && !t.tiles.contains(k))
        );
        let max_x = w.tiles.iter().map(|k| k.0).max().unwrap();
        assert!(t.tiles.iter().any(|k| k.0 == max_x));
        // The margin: within 2 km (3 tiles) of Birke's tiles, west of it
        // in Ahorn and south of it in Südland.
        let near = |k: (i32, i32)| {
            t.tiles
                .iter()
                .any(|b| (b.0 - k.0).abs() <= 3 && (b.1 - k.1).abs() <= 3)
        };
        assert!(t.margin.iter().all(near));
        let min_bx = t.tiles.iter().map(|k| k.0).min().unwrap();
        let max_bz = t.tiles.iter().map(|k| k.1).max().unwrap();
        assert!(t.margin.iter().any(|k| k.0 < min_bx));
        assert!(t.margin.iter().any(|k| k.1 > max_bz));
        // Sizes: every tile counts 300 kB (chunk + its share of the base).
        assert!(w.tile_bytes.iter().all(|&b| b == 300_000));
        assert_eq!(
            birke.bytes,
            (t.tiles.len() + t.margin.len()) as u64 * 300_000
        );
        // The whole world is the ready-made region, all tiles.
        let r = &idx.ready_made[0];
        assert_eq!(r.display_name(), "Fictionia");
        assert_eq!(r.bytes, w.file_bytes);
    }

    #[test]
    fn a_world_in_utm_measures_the_same() {
        // 4.7.3 KP: a package in UTM metres (zone 32N here, far from its
        // central meridian at 10 E – the convergence turns the box).
        let data = BoundaryData::parse_osm_xml(&fictionia_xml()).unwrap();
        let (bs, _) = data.boundaries();
        let utm = world_in(Projection::utm_around(10.2, 10.15));
        let opts = IndexOptions::default();
        let (idx, _) = build_index(&levels(), &bs, &[utm], &opts).unwrap();
        let (local, _) = built();
        for name in ["Kreis Ahorn", "Kreis Birke", "Kreis Eibe"] {
            let a = idx.areas.iter().find(|a| a.name == name).unwrap();
            let b = local.areas.iter().find(|a| a.name == name).unwrap();
            assert!((a.built_share() - b.built_share()).abs() < 0.01, "{name}");
        }
    }

    #[test]
    fn outlines_are_simplified_within_100_m_with_holes_kept() {
        // A wiggly ring: 2,000 points on a circle of 5 km with 20 m noise.
        let ring: Vec<(f64, f64)> = (0..2000)
            .map(|i| {
                let a = f64::from(i) / 2000.0 * std::f64::consts::TAU;
                let r = 5000.0 + if i % 2 == 0 { 20.0 } else { -20.0 };
                (
                    47.0 + r * a.sin() / 111_195.0,
                    8.0 + r * a.cos() / (111_195.0 * 47f64.to_radians().cos()),
                )
            })
            .collect();
        let s = simplify_latlon(&ring, 100.0);
        assert!(s.len() < 200 && s.len() >= 3, "{}", s.len());
        // Every original point lies within 100 m (+ rounding) of the
        // simplified ring.
        let m = |p: [f64; 2]| {
            [
                p[1] * 111_195.0 * 47f64.to_radians().cos(),
                p[0] * 111_195.0,
            ]
        };
        for &(lat, lon) in &ring {
            let p = m([lat, lon]);
            let d = (0..s.len())
                .map(|i| {
                    let (a, b) = (m(s[i]), m(s[(i + 1) % s.len()]));
                    let (dx, dz) = (b[0] - a[0], b[1] - a[1]);
                    let t = (((p[0] - a[0]) * dx + (p[1] - a[1]) * dz) / (dx * dx + dz * dz))
                        .clamp(0.0, 1.0);
                    ((p[0] - a[0] - t * dx).powi(2) + (p[1] - a[1] - t * dz).powi(2)).sqrt()
                })
                .fold(f64::MAX, f64::min);
            assert!(d <= 102.0, "{d}");
        }
        // A tiny ring keeps a triangle.
        let tiny = [
            (47.0, 8.0),
            (47.0001, 8.0),
            (47.0001, 8.0001),
            (47.0, 8.0001),
            (47.00005, 8.00005),
        ];
        assert_eq!(simplify_latlon(&tiny, 100.0).len(), 3);
        // Ahorn's lake stays a hole of its outline.
        let (idx, _) = built();
        let ahorn = idx.areas.iter().find(|a| a.name == "Kreis Ahorn").unwrap();
        assert_eq!(ahorn.outline[0].holes.len(), 1);
        assert!(!ahorn.contains(10.27, 10.07));
        assert!(ahorn.contains(10.35, 10.15));
    }

    #[test]
    fn incomplete_relations_are_reported_not_guessed() {
        let xml = fictionia_xml().replacen("<way id=\"1001\">", "<way id=\"9001\">", 1);
        let (bs, bad) = BoundaryData::parse_osm_xml(&xml).unwrap().boundaries();
        assert_eq!(bad.len(), 1);
        assert_eq!(bad[0].relation, 1);
        assert_eq!(bad[0].missing_ways, 1);
        assert!(!bs.iter().any(|b| b.relation == 1));
        // Fictionia's border is worth fetching whole; a level the table
        // does not list or a box far away is not.
        assert!(bad[0].wanted(&levels(), &[], &[]));
        let (full, _) = BoundaryData::parse_osm_xml(&fictionia_xml())
            .unwrap()
            .boundaries();
        let fx: Vec<&Boundary> = full.iter().filter(|b| b.relation == 1).collect();
        let near = [[10.0, 10.0, 10.5, 10.5]];
        let mut district = bad[0].clone();
        district.admin_level = "6".into();
        assert_eq!(district.bbox, None); // its only way is missing
        district.bbox = Some([10.0, 10.0, 10.4, 10.6]);
        district.sample = vec![(10.1, 10.1), (10.2, 10.3), (10.3, 10.5)];
        assert!(district.wanted(&levels(), &near, &fx));
        // Not before its country's border is known; not far away.
        assert!(!district.wanted(&levels(), &near, &[]));
        assert!(!district.wanted(&levels(), &[[40.0, 10.0, 40.5, 10.5]], &fx));
        // A neighbour's district: its nodes lie beyond the border.
        let mut neighbour = district.clone();
        neighbour.sample = vec![(10.1, 10.7), (10.2, 10.8), (10.1, 10.5)];
        assert!(!neighbour.wanted(&levels(), &near, &fx));
        // A level the country it lies in does not have (only another
        // listed country has level 7): not fetched.
        let mut lvl = levels();
        lvl.countries[0].levels.retain(|l| l.admin_level != 7);
        let mut other = lvl.countries[0].clone();
        other.iso = "NX".into();
        other.levels = levels().countries[0].levels.clone();
        lvl.countries.push(other);
        let mut seven = district.clone();
        seven.admin_level = "7".into();
        assert!(seven.wanted(&levels(), &near, &fx));
        assert!(!seven.wanted(&lvl, &near, &fx));
        district.tags.insert("ISO3166-2".into(), "NX-AB".into());
        assert!(!district.wanted(&levels(), &near, &fx));
        district.admin_level = "8".into();
        assert!(!district.wanted(&levels(), &[], &fx));
        // A full download of the relation (merged) completes it.
        let mut d = BoundaryData::parse_osm_xml(&xml).unwrap();
        d.merge(BoundaryData::parse_osm_xml(&fictionia_xml()).unwrap());
        assert!(d.boundaries().1.is_empty());
    }

    #[test]
    fn clipping_and_areas() {
        // A concave "U" clipped to a box: exact area.
        let u = vec![
            [0.0, 0.0],
            [30.0, 0.0],
            [30.0, 30.0],
            [20.0, 30.0],
            [20.0, 10.0],
            [10.0, 10.0],
            [10.0, 30.0],
            [0.0, 30.0],
        ];
        assert_eq!(ring_area(&u), 700.0);
        let c = clip_ring(&u, [5.0, 5.0, 25.0, 35.0]);
        assert!((ring_area(&c) - (5.0 * 25.0 + 10.0 * 5.0 + 5.0 * 25.0)).abs() < 1e-9);
        // Spherical area of 1° × 1° at the equator ≈ 12,364 km².
        let sq = [(0.0, 0.0), (0.0, 1.0), (1.0, 1.0), (1.0, 0.0)];
        assert!((spherical_area_m2(&sq) / 1e6 - 12_364.0).abs() < 15.0);
    }
}
