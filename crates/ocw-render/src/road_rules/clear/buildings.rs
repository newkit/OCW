//! The buildings in the roads' clear profiles one by one (report only, spec
//! 4.8.13; `world-builder buildings-on-roads`): which case of the rule each
//! falls under, and by how much. Nothing here changes what is built or
//! drawn.
//!
//! A building is **found** as `clear.building` finds it: its near mesh as
//! both apps draw it, swept against the drawn surfaces. How far it stands in
//! is then measured in plan, from its footprint:
//!
//! - **on a strip**, at a station every [`STATION_M`] along the road's edge,
//!   across the drawn carriageway in samples of [`ACROSS_M`]: what the
//!   footprints cover there – this building's alone, and every building's
//!   together – and the widest piece left free. Narrowing the road beside
//!   the house leaves that piece; it is enough from [`MIN_LEFT_M`];
//! - **on a junction surface or a place**: nothing is narrowed, the
//!   building is cut back;
//! - **the cut** on a grid of [`STEP_M`]: the footprint's cells on a road
//!   surface, once with every road whole ([`Found::whole`]), once with the
//!   strips narrowed to [`MIN_LEFT_M`] first ([`Found::narrowed`]) and once
//!   with a lane ([`LANE_M`]) kept on roads with cars ([`Found::lane`]).
//!
//! A junction surface belongs to a bridge or tunnel where the road nearest
//! to the spot is one: a house over a junction under the ground is not cut
//! for it.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Mutex;

use bevy::math::{Vec2, Vec3};
use ocw_world::WorldPackage;
use ocw_world::buildings::{Building, BuildingKind, BuildingUse};
use ocw_world::graph::{Edge, Oneway, RoadClass, RoadGraph};
use ocw_world::junction::ledge::{LANE_M, keep_m};
use ocw_world::package::TileKey;
use ocw_world::passages::headroom_m;
use ocw_world::riding_line::{EDGE_MARGIN_M, RoadLayout};
use ocw_world::traffic::{Vehicle, drives_left};

use super::super::{Ctx, Near, STEP_M, Tagged, Who};
use super::{FOOT_M, Hit, Profile, places, tunnel_roads};
use crate::houses::TileSpecs;
use crate::junction_mesh::PackageJunctions;
use crate::package::TileGround;

/// The least carriageway the rule leaves beside a house (m).
pub const MIN_LEFT_M: f64 = 1.0;
/// Stations along a road (m).
pub const STATION_M: f64 = 0.5;
/// Samples across a road (m).
pub const ACROSS_M: f64 = 0.1;
/// A strip counts from this far in, as the sweep's margin (m).
const IN_M: f64 = super::super::WALL_INSIDE_M as f64;
/// A post stands this far outside the carriageway (m).
const POST_M: f64 = 0.4;
/// Almost nothing is left of a building: less than this (m²) after losing
/// at least half …
pub const GONE_M2: f64 = 4.0;
/// … or less than this share of its footprint.
pub const GONE_SHARE: f64 = 0.25;

/// A part of a building that fills its footprint between two heights.
struct Piece {
    ring: Vec<[f32; 2]>,
    holes: Vec<Vec<[f32; 2]>>,
    lo: f64,
    hi: f64,
}

/// Even-odd.
fn in_ring(r: &[[f32; 2]], p: [f64; 2]) -> bool {
    let mut on = false;
    for (i, a) in r.iter().enumerate() {
        let b = r[(i + 1) % r.len()];
        let (a, b) = (a.map(f64::from), b.map(f64::from));
        if (a[1] > p[1]) != (b[1] > p[1])
            && p[0] < a[0] + (b[0] - a[0]) * (p[1] - a[1]) / (b[1] - a[1])
        {
            on = !on;
        }
    }
    on
}

impl Piece {
    fn of(b: &Building) -> Self {
        // A canopy counts from the ground: what is not a real canopy over
        // the road is a building like any other.
        let up = b
            .tags
            .min_height_m
            .filter(|h| *h > 0.0 && b.tags.building_use != Some(BuildingUse::Canopy))
            .map_or(0.0, |h| f64::from(h + crate::house_style::SINK_M));
        Self {
            ring: b.outline.clone(),
            holes: b.holes.clone(),
            lo: f64::from(b.base_y) + up,
            hi: f64::from(b.eave_y),
        }
    }

    fn covers(&self, p: [f64; 2]) -> bool {
        in_ring(&self.ring, p) && !self.holes.iter().any(|h| in_ring(h, p))
    }

    /// Whether it fills some of a profile over a road at `h`.
    fn reaches(&self, h: f64, headroom: f64) -> bool {
        self.lo < h + headroom && self.hi > h + f64::from(FOOT_M)
    }
}

/// A building's pieces with their box.
struct Solid {
    pieces: Vec<Piece>,
    lo: [f64; 2],
    hi: [f64; 2],
}

impl Solid {
    fn of(b: &Building) -> Self {
        let mut pieces: Vec<Piece> = b.parts.list.iter().map(Piece::of).collect();
        if !b.parts.cover || pieces.is_empty() {
            pieces.push(Piece::of(b));
        }
        let (mut lo, mut hi) = ([f64::MAX; 2], [f64::MIN; 2]);
        for q in pieces.iter().flat_map(|p| &p.ring) {
            for k in 0..2 {
                lo[k] = lo[k].min(f64::from(q[k]));
                hi[k] = hi[k].max(f64::from(q[k]));
            }
        }
        Self { pieces, lo, hi }
    }

    fn at(&self, p: [f64; 2], h: f64, headroom: f64) -> bool {
        (0..2).all(|k| self.lo[k] <= p[k] && p[k] <= self.hi[k])
            && self
                .pieces
                .iter()
                .any(|q| q.reaches(h, headroom) && q.covers(p))
    }
}

/// Every building and road of a world by place.
struct Town {
    all: Vec<Solid>,
    cells: HashMap<(i32, i32), Vec<u32>>,
    /// The edges whose own width can lie in a cell.
    roads: HashMap<(i32, i32), Vec<u32>>,
}

const TOWN_CELL_M: f64 = 16.0;

fn town_cell(v: f64) -> i32 {
    (v / TOWN_CELL_M).floor() as i32
}

impl Town {
    fn new(pkg: &WorldPackage, g: &RoadGraph) -> Self {
        let mut t = Self {
            all: Vec::new(),
            cells: HashMap::new(),
            roads: HashMap::new(),
        };
        for (i, e) in g.edges.iter().enumerate() {
            let half = 0.5 * e.width_m;
            for w in e.points.windows(2) {
                let lo = [0, 1].map(|k| town_cell(w[0][k].min(w[1][k]) - half));
                let hi = [0, 1].map(|k| town_cell(w[0][k].max(w[1][k]) + half));
                for x in lo[0]..=hi[0] {
                    for z in lo[1]..=hi[1] {
                        let l = t.roads.entry((x, z)).or_default();
                        if l.last() != Some(&(i as u32)) {
                            l.push(i as u32);
                        }
                    }
                }
            }
        }
        for list in pkg.buildings.iter().flat_map(|b| b.values()) {
            for b in list {
                let s = Solid::of(b);
                let id = t.all.len() as u32;
                for x in town_cell(s.lo[0])..=town_cell(s.hi[0]) {
                    for z in town_cell(s.lo[1])..=town_cell(s.hi[1]) {
                        t.cells.entry((x, z)).or_default().push(id);
                    }
                }
                t.all.push(s);
            }
        }
        t
    }

    /// The edges that can come into a box.
    fn roads_in(&self, lo: [f64; 2], hi: [f64; 2]) -> BTreeSet<u32> {
        (town_cell(lo[0])..=town_cell(hi[0]))
            .flat_map(|x| (town_cell(lo[1])..=town_cell(hi[1])).map(move |z| (x, z)))
            .filter_map(|c| self.roads.get(&c))
            .flatten()
            .copied()
            .collect()
    }

    fn at(&self, p: [f64; 2], h: f64, headroom: f64) -> bool {
        self.cells
            .get(&(town_cell(p[0]), town_cell(p[1])))
            .is_some_and(|l| l.iter().any(|i| self.all[*i as usize].at(p, h, headroom)))
    }
}

/// A building beside or on one road's strip.
#[derive(Debug, Clone)]
pub struct OnStrip {
    pub edge: u32,
    /// The stations it stands on (by [`STATION_M`] along the edge).
    pub stations: Vec<u32>,
    /// The most the road is narrowed for this building alone (m).
    pub narrow_m: f64,
    /// The least carriageway left with this building alone (m) …
    pub alone_m: f64,
    /// … and with every building of the stretch (m).
    pub left_m: f64,
    /// Whether another building takes room at one of its stations …
    pub both: bool,
    /// … and stands on the other side of the road there.
    pub opposite: bool,
    /// The sides ([left, right]) it stands on.
    pub sides: [bool; 2],
    /// The nearest it comes to the centre line (m; 0: it covers it): a road
    /// of twice this width is clear of it.
    pub half_free_m: f64,
    /// The drawn width there (m).
    pub width_m: f64,
    /// What the road's lanes need (m; [`keep_m`]).
    pub lanes_m: f64,
    /// Whether cars drive here.
    pub cars: bool,
    /// Whether it is open in both directions.
    pub two_way: bool,
    /// Whether a rider's line runs through a building today, and how far a
    /// line has to move to stay [`EDGE_MARGIN_M`] inside what is left (m).
    pub line_blocked: bool,
    pub line_shift_m: f64,
    /// Whether it reaches past the carriageway [left, right] at one of its
    /// stations: room for a post.
    pub past: [bool; 2],
}

/// What a cut takes off a footprint.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Cut {
    pub removed_m2: f64,
    pub left_m2: f64,
    /// How far a wall moves back at most (m; 0: nothing is left).
    pub depth_m: f64,
    /// The pieces left of at least 1 m².
    pub pieces: usize,
}

impl Cut {
    /// Almost nothing is left: the building would be left out.
    pub fn gone(&self) -> bool {
        self.removed_m2 > 0.0
            && ((self.left_m2 < GONE_M2 && self.removed_m2 >= self.left_m2)
                || self.left_m2 < GONE_SHARE * (self.left_m2 + self.removed_m2))
    }
}

/// One building found in a clear profile.
#[derive(Debug, Clone)]
pub struct Found {
    pub tile: TileKey,
    /// Its index in the tile's buildings.
    pub index: usize,
    pub kind: BuildingKind,
    pub building_use: Option<BuildingUse>,
    pub at: [f64; 3],
    /// The middle of its box, its footprint (m²) and longer side (m).
    pub mid: [f64; 2],
    pub area_m2: f64,
    pub long_m: f64,
    /// The road under its mesh (m²) and how low it begins (m).
    pub hit_m2: f64,
    pub up_m: f64,
    /// Its height over the road it stands on (m).
    pub height_m: f64,
    pub strips: Vec<OnStrip>,
    /// Stands on a junction surface or a place.
    pub junction: Option<Who>,
    /// The footprint on such surfaces (m²), and how much of that lies on
    /// the filling between the roads: beyond every road's own width.
    pub square_m2: f64,
    pub fill_m2: f64,
    /// The bridges' and tunnels' edges whose profile it stands in.
    pub structures: Vec<u32>,
    /// The edges whose centre line runs through the footprint, and how far
    /// (m).
    pub through: Vec<(u32, f64)>,
    /// The cut to the edge of the whole roads …
    pub whole: Cut,
    /// … with the strips narrowed to [`MIN_LEFT_M`] first …
    pub narrowed: Cut,
    /// … and with roads with cars keeping one lane ([`LANE_M`]), the others
    /// [`MIN_LEFT_M`].
    pub lane: Cut,
}

/// The cases of the rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Case {
    /// Only in a bridge's or tunnel's profile (4.8.6 stages 4 and 7).
    Structure,
    /// OSM shows it over the road (a canopy, a passage, a raised building).
    Over,
    /// On a junction surface or a place: cut back.
    Junction,
    /// Not 1 m left beside it: cut back.
    CutBack,
    /// Clear once the road is narrowed beside it.
    Narrow,
    /// Its walls stand beside the road; only a doorstep, a balcony, a roof's
    /// edge or a post reaches in.
    Edge,
    /// OSM has it under the ground: not cut, it must not be drawn above it.
    /// Its tags say so, [`Found::case`] does not know.
    Underground,
}

impl Case {
    pub const ALL: [Case; 7] = [
        Case::Narrow,
        Case::CutBack,
        Case::Junction,
        Case::Over,
        Case::Edge,
        Case::Structure,
        Case::Underground,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Case::Structure => "structure",
            Case::Over => "over",
            Case::Junction => "junction",
            Case::CutBack => "cut_back",
            Case::Narrow => "narrow",
            Case::Edge => "edge_only",
            Case::Underground => "underground",
        }
    }
}

impl Found {
    /// The least carriageway left on its strips (m).
    pub fn left_m(&self) -> f64 {
        self.strips
            .iter()
            .map(|s| s.left_m)
            .fold(f64::MAX, f64::min)
    }

    /// Which case it is; `over`: OSM shows it over the road.
    pub fn case(&self, over: bool) -> Case {
        let beside = self.junction.is_none() && self.strips.is_empty();
        if beside && !self.structures.is_empty() {
            Case::Structure
        } else if over {
            Case::Over
        } else if self.junction.is_some() {
            Case::Junction
        } else if beside {
            Case::Edge
        } else if self.left_m() + 1e-6 < MIN_LEFT_M {
            Case::CutBack
        } else {
            Case::Narrow
        }
    }
}

/// The widest free piece of `taken`, as sample indices [from, to).
fn widest(taken: &[bool]) -> (usize, usize) {
    let (mut best, mut from) = ((0, 0), 0);
    for i in 0..=taken.len() {
        if i == taken.len() || taken[i] {
            if i - from > best.1 - best.0 {
                best = (from, i);
            }
            from = i + 1;
        }
    }
    best
}

/// The stations of an edge that can lie in a box: (index, point, direction).
fn stations(e: &Edge, lo: [f64; 2], hi: [f64; 2], reach: f64) -> Vec<(u32, [f64; 2], [f64; 2])> {
    let mut out = Vec::new();
    let (mut cum, mut next) = (0.0, 0u32);
    for w in e.points.windows(2) {
        let d = [w[1][0] - w[0][0], w[1][1] - w[0][1]];
        let len = d[0].hypot(d[1]);
        let near = (0..2).all(|k| {
            w[0][k].min(w[1][k]) - reach <= hi[k] && w[0][k].max(w[1][k]) + reach >= lo[k]
        });
        while f64::from(next) * STATION_M <= cum + len {
            if near && len > 1e-9 {
                let t = (f64::from(next) * STATION_M - cum).max(0.0);
                let u = d.map(|v| v / len);
                out.push((next, [w[0][0] + u[0] * t, w[0][1] + u[1] * t], u));
            }
            next += 1;
        }
        cum += len;
    }
    out
}

/// The lane kept at each station where less is left: the station's place,
/// direction, the lane's middle and half its width.
type Lanes = Vec<([f64; 2], [f64; 2], f64, f64)>;

/// What the measure reads.
struct World<'a> {
    pkg: &'a WorldPackage,
    g: &'a RoadGraph,
    pj: Option<&'a PackageJunctions>,
    town: &'a Town,
    keep_left: bool,
    /// Ways through a building: streets, not tunnels.
    passages: &'a HashSet<i64>,
}

impl World<'_> {
    /// Whether an edge is a tunnel's road.
    fn tunnel(&self, e: u32) -> bool {
        let e = &self.g.edges[e as usize];
        e.tunnel && !self.passages.contains(&e.osm_way)
    }

    /// Whether an edge is a bridge's or tunnel's road.
    fn structure(&self, e: u32) -> bool {
        self.g.edges[e as usize].bridge || self.tunnel(e)
    }

    fn span(&self, ei: usize, s: f64) -> [f64; 2] {
        self.pj.map_or([0.5 * self.g.edges[ei].width_m; 2], |pj| {
            pj.set.edge_span(self.g, ei, s)
        })
    }

    fn cars(&self, e: &Edge) -> bool {
        match self.pkg.traffic.as_ref().and_then(|t| t.get(e.id)) {
            Some(r) => r.access.allows(Vehicle::Car),
            None => !matches!(
                e.class,
                RoadClass::Track | RoadClass::Cycleway | RoadClass::Path
            ),
        }
    }

    /// The riders' lines across an edge whose drawn span is `span`.
    fn lines(&self, e: &Edge, [l, r]: [f64; 2]) -> Vec<f64> {
        let half = 0.5 * e.width_m;
        let mut on = RoadLayout::of_edge(e, self.keep_left);
        on.cut_m = [half - l, half - r];
        let there = on.line();
        on.cut_m = [half - r, half - l];
        let back = -on.line();
        match e.oneway {
            Oneway::No => vec![there, back],
            Oneway::Forward => vec![there],
            Oneway::Backward => vec![back],
        }
    }

    /// A building on the strips of edge `ei`, with the lanes to keep: of
    /// [`MIN_LEFT_M`], and with a whole lane for cars.
    fn strip(&self, p: &Profile<'_>, own: &Solid, ei: usize) -> Option<(OnStrip, [Lanes; 2])> {
        let e = &self.g.edges[ei];
        let head = headroom_m(e.class);
        let mut lanes = [Lanes::new(), Lanes::new()];
        let mut o = OnStrip {
            edge: ei as u32,
            stations: Vec::new(),
            narrow_m: 0.0,
            alone_m: f64::MAX,
            left_m: f64::MAX,
            both: false,
            opposite: false,
            sides: [false; 2],
            half_free_m: f64::MAX,
            width_m: 0.0,
            lanes_m: keep_m(e),
            cars: self.cars(e),
            two_way: e.oneway == Oneway::No,
            line_blocked: false,
            line_shift_m: 0.0,
            past: [false; 2],
        };
        for (i, c, d) in stations(e, own.lo, own.hi, 0.5 * e.width_m + 1.0) {
            let [l, r] = self.span(ei, f64::from(i) * STATION_M);
            let n = ((l + r) / ACROSS_M).round().max(1.0) as usize;
            let w = (l + r) / n as f64;
            let side = |k: usize| -l + (k as f64 + 0.5) * w;
            let at = |x: f64| [c[0] - d[1] * x, c[1] + d[0] * x];
            // The strip as drawn here: past a mouth the junction surface is.
            let height = |x: f64| {
                let q = at(x);
                let mut h = None;
                p.each_at(Vec2::new(q[0] as f32, q[1] as f32), |t, y| {
                    if t.who.edge() == Some(ei) {
                        h = Some(f64::from(y));
                    }
                });
                h
            };
            let mut y = None;
            let mine: Vec<bool> = (0..n)
                .map(|k| {
                    let x = side(k);
                    if !own.pieces.iter().any(|q| q.covers(at(x))) {
                        return false;
                    }
                    let Some(h) = height(x) else { return false };
                    y = Some(h);
                    own.at(at(x), h, head)
                })
                .collect();
            let Some(h) = y.filter(|_| mine.contains(&true)) else {
                continue;
            };
            let all: Vec<bool> = (0..n)
                .map(|k| mine[k] || self.town.at(at(side(k)), h, head))
                .collect();
            let (a, b) = (widest(&mine), widest(&all));
            let (alone, left) = ((a.1 - a.0) as f64 * w, (b.1 - b.0) as f64 * w);
            o.stations.push(i);
            o.narrow_m = o.narrow_m.max(l + r - alone);
            o.alone_m = o.alone_m.min(alone);
            o.left_m = o.left_m.min(left);
            if left + 0.5 * ACROSS_M < alone {
                o.both = true;
                // Which side of the road it is on, and one beyond the middle.
                let on: f64 = (0..n).filter(|k| mine[*k]).map(side).sum();
                o.opposite |= (0..n).any(|k| all[k] && !mine[k] && side(k) * on < 0.0);
            }
            o.width_m = o.width_m.max(l + r);
            for (k, _) in mine.iter().enumerate().filter(|(_, m)| **m) {
                let x = side(k);
                o.sides[usize::from(x > 0.0)] = true;
                o.half_free_m = o.half_free_m.min((x.abs() - 0.5 * w).max(0.0));
            }
            for (k, x) in [-(l + POST_M), r + POST_M].into_iter().enumerate() {
                o.past[k] |= own.pieces.iter().any(|q| q.covers(at(x)));
            }
            // The riders: where their lines are, and where they fit.
            let (from, to) = (-l + b.0 as f64 * w, -l + b.1 as f64 * w);
            for x in self.lines(e, [l, r]) {
                let k = (((x + l) / w).max(0.0) as usize).min(n - 1);
                o.line_blocked |= all[k];
                let (lo, hi) = (from + EDGE_MARGIN_M, to - EDGE_MARGIN_M);
                let fit = if lo < hi {
                    x.clamp(lo, hi)
                } else {
                    0.5 * (from + to)
                };
                if left > 0.0 {
                    o.line_shift_m = o.line_shift_m.max((fit - x).abs());
                }
            }
            let car_lane = if o.cars { LANE_M } else { MIN_LEFT_M };
            for (keep, out) in [MIN_LEFT_M, car_lane].into_iter().zip(&mut lanes) {
                if left + 1e-6 < keep.min(l + r) {
                    let half = 0.5 * keep.min(l + r);
                    let mid = if left > 0.0 { 0.5 * (from + to) } else { 0.0 };
                    out.push((c, d, mid.max(half - l).min(r - half), half));
                }
            }
        }
        (!o.stations.is_empty()).then_some((o, lanes))
    }

    /// How far the centre lines of `edges` run through a building (m).
    fn through(&self, own: &Solid, edges: &BTreeSet<u32>) -> Vec<(u32, f64)> {
        let mut out = Vec::new();
        for &ei in edges {
            let e = &self.g.edges[ei as usize];
            let head = headroom_m(e.class);
            let n = stations(e, own.lo, own.hi, 0.0)
                .into_iter()
                .filter(|(i, c, _)| {
                    let h = e.height_at(f64::from(*i) * STATION_M).unwrap_or(0.0);
                    own.at(*c, h, head)
                })
                .count();
            if n > 0 {
                out.push((ei, n as f64 * STATION_M));
            }
        }
        out
    }
}

/// What lies under a building's footprint, on a grid.
struct Grid {
    from: [i32; 2],
    size: [usize; 2],
    /// The footprint's cells.
    own: Vec<bool>,
    /// The road there: the junction surfaces' and the strips' alone.
    road: Vec<Option<Who>>,
}

/// The grid goes on this far round the footprint (m).
const GRID_ROUND_M: f64 = 1.0;

impl Grid {
    fn point(&self, i: usize) -> [f64; 2] {
        let (x, z) = (i % self.size[0], i / self.size[0]);
        [
            f64::from(self.from[0] + x as i32) * f64::from(STEP_M),
            f64::from(self.from[1] + z as i32) * f64::from(STEP_M),
        ]
    }

    /// `skip(surface, place)`: a bridge's or tunnel's road, not cut here.
    fn new(p: &Profile<'_>, own: &Solid, skip: &dyn Fn(Who, [f64; 2]) -> bool) -> Self {
        let c = |v: f64| (v / f64::from(STEP_M)).floor() as i32;
        let from = own.lo.map(|v| c(v - GRID_ROUND_M));
        let to = own.hi.map(|v| c(v + GRID_ROUND_M) + 1);
        let size = [0, 1].map(|k| (to[k] - from[k]).max(1) as usize);
        let mut out = Self {
            from,
            size,
            own: Vec::new(),
            road: Vec::new(),
        };
        for i in 0..size[0] * size[1] {
            let q = out.point(i);
            out.own.push(own.pieces.iter().any(|x| x.covers(q)));
            let mut on = None;
            p.each_at(Vec2::new(q[0] as f32, q[1] as f32), |t, h| {
                let head = f64::from(p.headroom(t.who));
                let h = f64::from(h);
                if own.pieces.iter().any(|x| x.reaches(h, head))
                    && (on.is_none() || t.who.edge().is_none())
                    && !skip(t.who, q)
                {
                    on = Some(t.who);
                }
            });
            out.road.push(on);
        }
        out
    }

    /// The neighbours of a cell inside the grid.
    fn beside(&self, i: usize) -> impl Iterator<Item = Option<usize>> {
        let (w, h) = (self.size[0], self.size[1]);
        let (x, z) = (i % w, i / w);
        [
            (x > 0).then(|| i - 1),
            (x + 1 < w).then(|| i + 1),
            (z > 0).then(|| i - w),
            (z + 1 < h).then(|| i + w),
        ]
        .into_iter()
    }

    /// How far each cell lies from the nearest one of `to` (m, by steps over
    /// the grid with diagonals; none: farther than the grid is wide).
    fn far_from(&self, to: impl Iterator<Item = bool>) -> Vec<f64> {
        let (w, h) = (self.size[0] as i32, self.size[1] as i32);
        let far = f64::from(w + h);
        let mut d: Vec<f64> = to.map(|t| if t { 0.0 } else { far }).collect();
        let diag = std::f64::consts::SQRT_2;
        let mut pass = |i: i32, near: [(i32, i32, f64); 4]| {
            let (x, z) = (i % w, i / w);
            let mut v = d[i as usize];
            for (dx, dz, l) in near {
                let (x, z) = (x + dx, z + dz);
                let o = if (0..w).contains(&x) && (0..h).contains(&z) {
                    d[(z * w + x) as usize]
                } else {
                    far
                };
                v = v.min(o + l);
            }
            d[i as usize] = v;
        };
        for i in 0..w * h {
            pass(
                i,
                [(-1, 0, 1.0), (0, -1, 1.0), (-1, -1, diag), (1, -1, diag)],
            );
        }
        for i in (0..w * h).rev() {
            pass(i, [(1, 0, 1.0), (0, 1, 1.0), (1, 1, diag), (-1, 1, diag)]);
        }
        d.iter().map(|v| v * f64::from(STEP_M)).collect()
    }

    /// The footprint less the road cells `gone`.
    fn cut(&self, gone: &[bool]) -> Cut {
        let m2 = f64::from(STEP_M * STEP_M);
        let depth = self.far_from(self.own.iter().zip(gone).map(|(own, g)| *own && !g));
        let mut c = Cut::default();
        let mut left: Vec<bool> = Vec::with_capacity(gone.len());
        for (i, own) in self.own.iter().enumerate() {
            let cut = *own && gone[i];
            if cut {
                c.removed_m2 += m2;
                c.depth_m = c.depth_m.max(depth[i]);
            }
            left.push(*own && !cut);
        }
        if !left.contains(&true) {
            c.depth_m = 0.0;
        }
        for i in 0..left.len() {
            if !left[i] {
                continue;
            }
            left[i] = false;
            let (mut open, mut n) = (vec![i], 0usize);
            while let Some(k) = open.pop() {
                n += 1;
                for o in self.beside(k).flatten() {
                    if std::mem::take(&mut left[o]) {
                        open.push(o);
                    }
                }
            }
            c.left_m2 += n as f64 * m2;
            c.pieces += usize::from(n as f64 * m2 >= 1.0);
        }
        c
    }
}

/// Whether `q` lies on the lane kept at the station nearest to it.
fn on_lane(lanes: &Lanes, q: [f64; 2]) -> bool {
    lanes.iter().any(|(c, d, mid, half)| {
        let v = [q[0] - c[0], q[1] - c[1]];
        let along = (v[0] * d[0] + v[1] * d[1]).abs();
        let off = (v[1] * d[0] - v[0] * d[1] - mid).abs();
        along <= 0.5 * STATION_M + 0.05 && off <= *half
    })
}

/// The longer side of a footprint's smallest box along one of its walls.
fn long_side(ring: &[[f32; 2]]) -> f64 {
    let mut best = (f64::MAX, 0.0);
    for (i, a) in ring.iter().enumerate() {
        let b = ring[(i + 1) % ring.len()];
        let d = (Vec2::from(b) - Vec2::from(*a)).normalize_or_zero();
        if d == Vec2::ZERO {
            continue;
        }
        let ext = |u: Vec2| {
            let (lo, hi) = ring.iter().fold((f32::MAX, f32::MIN), |(lo, hi), p| {
                let v = Vec2::from(*p).dot(u);
                (lo.min(v), hi.max(v))
            });
            f64::from(hi - lo)
        };
        let (x, z) = (ext(d), ext(d.perp()));
        if x * z < best.0 {
            best = (x * z, x.max(z));
        }
    }
    best.1
}

/// What [`measure_buildings`] found.
#[derive(Debug, Default)]
pub struct Report {
    pub found: Vec<Found>,
    /// The places as `clear.building` counts them, and their m².
    pub places: usize,
    pub m2: f64,
    /// Buildings of the world.
    pub buildings: usize,
    /// Kilometres of road.
    pub km: f64,
}

/// Every building in a clear profile of `pkg`'s ways. `passages`: the OSM
/// ways that lead through a building (`tunnel=building_passage`): their
/// roads are streets, not tunnels.
pub fn measure_buildings(pkg: &WorldPackage, passages: &HashSet<i64>) -> Report {
    let Some(g) = pkg.graph.as_deref() else {
        return Report::default();
    };
    let town = Town::new(pkg, g);
    let sum = Mutex::new(Report::default());
    let r = super::super::measure_with(pkg, None, &|c, pj, _| {
        let w = World {
            pkg,
            g,
            pj,
            town: &town,
            keep_left: drives_left(pkg),
            passages,
        };
        let one = tile(&w, c);
        let mut s = sum.lock().unwrap_or_else(|e| e.into_inner());
        s.found.extend(one.found);
        s.places += one.places;
        s.m2 += one.m2;
        s.buildings += one.buildings;
    });
    let mut out = sum.into_inner().unwrap_or_else(|e| e.into_inner());
    out.found.sort_by_key(|f| (f.tile.z, f.tile.x, f.index));
    out.km = r.km;
    out
}

/// The distance from `q` to an edge's centre line (m).
fn off_edge(e: &Edge, q: [f64; 2]) -> f64 {
    e.points
        .windows(2)
        .map(|s| ocw_world::obstacles::segment_distance(q, s[0], s[1]))
        .fold(f64::MAX, f64::min)
}

/// The edge of `of` whose centre line lies nearest to `q`.
fn nearest(g: &RoadGraph, of: &BTreeSet<u32>, q: [f64; 2]) -> Option<u32> {
    let far = |e: u32| off_edge(&g.edges[e as usize], q);
    of.iter()
        .copied()
        .min_by(|a, b| far(*a).total_cmp(&far(*b)))
}

fn tile(w: &World<'_>, c: &Ctx<'_>) -> Report {
    let (pkg, g, key) = (w.pkg, w.g, c.key);
    let mut out = Report::default();
    let (Some(list), Some(t)) = (
        pkg.buildings.as_ref().and_then(|b| b.get(&key)),
        pkg.tiles.get(&key),
    ) else {
        return out;
    };
    out.buildings = list.len();
    let edges = w.pj.map_or(&[][..], |pj| pj.passages.edges(key));
    let roads: Tagged = tunnel_roads(g, edges);
    let mut near = Near(c.near.0.clone());
    near.0.push(&roads);
    let p = Profile::new(&near, Some(g));
    let terrain = crate::package::drawn_terrain(pkg, key, t, None, w.pj);
    let ground = TileGround::new(pkg, key, Some(&terrain));
    let roofs: Vec<_> = (0..list.len()).map(|i| pkg.look.roof(key, i)).collect();
    let look = crate::house_style::HouseLook::default();
    let mut specs = crate::package::tile_house_specs(pkg, key, list, &roofs, &look, &ground);
    let o = key.origin(f64::from(pkg.tile_size_m)).map(|v| v as f32);
    // The roads of the junction surfaces with a bridge or tunnel among them.
    let mut mixed: HashMap<Who, BTreeSet<u32>> = HashMap::new();
    for t in &near.0 {
        let arms = t.arms.iter().map(|(v, l)| (Who::Patch(*v), l));
        for (who, l) in arms.chain(t.places.iter().map(|(v, l)| (Who::Place(*v), l))) {
            if l.iter().any(|e| w.structure(*e as u32)) {
                mixed
                    .entry(who)
                    .or_default()
                    .extend(l.iter().map(|e| *e as u32));
            }
        }
    }
    // The bridge's or tunnel's road a surface belongs to at a place.
    let structure = |who: Who, q: [f64; 2]| -> Option<u32> {
        match who {
            Who::Edge(e) => Some(e),
            _ => nearest(g, mixed.get(&who)?, q),
        }
        .filter(|e| w.structure(*e))
    };
    let mut seen: HashSet<(i32, i32)> = HashSet::new();
    let mut hits_all: Vec<Hit> = Vec::new();
    for (i, b) in list.iter().enumerate() {
        let own = Solid::of(b);
        let v = |q: [f64; 2], y: f64, r: f32| Vec3::new(q[0] as f32 + r, y as f32, q[1] as f32 + r);
        // A roof's edge or a balcony reaches past the footprint.
        if !p.any_in(
            v(own.lo, f64::from(b.base_y), -2.0),
            v(own.hi, f64::from(specs.top(i)), 2.0),
        ) {
            continue;
        }
        let one = TileSpecs {
            specs: vec![specs.specs[i]],
            parts: vec![std::mem::take(&mut specs.parts[i])],
            sites: vec![specs.sites[i].take()],
            part_sites: vec![std::mem::take(&mut specs.part_sites[i])],
        };
        let mesh =
            crate::houses::tile_houses(std::slice::from_ref(b), &one, o, pkg.tile_size_m).near;
        let mut hits = Vec::new();
        for m in &mesh {
            p.mesh(&m.mesh, Vec3::from(m.origin), FOOT_M, &mut hits);
        }
        let Some(low) = hits.iter().min_by(|a, b| a.up.total_cmp(&b.up)) else {
            continue;
        };
        let (at, up_m) = (low.at, f64::from(low.up));
        let road_y = f64::from(low.at.y - low.up);
        let (mut on, mut structures) = (BTreeSet::new(), BTreeSet::new());
        for h in &hits {
            match structure(h.on, [f64::from(h.at.x), f64::from(h.at.z)]) {
                Some(e) => structures.insert(e),
                None => on.insert(h.on),
            };
        }

        let grid = Grid::new(&p, &own, &|who, q| structure(who, q).is_some());
        let roads: Vec<bool> = grid.road.iter().map(Option::is_some).collect();
        // It stands on a junction surface where its mesh was found on one,
        // or where the footprint reaches as far onto one as the sweep's
        // margin – but only with a part of the footprint: a roof's edge or
        // a doorstep over it is nothing to cut.
        let squares: Vec<bool> = grid
            .road
            .iter()
            .map(|r| r.is_some_and(|r| r.edge().is_none()))
            .collect();
        let square = |who: &Who| who.edge().is_none();
        let any = (0..squares.len()).any(|k| grid.own[k] && squares[k]);
        let found = on.iter().copied().find(square).or_else(|| {
            let deep = grid.far_from(squares.iter().map(|s| !s));
            (0..deep.len())
                .find(|&k| grid.own[k] && squares[k] && deep[k] > IN_M)
                .and_then(|k| grid.road[k])
        });
        let junction = found.filter(|_| any);
        let under: BTreeSet<u32> = (0..roads.len())
            .filter(|&k| grid.own[k])
            .filter_map(|k| grid.road[k]?.edge())
            .map(|e| e as u32)
            .collect();
        let mut strips = Vec::new();
        let mut lanes = [Lanes::new(), Lanes::new()];
        for &e in &under {
            let hit = on.contains(&Who::Edge(e));
            if let Some((s, l)) = w.strip(&p, &own, e as usize)
                && (hit || s.narrow_m > IN_M)
            {
                strips.push(s);
                for (all, l) in lanes.iter_mut().zip(l) {
                    all.extend(l);
                }
            }
        }
        // Every road here above the ground, also one hidden under a junction
        // surface.
        let ways: BTreeSet<u32> = w
            .town
            .roads_in(own.lo, own.hi)
            .into_iter()
            .filter(|e| !w.tunnel(*e))
            .collect();
        let m2 = f64::from(STEP_M * STEP_M);
        let on_square: Vec<[f64; 2]> = (0..squares.len())
            .filter(|&k| grid.own[k] && squares[k])
            .map(|k| grid.point(k))
            .collect();
        let fill = on_square.iter().filter(|q| {
            !ways.iter().any(|e| {
                let e = &g.edges[*e as usize];
                off_edge(e, **q) <= 0.5 * e.width_m
            })
        });
        let fill_m2 = fill.count() as f64 * m2;
        let kept = lanes.map(|l| -> Vec<bool> {
            (0..roads.len())
                .map(|k| squares[k] || (roads[k] && grid.own[k] && on_lane(&l, grid.point(k))))
                .collect()
        });
        out.found.push(Found {
            tile: key,
            index: i,
            kind: b.kind,
            building_use: b.tags.building_use,
            at: at.to_array().map(f64::from),
            mid: [0, 1].map(|k| 0.5 * (own.lo[k] + own.hi[k])),
            area_m2: f64::from(crate::houses::outline_area(&b.outline)),
            long_m: long_side(&b.outline),
            hit_m2: hits.len() as f64 * f64::from(STEP_M * STEP_M),
            up_m,
            height_m: f64::from(one.top(0)) - road_y,
            strips,
            junction,
            square_m2: on_square.len() as f64 * m2,
            fill_m2,
            structures: structures.into_iter().collect(),
            through: w.through(&own, &ways),
            whole: grid.cut(&roads),
            narrowed: grid.cut(&kept[0]),
            lane: grid.cut(&kept[1]),
        });
        hits_all.extend(hits.into_iter().filter(|h| {
            seen.insert((
                (h.at.x / STEP_M).round() as i32,
                (h.at.z / STEP_M).round() as i32,
            ))
        }));
    }
    out.m2 = hits_all.len() as f64 * f64::from(STEP_M * STEP_M);
    out.places = places(hits_all).len();
    out
}

/// The road stretches (m) the narrowing touches: each station of an edge
/// once, however many buildings stand there.
pub fn stretch_m<'a>(l: impl IntoIterator<Item = &'a OnStrip>) -> f64 {
    let mut n: BTreeMap<u32, BTreeSet<u32>> = BTreeMap::new();
    for s in l {
        n.entry(s.edge).or_default().extend(&s.stations);
    }
    n.values().map(BTreeSet::len).sum::<usize>() as f64 * STATION_M
}

#[cfg(test)]
mod tests;
