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

use std::sync::OnceLock;

use super::plane_mesh::{CellIndex, inside, triangulate_with_holes};
use super::{P2, tri_height};
use crate::graph::RoadGraph;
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

/// An edge's side along the outline, with its sidewalk and kerb.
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

/// The triangles of a place's points (by index into
/// [`StoredPlace::points`]): each outer ring with the holes and inner
/// points inside it, by constrained triangulation; `None` where a ring
/// cannot be held.
pub fn mesh(p: &StoredPlace) -> Option<Vec<[u32; 3]>> {
    let pts = p.points();
    let mut at = 0usize;
    let mut outer: Vec<(usize, Vec<P2>)> = Vec::new();
    for r in &p.outer {
        outer.push((at, pts[at..at + r.pts.len()].to_vec()));
        at += r.pts.len();
    }
    let mut holes: Vec<(usize, Vec<P2>)> = Vec::new();
    for r in &p.holes {
        holes.push((at, pts[at..at + r.pts.len()].to_vec()));
        at += r.pts.len();
    }
    let inner_at = at;
    let mut tris = Vec::new();
    for (start, ring) in &outer {
        if ring.len() < 3 {
            return None;
        }
        let mine: Vec<&(usize, Vec<P2>)> = holes
            .iter()
            .filter(|h| !h.1.is_empty() && inside(ring, h.1[0]))
            .collect();
        // Local index → global.
        let mut map: Vec<u32> = (*start..start + ring.len()).map(|k| k as u32).collect();
        let mut extra: Vec<P2> = Vec::new();
        for h in &mine {
            extra.extend(&h.1);
            map.extend((h.0..h.0 + h.1.len()).map(|k| k as u32));
        }
        let hole_loops: Vec<Vec<P2>> = mine.iter().map(|h| h.1.clone()).collect();
        for (k, q) in pts[inner_at..].iter().enumerate() {
            if inside(ring, *q) && !hole_loops.iter().any(|h| inside(h, *q)) {
                extra.push(*q);
                map.push((inner_at + k) as u32);
            }
        }
        let t = triangulate_with_holes(ring, &hole_loops, &extra)?;
        tris.extend(t.into_iter().map(|t| t.map(|i| map[i as usize])));
    }
    (!tris.is_empty()).then_some(tris)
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
        let triangles = mesh(p)?;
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

/// How much of the place's surface (0 at the mouth row, 1 past the
/// hand-over) a point `t` (0 – 1 of the hand-over) inside a mouth takes:
/// smooth at both ends, so the height and its slope run on.
pub fn hand_over_weight(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// The places of a package with their surfaces made at their first use,
/// and per edge the places it is a member of – the lookups of the ridden
/// and the drawn height ([`Places::height_on`]).
#[derive(Debug, Default)]
pub struct Places {
    surfaces: Vec<OnceLock<Option<PlaceSurface>>>,
    /// Per edge: (place, member).
    by_edge: Vec<Vec<(u32, u32)>>,
}

impl Places {
    pub fn new(g: &RoadGraph, places: &[StoredPlace]) -> Self {
        let mut by_edge = vec![Vec::new(); g.edges.len()];
        for (i, p) in places.iter().enumerate() {
            if !p.solved() {
                continue;
            }
            for (k, m) in p.members.iter().enumerate() {
                if let Some(v) = by_edge.get_mut(m.edge as usize) {
                    v.push((i as u32, k as u32));
                }
            }
        }
        Self {
            surfaces: (0..places.len()).map(|_| OnceLock::new()).collect(),
            by_edge,
        }
    }

    /// The surface of place `i`.
    pub fn surface(&self, places: &[StoredPlace], i: usize) -> Option<&PlaceSurface> {
        self.surfaces
            .get(i)?
            .get_or_init(|| PlaceSurface::of(&places[i]))
            .as_ref()
    }

    /// The place surface's height on edge `ei` at `s` (m from its `from`
    /// vertex) and `p` (x, z): the place of [`Places::place_on`], blended
    /// from `strip` at its mouths.
    pub fn height_on(
        &self,
        places: &[StoredPlace],
        ei: usize,
        s: f64,
        p: P2,
        strip: impl Fn() -> f64,
    ) -> Option<f64> {
        self.place_on(places, ei, s, p).and_then(|(i, m)| {
            let surf = self.surface(places, i)?;
            surf.height_on(&places[i], m, s, p, &strip)
        })
    }

    /// The place (and member) whose surface holds `p` at `s` on edge `ei`:
    /// where the runs of two places overlap (a short road between two
    /// junctions in both), the one `s` lies deeper in – furthest from its
    /// run's ends – then the first. The drawing takes the same.
    pub fn place_on(
        &self,
        places: &[StoredPlace],
        ei: usize,
        s: f64,
        p: P2,
    ) -> Option<(usize, usize)> {
        let mut best: Option<(f64, usize, usize)> = None;
        for &(i, m) in self.by_edge.get(ei)? {
            let pl = &places[i as usize];
            let mb = &pl.members[m as usize];
            let (s0, s1) = (f64::from(mb.s0), f64::from(mb.s1));
            if s < s0 - 1e-6 || s > s1 + 1e-6 {
                continue;
            }
            let depth = (s - s0).min(s1 - s);
            if best.is_some_and(|b| depth <= b.0) {
                continue;
            }
            let Some(surf) = self.surface(places, i as usize) else {
                continue;
            };
            if surf.height_at(p).is_some() {
                best = Some((depth, i as usize, m as usize));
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
pub fn write_places(places: &[StoredPlace], b: &mut Vec<u8>) {
    b.extend((places.len() as u32).to_le_bytes());
    for p in places {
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
            r.extend(s.sidewalk_m.to_le_bytes());
            r.extend(s.kerb_m.to_le_bytes());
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

/// The places' block (after the rules of a layout 6 section).
pub(super) fn read_places(r: &mut Bytes) -> Result<Vec<StoredPlace>, String> {
    let count = r.u32()? as usize;
    let mut out = Vec::with_capacity(count.min(1 << 20));
    for _ in 0..count {
        let len = r.u32()? as usize;
        let rec = r.take(len)?;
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
                sidewalk_m: q.f32()?,
                kerb_m: q.f32()?,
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
        out.push(p);
    }
    Ok(out)
}

#[cfg(test)]
mod tests;
