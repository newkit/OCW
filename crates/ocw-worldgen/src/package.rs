//! World package building (spec §4.3 step 4, §4.5, §4.7): terrain
//! conformed to every road of the graph, cut into 1 km tiles with their
//! road strips.

use std::collections::{BTreeMap, HashMap};

use ocw_world::RoadSurface;
use ocw_world::graph::{PROFILE_STEP_M, RoadClass, RoadGraph};
use ocw_world::package::{RoadStrip, Tile, TileKey, WorldPackage};

use crate::profile::sample_along;

/// Flat strip beside the road edge, in metres.
pub const SHOULDER_M: f64 = 4.0;
/// Blend from road level into the natural terrain, in metres.
pub const BLEND_M: f64 = 60.0;
/// Terrain lies this far below the road surface in the corridor (0.1 m,
/// decided 2026-12-18, spec 4.3 Q3 (b)). On the 5 m ground grid the
/// triangles follow a road closely, so a small step is enough; it was 0.3 m
/// for the former 10 m grid, whose triangles interpolate across roads. The
/// client's road edge faces cover the step. A trial build may set another
/// ([`GraphTerrain::with_clearance`], `world-builder`'s
/// `OCW_ROAD_CLEARANCE_M`; measured at 0.3, 0.1 and 0.05 m on the 5 m grid).
pub const ROAD_CLEARANCE_M: f64 = 0.1;
/// A path's flat strip beside its tread (m): paths, footways, bridleways
/// and hiking paths (spec 4.3, decision 2026-12-17) conform only their
/// narrow tread, so the slope they cross stays as it is.
pub const PATH_SHOULDER_M: f64 = 0.5;
/// A path's blend into the natural terrain (m).
pub const PATH_BLEND_M: f64 = 8.0;

/// The flat strip and the blend of a road of `class` (m): roads
/// [`SHOULDER_M`] and [`BLEND_M`], paths [`PATH_SHOULDER_M`] and
/// [`PATH_BLEND_M`].
pub fn conform_m(class: RoadClass) -> (f64, f64) {
    if class == RoadClass::Path {
        (PATH_SHOULDER_M, PATH_BLEND_M)
    } else {
        (SHOULDER_M, BLEND_M)
    }
}

fn smoothstep(t: f64) -> f64 {
    t * t * (3.0 - 2.0 * t)
}

/// Terrain height field conformed to all roads (bridges and tunnels
/// excluded: the terrain stays natural under a bridge and above a tunnel).
pub struct GraphTerrain<'a, F: Fn(f64, f64) -> f64> {
    graph: &'a RoadGraph,
    base: F,
    /// Beside a road (up to half width + this), the terrain is never higher
    /// than the road surface: a cutting on the uphill side. It must exceed
    /// the diagonal of a terrain grid cell, or a mesh triangle spanning the
    /// road edge pokes through the road.
    cut_m: f64,
    /// Cumulative distance at each point of each edge.
    along: Vec<Vec<f64>>,
    buckets: HashMap<(i64, i64), Vec<(u32, u32)>>,
    bucket_m: f64,
    /// Stretches (from, to metres) of untagged edges that are bridges
    /// (spec §4.8.6): treated like bridge edges.
    spans: HashMap<u32, Vec<(f64, f64)>>,
    /// World cleaning (spec §4.8.3): each road acts through its nearest
    /// point only (see [`GraphTerrain::nearest_point_only`]).
    nearest_only: bool,
    /// The terrain's depth under the road surface in the corridor (m;
    /// [`ROAD_CLEARANCE_M`] unless [`GraphTerrain::with_clearance`]).
    clearance_m: f64,
}

impl<'a, F: Fn(f64, f64) -> f64> GraphTerrain<'a, F> {
    pub fn new(graph: &'a RoadGraph, base: F, cut_m: f64) -> Self {
        let max_width = graph.edges.iter().map(|e| e.width_m).fold(0.0, f64::max);
        let bucket_m = max_width / 2.0 + (SHOULDER_M + BLEND_M).max(cut_m);
        let key = |p: [f64; 2]| {
            (
                (p[0] / bucket_m).floor() as i64,
                (p[1] / bucket_m).floor() as i64,
            )
        };
        let mut buckets: HashMap<(i64, i64), Vec<(u32, u32)>> = HashMap::new();
        let mut along = Vec::with_capacity(graph.edges.len());
        for (i, e) in graph.edges.iter().enumerate() {
            let mut acc = vec![0.0];
            for (s, w) in e.points.windows(2).enumerate() {
                acc.push(
                    acc[s] + ((w[1][0] - w[0][0]).powi(2) + (w[1][1] - w[0][1]).powi(2)).sqrt(),
                );
                if e.tunnel {
                    continue;
                }
                // Register the segment in every bucket its box touches.
                let (a, b) = (key(w[0]), key(w[1]));
                for bx in a.0.min(b.0)..=a.0.max(b.0) {
                    for bz in a.1.min(b.1)..=a.1.max(b.1) {
                        buckets
                            .entry((bx, bz))
                            .or_default()
                            .push((i as u32, s as u32));
                    }
                }
            }
            along.push(acc);
        }
        Self {
            graph,
            base,
            cut_m,
            along,
            buckets,
            bucket_m,
            spans: HashMap::new(),
            nearest_only: false,
            clearance_m: ROAD_CLEARANCE_M,
        }
    }

    /// The terrain lies `m` below the road surface in the corridor instead
    /// of [`ROAD_CLEARANCE_M`] (a trial of spec 4.3 *Resolution
    /// decision*).
    pub fn with_clearance(mut self, m: f64) -> Self {
        self.clearance_m = m;
        self
    }

    /// Each road shapes the terrain through its nearest point only (spec
    /// §4.8.3). Without it every segment within the cut zone counts, and the
    /// nearest point of the segment before (or after) the one under a point
    /// is the node between them – up to the cut zone back along the same
    /// road, lower on a climb: the terrain under a 10 % road was cut down to
    /// the road's height 15 m back, 1.5 m below it, and the blend could take
    /// that height too. With it, use a small cut margin and settle the
    /// terrain under the strips afterwards
    /// ([`crate::clean::settle_terrain_under_roads`]).
    pub fn nearest_point_only(mut self) -> Self {
        self.nearest_only = true;
        self
    }

    /// Adds bridge stretches of untagged edges (edge index, from, to m):
    /// the terrain is cut under them but not pulled up, as under bridges.
    pub fn with_bridge_spans(mut self, spans: impl IntoIterator<Item = (usize, f64, f64)>) -> Self {
        for (e, a, b) in spans {
            self.spans.entry(e as u32).or_default().push((a, b));
        }
        self
    }

    fn on_span(&self, edge: u32, s: f64) -> bool {
        self.spans
            .get(&edge)
            .is_some_and(|v| v.iter().any(|&(a, b)| s >= a && s <= b))
    }

    /// The natural ground (the DEM) at local (x, z), before the roads shape it.
    pub fn base_height(&self, x: f64, z: f64) -> f64 {
        (self.base)(x, z)
    }

    /// Terrain height at local (x, z).
    pub fn height(&self, x: f64, z: f64) -> f64 {
        let base = (self.base)(x, z);
        let (kx, kz) = (
            (x / self.bucket_m).floor() as i64,
            (z / self.bucket_m).floor() as i64,
        );
        // Strongest road influence nearby: (blend weight towards the road, road height).
        let mut best: Option<(f64, f64)> = None;
        // Lowest road surface whose cutting zone covers this point.
        let mut ceiling = f64::INFINITY;
        // Nearest point per edge (cleaned mode): (edge, distance, along).
        let mut nearest: Vec<(u32, f64, f64)> = Vec::new();
        for dx in -1..=1 {
            for dz in -1..=1 {
                let Some(segs) = self.buckets.get(&(kx + dx, kz + dz)) else {
                    continue;
                };
                for &(ei, si) in segs {
                    let e = &self.graph.edges[ei as usize];
                    let (a, b) = (e.points[si as usize], e.points[si as usize + 1]);
                    let ab = [b[0] - a[0], b[1] - a[1]];
                    let len2 = ab[0] * ab[0] + ab[1] * ab[1];
                    let t = if len2 > 0.0 {
                        (((x - a[0]) * ab[0] + (z - a[1]) * ab[1]) / len2).clamp(0.0, 1.0)
                    } else {
                        0.0
                    };
                    let c = [a[0] + ab[0] * t, a[1] + ab[1] * t];
                    let d = ((x - c[0]).powi(2) + (z - c[1]).powi(2)).sqrt();
                    let (shoulder, blend) = conform_m(e.class);
                    let corridor = e.width_m / 2.0 + shoulder;
                    let cut = e.width_m / 2.0 + self.cut_m;
                    if d > (corridor + blend).max(cut) {
                        continue;
                    }
                    let s = self.along[ei as usize][si as usize] + len2.sqrt() * t;
                    if self.nearest_only {
                        match nearest.iter_mut().find(|n| n.0 == ei) {
                            Some(n) if n.1 > d => *n = (ei, d, s),
                            Some(_) => {}
                            None => nearest.push((ei, d, s)),
                        }
                        continue;
                    }
                    let road = e.height_at(s).unwrap_or(base) - self.clearance_m;
                    if d <= cut {
                        ceiling = ceiling.min(road);
                    }
                    // Bridges cut the terrain under them but do not pull it up.
                    if e.bridge || d > corridor + blend || self.on_span(ei, s) {
                        continue;
                    }
                    let w = 1.0 - smoothstep(((d - corridor) / blend).clamp(0.0, 1.0));
                    if best.is_none_or(|(bw, _)| w > bw) {
                        best = Some((w, road));
                    }
                }
            }
        }
        // Cleaned mode: the strongest (then nearest) road wins the blend.
        let mut best_d = f64::INFINITY;
        for &(ei, d, s) in &nearest {
            let e = &self.graph.edges[ei as usize];
            let (shoulder, blend) = conform_m(e.class);
            let corridor = e.width_m / 2.0 + shoulder;
            let road = e.height_at(s).unwrap_or(base) - self.clearance_m;
            if d <= e.width_m / 2.0 + self.cut_m {
                ceiling = ceiling.min(road);
            }
            if e.bridge || d > corridor + blend || self.on_span(ei, s) {
                continue;
            }
            let w = 1.0 - smoothstep(((d - corridor) / blend).clamp(0.0, 1.0));
            if best.is_none_or(|(bw, _)| w > bw + 1e-12 || (w > bw - 1e-12 && d < best_d)) {
                best = Some((w, road));
                best_d = d;
            }
        }
        let h = match best {
            Some((w, road)) => road * w + base * (1.0 - w),
            None => base,
        };
        h.min(ceiling)
    }
}

/// Splits a road polyline into per-tile runs; each run reaches one point
/// into the next tile, so strips of neighbouring tiles overlap (no gaps).
pub fn split_into_tiles(points: &[[f64; 3]], size: f64) -> Vec<(TileKey, Vec<[f64; 3]>)> {
    split_into_tiles_indexed(points, size)
        .into_iter()
        .map(|(k, _, run)| (k, run))
        .collect()
}

/// [`split_into_tiles`] with the index of each run's first point.
pub fn split_into_tiles_indexed(
    points: &[[f64; 3]],
    size: f64,
) -> Vec<(TileKey, usize, Vec<[f64; 3]>)> {
    let mut out: Vec<(TileKey, usize, Vec<[f64; 3]>)> = Vec::new();
    for (i, p) in points.iter().enumerate() {
        let key = TileKey::containing([p[0], p[2]], size);
        match out.last_mut() {
            Some((k, _, run)) if *k == key => run.push(*p),
            last => {
                if let Some((_, _, run)) = last {
                    run.push(*p); // overlap into the next tile
                }
                let mut run = Vec::new();
                if i > 0 {
                    run.push(points[i - 1]);
                }
                run.push(*p);
                out.push((key, i.saturating_sub(1), run));
            }
        }
    }
    out.retain(|(_, _, run)| run.len() >= 2);
    out
}

/// The junction zone at each vertex of the graph (spec §14 Phase 8 T5):
/// at a vertex joining three or more edges, the half width of the widest
/// edge there plus [`ocw_world::road_dress::CORNER_M`]; 0 elsewhere (a
/// plain split of a way, a dead end, the region border).
pub fn junction_zones(graph: &RoadGraph) -> Vec<f32> {
    let mut degree = vec![0u32; graph.vertices.len()];
    let mut widest = vec![0.0f64; graph.vertices.len()];
    for e in &graph.edges {
        for v in [e.from.0 as usize, e.to.0 as usize] {
            degree[v] += 1;
            widest[v] = widest[v].max(e.width_m);
        }
    }
    degree
        .iter()
        .zip(&widest)
        .map(|(&d, &w)| {
            if d >= 3 {
                let r = (w as f32 / 2.0 + ocw_world::road_dress::CORNER_M)
                    .min(ocw_world::road_dress::MAX_JUNCTION_M);
                // In decimetres, as the package stores it.
                (r * 10.0).round() / 10.0
            } else {
                0.0
            }
        })
        .collect()
}

/// How far a road strip reaches beyond a cut at the region border (m).
pub const BORDER_OVERLAP_M: f64 = 0.5;

/// Moves the last point `m` further along the last segment's direction.
fn extend_end(points: &mut [[f64; 3]], m: f64) {
    let n = points.len();
    if n < 2 {
        return;
    }
    let (a, b) = (points[n - 2], points[n - 1]);
    let len = (b[0] - a[0]).hypot(b[2] - a[2]);
    if len > 1e-6 {
        points[n - 1] = [
            b[0] + (b[0] - a[0]) / len * m,
            b[1],
            b[2] + (b[2] - a[2]) / len * m,
        ];
    }
}

/// The road strips of `graph` per tile, each with the index of the edge it
/// comes from (tunnels left out: they run inside the terrain). Deterministic,
/// so [`apply_road_surfaces`] finds the same strips again.
pub fn road_strips(
    graph: &RoadGraph,
    tile_size: f64,
) -> BTreeMap<TileKey, Vec<(usize, RoadStrip)>> {
    let mut roads: BTreeMap<TileKey, Vec<(usize, RoadStrip)>> = BTreeMap::new();
    let zones = junction_zones(graph);
    for (ei, e) in graph.edges.iter().enumerate().filter(|(_, e)| !e.tunnel) {
        let mut with_h: Vec<[f64; 3]> = sample_along(&e.points, PROFILE_STEP_M, true)
            .into_iter()
            .map(|(p, s)| [p[0], e.height_at(s).unwrap_or(0.0), p[1]])
            .collect();
        // At the region border the strip reaches a little beyond the cut,
        // under the neighbouring package's strip (no hairline gap).
        if graph.boundary_vertices.contains(&e.to) {
            extend_end(&mut with_h, BORDER_OVERLAP_M);
        }
        if graph.boundary_vertices.contains(&e.from) {
            with_h.reverse();
            extend_end(&mut with_h, BORDER_OVERLAP_M);
            with_h.reverse();
        }
        // Arc length along the drawn points (as the client measures it),
        // so dashes and textures run on across the tiles.
        let mut cum = vec![0.0f64; with_h.len()];
        for i in 1..with_h.len() {
            let (a, b) = (with_h[i - 1], with_h[i]);
            cum[i] = cum[i - 1]
                + ((b[0] - a[0]).powi(2) + (b[1] - a[1]).powi(2) + (b[2] - a[2]).powi(2)).sqrt();
        }
        let edge_m = cum.last().copied().unwrap_or(0.0) as f32;
        let junction_m = [zones[e.from.0 as usize], zones[e.to.0 as usize]];
        for (key, first, run) in split_into_tiles_indexed(&with_h, tile_size) {
            let mut dress = ocw_world::RoadDress::of_class(e.class, e.width_m as f32);
            dress.start_m = cum[first] as f32;
            dress.edge_m = edge_m;
            dress.junction_m = junction_m;
            roads.entry(key).or_default().push((
                ei,
                RoadStrip {
                    class: e.class,
                    width_m: e.width_m as f32,
                    points: run
                        .iter()
                        .map(|p| [p[0] as f32, p[1] as f32, p[2] as f32])
                        .collect(),
                    surface: RoadSurface::of_class(e.class),
                    dress,
                    lit: ocw_world::RoadLit::Unknown,
                    condition: Default::default(),
                },
            ));
        }
    }
    roads
}

/// Gives the road strips of `pkg` (built from `graph` with
/// [`build_package`]) the look of their edge, `surface(edge)` (spec §4.4,
/// Phase 8 T2: from the OSM `surface` tag). Returns the number of strips
/// that differ from their category's default.
pub fn apply_road_surfaces(
    pkg: &mut WorldPackage,
    graph: &RoadGraph,
    surface: impl Fn(&ocw_world::graph::Edge) -> RoadSurface,
) -> usize {
    let mut changed = 0;
    for (key, strips) in road_strips(graph, f64::from(pkg.tile_size_m)) {
        let Some(tile) = pkg.tiles.get_mut(&key) else {
            continue;
        };
        assert_eq!(
            tile.roads.len(),
            strips.len(),
            "the package was not built from this graph"
        );
        for (road, (ei, _)) in tile.roads.iter_mut().zip(strips) {
            road.surface = surface(&graph.edges[ei]);
            if road.surface != RoadSurface::of_class(road.class) {
                changed += 1;
            }
        }
    }
    changed
}

/// Gives the road strips of `pkg` (built from `graph` with
/// [`build_package`]) the lit state of their edge, `lit(edge)` (spec §14
/// Phase 9 S2: OSM `lit`, section `LITR`). Returns the number of strips
/// with a known state.
pub fn apply_road_lit(
    pkg: &mut WorldPackage,
    graph: &RoadGraph,
    lit: impl Fn(&ocw_world::graph::Edge) -> ocw_world::RoadLit,
) -> usize {
    let mut known = 0;
    for (key, strips) in road_strips(graph, f64::from(pkg.tile_size_m)) {
        let Some(tile) = pkg.tiles.get_mut(&key) else {
            continue;
        };
        assert_eq!(
            tile.roads.len(),
            strips.len(),
            "the package was not built from this graph"
        );
        for (road, (ei, _)) in tile.roads.iter_mut().zip(strips) {
            road.lit = lit(&graph.edges[ei]);
            if road.lit != ocw_world::RoadLit::Unknown {
                known += 1;
            }
        }
    }
    known
}

/// Gives the road strips of `pkg` the OSM condition of their edge,
/// `condition(edge)` (spec §4.6 *Road damage*: `smoothness`, `tracktype`,
/// the `surface` value; section `RCND`). Works on a package built from
/// `graph` and also on one changed since (cleaned, patched): where a tile's
/// strips are not those of [`road_strips`] one for one, each strip takes the
/// edge of the built strip of its class that starts nearest to it (within
/// 2 m; others stay unknown). Returns (strips with a known condition,
/// strips not matched).
pub fn apply_road_condition(
    pkg: &mut WorldPackage,
    graph: &RoadGraph,
    condition: impl Fn(&ocw_world::graph::Edge) -> ocw_world::RoadCondition,
) -> (usize, usize) {
    let (mut known, mut unmatched) = (0, 0);
    for (key, strips) in road_strips(graph, f64::from(pkg.tile_size_m)) {
        let Some(tile) = pkg.tiles.get_mut(&key) else {
            continue;
        };
        let same = tile.roads.len() == strips.len()
            && tile
                .roads
                .iter()
                .zip(&strips)
                .all(|(a, (_, b))| a.class == b.class && a.points.first() == b.points.first());
        for (i, road) in tile.roads.iter_mut().enumerate() {
            let edge = if same {
                Some(strips[i].0)
            } else {
                let start = road.points.first().copied().unwrap_or_default();
                strips
                    .iter()
                    .filter(|(_, b)| b.class == road.class)
                    .filter_map(|(ei, b)| {
                        let q = b.points.first()?;
                        let d = (q[0] - start[0]).powi(2) + (q[2] - start[2]).powi(2);
                        (d <= 4.0).then_some((d, *ei))
                    })
                    .min_by(|a, b| a.0.total_cmp(&b.0))
                    .map(|(_, ei)| ei)
            };
            match edge {
                Some(ei) => {
                    road.condition = condition(&graph.edges[ei]);
                    if !road.condition.is_unknown() {
                        known += 1;
                    }
                }
                None => unmatched += 1,
            }
        }
    }
    (known, unmatched)
}

/// Builds the package: tiles covering all roads plus `margin_tiles`, terrain
/// with `samples` per tile side, road strips (tunnels left out: they run
/// inside the terrain).
pub fn build_package<F: Fn(f64, f64) -> f64 + Sync>(
    name: &str,
    origin: (f64, f64),
    graph: &RoadGraph,
    base: F,
    tile_size: f64,
    samples: u32,
    margin_tiles: i32,
) -> WorldPackage {
    build_package_with_terrain(
        name,
        origin,
        graph,
        graph,
        base,
        tile_size,
        samples,
        margin_tiles,
    )
}

/// [`build_package`] with the terrain conformed to `terrain_graph` instead
/// of `graph` – for a package cut out of a bigger region, the roads around
/// it (spec §2.2.2): the terrain along the border then follows the roads
/// on both sides, as the neighbouring package's does, so the two meet
/// without a step. Road strips and tiles come from `graph`.
#[allow(clippy::too_many_arguments)]
pub fn build_package_with_terrain<F: Fn(f64, f64) -> f64 + Sync>(
    name: &str,
    origin: (f64, f64),
    graph: &RoadGraph,
    terrain_graph: &RoadGraph,
    base: F,
    tile_size: f64,
    samples: u32,
    margin_tiles: i32,
) -> WorldPackage {
    let terrain = GraphTerrain::new(terrain_graph, base, cut_margin_m(tile_size, samples));
    build_package_on(
        name,
        origin,
        graph,
        &terrain,
        tile_size,
        samples,
        margin_tiles,
        TileCover::Box,
    )
}

/// The highest terrain sample of `pkg` within `radius` m of `p` (local
/// metres) and where it is; `None` without any tile there. For checks
/// that a landmark is in the package (`world-builder check --peak`).
pub fn highest_near(pkg: &WorldPackage, p: [f64; 2], radius: f64) -> Option<(f64, [f64; 2])> {
    let size = f64::from(pkg.tile_size_m);
    let (n, s) = (pkg.samples as usize, pkg.spacing_m());
    let lo = TileKey::containing([p[0] - radius, p[1] - radius], size);
    let hi = TileKey::containing([p[0] + radius, p[1] + radius], size);
    let mut best: Option<(f64, [f64; 2])> = None;
    for z in lo.z..=hi.z {
        for x in lo.x..=hi.x {
            let Some(tile) = pkg.tiles.get(&TileKey { x, z }) else {
                continue;
            };
            let o = tile.key.origin(size);
            for k in 0..n {
                for i in 0..n {
                    let q = [o[0] + i as f64 * s, o[1] + k as f64 * s];
                    if (q[0] - p[0]).hypot(q[1] - p[1]) > radius {
                        continue;
                    }
                    let h = f64::from(tile.heights[k * n + i]);
                    if best.is_none_or(|b| h > b.0) {
                        best = Some((h, q));
                    }
                }
            }
        }
    }
    best
}

/// Cutting margin beside roads: 1.5 grid cells (more than a cell diagonal).
pub fn cut_margin_m(tile_size: f64, samples: u32) -> f64 {
    1.5 * tile_size / f64::from(samples - 1)
}

/// Which tiles a package gets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TileCover {
    /// The box of all roads plus the margin (inland regions).
    Box,
    /// Only tiles within the margin of a tile with a road (islands: the
    /// open sea between distant coasts stays out, spec §4.7 "Tenerife").
    NearRoads,
    /// [`TileCover::NearRoads`] plus every tile of the box that has land
    /// ([`tile_has_land`]): the open sea stays out, but mountains away from
    /// the roads (the Teide's summit, 3 km from the nearest road) are in
    /// the package (spec §4.7 "Tile cover").
    NearRoadsAndLand,
}

/// A tile has land if its natural ground rises above this anywhere (m;
/// the DEMs have the sea at 0 m, SRTM's ocean too).
pub const LAND_MIN_M: f64 = 1.0;
/// Land test grid: samples per tile side (50 m apart on 1 km tiles).
const LAND_TEST_SAMPLES: u32 = 21;

/// Whether the tile at `key` has land: any of a 21 × 21 grid over it
/// (borders included) of the natural ground `base` above [`LAND_MIN_M`].
pub fn tile_has_land(key: TileKey, tile_size: f64, base: impl Fn(f64, f64) -> f64) -> bool {
    let o = key.origin(tile_size);
    let step = tile_size / f64::from(LAND_TEST_SAMPLES - 1);
    (0..LAND_TEST_SAMPLES).any(|k| {
        (0..LAND_TEST_SAMPLES)
            .any(|i| base(o[0] + f64::from(i) * step, o[1] + f64::from(k) * step) > LAND_MIN_M)
    })
}

/// [`build_package_with_terrain`] on a terrain built by the caller (e.g.
/// with the detected bridge spans, spec §4.8.6), with a choice of the
/// tiles.
#[allow(clippy::too_many_arguments)]
pub fn build_package_on<F: Fn(f64, f64) -> f64 + Sync>(
    name: &str,
    origin: (f64, f64),
    graph: &RoadGraph,
    terrain: &GraphTerrain<'_, F>,
    tile_size: f64,
    samples: u32,
    margin_tiles: i32,
    cover: TileCover,
) -> WorldPackage {
    build_package_on_tiles(
        name,
        origin,
        graph,
        terrain,
        tile_size,
        samples,
        margin_tiles,
        cover,
        &|_| true,
    )
}

/// The tiles of `cover` for `graph` (as [`build_package_on`] makes them),
/// with `base` the natural ground for the land test: the roads pass of a
/// region (spec 4.7.3 Q7 (C)) knows the whole package's tiles without
/// building them.
pub fn cover_keys(
    graph: &RoadGraph,
    tile_size: f64,
    margin_tiles: i32,
    cover: TileCover,
    base: &dyn Fn(f64, f64) -> f64,
) -> Vec<TileKey> {
    let strips: Vec<TileKey> = if cover == TileCover::Box {
        Vec::new()
    } else {
        road_strips(graph, tile_size).into_keys().collect()
    };
    cover_from(
        graph,
        tile_size,
        margin_tiles,
        cover,
        strips.into_iter(),
        base,
    )
}

/// The tiles of `cover`; `strip_tiles` the tiles with a road strip.
fn cover_from(
    graph: &RoadGraph,
    tile_size: f64,
    margin_tiles: i32,
    cover: TileCover,
    strip_tiles: impl Iterator<Item = TileKey>,
    base: &dyn Fn(f64, f64) -> f64,
) -> Vec<TileKey> {
    let (mut min, mut max) = ([i32::MAX; 2], [i32::MIN; 2]);
    for v in &graph.vertices {
        let k = TileKey::containing(*v, tile_size);
        min = [min[0].min(k.x), min[1].min(k.z)];
        max = [max[0].max(k.x), max[1].max(k.z)];
    }
    match cover {
        TileCover::Box => (min[1] - margin_tiles..=max[1] + margin_tiles)
            .flat_map(|z| {
                (min[0] - margin_tiles..=max[0] + margin_tiles).map(move |x| TileKey { x, z })
            })
            .collect(),
        TileCover::NearRoads | TileCover::NearRoadsAndLand => {
            let mut near = std::collections::BTreeSet::new();
            let used = strip_tiles.chain(
                graph
                    .vertices
                    .iter()
                    .map(|v| TileKey::containing(*v, tile_size)),
            );
            for k in used {
                for dz in -margin_tiles..=margin_tiles {
                    for dx in -margin_tiles..=margin_tiles {
                        near.insert(TileKey {
                            x: k.x + dx,
                            z: k.z + dz,
                        });
                    }
                }
            }
            if cover == TileCover::NearRoadsAndLand {
                for z in min[1] - margin_tiles..=max[1] + margin_tiles {
                    for x in min[0] - margin_tiles..=max[0] + margin_tiles {
                        let key = TileKey { x, z };
                        if !near.contains(&key) && tile_has_land(key, tile_size, base) {
                            near.insert(key);
                        }
                    }
                }
            }
            near.into_iter().collect()
        }
    }
}

/// [`build_package_on`] with only the tiles of `cover` that `keep` takes:
/// a piece of a region built on the region's whole solved graph (spec
/// 4.7.3 Q7 (C)) gets exactly the tiles the whole package has there, made
/// the same way.
#[allow(clippy::too_many_arguments)]
pub fn build_package_on_tiles<F: Fn(f64, f64) -> f64 + Sync>(
    name: &str,
    origin: (f64, f64),
    graph: &RoadGraph,
    terrain: &GraphTerrain<'_, F>,
    tile_size: f64,
    samples: u32,
    margin_tiles: i32,
    cover: TileCover,
    keep: &(dyn Fn(TileKey) -> bool + Sync),
) -> WorldPackage {
    crate::stages::start("road strips");
    let mut roads: BTreeMap<TileKey, Vec<RoadStrip>> = road_strips(graph, tile_size)
        .into_iter()
        .map(|(k, v)| (k, v.into_iter().map(|(_, s)| s).collect()))
        .collect();
    let mut keys = cover_from(
        graph,
        tile_size,
        margin_tiles,
        cover,
        roads.keys().copied(),
        &|x, z| terrain.base_height(x, z),
    );
    keys.retain(|k| keep(*k));
    crate::stages::end();
    crate::stages::start("terrain heights");
    let n = samples as usize;
    let spacing = tile_size / f64::from(samples - 1);
    // Terrain heights in parallel (the expensive part); tiles near many
    // roads cost more, so each thread takes the next tile (crate::par).
    let heights: Vec<(TileKey, Vec<f32>)> = crate::par::map(&keys, crate::par::threads(), |&key| {
        let o = key.origin(tile_size);
        let mut h = Vec::with_capacity(n * n);
        for k in 0..n {
            for i in 0..n {
                h.push(terrain.height(o[0] + i as f64 * spacing, o[1] + k as f64 * spacing) as f32);
            }
        }
        (key, h)
    });
    crate::stages::end();
    let tiles = heights
        .into_iter()
        .map(|(key, heights)| {
            let roads = roads.remove(&key).unwrap_or_default();
            (
                key,
                Tile {
                    key,
                    heights,
                    roads,
                },
            )
        })
        .collect();
    WorldPackage {
        name: name.to_string(),
        origin,
        tile_size_m: tile_size as f32,
        samples,
        tiles,
        // The graph rides along for free ride and junction steering (spec §2.2.1).
        graph: Some(graph.clone().into()),
        // Land use and buildings are added by `landuse::add_landuse` and
        // `buildings::add_buildings`.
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

#[cfg(test)]
mod tests {
    use super::*;
    use ocw_world::graph::{Edge, EdgeId, VertexId};

    /// One straight 600 m road along x at z = 500, climbing 0 → 30 m, over a
    /// flat base at 100 m; plus a bridge across it.
    fn graph() -> RoadGraph {
        let edge = |id, a: u32, b: u32, pts: Vec<[f64; 2]>, prof: Vec<f64>, bridge| Edge {
            id: EdgeId(id),
            from: VertexId(a),
            to: VertexId(b),
            points: pts,
            class: RoadClass::Secondary,
            name: None,
            width_m: 6.0,
            bridge,
            tunnel: false,
            dead_end_m: None,
            oneway: ocw_world::graph::Oneway::No,
            bike: Default::default(),
            boundary: false,
            osm_way: id as i64,
            profile: prof,
        };
        let n = 121; // 600 m at 5 m
        RoadGraph {
            vertices: vec![
                [200.0, 500.0],
                [800.0, 500.0],
                [500.0, 200.0],
                [500.0, 800.0],
            ],
            edges: vec![
                edge(
                    1,
                    0,
                    1,
                    vec![[200.0, 500.0], [800.0, 500.0]],
                    (0..n).map(|i| f64::from(i) * 0.25).collect(),
                    false,
                ),
                edge(
                    2,
                    2,
                    3,
                    vec![[500.0, 200.0], [500.0, 800.0]],
                    vec![140.0; n as usize],
                    true,
                ),
            ],
            boundary_vertices: Default::default(),
        }
    }

    /// Road surfaces (Phase 8 T2) land on the strips of their edge, in
    /// every tile the edge crosses, and survive the package bytes.
    #[test]
    fn road_surfaces_follow_their_edges_into_every_tile() {
        let mut g = graph();
        g.edges[1].bridge = false;
        let mut pkg = build_package("t", (47.0, 9.5), &g, |_, _| 100.0, 500.0, 11, 0);
        let all = |p: &WorldPackage| -> Vec<RoadSurface> {
            p.tiles
                .values()
                .flat_map(|t| t.roads.iter().map(|r| r.surface))
                .collect()
        };
        assert!(all(&pkg).iter().all(|s| *s == RoadSurface::Asphalt));
        let changed = apply_road_surfaces(&mut pkg, &g, |e| {
            if e.osm_way == 2 {
                RoadSurface::Paving
            } else {
                RoadSurface::of_class(e.class)
            }
        });
        // Edge 2 runs x = 500 from z 200 to 800 across tile rows 0 and 1.
        assert_eq!(changed, 2);
        let tiles_with_paving: Vec<TileKey> = pkg
            .tiles
            .values()
            .filter(|t| t.roads.iter().any(|r| r.surface == RoadSurface::Paving))
            .map(|t| t.key)
            .collect();
        assert_eq!(tiles_with_paving.len(), 2, "{tiles_with_paving:?}");
        let back = WorldPackage::from_bytes(&pkg.to_bytes()).unwrap();
        assert_eq!(all(&back), all(&pkg));
    }

    /// Spec §4.6 *Road damage*: the OSM condition reaches every strip of its
    /// edge, also in a package whose strips were changed since it was built
    /// (matched by their start), and survives the round trip.
    #[test]
    fn road_conditions_follow_their_edges_also_into_changed_packages() {
        use ocw_world::road_condition::Smoothness;
        let mut g = graph();
        g.edges[1].bridge = false;
        let bad = ocw_world::RoadCondition {
            smoothness: Smoothness::Bad,
            ..ocw_world::RoadCondition::UNKNOWN
        };
        let cond = |e: &ocw_world::graph::Edge| {
            if e.osm_way == 2 {
                bad
            } else {
                ocw_world::RoadCondition::UNKNOWN
            }
        };
        let mut pkg = build_package("t", (47.0, 9.5), &g, |_, _| 100.0, 500.0, 11, 0);
        assert_eq!(apply_road_condition(&mut pkg, &g, cond), (2, 0));
        let back = WorldPackage::from_bytes(&pkg.to_bytes()).unwrap();
        let bad_strips = |p: &WorldPackage| {
            p.tiles
                .values()
                .flat_map(|t| &t.roads)
                .filter(|r| r.condition == bad)
                .count()
        };
        assert_eq!(bad_strips(&back), 2);
        // A changed package (a strip dropped, the order reversed): matched
        // by geometry.
        let mut changed = build_package("t", (47.0, 9.5), &g, |_, _| 100.0, 500.0, 11, 0);
        for t in changed.tiles.values_mut() {
            t.roads.reverse();
            if t.roads.len() > 1 {
                t.roads.pop();
            }
        }
        let n: usize = changed.tiles.values().map(|t| t.roads.len()).sum();
        let (known, unmatched) = apply_road_condition(&mut changed, &g, cond);
        assert_eq!(unmatched, 0);
        assert_eq!(known, bad_strips(&changed));
        assert!(n > 0);
    }

    #[test]
    fn terrain_follows_roads_and_blends_to_the_base() {
        let g = graph();
        let t = GraphTerrain::new(&g, |_, _| 100.0, 15.0);
        // On the road at 300 m along (x = 500): road height 15 m.
        let on = t.height(500.0, 500.0);
        assert!((on - (15.0 - ROAD_CLEARANCE_M)).abs() < 1e-6, "{on}");
        // Within the corridor (shoulder): still at road level.
        assert!((t.height(500.0, 506.0) - on).abs() < 0.05);
        // Far away: the base.
        assert_eq!(t.height(500.0, 700.0), 100.0);
        // The bridge (x = 500, at 140 m) does not pull the terrain up.
        assert_eq!(t.height(500.0, 300.0), 100.0);
        // Halfway through the blend: between road and base.
        let mid = t.height(300.0, 500.0 + 3.0 + SHOULDER_M + BLEND_M / 2.0);
        assert!(mid > 15.0 && mid < 100.0, "{mid}");
    }

    /// Paths, footways, bridleways and hiking paths (decision 2026-12-17,
    /// spec 4.3) conform only their narrow tread: [`PATH_SHOULDER_M`] flat
    /// and an [`PATH_BLEND_M`] blend, where a road pulls the terrain over
    /// [`SHOULDER_M`] + [`BLEND_M`] – so a hiking path across a mountain
    /// leaves the slope beside it as it is.
    #[test]
    fn a_path_conforms_only_its_narrow_tread() {
        let mut g = graph();
        g.edges.truncate(1);
        let mut p = g.clone();
        p.edges[0].class = RoadClass::Path;
        p.edges[0].width_m = 1.8;
        let road = GraphTerrain::new(&g, |_, _| 100.0, 0.5);
        let path = GraphTerrain::new(&p, |_, _| 100.0, 0.5);
        for h in [road.height(500.0, 500.0), path.height(500.0, 500.0)] {
            assert!((h - (15.0 - ROAD_CLEARANCE_M)).abs() < 1e-6, "{h}");
        }
        // A trial depth (spec 4.3 *Resolution decision*): 5 cm instead.
        let shallow = GraphTerrain::new(&g, |_, _| 100.0, 0.5).with_clearance(0.05);
        assert!((shallow.height(500.0, 500.0) - 14.95).abs() < 1e-6);
        // Just beside the tread: still at the path's level.
        assert!(
            (path.height(500.0, 500.0 + 0.9 + PATH_SHOULDER_M) - (15.0 - ROAD_CLEARANCE_M)).abs()
                < 1e-6
        );
        // Past the short blend the natural terrain, where the road's
        // blend still pulls it far down.
        let past = 0.9 + PATH_SHOULDER_M + PATH_BLEND_M + 0.5;
        assert_eq!(path.height(500.0, 500.0 + past), 100.0);
        assert!(road.height(500.0, 500.0 + past) < 50.0);
        assert_eq!(conform_m(RoadClass::Track), (SHOULDER_M, BLEND_M));
        assert_eq!(conform_m(RoadClass::Path), (PATH_SHOULDER_M, PATH_BLEND_M));
    }

    /// Regression (spec §4.8.3, lint 2026-11-13: a third of Liechtenstein's
    /// roads floated > 0.8 m): a 10 % road with a node every 10 m. The
    /// segment behind the one under a point reaches it at their shared node,
    /// 10 m back and 1 m lower, and its cut zone cut the terrain there.
    #[test]
    fn a_climbing_road_is_not_cut_by_its_own_nodes_behind() {
        let mut g = graph();
        g.edges.truncate(1);
        let e = &mut g.edges[0];
        e.points = (0..=60)
            .map(|i| [200.0 + f64::from(i) * 10.0, 500.0])
            .collect();
        e.profile = (0..121).map(|i| f64::from(i) * 0.5).collect(); // 10 %
        let road_at = |x: f64| (x - 200.0) * 0.1;
        let old = GraphTerrain::new(&g, |_, _| 100.0, 15.0);
        let under = old.height(505.0, 500.0);
        assert!(under < road_at(505.0) - 0.8, "the old cut: {under}");
        let new = GraphTerrain::new(&g, |_, _| 100.0, 0.5).nearest_point_only();
        for x in [305.0, 505.0, 707.0] {
            let h = new.height(x, 500.0);
            assert!(
                (h - (road_at(x) - ROAD_CLEARANCE_M)).abs() < 1e-6,
                "{x}: {h}"
            );
            assert!((new.height(x, 503.0) - h).abs() < 1e-6, "across the road");
        }
    }

    /// A tunnel (spec §4.3): the terrain is neither pulled down to the
    /// road nor cut above it, so it stays the natural hill (the client
    /// finds the road under it and draws a tube there); it gets no road
    /// strip either.
    #[test]
    fn terrain_stays_natural_above_a_tunnel() {
        let mut g = graph();
        g.edges[0].tunnel = true;
        g.edges[1].bridge = false;
        g.edges.truncate(1);
        let t = GraphTerrain::new(&g, |_, _| 100.0, 15.0);
        // Over the road (15 m) and beside it: the natural 100 m.
        assert_eq!(t.height(500.0, 500.0), 100.0);
        assert_eq!(t.height(500.0, 503.0), 100.0);
        let pkg = build_package("t", (47.0, 9.5), &g, |_, _| 100.0, 1000.0, 11, 0);
        assert!(pkg.tiles.values().all(|t| t.roads.is_empty()));
        // The same road outside a tunnel pulls the terrain down to it.
        g.edges[0].tunnel = false;
        let t = GraphTerrain::new(&g, |_, _| 100.0, 15.0);
        assert!(t.height(500.0, 500.0) < 20.0);
    }

    /// A road across a steep slope: no mesh triangle may rise above the
    /// road surface (the artefact: green wedges sticking into the road).
    #[test]
    fn terrain_never_shows_through_a_road_on_a_slope() {
        let edge = Edge {
            id: EdgeId(1),
            from: VertexId(0),
            to: VertexId(1),
            points: vec![[0.0, 500.0], [1000.0, 520.0]],
            class: RoadClass::Secondary,
            name: None,
            width_m: 6.5,
            bridge: false,
            tunnel: false,
            dead_end_m: None,
            oneway: ocw_world::graph::Oneway::No,
            bike: Default::default(),
            boundary: false,
            osm_way: 1,
            // Flat road at 300 m.
            profile: vec![300.0; 201],
        };
        let g = RoadGraph {
            vertices: vec![[0.0, 500.0], [1000.0, 520.0]],
            edges: vec![edge],
            boundary_vertices: Default::default(),
        };
        // 60 % side slope: the terrain rises steeply towards +z.
        let p = build_package(
            "slope",
            (47.0, 9.0),
            &g,
            |_, z| 300.0 + 0.6 * (z - 500.0),
            1000.0,
            101,
            0,
        );
        let (worst, at, above, total) = p.road_pokes(0.5);
        assert!(total > 10_000);
        assert_eq!(above, 0, "terrain {worst:.2} m above the road at {at:?}");
        // The uphill side is cut down to the road, further out the slope returns.
        let h = |x, z| p.surface_height(x, z).unwrap();
        assert!(h(500.0, 520.0) <= 300.0);
        assert!(h(500.0, 600.0) > 330.0);
    }

    #[test]
    fn road_strips_on_winding_climbs_keep_the_profile_height() {
        // Regression: strip heights were looked up by the chord length of
        // the resampled points, which cuts every bend; on a tight zigzag
        // climbing at 25 % the strip ended up metres below the road profile
        // (and the terrain conformed to it showed through).
        let points: Vec<[f64; 2]> = (0..=200)
            .map(|i| {
                [
                    100.0 + i as f64 * 3.0,
                    500.0 + if i % 2 == 0 { 0.0 } else { 3.0 },
                ]
            })
            .collect();
        let tmp = Edge {
            id: EdgeId(1),
            from: VertexId(0),
            to: VertexId(1),
            points: points.clone(),
            class: RoadClass::Path,
            name: None,
            width_m: 2.0,
            bridge: false,
            tunnel: false,
            dead_end_m: None,
            oneway: ocw_world::graph::Oneway::No,
            bike: Default::default(),
            boundary: false,
            osm_way: 1,
            profile: vec![],
        };
        let len = tmp.length_m();
        let steps = (len / PROFILE_STEP_M).ceil() as usize;
        let profile = (0..=steps)
            .map(|i| 500.0 + 0.25 * (i as f64 * PROFILE_STEP_M).min(len))
            .collect();
        let edge = Edge { profile, ..tmp };
        let g = RoadGraph {
            vertices: vec![points[0], *points.last().unwrap()],
            edges: vec![edge.clone()],
            boundary_vertices: Default::default(),
        };
        let p = build_package("zigzag", (47.0, 9.0), &g, |_, _| 400.0, 1000.0, 101, 0);
        for s in p.tiles.values().flat_map(|t| &t.roads) {
            for q in &s.points {
                // Every strip point is on the polyline; find its true distance.
                let (mut walked, mut along) = (0.0, None);
                for w in points.windows(2) {
                    let l = ((w[1][0] - w[0][0]).powi(2) + (w[1][1] - w[0][1]).powi(2)).sqrt();
                    let t = (f64::from(q[0]) - w[0][0]) / (w[1][0] - w[0][0]);
                    if (0.0..=1.0).contains(&t) {
                        along = Some(walked + l * t);
                        break;
                    }
                    walked += l;
                }
                let want = edge.height_at(along.unwrap()).unwrap();
                assert!(
                    (f64::from(q[1]) - want).abs() < 0.05,
                    "{q:?}: want {want:.2}"
                );
            }
        }
        let (worst, at, above, _) = p.road_pokes(0.5);
        assert_eq!(above, 0, "terrain {worst:.2} m above the road at {at:?}");
    }

    #[test]
    fn polylines_are_split_per_tile_with_overlap() {
        let pts: Vec<[f64; 3]> = (0..25).map(|i| [f64::from(i) * 100.0, 0.0, 50.0]).collect();
        let runs = split_into_tiles(&pts, 1000.0);
        let keys: Vec<i32> = runs.iter().map(|(k, _)| k.x).collect();
        assert_eq!(keys, vec![0, 1, 2]);
        // Tile 0: x = 0..900 plus the overlap point 1000.
        assert_eq!(runs[0].1.first().unwrap()[0], 0.0);
        assert_eq!(runs[0].1.last().unwrap()[0], 1000.0);
        // Tile 1 starts with the last point of tile 0 (900).
        assert_eq!(runs[1].1[0][0], 900.0);
    }

    #[test]
    fn package_covers_the_roads_and_matches_the_terrain() {
        let g = graph();
        let p = build_package("test", (47.0, 9.0), &g, |_, _| 100.0, 500.0, 51, 1);
        // Roads span tiles x 0..1 and z 0..1, plus a margin of 1.
        assert_eq!(p.tiles.len(), 16);
        assert_eq!(p.spacing_m(), 10.0);
        let h = p.height(500.0, 500.0).unwrap();
        assert!((h - (15.0 - ROAD_CLEARANCE_M)).abs() < 0.05, "{h}");
        // Road strips exist, the bridge too, with their heights.
        let strips: Vec<&RoadStrip> = p.tiles.values().flat_map(|t| &t.roads).collect();
        assert!(
            strips
                .iter()
                .any(|s| s.points.iter().any(|q| (q[1] - 140.0).abs() < 1e-3))
        );
        assert!(strips.iter().all(|s| s.points.len() >= 2));
        // Neighbouring tiles share their border samples.
        let (a, b) = (
            &p.tiles[&TileKey { x: 0, z: 0 }],
            &p.tiles[&TileKey { x: 1, z: 0 }],
        );
        for k in 0..51 {
            assert_eq!(a.heights[k * 51 + 50], b.heights[k * 51]);
        }
        // Survives the binary round trip.
        assert_eq!(WorldPackage::from_bytes(&p.to_bytes()).unwrap(), p);
    }

    #[test]
    fn road_strips_reach_a_little_beyond_a_border_cut() {
        // The road along x ends at the border at x = 800 (vertex 1); the
        // bridge's ends are ordinary.
        let mut g = graph();
        g.boundary_vertices.insert(VertexId(1));
        let p = build_package("test", (47.0, 9.0), &g, |_, _| 100.0, 500.0, 51, 1);
        let max_x = |p: &WorldPackage| {
            p.tiles
                .values()
                .flat_map(|t| &t.roads)
                .flat_map(|s| &s.points)
                .map(|q| q[0])
                .fold(f32::MIN, f32::max)
        };
        assert!((max_x(&p) - (800.0 + BORDER_OVERLAP_M as f32)).abs() < 1e-3);
        let plain = build_package("test", (47.0, 9.0), &graph(), |_, _| 100.0, 500.0, 51, 1);
        assert!((max_x(&plain) - 800.0).abs() < 1e-3);
    }

    /// Islands (spec §4.7, Tenerife): only the tiles near roads, not the
    /// whole box of them (which was 64 % open sea there).
    #[test]
    fn near_roads_cover_leaves_out_the_tiles_far_from_roads() {
        let g = graph();
        let terrain = GraphTerrain::new(&g, |_, _| 100.0, cut_margin_m(100.0, 11));
        let build = |cover| build_package_on("t", (47.0, 9.0), &g, &terrain, 100.0, 11, 1, cover);
        let (boxed, near) = (build(TileCover::Box), build(TileCover::NearRoads));
        assert!(
            near.tiles.len() < boxed.tiles.len(),
            "{} {}",
            near.tiles.len(),
            boxed.tiles.len()
        );
        assert!(near.tiles.keys().all(|k| boxed.tiles.contains_key(k)));
        let with_roads: Vec<TileKey> = boxed
            .tiles
            .values()
            .filter(|t| !t.roads.is_empty())
            .map(|t| t.key)
            .collect();
        // Every road tile is there, with the same terrain and strips.
        for k in &with_roads {
            assert_eq!(near.tiles[k], boxed.tiles[k]);
        }
        // Every tile is within the margin of a road tile.
        assert!(
            near.tiles
                .keys()
                .all(|k| with_roads.iter().any(|r| r.ring(*k) <= 1))
        );
    }

    /// Regression (2026-11-13, Tenerife): the Teide's summit lies 3.3 km
    /// from the nearest road, so `NearRoads` left its tiles out and the
    /// mountain was missing. `NearRoadsAndLand` keeps every tile with land
    /// in the box of the roads, and still no tile of open sea.
    #[test]
    fn land_cover_keeps_a_mountain_far_from_roads_and_drops_the_sea() {
        // Two short coast roads in opposite corners of a 1.2 km box of
        // 100 m tiles; a cone of 3,700 m in the middle; sea (0 m) elsewhere.
        let edge = |id: u32, a: [f64; 2], b: [f64; 2]| Edge {
            id: EdgeId(id.into()),
            from: VertexId(2 * id),
            to: VertexId(2 * id + 1),
            points: vec![a, b],
            class: RoadClass::Secondary,
            name: None,
            width_m: 6.0,
            bridge: false,
            tunnel: false,
            dead_end_m: None,
            oneway: ocw_world::graph::Oneway::No,
            bike: Default::default(),
            boundary: false,
            osm_way: i64::from(id),
            profile: vec![2.0; 21],
        };
        let (a, b, c, d) = ([0.0, 0.0], [100.0, 0.0], [1000.0, 1000.0], [1100.0, 1000.0]);
        let g = RoadGraph {
            vertices: vec![a, b, c, d],
            edges: vec![edge(0, a, b), edge(1, c, d)],
            boundary_vertices: Default::default(),
        };
        let summit = [550.0, 550.0];
        let base = move |x: f64, z: f64| {
            let r = (x - summit[0]).hypot(z - summit[1]);
            (3700.0 * (1.0 - r / 150.0)).max(0.0)
        };
        let terrain = GraphTerrain::new(&g, base, cut_margin_m(100.0, 11));
        let build = |cover| build_package_on("t", (28.0, -16.6), &g, &terrain, 100.0, 11, 1, cover);
        let (near, land) = (
            build(TileCover::NearRoads),
            build(TileCover::NearRoadsAndLand),
        );
        let top = TileKey { x: 5, z: 5 };
        assert!(!near.tiles.contains_key(&top), "the old cover drops it");
        let tile = &land.tiles[&top];
        assert!(tile.roads.is_empty());
        // Sample (5, 5) of the 10 m grid is the summit.
        assert!((tile.heights[5 * 11 + 5] - 3700.0).abs() < 1e-3);
        assert!((land.height(550.0, 550.0).unwrap() - 3700.0).abs() < 1e-3);
        // Every tile of the cone (x, z 4..=6) is in, none of the open sea.
        for z in -1..=11 {
            for x in -1..=11 {
                let key = TileKey { x, z };
                let wet = !tile_has_land(key, 100.0, base);
                let in_near = near.tiles.contains_key(&key);
                assert_eq!(land.tiles.contains_key(&key), in_near || !wet, "{key:?}");
                if (4..=6).contains(&x) && (4..=6).contains(&z) {
                    assert!(!wet, "{key:?}");
                }
            }
        }
        assert!(!land.tiles.contains_key(&TileKey { x: 5, z: 9 }), "sea");
        // The tiles near the roads are the same as before.
        for (k, t) in &near.tiles {
            assert_eq!(&land.tiles[k], t);
        }
        assert_eq!(land.tiles.len(), near.tiles.len() + 9);
        // The roads pass of a region (spec 4.7.3 Q7 (C)) knows the cover
        // without building it: the same tiles for every cover.
        for (cover, pkg) in [
            (TileCover::NearRoads, &near),
            (TileCover::NearRoadsAndLand, &land),
            (TileCover::Box, &build(TileCover::Box)),
        ] {
            let keys: std::collections::BTreeSet<TileKey> =
                cover_keys(&g, 100.0, 1, cover, &base).into_iter().collect();
            assert_eq!(keys, pkg.tiles.keys().copied().collect(), "{cover:?}");
        }
        // The check `world-builder check --peak` uses finds the summit in
        // the new package only.
        let (h, at) = highest_near(&land, [540.0, 560.0], 50.0).unwrap();
        assert!(
            (h - 3700.0).abs() < 1e-3 && at == [550.0, 550.0],
            "{h} {at:?}"
        );
        assert_eq!(highest_near(&near, [540.0, 560.0], 50.0), None);
    }

    #[test]
    fn land_test_sees_a_small_island_and_not_the_sea() {
        let key = TileKey { x: 2, z: -1 };
        assert!(!tile_has_land(key, 1000.0, |_, _| 0.0));
        assert!(!tile_has_land(key, 1000.0, |_, _| LAND_MIN_M));
        // A 60 m islet in the middle of the tile, 5 m high.
        let islet = |x: f64, z: f64| {
            if (x - 2500.0).hypot(z + 500.0) < 30.0 {
                5.0
            } else {
                0.0
            }
        };
        assert!(tile_has_land(key, 1000.0, islet));
        assert!(!tile_has_land(TileKey { x: 3, z: -1 }, 1000.0, islet));
    }

    /// Spec 4.3 *Resolution decision* (2026-12-18): a 1.8 m path across a
    /// 40 % side slope, once along the grid and once diagonal, built on
    /// the former 10 m grid and on the 5 m grid. On the 5 m grid less of
    /// it floats over the drawn ground (the cut beside the tread is 1.5
    /// cells: 7.5 m instead of 15 m), and nothing of it by over 1.5 m.
    #[test]
    fn a_path_on_a_side_slope_floats_less_on_the_5_m_grid() {
        let base = |_: f64, z: f64| 0.4 * z;
        let path = |id: u32, a: [f64; 2], b: [f64; 2]| {
            let tmp = Edge {
                id: EdgeId(u64::from(id)),
                from: VertexId(2 * id),
                to: VertexId(2 * id + 1),
                points: vec![a, b],
                class: RoadClass::Path,
                name: None,
                width_m: 1.8,
                bridge: false,
                tunnel: false,
                dead_end_m: None,
                oneway: ocw_world::graph::Oneway::No,
                bike: Default::default(),
                boundary: false,
                osm_way: i64::from(id),
                profile: vec![],
            };
            let len = tmp.length_m();
            let steps = (len / PROFILE_STEP_M).ceil() as usize;
            let profile = (0..=steps)
                .map(|i| {
                    let t = (i as f64 * PROFILE_STEP_M).min(len) / len;
                    base(0.0, a[1] + (b[1] - a[1]) * t)
                })
                .collect();
            Edge { profile, ..tmp }
        };
        let g = RoadGraph {
            vertices: vec![
                [100.0, 302.5],
                [900.0, 302.5],
                [100.0, 520.0],
                [900.0, 690.0],
            ],
            edges: vec![
                path(0, [100.0, 302.5], [900.0, 302.5]),
                path(1, [100.0, 520.0], [900.0, 690.0]),
            ],
            boundary_vertices: Default::default(),
        };
        let share = |samples: u32| {
            let p = build_package("slope", (47.0, 9.0), &g, base, 1000.0, samples, 0);
            assert_eq!(p.spacing_m(), 1000.0 / f64::from(samples - 1));
            let (worst, at, above, _) = p.road_pokes(0.5);
            assert_eq!(above, 0, "terrain {worst:.2} m above the path at {at:?}");
            crate::lint::float_share(&p)
        };
        let (ten, five) = (share(101), share(ocw_world::grid::GRID_SAMPLES));
        assert_eq!(ocw_world::grid::GRID_SPACING_M, 5.0);
        assert_eq!(cut_margin_m(1000.0, ocw_world::grid::GRID_SAMPLES), 7.5);
        assert!(
            ten.path[0] > 700 && ten.path[0] == five.path[0],
            "{ten:?} {five:?}"
        );
        assert_eq!(five.road, [0; 4]);
        eprintln!("10 m: {ten:?}\n 5 m: {five:?}");
        assert!(ten.path[1] > 100, "{ten:?}");
        assert_eq!(five.path[1], 0, "{five:?}");
        assert_eq!(five.path[2], 0, "{five:?}");
    }
}
