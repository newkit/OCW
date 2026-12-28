//! One road surface wherever two ways touch or lie on each other at one
//! height (spec 4.8.10 R3, v-next; the rider's words of 2026-12-26: "no
//! road goes on top of the other road. It's always one surface").
//!
//! A tile's roads come from many makers: strips, the fans at their ends,
//! junction surfaces, places, verges and the bands of side paths. Where two
//! of them cover the same ground within [`ONE_HEIGHT_M`] of each other,
//! [`settle`] gives it to one of them – the bigger way's
//! ([`ocw_world::junction::rank`], the same order in every tile and on the
//! server) – and cuts the other back to its edge:
//!
//! - triangle by triangle, on what is really drawn: nothing that a maker
//!   adds can lie on a road unseen;
//! - the cut's new corners lie on the bigger way's surface, so there is no
//!   step at the seam, and `road_seams::stitch` then gives both sides the
//!   same vertices;
//! - verges and bands are no carriageway: they give way to every one, also
//!   to one lying up to [`VERGE_OVER_M`] lower (the bank of a hairpin's upper
//!   leg over the lower one), with a face down to it at the cut;
//! - the lip and the skirt along a cut way's old edge go with its ground
//!   ([`lips`]): left alone they stand on the road, a dark line a few
//!   centimetres high;
//! - a road over itself (a hairpin whose legs touch): the stretch it
//!   passes first keeps the ground.
//!
//! What the next tiles draw over this one's ground ([`Round`]) cuts it back
//! too, so the seam between two tiles is no exception.
//!
//! [`in_tile`]: a strip's piece in a tile ends at the tile's edge. The
//! package's pieces share the whole segment that crosses it, and both tiles
//! drew it.

use std::collections::{HashMap, HashSet};
use std::ops::Range;

use bevy::math::{DVec2, DVec3, Vec3Swizzles};
use bevy::prelude::*;
use ocw_world::TileKey;
use ocw_world::junction::rank::{ONE_HEIGHT_M, Rank};
use ocw_world::package::RoadStrip;

use crate::package::MeshArrays;
use crate::road_mesh::{Kind, NO_STRIP, decode_b};

/// Two surfaces share an edge if they reach into each other less than this
/// (m; package coordinates are `f32`, 4 mm apart at 40 km).
pub const TOUCH_M: f64 = 0.01;
/// A piece thinner than this is left out (m; `stitch` closes the seam).
const THIN_M: f64 = 0.003;
/// The cut edge of the smaller way lies on the bigger one's surface where
/// they are this close (m); from there up to [`ONE_HEIGHT_M`] ever less,
/// so its next rows keep their heights where the two part.
const SEAM_M: f64 = 0.15;
/// A verge falls away beside its road: under another road's surface it is
/// left out down to this (m).
const VERGE_UNDER_M: f64 = 1.0;
/// And above one up to this (m; from there on it is a way under a road,
/// 4.8.6): the bank of a hairpin's upper leg ends at the lower one's edge.
const VERGE_OVER_M: f64 = 2.2;
/// The face that closes such a bank's end goes this far under the road (m).
const FACE_UNDER_M: f64 = 0.05;
/// A verge cut off at a road's edge ends this far under it (m).
const VERGE_LIP_M: f64 = 0.03;
/// A point this close to a tile's edge may lie on either side of it (m;
/// package coordinates are `f32`).
const EDGE_M: f64 = 0.01;
/// Two points this close are one (m; `f32` package metres).
const SAME_M: f32 = 0.005;
/// A strip's last segment shorter than this at a tile's edge (m) points up
/// to 15° off in `f32` metres, and the row at its end with it (a wedge of
/// 0.6 m² nobody drew, Black Forest north at (23534, 30000)).
const NEAR_EDGE_M: f32 = 0.1;
/// The last segment such a strip gets instead (m).
const END_M: f32 = 0.2;
/// Passes of [`settle`] at most.
const PASSES: usize = 3;
/// A lip under a road's surface by this much shows nowhere (m).
const LIP_UNDER_M: f64 = 0.02;
/// Cell of the triangle index (m).
const CELL_M: f64 = 4.0;

/// A surface the next tile draws that reaches into (or up to) this one.
pub struct Round {
    pub rank: Rank,
    /// Lifted, as drawn; with how far along its road each lies (m).
    pub tris: Vec<([Vec3; 3], f32)>,
}

/// What [`settle`] did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Settled {
    /// Triangles cut back, of them wholly left out.
    pub cut: usize,
    pub gone: usize,
    /// Triangles in their place.
    pub made: usize,
    /// Upright faces taken off the road.
    pub lips: usize,
}

struct Tri {
    /// Its place among the tile's triangles ([`usize::MAX`]: the next
    /// tile's).
    n: usize,
    v: [DVec3; 3],
    lo: DVec2,
    hi: DVec2,
    rank: Rank,
    /// Where along its road (m).
    along: f64,
}

impl Tri {
    /// Whether it keeps the ground both cover: the bigger way; of one way
    /// the stretch passed first; of the same stretch (one way in the data
    /// twice) the first drawn.
    fn before(&self, o: &Self) -> bool {
        self.rank < o.rank
            || (self.rank == o.rank
                && (self.along < o.along - 1e-3
                    || ((self.along - o.along).abs() <= 1e-3 && self.n < o.n && o.n != usize::MAX)))
    }

    fn new(n: usize, v: [Vec3; 3], rank: Rank, along: f64) -> Option<Self> {
        let v = v.map(|q| q.as_dvec3());
        let p = v.map(|q| q.xz());
        // Facing up (`road_holes::tri_at`): the ones facing down are not
        // drawn.
        if (p[1] - p[0]).perp_dot(p[2] - p[0]) > -1e-6 {
            return None;
        }
        Some(Self {
            n,
            lo: p[0].min(p[1]).min(p[2]),
            hi: p[0].max(p[1]).max(p[2]),
            v,
            rank,
            along,
        })
    }

    fn flat(&self) -> [DVec2; 3] {
        self.v.map(|q| q.xz())
    }

    /// The barycentric weights of `p`.
    fn weights(&self, p: DVec2) -> [f64; 3] {
        let [a, b, c] = self.flat();
        let d = (b - a).perp_dot(c - a);
        let w1 = (p - a).perp_dot(c - a) / d;
        let w2 = (b - a).perp_dot(p - a) / d;
        [1.0 - w1 - w2, w1, w2]
    }

    fn height(&self, p: DVec2) -> f64 {
        let w = self.weights(p);
        (0..3).map(|k| w[k] * self.v[k].y).sum()
    }

    /// How far `p` lies inside (negative: outside).
    fn inside(&self, p: DVec2) -> f64 {
        let q = self.flat();
        (0..3)
            .map(|k| -side(q[k], q[(k + 1) % 3], p))
            .fold(f64::INFINITY, f64::min)
    }
}

/// The signed distance of `p` from the line `a` – `b` (+ to its left seen
/// from below: outside an up-facing triangle walked in order).
fn side(a: DVec2, b: DVec2, p: DVec2) -> f64 {
    (b - a).perp_dot(p - a) / (b - a).length().max(1e-12)
}

/// Splits the convex `poly` along the line `a` – `b`: (outside, inside).
pub(crate) fn split(poly: &[DVec2], a: DVec2, b: DVec2) -> (Vec<DVec2>, Vec<DVec2>) {
    let (mut out, mut ins) = (Vec::new(), Vec::new());
    let n = poly.len();
    for i in 0..n {
        let (p, q) = (poly[i], poly[(i + 1) % n]);
        let (dp, dq) = (side(a, b, p), side(a, b, q));
        if dp >= 0.0 {
            out.push(p);
        }
        if dp <= 0.0 {
            ins.push(p);
        }
        if (dp > 0.0 && dq < 0.0) || (dp < 0.0 && dq > 0.0) {
            // From the outer end on: two triangles sharing the edge p – q
            // cut it at the same point.
            let (s, t, ds, dt) = if (p.x, p.y) <= (q.x, q.y) {
                (p, q, dp, dq)
            } else {
                (q, p, dq, dp)
            };
            let c = s + (t - s) * (ds / (ds - dt));
            out.push(c);
            ins.push(c);
        }
    }
    (out, ins)
}

fn area(poly: &[DVec2]) -> f64 {
    let n = poly.len();
    (0..n)
        .map(|i| poly[i].perp_dot(poly[(i + 1) % n]))
        .sum::<f64>()
        .abs()
        * 0.5
}

/// The mean width of a polygon (its area over its longest extent, m).
pub(crate) fn width(poly: &[DVec2]) -> f64 {
    if poly.len() < 3 {
        return 0.0;
    }
    let mut l = 0.0f64;
    for (i, p) in poly.iter().enumerate() {
        for q in &poly[i + 1..] {
            l = l.max(p.distance(*q));
        }
    }
    area(poly) / l.max(1e-9)
}

/// The part of `poly` inside the convex loop `q` (walked as an up-facing
/// triangle); `None`: they only touch.
pub(crate) fn common(poly: &[DVec2], q: &[DVec2]) -> Option<Vec<DVec2>> {
    let mut p = poly.to_vec();
    for k in 0..q.len() {
        p = split(&p, q[k], q[(k + 1) % q.len()]).1;
        if p.len() < 3 {
            return None;
        }
    }
    (width(&p) > 0.5 * TOUCH_M).then_some(p)
}

/// The parts of `poly` outside the convex loop `q`; returns the part
/// inside.
pub(crate) fn minus(
    poly: Vec<DVec2>,
    q: &[DVec2],
    out: &mut Vec<Vec<DVec2>>,
) -> Option<Vec<DVec2>> {
    if common(&poly, q).is_none() {
        out.push(poly);
        return None;
    }
    let mut rest = poly;
    for k in 0..q.len() {
        let (o, i) = split(&rest, q[k], q[(k + 1) % q.len()]);
        if width(&o) > THIN_M {
            out.push(o);
        }
        if i.len() < 3 {
            return None;
        }
        rest = i;
    }
    Some(rest)
}

/// Whether the two at most touch: all of one lies outside an edge of the
/// other (what [`common`] would find is narrower than [`TOUCH_M`]).
fn apart(a: &Tri, b: &Tri) -> bool {
    let (p, q) = (a.flat(), b.flat());
    let out = |t: &[DVec2; 3], o: &[DVec2; 3]| {
        (0..3).any(|k| {
            let e = t[(k + 1) % 3] - t[k];
            let least = -0.5 * TOUCH_M * e.length();
            o.iter().all(|&v| e.perp_dot(v - t[k]) >= least)
        })
    };
    out(&p, &q) || out(&q, &p)
}

/// The part of the convex `poly` where the linear `f` is not negative;
/// whether some was cut off.
pub(crate) fn where_not_negative(poly: &[DVec2], f: impl Fn(DVec2) -> f64) -> (Vec<DVec2>, bool) {
    let v: Vec<f64> = poly.iter().map(|&p| f(p)).collect();
    if v.iter().all(|&v| v >= 0.0) {
        return (poly.to_vec(), false);
    }
    let n = poly.len();
    let mut out = Vec::with_capacity(n + 1);
    for i in 0..n {
        let j = (i + 1) % n;
        if v[i] >= 0.0 {
            out.push(poly[i]);
        }
        if (v[i] >= 0.0) != (v[j] >= 0.0) {
            out.push(poly[i] + (poly[j] - poly[i]) * (v[i] / (v[i] - v[j])));
        }
    }
    (out, true)
}

/// The ground of `me` that `u` holds: what they share where `u` lies at
/// most `below` under and `above` over it. `None`: nothing.
fn held(me: &Tri, u: &Tri, below: f64, above: f64) -> Option<Vec<DVec2>> {
    if apart(me, u) {
        return None;
    }
    let c = common(&me.flat(), &u.flat())?;
    let dy = |p: DVec2| u.height(p) - me.height(p);
    let (c, cut0) = where_not_negative(&c, |p| dy(p) + below);
    let (c, cut1) = where_not_negative(&c, |p| above - dy(p));
    if !cut0 && !cut1 {
        return Some(u.flat().to_vec());
    }
    (c.len() >= 3 && width(&c) > 0.5 * TOUCH_M).then_some(c)
}

/// A cut triangle, its new corners per piece and the faces at their ends.
type Made = (usize, Vec<Vec<DVec3>>, Vec<[DVec3; 4]>);

/// The face under the edge `a` – `b` of a verge's piece where it was cut off
/// at the road `u` lying lower: from the verge down under the road (top a,
/// bottom a, top b, bottom b; it faces the road).
fn face(u: &Tri, a: DVec2, b: DVec2, top: &impl Fn(DVec2) -> DVec3) -> Option<[DVec3; 4]> {
    let d = b - a;
    let touch = -0.5 * TOUCH_M;
    if d.length() < 0.02 || u.inside(a) < touch || u.inside(b) < touch {
        return None;
    }
    // On the piece's outer side of the edge lies the road.
    let out = DVec2::new(-d.y, d.x) / d.length();
    if u.inside(0.5 * (a + b) + TOUCH_M * out) < 0.0 {
        return None;
    }
    let (p, q) = (top(a), top(b));
    let (hp, hq) = (p.y - u.height(a), q.y - u.height(b));
    if hp.max(hq) < 0.02 || hp.max(hq) > VERGE_OVER_M - 0.01 {
        return None;
    }
    let down = |p: DVec3, h: f64| DVec3::new(p.x, p.y - h.max(0.0) - FACE_UNDER_M, p.z);
    Some([p, down(p, hp), q, down(q, hq)])
}

/// The carriageway triangles of a tile's roads and of the next tiles': where
/// each is and its box. The rest is read from the mesh when it is asked for:
/// kept for every triangle it was the largest moment of a tile's build
/// (spec 10G *Where a phone's memory goes*).
struct Roads<'a> {
    m: &'a MeshArrays,
    own: &'a [u32],
    /// Per triangle of `m`: how far along its road (m).
    along: &'a [f32],
    ranks: &'a [Rank],
    round: &'a [Round],
    list: Vec<Road>,
}

struct Road {
    /// [`OF_TILE`], else of `round` which …
    of: u32,
    /// … and which triangle of it.
    n: u32,
    lo: Vec2,
    hi: Vec2,
}

const OF_TILE: u32 = u32::MAX;

impl<'a> Roads<'a> {
    /// Those of the tile that `keep` names, and all of `round`.
    fn new(
        m: &'a MeshArrays,
        own: &'a [u32],
        along: &'a [f32],
        ranks: &'a [Rank],
        round: &'a [Round],
        keep: impl Fn(&[u32; 3]) -> bool,
    ) -> Self {
        let tile = || {
            let all = m.indices.as_chunks::<3>().0.iter().enumerate();
            let kind = |t: &[u32; 3]| decode_b(m.uvs_b[t[0] as usize][0]).1;
            all.filter(move |(_, t)| kind(t) == Kind::Surface as u8)
        };
        let n = tile().count() + round.iter().map(|r| r.tris.len()).sum::<usize>();
        let mut out = Self {
            m,
            own,
            along,
            ranks,
            round,
            list: Vec::with_capacity(n),
        };
        for (n, t) in tile() {
            if keep(t) {
                out.add(OF_TILE, n);
            }
        }
        for (k, r) in round.iter().enumerate() {
            for n in 0..r.tris.len() {
                out.add(k as u32, n);
            }
        }
        out
    }

    fn add(&mut self, of: u32, n: usize) {
        if let Some(t) = self.tri(of, n) {
            self.list.push(Road {
                of,
                n: n as u32,
                // (Of `f32` corners: exact.)
                lo: t.lo.as_vec2(),
                hi: t.hi.as_vec2(),
            });
        }
    }

    fn tri(&self, of: u32, n: usize) -> Option<Tri> {
        if of != OF_TILE {
            let r = &self.round[of as usize];
            let (v, along) = r.tris[n];
            return Tri::new(usize::MAX, v, r.rank, f64::from(along));
        }
        let t = [0, 1, 2].map(|k| self.m.indices[3 * n + k] as usize);
        let v = t.map(|i| Vec3::from(self.m.positions[i]));
        let rank = self.ranks.get(self.own[n] as usize).copied();
        Tri::new(n, v, rank.unwrap_or(Rank::LAST), f64::from(self.along[n]))
    }

    fn get(&self, i: u32) -> Tri {
        let r = &self.list[i as usize];
        self.tri(r.of, r.n as usize).expect("listed: it faces up")
    }
}

/// Where along its road triangle `t` lies by its texture (m).
fn texture_along(m: &MeshArrays, t: &[u32; 3]) -> f32 {
    (t.iter().map(|&i| m.uvs[i as usize][1])).fold(f32::INFINITY, f32::min)
}

/// The triangles by cells of [`CELL_M`].
struct Cells {
    lo: [i32; 2],
    n: [i32; 2],
    /// Where each cell's triangles begin in `list`.
    first: Vec<u32>,
    list: Vec<u32>,
}

impl Cells {
    fn new(tris: &[Road]) -> Self {
        let (mut lo, mut hi) = ([0; 2], [-1; 2]);
        for (i, t) in tris.iter().enumerate() {
            let (a, b) = Self::span(t.lo.as_dvec2(), t.hi.as_dvec2());
            for k in 0..2 {
                lo[k] = if i == 0 { a[k] } else { lo[k].min(a[k]) };
                hi[k] = if i == 0 { b[k] } else { hi[k].max(b[k]) };
            }
        }
        let n = [hi[0] - lo[0] + 1, hi[1] - lo[1] + 1];
        let mut out = Self {
            lo,
            n,
            first: vec![0; (n[0] * n[1]) as usize + 1],
            list: Vec::new(),
        };
        // Counted, then filled from the back.
        for t in tris {
            out.each(t, |s, c| s.first[c] += 1);
        }
        let mut sum = 0;
        for f in &mut out.first {
            sum += *f;
            *f = sum;
        }
        out.list = vec![0; sum as usize];
        for (i, t) in tris.iter().enumerate().rev() {
            out.each(t, |s, c| {
                s.first[c] -= 1;
                let at = s.first[c] as usize;
                s.list[at] = i as u32;
            });
        }
        out
    }

    /// The cells from `lo` to `hi`.
    fn span(lo: DVec2, hi: DVec2) -> ([i32; 2], [i32; 2]) {
        let c = |v: DVec2| [(v.x / CELL_M).floor() as i32, (v.y / CELL_M).floor() as i32];
        (c(lo), c(hi))
    }

    /// The cells the triangle `t` of `m` lies in.
    fn of(m: &MeshArrays, t: &[u32; 3]) -> impl Iterator<Item = [i32; 2]> + use<> {
        let p = t.map(|i| Vec3::from(m.positions[i as usize]).xz().as_dvec2());
        let (a, b) = Self::span(p[0].min(p[1]).min(p[2]), p[0].max(p[1]).max(p[2]));
        (a[1]..=b[1]).flat_map(move |z| (a[0]..=b[0]).map(move |x| [x, z]))
    }

    fn each(&mut self, t: &Road, mut f: impl FnMut(&mut Self, usize)) {
        let (a, b) = Self::span(t.lo.as_dvec2(), t.hi.as_dvec2());
        for z in a[1]..=b[1] {
            for x in a[0]..=b[0] {
                let c = (z - self.lo[1]) * self.n[0] + x - self.lo[0];
                f(self, c as usize);
            }
        }
    }

    /// The triangles in the cells `a` to `b` (each once, in order).
    fn within(&self, a: [i32; 2], b: [i32; 2], out: &mut Vec<u32>) {
        for z in a[1].max(self.lo[1])..=b[1].min(self.lo[1] + self.n[1] - 1) {
            for x in a[0].max(self.lo[0])..=b[0].min(self.lo[0] + self.n[0] - 1) {
                let c = ((z - self.lo[1]) * self.n[0] + x - self.lo[0]) as usize;
                out.extend(&self.list[self.first[c] as usize..self.first[c + 1] as usize]);
            }
        }
        out.sort_unstable();
        out.dedup();
    }

    /// The triangles in the cells `t` lies in that `of` names (each once,
    /// in order).
    fn near(&self, t: &Tri, of: impl Fn(u32) -> bool, out: &mut Vec<u32>) {
        out.clear();
        let (a, b) = Self::span(t.lo, t.hi);
        for z in a[1].max(self.lo[1])..=b[1].min(self.lo[1] + self.n[1] - 1) {
            for x in a[0].max(self.lo[0])..=b[0].min(self.lo[0] + self.n[0] - 1) {
                let c = ((z - self.lo[1]) * self.n[0] + x - self.lo[0]) as usize;
                let list = &self.list[self.first[c] as usize..self.first[c + 1] as usize];
                out.extend(list.iter().copied().filter(|&i| of(i)));
            }
        }
        out.sort_unstable();
        out.dedup();
    }
}

fn key(p: [f32; 3]) -> [u32; 3] {
    p.map(|c| (c + 0.0).to_bits())
}

/// Gives every point of the ground to one surface (see the module). `own`:
/// per triangle of `m` its owner, an index into `ranks` ([`NO_STRIP`]: the
/// fans between strips); kept in step with `m`'s triangles.
///
/// The seams move corners, and a piece tilted by that may come near the
/// surface under it: what the first pass changed is looked at again.
///
/// `passed`: how far along their road the triangles lie whose texture does
/// not say it (`road_mesh::Passed`).
pub(crate) fn settle(
    m: &mut MeshArrays,
    own: &mut Vec<u32>,
    ranks: &[Rank],
    round: &[Round],
    passed: &[(Range<usize>, f32)],
) -> Settled {
    let mut done = Settled::default();
    let mut along: Vec<f32> = (m.indices.as_chunks::<3>().0.iter())
        .map(|t| texture_along(m, t))
        .collect();
    for (span, at) in passed {
        along[span.start / 3..span.end / 3].fill(*at);
    }
    let mut look: Option<Vec<bool>> = None;
    for _ in 0..PASSES {
        let (s, next) = pass(m, own, &mut along, ranks, round, look.as_deref());
        done.cut += s.cut;
        done.gone += s.gone;
        done.made += s.made;
        if s.cut == 0 {
            break;
        }
        look = Some(next);
    }
    done.lips = lips(m, own, &along, ranks, round);
    done
}

/// Takes the upright faces of a way (its lip, its skirt) off the
/// carriageway of a bigger one: where a face rises less than
/// [`ONE_HEIGHT_M`] over that road, it was the edge of ground [`settle`]
/// gave to it (a band's lip stood on the tarmac as a line 70 m long, Black
/// Forest north at (-7485, -6901), the review of 2026-12-26). Higher ones
/// are walls (4.8.6). Returns how many triangles it cut.
fn lips(
    m: &mut MeshArrays,
    own: &mut Vec<u32>,
    along: &[f32],
    ranks: &[Rank],
    round: &[Round],
) -> usize {
    let kind_of = |m: &MeshArrays, i: u32| decode_b(m.uvs_b[i as usize][0]).1;
    if m.uvs_b.len() != m.positions.len() || own.len() != m.indices.len() / 3 {
        return 0;
    }
    let rank = |o: u32| ranks.get(o as usize).copied().unwrap_or(Rank::LAST);
    let tris = Roads::new(m, own, along, ranks, round, |_| true);
    let cells = Cells::new(&tris.list);
    let mut near: Vec<u32> = Vec::new();
    // Per cut face the stretches of it that stay (as parts of its length).
    let mut cuts: Vec<(usize, [usize; 2], Vec<[f64; 2]>)> = Vec::new();
    for (ti, t) in m.indices.as_chunks::<3>().0.iter().enumerate() {
        if kind_of(m, t[0]) != Kind::Wall as u8 {
            continue;
        }
        let v = t.map(|i| Vec3::from(m.positions[i as usize]).as_dvec3());
        let flat = v.map(|q| q.xz());
        // Its line on the ground: its longest side seen from above.
        let len = |i: usize, k: usize| flat[i].distance(flat[k]);
        let [a, b] = [[0, 1], [1, 2], [2, 0]]
            .into_iter()
            .max_by(|x, y| len(x[0], x[1]).total_cmp(&len(y[0], y[1])))
            .expect("three sides");
        let l = len(a, b);
        if l < TOUCH_M {
            continue;
        }
        let dir = (flat[b] - flat[a]) / l;
        let part = |p: DVec2| (p - flat[a]).dot(dir) / l;
        let mine = rank(own[ti]);
        let (lo, hi) = (
            flat[0].min(flat[1]).min(flat[2]),
            flat[0].max(flat[1]).max(flat[2]),
        );
        let (ca, cb) = Cells::span(lo, hi);
        near.clear();
        cells.within(ca, cb, &mut near);
        let mut gone: Vec<[f64; 2]> = Vec::new();
        for &i in &near {
            let r = &tris.list[i as usize];
            let (from, to) = (r.lo.as_dvec2(), r.hi.as_dvec2());
            if from.x > hi.x || from.y > hi.y || to.x < lo.x || to.y < lo.y {
                continue;
            }
            let u = tris.get(i);
            if u.rank >= mine {
                continue;
            }
            // The part of its line on the road's triangle (not one along
            // the edge).
            let (mut f, mut g) = (0.0f64, 1.0f64);
            let q = u.flat();
            for k in 0..3 {
                let (x, y) = (q[k], q[(k + 1) % 3]);
                let (da, db) = (side(x, y, flat[a]), side(x, y, flat[b]));
                if da > 0.0 && db > 0.0 {
                    (f, g) = (1.0, 0.0);
                } else if da > 0.0 {
                    f = f.max(da / (da - db));
                } else if db > 0.0 {
                    g = g.min(da / (da - db));
                }
            }
            let mid = flat[a] + dir * (0.5 * (f + g) * l);
            if (g - f) * l < 0.5 * TOUCH_M || u.inside(mid) < 0.5 * TOUCH_M {
                continue;
            }
            // Its top there: over the road, but no wall.
            let face = [v[0], v[1], v[2]];
            let mut top = f64::NEG_INFINITY;
            let mut over = |s: f64, y: f64| {
                top = top.max(y - u.height(flat[a] + dir * (s * l)));
            };
            for k in 0..3 {
                let (x, y) = (face[k], face[(k + 1) % 3]);
                let (sx, sy) = (part(x.xz()), part(y.xz()));
                for (s, h) in [(sx, x.y), (sy, y.y)] {
                    if s >= f - 1e-9 && s <= g + 1e-9 {
                        over(s, h);
                    }
                }
                for s in [f, g] {
                    if (sx - s) * (sy - s) < 0.0 {
                        over(s, x.y + (y.y - x.y) * (s - sx) / (sy - sx));
                    }
                }
            }
            if top > -LIP_UNDER_M && top < ONE_HEIGHT_M {
                gone.push([f, g]);
            }
        }
        if gone.is_empty() {
            continue;
        }
        gone.sort_by(|x, y| x[0].total_cmp(&y[0]));
        let mut stay = Vec::new();
        let mut at = 0.0f64;
        for [f, g] in gone {
            if (f - at) * l > TOUCH_M {
                stay.push([at, f]);
            }
            at = at.max(g);
        }
        if (1.0 - at) * l > TOUCH_M {
            stay.push([at, 1.0]);
        }
        cuts.push((ti, [a, b], stay));
    }
    if cuts.is_empty() {
        return 0;
    }
    let mut keep = vec![true; own.len()];
    let mut added: Vec<([u32; 3], u32)> = Vec::new();
    for (ti, [a, b], stay) in &cuts {
        keep[*ti] = false;
        let c = [0, 1, 2].map(|k| m.indices[3 * ti + k] as usize);
        let flat = c.map(|i| Vec3::from(m.positions[i]).as_dvec3().xz());
        let d = flat[*b] - flat[*a];
        let s = [0, 1, 2].map(|k| (flat[k] - flat[*a]).dot(d) / d.length_squared());
        for [f, g] in stay {
            // The face between `f` and `g`: corners as weights of its own.
            let mut poly: Vec<[f64; 3]> = vec![[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
            for (at, sign) in [(*f, 1.0), (*g, -1.0)] {
                let d = |w: &[f64; 3]| sign * ((0..3).map(|k| w[k] * s[k]).sum::<f64>() - at);
                let n = poly.len();
                let mut next = Vec::with_capacity(n + 1);
                for i in 0..n {
                    let (p, q) = (poly[i], poly[(i + 1) % n]);
                    let (dp, dq) = (d(&p), d(&q));
                    if dp >= 0.0 {
                        next.push(p);
                    }
                    if dp * dq < 0.0 {
                        let r = dp / (dp - dq);
                        next.push(std::array::from_fn(|k| p[k] + (q[k] - p[k]) * r));
                    }
                }
                poly = next;
            }
            if poly.len() < 3 {
                continue;
            }
            let ix: Vec<u32> = poly
                .iter()
                .map(|w| {
                    let w = w.map(|w| w as f32);
                    let mix =
                        |f: &dyn Fn(usize) -> f32| -> f32 { (0..3).map(|k| w[k] * f(c[k])).sum() };
                    m.positions
                        .push(std::array::from_fn(|k| mix(&|i| m.positions[i][k])));
                    m.normals
                        .push(std::array::from_fn(|k| mix(&|i| m.normals[i][k])));
                    m.colors
                        .push(std::array::from_fn(|k| mix(&|i| m.colors[i][k])));
                    m.uvs.push(std::array::from_fn(|k| mix(&|i| m.uvs[i][k])));
                    // (A wall's second number is a place on it, `road_walls`.)
                    m.uvs_b.push([m.uvs_b[c[0]][0], mix(&|i| m.uvs_b[i][1])]);
                    (m.positions.len() - 1) as u32
                })
                .collect();
            for k in 1..ix.len() - 1 {
                added.push(([ix[0], ix[k], ix[k + 1]], own[*ti]));
            }
        }
    }
    let mut at = 0;
    for (ti, k) in keep.iter().enumerate() {
        if *k {
            m.indices.copy_within(3 * ti..3 * ti + 3, 3 * at);
            own[at] = own[ti];
            at += 1;
        }
    }
    m.indices.truncate(3 * at);
    own.truncate(at);
    for (t, o) in added {
        m.indices.extend(t);
        own.push(o);
    }
    cuts.len()
}

/// One pass of [`settle`] over the triangles `look` names and those near
/// them (`None`: all); returns which triangles it changed.
fn pass(
    m: &mut MeshArrays,
    own: &mut Vec<u32>,
    along: &mut Vec<f32>,
    ranks: &[Rank],
    round: &[Round],
    look: Option<&[bool]>,
) -> (Settled, Vec<bool>) {
    let mut done = Settled::default();
    let kind_of = |m: &MeshArrays, i: u32| decode_b(m.uvs_b[i as usize][0]).1;
    if m.uvs_b.len() != m.positions.len() || own.len() != m.indices.len() / 3 {
        return (done, Vec::new());
    }
    // A later pass: only where the one before changed something.
    let hot: Option<HashSet<[i32; 2]>> = look.map(|look| {
        let all = m.indices.as_chunks::<3>().0.iter().zip(look);
        all.filter(|(_, l)| **l)
            .flat_map(|(t, _)| Cells::of(m, t))
            .collect()
    });
    let cold = |m: &MeshArrays, t: &[u32; 3]| {
        hot.as_ref()
            .is_some_and(|h| !Cells::of(m, t).any(|c| h.contains(&c)))
    };
    // Every carriageway triangle, by cells.
    let tris = Roads::new(m, own, along, ranks, round, |t| !cold(m, t));
    let cells = Cells::new(&tris.list);
    // The triangles' cuts.
    let mut made: Vec<Made> = Vec::new();
    let mut moved: HashMap<(u32, [u32; 3]), f32> = HashMap::new();
    let mut near: Vec<u32> = Vec::new();
    for (ti, t) in m.indices.as_chunks::<3>().0.iter().enumerate() {
        let kind = kind_of(m, t[0]);
        let road = kind == Kind::Surface as u8;
        if !road && kind != Kind::Shoulder as u8 && kind != Kind::Sidewalk as u8 || cold(m, t) {
            continue;
        }
        let corners = t.map(|i| Vec3::from(m.positions[i as usize]));
        let rank = ranks.get(own[ti] as usize).copied().unwrap_or(Rank::LAST);
        let Some(me) = Tri::new(ti, corners, rank, f64::from(along[ti])) else {
            continue;
        };
        let all = look.is_none_or(|look| look[ti]);
        let of = |i: u32| {
            let r = &tris.list[i as usize];
            let (lo, hi) = (r.lo.as_dvec2(), r.hi.as_dvec2());
            let hot = |l: &[bool]| r.of == OF_TILE && l.get(r.n as usize).copied().unwrap_or(false);
            lo.x < me.hi.x
                && lo.y < me.hi.y
                && hi.x > me.lo.x
                && hi.y > me.lo.y
                && (all || look.is_some_and(hot))
                && (!road || tris.get(i).before(&me))
        };
        cells.near(&me, of, &mut near);
        if near.is_empty() {
            continue;
        }
        let whole: Vec<DVec2> = me.flat().to_vec();
        // The surfaces that hold some of its ground.
        let (below, above) = if road {
            (ONE_HEIGHT_M, ONE_HEIGHT_M)
        } else {
            (VERGE_OVER_M, VERGE_UNDER_M)
        };
        let mut over: Vec<(Tri, Vec<DVec2>)> = near
            .iter()
            .map(|&i| tris.get(i))
            .filter_map(|u| held(&me, &u, below, above).map(|c| (u, c)))
            .collect();
        if over.is_empty() {
            continue;
        }
        over.sort_by(|(a, _), (b, _)| a.rank.cmp(&b.rank).then(a.along.total_cmp(&b.along)));
        let mut parts = vec![whole];
        for (_, ground) in &over {
            let mut next = Vec::with_capacity(parts.len() + 2);
            for p in parts {
                minus(p, ground, &mut next);
            }
            parts = next;
            if parts.is_empty() {
                break;
            }
        }
        // The seam on the surface that holds the ground beside it.
        let lifted = |p: DVec2| -> DVec3 {
            let h = me.height(p);
            let y = over
                .iter()
                .find(|(u, _)| u.inside(p) > -0.5 * TOUCH_M)
                .map_or(h, |(u, _)| {
                    let dy = u.height(p) - h;
                    if !road {
                        // A verge ends just under the road's edge; a bank
                        // higher over it ends there with a face.
                        return if dy < -ONE_HEIGHT_M {
                            h
                        } else {
                            h.min(u.height(p) - VERGE_LIP_M)
                        };
                    }
                    let t = (ONE_HEIGHT_M - dy.abs()) / (ONE_HEIGHT_M - SEAM_M);
                    h + dy * t.clamp(0.0, 1.0)
                });
            DVec3::new(p.x, y, p.y)
        };
        for (k, q) in corners.iter().enumerate() {
            let y = lifted(me.flat()[k]).y as f32;
            if (y - q.y).abs() > 1e-4 {
                moved.insert((own[ti], key(q.to_array())), y);
            }
        }
        let mut faces: Vec<[DVec3; 4]> = Vec::new();
        for p in parts.iter().filter(|_| !road) {
            for (i, &a) in p.iter().enumerate() {
                let b = p[(i + 1) % p.len()];
                faces.extend(over.iter().find_map(|(u, _)| face(u, a, b, &lifted)));
            }
        }
        done.cut += 1;
        done.gone += usize::from(parts.is_empty());
        made.push((
            ti,
            parts
                .into_iter()
                .map(|p| p.into_iter().map(lifted).collect())
                .collect(),
            faces,
        ));
    }
    if made.is_empty() {
        return (done, Vec::new());
    }
    let mut keep = vec![true; own.len()];
    let mut added: Vec<([u32; 3], u32, f32)> = Vec::new();
    for (ti, parts, faces) in made {
        keep[ti] = false;
        let (who, at) = (own[ti], along[ti]);
        let corner = [0, 1, 2].map(|k| m.indices[3 * ti + k] as usize);
        let v = corner.map(|i| Vec3::from(m.positions[i]));
        let Some(me) = Tri::new(ti, v, Rank::LAST, 0.0) else {
            continue;
        };
        let put = |m: &mut MeshArrays, p: &[DVec3], n: Option<Vec3>| -> Vec<u32> {
            p.iter()
                .map(|q| {
                    let w = me.weights(q.xz()).map(|w| w as f32);
                    let mix = |f: &dyn Fn(usize) -> f32| -> f32 {
                        (0..3).map(|k| w[k] * f(corner[k])).sum()
                    };
                    m.positions.push(q.as_vec3().to_array());
                    m.normals.push(n.map_or_else(
                        || std::array::from_fn(|c| mix(&|i| m.normals[i][c])),
                        |n| n.to_array(),
                    ));
                    m.colors
                        .push(std::array::from_fn(|c| mix(&|i| m.colors[i][c])));
                    m.uvs.push(std::array::from_fn(|c| mix(&|i| m.uvs[i][c])));
                    m.uvs_b
                        .push(std::array::from_fn(|c| mix(&|i| m.uvs_b[i][c])));
                    (m.positions.len() - 1) as u32
                })
                .collect()
        };
        for [a, b, c, d] in faces {
            let n = (b - a).cross(c - a).as_vec3().normalize_or_zero();
            let ix = put(m, &[a, b, c, d], Some(n));
            // Its texture goes down it a metre per metre, square to its top
            // (from above it is a line: one streak; spec 4.6 *Texture in
            // bends*).
            let [s, t] = [ix[0], ix[2]].map(|i| Vec2::from(m.uvs[i as usize]));
            let down = (t - s).perp().normalize_or(Vec2::X);
            for (i, h) in [(ix[1], a.y - b.y), (ix[3], c.y - d.y)] {
                let uv = Vec2::from(m.uvs[i as usize]) + down * h as f32;
                m.uvs[i as usize] = uv.to_array();
            }
            added.push(([ix[0], ix[1], ix[2]], who, at));
            added.push(([ix[1], ix[3], ix[2]], who, at));
        }
        for p in parts {
            let ix = put(m, &p, None);
            for k in 1..ix.len() - 1 {
                let t = [ix[0], ix[k], ix[k + 1]];
                let q = t.map(|i| Vec3::from(m.positions[i as usize]).xz());
                if (q[1] - q[0]).perp_dot(q[2] - q[0]).abs() > 1e-7 {
                    added.push((t, who, at));
                }
            }
        }
    }
    // The corners the cut triangles shared with others of their road.
    let mut changed = vec![false; own.len()];
    if !moved.is_empty() {
        let mut to: HashMap<u32, f32> = HashMap::new();
        for (ti, t) in m.indices.as_chunks::<3>().0.iter().enumerate() {
            if keep[ti] {
                for &i in t {
                    if let Some(y) = moved.get(&(own[ti], key(m.positions[i as usize]))) {
                        to.insert(i, *y);
                    }
                }
            }
        }
        for (ti, t) in m.indices.as_chunks::<3>().0.iter().enumerate() {
            changed[ti] = keep[ti] && t.iter().any(|i| to.contains_key(i));
        }
        for (i, y) in to {
            m.positions[i as usize][1] = y;
        }
    }
    let mut at = 0;
    for (ti, k) in keep.iter().enumerate() {
        if *k {
            m.indices.copy_within(3 * ti..3 * ti + 3, 3 * at);
            own[at] = own[ti];
            along[at] = along[ti];
            changed[at] = changed[ti];
            at += 1;
        }
    }
    m.indices.truncate(3 * at);
    own.truncate(at);
    along.truncate(at);
    changed.truncate(at);
    done.made = added.len();
    for (t, o, a) in added {
        m.indices.extend(t);
        own.push(o);
        along.push(a);
        changed.push(true);
    }
    (done, changed)
}

/// Strip `s` of tile `key` up to the tile's edge: where its first or last
/// segment crosses it, cut there (both tiles compute the same point); the
/// next tile draws the rest. `None`: nothing to cut.
pub fn in_tile(s: &RoadStrip, key: TileKey, size: f64) -> Option<RoadStrip> {
    let n = s.points.len();
    if n < 2 {
        return None;
    }
    let tile = |q: [f32; 3]| TileKey::containing([f64::from(q[0]), f64::from(q[2])], size);
    let (a, b) = (tile(s.points[0]), tile(s.points[n - 1]));
    let mut out: Option<RoadStrip> = None;
    let mut cut = |first: bool| {
        let s = out.get_or_insert_with(|| s.clone());
        // Only the end's last segment comes from outside. A point on the
        // edge itself may be the next tile's here and this one's for the
        // builder (it cut in `f64`): that segment is the next tile's.
        let (o, i) = loop {
            let n = s.points.len();
            if n < 2 {
                s.points.clear();
                return;
            }
            let (o, i) = if first { (0, 1) } else { (n - 1, n - 2) };
            if tile(s.points[i]) == key {
                break (o, i);
            }
            // (Any other strip reaching far out is drawn as it is.)
            let lo = key.origin(size);
            let on_edge = [(0, 0), (2, 1)].iter().all(|&(c, k)| {
                let d = f64::from(s.points[i][c]) - lo[k];
                (-EDGE_M..=size + EDGE_M).contains(&d)
            });
            if !on_edge {
                return;
            }
            let gone = Vec3::from(s.points[o]).distance(Vec3::from(s.points[i]));
            s.points.remove(o);
            if first {
                s.dress.start_m += gone;
                for c in &mut s.dress.crossings {
                    c.along_m -= gone;
                }
            }
        };
        let n = s.points.len();
        let q = edge_point(s.points[o], s.points[i], size);
        let gone = Vec3::from(s.points[o]).distance(Vec3::from(q));
        // A point of the road on the edge but for `f32` stays where it is:
        // two strips that meet there still end in the same bits, and the
        // bend between them is drawn.
        if gone < SAME_M {
            return;
        }
        if n > 2 && Vec3::from(q).distance(Vec3::from(s.points[i])) < SAME_M {
            s.points.remove(o);
            return;
        }
        let back = (Vec3::from(s.points[i]) - Vec3::from(s.points[o])).normalize_or_zero();
        s.points[o] = q;
        if first {
            s.dress.start_m += gone;
            for c in &mut s.dress.crossings {
                c.along_m -= gone;
            }
        }
        end_row(s, first, back, |q| tile(q) == key);
    };
    if a != key {
        cut(true);
    }
    if b != key {
        cut(false);
    }
    if let Some(s) = &mut out {
        // A crossing on the piece cut off: at the edge.
        let len: f32 = s
            .points
            .windows(2)
            .map(|w| Vec3::from(w[0]).distance(Vec3::from(w[1])))
            .sum();
        for c in &mut s.dress.crossings {
            c.along_m = c.along_m.clamp(0.0, len);
        }
        if len < 0.01 {
            s.points.clear();
        }
    }
    out
}

/// Strip `s` ends at a tile's edge a few centimetres after its last bend
/// or station: that point moves a little back along the line the road goes
/// on (`back`: into the tile), so that the end row points where the road
/// goes there. `first`: its first point ends there, else its last. Not
/// where the point before the bend is no longer in the tile (`inside`): a
/// road that only touches the tile has no room for it.
fn end_row(s: &mut RoadStrip, first: bool, back: Vec3, inside: impl Fn([f32; 3]) -> bool) {
    let n = s.points.len();
    if n < 3 {
        return;
    }
    let at = |k: usize| if first { k } else { n - 1 - k };
    let [q, i, h] = [0, 1, 2].map(|k| Vec3::from(s.points[at(k)]));
    let short = q.distance(i);
    if short >= NEAR_EDGE_M {
        return;
    }
    let to = q + back * END_M;
    let into = i - h;
    let room = inside(h.into()) && into.length() > 2.0 * END_M;
    // (Never at a sharp bend: there it would leave the road.)
    if room && into.normalize().dot(-back) > 0.8 {
        s.points[at(1)] = to.into();
    } else if short < 0.01 {
        s.points.remove(at(1));
    }
}

/// The same for strip `s` of edge `e` where the edge itself ends on a
/// tile's edge: a grid block's line cut the road there, not its strip,
/// which goes on past it and is cut by [`in_tile`].
pub(crate) fn whole_ends(s: &mut RoadStrip, e: &ocw_world::graph::Edge, key: TileKey, size: f64) {
    let inside = |q: [f32; 3]| TileKey::containing([f64::from(q[0]), f64::from(q[2])], size) == key;
    let on_edge = |q: [f64; 2]| {
        q.iter()
            .any(|&v| (v - (v / size).round() * size).abs() < EDGE_M)
    };
    let p = &e.points;
    let m = p.len();
    for (v, u) in [(p[0], p[1]), (p[m - 1], p[m - 2])] {
        if !on_edge(v) {
            continue;
        }
        // (`f64`: in the strip's `f32` a centimetre points anywhere.)
        let d = DVec2::from(u) - DVec2::from(v);
        for first in [true, false] {
            let Some(q) = (if first {
                s.points.first()
            } else {
                s.points.last()
            }) else {
                return;
            };
            let off = DVec2::new(f64::from(q[0]), f64::from(q[2])) - DVec2::from(v);
            if off.length() < EDGE_M {
                let d = d.normalize_or_zero().as_vec2();
                end_row(s, first, Vec3::new(d.x, 0.0, d.y), inside);
            }
        }
    }
}

/// Where the segment `p` – `q` between two tiles crosses their edge: the
/// same bits from both sides.
fn edge_point(p: [f32; 3], q: [f32; 3], size: f64) -> [f32; 3] {
    let (p, q) = if (p[0], p[2]) <= (q[0], q[2]) {
        (p, q)
    } else {
        (q, p)
    };
    let f = |v: f32| f64::from(v);
    let mut at = 0.5;
    for k in [0, 2] {
        let (a, b) = ((f(p[k]) / size).floor(), (f(q[k]) / size).floor());
        if a != b {
            at = ((a.max(b) * size - f(p[k])) / (f(q[k]) - f(p[k]))).clamp(0.0, 1.0);
            break;
        }
    }
    std::array::from_fn(|k| (f(p[k]) + (f(q[k]) - f(p[k])) * at) as f32)
}

/// The fans between strips have no rank.
const _: () = assert!(NO_STRIP == u32::MAX);

#[cfg(test)]
mod tests;
