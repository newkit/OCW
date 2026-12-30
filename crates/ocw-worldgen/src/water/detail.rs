//! Opt-in detail for the Earth builder. Survey the whole source before
//! releasing the DEM, then cut complete replacements against the *final*
//! terrain and roads. All rejected locations keep the original surfaces.

use std::collections::{BTreeMap, HashSet, VecDeque};
use std::sync::Arc;

use glam::DVec2;
use ocw_world::package::{Tile, TileKey, WorldPackage};
use ocw_world::road_clear::RoadSpace;
use ocw_world::water_detail::{Cell, Face, Surface, Vertex, WaterTile};

use super::WaterLevels;
use super::channel::{Exception, Point, Survey};
use super::network::Network;
use super::pond::Pond;

mod cells;
mod streams;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Skip {
    Border,
    Protected,
    Overlap,
    Geometry,
    Budget,
    Transition,
    /// The water would stand on a wall above the ground beside it.
    Raised,
}

/// A pond's surface stands at most this far above the ground at its shore.
/// A bank up to there reads as the dam of a pond on a slope.
pub const MAX_POND_RAISED_M: f64 = 1.0;

/// Why a stretch of a stream keeps its plain ribbon.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Plain {
    /// No bed and level could be fitted to the reach.
    Unsolved(Exception),
    /// The ribbon belongs to no single mapped stream of its width.
    Unmatched,
    /// A road, a building or other kept ground is too near.
    Protected,
    /// The outermost cells of a tile.
    Border,
    /// Another stream's ribbon crosses the same cells.
    Neighbour,
    /// A run too short to be worth a bed ([`streams::MIN_RUN_M`]).
    Short,
    /// The run was solved, but does not fit the final ground.
    Rejected(Skip),
}

#[derive(Default, Debug)]
pub struct Report {
    pub ponds: usize,
    pub reaches: usize,
    pub spans: usize,
    pub unsolved: usize,
    /// Metres of streams with a bed, and of plain ones by the reason.
    pub detailed_m: f64,
    pub plain_m: BTreeMap<Plain, f64>,
    /// One line per stretch left plain: way, reason, length and middle.
    pub list: Vec<PlainRun>,
    /// Ponds left to the grid, by reason.
    pub plain_ponds: BTreeMap<String, usize>,
    /// Ponds left to the grid since they stand too high above the ground
    /// beside them: id, metres and place.
    pub raised_ponds: Vec<(i64, f64, Point)>,
    /// Plain pieces under 25 m between two runs of a stream, by reason.
    pub breaks: BTreeMap<Plain, usize>,
    /// Breaks the apps draw in the stream's own colour ([`RUN_ON_M`]).
    pub run_on: usize,
    pub retained: BTreeMap<Skip, usize>,
    pub bytes: usize,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlainRun {
    pub way: Option<i64>,
    pub why: Plain,
    pub length_m: f64,
    pub at: Point,
}

impl Report {
    fn plain(&mut self, run: PlainRun) {
        *self.plain_m.entry(run.why).or_default() += run.length_m;
        match self.list.last_mut() {
            // The next span of the same stretch.
            Some(last)
                if (last.way, last.why) == (run.way, run.why)
                    && DVec2::from(last.at).distance(run.at.into())
                        <= 0.5 * last.length_m + run.length_m + 1. =>
            {
                let t = run.length_m / (last.length_m + run.length_m);
                last.at = DVec2::from(last.at).lerp(run.at.into(), t).into();
                last.length_m += run.length_m;
            }
            _ => self.list.push(run),
        }
    }

    /// The streams' kilometres with a bed and without, the largest reason
    /// first.
    pub fn summary(&self) -> String {
        let plain: f64 = self.plain_m.values().sum();
        let mut by: Vec<_> = self.plain_m.iter().collect();
        by.sort_by(|a, b| b.1.total_cmp(a.1));
        let by: Vec<_> = by
            .into_iter()
            .map(|(why, m)| format!("{why:?} {:.1} km", m / 1000.))
            .collect();
        format!(
            "water detail: {:.1} of {:.1} km of streams have a bed ({:.1} %); plain: {}; short breaks inside streams: {:?}, {} breaks run on in colour; ponds left to the grid: {:?}, on a wall above the ground: {:?}",
            self.detailed_m / 1000.,
            (self.detailed_m + plain) / 1000.,
            100. * self.detailed_m / (self.detailed_m + plain).max(1.),
            by.join(", "),
            self.breaks,
            self.run_on,
            self.plain_ponds,
            self.raised_ponds
                .iter()
                .map(|p| (p.0, (p.1 * 10.).round() / 10.))
                .collect::<Vec<_>>()
        )
    }
}

#[derive(Clone, Copy, Debug)]
struct Sample {
    p: DVec2,
    bed: f64,
    level: f64,
    flow: DVec2,
    station_m: f64,
    shore_m: f64,
}

impl Sample {
    fn interpolate(self, b: Self, t: f64) -> Self {
        let lerp = |a, b| a + (b - a) * t;
        Self {
            p: self.p.lerp(b.p, t),
            bed: lerp(self.bed, b.bed),
            level: lerp(self.level, b.level),
            flow: self.flow.lerp(b.flow, t),
            station_m: lerp(self.station_m, b.station_m),
            shore_m: lerp(self.shore_m, b.shore_m),
        }
    }

    fn vertex(&self, p: DVec2) -> Vertex {
        Vertex {
            bed: [p.x as f32, self.bed as f32, p.y as f32],
            level: self.level as f32,
            flow: self.flow.as_vec2().into(),
            station_m: self.station_m as f32,
            shore_m: self.shore_m as f32,
        }
    }
}

struct Triangle {
    vertices: [Sample; 3],
    surface: Surface,
}

struct Grid<'a> {
    pkg: &'a WorldPackage,
    tile: &'a Tile,
    origin: DVec2,
    n: u32,
    step: f64,
    size: f64,
    roads: RoadSpace,
    kept: &'a HashSet<(i64, i64)>,
    water: BTreeMap<u32, f32>,
    // Original ribbon footprints, including the spans that will stay
    // draped where an adjacent channel receives a real bed.
    ribbons: BTreeMap<u32, Vec<(usize, usize)>>,
}

impl<'a> Grid<'a> {
    fn new(pkg: &'a WorldPackage, tile: &'a Tile, kept: &'a HashSet<(i64, i64)>) -> Self {
        let size = f64::from(pkg.tile_size_m);
        let mut grid = Self {
            pkg,
            tile,
            size,
            kept,
            n: pkg.samples - 1,
            step: pkg.spacing_m(),
            origin: tile.key.origin(size).into(),
            roads: RoadSpace::for_tile(pkg, tile.key),
            water: pkg
                .landuse
                .as_ref()
                .and_then(|l| l.tiles.get(&tile.key))
                .map(|t| t.water.iter().copied().collect())
                .unwrap_or_default(),
            ribbons: BTreeMap::new(),
        };
        if let Some(lines) = pkg
            .look
            .water_lines
            .as_ref()
            .and_then(|w| w.tiles.get(&tile.key))
        {
            for (id, line) in lines.iter().enumerate() {
                let rows = ocw_world::water_lines::ribbon_rows(&line.points);
                for (j, pair) in rows.windows(2).enumerate() {
                    let mut lo = DVec2::splat(f64::INFINITY);
                    let mut hi = DVec2::splat(f64::NEG_INFINITY);
                    for &[x, _, z] in pair.iter().flatten() {
                        let p = (DVec2::new(f64::from(x), f64::from(z)) - grid.origin) / grid.step;
                        lo = lo.min(p);
                        hi = hi.max(p);
                    }
                    let [x0, z0] = (lo - 0.001).floor().as_uvec2().to_array();
                    let [x1, z1] = (hi + 0.001).floor().as_uvec2().to_array();
                    for z in z0..=z1.min(grid.n - 1) {
                        for x in x0..=x1.min(grid.n - 1) {
                            grid.ribbons
                                .entry(z * grid.n + x)
                                .or_default()
                                .push((id, j));
                        }
                    }
                }
            }
        }
        grid
    }

    fn height(&self, x: i32, z: i32) -> f32 {
        self.tile.heights[z as usize * (self.n + 1) as usize + x as usize]
    }

    fn protected(&self, x: u32, z: u32) -> bool {
        // Leave at least one regular cell between the replacement and
        // every tile boundary. A neighbour need never load to close it.
        if x == 0 || z == 0 || x + 1 >= self.n || z + 1 >= self.n {
            return true;
        }
        let centre = self.origin + (DVec2::new(f64::from(x), f64::from(z)) + 0.5) * self.step;
        if self.roads.near(
            centre.into(),
            self.step * std::f64::consts::FRAC_1_SQRT_2 + 0.4,
        ) {
            return true;
        }
        let k = self.tile.key;
        let i = i64::from(k.x) * i64::from(self.n) + i64::from(x);
        let j = i64::from(k.z) * i64::from(self.n) + i64::from(z);
        (i..=i + 1).any(|x| (j..=j + 1).any(|z| self.kept.contains(&(x, z))))
    }

    // Only the four-corner quads that the renderer actually draws.
    fn water_quad(&self, cell: u32) -> Option<[f32; 4]> {
        let stride = self.n + 1;
        let k = cell + cell / self.n;
        Some([
            *self.water.get(&k)?,
            *self.water.get(&(k + 1))?,
            *self.water.get(&(k + stride))?,
            *self.water.get(&(k + stride + 1))?,
        ])
    }

    fn area_water(&self, out: &mut WaterTile, pond: Option<f64>) -> Result<(), Skip> {
        if self.water.is_empty() {
            return Ok(());
        }
        let mut pending = VecDeque::new();
        for &c in out.cells.keys() {
            if let Some(levels) = self.water_quad(c) {
                if pond.is_none_or(|h| levels.iter().any(|&v| (f64::from(v) - h).abs() > 0.05)) {
                    return Err(Skip::Overlap);
                }
                pending.push_back((c, 0));
            }
        }
        // The old pond can extend beyond its actual shore. Cover the
        // connected apron at the same level with the original ground,
        // keeping its diagonal. Do not mask a neighbouring water body.
        while let Some((c, distance)) = pending.pop_front() {
            for next in [c - 1, c + 1, c - self.n, c + self.n] {
                if out.cells.contains_key(&next) {
                    continue;
                }
                let Some(levels) = self.water_quad(next) else {
                    continue;
                };
                if levels
                    .iter()
                    .any(|&l| (f64::from(l) - pond.unwrap()).abs() > 0.05)
                {
                    continue;
                }
                let (x, z) = (next % self.n, next / self.n);
                if distance >= 3 || x == 0 || z == 0 || x + 1 >= self.n || z + 1 >= self.n {
                    return Err(Skip::Overlap);
                }
                let a = out.vertices.len() as u32;
                for (i, j) in [(x, z), (x + 1, z), (x, z + 1), (x + 1, z + 1)] {
                    let h = self.height(i as i32, j as i32);
                    out.vertices.push(Vertex {
                        bed: [i as f32 * self.step as f32, h, j as f32 * self.step as f32],
                        level: h,
                        flow: [0.; 2],
                        station_m: 0.,
                        shore_m: -(self.step as f32),
                    });
                }
                out.cells.insert(
                    next,
                    Cell {
                        replace_area: true,
                        faces: [[a, a + 2, a + 1], [a + 1, a + 2, a + 3]]
                            .map(|indices| Face {
                                indices,
                                surface: Surface::Bank,
                            })
                            .to_vec(),
                    },
                );
                pending.push_back((next, distance + 1));
            }
        }
        Ok(())
    }

    /// How far a pond's surface stands above the ground at its shore, at
    /// most, and where.
    fn raised(&self, p: &Pond) -> (f64, Point) {
        p.vertices
            .iter()
            .filter(|v| v.shore_m == 0.)
            .filter_map(|v| {
                let h = self.pkg.surface_height(v.point[0], v.point[1])?;
                Some((p.level - h, v.point))
            })
            .max_by(|a, b| a.0.total_cmp(&b.0))
            .unwrap_or((0., p.vertices[0].point))
    }

    fn pond(&self, p: &Pond) -> Result<WaterTile, Skip> {
        let triangles: Vec<_> = p
            .triangles
            .iter()
            .map(|tri| Triangle {
                surface: Surface::Pond,
                vertices: tri.map(|i| {
                    let v = &p.vertices[i as usize];
                    Sample {
                        p: v.point.into(),
                        bed: p.level - v.depth,
                        level: p.level,
                        flow: DVec2::ZERO,
                        station_m: 0.,
                        shore_m: v.shore_m,
                    }
                }),
            })
            .collect();
        let tile = cells::build(self, &triangles, Some(p.level))?;
        if self.raised(p).0 > MAX_POND_RAISED_M {
            return Err(Skip::Raised);
        }
        Ok(tile)
    }
}

/// A plan only exists when requested. It holds no DEM or OSM borrow.
pub struct Plan {
    ponds: Vec<Pond>,
    streams: streams::Sources,
    unsolved: usize,
    plain_ponds: BTreeMap<String, usize>,
}

impl Plan {
    pub fn survey(
        network: &Network,
        levels: &WaterLevels<'_>,
        ground: &dyn Fn(Point) -> Option<f64>,
        blocked: &dyn Fn(Point, Point, f64) -> bool,
    ) -> Self {
        let heights: BTreeMap<_, _> = levels
            .lakes
            .iter()
            .zip(&levels.lake_levels)
            .map(|(l, h)| (l.osm_id, *h))
            .collect();
        let mut anchors = BTreeMap::new();
        let mut ponds = Vec::new();
        let mut plain_ponds = BTreeMap::<String, usize>::new();
        for basin in &network.basins {
            let level = heights.get(&basin.id).copied().flatten();
            match basin.pond(level, |a, b| blocked(a, b, 0.)) {
                Ok(pond) => {
                    for &id in &basin.connections {
                        anchors.insert(id, pond.level);
                    }
                    ponds.push(pond);
                }
                Err(why) => *plain_ponds.entry(format!("{why:?}")).or_default() += 1,
            }
        }
        ponds.sort_by_key(|p| p.id);
        let profiles = network.profiles(&Survey {
            ground,
            blocked,
            level: &|id| anchors.get(&id).copied(),
        });
        Self {
            unsolved: profiles.skipped.len() + network.basins.len() - ponds.len(),
            ponds,
            plain_ponds,
            streams: streams::Sources::new(network, profiles),
        }
    }

    /// Build only for the regular Earth grid. Apply each independent
    /// location atomically, retaining both legacy representations.
    pub fn bake(&self, pkg: &mut WorldPackage, kept: &HashSet<(i64, i64)>) -> Report {
        pkg.look.water_detail.clear();
        let mut report = Report {
            unsolved: self.unsolved,
            plain_ponds: self.plain_ponds.clone(),
            ..Report::default()
        };
        if pkg.tile_size_m != 1000.
            || pkg.samples != ocw_world::grid::GRID_SAMPLES
            || !matches!(pkg.projection(), ocw_world::geo::Projection::Utm(_))
        {
            return report;
        }
        let mut by_tile: BTreeMap<TileKey, Vec<&Pond>> = BTreeMap::new();
        for p in &self.ponds {
            let key = TileKey::containing(p.vertices[0].point, f64::from(pkg.tile_size_m));
            by_tile.entry(key).or_default().push(p);
        }
        for (&key, tile) in &pkg.tiles {
            let lines = pkg
                .look
                .water_lines
                .as_ref()
                .and_then(|l| l.tiles.get(&key));
            if lines.is_none() && !by_tile.contains_key(&key) {
                continue;
            }
            let g = Grid::new(pkg, tile, kept);
            let mut out = WaterTile {
                size_m: pkg.tile_size_m,
                ..Default::default()
            };
            let mut add = |part: Result<WaterTile, Skip>| {
                let result = part.and_then(|patch| merge(&mut out, patch));
                match result {
                    Ok(0) => report.ponds += 1,
                    Ok(n) => {
                        report.reaches += 1;
                        report.spans += n;
                    }
                    Err(reason) => *report.retained.entry(reason).or_default() += 1,
                }
                result.map(|_| ())
            };
            let mut raised = Vec::new();
            for p in by_tile.get(&key).into_iter().flatten() {
                if add(g.pond(p)) == Err(Skip::Raised) {
                    let (over, at) = g.raised(p);
                    raised.push((p.id, over, at));
                }
            }
            let (mut left, mut breaks) = (Vec::new(), BTreeMap::new());
            if let Some(lines) = lines {
                (left, breaks) = self.streams.add_runs(&g, lines, add);
            }
            report.raised_ponds.append(&mut raised);
            for (why, n) in breaks {
                *report.breaks.entry(why).or_default() += n;
            }
            for (run, detailed) in left {
                if detailed {
                    report.detailed_m += run.length_m;
                } else {
                    report.plain(run);
                }
            }
            if !out.cells.is_empty() {
                debug_assert!(out.check(pkg.samples).is_ok());
                report.bytes += out.bytes();
                pkg.look.water_detail.insert(key, Arc::new(out));
            }
        }
        report.run_on = run_on(pkg);
        report
    }
}

/// Up to this far apart two beds of one stream are drawn as one: the ribbon
/// between them keeps their colour (m).
pub const RUN_ON_M: f64 = 40.;

/// Marks the ends on both sides of a short break, inside a tile and over
/// its border, and counts the breaks.
fn run_on(pkg: &mut WorldPackage) -> usize {
    struct Open {
        tile: TileKey,
        at: [f32; 4],
        plain_m: f64,
        shared_m: f64,
    }
    let Some(lines) = pkg.look.water_lines.as_ref() else {
        return 0;
    };
    let mut marks: BTreeMap<TileKey, Vec<[f32; 4]>> = BTreeMap::new();
    // The spans on a border stand in both tiles.
    let mut borders: BTreeMap<[u32; 4], Vec<Open>> = BTreeMap::new();
    let mut count = 0;
    for (&tile, patch) in &pkg.look.water_detail {
        for (id, line) in lines.tiles.get(&tile).into_iter().flatten().enumerate() {
            let p = &line.points;
            let beds: Vec<usize> = (0..p.len().saturating_sub(1))
                .filter(|&j| patch.replaced.contains(&[id as u32, j as u32]))
                .collect();
            let (Some(&first), Some(&last)) = (beds.first(), beds.last()) else {
                continue;
            };
            let metres = |from: usize, to: usize| -> f64 {
                p[from..=to]
                    .windows(2)
                    .map(|w| f64::from((w[1][0] - w[0][0]).hypot(w[1][2] - w[0][2])))
                    .sum()
            };
            for w in beds.windows(2).filter(|w| w[1] > w[0] + 1) {
                if metres(w[0] + 1, w[1]) <= RUN_ON_M {
                    marks
                        .entry(tile)
                        .or_default()
                        .extend([p[w[0] + 1], p[w[1]]]);
                    count += 1;
                }
            }
            let n = p.len() - 1;
            for (span, at, plain_m) in [
                (0, p[first], metres(0, first)),
                (n - 1, p[last + 1], metres(last + 1, n)),
            ] {
                let (a, b) = (p[span], p[span + 1]);
                borders
                    .entry([a[0], a[2], b[0], b[2]].map(f32::to_bits))
                    .or_default()
                    .push(Open {
                        tile,
                        at,
                        plain_m,
                        shared_m: metres(span, span + 1),
                    });
            }
        }
    }
    for pair in borders.values() {
        if let [a, b] = pair.as_slice()
            && a.tile != b.tile
            // Both walks include the same border span.
            && a.plain_m + b.plain_m - a.shared_m <= RUN_ON_M
        {
            marks.entry(a.tile).or_default().push(a.at);
            marks.entry(b.tile).or_default().push(b.at);
            count += 1;
        }
    }
    for (tile, at) in marks {
        let o = tile.origin(f64::from(pkg.tile_size_m));
        let patch = Arc::make_mut(pkg.look.water_detail.get_mut(&tile).expect("marked"));
        for [x, _, z, width] in at {
            let [x, z] = [f64::from(x) - o[0], f64::from(z) - o[1]].map(|v| v as f32);
            patch.run_on(x, z, width * 0.5);
        }
    }
    count
}

fn merge(out: &mut WaterTile, patch: WaterTile) -> Result<usize, Skip> {
    if !out.replaced.is_disjoint(&patch.replaced)
        || patch.cells.keys().any(|k| out.cells.contains_key(k))
    {
        return Err(Skip::Overlap);
    }
    if out.bytes() + patch.bytes() > ocw_world::water_detail::MAX_BYTES {
        return Err(Skip::Budget);
    }
    let base = out.vertices.len() as u32;
    let n = patch.replaced.len();
    out.vertices.extend(patch.vertices);
    out.replaced.extend(patch.replaced);
    for (key, mut c) in patch.cells {
        for f in &mut c.faces {
            f.indices = f.indices.map(|i| i + base);
        }
        out.cells.insert(key, c);
    }
    Ok(n)
}

#[cfg(test)]
mod tests;
