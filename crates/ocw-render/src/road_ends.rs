//! Dead ends in the road meshes (spec 4.4 *Dead ends*, step 1 of the
//! dead-end plan: renderer only, today's packages).
//!
//! A road strip ends with its last cross-section row. Where only one road
//! meets a vertex of the road graph (a dead end) nothing else was drawn:
//! every dead end ended in a square cut with grass behind it. Now:
//! - **a round cap**: a half disc of the road's width at the last row,
//!   the carriageway without its lines (the markings stop at the row),
//!   with the kerb, sidewalk and verge (or the shoulder) round it, on the
//!   road's plane and never under the terrain;
//! - **unpaved roads fade into the ground** (gravel, dirt and grass
//!   surfaces): over the last [`FADE_M`] their surface, verge and cap thin
//!   out in noise patches from the edges in, until the meadow, forest
//!   floor or field shows through (the terrain lies just under the road).
//!   The fade travels as the fraction of `uv_b.x` ([`FADE_CODE`] per unit;
//!   `road.wesl` discards), so it works on WebGPU and WebGL 2 alike.
//!
//! Not at a road cut by the region's border (the graph's boundary
//! vertices: it goes on in the next region), nor at a junction (two or
//! more roads at the vertex), nor at a tunnel's end. The rider's path and
//! U-turn do not change; the cap lies inside the road surface of the
//! no-plant rule (`ocw_world::road_clear` measures from the edge's end
//! point, a half disc of the same radius and more).

use std::collections::HashMap;
use std::sync::{Arc, Mutex, Weak};

use bevy::prelude::*;
use ocw_world::RoadSurface;
use ocw_world::graph::RoadGraph;
use ocw_world::package::{RoadStrip, TileKey};

use crate::package::MeshArrays;
use crate::road_mesh::{DressLook, RoadContext, SideDress, SurfaceLook, side_dress, vertex};

/// A strip end lies at a dead end when it is this near its vertex (m).
pub const CAP_MATCH_M: f32 = 0.5;
/// Unpaved roads fade into the ground over this many metres before a dead
/// end.
pub const FADE_M: f32 = 10.0;
/// The fade's share of `uv_b.x` (its fraction: the code stays the
/// rounded value; below 0.5 so the rounding keeps it).
pub const FADE_CODE: f32 = 0.4;
/// Pieces of a cap's half circle (15° each).
pub const CAP_PIECES: u32 = 12;
/// Rings of a cap between its centre and its rim (the terrain checked on
/// each).
pub const CAP_RINGS: u32 = 2;
/// The cap's surface stays this far over the terrain at least (m; the
/// strips' surface lies 5 cm plus the lift over the settled terrain).
pub const CAP_OVER_GROUND_M: f32 = 0.05 + crate::ROAD_SURFACE_LIFT_M;
/// The steepest grade a cap continues from its road (along and across).
pub const CAP_MAX_GRADE: f32 = 0.12;
/// The bits of a lines code that paint lines (centre, edges, lane lines):
/// a cap keeps the rest (the lanes for the ruts, the town, the seed).
pub const MARKING_BITS: u32 = 0b111_1100_0000;

/// Whether a road of `surface` fades into the ground at a dead end.
pub fn fades(surface: RoadSurface) -> bool {
    matches!(surface, RoadSurface::Gravel | RoadSurface::Dirt)
}

/// The fade (0 none – 1 gone) `d` metres from a dead end.
pub fn fade_at(d: f32) -> f32 {
    (1.0 - d / FADE_M).clamp(0.0, 1.0)
}

/// The fade a `uv_b.x` carries (as `road.wesl` reads it).
pub fn decode_fade(x: f32) -> f32 {
    ((x - x.round()) / FADE_CODE).clamp(0.0, 1.0)
}

/// Whether `road.wesl`'s dead-end fade can discard a pixel whose
/// interpolated `uv_b.x` is `x` at `edge` (|u| over the half width, 0 –
/// 1.5): the shader's test `n < fade · 1.15 − 0.1 + 0.45 · edge · fade`
/// with the noise `n` at its lowest (0).
pub fn fade_can_discard(x: f32, edge: f32) -> bool {
    let f = decode_fade(x);
    f > 0.0 && f * 1.15 - 0.1 + 0.45 * edge.clamp(0.0, 1.5) * f > 0.0
}

/// The dead ends of a road graph (x, z): vertices with one road, not
/// cut by the region's border, not a loop's, not a tunnel's.
pub fn dead_ends(g: &RoadGraph) -> Vec<[f64; 2]> {
    let adj = g.adjacency();
    adj.iter()
        .enumerate()
        .filter_map(|(v, edges)| {
            let [e] = edges.as_slice() else {
                return None;
            };
            let e = &g.edges[*e];
            let id = ocw_world::graph::VertexId(v as u32);
            (e.from != e.to && !e.tunnel && !g.boundary_vertices.contains(&id))
                .then_some(g.vertices[v])
        })
        .collect()
}

type Index = HashMap<TileKey, Vec<[f32; 2]>>;
type CacheEntry = (Weak<RoadGraph>, u64, Arc<Index>);
static CACHE: Mutex<Vec<CacheEntry>> = Mutex::new(Vec::new());

/// The dead ends a tile's strips may end at (its own and its neighbours',
/// whose strips reach a few metres in): cached per graph.
pub fn tile_dead_ends(g: &Arc<RoadGraph>, key: TileKey, size: f64) -> Vec<[f32; 2]> {
    let ix = {
        let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
        cache.retain(|(w, _, _)| w.strong_count() > 0);
        let found = cache
            .iter()
            .find(|(w, s, _)| std::ptr::eq(w.as_ptr(), Arc::as_ptr(g)) && *s == size.to_bits())
            .map(|(_, _, ix)| ix.clone());
        match found {
            Some(ix) => ix,
            None => {
                let mut ix = Index::new();
                for p in dead_ends(g) {
                    ix.entry(TileKey::containing(p, size))
                        .or_default()
                        .push([p[0] as f32, p[1] as f32]);
                }
                let ix = Arc::new(ix);
                cache.push((Arc::downgrade(g), size.to_bits(), ix.clone()));
                ix
            }
        }
    };
    let mut out = Vec::new();
    for dx in -1..=1 {
        for dz in -1..=1 {
            let k = TileKey {
                x: key.x + dx,
                z: key.z + dz,
            };
            // One just beyond the edge is the next tile's, which draws the
            // road's last bit and its cap: the strip here ends at the edge
            // and no cap may lie over that bit.
            out.extend(ix.get(&k).into_iter().flatten().copied().filter(|p| {
                let o = key.origin(size);
                let beyond = (0..2)
                    .map(|c| {
                        let d = f64::from(p[c]) - o[c];
                        (-d).max(d - size)
                    })
                    .fold(f64::NEG_INFINITY, f64::max);
                !(0.01..2.0 * f64::from(CAP_MATCH_M)).contains(&beyond)
            }));
        }
    }
    out
}

/// The dead ends at a strip's [start, end] (the vertex, if the end lies
/// within [`CAP_MATCH_M`] of one).
pub fn strip_dead_ends(dead: &[[f32; 2]], points: &[[f32; 3]]) -> [Option<[f32; 2]>; 2] {
    let (Some(a), Some(b)) = (points.first(), points.last()) else {
        return [None, None];
    };
    let at = |p: &[f32; 3]| {
        dead.iter()
            .copied()
            .filter(|d| Vec2::from(*d).distance(Vec2::new(p[0], p[2])) < CAP_MATCH_M)
            .min_by(|x, y| {
                let q = Vec2::new(p[0], p[2]);
                Vec2::from(*x)
                    .distance(q)
                    .total_cmp(&Vec2::from(*y).distance(q))
            })
    };
    let ends = [at(a), at(b)];
    if points.len() < 2 {
        return [None, None];
    }
    if let [Some(d), Some(e)] = ends
        && d == e
    {
        // The last bit of a road in the next tile: its far end is the end.
        let off = [a, b].map(|p| Vec2::from(d).distance(Vec2::new(p[0], p[2])));
        return if (off[0] - off[1]).abs() < 0.01 {
            [None, None]
        } else if off[0] < off[1] {
            [ends[0], None]
        } else {
            [None, ends[1]]
        };
    }
    ends
}

/// A strip with points added [`FADE_M`] before its fading ends (`caps`),
/// with its rows and bands, so the fade runs over those metres and not
/// over a whole long segment.
#[allow(clippy::type_complexity)]
pub fn densify(
    s: &RoadStrip,
    rows: Option<&crate::road_mesh::Rows>,
    band: Option<&[[f32; 2]]>,
    caps: [bool; 2],
) -> (RoadStrip, Option<Vec<[[f32; 3]; 2]>>, Option<Vec<[f32; 2]>>) {
    let mut out = s.clone();
    let n = s.points.len();
    let mut rows: Option<Vec<[[f32; 3]; 2]>> = rows.filter(|r| r.len() == n).map(<[_]>::to_vec);
    let mut band: Option<Vec<[f32; 2]>> = band.filter(|b| b.len() == n).map(<[_]>::to_vec);
    let total: f32 = s
        .points
        .windows(2)
        .map(|w| Vec3::from(w[0]).distance(Vec3::from(w[1])))
        .sum();
    let mut at = Vec::new();
    if caps[1] {
        at.push(total - FADE_M);
    }
    if caps[0] {
        at.push(FADE_M);
    }
    let lerp3 = |a: [f32; 3], b: [f32; 3], t: f32| Vec3::from(a).lerp(Vec3::from(b), t).to_array();
    for s_m in at {
        if s_m <= 0.0 || s_m >= total {
            continue;
        }
        let mut cum = 0.0;
        for i in 0..out.points.len() - 1 {
            let l = Vec3::from(out.points[i]).distance(Vec3::from(out.points[i + 1]));
            if cum + l > s_m {
                let t = (s_m - cum) / l.max(1e-6);
                if (s_m - cum) > 0.2 && (cum + l - s_m) > 0.2 {
                    let p = lerp3(out.points[i], out.points[i + 1], t);
                    out.points.insert(i + 1, p);
                    if let Some(r) = rows.as_mut() {
                        let q = [
                            lerp3(r[i][0], r[i + 1][0], t),
                            lerp3(r[i][1], r[i + 1][1], t),
                        ];
                        r.insert(i + 1, q);
                    }
                    if let Some(b) = band.as_mut() {
                        let q = [
                            b[i][0] + (b[i + 1][0] - b[i][0]) * t,
                            b[i][1] + (b[i + 1][1] - b[i][1]) * t,
                        ];
                        b.insert(i + 1, q);
                    }
                }
                break;
            }
            cum += l;
        }
    }
    (out, rows, band)
}

/// Writes the fade of every vertex from `base` on (by its distance to the
/// nearest of the dead ends `points`) into its `uv_b.x`.
pub fn apply_fade(m: &mut MeshArrays, base: usize, points: &[[f32; 2]]) {
    for k in base..m.positions.len() {
        let q = Vec2::new(m.positions[k][0], m.positions[k][2]);
        let d = points
            .iter()
            .map(|p| Vec2::from(*p).distance(q))
            .fold(f32::INFINITY, f32::min);
        let w = fade_at(d);
        if w > 0.0 {
            m.uvs_b[k][0] = m.uvs_b[k][0].round() + FADE_CODE * w;
        }
    }
}

/// A strip end that gets a cap (drawn heights, lifted).
pub struct CapEnd {
    pub at: Vec3,
    /// The end row [left, right] of the strip.
    pub row: [Vec3; 2],
    /// Horizontal direction out of the strip.
    pub out: Vec3,
    /// The road's grade going out (rise per metre).
    pub grade: f32,
    /// The along coordinate at the row, and whether it grows out (+1) or
    /// falls (−1, a strip's start).
    pub v: f32,
    pub dv: f32,
}

impl CapEnd {
    /// The row's corner on the left of `out` (the rim starts there) and
    /// the other one: (index in `row`, corner).
    fn corners(&self) -> [(usize, Vec3); 2] {
        let left = Vec3::new(self.out.z, 0.0, -self.out.x);
        if (self.row[0] - self.at).dot(left) >= (self.row[1] - self.at).dot(left) {
            [(0, self.row[0]), (1, self.row[1])]
        } else {
            [(1, self.row[1]), (0, self.row[0])]
        }
    }

    /// The height of the cap's plane at (x, z): the road's end, its
    /// grade going out and its fall across, kept over the terrain.
    fn height(&self, q: Vec3, ground: &dyn Fn(f32, f32) -> Option<f32>) -> f32 {
        let [(_, a), (_, b)] = self.corners();
        let left = Vec3::new(self.out.z, 0.0, -self.out.x);
        let span = (a - self.at).with_y(0.0).length() + (b - self.at).with_y(0.0).length();
        let across = if span > 1e-3 {
            ((a.y - b.y) / span).clamp(-CAP_MAX_GRADE, CAP_MAX_GRADE)
        } else {
            0.0
        };
        let off = (q - self.at).with_y(0.0);
        let plane = self.at.y
            + across * off.dot(left)
            + self.grade.clamp(-CAP_MAX_GRADE, CAP_MAX_GRADE) * off.dot(self.out);
        match ground(q.x, q.z) {
            Some(g) => plane.max(g + CAP_OVER_GROUND_M),
            None => plane,
        }
    }

    /// The cap's rim: [`CAP_PIECES`] + 1 points from the left corner of
    /// `out` round to the other, the corners exactly the row's.
    pub fn rim(&self, ground: &dyn Fn(f32, f32) -> Option<f32>) -> Vec<Vec3> {
        let [(_, a), (_, b)] = self.corners();
        (0..=CAP_PIECES)
            .map(|j| {
                if j == 0 {
                    return a;
                }
                if j == CAP_PIECES {
                    return b;
                }
                let q = self.polar(j as f32 / CAP_PIECES as f32, 1.0);
                q.with_y(self.height(q, ground))
            })
            .collect()
    }

    /// The point at share `t` of the half circle (0 the left corner, 1 the
    /// other) and share `f` of the radius (heights not set).
    fn polar(&self, t: f32, f: f32) -> Vec3 {
        let [(_, a), (_, b)] = self.corners();
        let (va, vb) = ((a - self.at).with_y(0.0), (b - self.at).with_y(0.0));
        let (ra, rb) = (va.length(), vb.length());
        let aa = va.z.atan2(va.x);
        let mut span = vb.z.atan2(vb.x) - aa;
        while span > std::f32::consts::PI {
            span -= std::f32::consts::TAU;
        }
        while span <= -std::f32::consts::PI {
            span += std::f32::consts::TAU;
        }
        // Round the side `out` points to.
        let mid = aa + span / 2.0;
        if Vec3::new(mid.cos(), 0.0, mid.sin()).dot(self.out) < 0.0 {
            span -= std::f32::consts::TAU * span.signum();
        }
        let ang = aa + span * t;
        let r = (ra + (rb - ra) * t) * f;
        self.at + Vec3::new(r * ang.cos(), 0.0, r * ang.sin())
    }
}

/// The cap at a dead end: the half disc of carriageway (`look`: the
/// strip's, without lines; road coordinates go on straight from the row,
/// so the surface's texture, ruts and wear run on without a seam), then
/// the kerb and sidewalk (`kerbs` [left, right] of the strip at this end,
/// `sidewalk`) and the lip, verge and skirt round its rim.
pub(crate) fn cap_mesh(
    m: &mut MeshArrays,
    end: &CapEnd,
    look: SurfaceLook,
    ctx: &RoadContext<'_>,
    dress: &DressLook,
    kerbs: [(f32, f32); 2],
    sidewalk: bool,
) {
    let corners = end.corners();
    let rim = end.rim(ctx.ground);
    let right = (end.row[1] - end.row[0]).with_y(0.0).normalize_or_zero();
    if right == Vec3::ZERO || end.out == Vec3::ZERO {
        return;
    }
    let uv = |q: Vec3| {
        let off = (q - end.at).with_y(0.0);
        [off.dot(right), end.v + end.dv * off.dot(end.out)]
    };
    // Centre, then ring by ring (CAP_PIECES + 1 points each).
    let base = m.positions.len() as u32;
    vertex(m, end.at, Vec3::Y, look.far, look.half, uv(end.at), look.b);
    for k in 1..=CAP_RINGS {
        let f = k as f32 / CAP_RINGS as f32;
        for j in 0..=CAP_PIECES {
            let q = if k == CAP_RINGS {
                rim[j as usize]
            } else {
                let q = end.polar(j as f32 / CAP_PIECES as f32, f);
                if j == 0 || j == CAP_PIECES {
                    // On the row: between its centre and corner.
                    let c = if j == 0 { corners[0].1 } else { corners[1].1 };
                    end.at.lerp(c, f)
                } else {
                    q.with_y(end.height(q, ctx.ground))
                }
            };
            vertex(m, q, Vec3::Y, look.far, look.half, uv(q), look.b);
        }
    }
    let from = m.indices.len();
    let ring = |k: u32, j: u32| base + 1 + (k - 1) * (CAP_PIECES + 1) + j;
    for j in 0..CAP_PIECES {
        crate::junction_mesh::push_up(m, [base, ring(1, j), ring(1, j + 1)]);
        for k in 1..CAP_RINGS {
            let (a0, a1, b0, b1) = (
                ring(k, j),
                ring(k, j + 1),
                ring(k + 1, j),
                ring(k + 1, j + 1),
            );
            crate::junction_mesh::push_up(m, [a0, b0, a1]);
            crate::junction_mesh::push_up(m, [a1, b0, b1]);
        }
    }
    // Where the ground falls away steeply its texture goes down it (spec
    // 4.6 step 6 *Texture in bends*); a cap has no lines.
    let to = m.indices.len();
    let ahead = end.out * end.dv;
    crate::road_mesh::lay_flat(m, from..to, [f64::from(ahead.x), f64::from(ahead.z)]);
    // The dress round the rim: the strip's left side turned round the end
    // (the rim runs from the left corner of `out`, the outside on its
    // left).
    let n = rim.len();
    let outs: Vec<Vec3> = (0..n)
        .map(|j| {
            if j == 0 {
                (corners[0].1 - corners[1].1)
                    .with_y(0.0)
                    .normalize_or_zero()
            } else if j == n - 1 {
                (corners[1].1 - corners[0].1)
                    .with_y(0.0)
                    .normalize_or_zero()
            } else {
                (rim[j] - end.at).with_y(0.0).normalize_or_zero()
            }
        })
        .collect();
    let mut arc = 0.0;
    let along: Vec<f32> = (0..n)
        .map(|j| {
            if j > 0 {
                arc += (rim[j] - rim[j - 1]).with_y(0.0).length();
            }
            end.v + end.dv * arc
        })
        .collect();
    let (k0, k1) = (kerbs[corners[0].0], kerbs[corners[1].0]);
    let kerbs: Vec<(f32, f32)> = (0..n)
        .map(|j| {
            let t = j as f32 / (n - 1) as f32;
            (k0.0 + (k1.0 - k0.0) * t, k0.1 + (k1.1 - k0.1) * t)
        })
        .collect();
    let decks: Vec<bool> = rim
        .iter()
        .map(|top| (ctx.deck)([top.x, top.y - crate::ROAD_SURFACE_LIFT_M, top.z]))
        .collect();
    let kerbs: Vec<(f32, f32)> = kerbs
        .iter()
        .zip(&decks)
        .map(|(k, &d)| if d { (0.0, 0.0) } else { *k })
        .collect();
    let narrow = vec![0.0; n];
    side_dress(
        m,
        &SideDress {
            side: -1.0,
            half: look.half,
            sidewalk: sidewalk && kerbs.iter().any(|k| k.0 > 0.0),
            edge: &rim,
            out: &outs,
            along: &along,
            kerbs: &kerbs,
            decks: &decks,
            narrow: &narrow,
            corner: false,
        },
        dress,
        ctx,
    );
}

#[cfg(test)]
mod tests;
