//! The occupancy map of the ground (spec 4.8.10 P4 / B2, built in W1):
//! one answer to "what is here?" for every placement and every check.
//!
//! Before W1 five spaces answered "is this a road?" each its own way: the
//! plants' [`RoadSpace`], the lamps' [`LampSpace`], the terrain cleaning's
//! `RoadZone`, the shores' `on_road` and the tunnels' own rule. Now:
//!
//! - **Per tile, for objects:** [`Occupancy`] answers what a foot stands
//!   on – a carriageway (with the plants' edge lip,
//!   [`crate::road_clear::EDGE_M`]) or a junction surface, a building, a
//!   wall, a bridge deck (beside it in the air or through it), water –
//!   with the claims of the placed objects themselves ([`Occupancy::claim`]:
//!   a tree never on a lamp). The road surfaces are the plants' rule
//!   (`RoadSpace`, also what `plants-check` uses), the structures the
//!   lamps' (`LampSpace`); `plants-check --others` and the lamp lint ask
//!   it and so give one result (I2: `occupancy.on_road.KIND`).
//! - **Graph-wide, for the ground:** [`GroundRoads`] answers whether a
//!   point lies within a road's half width plus a margin – the roads on
//!   the ground (no tunnels; bridges and detected bridge spans left out
//!   or not), the question the terrain smoothing, the building sites, the
//!   shores and the tunnels' mounds ask.
//!
//! Pure and deterministic, like the spaces it joins; it changes no
//! placement yet (B8, W4, places every object through it).

use std::collections::HashMap;

use crate::graph::{RoadClass, RoadGraph};
use crate::lamps::{Blocked, LampSpace, PackageSpaces};
use crate::landuse::LandClass;
use crate::package::{TileKey, WorldPackage};
use crate::road_clear::{OnSurface, PlantShape, RoadSpace};

/// What occupies a point of the ground.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Kind {
    /// A carriageway of this class (with its edge lip).
    Carriageway(RoadClass),
    /// A junction surface.
    Junction,
    Building,
    Wall,
    /// A bridge deck (through it, or beside it in the air).
    Deck,
    /// Open water (the land use's water cells).
    Water,
    /// An object placed before (a lamp, a post, a tree's trunk).
    Object(ObjectKind),
}

/// The kinds of placed objects that claim ground.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ObjectKind {
    Lamp,
    Post,
    Sign,
    Barrier,
    Tree,
    Plant,
}

impl ObjectKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Lamp => "lamp",
            Self::Post => "post",
            Self::Sign => "sign",
            Self::Barrier => "barrier",
            Self::Tree => "tree",
            Self::Plant => "plant",
        }
    }
}

impl Kind {
    /// The road surfaces: carriageways and junction surfaces.
    pub fn is_road(self) -> bool {
        matches!(self, Self::Carriageway(_) | Self::Junction)
    }

    pub fn label(self) -> String {
        match self {
            Self::Carriageway(c) => format!("{} road", format!("{c:?}").to_lowercase()),
            Self::Junction => "junction".into(),
            Self::Building => "building".into(),
            Self::Wall => "wall".into(),
            Self::Deck => "deck".into(),
            Self::Water => "water".into(),
            Self::Object(o) => o.label().into(),
        }
    }
}

/// What a foot stands on, and how far inside (m; 0 for structures and
/// water).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Hit {
    pub kind: Kind,
    pub depth_m: f64,
}

/// A placed object's claim: a disc.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Claim {
    kind: ObjectKind,
    at: [f64; 2],
    r: f64,
}

/// Claim grid cell (m).
const CLAIM_CELL_M: f64 = 4.0;

/// What is round one tile ([`OccupancyMap::tile`]).
pub struct Occupancy<'a> {
    pkg: &'a WorldPackage,
    roads: RoadSpace,
    structures: Option<LampSpace<'a>>,
    claims: Vec<Claim>,
    cells: HashMap<(i64, i64), Vec<u32>>,
}

/// The package-wide parts of the map (the graph edges by tile, the
/// junction set), made once; [`Self::tile`] gives a tile's map.
pub struct OccupancyMap<'a> {
    pkg: &'a WorldPackage,
    spaces: PackageSpaces<'a>,
}

impl<'a> OccupancyMap<'a> {
    pub fn new(pkg: &'a WorldPackage) -> Self {
        Self {
            pkg,
            spaces: PackageSpaces::new(pkg),
        }
    }

    /// The map round tile `key`.
    pub fn tile(&self, key: TileKey) -> Occupancy<'_> {
        Occupancy {
            pkg: self.pkg,
            roads: RoadSpace::for_tile(self.pkg, key),
            structures: Some(self.spaces.space(key)),
            claims: Vec::new(),
            cells: HashMap::new(),
        }
    }
}

impl<'a> Occupancy<'a> {
    /// A tile's map without the structures (only the road surfaces and
    /// water; cheap: no package-wide index).
    pub fn roads_only(pkg: &'a WorldPackage, key: TileKey) -> Self {
        Self {
            pkg,
            roads: RoadSpace::for_tile(pkg, key),
            structures: None,
            claims: Vec::new(),
            cells: HashMap::new(),
        }
    }

    /// The road surface a foot of radius `r` at `foot` (x, y, z) stands
    /// on: a carriageway or junction surface within `r` of its outline
    /// (the plants' rule for something low: a 1 m object without a crown).
    pub fn on_road(&self, foot: [f64; 3], r: f64) -> Option<Hit> {
        let shape = PlantShape::hedge(1.0, r);
        let c = self.roads.conflict(foot, &shape)?;
        // Only the foot on the surface counts, not a reach over it.
        (c.edge_m < r).then_some(Hit {
            kind: match c.surface {
                OnSurface::Road(class) | OnSurface::Tunnel(class) => Kind::Carriageway(class),
                OnSurface::Junction => Kind::Junction,
            },
            depth_m: r - c.edge_m,
        })
    }

    /// What a foot of radius `r` at `foot` stands on: a road surface, a
    /// structure, water, another object's claim – in that order.
    pub fn at(&self, foot: [f64; 3], r: f64) -> Option<Hit> {
        if let Some(h) = self.on_road(foot, r) {
            return Some(h);
        }
        if let Some(b) = self.structures.as_ref().and_then(|s| s.structure_at(foot)) {
            let kind = match b {
                Blocked::Building => Kind::Building,
                Blocked::Wall => Kind::Wall,
                Blocked::Deck => Kind::Deck,
                Blocked::Carriageway | Blocked::Junction | Blocked::Place => Kind::Junction,
            };
            return Some(Hit { kind, depth_m: 0.0 });
        }
        if self.water_at([foot[0], foot[2]]) {
            return Some(Hit {
                kind: Kind::Water,
                depth_m: 0.0,
            });
        }
        self.claimed([foot[0], foot[2]], r).map(|c| Hit {
            kind: Kind::Object(c.kind),
            depth_m: r + c.r - dist(c.at, [foot[0], foot[2]]),
        })
    }

    fn water_at(&self, p: [f64; 2]) -> bool {
        self.pkg.landuse.as_ref().is_some_and(|lu| {
            lu.class_at(f64::from(self.pkg.tile_size_m), p[0], p[1]) == Some(LandClass::Water)
        })
    }

    fn cell(p: [f64; 2]) -> (i64, i64) {
        (
            (p[0] / CLAIM_CELL_M).floor() as i64,
            (p[1] / CLAIM_CELL_M).floor() as i64,
        )
    }

    fn claimed(&self, p: [f64; 2], r: f64) -> Option<Claim> {
        let (cx, cz) = Self::cell(p);
        let reach = ((r + 2.0) / CLAIM_CELL_M).ceil() as i64;
        for x in cx - reach..=cx + reach {
            for z in cz - reach..=cz + reach {
                for &i in self.cells.get(&(x, z)).into_iter().flatten() {
                    let c = self.claims[i as usize];
                    if dist(c.at, p) < c.r + r {
                        return Some(c);
                    }
                }
            }
        }
        None
    }

    /// Claims a disc of radius `r` at `foot` for an object of `kind`; the
    /// hit in its way when the ground is taken (then nothing is claimed).
    pub fn claim(&mut self, kind: ObjectKind, foot: [f64; 3], r: f64) -> Result<(), Hit> {
        if let Some(h) = self.at(foot, r) {
            return Err(h);
        }
        let at = [foot[0], foot[2]];
        let i = self.claims.len() as u32;
        self.claims.push(Claim { kind, at, r });
        self.cells.entry(Self::cell(at)).or_default().push(i);
        Ok(())
    }
}

fn dist(a: [f64; 2], b: [f64; 2]) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

fn seg_dist(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> (f64, f64) {
    let (dx, dz) = (b[0] - a[0], b[1] - a[1]);
    let l2 = dx * dx + dz * dz;
    let t = if l2 > 0.0 {
        (((p[0] - a[0]) * dx + (p[1] - a[1]) * dz) / l2).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (dist(p, [a[0] + dx * t, a[1] + dz * t]), t)
}

/// Bucket size of [`GroundRoads`] (m).
const BUCKET_M: f64 = 20.0;

/// The roads on the ground of a whole graph: "does a road cover this
/// point?" for the terrain stages (smoothing, building sites, shores,
/// tunnels' mounds).
pub struct GroundRoads<'a> {
    graph: &'a RoadGraph,
    /// (edge, segment) by bucket.
    buckets: HashMap<(i64, i64), Vec<(u32, u32)>>,
    /// Arc length at each point of each edge.
    along: Vec<Vec<f64>>,
    /// Stretches left out per edge (from, to m): the bridge spans.
    spans: HashMap<usize, Vec<(f64, f64)>>,
    max_half: f64,
}

impl<'a> GroundRoads<'a> {
    /// The roads on the ground: no tunnels, no bridges, no detected bridge
    /// `spans` (edge, from, to m) – the terrain cleaning's road zone.
    pub fn new(graph: &'a RoadGraph, spans: &[(usize, f64, f64)]) -> Self {
        Self::with(graph, spans, |e| !e.tunnel && !e.bridge)
    }

    /// Every road but the tunnels (bridges too): what a terrain mound must
    /// not rise under.
    pub fn but_tunnels(graph: &'a RoadGraph) -> Self {
        Self::with(graph, &[], |e| !e.tunnel)
    }

    fn with(
        graph: &'a RoadGraph,
        spans: &[(usize, f64, f64)],
        keep: impl Fn(&crate::graph::Edge) -> bool,
    ) -> Self {
        let mut buckets: HashMap<(i64, i64), Vec<(u32, u32)>> = HashMap::new();
        let mut along = Vec::with_capacity(graph.edges.len());
        let key = |p: [f64; 2]| {
            (
                (p[0] / BUCKET_M).floor() as i64,
                (p[1] / BUCKET_M).floor() as i64,
            )
        };
        let mut max_half: f64 = 0.0;
        for (i, e) in graph.edges.iter().enumerate() {
            let mut acc = vec![0.0];
            let kept = keep(e);
            if kept {
                max_half = max_half.max(e.width_m / 2.0);
            }
            for (s, w) in e.points.windows(2).enumerate() {
                acc.push(acc[s] + dist(w[0], w[1]));
                if !kept {
                    continue;
                }
                let (a, b) = (key(w[0]), key(w[1]));
                for x in a.0.min(b.0)..=a.0.max(b.0) {
                    for z in a.1.min(b.1)..=a.1.max(b.1) {
                        buckets
                            .entry((x, z))
                            .or_default()
                            .push((i as u32, s as u32));
                    }
                }
            }
            along.push(acc);
        }
        let mut by_edge: HashMap<usize, Vec<(f64, f64)>> = HashMap::new();
        for &(e, a, b) in spans {
            by_edge.entry(e).or_default().push((a, b));
        }
        Self {
            graph,
            buckets,
            along,
            spans: by_edge,
            max_half,
        }
    }

    /// Whether `p` lies within a kept road's half width plus `margin`
    /// (outside its left-out spans).
    pub fn covers(&self, p: [f64; 2], margin: f64) -> bool {
        let r = self.max_half + margin;
        let lo = (
            ((p[0] - r) / BUCKET_M).floor() as i64,
            ((p[1] - r) / BUCKET_M).floor() as i64,
        );
        let hi = (
            ((p[0] + r) / BUCKET_M).floor() as i64,
            ((p[1] + r) / BUCKET_M).floor() as i64,
        );
        for x in lo.0..=hi.0 {
            for z in lo.1..=hi.1 {
                for &(e, s) in self.buckets.get(&(x, z)).into_iter().flatten() {
                    let ed = &self.graph.edges[e as usize];
                    let (a, b) = (ed.points[s as usize], ed.points[s as usize + 1]);
                    let (d, t) = seg_dist(p, a, b);
                    if d > ed.width_m / 2.0 + margin {
                        continue;
                    }
                    let acc = &self.along[e as usize];
                    let s_m = acc[s as usize] + (acc[s as usize + 1] - acc[s as usize]) * t;
                    let left_out = self
                        .spans
                        .get(&(e as usize))
                        .is_some_and(|v| v.iter().any(|&(a, b)| s_m >= a && s_m <= b));
                    if !left_out {
                        return true;
                    }
                }
            }
        }
        false
    }
}

#[cfg(test)]
mod tests;
