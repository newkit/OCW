//! No plant on a road (the world-building rule of 2026-11-28: "tree on
//! road – this should never happen, in no world"): the one test every
//! plant of a package passes before it is placed – the grid's trees
//! ([`crate::trees`]), the mapped trees and the plantations' rows
//! ([`crate::plantings`]), the fields' stands and the renderer's own
//! placement – and the one the world builder's check (`world-builder
//! plants-check`, also run by `check`, `verify` and `publish`) runs over
//! everything a package would draw. One function in the crate both use, so
//! the build and the runtime placement cannot disagree.
//!
//! **The road surface** is what the game draws and rides: every road
//! strip of the plant's tile (carriageway, `width_m`, plus
//! [`EDGE_M`] for the kerb or the shoulder's lip) and every non-tunnel edge
//! of the road graph near it (the graph is whole in every app, also in a
//! streamed package, so a tile near a border sees the roads of the next
//! tile – the old placement only looked at the tile's own strips), all road
//! classes (tracks, paths and cycleways are drawn and ridden too),
//! roundabout rings, hairpins and ramps as their strips are drawn (after
//! the junction smoothing), bridges at their deck's height; and the
//! junction surfaces as the section `JNCT` stores their outlines (spec
//! 4.8.8: patches, clusters). Of a tunnel edge, the open and gallery
//! stretches the package's section `TUNL` lists
//! ([`crate::tunnels::TunnelSections::surface_spans`]) are road surface too –
//! the client draws them as road strips on the shaped terrain
//! ([`crate::tunnels::surface_strips`]); its bored and box stretches are not
//! (they run underground: the terrain above is free). Sidewalks are not road surface: street trees may stand on them,
//! as in every town.
//!
//! **OSM-mapped trees are the one exception** (decision 2026-12-11, spec
//! 4.6.1): a `natural=tree` or a tree row's tree stands exactly where OSM
//! maps it, also at or on a road surface, and never fails the check (it
//! lists them apart, [`Report::mapped`]); what one on the carriageway
//! itself does is [`MAPPED_ON_CARRIAGEWAY`]. Every generated plant still
//! keeps off the road.
//!
//! **Detailed water** (spec 4.6 *Water surfaces*, section `WDET`): no
//! generated plant stands in it either ([`RoadSpace::in_water`]); mapped
//! trees stay where they are.
//!
//! **The rule** (for each surface piece, at the height of the road there):
//! - the **trunk** keeps [`TRUNK_CLEAR_M`] from the surface's edge;
//! - the **crown below the vehicle clearance** ([`VEHICLE_CLEARANCE_M`]
//!   above the road) keeps [`CROWN_CLEAR_M`] from the edge: nothing hangs
//!   low over a lane;
//! - **above the clearance** a crown may overhang the surface by at most
//!   [`OVERHANG_M`] (the canopy over a forest road);
//! - a plant whose top lies more than [`BELOW_M`] under the surface (under
//!   a viaduct) or a road more than the plant's height below its foot (in
//!   a cut) is no conflict.
//!
//! The crown's shape ([`PlantShape::of`]) follows the generator of
//! `ocw-render::flora` (cones of the spruces and firs from low down, the
//! broadleaves' ellipsoids, the pines' and palms' crowns up high, shrubs
//! from the ground) with a little more for its lumps.

use std::sync::{Arc, Mutex, Weak};

use crate::flora::{Habit, Species};
use crate::graph::{RoadClass, RoadGraph};
use crate::junction::section::{JunctionData, StoredRule};
use crate::package::{TileKey, WorldPackage};
use crate::tunnels::mouth::Next;
use crate::tunnels::space::Volume;
use crate::water_detail::WaterTile;

/// Height above the road a crown must leave free over the lane (m): the
/// clearance of the vehicles (lorries, buses) under trees.
pub const VEHICLE_CLEARANCE_M: f64 = 4.5;
/// How far a crown above [`VEHICLE_CLEARANCE_M`] may reach over the road
/// surface's edge (m).
pub const OVERHANG_M: f64 = 2.0;
/// The drawn surface beyond the carriageway's half width (m): the kerb or
/// the shoulder's lip.
pub const EDGE_M: f64 = 0.3;
/// The trunk keeps this far from the surface's edge (m).
pub const TRUNK_CLEAR_M: f64 = 0.5;
/// A crown below the clearance keeps this far from the edge (m).
pub const CROWN_CLEAR_M: f64 = 0.2;
/// A plant whose top lies this far under a road surface passes under it
/// (a viaduct; m).
pub const BELOW_M: f64 = 0.5;
/// The widest need a plant can have (m): the space finds every surface
/// within this distance of a point (a large oak's crown at twice its
/// size).
pub const MAX_REACH_M: f64 = 20.0;
/// Grid cell of the space (m).
const CELL_M: f64 = 16.0;
/// A tile's strips reach this far into the next tile (m).
const TILE_REACH_M: f64 = 6.0;

/// How a crown is drawn: its widest radius and where it is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Crown {
    /// A cone from `start` (share of the height; widest there) to the top
    /// (spruces, firs, larches).
    Cone { start: f64 },
    /// An ellipsoid round `centre` reaching `half` up and down (shares of
    /// the height; broadleaves).
    Ellipsoid { centre: f64, half: f64 },
    /// As wide from `base` (share of the height) to the top (pines, palms,
    /// shrubs, hedges, stands).
    Column { base: f64 },
}

/// A plant as drawn, for the test: its height, trunk and crown (m).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlantShape {
    pub height_m: f64,
    /// The trunk's radius at the foot (0: no trunk).
    pub trunk_m: f64,
    /// The crown's widest radius.
    pub crown_m: f64,
    pub crown: Crown,
}

/// The crown's lumps and tiers reach a little beyond its radius.
const LUMPS: f64 = 1.1;

impl PlantShape {
    /// `sp` drawn at `scale` (the renderer's scale: height and crown both
    /// times it).
    pub fn of(sp: Species, scale: f32) -> Self {
        use Species::*;
        let s = f64::from(scale);
        let crown = match sp {
            NorwaySpruce => Crown::Cone { start: 0.1 },
            SilverFir => Crown::Cone { start: 0.16 },
            DouglasFir | Larch => Crown::Cone { start: 0.2 },
            ScotsPine | CanaryPine => Crown::Column { base: 0.4 },
            DatePalm | SlenderPalm => Crown::Column { base: 0.65 },
            DragonTree => Crown::Column { base: 0.45 },
            Banana => Crown::Column { base: 0.3 },
            _ => match sp.habit() {
                Habit::Deciduous | Habit::EvergreenBroadleaf => {
                    let (centre, half) = broadleaf_crown(sp);
                    Crown::Ellipsoid { centre, half }
                }
                _ => Crown::Column { base: 0.0 },
            },
        };
        Self {
            height_m: f64::from(sp.height_m()) * s,
            trunk_m: f64::from(sp.trunk_radius_m()) * s,
            crown_m: f64::from(sp.crown_radius_m()) * s * LUMPS,
            crown,
        }
    }

    /// A hedge, a vine row or a field's stand: `height_m` high, reaching
    /// `half_m` to the side from the ground up.
    pub fn hedge(height_m: f64, half_m: f64) -> Self {
        Self {
            height_m,
            trunk_m: 0.0,
            crown_m: half_m,
            crown: Crown::Column { base: 0.0 },
        }
    }

    /// The widest the crown reaches between `lo` and `hi` metres above the
    /// foot (0 where it has no crown).
    pub fn crown_within(&self, lo: f64, hi: f64) -> f64 {
        let h = self.height_m.max(1e-6);
        let (lo, hi) = (lo.max(0.0) / h, hi.min(h) / h);
        if hi < lo {
            return 0.0;
        }
        match self.crown {
            Crown::Cone { start } => {
                if hi < start {
                    0.0
                } else {
                    let y = lo.max(start);
                    self.crown_m * (1.0 - (y - start) / (1.0 - start).max(1e-6))
                }
            }
            Crown::Ellipsoid { centre, half } => {
                let y = centre.clamp(lo, hi);
                let t = (y - centre) / half.max(1e-6);
                if t.abs() >= 1.0 {
                    0.0
                } else {
                    self.crown_m * (1.0 - t * t).sqrt()
                }
            }
            Crown::Column { base } => {
                if hi < base {
                    0.0
                } else {
                    self.crown_m
                }
            }
        }
    }

    /// How far from a road surface's edge (m) the foot must stand when the
    /// surface lies `dy` metres above the foot (negative: below it);
    /// `None` when the plant passes under the road (a deck above its top).
    pub fn need(&self, dy: f64) -> Option<f64> {
        let top = self.height_m;
        if top < dy - BELOW_M {
            return None; // under the deck
        }
        let low = (dy - BELOW_M, dy + VEHICLE_CLEARANCE_M);
        let mut need: f64 = 0.0;
        if self.trunk_m > 0.0 && low.1 >= 0.0 {
            need = need.max(self.trunk_m + TRUNK_CLEAR_M);
        }
        if low.1 >= 0.0 {
            let c = self.crown_within(low.0, low.1);
            if c > 0.0 {
                need = need.max(c + CROWN_CLEAR_M);
            }
        }
        let high = self.crown_within(low.1.max(0.0), top) - OVERHANG_M;
        Some(need.max(high).min(MAX_REACH_M))
    }
}

/// The broadleaves' crowns (centre, half height as shares of the height):
/// `ocw-render::flora::broadleaf_shape`'s centre and vertical radius.
fn broadleaf_crown(sp: Species) -> (f64, f64) {
    use Species::*;
    match sp {
        Beech | SycamoreMaple => (0.62, 0.36),
        Ash => (0.66, 0.3),
        Oak => (0.6, 0.32),
        Alder => (0.58, 0.42),
        Willow => (0.58, 0.38),
        Birch => (0.64, 0.38),
        Unknown | Lime => (0.6, 0.42),
        FruitTree | Chestnut => (0.6, 0.38),
        Laurel => (0.55, 0.45),
        FayaHeath => (0.58, 0.42),
        Eucalyptus => (0.75, 0.24),
        SubtropicalFruit => (0.5, 0.48),
        _ => (0.6, 0.38),
    }
}

/// What a plant stands on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum OnSurface {
    /// A carriageway (a strip or a graph edge) of this class.
    Road(RoadClass),
    /// A junction surface (spec 4.8.8).
    Junction,
    /// Not on it but in it: inside a tunnel, a box or a gallery (spec 4.6.1
    /// *In a tunnel*, 2026-12-24), of a road of this class.
    Tunnel(RoadClass),
}

impl OnSurface {
    pub fn label(self) -> String {
        match self {
            Self::Road(c) => format!("{} road", format!("{c:?}").to_lowercase()),
            Self::Junction => "junction".into(),
            Self::Tunnel(c) => format!("tunnel ({} road)", format!("{c:?}").to_lowercase()),
        }
    }
}

/// Which part of the plant is in the way.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Part {
    /// The trunk on (or too near) the surface.
    Trunk,
    /// A plant without a trunk (a stand, a vine row, a shrub) on it.
    Surface,
    /// The crown low over the lane (or hanging over it too far).
    Crown,
}

/// A plant on a road: what it stands on, which part, the nearest point of
/// the surface's centre line (x, z) and by how much (m) it is too near.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Conflict {
    pub surface: OnSurface,
    pub part: Part,
    pub at: [f64; 2],
    pub by_m: f64,
    /// The foot's distance from the surface's edge (negative: on it).
    pub edge_m: f64,
}

#[derive(Debug, Clone, Copy)]
struct Seg {
    a: [f64; 2],
    b: [f64; 2],
    /// Heights at `a` and `b` (`NAN`: unknown, a conflict at any height).
    ya: f64,
    yb: f64,
    /// Half the drawn surface (carriageway + [`EDGE_M`]).
    half: f64,
    class: RoadClass,
    /// The graph edge it belongs to ([`NO_EDGE`]: a tile's strip).
    edge: u32,
}

/// A segment of a tile's strip: no graph edge known.
const NO_EDGE: u32 = u32::MAX;

#[derive(Debug, Clone)]
struct Patch {
    ring: Vec<[f64; 2]>,
    lo: [f64; 2],
    hi: [f64; 2],
    y: f64,
    /// The graph vertex of its junction.
    vertex: u32,
}

/// A stored place's surface (a square, a roundabout drawn as one surface;
/// section `JNCT`, spec 4.8.10 W2c (2b-3)), for the structures' test
/// ([`RoadSpace::carriageway_hit`]) only.
#[derive(Debug, Clone)]
struct PlaceSurf {
    /// Its index in the section's places.
    index: u32,
    outer: Vec<Vec<[f64; 2]>>,
    holes: Vec<Vec<[f64; 2]>>,
    /// Every mesh point with its solved height (`NAN`: not solved).
    points: Vec<([f64; 2], f64)>,
    lo: [f64; 2],
    hi: [f64; 2],
}

impl PlaceSurf {
    fn of(index: u32, p: &crate::junction::place::StoredPlace) -> Option<Self> {
        let ring = |r: &crate::junction::place::PlaceRing| -> Vec<[f64; 2]> {
            r.pts.iter().map(|q| p.at(*q)).collect()
        };
        let outer: Vec<Vec<[f64; 2]>> = p.outer.iter().map(ring).filter(|r| r.len() >= 3).collect();
        if outer.is_empty() {
            return None;
        }
        let holes = p.holes.iter().map(ring).filter(|r| r.len() >= 3).collect();
        let pts = p.points();
        let points = pts
            .iter()
            .enumerate()
            .map(|(i, q)| (*q, p.heights.get(i).map_or(f64::NAN, |h| f64::from(*h))))
            .collect();
        let (mut lo, mut hi) = ([f64::MAX; 2], [f64::MIN; 2]);
        for q in outer.iter().flatten() {
            lo = [lo[0].min(q[0]), lo[1].min(q[1])];
            hi = [hi[0].max(q[0]), hi[1].max(q[1])];
        }
        Some(Self {
            index,
            outer,
            holes,
            points,
            lo,
            hi,
        })
    }

    /// The height of the surface near `p`: its nearest mesh point's.
    fn height(&self, p: [f64; 2]) -> f64 {
        let mut best = (f64::MAX, f64::NAN);
        for (q, y) in &self.points {
            let d = (q[0] - p[0]).powi(2) + (q[1] - p[1]).powi(2);
            if d < best.0 {
                best = (d, *y);
            }
        }
        best.1
    }

    /// The signed distance of `p` from the surface's edge (negative:
    /// inside, out of the holes) and the nearest outline point.
    fn edge(&self, p: [f64; 2]) -> (f64, [f64; 2]) {
        let (mut d, mut at) = (f64::MAX, p);
        for r in self.outer.iter().chain(&self.holes) {
            let n = r.len();
            for k in 0..n {
                let (dk, _, ck) = seg_dist(p, r[k], r[(k + 1) % n]);
                if dk < d {
                    (d, at) = (dk, ck);
                }
            }
        }
        let on = self.outer.iter().filter(|r| inside(r, p)).count() % 2 == 1
            && !self.holes.iter().any(|r| inside(r, p));
        (if on { -d } else { d }, at)
    }
}

/// The graph's edges and junction surfaces by tile (made once per graph
/// and junction section, shared by every space of the package): only
/// their numbers – a tile's space takes the segments and surfaces from the
/// graph and the junction section when it is made. Before, the index kept
/// every segment and every junction outline of the graph, the whole
/// zone's on a grid (350 MB of the desktop's memory on the Black Forest
/// north grid, 2026-12-15), where a ride needs the few tiles around it.
#[derive(Debug, Default)]
struct GraphIndex {
    tile_size: f64,
    /// [`tunnels_print`] of the package's tunnel sections it was built with.
    tunnels: u64,
    /// The road's height at each vertex (an edge's profile end there;
    /// `NAN`: none), for the junction surfaces.
    at_vertex: Vec<f64>,
    /// Per tile: the edges with a segment and the junction rules
    /// (positions in the section's `rules`) with a surface within
    /// [`MAX_REACH_M`] of it.
    tiles: std::collections::HashMap<TileKey, (Vec<u32>, Vec<u32>)>,
    /// What each tunnel's way goes on as at its ends
    /// ([`crate::tunnels::mouth::goes_on`]).
    goes_on: std::collections::BTreeMap<u32, [Option<Next>; 2]>,
}

/// The tiles from `lo` to `hi` (package metres) widened by the index's
/// reach: the tiles whose space takes a surface with that box.
fn reach_tiles(lo: [f64; 2], hi: [f64; 2], tile_size: f64) -> (TileKey, TileKey) {
    let reach = MAX_REACH_M + TILE_REACH_M;
    (
        TileKey::containing([lo[0] - reach, lo[1] - reach], tile_size),
        TileKey::containing([hi[0] + reach, hi[1] + reach], tile_size),
    )
}

fn seg_box(s: &Seg) -> ([f64; 2], [f64; 2]) {
    (
        [s.a[0].min(s.b[0]) - s.half, s.a[1].min(s.b[1]) - s.half],
        [s.a[0].max(s.b[0]) + s.half, s.a[1].max(s.b[1]) + s.half],
    )
}

/// The drawn segments of edge `e` (its open stretches for a tunnel).
fn edge_segs(
    e: &crate::graph::Edge,
    index: u32,
    tunnels: Option<&crate::tunnels::TunnelSections>,
) -> Vec<Seg> {
    if e.points.len() < 2 {
        return Vec::new();
    }
    if e.tunnel {
        return tunnels
            .map(|t| tunnel_surface(e, index, t))
            .unwrap_or_default();
    }
    carriageway_segs(e, index)
}

/// Where a segment's straight line between its ends leaves the road's
/// profile by more than this it is taken in pieces (m).
const PROFILE_OFF_M: f64 = 0.25;

/// The segments of an edge's whole carriageway, tunnel or not, at its
/// profile's heights: a long straight stretch between two points may rise
/// and fall by metres in between.
fn carriageway_segs(e: &crate::graph::Edge, index: u32) -> Vec<Seg> {
    let half = e.width_m / 2.0 + EDGE_M;
    let hs = crate::lamps::edge_heights(e);
    let mut out = Vec::with_capacity(e.points.len());
    let mut from = 0.0;
    for (i, w) in e.points.windows(2).enumerate() {
        let (dx, dz) = (w[1][0] - w[0][0], w[1][1] - w[0][1]);
        let len = (dx * dx + dz * dz).sqrt();
        let (ya, yb) = (
            hs.get(i).copied().unwrap_or(f64::NAN),
            hs.get(i + 1).copied().unwrap_or(f64::NAN),
        );
        let step = crate::graph::PROFILE_STEP_M;
        let n = (len / step).ceil().max(1.0) as usize;
        // The profile's height a share `t` along the segment.
        let y = |t: f64| e.height_at(from + len * t).unwrap_or(f64::NAN);
        let bent = (1..n).any(|k| {
            let t = k as f64 / n as f64;
            (y(t) - (ya + (yb - ya) * t)).abs() > PROFILE_OFF_M
        });
        let n = if bent { n } else { 1 };
        let at = |k: usize| {
            let t = k as f64 / n as f64;
            match k {
                0 => (w[0], ya),
                k if k == n => (w[1], yb),
                _ => ([w[0][0] + dx * t, w[0][1] + dz * t], y(t)),
            }
        };
        for k in 0..n {
            let ((a, ya), (b, yb)) = (at(k), at(k + 1));
            out.push(Seg {
                a,
                b,
                ya,
                yb,
                half,
                class: e.class,
                edge: index,
            });
        }
        from += len;
    }
    out
}

/// The junction section's rules when they are for this graph.
fn junction_index<'a>(
    g: &RoadGraph,
    junctions: Option<&'a JunctionData>,
) -> Option<&'a crate::junction::section::JunctionIndex> {
    junctions
        .and_then(|j| j.index.as_deref())
        .filter(|i| i.vertex_count as usize == g.vertices.len())
}

/// The junction surface of rule `rule` at vertex `at` with the road's
/// height `y` there.
fn patch_of(
    p: &crate::junction::section::StoredPatch,
    vertex: u32,
    at: [f64; 2],
    y: f64,
) -> Option<Patch> {
    if p.outline.len() < 3 {
        return None;
    }
    let ring: Vec<[f64; 2]> = p
        .outline
        .iter()
        .map(|q| [at[0] + f64::from(q.d[0]), at[1] + f64::from(q.d[1])])
        .collect();
    let (mut lo, mut hi) = ([f64::MAX; 2], [f64::MIN; 2]);
    for q in &ring {
        lo = [lo[0].min(q[0]), lo[1].min(q[1])];
        hi = [hi[0].max(q[0]), hi[1].max(q[1])];
    }
    Some(Patch {
        ring,
        lo,
        hi,
        y,
        vertex,
    })
}

/// The cached indices: one per road graph, stored junction index
/// ([`JunctionData::index`], the only part of the junctions the index
/// reads), tile size and tunnels. Keyed by the junction *index*, not the
/// whole [`JunctionData`]: a streamed package's versions share the graph
/// and the index while their junction data change with every arrived tile
/// (its strip edges), and keyed by the junction data each arrived tile
/// built a new index of the whole graph and kept every old one as long as
/// the graph lived – the browser's heap grew by megabytes with every tile
/// a ride passed (the iPhone of 2026-12-18: 330 → 432 MB of wasm memory in
/// 85 s, the page killed; spec 14 Phase 10 B7 *The memory guard*). An
/// entry goes when its graph or its junction index is gone.
type CacheEntry = (
    Weak<RoadGraph>,
    Option<Weak<crate::junction::section::JunctionIndex>>,
    Arc<GraphIndex>,
);
static CACHE: Mutex<Vec<CacheEntry>> = Mutex::new(Vec::new());

fn live(e: &CacheEntry) -> bool {
    e.0.strong_count() > 0 && e.1.as_ref().is_none_or(|j| j.strong_count() > 0)
}

/// The indices cached now for graph `g` that are still alive (tests).
#[cfg(test)]
pub(crate) fn cached_indices(g: &Arc<RoadGraph>) -> usize {
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    cache.retain(live);
    cache
        .iter()
        .filter(|e| std::ptr::eq(e.0.as_ptr(), Arc::as_ptr(g)))
        .count()
}

fn graph_index(pkg: &WorldPackage) -> Option<Arc<GraphIndex>> {
    let g = pkg.graph.as_ref()?;
    let tile_size = f64::from(pkg.tile_size_m);
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    cache.retain(live);
    let stored = pkg.junctions.as_ref().and_then(|j| j.index.as_ref());
    let same_j = |j: &Option<Weak<crate::junction::section::JunctionIndex>>| match (j, stored) {
        (None, None) => true,
        (Some(w), Some(a)) => std::ptr::eq(w.as_ptr(), Arc::as_ptr(a)),
        _ => false,
    };
    let tunnels = tunnels_print(pkg.look.tunnels.as_ref());
    if let Some((_, _, ix)) = cache.iter().find(|(w, j, ix)| {
        std::ptr::eq(w.as_ptr(), Arc::as_ptr(g))
            && same_j(j)
            && ix.tile_size == tile_size
            && ix.tunnels == tunnels
    }) {
        return Some(ix.clone());
    }
    let mut ix = build_index(g, pkg.junctions.as_deref(), pkg, tile_size);
    ix.tunnels = tunnels;
    let ix = Arc::new(ix);
    cache.push((Arc::downgrade(g), stored.map(Arc::downgrade), ix.clone()));
    Some(ix)
}

/// A fingerprint of the tunnel sections (the world builder changes them
/// while the graph stays: shaping, then the plant passes).
fn tunnels_print(t: Option<&crate::tunnels::TunnelSections>) -> u64 {
    use std::hash::{Hash, Hasher};
    let Some(t) = t else { return 0 };
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for (id, secs) in &t.edges {
        id.hash(&mut h);
        for s in secs {
            s.from.to_bits().hash(&mut h);
            s.to.to_bits().hash(&mut h);
            s.kind.hash(&mut h);
        }
    }
    h.finish() | 1
}

/// The road surface of tunnel edge `e`: its open and gallery stretches
/// ([`crate::tunnels::TunnelSections::surface_spans`]), sampled like the
/// strips the client draws there ([`crate::tunnels::surface_strips`]) at
/// the edge's profile heights.
fn tunnel_surface(
    e: &crate::graph::Edge,
    index: u32,
    t: &crate::tunnels::TunnelSections,
) -> Vec<Seg> {
    let mut out = Vec::new();
    let len = e.length_m();
    let half = e.width_m / 2.0 + EDGE_M;
    for (from, to) in t.surface_spans(e.id.0) {
        let (from, to) = (from.clamp(0.0, len), to.clamp(0.0, len));
        if to - from < 0.5 {
            continue;
        }
        let n = ((to - from) / crate::graph::PROFILE_STEP_M).ceil().max(1.0) as usize;
        let at = |s: f64| {
            let (p, _) = crate::tunnels::point_dir(&e.points, s);
            (p, e.height_at(s).unwrap_or(f64::NAN))
        };
        let mut prev = at(from);
        for k in 1..=n {
            let next = at(from + (to - from) * k as f64 / n as f64);
            out.push(Seg {
                a: prev.0,
                b: next.0,
                ya: prev.1,
                yb: next.1,
                half,
                class: e.class,
                edge: index,
            });
            prev = next;
        }
    }
    out
}

fn build_index(
    g: &RoadGraph,
    junctions: Option<&JunctionData>,
    pkg: &WorldPackage,
    tile_size: f64,
) -> GraphIndex {
    let mut ix = GraphIndex {
        tile_size,
        ..Default::default()
    };
    let enter = |ix: &mut GraphIndex, lo: [f64; 2], hi: [f64; 2], item: u32, patch: bool| {
        let (a, b) = reach_tiles(lo, hi, tile_size);
        for x in a.x..=b.x {
            for z in a.z..=b.z {
                let t = ix.tiles.entry(TileKey { x, z }).or_default();
                let list = if patch { &mut t.1 } else { &mut t.0 };
                if list.last() != Some(&item) {
                    list.push(item);
                }
            }
        }
    };
    let tunnels = pkg.look.tunnels.as_ref();
    for (i, e) in g.edges.iter().enumerate() {
        for s in edge_segs(e, i as u32, tunnels) {
            let (lo, hi) = seg_box(&s);
            enter(&mut ix, lo, hi, i as u32, false);
        }
        if e.tunnel && e.points.len() >= 2 {
            // The inside of a tunnel, the cut before its portals included
            // (it reaches on beyond the way's ends).
            let r = crate::tunnels::half_width(e.width_m) + crate::tunnels::mouth::APPROACH_M;
            for w in e.points.windows(2) {
                let lo = [w[0][0].min(w[1][0]) - r, w[0][1].min(w[1][1]) - r];
                let hi = [w[0][0].max(w[1][0]) + r, w[0][1].max(w[1][1]) + r];
                enter(&mut ix, lo, hi, i as u32, false);
            }
        }
    }
    let ways: Vec<u32> = (0..g.edges.len() as u32)
        .filter(|&i| g.edges[i as usize].tunnel && g.edges[i as usize].points.len() >= 2)
        .collect();
    ix.goes_on = crate::tunnels::mouth::goes_on(g, &ways);
    if let Some(index) = junction_index(g, junctions) {
        // The road's height at each vertex: an edge's profile end there.
        let mut at_vertex = vec![f64::NAN; g.vertices.len()];
        for e in &g.edges {
            if let (Some(&a), Some(&b)) = (e.profile.first(), e.profile.last()) {
                for (v, y) in [(e.from.0 as usize, a), (e.to.0 as usize, b)] {
                    if let Some(h) = at_vertex.get_mut(v)
                        && h.is_nan()
                    {
                        *h = y;
                    }
                }
            }
        }
        for (k, r) in index.rules.iter().enumerate() {
            let (v, StoredRule::Patch(p)) = &*r else {
                continue;
            };
            let Some(&at) = g.vertices.get(*v as usize) else {
                continue;
            };
            let Some(pa) = patch_of(p, *v, at, f64::NAN) else {
                continue;
            };
            enter(&mut ix, pa.lo, pa.hi, k as u32, true);
        }
        ix.at_vertex = at_vertex;
    }
    ix
}

fn seg_dist(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> (f64, f64, [f64; 2]) {
    let (dx, dz) = (b[0] - a[0], b[1] - a[1]);
    let l2 = dx * dx + dz * dz;
    let t = if l2 > 0.0 {
        (((p[0] - a[0]) * dx + (p[1] - a[1]) * dz) / l2).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let c = [a[0] + dx * t, a[1] + dz * t];
    (crate::junction::len(p[0] - c[0], p[1] - c[1]), t, c)
}

fn inside(ring: &[[f64; 2]], p: [f64; 2]) -> bool {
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

/// The road surfaces round one tile: its own strips, the graph's edges and
/// the junction surfaces within [`MAX_REACH_M`] of it.
#[derive(Debug)]
pub struct RoadSpace {
    lo: [f64; 2],
    n: usize,
    cells: Vec<Vec<u32>>,
    segs: Vec<Seg>,
    /// The junction surfaces within reach of the tile.
    patches: Vec<Patch>,
    /// The stored places within reach of the tile
    /// ([`Self::for_structures`] only).
    places: Vec<PlaceSurf>,
    /// The insides of the tunnels within reach of the tile …
    tubes: Vec<Volume>,
    /// … by cell (empty without a tunnel).
    tube_cells: Vec<Vec<u32>>,
    /// The tile's detailed water ([`Self::for_structures`] only).
    water: Option<WaterAt>,
}

/// The detailed water of a tile, its corner and its samples per side.
#[derive(Debug)]
struct WaterAt {
    tile: Arc<WaterTile>,
    origin: [f64; 2],
    samples: u32,
}

/// A trunk keeps this far from detailed water, beside its own radius (m).
pub const WATER_CLEAR_M: f64 = 0.15;

/// The insides of tunnel edge `i` of `pkg`'s graph and the cut in front of
/// its portals ([`crate::tunnels::space::volumes`]), over the package's
/// ground.
pub fn tunnel_volumes(
    pkg: &WorldPackage,
    g: &RoadGraph,
    i: u32,
    next: [Option<Next>; 2],
) -> Vec<Volume> {
    let e = &g.edges[i as usize];
    let stored = pkg.look.tunnels.as_ref();
    let sections = stored.and_then(|t| t.edges.get(&e.id.0)).map(Vec::as_slice);
    let ground = |x: f64, z: f64| pkg.surface_height(x, z);
    let mouths = sections.map_or_else(Vec::new, |s| {
        crate::tunnels::mouth::mouths(g, e, s, next, stored, &ground)
    });
    crate::tunnels::space::volumes(e, i, sections, &mouths)
}

impl RoadSpace {
    /// The space for the plants of tile `key` (also a little beyond it:
    /// the neighbours' field cells at its edge).
    pub fn for_tile(pkg: &WorldPackage, key: TileKey) -> Self {
        let size = f64::from(pkg.tile_size_m);
        let o = key.origin(size);
        let margin = 20.0;
        let lo = [o[0] - margin, o[1] - margin];
        let n = ((size + 2.0 * margin) / CELL_M).ceil() as usize;
        let mut s = Self {
            lo,
            n,
            cells: vec![Vec::new(); n * n],
            segs: Vec::new(),
            patches: Vec::new(),
            places: Vec::new(),
            tubes: Vec::new(),
            tube_cells: Vec::new(),
            water: None,
        };
        if let Some(tile) = pkg.tiles.get(&key) {
            for strip in &tile.roads {
                let half = f64::from(strip.width_m) / 2.0 + EDGE_M;
                for w in strip.points.windows(2) {
                    s.segs.push(Seg {
                        a: [f64::from(w[0][0]), f64::from(w[0][2])],
                        b: [f64::from(w[1][0]), f64::from(w[1][2])],
                        ya: f64::from(w[0][1]),
                        yb: f64::from(w[1][1]),
                        half,
                        class: strip.class,
                        edge: NO_EDGE,
                    });
                }
            }
        }
        if let Some(ix) = graph_index(pkg)
            && let Some(g) = pkg.graph.as_deref()
            && let Some((edges, rules)) = ix.tiles.get(&key)
        {
            // The segments of the tile's edges that reach it (the same as
            // the index entered).
            let tunnels = pkg.look.tunnels.as_ref();
            let reaches = |lo: [f64; 2], hi: [f64; 2]| {
                let (a, b) = reach_tiles(lo, hi, ix.tile_size);
                (a.x..=b.x).contains(&key.x) && (a.z..=b.z).contains(&key.z)
            };
            for &i in edges {
                let Some(e) = g.edges.get(i as usize) else {
                    continue;
                };
                s.segs
                    .extend(edge_segs(e, i, tunnels).into_iter().filter(|sg| {
                        let (lo, hi) = seg_box(sg);
                        reaches(lo, hi)
                    }));
                if e.tunnel && e.points.len() >= 2 {
                    let next = ix.goes_on.get(&i).copied().unwrap_or_default();
                    s.tubes
                        .extend(tunnel_volumes(pkg, g, i, next).into_iter().filter(|v| {
                            let lo = [v.a[0].min(v.b[0]) - v.half, v.a[1].min(v.b[1]) - v.half];
                            let hi = [v.a[0].max(v.b[0]) + v.half, v.a[1].max(v.b[1]) + v.half];
                            reaches(lo, hi)
                        }));
                }
            }
            if let Some(index) = junction_index(g, pkg.junctions.as_deref()) {
                for &k in rules {
                    let Some(r) = index.rules.get(k as usize) else {
                        continue;
                    };
                    let (v, StoredRule::Patch(p)) = &*r else {
                        continue;
                    };
                    let Some(&at) = g.vertices.get(*v as usize) else {
                        continue;
                    };
                    // The surface's height: the road at the vertex (the
                    // terrain is settled just under it).
                    let y = ix
                        .at_vertex
                        .get(*v as usize)
                        .copied()
                        .filter(|y| !y.is_nan())
                        .or_else(|| pkg.height(at[0], at[1]))
                        .unwrap_or(f64::NAN);
                    s.patches.extend(patch_of(p, *v, at, y));
                }
            }
        }
        for i in 0..s.segs.len() {
            let sg = s.segs[i];
            for c in s.cells_near(sg.a, sg.b, sg.half + MAX_REACH_M) {
                s.cells[c].push(i as u32);
            }
        }
        if !s.tubes.is_empty() {
            s.tube_cells = vec![Vec::new(); n * n];
            for i in 0..s.tubes.len() {
                let v = s.tubes[i];
                for c in s.cells_near(v.a, v.b, v.half + MAX_REACH_M) {
                    s.tube_cells[c].push(i as u32);
                }
            }
        }
        s
    }

    /// The space for the structures of tile `key` (a bridge's railings,
    /// abutments, piers, arches; [`crate::bridge_clip`]) and its plants:
    /// [`Self::for_tile`] and the stored places within reach (a square drawn as one surface).
    pub fn for_structures(pkg: &WorldPackage, key: TileKey) -> Self {
        let mut s = Self::for_tile(pkg, key);
        s.water = WaterTile::of(pkg, key).and_then(|_| {
            Some(WaterAt {
                tile: pkg.look.water_detail.get(&key)?.clone(),
                origin: key.origin(f64::from(pkg.tile_size_m)),
                samples: pkg.samples,
            })
        });
        let Some(index) = pkg
            .graph
            .as_deref()
            .and_then(|g| junction_index(g, pkg.junctions.as_deref()))
        else {
            return s;
        };
        let size = f64::from(pkg.tile_size_m);
        let o = key.origin(size);
        let reach = 20.0 + MAX_REACH_M;
        let (lo, hi) = (
            [o[0] - reach, o[1] - reach],
            [o[0] + size + reach, o[1] + size + reach],
        );
        for i in 0..index.places.len() {
            // The outline's box first.
            let Some(b) = index.places.scan(i) else {
                continue;
            };
            if b.hi[0] < lo[0] || b.lo[0] > hi[0] || b.hi[1] < lo[1] || b.lo[1] > hi[1] {
                continue;
            }
            s.places
                .extend(PlaceSurf::of(i as u32, &index.places.at(i)));
        }
        s
    }

    fn cell_of(&self, v: f64, lo: f64) -> isize {
        ((v - lo) / CELL_M).floor() as isize
    }

    /// The cells within `r` of the segment `a` – `b`.
    fn cells_near(&self, a: [f64; 2], b: [f64; 2], r: f64) -> Vec<usize> {
        let mut out = Vec::new();
        let n = self.n as isize;
        let x0 = self.cell_of(a[0].min(b[0]) - r, self.lo[0]).max(0);
        let x1 = self.cell_of(a[0].max(b[0]) + r, self.lo[0]).min(n - 1);
        let z0 = self.cell_of(a[1].min(b[1]) - r, self.lo[1]).max(0);
        let z1 = self.cell_of(a[1].max(b[1]) + r, self.lo[1]).min(n - 1);
        let reach = r + CELL_M * std::f64::consts::FRAC_1_SQRT_2;
        for z in z0..=z1 {
            for x in x0..=x1 {
                let c = [
                    self.lo[0] + (x as f64 + 0.5) * CELL_M,
                    self.lo[1] + (z as f64 + 0.5) * CELL_M,
                ];
                if seg_dist(c, a, b).0 <= reach {
                    out.push(z as usize * self.n + x as usize);
                }
            }
        }
        out
    }

    fn items(&self, p: [f64; 2]) -> &[u32] {
        self.cell_at(p).map_or(&[], |c| &self.cells[c])
    }

    /// The tunnels' insides near `p`.
    fn tubes_near(&self, p: [f64; 2]) -> impl Iterator<Item = &Volume> {
        let c = if self.tube_cells.is_empty() {
            None
        } else {
            self.cell_at(p)
        };
        c.map_or(&[][..], |c| &self.tube_cells[c])
            .iter()
            .map(|&i| &self.tubes[i as usize])
    }

    fn cell_at(&self, p: [f64; 2]) -> Option<usize> {
        let (x, z) = (
            self.cell_of(p[0], self.lo[0]),
            self.cell_of(p[1], self.lo[1]),
        );
        let n = self.n as isize;
        if x < 0 || z < 0 || x >= n || z >= n {
            return None;
        }
        Some(z as usize * self.n + x as usize)
    }

    /// How a thing of `shape` standing at `foot` reaches into a tunnel's
    /// clear profile (a tube, a box, a gallery) or stands in the cut in
    /// front of its portal ([`Volume::hit`]); `None`: it does not – like
    /// the forest on the hill over it. What reaches in under a roof comes
    /// before what stands in a cut, the deepest first.
    pub fn in_tunnel(
        &self,
        foot: [f64; 3],
        shape: &PlantShape,
    ) -> Option<(crate::tunnels::space::Hit, RoadClass)> {
        self.tubes_near([foot[0], foot[2]])
            .filter_map(|v| v.hit(foot, shape).map(|h| (h, v.class)))
            .max_by(|a, b| (b.0.outside.cmp(&a.0.outside)).then(a.0.by_m.total_cmp(&b.0.by_m)))
    }

    /// The insides of the tunnels within reach of the tile.
    pub fn tunnels(&self) -> &[Volume] {
        &self.tubes
    }

    /// The worst conflict of a plant of `shape` standing at `foot` (x, y,
    /// z, package metres) with the road surfaces ([`PlantShape::need`]);
    /// `None`: it is off the road. What reaches into a tunnel comes first
    /// ([`Self::in_tunnel`]): it stands under a roof whatever the road
    /// there says.
    pub fn conflict(&self, foot: [f64; 3], shape: &PlantShape) -> Option<Conflict> {
        let tunnel = self.in_tunnel(foot, shape).map(|(h, class)| {
            let surface = if h.outside {
                OnSurface::Road(class)
            } else {
                OnSurface::Tunnel(class)
            };
            Conflict {
                surface,
                part: h.part,
                at: h.at,
                by_m: h.by_m,
                edge_m: h.edge_m,
            }
        });
        match tunnel {
            Some(c) if matches!(c.surface, OnSurface::Tunnel(_)) => Some(c),
            t => self.road_conflict(foot, shape, t),
        }
    }

    /// [`Self::conflict`] for an OSM-mapped tree: it stands where it is
    /// mapped, also over a tunnel with little ground on it (the street
    /// trees on a covered road, Santa Cruz de Tenerife); only one whose
    /// foot is inside the tube is in the tunnel.
    pub fn mapped_conflict(&self, foot: [f64; 3], shape: &PlantShape) -> Option<Conflict> {
        let inside = self
            .tubes_near([foot[0], foot[2]])
            .any(|v| v.hit(foot, shape).is_some_and(|h| h.foot_inside));
        if inside {
            self.conflict(foot, shape)
        } else {
            self.road_conflict(foot, shape, None)
        }
    }

    /// The conflict with the road surfaces, or `worst` if that is worse.
    fn road_conflict(
        &self,
        foot: [f64; 3],
        shape: &PlantShape,
        mut worst: Option<Conflict>,
    ) -> Option<Conflict> {
        let p = [foot[0], foot[2]];
        let mut consider = |c: Conflict| {
            if worst.is_none_or(|w| c.by_m > w.by_m) {
                worst = Some(c);
            }
        };
        let judge = |edge: f64, ry: f64, surface: OnSurface, at: [f64; 2]| -> Option<Conflict> {
            // Unknown height: as if level with the foot.
            let need = shape.need(if ry.is_nan() { 0.0 } else { ry - foot[1] })?;
            if edge >= need {
                return None;
            }
            let trunk = shape.trunk_m > 0.0 && edge < shape.trunk_m + TRUNK_CLEAR_M;
            Some(Conflict {
                surface,
                part: if trunk {
                    Part::Trunk
                } else if edge < 0.0 {
                    Part::Surface
                } else {
                    Part::Crown
                },
                at,
                by_m: need - edge,
                edge_m: edge,
            })
        };
        for &i in self.items(p) {
            let s = &self.segs[i as usize];
            let (d, t, c) = seg_dist(p, s.a, s.b);
            let edge = d - s.half;
            if edge >= MAX_REACH_M {
                continue;
            }
            let ry = s.ya + (s.yb - s.ya) * t;
            if let Some(c) = judge(edge, ry, OnSurface::Road(s.class), c) {
                consider(c);
            }
        }
        {
            for pa in &self.patches {
                if p[0] < pa.lo[0] - MAX_REACH_M
                    || p[0] > pa.hi[0] + MAX_REACH_M
                    || p[1] < pa.lo[1] - MAX_REACH_M
                    || p[1] > pa.hi[1] + MAX_REACH_M
                {
                    continue;
                }
                let n = pa.ring.len();
                let (mut d, mut at) = (f64::MAX, pa.ring[0]);
                for k in 0..n {
                    let (dk, _, ck) = seg_dist(p, pa.ring[k], pa.ring[(k + 1) % n]);
                    if dk < d {
                        (d, at) = (dk, ck);
                    }
                }
                let edge = if inside(&pa.ring, p) { -d } else { d };
                if let Some(c) = judge(edge, pa.y, OnSurface::Junction, at) {
                    consider(c);
                }
            }
        }
        // A place (where they are loaded, [`Self::for_structures`]): only
        // what stands on it – its rim runs beside the roads' own.
        for pl in &self.places {
            if p[0] < pl.lo[0] || p[0] > pl.hi[0] || p[1] < pl.lo[1] || p[1] > pl.hi[1] {
                continue;
            }
            let (edge, at) = pl.edge(p);
            if edge < 0.0
                && let Some(c) = judge(edge, pl.height(p), OnSurface::Junction, at)
            {
                consider(c);
            }
        }
        worst
    }

    /// The nearest road to (x, z) whose surface lies within
    /// [`MAX_REACH_M`]: the nearest point of its centre line and the
    /// distance to its surface's edge (negative: on it). The entrance side
    /// of a building faces it (spec 4.8.11 Q1 (a)).
    pub fn nearest(&self, p: [f64; 2]) -> Option<([f64; 2], f64)> {
        let mut best: Option<([f64; 2], f64)> = None;
        for &i in self.items(p) {
            let s = &self.segs[i as usize];
            let (d, _, c) = seg_dist(p, s.a, s.b);
            let edge = d - s.half;
            if edge < MAX_REACH_M && best.is_none_or(|b| edge < b.1) {
                best = Some((c, edge));
            }
        }
        best
    }

    /// Whether a plant of `shape` may stand at `foot`: off the roads and
    /// out of the detailed water.
    pub fn clear(&self, foot: [f64; 3], shape: &PlantShape) -> bool {
        !self.in_water([foot[0], foot[2]], shape.trunk_m) && self.conflict(foot, shape).is_none()
    }

    /// Whether a trunk of radius `trunk_m` at `p` stands in the tile's
    /// detailed water (0: a plant without a trunk, by its foot alone). The
    /// plain ribbons do not count.
    pub fn in_water(&self, p: [f64; 2], trunk_m: f64) -> bool {
        self.water.as_ref().is_some_and(|w| {
            let r = if trunk_m > 0.0 {
                trunk_m + WATER_CLEAR_M
            } else {
                0.0
            };
            w.tile.wet(
                w.samples,
                (p[0] - w.origin[0]) as f32,
                (p[1] - w.origin[1]) as f32,
                r as f32,
            )
        })
    }

    /// Whether detailed water lies in the square of side `side` round `p`
    /// (a field's cell).
    pub fn water_in(&self, p: [f64; 2], side: f64) -> bool {
        self.water.as_ref().is_some_and(|w| {
            let at = |s: f64| [0, 1].map(|i| (p[i] - w.origin[i] + s * side / 2.0) as f32);
            w.tile.wet_box(w.samples, at(-1.0), at(1.0))
        })
    }

    /// Whether anything of the road lies within `r` metres of (x, z) at
    /// any height (a cheap first test: plants farther away are clear).
    pub fn near(&self, p: [f64; 2], r: f64) -> bool {
        self.items(p).iter().any(|&i| {
            let s = &self.segs[i as usize];
            seg_dist(p, s.a, s.b).0 - s.half < r
        }) || self
            .tubes_near(p)
            .any(|v| v.nearest(p).0 - v.half - crate::tunnels::LINING_M < r)
            || self.patches.iter().any(|pa| {
                p[0] > pa.lo[0] - r
                    && p[0] < pa.hi[0] + r
                    && p[1] > pa.lo[1] - r
                    && p[1] < pa.hi[1] + r
            })
    }
}

/// A carriageway or junction surface a structure would stand on (a
/// bridge's railing, abutment or pier; decision 2026-12-20: no wall,
/// railing or pillar on a road surface, [`crate::bridge_clip`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SurfaceHit {
    /// The graph edge whose carriageway it is (`None`: a junction
    /// surface) …
    pub edge: Option<u32>,
    /// … or the vertex of the junction surface …
    pub vertex: Option<u32>,
    /// … or the stored place (its index in the section `JNCT`'s places).
    pub place: Option<u32>,
    /// The nearest point of the edge's centre line or the surface's
    /// outline (x, z).
    pub at: [f64; 2],
    /// The point's distance from the carriageway's edge (negative: on it).
    pub edge_m: f64,
    /// The surface's height there (`NAN`: unknown).
    pub y: f64,
}

impl RoadSpace {
    /// The space for what lies loose on the ground of tile `key` (rocks,
    /// shrubs, tufts): [`Self::for_structures`] and the tunnels' roads, in
    /// whose cut portals and shallow tubes a rock of the ground above
    /// would hang ([`Self::carriageway_hit`]'s heights tell the two apart).
    pub fn for_detail(pkg: &WorldPackage, key: TileKey) -> Self {
        let mut s = Self::for_structures(pkg, key);
        let Some(g) = pkg.graph.as_deref() else {
            return s;
        };
        // (The index knows only the tunnels' open stretches.)
        let size = f64::from(pkg.tile_size_m);
        let o = key.origin(size);
        for (i, e) in g.edges.iter().enumerate().filter(|(_, e)| e.tunnel) {
            for sg in carriageway_segs(e, i as u32) {
                let (lo, hi) = seg_box(&sg);
                if hi[0] < o[0] || hi[1] < o[1] || lo[0] > o[0] + size || lo[1] > o[1] + size {
                    continue;
                }
                let at = s.segs.len() as u32;
                for c in s.cells_near(sg.a, sg.b, sg.half + MAX_REACH_M) {
                    s.cells[c].push(at);
                }
                s.segs.push(sg);
            }
        }
        s
    }

    /// The nearest carriageway (a graph edge's width, without the kerb's
    /// lip [`EDGE_M`]), junction surface or stored place (a square drawn
    /// as one surface) whose edge lies less than `r`
    /// from (x, z) `p` at a height from `lo` to `hi` (unknown heights
    /// count), leaving out the edges `skip` names. A tile's own strips are
    /// left out: they are the graph's edges drawn, and the graph is whole
    /// in every package. `None`: nothing there.
    pub fn carriageway_hit(
        &self,
        p: [f64; 2],
        r: f64,
        lo: f64,
        hi: f64,
        skip: &dyn Fn(u32) -> bool,
    ) -> Option<SurfaceHit> {
        let mut best = self.way_hit(p, r, lo, hi, skip);
        let height_ok = |y: f64| y.is_nan() || (lo..=hi).contains(&y);
        for pa in &self.patches {
            if p[0] < pa.lo[0] - r
                || p[0] > pa.hi[0] + r
                || p[1] < pa.lo[1] - r
                || p[1] > pa.hi[1] + r
                || !height_ok(pa.y)
            {
                continue;
            }
            let n = pa.ring.len();
            let (mut d, mut at) = (f64::MAX, pa.ring[0]);
            for k in 0..n {
                let (dk, _, ck) = seg_dist(p, pa.ring[k], pa.ring[(k + 1) % n]);
                if dk < d {
                    (d, at) = (dk, ck);
                }
            }
            let edge = if inside(&pa.ring, p) { -d } else { d };
            if edge < r && best.is_none_or(|b| edge < b.edge_m) {
                best = Some(SurfaceHit {
                    edge: None,
                    vertex: Some(pa.vertex),
                    place: None,
                    at,
                    edge_m: edge,
                    y: pa.y,
                });
            }
        }
        for pl in &self.places {
            if p[0] < pl.lo[0] - r
                || p[0] > pl.hi[0] + r
                || p[1] < pl.lo[1] - r
                || p[1] > pl.hi[1] + r
            {
                continue;
            }
            let (edge, at) = pl.edge(p);
            if edge >= r || best.is_some_and(|b| edge >= b.edge_m) {
                continue;
            }
            let y = pl.height(p);
            if height_ok(y) {
                best = Some(SurfaceHit {
                    edge: None,
                    vertex: None,
                    place: Some(pl.index),
                    at,
                    edge_m: edge,
                    y,
                });
            }
        }
        best
    }

    /// [`Self::carriageway_hit`] of the graph's edges alone: the way itself
    /// where it runs through a junction surface or a place too.
    pub fn way_hit(
        &self,
        p: [f64; 2],
        r: f64,
        lo: f64,
        hi: f64,
        skip: &dyn Fn(u32) -> bool,
    ) -> Option<SurfaceHit> {
        let mut best: Option<SurfaceHit> = None;
        let height_ok = |y: f64| y.is_nan() || (lo..=hi).contains(&y);
        for &i in self.items(p) {
            let s = &self.segs[i as usize];
            if s.edge == NO_EDGE || skip(s.edge) {
                continue;
            }
            let (d, t, c) = seg_dist(p, s.a, s.b);
            let edge = d - (s.half - EDGE_M);
            let y = s.ya + (s.yb - s.ya) * t;
            if edge < r && height_ok(y) && best.is_none_or(|b| edge < b.edge_m) {
                best = Some(SurfaceHit {
                    edge: Some(s.edge),
                    vertex: None,
                    place: None,
                    at: c,
                    edge_m: edge,
                    y,
                });
            }
        }
        best
    }
}

// --- OSM-mapped trees (decision 2026-12-11, spec 4.6.1) -------------------------

/// Where an OSM-mapped tree that meets a road surface stands, by the
/// worst [`Conflict`] of its foot: on the carriageway of a road (beyond
/// the kerb's lip, [`EDGE_M`]), inside a junction surface (beyond the
/// lip), on the lip itself, or beside the surface (verge, sidewalk:
/// the trunk within [`TRUNK_CLEAR_M`] of the edge or the crown low over
/// the lane).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum MappedSpot {
    Carriageway,
    Junction,
    Kerb,
    Beside,
    /// Inside a tunnel, or its crown reaching in: never drawn there
    /// (2026-12-24).
    InTunnel,
}

impl MappedSpot {
    pub fn of(c: &Conflict) -> Self {
        if matches!(c.surface, OnSurface::Tunnel(_)) {
            Self::InTunnel
        } else if c.edge_m < -EDGE_M {
            match c.surface {
                OnSurface::Road(_) => Self::Carriageway,
                _ => Self::Junction,
            }
        } else if c.edge_m < 0.0 {
            Self::Kerb
        } else {
            Self::Beside
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Carriageway => "on a road's carriageway",
            Self::Junction => "inside a junction surface",
            Self::Kerb => "on the kerb's lip",
            Self::Beside => "beside the surface (verge, sidewalk)",
            Self::InTunnel => "inside a tunnel (left out)",
        }
    }

    /// Whether the foot is on the drawn driving surface (a road's
    /// carriageway or inside a junction surface): the case
    /// [`MAPPED_ON_CARRIAGEWAY`] decides.
    pub fn on_carriageway(self) -> bool {
        matches!(self, Self::Carriageway | Self::Junction)
    }
}

/// What an OSM-mapped tree whose foot is on the carriageway does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OnCarriageway {
    /// It stands exactly where mapped (P2 as decided on 2026-12-11).
    Exact,
    /// It is left out.
    LeaveOut,
    /// It is moved straight off the surface, its trunk
    /// [`TRUNK_CLEAR_M`] beyond the edge (left out when that spot is on
    /// a carriageway too).
    MoveOff,
}

/// The rule for OSM-mapped trees on the carriageway (decision 2026-12-11:
/// exactly where mapped, also on the road; a boundary round each – a
/// tree pit, a guard – comes in a later stage, spec 4.6.1). Off the
/// carriageway (kerb, verge, sidewalk, squares, islands) a mapped tree
/// always stands exactly where mapped. The one switch: builder, renderer,
/// server and check all follow it.
pub const MAPPED_ON_CARRIAGEWAY: OnCarriageway = OnCarriageway::Exact;

/// Where a tree of `shape` at `foot` landed against the road surfaces:
/// its [`MappedSpot`] and the conflict (the surface, the nearest point
/// of its centre line or edge, `edge_m`: the foot's distance from the
/// surface's edge, negative inside); `None`: clear of every road. For the
/// report and for the boundaries round OSM trees on a road surface (a
/// later stage, spec 4.6.1).
pub fn tree_spot(
    space: &RoadSpace,
    foot: [f64; 3],
    shape: &PlantShape,
) -> Option<(MappedSpot, Conflict)> {
    space
        .mapped_conflict(foot, shape)
        .map(|c| (MappedSpot::of(&c), c))
}

/// Where an OSM-mapped tree of `shape` mapped at `foot` stands
/// ([`MAPPED_ON_CARRIAGEWAY`]); `None`: left out.
pub fn mapped_tree_foot(
    pkg: &WorldPackage,
    space: &RoadSpace,
    foot: [f64; 3],
    shape: &PlantShape,
) -> Option<[f64; 3]> {
    mapped_tree_foot_with(MAPPED_ON_CARRIAGEWAY, pkg, space, foot, shape)
}

/// [`mapped_tree_foot`] under `rule`.
pub fn mapped_tree_foot_with(
    rule: OnCarriageway,
    pkg: &WorldPackage,
    space: &RoadSpace,
    foot: [f64; 3],
    shape: &PlantShape,
) -> Option<[f64; 3]> {
    let Some(c) = space.mapped_conflict(foot, shape) else {
        return Some(foot);
    };
    if MappedSpot::of(&c) == MappedSpot::InTunnel {
        return None;
    }
    if !MappedSpot::of(&c).on_carriageway() {
        return Some(foot);
    }
    match rule {
        OnCarriageway::Exact => Some(foot),
        OnCarriageway::LeaveOut => None,
        OnCarriageway::MoveOff => {
            let p = [foot[0], foot[2]];
            // Away from a road's centre line; out of a junction surface
            // through its nearest edge.
            let d = match c.surface {
                OnSurface::Road(_) => [p[0] - c.at[0], p[1] - c.at[1]],
                _ => [c.at[0] - p[0], c.at[1] - p[1]],
            };
            let n = crate::junction::len(d[0], d[1]);
            let d = if n > 1e-6 {
                [d[0] / n, d[1] / n]
            } else {
                [1.0, 0.0]
            };
            let by = -c.edge_m + shape.trunk_m.max(0.0) + TRUNK_CLEAR_M + 0.05;
            let (x, z) = (p[0] + d[0] * by, p[1] + d[1] * by);
            let y = pkg.height(x, z).map_or(foot[1], |h| h - 0.3);
            let to = [x, y, z];
            match space.mapped_conflict(to, shape) {
                Some(c)
                    if MappedSpot::of(&c).on_carriageway()
                        || MappedSpot::of(&c) == MappedSpot::InTunnel =>
                {
                    None
                }
                _ => Some(to),
            }
        }
    }
}

// --- The check -----------------------------------------------------------------

/// Where a plant comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Source {
    /// The tree grid by land use and measured cover ([`crate::trees`]).
    Grid,
    /// The provisional patches of packages without land use.
    Placeholder,
    /// An OSM `natural=tree` (section `VEGE`).
    MappedTree,
    /// A tree of an OSM `natural=tree_row`.
    TreeRow,
    /// A plantation's plant in a row (fruit trees, bananas, avocados).
    RowPlant,
    /// A vine or berry row.
    VineRow,
    /// A field's stand (maize, cereals, …).
    Stand,
    /// A mapped tree as the section `VEGE` stores it (also one the
    /// placement leaves out: older clients draw what is stored).
    StoredTree,
    /// A trunk the section `OBST` stores (the server's and the
    /// prediction's trees beside the roads: a tree cell or a planted tree).
    StoredTrunk,
}

impl Source {
    pub fn label(self) -> &'static str {
        match self {
            Self::Grid => "tree grid",
            Self::Placeholder => "placeholder trees",
            Self::MappedTree => "mapped tree",
            Self::TreeRow => "tree row",
            Self::RowPlant => "plantation row plant",
            Self::VineRow => "vine row",
            Self::Stand => "field stand",
            Self::StoredTree => "stored tree (VEGE)",
            Self::StoredTrunk => "stored trunk (OBST)",
        }
    }
}

impl Part {
    pub fn label(self) -> &'static str {
        match self {
            Self::Trunk => "trunk",
            Self::Surface => "on it",
            Self::Crown => "crown",
        }
    }
}

/// A plant as a package draws it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Placed {
    pub source: Source,
    pub foot: [f64; 3],
    pub shape: PlantShape,
    pub species: Option<Species>,
}

/// The vine rows' height and half width (m; `ocw-render::vegetation`).
pub fn vine_shape(region: crate::flora::FloraRegion) -> PlantShape {
    let h = if region == crate::flora::FloraRegion::Tenerife {
        1.1
    } else {
        1.6
    };
    PlantShape::hedge(h, 0.4)
}

/// The tallest field stand (maize, m).
pub const STAND_M: f64 = 2.5;

/// The points of a field cell (centre `c`, side `cs`) the test looks at:
/// its corners, edge middles and centre.
pub fn cell_points(c: [f64; 2], cs: f64) -> [[f64; 2]; 9] {
    let h = cs / 2.0;
    let mut out = [[0.0; 2]; 9];
    let mut i = 0;
    for dz in [-h, 0.0, h] {
        for dx in [-h, 0.0, h] {
            out[i] = [c[0] + dx, c[1] + dz];
            i += 1;
        }
    }
    out
}

/// Every plant tile `key` of `pkg` draws, as the renderer places it
/// (`ocw-render::vegetation::tile_plants`: the same sources, species and
/// scales; the near and far models stand at the same feet): the grid's
/// trees, the mapped trees, the plantations' rows (vine rows every metre)
/// and the fields' stands (each cell's [`cell_points`]).
pub fn tile_plants(pkg: &WorldPackage, key: TileKey) -> Vec<Placed> {
    let mut out = Vec::new();
    let Some(tile) = pkg.tiles.get(&key) else {
        return out;
    };
    let gt = crate::flora::GridTrees::of_tile(pkg, key);
    let f = |p: [f32; 3]| p.map(f64::from);
    for ((p, s), class) in crate::trees::classed_tree_sites(pkg, tile) {
        let (sp, scale) = gt.tree(pkg, class, p, s);
        out.push(Placed {
            source: if class.is_some() {
                Source::Grid
            } else {
                Source::Placeholder
            },
            foot: f(p),
            shape: PlantShape::of(sp, scale),
            species: Some(sp),
        });
    }
    for (foot, t) in crate::plantings::mapped_trees(pkg, key) {
        let (sp, scale) = gt.mapped(pkg, foot, &t);
        out.push(Placed {
            source: match t.source {
                crate::vegetation::TreeSource::Tree => Source::MappedTree,
                crate::vegetation::TreeSource::TreeRow => Source::TreeRow,
            },
            foot: f(foot),
            shape: PlantShape::of(sp, scale),
            species: Some(sp),
        });
    }
    let (runs, plants) = crate::plantings::tile_rows(pkg, key);
    for p in plants {
        out.push(Placed {
            source: Source::RowPlant,
            foot: f(p.pos),
            shape: PlantShape::of(p.species, p.scale * 0.8),
            species: Some(p.species),
        });
    }
    let vine = vine_shape(gt.region);
    for r in runs {
        let (a, b) = (r.a.map(f64::from), r.b.map(f64::from));
        let len = crate::junction::len(b[0] - a[0], b[1] - a[1]);
        let n = len.ceil().max(1.0) as usize;
        for k in 0..=n {
            let t = k as f64 / n as f64;
            let (x, z) = (a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t);
            let Some(y) = pkg.height(x, z) else { continue };
            out.push(Placed {
                source: Source::VineRow,
                foot: [x, y, z],
                shape: vine,
                species: None,
            });
        }
    }
    for (c, cs) in crate::plantings::stand_cells(pkg, key) {
        for [x, z] in cell_points(c, cs) {
            let Some(y) = pkg.height(x, z) else { continue };
            out.push(Placed {
                source: Source::Stand,
                foot: [x, y, z],
                shape: PlantShape::hedge(STAND_M, 0.0),
                species: None,
            });
        }
    }
    out
}

/// A stored trunk: only its centre counts (within [`TRUNK_CLEAR_M`] of the
/// surface's edge or on it).
fn trunk_only(height_m: f64) -> PlantShape {
    PlantShape {
        height_m,
        trunk_m: 1e-3,
        crown_m: 0.0,
        crown: Crown::Column { base: 1.0 },
    }
}

/// The height the check gives a tree cell's stored trunk (m): the cells
/// keep only the land class, not the tree's size, so the trunk counts as
/// a tall tree's.
pub const CELL_TRUNK_HEIGHT_M: f64 = 10.0;

/// The conflict of a trunk the section `OBST` stores at `p` (x, z), as
/// tall as `height_m`, with the road surfaces of `space`: only its centre
/// counts, at the ground's height there ([`trunk_only`]). `None`: off the
/// road (or no ground there). The one test of the stored trunks – the
/// check ([`tile_stored`]) and the world builder, which stores only the
/// trunks it passes (a low shrub may stand under a road's deck as drawn,
/// but a trunk the server keeps there would stand on the road above it:
/// the riders there collide with it).
pub fn stored_trunk_conflict(
    pkg: &WorldPackage,
    space: &RoadSpace,
    p: [f64; 2],
    height_m: f64,
) -> Option<Conflict> {
    let y = pkg.height(p[0], p[1])?;
    space.conflict([p[0], y, p[1]], &trunk_only(height_m))
}

/// What tile `key` of `pkg` stores of its trees: the mapped trees of
/// `VEGE` as stored and the trunks of `OBST` (tree cells, planted trees).
pub fn tile_stored(pkg: &WorldPackage, key: TileKey) -> Vec<Placed> {
    let mut out = Vec::new();
    let gt = crate::flora::GridTrees::of_tile(pkg, key);
    if let Some(v) = pkg.look.vegetation.as_ref().and_then(|v| v.tiles.get(&key)) {
        for t in &v.trees {
            let Some(y) = pkg.height(f64::from(t.pos[0]), f64::from(t.pos[1])) else {
                continue;
            };
            let foot = [t.pos[0], y as f32 - 0.3, t.pos[1]];
            let (sp, scale) = gt.mapped(pkg, foot, t);
            out.push(Placed {
                source: Source::StoredTree,
                foot: foot.map(f64::from),
                shape: PlantShape::of(sp, scale),
                species: Some(sp),
            });
        }
    }
    if let Some(o) = pkg.obstacles.as_ref().and_then(|o| o.tiles.get(&key)) {
        let side = crate::trees::cells_per_side(pkg.tile_size_m);
        let mut trunks: Vec<([f64; 2], f64)> = o
            .tree_cells(side)
            .map(|c| crate::trees::trunks_from_cells(key, pkg.tile_size_m, &c))
            .unwrap_or_default()
            .into_iter()
            .map(|(p, _)| (p, CELL_TRUNK_HEIGHT_M))
            .collect();
        trunks.extend(
            o.points
                .iter()
                .filter(|p| p.kind == crate::obstacles::ObstacleKind::PlantedTree)
                .map(|p| (p.pos.map(f64::from), f64::from(p.height_m))),
        );
        for (p, h) in trunks {
            let Some(y) = pkg.height(p[0], p[1]) else {
                continue;
            };
            out.push(Placed {
                source: Source::StoredTrunk,
                foot: [p[0], y, p[1]],
                shape: trunk_only(h),
                species: None,
            });
        }
    }
    out
}

/// A plant on a road: the plant and its conflict.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Violation {
    pub tile: TileKey,
    pub plant: Placed,
    pub conflict: Conflict,
}

impl Violation {
    /// Where it stands (for the OSM-mapped trees' report).
    pub fn spot(&self) -> MappedSpot {
        MappedSpot::of(&self.conflict)
    }
}

/// What the check found on one tile.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TileFindings {
    /// Plants tested.
    pub plants: usize,
    /// Plants on a road: each fails the build.
    pub violations: Vec<Violation>,
    /// OSM-mapped trees on or at a road (decision 2026-12-11: they stand
    /// where mapped and never fail the build; reported only).
    pub mapped: Vec<Violation>,
    /// Trunks `OBST` stores inside a tunnel (packages built before
    /// 2026-12-24): the apps and the server leave them out of the riders'
    /// reach there ([`crate::obstacles`]); a new build stores none.
    pub trunks_in_tunnels: usize,
    /// Generated plants standing in detailed water: each fails the build.
    pub in_water: Vec<InWater>,
    /// OSM-mapped trees there: where mapped, only counted.
    pub mapped_in_water: usize,
    /// Plants standing on a plain stream's ribbon, the mapped trees apart:
    /// counted, no failure (a stream without a bed is only a strip on the
    /// ground).
    pub on_ribbons: std::collections::BTreeMap<Source, usize>,
}

/// A generated plant standing in detailed water.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct InWater {
    pub tile: TileKey,
    pub plant: Placed,
}

/// Whether `source` is an OSM-mapped tree (a `natural=tree`, a tree
/// row's tree, or one of them as `VEGE` stores it).
pub fn is_mapped(source: Source) -> bool {
    matches!(
        source,
        Source::MappedTree | Source::TreeRow | Source::StoredTree
    )
}

/// The plants on the roads of tile `key` ([`tile_plants`] and
/// [`tile_stored`] against [`RoadSpace::for_structures`]), the OSM-mapped trees
/// (and the trunks `OBST` stores at their feet) apart.
pub fn tile_violations(pkg: &WorldPackage, key: TileKey) -> TileFindings {
    let space = RoadSpace::for_structures(pkg, key);
    let plants = tile_all(pkg, key);
    let lines = pkg
        .look
        .water_lines
        .as_ref()
        .and_then(|w| w.tiles.get(&key));
    let mut out = TileFindings {
        plants: plants.len(),
        ..Default::default()
    };
    for (plant, mapped) in plants {
        let p = [plant.foot[0], plant.foot[2]];
        // The foot itself: the margin is the placement's.
        if space.in_water(p, 0.0) {
            if !mapped {
                out.in_water.push(InWater { tile: key, plant });
            } else if plant.source != Source::StoredTrunk && plant.source != Source::StoredTree {
                out.mapped_in_water += 1;
            }
        } else if !mapped
            && lines.is_some_and(|l| {
                l.iter().any(|l| {
                    l.nearest(p[0] as f32, p[1] as f32)
                        .is_some_and(|(d, _, half)| d < half)
                })
            })
        {
            *out.on_ribbons.entry(plant.source).or_default() += 1;
        }
        let conflict = if mapped {
            space.mapped_conflict(plant.foot, &plant.shape)
        } else {
            space.conflict(plant.foot, &plant.shape)
        };
        let Some(conflict) = conflict else { continue };
        if plant.source == Source::StoredTrunk && matches!(conflict.surface, OnSurface::Tunnel(_)) {
            out.trunks_in_tunnels += 1;
            continue;
        }
        let v = Violation {
            tile: key,
            plant,
            conflict,
        };
        if mapped {
            out.mapped.push(v);
        } else {
            out.violations.push(v);
        }
    }
    out
}

/// Every plant of tile `key`, drawn or stored ([`tile_plants`],
/// [`tile_stored`]), with whether it is an OSM-mapped tree (or the trunk
/// `OBST` stores at its foot).
pub fn tile_all(pkg: &WorldPackage, key: TileKey) -> Vec<(Placed, bool)> {
    let mut plants = tile_plants(pkg, key);
    let bits = |f: [f64; 3]| ((f[0] as f32).to_bits(), (f[2] as f32).to_bits());
    // The trunks OBST stores for the mapped trees (planted points at the
    // mapped trees' feet) count as mapped trees.
    let mapped_feet: std::collections::HashSet<(u32, u32)> = plants
        .iter()
        .filter(|p| is_mapped(p.source))
        .map(|p| bits(p.foot))
        .collect();
    plants.extend(tile_stored(pkg, key));
    plants
        .into_iter()
        .map(|p| {
            let mapped = is_mapped(p.source)
                || (p.source == Source::StoredTrunk && mapped_feet.contains(&bits(p.foot)));
            (p, mapped)
        })
        .collect()
}

/// What the check found in a package.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Report {
    /// Plants tested.
    pub plants: usize,
    /// Plants on a road, in tile order (all of them): each fails the
    /// build.
    pub violations: Vec<Violation>,
    /// OSM-mapped trees on or at a road surface, standing where mapped
    /// (decision 2026-12-11): reported, never a failure.
    pub mapped: Vec<Violation>,
    /// [`TileFindings::trunks_in_tunnels`].
    pub trunks_in_tunnels: usize,
    /// [`TileFindings::in_water`].
    pub in_water: Vec<InWater>,
    /// [`TileFindings::mapped_in_water`].
    pub mapped_in_water: usize,
    /// [`TileFindings::on_ribbons`].
    pub on_ribbons: std::collections::BTreeMap<Source, usize>,
}

impl Report {
    /// The OSM-mapped trees left out because they would stand inside a
    /// tunnel.
    pub fn mapped_in_tunnels(&self) -> usize {
        self.mapped
            .iter()
            .filter(|v| v.plant.source == Source::StoredTree && v.spot() == MappedSpot::InTunnel)
            .count()
    }

    /// The plants inside a tunnel's clear profile.
    pub fn in_tunnels(&self) -> usize {
        self.violations
            .iter()
            .filter(|v| matches!(v.conflict.surface, OnSurface::Tunnel(_)))
            .count()
    }

    /// The count per (source, part).
    pub fn by_source(&self) -> std::collections::BTreeMap<(Source, Part), usize> {
        let mut m = std::collections::BTreeMap::new();
        for v in &self.violations {
            *m.entry((v.plant.source, v.conflict.part)).or_default() += 1;
        }
        m
    }

    /// The count per surface kind.
    pub fn by_surface(&self) -> std::collections::BTreeMap<OnSurface, usize> {
        let mut m = std::collections::BTreeMap::new();
        for v in &self.violations {
            *m.entry(v.conflict.surface).or_default() += 1;
        }
        m
    }

    /// The drawn OSM-mapped trees (sources [`Source::MappedTree`] and
    /// [`Source::TreeRow`], not their stored copies) on or at a road.
    pub fn mapped_drawn(&self) -> impl Iterator<Item = &Violation> {
        self.mapped
            .iter()
            .filter(|v| matches!(v.plant.source, Source::MappedTree | Source::TreeRow))
    }

    /// [`Report::mapped_drawn`] by where they stand.
    pub fn mapped_by_spot(&self) -> std::collections::BTreeMap<MappedSpot, usize> {
        let mut m = std::collections::BTreeMap::new();
        for v in self.mapped_drawn() {
            *m.entry(v.spot()).or_default() += 1;
        }
        m
    }
}

/// Checks every plant of every tile of `pkg` (on all cores natively).
pub fn check_package(pkg: &WorldPackage) -> Report {
    let keys: Vec<TileKey> = pkg.tiles.keys().copied().collect();
    let one = |key: TileKey| tile_violations(pkg, key);
    let mut r = Report::default();
    for f in crate::lamps::each_tile(&keys, &one) {
        r.plants += f.plants;
        r.violations.extend(f.violations);
        r.mapped.extend(f.mapped);
        r.trunks_in_tunnels += f.trunks_in_tunnels;
        r.in_water.extend(f.in_water);
        r.mapped_in_water += f.mapped_in_water;
        for (source, n) in f.on_ribbons {
            *r.on_ribbons.entry(source).or_default() += n;
        }
    }
    r
}

#[doc(hidden)]
pub mod fixture;

#[cfg(test)]
mod tests;
