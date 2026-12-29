//! The openings where a way passes under another road (decision
//! 2026-12-23, spec 4.8.6 *Rule: a way under a road stays open*), as both
//! apps draw them from the package's road graph ([`ocw_world::passages`]):
//!
//! - over the opening the upper road – its strips, junction surfaces and
//!   places – is a **deck**: no verge, no skirt and no retaining wall goes
//!   down from its edge there ([`TilePassages::split`]), the edge shows the
//!   deck's face ([`deck_face`]) and its underside is drawn
//!   ([`opening_mesh`]) – where a bridge of the package carries the road,
//!   the bridge has them;
//! - the walls stand **beside** the lower way: along both sides of its
//!   clear width under the deck, and along a cutting before it; the upper
//!   road's own walls end there ([`TilePassages::reach`], [`end_caps`]);
//! - the terrain is cut out of the opening ([`cuts`], drawn by
//!   [`crate::tunnel_cut`] as the tunnels' portals): the 5 – 10 m height
//!   grid slopes through it.
//!
//! Regression (Ordino, 2026-12-23): a residential street tagged
//! `tunnel=yes` for 16 m under a primary beside a roundabout – the
//! primary's strips drew their retaining walls across both ends of it.

use bevy::prelude::*;
use ocw_world::passages::{AxisPoint, LowerWays, Passage, SIDE_M, Under, deck_m};
use ocw_world::road_dress::KERB_LAYER;
use ocw_world::{TileKey, WorldPackage};

use crate::carriageways::Carriageways;
use crate::junction_mesh::PackageJunctions;
use crate::package::MeshArrays;
use crate::road_mesh::{DressEnd, DressLook, Kind, RoadContext, SideDress, code_b, vertex};
use crate::road_walls;
use crate::tunnel_cut::CutPiece;

/// A road edge is looked at this often for a way passing under it (m).
const SCAN_M: f32 = 0.25;
/// The two points at an opening's side – the last of the wall, the first
/// of the deck – lie this far apart (m).
const SPLIT_M: f32 = 0.01;
/// The terrain is cut from this far under the lower road's surface (m): a
/// piece of the cut is straight where the road's grade bends a little.
const CUT_UNDER_M: f32 = 0.1;
/// The terrain is in the opening from this height above the lower road (m).
const IN_THE_WAY_M: f64 = 0.03;
/// The top of a wall that holds the ground back lies this much over the
/// ground behind it (m).
const HOLD_OVER_M: f64 = 0.05;
/// So high (m) a wall beside the road is only a kerb, which closes no way.
const KERB_M: f64 = 0.14;
/// Behind such a wall a lid closes the terrain's cut, this far past it, and
/// at its ends the wall goes on so far (m).
const LID_M: f64 = 0.1;
/// The walls start this far under the lower road (m).
const FOOT_M: f32 = 0.3;
/// The ground lies over a tunnel when it covers its crown by this (m).
const ROOF_M: f64 = 0.5;
/// The deck's underside and the terrain's cut reach this far into the walls
/// (m; nothing is seen through at their corners).
const INTO_WALL_M: f64 = 0.1;
/// A wall this far inside another way's edge stands on its lane (m).
const LANE_IN_M: f64 = 0.2;

/// The terrain's height at (x, z).
type Ground<'a> = dyn Fn(f32, f32) -> Option<f32> + 'a;

/// The ways passing under the roads of a tile.
pub struct TilePassages {
    pub key: TileKey,
    size: f64,
    pub ways: LowerWays,
    pub runs: Vec<Passage>,
}

/// A stretch of a road edge: over an opening, or beside it.
#[derive(Debug, Clone)]
pub(crate) struct Run {
    pub over: bool,
    /// Whether an opening ends the stretch at its first / last point.
    ends: [bool; 2],
    edge: Vec<Vec3>,
    out: Vec<Vec3>,
    along: Vec<f32>,
    kerbs: Vec<(f32, f32)>,
    decks: Vec<bool>,
    narrow: Vec<f32>,
    /// The deck's thickness at each point (over an opening).
    deck: Vec<f32>,
}

impl Run {
    /// Whether an opening ends the stretch at its first / last point.
    pub fn ends(&self) -> [bool; 2] {
        self.ends
    }

    pub fn dress<'a>(&'a self, d: &SideDress<'a>) -> SideDress<'a> {
        SideDress {
            edge: &self.edge,
            out: &self.out,
            along: &self.along,
            kerbs: &self.kerbs,
            decks: &self.decks,
            narrow: &self.narrow,
            ..*d
        }
    }
}

fn xz(p: Vec3) -> [f64; 2] {
    [f64::from(p.x), f64::from(p.z)]
}

impl TilePassages {
    /// The passages of tile `key` (`None`: no road passes over another
    /// there).
    pub fn of_tile(pkg: &WorldPackage, pj: &PackageJunctions, key: TileKey) -> Option<Self> {
        let g = pkg.graph.as_deref()?;
        let (ways, mut runs) = pj.passages.of_tile(
            g,
            pkg.look.tunnels.as_ref(),
            ocw_world::passages::Stretches::All,
            key,
        );
        runs.retain(|p| !p.fork);
        (!runs.is_empty()).then(|| Self {
            key,
            size: f64::from(pkg.tile_size_m),
            ways,
            runs,
        })
    }

    /// The way under a road's edge or surface at `p`, where it has a
    /// passage there (arms of one fork lying over each other have none). A
    /// tunnel with a roof of its own counts where the ground (`ground`: x,
    /// z) is not over its crown: there the road's bank or wall would go
    /// down into its tube.
    pub fn under(&self, p: Vec3, ground: &Ground<'_>) -> Option<Under> {
        let q = xz(p);
        self.ways
            .under_where(q, f64::from(p.y), SIDE_M, &|e| {
                self.runs.iter().any(|r| r.edge == e && r.covers(q))
            })
            .filter(|u| {
                let crown = u.y + crate::tunnel::TUBE_CROWN_M + ROOF_M;
                !u.roofed || ground(p.x, p.z).is_some_and(|h| f64::from(h) < crown)
            })
    }

    /// `d` in stretches over openings and beside them (`None`: it passes
    /// over none). On a bridge's deck (`deck`) the bridge has its own
    /// sides: no opening of ours – but where the edge's dress has the
    /// deck at one end of a segment only, it would draw a wall down
    /// from the other.
    pub(crate) fn split(
        &self,
        d: &SideDress<'_>,
        deck: &dyn Fn([f32; 3]) -> bool,
        ground: &Ground<'_>,
    ) -> Option<Vec<Run>> {
        let n = d.edge.len();
        if n < 2 {
            return None;
        }
        let lift = crate::ROAD_SURFACE_LIFT_M;
        let at = |i: usize, t: f32| d.edge[i].lerp(d.edge[i + 1], t);
        // The deck's thickness at `t` of segment `i` over an opening.
        let over = |i: usize, t: f32| {
            let p = at(i, t);
            self.under(p, ground)
                .filter(|_| !(d.decks[i] && d.decks[i + 1] && deck([p.x, p.y - lift, p.z])))
                .map(|u| u.deck_m() as f32)
        };
        // Where the edge goes over an opening or leaves it: (segment, t).
        let mut turns: Vec<(usize, f32)> = Vec::new();
        let first = over(0, 0.0).is_some();
        let mut state = first;
        for i in 0..n - 1 {
            let len = (d.edge[i + 1] - d.edge[i]).xz().length();
            let steps = (len / SCAN_M).ceil().max(1.0) as usize;
            let mut t0 = 0.0;
            for k in 1..=steps {
                let t1 = k as f32 / steps as f32;
                if over(i, t1).is_some() != state {
                    let (mut lo, mut hi) = (t0, t1);
                    while (hi - lo) * len > SPLIT_M {
                        let mid = 0.5 * (lo + hi);
                        if over(i, mid).is_some() == state {
                            lo = mid;
                        } else {
                            hi = mid;
                        }
                    }
                    turns.push((i, 0.5 * (lo + hi)));
                    state = !state;
                }
                t0 = t1;
            }
        }
        if turns.is_empty() && !first {
            return None;
        }
        let mut runs = Vec::with_capacity(turns.len() + 1);
        let mut state = first;
        let mut from: Option<(usize, f32)> = None;
        for k in 0..=turns.len() {
            let to = turns.get(k).copied();
            let mut r = Run {
                over: state,
                ends: [from.is_some(), to.is_some()],
                edge: Vec::new(),
                out: Vec::new(),
                along: Vec::new(),
                kerbs: Vec::new(),
                decks: Vec::new(),
                narrow: Vec::new(),
                deck: Vec::new(),
            };
            let mut push = |i: usize, t: f32| {
                let j = (i + 1).min(n - 1);
                let mix = |a: f32, b: f32| a + (b - a) * t;
                r.edge.push(d.edge[i].lerp(d.edge[j], t));
                r.out.push(
                    d.out[i]
                        .lerp(d.out[j], t)
                        .try_normalize()
                        .unwrap_or(d.out[i]),
                );
                r.along.push(mix(d.along[i], d.along[j]));
                let (a, b) = (d.kerbs[i], d.kerbs[j]);
                r.kerbs.push((mix(a.0, b.0), mix(a.1, b.1)));
                r.decks.push(if t < 0.5 { d.decks[i] } else { d.decks[j] });
                r.narrow.push(mix(d.narrow[i], d.narrow[j]));
            };
            if let Some((i, t)) = from {
                push(i, t);
            }
            let a = from.map_or(0, |f| f.0 + 1);
            let b = to.map_or(n - 1, |t| t.0);
            for i in a..=b.max(a) {
                if i <= b {
                    push(i, 0.0);
                }
            }
            if let Some((i, t)) = to {
                push(i, t);
            }
            if r.over {
                // (At the opening's very side a point may miss it: as its
                // neighbour.)
                let thick = |p: Vec3| self.under(p, ground).map(|u| u.deck_m() as f32);
                let mut last = r
                    .edge
                    .iter()
                    .find_map(|&p| thick(p))
                    .unwrap_or(ocw_world::passages::DECK_M as f32);
                r.deck = r
                    .edge
                    .iter()
                    .map(|&p| {
                        last = thick(p).unwrap_or(last);
                        last
                    })
                    .collect();
            }
            if r.edge.len() >= 2 {
                runs.push(r);
            }
            from = to;
            state = !state;
        }
        Some(runs)
    }

    /// Whether the lane of a passage lies at `p` less than a rider's height
    /// lower: beside the opening the two roads run next to each other, and
    /// the higher one's verge would lie on the lower.
    fn beside_lane(&self, p: Vec3) -> bool {
        let q = xz(p);
        self.ways.just_under(q, f64::from(p.y), &|e| {
            self.runs.iter().any(|r| r.edge == e && r.covers(q))
        })
    }

    /// How far out from `from` along `out` a verge `width` wide reaches
    /// before it lies over an opening beside the road, or over the lane
    /// that comes out of it.
    pub fn reach(&self, from: Vec3, out: Vec3, width: f32, ground: &Ground<'_>) -> f32 {
        let over = |t: f32| {
            let p = from + out * t;
            self.under(p, ground).is_some() || self.beside_lane(p)
        };
        if over(0.0) {
            // On the very side of the opening ([`Self::split`]) or lane.
            return if over(0.05) { 0.0 } else { width };
        }
        let n = (width / 0.1).ceil().max(1.0) as usize;
        let mut prev = 0.0;
        for k in 1..=n {
            let t = width * k as f32 / n as f32;
            if over(t) {
                let (mut lo, mut hi) = (prev, t);
                for _ in 0..6 {
                    let mid = 0.5 * (lo + hi);
                    if over(mid) {
                        hi = mid;
                    } else {
                        lo = mid;
                    }
                }
                return lo;
            }
            prev = t;
        }
        width
    }
}

/// One wall-coded quad `v` (two points at one end, two at the other: a, b,
/// then c, d) with their marks ([`crate::road_walls`]), both faces, each lit
/// from its own side.
fn wall_quad(
    m: &mut MeshArrays,
    v: [Vec3; 4],
    marks: [f32; 4],
    uv: [[f32; 2]; 4],
    colour: [f32; 3],
    half: f32,
) {
    let n = (v[2] - v[0]).cross(v[1] - v[0]).normalize_or_zero();
    let code = code_b(KERB_LAYER, Kind::Wall, 0);
    for (n, tris) in [(n, [[0, 2, 1], [1, 2, 3]]), (-n, [[0, 1, 2], [1, 3, 2]])] {
        let base = m.positions.len() as u32;
        for k in 0..4 {
            vertex(m, v[k], n, colour, half, uv[k], [code, marks[k]]);
        }
        for t in tris {
            m.indices.extend(t.map(|i| base + i));
        }
    }
}

/// The lid over the cut behind a wall: one wall-coded quad `v` (as
/// [`wall_quad`]'s), its upper side only.
fn lid_quad(m: &mut MeshArrays, v: [Vec3; 4], uv: [[f32; 2]; 4], colour: [f32; 3], half: f32) {
    let n = (v[2] - v[0]).cross(v[1] - v[0]).normalize_or_zero();
    let up = n.y > 0.0;
    let base = m.positions.len() as u32;
    let marks = [code_b(KERB_LAYER, Kind::Wall, 0), road_walls::wall(0.0)];
    for k in 0..4 {
        vertex(m, v[k], if up { n } else { -n }, colour, half, uv[k], marks);
    }
    let tris = match up {
        true => [[0, 2, 1], [1, 2, 3]],
        false => [[0, 1, 2], [1, 3, 2]],
    };
    m.indices
        .extend(tris.as_flattened().iter().map(|i| base + i));
}

/// The deck's face along a road edge over an opening.
pub(crate) fn deck_face(m: &mut MeshArrays, d: &SideDress<'_>, r: &Run, look: &DressLook) {
    let e = d.side * d.half;
    for i in 0..r.edge.len() - 1 {
        let (a, b) = (r.edge[i], r.edge[i + 1]);
        let (da, db) = (r.deck[i], r.deck[i + 1]);
        wall_quad(
            m,
            [a, a - Vec3::Y * da, b, b - Vec3::Y * db],
            [da, 0.0, db, 0.0].map(road_walls::deck_face),
            [
                [e, r.along[i]],
                [e + d.side * da, r.along[i]],
                [e, r.along[i + 1]],
                [e + d.side * db, r.along[i + 1]],
            ],
            look.wall_colour,
            d.half,
        );
    }
}

/// The end of a verge and its wall at an opening's side, closed: from the
/// road's edge out to the wall, down to its foot.
pub(crate) fn end_caps(
    m: &mut MeshArrays,
    d: &SideDress<'_>,
    r: &Run,
    ends: &[DressEnd; 2],
    look: &DressLook,
) {
    for (k, [top, outer, foot]) in ends.iter().copied().enumerate() {
        let w = (outer - top).xz().length();
        if !r.ends[k] || w < 0.02 {
            continue;
        }
        wall_quad(
            m,
            [top, top.with_y(foot.y), outer, foot],
            [0.0, top.y - foot.y, 0.0, outer.y - foot.y].map(road_walls::wall),
            [[0.0, top.y], [0.0, foot.y], [w, outer.y], [w, foot.y]],
            look.wall_colour,
            d.half,
        );
    }
}

/// The corners of a passage's clear width, `l` metres each side of its
/// axis, mitred at its bends: per axis point [left, right].
fn sides(p: &Passage, l: f64) -> Vec<[[f64; 2]; 2]> {
    let n = p.axis.len();
    (0..n)
        .map(|i| {
            let (a, b) = (p.axis[i.saturating_sub(1)].dir, p.axis[i].dir);
            let s = [a[0] + b[0], a[1] + b[1]];
            let len = s[0].hypot(s[1]);
            let dir = if len > 0.2 {
                [s[0] / len, s[1] / len]
            } else {
                b
            };
            let cos = (dir[0] * b[0] + dir[1] * b[1]).max(0.5);
            let q = AxisPoint { dir, ..p.axis[i] };
            [q.at(-l / cos), q.at(l / cos)]
        })
        .collect()
}

/// `poly` (x, height, z) clipped to the convex quad `q` (x, z).
fn clip(mut poly: Vec<Vec3>, q: &[Vec2; 4]) -> Vec<Vec3> {
    let area: f32 = (0..4).map(|i| q[i].perp_dot(q[(i + 1) % 4])).sum();
    let sign = area.signum();
    for i in 0..4 {
        let (a, b) = (q[i], q[(i + 1) % 4]);
        let side = |p: Vec3| sign * (b - a).perp_dot(p.xz() - a);
        let mut out = Vec::with_capacity(poly.len() + 1);
        for k in 0..poly.len() {
            let (p, r) = (poly[k], poly[(k + 1) % poly.len()]);
            let (sp, sr) = (side(p), side(r));
            if sp >= 0.0 {
                out.push(p);
            }
            if (sp >= 0.0) != (sr >= 0.0) {
                out.push(p.lerp(r, sp / (sp - sr)));
            }
        }
        poly = out;
        if poly.len() < 3 {
            return Vec::new();
        }
    }
    poly
}

/// The stretch (first, last axis point) of `p` where the terrain lies in
/// its clear width above the road (`ground`: x, z).
pub fn in_the_way(p: &Passage, ground: &dyn Fn(f64, f64) -> Option<f64>) -> Option<(usize, usize)> {
    let half = p.half + SIDE_M;
    let hit: Vec<usize> = (0..p.axis.len())
        .filter(|&i| {
            let a = &p.axis[i];
            [-1.0, -0.5, 0.0, 0.5, 1.0].iter().any(|f| {
                let q = a.at(half * f);
                ground(q[0], q[1]).is_some_and(|h| h > a.y + IN_THE_WAY_M)
            })
        })
        .collect();
    let (a, b) = (*hit.first()?, *hit.last()?);
    Some((a.saturating_sub(1), (b + 1).min(p.axis.len() - 1)))
}

/// Whether `q` lies less than `half` beside the passage's own way.
fn on_the_way(p: &Passage, q: [f64; 2], half: f64) -> bool {
    p.axis.windows(2).any(|w| {
        let d = ocw_world::obstacles::segment_distance(q, w[0].p, w[1].p);
        d < half
    })
}

/// The part of a wall from `a` to `b` that stands beside the passage's own
/// way: inside a corner the walls of its two sides run on across each other
/// and onto the lane (Tenerife, way 1302246973). As shares of its length;
/// `None` where it stands on the way as a whole.
fn off_the_way(p: &Passage, a: [f64; 2], b: [f64; 2]) -> Option<[f64; 2]> {
    const LOOKS: usize = 16;
    let free = |k: usize| {
        let f = k as f64 / LOOKS as f64;
        let q = [0, 1].map(|i| a[i] + (b[i] - a[i]) * f);
        !on_the_way(p, q, p.half + LANE_IN_M)
    };
    // The longest free run.
    let (mut best, mut from) = (None::<[usize; 2]>, None);
    for k in 0..=LOOKS {
        if !free(k) {
            from = None;
            continue;
        }
        let f = *from.get_or_insert(k);
        if best.is_none_or(|[x, y]| k - f > y - x) {
            best = Some([f, k]);
        }
    }
    best.filter(|[x, y]| y > x)
        .map(|r| r.map(|k| k as f64 / LOOKS as f64))
}

/// The decks' undersides and the walls beside the openings under the roads
/// of a tile (`roads`: its carriageways as drawn).
pub fn opening_mesh(
    m: &mut MeshArrays,
    t: &TilePassages,
    roads: &Carriageways,
    ctx: &RoadContext<'_>,
) {
    let colour = ctx.colour(KERB_LAYER, crate::road_mesh::EDGE_COLOUR);
    let lift = crate::ROAD_SURFACE_LIFT_M;
    let deck = |p: Vec3| (ctx.deck)([p.x, p.y - lift, p.z]);
    let ground = |x: f64, z: f64| (ctx.ground)(x as f32, z as f32).map(f64::from);
    for p in &t.runs {
        let n = p.axis.len();
        if n < 2 {
            continue;
        }
        let half = p.half as f32;
        // The undersides.
        let wide = sides(p, p.half + SIDE_M + INTO_WALL_M);
        let v2 = |q: [f64; 2]| Vec2::new(q[0] as f32, q[1] as f32);
        // (A tunnel's roofed stretch has its own walls and roof.)
        let open = |i: usize| !(p.axis[i].roofed && p.axis[i + 1].roofed);
        for i in (0..n - 1).filter(|&i| open(i)) {
            let q = [wide[i][0], wide[i][1], wide[i + 1][1], wide[i + 1][0]].map(v2);
            let (lo, hi) = (
                q[0].min(q[1]).min(q[2]).min(q[3]),
                q[0].max(q[1]).max(q[2]).max(q[3]),
            );
            let y = (p.axis[i].y + p.axis[i + 1].y) / 2.0;
            for tri in roads.triangles_in(lo, hi) {
                if tri
                    .iter()
                    .all(|v| f64::from(v.y) - y < ocw_world::passages::MIN_GAP_M)
                {
                    continue;
                }
                let poly = clip(tri.to_vec(), &q);
                if poly.len() < 3 {
                    continue;
                }
                let c = poly.iter().sum::<Vec3>() / poly.len() as f32;
                let gap = f64::from(c.y) - y;
                // The lower road's height beside a point: the same from
                // both cells at their common edge, so that the underside
                // has no steps to look through.
                let off = |v: Vec2, a: Vec2, b: Vec2| {
                    let d = (b - a).normalize_or_zero();
                    f64::from(d.perp_dot(v - a).abs())
                };
                let low = |v: Vec3| {
                    let (d0, d1) = (off(v.xz(), q[0], q[1]), off(v.xz(), q[3], q[2]));
                    let t = d0 / (d0 + d1).max(1e-6);
                    p.axis[i].y + (p.axis[i + 1].y - p.axis[i].y) * t
                };
                if gap < ocw_world::passages::MIN_GAP_M || deck(c) {
                    continue;
                }
                let base = m.positions.len() as u32;
                for v in &poly {
                    let g = f64::from(v.y) - low(*v);
                    vertex(
                        m,
                        *v - Vec3::Y * deck_m(g, p.headroom) as f32,
                        Vec3::NEG_Y,
                        colour,
                        half,
                        [v.x, v.z],
                        [code_b(KERB_LAYER, Kind::Wall, 0), road_walls::underside()],
                    );
                }
                for k in 1..poly.len() as u32 - 1 {
                    // Only its lower side: it reaches a little past the
                    // deck's face, and from above the sun lit it as a white
                    // band there (Andorra, 2026-12-28).
                    let [a, b, c] = [0, k, k + 1].map(|i| poly[i as usize].xz());
                    if (b - a).perp_dot(c - a) > 0.0 {
                        m.indices.extend([base, base + k, base + k + 1]);
                    } else {
                        m.indices.extend([base, base + k + 1, base + k]);
                    }
                }
            }
        }
        // The walls: under the deck, and beside a cutting.
        let cutting = in_the_way(p, &ground);
        let at = sides(p, p.half + SIDE_M);
        let inner = sides(p, p.half + SIDE_M - 0.05);
        let behind = sides(p, p.half + SIDE_M + INTO_WALL_M + LID_M);
        for side in 0..2 {
            // Under the deck at each point.
            let mut roofed = vec![false; n];
            // The ground behind the wall, past the terrain's cut.
            let mut lid: Vec<Option<f32>> = vec![None; n];
            let tops: Vec<Option<f32>> = (0..n)
                .map(|i| {
                    let a = &p.axis[i];
                    let q = inner[i][side];
                    let under = roads
                        .at(v2(q))
                        .map(|(_, h)| h)
                        .filter(|&h| f64::from(h) - a.y >= ocw_world::passages::MIN_GAP_M)
                        .fold(None, |b: Option<f32>, h| Some(b.map_or(h, |b| b.min(h))));
                    if let Some(h) = under
                        && !deck(Vec3::new(q[0] as f32, h, q[1] as f32))
                    {
                        roofed[i] = true;
                        return Some(h - deck_m(f64::from(h) - a.y, p.headroom) as f32);
                    }
                    let here = TileKey::containing(a.p, t.size) == t.key;
                    let held = cutting.is_some_and(|(x, y)| (x..=y).contains(&i));
                    if !here || !held {
                        return None;
                    }
                    // As high as the ground anywhere over the cut behind it:
                    // on a slope the sky showed over the wall (Vaduz, the
                    // street under way 243055703, 2026-12-28).
                    let (q, r) = (at[i][side], behind[i][side]);
                    let high = |f: f64| ground(q[0] + (r[0] - q[0]) * f, q[1] + (r[1] - q[1]) * f);
                    let h = [0.0, 0.5, 1.0]
                        .into_iter()
                        .filter_map(high)
                        .reduce(f64::max)?;
                    if h <= a.y + IN_THE_WAY_M {
                        return None;
                    }
                    lid[i] = high(1.0).map(|h| (h - HOLD_OVER_M) as f32);
                    // (A kerb stays a kerb: a higher one would stand in the
                    // way of a path that joins here.)
                    let over = match h > a.y + KERB_M {
                        true => HOLD_OVER_M,
                        false => (a.y + KERB_M - h).min(HOLD_OVER_M),
                    };
                    Some((h + over) as f32)
                })
                .collect();
            for i in (0..n - 1).filter(|&i| open(i)) {
                let (ta, tb) = match (tops[i], tops[i + 1]) {
                    (Some(a), Some(b)) => (a, b),
                    (Some(a), None) => (a, a),
                    (None, Some(b)) => (b, b),
                    _ => continue,
                };
                let (a, b) = (&p.axis[i], &p.axis[i + 1]);
                let (mut qa, mut qb) = (at[i][side], at[i + 1][side]);
                let (mut ra, mut rb) = (behind[i][side], behind[i + 1][side]);
                let Some(part) = off_the_way(p, qa, qb) else {
                    continue;
                };
                if part != [0.0, 1.0] {
                    let on = |a: [f64; 2], b: [f64; 2]| {
                        part.map(|f| [0, 1].map(|k| a[k] + (b[k] - a[k]) * f))
                    };
                    [qa, qb] = on(qa, qb);
                    [ra, rb] = on(ra, rb);
                }
                let ends = [i == 0 || tops[i - 1].is_none(), {
                    i + 2 == n || tops[i + 2].is_none()
                }];
                let held = [i, i + 1].map(|k| !roofed[k] && lid[k].is_some());
                if held != [false; 2] {
                    // On past the end of the cut.
                    for (end, d, q) in [(ends[0], -LID_M, a), (ends[1], LID_M, b)] {
                        if !end {
                            continue;
                        }
                        // (Not at the end of the passage itself, nor round a
                        // corner: there the way goes on.)
                        let by = [0, 1].map(|k| q.dir[k] * d * 1.5);
                        let of = if d < 0.0 {
                            [&mut qa, &mut ra]
                        } else {
                            [&mut qb, &mut rb]
                        };
                        let to = [of[0][0] + by[0], of[0][1] + by[1]];
                        let last = if d < 0.0 { i == 0 } else { i + 2 == n };
                        if last || on_the_way(p, to, p.half + SIDE_M - 0.02) {
                            continue;
                        }
                        for x in of {
                            x[0] += by[0];
                            x[1] += by[1];
                        }
                    }
                }
                // Another way in the same opening beside this one: it has
                // the wall on its far side.
                if t.ways.beside(qa, a.y, p.edge) || t.ways.beside(qb, b.y, p.edge) {
                    continue;
                }
                let v = |q: [f64; 2], y: f32| Vec3::new(q[0] as f32, y, q[1] as f32);
                let (fa, fb) = (a.y as f32 - FOOT_M, b.y as f32 - FOOT_M);
                // Nor does one stand on the lane of any other way there: a
                // road running down beside a tunnel's mouth (Tenerife, the
                // garage of way 1243716303).
                let on_lane = |q: [f64; 2], lo: f32, hi: f32| {
                    let span = (f64::from(lo + FOOT_M) + 0.1, f64::from(hi));
                    t.ways.stands_in(q, span, -LANE_IN_M, &|e| e != p.edge)
                };
                let mid = [0, 1].map(|k| (qa[k] + qb[k]) / 2.0);
                if on_lane(qa, fa, ta)
                    || on_lane(qb, fb, tb)
                    || on_lane(mid, fa.min(fb), ta.max(tb))
                {
                    continue;
                }
                let [sa, sb] = part.map(|f| (a.s + (b.s - a.s) * f) as f32);
                wall_quad(
                    m,
                    [v(qa, ta), v(qa, fa), v(qb, tb), v(qb, fb)],
                    if roofed[i] || roofed[i + 1] {
                        [road_walls::under_deck(); 4]
                    } else {
                        [0.0, ta - fa, 0.0, tb - fb].map(road_walls::wall)
                    },
                    [[0.0, sa], [ta - fa, sa], [0.0, sb], [tb - fb, sb]],
                    colour,
                    half,
                );
                if roofed[i] || roofed[i + 1] || held == [false; 2] {
                    continue;
                }
                // The cut behind the wall: its lid, and the ends of the run.
                let (la, lb) = (lid[i].unwrap_or(ta), lid[i + 1].unwrap_or(tb));
                let wide = (INTO_WALL_M + LID_M) as f32;
                let [oa, ob] = [(qa, ra, ta, la), (qb, rb, tb, lb)]
                    .map(|(q, r, t, l)| v(q, t).distance(v(r, l)));
                lid_quad(
                    m,
                    [v(ra, la), v(qa, ta), v(rb, lb), v(qb, tb)],
                    [[oa, sa], [0.0, sa], [ob, sb], [0.0, sb]],
                    colour,
                    half,
                );
                for (end, q, r, t, l, f) in
                    [(ends[0], qa, ra, ta, la, fa), (ends[1], qb, rb, tb, lb, fb)]
                {
                    if end {
                        wall_quad(
                            m,
                            [v(q, t), v(q, f), v(r, l), v(r, f)],
                            [0.0, t - f, 0.0, l - f].map(road_walls::wall),
                            [[0.0, 0.0], [t - f, 0.0], [t - l, wide], [t - f, wide]],
                            colour,
                            half,
                        );
                    }
                }
            }
        }
    }
}

/// The terrain cut out of the openings of a tile (package metres; every
/// passage in the tile its axis starts in).
pub fn cuts(t: &TilePassages, ground: &dyn Fn(f64, f64) -> Option<f64>) -> Vec<CutPiece> {
    let mut out = Vec::new();
    for p in &t.runs {
        if p.axis
            .first()
            .is_none_or(|a| TileKey::containing(a.p, t.size) != t.key)
        {
            continue;
        }
        let Some((first, last)) = in_the_way(p, ground) else {
            continue;
        };
        let mut i = first;
        while i < last {
            let a = p.axis[i];
            let mut j = i + 1;
            // On while straight, in plan and along its grade.
            while j < last {
                let b = p.axis[j + 1];
                let grade = (p.axis[i + 1].y - a.y) / (p.axis[i + 1].s - a.s).max(1e-6);
                if b.s - a.s > crate::tunnel_cut::MAX_PIECE_M
                    || a.dir[0] * b.dir[0] + a.dir[1] * b.dir[1] < 0.9998
                    || (a.y + grade * (b.s - a.s) - b.y).abs() > 0.05
                {
                    break;
                }
                j += 1;
            }
            let b = p.axis[j];
            let (dx, dz) = (b.p[0] - a.p[0], b.p[1] - a.p[1]);
            let len = dx.hypot(dz).max(1e-6);
            out.push(CutPiece {
                centre: Vec3::new(
                    ((a.p[0] + b.p[0]) / 2.0) as f32,
                    ((a.y + b.y) / 2.0) as f32 + crate::ROAD_SURFACE_LIFT_M - CUT_UNDER_M,
                    ((a.p[1] + b.p[1]) / 2.0) as f32,
                ),
                direction: Vec2::new((dx / len) as f32, (dz / len) as f32),
                half_length: (len / 2.0 + 0.1) as f32,
                half_width: (p.half + SIDE_M + INTO_WALL_M) as f32,
                grade: ((b.y - a.y) / len) as f32,
                corners: CutPiece::square(
                    (len / 2.0 + 0.1) as f32,
                    (p.half + SIDE_M + INTO_WALL_M) as f32,
                ),
                roof: crate::tunnel_cut::CutRoof::Arch,
            });
            i = j;
        }
    }
    out
}

#[cfg(not(target_arch = "wasm32"))]
mod check;
#[cfg(not(target_arch = "wasm32"))]
pub use check::{CLOSED, FORK, LOW, NO_GAP, TUBES, measure_passages, sweep};
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use check::{PassageSweep, bridge_parts, tunnel_structures};

#[cfg(test)]
mod tests;
