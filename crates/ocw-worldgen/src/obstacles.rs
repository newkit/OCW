//! The section `OBST` (spec §14 Phase 12 K3, 12B): static obstacles near
//! the roads from OSM – `barrier=*` nodes and ways (gates, bollards, lift
//! gates, blocks, cycle barriers, fences, walls, hedges, guard rails,
//! kerbs), posts and pylons (`power=pole|tower`, `man_made=utility_pole`,
//! guide posts) – and the tree cells of the package's tree placement
//! ([`ocw_world::trees`]). The 2 m corridor rule: only what lies within
//! wild mode's reach of a road ([`WILD_REACH_M`] beside the centre line)
//! plus [`CORRIDOR_MARGIN_M`] is kept; point barriers within 2 m of a
//! carriageway are the road's ([`ROAD_BARRIER`]: drawn with
//! `display.road_barriers`, never solid, Q7), on it also [`ON_ROAD`]; the
//! parts of barrier lines on a carriageway are cut out.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use ocw_world::geo::Projection;
use ocw_world::obstacles::{
    CORRIDOR_MARGIN_M, LineObstacle, ON_ROAD, ObstacleKind, Obstacles, PointObstacle, ROAD_BARRIER,
    WILD_REACH_M,
};
use ocw_world::{TileKey, WorldPackage};

use crate::osm::{OsmError, Tags, par_elements, way_box_overlaps};

/// Keys kept on obstacle nodes and ways.
fn kept(k: &str) -> bool {
    matches!(
        k,
        "barrier" | "power" | "man_made" | "information" | "height" | "highway" | "material"
    )
}

/// Whether a node is an obstacle (its kind, [`ObstacleKind::of_point`]).
fn point_kind(tags: &Tags) -> Option<ObstacleKind> {
    ObstacleKind::of_point(&|k: &str| tags.get(k).cloned())
}

/// OSM barrier ways, obstacle nodes and the nodes the ways use.
#[derive(Debug, Clone, Default)]
pub struct BarrierData {
    /// Node id → (lat, lon).
    pub nodes: HashMap<i64, (f64, f64)>,
    /// Obstacle nodes (barriers, posts) with their kept tags.
    pub points: Vec<(i64, Tags)>,
    /// Barrier ways: node ids and kept tags.
    pub ways: Vec<(i64, Vec<i64>, Tags)>,
    /// Power lines through towers (v6.58): their nodes and state.
    pub power_lines: Vec<PowerLine>,
}

/// An OSM power line (`power=line|minor_line`, or with a lifecycle prefix:
/// `disused:power=line`, `abandoned:…`, `removed:…`, `razed:…`,
/// `demolished:…`).
#[derive(Debug, Clone, PartialEq)]
pub struct PowerLine {
    pub id: i64,
    pub nodes: Vec<i64>,
    /// Out of service or gone: a lifecycle prefix or `disused` /
    /// `abandoned=yes`.
    pub dismantled: bool,
    /// Has any fact besides `power=line` (voltage, operator, name, cables,
    /// circuits, ref): a line someone mapped as a working line.
    pub described: bool,
}

/// Lifecycle prefixes of a feature out of service or gone (OSM).
const LIFECYCLE: [&str; 5] = ["disused", "abandoned", "removed", "razed", "demolished"];

/// The power line of an OSM way, if it is one (see [`PowerLine`]).
pub fn power_line<'a>(
    id: i64,
    nodes: Vec<i64>,
    tags: impl Iterator<Item = (&'a str, &'a str)> + Clone,
) -> Option<PowerLine> {
    let is_line = |v: &str| matches!(v, "line" | "minor_line");
    let mut line = false;
    let mut dismantled = false;
    let mut described = false;
    for (k, v) in tags {
        if k == "power" && is_line(v) {
            line = true;
        }
        if let Some((prefix, rest)) = k.split_once(':')
            && LIFECYCLE.contains(&prefix)
            && rest == "power"
            && is_line(v)
        {
            line = true;
            dismantled = true;
        }
        if LIFECYCLE.contains(&k) && v != "no" {
            dismantled = true;
        }
        if matches!(
            k,
            "voltage" | "operator" | "name" | "cables" | "circuits" | "ref"
        ) {
            described = true;
        }
    }
    line.then_some(PowerLine {
        id,
        nodes,
        dismantled,
        described,
    })
}

/// How near (m) the towers of a bare line must stand to a dismantled
/// line to count as the same corridor (the Envalira's two rows stand 100 –
/// 140 m apart).
pub const ALONGSIDE_M: f64 = 150.0;

/// The towers (`power=tower` node ids of `data`) of dismantled power lines,
/// which are not drawn (v6.58; the Port d'Envalira, 2026-11-26: OSM keeps
/// the towers of the 110 kV line Grau Roig – L'Hospitalet, replaced by an
/// underground cable and taken down, as `power=tower` on a line tagged
/// `disused:power=line`, and a second row on a bare `power=line` beside
/// it; the locals see nothing there):
/// - a tower all of whose lines are dismantled;
/// - a tower all of whose lines are bare (no voltage, operator, name,
///   cables, circuits or ref) and run alongside a dismantled line: at
///   least 80 % of their towers within [`ALONGSIDE_M`] of its course – the
///   same dismantled corridor mapped twice.
///
/// Towers on no line stay (a lone mapped tower is drawn as before).
pub fn dismantled_towers(data: &BarrierData, proj: &Projection) -> HashSet<i64> {
    let towers: HashSet<i64> = data
        .points
        .iter()
        .filter(|(_, t)| point_kind(t) == Some(ObstacleKind::Pylon))
        .map(|p| p.0)
        .collect();
    let at = |id: i64| {
        data.nodes
            .get(&id)
            .map(|&(lat, lon)| proj.project(lat, lon))
    };
    let mut lines_of: HashMap<i64, Vec<usize>> = HashMap::new();
    for (i, l) in data.power_lines.iter().enumerate() {
        for &n in &l.nodes {
            if towers.contains(&n) {
                lines_of.entry(n).or_default().push(i);
            }
        }
    }
    let all_dismantled = |n: &i64| {
        lines_of
            .get(n)
            .is_some_and(|ls| ls.iter().all(|&i| data.power_lines[i].dismantled))
    };
    let mut out: HashSet<i64> = towers.iter().copied().filter(all_dismantled).collect();
    // Bare lines alongside the dismantled lines (their course through
    // their nodes).
    let gone: Vec<([f64; 2], [f64; 2])> = data
        .power_lines
        .iter()
        .filter(|l| l.dismantled)
        .flat_map(|l| {
            let pts: Vec<[f64; 2]> = l.nodes.iter().filter_map(|&n| at(n)).collect();
            pts.windows(2).map(|w| (w[0], w[1])).collect::<Vec<_>>()
        })
        .collect();
    if gone.is_empty() {
        return out;
    }
    let near_gone = |p: [f64; 2]| {
        gone.iter()
            .any(|&(a, b)| crate::spatial::foot_on_segment(p, a, b).0 <= ALONGSIDE_M)
    };
    let alongside: Vec<bool> = data
        .power_lines
        .iter()
        .map(|l| {
            if l.dismantled || l.described {
                return false;
            }
            let pts: Vec<[f64; 2]> = l
                .nodes
                .iter()
                .filter(|n| towers.contains(n))
                .filter_map(|&n| at(n))
                .collect();
            !pts.is_empty() && pts.iter().filter(|&&p| near_gone(p)).count() * 5 >= pts.len() * 4
        })
        .collect();
    for (&n, ls) in &lines_of {
        if ls
            .iter()
            .all(|&i| data.power_lines[i].dismantled || alongside[i])
        {
            out.insert(n);
        }
    }
    out
}

impl BarrierData {
    /// Two passes: barrier ways, then the nodes (theirs and the obstacle
    /// nodes).
    pub fn read_pbf(path: &Path) -> Result<Self, OsmError> {
        let all = par_elements(path, |el, out| {
            if let osmpbf::Element::Way(w) = el {
                if w.tags().any(|(k, _)| k == "barrier") {
                    let tags: Tags = w
                        .tags()
                        .filter(|(k, _)| kept(k))
                        .map(|(k, v)| (k.to_string(), v.to_string()))
                        .collect();
                    out.push(Ok((w.id(), w.refs().collect::<Vec<_>>(), tags)));
                } else if let Some(l) = power_line(w.id(), w.refs().collect(), w.tags()) {
                    out.push(Err(l));
                }
            }
        })?;
        let mut ways = Vec::new();
        let mut power_lines = Vec::new();
        for w in all {
            match w {
                Ok(b) => ways.push(b),
                Err(l) => power_lines.push(l),
            }
        }
        let needed: HashSet<i64> = ways.iter().flat_map(|w| w.1.iter().copied()).collect();
        let found = par_elements(path, |el, out| {
            let (id, lat, lon, tags): (i64, f64, f64, Vec<(&str, &str)>) = match el {
                osmpbf::Element::Node(n) => (n.id(), n.lat(), n.lon(), n.tags().collect()),
                osmpbf::Element::DenseNode(n) => (n.id(), n.lat(), n.lon(), n.tags().collect()),
                _ => return,
            };
            let tags: Tags = tags
                .into_iter()
                .filter(|(k, _)| kept(k))
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect();
            let obstacle = point_kind(&tags).is_some();
            if obstacle || needed.contains(&id) {
                out.push((id, (lat, lon), obstacle.then_some(tags)));
            }
        })?;
        let mut d = Self {
            ways,
            power_lines,
            ..Default::default()
        };
        for (id, p, tags) in found {
            d.nodes.insert(id, p);
            if let Some(t) = tags {
                d.points.push((id, t));
            }
        }
        Ok(d)
    }

    /// Reads several extracts and merges them (by id).
    pub fn read_pbfs(paths: &[PathBuf]) -> Result<Self, String> {
        let mut out = Self::default();
        let (mut ways, mut points) = (HashSet::new(), HashSet::new());
        for p in paths {
            let d = Self::read_pbf(p).map_err(|e| format!("{}: {e}", p.display()))?;
            out.nodes.extend(d.nodes);
            for w in d.ways {
                if ways.insert(w.0) {
                    out.ways.push(w);
                }
            }
            for n in d.points {
                if points.insert(n.0) {
                    out.points.push(n);
                }
            }
            for l in d.power_lines {
                if !out.power_lines.iter().any(|o| o.id == l.id) {
                    out.power_lines.push(l);
                }
            }
        }
        Ok(out)
    }

    /// Keeps what overlaps (south, west, north, east).
    pub fn retain_near(&mut self, bounds: (f64, f64, f64, f64)) {
        let nodes = &self.nodes;
        self.ways
            .retain(|w| way_box_overlaps(w.1.iter().filter_map(|n| nodes.get(n)), bounds));
        self.points.retain(|(id, _)| {
            nodes
                .get(id)
                .is_some_and(|p| way_box_overlaps(std::iter::once(p), bounds))
        });
        let used: HashSet<i64> = self
            .ways
            .iter()
            .flat_map(|w| w.1.iter().copied())
            .chain(self.points.iter().map(|p| p.0))
            .collect();
        self.nodes.retain(|id, _| used.contains(id));
    }
}

/// A road strip segment: centre line ends and half width.
#[derive(Debug, Clone, Copy)]
struct StripSeg {
    a: [f64; 2],
    b: [f64; 2],
    half: f64,
}

/// The road strips of a package in a grid, for distances to the roads.
pub struct StripIndex {
    cell: f64,
    segs: Vec<StripSeg>,
    grid: HashMap<(i64, i64), Vec<u32>>,
}

/// What [`StripIndex::nearest`] finds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RoadNear {
    /// Distance to the nearest centre line (m).
    pub centre_m: f64,
    /// Distance beyond the nearest carriageway's edge (m, < 0 on it).
    pub edge_m: f64,
    /// Direction of the road with the nearest edge (rad, 0 = +x).
    pub angle: f64,
    /// Its width (m).
    pub width_m: f64,
}

impl StripIndex {
    pub fn new(pkg: &WorldPackage) -> Self {
        let cell = 32.0;
        let mut segs = Vec::new();
        let mut grid: HashMap<(i64, i64), Vec<u32>> = HashMap::new();
        for t in pkg.tiles.values() {
            for r in &t.roads {
                let half = f64::from(r.width_m) / 2.0;
                for w in r.points.windows(2) {
                    let (a, b) = (
                        [f64::from(w[0][0]), f64::from(w[0][2])],
                        [f64::from(w[1][0]), f64::from(w[1][2])],
                    );
                    let i = segs.len() as u32;
                    segs.push(StripSeg { a, b, half });
                    let (x0, x1) = (
                        (a[0].min(b[0]) / cell).floor() as i64,
                        (a[0].max(b[0]) / cell).floor() as i64,
                    );
                    let (z0, z1) = (
                        (a[1].min(b[1]) / cell).floor() as i64,
                        (a[1].max(b[1]) / cell).floor() as i64,
                    );
                    for x in x0..=x1 {
                        for z in z0..=z1 {
                            grid.entry((x, z)).or_default().push(i);
                        }
                    }
                }
            }
        }
        Self { cell, segs, grid }
    }

    /// The nearest road within `max` m of the centre line (by the edge
    /// distance), `None` if none.
    pub fn nearest(&self, p: [f64; 2], max: f64) -> Option<RoadNear> {
        let r = (max / self.cell).ceil() as i64 + 1;
        let (cx, cz) = (
            (p[0] / self.cell).floor() as i64,
            (p[1] / self.cell).floor() as i64,
        );
        let mut best: Option<RoadNear> = None;
        let mut centre = f64::INFINITY;
        for x in cx - r..=cx + r {
            for z in cz - r..=cz + r {
                for &i in self.grid.get(&(x, z)).into_iter().flatten() {
                    let s = self.segs[i as usize];
                    let d = ocw_world::obstacles::segment_distance(p, s.a, s.b);
                    centre = centre.min(d);
                    if d <= max && best.is_none_or(|b| d - s.half < b.edge_m) {
                        best = Some(RoadNear {
                            centre_m: d,
                            edge_m: d - s.half,
                            angle: (s.b[1] - s.a[1]).atan2(s.b[0] - s.a[0]),
                            width_m: 2.0 * s.half,
                        });
                    }
                }
            }
        }
        best.map(|b| RoadNear {
            centre_m: centre,
            ..b
        })
    }
}

/// The reach of the corridor rule: wild mode's plus the 2 m.
pub const CORRIDOR_M: f64 = WILD_REACH_M + CORRIDOR_MARGIN_M;

/// How many of each were written, and what was left out.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ObstacleStats {
    pub by_kind: std::collections::BTreeMap<ObstacleKind, usize>,
    pub road_barriers: usize,
    pub on_road: usize,
    pub outside_corridor: usize,
    pub line_pieces_cut: usize,
    pub trees: usize,
    pub tree_tiles: usize,
    /// Towers of dismantled power lines left out ([`dismantled_towers`]).
    pub dismantled_towers: usize,
}

/// A height tag in metres ("2", "2.5 m", "1,8").
fn height_m(tags: &Tags) -> Option<f32> {
    let v = tags.get("height")?;
    let t = v.trim().trim_end_matches('m').trim().replace(',', ".");
    t.parse::<f32>().ok().filter(|h| (0.1..100.0).contains(h))
}

/// Cuts a polyline where `outside` turns false (sampled every 0.5 m):
/// the pieces that stay outside, each at least 0.3 m long.
pub fn cut_line(points: &[[f64; 2]], outside: impl Fn([f64; 2]) -> bool) -> Vec<Vec<[f64; 2]>> {
    let mut out = Vec::new();
    let mut cur: Vec<[f64; 2]> = Vec::new();
    let flush = |cur: &mut Vec<[f64; 2]>, out: &mut Vec<Vec<[f64; 2]>>| {
        let len: f64 = cur
            .windows(2)
            .map(|w| (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1]))
            .sum();
        if cur.len() >= 2 && len >= 0.3 {
            out.push(std::mem::take(cur));
        } else {
            cur.clear();
        }
    };
    for w in points.windows(2) {
        let (a, b) = (w[0], w[1]);
        let len = (b[0] - a[0]).hypot(b[1] - a[1]);
        let steps = (len / 0.5).ceil().max(1.0) as usize;
        let at = |t: f64| [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
        for k in 0..steps {
            let (t0, t1) = (k as f64 / steps as f64, (k + 1) as f64 / steps as f64);
            let mid = at((t0 + t1) / 2.0);
            if outside(mid) {
                if cur.is_empty() {
                    cur.push(at(t0));
                }
                // Original vertices and cut points only (collinear steps
                // merge).
                if k + 1 == steps {
                    cur.push(at(t1));
                }
            } else {
                if !cur.is_empty() {
                    cur.push(at(t0));
                }
                flush(&mut cur, &mut out);
            }
        }
    }
    flush(&mut cur, &mut out);
    out
}

/// The point obstacles of `data` whose kind `want` accepts into `o`
/// (by the tile they stand in, within the corridor), counted in `st`.
/// Street lamps (`highway=street_lamp`) are stored where they are mapped,
/// never as road barriers, their height OSM's `height` or 0 (the road
/// class's, [`ocw_world::lamps::osm_lamp`]).
fn add_points(
    pkg: &WorldPackage,
    data: &BarrierData,
    proj: &Projection,
    roads: &StripIndex,
    o: &mut Obstacles,
    st: &mut ObstacleStats,
    want: impl Fn(ObstacleKind) -> bool,
) {
    let size = f64::from(pkg.tile_size_m);
    let tile_of = |p: [f64; 2]| TileKey::containing(p, size);
    let mut points: Vec<(i64, &Tags)> = data.points.iter().map(|(i, t)| (*i, t)).collect();
    points.sort_by_key(|p| p.0);
    let gone = dismantled_towers(data, proj);
    for (id, tags) in points {
        let (Some(kind), Some(&(lat, lon))) = (point_kind(tags), data.nodes.get(&id)) else {
            continue;
        };
        if !want(kind) {
            continue;
        }
        if gone.contains(&id) {
            st.dismantled_towers += 1;
            continue;
        }
        let p = proj.project(lat, lon);
        if !pkg.tiles.contains_key(&tile_of(p)) {
            continue;
        }
        let Some(near) = roads.nearest(p, CORRIDOR_M) else {
            st.outside_corridor += 1;
            continue;
        };
        let mut flags = 0;
        if near.edge_m <= CORRIDOR_MARGIN_M
            && !matches!(
                kind,
                ObstacleKind::Pylon | ObstacleKind::Post | ObstacleKind::StreetLamp
            )
        {
            flags |= ROAD_BARRIER;
            st.road_barriers += 1;
        }
        if near.edge_m <= 0.0 && flags & ROAD_BARRIER != 0 {
            flags |= ON_ROAD;
            st.on_road += 1;
        }
        // A gate or lift gate on the road spans it, across its direction.
        let spans =
            matches!(kind, ObstacleKind::Gate | ObstacleKind::LiftGate) && flags & ON_ROAD != 0;
        let height = match kind {
            ObstacleKind::StreetLamp => height_m(tags).unwrap_or(0.0),
            _ => height_m(tags).unwrap_or(kind.default_height_m() as f32),
        };
        let point = PointObstacle {
            kind,
            flags,
            pos: [p[0] as f32, p[1] as f32],
            angle: near.angle as f32,
            width_m: if spans { near.width_m as f32 } else { 0.0 },
            height_m: height,
        };
        *st.by_kind.entry(kind).or_default() += 1;
        o.tiles.entry(tile_of(p)).or_default().points.push(point);
    }
}

/// Puts the street lamps mapped in OSM (`highway=street_lamp` nodes of
/// `data`) into the package's section `OBST` (world look *Street lamps*;
/// made if missing), replacing the ones it has and keeping everything
/// else (barriers, posts, the planted trees, the tree cells). Returns the
/// counts (`by_kind[StreetLamp]`; `outside_corridor` for lamps far from
/// every road).
pub fn set_street_lamps(
    pkg: &mut WorldPackage,
    data: &BarrierData,
    proj: &Projection,
) -> ObstacleStats {
    let roads = StripIndex::new(pkg);
    let mut o = pkg
        .obstacles
        .take()
        .unwrap_or_else(|| Obstacles::new(pkg.tile_size_m));
    for t in o.tiles.values_mut() {
        t.points.retain(|p| p.kind != ObstacleKind::StreetLamp);
    }
    let mut st = ObstacleStats::default();
    add_points(pkg, data, proj, &roads, &mut o, &mut st, |k| {
        k == ObstacleKind::StreetLamp
    });
    o.tiles.retain(|_, t| !t.is_empty());
    pkg.obstacles = Some(o);
    st
}

/// Builds the section from the barrier data and the package (its strips,
/// land use, buildings and terrain for the trees).
pub fn build_obstacles(
    pkg: &WorldPackage,
    data: &BarrierData,
    proj: &Projection,
) -> (Obstacles, ObstacleStats) {
    let (mut o, mut st) = build_osm_obstacles(pkg, data, proj);
    // Trees within the corridor.
    set_trees(pkg, &StripIndex::new(pkg), &mut o, &mut st);
    (o, st)
}

/// The OSM objects of the section (barriers, posts, lamps, lines; no
/// trees): `package` stores them early and places the trees last
/// ([`crate::plants::finish`], spec 4.6.1, decision 2026-12-11).
pub fn build_osm_obstacles(
    pkg: &WorldPackage,
    data: &BarrierData,
    proj: &Projection,
) -> (Obstacles, ObstacleStats) {
    let roads = StripIndex::new(pkg);
    let size = f64::from(pkg.tile_size_m);
    let mut o = Obstacles::new(pkg.tile_size_m);
    let mut st = ObstacleStats::default();
    let tile_of = |p: [f64; 2]| TileKey::containing(p, size);
    // Points.
    add_points(pkg, data, proj, &roads, &mut o, &mut st, |_| true);

    // Lines: cut out of the carriageways and to the corridor.
    let mut ways: Vec<&(i64, Vec<i64>, Tags)> = data.ways.iter().collect();
    ways.sort_by_key(|w| w.0);
    for (_, nodes, tags) in ways {
        let Some(kind) = tags.get("barrier").and_then(|b| ObstacleKind::of_line(b)) else {
            continue;
        };
        let pts: Option<Vec<[f64; 2]>> = nodes
            .iter()
            .map(|n| data.nodes.get(n).map(|&(lat, lon)| proj.project(lat, lon)))
            .collect();
        let Some(pts) = pts.filter(|p| p.len() >= 2) else {
            continue;
        };
        let pieces = cut_line(&pts, |p| {
            roads
                .nearest(p, CORRIDOR_M)
                .is_some_and(|n| n.edge_m > 0.0 || kind == ObstacleKind::Kerb)
        });
        if pieces.is_empty() {
            st.outside_corridor += 1;
            continue;
        }
        st.line_pieces_cut += pieces.len() - 1;
        let h = height_m(tags).unwrap_or(kind.default_height_m() as f32);
        for piece in pieces {
            let key = tile_of(piece[0]);
            if !pkg.tiles.contains_key(&key) {
                continue;
            }
            *st.by_kind.entry(kind).or_default() += 1;
            o.tiles.entry(key).or_default().lines.push(LineObstacle {
                kind,
                flags: 0,
                height_m: h,
                points: piece.iter().map(|p| [p[0] as f32, p[1] as f32]).collect(),
            });
        }
    }
    (o, st)
}

/// Stores the tree cells within the corridor of every tile of `pkg` in
/// `o` (replacing what it has), counted in `st`.
fn set_trees(pkg: &WorldPackage, roads: &StripIndex, o: &mut Obstacles, st: &mut ObstacleStats) {
    let keys: Vec<TileKey> = pkg.tiles.keys().copied().collect();
    // The trees as drawn (off every road surface, [`ocw_world::road_clear`])
    // within the corridor; of them only the trunks the plants check
    // accepts as stored trunks ([`stored_trunks_clear`]).
    let both = crate::par::map(&keys, crate::par::threads(), |key| {
        let tile = &pkg.tiles[key];
        let cells =
            ocw_world::trees::tree_cells(pkg, tile, |p| roads.nearest(p, CORRIDOR_M).is_some());
        // The planted trees (spec §14 Phase 8 T8): the fruit trees of the
        // orchards' rows and the mapped trees (section VEGE) that are solid.
        let points = planted_points(pkg, *key, |p| roads.nearest(p, CORRIDOR_M).is_some());
        stored_trunks_clear(pkg, *key, cells, points)
    });
    let (trees, planted): (Vec<_>, Vec<_>) = both.into_iter().unzip();
    for t in o.tiles.values_mut() {
        t.trees.clear();
        t.points.retain(|p| p.kind != ObstacleKind::PlantedTree);
    }
    for (key, points) in keys.iter().zip(planted) {
        if points.is_empty() {
            continue;
        }
        st.trees += points.len();
        *st.by_kind.entry(ObstacleKind::PlantedTree).or_default() += points.len();
        o.tiles.entry(*key).or_default().points.extend(points);
    }
    for (key, cells) in keys.iter().zip(trees) {
        let Some(cells) = cells else { continue };
        let n = cells.iter().filter(|c| **c != 0).count();
        if n == 0 {
            continue;
        }
        st.trees += n;
        st.tree_tiles += 1;
        o.tiles.entry(*key).or_default().set_tree_cells(&cells);
    }
    o.tiles.retain(|_, t| !t.is_empty());
}

/// Of the tree cells and planted trees of tile `key` that `OBST` would
/// store, only those whose trunk stands off the road surfaces as the plants
/// check judges a stored trunk ([`ocw_world::road_clear::stored_trunk_conflict`]):
/// a shrub drawn under a road's deck (its top below the surface) passes
/// as a plant, but its trunk in `OBST` would stand on the road above for
/// the server and fail the check (Tenerife's J9 build, 2026-12-14: a
/// tabaiba under a primary road the tunnel shaping left 1.6 m above the
/// ground). The trunks `OBST` keeps at the OSM-mapped trees' feet stay:
/// they stand where mapped (decision 2026-12-11), as the check counts
/// them.
pub fn stored_trunks_clear(
    pkg: &WorldPackage,
    key: TileKey,
    cells: Option<Vec<u8>>,
    mut points: Vec<PointObstacle>,
) -> (Option<Vec<u8>>, Vec<PointObstacle>) {
    use ocw_world::road_clear::{CELL_TRUNK_HEIGHT_M, RoadSpace, stored_trunk_conflict};
    // (With the squares, as the check: a trunk stood on the corner of one
    // beside its roads, Black Forest north, 2026-12-30.)
    let space = RoadSpace::for_structures(pkg, key);
    let cells = cells.map(|mut cells| {
        let side = ocw_world::trees::cells_per_side(pkg.tile_size_m);
        for (idx, c) in cells.iter_mut().enumerate() {
            let Some(class) = (*c != 0)
                .then(|| ocw_world::landuse::LandClass::from_code(*c - 1))
                .flatten()
            else {
                continue;
            };
            let (p, _) =
                ocw_world::trees::tree_at(key, pkg.tile_size_m, idx % side, idx / side, class);
            if stored_trunk_conflict(pkg, &space, p, CELL_TRUNK_HEIGHT_M).is_some() {
                *c = 0;
            }
        }
        cells
    });
    if !points.is_empty() {
        let bits = |p: [f32; 2]| (p[0].to_bits(), p[1].to_bits());
        let mapped: std::collections::HashSet<(u32, u32)> =
            ocw_world::plantings::mapped_trees(pkg, key)
                .into_iter()
                .map(|(f, _)| bits([f[0], f[2]]))
                .collect();
        points.retain(|q| {
            mapped.contains(&bits(q.pos))
                || stored_trunk_conflict(pkg, &space, q.pos.map(f64::from), f64::from(q.height_m))
                    .is_none()
        });
    }
    (cells, points)
}

/// The solid planted trees of tile `key` whose foot `keep` accepts
/// ([`ocw_world::plantings::planted_points`], shared with the trunks the
/// game makes off the road).
pub fn planted_points(
    pkg: &WorldPackage,
    key: TileKey,
    keep: impl Fn([f64; 2]) -> bool,
) -> Vec<PointObstacle> {
    ocw_world::plantings::planted_points(pkg, key, keep)
}

/// Recomputes the tree cells of the package's obstacles (section `OBST`)
/// after the tree placement changed – the measured forest cover (`FRST`,
/// spec §14 Phase 8 T3) thins and fills the trees – so the server's trunks
/// stay the drawn trees; the barriers and posts are kept. Nothing without
/// the section. Returns the trees stored.
pub fn refresh_trees(pkg: &mut WorldPackage) -> Option<ObstacleStats> {
    let mut o = pkg.obstacles.take()?;
    let mut st = ObstacleStats::default();
    set_trees(pkg, &StripIndex::new(pkg), &mut o, &mut st);
    pkg.obstacles = Some(o);
    Some(st)
}

/// Removes the towers of dismantled power lines ([`dismantled_towers`])
/// from the package's section `OBST` (each matched by its mapped place,
/// within a metre); returns how many went.
pub fn remove_dismantled_towers(
    pkg: &mut WorldPackage,
    data: &BarrierData,
    proj: &Projection,
) -> usize {
    let gone: Vec<[f64; 2]> = dismantled_towers(data, proj)
        .into_iter()
        .filter_map(|n| data.nodes.get(&n).map(|&(lat, lon)| proj.project(lat, lon)))
        .collect();
    let Some(o) = pkg.obstacles.as_mut() else {
        return 0;
    };
    let mut removed = 0;
    for t in o.tiles.values_mut() {
        let before = t.points.len();
        t.points.retain(|p| {
            p.kind != ObstacleKind::Pylon
                || !gone
                    .iter()
                    .any(|g| (g[0] - f64::from(p.pos[0])).hypot(g[1] - f64::from(p.pos[1])) < 1.0)
        });
        removed += before - t.points.len();
    }
    removed
}

/// Adds the section to a package (replacing one it has; the warning
/// signs of roads a patch closed for bikes are kept, 16H Q6 – they come
/// from the patch, not from OSM).
pub fn add_obstacles(
    pkg: &mut WorldPackage,
    data: &BarrierData,
    proj: &Projection,
) -> ObstacleStats {
    add_obstacles_with(pkg, data, proj, build_obstacles)
}

/// [`add_obstacles`] without the trees: the OSM objects only, for
/// `package`, which places the trees after the junction sections
/// ([`crate::plants::finish`]).
pub fn add_osm_obstacles(
    pkg: &mut WorldPackage,
    data: &BarrierData,
    proj: &Projection,
) -> ObstacleStats {
    add_obstacles_with(pkg, data, proj, build_osm_obstacles)
}

fn add_obstacles_with(
    pkg: &mut WorldPackage,
    data: &BarrierData,
    proj: &Projection,
    build: fn(&WorldPackage, &BarrierData, &Projection) -> (Obstacles, ObstacleStats),
) -> ObstacleStats {
    let signs: Vec<PointObstacle> = pkg
        .obstacles
        .as_mut()
        .map(|o| {
            let mut v = o.take_points(ObstacleKind::NoBikeSign);
            v.extend(o.take_points(ObstacleKind::DismountSign));
            v
        })
        .unwrap_or_default();
    let (mut o, st) = build(pkg, data, proj);
    for p in signs {
        o.add_point(p, pkg.tile_size_m);
    }
    pkg.obstacles = Some(o);
    st
}

/// The edges of `graph` from the OSM ways `ways` (e.g. the ways closed
/// for bikes, [`crate::filter::BikeSignWays`]), as indices.
pub fn edges_of_ways(
    graph: &ocw_world::graph::RoadGraph,
    ways: &std::collections::BTreeSet<i64>,
) -> Vec<usize> {
    (0..graph.edges.len())
        .filter(|&i| ways.contains(&graph.edges[i].osm_way))
        .collect()
}

/// Puts the bike signs into the package's obstacles (section `OBST`, made
/// if it has none), replacing any there: a "no bicycles" sign at each end
/// of the stretches of `closed` (indices into the package's graph: the
/// roads closed for bikes by OSM and a patch's `bike = "closed"` roads,
/// 16H Q6) and a "dismount" sign at each end of the stretches of
/// `dismount` (`bicycle=dismount`; spec 2.2.1, decision 2026-12-17;
/// [`ocw_world::bike_signs`]). Only signs in the package's tiles are kept
/// (a piece on the region's whole graph: its own tiles and margin). The
/// signs kept.
pub fn set_bike_signs(
    pkg: &mut WorldPackage,
    closed: &[usize],
    dismount: &[usize],
) -> Vec<PointObstacle> {
    let Some(graph) = pkg.graph.clone() else {
        return Vec::new();
    };
    let size = pkg.tile_size_m;
    let mut signs = ocw_world::bike_signs::place(&graph, closed);
    signs.extend(ocw_world::bike_signs::place_kind(
        &graph,
        dismount,
        ObstacleKind::DismountSign,
    ));
    signs.retain(|p| {
        let k = TileKey::containing([f64::from(p.pos[0]), f64::from(p.pos[1])], f64::from(size));
        pkg.tiles.contains_key(&k)
    });
    let had = pkg.obstacles.is_some();
    let mut o = pkg.obstacles.take().unwrap_or_else(|| Obstacles::new(size));
    o.take_points(ObstacleKind::NoBikeSign);
    o.take_points(ObstacleKind::DismountSign);
    for p in &signs {
        o.add_point(*p, size);
    }
    pkg.obstacles = (had || !signs.is_empty()).then_some(o);
    signs
}

impl ObstacleStats {
    /// One line for the build log.
    pub fn summary(&self) -> String {
        let kinds: Vec<String> = self
            .by_kind
            .iter()
            .map(|(k, n)| match k {
                ObstacleKind::GateLine => format!("{n} gate ways"),
                _ => format!("{n} {}", k.label()),
            })
            .collect();
        format!(
            "{}; {} road barriers ({} on a carriageway), {} trees in {} tiles; {} outside the corridor, {} line cuts at roads",
            if kinds.is_empty() {
                "no OSM obstacles".to_string()
            } else {
                kinds.join(", ")
            },
            self.road_barriers,
            self.on_road,
            self.trees,
            self.tree_tiles,
            self.outside_corridor,
            self.line_pieces_cut
        ) + &if self.dismantled_towers > 0 {
            format!(
                ", {} towers of dismantled power lines left out",
                self.dismantled_towers
            )
        } else {
            String::new()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ocw_world::graph::RoadClass;
    use ocw_world::{RoadDress, RoadLit, RoadStrip, RoadSurface, Tile};
    use std::collections::BTreeMap;

    /// A package with one 6 m road along +x at z = 500 through tile (0, 0).
    fn package() -> WorldPackage {
        let key = TileKey { x: 0, z: 0 };
        let strip = RoadStrip {
            class: RoadClass::Residential,
            width_m: 6.0,
            points: vec![[0.0, 100.0, 500.0], [1000.0, 100.0, 500.0]],
            surface: RoadSurface::of_class(RoadClass::Residential),
            dress: RoadDress::of_class(RoadClass::Residential, 6.0),
            lit: RoadLit::Unknown,
            condition: Default::default(),
        };
        WorldPackage {
            name: "T".into(),
            origin: (47.0, 9.0),
            tile_size_m: 1000.0,
            samples: 11,
            tiles: BTreeMap::from([(
                key,
                Tile {
                    key,
                    heights: vec![99.0; 121],
                    roads: vec![strip],
                },
            )]),
            graph: None,
            landuse: Some(ocw_world::landuse::LandUse {
                cells: 100,
                tiles: BTreeMap::from([(
                    key,
                    ocw_world::landuse::LandUseTile {
                        classes: vec![ocw_world::landuse::LandClass::Forest; 100 * 100],
                        water: Vec::new(),
                    },
                )]),
            }),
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

    fn tags(pairs: &[(&str, &str)]) -> Tags {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    type Tagged<'a> = &'a [(&'a str, &'a str)];
    type Nodes<'a> = [(i64, [f64; 2], Tagged<'a>)];
    type Ways<'a> = [(i64, &'a [i64], &'a [(&'a str, &'a str)])];

    /// Barrier nodes and ways at package metres (x, z).
    fn data(proj: &Projection, nodes: &Nodes<'_>, ways: &Ways<'_>) -> BarrierData {
        let mut d = BarrierData::default();
        for (id, p, t) in nodes {
            d.nodes.insert(*id, proj.unproject(*p));
            if !t.is_empty() {
                d.points.push((*id, tags(t)));
            }
        }
        for (id, ns, t) in ways {
            d.ways.push((*id, ns.to_vec(), tags(t)));
        }
        d
    }

    /// Regression (2026-11-26, the Port d'Envalira; the locals: "there is
    /// nothing like that"): OSM keeps the towers of a 110 kV line taken
    /// down years ago as `power=tower` on a way tagged
    /// `disused:power=line`, and a second row of towers 40 m beside it on a
    /// bare `power=line`. Neither is built; a working line (with its
    /// voltage, or bare but far from any dismantled line) and a lone tower
    /// are.
    #[test]
    fn towers_of_dismantled_power_lines_are_left_out() {
        let pkg = package();
        let proj = pkg.projection();
        let tower: &[(&str, &str)] = &[("power", "tower")];
        let mut nodes: Vec<(i64, [f64; 2], Tagged<'_>)> = Vec::new();
        for i in 0..5 {
            let x = 100.0 + 150.0 * f64::from(i);
            nodes.push((10 + i64::from(i), [x, 520.0], tower)); // the disused line
            nodes.push((20 + i64::from(i), [x + 10.0, 560.0], tower)); // the bare row beside it
            nodes.push((30 + i64::from(i), [x, 900.0], tower)); // a bare line far away
            nodes.push((40 + i64::from(i), [x, 460.0], tower)); // a working 110 kV line
        }
        nodes.push((50, [500.0, 480.0], tower)); // a lone tower
        let mut d = data(&proj, &nodes, &[]);
        let ids = |b: i64| (b..b + 5).collect::<Vec<i64>>();
        let line = |id: i64, b: i64, t: &[(&str, &str)]| {
            power_line(id, ids(b), t.iter().copied()).expect("a power line")
        };
        d.power_lines = vec![
            line(
                1,
                10,
                &[
                    ("disused:power", "line"),
                    ("power", "line"),
                    ("voltage", "110000"),
                ],
            ),
            line(2, 20, &[("power", "line")]),
            line(3, 30, &[("power", "line")]),
            line(4, 40, &[("power", "line"), ("voltage", "110000")]),
        ];
        assert!(d.power_lines[0].dismantled && !d.power_lines[1].described);
        assert!(
            power_line(
                5,
                vec![],
                [("power", "minor_line"), ("abandoned", "yes")].into_iter()
            )
            .unwrap()
            .dismantled
        );
        assert!(power_line(6, vec![], [("highway", "track")].into_iter()).is_none());
        let gone = dismantled_towers(&d, &proj);
        let mut want: Vec<i64> = ids(10);
        want.extend(ids(20));
        let mut got: Vec<i64> = gone.iter().copied().collect();
        got.sort();
        assert_eq!(got, want);
        // The section leaves them out.
        let (o, st) = build_obstacles(&pkg, &d, &proj);
        assert_eq!(st.dismantled_towers, 10, "{st:?}");
        let pylons = o
            .tiles
            .values()
            .flat_map(|t| &t.points)
            .filter(|p| p.kind == ObstacleKind::Pylon)
            .count();
        assert!((1..=11).contains(&pylons), "{pylons}");
        // And an existing section loses them.
        let mut with_all = pkg.clone();
        let (o_all, _) = build_obstacles(&pkg, &data(&proj, &nodes, &[]), &proj);
        with_all.obstacles = Some(o_all);
        let before = with_all
            .obstacles
            .as_ref()
            .unwrap()
            .tiles
            .values()
            .flat_map(|t| &t.points)
            .count();
        let removed = remove_dismantled_towers(&mut with_all, &d, &proj);
        let after = with_all
            .obstacles
            .as_ref()
            .unwrap()
            .tiles
            .values()
            .flat_map(|t| &t.points)
            .count();
        assert_eq!(before - after, removed);
        assert!(removed > 0);
    }

    #[test]
    fn obstacles_by_barrier_type_with_the_corridor_rule() {
        let pkg = package();
        let proj = pkg.projection();
        let d = data(
            &proj,
            &[
                // On the road: a bollard (a road barrier, on the carriageway).
                (1, [100.0, 500.0], &[("barrier", "bollard")]),
                // 1.5 m beside the edge: a road barrier, not on it.
                (2, [110.0, 504.5], &[("barrier", "bollard")]),
                // A gate across the road: spans its width.
                (3, [200.0, 500.0], &[("barrier", "gate")]),
                (4, [300.0, 520.0], &[("barrier", "lift_gate")]),
                (5, [310.0, 530.0], &[("barrier", "block")]),
                (6, [320.0, 540.0], &[("barrier", "cycle_barrier")]),
                (7, [330.0, 510.0], &[("power", "pole")]),
                (8, [340.0, 510.0], &[("barrier", "entrance")]),
                // Beyond the corridor (100 m from the road).
                (9, [350.0, 600.0], &[("barrier", "bollard")]),
                // A fence crossing the road.
                (10, [500.0, 450.0], &[]),
                (11, [500.0, 550.0], &[]),
                // A wall beside it.
                (12, [600.0, 510.0], &[]),
                (13, [700.0, 510.0], &[]),
                (14, [600.0, 490.0], &[]),
                (15, [700.0, 490.0], &[]),
                (16, [800.0, 495.0], &[]),
                (17, [900.0, 495.0], &[]),
            ],
            &[
                (100, &[10, 11], &[("barrier", "fence")]),
                (101, &[12, 13], &[("barrier", "wall"), ("height", "2.5")]),
                (102, &[14, 15], &[("barrier", "hedge")]),
                (103, &[16, 17], &[("barrier", "kerb")]),
            ],
        );
        let (o, st) = build_obstacles(&pkg, &d, &proj);
        let t = &o.tiles[&TileKey { x: 0, z: 0 }];
        let kind = |k: ObstacleKind| t.points.iter().filter(|p| p.kind == k).count();
        assert_eq!(kind(ObstacleKind::Bollard), 2, "the far one is left out");
        assert_eq!(kind(ObstacleKind::Gate), 1);
        assert_eq!(kind(ObstacleKind::LiftGate), 1);
        assert_eq!(kind(ObstacleKind::Block), 1);
        assert_eq!(kind(ObstacleKind::CycleBarrier), 1);
        assert_eq!(kind(ObstacleKind::Post), 1);
        assert_eq!(st.outside_corridor, 1);
        let b1 = t.points.iter().find(|p| p.pos[0] == 100.0).unwrap();
        assert_eq!(b1.flags, ROAD_BARRIER | ON_ROAD);
        assert!(!b1.solid(), "never solid on the road (Q7)");
        let b2 = t.points.iter().find(|p| p.pos[0] == 110.0).unwrap();
        assert_eq!(b2.flags, ROAD_BARRIER);
        let gate = t
            .points
            .iter()
            .find(|p| p.kind == ObstacleKind::Gate)
            .unwrap();
        assert!((gate.width_m - 6.0).abs() < 0.05 && gate.angle.abs() < 0.01);
        // Off the road: solid in wild mode.
        let block = t
            .points
            .iter()
            .find(|p| p.kind == ObstacleKind::Block)
            .unwrap();
        assert!(block.flags == 0 && block.solid());
        let pole = t
            .points
            .iter()
            .find(|p| p.kind == ObstacleKind::Post)
            .unwrap();
        assert_eq!(
            pole.flags, 0,
            "a pole beside the road is not a road barrier"
        );
        // The fence is cut where it crosses the road: two pieces, none on it.
        let fences: Vec<&LineObstacle> = t
            .lines
            .iter()
            .filter(|l| l.kind == ObstacleKind::Fence)
            .collect();
        assert_eq!(fences.len(), 2, "{fences:?}");
        for f in &fences {
            for p in &f.points {
                assert!((f64::from(p[1]) - 500.0).abs() >= 2.9, "{p:?}");
            }
        }
        let wall = t
            .lines
            .iter()
            .find(|l| l.kind == ObstacleKind::Wall)
            .unwrap();
        assert!((wall.height_m - 2.5).abs() < 0.05 && wall.points.len() == 2);
        assert_eq!(
            t.lines
                .iter()
                .filter(|l| l.kind == ObstacleKind::Hedge)
                .count(),
            1
        );
        // The kerb is kept (not solid; for the bike damage of K4).
        assert_eq!(
            t.lines
                .iter()
                .filter(|l| l.kind == ObstacleKind::Kerb)
                .count(),
            1
        );
        // Trees: only within the corridor, none on or beside the road.
        let cells = t.tree_cells(125).unwrap();
        let trunks = ocw_world::trees::trunks_from_cells(TileKey { x: 0, z: 0 }, 1000.0, &cells);
        assert!(!trunks.is_empty());
        for (p, _) in &trunks {
            let d = (p[1] - 500.0).abs();
            assert!(d > 3.0 + 3.0 && d < CORRIDOR_M + 8.0, "{p:?}");
        }
        assert!(st.summary().contains("bollard"));
        // A measured forest of open woodland (spec §14 Phase 8 T3) thins
        // the trees: refreshing the cells keeps the barriers and stores
        // the new trees, the drawn ones.
        let mut pkg = pkg;
        pkg.obstacles = Some(o.clone());
        pkg.look.forest = Some(ocw_world::forest::ForestCover {
            cells: 50,
            sources: Vec::new(),
            tiles: BTreeMap::from([(
                TileKey { x: 0, z: 0 },
                ocw_world::forest::ForestTile {
                    density: vec![15; 2500],
                    broadleaf: vec![100; 2500],
                },
            )]),
        });
        let st2 = refresh_trees(&mut pkg).unwrap();
        assert!(
            st2.trees < st.trees / 2 && st2.trees > 0,
            "{} -> {}",
            st.trees,
            st2.trees
        );
        let t2 = &pkg.obstacles.as_ref().unwrap().tiles[&TileKey { x: 0, z: 0 }];
        assert_eq!(t2.points, t.points);
        assert_eq!(t2.lines, t.lines);
        let tile = &pkg.tiles[&TileKey { x: 0, z: 0 }];
        let want = ocw_world::trees::tree_cells(&pkg, tile, |p| {
            StripIndex::new(&pkg).nearest(p, CORRIDOR_M).is_some()
        })
        .unwrap();
        assert_eq!(t2.tree_cells(125).unwrap(), want);
        // Without the section: nothing to refresh.
        pkg.obstacles = None;
        assert!(refresh_trees(&mut pkg).is_none());
    }

    #[test]
    fn lines_are_cut_where_they_leave_the_outside() {
        let pieces = cut_line(&[[0.0, 0.0], [10.0, 0.0]], |p| !(4.0..6.0).contains(&p[0]));
        assert_eq!(pieces.len(), 2);
        assert!((pieces[0].last().unwrap()[0] - 4.0).abs() < 0.51);
        assert!((pieces[1][0][0] - 6.0).abs() < 0.51);
        assert!(cut_line(&[[0.0, 0.0], [10.0, 0.0]], |_| false).is_empty());
        assert_eq!(
            cut_line(&[[0.0, 0.0], [5.0, 0.0], [5.0, 5.0]], |_| true),
            vec![vec![[0.0, 0.0], [5.0, 0.0], [5.0, 5.0]]]
        );
    }
}
