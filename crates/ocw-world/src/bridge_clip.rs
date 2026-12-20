//! No wall, railing or pillar on a road surface (decision 2026-12-20):
//! a bridge's railings stop where they would enter another road's
//! carriageway or a junction surface – the arms of a roundabout whose ring
//! is a row of short bridge edges (Escaldes, Andorra, tags every ring
//! segment `bridge=yes`), a side road joining a deck – and no abutment or
//! pier stands on a carriageway below. One test, used by the world
//! builder to cut the railings back ([`clip_bridges`], stored in section
//! `BRRL`, [`crate::bridges::Bridge::rails`]) and by the build check over
//! a finished package ([`structure_conflicts`]), so builder, renderer,
//! collisions and check cannot disagree: the mesh
//! ([`crate::bridges::bridge_mesh`]) and the obstacles draw and bound the
//! stored runs only.
//!
//! **The road surface** is that of the plant rule ([`crate::road_clear`],
//! [`RoadSpace::carriageway_hit`]): every graph edge's carriageway (its
//! width, at its profile's height) and the junction surfaces of section
//! `JNCT`.
//!
//! **The rule:**
//! - a **railing** (parapet, rail and posts) keeps [`RAIL_CLEAR_M`]
//!   beyond its own thickness from every carriageway and junction surface
//!   lying from [`BELOW_M`] under its foot to its top – except its own
//!   road's and that of the bridge edge continuing it at a vertex (the
//!   next segment of a bridge split into several ways or of a bridged
//!   ring: the one with the smallest turn, at most [`CONTINUE_TURN_DEG`]);
//!   where it would come nearer, it is cut, and runs shorter than
//!   [`MIN_RUN_M`] are left out. A railing where no road meets the deck
//!   stays full length;
//! - an **abutment** or a **pier** keeps [`RAIL_CLEAR_M`] from every
//!   carriageway lying from [`BELOW_M`] under its foot to its top (a road
//!   under the deck): it is left out where it would not (the deck spans
//!   on). Its own road is above it.

use std::collections::{HashMap, HashSet};

use crate::bridges::{
    Bridge, DECK_TOP_BELOW_M, FOUNDATION_M, KERB_M, PARAPET_H_M, PARAPET_T_M, RAIL_H_M, RailRuns,
    Railing,
};
use crate::graph::RoadGraph;
use crate::package::{TileKey, WorldPackage};
use crate::road_clear::{RoadSpace, SurfaceHit};

/// A railing, abutment or pier keeps this far from a carriageway (m).
pub const RAIL_CLEAR_M: f64 = 0.3;
/// A surface lying this far under a railing's foot or more is no conflict
/// (the deck stands over it; m).
pub const BELOW_M: f64 = 0.5;
/// The build check ([`structure_conflicts`]) lets a structure come this
/// much nearer than [`RAIL_CLEAR_M`] (the clip's samples are
/// [`STEP_M`] apart; m).
pub const CHECK_SLACK_M: f64 = 0.05;
/// The railings are tested every this many metres along the deck.
pub const STEP_M: f32 = 0.1;
/// Railing runs shorter than this are left out (m).
pub const MIN_RUN_M: f32 = 0.5;
/// The bridge edge at a vertex that continues a bridge (its railings
/// join) turns at most this much from it (degrees).
pub const CONTINUE_TURN_DEG: f64 = 60.0;

/// What a structure is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StructurePart {
    /// The railing on side 0 (left) or 1 (right) of the deck's direction.
    Railing(usize),
    /// The abutment at the deck's start (0) or end (1).
    Abutment(usize),
    /// The pier of this index.
    Pier(usize),
}

/// A structure of a bridge on a road surface.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StructureConflict {
    /// The bridge: its tile and index in the tile's list, its OSM way.
    pub tile: TileKey,
    pub index: usize,
    pub osm_way: i64,
    pub part: StructurePart,
    /// Where (x, y, z; for a railing its centre line at the deck top).
    pub at: [f64; 3],
    pub hit: SurfaceHit,
}

/// What [`clip_bridges`] changed.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ClipStats {
    /// Bridges with a railing cut back, and the railing length cut (m).
    pub bridges_cut: usize,
    pub railing_cut_m: f64,
    pub abutments_dropped: usize,
    pub piers_dropped: usize,
}

impl ClipStats {
    pub fn summary(&self) -> String {
        format!(
            "{} bridge(s) with railings cut back at junctions ({:.1} m of railing), {} abutment(s) and {} pier(s) on a road left out",
            self.bridges_cut, self.railing_cut_m, self.abutments_dropped, self.piers_dropped
        )
    }
}

/// The road spaces of the tiles the structures stand in.
struct Spaces<'a> {
    pkg: &'a WorldPackage,
    map: HashMap<TileKey, RoadSpace>,
}

impl<'a> Spaces<'a> {
    fn new(pkg: &'a WorldPackage) -> Self {
        Self {
            pkg,
            map: HashMap::new(),
        }
    }

    fn hit(
        &mut self,
        p: [f64; 2],
        r: f64,
        lo: f64,
        hi: f64,
        skip: &dyn Fn(u32) -> bool,
    ) -> Option<SurfaceHit> {
        let key = TileKey::containing(p, f64::from(self.pkg.tile_size_m));
        let pkg = self.pkg;
        self.map
            .entry(key)
            .or_insert_with(|| RoadSpace::for_tile(pkg, key))
            .carriageway_hit(p, r, lo, hi, skip)
    }
}

/// The graph edges a bridge's railings may meet without a conflict: its
/// own and the bridge edges continuing it at its ends.
struct Skips {
    by_id: HashMap<u64, usize>,
    /// (edge index, vertex) of every bridge end at a vertex.
    ends: HashSet<(usize, u32)>,
}

impl Skips {
    fn new(g: &RoadGraph, pkg: &WorldPackage) -> Self {
        let by_id: HashMap<u64, usize> = g
            .edges
            .iter()
            .enumerate()
            .map(|(i, e)| (e.id.0, i))
            .collect();
        let mut ends = HashSet::new();
        for b in pkg.bridges.iter().flat_map(|t| t.values().flatten()) {
            let Some(&ei) = by_id.get(&b.edge.0) else {
                continue;
            };
            for (_, v) in end_vertices(g, ei, b) {
                if let Some(v) = v {
                    ends.insert((ei, v));
                }
            }
        }
        Self { by_id, ends }
    }

    /// The own edge's index and the continuing edges of bridge `b`.
    fn of(&self, g: &RoadGraph, adj: &[Vec<usize>], b: &Bridge) -> Option<(usize, Vec<u32>)> {
        let &ei = self.by_id.get(&b.edge.0)?;
        let mut keep = vec![ei as u32];
        for (k, v) in end_vertices(g, ei, b) {
            let Some(v) = v else { continue };
            // Arriving at the vertex along the deck.
            let n = b.points.len();
            let (a, c) = if k == 0 {
                (b.points[1], b.points[0])
            } else {
                (b.points[n - 2], b.points[n - 1])
            };
            let arrive = [f64::from(c[0] - a[0]), f64::from(c[2] - a[2])];
            let mut best: Option<(f64, usize)> = None;
            for &o in adj.get(v as usize).into_iter().flatten() {
                if o == ei || !self.ends.contains(&(o, v)) {
                    continue;
                }
                let e = &g.edges[o];
                if e.points.len() < 2 {
                    continue;
                }
                let m = e.points.len();
                let leave = if e.from.0 == v {
                    [
                        e.points[1][0] - e.points[0][0],
                        e.points[1][1] - e.points[0][1],
                    ]
                } else {
                    [
                        e.points[m - 2][0] - e.points[m - 1][0],
                        e.points[m - 2][1] - e.points[m - 1][1],
                    ]
                };
                let turn = angle(arrive, leave);
                if turn <= CONTINUE_TURN_DEG.to_radians() && best.is_none_or(|(t, _)| turn < t) {
                    best = Some((turn, o));
                }
            }
            if let Some((_, o)) = best {
                keep.push(o as u32);
            }
        }
        Some((ei, keep))
    }
}

fn angle(a: [f64; 2], b: [f64; 2]) -> f64 {
    let (la, lb) = (a[0].hypot(a[1]), b[0].hypot(b[1]));
    if la < 1e-9 || lb < 1e-9 {
        return std::f64::consts::PI;
    }
    ((a[0] * b[0] + a[1] * b[1]) / (la * lb))
        .clamp(-1.0, 1.0)
        .acos()
}

/// The graph vertices the deck's start and end lie on (`None`: the deck
/// ends inside its edge, a detected span).
fn end_vertices(g: &RoadGraph, ei: usize, b: &Bridge) -> [(usize, Option<u32>); 2] {
    let e = &g.edges[ei];
    let near = |p: [f32; 3], v: u32| {
        g.vertices
            .get(v as usize)
            .is_some_and(|q| (f64::from(p[0]) - q[0]).hypot(f64::from(p[2]) - q[1]) < 0.5)
    };
    let n = b.points.len();
    if n < 2 {
        return [(0, None), (1, None)];
    }
    let (s, t) = (b.points[0], b.points[n - 1]);
    [
        (0, near(s, e.from.0).then_some(e.from.0)),
        (1, near(t, e.to.0).then_some(e.to.0)),
    ]
}

/// A railing's footprint radius and height above the deck.
fn rail_shape(r: Railing) -> (f32, f64, f64) {
    match r {
        // Inset of the centre line, half thickness, height.
        Railing::Parapet => (
            PARAPET_T_M / 2.0,
            f64::from(PARAPET_T_M) / 2.0,
            f64::from(PARAPET_H_M),
        ),
        Railing::Rail => (0.1, 0.05, f64::from(RAIL_H_M)),
    }
}

/// The surface the railing of `side` meets `along` metres along the deck.
fn rail_hit(
    spaces: &mut Spaces<'_>,
    b: &Bridge,
    side: usize,
    along: f32,
    clear: f64,
    skip: &dyn Fn(u32) -> bool,
) -> Option<([f64; 3], SurfaceHit)> {
    let (inset, half_t, top) = rail_shape(b.railing);
    let sign = if side == 0 { -1.0 } else { 1.0 };
    let p = b.side_point(along, sign * (b.width_m / 2.0 + KERB_M - inset));
    let foot = f64::from(p[1] - DECK_TOP_BELOW_M);
    let at = [f64::from(p[0]), f64::from(p[1]), f64::from(p[2])];
    spaces
        .hit(
            [at[0], at[2]],
            half_t + clear,
            foot - BELOW_M,
            foot + top,
            skip,
        )
        .map(|h| (at, h))
}

/// The footprint (x, z corners) and the foot and top heights of the
/// abutment at end `k`, as [`crate::bridges::bridge_mesh`] draws it
/// (`None`: none drawn).
fn abutment_block(b: &Bridge, k: usize) -> Option<([[f32; 2]; 4], f32, f32)> {
    let half = b.width_m / 2.0 + KERB_M;
    let len = b.length_m();
    let s = if k == 0 { 0.0 } else { len };
    let (c, d) = b.at(s);
    let r = [-d[1], d[0]];
    let into = if k == 0 { -1.0 } else { 1.0 };
    let (l0, l1) = (s - into * 1.2, s + into * 1.0);
    let p = |along_off: f32, side: f32| {
        let t = along_off - s;
        [
            c[0] + d[0] * t + r[0] * side * (half + 0.3),
            c[2] + d[1] * t + r[1] * side * (half + 0.3),
        ]
    };
    let top = c[1] - DECK_TOP_BELOW_M - b.deck_m;
    let foot = b.abutment_foot_y[k] - FOUNDATION_M;
    (top - foot > 0.1).then(|| {
        (
            [p(l0, -1.0), p(l1, -1.0), p(l1, 1.0), p(l0, 1.0)],
            foot,
            top,
        )
    })
}

/// The footprint and heights of pier `i`, as drawn.
fn pier_block(b: &Bridge, i: usize) -> Option<([[f32; 2]; 4], f32, f32)> {
    let pier = b.piers.get(i)?;
    let half = b.width_m / 2.0 + KERB_M;
    let (c, d) = b.at(pier.along_m);
    let r = [-d[1], d[0]];
    let (hl, hw) = (0.7f32, (half * 0.75).max(1.0));
    let p = |a: f32, w: f32| [c[0] + d[0] * a + r[0] * w, c[2] + d[1] * a + r[1] * w];
    let top = b.at(pier.along_m).0[1] - DECK_TOP_BELOW_M - b.deck_m;
    let foot = pier.foot_y - FOUNDATION_M;
    (top - foot > 0.1).then(|| ([p(-hl, -hw), p(hl, -hw), p(hl, hw), p(-hl, hw)], foot, top))
}

/// The surface a block (footprint corners, foot, top) stands on: its
/// footprint sampled every 0.5 m.
fn block_hit(
    spaces: &mut Spaces<'_>,
    block: ([[f32; 2]; 4], f32, f32),
    clear: f64,
    skip: &dyn Fn(u32) -> bool,
) -> Option<([f64; 3], SurfaceHit)> {
    let (c, foot, top) = block;
    let c: Vec<[f64; 2]> = c
        .iter()
        .map(|p| [f64::from(p[0]), f64::from(p[1])])
        .collect();
    let (u, v) = (
        [c[1][0] - c[0][0], c[1][1] - c[0][1]],
        [c[3][0] - c[0][0], c[3][1] - c[0][1]],
    );
    let (nu, nv) = (
        (u[0].hypot(u[1]) / 0.5).ceil().max(1.0) as usize,
        (v[0].hypot(v[1]) / 0.5).ceil().max(1.0) as usize,
    );
    let (foot, top) = (f64::from(foot), f64::from(top));
    for i in 0..=nu {
        for j in 0..=nv {
            let (a, bb) = (i as f64 / nu as f64, j as f64 / nv as f64);
            let p = [
                c[0][0] + u[0] * a + v[0] * bb,
                c[0][1] + u[1] * a + v[1] * bb,
            ];
            if let Some(h) = spaces.hit(p, clear, foot - BELOW_M, top, skip) {
                return Some(([p[0], top, p[1]], h));
            }
        }
    }
    None
}

/// The along positions a railing is tested at: every [`STEP_M`] and the
/// end.
fn samples(len: f32) -> Vec<f32> {
    let n = (len / STEP_M).ceil().max(1.0) as usize;
    (0..=n).map(|k| (k as f32 * STEP_M).min(len)).collect()
}

/// Cuts the railings of `pkg`'s bridges back where they would enter
/// another road's carriageway or a junction surface, and leaves out the
/// abutments and piers that would stand on a carriageway (see the
/// module). Run once the graph, the junction surfaces and the bridges are
/// final.
pub fn clip_bridges(pkg: &mut WorldPackage) -> ClipStats {
    let mut st = ClipStats::default();
    let Some(g) = pkg.graph.clone() else {
        return st;
    };
    if pkg.bridges.is_none() {
        return st;
    }
    let adj = g.adjacency();
    let skips = Skips::new(&g, pkg);
    // Decide on the package as it is, then apply.
    type Change = (
        TileKey,
        usize,
        Option<[Vec<[f32; 2]>; 2]>,
        [bool; 2],
        Vec<usize>,
    );
    let mut changes: Vec<Change> = Vec::new();
    {
        let mut spaces = Spaces::new(pkg);
        for (key, list) in pkg.bridges.as_ref().expect("checked") {
            for (i, b) in list.iter().enumerate() {
                if b.points.len() < 2 {
                    continue;
                }
                let Some((ei, keep)) = skips.of(&g, &adj, b) else {
                    continue;
                };
                let rail_skip = |e: u32| keep.contains(&e);
                let own_skip = |e: u32| e as usize == ei;
                let len = b.length_m();
                let mut rails: RailRuns = [Vec::new(), Vec::new()];
                let mut cut = false;
                for (side, runs) in rails.iter_mut().enumerate() {
                    let mut start: Option<f32> = None;
                    let mut last = 0.0;
                    let mut any = false;
                    for s in samples(len) {
                        if rail_hit(&mut spaces, b, side, s, RAIL_CLEAR_M, &rail_skip).is_some() {
                            any = true;
                            if let Some(a) = start.take()
                                && last - a >= MIN_RUN_M
                            {
                                runs.push([a, last]);
                            }
                        } else {
                            start.get_or_insert(s);
                            last = s;
                        }
                    }
                    if let Some(a) = start
                        && last - a >= MIN_RUN_M
                    {
                        runs.push([a, last]);
                    }
                    if any {
                        cut = true;
                        let kept: f32 = runs.iter().map(|r| r[1] - r[0]).sum();
                        st.railing_cut_m += f64::from(len - kept);
                    } else {
                        *runs = vec![[0.0, len]];
                    }
                }
                let mut drop_abut = [false; 2];
                for (k, d) in drop_abut.iter_mut().enumerate() {
                    if let Some(block) = abutment_block(b, k) {
                        *d = block_hit(&mut spaces, block, RAIL_CLEAR_M, &own_skip).is_some();
                    }
                }
                let drop_piers: Vec<usize> = (0..b.piers.len())
                    .filter(|&p| {
                        pier_block(b, p).is_some_and(|bl| {
                            block_hit(&mut spaces, bl, RAIL_CLEAR_M, &own_skip).is_some()
                        })
                    })
                    .collect();
                if cut || drop_abut.iter().any(|d| *d) || !drop_piers.is_empty() {
                    changes.push((*key, i, cut.then_some(rails), drop_abut, drop_piers));
                }
            }
        }
    }
    let bridges = pkg.bridges.as_mut().expect("checked");
    for (key, i, rails, drop_abut, drop_piers) in changes {
        let Some(b) = bridges.get_mut(&key).and_then(|l| l.get_mut(i)) else {
            continue;
        };
        if rails.is_some() {
            st.bridges_cut += 1;
            b.rails = rails;
        }
        for (k, d) in drop_abut.into_iter().enumerate() {
            if d {
                // No abutment drawn (as where a bridge continues on the
                // next bridge edge: the foot above the deck).
                let s = if k == 0 { 0.0 } else { b.length_m() };
                b.abutment_foot_y[k] = b.at(s).0[1] + 1.0;
                st.abutments_dropped += 1;
            }
        }
        st.piers_dropped += drop_piers.len();
        let mut p = 0;
        b.piers.retain(|_| {
            p += 1;
            !drop_piers.contains(&(p - 1))
        });
    }
    st
}

/// Every railing, abutment and pier of `pkg`'s bridges, as drawn, that
/// stands on a road surface (see the module): what the build check
/// fails on. Empty for a package [`clip_bridges`] ran on.
pub fn structure_conflicts(pkg: &WorldPackage) -> Vec<StructureConflict> {
    let mut out = Vec::new();
    let (Some(g), Some(bridges)) = (pkg.graph.as_deref(), pkg.bridges.as_ref()) else {
        return out;
    };
    let adj = g.adjacency();
    let skips = Skips::new(g, pkg);
    let mut spaces = Spaces::new(pkg);
    for (key, list) in bridges {
        for (i, b) in list.iter().enumerate() {
            if b.points.len() < 2 {
                continue;
            }
            let Some((ei, keep)) = skips.of(g, &adj, b) else {
                continue;
            };
            let rail_skip = |e: u32| keep.contains(&e);
            let own_skip = |e: u32| e as usize == ei;
            let clear = RAIL_CLEAR_M - CHECK_SLACK_M;
            let mut push = |part, (at, hit): ([f64; 3], SurfaceHit)| {
                out.push(StructureConflict {
                    tile: *key,
                    index: i,
                    osm_way: b.osm_way,
                    part,
                    at,
                    hit,
                });
            };
            for side in 0..2 {
                for [from, to] in b.rail_runs(side) {
                    let hit = samples(to - from)
                        .into_iter()
                        .find_map(|s| rail_hit(&mut spaces, b, side, from + s, clear, &rail_skip));
                    if let Some(h) = hit {
                        push(StructurePart::Railing(side), h);
                    }
                }
            }
            for k in 0..2 {
                if let Some(h) =
                    abutment_block(b, k).and_then(|bl| block_hit(&mut spaces, bl, clear, &own_skip))
                {
                    push(StructurePart::Abutment(k), h);
                }
            }
            for p in 0..b.piers.len() {
                if let Some(h) =
                    pier_block(b, p).and_then(|bl| block_hit(&mut spaces, bl, clear, &own_skip))
                {
                    push(StructurePart::Pier(p), h);
                }
            }
        }
    }
    out
}
