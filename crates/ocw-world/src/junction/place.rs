//! The places stored in section `JNCT` (spec 4.8.10 W2c (2b-3)): one
//! record per place – its members (an edge's run), its junction surfaces,
//! its mouth rows, the tagged outline with its holes and painted islands,
//! and the solved surface: a height for every point of the outline and of
//! the points inside it. Pure and wasm-safe.
//!
//! The mesh is not stored: [`PlaceSurface::of`] triangulates the stored
//! points (`plane_mesh::triangulate_with_holes`, deterministic), so the
//! world builder that solved the heights, the renderer that draws them and
//! the simulation that rides them all use the same triangles – the ridden
//! height is the drawn one ([`PlaceSurface::height_on`]).
//!
//! ```text
//! (JNCT layout 6, after the rules)
//! place count: u32, then per place:
//!   record length: u32 (the bytes after it; readers skip unknown bytes at
//!     a record's end)
//!   flags: u8 (bit 0 made by cutting, bit 1 still over the limit, bit 2 a
//!     long stretch's cut, bit 3 solved: heights follow; bit 4 the ring and
//!     inner points below are i16 centimetres instead of f32 metres, bit 5
//!     the heights are an f32 base and a u16 of millimetres above it per
//!     point instead of an f32 each – the builder rounds them so, [`cm`],
//!     [`quantize_heights`])
//!   centre: x, z f64 (package metres; every point below is an f32 offset
//!     from it)
//!   arms: u16
//!   member count: u16, per member: edge u32, s0 f32, s1 f32 (the run as
//!     the outline has it, m from the edge's `from` vertex), flags u8 (bit
//!     0 inner, bit 1 the s0 end is a mouth, bit 2 the s1 end is)
//!   surface count: u16, per surface the vertex of its JNCT patch u32
//!   mouth count: u16, per mouth: edge count u8, edges u32, row 2 × (dx,
//!     dz f32) [left, right] seen out of the place, out (dx, dz f32)
//!   side count: u16, per side: edge u32, left u8, sidewalk f32, kerb f32
//!   outer ring count u16, hole count u16, painted count u16, then per ring
//!     (outer, holes, painted): point count u32, per point dx, dz f32 and
//!     its piece's tag (to the next point): kind u8 (0 mouth, 1 side, 2
//!     fillet, 3 island, 4 painted) and for a mouth its number u16, for a
//!     side its side number u16
//!   inner point count u32, per point dx, dz f32
//!   (solved) per point – the outer rings', the holes', the inner points',
//!     in that order (painted islands are on the surface, no points of
//!     it) – the height f32 (m)
//! ```

use std::sync::Arc;

use super::plane_mesh::{CellIndex, inside, triangulate_with_holes};
use super::section::JunctionIndex;
use super::{P2, tri_height};
use crate::package::Bytes;

/// Place flag: made by cutting a larger place.
pub const PLACE_CUT: u8 = 1;
/// Place flag: still over the limit (24 arms, 250 m).
pub const PLACE_OVERSIZE: u8 = 2;
/// Place flag: made by cutting a long side-by-side stretch (Q10 (a)).
pub const PLACE_STRETCH_CUT: u8 = 4;
/// Place flag: the heights are stored (the surface was solved).
pub const PLACE_SOLVED: u8 = 8;
/// Record encoding (not kept in [`StoredPlace::flags`]): every point's
/// offset is a whole centimetre and stored as two i16 (cm) …
const PLACE_CM: u8 = 16;
/// … and every height a whole millimetre above the lowest, stored as its
/// f32 and a u16 (mm) per point.
const PLACE_MM: u8 = 32;

/// `v` (m) to the nearest centimetre as the compact record stores it
/// (beyond ±327 m: as it is).
pub fn cm(v: f64) -> f32 {
    let k = (v * 100.0).round();
    if k.abs() <= 32767.0 {
        k as f32 / 100.0
    } else {
        v as f32
    }
}

fn cm_code(x: f32) -> Option<i16> {
    let k = (x * 100.0).round();
    (k.abs() <= 32767.0 && f32::from(k as i16) / 100.0 == x).then_some(k as i16)
}

fn mm_value(base: f32, k: u16) -> f32 {
    base + f32::from(k) * 0.001
}

fn mm_code(base: f32, h: f32) -> Option<u16> {
    let k = ((h - base) * 1000.0).round();
    ((0.0..=65535.0).contains(&k) && mm_value(base, k as u16) == h).then_some(k as u16)
}

/// The heights to the millimetre above the lowest (as the compact record
/// stores them), where they span at most 65 m.
pub fn quantize_heights(h: &mut [f32]) {
    let base = h.iter().copied().fold(f32::INFINITY, f32::min);
    let top = h.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    if !(base.is_finite() && top - base <= 65.0) {
        return;
    }
    for x in h {
        let k = ((*x - base) * 1000.0).round().clamp(0.0, 65535.0);
        *x = mm_value(base, k as u16);
    }
}

/// A strip hands over to its place over at most this (m) inside the mouth
/// row (spec 4.8.10 W2c (2b) *Hand-over*).
pub const HAND_OVER_M: f64 = 1.5;

/// An edge's run in a place.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlaceMember {
    pub edge: u32,
    /// The run (m from the edge's `from` vertex), as the outline has it.
    pub s0: f32,
    pub s1: f32,
    /// Touching others along its whole length (no strip of its own).
    pub inner: bool,
    /// The run's ends at `s0` / `s1` are mouth rows.
    pub open: [bool; 2],
}

/// A mouth row: where the strips of `edges` hand over to the place.
#[derive(Debug, Clone, PartialEq)]
pub struct PlaceMouth {
    pub edges: Vec<u32>,
    /// [left, right] seen out of the place (offsets from the centre).
    pub row: [[f32; 2]; 2],
    /// Out of the place, along the road (unit).
    pub out: [f32; 2],
}

/// An edge's side along the outline, with its sidewalk and kerb (both 0
/// while they are off, `road_dress::KERBS_AND_SIDEWALKS`, spec 4.8.10 W2d).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlaceSide {
    pub edge: u32,
    pub left: bool,
    pub sidewalk_m: f32,
    pub kerb_m: f32,
}

/// What an outline piece is (to the ring's next point).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PieceTag {
    /// Mouth row number `n`.
    Mouth(u16),
    /// [`StoredPlace::sides`]`[n]`.
    Side(u16),
    Fillet,
    Island,
    Painted,
}

/// A closed loop of offsets from the place's centre, counter-clockwise.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PlaceRing {
    pub pts: Vec<[f32; 2]>,
    pub tags: Vec<PieceTag>,
}

/// One place of the package (section `JNCT`, layout 6).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct StoredPlace {
    pub flags: u8,
    pub centre: P2,
    pub arms: u16,
    pub members: Vec<PlaceMember>,
    /// The vertices of the junction surfaces (JNCT patches) it takes in.
    pub surfaces: Vec<u32>,
    pub mouths: Vec<PlaceMouth>,
    pub sides: Vec<PlaceSide>,
    pub outer: Vec<PlaceRing>,
    pub holes: Vec<PlaceRing>,
    pub painted: Vec<PlaceRing>,
    /// The mesh's points inside the outline (offsets).
    pub inner: Vec<[f32; 2]>,
    /// The solved heights (m) of every point: the outer rings', the holes',
    /// the inner points', in that order; empty when not solved.
    pub heights: Vec<f32>,
}

impl StoredPlace {
    /// The point of `off` (an offset) in package metres.
    pub fn at(&self, off: [f32; 2]) -> P2 {
        [
            self.centre[0] + f64::from(off[0]),
            self.centre[1] + f64::from(off[1]),
        ]
    }

    /// The number of mesh points (outer rings, holes, inner points).
    pub fn point_count(&self) -> usize {
        self.outer.iter().map(|r| r.pts.len()).sum::<usize>()
            + self.holes.iter().map(|r| r.pts.len()).sum::<usize>()
            + self.inner.len()
    }

    /// Every mesh point in package metres, in the order of the heights.
    pub fn points(&self) -> Vec<P2> {
        self.outer
            .iter()
            .chain(&self.holes)
            .flat_map(|r| r.pts.iter())
            .chain(&self.inner)
            .map(|&q| self.at(q))
            .collect()
    }

    pub fn solved(&self) -> bool {
        self.flags & PLACE_SOLVED != 0 && self.heights.len() == self.point_count()
    }
}

/// A ring's points (by index into `pts`) split where it touches itself –
/// the same point (within 0.1 mm) twice, as a closed outline pinched at a
/// point has it – into loops that do not (spec 4.8.10 W2c (2b-4): such
/// rings did not mesh, 29 of Tenerife's places). Loops of fewer than three
/// points or no area (a spike out and back) are left out.
fn unpinch(pts: &[P2], ring: Vec<usize>) -> Vec<Vec<usize>> {
    let key = |q: P2| ((q[0] * 1e4).round() as i64, (q[1] * 1e4).round() as i64);
    let mut todo = vec![ring];
    let mut out = Vec::new();
    while let Some(r) = todo.pop() {
        let mut seen: std::collections::HashMap<(i64, i64), usize> =
            std::collections::HashMap::with_capacity(r.len());
        let mut cut = None;
        for (j, &i) in r.iter().enumerate() {
            if let Some(&k) = seen.get(&key(pts[i])) {
                cut = Some((k, j));
                break;
            }
            seen.insert(key(pts[i]), j);
        }
        match cut {
            Some((a, b)) => {
                todo.push(r[a..b].to_vec());
                todo.push(r[b..].iter().chain(&r[..a]).copied().collect());
            }
            None => {
                let area: f64 = (0..r.len())
                    .map(|k| {
                        let (p, q) = (pts[r[k]], pts[r[(k + 1) % r.len()]]);
                        p[0] * q[1] - q[0] * p[1]
                    })
                    .sum();
                if r.len() >= 3 && area.abs() > 1e-6 {
                    out.push(r);
                }
            }
        }
    }
    // The order of the loops as they lie along the ring (deterministic).
    out.sort_by_key(|l| l.iter().copied().min());
    out
}

/// Whether `p` lies inside the closed loop `ring` (package metres).
pub fn ring_holds(ring: &[P2], p: P2) -> bool {
    ring.len() >= 3 && inside(ring, p)
}

/// The triangles of a place's points (by index into
/// [`StoredPlace::points`]): each outer ring with the holes and inner
/// points inside it, by constrained triangulation; a ring that touches
/// itself is meshed as the loops it makes ([`unpinch`]); `None` where a
/// ring cannot be held.
pub fn mesh(p: &StoredPlace) -> Option<Vec<[u32; 3]>> {
    let pts = p.points();
    let mut at = 0usize;
    let mut outer: Vec<Vec<usize>> = Vec::new();
    for r in &p.outer {
        if r.pts.len() < 3 {
            return None;
        }
        outer.extend(unpinch(&pts, (at..at + r.pts.len()).collect()));
        at += r.pts.len();
    }
    let mut holes: Vec<Vec<usize>> = Vec::new();
    for r in &p.holes {
        holes.extend(unpinch(&pts, (at..at + r.pts.len()).collect()));
        at += r.pts.len();
    }
    let inner_at = at;
    let mut tris = Vec::new();
    for ring_idx in &outer {
        let ring: Vec<P2> = ring_idx.iter().map(|&i| pts[i]).collect();
        let mine: Vec<&Vec<usize>> = holes.iter().filter(|h| inside(&ring, pts[h[0]])).collect();
        // Local index → global.
        let mut map: Vec<u32> = ring_idx.iter().map(|&k| k as u32).collect();
        let mut extra: Vec<P2> = Vec::new();
        for h in &mine {
            extra.extend(h.iter().map(|&i| pts[i]));
            map.extend(h.iter().map(|&k| k as u32));
        }
        let hole_loops: Vec<Vec<P2>> = mine
            .iter()
            .map(|h| h.iter().map(|&i| pts[i]).collect())
            .collect();
        for (k, q) in pts[inner_at..].iter().enumerate() {
            if inside(&ring, *q) && !hole_loops.iter().any(|h| inside(h, *q)) {
                extra.push(*q);
                map.push((inner_at + k) as u32);
            }
        }
        let t = triangulate_with_holes(&ring, &hole_loops, &extra)?;
        tris.extend(t.into_iter().map(|t| t.map(|i| map[i as usize])));
    }
    (!tris.is_empty()).then_some(tris)
}

/// The triangles of a place's painted islands (package metres; spec
/// 4.8.10 W2c (2b-4): hatched on its surface).
pub fn painted_triangles(p: &StoredPlace) -> Vec<[P2; 3]> {
    let mut out = Vec::new();
    for r in &p.painted {
        let ring: Vec<P2> = r.pts.iter().map(|&q| p.at(q)).collect();
        if ring.len() < 3 {
            continue;
        }
        if let Some(t) = super::plane_mesh::triangulate(&ring, &[]) {
            out.extend(t.into_iter().map(|t| t.map(|i| ring[i as usize])));
        }
    }
    out
}

/// A place's solved surface: its mesh with the heights, and lookups.
#[derive(Debug, Clone, PartialEq)]
pub struct PlaceSurface {
    /// (x, height, z) of every point.
    pub vertices: Vec<[f64; 3]>,
    pub triangles: Vec<[u32; 3]>,
    index: CellIndex,
}

impl PlaceSurface {
    /// The surface of a solved place (`None`: not solved, or its rings
    /// cannot be meshed).
    pub fn of(p: &StoredPlace) -> Option<Self> {
        if !p.solved() {
            return None;
        }
        Self::with_heights(p, &p.heights)
    }

    /// The surface of `p`'s points at `heights` (in the order of
    /// [`StoredPlace::points`]).
    pub fn with_heights(p: &StoredPlace, heights: &[f32]) -> Option<Self> {
        let mut triangles = mesh(p)?;
        triangles.shrink_to_fit();
        let pts = p.points();
        if heights.len() != pts.len() {
            return None;
        }
        let vertices: Vec<[f64; 3]> = pts
            .iter()
            .zip(heights)
            .map(|(q, &h)| [q[0], f64::from(h), q[1]])
            .collect();
        let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
        for q in &pts {
            lo = [lo[0].min(q[0]), lo[1].min(q[1])];
            hi = [hi[0].max(q[0]), hi[1].max(q[1])];
        }
        let index = CellIndex::of(&vertices, &triangles, lo, hi);
        Some(Self {
            vertices,
            triangles,
            index,
        })
    }

    /// The surface's height at `p` (x, z), if `p` lies on it (not outside
    /// the outline, not in a hole).
    pub fn height_at(&self, p: P2) -> Option<f64> {
        for &t in self.index.at(p) {
            let tri = self.triangles[t as usize].map(|i| self.vertices[i as usize]);
            if let Some(h) = tri_height(tri, p, 1e-9) {
                return Some(h);
            }
        }
        // On a triangle's edge between cells: a little tolerance.
        for &t in self.index.at(p) {
            let tri = self.triangles[t as usize].map(|i| self.vertices[i as usize]);
            if let Some(h) = tri_height(tri, p, 1e-6) {
                return Some(h);
            }
        }
        None
    }

    /// The triangles within `r` of `p` and a few round them.
    pub(crate) fn triangles_near(&self, p: P2, r: f64) -> Vec<u32> {
        self.index.near(p, r)
    }

    /// The height a rider on member `m` of `place` at `s` (m along its
    /// edge) and `p` (x, z) rides and the renderer draws: the surface,
    /// blended from the strip's own height (`strip`) over the first
    /// [`HAND_OVER_M`] inside a mouth row (at most half the run). `None`
    /// off the surface or outside the run.
    pub fn height_on(
        &self,
        place: &StoredPlace,
        m: usize,
        s: f64,
        p: P2,
        strip: impl Fn() -> f64,
    ) -> Option<f64> {
        let mb = place.members.get(m)?;
        let (s0, s1) = (f64::from(mb.s0), f64::from(mb.s1));
        if s < s0 - 1e-6 || s > s1 + 1e-6 {
            return None;
        }
        let h = self.height_at(p)?;
        let blend = HAND_OVER_M.min((s1 - s0) / 2.0);
        let mut w: f64 = 1.0;
        if blend > 1e-6 {
            if mb.open[0] {
                w = w.min(hand_over_weight((s - s0) / blend));
            }
            if mb.open[1] {
                w = w.min(hand_over_weight((s1 - s) / blend));
            }
        }
        if w >= 1.0 {
            return Some(h);
        }
        Some(strip() * (1.0 - w) + h * w)
    }
}

/// The triangles near a hand-over zone are cut into pieces of about this
/// (m): their edges into pieces at most this long, points this far apart
/// inside.
pub const HAND_OVER_PIECE_M: f64 = 0.5;
/// An edge is cut into at most this many pieces.
const HAND_OVER_SPLIT_MAX: usize = 64;
/// A triangle this close to a hand-over zone (m) is cut.
const HAND_OVER_MARGIN_M: f64 = 0.5;

fn seg_dist(p: P2, a: P2, b: P2) -> f64 {
    let ab = [b[0] - a[0], b[1] - a[1]];
    let l2 = ab[0] * ab[0] + ab[1] * ab[1];
    let t = if l2 <= 1e-18 {
        0.0
    } else {
        (((p[0] - a[0]) * ab[0] + (p[1] - a[1]) * ab[1]) / l2).clamp(0.0, 1.0)
    };
    let q = [a[0] + ab[0] * t - p[0], a[1] + ab[1] * t - p[1]];
    (q[0] * q[0] + q[1] * q[1]).sqrt()
}

fn segs_cross(a: P2, b: P2, c: P2, d: P2) -> bool {
    let o = |p: P2, q: P2, r: P2| (q[0] - p[0]) * (r[1] - p[1]) - (q[1] - p[1]) * (r[0] - p[0]);
    let (d1, d2) = (o(a, b, c), o(a, b, d));
    let (d3, d4) = (o(c, d, a), o(c, d, b));
    d1 * d2 < 0.0 && d3 * d4 < 0.0
}

/// Whether the polygons `a` and `b` (closed loops) come within `margin`.
fn polys_near(a: &[P2], b: &[P2], margin: f64) -> bool {
    if a.iter().any(|&q| inside(b, q)) || b.iter().any(|&q| inside(a, q)) {
        return true;
    }
    let (na, nb) = (a.len(), b.len());
    for i in 0..na {
        let (p, q) = (a[i], a[(i + 1) % na]);
        for j in 0..nb {
            let (r, t) = (b[j], b[(j + 1) % nb]);
            if segs_cross(p, q, r, t)
                || seg_dist(p, r, t) <= margin
                || seg_dist(q, r, t) <= margin
                || seg_dist(r, p, q) <= margin
                || seg_dist(t, p, q) <= margin
            {
                return true;
            }
        }
    }
    false
}

impl PlaceSurface {
    /// The surface with only the triangles `keep` takes (by their corners
    /// in (x, z)); the points stay.
    pub fn keeping(&self, keep: impl Fn([P2; 3]) -> bool) -> Self {
        let tris: Vec<[u32; 3]> = self
            .triangles
            .iter()
            .copied()
            .filter(|t| {
                keep(t.map(|i| {
                    let v = self.vertices[i as usize];
                    [v[0], v[2]]
                }))
            })
            .collect();
        Self::of_triangles(self.vertices.clone(), tris)
    }

    /// The surface of these triangles.
    pub fn of_triangles(vertices: Vec<[f64; 3]>, triangles: Vec<[u32; 3]>) -> Self {
        let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
        for v in &vertices {
            lo = [lo[0].min(v[0]), lo[1].min(v[2])];
            hi = [hi[0].max(v[0]), hi[1].max(v[2])];
        }
        let index = CellIndex::of(&vertices, &triangles, lo, hi);
        Self {
            vertices,
            triangles,
            index,
        }
    }

    /// The surface as drawn and ridden (spec 4.8.10 W2c (2b-4)): the
    /// solved field with the hand-over blended in – every vertex at
    /// `height(point, field height)` (the strip blended into the field
    /// over the first [`HAND_OVER_M`] inside a mouth row, the field
    /// elsewhere), and the triangles that come near a hand-over zone
    /// (`zones`: quads, one per open member end) cut into pieces of about
    /// [`HAND_OVER_PIECE_M`] – each edge into pieces of at most that, the
    /// triangle meshed again with points that far apart inside – so the
    /// smoothstep is drawn, not a straight line across. The original
    /// points keep their indices (first); a triangle next to a cut one is
    /// split at the cut edge's points (a fan from its centroid), so the
    /// mesh has no T-junction and no crack. Without zones: the field as it
    /// is.
    pub fn refined(&self, zones: &[[P2; 4]], height: impl Fn(P2, f64) -> f64) -> Self {
        if zones.is_empty() {
            return self.clone();
        }
        let xz = |v: [f64; 3]| [v[0], v[2]];
        let flagged: Vec<bool> = self
            .triangles
            .iter()
            .map(|t| {
                let poly = t.map(|i| xz(self.vertices[i as usize]));
                zones
                    .iter()
                    .any(|z| polys_near(&poly, z, HAND_OVER_MARGIN_M))
            })
            .collect();
        // Field heights first (linear on each triangle), the hand-over
        // applied to every vertex at the end.
        let mut verts: Vec<[f64; 3]> = self.vertices.clone();
        let mut edge_pts: std::collections::HashMap<(u32, u32), Vec<u32>> =
            std::collections::HashMap::new();
        let lerp = |a: [f64; 3], b: [f64; 3], t: f64| -> [f64; 3] {
            std::array::from_fn(|q| a[q] + (b[q] - a[q]) * t)
        };
        // The points along edge (a, b), from a to b, ends included.
        let mut along = |verts: &mut Vec<[f64; 3]>, a: u32, b: u32| -> Vec<u32> {
            let (lo, hi) = (a.min(b), a.max(b));
            let pts = edge_pts.entry((lo, hi)).or_insert_with(|| {
                let (pa, pb) = (verts[lo as usize], verts[hi as usize]);
                let l = ((pb[0] - pa[0]).powi(2) + (pb[2] - pa[2]).powi(2)).sqrt();
                let k = ((l / HAND_OVER_PIECE_M).ceil() as usize).clamp(1, HAND_OVER_SPLIT_MAX);
                let mut v = vec![lo];
                for q in 1..k {
                    v.push(verts.len() as u32);
                    verts.push(lerp(pa, pb, q as f64 / k as f64));
                }
                v.push(hi);
                v
            });
            if a == lo {
                pts.clone()
            } else {
                pts.iter().rev().copied().collect()
            }
        };
        let mut tris: Vec<[u32; 3]> = Vec::with_capacity(self.triangles.len());
        let mut later: Vec<[u32; 3]> = Vec::new();
        for (t, f) in self.triangles.iter().zip(&flagged) {
            if !f {
                later.push(*t);
                continue;
            }
            let [a, b, c] = *t;
            let mut ring: Vec<u32> = Vec::new();
            for (x, y) in [(a, b), (b, c), (c, a)] {
                let p = along(&mut verts, x, y);
                ring.extend(&p[..p.len() - 1]);
            }
            let corners = t.map(|i| self.vertices[i as usize]);
            let poly: Vec<P2> = ring.iter().map(|&i| xz(verts[i as usize])).collect();
            // Points inside, a piece apart and clear of the edges.
            let tri2 = corners.map(xz);
            let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
            for q in tri2 {
                lo = [lo[0].min(q[0]), lo[1].min(q[1])];
                hi = [hi[0].max(q[0]), hi[1].max(q[1])];
            }
            let step = HAND_OVER_PIECE_M;
            let mut inner: Vec<[f64; 3]> = Vec::new();
            let mut x = (lo[0] / step).floor() * step + 0.5 * step;
            while x < hi[0] {
                let mut z = (lo[1] / step).floor() * step + 0.5 * step;
                while z < hi[1] {
                    let q = [x, z];
                    let clear =
                        (0..3).all(|k| seg_dist(q, tri2[k], tri2[(k + 1) % 3]) >= 0.3 * step);
                    if clear && inside(&tri2, q) {
                        // The field there (linear on the triangle).
                        let tri3 = [corners[0], corners[1], corners[2]];
                        if let Some(h) = super::tri_height(tri3, q, 1e-9) {
                            inner.push([q[0], h, q[1]]);
                        }
                    }
                    z += step;
                }
                x += step;
            }
            let extra: Vec<P2> = inner.iter().map(|v| xz(*v)).collect();
            match super::plane_mesh::triangulate(&poly, &extra) {
                Some(sub) => {
                    let base = verts.len() as u32;
                    verts.extend(&inner);
                    let n = ring.len() as u32;
                    let at = |i: u32| {
                        if i < n {
                            poly[i as usize]
                        } else {
                            extra[(i - n) as usize]
                        }
                    };
                    for st in sub {
                        // (Slivers the triangulation leaves outside an edge
                        // whose cut points are not exactly in line: none.)
                        let q = st.map(at);
                        let area = (q[1][0] - q[0][0]) * (q[2][1] - q[0][1])
                            - (q[2][0] - q[0][0]) * (q[1][1] - q[0][1]);
                        if area.abs() < 1e-8 {
                            continue;
                        }
                        tris.push(st.map(|i| {
                            if i < n {
                                ring[i as usize]
                            } else {
                                base + i - n
                            }
                        }));
                    }
                }
                None => {
                    // (Should not happen: the fan from its centroid.)
                    verts.push(std::array::from_fn(|q| {
                        (corners[0][q] + corners[1][q] + corners[2][q]) / 3.0
                    }));
                    let centre = (verts.len() - 1) as u32;
                    for q in 0..ring.len() {
                        tris.push([centre, ring[q], ring[(q + 1) % ring.len()]]);
                    }
                }
            }
        }
        // The triangles beside cut ones: split at the cut edge's points.
        for t in later {
            let sides = [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])];
            let cut: Vec<Option<Vec<u32>>> = sides
                .iter()
                .map(|&(a, b)| {
                    let (lo, hi) = (a.min(b), a.max(b));
                    edge_pts.get(&(lo, hi)).filter(|p| p.len() > 2).map(|p| {
                        if a == lo {
                            p.clone()
                        } else {
                            p.iter().rev().copied().collect()
                        }
                    })
                })
                .collect();
            if cut.iter().all(Option::is_none) {
                tris.push(t);
                continue;
            }
            let mut ring: Vec<u32> = Vec::new();
            for (k2, &(a, _)) in sides.iter().enumerate() {
                match &cut[k2] {
                    Some(p) => ring.extend(&p[..p.len() - 1]),
                    None => ring.push(a),
                }
            }
            let c3 = t.map(|i| verts[i as usize]);
            verts.push(std::array::from_fn(|q| {
                (c3[0][q] + c3[1][q] + c3[2][q]) / 3.0
            }));
            let centre = (verts.len() - 1) as u32;
            for q in 0..ring.len() {
                tris.push([centre, ring[q], ring[(q + 1) % ring.len()]]);
            }
        }
        // (A drawn surface is kept: without the room it grew by.)
        verts.shrink_to_fit();
        tris.shrink_to_fit();
        for v in &mut verts {
            v[1] = height([v[0], v[2]], v[1]);
        }
        let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
        for v in &verts {
            lo = [lo[0].min(v[0]), lo[1].min(v[2])];
            hi = [hi[0].max(v[0]), hi[1].max(v[2])];
        }
        let index = CellIndex::of(&verts, &tris, lo, hi);
        Self {
            vertices: verts,
            triangles: tris,
            index,
        }
    }
}

/// A step on a place's surface (spec 4.8.10 W2c (2b), Q1 (b)): two roads
/// join a place only where they differ by at most this (m) …
pub const STEP_M: f64 = 0.3;
/// … so a mesh edge rising more than [`STEP_M`] above this grade over its
/// length (steeper than any road's grade and cross slope together) is a
/// cliff the grouping let through.
pub const STEP_GRADE: f64 = 0.35;

/// A cliff on a solved surface: a mesh edge whose rise exceeds
/// [`STEP_M`] + [`STEP_GRADE`] × its length.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Step {
    /// The edge's middle (x, z).
    pub at: P2,
    /// Its rise (m) and length (m).
    pub dh: f64,
    pub len: f64,
}

impl Step {
    /// How far the rise exceeds what the grade allows (m).
    pub fn excess(&self) -> f64 {
        self.dh - STEP_GRADE * self.len
    }
}

impl PlaceSurface {
    /// The surface's cliffs, steepest first (one per mesh edge).
    pub fn steps(&self) -> Vec<Step> {
        let mut seen = std::collections::HashSet::new();
        let mut out = Vec::new();
        for t in &self.triangles {
            for k in 0..3 {
                let (a, b) = (t[k], t[(k + 1) % 3]);
                if !seen.insert((a.min(b), a.max(b))) {
                    continue;
                }
                let (p, q) = (self.vertices[a as usize], self.vertices[b as usize]);
                let st = Step {
                    at: [(p[0] + q[0]) / 2.0, (p[2] + q[2]) / 2.0],
                    dh: (p[1] - q[1]).abs(),
                    len: (p[0] - q[0]).hypot(p[2] - q[2]),
                };
                if st.excess() > STEP_M {
                    out.push(st);
                }
            }
        }
        out.sort_by(|a, b| b.excess().total_cmp(&a.excess()));
        out
    }
}

/// How much of the place's surface (0 at the mouth row, 1 past the
/// hand-over) a point `t` (0 – 1 of the hand-over) inside a mouth takes:
/// smooth at both ends, so the height and its slope run on.
pub fn hand_over_weight(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Which solved places run on which edges and take in which junction
/// surfaces: shared by every set of the same graph.
#[derive(Debug, Default)]
pub struct PlaceIndex {
    /// The edges with a place, growing, and where each one's runs start.
    edges: Vec<(u32, u32)>,
    /// (place, member), edge after edge.
    runs: Vec<(u32, u32)>,
    /// The solved places' junction surfaces (JNCT patch vertex → place).
    by_surface: std::collections::HashMap<u32, u32>,
}

impl PlaceIndex {
    pub fn new(places: &super::records::StoredPlaces) -> Self {
        let mut runs: Vec<(u32, (u32, u32))> = Vec::new();
        let mut by_surface = std::collections::HashMap::new();
        for i in 0..places.len() {
            let Some(p) = places.scan(i).filter(|p| p.solved) else {
                continue;
            };
            for (k, &e) in p.members.iter().enumerate() {
                runs.push((e, (i as u32, k as u32)));
            }
            for &v in &p.surfaces {
                by_surface.entry(v).or_insert(i as u32);
            }
        }
        // Stable: an edge's runs in the places' order.
        runs.sort_by_key(|r| r.0);
        let mut edges: Vec<(u32, u32)> = Vec::new();
        for (i, r) in runs.iter().enumerate() {
            if edges.last().is_none_or(|e| e.0 != r.0) {
                edges.push((r.0, i as u32));
            }
        }
        Self {
            edges,
            runs: runs.into_iter().map(|r| r.1).collect(),
            by_surface,
        }
    }

    /// The places (and members) edge `ei` is a member of (solved places).
    pub fn on_edge(&self, ei: usize) -> &[(u32, u32)] {
        let Ok(k) = self.edges.binary_search_by_key(&ei, |e| e.0 as usize) else {
            return &[];
        };
        let end = self
            .edges
            .get(k + 1)
            .map_or(self.runs.len(), |e| e.1 as usize);
        &self.runs[self.edges[k].1 as usize..end]
    }
}

/// The places of a package with their surfaces made at their first use,
/// and per edge the places it is a member of – the lookups of the ridden
/// and the drawn height ([`Places::height_on`]).
#[derive(Debug, Clone)]
pub struct Places {
    junctions: Arc<JunctionIndex>,
    /// The places decoded from the package's bytes.
    recs: super::slots::Slots<StoredPlace>,
    surfaces: super::slots::Slots<Option<Arc<PlaceSurface>>>,
    /// The surfaces as drawn and ridden ([`PlaceSurface::refined`]).
    drawn: super::slots::Slots<Option<Arc<PlaceSurface>>>,
    index: Arc<PlaceIndex>,
}

impl Places {
    /// The places of `junctions`, with their lookups `index` over the same
    /// ones.
    pub fn new(junctions: Arc<JunctionIndex>, index: Arc<PlaceIndex>) -> Self {
        let n = junctions.places.len();
        Self {
            junctions,
            recs: super::slots::Slots::new(n),
            surfaces: super::slots::Slots::new(n),
            drawn: super::slots::Slots::new(n),
            index,
        }
    }

    pub fn len(&self) -> usize {
        self.junctions.places.len()
    }

    pub fn is_empty(&self) -> bool {
        self.junctions.places.is_empty()
    }

    /// Place `i` as stored, decoded at its first use.
    pub fn place(&self, i: usize) -> Option<&StoredPlace> {
        let places = &self.junctions.places;
        match places.as_slice() {
            Some(v) => v.get(i),
            None => Some(self.recs.get(i)?.get_or_init(|| places.at(i).into_owned())),
        }
    }

    /// Place `i`'s centre (package metres), without decoding it.
    pub fn centre(&self, i: usize) -> Option<P2> {
        self.junctions.places.centre(i)
    }

    /// How many surfaces are made (tests).
    pub fn made(&self) -> usize {
        self.surfaces.made()
    }

    /// The places (and members) edge `ei` is a member of (solved places).
    pub fn on_edge(&self, ei: usize) -> &[(u32, u32)] {
        self.index.on_edge(ei)
    }

    /// The solved place that takes in the junction surface of the JNCT
    /// patch at vertex `v`.
    pub fn of_surface(&self, v: u32) -> Option<usize> {
        self.index.by_surface.get(&v).map(|&i| i as usize)
    }

    /// Place `i`'s surface as drawn and ridden: `make` turns the solved
    /// field into it ([`PlaceSurface::refined`]), at its first use.
    pub fn drawn(
        &self,
        i: usize,
        make: impl FnOnce(&PlaceSurface) -> Option<PlaceSurface>,
    ) -> Option<&Arc<PlaceSurface>> {
        self.drawn
            .get(i)?
            .get_or_init(|| {
                let field = self.field(i)?;
                Some(make(field).map_or_else(|| field.clone(), Arc::new))
            })
            .as_ref()
    }

    /// The surface of place `i`.
    pub fn surface(&self, i: usize) -> Option<&PlaceSurface> {
        self.field(i).map(|f| &**f)
    }

    fn field(&self, i: usize) -> Option<&Arc<PlaceSurface>> {
        self.surfaces
            .get(i)?
            .get_or_init(|| PlaceSurface::of(self.place(i)?).map(Arc::new))
            .as_ref()
    }

    /// The place surface's height on edge `ei` at `s` (m from its `from`
    /// vertex) and `p` (x, z): the place of [`Places::place_on`], blended
    /// from `strip` at its mouths.
    pub fn height_on(
        &self,
        g: &crate::graph::RoadGraph,
        ei: usize,
        s: f64,
        p: P2,
        strip: impl Fn() -> f64,
    ) -> Option<f64> {
        self.place_on(g, ei, s, p).and_then(|(i, m)| {
            let surf = self.surface(i)?;
            surf.height_on(self.place(i)?, m, s, p, &strip)
        })
    }

    /// The place (and member) whose surface holds `p` at `s` on edge `ei`:
    /// where the runs of two places overlap (a short road between two
    /// junctions in both), the one of the bigger road ([`super::rank`]: the
    /// drawing takes the same).
    pub fn place_on(
        &self,
        g: &crate::graph::RoadGraph,
        ei: usize,
        s: f64,
        p: P2,
    ) -> Option<(usize, usize)> {
        let mut best: Option<(&StoredPlace, usize, usize)> = None;
        for &(i, m) in self.on_edge(ei) {
            let Some(pl) = self.place(i as usize) else {
                continue;
            };
            let mb = &pl.members[m as usize];
            let (s0, s1) = (f64::from(mb.s0), f64::from(mb.s1));
            if s < s0 - 1e-6 || s > s1 + 1e-6 {
                continue;
            }
            // (Its rank only where there are two: most points are in one.)
            let rank = |p: &StoredPlace| super::rank::Rank::place(g, p);
            if best.is_some_and(|b| rank(pl) >= rank(b.0)) {
                continue;
            }
            let Some(surf) = self.surface(i as usize) else {
                continue;
            };
            if surf.height_at(p).is_some() {
                best = Some((pl, i as usize, m as usize));
            }
        }
        best.map(|b| (b.1, b.2))
    }
}

// --- the section's block ---------------------------------------------------------

fn put_f32x2(b: &mut Vec<u8>, q: [f32; 2]) {
    b.extend(q[0].to_le_bytes());
    b.extend(q[1].to_le_bytes());
}

fn put_pt(b: &mut Vec<u8>, q: [f32; 2], compact: bool) {
    match (compact, cm_code(q[0]), cm_code(q[1])) {
        (true, Some(x), Some(z)) => {
            b.extend(x.to_le_bytes());
            b.extend(z.to_le_bytes());
        }
        _ => put_f32x2(b, q),
    }
}

fn put_ring(b: &mut Vec<u8>, r: &PlaceRing, compact: bool) {
    b.extend((r.pts.len() as u32).to_le_bytes());
    for (k, q) in r.pts.iter().enumerate() {
        put_pt(b, *q, compact);
        match r.tags.get(k).copied().unwrap_or(PieceTag::Fillet) {
            PieceTag::Mouth(n) => {
                b.push(0);
                b.extend(n.to_le_bytes());
            }
            PieceTag::Side(n) => {
                b.push(1);
                b.extend(n.to_le_bytes());
            }
            PieceTag::Fillet => b.push(2),
            PieceTag::Island => b.push(3),
            PieceTag::Painted => b.push(4),
        }
    }
}

/// The places' block of `JNCT` layout 6 (after the rules).
pub fn write_places(places: &super::records::StoredPlaces, b: &mut Vec<u8>) {
    b.extend((places.len() as u32).to_le_bytes());
    for p in places.iter() {
        let mut r = Vec::new();
        let solved = p.solved();
        let compact = p
            .outer
            .iter()
            .chain(&p.holes)
            .chain(&p.painted)
            .flat_map(|r| &r.pts)
            .chain(&p.inner)
            .all(|q| cm_code(q[0]).is_some() && cm_code(q[1]).is_some());
        let base = p.heights.iter().copied().fold(f32::INFINITY, f32::min);
        let mm = solved && p.heights.iter().all(|&h| mm_code(base, h).is_some());
        r.push(
            (p.flags & !(PLACE_SOLVED | PLACE_CM | PLACE_MM))
                | if solved { PLACE_SOLVED } else { 0 }
                | if compact { PLACE_CM } else { 0 }
                | if mm { PLACE_MM } else { 0 },
        );
        r.extend(p.centre[0].to_le_bytes());
        r.extend(p.centre[1].to_le_bytes());
        r.extend(p.arms.to_le_bytes());
        r.extend((p.members.len() as u16).to_le_bytes());
        for m in &p.members {
            r.extend(m.edge.to_le_bytes());
            r.extend(m.s0.to_le_bytes());
            r.extend(m.s1.to_le_bytes());
            r.push(u8::from(m.inner) | u8::from(m.open[0]) << 1 | u8::from(m.open[1]) << 2);
        }
        r.extend((p.surfaces.len() as u16).to_le_bytes());
        for v in &p.surfaces {
            r.extend(v.to_le_bytes());
        }
        r.extend((p.mouths.len() as u16).to_le_bytes());
        for m in &p.mouths {
            r.push(m.edges.len().min(255) as u8);
            for e in m.edges.iter().take(255) {
                r.extend(e.to_le_bytes());
            }
            put_f32x2(&mut r, m.row[0]);
            put_f32x2(&mut r, m.row[1]);
            put_f32x2(&mut r, m.out);
        }
        r.extend((p.sides.len() as u16).to_le_bytes());
        for s in &p.sides {
            r.extend(s.edge.to_le_bytes());
            r.push(u8::from(s.left));
            // None while kerbs and sidewalks are off (spec 4.8.10 W2d).
            r.extend(crate::road_dress::sidewalk_used(s.sidewalk_m).to_le_bytes());
            r.extend(crate::road_dress::kerb_used(s.kerb_m).to_le_bytes());
        }
        r.extend((p.outer.len() as u16).to_le_bytes());
        r.extend((p.holes.len() as u16).to_le_bytes());
        r.extend((p.painted.len() as u16).to_le_bytes());
        for ring in p.outer.iter().chain(&p.holes).chain(&p.painted) {
            put_ring(&mut r, ring, compact);
        }
        r.extend((p.inner.len() as u32).to_le_bytes());
        for q in &p.inner {
            put_pt(&mut r, *q, compact);
        }
        if mm {
            r.extend(base.to_le_bytes());
            for &h in &p.heights {
                r.extend(mm_code(base, h).unwrap_or(0).to_le_bytes());
            }
        } else if solved {
            for h in &p.heights {
                r.extend(h.to_le_bytes());
            }
        }
        b.extend((r.len() as u32).to_le_bytes());
        b.extend(r);
    }
}

fn get_f32x2(q: &mut Bytes) -> Result<[f32; 2], String> {
    Ok([q.f32()?, q.f32()?])
}

fn u16_of(q: &mut Bytes) -> Result<u16, String> {
    Ok(u16::from_le_bytes(q.arr()?))
}

fn get_pt(q: &mut Bytes, compact: bool) -> Result<[f32; 2], String> {
    if compact {
        let x = i16::from_le_bytes(q.arr()?);
        let z = i16::from_le_bytes(q.arr()?);
        Ok([f32::from(x) / 100.0, f32::from(z) / 100.0])
    } else {
        get_f32x2(q)
    }
}

fn get_ring(q: &mut Bytes, len: usize, compact: bool) -> Result<PlaceRing, String> {
    let n = q.u32()? as usize;
    if n > len {
        return Err("place ring truncated".into());
    }
    let mut r = PlaceRing {
        pts: Vec::with_capacity(n),
        tags: Vec::with_capacity(n),
    };
    for _ in 0..n {
        r.pts.push(get_pt(q, compact)?);
        r.tags.push(match q.u8()? {
            0 => PieceTag::Mouth(u16_of(q)?),
            1 => PieceTag::Side(u16_of(q)?),
            2 => PieceTag::Fillet,
            3 => PieceTag::Island,
            4 => PieceTag::Painted,
            k => return Err(format!("place piece of unknown kind {k}")),
        });
    }
    Ok(r)
}

/// The places' block (after the rules of a layout 6 section): where each
/// record lies in the section (start, length), each decoded once to check
/// it.
pub(super) fn read_places(r: &mut Bytes) -> Result<Vec<(u32, u32)>, String> {
    let count = r.u32()? as usize;
    let mut out = Vec::with_capacity(count.min(1 << 20));
    for _ in 0..count {
        let len = r.u32()?;
        let at = r.position() as u32;
        read_place(r.take(len as usize)?)?;
        out.push((at, len));
    }
    Ok(out)
}

/// The place in the record `rec` (without its length).
pub(super) fn read_place(rec: &[u8]) -> Result<StoredPlace, String> {
    let len = rec.len();
    let mut q = Bytes::new(rec);
    let flags = q.u8()?;
    let compact = flags & PLACE_CM != 0;
    let mm = flags & PLACE_MM != 0;
    let flags = flags & !(PLACE_CM | PLACE_MM);
    let centre = [q.f64()?, q.f64()?];
    let arms = u16_of(&mut q)?;
    let mut p = StoredPlace {
        flags,
        centre,
        arms,
        ..Default::default()
    };
    for _ in 0..u16_of(&mut q)? {
        let edge = q.u32()?;
        let (s0, s1) = (q.f32()?, q.f32()?);
        let f = q.u8()?;
        p.members.push(PlaceMember {
            edge,
            s0,
            s1,
            inner: f & 1 != 0,
            open: [f & 2 != 0, f & 4 != 0],
        });
    }
    for _ in 0..u16_of(&mut q)? {
        p.surfaces.push(q.u32()?);
    }
    for _ in 0..u16_of(&mut q)? {
        let n = q.u8()?;
        let mut edges = Vec::with_capacity(usize::from(n));
        for _ in 0..n {
            edges.push(q.u32()?);
        }
        let row = [get_f32x2(&mut q)?, get_f32x2(&mut q)?];
        let out = get_f32x2(&mut q)?;
        p.mouths.push(PlaceMouth { edges, row, out });
    }
    for _ in 0..u16_of(&mut q)? {
        p.sides.push(PlaceSide {
            edge: q.u32()?,
            left: q.u8()? != 0,
            // Older worlds' sidewalks and kerbs: none while they are
            // off (spec 4.8.10 W2d).
            sidewalk_m: crate::road_dress::sidewalk_used(q.f32()?),
            kerb_m: crate::road_dress::kerb_used(q.f32()?),
        });
    }
    let (no, nh, np) = (u16_of(&mut q)?, u16_of(&mut q)?, u16_of(&mut q)?);
    for _ in 0..no {
        p.outer.push(get_ring(&mut q, len, compact)?);
    }
    for _ in 0..nh {
        p.holes.push(get_ring(&mut q, len, compact)?);
    }
    for _ in 0..np {
        p.painted.push(get_ring(&mut q, len, compact)?);
    }
    let ni = q.u32()? as usize;
    if ni > len {
        return Err("place points truncated".into());
    }
    for _ in 0..ni {
        p.inner.push(get_pt(&mut q, compact)?);
    }
    if flags & PLACE_SOLVED != 0 {
        let n = p.point_count();
        let mut hs = Vec::with_capacity(n.min(len));
        if mm {
            let base = q.f32()?;
            for _ in 0..n {
                hs.push(mm_value(base, u16_of(&mut q)?));
            }
        } else {
            for _ in 0..n {
                hs.push(q.f32()?);
            }
        }
        p.heights = hs;
    }
    let tags_ok = p
        .outer
        .iter()
        .chain(&p.holes)
        .chain(&p.painted)
        .flat_map(|r| &r.tags)
        .all(|t| match t {
            PieceTag::Mouth(n) => usize::from(*n) < p.mouths.len(),
            PieceTag::Side(n) => usize::from(*n) < p.sides.len(),
            _ => true,
        });
    if !tags_ok {
        return Err("place piece names no mouth or side".into());
    }
    // Fields of newer builders after these are skipped.
    Ok(p)
}

/// Where a place lies and what it takes in.
#[derive(Debug, Clone, PartialEq)]
pub struct PlaceScan {
    pub solved: bool,
    pub centre: P2,
    /// The box of its outer rings (package metres; `lo` > `hi`: none).
    pub lo: P2,
    pub hi: P2,
    /// Its members' edges, in their order.
    pub members: Vec<u32>,
    /// The junction surfaces (vertices) it takes in.
    pub surfaces: Vec<u32>,
}

impl PlaceScan {
    pub fn of(p: &StoredPlace) -> Self {
        let mut s = Self {
            solved: p.solved(),
            centre: p.centre,
            lo: [f64::INFINITY; 2],
            hi: [f64::NEG_INFINITY; 2],
            members: p.members.iter().map(|m| m.edge).collect(),
            surfaces: p.surfaces.clone(),
        };
        for q in p.outer.iter().flat_map(|r| &r.pts) {
            s.enter(*q);
        }
        s
    }

    /// The offset `q` from the centre into the box.
    fn enter(&mut self, q: [f32; 2]) {
        for (k, q) in q.into_iter().enumerate() {
            let a = self.centre[k] + f64::from(q);
            self.lo[k] = self.lo[k].min(a);
            self.hi[k] = self.hi[k].max(a);
        }
    }
}

/// The centre of the place in the record `rec`.
pub(super) fn centre_of(rec: &[u8]) -> Option<P2> {
    let mut q = Bytes::new(rec.get(1..)?);
    Some([q.f64().ok()?, q.f64().ok()?])
}

/// [`PlaceScan::of`] the place in the record `rec` (one [`read_place`]
/// reads) without decoding it; `None` when it names a vertex or an edge
/// `names` does not have.
pub(super) fn scan_place(rec: &[u8], names: Option<&super::records::Names>) -> Option<PlaceScan> {
    let edge = |e: u32| names.map_or(Some(e), |n| n.edge(e));
    let vertex = |v: u32| names.map_or(Some(v), |n| n.vertex(v));
    let mut q = Bytes::new(rec);
    let flags = q.u8().ok()?;
    let mut s = PlaceScan {
        solved: flags & PLACE_SOLVED != 0,
        centre: [q.f64().ok()?, q.f64().ok()?],
        lo: [f64::INFINITY; 2],
        hi: [f64::NEG_INFINITY; 2],
        members: Vec::new(),
        surfaces: Vec::new(),
    };
    u16_of(&mut q).ok()?;
    for _ in 0..u16_of(&mut q).ok()? {
        s.members.push(edge(q.u32().ok()?)?);
        q.take(9).ok()?;
    }
    for _ in 0..u16_of(&mut q).ok()? {
        s.surfaces.push(vertex(q.u32().ok()?)?);
    }
    for _ in 0..u16_of(&mut q).ok()? {
        for _ in 0..q.u8().ok()? {
            edge(q.u32().ok()?)?;
        }
        q.take(24).ok()?;
    }
    for _ in 0..u16_of(&mut q).ok()? {
        edge(q.u32().ok()?)?;
        q.take(9).ok()?;
    }
    let outer = u16_of(&mut q).ok()?;
    q.take(4).ok()?;
    for _ in 0..outer {
        for _ in 0..q.u32().ok()? {
            s.enter(get_pt(&mut q, flags & PLACE_CM != 0).ok()?);
            if q.u8().ok()? < 2 {
                q.take(2).ok()?;
            }
        }
    }
    Some(s)
}

#[cfg(test)]
mod tests;
