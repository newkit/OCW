//! The check of the rule *a way under a road stays open* (decision
//! 2026-12-23, spec 4.8.6; `world-builder walls-check`, I25): the clear
//! profile of every way that passes under another road – its carriageway's
//! width, from its surface to its headroom, along the whole stretch under
//! the upper road and [`APPROACH_M`](ocw_world::passages::APPROACH_M)
//! before and behind it, the tunnels included – swept through everything drawn
//! there: the road dress's walls and verges and the other roads' surfaces
//! (the tiles as meshed for both apps), the bridges' structures, the
//! tunnels' tubes and portals, the openings' own walls and decks, and the
//! terrain where the cut leaves it standing.
//!
//! - [`CLOSED`]: something stands in the profile: a wall, an abutment, a
//!   portal, the ground, another road;
//! - [`NO_GAP`]: the two roads lie on each other less than a rider's height
//!   apart ([`MIN_GAP_M`]) – where they cross, or where one runs up or down
//!   along the other's edge (the Q1 of 4.8.6): the upper road itself
//!   closes the lower, only the heights or the outlines can open it;
//! - [`TUBES`]: another tunnel's tube stands in this one: twin tunnels
//!   mapped nearer to each other than they are wide;
//! - [`FORK`]: two arms of one junction, one so steep that it lies more
//!   than that under the other while their carriageways overlap, or two
//!   legs of a serpentine: no way passes under another, the heights are
//!   wrong;
//! - [`LOW`]: the upper road's deck, or the edge beside it, hangs into the
//!   profile, a rider's height ([`RIDER_M`]) or more above the way: it is
//!   open, its headroom short (the heights again; `crossing.clearance`,
//!   `crossing.short`).

use std::collections::{BTreeMap, BTreeSet};

use bevy::prelude::*;
use ocw_world::graph::Edge;
use ocw_world::passages::{AxisPoint, LowerWays, MIN_GAP_M, Passage, Stretches};
use ocw_world::road_layers::RoadLayers;
use ocw_world::{TileKey, WorldPackage};

use crate::junction_mesh::PackageJunctions;
use crate::package::MeshArrays;
use crate::road_mesh::Kind;
use crate::road_rules::{RuleFinding, RuleReport, Who};
use crate::tunnel::PackageTunnel;
use crate::tunnel_cut::{TunnelCut, inside};

/// Something stands in a passage's clear profile.
pub const CLOSED: &str = "passage.closed";
/// The upper road lies too near over the lower to pass at all.
pub const NO_GAP: &str = "passage.no_gap";
/// Two arms of one fork lie over each other: their heights' fault.
pub const FORK: &str = "passage.fork";
/// The tube of another tunnel stands in a tunnel: the two lie nearer to each
/// other than they are wide.
pub const TUBES: &str = "passage.tubes";
/// The deck over a passage hangs lower than its headroom.
pub const LOW: &str = "passage.low";

/// The parts of the upper road that never hang over a passage's approach.
const VERGE: &str = "verge";
const WALL: &str = "road dress wall";
const TERRAIN: &str = "terrain";
const ABUTMENT: &str = "bridge abutment";
const PIER: &str = "bridge pier";
const TUNNEL: &str = "tunnel";

/// What a rider needs to pass at all (m): a deck, a bridge's underside or
/// a road surface lower than this closes the way.
pub const RIDER_M: f64 = 1.9;

/// The profile keeps this far inside the carriageway's edges (m; as the
/// rule *no wall on a road*) …
const EDGE_M: f64 = 0.3;
/// … and starts this far above the surface (m; lower: the step of a verge
/// or a joint).
const FOOT_M: f64 = 0.15;
/// The deck's face stands at the upper road's edge, within this of it (m):
/// not in front of it.
const FACE_M: f64 = 0.3;
/// Another road's surface counts from this far above the lower one's (m;
/// lower: the junction surface or place the lower way runs into).
const SURFACE_M: f64 = 0.3;
/// The structure of the upper road reaches this far under its surface (m):
/// what hangs there is its deck.
const DECK_MAX_M: f64 = 1.05;
/// What stands within this of a road lying on the lane is that road's edge
/// (m).
const ON_IT_M: f64 = 1.0;
// (The dress of a road that lies on the lane lower than [`SURFACE_M`] is its
// edge right beside it, within [`EDGE_M`]: two tunnels mapped in each other,
// 0.28 m apart in front of the one's portal, Tenerife 24331330.)
/// A surface's edge lies up to this much lower than the surface beside it
/// (m): a road drawn so little over [`MIN_GAP_M`] lies on the lane, too.
const ON_IT_TOL_M: f64 = 0.15;
/// The verge and wall of a road whose surface lies on the lane reach this
/// far from it (in [`ON_IT_M`]).
const DRESS_M: i64 = 3;
/// Where another way meets the lower one at a vertex, its dress up to this
/// high is the joint's step, not something across the way (m).
const JOINT_UP_M: f64 = 0.6;
/// Triangles and the ground are probed this far apart (m).
const PROBE_M: f64 = 0.2;
/// The terrain's cuts are chosen anew every so many axis points.
const CUT_CHUNK: usize = 40;
/// A deck lower than the headroom by no more than this is not listed (m),
/// and one so little under [`RIDER_M`] does not close the way: the drawn
/// deck lies on its road's surface to within some centimetres.
const LOW_TOL_M: f64 = 0.05;

/// A drawn triangle that may stand in a passage.
#[derive(Debug, Clone, Copy)]
pub struct Obstacle {
    pub part: &'static str,
    pub who: Option<Who>,
    pub tri: [Vec3; 3],
    /// A road surface (counts from [`SURFACE_M`]).
    pub surface: bool,
    /// Of a way that meets the lower one at a vertex: where, and how near
    /// to it (m) its step there counts from [`JOINT_UP_M`] only.
    pub joint: Option<(Vec2, f32)>,
}

/// What stands in a passage's profile: one per class and part.
#[derive(Debug, Clone, PartialEq)]
pub struct Block {
    pub key: &'static str,
    pub part: &'static str,
    pub who: Option<Who>,
    /// Where, and how high above the lower way's surface it begins (m).
    pub at: Vec3,
    pub up: f64,
    /// How much of the carriageway's width and of the passage's length has
    /// something in it (m, 0.25 m cells).
    pub width: f64,
    pub length: f64,
}

/// Sweeps the clear profile of `p` – under the upper roads and on the
/// approaches, where their verges and retaining walls stand – through the
/// drawn `obstacles` and the terrain (`ground`, less `cut`); `ways`: the
/// roads there, for the upper one's height.
pub fn sweep(
    p: &Passage,
    ways: &LowerWays,
    obstacles: &[Obstacle],
    ground: &dyn Fn(f64, f64) -> Option<f64>,
    cut: &[TunnelCut],
) -> Vec<Block> {
    #[derive(Default)]
    struct Seen {
        low: Option<(f64, Vec3, Option<Who>)>,
        across: BTreeSet<i32>,
        along: BTreeSet<i32>,
    }
    let mut seen: BTreeMap<(&'static str, &'static str), Seen> = BTreeMap::new();
    let half = p.half - EDGE_M;
    if p.axis.len() < 2 || half <= 0.0 {
        return Vec::new();
    }
    // Where another road's drawn surface – a square of both roads, a
    // junction's – lies on the lane, by [`ON_IT_M`] squares: its edge there
    // is that road's, too.
    let spot = |x: f64, z: f64| [(x / ON_IT_M).floor() as i64, (z / ON_IT_M).floor() as i64];
    let mut lying: BTreeSet<[i64; 2]> = BTreeSet::new();
    let across = (2.0 * half / 0.25).ceil() as u32;
    for o in obstacles.iter().filter(|o| o.surface) {
        let mid = o.tri.iter().sum::<Vec3>() / 3.0;
        let r = o
            .tri
            .iter()
            .map(|v| (*v - mid).xz().length())
            .fold(0.0, f32::max);
        for a in &p.axis {
            let d = Vec2::new(a.p[0] as f32, a.p[1] as f32) - mid.xz();
            if d.length() > r + half as f32 {
                continue;
            }
            for k in 0..=across {
                let q = a.at(half * (2.0 * f64::from(k) / f64::from(across) - 1.0));
                if let Some((h, _)) =
                    crate::road_holes::tri_at(&o.tri, Vec2::new(q[0] as f32, q[1] as f32))
                    && (SURFACE_M..MIN_GAP_M + ON_IT_TOL_M).contains(&(f64::from(h) - a.y))
                {
                    lying.insert(spot(q[0], q[1]));
                }
            }
        }
    }
    let on_lane = |x: f64, z: f64, r: i64| {
        let [i, k] = spot(x, z);
        !lying.is_empty() && (-r..=r).any(|di| (-r..=r).any(|dk| lying.contains(&[i + di, k + dk])))
    };
    // A point in the cell between axis points `i` and `i + 1`.
    let mut probe = |i: usize, q: Vec3, o: (&'static str, Option<Who>, bool), foot: f64| {
        let (a, b) = (&p.axis[i], &p.axis[i + 1]);
        let (x, z) = (f64::from(q.x), f64::from(q.z));
        let d = [b.p[0] - a.p[0], b.p[1] - a.p[1]];
        let l = d[0].hypot(d[1]).max(1e-9);
        let r = [x - a.p[0], z - a.p[1]];
        let s = ((r[0] * d[0] + r[1] * d[1]) / l).clamp(0.0, l);
        let lat = (r[1] * d[0] - r[0] * d[1]) / l;
        let up = f64::from(q.y) - (a.y + (b.y - a.y) * s / l);
        if up < foot || up > p.headroom {
            return;
        }
        // The upper road's own deck hangs there: a matter of the heights.
        // In front of it nothing of its verge or wall has any business.
        let over = ways.over([x, z], a.y, FACE_M);
        let deck = up >= RIDER_M - LOW_TOL_M
            && (o.2 || over.is_some_and(|y| f64::from(q.y) >= y - DECK_MAX_M));
        if deck && up >= p.headroom - LOW_TOL_M {
            return;
        }
        let key = if deck {
            LOW
        } else if ways.on_it([x, z], a.y, SURFACE_M, ON_IT_M)
            || (matches!(o.0, VERGE | WALL) && ways.on_it([x, z], a.y, FOOT_M, EDGE_M))
            || on_lane(
                x,
                z,
                if matches!(o.0, VERGE | WALL) {
                    DRESS_M
                } else {
                    1
                },
            )
        {
            NO_GAP
        } else if o.0 == TUNNEL {
            TUBES
        } else {
            CLOSED
        };
        let e = seen.entry((key, o.0)).or_default();
        if e.low.is_none_or(|l| up < l.0) {
            e.low = Some((up, q, o.1));
        }
        e.across.insert((lat / 0.25).floor() as i32);
        e.along.insert(((a.s + s) / 0.25).floor() as i32);
    };
    let v2 = |q: [f64; 2]| Vec2::new(q[0] as f32, q[1] as f32);
    let cells: Vec<([Vec2; 4], Vec2, Vec2)> = p
        .axis
        .windows(2)
        .map(|w| {
            // Both ends square to the cell: no overlap, at a bend a
            // hair's gap.
            let (a, b) = (w[0], w[1]);
            let end = AxisPoint { dir: a.dir, ..b };
            let q = [a.at(-half), a.at(half), end.at(half), end.at(-half)].map(v2);
            let lo = q[0].min(q[1]).min(q[2]).min(q[3]);
            let hi = q[0].max(q[1]).max(q[2]).max(q[3]);
            (q, lo, hi)
        })
        .collect();
    for o in obstacles {
        let lo = o.tri[0].min(o.tri[1]).min(o.tri[2]);
        let hi = o.tri[0].max(o.tri[1]).max(o.tri[2]);
        let foot = if o.surface { SURFACE_M } else { FOOT_M };
        // Decks, arches, tunnel roofs and road surfaces hang over the way,
        // also in front of the upper carriageways (a junction surface is
        // wider than its roads); walls and piers stand.
        let hangs = !matches!(o.part, VERGE | WALL | ABUTMENT | PIER);
        for (i, (q, clo, chi)) in cells.iter().enumerate() {
            if lo.x > chi.x || hi.x < clo.x || lo.z > chi.y || hi.z < clo.y {
                continue;
            }
            let poly = super::clip(o.tri.to_vec(), q);
            for k in 1..poly.len().saturating_sub(1) {
                let (a, b, c) = (poly[0], poly[k], poly[k + 1]);
                let n = [(b - a).length(), (c - a).length(), (c - b).length()]
                    .into_iter()
                    .fold(0.0, f32::max)
                    / PROBE_M as f32;
                let n = n.ceil().clamp(1.0, 200.0) as i32;
                for g in 0..=n {
                    for h in 0..=n - g {
                        let (u, v) = (g as f32 / n as f32, h as f32 / n as f32);
                        let at = a + (b - a) * u + (c - a) * v;
                        let foot = match o.joint {
                            Some((q, r)) if at.xz().distance(q) < r => JOINT_UP_M,
                            _ => foot,
                        };
                        probe(i, at, (o.part, o.who, hangs), foot);
                    }
                }
            }
        }
    }
    let m = (2.0 * half / PROBE_M).ceil().max(1.0) as usize;
    for (i, a) in p.axis.iter().enumerate() {
        for k in 0..=m {
            let q = a.at(-half + 2.0 * half * k as f64 / m as f64);
            let Some(h) = ground(q[0], q[1]) else {
                continue;
            };
            let v = Vec3::new(q[0] as f32, h as f32, q[1] as f32);
            if !cut.iter().any(|c| inside(v, c)) {
                probe(i.min(p.axis.len() - 2), v, (TERRAIN, None, false), FOOT_M);
            }
        }
    }
    seen.into_iter()
        .filter_map(|((key, part), s)| {
            let (up, at, who) = s.low?;
            Some(Block {
                // What hangs a rider's height above the way all along is
                // the edge of what lies over it: open, but low.
                key: if key == CLOSED && up >= RIDER_M - LOW_TOL_M && part != TERRAIN {
                    LOW
                } else {
                    key
                },
                part,
                who,
                at,
                up,
                width: s.across.len() as f64 * 0.25,
                length: s.along.len() as f64 * 0.25,
            })
        })
        .collect()
}

/// The drawn triangles of a bridge by what they are.
pub(crate) fn bridge_parts(b: &ocw_world::bridges::Bridge, who: Who) -> Vec<Obstacle> {
    use ocw_world::bridges::BridgePart;
    let m = ocw_world::bridges::bridge_mesh(b);
    m.indices
        .as_chunks::<3>()
        .0
        .iter()
        .map(|t| Obstacle {
            part: match m.parts[t[0] as usize] {
                BridgePart::Deck => "bridge deck",
                BridgePart::Abutment => ABUTMENT,
                BridgePart::Pier => PIER,
                BridgePart::Arch => "bridge arch",
                _ => "bridge structure",
            },
            who: Some(who),
            tri: t.map(|i| Vec3::from(m.positions[i as usize])),
            surface: false,
            joint: None,
        })
        .collect()
}

fn add(out: &mut Vec<Obstacle>, m: &MeshArrays, part: &'static str, who: Option<Who>) {
    for t in m.indices.as_chunks::<3>().0 {
        out.push(Obstacle {
            part,
            who,
            tri: t.map(|i| Vec3::from(m.positions[i as usize])),
            surface: false,
            joint: None,
        });
    }
}

/// The meshes of the tunnels among `edges` (their tubes, portals and
/// galleries), and the tunnels, for the terrain cut out there.
pub(crate) fn tunnel_structures(
    pkg: &WorldPackage,
    pj: Option<&PackageJunctions>,
    edges: &[u32],
) -> (Vec<(u32, MeshArrays)>, Vec<PackageTunnel>) {
    let (mut meshes, mut structures) = (Vec::new(), Vec::new());
    let Some(g) = pkg.graph.as_deref().filter(|_| pkg.look.tunnels.is_some()) else {
        return (meshes, structures);
    };
    let ways: Vec<u32> = edges
        .iter()
        .copied()
        .filter(|&i| g.edges[i as usize].tunnel)
        .collect();
    let ways = ocw_world::tunnels::mouth::goes_on(g, &ways);
    let nearby = crate::tunnel_clear::Nearby::new(pkg, g, &ways);
    for (ei, next) in ways {
        let Some(t) = PackageTunnel::beside(pkg, g, &nearby, ei, next) else {
            continue;
        };
        let m = t.meshes(0);
        let mut all = m.tube;
        all.append(m.lit);
        all.append(crate::portal_earth::earth(pkg, pj, ei, &t).face);
        meshes.push((ei, all));
        structures.push(t);
    }
    (meshes, structures)
}

/// Where the way `other` meets the lower way `low` at a common vertex
/// ([`Obstacle::joint`]).
fn joint(low: &Edge, other: &Edge) -> Option<(Vec2, f32)> {
    let r = ((low.width_m + other.width_m) / 2.0 + 1.0) as f32;
    let at = |p: Option<&[f64; 2]>| p.map(|p| (Vec2::new(p[0] as f32, p[1] as f32), r));
    if [low.from, low.to].contains(&other.from) {
        at(other.points.first())
    } else if [low.from, low.to].contains(&other.to) {
        at(other.points.last())
    } else {
        None
    }
}

/// Sweeps every way of `pkg` that passes under another road (all tiles, or
/// `tiles`) as both apps draw it: the findings ([`CLOSED`], [`NO_GAP`],
/// [`LOW`]; `who` what stands there, `other` the lower way) and how many
/// passages there are.
pub fn measure_passages(
    pkg: &WorldPackage,
    tiles: Option<&BTreeSet<TileKey>>,
) -> (RuleReport, usize) {
    let Some((sweep, rest)) = PassageSweep::new(pkg, tiles) else {
        return Default::default();
    };
    let r = crate::road_rules::measure_each(pkg, &[sweep]).pop();
    rest.finish(pkg, tiles, r.unwrap_or_default())
}

/// [`measure_passages`] as one of several sweeps: what is left to do after
/// it.
pub(crate) struct PassageSweep {
    count: usize,
}

/// The passages are looked for with one set of junctions for so many tiles
/// (it keeps all it works out).
const BATCH_TILES: usize = crate::road_rules::drawn::BATCH_TILES;

impl PassageSweep {
    pub(crate) fn new<'a>(
        pkg: &'a WorldPackage,
        tiles: Option<&BTreeSet<TileKey>>,
    ) -> Option<(crate::road_rules::Sweep<'a>, Self)> {
        let g = pkg.graph.as_deref()?;
        let mut pj = Some(PackageJunctions::new(pkg)?);
        let size = f64::from(pkg.tile_size_m);
        let sections = pkg.look.tunnels.as_ref();
        // The tiles a passage starts in, with its ways.
        type Tile = (LowerWays, Vec<Passage>);
        let mut found: BTreeMap<TileKey, Tile> = BTreeMap::new();
        let mut count = 0;
        let keys = (pkg.tiles.keys()).filter(|k| tiles.is_none_or(|t| t.contains(k)));
        for (i, &key) in keys.enumerate() {
            if i > 0 && i % BATCH_TILES == 0 {
                drop(pj.take());
                pj = PackageJunctions::new(pkg);
            }
            let pj = pj.as_ref()?;
            let (ways, mut runs) = pj.passages.of_tile(g, sections, Stretches::All, key);
            runs.retain(|p| {
                p.axis
                    .first()
                    .is_some_and(|a| TileKey::containing(a.p, size) == key)
            });
            if !runs.is_empty() {
                count += runs
                    .iter()
                    .filter(|p| !p.fork && p.axis.iter().any(|a| a.covered))
                    .count();
                found.insert(key, (ways, runs));
            }
        }
        let keys: BTreeSet<TileKey> = found.keys().copied().collect();
        let index: BTreeMap<u64, u32> = g
            .edges
            .iter()
            .enumerate()
            .map(|(i, e)| (e.id.0, i as u32))
            .collect();
        let sweep = crate::road_rules::Sweep::new(Some(&keys), move |c, pj, out| {
            let (Some((ways, runs)), Some(pj)) = (found.get(&c.key), pj) else {
                return;
            };
            // The bridges as drawn (settled), the tunnels, the terrain's cuts.
            let near = crate::bridges::bridges_near(pkg, c.key);
            let strips = crate::bridges::strips_around(pkg, c.key);
            let surfaces = if near.is_empty() {
                Default::default()
            } else {
                crate::bridges::deck_surfaces(g, pj, c.key, &strips, &near)
            };
            let bridges: Vec<Obstacle> = near
                .iter()
                .flat_map(|b| {
                    let s = crate::bridges::drawn_bridge(
                        pkg,
                        Some(pj),
                        b,
                        &surfaces,
                        &crate::bridges::own_strips(b, &strips),
                    );
                    let who = Who::Bridge(index.get(&b.edge.0).copied().unwrap_or(u32::MAX));
                    bridge_parts(s.as_ref().unwrap_or(b), who)
                })
                .collect();
            let (tubes, structures) = tunnel_structures(pkg, Some(pj), pj.passages.edges(c.key));
            let ground = |x: f64, z: f64| pkg.surface_height(x, z);
            let openings: Vec<_> = (-1..=1)
                .flat_map(|dx| (-1..=1).map(move |dz| (dx, dz)))
                .filter_map(|(dx, dz)| {
                    let k = TileKey {
                        x: c.key.x + dx,
                        z: c.key.z + dz,
                    };
                    super::TilePassages::of_tile(pkg, pj, k)
                })
                .flat_map(|t| super::cuts(&t, &ground))
                .collect();
            for p in runs {
                if p.fork {
                    let a = p.axis[p.axis.len() / 2];
                    let of = |e: u32| &g.edges[e as usize];
                    out.push(RuleFinding {
                    key: FORK,
                    at: [a.p[0], a.y, a.p[1]],
                    value: (p.over_y - a.y) as f32,
                    samples: p.axis.len(),
                    tile: c.key,
                    who: Who::Edge(p.over[0]),
                    other: Some(Who::Edge(p.edge)),
                    note: format!(
                        "way {} {:?} under way {}, both arms of one fork: {:.2} m apart where they overlap",
                        of(p.edge).osm_way,
                        of(p.edge).class,
                        of(p.over[0]).osm_way,
                        p.over_y - a.y,
                    ),
                });
                    continue;
                }
                let (mut lo, mut hi) = (Vec2::MAX, Vec2::MIN);
                for a in &p.axis {
                    let q = Vec2::new(a.p[0] as f32, a.p[1] as f32);
                    lo = lo.min(q - p.half as f32);
                    hi = hi.max(q + p.half as f32);
                }
                let mut all: Vec<Obstacle> = Vec::new();
                c.near.tris_in(lo, hi, |t| {
                    let part = match t.kind {
                        k if k == Kind::Surface as u8 => "road surface",
                        k if k == Kind::Shoulder as u8 => VERGE,
                        k if k == Kind::Wall as u8 && t.who == Who::Joint => {
                            "opening's wall or deck"
                        }
                        k if k == Kind::Wall as u8 => WALL,
                        k if k == Kind::Kerb as u8 => "kerb",
                        k if k == Kind::Sidewalk as u8 => "sidewalk",
                        _ => return,
                    };
                    all.push(Obstacle {
                        part,
                        who: Some(t.who),
                        tri: t.v,
                        surface: t.kind == Kind::Surface as u8,
                        joint: None,
                    });
                });
                all.extend(bridges.iter().copied());
                for (e, m) in &tubes {
                    add(&mut all, m, TUNNEL, Some(Who::Edge(*e)));
                }
                // The lower way's own bridge has its railings beside it (a bend
                // at its end is the matter of *no wall on a road*), and a way
                // that meets it has a step at the joint.
                let low = &g.edges[p.edge as usize];
                all.retain(|o| match o.who {
                    Some(Who::Bridge(b)) => g
                        .edges
                        .get(b as usize)
                        .is_none_or(|b| b.osm_way != low.osm_way),
                    _ => true,
                });
                for o in &mut all {
                    if let Some(Who::Edge(e)) = o.who
                        && e != p.edge
                    {
                        o.joint = g.edges.get(e as usize).and_then(|e| joint(low, e));
                    }
                }
                all.retain(|o| {
                    let (a, b) = (
                        o.tri[0].min(o.tri[1]).min(o.tri[2]),
                        o.tri[0].max(o.tri[1]).max(o.tri[2]),
                    );
                    a.x <= hi.x && b.x >= lo.x && a.z <= hi.y && b.z >= lo.y
                });
                // What is drawn cuts the pieces nearest the rider: along a long
                // passage, those nearest each stretch of it.
                let cut: Vec<TunnelCut> = p
                    .axis
                    .chunks(CUT_CHUNK)
                    .map(|c| {
                        let mid = c[c.len() / 2].p;
                        TunnelCut::new(&crate::tunnel_cut::nearest_pieces(
                            crate::tunnel_cut::structure_cut_pieces(
                                structures
                                    .iter()
                                    .map(|t| (&t.samples[..], &t.sections[..], &t.mouths[..])),
                                &ground,
                                mid,
                            )
                            .into_iter()
                            .chain(openings.iter().copied()),
                            mid,
                        ))
                    })
                    .collect();
                for b in sweep(p, ways, &all, &ground, &cut) {
                    let over = p.over.first().map_or(0, |&e| g.edges[e as usize].osm_way);
                    let low = &g.edges[p.edge as usize];
                    // A square's surface: which of the two roads are in it.
                    let square = match b.who {
                        Some(Who::Place(k)) => pj
                            .set
                            .stored_places()
                            .get(k as usize)
                            .map(|r| {
                                let has = |e: u32| r.members.iter().any(|m| m.edge == e);
                                match (has(p.edge), p.over.iter().any(|&e| has(e))) {
                                    (true, true) => " (a square of both roads)",
                                    (true, false) => " (the lower road's square)",
                                    (false, true) => " (the upper road's square)",
                                    _ => " (another square)",
                                }
                            })
                            .unwrap_or_default(),
                        _ => "",
                    };
                    out.push(RuleFinding {
                    key: b.key,
                    at: [f64::from(b.at.x), f64::from(b.at.y), f64::from(b.at.z)],
                    value: b.width as f32,
                    samples: (b.length / 0.25) as usize,
                    tile: c.key,
                    who: b.who.unwrap_or(Who::Joint),
                    other: Some(Who::Edge(p.edge)),
                    note: format!(
                        "way {} {:?}{} under way {over}: {}{square} from {:.2} m above it, {:.1} of {:.1} m wide, {:.1} m long; the roads {:.2} m apart, {:.1} m needed",
                        low.osm_way,
                        low.class,
                        if low.tunnel { " tunnel" } else { "" },
                        b.part,
                        b.up,
                        b.width,
                        2.0 * p.half,
                        b.length,
                        p.over_y - p.axis[p.axis.len() / 2].y,
                        p.headroom,
                    ),
                });
                }
            }
        });
        Some((sweep, Self { count }))
    }

    /// The report of the sweep with the crossings whose roads lie too near each
    /// other for any opening.
    pub(crate) fn finish(
        self,
        pkg: &WorldPackage,
        tiles: Option<&BTreeSet<TileKey>>,
        mut report: RuleReport,
    ) -> (RuleReport, usize) {
        let mut count = self.count;
        let Some(g) = pkg.graph.as_deref() else {
            return (report, count);
        };
        let size = f64::from(pkg.tile_size_m);
        let layers = pkg.look.road_layers.as_ref();
        for x in ocw_world::junction::plan::crossings(g, |e| RoadLayers::of(layers, &g.edges[e])) {
            let key = TileKey::containing(x.at, size);
            if !pkg.tiles.contains_key(&key) || tiles.is_some_and(|t| !t.contains(&key)) {
                continue;
            }
            let [(a, sa), (b, sb)] = x.edges;
            let (Some(ha), Some(hb)) = (g.edges[a].height_at(sa), g.edges[b].height_at(sb)) else {
                continue;
            };
            if (ha - hb).abs() >= MIN_GAP_M {
                continue;
            }
            let (up, low) = match x.upper {
                Some(u) if u == b => (b, a),
                None if hb > ha => (b, a),
                _ => (a, b),
            };
            let gap = if up == a { ha - hb } else { hb - ha };
            count += 1;
            report.findings.push(RuleFinding {
                key: NO_GAP,
                at: [x.at[0], ha.min(hb), x.at[1]],
                value: gap as f32,
                samples: 1,
                tile: key,
                who: Who::Edge(up as u32),
                other: Some(Who::Edge(low as u32)),
                note: format!(
                    "way {} {:?}{} under way {} {:?}{}: only {gap:.2} m apart ({:?})",
                    g.edges[low].osm_way,
                    g.edges[low].class,
                    if g.edges[low].tunnel { " tunnel" } else { "" },
                    g.edges[up].osm_way,
                    g.edges[up].class,
                    if g.edges[up].bridge { " bridge" } else { "" },
                    x.separation,
                ),
            });
        }
        report
            .findings
            .sort_by(|a, b| a.key.cmp(b.key).then(b.value.total_cmp(&a.value)));
        (report, count)
    }
}
