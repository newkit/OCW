//! The stored places drawn (spec 4.8.10 W2c (2b-4)): a package with places
//! draws each place that meshes as one surface – the triangles and heights
//! of `JunctionSet::place_surface`, the ones the rider rides – in the main
//! member's layer, colour and frame; its outline's kerbs, sidewalks and
//! verges from the outline's tags (an edge's side with its sidewalk and
//! kerb, fillets between, kerbed islands round their holes); the painted
//! islands hatched; every member's lane lines along its own lane, ending
//! where they meet another member's lane (Q3 (a); since W2c (4) to the
//! centimetre); the zebra crossings on it, whole on its surface (never
//! cut at a mouth row) and across the whole arm, two within 6 m on
//! touching carriageways running alike painted as one across the merged
//! outline, square to their mean direction (twin zebras, v8.84; W2c (4)).
//! The strips of its members end at its mouth rows
//! (`JunctionSet::shape_strip_pieces`), the junction surfaces it takes in
//! are not drawn; a place that does not mesh is not drawn (its roads and
//! junction surfaces are, as before).

use std::sync::Arc;

use bevy::math::DVec2;
use bevy::prelude::*;
use ocw_world::graph::{Edge, RoadClass, RoadGraph};
use ocw_world::junction::place::{PieceTag, PlaceRing, PlaceSurface, StoredPlace};
use ocw_world::junction::placed::station;
use ocw_world::junction::rank::Rank;
use ocw_world::junction::wear::WearFrame;
use ocw_world::junction::{JunctionSet, cumulative_lengths, frame_at, strip_along};
use ocw_world::package::RoadStrip;
use ocw_world::road_dress::{CentreLine, CrossingKind, CycleLane, Half, MarkCode, MarkingStyle};
use ocw_world::{RoadDress, RoadSurface};

use crate::junction_mesh::{
    ArmLook, HATCH_CODE, ISLAND_LINE_M, MINI_DISC_CODE, TERRAIN_UNDER_M, TerrainGrid, laid_anew,
    push_up, vertex,
};
use crate::package::MeshArrays;
use crate::road_mesh::{
    DressLook, Kind, OVERLAY_LIFT_M, OVERLAY_MARGIN_M, RoadContext, SideDress, code_b, side_dress,
};

/// The extra bit of an overlay that carries a member's lane lines
/// (`road.wesl`: kind 5 with extra bit 10, the strip's markings).
pub const LANE_LINES_EXTRA: u32 = 1024;
/// A kerbed island's kerb (m; 0 while kerbs are off,
/// `road_dress::KERBS_ENABLED`, spec 4.8.10 W2d: the island's paved band
/// lies flush with the place) …
pub const ISLAND_KERB_M: f32 = ocw_world::road_dress::kerb_used_const(0.12);
/// … and the paved band on its top (m).
pub const ISLAND_TOP_M: f32 = 0.5;
/// Two zebras of touching carriageways of one place within this (m) are
/// one (twin zebras, v8.84) …
pub const TWIN_ZEBRA_M: f64 = 6.0;
/// … when their roads run within this of each other (°; the zebras of two
/// arms meeting at an angle stay two; W2c (4)).
pub const TWIN_ZEBRA_DEG: f64 = 35.0;
/// A zebra on a place keeps this clear of the run's mouth rows beyond half
/// its length (m; as a strip's off its cut ends, `move_crossings`).
pub const ZEBRA_CLEAR_M: f64 = 0.3;
/// A zebra reaches at most this far past its carriageway to the place's
/// outline (m; across the whole arm where the outline widens, R9).
pub const ZEBRA_FLARE_M: f64 = 2.0;
/// A zebra not wholly on its place moves on inwards in steps of this (m).
pub const ZEBRA_STEP_M: f64 = 0.25;
/// A zebra narrower than this on its place is not painted (m).
pub const ZEBRA_MIN_M: f64 = 1.0;
/// A kerb runs on this far into a stretch of the outline without one –
/// round a corner into a kerbless road, past a mouth onto a strip without
/// a sidewalk – lowering to the road (a dropped end, R7; m).
pub const KERB_DROP_M: f32 = 3.0;
/// The lane lines' ribbons are cut this long at most (m).
const LINE_STEP_M: f64 = 1.0;
/// A line this close to its carriageway's edge is an edge line (m).
const EDGE_LINE_M: f64 = 0.6;

/// A place drawn in a tile: its record, its drawn surface and the look of
/// each member (from its strip).
pub struct PlaceDraw<'a> {
    pub index: usize,
    pub rec: &'a StoredPlace,
    pub surface: Arc<PlaceSurface>,
    pub looks: Vec<ArmLook>,
}

/// A transverse marking on a place's surface (a strip's crossing that lies
/// inside a place's run).
#[derive(Debug, Clone)]
pub struct PlaceCrossing {
    pub place: usize,
    pub surface: Arc<PlaceSurface>,
    pub edge: usize,
    pub class: RoadClass,
    /// Its middle (x, z) and the road's direction there (unit).
    pub at: [f64; 2],
    pub dir: [f64; 2],
    /// Its half length across (m) and the offset of its middle from `at`
    /// along the right of `dir` (m).
    pub half: f64,
    pub kind: CrossingKind,
    pub side: Half,
    /// Merged from this many crossings (twin zebras: 2).
    pub merged: usize,
    /// Its station on `edge`, the place's run there and which of the
    /// run's ends are mouth rows (W2c (4): a zebra is drawn whole on the
    /// place, never cut at a mouth row).
    pub s: f64,
    pub run: [f64; 2],
    pub open: [bool; 2],
    /// The edges it is painted across (twin zebras: both; empty: `edge`).
    pub edges: Vec<usize>,
}

impl PlaceCrossing {
    /// The edges it is painted across.
    pub fn edges(&self) -> Vec<usize> {
        if self.edges.is_empty() {
            vec![self.edge]
        } else {
            self.edges.clone()
        }
    }
}

/// Twin zebras (v8.84): zebras of one place on different carriageways
/// whose middles lie within [`TWIN_ZEBRA_M`] and whose roads run within
/// [`TWIN_ZEBRA_DEG`] of each other are painted as one across both,
/// square to their mean direction (W2c (4); the edge of the higher road
/// names it).
pub fn merge_twin_zebras(mut zs: Vec<PlaceCrossing>) -> Vec<PlaceCrossing> {
    zs.sort_by(|a, b| a.class.cmp(&b.class).then(a.edge.cmp(&b.edge)));
    let cos = TWIN_ZEBRA_DEG.to_radians().cos();
    let mut out: Vec<PlaceCrossing> = Vec::new();
    for mut z in zs {
        z.edges = z.edges();
        if z.kind != CrossingKind::Zebra {
            out.push(z);
            continue;
        }
        let twin = out.iter().position(|o| {
            o.kind == CrossingKind::Zebra
                && o.place == z.place
                && !z.edges.iter().any(|e| o.edges.contains(e))
                && ((o.at[0] - z.at[0]).powi(2) + (o.at[1] - z.at[1]).powi(2)).sqrt()
                    <= TWIN_ZEBRA_M
                && (o.dir[0] * z.dir[0] + o.dir[1] * z.dir[1]).abs() >= cos
        });
        let Some(i) = twin else {
            out.push(z);
            continue;
        };
        let o = &mut out[i];
        // The ends of both across their roads.
        let ends = |c: &PlaceCrossing| {
            let r = [-c.dir[1], c.dir[0]];
            [-1.0, 1.0].map(|k| [c.at[0] + r[0] * k * c.half, c.at[1] + r[1] * k * c.half])
        };
        let pts: Vec<[f64; 2]> = ends(o).into_iter().chain(ends(&z)).collect();
        // The mean direction, weighted by how many each is made of.
        let sg = (o.dir[0] * z.dir[0] + o.dir[1] * z.dir[1]).signum();
        let (wo, wz) = (o.merged as f64, z.merged as f64);
        let m = [
            o.dir[0] * wo + sg * z.dir[0] * wz,
            o.dir[1] * wo + sg * z.dir[1] * wz,
        ];
        let l = m[0].hypot(m[1]).max(1e-12);
        let dir = [m[0] / l, m[1] / l];
        let r = [-dir[1], dir[0]];
        let mid = [0.5 * (o.at[0] + z.at[0]), 0.5 * (o.at[1] + z.at[1])];
        let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
        for q in &pts {
            let a = (q[0] - mid[0]) * r[0] + (q[1] - mid[1]) * r[1];
            lo = lo.min(a);
            hi = hi.max(a);
        }
        let c = 0.5 * (lo + hi);
        o.at = [mid[0] + r[0] * c, mid[1] + r[1] * c];
        o.dir = dir;
        o.half = 0.5 * (hi - lo);
        o.side = Half::Both;
        o.merged += z.merged;
        o.edges.extend(z.edges);
    }
    out
}

/// The zebras on places as they are painted (W2c (4), R9): each moved
/// whole onto its place's surface (at least half its length and
/// [`ZEBRA_CLEAR_M`] inside every mouth row of its run – a zebra is never
/// cut off at the seam between strip and place; the strip's own keep off
/// its cut ends, `move_crossings`), twins merged first where OSM put them
/// ([`merge_twin_zebras`]),
/// then each across the whole arm: from its road out to the place's
/// outline on both sides, at most [`ZEBRA_FLARE_M`] past its carriageway
/// and never into a member's carriageway crossing its road, trimmed where the outline
/// is narrower (the whole zebra on the surface). Other kinds pass through.
pub fn settle_zebras(
    g: &RoadGraph,
    js: &JunctionSet,
    cs: Vec<PlaceCrossing>,
    style: &MarkingStyle,
) -> Vec<PlaceCrossing> {
    // Twins first, where OSM put them (each moved on its own could part
    // them); then each single zebra whole onto its place, all across the
    // arm.
    merge_twin_zebras(cs)
        .into_iter()
        .filter_map(|mut c| {
            if c.kind != CrossingKind::Zebra {
                return Some(c);
            }
            if c.merged == 1 {
                let run_len = f64::from(style.crossing_length_m(c.kind));
                into_run(g, &mut c, run_len);
            }
            let len = f64::from(style.crossing_length_m(c.kind) + 2.0 * OVERLAY_MARGIN_M);
            let rec = js.stored_place(c.place)?;
            across_arm(g, rec, &mut c, len).then_some(c)
        })
        .collect()
}

/// A zebra's middle moved along its road into its run, clear of the run's
/// mouth rows.
fn into_run(g: &RoadGraph, c: &mut PlaceCrossing, len: f64) {
    let Some(e) = g.edges.get(c.edge) else {
        return;
    };
    if e.points.len() < 2 {
        return;
    }
    let h = 0.5 * len + ZEBRA_CLEAR_M;
    let (mut lo, mut hi) = (c.run[0], c.run[1]);
    if c.open[0] {
        lo += h;
    }
    if c.open[1] {
        hi -= h;
    }
    let mid = 0.5 * (c.run[0] + c.run[1]);
    let mut s = if lo > hi { mid } else { c.s.clamp(lo, hi) };
    let cum = cumulative_lengths(&e.points);
    let sg = {
        let (_, f) = frame_at(&e.points, &cum, c.s);
        if f[0] * c.dir[0] + f[1] * c.dir[1] < 0.0 {
            -1.0
        } else {
            1.0
        }
    };
    // Its painted rectangle (with the overlay's margin) all on the
    // surface: a mouth row at a slant, a rounded corner – moved on inwards
    // in steps of ZEBRA_STEP_M, at most to the run's middle.
    let whole = |s: f64| {
        let (p, f) = frame_at(&e.points, &cum, s);
        let r = [-f[1], f[0]];
        let l = 0.5 * len + f64::from(OVERLAY_MARGIN_M);
        [-l, l].iter().all(|&t| {
            [-c.half, 0.0, c.half].iter().all(|&u| {
                let q = [p[0] + f[0] * t + r[0] * u, p[1] + f[1] * t + r[1] * u];
                c.surface.height_at(q).is_some()
            })
        })
    };
    let inward = (mid - s).signum();
    while !whole(s) && (mid - s) * inward > ZEBRA_STEP_M {
        s += inward * ZEBRA_STEP_M;
    }
    if !whole(s) {
        // Nowhere whole: where it was put first.
        s = if lo > hi { mid } else { c.s.clamp(lo, hi) };
    }
    if (s - c.s).abs() < 1e-6 {
        return;
    }
    let (p, f) = frame_at(&e.points, &cum, s);
    c.at = p;
    c.dir = [sg * f[0], sg * f[1]];
    c.s = s;
}

/// A zebra across the whole arm, trimmed to the place's surface (see
/// [`settle_zebras`]); false: nothing of it lies on the surface.
fn across_arm(g: &RoadGraph, rec: &StoredPlace, c: &mut PlaceCrossing, len: f64) -> bool {
    let own = c.edges();
    let bands: Vec<Band> = bands_of(rec, g)
        .into_iter()
        .filter(|b| !own.contains(&b.edge))
        .collect();
    let r = [-c.dir[1], c.dir[0]];
    // Only a member crossing its road stops it (the next edge of the same
    // way, or one running alongside, does not).
    let cos = TWIN_ZEBRA_DEG.to_radians().cos();
    // Twins reach across both roads already; a single zebra flares.
    let cap = if c.merged > 1 {
        c.half
    } else {
        c.half + ZEBRA_FLARE_M
    };
    // On the surface and off a crossing member at `u` across: on every
    // row of its length (`rows`), or on its middle row only.
    let on_rows = |u: f64, rows: &[f64]| {
        rows.iter().all(|&t| {
            let q = [
                c.at[0] + c.dir[0] * t + r[0] * u,
                c.at[1] + c.dir[1] * t + r[1] * u,
            ];
            c.surface.height_at(q).is_some() && !bands.iter().any(|b| b.crosses(g, q, c.dir, cos))
        })
    };
    let all = [-0.5 * len, 0.0, 0.5 * len];
    let reach = |sign: f64, rows: &[f64], cap: f64| {
        let mut d = 0.0;
        let step = 0.1;
        while d + step <= cap + 1e-9 && on_rows(sign * (d + step), rows) {
            d += step;
        }
        if cap - d < step && cap > d && on_rows(sign * cap, rows) {
            d = cap;
        }
        d
    };
    if !on_rows(0.0, &[0.0]) {
        return false;
    }
    // Each side: as far as the whole zebra lies on the surface (flaring
    // up to `cap`), but at least across its own carriageway where its
    // middle row is on the surface (a corner past a slanting mouth row or
    // a narrowing outline is then left out, as before, rather than the
    // zebra cut down to a strip).
    let own = c.half;
    let side = |sign: f64| reach(sign, &all, cap).max(reach(sign, &[0.0], own));
    let (lo, hi) = (-side(-1.0), side(1.0));
    if hi - lo < ZEBRA_MIN_M {
        return false;
    }
    let m = 0.5 * (lo + hi);
    c.at = [c.at[0] + r[0] * m, c.at[1] + r[1] * m];
    c.half = 0.5 * (hi - lo);
    true
}

/// Asphalt, cobbles or paving: a surface that was laid.
pub fn paved(s: RoadSurface) -> bool {
    matches!(
        s,
        RoadSurface::Asphalt | RoadSurface::WornAsphalt | RoadSurface::Paving
    )
}

/// The main member of a place: a paved one before an unpaved one, then the
/// biggest road ([`Rank`]) – never by an edge's number, which differs from
/// one loading of the world to the next (R3, v-next: a tarmac junction
/// read as gravel because a track had the lower number).
fn main_member(rec: &StoredPlace, g: &RoadGraph, looks: &[ArmLook]) -> usize {
    (0..rec.members.len())
        .min_by_key(|&i| {
            let e = rec.members[i].edge as usize;
            (
                looks.get(i).is_none_or(|l| !paved(l.surface)),
                (e < g.edges.len()).then(|| Rank::strip(g, e)),
            )
        })
        .unwrap_or(0)
}

/// The ground of a junction surface or place between a paved road and an
/// unpaved one (R3, v-next): the paved road's carriageway stays whole and
/// the gravel begins at its edge, as it does on the ground – not at the
/// junction's mouth, metres out on the track.
pub(crate) struct Materials {
    /// Per road: paved.
    paved: Vec<bool>,
    /// Its half width (m).
    half: Vec<f64>,
    /// The paved roads' carriageways, a loop per piece of centre line and
    /// per bend.
    quads: Vec<[DVec2; 4]>,
}

/// A corner between a paved and an unpaved road is the unpaved one's up to
/// this much farther from it (m).
const SOFT_REACH_M: f64 = 1.0;
/// Where that line runs over a triangle, it follows it in steps of this (m).
const SOFT_STEP_M: f64 = 1.0;

impl Materials {
    /// Of roads (paved, half width, centre line); `None` where all are
    /// paved or none is.
    pub(crate) fn new(roads: &[(bool, f64, Vec<[f64; 2]>)]) -> Option<Self> {
        if roads.iter().all(|r| r.0) || !roads.iter().any(|r| r.0) {
            return None;
        }
        let mut quads: Vec<[DVec2; 4]> = Vec::new();
        // The ground a road turns over at `p`, from direction `d` to `e`.
        let turn = |p: DVec2, d: DVec2, e: DVec2, half: f64| -> Option<[DVec2; 4]> {
            let (cos, sin) = (d.dot(e), d.perp_dot(e));
            if cos < 0.1 || sin.abs() < 1e-4 {
                return None;
            }
            // The outer side: the edges go on until they meet.
            let r = |d: DVec2| DVec2::new(-d.y, d.x) * half * -sin.signum();
            let (a, b) = (r(d), r(e));
            Some([p, p + a, p + (a + b) / (1.0 + cos), p + b])
        };
        // The paved roads' ends: (point, direction out of the road, half).
        let mut ends: Vec<(DVec2, DVec2, f64)> = Vec::new();
        for (_, half, line) in roads.iter().filter(|r| r.0) {
            let mut before: Option<DVec2> = None;
            let mut last = None;
            for w in line.windows(2) {
                let (a, b) = (DVec2::from(w[0]), DVec2::from(w[1]));
                let d = (b - a).normalize_or_zero();
                if d == DVec2::ZERO {
                    continue;
                }
                let r = DVec2::new(-d.y, d.x) * *half;
                quads.push([a - r, a + r, b + r, b - r]);
                match before {
                    Some(e) => quads.extend(turn(a, e, d, *half)),
                    None => ends.push((a, -d, *half)),
                }
                before = Some(d);
                last = Some((b, d, *half));
            }
            ends.extend(last);
        }
        // Two of them that are one road through the junction.
        for (i, &(p, d, h)) in ends.iter().enumerate() {
            for &(q, e, k) in &ends[i + 1..] {
                if p.distance(q) < 0.05 {
                    quads.extend(turn(p, d, -e, h.min(k)));
                }
            }
        }
        for q in &mut quads {
            if (q[1] - q[0]).perp_dot(q[2] - q[0]) > 0.0 {
                q.reverse();
            }
        }
        Some(Self {
            paved: roads.iter().map(|r| r.0).collect(),
            half: roads.iter().map(|r| r.1).collect(),
            quads,
        })
    }

    /// The parts of triangle `t`, each with the road of `frame` whose
    /// surface it has.
    pub(crate) fn parts(&self, frame: &WearFrame, t: [[f64; 2]; 3]) -> Vec<(Vec<DVec2>, usize)> {
        let mut t = t.map(DVec2::from);
        if (t[1] - t[0]).perp_dot(t[2] - t[0]) > 0.0 {
            t.swap(1, 2);
        }
        let mid = |p: &[DVec2]| -> [f64; 2] { (p.iter().sum::<DVec2>() / p.len() as f64).into() };
        let on = |paved: bool, c: [f64; 2]| {
            frame
                .nearest_of(c, |i| self.paved.get(i) == Some(&paved))
                .unwrap_or(0)
        };
        // From the road's edge (negative: on it).
        let edge =
            |i: usize, c: [f64; 2]| frame.off(i, c) - self.half.get(i).copied().unwrap_or(0.0);
        // Negative where the ground off the paved roads is theirs still.
        let soft = |c: DVec2| {
            let c = c.into();
            edge(on(true, c), c).max(0.0) + SOFT_REACH_M - edge(on(false, c), c).max(0.0)
        };
        // Far from every unpaved road: whole.
        let (c, r) = {
            let c = mid(&t);
            let r = t.iter().map(|q| q.distance(c.into())).fold(0.0, f64::max);
            (c, r)
        };
        if edge(on(false, c), c) > edge(on(true, c), c) + SOFT_REACH_M + 2.0 * r {
            return vec![(t.to_vec(), on(true, c))];
        }
        let mut out = Vec::new();
        let mut rest = vec![t.to_vec()];
        for q in &self.quads {
            let mut next = Vec::with_capacity(rest.len() + 2);
            for p in rest {
                if let Some(i) = crate::one_surface::minus(p, q, &mut next) {
                    let c = mid(&i);
                    out.push((i, on(true, c)));
                }
            }
            rest = next;
        }
        // The rest along the line between the two, not by whole triangles
        // (teeth of tarmac in the gravel).
        for p in rest {
            let mut gravel = Vec::new();
            along_line(p, &soft, &mut |p, hard| {
                if hard {
                    let c = mid(&p);
                    out.push((p, on(true, c)));
                } else {
                    gravel.push(p);
                }
            });
            // Two unpaved roads: halfway between their edges, a line too.
            for p in gravel {
                let i = on(false, mid(&p));
                let j = p.iter().map(|&q| on(false, q.into())).find(|&j| j != i);
                let Some(j) = j else {
                    out.push((p, i));
                    continue;
                };
                let f = |q: DVec2| frame.off(j, q.into()) - frame.off(i, q.into());
                along_line(p, &f, &mut |p, other| {
                    out.push((p, if other { j } else { i }));
                });
            }
        }
        out
    }
}

/// Cuts the convex `p` along the line where `f` is 0 (it changes by at most
/// 2 a metre), in steps of [`SOFT_STEP_M`]; whole where the line does not
/// cross it. `out`: the pieces, each with whether `f` is negative there.
fn along_line(p: Vec<DVec2>, f: &dyn Fn(DVec2) -> f64, out: &mut dyn FnMut(Vec<DVec2>, bool)) {
    let v: Vec<f64> = p.iter().map(|&q| f(q)).collect();
    let (mut long, mut ab) = (0.0f64, (p[0], p[0]));
    for (i, a) in p.iter().enumerate() {
        for b in &p[i + 1..] {
            if a.distance(*b) > long {
                (long, ab) = (a.distance(*b), (*a, *b));
            }
        }
    }
    let hard = v[0] < 0.0;
    if v.iter().all(|v| (*v < 0.0) == hard)
        && (long <= SOFT_STEP_M || v.iter().all(|v| v.abs() > 2.0 * long))
    {
        return out(p, hard);
    }
    if long > SOFT_STEP_M {
        let (m, d) = (0.5 * (ab.0 + ab.1), ab.1 - ab.0);
        let (a, b) = crate::one_surface::split(&p, m, m + DVec2::new(-d.y, d.x));
        let mut parts = Vec::new();
        for q in [a, b] {
            if q.len() >= 3 {
                along_line(q, f, &mut |q, h| parts.push((q, h)));
            }
        }
        if let Some(h) = parts.first().map(|x| x.1)
            && parts.iter().all(|x| x.1 == h)
        {
            return out(p, h);
        }
        for (q, h) in parts {
            out(q, h);
        }
        return;
    }
    for hard in [false, true] {
        let s = if hard { -1.0 } else { 1.0 };
        let (q, _) = crate::one_surface::where_not_negative(&p, |q| s * f(q));
        if q.len() >= 3 && crate::one_surface::width(&q) > 0.003 {
            out(q, hard);
        }
    }
}

/// A place's surface (spec 4.8.10 W2c (2b-4)): the drawn triangles at
/// their heights, in the main member's layer and colour, uv in its frame
/// (across, along), no lines (the members' lines are overlays). Where a
/// paved and an unpaved road meet, each part of it has its own road's
/// surface ([`Materials`]).
pub fn place_mesh(m: &mut MeshArrays, g: &RoadGraph, d: &PlaceDraw<'_>, ctx: &RoadContext<'_>) {
    let main = main_member(d.rec, g, &d.looks);
    let Some(look) = d.looks.get(main) else {
        return;
    };
    let mb = &d.rec.members[main];
    let e = &g.edges[mb.edge as usize];
    if e.points.len() < 2 {
        return;
    }
    let cum = cumulative_lengths(&e.points);
    let sm = 0.5 * f64::from(mb.s0 + mb.s1);
    let (c, f) = frame_at(&e.points, &cum, sm);
    let (r, rho) = if look.reversed {
        ([f[1], -f[0]], -1.0)
    } else {
        ([-f[1], f[0]], 1.0)
    };
    let v0 = if look.reversed {
        strip_along(e, e.length_m()) - strip_along(e, sm)
    } else {
        strip_along(e, sm)
    };
    let lift = crate::ROAD_SURFACE_LIFT_M;
    // The wear (grass between a track's ruts, ruts, tyre tracks) follows
    // the centre line of the member nearest each triangle and fades where
    // two roads come together (spec 4.6 *Wear on junction surfaces*,
    // `ocw_world::junction::wear`); the frame at the main member's middle
    // ran straight on across the whole place. Without members (no frame):
    // that plane frame.
    let reversed: Vec<bool> = d.looks.iter().map(|l| l.reversed).collect();
    let frame = d.rec.wear_frame(g, &reversed);
    // The members the frame has a line for, in its order.
    let lined: Vec<usize> = (0..d.rec.members.len())
        .filter(|&i| {
            g.edges
                .get(d.rec.members[i].edge as usize)
                .is_some_and(|e| e.points.len() >= 2)
        })
        .collect();
    let roads: Vec<(bool, f64, Vec<[f64; 2]>)> = lined
        .iter()
        .map(|&i| {
            let mb = &d.rec.members[i];
            let e = &g.edges[mb.edge as usize];
            let hard = d.looks.get(i).is_some_and(|l| paved(l.surface));
            (
                hard,
                0.5 * e.width_m,
                run_line(e, f64::from(mb.s0), f64::from(mb.s1)),
            )
        })
        .collect();
    let materials = Materials::new(&roads);
    // The look of the main member's surface, or of member `who`'s.
    let looks: Vec<(f32, [f32; 3], [f32; 2])> = (0..d.rec.members.len())
        .map(|i| {
            let k = d.looks.get(i).unwrap_or(look);
            let e = g.edges.get(d.rec.members[i].edge as usize);
            let layer = k.surface.code();
            let c = crate::package::road_colour(k.class, k.surface);
            let code = MarkCode::of(&k.dress, k.class, k.surface, &k.condition);
            (
                e.map_or(0.0, |e| (0.5 * e.width_m) as f32),
                ctx.colour(layer, [c[0], c[1], c[2]]),
                [
                    code_b(layer, Kind::Surface, code.plain_extra_code()),
                    // No lines, the road's damage seed.
                    (code.lines_code() & !((1 << 12) - 1)) as f32,
                ],
            )
        })
        .collect();
    let xz = |i: u32| {
        let v = d.surface.vertices[i as usize];
        [v[0], v[2]]
    };
    let put = |m: &mut MeshArrays, v: [f64; 3], arm: Option<usize>, who: usize| -> u32 {
        let q = [v[0], v[2]];
        let (uv, w) = match arm {
            Some(a) => (frame.uv(a, q), frame.weight_in(a, q) as f32),
            None => {
                let q = [q[0] - c[0], q[1] - c[1]];
                let u = q[0] * r[0] + q[1] * r[1];
                ([u, v0 + rho * (q[0] * f[0] + q[1] * f[1])], 1.0)
            }
        };
        let (half, far, b) = looks[who];
        let k = m.positions.len() as u32;
        vertex(
            m,
            Vec3::new(v[0] as f32, v[1] as f32 + lift, v[2] as f32),
            far,
            half,
            [uv[0] as f32, uv[1] as f32],
            [b[0] - crate::road_mesh::WEAR_FADE_CODE * (1.0 - w), b[1]],
        );
        k
    };
    // Triangle `v` where the frame of road `arm` stretches its texture: laid
    // down in its own plane (spec 4.6 *Texture in bends*); whether it was.
    let laid = |m: &mut MeshArrays, v: [[f64; 3]; 3], arm: usize, who: usize| -> bool {
        let q = v.map(|v| [v[0], v[2]]);
        let p = v.map(|v| Vec3::new(v[0] as f32, v[1] as f32 + lift, v[2] as f32));
        let Some(uv) = laid_anew(&frame, arm, middle(q), q, p) else {
            return false;
        };
        let (half, far, b) = looks[who];
        let from = m.positions.len() as u32;
        for k in 0..3 {
            let w = frame.weight_in(arm, q[k]) as f32;
            let fade = crate::road_mesh::WEAR_FADE_CODE * (1.0 - w);
            vertex(m, p[k], far, half, uv[k], [b[0] - fade, b[1]]);
        }
        push_up(m, [from, from + 1, from + 2]);
        true
    };
    let mut made: std::collections::HashMap<(u32, usize, usize), u32> =
        std::collections::HashMap::new();
    for t in &d.surface.triangles {
        let v = t.map(|i| d.surface.vertices[i as usize]);
        let corners = t.map(xz);
        let mut whole = |m: &mut MeshArrays, arm: Option<usize>, who: usize| {
            if arm.is_some_and(|a| laid(m, v, a, who)) {
                return;
            }
            let tri = t.map(|i| {
                *made
                    .entry((i, arm.unwrap_or(usize::MAX), who))
                    .or_insert_with(|| put(m, d.surface.vertices[i as usize], arm, who))
            });
            push_up(m, tri);
        };
        let Some(ms) = materials.as_ref().filter(|_| !frame.is_empty()) else {
            let arm = (!frame.is_empty()).then(|| frame.nearest(middle(corners)));
            whole(m, arm, main);
            continue;
        };
        let parts = ms.parts(&frame, corners);
        // A paved part has the main road's surface, an unpaved one its own
        // road's.
        let who = |arm: usize| {
            if roads[arm].0 { main } else { lined[arm] }
        };
        if let [(p, arm)] = &parts[..]
            && p.len() == 3
        {
            whole(m, Some(*arm), who(*arm));
            continue;
        }
        for (p, arm) in parts {
            let p: Vec<[f64; 3]> = p
                .iter()
                .map(|q| [q.x, plane_at(&v, [q.x, q.y]), q.y])
                .collect();
            // Each corner once, where a triangle takes it.
            let mut ix: Vec<Option<u32>> = vec![None; p.len()];
            for k in 1..p.len().max(2) - 1 {
                let t = [0, k, k + 1];
                if laid(m, t.map(|i| p[i]), arm, who(arm)) {
                    continue;
                }
                let t = t.map(|i| *ix[i].get_or_insert_with(|| put(m, p[i], Some(arm), who(arm))));
                push_up(m, t);
            }
        }
    }
}

/// The middle of a triangle's corners.
fn middle(t: [[f64; 2]; 3]) -> [f64; 2] {
    [0, 1].map(|k| (t[0][k] + t[1][k] + t[2][k]) / 3.0)
}

/// The height of the plane through `t` at `p` (x, z).
pub(crate) fn plane_at(t: &[[f64; 3]; 3], p: [f64; 2]) -> f64 {
    let [a, b, c] = t.map(|q| DVec2::new(q[0], q[2]));
    let p = DVec2::from(p);
    let d = (b - a).perp_dot(c - a);
    if d.abs() < 1e-12 {
        return t[0][1];
    }
    let w1 = (p - a).perp_dot(c - a) / d;
    let w2 = (b - a).perp_dot(p - a) / d;
    (1.0 - w1 - w2) * t[0][1] + w1 * t[1][1] + w2 * t[2][1]
}

/// Edge `e`'s centre line from `s0` to `s1` (m).
fn run_line(e: &Edge, s0: f64, s1: f64) -> Vec<[f64; 2]> {
    let cum = cumulative_lengths(&e.points);
    let mut out = vec![frame_at(&e.points, &cum, s0).0];
    out.extend(
        e.points
            .iter()
            .zip(&cum)
            .filter(|(_, c)| **c > s0 + 1e-6 && **c < s1 - 1e-6)
            .map(|(q, _)| *q),
    );
    out.push(frame_at(&e.points, &cum, s1).0);
    out
}

/// The ring's points' indices into the drawn surface's vertices (the
/// record's points keep their order there: outer rings, holes, inner).
fn ring_starts(rec: &StoredPlace) -> (Vec<usize>, Vec<usize>) {
    let mut at = 0;
    let outer = rec
        .outer
        .iter()
        .map(|r| {
            let s = at;
            at += r.pts.len();
            s
        })
        .collect();
    let holes = rec
        .holes
        .iter()
        .map(|r| {
            let s = at;
            at += r.pts.len();
            s
        })
        .collect();
    (outer, holes)
}

/// The sidewalk width and kerb height (m) of a piece by its tag: an edge's
/// side its own (no kerb without a sidewalk), a kerbed island its kerb and
/// top; `None`: a fillet (between its neighbours) or a mouth.
fn piece_kerb(rec: &StoredPlace, tag: PieceTag) -> Option<(f32, f32)> {
    match tag {
        PieceTag::Side(n) => rec.sides.get(usize::from(n)).map(|s| {
            // None while sidewalks are off (spec 4.8.10 W2d).
            let w = ocw_world::road_dress::sidewalk_used(s.sidewalk_m);
            if w > 0.0 {
                (w, ocw_world::road_dress::kerb_used(s.kerb_m))
            } else {
                (0.0, 0.0)
            }
        }),
        PieceTag::Island => Some((ISLAND_TOP_M, ISLAND_KERB_M)),
        PieceTag::Painted => Some((0.0, 0.0)),
        PieceTag::Fillet | PieceTag::Mouth(_) => None,
    }
}

/// The sidewalk width and kerb height (m) the strip of mouth `mouth`
/// draws at its corner `q` (package metres): the side of the member edge
/// whose carriageway edge passes there, as the strip's dress has it.
fn mouth_kerb(g: &RoadGraph, d: &PlaceDraw<'_>, mouth: usize, q: [f64; 2]) -> Option<(f32, f32)> {
    let mo = d.rec.mouths.get(mouth)?;
    let mut best: Option<(f64, usize, f64)> = None;
    for &e in &mo.edges {
        let Some(k) = d.rec.members.iter().position(|mb| mb.edge == e) else {
            continue;
        };
        let Some(ed) = g.edges.get(e as usize) else {
            continue;
        };
        if ed.points.len() < 2 {
            continue;
        }
        let (_, off) = station(ed, &cumulative_lengths(&ed.points), q);
        let err = (off.abs() - 0.5 * ed.width_m).abs();
        if best.is_none_or(|b| err < b.0) {
            best = Some((err, k, off));
        }
    }
    let (_, k, off) = best?;
    let look = d.looks.get(k)?;
    // `off` is + to the edge's right; the strip's sides [left, right] are
    // seen along its own points.
    let si = usize::from((off > 0.0) != look.reversed);
    let w = look.dress.sidewalk(si);
    Some(if w > 0.0 {
        (w, ocw_world::road_dress::kerb_used(look.dress.kerb_m))
    } else {
        (0.0, 0.0)
    })
}

/// The dress along a place's outline (spec 4.8.10 W2c (2b-4), (3)): between
/// its mouth rows each outer ring's pieces with their kerbs, sidewalks and
/// verges, and round every kerbed island its kerb with a paved top and
/// the verge into the island. The kerb is one line along the outline (R7
/// *kerbs run through*): an edge's side as its tags say, round a fillet at
/// the height of the kerbed side it turns from, on along a kerbless side
/// for [`KERB_DROP_M`] lowering to the road; at each mouth corner it meets
/// the joining strip's own kerb – going on into it, or lowered to the road
/// there where the strip has none.
pub fn place_outline(m: &mut MeshArrays, g: &RoadGraph, d: &PlaceDraw<'_>, ctx: &RoadContext<'_>) {
    let main = main_member(d.rec, g, &d.looks);
    let Some(look) = d.looks.get(main) else {
        return;
    };
    let half = (0.5 * g.edges[d.rec.members[main].edge as usize].width_m) as f32;
    let strip = RoadStrip {
        class: look.class,
        width_m: 2.0 * half,
        points: Vec::new(),
        surface: look.surface,
        dress: look.dress.clone(),
        lit: ocw_world::RoadLit::Unknown,
        condition: look.condition,
    };
    let dress_look = DressLook::of(&strip, ctx);
    let (outer, holes) = ring_starts(d.rec);
    let corner = |mouth: usize, q: [f64; 2]| mouth_kerb(g, d, mouth, q);
    for (ring, start) in d.rec.outer.iter().zip(outer) {
        let kerbs = ring_kerbs(d.rec, ring, &corner);
        ring_dress(m, d, ring, start, false, half, &kerbs, &dress_look, ctx);
    }
    for (ring, start) in d.rec.holes.iter().zip(holes) {
        let kerbs = ring_kerbs(d.rec, ring, &corner);
        ring_dress(m, d, ring, start, true, half, &kerbs, &dress_look, ctx);
    }
}

/// A kerb value is a kerb (not flat).
fn kerbed(v: (f32, f32)) -> bool {
    v.0 > 0.0 || v.1 > 0.0
}

fn smoothstep(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// The runs of a ring's pieces between its mouth rows: (first piece,
/// piece count); the whole ring when it has none.
fn ring_runs(ring: &PlaceRing) -> Vec<(usize, usize)> {
    let n = ring.pts.len();
    let is_mouth = |k: usize| matches!(ring.tags[k % n], PieceTag::Mouth(_));
    let mut runs: Vec<(usize, usize)> = Vec::new();
    match (0..n).find(|&k| is_mouth(k)) {
        None => runs.push((0, n)),
        Some(m0) => {
            let mut k = m0 + 1;
            let end = m0 + n;
            while k <= end {
                if is_mouth(k) {
                    k += 1;
                    continue;
                }
                let s = k;
                while k < end + 1 && !is_mouth(k) {
                    k += 1;
                }
                runs.push((s, k - s));
            }
        }
    }
    runs
}

/// A fillet stretch's kerb: (sidewalk, kerb) at its start and end, and
/// the ring distance (m) of its start and end.
type FilletKerb = ((f32, f32), (f32, f32), f32, f32);

/// A point of the kerb along a run of a ring: on the run's piece `piece`
/// (0 = the run's first) at fraction `t`, with its sidewalk width and kerb
/// height (m).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct KerbAt {
    pub piece: usize,
    pub t: f32,
    pub kerb: (f32, f32),
}

/// Pieces near a change of the kerb are cut this long at most (m).
const KERB_STEP_M: f32 = 0.5;

/// The kerb along each run of `ring` ([`ring_runs`]), R7: a side has its
/// own kerb along it; (2) a stretch of fillets takes the kerb of the
/// kerbed side it turns from (or of the joining strip at a run's end;
/// between two kerbed ones from one to the other); (1) where two pieces
/// meet, a kerbed one's (the kerb runs to its piece's end); (3) a kerbless
/// stretch gets the kerb running on into it for [`KERB_DROP_M`], lowering
/// to the road; (4) at a mouth corner the kerb blends over [`KERB_DROP_M`]
/// into the joining strip's (`corner`): it goes on into the strip's kerb,
/// or comes down to the road at the corner where the strip has none. The
/// pieces within [`KERB_DROP_M`] of such a change are cut every
/// [`KERB_STEP_M`], so the kerb comes down over that length (not over a
/// whole side).
pub(crate) fn ring_kerbs(
    rec: &StoredPlace,
    ring: &PlaceRing,
    corner: &dyn Fn(usize, [f64; 2]) -> Option<(f32, f32)>,
) -> Vec<Vec<KerbAt>> {
    let n = ring.pts.len();
    if n < 3 || ring.tags.len() != n {
        return Vec::new();
    }
    let mut out = Vec::new();
    for (first, count) in ring_runs(ring) {
        let closed = count == n;
        let pn = count + 1;
        let pt = |j: usize| rec.at(ring.pts[(first + j) % n]);
        let mut along = vec![0.0f32; pn];
        for j in 1..pn {
            let (a, b) = (pt(j - 1), pt(j));
            along[j] = along[j - 1] + ((b[0] - a[0]).powi(2) + (b[1] - a[1]).powi(2)).sqrt() as f32;
        }
        let total = along[pn - 1];
        let piece: Vec<Option<(f32, f32)>> = (0..count)
            .map(|j| piece_kerb(rec, ring.tags[(first + j) % n]))
            .collect();
        // The joining strips' kerbs at the mouth corners.
        let mouth_at = |p: usize| match ring.tags[p % n] {
            PieceTag::Mouth(m) => Some(usize::from(m)),
            _ => None,
        };
        let (c0, c1) = if closed {
            (None, None)
        } else {
            (
                mouth_at(first + n - 1).and_then(|m| corner(m, pt(0))),
                mouth_at(first + count).and_then(|m| corner(m, pt(count))),
            )
        };
        // (2) The fillets: each stretch of them between the sides (or
        // the joining strips at the run's ends) beside it takes the
        // kerbed one's kerb all along (both kerbed: from one to the
        // other; neither: none).
        let mut fillet: Vec<Option<FilletKerb>> = vec![None; count];
        let mut j = 0;
        while j < count {
            if piece[j].is_some() {
                j += 1;
                continue;
            }
            let a = j;
            while j < count && piece[j].is_none() {
                j += 1;
            }
            let l = if a > 0 { piece[a - 1] } else { c0 }.unwrap_or_default();
            let r = if j < count { piece[j] } else { c1 }.unwrap_or_default();
            let (l, r) = match (kerbed(l), kerbed(r)) {
                (true, true) => (l, r),
                (true, false) => (l, l),
                (false, true) => (r, r),
                (false, false) => ((0.0, 0.0), (0.0, 0.0)),
            };
            for f in &mut fillet[a..j] {
                *f = Some((l, r, along[a], along[j]));
            }
        }
        // The kerb inside piece j at fraction t: a side's own, a fillet's
        // from its stretch.
        let inside = |j: usize, t: f32| -> (f32, f32) {
            match (piece[j], fillet[j]) {
                (Some(x), _) => x,
                (None, Some((l, r, s0, s1))) => {
                    let s = along[j] + (along[j + 1] - along[j]) * t;
                    let u = ((s - s0) / (s1 - s0).max(1e-6)).clamp(0.0, 1.0);
                    (l.0 + (r.0 - l.0) * u, l.1 + (r.1 - l.1) * u)
                }
                (None, None) => (0.0, 0.0),
            }
        };
        // (1) The points: where two pieces meet, a kerbed one's (both: the
        // mean width, the higher kerb) – the kerb runs to its piece's end.
        let v: Vec<(f32, f32)> = (0..pn)
            .map(|j| {
                let a = if j > 0 {
                    Some(inside(j - 1, 1.0))
                } else if closed {
                    Some(inside(count - 1, 1.0))
                } else {
                    None
                };
                let b = if j < count {
                    Some(inside(j, 0.0))
                } else if closed {
                    Some(inside(0, 0.0))
                } else {
                    None
                };
                match (a, b) {
                    (Some(x), Some(y)) if kerbed(x) && kerbed(y) => {
                        (0.5 * (x.0 + y.0), x.1.max(y.1))
                    }
                    (Some(x), Some(y)) => {
                        if kerbed(x) {
                            x
                        } else {
                            y
                        }
                    }
                    (x, y) => x.or(y).unwrap_or_default(),
                }
            })
            .collect();
        let base = |j: usize, t: f32| -> (f32, f32) {
            if j >= count || t <= 0.0 {
                v[j.min(count)]
            } else {
                inside(j, t)
            }
        };
        // Where the kerb changes: from a kerbed point onto a kerbless
        // piece, and the mouth corners whose strip's kerb differs.
        let differs =
            |a: (f32, f32), b: (f32, f32)| (a.0 - b.0).abs() > 1e-3 || (a.1 - b.1).abs() > 1e-3;
        let mut events: Vec<f32> = Vec::new();
        for j in 0..count {
            if kerbed(v[j]) != kerbed(base(j, 0.5)) {
                events.push(along[j]);
            }
            if kerbed(v[j + 1]) != kerbed(base(j, 0.5)) {
                events.push(along[j + 1]);
            }
        }
        if c0.is_some_and(|c| differs(c, v[0])) {
            events.push(0.0);
        }
        if c1.is_some_and(|c| differs(c, v[count])) {
            events.push(total);
        }
        // The samples: every point, and the pieces near a change cut.
        let mut samples: Vec<(usize, f32, f32)> = Vec::new(); // piece, t, along
        for j in 0..count {
            let (s0, s1) = (along[j], along[j + 1]);
            let near = events
                .iter()
                .any(|&e| s1 >= e - KERB_DROP_M && s0 <= e + KERB_DROP_M);
            let cuts = if near {
                ((s1 - s0) / KERB_STEP_M).ceil().max(1.0) as usize
            } else {
                1
            };
            for i in 0..cuts {
                let t = i as f32 / cuts as f32;
                samples.push((j, t, s0 + (s1 - s0) * t));
            }
        }
        samples.push((count, 0.0, total));
        let mut k: Vec<(f32, f32)> = samples.iter().map(|&(j, t, _)| base(j, t)).collect();
        // (3) – the nearest kerbed sample before and after each kerbless
        // one.
        let base_k = k.clone();
        let mut near: Vec<Option<(f32, (f32, f32))>> = vec![None; samples.len()];
        for order in [false, true] {
            let mut last: Option<(f32, (f32, f32))> = None;
            let ids: Vec<usize> = if order {
                (0..samples.len()).rev().collect()
            } else {
                (0..samples.len()).collect()
            };
            for i in ids {
                if kerbed(base_k[i]) {
                    last = Some((samples[i].2, base_k[i]));
                    continue;
                }
                if let Some((at, x)) = last {
                    let dist = (samples[i].2 - at).abs();
                    if near[i].is_none_or(|nb| dist < nb.0) {
                        near[i] = Some((dist, x));
                    }
                }
            }
        }
        for (i, nb) in near.into_iter().enumerate() {
            if let Some((dist, x)) = nb
                && dist < KERB_DROP_M
            {
                let f = 1.0 - smoothstep(dist / KERB_DROP_M);
                k[i] = (x.0 * f, x.1 * f);
            }
        }
        // (4)
        for (i, s) in samples.iter().enumerate() {
            let mut x = k[i];
            for (c, dist) in [(c0, s.2), (c1, total - s.2)] {
                if let Some(c) = c {
                    let t = smoothstep(dist / KERB_DROP_M);
                    x = (c.0 + (x.0 - c.0) * t, c.1 + (x.1 - c.1) * t);
                }
            }
            k[i] = x;
        }
        out.push(
            samples
                .iter()
                .zip(k)
                .map(|(s, kerb)| KerbAt {
                    piece: s.0,
                    t: s.1,
                    kerb,
                })
                .collect(),
        );
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn ring_dress(
    m: &mut MeshArrays,
    d: &PlaceDraw<'_>,
    ring: &PlaceRing,
    start: usize,
    hole: bool,
    half: f32,
    run_kerbs: &[Vec<KerbAt>],
    look: &DressLook,
    ctx: &RoadContext<'_>,
) {
    let n = ring.pts.len();
    if n < 3 || ring.tags.len() != n {
        return;
    }
    let lift = crate::ROAD_SURFACE_LIFT_M;
    let at = |k: usize| -> Vec3 {
        let v = d.surface.vertices[start + k % n];
        Vec3::new(v[0] as f32, v[1] as f32 + lift, v[2] as f32)
    };
    // The runs of pieces between mouth rows (pieces k → k + 1).
    let runs = ring_runs(ring);
    let area: f64 = (0..n)
        .map(|k| {
            let (p, q) = (ring.pts[k], ring.pts[(k + 1) % n]);
            f64::from(p[0]) * f64::from(q[1]) - f64::from(q[0]) * f64::from(p[1])
        })
        .sum();
    // Out of the carriageway: the outer ring's outside, a hole's inside.
    // A counter-clockwise ring (x, z) has its inside on its left (the 3D
    // right, −z × y).
    let ccw = area > 0.0;
    let out_left = if hole { !ccw } else { ccw };
    let side = if out_left { -1.0 } else { 1.0 };
    for ((first, count), kerbs) in runs.into_iter().zip(run_kerbs) {
        let closed = count == n;
        // The edge at each kerb point (between the ring's points, along
        // the surface's boundary).
        let edge: Vec<Vec3> = kerbs
            .iter()
            .map(|x| at(first + x.piece).lerp(at(first + x.piece + 1), x.t))
            .collect();
        let pn = edge.len();
        if pn < 2 {
            continue;
        }
        let horiz = |a: Vec3, b: Vec3| (b - a).with_y(0.0).normalize_or_zero();
        let normal = |dd: Vec3| {
            if out_left {
                Vec3::new(dd.z, 0.0, -dd.x)
            } else {
                Vec3::new(-dd.z, 0.0, dd.x)
            }
        };
        let out: Vec<Vec3> = (0..pn)
            .map(|j| {
                let prev = if j > 0 {
                    Some(edge[j - 1])
                } else if closed {
                    Some(edge[pn - 2])
                } else {
                    None
                };
                let next = if j + 1 < pn {
                    Some(edge[j + 1])
                } else if closed {
                    Some(edge[1])
                } else {
                    None
                };
                let d0 = prev.map_or(Vec3::ZERO, |p| horiz(p, edge[j]));
                let d1 = next.map_or(Vec3::ZERO, |q| horiz(edge[j], q));
                normal((d0 + d1).normalize_or_zero())
            })
            .collect();
        let mut along = vec![0.0f32; pn];
        for j in 1..pn {
            along[j] = along[j - 1] + (edge[j] - edge[j - 1]).length();
        }
        // Per point: the kerb along the outline ([`ring_kerbs`]).
        // On a bridge deck no verge, skirt or sidewalk into the air: the
        // deck has its own sides (a place over a bridge, 2026-12-21).
        let decks: Vec<bool> = edge
            .iter()
            .map(|t| (ctx.deck)([t.x, t.y - lift, t.z]))
            .collect();
        let kerbs: Vec<(f32, f32)> = kerbs
            .iter()
            .zip(&decks)
            .map(|(x, &d)| if d { (0.0, 0.0) } else { x.kerb })
            .collect();
        let sidewalk = kerbs.iter().any(|k| k.0 > 0.0);
        let narrow = vec![0.0f32; pn];
        side_dress(
            m,
            &SideDress {
                side,
                half,
                sidewalk,
                edge: &edge,
                out: &out,
                along: &along,
                kerbs: &kerbs,
                decks: &decks,
                narrow: &narrow,
                corner: true,
            },
            look,
            ctx,
        );
    }
}

/// A place's painted islands: hatched, with a solid edge line (as a
/// junction surface's, `junction_mesh::painted_islands`).
pub fn place_painted(m: &mut MeshArrays, d: &PlaceDraw<'_>, ctx: &RoadContext<'_>) {
    if d.rec.painted.is_empty() {
        return;
    }
    let lift = crate::ROAD_SURFACE_LIFT_M + OVERLAY_LIFT_M;
    let colour = ctx.style.line_colour;
    let c = d.rec.centre;
    let at = |q: [f64; 2]| {
        d.surface
            .height_at(q)
            .map(|h| Vec3::new(q[0] as f32, h as f32 + lift, q[1] as f32))
    };
    for t in ocw_world::junction::place::painted_triangles(d.rec) {
        let Some(ps) = t.iter().map(|&q| at(q)).collect::<Option<Vec<Vec3>>>() else {
            continue;
        };
        let base = m.positions.len() as u32;
        for (q, p) in t.iter().zip(ps) {
            vertex(
                m,
                p,
                colour,
                1.0,
                [(q[0] - c[0]) as f32, (q[1] - c[1]) as f32],
                [code_b(0, Kind::Crossing, 0), HATCH_CODE],
            );
        }
        push_up(m, [base, base + 1, base + 2]);
    }
    for ring in &d.rec.painted {
        let l: Vec<[f64; 2]> = ring.pts.iter().map(|&q| d.rec.at(q)).collect();
        let n = l.len();
        let ccw = (0..n)
            .map(|k| l[k][0] * l[(k + 1) % n][1] - l[(k + 1) % n][0] * l[k][1])
            .sum::<f64>()
            > 0.0;
        for k in 0..n {
            let (a, b) = (l[k], l[(k + 1) % n]);
            let dd = [b[0] - a[0], b[1] - a[1]];
            let len = (dd[0] * dd[0] + dd[1] * dd[1]).sqrt();
            if len < 1e-4 {
                continue;
            }
            let s = if ccw { 1.0 } else { -1.0 } * ISLAND_LINE_M / len;
            let inward = [-dd[1] * s, dd[0] * s];
            let q4 = [
                a,
                b,
                [b[0] + inward[0], b[1] + inward[1]],
                [a[0] + inward[0], a[1] + inward[1]],
            ];
            let Some(ps) = q4.iter().map(|&q| at(q)).collect::<Option<Vec<Vec3>>>() else {
                continue;
            };
            let base = m.positions.len() as u32;
            for p in ps {
                vertex(
                    m,
                    p,
                    colour,
                    1.0,
                    [0.0, 0.0],
                    [code_b(0, Kind::Crossing, 0), MINI_DISC_CODE],
                );
            }
            push_up(m, [base, base + 1, base + 2]);
            push_up(m, [base, base + 2, base + 3]);
        }
    }
}

/// A member's band, for the lines and the zebras.
struct Band {
    edge: usize,
    class: RoadClass,
    cum: Vec<f64>,
    s0: f64,
    s1: f64,
    half: f64,
}

impl Band {
    fn holds(&self, g: &RoadGraph, q: [f64; 2]) -> bool {
        let (s, d) = station(&g.edges[self.edge], &self.cum, q);
        s >= self.s0 - 0.01 && s <= self.s1 + 0.01 && d.abs() < self.half
    }

    /// Whether this band holds `q` running across `dir` (more than the
    /// angle whose cosine is `cos` off it, either way).
    fn crosses(&self, g: &RoadGraph, q: [f64; 2], dir: [f64; 2], cos: f64) -> bool {
        if !self.holds(g, q) {
            return false;
        }
        let e = &g.edges[self.edge];
        let (s, _) = station(e, &self.cum, q);
        let (_, f) = frame_at(&e.points, &self.cum, s);
        (f[0] * dir[0] + f[1] * dir[1]).abs() < cos
    }

    /// Whether this band's lines give way to `o`'s.
    fn below(&self, o: &Band) -> bool {
        (o.class, o.edge) < (self.class, self.edge)
    }
}

/// The bands of a place's members (in the graph).
fn bands_of(rec: &StoredPlace, g: &RoadGraph) -> Vec<Band> {
    rec.members
        .iter()
        .filter(|mb| (mb.edge as usize) < g.edges.len())
        .map(|mb| {
            let e = &g.edges[mb.edge as usize];
            Band {
                edge: mb.edge as usize,
                class: e.class,
                cum: cumulative_lengths(&e.points),
                s0: f64::from(mb.s0),
                s1: f64::from(mb.s1),
                half: 0.5 * e.width_m,
            }
        })
        .collect()
}

/// A point of a marking ribbon's grid: where, and its (across, along).
type GridPoint = (Vec3, [f32; 2]);

/// One ribbon of a member's lines on a place (W2c (4)): its corners (row
/// `s[0]`: columns `cols[0]`, `cols[1]`; then row `s[1]`), in the edge's
/// frame (station, signed offset), and what it paints.
#[derive(Debug, Clone)]
pub struct LineQuad {
    pub edge: usize,
    pub ps: [Vec3; 4],
    pub s: [f64; 2],
    pub cols: [f64; 2],
    pub uv: [[f32; 2]; 4],
    /// The member's half width (m).
    pub half: f64,
    pub code: MarkCode,
}

/// The sample spacing that finds where a line meets another lane (m); the
/// ends are then found to [`LINE_END_TOL_M`].
pub const LINE_PROBE_M: f64 = 0.25;
/// How exactly a line's end is found (m).
pub const LINE_END_TOL_M: f64 = 0.01;

/// Every member's lines on a place as ribbons (Q3 (a), W2c (4)): along its
/// own lane, as on its strip (the same code, uv and dashes), ending where
/// they meet another member's lane – a line inside a higher road's
/// carriageway is not drawn, and an edge line breaks where a lower road
/// leaves (its carriageway reaches the line); a through road's centre line
/// runs on. The ribbons end exactly where a line meets the other lane
/// (found to [`LINE_END_TOL_M`]), so a line is carried to its end and
/// never across the other road (R5).
pub fn place_line_quads(g: &RoadGraph, d: &PlaceDraw<'_>) -> Vec<LineQuad> {
    let bands = bands_of(d.rec, g);
    let mut out = Vec::new();
    let lift = crate::ROAD_SURFACE_LIFT_M + OVERLAY_LIFT_M;
    for (bi, b) in bands.iter().enumerate() {
        let Some(look) = d
            .rec
            .members
            .iter()
            .position(|mb| mb.edge as usize == b.edge)
            .and_then(|k| d.looks.get(k))
        else {
            continue;
        };
        if !matches!(
            look.surface,
            RoadSurface::Asphalt | RoadSurface::WornAsphalt
        ) {
            continue;
        }
        let e = &g.edges[b.edge];
        if e.points.len() < 2 || b.s1 - b.s0 < 0.1 {
            continue;
        }
        let mut code = MarkCode::of(&look.dress, look.class, look.surface, &look.condition);
        code.cycle = [CycleLane::None; 2];
        if !code.edge_lines && code.centre == CentreLine::None && !code.lane_lines {
            continue;
        }
        let total = strip_along(e, e.length_m());
        let others: Vec<&Band> = bands
            .iter()
            .enumerate()
            .filter(|(k, _)| *k != bi)
            .map(|x| x.1)
            .collect();
        let point = |s: f64, u: f64| -> [f64; 2] {
            let (c, f) = frame_at(&e.points, &b.cum, s);
            [c[0] - f[1] * u, c[1] + f[0] * u]
        };
        // Which lines meet another lane at `s`: bit 0 / 1 the edge line
        // of the − / + half, bit 2 the centre and lane lines.
        let state = |s: f64| -> u8 {
            let mut st = 0u8;
            for (k, sign) in [(0u8, -1.0f64), (1, 1.0)] {
                let q = point(s, sign * (b.half - 0.3));
                if others.iter().any(|o| o.holds(g, q)) {
                    st |= 1 << k;
                }
            }
            let q = point(s, 0.0);
            if others.iter().any(|o| b.below(o) && o.holds(g, q)) {
                st |= 4;
            }
            st
        };
        // The stations where that changes, found exactly.
        let probes = ((b.s1 - b.s0) / LINE_PROBE_M).ceil().max(1.0) as usize;
        let at = |k: usize| b.s0 + (b.s1 - b.s0) * k as f64 / probes as f64;
        let mut cuts = vec![b.s0];
        let mut prev = state(b.s0);
        for k in 1..=probes {
            let s = at(k);
            let now = state(s);
            if now != prev {
                let (mut lo, mut hi) = (at(k - 1), s);
                while hi - lo > LINE_END_TOL_M {
                    let mid = 0.5 * (lo + hi);
                    if state(mid) == prev {
                        lo = mid;
                    } else {
                        hi = mid;
                    }
                }
                cuts.push(0.5 * (lo + hi));
                prev = now;
            }
        }
        cuts.push(b.s1);
        let along = |s: f64| {
            if look.reversed {
                total - strip_along(e, s)
            } else {
                strip_along(e, s)
            }
        };
        let u = |x: f64| (if look.reversed { -x } else { x }) as f32;
        for w in cuts.windows(2) {
            let (c0, c1) = (w[0], w[1]);
            if c1 - c0 < 1e-4 {
                continue;
            }
            let st = state(0.5 * (c0 + c1));
            let steps = ((c1 - c0) / LINE_STEP_M).ceil().max(1.0) as usize;
            for k in 0..steps {
                let sa = c0 + (c1 - c0) * k as f64 / steps as f64;
                let sb = c0 + (c1 - c0) * (k + 1) as f64 / steps as f64;
                for (hk, sign) in [(0u8, -1.0f64), (1, 1.0)] {
                    let mut c = code;
                    if st & (1 << hk) != 0 {
                        c.edge_lines = false;
                    }
                    if st & 4 != 0 {
                        c.centre = CentreLine::None;
                        c.lane_lines = false;
                    }
                    if !c.edge_lines && c.centre == CentreLine::None && !c.lane_lines {
                        continue;
                    }
                    // Lines inside a higher road's lane are not drawn: the
                    // half is cut at the first such column.
                    let cols: Vec<f64> = (0..=3).map(|j| sign * b.half * j as f64 / 3.0).collect();
                    let mut rows: Vec<[Option<Vec3>; 4]> = Vec::new();
                    // The lane test a hair inside the ribbon: its ends lie on a
                    // found line end, a hair either side of it.
                    let tol = LINE_END_TOL_M.min(0.25 * (sb - sa));
                    for (s, sp) in [(sa, sa + tol), (sb, sb - tol)] {
                        rows.push(std::array::from_fn(|j| {
                            let q = point(s, cols[j]);
                            let qp = point(sp, cols[j]);
                            if b.half - cols[j].abs() > EDGE_LINE_M
                                && others.iter().any(|o| b.below(o) && o.holds(g, qp))
                            {
                                return None;
                            }
                            d.surface
                                .height_at(q)
                                .map(|h| Vec3::new(q[0] as f32, h as f32 + lift, q[1] as f32))
                        }));
                    }
                    let (va, vb) = (along(sa) as f32, along(sb) as f32);
                    for j in 0..3 {
                        let quad = [rows[0][j], rows[0][j + 1], rows[1][j], rows[1][j + 1]];
                        let Some(ps) = quad.into_iter().collect::<Option<Vec<Vec3>>>() else {
                            continue;
                        };
                        out.push(LineQuad {
                            edge: b.edge,
                            ps: [ps[0], ps[1], ps[2], ps[3]],
                            s: [sa, sb],
                            cols: [cols[j], cols[j + 1]],
                            uv: [
                                [u(cols[j]), va],
                                [u(cols[j + 1]), va],
                                [u(cols[j]), vb],
                                [u(cols[j + 1]), vb],
                            ],
                            half: b.half,
                            code: c,
                        });
                    }
                }
            }
        }
    }
    out
}

/// A painted line of a place sampled (W2c (4), for the road rules): where
/// it is drawn, whose it is, and whether it lies where it must give way –
/// inside a higher member's carriageway (a centre line) or any other
/// member's (an edge line).
#[derive(Debug, Clone, Copy)]
pub struct LineSample {
    pub at: Vec3,
    pub edge: usize,
    pub centre: bool,
    pub gives_way: bool,
}

/// Every [`LINE_PROBE_M`] along every line the ribbons of
/// [`place_line_quads`] paint: the centre line (offset 0) and the edge
/// lines (0.3 m inside the carriageway's edges), as the shader puts them.
pub fn place_line_samples(g: &RoadGraph, d: &PlaceDraw<'_>) -> Vec<LineSample> {
    let bands = bands_of(d.rec, g);
    let mut out = Vec::new();
    for q in place_line_quads(g, d) {
        let Some(b) = bands.iter().find(|b| b.edge == q.edge) else {
            continue;
        };
        let e = &g.edges[q.edge];
        let (lo, hi) = (q.cols[0].min(q.cols[1]), q.cols[0].max(q.cols[1]));
        let sign = if hi > 0.0 { 1.0 } else { -1.0 };
        let mut lines: Vec<(f64, bool)> = Vec::new();
        // The centre line on the + half's first column (once) …
        if q.code.centre != CentreLine::None && lo == 0.0 && hi > 0.0 {
            lines.push((0.0, true));
        }
        // … each edge line on its half's column that holds it.
        let edge_u = sign * (q.half - 0.3);
        if q.code.edge_lines && q.half > 0.3 && edge_u >= lo && edge_u <= hi {
            lines.push((edge_u, false));
        }
        for (u, centre) in lines {
            let n = ((q.s[1] - q.s[0]) / LINE_PROBE_M).ceil().max(1.0) as usize;
            for k in 0..n {
                let s = q.s[0] + (q.s[1] - q.s[0]) * (k as f64 + 0.5) / n as f64;
                let (c, f) = frame_at(&e.points, &b.cum, s);
                let p = [c[0] - f[1] * u, c[1] + f[0] * u];
                let Some(h) = d.surface.height_at(p) else {
                    continue;
                };
                let gives_way = bands
                    .iter()
                    .filter(|o| o.edge != b.edge)
                    .any(|o| (!centre || b.below(o)) && o.holds(g, p));
                out.push(LineSample {
                    at: Vec3::new(p[0] as f32, h as f32, p[1] as f32),
                    edge: q.edge,
                    centre,
                    gives_way,
                });
            }
        }
    }
    out
}

/// Every member's lane lines on the place ([`place_line_quads`]) drawn as
/// overlays by the road shader's line code.
pub fn place_markings(m: &mut MeshArrays, g: &RoadGraph, d: &PlaceDraw<'_>, ctx: &RoadContext<'_>) {
    for q in place_line_quads(g, d) {
        let base = m.positions.len() as u32;
        for (p, uv) in q.ps.into_iter().zip(q.uv) {
            vertex(
                m,
                p,
                ctx.style.line_colour,
                q.half as f32,
                uv,
                [
                    code_b(0, Kind::Crossing, q.code.extra_code() | LANE_LINES_EXTRA),
                    q.code.lines_code() as f32,
                ],
            );
        }
        push_up(m, [base, base + 1, base + 2]);
        push_up(m, [base + 1, base + 3, base + 2]);
    }
}

/// The crossings on places (settled first, [`settle_zebras`]): overlays
/// on the place's surface square to the road, as a strip's
/// (`road_mesh::crossing_overlays`), in cells of at most 0.5 m.
pub fn place_crossings(m: &mut MeshArrays, cs: &[PlaceCrossing], ctx: &RoadContext<'_>) {
    let lift = crate::ROAD_SURFACE_LIFT_M + OVERLAY_LIFT_M;
    for c in cs {
        let len = f64::from(ctx.style.crossing_length_m(c.kind));
        let colour = if c.kind == CrossingKind::Zebra {
            ctx.style.crossing_colour
        } else {
            ctx.style.line_colour
        };
        let r = [-c.dir[1], c.dir[0]];
        let steps = ((len + 2.0 * f64::from(OVERLAY_MARGIN_M)) / 0.5)
            .ceil()
            .max(1.0) as usize;
        let cols = ((2.0 * c.half) / 0.5).ceil().max(2.0) as usize;
        let mut grid: Vec<Vec<Option<GridPoint>>> = Vec::new();
        for j in 0..=steps {
            let t = -f64::from(OVERLAY_MARGIN_M)
                + (len + 2.0 * f64::from(OVERLAY_MARGIN_M)) * j as f64 / steps as f64;
            let off = t - len / 2.0;
            grid.push(
                (0..=cols)
                    .map(|i| {
                        let u = -c.half + 2.0 * c.half * i as f64 / cols as f64;
                        let q = [
                            c.at[0] + c.dir[0] * off + r[0] * u,
                            c.at[1] + c.dir[1] * off + r[1] * u,
                        ];
                        c.surface.height_at(q).map(|h| {
                            (
                                Vec3::new(q[0] as f32, h as f32 + lift, q[1] as f32),
                                [u as f32, t as f32],
                            )
                        })
                    })
                    .collect(),
            );
        }
        let code = [
            code_b(0, Kind::Crossing, 0),
            f32::from(c.kind as u8 + 4 * c.side as u8),
        ];
        for j in 0..steps {
            for i in 0..cols {
                let quad = [
                    grid[j][i],
                    grid[j][i + 1],
                    grid[j + 1][i],
                    grid[j + 1][i + 1],
                ];
                let Some(ps) = quad.into_iter().collect::<Option<Vec<_>>>() else {
                    continue;
                };
                let base = m.positions.len() as u32;
                for (p, uv) in ps {
                    vertex(m, p, colour, c.half as f32, uv, code);
                }
                push_up(m, [base, base + 1, base + 2]);
                push_up(m, [base + 1, base + 3, base + 2]);
            }
        }
    }
}

/// Lowers the terrain under the drawn places to [`TERRAIN_UNDER_M`] under
/// their surface (never raises it; holes keep their ground).
pub fn lower_terrain_places(
    terrain: &mut MeshArrays,
    places: &[Arc<PlaceSurface>],
    grid: TerrainGrid,
) {
    if places.is_empty() || terrain.positions.len() != grid.n * grid.n {
        return;
    }
    let boxes: Vec<([f64; 2], [f64; 2])> = places
        .iter()
        .map(|s| {
            let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
            for v in &s.vertices {
                lo = [lo[0].min(v[0]), lo[1].min(v[2])];
                hi = [hi[0].max(v[0]), hi[1].max(v[2])];
            }
            (lo, hi)
        })
        .collect();
    for q in &mut terrain.positions {
        let p = [f64::from(q[0]), f64::from(q[2])];
        for (s, (lo, hi)) in places.iter().zip(&boxes) {
            if p[0] < lo[0] || p[1] < lo[1] || p[0] > hi[0] || p[1] > hi[1] {
                continue;
            }
            if let Some(h) = s.height_at(p) {
                let top = h as f32 + crate::ROAD_SURFACE_LIFT_M - TERRAIN_UNDER_M;
                q[1] = q[1].min(top);
            }
        }
    }
}

/// The look of an edge without a strip in the tile: its class's.
pub fn class_look(g: &RoadGraph, edge: usize) -> ArmLook {
    let e = &g.edges[edge];
    ArmLook {
        reversed: false,
        class: e.class,
        surface: RoadSurface::of_class(e.class),
        dress: RoadDress::of_class(e.class, e.width_m as f32),
        condition: ocw_world::RoadCondition::UNKNOWN,
    }
}

#[cfg(test)]
mod diag_tests;
#[cfg(test)]
mod tests;
