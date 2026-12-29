//! The road graph prepared for riding (spec §2.2.1, §4.4): dense 3D edge
//! geometry, adjacency, stable-ID lookup, and the junction rules – which
//! exits a junction has, their turn angles and classes, and the default
//! exit when the rider chooses none.

use std::collections::HashMap;

pub mod over;
pub mod ring;

use crate::graph::{Edge, EdgeId, RoadClass, RoadGraph, VertexId};
use crate::junction::{MAX_MITRE, tri_height};
use crate::surface::Surface;

/// A road of the same place this much above or below an edge's own profile
/// (m) does not carry it (a bridge over it).
const MAX_CARRIER_STEP_M: f64 = 1.5;
/// Exit angles are measured over this much of the exit (spec §2.2.1).
pub const EXIT_ANGLE_M: f64 = 30.0;
/// The arrival heading is measured over the last metres of the arrival.
pub const ARRIVAL_HEADING_M: f64 = 20.0;
/// Exits within ± this angle are "straight" (degrees).
pub const STRAIGHT_DEG: f64 = 30.0;
/// Beyond ± this angle an exit is "sharp" (degrees).
pub const SHARP_DEG: f64 = 120.0;
/// "Same road" continues within ± this angle (default rule 1, degrees).
pub const SAME_ROAD_DEG: f64 = 60.0;
/// Steep-climb icon: steeper than this over 100 m in the first 500 m.
pub const STEEP_GRADE: f64 = 0.08;
/// An exit leads out of the built world when it reaches the edge within
/// this many plain continuations ([`RoadNetwork::at_built_edge`]).
const LEADS_OUT_STEPS: usize = 256;

/// The squared horizontal distance from `p` to a polyline (x, z).
fn polyline_d2(points: &[[f64; 2]], p: [f64; 2]) -> f64 {
    let d2 = |a: [f64; 2]| (a[0] - p[0]).powi(2) + (a[1] - p[1]).powi(2);
    if points.len() == 1 {
        return d2(points[0]);
    }
    points
        .windows(2)
        .map(|w| {
            let (a, b) = (w[0], w[1]);
            let ab = [b[0] - a[0], b[1] - a[1]];
            let len2 = ab[0] * ab[0] + ab[1] * ab[1];
            let t = if len2 > 0.0 {
                (((p[0] - a[0]) * ab[0] + (p[1] - a[1]) * ab[1]) / len2).clamp(0.0, 1.0)
            } else {
                0.0
            };
            d2([a[0] + ab[0] * t, a[1] + ab[1] * t])
        })
        .fold(f64::INFINITY, f64::min)
}

/// Dense centreline of an edge with heights, from `from` to `to`.
#[derive(Debug, Clone, PartialEq)]
pub struct EdgeGeometry {
    /// Points (x, y = road height, z), local metres.
    pub points: Vec<[f64; 3]>,
    /// Horizontal distance from the start at each point.
    pub cumulative: Vec<f64>,
}

impl EdgeGeometry {
    /// The points the road's strip is drawn through ([`sample_along`]: the
    /// way's own points and every [`crate::graph::PROFILE_STEP_M`]), so
    /// what rides on the geometry stands on the drawn road. (Until
    /// 2026-12-21 each segment was divided evenly, which cut the profile's
    /// knees where the drawn strip has them.)
    ///
    /// [`sample_along`]: crate::junction
    pub fn new(edge: &Edge) -> Self {
        let mut points: Vec<[f64; 3]> = Vec::new();
        let mut cumulative = Vec::new();
        for (p, d) in crate::junction::sample_along(&edge.points) {
            points.push([p[0], height(edge, d), p[1]]);
            cumulative.push(d);
        }
        if points.len() == 1 {
            points.push(points[0]);
            cumulative.push(cumulative[0]);
        }
        Self { points, cumulative }
    }

    /// Height of the drawn strip (`half`: half its width) at `p` (x, z) beside `s` metres from the
    /// `from` vertex. The strip's cross-sections stand square to the road,
    /// in a bend on the bisector of its two sides: beside the centreline
    /// the road is not at the height of the nearest centreline point there
    /// (on a 10 % road up to a hand's breadth in a tight bend).
    pub fn strip_height(&self, half: f64, s: f64, p: [f64; 2]) -> f64 {
        self.strip_at(half, s, p)
            .unwrap_or_else(|| self.point_at(s)[1])
    }

    /// [`EdgeGeometry::strip_height`]; `None` where `p` lies beyond the
    /// strip's ends.
    pub fn strip_at(&self, half: f64, s: f64, p: [f64; 2]) -> Option<f64> {
        let (n, pts) = (self.points.len(), &self.points);
        let dir = |k: usize| unit([pts[k + 1][0] - pts[k][0], pts[k + 1][2] - pts[k][2]]);
        // How far `p` is beyond cross-section `k`.
        let beyond = |k: usize| {
            let (a, b) = (dir(k.saturating_sub(1)), dir(k.min(n - 2)));
            let t = unit([a[0] + b[0], a[1] + b[1]]);
            (p[0] - pts[k][0]) * t[0] + (p[1] - pts[k][2]) * t[1]
        };
        let mut k = self.cumulative.partition_point(|&c| c <= s).clamp(1, n - 1) - 1;
        for _ in 0..8 {
            let (a, b) = (beyond(k), -beyond(k + 1));
            if a < 0.0 && k > 0 && b >= 0.0 {
                k -= 1;
            } else if b < 0.0 && k + 2 < n && a >= 0.0 {
                k += 1;
            } else if a >= 0.0 && b >= 0.0 && a + b > 1e-9 {
                // The two triangles drawn between the sections.
                let row = |k: usize| {
                    let (d0, d1) = (dir(k.saturating_sub(1)), dir(k.min(n - 2)));
                    let t = unit([d0[0] + d1[0], d0[1] + d1[1]]);
                    let cos = t[0] * d0[0] + t[1] * d0[1];
                    let mitre = if cos * f64::from(MAX_MITRE) >= 1.0 {
                        1.0 / cos
                    } else {
                        1.0
                    };
                    let c = pts[k];
                    let w = [-t[1] * half * mitre, t[0] * half * mitre];
                    [
                        [c[0] - w[0], c[1], c[2] - w[1]],
                        [c[0] + w[0], c[1], c[2] + w[1]],
                    ]
                };
                let ([l0, r0], [l1, r1]) = (row(k), row(k + 1));
                return tri_height([l0, r0, l1], p, 1e-6)
                    .or_else(|| tri_height([r0, r1, l1], p, 1e-6))
                    .or(Some(pts[k][1] + (pts[k + 1][1] - pts[k][1]) * a / (a + b)));
            } else {
                break;
            }
        }
        None
    }

    /// The metres from the `from` vertex of the centreline point nearest to
    /// `p` (x, z), and its distance.
    pub fn nearest_s(&self, p: [f64; 2]) -> (f64, f64) {
        let mut best = (0.0, f64::INFINITY);
        for (k, w) in self.points.windows(2).enumerate() {
            let ab = [w[1][0] - w[0][0], w[1][2] - w[0][2]];
            let ap = [p[0] - w[0][0], p[1] - w[0][2]];
            let l2 = ab[0] * ab[0] + ab[1] * ab[1];
            let t = if l2 > 1e-12 {
                ((ap[0] * ab[0] + ap[1] * ab[1]) / l2).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let d = (ap[0] - ab[0] * t).hypot(ap[1] - ab[1] * t);
            if d < best.1 {
                let (a, b) = (self.cumulative[k], self.cumulative[k + 1]);
                best = (a + (b - a) * t, d);
            }
        }
        best
    }

    pub fn length(&self) -> f64 {
        *self.cumulative.last().unwrap_or(&0.0)
    }

    /// Point at `s` metres from the start (clamped), interpolated.
    pub fn point_at(&self, s: f64) -> [f64; 3] {
        let s = s.clamp(0.0, self.length());
        let i = self
            .cumulative
            .partition_point(|&c| c <= s)
            .clamp(1, self.points.len() - 1);
        let (a, b) = (self.points[i - 1], self.points[i]);
        let seg = self.cumulative[i] - self.cumulative[i - 1];
        let t = if seg > 0.0 {
            (s - self.cumulative[i - 1]) / seg
        } else {
            0.0
        };
        std::array::from_fn(|k| a[k] + (b[k] - a[k]) * t)
    }

    /// Points from `s0` to `s1` (either direction), both ends included.
    pub fn slice(&self, s0: f64, s1: f64) -> Vec<[f64; 3]> {
        let (lo, hi) = (s0.min(s1), s0.max(s1));
        let mut out = vec![self.point_at(lo)];
        for (p, &c) in self.points.iter().zip(&self.cumulative) {
            if c > lo + 1e-6 && c < hi - 1e-6 {
                out.push(*p);
            }
        }
        out.push(self.point_at(hi));
        if s0 > s1 {
            out.reverse();
        }
        out
    }
}

fn height(edge: &Edge, s: f64) -> f64 {
    edge.height_at(s).unwrap_or(0.0)
}

/// Turn class of an exit (spec §2.2.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TurnClass {
    SharpLeft,
    Left,
    Straight,
    Right,
    SharpRight,
}

impl TurnClass {
    /// Class of a turn angle in degrees (positive = right).
    pub fn of(angle_deg: f64) -> Self {
        if angle_deg < -SHARP_DEG {
            Self::SharpLeft
        } else if angle_deg < -STRAIGHT_DEG {
            Self::Left
        } else if angle_deg <= STRAIGHT_DEG {
            Self::Straight
        } else if angle_deg <= SHARP_DEG {
            Self::Right
        } else {
            Self::SharpRight
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::SharpLeft => "sharp left",
            Self::Left => "left",
            Self::Straight => "straight",
            Self::Right => "right",
            Self::SharpRight => "sharp right",
        }
    }
}

/// A way out of a junction.
#[derive(Debug, Clone, PartialEq)]
pub struct Exit {
    /// Edge index in the graph.
    pub edge: usize,
    /// Ridden from `edge.from` to `edge.to`.
    pub forward: bool,
    /// Turn angle relative to the arrival heading (degrees, positive = right).
    pub angle_deg: f64,
    pub class: TurnClass,
    /// Leads only into a dead end (spec §2.2.2).
    pub dead_end: bool,
    /// Unpaved (a warning for road bikes, spec §2.2.1).
    pub unpaved: bool,
    /// Climbs steeper than [`STEEP_GRADE`] within the first 500 m.
    pub steep: bool,
    /// Closed for bikes ("no bicycles" or "dismount", spec 2.2.1): never
    /// the default, only taken when the rider steers into it.
    pub closed: bool,
    /// Leads only out of the built world (spec 4.7.5 W3 (a), E5): the road
    /// ends at the edge of what is built, with no junction before it –
    /// shown dimmed with "not built yet", never the default.
    pub not_built: bool,
}

/// A junction ahead: its exits from leftmost to rightmost, and the default.
#[derive(Debug, Clone, PartialEq)]
pub struct Junction {
    pub vertex: VertexId,
    pub exits: Vec<Exit>,
    /// Index into `exits` taken when the rider chooses none.
    pub default: usize,
    /// Route mode: the route's exit (then also the default, spec §2.2.1).
    pub route: Option<usize>,
}

/// The road graph prepared for riding. Shared (in an `Arc`) by the server's
/// riders and by the client's paths.
#[derive(Debug, Clone)]
pub struct RoadNetwork {
    /// Shared with the package it comes from (spec §14 Phase 10 B2).
    graph: std::sync::Arc<RoadGraph>,
    adjacency: Vec<Vec<usize>>,
    /// Each edge's dense geometry, made when first asked for (spec §14
    /// Phase 10 B2: made for every edge at once it took ~100 MB on
    /// Tenerife's 9,000 km of roads; a ride needs a few hundred edges).
    /// Shared: a grown network ([`Self::regrown`]) keeps what was made.
    geometry: Vec<std::sync::OnceLock<std::sync::Arc<EdgeGeometry>>>,
    /// Per edge the stretches on a bigger way's ground ([`over`]). Shared
    /// like the geometry.
    over: Vec<std::sync::OnceLock<std::sync::Arc<Vec<over::Stretch>>>>,
    /// The tunnels' sections: where a tunnel road lies in the open or in a
    /// gallery, it is drawn as road like any other.
    tunnels: Option<std::sync::Arc<crate::tunnels::TunnelSections>>,
    by_id: HashMap<EdgeId, usize>,
    /// Default rule 4 on equal roads: right (right-hand traffic) or left.
    pub keep_left: bool,
    /// Name of the world package the graph comes from (empty if none).
    pub package: String,
    /// [`RoadGraph::fingerprint`] of the graph, made when first asked for
    /// (it writes the whole graph: seconds for a large zone in the
    /// browser).
    graph_fingerprint: std::sync::OnceLock<u64>,
    /// The static obstacles of the world the graph belongs to (spec §14
    /// Phase 12 K3: trees, buildings, walls, barriers, railings, tunnel
    /// walls), if its package has any.
    obstacles: Option<std::sync::Arc<crate::obstacles::WorldObstacles>>,
    /// The damaged roads under the wheels (spec Phase 8 Q12, v5.35), if
    /// its package has any.
    road_feel: Option<std::sync::Arc<crate::road_feel::RoadFeelMap>>,
    /// Where leaves lie on the roads (spec 4.6.2 Q6: wet leaves in the
    /// ride), if the world has land use.
    leaves: Option<std::sync::Arc<crate::leaves::LeafMap>>,
    /// The junction surfaces (spec §4.8.8, J1): riders ride the heights
    /// the renderer draws there.
    junctions: std::sync::Arc<crate::junction::JunctionSet>,
    /// The ground away from the roads (spec §14 Phase 13A: riding off the
    /// road after a unicorn landing), if the world has tiles.
    ground: Option<std::sync::Arc<crate::ground::GroundMap>>,
    /// The drawn trees away from the roads, as trunks made on demand
    /// (spec 14 Phase 13 Q10 (a), [`crate::woods`]), if the world has
    /// tiles with land use.
    woods: Option<std::sync::Arc<crate::woods::Woods>>,
    /// The edges by 100 m cell, made when first needed ([`Self::nearest_within`]).
    edge_grid: std::sync::Arc<std::sync::OnceLock<EdgeGrid>>,
    /// The motor-traffic rules of the package (section `TRFC`, spec 18B;
    /// `None`: an old package, the rules implied by class) and the country
    /// for edges without data (spec 18E T5: the traffic core reads them).
    traffic: Option<std::sync::Arc<crate::traffic::TrafficData>>,
    traffic_country: crate::traffic::Country,
    /// The gaps of the "Road closed" barriers on the road (spec 18D / 18L,
    /// [`crate::closure_gates`]): set from the live road events, shared by
    /// every clone.
    closure_gates: crate::closure_gates::GateHandle,
    /// The tiles on the device while a streamed world is offline (spec
    /// 4.7.4, [`crate::cached_area`]); shared by every clone.
    cached_area: crate::cached_area::CachedAreaHandle,
    /// Who loads the world's tiles near the riders (spec 4.7.4 *The
    /// server's lean world load*: a game server riding a grid zone keeps
    /// only the tiles around its riders); `None`: every tile is there.
    tile_feed: Option<std::sync::Arc<dyn TileFeed>>,
    /// How the wire names the vertices of a grid zone's graph (spec 4.7.4
    /// *The browser's lean grid ride*, 4.7.5 E1): by vertex key for
    /// `OCWBLK03` blocks, by the whole graph's numbers for a part of an
    /// `OCWBLK02` zone; the network then names the zone's identity.
    numbering: Option<std::sync::Arc<crate::grid::part::WireNumbering>>,
}

/// Loads the tiles of a world on demand for those who read them (spec
/// 4.7.4 *The server's lean world load*): the ground, road feel, leaves,
/// obstacles and woods of a [`RoadNetwork`] hold only the tiles near the
/// places asked for. Calls are synchronous: when one returns, the tiles
/// asked for are in those maps exactly as a whole load has them.
pub trait TileFeed: Send + Sync + std::fmt::Debug {
    /// Makes the tiles near each of `places` (x, z, package metres)
    /// resident and drops those near none of them (and none of the boxes
    /// of [`TileFeed::cover`] since the last call).
    fn around(&self, places: &[[f64; 2]]);
    /// Makes the tiles of the box `lo`–`hi` (x, z) resident too, until
    /// the next [`TileFeed::around`] (a route's off-road parts filled
    /// from the ground when it is loaded).
    fn cover(&self, lo: [f64; 2], hi: [f64; 2]);
    /// The tiles in memory now (the log, the tests).
    fn resident(&self) -> Vec<crate::TileKey>;
    /// The road graph's blocks near the riders (spec 4.7.5 E2: the game
    /// server's block feed): called every tick with the session time (s),
    /// where the riders are, the roads in use (their blocks stay) and the
    /// network ridden now; `Some` – the network on the new graph, every
    /// live index the same – when blocks came or went. Never waits for a
    /// file.
    fn regrow(
        &self,
        _now_s: f64,
        _places: &[[f64; 2]],
        _in_use: &std::collections::BTreeSet<usize>,
        _net: &RoadNetwork,
    ) -> Option<RoadNetwork> {
        None
    }
    /// Whether the network's road indices are those of the zone loaded
    /// whole (also with blocks dropped since: their slots stay). `false`:
    /// only the blocks around a start were opened, the rest came in the
    /// order of the ride – another holder of the zone numbers its roads
    /// otherwise (spec 4.7.5 *Road traffic on a lean network*).
    fn whole_order(&self) -> bool {
        true
    }
    /// How far the room's riders may spread (spec 4.7.5 W5 (c)): no
    /// graph block beyond it is read.
    fn set_room_bound(&self, _bound: crate::grid::feed::RoomBound) {}
    /// How far `p` lies beyond the room's bound (m; 0 within it or
    /// without a bound; spec 4.7.5 E2 part 2: "too far from this room's
    /// riders").
    fn beyond_bound_m(&self, _p: [f64; 2]) -> f64 {
        0.0
    }
    /// One line on what is held (the server's log; `None`: nothing to say).
    fn status_line(&self) -> Option<String> {
        None
    }
    /// The graph blocks held now (spec 4.7.5 E2; empty: all of them).
    fn resident_blocks(&self) -> Vec<crate::grid::GridBlock> {
        Vec::new()
    }
    /// Whether the graph blocks round `p` are held, so the road nearest it
    /// is the zone's nearest (spec 4.7.5 *A start picked in a room*).
    /// `false`: they are on their way – the next [`TileFeed::regrow`]
    /// with `p` among its places asks for them at once.
    fn has_roads_at(&self, _p: [f64; 2]) -> bool {
        true
    }
}

/// Cell size of the edge index (m).
const EDGE_CELL_M: f64 = 100.0;

/// The edges whose polylines pass each cell.
#[derive(Debug, Default)]
struct EdgeGrid {
    cells: HashMap<(i32, i32), Vec<u32>>,
}

impl EdgeGrid {
    fn of(graph: &RoadGraph) -> Self {
        let mut cells: HashMap<(i32, i32), Vec<u32>> = HashMap::new();
        let cell = |v: f64| (v / EDGE_CELL_M).floor() as i32;
        for (i, e) in graph.edges.iter().enumerate() {
            let mut mine: Vec<(i32, i32)> = Vec::new();
            let pts = &e.points;
            let segs: Vec<([f64; 2], [f64; 2])> = if pts.len() == 1 {
                vec![(pts[0], pts[0])]
            } else {
                pts.windows(2).map(|w| (w[0], w[1])).collect()
            };
            for (a, b) in segs {
                for cx in cell(a[0].min(b[0]))..=cell(a[0].max(b[0])) {
                    for cz in cell(a[1].min(b[1]))..=cell(a[1].max(b[1])) {
                        if !mine.contains(&(cx, cz)) {
                            mine.push((cx, cz));
                        }
                    }
                }
            }
            for c in mine {
                cells.entry(c).or_default().push(i as u32);
            }
        }
        Self { cells }
    }
}

impl RoadNetwork {
    /// On a graph, owned or shared (a package's: no copy).
    pub fn new(graph: impl Into<std::sync::Arc<RoadGraph>>) -> Self {
        let graph = graph.into();
        let adjacency = graph.adjacency();
        let over = (0..graph.edges.len())
            .map(|_| std::sync::OnceLock::new())
            .collect();
        let geometry = (0..graph.edges.len())
            .map(|_| std::sync::OnceLock::new())
            .collect();
        // A dropped road's slot (spec 4.7.5 E2) is never found by its id.
        let by_id = graph
            .edges
            .iter()
            .enumerate()
            .filter(|(_, e)| !e.is_tombstone())
            .map(|(i, e)| (e.id, i))
            .collect();
        let junctions = std::sync::Arc::new(crate::junction::JunctionSet::new(&graph));
        Self {
            junctions,
            graph,
            adjacency,
            geometry,
            over,
            tunnels: None,
            by_id,
            keep_left: false,
            package: String::new(),
            graph_fingerprint: std::sync::OnceLock::new(),
            obstacles: None,
            road_feel: None,
            leaves: None,
            ground: None,
            woods: None,
            edge_grid: Default::default(),
            traffic: None,
            traffic_country: crate::traffic::Country::Other,
            closure_gates: Default::default(),
            cached_area: Default::default(),
            tile_feed: None,
            numbering: None,
        }
    }

    /// This network on `graph`, a part of the same grid zone's graph that
    /// grew or dropped blocks (spec 4.7.5 E2, [`crate::grid::part::GraphPart`]:
    /// every live index the same as here): the junction rules and keys of
    /// `pkg` (the part's base), every other part of this one kept – the
    /// world's maps, traffic rules, driving side, barriers, cached area and
    /// tile feed (shared handles stay shared).
    pub fn regrown(
        &self,
        graph: impl Into<std::sync::Arc<RoadGraph>>,
        pkg: &crate::WorldPackage,
    ) -> Self {
        self.regrown_on(Self::new(graph), pkg)
    }

    /// The network bare on `graph`, its edge index made too: a worker's
    /// part of [`Self::regrown_on`], so the frame does not pay for it.
    pub fn prepared(graph: impl Into<std::sync::Arc<RoadGraph>>) -> Self {
        let n = Self::new(graph);
        n.edge_grid.get_or_init(|| EdgeGrid::of(&n.graph));
        n
    }

    /// [`Self::regrown`] on a network made before ([`Self::prepared`]).
    pub fn regrown_on(&self, mut n: Self, pkg: &crate::WorldPackage) -> Self {
        // A road that stays keeps its dense geometry, and its stretches on
        // bigger ways' ground if the roads round it stay ([`over`]): nobody
        // makes them again in the tick or frame after a block came.
        for (e, g) in self.geometry.iter().enumerate() {
            if let Some(g) = g.get()
                && n.graph.edges.get(e).is_some_and(|x| !x.is_tombstone())
            {
                let _ = n.geometry[e].set(g.clone());
            }
        }
        self.keep_over(&n);
        n.keep_left = self.keep_left;
        n.package = self.package.clone();
        n.obstacles = self.obstacles.clone();
        n.road_feel = self.road_feel.clone();
        n.leaves = self.leaves.clone();
        n.ground = self.ground.clone();
        n.woods = self.woods.clone();
        // A grid's traffic rules come and go with its blocks (spec 4.7.5
        // *Road traffic on a lean network*).
        n.traffic = match &pkg.traffic {
            Some(t) if !t.blocks.is_empty() => Some(crate::traffic::TrafficData::for_ride(t)),
            _ => self.traffic.clone(),
        };
        n.traffic_country = self.traffic_country;
        n.closure_gates = self.closure_gates.clone();
        n.cached_area = self.cached_area.clone();
        n.tile_feed = self.tile_feed.clone();
        n.with_package_junctions(pkg)
    }

    /// The roads that came or went between `old` and this network, a
    /// [`Self::regrown`] of it (by edge index; every other road's index and
    /// geometry are the same in both).
    pub fn changed_edges(&self, old: &RoadNetwork) -> Vec<usize> {
        let (a, b) = (&old.graph.edges, &self.graph.edges);
        (0..b.len())
            .filter(|&e| match a.get(e) {
                Some(o) => o.is_tombstone() != b[e].is_tombstone(),
                None => !b[e].is_tombstone(),
            })
            .collect()
    }

    /// Whether every edge of `edges` is a live road here with the same id
    /// as in `old` (a network [`Self::regrown`] keeps the indices a ride's
    /// paths hold, spec 4.7.5 E2).
    pub fn keeps_edges(&self, old: &RoadNetwork, edges: impl IntoIterator<Item = usize>) -> bool {
        edges.into_iter().all(|e| {
            self.graph.edges.get(e).is_some_and(|n| {
                !n.is_tombstone() && old.graph.edges.get(e).is_some_and(|o| o.id == n.id)
            })
        })
    }

    /// The same network with the wire's naming of a grid zone's graph
    /// (spec 4.7.4 *The browser's lean grid ride*, 4.7.5 E1): its
    /// fingerprint is the zone's (what Hello and Welcome compare) and the
    /// junctions of turn intents are named by key (`OCWBLK03`) or by the
    /// whole graph's vertex numbers (a part of an `OCWBLK02` zone).
    pub fn with_wire_numbering(
        mut self,
        numbering: Option<std::sync::Arc<crate::grid::part::WireNumbering>>,
    ) -> Self {
        self.numbering = numbering;
        self
    }

    /// The wire's naming of a grid zone's graph, if set.
    pub fn wire_numbering(&self) -> Option<&std::sync::Arc<crate::grid::part::WireNumbering>> {
        self.numbering.as_ref()
    }

    /// Vertex `v` as the wire names it by number (the whole graph's
    /// number for a part of an `OCWBLK02` zone, `u32::MAX` for a keyed
    /// graph – its key is [`Self::vertex_key`] – else `v`).
    pub fn wire_vertex(&self, v: VertexId) -> u32 {
        match &self.numbering {
            Some(n) if n.keyed => u32::MAX,
            Some(n) => n.wire_vertex(v),
            None => v.0,
        }
    }

    /// Whether the wire names this network's roads by their stable ids (a
    /// grid zone of keyed blocks: every holder has its own part of them).
    pub fn roads_by_id(&self) -> bool {
        self.numbering.as_ref().is_some_and(|n| n.keyed)
    }

    /// Whether road indices mean the same to everyone on this world
    /// ([`TileFeed::whole_order`]).
    pub fn whole_order(&self) -> bool {
        self.tile_feed.as_ref().is_none_or(|f| f.whole_order())
    }

    /// The vertex the wire's number `w` names here (`None`: not in this
    /// graph, or a keyed graph).
    pub fn local_vertex(&self, w: u32) -> Option<VertexId> {
        match &self.numbering {
            Some(n) => n.local_vertex(w),
            None => ((w as usize) < self.graph.vertices.len()).then_some(VertexId(w)),
        }
    }

    /// The stable key of vertex `v` on a keyed grid graph (spec 4.7.5
    /// E1; `None` elsewhere).
    pub fn vertex_key(&self, v: VertexId) -> Option<u64> {
        self.numbering
            .as_ref()
            .filter(|n| n.keyed)
            .and_then(|n| n.vertex_key(v))
    }

    /// The vertex keyed `k` here (`None`: not in this graph).
    pub fn vertex_of_key(&self, k: u64) -> Option<VertexId> {
        self.numbering
            .as_ref()
            .filter(|n| n.keyed)
            .and_then(|n| n.vertex_of_key(k))
    }

    /// The edge the wire's edge index `w` names here (live road events,
    /// traffic; `None`: not in this graph).
    pub fn local_edge(&self, w: u32) -> Option<usize> {
        match &self.numbering {
            Some(n) => n.local_edge(w),
            None => ((w as usize) < self.graph.edges.len()).then_some(w as usize),
        }
    }

    /// The same network with tiles loaded on demand by `feed` (spec 4.7.4
    /// *The server's lean world load*).
    pub fn with_tile_feed(mut self, feed: Option<std::sync::Arc<dyn TileFeed>>) -> Self {
        self.tile_feed = feed;
        self
    }

    /// Who loads the tiles near the riders, if they are loaded on demand.
    pub fn tile_feed(&self) -> Option<&std::sync::Arc<dyn TileFeed>> {
        self.tile_feed.as_ref()
    }

    /// Limits riding to the tiles on the device (`None`: online, every
    /// road rides) on this network and every clone of it (spec 4.7.4);
    /// whether it changed.
    pub fn set_cached_area(&self, area: Option<crate::cached_area::CachedArea>) -> bool {
        self.cached_area.set(area)
    }

    /// The cached area in force, if the world is offline.
    pub fn cached_area(&self) -> Option<std::sync::Arc<crate::cached_area::CachedArea>> {
        self.cached_area.get()
    }

    /// Whether edge `e` lies wholly on the tiles on the device (always,
    /// while online).
    pub fn edge_cached(&self, e: usize) -> bool {
        self.cached_area
            .get()
            .is_none_or(|a| a.has_polyline(&self.graph.edges[e].points))
    }

    /// Whether the way on from `v` is closed only by the cached area's
    /// edge (spec 4.7.4: the U-turn of an offline ride).
    pub fn exits_beyond_cache(
        &self,
        v: VertexId,
        arrival: Option<(usize, bool)>,
        heading: [f64; 2],
    ) -> bool {
        self.cached_area.get().is_some()
            && !self
                .exits_filtered(v, arrival, heading, false, false)
                .is_empty()
    }

    /// The gaps of the "Road closed" barriers in force (spec 18D / 18L):
    /// riders' lines go through them ([`crate::riding_line::riding_line`]).
    pub fn closure_gates(&self) -> std::sync::Arc<crate::closure_gates::Gates> {
        self.closure_gates.get()
    }

    /// Whether any barrier's gap is in force ([`Self::closure_gates`]).
    pub fn has_closure_gates(&self) -> bool {
        self.closure_gates.any()
    }

    /// The shared handle of the barriers' gaps (the collisions read the
    /// boards through it).
    pub fn closure_gate_handle(&self) -> crate::closure_gates::GateHandle {
        self.closure_gates.clone()
    }

    /// Puts the barriers' gaps `gates` in force on this network and every
    /// clone of it (the server's riders, the client's paths); whether
    /// they changed.
    pub fn set_closure_gates(&self, gates: crate::closure_gates::Gates) -> bool {
        self.closure_gates.set(gates)
    }

    /// The same network with the traffic rules of its package (spec 18E
    /// T5): its `TRFC` section, else the rules implied by class and the
    /// country of its time zone ([`crate::traffic::RoadRules::of`]).
    pub fn with_traffic_of(self, package: &crate::WorldPackage) -> Self {
        let country = crate::traffic::RoadRules::of(package).country;
        self.with_driving_side_of(package).with_traffic(
            package
                .traffic
                .as_ref()
                .map(crate::traffic::TrafficData::for_ride),
            country,
        )
    }

    /// The same network with the driving side of its package's world
    /// ([`crate::traffic::drives_left`], from its time zone): sets
    /// [`Self::keep_left`], which mirrors the riding line, the overtaking
    /// side, the default exit and the road traffic's lanes. Every client
    /// sets it (the browser too, which skips `TRFC`), so they agree with
    /// the server.
    pub fn with_driving_side_of(mut self, package: &crate::WorldPackage) -> Self {
        self.keep_left = crate::traffic::drives_left(package);
        self
    }

    /// The same network with these traffic rules (`None`: implied by class
    /// in `country`).
    pub fn with_traffic(
        mut self,
        data: Option<std::sync::Arc<crate::traffic::TrafficData>>,
        country: crate::traffic::Country,
    ) -> Self {
        self.traffic = data;
        self.traffic_country = country;
        self
    }

    /// The motor-traffic rules of the edges (spec 18B): the package's
    /// `TRFC` where it has it, else the implied ones.
    pub fn road_rules(&self) -> crate::traffic::RoadRules<'_> {
        crate::traffic::RoadRules {
            data: self.traffic.as_deref(),
            country: self.traffic_country,
        }
    }

    /// The same network with the ground of its world (spec §14 Phase 13A).
    pub fn with_ground(mut self, ground: Option<std::sync::Arc<crate::ground::GroundMap>>) -> Self {
        self.ground = ground;
        self
    }

    /// The ground away from the roads (heights and cover), if known.
    pub fn ground(&self) -> Option<&std::sync::Arc<crate::ground::GroundMap>> {
        self.ground.as_ref()
    }

    /// The same network with the trees off the road as obstacles (spec 14
    /// Phase 13 Q10 (a)).
    pub fn with_woods(mut self, woods: Option<std::sync::Arc<crate::woods::Woods>>) -> Self {
        self.woods = woods;
        self
    }

    /// The source of the trunks off the road, if any.
    pub fn woods(&self) -> Option<&std::sync::Arc<crate::woods::Woods>> {
        self.woods.as_ref()
    }

    /// The same network with the leaf map of its world (spec 4.6.2 Q6).
    pub fn with_leaves(mut self, leaves: Option<std::sync::Arc<crate::leaves::LeafMap>>) -> Self {
        self.leaves = leaves;
        self
    }

    /// Where leaves lie on the roads (spec 4.6.2 Q6).
    pub fn leaves(&self) -> Option<&std::sync::Arc<crate::leaves::LeafMap>> {
        self.leaves.as_ref()
    }

    /// The same network with the static obstacles of its world.
    pub fn with_obstacles(
        mut self,
        obstacles: Option<std::sync::Arc<crate::obstacles::WorldObstacles>>,
    ) -> Self {
        self.obstacles = obstacles;
        self
    }

    /// The same network with the damaged roads of its world (spec Phase 8
    /// Q12: bumps and rolling resistance, [`crate::road_feel`]).
    pub fn with_road_feel(
        mut self,
        feel: Option<std::sync::Arc<crate::road_feel::RoadFeelMap>>,
    ) -> Self {
        self.road_feel = feel;
        self
    }

    /// The damaged roads of the world, if known.
    pub fn road_feel(&self) -> Option<&crate::road_feel::RoadFeelMap> {
        self.road_feel.as_deref()
    }

    /// The same, shared (the browser app adds streamed tiles to it).
    pub fn road_feel_map(&self) -> Option<&std::sync::Arc<crate::road_feel::RoadFeelMap>> {
        self.road_feel.as_ref()
    }

    /// The static obstacles of the world (spec §14 Phase 12 K3).
    pub fn obstacles(&self) -> Option<&std::sync::Arc<crate::obstacles::WorldObstacles>> {
        self.obstacles.as_ref()
    }

    /// The same network, named after its world package.
    pub fn with_package_name(mut self, name: impl Into<String>) -> Self {
        self.package = name.into();
        self
    }

    /// The junction surfaces stored in the package (section `JNCT`; spec
    /// 4.7.4 S-1, 4.8.10 W2): the server and the prediction ride exactly
    /// the surfaces the world builder made and the renderer draws, nothing
    /// is built from the graph at run time. An index made for another
    /// graph, or none (an old package), keeps the surfaces computed from
    /// the graph (the renderer's fallback too).
    pub fn with_junction_index(
        mut self,
        index: Option<std::sync::Arc<crate::junction::section::JunctionIndex>>,
    ) -> Self {
        let fits = |i: &crate::junction::section::JunctionIndex| {
            i.vertex_count as usize == self.graph.vertices.len()
                && i.fingerprint == self.graph_fingerprint()
        };
        if let Some(index) = index.filter(|i| fits(i)) {
            // The set made with the network gets the rules (no second set,
            // no second fingerprint of the graph).
            match std::sync::Arc::get_mut(&mut self.junctions) {
                Some(set) => set.set_fitting_index(index),
                None => {
                    self.junctions = std::sync::Arc::new(
                        crate::junction::JunctionSet::with_fitting_index(&self.graph, index),
                    )
                }
            }
        }
        self
    }

    /// [`Self::with_junction_index`] from a package's junction sections.
    /// A graph joined from `OCWBLK03` blocks also gets its vertex keys
    /// (spec 4.7.5 E1: the wire names junctions by key).
    pub fn with_package_junctions(self, pkg: &crate::package::WorldPackage) -> Self {
        let index = pkg.junctions.as_ref().and_then(|j| j.index.clone());
        let wire = pkg
            .junctions
            .as_ref()
            .and_then(|j| j.wire.clone())
            .filter(|w| w.keys.len() == self.graph.vertices.len());
        let mut n = self.with_junction_index(index);
        n.tunnels = pkg.look.tunnels.clone().map(std::sync::Arc::new);
        if n.tunnels.is_some() {
            let set = std::sync::Arc::make_mut(&mut n.junctions);
            set.set_tunnels(&n.graph, n.tunnels.as_deref());
        }
        match wire {
            Some(w) => n.with_wire_numbering(Some(w)),
            None => n,
        }
    }

    /// Whether the junction surfaces come from the package (section
    /// `JNCT`) rather than computed from the graph.
    pub fn junctions_stored(&self) -> bool {
        self.junctions.is_stored()
    }

    /// Fingerprint of the road graph (spec §6.5: client and server must use
    /// the same package).
    /// A part of a grid zone's graph names the whole graph's
    /// ([`Self::with_wire_numbering`]).
    pub fn fingerprint(&self) -> u64 {
        match &self.numbering {
            Some(n) => n.fingerprint,
            None => self.graph_fingerprint(),
        }
    }

    /// [`RoadGraph::fingerprint`] of this network's own graph (made once).
    pub fn graph_fingerprint(&self) -> u64 {
        *self
            .graph_fingerprint
            .get_or_init(|| self.graph.fingerprint())
    }

    pub fn graph(&self) -> &RoadGraph {
        &self.graph
    }

    /// [`Self::graph`], shared.
    pub fn shared_graph(&self) -> std::sync::Arc<RoadGraph> {
        self.graph.clone()
    }

    /// The junction surfaces of the graph (spec §4.8.8).
    pub fn junctions(&self) -> &crate::junction::JunctionSet {
        &self.junctions
    }

    /// The drawn and rideable carriageway of edge `edge`, `s` metres from
    /// its `from` vertex, seen along the edge
    /// ([`crate::junction::JunctionSet::edge_span`]).
    pub fn edge_span(&self, edge: usize, s: f64) -> crate::track::RoadSpan {
        let [left, right] = self.junctions.edge_span(&self.graph, edge, s);
        crate::track::RoadSpan { left, right }
    }

    /// Whether a wall beside edge `edge` takes some of its width anywhere.
    pub fn beside_a_wall(&self, edge: usize) -> bool {
        self.junctions.ledge(&self.graph, edge).is_some()
    }

    /// The width a U-turn loop round the centreline of edge `edge` has at
    /// `s` (m): twice the narrower side.
    pub fn uturn_width(&self, edge: usize, s: f64) -> f64 {
        let r = self.edge_span(edge, s);
        2.0 * r.left.min(r.right)
    }

    /// Height of the drawn road surface at `p` (x, z), a point on edge
    /// `edge`'s carriageway beside `s` metres from its `from` vertex: the
    /// stored place's or the junction's surface where one is drawn there
    /// (spec 4.8.8, 4.8.10), else the edge's profile. What rides or drives
    /// along an edge stands on it – the riders' paths
    /// ([`crate::RidePath`]) and the road vehicles alike.
    pub fn surface_height(&self, edge: usize, s: f64, p: [f64; 2]) -> f64 {
        self.drawn_height(edge, s, p)
            .unwrap_or_else(|| self.strip_height(edge, s, p))
    }

    /// The height of the edge's own profile at `p` beside `s`.
    pub(crate) fn strip_height(&self, edge: usize, s: f64, p: [f64; 2]) -> f64 {
        let half = 0.5 * self.edge(edge).width_m;
        self.geometry(edge).strip_height(half, s, p)
    }

    /// The surface drawn at `p` beside `s` metres along edge `edge` where
    /// it is not the edge's own strip: a stored place's, the strip of the
    /// road that carries it, a junction's, a bigger way's on whose ground
    /// it runs ([`over`]); `None` on its own strip.
    pub fn drawn_height(&self, edge: usize, s: f64, p: [f64; 2]) -> Option<f64> {
        let own = self.own_height(edge, s, p);
        let h = own.unwrap_or_else(|| self.strip_height(edge, s, p));
        self.over_height(edge, s, p, h).or(own)
    }

    /// [`Self::drawn_height`] of the edge's own surfaces: its places, its
    /// junctions, its carrier.
    pub(crate) fn own_height(&self, edge: usize, s: f64, p: [f64; 2]) -> Option<f64> {
        let (g, js) = (&self.graph, &self.junctions);
        js.place_height(g, edge, s, p)
            .or_else(|| self.carrier_height(edge, s, p))
            .or_else(|| js.drawn_height(g, edge, s, p))
    }

    /// In a stored place's run an edge has no strip of its own. Where the
    /// place's surface does not reach `p` either – a side road mapped along
    /// the main road's carriageway before it turns off – the strip of
    /// another road of the place is drawn there: its height.
    fn carrier_height(&self, edge: usize, s: f64, p: [f64; 2]) -> Option<f64> {
        let (g, js) = (&self.graph, &self.junctions);
        if !js.has_places() {
            return None;
        }
        let run = js.place_run_at(edge, s)?;
        let own = self.geometry(edge).point_at(s)[1];
        js.stored_place(run.place)?
            .members
            .iter()
            .map(|m| m.edge as usize)
            .filter(|&m| m != edge && m < g.edges.len())
            .filter_map(|m| {
                let geo = self.geometry(m);
                let (sm, d) = geo.nearest_s(p);
                let half = 0.5 * g.edges[m].width_m;
                if d > half || js.place_run_at(m, sm).is_some() {
                    return None;
                }
                geo.strip_at(half, sm, p)
            })
            .filter(|h| (h - own).abs() < MAX_CARRIER_STEP_M)
            .max_by(f64::total_cmp)
    }

    pub fn edge(&self, i: usize) -> &Edge {
        &self.graph.edges[i]
    }

    pub fn geometry(&self, i: usize) -> &EdgeGeometry {
        self.geometry[i]
            .get_or_init(|| std::sync::Arc::new(EdgeGeometry::new(&self.graph.edges[i])))
    }

    /// How many edges' dense geometry was made so far.
    pub fn geometry_made(&self) -> usize {
        self.geometry.iter().filter(|g| g.get().is_some()).count()
    }

    /// Edge index of a stable edge ID.
    pub fn edge_index(&self, id: EdgeId) -> Option<usize> {
        self.by_id.get(&id).copied()
    }

    /// Edges touching vertex `v`.
    pub fn edges_at(&self, v: VertexId) -> &[usize] {
        &self.adjacency[v.0 as usize]
    }

    /// The vertex an edge is left from / arrived at.
    pub fn start_vertex(&self, edge: usize, forward: bool) -> VertexId {
        let e = &self.graph.edges[edge];
        if forward { e.from } else { e.to }
    }

    pub fn end_vertex(&self, edge: usize, forward: bool) -> VertexId {
        self.start_vertex(edge, !forward)
    }

    /// Horizontal direction leaving along `edge` (in the riding direction),
    /// measured over its first `over_m` metres.
    pub fn leaving_direction(&self, edge: usize, forward: bool, over_m: f64) -> [f64; 2] {
        let g = self.geometry(edge);
        let len = g.length();
        let d = over_m.min(len);
        let (a, b) = if forward {
            (g.point_at(0.0), g.point_at(d))
        } else {
            (g.point_at(len), g.point_at(len - d))
        };
        unit([b[0] - a[0], b[2] - a[2]])
    }

    /// Horizontal direction arriving along `edge` at its end, over the last
    /// `over_m` metres.
    pub fn arriving_direction(&self, edge: usize, forward: bool, over_m: f64) -> [f64; 2] {
        let d = self.leaving_direction(edge, !forward, over_m);
        [-d[0], -d[1]]
    }

    /// Rideable ways out of `v` for a rider arriving along `arrival` (edge,
    /// forward) with horizontal `heading`, from leftmost to rightmost
    /// (spec §2.2.1): not back along the arrival edge, not against a
    /// one-way road. Bicycle access was already filtered by the builder.
    pub fn exits(
        &self,
        v: VertexId,
        arrival: Option<(usize, bool)>,
        heading: [f64; 2],
    ) -> Vec<Exit> {
        let out = self.exits_filtered(v, arrival, heading, false, true);
        // A rider who arrives against a one-way road (only after an
        // automatic U-turn at a dead end or the region border on one) and
        // finds no legal way on rides on against it rather than turning
        // again, which would send them back into the dead end for ever.
        let contraflow = arrival.is_some_and(|(e, f)| !self.graph.edges[e].oneway.allows(f));
        if out.is_empty() && contraflow {
            return self.exits_filtered(v, arrival, heading, true, true);
        }
        out
    }

    fn exits_filtered(
        &self,
        v: VertexId,
        arrival: Option<(usize, bool)>,
        heading: [f64; 2],
        ignore_oneway: bool,
        cached_only: bool,
    ) -> Vec<Exit> {
        let mut out = Vec::new();
        let area = if cached_only {
            self.cached_area.get()
        } else {
            None
        };
        for &e in self.edges_at(v) {
            let edge = &self.graph.edges[e];
            if area.as_ref().is_some_and(|a| !a.has_polyline(&edge.points)) {
                continue;
            }
            for forward in [true, false] {
                if self.start_vertex(e, forward) != v
                    || !(ignore_oneway || edge.oneway.allows(forward))
                {
                    continue;
                }
                if arrival == Some((e, !forward)) {
                    continue; // back where we came from
                }
                let dir = self.leaving_direction(e, forward, EXIT_ANGLE_M);
                let angle_deg = signed_angle(heading, dir).to_degrees();
                out.push(Exit {
                    edge: e,
                    forward,
                    angle_deg,
                    class: TurnClass::of(angle_deg),
                    dead_end: edge.dead_end_m.is_some() && forward,
                    unpaved: Surface::of_class(edge.class) != Surface::Asphalt,
                    steep: self.climbs_steeply(e, forward),
                    closed: edge.bike.is_closed(),
                    not_built: self.leads_out(e, forward),
                });
            }
        }
        out.sort_by(|a, b| a.angle_deg.total_cmp(&b.angle_deg));
        out
    }

    /// Whether `v` is on the edge of the built world (spec 4.7.5 W3 (a),
    /// E5): a road that leaves what is built was cut there by the builder
    /// (a region boundary vertex of a grid world's graph), and no block of
    /// the world holds its way on – not a block's cut whose next block is
    /// not loaded yet ([`crate::grid::part::WireNumbering::frontier`]).
    /// Only grid worlds have it (a package world's border is "End of
    /// region", [`crate::TurnReason::Boundary`]). Decided from the graph
    /// alone, so the server and every client decide it alike.
    pub fn at_built_edge(&self, v: VertexId) -> bool {
        match &self.numbering {
            Some(n) => self.graph.boundary_vertices.contains(&v) && !n.is_frontier(v),
            None => false,
        }
    }

    /// The `n` vertices on the edge of the built world nearest to `p`
    /// (x, z): (vertex, distance m) – the `ride.edges` command's list.
    pub fn built_edges_near(&self, p: [f64; 2], n: usize) -> Vec<(VertexId, f64)> {
        let mut out: Vec<(VertexId, f64)> = self
            .graph
            .boundary_vertices
            .iter()
            .copied()
            .filter(|&v| self.at_built_edge(v))
            .map(|v| {
                let q = self.graph.vertices[v.0 as usize];
                (v, (q[0] - p[0]).hypot(q[1] - p[1]))
            })
            .collect();
        out.sort_by(|a, b| a.1.total_cmp(&b.1));
        out.truncate(n);
        out
    }

    /// Whether riding `edge` this way leads only out of the built world:
    /// it and the plain continuations after it (no junction) end at a
    /// vertex [`Self::at_built_edge`].
    fn leads_out(&self, edge: usize, forward: bool) -> bool {
        if self.numbering.is_none() || self.graph.boundary_vertices.is_empty() {
            return false;
        }
        let (mut e, mut fwd) = (edge, forward);
        for _ in 0..LEADS_OUT_STEPS {
            let v = self.end_vertex(e, fwd);
            if self.at_built_edge(v) {
                return true;
            }
            let on: Vec<usize> = self
                .edges_at(v)
                .iter()
                .copied()
                .filter(|&o| o != e)
                .collect();
            let [next] = on[..] else {
                return false;
            };
            fwd = self.graph.edges[next].from == v;
            e = next;
        }
        false
    }

    /// The junction at `v` (two or more exits), or `None` when the road
    /// just continues (one exit) or ends (none).
    pub fn junction(
        &self,
        v: VertexId,
        arrival: Option<(usize, bool)>,
        heading: [f64; 2],
    ) -> Option<Junction> {
        self.junction_entered(v, arrival, heading, None)
    }

    /// [`Self::junction`] for a rider on a roundabout's ring who came onto
    /// it by the road `entry` (edge, forward; `None`: they started on it):
    /// its default leaves the ring by the exit across from there (spec
    /// 2.2.1 rule 0, [`ring`]).
    pub fn junction_entered(
        &self,
        v: VertexId,
        arrival: Option<(usize, bool)>,
        heading: [f64; 2],
        entry: Option<(usize, bool)>,
    ) -> Option<Junction> {
        let ride = ring::RingRide {
            entry,
            ..Default::default()
        };
        self.junction_by(v, arrival, heading, &ride)
    }

    /// [`Self::junction_entered`] by the rider's own setting for
    /// roundabouts ([`ring::RingExit`], spec 2.2.1 *Off the roundabout*).
    pub fn junction_by(
        &self,
        v: VertexId,
        arrival: Option<(usize, bool)>,
        heading: [f64; 2],
        ride: &ring::RingRide,
    ) -> Option<Junction> {
        let exits = self.exits(v, arrival, heading);
        if exits.len() < 2 {
            return None;
        }
        let default = match self.ring_exit(&exits, arrival, ride) {
            Some(i) => i,
            None => self.default_exit(&exits, arrival.map(|a| a.0))?,
        };
        Some(Junction {
            vertex: v,
            exits,
            default,
            route: None,
        })
    }

    /// The exit taken when the rider presses nothing ("follow the road",
    /// spec §2.2.1) away from roundabouts ([`Self::junction_entered`] has
    /// their rule 0); the first matching rule wins:
    /// 1. the same road (OSM way or name) within ±60°, the straightest;
    /// 2. the straightest exit within ±30°;
    /// 3. the higher road category;
    /// 4. on equal roads, the rightmost (leftmost with `keep_left`);
    /// 5. never a dead end while another exit exists;
    /// 6. never from a road into a path ([`RoadClass::Path`]: paths,
    ///    footways, bridleways, hiking paths) while a road goes on – the
    ///    rider steers into a path (spec 2.2.1, decision 2026-12-17);
    /// 7. never a road closed for bikes ([`Exit::closed`]) while any other
    ///    exit exists, a dead end included (decision 2026-12-17: "closed
    ///    roads should be never chosen by default, only if the user
    ///    deliberately goes there in free mode");
    /// 8. never a road that leads only out of the built world
    ///    ([`Exit::not_built`], spec 4.7.5 W3 (a)) while an open exit
    ///    stays in it, a dead end included.
    ///
    /// Rules 5 – 8 pick the pool the others choose from: open before
    /// closed, then in the built world before out of it, then live before
    /// dead ends, then roads before paths. A
    /// rider who arrives on a path, or on a closed road (who steered into
    /// it), is not held to rule 6, or 7 – the default follows the way
    /// they ride.
    pub fn default_exit(&self, exits: &[Exit], arrival_edge: Option<usize>) -> Option<usize> {
        let arrived = arrival_edge.map(|a| &self.graph.edges[a]);
        let on_path = arrived.is_some_and(|e| e.class == RoadClass::Path);
        let on_closed = arrived.is_some_and(|e| e.bike.is_closed());
        let tier = |i: usize| {
            let e = &exits[i];
            let path = self.graph.edges[e.edge].class == RoadClass::Path;
            (
                e.closed && !on_closed,
                e.not_built,
                e.dead_end,
                path && !on_path,
            )
        };
        let best_tier = (0..exits.len()).map(tier).min()?;
        let candidates: Vec<usize> = (0..exits.len()).filter(|&i| tier(i) == best_tier).collect();
        let straightest = |pool: &mut dyn Iterator<Item = usize>| {
            pool.min_by(|&a, &b| {
                exits[a]
                    .angle_deg
                    .abs()
                    .total_cmp(&exits[b].angle_deg.abs())
            })
        };
        if let Some(arr) = arrival_edge.map(|a| &self.graph.edges[a]) {
            let same_road =
                |e: &Edge| e.osm_way == arr.osm_way || (e.name.is_some() && e.name == arr.name);
            let mut pool = candidates.iter().copied().filter(|&i| {
                exits[i].angle_deg.abs() <= SAME_ROAD_DEG
                    && same_road(&self.graph.edges[exits[i].edge])
            });
            if let Some(i) = straightest(&mut pool) {
                return Some(i);
            }
        }
        let mut pool = candidates
            .iter()
            .copied()
            .filter(|&i| exits[i].angle_deg.abs() <= STRAIGHT_DEG);
        if let Some(i) = straightest(&mut pool) {
            return Some(i);
        }
        let best: RoadClass = candidates
            .iter()
            .map(|&i| self.graph.edges[exits[i].edge].class)
            .min()?;
        let top = candidates
            .iter()
            .copied()
            .filter(|&i| self.graph.edges[exits[i].edge].class == best);
        if self.keep_left {
            top.min_by(|&a, &b| exits[a].angle_deg.total_cmp(&exits[b].angle_deg))
        } else {
            top.max_by(|&a, &b| exits[a].angle_deg.total_cmp(&exits[b].angle_deg))
        }
    }

    /// Whether riding `edge` this way climbs more than [`STEEP_GRADE`] over
    /// any 100 m of its first 500 m.
    fn climbs_steeply(&self, edge: usize, forward: bool) -> bool {
        let g = self.geometry(edge);
        let len = g.length();
        let h = |s: f64| {
            let s = if forward { s } else { len - s };
            g.point_at(s)[1]
        };
        let window = 100.0f64.min(len);
        if window < 20.0 {
            return false;
        }
        let mut s = 0.0;
        while s + window <= len.min(500.0) + 1e-9 {
            if (h(s + window) - h(s)) / window > STEEP_GRADE {
                return true;
            }
            s += 25.0;
        }
        false
    }

    /// The point of the road graph nearest to `p` (x, z): (edge, metres
    /// from its `from` vertex).
    pub fn nearest(&self, p: [f64; 2]) -> Option<(usize, f64)> {
        self.nearest_where(p, &|_| true)
    }

    /// The point nearest to `p` on a road open for bikes (spec 2.2.1,
    /// decision 2026-12-17: a closed road is never a start or a route's
    /// end when another choice exists) – unless the nearest open road is
    /// more than [`OPEN_SNAP_M`] further away than the nearest road: then
    /// the nearest road, closed or not.
    pub fn nearest_open(&self, p: [f64; 2]) -> Option<(usize, f64)> {
        let any = self.nearest(p)?;
        if !self.edge(any.0).bike.is_closed() {
            return Some(any);
        }
        let d = |(e, s): (usize, f64)| {
            let q = self.geometry(e).point_at(s);
            (q[0] - p[0]).hypot(q[2] - p[1])
        };
        match self.nearest_where(p, &|e| !e.bike.is_closed()) {
            Some(open) if d(open) <= d(any) + OPEN_SNAP_M => Some(open),
            _ => Some(any),
        }
    }

    fn nearest_where(&self, p: [f64; 2], keep: &dyn Fn(&Edge) -> bool) -> Option<(usize, f64)> {
        // The dense geometry subdivides the edge's own polyline, so the
        // polyline's distance picks the candidates (equal within rounding)
        // without making every edge's geometry.
        let coarse: Vec<f64> = self
            .graph
            .edges
            .iter()
            .map(|e| {
                if keep(e) {
                    polyline_d2(&e.points, p)
                } else {
                    f64::INFINITY
                }
            })
            .collect();
        let least = coarse.iter().copied().fold(f64::INFINITY, f64::min);
        if !least.is_finite() {
            return None;
        }
        let near = least + 1e-6 * (1.0 + least);
        let mut best: Option<(f64, usize, f64)> = None;
        for i in (0..coarse.len()).filter(|&i| coarse[i] <= near) {
            let g = self.geometry(i);
            for (k, w) in g.points.windows(2).enumerate() {
                let (a, b) = ([w[0][0], w[0][2]], [w[1][0], w[1][2]]);
                let ab = [b[0] - a[0], b[1] - a[1]];
                let len2 = ab[0] * ab[0] + ab[1] * ab[1];
                let t = if len2 > 0.0 {
                    (((p[0] - a[0]) * ab[0] + (p[1] - a[1]) * ab[1]) / len2).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let d2 = (a[0] + ab[0] * t - p[0]).powi(2) + (a[1] + ab[1] * t - p[1]).powi(2);
                if best.is_none_or(|(bd, _, _)| d2 < bd) {
                    let s = g.cumulative[k] + (g.cumulative[k + 1] - g.cumulative[k]) * t;
                    best = Some((d2, i, s));
                }
            }
        }
        best.map(|(_, i, s)| (i, s))
    }

    /// The edges whose polylines pass the 100 m cells within `radius` of
    /// `p` (candidates, sorted; the parked cars of spec 18B).
    pub fn edges_near(&self, p: [f64; 2], radius: f64) -> Vec<usize> {
        if !(p[0].is_finite() && p[1].is_finite()) {
            return Vec::new();
        }
        let grid = self.edge_grid.get_or_init(|| EdgeGrid::of(&self.graph));
        let cell = |v: f64| (v / EDGE_CELL_M).floor() as i32;
        let mut cand: Vec<usize> = Vec::new();
        for cx in cell(p[0] - radius)..=cell(p[0] + radius) {
            for cz in cell(p[1] - radius)..=cell(p[1] + radius) {
                if let Some(list) = grid.cells.get(&(cx, cz)) {
                    cand.extend(list.iter().map(|&i| i as usize));
                }
            }
        }
        cand.sort_unstable();
        cand.dedup();
        cand
    }

    /// The point of the road graph nearest to `p` within `radius` m (an
    /// index of 100 m cells: cheap enough for every physics tick, spec
    /// §14 Phase 13A): (edge, metres from its `from` vertex, the distance
    /// from `p`, the road's height there); `None` when no road is that near.
    pub fn nearest_within(&self, p: [f64; 2], radius: f64) -> Option<(usize, f64, f64, f64)> {
        if !(p[0].is_finite() && p[1].is_finite()) {
            return None;
        }
        let grid = self.edge_grid.get_or_init(|| EdgeGrid::of(&self.graph));
        let cell = |v: f64| (v / EDGE_CELL_M).floor() as i32;
        let mut cand: Vec<u32> = Vec::new();
        for cx in cell(p[0] - radius)..=cell(p[0] + radius) {
            for cz in cell(p[1] - radius)..=cell(p[1] + radius) {
                if let Some(list) = grid.cells.get(&(cx, cz)) {
                    for &i in list {
                        if !cand.contains(&i) {
                            cand.push(i);
                        }
                    }
                }
            }
        }
        cand.sort_unstable();
        let r2 = radius * radius;
        let mut best: Option<(f64, usize, f64, f64)> = None;
        // The polylines first (as [`Self::nearest`]): the dense geometry,
        // which stays once made, only of those as near as the nearest.
        let coarse: Vec<f64> = cand
            .iter()
            .map(|&i| polyline_d2(&self.graph.edges[i as usize].points, p))
            .collect();
        let least = coarse.iter().copied().fold(f64::INFINITY, f64::min);
        if least > r2 + 1.0 {
            return None;
        }
        let near = least + 1e-6 * (1.0 + least);
        for (i, _) in cand.iter().zip(&coarse).filter(|(_, d)| **d <= near) {
            let i = *i as usize;
            let g = self.geometry(i);
            for (k, w) in g.points.windows(2).enumerate() {
                let (a, b) = ([w[0][0], w[0][2]], [w[1][0], w[1][2]]);
                let ab = [b[0] - a[0], b[1] - a[1]];
                let len2 = ab[0] * ab[0] + ab[1] * ab[1];
                let t = if len2 > 0.0 {
                    (((p[0] - a[0]) * ab[0] + (p[1] - a[1]) * ab[1]) / len2).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let d2 = (a[0] + ab[0] * t - p[0]).powi(2) + (a[1] + ab[1] * t - p[1]).powi(2);
                if d2 <= r2 && best.is_none_or(|(bd, _, _, _)| d2 < bd) {
                    let s = g.cumulative[k] + (g.cumulative[k + 1] - g.cumulative[k]) * t;
                    let y = w[0][1] + (w[1][1] - w[0][1]) * t;
                    best = Some((d2, i, s, y));
                }
            }
        }
        best.map(|(d2, i, s, y)| (i, s, d2.sqrt(), y))
    }

    /// A random start on a real road (no tracks, paths or dead ends, at
    /// least 200 m long) from `seed`: (edge, offset, forward). Falls back
    /// to any edge.
    pub fn random_start(&self, seed: u64) -> Option<(usize, f64, bool)> {
        Self::random_start_in(&self.graph, seed)
    }

    /// [`RoadNetwork::random_start`] on a bare graph (the same start;
    /// without building a network: the browser chooses a phone's tiles
    /// from it while the base is decoded, 14 Phase 10, 10G).
    pub fn random_start_in(graph: &RoadGraph, seed: u64) -> Option<(usize, f64, bool)> {
        let good = |e: &Edge| {
            e.dead_end_m.is_none()
                && !matches!(e.class, RoadClass::Track | RoadClass::Path)
                && !e.bike.is_closed()
                && e.length_m() >= 200.0
        };
        let mut pool: Vec<usize> = (0..graph.edges.len())
            .filter(|&i| good(&graph.edges[i]))
            .collect();
        if pool.is_empty() {
            pool = (0..graph.edges.len()).collect();
        }
        if pool.is_empty() {
            return None;
        }
        let r = splitmix(seed);
        let edge = pool[(r % pool.len() as u64) as usize];
        let e = &graph.edges[edge];
        let len = EdgeGeometry::new(e).length();
        let frac = (splitmix(r) >> 11) as f64 / (1u64 << 53) as f64;
        let offset = len * (0.1 + 0.4 * frac);
        let forward = match e.oneway {
            crate::graph::Oneway::No => splitmix(r ^ 0x5555) & 1 == 0,
            o => o.allows(true),
        };
        Some((edge, offset, forward))
    }
}

impl RoadNetwork {
    /// The start place of a shared session (spec 6.1 *One start place*):
    /// every rider of a server starts here. From `seed`, on a proper road
    /// a start formation fits on – a primary, secondary, tertiary or
    /// unclassified road at least [`SHARED_START_MIN_M`] long and
    /// [`SHARED_START_MIN_WIDTH_M`] wide, no dead end, two-way where there
    /// is one –, halfway along it (room for the rows behind and ahead);
    /// never a service road, track or path. A world without such a road
    /// takes a residential one of that size, else
    /// [`RoadNetwork::random_start`].
    pub fn shared_start(&self, seed: u64) -> Option<(usize, f64, bool)> {
        let g = &self.graph;
        let proper = |e: &Edge, two_way: bool, residential: bool| {
            (matches!(
                e.class,
                RoadClass::Primary
                    | RoadClass::Secondary
                    | RoadClass::Tertiary
                    | RoadClass::Unclassified
            ) || (residential && e.class == RoadClass::Residential))
                && e.dead_end_m.is_none()
                && !e.bike.is_closed()
                && e.length_m() >= SHARED_START_MIN_M
                && e.width_m >= SHARED_START_MIN_WIDTH_M
                && (!two_way || matches!(e.oneway, crate::graph::Oneway::No))
        };
        let tiers = [(true, false), (false, false), (true, true), (false, true)];
        let Some(pool) = tiers.iter().find_map(|&(two_way, residential)| {
            let pool: Vec<usize> = (0..g.edges.len())
                .filter(|&i| proper(&g.edges[i], two_way, residential))
                .collect();
            (!pool.is_empty()).then_some(pool)
        }) else {
            return self.random_start(seed);
        };
        let r = splitmix(seed ^ 0x0C57_57A7);
        let edge = pool[(r % pool.len() as u64) as usize];
        let e = &g.edges[edge];
        let offset = EdgeGeometry::new(e).length() * 0.5;
        let forward = match e.oneway {
            crate::graph::Oneway::No => splitmix(r ^ 0x5555) & 1 == 0,
            o => o.allows(true),
        };
        Some((edge, offset, forward))
    }

    /// The start on the road nearest the point (x, z) (local metres;
    /// `ocw-server --start`), riding the way the road allows (forwards
    /// along the edge on a two-way road); a road open for bikes before a
    /// closed one ([`RoadNetwork::nearest_open`]).
    pub fn start_near(&self, p: [f64; 2]) -> Option<(usize, f64, bool)> {
        let (edge, offset) = self.nearest_open(p)?;
        let e = self.edge(edge);
        let forward = e.oneway.allows(true);
        Some((edge, offset, forward))
    }
}

/// A road open for bikes this much further away than a closed one is
/// still preferred as a start or a route's end ([`RoadNetwork::nearest_open`]; m).
pub const OPEN_SNAP_M: f64 = 50.0;

/// A shared session's start road is at least this long (m).
pub const SHARED_START_MIN_M: f64 = 300.0;
/// … and at least this wide (m): rows of the start formation fit.
pub const SHARED_START_MIN_WIDTH_M: f64 = 5.0;

/// SplitMix64: a small, good mixing function for seeds.
pub fn splitmix(seed: u64) -> u64 {
    let mut z = seed.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// Unit vector (x, z); +x if degenerate.
pub fn unit(v: [f64; 2]) -> [f64; 2] {
    let len = (v[0] * v[0] + v[1] * v[1]).sqrt();
    if len > 1e-12 {
        [v[0] / len, v[1] / len]
    } else {
        [1.0, 0.0]
    }
}

/// Signed angle from `a` to `b` (rad, positive = right turn; x east, z south).
pub fn signed_angle(a: [f64; 2], b: [f64; 2]) -> f64 {
    (a[0] * b[1] - a[1] * b[0]).atan2(a[0] * b[0] + a[1] * b[1])
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::graph::Oneway;

    /// A graph of straight edges between vertex positions (x, z).
    pub(crate) fn graph(vertices: &[[f64; 2]], edges: &[(u32, u32)]) -> RoadGraph {
        RoadGraph {
            vertices: vertices.to_vec(),
            edges: edges
                .iter()
                .enumerate()
                .map(|(i, &(a, b))| Edge {
                    id: EdgeId(1000 + i as u64),
                    from: VertexId(a),
                    to: VertexId(b),
                    points: vec![vertices[a as usize], vertices[b as usize]],
                    class: RoadClass::Residential,
                    name: None,
                    width_m: 5.0,
                    bridge: false,
                    tunnel: false,
                    dead_end_m: None,
                    boundary: false,
                    oneway: Oneway::No,
                    bike: Default::default(),
                    osm_way: i as i64,
                    profile: Vec::new(),
                })
                .collect(),
            boundary_vertices: Default::default(),
        }
    }

    /// A crossroads at the origin: arms 200 m west (0), east (1), north
    /// (2, -z) and south (3, +z). Edges run from the centre (vertex 4) out.
    pub(crate) fn crossroads() -> RoadGraph {
        graph(
            &[
                [-200.0, 0.0],
                [200.0, 0.0],
                [0.0, -200.0],
                [0.0, 200.0],
                [0.0, 0.0],
            ],
            &[(4, 0), (4, 1), (4, 2), (4, 3)],
        )
    }

    const EAST: [f64; 2] = [1.0, 0.0];

    #[test]
    fn edge_geometry_is_dense_and_follows_the_profile() {
        let mut g = graph(&[[0.0, 0.0], [12.0, 0.0]], &[(0, 1)]);
        g.edges[0].profile = vec![100.0, 101.0, 102.0, 103.0];
        let n = RoadNetwork::new(g);
        let geo = n.geometry(0);
        assert_eq!(geo.points.len(), 4, "12 m in 5 m steps");
        assert_eq!(geo.length(), 12.0);
        assert_eq!(geo.point_at(7.5), [7.5, 101.5, 0.0]);
        let back = geo.slice(10.0, 2.0);
        assert_eq!(back.first().unwrap()[0], 10.0);
        assert_eq!(back.last().unwrap()[0], 2.0);
        assert!(back.windows(2).all(|w| w[1][0] < w[0][0]));
        assert_eq!(n.edge_index(EdgeId(1000)), Some(0));
        assert_eq!(n.edge_index(EdgeId(7)), None);
    }

    /// Regression (2026-12-21, riders and cars bump on a flat-looking
    /// road): the geometry has a point at every knee of the profile, also
    /// on a way whose points do not lie 5 m apart, so what rides on it is
    /// at the profile's height everywhere.
    #[test]
    fn edge_geometry_keeps_the_knees_of_the_profile() {
        let mut g = graph(&[[0.0, 0.0], [23.0, 0.0]], &[(0, 1)]);
        g.edges[0].points = vec![[0.0, 0.0], [7.0, 0.0], [23.0, 0.0]];
        g.edges[0].profile = vec![100.0, 100.0, 101.0, 100.0, 100.0, 102.0];
        let n = RoadNetwork::new(g);
        for k in 0..=230 {
            let s = f64::from(k) * 0.1;
            let (y, want) = (
                n.geometry(0).point_at(s)[1],
                n.edge(0).height_at(s).unwrap(),
            );
            // (Straight between the way's points and the knees.)
            assert!((y - want).abs() < 1e-6, "{y} not {want} at {s}");
            assert!((n.surface_height(0, s, [s, 0.0]) - y).abs() < 1e-9);
        }
    }

    /// Beside the centreline in a bend the drawn strip's cross-sections
    /// fan out: what rides there stands on them, not at the height of the
    /// centreline (2026-12-21: cars rose and sank in the bends of a climb).
    #[test]
    fn heights_beside_the_centreline_follow_the_strip_round_a_bend() {
        let mut g = graph(&[[0.0, 0.0], [20.0, 20.0]], &[(0, 1)]);
        g.edges[0].points = vec![[0.0, 0.0], [20.0, 0.0], [20.0, 20.0]];
        g.edges[0].profile = (0..=8).map(|k| f64::from(k) * 0.5).collect();
        let n = RoadNetwork::new(g);
        // Straight on, far from the bend: the profile.
        assert!((n.surface_height(0, 7.0, [7.0, 1.5]) - 0.7).abs() < 1e-9);
        // The outer corner of the bend lies on its bisector: the height of
        // the vertex, asked from either side.
        for s in [18.0, 20.0, 22.0] {
            let y = n.surface_height(0, s, [21.5, -1.5]);
            assert!((y - 2.0).abs() < 1e-6, "{y} at {s}");
        }
        // Halfway along the outer edge of the last 5 m before it, the
        // mitre pushes the edge out: x 15 to 21.5.
        let y = n.surface_height(0, 18.25, [18.25, -1.5]);
        assert!((y - 1.75).abs() < 0.04, "{y}");
    }

    #[test]
    fn junction_detection_and_exit_classification() {
        let n = RoadNetwork::new(crossroads());
        // Arriving from the west, heading east, on edge 0 (centre → west,
        // ridden backwards).
        let j = n.junction(VertexId(4), Some((0, false)), EAST).unwrap();
        // Three exits (not back west), leftmost first: north, east, south.
        let order: Vec<(usize, TurnClass)> = j.exits.iter().map(|e| (e.edge, e.class)).collect();
        assert_eq!(
            order,
            vec![
                (2, TurnClass::Left),
                (1, TurnClass::Straight),
                (3, TurnClass::Right)
            ]
        );
        assert!((j.exits[0].angle_deg + 90.0).abs() < 1e-9);
        assert!(j.exits[1].angle_deg.abs() < 1e-9);
        assert!((j.exits[2].angle_deg - 90.0).abs() < 1e-9);
        assert_eq!(j.default, 1, "straight on");
        // A road end and a plain continuation are not junctions.
        assert!(n.junction(VertexId(1), Some((1, true)), EAST).is_none());
        let line = RoadNetwork::new(graph(
            &[[0.0, 0.0], [100.0, 0.0], [200.0, 0.0]],
            &[(0, 1), (1, 2)],
        ));
        assert!(line.junction(VertexId(1), Some((0, true)), EAST).is_none());
        assert_eq!(line.exits(VertexId(1), Some((0, true)), EAST).len(), 1);
        // Classes by angle.
        assert_eq!(TurnClass::of(-150.0), TurnClass::SharpLeft);
        assert_eq!(TurnClass::of(-31.0), TurnClass::Left);
        assert_eq!(TurnClass::of(30.0), TurnClass::Straight);
        assert_eq!(TurnClass::of(121.0), TurnClass::SharpRight);
    }

    #[test]
    fn exit_angles_are_measured_over_30_m_not_the_first_segment() {
        // The exit east starts with a 2 m stub to the south-east, then runs
        // straight east: measured over 30 m it is nearly straight.
        let mut g = crossroads();
        g.edges[1].points = vec![[0.0, 0.0], [2.0, 2.0], [200.0, 2.0]];
        let n = RoadNetwork::new(g);
        let j = n.junction(VertexId(4), Some((0, false)), EAST).unwrap();
        let east = j.exits.iter().find(|e| e.edge == 1).unwrap();
        assert!(
            east.angle_deg > 0.0 && east.angle_deg < 10.0,
            "{}",
            east.angle_deg
        );
        assert_eq!(east.class, TurnClass::Straight);
    }

    #[test]
    fn one_way_roads_are_no_exit_against_their_direction() {
        let mut g = crossroads();
        // North arm only rideable towards the centre; south arm only away.
        g.edges[2].oneway = Oneway::Backward;
        g.edges[3].oneway = Oneway::Forward;
        let n = RoadNetwork::new(g);
        let j = n.junction(VertexId(4), Some((0, false)), EAST).unwrap();
        let edges: Vec<usize> = j.exits.iter().map(|e| e.edge).collect();
        assert_eq!(edges, vec![1, 3]);
    }

    /// Regression: a rider arriving against a one-way road (after an
    /// automatic U-turn on it) with no legal way on rides on against the
    /// one-way roads instead of finding no exit (another U-turn, back and
    /// forth for ever). With a legal way on, only that one counts.
    #[test]
    fn against_a_one_way_road_without_a_legal_exit_ride_on() {
        // A one-way chain west → centre → east: edge 0 (centre → west) only
        // towards the centre, edge 1 (centre → east) only away from it.
        let mut g = graph(
            &[[-200.0, 0.0], [200.0, 0.0], [0.0, 0.0]],
            &[(2, 0), (2, 1)],
        );
        g.edges[0].oneway = Oneway::Backward;
        g.edges[1].oneway = Oneway::Forward;
        let n = RoadNetwork::new(g.clone());
        // Along the one-way roads: on east.
        let along = n.exits(VertexId(2), Some((0, false)), EAST);
        assert_eq!(along.len(), 1);
        assert_eq!((along[0].edge, along[0].forward), (1, true));
        // Against edge 1 (arriving westwards): no legal exit, so on west
        // against edge 0, never straight back.
        let against = n.exits(VertexId(2), Some((1, false)), [-1.0, 0.0]);
        assert_eq!(against.len(), 1);
        assert_eq!((against[0].edge, against[0].forward), (0, true));
        // A legal way on (a two-way side road) wins over riding against.
        let mut g = graph(
            &[[-200.0, 0.0], [200.0, 0.0], [0.0, 200.0], [0.0, 0.0]],
            &[(3, 0), (3, 1), (3, 2)],
        );
        g.edges[0].oneway = Oneway::Backward;
        g.edges[1].oneway = Oneway::Forward;
        let n = RoadNetwork::new(g);
        let against = n.exits(VertexId(3), Some((1, false)), [-1.0, 0.0]);
        assert_eq!(against.len(), 1);
        assert_eq!(against[0].edge, 2);
    }

    #[test]
    fn default_exit_rules() {
        // Rule 1: the same road wins over a straighter side road. West and
        // north arms are one OSM way, bending left by 90° (beyond ±60°:
        // not the same-road rule) – make it 50° instead.
        let mut g = graph(
            &[
                [-200.0, 0.0],
                [200.0, 0.0],
                [128.6, -153.2], // 50° left
                [0.0, 200.0],
                [0.0, 0.0],
            ],
            &[(4, 0), (4, 1), (4, 2), (4, 3)],
        );
        g.edges[0].osm_way = 77;
        g.edges[2].osm_way = 77;
        let n = RoadNetwork::new(g.clone());
        let j = n.junction(VertexId(4), Some((0, false)), EAST).unwrap();
        assert_eq!(j.exits[j.default].edge, 2, "same road, 50° left");
        // By name instead of the way.
        let mut by_name = g.clone();
        by_name.edges[2].osm_way = 5;
        by_name.edges[0].name = Some("Landstrasse".into());
        by_name.edges[2].name = Some("Landstrasse".into());
        let n = RoadNetwork::new(by_name);
        let j = n.junction(VertexId(4), Some((0, false)), EAST).unwrap();
        assert_eq!(j.exits[j.default].edge, 2);
        // Rule 2: otherwise the straightest within ±30°.
        g.edges[2].osm_way = 5;
        let n = RoadNetwork::new(g.clone());
        let j = n.junction(VertexId(4), Some((0, false)), EAST).unwrap();
        assert_eq!(j.exits[j.default].edge, 1);
        // Rule 3: T-junction (no straight exit): the bigger road.
        let mut t = crossroads();
        t.edges.remove(1); // no east arm
        t.edges[1].class = RoadClass::Secondary; // north
        let n = RoadNetwork::new(t.clone());
        let j = n.junction(VertexId(4), Some((0, false)), EAST).unwrap();
        assert_eq!(j.exits.len(), 2);
        assert_eq!(n.edge(j.exits[j.default].edge).class, RoadClass::Secondary);
        // Rule 4: equal roads: right, or left with keep_left.
        t.edges[1].class = RoadClass::Residential;
        let mut n = RoadNetwork::new(t);
        let j = n.junction(VertexId(4), Some((0, false)), EAST).unwrap();
        assert_eq!(j.exits[j.default].class, TurnClass::Right);
        n.keep_left = true;
        let j = n.junction(VertexId(4), Some((0, false)), EAST).unwrap();
        assert_eq!(j.exits[j.default].class, TurnClass::Left);
        // Rule 5: never into a dead end while another exit exists, even
        // straight on.
        let mut d = crossroads();
        d.edges[1].dead_end_m = Some(200.0);
        let n = RoadNetwork::new(d);
        let j = n.junction(VertexId(4), Some((0, false)), EAST).unwrap();
        let east = j.exits.iter().find(|e| e.edge == 1).unwrap();
        assert!(east.dead_end);
        assert_ne!(j.exits[j.default].edge, 1);
        assert_eq!(j.exits[j.default].class, TurnClass::Right);
    }

    /// Spec 4.7.5 W3 (a), E5: an exit whose road leads only out of the
    /// built world (to the edge, through plain continuations) is marked
    /// "not built" and never the default while an exit stays in the built
    /// world – not even straight on, not even against a dead end; a
    /// closed road stays last (rule 7); a block's cut is no edge.
    #[test]
    fn exits_leading_out_of_the_built_world_are_never_the_default() {
        // The east arm (1) goes on 200 m to vertex 5 at the edge of the
        // built world.
        let mut g = crossroads();
        g.vertices.push([400.0, 10.0]);
        g.edges
            .push(graph(&g.vertices.clone(), &[(1, 5)]).edges[0].clone());
        g.edges[4].id = EdgeId(2000);
        g.boundary_vertices.insert(VertexId(5));
        let world = |g: &RoadGraph, frontier: &[u32]| {
            let mut n = crate::grid::part::WireNumbering::default();
            n.keyed = true;
            n.frontier.extend(frontier);
            RoadNetwork::new(g.clone()).with_wire_numbering(Some(std::sync::Arc::new(n)))
        };
        let n = world(&g, &[]);
        assert!(n.at_built_edge(VertexId(5)));
        let j = n.junction(VertexId(4), Some((0, false)), EAST).unwrap();
        let east = j.exits.iter().position(|e| e.edge == 1).unwrap();
        assert!(j.exits[east].not_built);
        assert_eq!(j.exits.iter().filter(|e| e.not_built).count(), 1);
        assert_ne!(j.default, east, "never straight out of the built world");
        // Against a dead end: the dead end (it stays in the built world).
        let mut d = g.clone();
        d.edges[2].dead_end_m = Some(200.0);
        d.edges[3].dead_end_m = Some(200.0);
        let n = world(&d, &[]);
        let j = n.junction(VertexId(4), Some((0, false)), EAST).unwrap();
        assert!(j.exits[j.default].dead_end && !j.exits[j.default].not_built);
        // Against roads closed for bikes: out of the built world before
        // closed (rule 7 stays first).
        let mut c = g.clone();
        c.edges[2].bike = crate::graph::BikeAccess::NoBicycles;
        c.edges[3].bike = crate::graph::BikeAccess::NoBicycles;
        let n = world(&c, &[]);
        let j = n.junction(VertexId(4), Some((0, false)), EAST).unwrap();
        assert_eq!(j.default, east);
        // A block's cut is not the edge; a package world has none.
        let n = world(&g, &[5]);
        assert!(!n.at_built_edge(VertexId(5)));
        let j = n.junction(VertexId(4), Some((0, false)), EAST).unwrap();
        assert!(j.exits.iter().all(|e| !e.not_built));
        let n = RoadNetwork::new(g);
        assert!(!n.at_built_edge(VertexId(5)));
    }

    /// Decision 2026-12-17 (spec 2.2.1): paths are rideable, but the
    /// default never leaves a road for a path – not straight on, not as
    /// the only same-named way, not where the road bends away – unless
    /// only paths (or dead-end roads) go on; on a path the usual rules.
    #[test]
    fn default_exit_prefers_the_road_over_a_path() {
        // West → junction; east arm (1) is a path straight on, north (2)
        // and south (3) are roads bending 90°.
        let mut g = crossroads();
        g.edges[1].class = RoadClass::Path;
        g.edges[1].osm_way = g.edges[0].osm_way;
        g.edges[2].class = RoadClass::Service;
        g.edges[3].class = RoadClass::Service;
        let n = RoadNetwork::new(g.clone());
        let j = n.junction(VertexId(4), Some((0, false)), EAST).unwrap();
        assert_ne!(n.edge(j.exits[j.default].edge).class, RoadClass::Path);
        assert_eq!(j.exits[j.default].class, TurnClass::Right);
        // Only paths go on: the straightest path.
        let mut p = g.clone();
        p.edges[2].class = RoadClass::Path;
        p.edges[3].class = RoadClass::Path;
        let n = RoadNetwork::new(p);
        let j = n.junction(VertexId(4), Some((0, false)), EAST).unwrap();
        assert_eq!(j.exits[j.default].edge, 1);
        // The roads end in dead ends: the path that goes on.
        let mut d = g.clone();
        d.edges[2].dead_end_m = Some(80.0);
        d.edges[3].dead_end_m = Some(80.0);
        let n = RoadNetwork::new(d);
        let j = n.junction(VertexId(4), Some((0, false)), EAST).unwrap();
        assert_eq!(j.exits[j.default].edge, 1);
        // Arriving on a path: straight on along it, even past roads.
        let mut a = g.clone();
        a.edges[0].class = RoadClass::Path;
        let n = RoadNetwork::new(a);
        let j = n.junction(VertexId(4), Some((0, false)), EAST).unwrap();
        assert_eq!(j.exits[j.default].edge, 1);
    }

    /// Decision 2026-12-17 (spec 2.2.1): a road closed for bikes is never
    /// the default exit while any other exit exists – not straight on, not
    /// as the same road, not against a dead end; a rider on a closed road
    /// (who steered into it) follows it.
    #[test]
    fn default_exit_never_takes_a_closed_road() {
        use crate::graph::BikeAccess;
        let mut g = crossroads();
        g.edges[1].bike = BikeAccess::NoBicycles; // east, straight on
        g.edges[1].osm_way = g.edges[0].osm_way; // and the same road
        let n = RoadNetwork::new(g.clone());
        let j = n.junction(VertexId(4), Some((0, false)), EAST).unwrap();
        let east = j.exits.iter().position(|e| e.edge == 1).unwrap();
        assert!(j.exits[east].closed);
        assert_ne!(j.default, east);
        // Rather a dead end than the closed road.
        let mut d = g.clone();
        d.edges[2].dead_end_m = Some(90.0);
        d.edges[3].dead_end_m = Some(90.0);
        let n = RoadNetwork::new(d.clone());
        let j = n.junction(VertexId(4), Some((0, false)), EAST).unwrap();
        assert_ne!(j.exits[j.default].edge, 1);
        // Only closed roads go on: the usual rules among them.
        let mut c = g.clone();
        c.edges[2].bike = BikeAccess::Dismount;
        c.edges[3].bike = BikeAccess::NoBicycles;
        let n = RoadNetwork::new(c);
        let j = n.junction(VertexId(4), Some((0, false)), EAST).unwrap();
        assert_eq!(j.exits[j.default].edge, 1);
        // Arriving on a closed road: it goes on along it.
        let mut a = g.clone();
        a.edges[0].bike = BikeAccess::NoBicycles;
        let n = RoadNetwork::new(a);
        let j = n.junction(VertexId(4), Some((0, false)), EAST).unwrap();
        assert_eq!(j.exits[j.default].edge, 1);
    }

    #[test]
    fn exit_icons_unpaved_and_steep() {
        let mut g = crossroads();
        g.edges[2].class = RoadClass::Track;
        // South arm climbs 10 m per 100 m.
        g.edges[3].profile = (0..=40).map(|i| f64::from(i) * 0.5).collect();
        let n = RoadNetwork::new(g);
        let j = n.junction(VertexId(4), Some((0, false)), EAST).unwrap();
        let by_edge = |e: usize| j.exits.iter().find(|x| x.edge == e).unwrap();
        assert!(by_edge(2).unpaved && !by_edge(2).steep);
        assert!(by_edge(3).steep && !by_edge(3).unpaved);
        assert!(!by_edge(1).steep);
    }

    #[test]
    fn nearest_point_and_random_starts() {
        let n = RoadNetwork::new(crossroads());
        let (e, s) = n.nearest([50.0, 3.0]).unwrap();
        assert_eq!(e, 1);
        assert!((s - 50.0).abs() < 1e-9);
        for seed in 0..20 {
            let (e, s, _) = n.random_start(seed).unwrap();
            assert!(e < 4 && s > 0.0 && s < 200.0);
        }
        let starts: std::collections::BTreeSet<usize> =
            (0..50).map(|s| n.random_start(s).unwrap().0).collect();
        assert!(starts.len() > 2, "{starts:?}");
    }

    /// A shared session's start (spec 6.1 *One start place*): a proper
    /// road of formation size, never a service road, the same for a seed,
    /// halfway along the edge; `start_near` takes the nearest road.
    #[test]
    fn shared_starts_are_on_proper_roads() {
        let mut g = graph(
            &[[0.0, 0.0], [400.0, 0.0], [0.0, 400.0], [-400.0, 0.0]],
            &[(0, 1), (0, 2), (0, 3)],
        );
        g.edges[0].class = RoadClass::Service;
        g.edges[1].class = RoadClass::Tertiary;
        g.edges[2].class = RoadClass::Tertiary;
        g.edges[2].oneway = Oneway::Forward;
        let n = RoadNetwork::new(g.clone());
        for seed in 0..20 {
            let (e, s, fwd) = n.shared_start(seed).unwrap();
            assert_eq!(e, 1, "the two-way tertiary road, not the service road");
            assert!((s - 200.0).abs() < 1e-9);
            assert_eq!(n.shared_start(seed), Some((e, s, fwd)));
        }
        // Only residential roads: one of them; nothing of the size: random.
        let mut res = g.clone();
        for e in &mut res.edges {
            e.class = RoadClass::Residential;
        }
        assert!(RoadNetwork::new(res).shared_start(3).is_some());
        let small = RoadNetwork::new(crossroads());
        assert_eq!(small.shared_start(5), small.random_start(5));
        let (e, s, fwd) = n.start_near([100.0, 3.0]).unwrap();
        assert_eq!((e, fwd), (0, true));
        assert!((s - 100.0).abs() < 1e-9);
    }

    /// The memory per resident tile (spec §14 Phase 10 B2): the dense
    /// geometry is made per edge when first asked for, the same as made
    /// at once; the nearest point is found without making every edge's
    /// and is the one the dense points give.
    #[test]
    fn edge_geometry_is_made_when_asked_for() {
        let g = crossroads();
        let n = RoadNetwork::new(g.clone());
        assert_eq!(n.geometry_made(), 0);
        let (e, s) = n.nearest([50.0, 3.0]).unwrap();
        assert!(n.geometry_made() < g.edges.len(), "{}", n.geometry_made());
        // (Within a reach that holds every road, too: only the nearest's.)
        let m = RoadNetwork::new(g.clone());
        let (e2, s2, d2, _) = m.nearest_within([50.0, 3.0], 5000.0).unwrap();
        assert!(
            (e2, s2) == (e, s) && (d2 - 3.0).abs() < 1e-9,
            "{e2} {s2} {d2}"
        );
        assert_eq!(m.geometry_made(), 1);
        assert_eq!(*n.geometry(2), EdgeGeometry::new(&g.edges[2]));
        // Brute force over every edge's dense points.
        let mut best = (f64::INFINITY, 0, 0.0);
        for (i, edge) in g.edges.iter().enumerate() {
            let geo = EdgeGeometry::new(edge);
            for (k, w) in geo.points.windows(2).enumerate() {
                let (a, b) = ([w[0][0], w[0][2]], [w[1][0], w[1][2]]);
                let ab = [b[0] - a[0], b[1] - a[1]];
                let len2 = ab[0] * ab[0] + ab[1] * ab[1];
                let t = (((50.0 - a[0]) * ab[0] + (3.0 - a[1]) * ab[1]) / len2).clamp(0.0, 1.0);
                let d2 = (a[0] + ab[0] * t - 50.0).powi(2) + (a[1] + ab[1] * t - 3.0).powi(2);
                if d2 < best.0 {
                    let s = geo.cumulative[k] + (geo.cumulative[k + 1] - geo.cumulative[k]) * t;
                    best = (d2, i, s);
                }
            }
        }
        assert_eq!((e, s), (best.1, best.2));
        // The graph is shared with whoever passed it in.
        let shared = std::sync::Arc::new(g);
        let n = RoadNetwork::new(shared.clone());
        assert!(std::ptr::eq(n.graph(), &*shared));
    }
}
