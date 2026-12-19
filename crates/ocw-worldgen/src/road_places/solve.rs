//! The place record and its one-field solve (spec 4.8.10 W2c (2b-3)):
//! each place becomes a [`StoredPlace`] (section `JNCT`, layout 6) with
//! its members, mouth rows, the tagged outline with its holes, and points
//! inside it; the surface is meshed once
//! (`ocw_world::junction::place::mesh`, the constrained triangulation the
//! readers repeat) and its heights solved as one field following its
//! roads:
//!
//! - **hard:** every point of a mouth row (the whole-width rows of step
//!   (1)) takes its strip's height and cross slope there – cut into
//!   pieces of at most [`MOUTH_STEP_M`], so the row is the strip's row;
//! - **slope:** a row [`HAND_OVER_M`] inside each mouth (at most half the
//!   run) is held to the strip's height there with [`SLOPE_WEIGHT`] times
//!   its road's weight, so the arm runs on in its own slope;
//! - **data:** every other point on a member's band takes the band's
//!   height (profile and lean), weighted by the road's class (4⁹ for a
//!   trunk road … 1 for a path: the higher road holds); on a junction
//!   surface the surface's drawn height (twice the place's highest
//!   class), where several overlap their weighted mean;
//! - **smooth:** a membrane over the mesh's edges ([`SMOOTH`]) joins them,
//!   and carries the field over the points no road covers (fillets, closed
//!   gaps).
//!
//! The quadratic energy is solved by conjugate gradients (Jacobi
//! preconditioned) with the hard points eliminated. Build-only, native.

use std::collections::HashMap;

use ocw_world::graph::{RoadClass, RoadGraph};
use ocw_world::junction::place::{
    HAND_OVER_M, PLACE_CUT, PLACE_OVERSIZE, PLACE_SOLVED, PLACE_STRETCH_CUT, PieceTag, PlaceMember,
    PlaceMouth, PlaceRing, PlaceSide, PlaceSurface, StoredPlace, cm, quantize_heights,
};
use ocw_world::junction::plan::PlannedSurface;
use ocw_world::junction::{JunctionSet, frame_at, side_pos};

use super::outline::{PlaceOutline, Ring, Tag};
use super::{P2, Place, inside, norm, sub};
use crate::par;

/// Mouth rows are cut into pieces at most this long (m; a strip's row is
/// straight across, so its corners alone would hold it).
pub const MOUTH_STEP_M: f64 = 3.0;
/// Points of a mouth row within this of the straight row are dropped (m).
const ROW_TOL_M: f64 = 0.02;
/// The slope rows' points across the road (m apart at most).
const SLOPE_STEP_M: f64 = 1.0;
/// Points along the members' centre lines (m): close enough that the
/// triangulation joins them along the line – farther apart, triangles
/// reach across the line to a neighbouring band at another height and lift
/// it (bumps of up to 0.4 m at the Tenerife knot with 3 m).
pub const LINE_STEP_M: f64 = 1.0;
/// Every this many centre points, two points on the band's sides.
const SIDE_EVERY: usize = 3;
/// The grid that fills the rest of the surface (m).
pub const FILL_M: f64 = 4.0;
/// Inner points keep this far from the outline (m) …
pub const RING_CLEAR_M: f64 = 0.15;
/// … and from each other.
pub const POINT_CLEAR_M: f64 = 0.3;
/// The membrane's weight per mesh edge (against a data weight of 1 for a
/// path … 4⁹ for a trunk road).
pub const SMOOTH: f64 = 0.5;
/// The weight of the slope rows inside the mouths, times their road's.
pub const SLOPE_WEIGHT: f64 = 4.0;
/// A tiny pull of every point to the place's mean height (keeps a point
/// no road reaches from floating).
const EPS_WEIGHT: f64 = 1e-6;
/// The band sides' points lie this far inside the band's edge (m).
const SIDE_IN_M: f64 = 0.35;
/// Conjugate gradients stop here (relative residual) …
const CG_TOL: f64 = 1e-10;
/// … or after this many steps (a failure).
const CG_MAX: usize = 50_000;

/// What the solve of one place measured.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SolveStats {
    /// Why the place has no solved surface (`None`: solved).
    pub failed: Option<&'static str>,
    pub points: usize,
    pub triangles: usize,
    pub hard: usize,
    pub data: usize,
    /// Points no road reaches (fillets, closed gaps).
    pub free: usize,
    pub iterations: usize,
    /// The largest difference between the surface and a hard row (m).
    pub hard_dev_m: f64,
    /// The largest difference in grade (m/m) between the surface and its
    /// strip over a mouth's hand-over.
    pub slope_dev: f64,
    /// |surface − today's ridden height| every metre along the members'
    /// centre lines (m; the drawn junction surfaces and profiles of today).
    pub to_today: Vec<f32>,
}

/// The class weight of a road: 4⁹ for a trunk road … 1 for a path – where
/// bands overlap, the higher road holds (R1: a joining road takes the
/// other's height on its carriageway; the side road's own height counts
/// a 64th against a road three classes higher).
fn class_weight(c: RoadClass) -> f64 {
    4f64.powi(9 - i32::from(c as u8))
}

fn add(a: P2, b: P2) -> P2 {
    [a[0] + b[0], a[1] + b[1]]
}
fn mul(a: P2, k: f64) -> P2 {
    [a[0] * k, a[1] * k]
}
fn dot(a: P2, b: P2) -> f64 {
    a[0] * b[0] + a[1] * b[1]
}

fn cumulative(points: &[P2]) -> Vec<f64> {
    let mut out = Vec::with_capacity(points.len());
    let mut s = 0.0;
    for (k, p) in points.iter().enumerate() {
        if k > 0 {
            s += norm(sub(*p, points[k - 1]));
        }
        out.push(s);
    }
    out
}

/// The point at `s` and the unit direction there.
fn at_s(points: &[P2], cum: &[f64], s: f64) -> (P2, P2) {
    frame_at(points, cum, s)
}

/// The nearest point of the polyline to `q` within [s0, s1] (kept on the
/// polyline): (distance, s), or `None` where it is an end of the run and
/// `q` lies beyond it – the band is square there, not round (a road's band
/// must not reach round a junction into the road it meets).
fn project(points: &[P2], cum: &[f64], q: P2, s0: f64, s1: f64) -> Option<(f64, f64)> {
    let lo = s0.max(0.0);
    let hi = s1.min(cum.last().copied().unwrap_or(0.0));
    let mut best: Option<(f64, f64, P2)> = None;
    for k in 1..points.len() {
        let (c0, c1) = (cum[k - 1], cum[k]);
        if c1 < lo || c0 > hi || c1 - c0 < 1e-12 {
            continue;
        }
        let (a, b) = (points[k - 1], points[k]);
        let d = sub(b, a);
        let l = c1 - c0;
        let t = (dot(sub(q, a), d) / (l * l)).clamp(0.0, 1.0);
        let s = (c0 + t * l).clamp(lo, hi);
        let p = add(a, mul(d, (s - c0) / l));
        let dist = norm(sub(q, p));
        if best.is_none_or(|x| dist < x.0) {
            best = Some((dist, s, mul(d, 1.0 / l)));
        }
    }
    let (dist, s, dir) = best?;
    let at = |s: f64| {
        let k = cum.partition_point(|&c| c <= s).clamp(1, points.len() - 1);
        let t = (s - cum[k - 1]) / (cum[k] - cum[k - 1]).max(1e-12);
        add(points[k - 1], mul(sub(points[k], points[k - 1]), t))
    };
    let along = dot(sub(q, at(s)), dir);
    if (s <= lo + 1e-9 && along < -0.05) || (s >= hi - 1e-9 && along > 0.05) {
        return None;
    }
    Some((dist, s))
}

/// The offset of `p` from `c` as the record stores it (to the
/// centimetre, `ocw_world::junction::place::cm`).
fn off(c: P2, p: P2) -> [f32; 2] {
    [cm(p[0] - c[0]), cm(p[1] - c[1])]
}

fn back(c: P2, q: [f32; 2]) -> P2 {
    [c[0] + f64::from(q[0]), c[1] + f64::from(q[1])]
}

/// A ring of the record: offsets, the points along a mouth row that lie on
/// it (within [`ROW_TOL_M`]) dropped and the row cut into pieces of at most
/// [`MOUTH_STEP_M`], points that round to the same offset dropped.
// The loops walk a ring with wrapping neighbours (k - 1, k + 1).
#[allow(clippy::needless_range_loop)]
fn ring_of(c: P2, r: &Ring, tag: &mut impl FnMut(Tag) -> PieceTag) -> Option<PlaceRing> {
    // The rows' straight runs.
    let n0 = r.pts.len();
    let mut keep = vec![true; n0];
    let is_row = |k: usize| matches!(r.tags.get(k), Some(Tag::Mouth(_)));
    let same = |a: usize, b: usize| r.tags.get(a) == r.tags.get(b);
    let mut anchor: Option<usize> = None;
    for k in 0..n0 {
        let prev = (k + n0 - 1) % n0;
        // Point k lies between two pieces of the same row.
        if !(is_row(prev) && is_row(k) && same(prev, k)) {
            anchor = None;
            continue;
        }
        let a = anchor.unwrap_or(prev);
        let next = (k + 1) % n0;
        let (pa, pn) = (r.pts[a], r.pts[next]);
        let mut j = (a + 1) % n0;
        let mut straight = true;
        while j != next {
            if super::seg_dist(r.pts[j], pa, pn).0 > ROW_TOL_M {
                straight = false;
                break;
            }
            j = (j + 1) % n0;
        }
        if straight && n0 > 3 {
            keep[k] = false;
            anchor = Some(a);
        } else {
            anchor = None;
        }
    }
    let kept: Vec<usize> = (0..n0).filter(|&k| keep[k]).collect();
    // A dropped point's piece goes with the kept point before it: the same row.
    let pts0: Vec<P2> = kept.iter().map(|&k| r.pts[k]).collect();
    let tags0: Vec<Tag> = kept
        .iter()
        .map(|&k| r.tags.get(k).copied().unwrap_or(Tag::Fillet))
        .collect();
    let n = pts0.len();
    let r = Ring {
        pts: pts0,
        tags: tags0,
    };
    let mut pts: Vec<[f32; 2]> = Vec::with_capacity(n);
    let mut tags: Vec<PieceTag> = Vec::with_capacity(n);
    for k in 0..n {
        let (a, b) = (r.pts[k], r.pts[(k + 1) % n]);
        let t = tag(r.tags.get(k).copied().unwrap_or(Tag::Fillet));
        let steps = if matches!(t, PieceTag::Mouth(_)) {
            (norm(sub(b, a)) / MOUTH_STEP_M).ceil().max(1.0) as usize
        } else {
            1
        };
        for q in 0..steps {
            let p = off(c, add(a, mul(sub(b, a), q as f64 / steps as f64)));
            if pts.last() == Some(&p) {
                // The piece of no length goes: the next one's tag stays.
                *tags.last_mut().expect("a point") = t;
                continue;
            }
            pts.push(p);
            tags.push(t);
        }
    }
    while pts.len() > 1 && pts.first() == pts.last() {
        pts.pop();
        tags.pop();
    }
    (pts.len() >= 3).then_some(PlaceRing { pts, tags })
}

/// A grid of the rings' pieces, for the inner points' clearance.
struct PieceGrid {
    cell: f64,
    map: HashMap<(i64, i64), Vec<(P2, P2)>>,
}

impl PieceGrid {
    fn new(rings: &[Vec<P2>]) -> Self {
        let cell = 2.0;
        let mut map: HashMap<(i64, i64), Vec<(P2, P2)>> = HashMap::new();
        for r in rings {
            let n = r.len();
            for k in 0..n {
                let (a, b) = (r[k], r[(k + 1) % n]);
                let (x0, x1) = (a[0].min(b[0]), a[0].max(b[0]));
                let (z0, z1) = (a[1].min(b[1]), a[1].max(b[1]));
                for i in (x0 / cell).floor() as i64..=(x1 / cell).floor() as i64 {
                    for j in (z0 / cell).floor() as i64..=(z1 / cell).floor() as i64 {
                        map.entry((i, j)).or_default().push((a, b));
                    }
                }
            }
        }
        Self { cell, map }
    }

    /// Whether `q` is at least `d` (≤ the cell) from every piece.
    fn clear(&self, q: P2, d: f64) -> bool {
        let (i, j) = (
            (q[0] / self.cell).floor() as i64,
            (q[1] / self.cell).floor() as i64,
        );
        for di in -1..=1 {
            for dj in -1..=1 {
                if let Some(v) = self.map.get(&(i + di, j + dj))
                    && v.iter().any(|&(a, b)| super::seg_dist(q, a, b).0 < d)
                {
                    return false;
                }
            }
        }
        true
    }
}

/// An open end of a member: where its strip meets a mouth row.
struct OpenEnd {
    member: usize,
    edge: usize,
    /// The run's end and the point `d_in` inside it (m along the edge).
    s_end: f64,
    s_in: f64,
    c_end: P2,
    c_in: P2,
}

/// The record of `place` (outline `o`) and its solved surface.
pub fn solve(
    g: &RoadGraph,
    js: &JunctionSet,
    surfaces: &[PlannedSurface],
    place: &Place,
    o: &PlaceOutline,
) -> (StoredPlace, SolveStats) {
    let c = place.centre;
    let mut st = SolveStats::default();
    let mut rec = StoredPlace {
        flags: if place.cut { PLACE_CUT } else { 0 }
            | if place.oversize { PLACE_OVERSIZE } else { 0 }
            | if place.stretch_cut {
                PLACE_STRETCH_CUT
            } else {
                0
            },
        centre: c,
        arms: place.arms.min(u16::MAX as usize) as u16,
        ..Default::default()
    };
    let spans: Vec<[f64; 2]> = (0..place.members.len())
        .map(|i| {
            o.spans
                .get(i)
                .copied()
                .unwrap_or([place.members[i].s0, place.members[i].s1])
        })
        .collect();
    rec.members = place
        .members
        .iter()
        .zip(&spans)
        .map(|(m, sp)| PlaceMember {
            edge: m.edge,
            s0: sp[0] as f32,
            s1: sp[1] as f32,
            inner: m.inner,
            open: m.open,
        })
        .collect();
    rec.surfaces = place
        .surfaces
        .iter()
        .map(|&s| surfaces[s as usize].vertex)
        .collect();
    rec.mouths = o
        .mouths
        .iter()
        .map(|m| PlaceMouth {
            edges: m.edges.clone(),
            row: [off(c, m.row[0]), off(c, m.row[1])],
            out: [m.out[0] as f32, m.out[1] as f32],
        })
        .collect();
    let mut side_ix: HashMap<(u32, bool, u32, u32), u16> = HashMap::new();
    let mut sides: Vec<PlaceSide> = Vec::new();
    let mut tag = |t: Tag| match t {
        Tag::Mouth(n) => PieceTag::Mouth(n),
        Tag::Side {
            edge,
            left,
            sidewalk_m,
            kerb_m,
        } => {
            let key = (edge, left, sidewalk_m.to_bits(), kerb_m.to_bits());
            let n = *side_ix.entry(key).or_insert_with(|| {
                sides.push(PlaceSide {
                    edge,
                    left,
                    sidewalk_m,
                    kerb_m,
                });
                (sides.len() - 1) as u16
            });
            PieceTag::Side(n)
        }
        Tag::Fillet => PieceTag::Fillet,
        Tag::Island => PieceTag::Island,
        Tag::Painted => PieceTag::Painted,
    };
    rec.outer = o
        .outer
        .iter()
        .filter_map(|r| ring_of(c, r, &mut tag))
        .collect();
    rec.holes = o
        .holes
        .iter()
        .filter_map(|r| ring_of(c, r, &mut tag))
        .collect();
    rec.painted = o
        .painted
        .iter()
        .filter_map(|r| ring_of(c, r, &mut tag))
        .collect();
    rec.sides = sides;
    if rec.outer.is_empty() {
        st.failed = Some("no outline");
        return (rec, st);
    }

    // The members' lines.
    let lines: Vec<(Vec<P2>, Vec<f64>)> = place
        .members
        .iter()
        .map(|m| {
            let p = g.edges[m.edge as usize].points.clone();
            let cum = cumulative(&p);
            (p, cum)
        })
        .collect();
    let half = |i: usize| g.edges[place.members[i].edge as usize].width_m / 2.0;

    // The open ends.
    let mut ends: Vec<OpenEnd> = Vec::new();
    for (i, m) in place.members.iter().enumerate() {
        let (pts, cum) = &lines[i];
        if pts.len() < 2 {
            continue;
        }
        let [s0, s1] = spans[i];
        let d_in = HAND_OVER_M.min((s1 - s0) / 2.0);
        for (open, s_end, s_in) in [(m.open[0], s0, s0 + d_in), (m.open[1], s1, s1 - d_in)] {
            if open && d_in > 0.05 {
                ends.push(OpenEnd {
                    member: i,
                    edge: m.edge as usize,
                    s_end,
                    s_in,
                    c_end: at_s(pts, cum, s_end).0,
                    c_in: at_s(pts, cum, s_in).0,
                });
            }
        }
    }

    // The rings in package metres (as the readers have them).
    let rings: Vec<Vec<P2>> = rec
        .outer
        .iter()
        .chain(&rec.holes)
        .map(|r| r.pts.iter().map(|&q| back(c, q)).collect())
        .collect();
    let (outer_n, _) = (rec.outer.len(), rec.holes.len());
    let grid = PieceGrid::new(&rings);
    let mut taken: HashMap<(i64, i64), Vec<P2>> = HashMap::new();
    let key = |q: P2| {
        (
            (q[0] / POINT_CLEAR_M).floor() as i64,
            (q[1] / POINT_CLEAR_M).floor() as i64,
        )
    };
    // Slope targets of the inner points that are slope rows.
    let mut slope_target: Vec<Option<(f64, f64)>> = Vec::new();
    let mut try_add = |q: P2, slope: Option<(f64, f64)>, rec: &mut StoredPlace| {
        let qo = off(c, q);
        let q = back(c, qo);
        if !rings[..outer_n].iter().any(|r| inside(r, q))
            || rings[outer_n..].iter().any(|r| inside(r, q))
            || !grid.clear(q, RING_CLEAR_M)
        {
            return;
        }
        let k = key(q);
        for di in -1..=1 {
            for dj in -1..=1 {
                if taken
                    .get(&(k.0 + di, k.1 + dj))
                    .is_some_and(|v| v.iter().any(|w| norm(sub(*w, q)) < POINT_CLEAR_M))
                {
                    return;
                }
            }
        }
        taken.entry(k).or_default().push(q);
        rec.inner.push(qo);
        slope_target.push(slope);
    };
    // (1) The slope rows inside the mouths.
    for e in &ends {
        let (pts, cum) = &lines[e.member];
        let (ci, fwd) = at_s(pts, cum, e.s_in);
        let side = side_pos(fwd);
        let reach = (half(e.member) - 0.25).max(0.0);
        let n = (2.0 * reach / SLOPE_STEP_M).ceil().max(1.0) as usize;
        for k in 0..=n {
            let v = -reach + 2.0 * reach * k as f64 / n as f64;
            let q = add(ci, mul(side, v));
            let h = js.strip_height(g, e.edge, e.s_in, q);
            let w = SLOPE_WEIGHT * class_weight(g.edges[e.edge].class);
            try_add(q, Some((h, w)), &mut rec);
        }
    }
    // (2) The centre lines and band sides.
    for (i, (pts, cum)) in lines.iter().enumerate() {
        if pts.len() < 2 {
            continue;
        }
        let [s0, s1] = spans[i];
        let n = ((s1 - s0) / LINE_STEP_M).ceil().max(1.0) as usize;
        let hw = half(i);
        for k in 0..=n {
            let s = s0 + (s1 - s0) * k as f64 / n as f64;
            let (p, fwd) = at_s(pts, cum, s);
            try_add(p, None, &mut rec);
            if k % SIDE_EVERY == 0 && hw > 2.0 * SIDE_IN_M {
                let side = side_pos(fwd);
                for v in [hw - SIDE_IN_M, -(hw - SIDE_IN_M)] {
                    try_add(add(p, mul(side, v)), None, &mut rec);
                }
            }
        }
    }
    // (3) The fill.
    let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
    for q in rings[..outer_n].iter().flatten() {
        lo = [lo[0].min(q[0]), lo[1].min(q[1])];
        hi = [hi[0].max(q[0]), hi[1].max(q[1])];
    }
    let mut x = (lo[0] / FILL_M).floor() * FILL_M;
    while x <= hi[0] {
        let mut z = (lo[1] / FILL_M).floor() * FILL_M;
        while z <= hi[1] {
            try_add([x, z], None, &mut rec);
            z += FILL_M;
        }
        x += FILL_M;
    }

    let Some(tris) = ocw_world::junction::place::mesh(&rec) else {
        st.failed = Some("mesh");
        return (rec, st);
    };
    let pts = rec.points();
    let np = pts.len();
    st.points = np;
    st.triangles = tris.len();

    // Hard rows: the mouths' points.
    let mut hard: Vec<Option<f64>> = vec![None; np];
    let mut at = 0usize;
    for r in rec.outer.iter().chain(&rec.holes) {
        let n = r.pts.len();
        for k in 0..n {
            let m = match (r.tags[k], r.tags[(k + n - 1) % n]) {
                (PieceTag::Mouth(m), _) | (_, PieceTag::Mouth(m)) => m as usize,
                _ => continue,
            };
            let q = pts[at + k];
            let edges = &rec
                .mouths
                .get(m)
                .map(|x| x.edges.clone())
                .unwrap_or_default();
            let best = ends
                .iter()
                .filter(|e| edges.contains(&(e.edge as u32)))
                .min_by(|a, b| norm(sub(a.c_end, q)).total_cmp(&norm(sub(b.c_end, q))));
            if let Some(e) = best {
                hard[at + k] = Some(js.strip_height(g, e.edge, e.s_end, q));
            }
        }
        at += n;
    }
    let inner_at = np - rec.inner.len();

    // Data: the bands and the junction surfaces.
    let max_w = place
        .members
        .iter()
        .map(|m| class_weight(g.edges[m.edge as usize].class))
        .fold(1.0, f64::max);
    let mut w = vec![0.0; np];
    let mut t = vec![0.0; np];
    for k in 0..np {
        if hard[k].is_some() {
            continue;
        }
        if k >= inner_at
            && let Some((h, sw)) = slope_target[k - inner_at]
        {
            w[k] = sw;
            t[k] = h;
            continue;
        }
        let q = pts[k];
        let (mut sw, mut swt) = (0.0, 0.0);
        for (i, m) in place.members.iter().enumerate() {
            let (lp, cum) = &lines[i];
            if lp.len() < 2 {
                continue;
            }
            let [s0, s1] = spans[i];
            let Some((d, s)) = project(lp, cum, q, s0 - 0.05, s1 + 0.05) else {
                continue;
            };
            if d <= half(i) + 0.1 {
                let wi = class_weight(g.edges[m.edge as usize].class);
                sw += wi;
                swt += wi * js.strip_height(g, m.edge as usize, s, q);
            }
        }
        for &si in &place.surfaces {
            let s = &surfaces[si as usize];
            if s.outline.len() >= 3
                && inside(&s.outline, q)
                && let Some(h) = js.patch_height(g, s.vertex as usize, q)
            {
                sw += 2.0 * max_w;
                swt += 2.0 * max_w * h;
            }
        }
        if sw > 0.0 {
            w[k] = sw;
            t[k] = swt / sw;
        }
    }
    st.hard = hard.iter().filter(|h| h.is_some()).count();
    st.data = w.iter().filter(|&&x| x > 0.0).count();
    st.free = np - st.hard - st.data;
    let known: Vec<f64> = (0..np)
        .filter_map(|k| hard[k].or((w[k] > 0.0).then_some(t[k])))
        .collect();
    if known.is_empty() {
        st.failed = Some("no heights");
        return (rec, st);
    }
    let t0 = known.iter().sum::<f64>() / known.len() as f64;

    // The membrane's edges.
    let mut edges: Vec<(u32, u32)> = tris
        .iter()
        .flat_map(|t| [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])])
        .map(|(a, b)| (a.min(b), a.max(b)))
        .collect();
    edges.sort_unstable();
    edges.dedup();
    let mut nbr: Vec<Vec<usize>> = vec![Vec::new(); np];
    for &(a, b) in &edges {
        nbr[a as usize].push(b as usize);
        nbr[b as usize].push(a as usize);
    }

    // The unknowns: every point that is not hard.
    let free: Vec<usize> = (0..np).filter(|&k| hard[k].is_none()).collect();
    let mut col = vec![usize::MAX; np];
    for (i, &k) in free.iter().enumerate() {
        col[k] = i;
    }
    let diag: Vec<f64> = free
        .iter()
        .map(|&k| w[k] + EPS_WEIGHT + SMOOTH * nbr[k].len() as f64)
        .collect();
    let rhs: Vec<f64> = free
        .iter()
        .map(|&k| {
            w[k] * t[k]
                + EPS_WEIGHT * t0
                + SMOOTH * nbr[k].iter().filter_map(|&j| hard[j]).sum::<f64>()
        })
        .collect();
    let apply = |x: &[f64], y: &mut [f64]| {
        for (i, &k) in free.iter().enumerate() {
            let mut v = diag[i] * x[i];
            for &j in &nbr[k] {
                if col[j] != usize::MAX {
                    v -= SMOOTH * x[col[j]];
                }
            }
            y[i] = v;
        }
    };
    let mut x: Vec<f64> = free
        .iter()
        .map(|&k| if w[k] > 0.0 { t[k] } else { t0 })
        .collect();
    let (iters, ok) = cg(&apply, &diag, &rhs, &mut x);
    st.iterations = iters;
    if !ok || x.iter().any(|v| !v.is_finite()) {
        st.failed = Some("solve");
        return (rec, st);
    }
    let heights: Vec<f32> = (0..np)
        .map(|k| match hard[k] {
            Some(h) => h as f32,
            None => x[col[k]] as f32,
        })
        .collect();
    rec.heights = heights;
    // To the millimetre, as the record stores them.
    quantize_heights(&mut rec.heights);
    rec.flags |= PLACE_SOLVED;

    // What the surface is.
    let Some(surf) = PlaceSurface::of(&rec) else {
        st.failed = Some("mesh");
        rec.flags &= !PLACE_SOLVED;
        rec.heights.clear();
        return (rec, st);
    };
    for (k, h) in hard.iter().enumerate() {
        if let Some(h) = h {
            st.hard_dev_m = st.hard_dev_m.max((f64::from(rec.heights[k]) - h).abs());
        }
    }
    for e in &ends {
        let (pts_e, cum) = &lines[e.member];
        // 1 cm inside the row, so the point lies on the surface.
        let dir = if e.s_in > e.s_end { 1.0 } else { -1.0 };
        let s_a = e.s_end + 0.01 * dir;
        let a = at_s(pts_e, cum, s_a).0;
        let d = (e.s_in - s_a).abs();
        let (Some(ha), Some(hb)) = (surf.height_at(a), surf.height_at(e.c_in)) else {
            continue;
        };
        let strip_a = js.strip_height(g, e.edge, s_a, a);
        let strip_b = js.strip_height(g, e.edge, e.s_in, e.c_in);
        if d > 1e-3 {
            let dev = ((hb - ha) - (strip_b - strip_a)).abs() / d;
            st.slope_dev = st.slope_dev.max(dev);
        }
    }
    for (i, m) in place.members.iter().enumerate() {
        let (lp, cum) = &lines[i];
        if lp.len() < 2 {
            continue;
        }
        let [s0, s1] = spans[i];
        let e = m.edge as usize;
        let n = (s1 - s0).ceil().max(1.0) as usize;
        for k in 0..=n {
            let s = s0 + (s1 - s0) * k as f64 / n as f64;
            let p = at_s(lp, cum, s).0;
            let Some(h) = surf.height_on(&rec, i, s, p, || js.strip_height(g, e, s, p)) else {
                continue;
            };
            let today = js
                .drawn_height(g, e, s, p)
                .or_else(|| g.edges[e].height_at(s))
                .unwrap_or(h);
            st.to_today.push((h - today).abs() as f32);
        }
    }
    (rec, st)
}

/// Preconditioned conjugate gradients for `A x = b` (`A` symmetric
/// positive definite through `apply`, Jacobi with `diag`): the steps and
/// whether it converged.
fn cg(apply: &dyn Fn(&[f64], &mut [f64]), diag: &[f64], b: &[f64], x: &mut [f64]) -> (usize, bool) {
    let n = b.len();
    if n == 0 {
        return (0, true);
    }
    let bn = b.iter().map(|v| v * v).sum::<f64>().sqrt().max(1e-30);
    let mut r = vec![0.0; n];
    apply(x, &mut r);
    for i in 0..n {
        r[i] = b[i] - r[i];
    }
    let mut z: Vec<f64> = (0..n).map(|i| r[i] / diag[i]).collect();
    let mut p = z.clone();
    let mut rz: f64 = (0..n).map(|i| r[i] * z[i]).sum();
    let mut ap = vec![0.0; n];
    for it in 0..CG_MAX {
        let rn = r.iter().map(|v| v * v).sum::<f64>().sqrt();
        if rn <= CG_TOL * bn {
            return (it, true);
        }
        apply(&p, &mut ap);
        let pap: f64 = (0..n).map(|i| p[i] * ap[i]).sum();
        if pap <= 0.0 || !pap.is_finite() {
            return (it, false);
        }
        let alpha = rz / pap;
        for i in 0..n {
            x[i] += alpha * p[i];
            r[i] -= alpha * ap[i];
        }
        for i in 0..n {
            z[i] = r[i] / diag[i];
        }
        let rz_new: f64 = (0..n).map(|i| r[i] * z[i]).sum();
        let beta = rz_new / rz;
        rz = rz_new;
        for i in 0..n {
            p[i] = z[i] + beta * p[i];
        }
    }
    let rn = r.iter().map(|v| v * v).sum::<f64>().sqrt();
    (CG_MAX, rn <= 1e-6 * bn)
}

/// [`solve`] of every place, on all cores.
pub fn solve_all(
    g: &RoadGraph,
    js: &JunctionSet,
    surfaces: &[PlannedSurface],
    places: &[Place],
    outlines: &[PlaceOutline],
) -> Vec<(StoredPlace, SolveStats)> {
    let idx: Vec<usize> = (0..places.len().min(outlines.len())).collect();
    par::map(&idx, par::threads(), |&i| {
        solve(g, js, surfaces, &places[i], &outlines[i])
    })
}

/// [`solve_all`] block by block: the places grouped by the 8 km block of
/// their centre ([`ocw_world::junction::PASS_BLOCK_M`]), each block's
/// places on all cores, and `js` forgets its patches after each block
/// ([`JunctionSet::forget`]; spec 4.7 *The roads pass keeps no junction
/// meshes*). The same results, in the places' order.
pub fn solve_all_by_blocks(
    g: &RoadGraph,
    js: &mut JunctionSet,
    surfaces: &[PlannedSurface],
    places: &[Place],
    outlines: &[PlaceOutline],
    block_m: f64,
) -> Vec<(StoredPlace, SolveStats)> {
    let size = block_m;
    let n = places.len().min(outlines.len());
    let mut blocks: std::collections::BTreeMap<(i64, i64), Vec<usize>> = Default::default();
    for (i, p) in places.iter().enumerate().take(n) {
        let key = (
            (p.centre[1] / size).floor() as i64,
            (p.centre[0] / size).floor() as i64,
        );
        blocks.entry(key).or_default().push(i);
    }
    let mut out: Vec<Option<(StoredPlace, SolveStats)>> = (0..n).map(|_| None).collect();
    for idx in blocks.into_values() {
        let set: &JunctionSet = js;
        let solved = par::map(&idx, par::threads(), |&i| {
            solve(g, set, surfaces, &places[i], &outlines[i])
        });
        for (i, r) in idx.into_iter().zip(solved) {
            out[i] = Some(r);
        }
        js.forget();
    }
    out.into_iter().flatten().collect()
}

/// The report's lines of [`solve_all`].
pub fn solve_summary(r: &[(StoredPlace, SolveStats)], secs: f64) -> Vec<String> {
    let solved = r.iter().filter(|x| x.1.failed.is_none()).count();
    let mut why: std::collections::BTreeMap<&str, usize> = Default::default();
    for (_, s) in r {
        if let Some(w) = s.failed {
            *why.entry(w).or_default() += 1;
        }
    }
    let sum = |f: &dyn Fn(&SolveStats) -> usize| r.iter().map(|x| f(&x.1)).sum::<usize>();
    let mut out = vec![format!(
        "surfaces (4.8.10 W2c (2b-3)): {} places, {solved} solved, {} failed ({}), {} points ({} hard, {} data, {} free), {} triangles, {secs:.1} s",
        r.len(),
        r.len() - solved,
        why.iter()
            .map(|(w, n)| format!("{w} {n}"))
            .collect::<Vec<_>>()
            .join(", "),
        sum(&|s| s.points),
        sum(&|s| s.hard),
        sum(&|s| s.data),
        sum(&|s| s.free),
        sum(&|s| s.triangles),
    )];
    let mut it: Vec<f64> = r.iter().map(|x| x.1.iterations as f64).collect();
    it.sort_by(f64::total_cmp);
    let mut slope: Vec<f64> = r.iter().map(|x| x.1.slope_dev).collect();
    slope.sort_by(f64::total_cmp);
    let hard = r.iter().map(|x| x.1.hard_dev_m).fold(0.0, f64::max);
    let pct = |v: &[f64], q: f64| {
        if v.is_empty() {
            0.0
        } else {
            v[((v.len() - 1) as f64 * q).round() as usize]
        }
    };
    out.push(format!(
        "  solve: steps median {:.0}, p99 {:.0}, max {:.0}; hard rows off by at most {:.4} m; grade at the hand-over off by median {:.4}, p99 {:.4}, max {:.4}",
        pct(&it, 0.5),
        pct(&it, 0.99),
        pct(&it, 1.0),
        hard,
        pct(&slope, 0.5),
        pct(&slope, 0.99),
        pct(&slope, 1.0),
    ));
    let mut d: Vec<f64> = r
        .iter()
        .flat_map(|x| x.1.to_today.iter().map(|&v| f64::from(v)))
        .collect();
    d.sort_by(f64::total_cmp);
    let over = d.iter().filter(|&&v| v > 0.02).count();
    out.push(format!(
        "  the surface against today's ridden height (members' centre lines, every metre, {} samples): median {:.3} m, p90 {:.3}, p99 {:.3}, max {:.3}; {over} over 2 cm",
        d.len(),
        pct(&d, 0.5),
        pct(&d, 0.9),
        pct(&d, 0.99),
        pct(&d, 1.0),
    ));
    out
}
