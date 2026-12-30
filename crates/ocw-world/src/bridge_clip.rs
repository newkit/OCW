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
//!   lying from [`RAIL_BELOW_M`] under its foot to its top – except its own
//!   road's and that of the edge continuing its road at a vertex (the
//!   next segment of a bridge split into several ways or of a bridged
//!   ring, the road going on past the abutment: the one with the smallest
//!   turn, at most [`CONTINUE_TURN_DEG`]);
//!   where it would come nearer, it is cut, and runs shorter than
//!   [`MIN_RUN_M`] are left out, and so are the stubs a cut leaves
//!   ([`strips::without_stubs`]). A railing where no road meets the deck
//!   stays full length;
//! - where another way runs **beside** the deck, one whole barrier stands
//!   in the free strip between the two, or none ([`strips`]; section
//!   `BRSD`);
//! - an **abutment** or a **pier** keeps [`RAIL_CLEAR_M`] from every
//!   carriageway lying from [`BELOW_M`] under its foot to its top (a road
//!   under the deck): it is left out where it would not (the deck spans
//!   on). Its own road is above it;
//! - a **truss's sides** and a **covered bridge's posts and board walls**
//!   stand on the railing's line and follow its runs: the railing's test
//!   takes the envelope of both ([`side_shape`]);
//! - an **arch** (its body from the underside up to the deck) keeps
//!   [`RAIL_CLEAR_M`] from every carriageway from [`BELOW_M`] under its
//!   underside up to the deck: the two arches springing from a pier left
//!   out are joined into one, and an arch still standing on a road is left
//!   out (the deck spans on);
//! - a **suspension tower** keeps [`RAIL_CLEAR_M`] from every carriageway
//!   beside the deck: a suspension bridge with a tower on a road is drawn
//!   as a beam bridge (the towers are not stored apart).
//!
//! Since the build check (`world-builder walls-check`, decision
//! 2026-12-20) the road surface of the structures also has the stored
//! places (squares drawn as one surface, [`RoadSpace::for_structures`]).

use std::collections::HashMap;

pub mod strips;

use crate::bridges::{
    Arch, Bridge, BridgeSides, BridgeStructure, COVERED_WALL_M, DECK_TOP_BELOW_M, FOUNDATION_M,
    KERB_M, PARAPET_H_M, PARAPET_T_M, RAIL_H_M, RailRuns, Railing, SUSPENSION_TOWERS_AT,
    TRUSS_INSET_M, deck_bottom, suspension_tower_m, truss_height,
};
use crate::graph::RoadGraph;
use crate::package::{TileKey, WorldPackage};
use crate::road_clear::{RoadSpace, SurfaceHit};

/// A railing, abutment or pier keeps this far from a carriageway (m).
pub const RAIL_CLEAR_M: f64 = 0.3;
/// A surface lying this far under a railing's foot or more is no conflict
/// (the deck stands over it; m).
pub const BELOW_M: f64 = 0.5;
/// A railing's test reaches this far under its foot (m; 2026-12-21): a
/// junction surface or a place on the deck is shaped on its own and can
/// lie up to a metre lower than the deck, which the renderer settles under
/// it (`ocw_render::bridges::settled_deck`) – a railing there would stand
/// on the road. A road passing under the bridge lies lower still.
pub const RAIL_BELOW_M: f64 = 1.5;
/// The build check ([`structure_conflicts`]) lets a structure come this
/// much nearer than [`RAIL_CLEAR_M`] (the clip's samples are
/// [`STEP_M`] apart; m).
pub const CHECK_SLACK_M: f64 = 0.05;
/// The railings are tested every this many metres along the deck.
pub const STEP_M: f32 = 0.1;
/// Railing runs shorter than this are left out (m).
pub const MIN_RUN_M: f32 = 0.5;
/// The edge at a vertex that continues a bridge's road (its railings
/// join the next deck's, or end at the abutment) turns at most this much
/// from it (degrees).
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
    /// The arch of this index (its spandrels and underside, from the
    /// underside up to the deck).
    Arch(usize),
    /// A suspension bridge's tower: side * 2 + end.
    Tower(usize),
}

impl StructurePart {
    /// What it is, for reports (a railing of a truss or a covered bridge
    /// is its side's structure too: one envelope, [`side_shape`]).
    pub fn label(self, structure: BridgeStructure) -> &'static str {
        match (self, structure) {
            (Self::Railing(_), BridgeStructure::Truss) => "truss side",
            (Self::Railing(_), BridgeStructure::Covered) => "covered-bridge wall",
            (Self::Railing(_), _) => "railing",
            (Self::Abutment(_), _) => "abutment",
            (Self::Pier(_), _) => "pier",
            (Self::Arch(_), _) => "arch",
            (Self::Tower(_), _) => "tower",
        }
    }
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
    /// Arches joined over a pier left out, and arches left out (standing
    /// on a road: the deck spans on).
    pub arches_merged: usize,
    pub arches_dropped: usize,
    /// Suspension bridges with a tower on a road, drawn as beam bridges.
    pub suspensions_as_beams: usize,
    /// Sides with a barrier in the strip beside another way, sides left to
    /// the bigger way's barrier, decks ending at the bigger one's edge, and
    /// stubs of railing left out ([`strips`]).
    pub strips: usize,
    pub shared: usize,
    pub decks_narrowed: usize,
    pub stubs: usize,
}

impl ClipStats {
    pub fn summary(&self) -> String {
        format!(
            "{} bridge(s) with railings cut back at junctions ({:.1} m of railing), {} abutment(s) and {} pier(s) on a road left out, {} arch(es) joined over a pier left out, {} on a road left out, {} suspension bridge(s) with a tower on a road drawn as beam bridges; beside another way: {} side(s) with a barrier in the strip between them, {} left to the bigger way's, {} deck side(s) ending at the bigger one's; {} stub(s) of railing left out",
            self.bridges_cut,
            self.railing_cut_m,
            self.abutments_dropped,
            self.piers_dropped,
            self.arches_merged,
            self.arches_dropped,
            self.suspensions_as_beams,
            self.strips,
            self.shared,
            self.decks_narrowed,
            self.stubs
        )
    }
}

/// The road spaces of the tiles the structures stand in, the last asked for.
struct Spaces<'a> {
    pkg: &'a WorldPackage,
    map: HashMap<TileKey, RoadSpace>,
}

/// So many tiles' spaces are kept at once.
const SPACES: usize = 9;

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
        self.at(p).carriageway_hit(p, r, lo, hi, skip)
    }

    /// [`Self::hit`] of the ways alone, on junction surfaces and places too.
    fn way(
        &mut self,
        p: [f64; 2],
        r: f64,
        [lo, hi]: [f64; 2],
        skip: &dyn Fn(u32) -> bool,
    ) -> Option<SurfaceHit> {
        self.at(p).way_hit(p, r, lo, hi, skip)
    }

    fn at(&mut self, p: [f64; 2]) -> &RoadSpace {
        let key = TileKey::containing(p, f64::from(self.pkg.tile_size_m));
        let pkg = self.pkg;
        // The bridges come tile by tile: older tiles are not asked again.
        if self.map.len() >= SPACES && !self.map.contains_key(&key) {
            self.map.clear();
        }
        self.map
            .entry(key)
            .or_insert_with(|| RoadSpace::for_structures(pkg, key))
    }
}

/// The graph edges a bridge's railings may meet without a conflict: its
/// own and the edges continuing its road at its ends.
struct Skips {
    by_id: HashMap<u64, usize>,
}

/// What [`Skips::of`] tells of a bridge.
struct Own {
    /// Its edge.
    edge: usize,
    /// It and the edges continuing its road.
    keep: Vec<u32>,
    /// The edge continuing it at the deck's start and end.
    next: [Option<usize>; 2],
}

impl Skips {
    fn new(g: &RoadGraph) -> Self {
        let by_id: HashMap<u64, usize> = g
            .edges
            .iter()
            .enumerate()
            .map(|(i, e)| (e.id.0, i))
            .collect();
        Self { by_id }
    }

    /// The own edge's index and the continuing edges of bridge `b`.
    fn of(&self, g: &RoadGraph, adj: &[Vec<usize>], b: &Bridge) -> Option<Own> {
        let &ei = self.by_id.get(&b.edge.0)?;
        let mut keep = vec![ei as u32];
        let mut next = [None; 2];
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
                if o == ei {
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
                next[k] = Some(o);
            }
        }
        Some(Own {
            edge: ei,
            keep,
            next,
        })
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

/// What stands on a deck's side, as drawn: the railing (parapet, or rail
/// and posts) and the structure on its line – a truss's side, a covered
/// bridge's posts and board walls – one envelope: the inset of its centre
/// line from the deck's edge, its half thickness and its height above the
/// deck (m). Railing and structure follow the same runs
/// ([`Bridge::rails`], [`crate::bridges::bridge_mesh`]).
fn side_shape(b: &Bridge) -> (f32, f64, f64) {
    // (outer face, inner face) from the deck's edge, and the top.
    let (mut outer, mut inner, mut top) = match b.railing {
        Railing::Parapet => (0.0f32, PARAPET_T_M, PARAPET_H_M),
        Railing::Rail => (0.05, 0.15, RAIL_H_M),
    };
    let mut with = |o: f32, i: f32, t: f32| {
        outer = outer.min(o);
        inner = inner.max(i);
        top = top.max(t);
    };
    match b.structure {
        // Chords 0.3 m wide on the line TRUSS_INSET_M inside the edge.
        BridgeStructure::Truss => with(
            TRUSS_INSET_M - 0.15,
            TRUSS_INSET_M + 0.15,
            truss_height(b.length_m()),
        ),
        // Posts 0.2 m square to the eaves.
        BridgeStructure::Covered => with(TRUSS_INSET_M - 0.1, TRUSS_INSET_M + 0.1, COVERED_WALL_M),
        _ => {}
    }
    (
        (outer + inner) / 2.0,
        f64::from(inner - outer) / 2.0,
        f64::from(top),
    )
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
    let (inset, half_t, top) = side_shape(b);
    let sign = if side == 0 { -1.0 } else { 1.0 };
    let p = b.side_point(along, sign * (b.width_m / 2.0 + KERB_M - inset));
    let foot = f64::from(p[1] - DECK_TOP_BELOW_M);
    let at = [f64::from(p[0]), f64::from(p[1]), f64::from(p[2])];
    spaces
        .hit(
            [at[0], at[2]],
            half_t + clear,
            foot - RAIL_BELOW_M,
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

/// `b` without the abutments and piers that stand in the clear profile
/// of a way of `ways` other than its own (`own`), as both apps draw it (decision
/// 2026-12-23, spec 4.8.6 *Rule: a way under a road stays open*): the
/// builder leaves them out of new packages ([`clip_bridges`]); this opens
/// the ways under the bridges of older ones. A pier that carries arches
/// stays (they would hang in the air). `None`: nothing stands there.
pub fn off_the_ways(
    b: &Bridge,
    ways: &crate::passages::LowerWays,
    own: &dyn Fn(u32) -> bool,
) -> Option<Bridge> {
    let on = |block: Option<([[f32; 2]; 4], f32, f32)>| {
        block.is_some_and(|(c, foot, top)| {
            let c = c.map(|p| p.map(f64::from));
            let h = (f64::from(foot) - BELOW_M, f64::from(top));
            let n = |a: usize| {
                let l = (c[a][0] - c[0][0]).hypot(c[a][1] - c[0][1]);
                (l / 0.25).ceil().max(1.0) as usize
            };
            let (nu, nv) = (n(1), n(3));
            (0..=nu).any(|i| {
                (0..=nv).any(|j| {
                    let (u, v) = (i as f64 / nu as f64, j as f64 / nv as f64);
                    let at = |k: usize| c[0][k] + (c[1][k] - c[0][k]) * u + (c[3][k] - c[0][k]) * v;
                    ways.stands_in([at(0), at(1)], h, 0.1, &|e| !own(e))
                })
            })
        })
    };
    let mut out = b.clone();
    if b.arches.is_empty() {
        let mut i = 0;
        out.piers.retain(|_| {
            i += 1;
            !on(pier_block(b, i - 1))
        });
    }
    for k in 0..2 {
        if on(abutment_block(b, k)) {
            // (Drawn as none, as the builder leaves one out.)
            let s = if k == 0 { 0.0 } else { b.length_m() };
            out.abutment_foot_y[k] = b.at(s).0[1] + 1.0;
        }
    }
    (out != *b).then_some(out)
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

/// The surface arch `a` of `b` stands on: its body – across the deck's
/// width, from the underside up to the deck's bottom – sampled every
/// 0.5 m, against the carriageways from [`BELOW_M`] under the underside
/// up to the deck's bottom (a road through the arch's opening passes
/// under it).
fn arch_hit(
    spaces: &mut Spaces<'_>,
    b: &Bridge,
    a: &Arch,
    clear: f64,
    skip: &dyn Fn(u32) -> bool,
) -> Option<([f64; 3], SurfaceHit)> {
    let span = (a.to_m - a.from_m).max(0.1);
    let half = b.width_m / 2.0 + KERB_M;
    let n = (span / 0.5).ceil().max(1.0) as usize;
    let across = (2.0 * half / 0.5).ceil().max(1.0) as usize;
    for j in 0..=n {
        let u = j as f32 / n as f32;
        let s = a.from_m + span * u;
        let (y, top) = (a.underside_y(u), deck_bottom(b, s));
        if top - y < 0.01 {
            continue;
        }
        let (c, d) = b.at(s);
        for k in 0..=across {
            let w = -half + 2.0 * half * k as f32 / across as f32;
            let p = [f64::from(c[0] - d[1] * w), f64::from(c[2] + d[0] * w)];
            if let Some(h) = spaces.hit(p, clear, f64::from(y) - BELOW_M, f64::from(top), skip) {
                return Some(([p[0], f64::from(y), p[1]], h));
            }
        }
    }
    None
}

/// The footprint and heights of a suspension bridge's tower `i` (side * 2
/// + end), as drawn (`None`: not a suspension bridge).
fn tower_block(b: &Bridge, i: usize) -> Option<([[f32; 2]; 4], f32, f32)> {
    if b.structure != BridgeStructure::Suspension || i > 3 {
        return None;
    }
    let len = b.length_m();
    let side = if i / 2 == 0 { -1.0 } else { 1.0 };
    let s = len * SUSPENSION_TOWERS_AT[i % 2];
    let half = b.width_m / 2.0 + KERB_M;
    let (c, d) = b.at(s);
    let r = [-d[1], d[0]];
    let m = [
        c[0] + r[0] * side * (half + 0.2),
        c[2] + r[1] * side * (half + 0.2),
    ];
    let h = 0.3f32;
    let p = |a: f32, w: f32| [m[0] + d[0] * a + r[0] * w, m[1] + d[1] * a + r[1] * w];
    Some((
        [p(-h, -h), p(h, -h), p(h, h), p(-h, h)],
        c[1] - b.deck_m,
        c[1] + suspension_tower_m(len),
    ))
}

/// The arches of `b` once the piers `dropped` are left out: the two
/// arches springing from a dropped pier joined into one (from the first's
/// start to the second's end, the lower springing, the higher crown), then
/// every arch still standing on a road left out. (arches, joined, left out).
fn arches_after(
    spaces: &mut Spaces<'_>,
    b: &Bridge,
    dropped: &[usize],
    skip: &dyn Fn(u32) -> bool,
) -> (Vec<Arch>, usize, usize) {
    let mut arches = b.arches.clone();
    arches.sort_by(|x, y| x.from_m.total_cmp(&y.from_m));
    let mut merged = 0;
    for &p in dropped {
        let Some(at) = b.piers.get(p).map(|q| q.along_m) else {
            continue;
        };
        let Some(i) = arches.iter().position(|a| (a.to_m - at).abs() < 0.5) else {
            continue;
        };
        if i + 1 < arches.len() && (arches[i + 1].from_m - at).abs() < 0.5 {
            let r = arches.remove(i + 1);
            let l = &mut arches[i];
            l.to_m = r.to_m;
            l.spring_y = l.spring_y.min(r.spring_y);
            l.crown_y = l.crown_y.max(r.crown_y);
            merged += 1;
        }
    }
    let before = arches.len();
    arches.retain(|a| arch_hit(spaces, b, a, RAIL_CLEAR_M, skip).is_none());
    let dropped_n = before - arches.len();
    (arches, merged, dropped_n)
}

/// The along positions a railing is tested at: every [`STEP_M`] and the
/// end.
fn samples(len: f32) -> Vec<f32> {
    let n = (len / STEP_M).ceil().max(1.0) as usize;
    (0..=n).map(|k| (k as f32 * STEP_M).min(len)).collect()
}

/// A bridge's sides as planned on their own.
struct Planned {
    key: TileKey,
    index: usize,
    own: Own,
    sides: [strips::Side; 2],
}

/// How the bridges lie to each other.
struct Neighbours<'a> {
    g: &'a RoadGraph,
    adj: &'a [Vec<usize>],
    bridges: &'a crate::bridges::Bridges,
    plans: &'a [Planned],
    /// The plans of the bridges on an edge.
    of_edge: HashMap<u32, Vec<usize>>,
    /// Of two edges (the lower number first) beside each other: how much
    /// higher the second lies where that is most (m).
    up: HashMap<(u32, u32), f64>,
}

impl<'a> Neighbours<'a> {
    fn new(
        g: &'a RoadGraph,
        adj: &'a [Vec<usize>],
        bridges: &'a crate::bridges::Bridges,
        plans: &'a [Planned],
    ) -> Self {
        let mut of_edge: HashMap<u32, Vec<usize>> = HashMap::new();
        let mut up: HashMap<(u32, u32), f64> = HashMap::new();
        for (k, p) in plans.iter().enumerate() {
            let own = p.own.edge as u32;
            of_edge.entry(own).or_default().push(k);
            for w in p.sides.iter().flat_map(|s| s.ways()) {
                let (at, v) = if own < w.edge {
                    ((own, w.edge), w.up)
                } else {
                    ((w.edge, own), -w.up)
                };
                let most = up.entry(at).or_insert(v);
                // (Of the same up and down the up: from either side alike.)
                if (v.abs(), v) > (most.abs(), *most) {
                    *most = v;
                }
            }
        }
        Self {
            g,
            adj,
            bridges,
            plans,
            of_edge,
            up,
        }
    }

    fn bridge(&self, k: usize) -> &'a Bridge {
        &self.bridges[&self.plans[k].key][self.plans[k].index]
    }

    /// `edge` and those before and behind it (at a deck's end the way beside
    /// may be found as the edge before or behind the bridge).
    fn road(&self, edge: u32) -> Vec<u32> {
        let e = &self.g.edges[edge as usize];
        let next = [e.from.0, e.to.0].map(|v| self.adj.get(v as usize).into_iter().flatten());
        let mut all = vec![edge];
        all.extend(next.into_iter().flatten().map(|&e| e as u32));
        all
    }

    fn bigger(&self, own: u32, e: u32) -> bool {
        use crate::junction::rank::Rank;
        Rank::strip(self.g, e as usize) < Rank::strip(self.g, own as usize)
    }

    /// Whether between `own` and the way of `e` that one's barrier stands:
    /// the higher way's where one lies clearly higher somewhere, else the
    /// bigger way's. From both ways the same.
    fn yields(&self, own: u32, e: u32) -> bool {
        let up = |e: u32| {
            let at = (own.min(e), own.max(e));
            let v = self.up.get(&at)?;
            Some(if own < e { *v } else { -*v })
        };
        let on_bridge = |e: &u32| self.of_edge.contains_key(e);
        let beside = if on_bridge(&e) {
            e
        } else {
            let mut near = self.road(e).into_iter();
            near.find(|n| *n != own && on_bridge(n) && up(*n).is_some())
                .unwrap_or(e)
        };
        match up(beside) {
            Some(v) if v.abs() > strips::SHARED_UP_M => v > 0.0,
            _ => self.bigger(own, beside),
        }
    }

    fn deck_of(&self, edge: u32, p: [f64; 2]) -> Option<f64> {
        self.of_edge.get(&edge)?.iter().find_map(|&k| {
            let b = self.bridge(k);
            let (d, y) = b.deck_near(p[0] as f32, p[1] as f32)?;
            (d <= b.width_m / 2.0 + KERB_M + 0.05).then_some(f64::from(y))
        })
    }

    /// How far the railing of `side` of bridge `k` goes on on the next decks
    /// beyond its end `end` (m; no farther than need be), as `drawn`.
    fn goes_on(&self, drawn: &[Bridge], k: usize, side: usize, end: usize) -> f32 {
        let (mut k, mut side, mut end, mut on) = (k, side, end, 0.0);
        for _ in 0..16 {
            let b = &drawn[k];
            let at = b.points[if end == 0 { 0 } else { b.points.len() - 1 }];
            let Some(next) = self.plans[k].own.next[end] else {
                break;
            };
            let meets = |k: &usize| {
                let p = &drawn[*k].points;
                [p[0], p[p.len() - 1]]
                    .iter()
                    .position(|q| crate::junction::len32(q[0] - at[0], q[2] - at[2]) < 0.5)
            };
            let on_it = self.of_edge.get(&(next as u32)).into_iter().flatten();
            let Some((n, from)) = on_it.filter_map(|n| Some((*n, meets(n)?))).next() else {
                break;
            };
            // (The same side of the way, whichever way the deck runs.)
            side = if from == end { 1 - side } else { side };
            let len = drawn[n].length_m();
            let runs = drawn[n].barriers(side);
            let run = runs.iter().find(|r| {
                if from == 0 {
                    r.from_m() < 0.05
                } else {
                    r.to_m() > len - 0.05
                }
            });
            let Some(l) = run.map(|r| r.to_m() - r.from_m()) else {
                break;
            };
            on += l;
            if on >= strips::LOOSE_M || l < len - 0.05 {
                break;
            }
            (k, end) = (n, 1 - from);
        }
        on
    }
}

/// So often the sides are decided anew with what the bridges around got.
const ROUNDS: usize = 8;

/// The sides of the bridges with those around them known: whose barrier
/// stands between two ways, and where a railing goes on on the next deck.
fn finish_sides(
    g: &RoadGraph,
    adj: &[Vec<usize>],
    bridges: &crate::bridges::Bridges,
    plans: &[Planned],
    st: &mut ClipStats,
) -> HashMap<(TileKey, usize), (Option<RailRuns>, BridgeSides)> {
    let near = Neighbours::new(g, adj, bridges, plans);
    let whole: Vec<Bridge> = (0..plans.len())
        .map(|k| Bridge {
            rails: None,
            sides: BridgeSides::default(),
            ..near.bridge(k).clone()
        })
        .collect();
    let round = |drawn: &[Bridge]| -> Vec<[strips::Done; 2]> {
        let mut standing = strips::Standing::new();
        for (p, b) in plans.iter().zip(drawn) {
            strips::stands(&mut standing, p.own.edge as u32, b);
        }
        let of = |(k, p): (usize, &Planned)| {
            let own = p.own.edge as u32;
            let others = |edge: u32| near.road(edge).into_iter().filter(move |&e| e != own);
            let around = strips::Around {
                yields: &|e| near.yields(own, e),
                walls: &|e| {
                    let from = others(e).filter(|&e| near.yields(own, e));
                    let all = from.filter_map(|e| standing.get(&e));
                    all.flatten().copied().collect()
                },
                bigger: &|e| near.bigger(own, e),
                deck: &|e, at| {
                    let mut from = others(e).filter(|&e| near.bigger(own, e));
                    from.find_map(|e| near.deck_of(e, at))
                },
            };
            [0, 1].map(|side| {
                let on = [0, 1].map(|end| near.goes_on(drawn, k, side, end));
                strips::finish(&whole[k], side, &p.sides[side], on, &around)
            })
        };
        plans.iter().enumerate().map(of).collect()
    };
    let drawn = |done: &[[strips::Done; 2]]| -> Vec<Bridge> {
        let of = |(b, d): (&Bridge, &[strips::Done; 2])| Bridge {
            rails: rails_of(b, d),
            sides: strips::sides_of(d.clone()),
            ..b.clone()
        };
        whole.iter().zip(done).map(of).collect()
    };
    let mut done = round(&whole);
    let mut now = drawn(&done);
    for _ in 1..ROUNDS {
        done = round(&now);
        let next = drawn(&done);
        let settled = next == now;
        now = next;
        if settled {
            break;
        }
    }
    let mut out = HashMap::new();
    for ((p, b), done) in plans.iter().zip(now).zip(&done) {
        for d in done {
            st.railing_cut_m += f64::from(b.length_m() - d.kept_m);
            st.strips += usize::from(!d.barriers.is_empty());
            st.shared += usize::from(d.shared);
            st.decks_narrowed += usize::from(!d.reach.is_empty());
            st.stubs += d.stubs;
        }
        out.insert((p.key, p.index), (b.rails, b.sides));
    }
    out
}

/// The runs on the usual line, where a side is not whole.
fn rails_of(b: &Bridge, done: &[strips::Done; 2]) -> Option<RailRuns> {
    let whole = || vec![[0.0, b.length_m()]];
    (done.iter().any(|d| d.runs.is_some()))
        .then(|| [0, 1].map(|k| done[k].runs.clone().unwrap_or_else(whole)))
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
    let skips = Skips::new(&g);
    // Decide on the package as it is, then apply.
    type Change = (
        TileKey,
        usize,
        Option<RailRuns>,
        BridgeSides,
        [bool; 2],
        Vec<usize>,
        Option<(Vec<Arch>, usize, usize)>,
        bool,
    );
    let mut changes: Vec<Change> = Vec::new();
    // The sides of every bridge on its own first: tile by tile, as the road
    // spaces are kept.
    let mut plans: Vec<Planned> = Vec::new();
    let sides = {
        let mut spaces = Spaces::new(pkg);
        for (key, list) in pkg.bridges.as_ref().expect("checked") {
            for (i, b) in list.iter().enumerate() {
                if b.points.len() < 2 {
                    continue;
                }
                let Some(own) = skips.of(&g, &adj, b) else {
                    continue;
                };
                let skip = |e: u32| own.keep.contains(&e);
                let side = [0, 1].map(|side| {
                    strips::plan(&mut spaces, &g, b, side, &skip, &mut |sp, s| {
                        rail_hit(sp, b, side, s, RAIL_CLEAR_M, &skip).is_some()
                    })
                });
                plans.push(Planned {
                    key: *key,
                    index: i,
                    own,
                    sides: side,
                });
            }
        }
        finish_sides(
            &g,
            &adj,
            pkg.bridges.as_ref().expect("checked"),
            &plans,
            &mut st,
        )
    };
    {
        let mut spaces = Spaces::new(pkg);
        for (key, list) in pkg.bridges.as_ref().expect("checked") {
            for (i, b) in list.iter().enumerate() {
                if b.points.len() < 2 {
                    continue;
                }
                let Some(Own { edge: ei, .. }) = skips.of(&g, &adj, b) else {
                    continue;
                };
                let own_skip = |e: u32| e as usize == ei;
                let (rails, side) = sides.get(&(*key, i)).cloned().unwrap_or_default();
                let cut = rails.is_some() || side != BridgeSides::default();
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
                let arches = if b.arches.is_empty() {
                    None
                } else {
                    let a = arches_after(&mut spaces, b, &drop_piers, &own_skip);
                    (a.1 > 0 || a.2 > 0).then_some(a)
                };
                // A suspension tower on a road: the bridge is drawn as a
                // beam bridge (its towers are not stored, so they cannot be
                // left out alone).
                let beam = (0..4).any(|t| {
                    tower_block(b, t).is_some_and(|bl| {
                        block_hit(&mut spaces, bl, RAIL_CLEAR_M, &own_skip).is_some()
                    })
                });
                if cut
                    || drop_abut.iter().any(|d| *d)
                    || !drop_piers.is_empty()
                    || arches.is_some()
                    || beam
                {
                    changes.push((*key, i, rails, side, drop_abut, drop_piers, arches, beam));
                }
            }
        }
    }
    let bridges = pkg.bridges.as_mut().expect("checked");
    for (key, i, rails, sides, drop_abut, drop_piers, arches, beam) in changes {
        let Some(b) = bridges.get_mut(&key).and_then(|l| l.get_mut(i)) else {
            continue;
        };
        if rails.is_some() {
            st.bridges_cut += 1;
            b.rails = rails;
        }
        b.sides = sides;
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
        if beam {
            b.structure = BridgeStructure::Beam;
            st.suspensions_as_beams += 1;
        }
        if let Some((a, merged, dropped)) = arches {
            b.arches = a;
            st.arches_merged += merged;
            st.arches_dropped += dropped;
        }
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
    let (Some(g), Some(bridges)) = (pkg.graph.as_deref(), pkg.bridges.as_ref()) else {
        return Vec::new();
    };
    let (adj, skips) = (g.adjacency(), Skips::new(g));
    let tiles: Vec<(&TileKey, &Vec<Bridge>)> = bridges.iter().collect();
    #[cfg(target_arch = "wasm32")]
    let workers = 1;
    #[cfg(not(target_arch = "wasm32"))]
    let workers = std::thread::available_parallelism().map_or(1, |n| n.get());
    let size = tiles.len().div_ceil(workers).max(1);
    let of = |tiles: &[_]| conflicts_of(pkg, g, &adj, &skips, tiles);
    if workers < 2 || tiles.len() < 2 {
        return of(&tiles);
    }
    std::thread::scope(|s| {
        let of = &of;
        let all: Vec<_> = (tiles.chunks(size))
            .map(|t| s.spawn(move || of(t)))
            .collect();
        all.into_iter()
            .flat_map(|w| w.join().expect("structures worker"))
            .collect()
    })
}

/// [`structure_conflicts`] of the bridges of `tiles`.
fn conflicts_of(
    pkg: &WorldPackage,
    g: &RoadGraph,
    adj: &[Vec<usize>],
    skips: &Skips,
    tiles: &[(&TileKey, &Vec<Bridge>)],
) -> Vec<StructureConflict> {
    let mut out = Vec::new();
    let mut spaces = Spaces::new(pkg);
    for &(key, list) in tiles {
        for (i, b) in list.iter().enumerate() {
            if b.points.len() < 2 {
                continue;
            }
            let Some(Own { edge: ei, keep, .. }) = skips.of(g, adj, b) else {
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
                if b.sides.barriers.iter().all(|r| usize::from(r.side) != side) {
                    continue;
                }
                let clear = strips::STRIP_CLEAR_M - CHECK_SLACK_M;
                for r in b.barriers(side) {
                    let hit = samples(r.to_m() - r.from_m()).into_iter().find_map(|s| {
                        let s = r.from_m() + s;
                        let at = [s, r.off_at(s)];
                        strips::barrier_hit(&mut spaces, b, r.railing, at, clear, &rail_skip)
                    });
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
            for (k, a) in b.arches.iter().enumerate() {
                if let Some(h) = arch_hit(&mut spaces, b, a, clear, &own_skip) {
                    push(StructurePart::Arch(k), h);
                }
            }
            for t in 0..4 {
                if let Some(h) =
                    tower_block(b, t).and_then(|bl| block_hit(&mut spaces, bl, clear, &own_skip))
                {
                    push(StructurePart::Tower(t), h);
                }
            }
        }
    }
    out
}
