//! Land use for world packages (spec §4.6 step 2): OSM areas classified
//! into [`LandClass`]es, rasterised per tile into the splat map (a class per
//! cell, highest priority wins), and water surfaces: a level at the terrain
//! vertices in water, with the terrain carved below it.
//!
//! **The sea** ([`sea`]): OSM has no sea polygons, only `natural=coastline`
//! ways with the land on their left. Closed coastline rings (islands) are
//! cut out of a frame around the package, which leaves the sea as one
//! water area with a fixed level ([`SEA_LEVEL_M`]) instead of the mean of
//! the ground around it.

use std::collections::BTreeMap;

use ocw_world::landuse::{LandClass, LandUse, LandUseTile};
use ocw_world::package::{TileKey, WorldPackage};

use crate::areas::{AreaData, OsmArea};
use crate::osm::Tags;
use crate::projection::Projection;

/// Default land-use cells per 1 km tile side (5 m cells).
pub const CELLS: u32 = 200;
/// Rivers at least this wide get a water surface; narrower water lines
/// (streams, ditches) only colour the ground.
pub const SURFACE_MIN_WIDTH_M: f64 = 8.0;
/// The water level at a vertex is the mean terrain height of the water
/// vertices within this many grid steps.
pub const LEVEL_RADIUS: i64 = 5;
/// The terrain under water lies this far below the water surface.
pub const WATER_DEPTH_M: f64 = 1.0;
/// Level of the sea surface: 0 m of the elevation model's height datum
/// (the official DTMs are in orthometric heights above mean sea level).
pub const SEA_LEVEL_M: f64 = 0.0;
/// The sea floor lies at least this far below the sea surface.
pub const SEA_DEPTH_M: f64 = 2.0;
/// Land vertices next to the sea stand at least this far above it, so the
/// shore does not flicker where the DTM is flat at 0 m (beaches, harbour
/// quays; the IGN MDT05 sets the sea next to the coast to 0 m).
pub const SHORE_CLEARANCE_M: f64 = 0.3;

/// An area in local metres with its class; even-odd fill over all rings
/// (holes are inner rings).
#[derive(Debug, Clone, PartialEq)]
pub struct Area {
    pub class: LandClass,
    pub rings: Vec<Vec<[f64; 2]>>,
    /// min x, min z, max x, max z.
    pub bbox: [f64; 4],
    /// A fixed water level (the sea); `None`: water areas take the mean
    /// ground height around each vertex (lakes).
    pub level: Option<f64>,
}

impl Area {
    pub fn new(class: LandClass, rings: Vec<Vec<[f64; 2]>>) -> Self {
        let mut bbox = [
            f64::INFINITY,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::NEG_INFINITY,
        ];
        for p in rings.iter().flatten() {
            bbox = [
                bbox[0].min(p[0]),
                bbox[1].min(p[1]),
                bbox[2].max(p[0]),
                bbox[3].max(p[1]),
            ];
        }
        Self {
            class,
            rings,
            bbox,
            level: None,
        }
    }

    /// Sea: water with the fixed level [`SEA_LEVEL_M`].
    pub fn sea(rings: Vec<Vec<[f64; 2]>>) -> Self {
        Self {
            level: Some(SEA_LEVEL_M),
            ..Self::new(LandClass::Water, rings)
        }
    }
}

/// What [`sea`] found.
#[derive(Debug, Clone, PartialEq)]
pub struct Sea {
    /// The sea area (frame minus islands), if the coast is known.
    pub area: Option<Area>,
    /// Closed coastline rings in the frame (islands, islets).
    pub islands: usize,
    /// Coastline pieces in the frame that do not close.
    pub open: usize,
}

/// The sea within `frame` (min x, min z, max x, max z in local metres)
/// from the coastline of `data`: the frame minus every closed coastline
/// ring that reaches into it (even-odd fill, so islands are holes; lakes
/// on them stay land use). Without coastline in the frame there is no
/// sea. Coastline pieces that do not close (a mainland coast cut by the
/// extract) would need closing along the frame: until that is done, such
/// a frame gets no sea at all rather than a wrong one.
pub fn sea(data: &AreaData, proj: &Projection, frame: [f64; 4]) -> Sea {
    let (rings, open) = data.coastlines();
    let project = |ring: &Vec<(f64, f64)>| -> Vec<[f64; 2]> {
        ring.iter()
            .map(|&(lat, lon)| proj.project(lat, lon))
            .collect()
    };
    let in_frame = |pts: &[[f64; 2]]| {
        let a = Area::new(LandClass::Water, vec![pts.to_vec()]);
        overlaps(a.bbox, frame, 0.0)
    };
    let islands: Vec<Vec<[f64; 2]>> = rings.iter().map(project).filter(|r| in_frame(r)).collect();
    let open = open.iter().map(project).filter(|r| in_frame(r)).count();
    let area = (open == 0 && !islands.is_empty()).then(|| {
        let [x0, z0, x1, z1] = frame;
        let mut all = vec![vec![[x0, z0], [x1, z0], [x1, z1], [x0, z1]]];
        all.extend(islands.iter().cloned());
        Area::sea(all)
    });
    Sea {
        area,
        islands: islands.len(),
        open,
    }
}

/// A river or stream: a centreline with a width.
#[derive(Debug, Clone, PartialEq)]
pub struct WaterLine {
    pub points: Vec<[f64; 2]>,
    pub width_m: f64,
}

/// Land class of an OSM area from its tags, `None` for areas that are not
/// land use (buildings, admin areas, …).
pub fn classify(tags: &Tags) -> Option<LandClass> {
    let t = |k: &str| tags.get(k).map(String::as_str);
    if t("natural") == Some("water")
        || matches!(t("waterway"), Some("riverbank" | "dock"))
        || matches!(t("landuse"), Some("reservoir" | "basin"))
        || t("leisure") == Some("swimming_area")
    {
        return Some(LandClass::Water);
    }
    if let Some(n) = t("natural") {
        let c = match n {
            "wood" => Some(LandClass::Forest),
            "grassland" | "heath" | "fell" => Some(LandClass::Meadow),
            "scrub" | "shrubbery" => Some(LandClass::Scrub),
            "wetland" => Some(LandClass::Wetland),
            "bare_rock" | "rock" => Some(LandClass::Rock),
            "scree" | "shingle" => Some(LandClass::Scree),
            "glacier" => Some(LandClass::Glacier),
            "sand" | "beach" | "mud" => Some(LandClass::Bare),
            _ => None,
        };
        if c.is_some() {
            return c;
        }
    }
    if let Some(l) = t("landuse") {
        let c = match l {
            "forest" => Some(LandClass::Forest),
            "meadow" | "grass" | "village_green" | "recreation_ground" => Some(LandClass::Meadow),
            "farmland" | "plant_nursery" | "greenhouse_horticulture" => Some(LandClass::Farmland),
            "orchard" => Some(LandClass::Orchard),
            "vineyard" => Some(LandClass::Vineyard),
            "residential" | "farmyard" => Some(LandClass::Residential),
            "commercial" | "retail" => Some(LandClass::Commercial),
            "industrial" | "railway" | "garages" | "military" | "port" | "harbour" => {
                Some(LandClass::Industrial)
            }
            "cemetery" | "allotments" => Some(LandClass::Park),
            "quarry" | "landfill" | "construction" | "brownfield" => Some(LandClass::Bare),
            _ => None,
        };
        if c.is_some() {
            return c;
        }
    }
    match t("leisure") {
        Some(
            "park" | "garden" | "golf_course" | "pitch" | "playground" | "recreation_ground"
            | "dog_park" | "miniature_golf",
        ) => Some(LandClass::Park),
        _ => None,
    }
}

/// Width of a waterway line in metres (`width` tag or a default by type);
/// `None` for lines that are not drawn (dams, weirs, underground).
pub fn waterway_width(tags: &Tags) -> Option<f64> {
    if covered_waterway(tags) {
        return None;
    }
    channel_width(tags).map(|(width, _)| width)
}

pub(crate) fn covered_waterway(tags: &Tags) -> bool {
    tags.get("tunnel").is_some_and(|v| v != "no")
        || tags.get("location").is_some_and(|v| v == "underground")
}

/// Nominal metres and whether the width came from a usable OSM tag.
/// A covered run still connects the two open ends of a channel.
pub(crate) fn channel_width(tags: &Tags) -> Option<(f64, bool)> {
    let width = tags
        .get("width")
        .and_then(|w| crate::buildings::parse_length(w))
        .filter(|w| (0.1..=500.0).contains(w));
    let default = match tags.get("waterway")?.as_str() {
        "river" => 12.0,
        "canal" => 6.0,
        "stream" => 2.0,
        // Ditches and drains are mostly gutters a hand wide (Freiburg's
        // Bächle run along every old-town street): drawn at least a cell
        // diagonal wide they covered whole towns in water. Only those
        // tagged as wide channels are drawn.
        "ditch" | "drain" => return width.filter(|w| *w >= MIN_DRAIN_WIDTH_M).map(|w| (w, true)),
        _ => return None,
    };
    let width = width.filter(|w| *w >= 0.3);
    Some((width.unwrap_or(default), width.is_some()))
}

/// Ditches and drains narrower than this (or without a `width`) are left
/// out of the land use.
pub const MIN_DRAIN_WIDTH_M: f64 = 2.0;

/// Spacing of the points at which [`uncovered_lines`] tests a wide water
/// line against the water areas (m).
pub const COVER_STEP_M: f64 = 5.0;

/// A water line or a part of one ([`uncovered_lines`]); a `cut` end
/// (start, end) lies in a water area and the band ends square there
/// instead of round, so it does not spill beside the area.
#[derive(Debug, Clone, PartialEq)]
pub struct LinePiece {
    pub line: WaterLine,
    pub cut: [bool; 2],
}

impl LinePiece {
    /// A whole line (round ends).
    pub fn whole(line: WaterLine) -> Self {
        Self {
            line,
            cut: [false, false],
        }
    }

    /// Whether `p` lies behind a cut end: beyond the line square to the
    /// piece's first (last) segment through its first (last) point.
    pub fn beyond_cut(&self, p: [f64; 2]) -> bool {
        let pts = &self.line.points;
        if pts.len() < 2 {
            return false;
        }
        let behind = |e: [f64; 2], inner: [f64; 2]| {
            (p[0] - e[0]) * (e[0] - inner[0]) + (p[1] - e[1]) * (e[1] - inner[1]) > 0.0
        };
        let n = pts.len();
        (self.cut[0] && behind(pts[0], pts[1])) || (self.cut[1] && behind(pts[n - 1], pts[n - 2]))
    }

    /// Distance from `p` to the centre line, `None` behind a cut end.
    pub fn distance(&self, p: [f64; 2]) -> Option<f64> {
        if self.beyond_cut(p) {
            return None;
        }
        self.line
            .points
            .windows(2)
            .map(|w| crate::spatial::foot_on_segment(p, w[0], w[1]).0)
            .min_by(f64::total_cmp)
    }
}

/// The wide water lines (at least [`SURFACE_MIN_WIDTH_M`]) cut to the
/// parts that run outside every water area of `areas` (and the sea):
/// where a river is drawn as an area, the area is its surface, not the
/// band of the line's `width` around its centre line. (The Rhine at Wörth,
/// 2026-12-05: its line, tagged `width=200`, runs 90 m from the west
/// bank, so the band covered the dike, the meadow and a factory beside
/// the river – water on land; the riverbank area is narrower there.)
/// Each part reaches one test point into the water it meets and ends
/// square there ([`LinePiece::cut`]), so the surface stays joined to the
/// area's without spilling beside it; a gap in the water areas shorter
/// than the line's width with water on both sides (an island, a weir, a
/// mapping gap) is no part. Narrower lines are returned whole (their band
/// lies within a grid cell or two).
pub fn uncovered_lines(areas: &[Area], sea: Option<&Area>, lines: &[WaterLine]) -> Vec<LinePiece> {
    let water: Vec<&Area> = areas
        .iter()
        .chain(sea)
        .filter(|a| a.class == LandClass::Water)
        .collect();
    let mut out = Vec::with_capacity(lines.len());
    for l in lines {
        if l.width_m < SURFACE_MIN_WIDTH_M || l.points.len() < 2 {
            out.push(LinePiece::whole(l.clone()));
            continue;
        }
        let lb = Area::new(LandClass::Water, vec![l.points.clone()]).bbox;
        let near: Vec<&&Area> = water.iter().filter(|a| overlaps(a.bbox, lb, 0.0)).collect();
        if near.is_empty() {
            out.push(LinePiece::whole(l.clone()));
            continue;
        }
        let pts = crate::profile::resample(&l.points, COVER_STEP_M);
        let inside: Vec<bool> = pts
            .iter()
            .map(|&p| {
                near.iter().any(|a| {
                    overlaps(a.bbox, [p[0], p[1], p[0], p[1]], 0.0)
                        && crate::areas::inside_rings(p, &a.rings)
                })
            })
            .collect();
        let mut j = 0;
        while j < pts.len() {
            if inside[j] {
                j += 1;
                continue;
            }
            let first = j;
            while j < pts.len() && !inside[j] {
                j += 1;
            }
            // Points first..j are outside; water before and after?
            let cut = [first > 0, j < pts.len()];
            let (a, b) = (first.saturating_sub(1), j.min(pts.len() - 1));
            let len: f64 = pts[a..=b]
                .windows(2)
                .map(|w| (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1]))
                .sum();
            if (cut[0] && cut[1] && len < l.width_m) || b <= a {
                continue;
            }
            out.push(LinePiece {
                line: WaterLine {
                    points: pts[a..=b].to_vec(),
                    width_m: l.width_m,
                },
                cut,
            });
        }
    }
    out
}

/// The classified areas and water lines of an extract, in local metres.
pub fn extract(data: &AreaData, proj: &Projection) -> (Vec<Area>, Vec<WaterLine>) {
    let project = |ring: &Vec<(f64, f64)>| -> Vec<[f64; 2]> {
        ring.iter()
            .map(|&(lat, lon)| proj.project(lat, lon))
            .collect()
    };
    let areas = data
        .areas()
        .into_iter()
        .filter_map(|a: OsmArea| {
            let class = classify(a.tags)?;
            let rings = a.outer.iter().chain(&a.inner).map(project).collect();
            Some(Area::new(class, rings))
        })
        .collect();
    let lines = data
        .waterways()
        .into_iter()
        .filter_map(|(w, pts)| {
            Some(WaterLine {
                width_m: waterway_width(&w.tags)?,
                points: pts
                    .iter()
                    .map(|&(lat, lon)| proj.project(lat, lon))
                    .collect(),
            })
        })
        .collect();
    (areas, lines)
}

/// A regular grid of sample points: `(i, k)` at `origin + (i, k)·spacing`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Grid {
    pub origin: [f64; 2],
    pub spacing: f64,
    pub nx: usize,
    pub nz: usize,
}

impl Grid {
    fn bbox(&self) -> [f64; 4] {
        [
            self.origin[0],
            self.origin[1],
            self.origin[0] + (self.nx - 1) as f64 * self.spacing,
            self.origin[1] + (self.nz - 1) as f64 * self.spacing,
        ]
    }
}

fn overlaps(a: [f64; 4], b: [f64; 4], margin: f64) -> bool {
    a[0] <= b[2] + margin && b[0] <= a[2] + margin && a[1] <= b[3] + margin && b[1] <= a[3] + margin
}

fn set(out: &mut [LandClass], i: usize, c: LandClass) {
    if c.priority() > out[i].priority() {
        out[i] = c;
    }
}

/// Fills an area into the grid by scanlines (even-odd over all rings, a
/// sample on the left edge of a span is inside, on the right edge outside).
fn fill_area(out: &mut [LandClass], g: &Grid, area: &Area) {
    let mut rows: Vec<Vec<f64>> = vec![Vec::new(); g.nz];
    for ring in &area.rings {
        let n = ring.len();
        for j in 0..n {
            let (a, b) = (ring[j], ring[(j + 1) % n]);
            if a[1] == b[1] {
                continue;
            }
            let (lo, hi) = (a[1].min(b[1]), a[1].max(b[1]));
            let k0 = ((lo - g.origin[1]) / g.spacing).ceil().max(0.0) as usize;
            let k1 = ((hi - g.origin[1]) / g.spacing).ceil().min(g.nz as f64);
            if k1 <= 0.0 {
                continue;
            }
            for (k, row) in rows.iter_mut().enumerate().take(k1 as usize).skip(k0) {
                let z = g.origin[1] + k as f64 * g.spacing;
                let t = (z - a[1]) / (b[1] - a[1]);
                row.push(a[0] + t * (b[0] - a[0]));
            }
        }
    }
    for (k, row) in rows.iter_mut().enumerate() {
        row.sort_by(f64::total_cmp);
        for span in row.as_chunks::<2>().0 {
            let i0 = ((span[0] - g.origin[0]) / g.spacing).ceil().max(0.0);
            let i1 = ((span[1] - g.origin[0]) / g.spacing)
                .ceil()
                .min(g.nx as f64);
            for i in i0 as usize..i1.max(0.0) as usize {
                set(out, k * g.nx + i, area.class);
            }
        }
    }
}

/// Marks the samples within half the width of a water line (at least
/// `min_half` m) as water.
fn fill_line(out: &mut [LandClass], g: &Grid, piece: &LinePiece, min_half: f64) {
    let line = &piece.line;
    let half = (line.width_m / 2.0).max(min_half);
    for w in line.points.windows(2) {
        let (a, b) = (w[0], w[1]);
        let ab = [b[0] - a[0], b[1] - a[1]];
        let len2 = ab[0] * ab[0] + ab[1] * ab[1];
        let range = |lo: f64, hi: f64, o: f64, n: usize| {
            let i0 = ((lo - half - o) / g.spacing).ceil().max(0.0) as usize;
            let i1 = (((hi + half - o) / g.spacing).floor() + 1.0).clamp(0.0, n as f64) as usize;
            i0..i1
        };
        for k in range(a[1].min(b[1]), a[1].max(b[1]), g.origin[1], g.nz) {
            for i in range(a[0].min(b[0]), a[0].max(b[0]), g.origin[0], g.nx) {
                let p = [
                    g.origin[0] + i as f64 * g.spacing,
                    g.origin[1] + k as f64 * g.spacing,
                ];
                if piece.beyond_cut(p) {
                    continue;
                }
                let t = if len2 > 0.0 {
                    (((p[0] - a[0]) * ab[0] + (p[1] - a[1]) * ab[1]) / len2).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let d2 = (p[0] - a[0] - ab[0] * t).powi(2) + (p[1] - a[1] - ab[1] * t).powi(2);
                if d2 <= half * half {
                    set(out, k * g.nx + i, LandClass::Water);
                }
            }
        }
    }
}

/// Classes at the grid samples: every area and water line, the highest
/// priority wins.
pub fn rasterise(g: &Grid, areas: &[&Area], lines: &[&WaterLine]) -> Vec<LandClass> {
    let pieces: Vec<LinePiece> = lines
        .iter()
        .map(|l| LinePiece::whole((*l).clone()))
        .collect();
    rasterise_pieces(g, areas, &pieces.iter().collect::<Vec<_>>())
}

/// [`rasterise`] with water line pieces ([`uncovered_lines`]).
pub fn rasterise_pieces(g: &Grid, areas: &[&Area], lines: &[&LinePiece]) -> Vec<LandClass> {
    let mut out = vec![LandClass::Default; g.nx * g.nz];
    let bbox = g.bbox();
    for a in areas.iter().filter(|a| overlaps(a.bbox, bbox, 0.0)) {
        fill_area(&mut out, g, a);
    }
    for l in lines {
        // At least half a cell diagonal, so thin lines stay connected.
        fill_line(&mut out, g, l, g.spacing * 0.71);
    }
    out
}

/// The 8 neighbours of a grid vertex.
const NEIGHBOURS: [(i64, i64); 8] = [
    (-1, -1),
    (0, -1),
    (1, -1),
    (-1, 0),
    (1, 0),
    (-1, 1),
    (0, 1),
    (1, 1),
];

/// One tile's land use and its changed heights (vertex index, height):
/// carved under water, raised on the sea shore.
type TileResult = (TileKey, LandUseTile, Vec<(u32, f32)>);

/// What [`add_landuse`] did.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LandUseStats {
    pub areas: usize,
    pub water_lines: usize,
    /// Cells per class over all tiles (indexed by class code).
    pub cells: Vec<usize>,
    /// Terrain vertices under water (carved) and with a water level.
    pub water_vertices: usize,
    pub level_vertices: usize,
}

/// Adds the land use (section `LUSE`) to a package and carves the terrain
/// under water surfaces. `cells` per tile side.
pub fn add_landuse(
    pkg: &mut WorldPackage,
    areas: &[Area],
    lines: &[WaterLine],
    cells: u32,
) -> LandUseStats {
    add_landuse_with_sea(pkg, areas, None, lines, cells)
}

/// [`add_landuse`] with the sea (from [`sea`]) as one more area, kept
/// apart from `areas` by the caller.
pub fn add_landuse_with_sea(
    pkg: &mut WorldPackage,
    areas: &[Area],
    sea: Option<&Area>,
    lines: &[WaterLine],
    cells: u32,
) -> LandUseStats {
    let size = f64::from(pkg.tile_size_m);
    let n = pkg.samples as usize;
    let sp = pkg.spacing_m();
    let margin = (LEVEL_RADIUS + 1) as usize;
    let ext = n + 2 * margin;
    let cell = size / f64::from(cells);
    let line_count = lines.len();
    // Where a river is drawn as an area, the area is its surface.
    let lines = &uncovered_lines(areas, sea, lines)[..];
    let line_bbox: Vec<[f64; 4]> = lines
        .iter()
        .map(|LinePiece { line: l, .. }| {
            let a = Area::new(LandClass::Water, vec![l.points.clone()]);
            let h = l.width_m / 2.0 + sp;
            [a.bbox[0] - h, a.bbox[1] - h, a.bbox[2] + h, a.bbox[3] + h]
        })
        .collect();
    let keys: Vec<TileKey> = pkg.tiles.keys().copied().collect();
    let heights = |gi: i64, gk: i64| -> Option<f64> {
        let step = (n - 1) as i64;
        let key = TileKey {
            x: gi.div_euclid(step) as i32,
            z: gk.div_euclid(step) as i32,
        };
        let (i, k) = (gi.rem_euclid(step) as usize, gk.rem_euclid(step) as usize);
        if let Some(t) = pkg.tiles.get(&key) {
            return Some(f64::from(t.heights[k * n + i]));
        }
        // The last row / column of a tile at the edge of the package (no
        // tile beyond it) is the first of the missing one: take it from the
        // tile that has it, so edge vertices get water too.
        let (left, up) = (i == 0, k == 0);
        let from = |dx: i32, dz: i32, ii: usize, kk: usize| {
            pkg.tiles
                .get(&TileKey {
                    x: key.x - dx,
                    z: key.z - dz,
                })
                .map(|t| f64::from(t.heights[kk * n + ii]))
        };
        let last = n - 1;
        match (left, up) {
            (true, true) => from(1, 1, last, last)
                .or_else(|| from(1, 0, last, 0))
                .or_else(|| from(0, 1, 0, last)),
            (true, false) => from(1, 0, last, k),
            (false, true) => from(0, 1, i, last),
            (false, false) => None,
        }
    };
    let tile_work = |key: TileKey| {
        let o = key.origin(size);
        let tb = [o[0], o[1], o[0] + size, o[1] + size];
        let m = margin as f64 * sp;
        let here: Vec<&Area> = areas
            .iter()
            .chain(sea)
            .filter(|a| overlaps(a.bbox, tb, m))
            .collect();
        let lines_here: Vec<&LinePiece> = lines
            .iter()
            .zip(&line_bbox)
            .filter(|(_, b)| overlaps(**b, tb, m))
            .map(|(l, _)| l)
            .collect();
        let classes = rasterise_pieces(
            &Grid {
                origin: [o[0] + cell / 2.0, o[1] + cell / 2.0],
                spacing: cell,
                nx: cells as usize,
                nz: cells as usize,
            },
            &here,
            &lines_here,
        );
        // Water surfaces: water polygons and wide rivers on the vertex grid
        // with a margin (levels are means over a neighbourhood); the sea
        // has its fixed level.
        let water_areas: Vec<&Area> = here
            .iter()
            .filter(|a| a.class == LandClass::Water && a.level.is_none())
            .copied()
            .collect();
        let seas: Vec<&Area> = here
            .iter()
            .filter(|a| a.class == LandClass::Water && a.level.is_some())
            .copied()
            .collect();
        let wide: Vec<&LinePiece> = lines_here
            .iter()
            .filter(|l| l.line.width_m >= SURFACE_MIN_WIDTH_M)
            .copied()
            .collect();
        let mut water = Vec::new();
        let mut carved = Vec::new();
        if !water_areas.is_empty() || !wide.is_empty() || !seas.is_empty() {
            let g = Grid {
                origin: [o[0] - m, o[1] - m],
                spacing: sp,
                nx: ext,
                nz: ext,
            };
            let mut mask = vec![LandClass::Default; ext * ext];
            for a in &water_areas {
                fill_area(&mut mask, &g, a);
            }
            for l in &wide {
                fill_line(&mut mask, &g, l, 0.0);
            }
            let mut sea_level: Vec<Option<f64>> = vec![None; ext * ext];
            for a in &seas {
                let mut m = vec![LandClass::Default; ext * ext];
                fill_area(&mut m, &g, a);
                for (j, c) in m.iter().enumerate() {
                    if *c == LandClass::Water {
                        sea_level[j] = a.level;
                    }
                }
            }
            let (gi0, gk0) = (
                i64::from(key.x) * (n as i64 - 1) - margin as i64,
                i64::from(key.z) * (n as i64 - 1) - margin as i64,
            );
            let h: Vec<Option<f64>> = (0..ext * ext)
                .map(|j| heights(gi0 + (j % ext) as i64, gk0 + (j / ext) as i64))
                .collect();
            // Lakes and rivers (the sea is not part of their mean level).
            let is_water = |i: usize, k: usize| {
                mask[k * ext + i] == LandClass::Water
                    && sea_level[k * ext + i].is_none()
                    && h[k * ext + i].is_some()
            };
            let sea_at = |i: usize, k: usize| -> Option<f64> {
                sea_level[k * ext + i].filter(|_| h[k * ext + i].is_some())
            };
            let r = LEVEL_RADIUS;
            let level = |i: usize, k: usize| -> Option<f64> {
                if let Some(l) = sea_at(i, k) {
                    return Some(l);
                }
                if !is_water(i, k) {
                    return None;
                }
                let (mut sum, mut count) = (0.0, 0);
                for dk in -r..=r {
                    for di in -r..=r {
                        if di * di + dk * dk > r * r {
                            continue;
                        }
                        let (ii, kk) = (i as i64 + di, k as i64 + dk);
                        if ii < 0 || kk < 0 || ii >= ext as i64 || kk >= ext as i64 {
                            continue;
                        }
                        let (ii, kk) = (ii as usize, kk as usize);
                        if is_water(ii, kk) {
                            sum += h[kk * ext + ii].expect("water has a height");
                            count += 1;
                        }
                    }
                }
                Some(sum / f64::from(count))
            };
            for k in 0..n {
                for i in 0..n {
                    let (ei, ek) = (i + margin, k + margin);
                    let idx = (k * n + i) as u32;
                    if let Some(l) = level(ei, ek) {
                        water.push((idx, l as f32));
                        let hv = h[ek * ext + ei].expect("water has a height");
                        let depth = if sea_at(ei, ek).is_some() {
                            SEA_DEPTH_M
                        } else {
                            WATER_DEPTH_M
                        };
                        carved.push((idx, hv.min(l - depth) as f32));
                        continue;
                    }
                    let near: Vec<f64> = NEIGHBOURS
                        .iter()
                        .filter_map(|&(di, dk): &(i64, i64)| {
                            level((ei as i64 + di) as usize, (ek as i64 + dk) as usize)
                        })
                        .collect();
                    if !near.is_empty() {
                        let l = near.iter().sum::<f64>() / near.len() as f64;
                        water.push((idx, l as f32));
                        // The shore of the sea rises out of it.
                        let shore = NEIGHBOURS.iter().find_map(|&(di, dk)| {
                            sea_at((ei as i64 + di) as usize, (ek as i64 + dk) as usize)
                        });
                        if let (Some(sl), Some(hv)) = (shore, h[ek * ext + ei])
                            && hv < sl + SHORE_CLEARANCE_M
                        {
                            carved.push((idx, (sl + SHORE_CLEARANCE_M) as f32));
                        }
                    }
                }
            }
        }
        (key, LandUseTile { classes, water }, carved)
    };
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get());
    let chunk = keys.len().div_ceil(threads).max(1);
    let results: Vec<TileResult> = std::thread::scope(|s| {
        let handles: Vec<_> = keys
            .chunks(chunk)
            .map(|part| {
                let work = &tile_work;
                s.spawn(move || part.iter().map(|&k| work(k)).collect::<Vec<_>>())
            })
            .collect();
        handles
            .into_iter()
            .flat_map(|h| h.join().expect("land-use thread"))
            .collect()
    });
    let mut stats = LandUseStats {
        areas: areas.len(),
        water_lines: line_count,
        cells: vec![0; LandClass::ALL.len()],
        ..Default::default()
    };
    let mut tiles = BTreeMap::new();
    for (key, lt, carved) in results {
        stats.water_vertices += carved.len();
        stats.level_vertices += lt.water.len();
        for c in &lt.classes {
            stats.cells[usize::from(c.code())] += 1;
        }
        let t = pkg.tiles.get_mut(&key).expect("tile exists");
        for (i, h) in carved {
            t.heights[i as usize] = h;
        }
        tiles.insert(key, lt);
    }
    pkg.landuse = Some(LandUse { cells, tiles });
    stats
}

#[cfg(test)]
mod tests {
    use super::*;
    use ocw_world::package::Tile;

    fn tags(pairs: &[(&str, &str)]) -> Tags {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    fn square(x0: f64, z0: f64, x1: f64, z1: f64) -> Vec<[f64; 2]> {
        vec![[x0, z0], [x1, z0], [x1, z1], [x0, z1]]
    }

    #[test]
    fn osm_tags_are_classified() {
        for (t, want) in [
            (vec![("landuse", "forest")], Some(LandClass::Forest)),
            (vec![("natural", "wood")], Some(LandClass::Forest)),
            (vec![("landuse", "meadow")], Some(LandClass::Meadow)),
            (vec![("natural", "grassland")], Some(LandClass::Meadow)),
            (vec![("landuse", "farmland")], Some(LandClass::Farmland)),
            (vec![("landuse", "orchard")], Some(LandClass::Orchard)),
            (vec![("landuse", "vineyard")], Some(LandClass::Vineyard)),
            (
                vec![("landuse", "residential")],
                Some(LandClass::Residential),
            ),
            (vec![("landuse", "retail")], Some(LandClass::Commercial)),
            (vec![("landuse", "industrial")], Some(LandClass::Industrial)),
            (
                vec![("natural", "water"), ("water", "lake")],
                Some(LandClass::Water),
            ),
            (vec![("waterway", "riverbank")], Some(LandClass::Water)),
            (vec![("landuse", "reservoir")], Some(LandClass::Water)),
            (vec![("natural", "bare_rock")], Some(LandClass::Rock)),
            (vec![("natural", "scree")], Some(LandClass::Scree)),
            (vec![("natural", "glacier")], Some(LandClass::Glacier)),
            (vec![("natural", "wetland")], Some(LandClass::Wetland)),
            (vec![("leisure", "park")], Some(LandClass::Park)),
            (vec![("leisure", "pitch")], Some(LandClass::Park)),
            (vec![("natural", "scrub")], Some(LandClass::Scrub)),
            // Tenerife: shrub land and the ports of Santa Cruz and Los Cristianos.
            (vec![("natural", "shrubbery")], Some(LandClass::Scrub)),
            (vec![("landuse", "port")], Some(LandClass::Industrial)),
            (vec![("landuse", "harbour")], Some(LandClass::Industrial)),
            (
                vec![("landuse", "greenhouse_horticulture")],
                Some(LandClass::Farmland),
            ),
            (vec![("natural", "bare_rock")], Some(LandClass::Rock)),
            (vec![("leisure", "nature_reserve")], None),
            (vec![("building", "yes")], None),
            (vec![("natural", "tree_row")], None),
        ] {
            assert_eq!(classify(&tags(&t)), want, "{t:?}");
        }
        assert_eq!(waterway_width(&tags(&[("waterway", "river")])), Some(12.0));
        assert_eq!(
            waterway_width(&tags(&[("waterway", "river"), ("width", "40 m")])),
            Some(40.0)
        );
        assert_eq!(
            waterway_width(&tags(&[("waterway", "stream"), ("tunnel", "culvert")])),
            None
        );
        assert_eq!(waterway_width(&tags(&[("waterway", "dam")])), None);
    }

    /// Regression (the Rhine at Wörth, 2026-12-05): a wide river line keeps
    /// its band only where no water area covers it – a river drawn as an
    /// area is the area; the parts outside (beyond the area's end, a river
    /// mapped only as a line) keep the band and reach one test point into
    /// the area; a short gap in the area (an island) is no part; narrow
    /// lines stay as they are.
    #[test]
    fn wide_river_lines_keep_their_band_only_outside_the_water_areas() {
        // The river area ends at x 300; an island 20 m long at x 100.
        let river = Area::new(
            LandClass::Water,
            vec![
                square(-10.0, -60.0, 300.0, 60.0),
                square(100.0, -5.0, 120.0, 5.0),
            ],
        );
        let forest = Area::new(
            LandClass::Forest,
            vec![square(-500.0, -500.0, 500.0, 500.0)],
        );
        let line = |w: f64| WaterLine {
            points: vec![[0.0, 0.0], [500.0, 0.0]],
            width_m: w,
        };
        let out = uncovered_lines(&[forest.clone(), river.clone()], None, &[line(200.0)]);
        assert_eq!(out.len(), 1, "{out:?}");
        let first = out[0].line.points[0];
        assert!(
            (290.0..=300.0).contains(&first[0]) && first[1] == 0.0,
            "{first:?}"
        );
        assert_eq!(*out[0].line.points.last().unwrap(), [500.0, 0.0]);
        assert_eq!((out[0].line.width_m, out[0].cut), (200.0, [true, false]));
        // Square at the cut end: nothing behind it, round at the free end.
        assert_eq!(out[0].distance([250.0, 0.0]), None);
        assert_eq!(out[0].distance([320.0, 70.0]), Some(70.0));
        assert!((out[0].distance([530.0, 40.0]).unwrap() - 50.0).abs() < 1e-9);
        // No area: the whole line; a narrow line: as it is.
        assert_eq!(
            uncovered_lines(std::slice::from_ref(&forest), None, &[line(200.0)]),
            vec![LinePiece::whole(line(200.0))]
        );
        assert_eq!(
            uncovered_lines(std::slice::from_ref(&river), None, &[line(3.0)]),
            vec![LinePiece::whole(line(3.0))]
        );
        // The sea counts as a water area.
        let sea = Area::sea(vec![square(-1000.0, -1000.0, 1000.0, 1000.0)]);
        assert!(uncovered_lines(&[], Some(&sea), &[line(200.0)]).is_empty());
        // In the land use: the band's cells beside the area are no water,
        // beyond its end they are.
        let g = Grid {
            origin: [200.0, 65.0],
            spacing: 10.0,
            nx: 15,
            nz: 3,
        };
        let pieces = uncovered_lines(std::slice::from_ref(&river), None, &[line(200.0)]);
        let c = rasterise_pieces(&g, &[&forest, &river], &pieces.iter().collect::<Vec<_>>());
        for (j, c) in c.iter().enumerate() {
            let x = 200.0 + (j % 15) as f64 * 10.0;
            let want = if x < 295.0 {
                LandClass::Forest
            } else {
                LandClass::Water
            };
            assert_eq!(*c, want, "x {x}");
        }
        // The old way (the whole line's band) covered them.
        let c = rasterise(&g, &[&forest, &river], &[&line(200.0)]);
        assert!(c.iter().all(|&c| c == LandClass::Water));
    }

    /// Regression (Black Forest, Freiburg): the Bächle, drains 0.15-0.3 m
    /// wide (or untagged) along every old-town street, were drawn as water
    /// bands a cell diagonal wide and turned the whole old town blue.
    #[test]
    fn gutters_are_not_water_but_wide_channels_are() {
        let w = |pairs: &[(&str, &str)]| waterway_width(&tags(pairs));
        assert_eq!(w(&[("waterway", "drain"), ("width", "0.3")]), None);
        assert_eq!(w(&[("waterway", "drain"), ("width", "0.15")]), None);
        assert_eq!(w(&[("waterway", "drain")]), None);
        assert_eq!(w(&[("waterway", "ditch")]), None);
        assert_eq!(w(&[("waterway", "ditch"), ("width", "3")]), Some(3.0));
        assert_eq!(w(&[("waterway", "stream")]), Some(2.0));
        // A Bächle street block: residential cells, no water at all.
        let res = Area::new(
            LandClass::Residential,
            vec![vec![[0.0, 0.0], [100.0, 0.0], [100.0, 100.0], [0.0, 100.0]]],
        );
        let lines: Vec<WaterLine> = [("drain", Some("0.3")), ("drain", None)]
            .iter()
            .filter_map(|(kind, width)| {
                let mut t = vec![("waterway", *kind)];
                if let Some(width) = width {
                    t.push(("width", width));
                }
                Some(WaterLine {
                    width_m: waterway_width(&tags(&t))?,
                    points: vec![[0.0, 50.0], [100.0, 50.0]],
                })
            })
            .collect();
        assert!(lines.is_empty());
        let classes = rasterise(&grid10(), &[&res], &lines.iter().collect::<Vec<_>>());
        assert!(classes.iter().all(|c| *c == LandClass::Residential));
    }

    fn grid10() -> Grid {
        // 10 × 10 cells of 10 m, sampled at the cell centres.
        Grid {
            origin: [5.0, 5.0],
            spacing: 10.0,
            nx: 10,
            nz: 10,
        }
    }

    #[test]
    fn polygons_are_rasterised_with_holes() {
        let g = grid10();
        // Forest 0..60 × 0..60 with a hole 20..40 × 20..40.
        let forest = Area::new(
            LandClass::Forest,
            vec![square(0.0, 0.0, 60.0, 60.0), square(20.0, 20.0, 40.0, 40.0)],
        );
        let out = rasterise(&g, &[&forest], &[]);
        let at = |i: usize, k: usize| out[k * 10 + i];
        assert_eq!(at(0, 0), LandClass::Forest);
        assert_eq!(at(5, 5), LandClass::Forest);
        assert_eq!(at(6, 0), LandClass::Default);
        assert_eq!(at(2, 2), LandClass::Default); // the hole
        assert_eq!(at(3, 3), LandClass::Default);
        assert_eq!(at(1, 2), LandClass::Forest);
        let count = out.iter().filter(|&&c| c == LandClass::Forest).count();
        assert_eq!(count, 36 - 4);
        // A triangle: cells whose centre lies inside (x + z < 50).
        let tri = Area::new(
            LandClass::Meadow,
            vec![vec![[0.0, 0.0], [50.0, 0.0], [0.0, 50.0]]],
        );
        let out = rasterise(&g, &[&tri], &[]);
        for k in 0..10 {
            for i in 0..10 {
                let (x, z) = (5.0 + 10.0 * i as f64, 5.0 + 10.0 * k as f64);
                assert_eq!(
                    out[k * 10 + i] == LandClass::Meadow,
                    x + z < 50.0,
                    "({i}, {k})"
                );
            }
        }
    }

    #[test]
    fn priorities_decide_overlaps_regardless_of_order() {
        let g = grid10();
        let residential = Area::new(LandClass::Residential, vec![square(0.0, 0.0, 100.0, 100.0)]);
        let park = Area::new(LandClass::Park, vec![square(0.0, 0.0, 30.0, 30.0)]);
        let lake = Area::new(LandClass::Water, vec![square(20.0, 20.0, 50.0, 50.0)]);
        for order in [
            vec![&residential, &park, &lake],
            vec![&lake, &park, &residential],
        ] {
            let out = rasterise(&g, &order, &[]);
            assert_eq!(out[0], LandClass::Park);
            assert_eq!(out[2 * 10 + 2], LandClass::Water); // in both park and lake
            assert_eq!(out[4 * 10 + 4], LandClass::Water);
            assert_eq!(out[9 * 10 + 9], LandClass::Residential);
        }
        // A river line across the residential area.
        let river = WaterLine {
            points: vec![[0.0, 75.0], [100.0, 75.0]],
            width_m: 12.0,
        };
        let out = rasterise(&g, &[&residential], &[&river]);
        assert_eq!(out[7 * 10 + 3], LandClass::Water); // z 75
        assert_eq!(out[6 * 10 + 3], LandClass::Residential); // z 65: 10 m away
        // Thin streams still cover the cells they pass through.
        let stream = WaterLine {
            points: vec![[0.0, 52.0], [100.0, 52.0]],
            width_m: 1.0,
        };
        let out = rasterise(&g, &[], &[&stream]);
        assert!((0..10).all(|i| out[5 * 10 + i] == LandClass::Water));
    }

    #[test]
    fn grids_agree_across_tile_edges() {
        // The same polygon over two adjacent grids gives the same classes
        // at the shared samples (global positions, not tile-relative).
        let a = Area::new(
            LandClass::Forest,
            vec![vec![[13.0, 7.0], [187.0, 33.0], [91.0, 171.0]]],
        );
        let left = Grid {
            origin: [0.0, 0.0],
            spacing: 10.0,
            nx: 11,
            nz: 21,
        };
        let right = Grid {
            origin: [100.0, 0.0],
            spacing: 10.0,
            nx: 11,
            nz: 21,
        };
        let (l, r) = (rasterise(&left, &[&a], &[]), rasterise(&right, &[&a], &[]));
        for k in 0..21 {
            assert_eq!(l[k * 11 + 10], r[k * 11], "row {k}");
        }
    }

    /// Two 100 m tiles (11 × 11 vertices, 10 m) on a slope, a lake
    /// across their shared edge.
    fn lake_package() -> WorldPackage {
        let n = 11;
        let mut tiles = BTreeMap::new();
        for x in 0..2 {
            let key = TileKey { x, z: 0 };
            let heights = (0..n * n)
                .map(|j| {
                    let gi = x as usize * 10 + j % n;
                    (500.0 + gi as f64 * 0.5 + if (j / n) % 2 == 0 { 0.4 } else { -0.4 }) as f32
                })
                .collect();
            tiles.insert(
                key,
                Tile {
                    key,
                    heights,
                    roads: vec![],
                },
            );
        }
        WorldPackage {
            name: "lake".into(),
            origin: (47.0, 9.0),
            tile_size_m: 100.0,
            samples: n as u32,
            tiles,
            graph: None,
            landuse: None,
            buildings: None,
            bridges: None,
            routes: Vec::new(),
            region: None,
            time_zone: None,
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
    fn water_gets_a_level_and_the_terrain_is_carved_below_it() {
        let mut p = lake_package();
        let before = p.clone();
        let lake = Area::new(LandClass::Water, vec![square(62.0, 22.0, 138.0, 78.0)]);
        let forest = Area::new(LandClass::Forest, vec![square(0.0, 0.0, 40.0, 100.0)]);
        let stats = add_landuse(&mut p, &[lake, forest], &[], 20);
        assert!(stats.water_vertices > 0 && stats.level_vertices > stats.water_vertices);
        let l = p.landuse.as_ref().unwrap();
        assert_eq!(l.cells, 20);
        assert_eq!(l.class_at(100.0, 10.0, 50.0), Some(LandClass::Forest));
        assert_eq!(l.class_at(100.0, 70.0, 50.0), Some(LandClass::Water));
        assert_eq!(l.class_at(100.0, 120.0, 50.0), Some(LandClass::Water));
        assert_eq!(l.class_at(100.0, 190.0, 90.0), Some(LandClass::Default));
        let (a, b) = (
            &l.tiles[&TileKey { x: 0, z: 0 }],
            &l.tiles[&TileKey { x: 1, z: 0 }],
        );
        let (ta, tb) = (
            &p.tiles[&TileKey { x: 0, z: 0 }],
            &p.tiles[&TileKey { x: 1, z: 0 }],
        );
        for k in 0..11u32 {
            // Shared edge (x = 100): same level and same carved height in both tiles.
            assert_eq!(a.water_level(k * 11 + 10), b.water_level(k * 11), "row {k}");
            assert_eq!(
                ta.heights[k as usize * 11 + 10],
                tb.heights[k as usize * 11]
            );
        }
        // Inside the lake: water vertex at (100, 50), carved ≥ 1 m below the level,
        // the level close to the mean ground height there (≈ 525 m), not tilted much.
        let lv = a.water_level(5 * 11 + 10).unwrap();
        assert!((f64::from(lv) - 505.0).abs() < 1.0, "{lv}");
        assert!(f64::from(ta.heights[5 * 11 + 10]) <= f64::from(lv) - WATER_DEPTH_M + 1e-4);
        // A neighbour of the lake (x 60) has a level but keeps its height.
        assert!(a.water_level(5 * 11 + 6).is_some());
        assert_eq!(
            ta.heights[5 * 11 + 6],
            before.tiles[&TileKey { x: 0, z: 0 }].heights[5 * 11 + 6]
        );
        // Far from water: no level, unchanged.
        assert_eq!(a.water_level(5 * 11), None);
        // Every grid cell with a water vertex corner has levels at all
        // four corners (the renderer draws the surface over those cells).
        for (x, t) in [(0u32, a), (1, b)] {
            for k in 0..10u32 {
                for i in 0..10u32 {
                    let c = [
                        k * 11 + i,
                        k * 11 + i + 1,
                        (k + 1) * 11 + i,
                        (k + 1) * 11 + i + 1,
                    ];
                    let wet = c.iter().any(|&v| {
                        let (gx, gz) = (f64::from(x * 100 + (v % 11) * 10), f64::from(v / 11 * 10));
                        (62.0..138.0).contains(&gx) && (22.0..78.0).contains(&gz)
                    });
                    if wet {
                        assert!(
                            c.iter().all(|&v| t.water_level(v).is_some()),
                            "cell {i} {k}"
                        );
                    }
                }
            }
        }
        // Survives the package round trip.
        assert_eq!(WorldPackage::from_bytes(&p.to_bytes()).unwrap(), p);
    }

    /// An island whose coast is two `natural=coastline` ways (land on
    /// their left), plus a coastline piece far away that does not close.
    fn island_data(proj: &Projection, open_piece_at: [f64; 2]) -> AreaData {
        use crate::osm::Way;
        let mut d = AreaData::default();
        let pts = [[60.0, -40.0], [230.0, -40.0], [230.0, 140.0], [60.0, 140.0]];
        for (i, p) in pts.iter().enumerate() {
            d.nodes.insert(i as i64 + 1, proj.unproject(*p));
        }
        let o = open_piece_at;
        d.nodes.insert(10, proj.unproject(o));
        d.nodes.insert(11, proj.unproject([o[0] + 100.0, o[1]]));
        let coast = || Tags::from([("natural".to_string(), "coastline".to_string())]);
        for (id, nodes) in [
            (100, vec![1, 2, 3]),
            (101, vec![3, 4, 1]),
            (102, vec![10, 11]),
        ] {
            d.ways.insert(
                id,
                Way {
                    id,
                    nodes,
                    tags: coast(),
                },
            );
        }
        d
    }

    #[test]
    fn closed_coastlines_make_the_sea_open_ones_none() {
        let proj = Projection::local(28.27, -16.55);
        let frame = [-50.0, -50.0, 250.0, 150.0];
        // The open piece lies 10 km away: the island alone counts.
        let s = sea(&island_data(&proj, [10_000.0, 0.0]), &proj, frame);
        assert_eq!((s.islands, s.open), (1, 0));
        let a = s.area.expect("sea");
        assert_eq!((a.class, a.level), (LandClass::Water, Some(SEA_LEVEL_M)));
        assert_eq!(a.rings.len(), 2, "frame and island");
        let g = Grid {
            origin: [-45.0, -45.0],
            spacing: 10.0,
            nx: 30,
            nz: 20,
        };
        let c = rasterise(&g, &[&a], &[]);
        let at =
            |x: f64, z: f64| c[((z + 45.0) / 10.0) as usize * 30 + ((x + 45.0) / 10.0) as usize];
        assert_eq!(at(25.0, 55.0), LandClass::Water, "sea");
        assert_eq!(at(145.0, 55.0), LandClass::Default, "island");
        assert_eq!(at(245.0, 55.0), LandClass::Water, "sea east of it");
        // An open piece in the frame (a mainland coast): no sea at all.
        let s = sea(&island_data(&proj, [0.0, 0.0]), &proj, frame);
        assert_eq!((s.islands, s.open, s.area), (1, 1, None));
        // No coastline: no sea.
        let s = sea(&AreaData::default(), &proj, frame);
        assert_eq!((s.islands, s.open, s.area), (0, 0, None));
        // Coastline ways survive cutting the data to a box that holds
        // only a part of them (the ring needs all its ways).
        let mut d = island_data(&proj, [10_000.0, 0.0]);
        let (lat, lon) = proj.unproject([-100.0, 0.0]);
        d.retain_near((lat - 0.0001, lon - 0.0001, lat + 0.0001, lon + 0.0001));
        assert_eq!(d.coastlines().0.len(), 1);
    }

    /// Two 100 m tiles: sea west of x = 60 (DTM 0 m, one vertex at 30 m
    /// where the coastline and the DTM disagree), a flat beach at 0 m from
    /// x = 60, rising from x = 70; a lake on the island at x 120 … 180.
    #[test]
    fn the_sea_has_level_zero_and_its_shore_rises_out_of_it() {
        let n = 11;
        let height = |x: f64, z: f64| -> f32 {
            if x < 60.0 {
                if (x, z) == (30.0, 50.0) { 30.0 } else { 0.0 }
            } else {
                ((x - 70.0).max(0.0) * 0.5) as f32
            }
        };
        let mut tiles = BTreeMap::new();
        for tx in 0..2 {
            let key = TileKey { x: tx, z: 0 };
            let heights = (0..n * n)
                .map(|j| {
                    height(
                        f64::from(tx * 100) + (j % n) as f64 * 10.0,
                        (j / n) as f64 * 10.0,
                    )
                })
                .collect();
            tiles.insert(
                key,
                Tile {
                    key,
                    heights,
                    roads: vec![],
                },
            );
        }
        let mut p = WorldPackage {
            name: "coast".into(),
            origin: (28.27, -16.55),
            tile_size_m: 100.0,
            samples: n as u32,
            tiles,
            graph: None,
            landuse: None,
            buildings: None,
            bridges: None,
            routes: Vec::new(),
            region: None,
            time_zone: None,
            look: Default::default(),
            obstacles: None,
            places: None,
            junctions: None,
            traffic: None,
            aero: None,
            projection: None,
        };
        let island = square(60.0, -40.0, 230.0, 140.0);
        let sea = Area::sea(vec![square(-50.0, -50.0, 250.0, 150.0), island]);
        let lake = Area::new(LandClass::Water, vec![square(122.0, 22.0, 178.0, 78.0)]);
        add_landuse_with_sea(&mut p, &[lake], Some(&sea), &[], 20);
        let l = p.landuse.as_ref().unwrap();
        let (a, b) = (
            &l.tiles[&TileKey { x: 0, z: 0 }],
            &l.tiles[&TileKey { x: 1, z: 0 }],
        );
        let (ta, tb) = (
            &p.tiles[&TileKey { x: 0, z: 0 }],
            &p.tiles[&TileKey { x: 1, z: 0 }],
        );
        let v = |i: u32, k: u32| k * 11 + i;
        // Sea: level exactly 0, also where the DTM says 30 m (not the mean
        // of the ground around it), and the floor 2 m below.
        for (i, k) in [(0, 0), (3, 5), (5, 10)] {
            assert_eq!(a.water_level(v(i, k)), Some(0.0), "{i} {k}");
            assert!(ta.heights[v(i, k) as usize] <= -SEA_DEPTH_M as f32);
        }
        assert_eq!(l.class_at(100.0, 25.0, 55.0), Some(LandClass::Water));
        assert_eq!(l.class_at(100.0, 95.0, 55.0), Some(LandClass::Default));
        // The shore vertex (x 60, DTM 0 m) gets the sea's level and is
        // raised out of it; the beach behind it keeps its 0 m.
        assert_eq!(a.water_level(v(6, 5)), Some(0.0));
        assert_eq!(ta.heights[v(6, 5) as usize], SHORE_CLEARANCE_M as f32);
        assert_eq!(a.water_level(v(7, 5)), None);
        assert_eq!(ta.heights[v(7, 5) as usize], 0.0);
        // The lake keeps its own level from the ground around it.
        let lv = b.water_level(v(5, 5)).unwrap();
        assert!((30.0..=50.0).contains(&lv), "{lv}");
        assert!(tb.heights[v(5, 5) as usize] <= lv - WATER_DEPTH_M as f32);
    }
}
