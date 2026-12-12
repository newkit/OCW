//! The stored places drawn (spec 4.8.10 W2c (2b-4)): a package with places
//! draws each place that meshes as one surface – the triangles and heights
//! of `JunctionSet::place_surface`, the ones the rider rides – in the main
//! member's layer, colour and frame; its outline's kerbs, sidewalks and
//! verges from the outline's tags (an edge's side with its sidewalk and
//! kerb, fillets between, kerbed islands round their holes); the painted
//! islands hatched; every member's lane lines along its own lane, ending
//! where they meet another member's lane (Q3 (a)); the zebra crossings on
//! it, two of one footway or within 6 m on touching carriageways painted
//! as one across the merged outline, square to the road (twin zebras,
//! v8.84). The strips of its members end at its mouth rows
//! (`JunctionSet::shape_strip_pieces`), the junction surfaces it takes in
//! are not drawn; a place that does not mesh is not drawn (its roads and
//! junction surfaces are, as before).

use std::sync::Arc;

use bevy::prelude::*;
use ocw_world::graph::{RoadClass, RoadGraph};
use ocw_world::junction::place::{PieceTag, PlaceRing, PlaceSurface, StoredPlace};
use ocw_world::junction::placed::station;
use ocw_world::junction::{cumulative_lengths, frame_at, strip_along};
use ocw_world::package::RoadStrip;
use ocw_world::road_dress::{CentreLine, CrossingKind, CycleLane, Half, MarkCode};
use ocw_world::{RoadDress, RoadSurface};

use crate::junction_mesh::{
    ArmLook, HATCH_CODE, ISLAND_LINE_M, MINI_DISC_CODE, TERRAIN_UNDER_M, TerrainGrid, push_up,
    vertex,
};
use crate::package::MeshArrays;
use crate::road_mesh::{
    DressLook, Kind, OVERLAY_LIFT_M, OVERLAY_MARGIN_M, RoadContext, SideDress, code_b, side_dress,
};

/// The extra bit of an overlay that carries a member's lane lines
/// (`road.wesl`: kind 5 with extra bit 10, the strip's markings).
pub const LANE_LINES_EXTRA: u32 = 1024;
/// A kerbed island's kerb (m) …
pub const ISLAND_KERB_M: f32 = 0.12;
/// … and the paved band on its top (m).
pub const ISLAND_TOP_M: f32 = 0.5;
/// Two zebras of touching carriageways of one place within this (m) are
/// one (twin zebras, v8.84).
pub const TWIN_ZEBRA_M: f64 = 6.0;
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
}

/// Twin zebras (v8.84): zebras of one place on different carriageways
/// whose middles lie within [`TWIN_ZEBRA_M`] are painted as one, square to
/// the higher road (the first of a pair by class), across both.
pub fn merge_twin_zebras(mut zs: Vec<PlaceCrossing>) -> Vec<PlaceCrossing> {
    zs.sort_by(|a, b| a.class.cmp(&b.class).then(a.edge.cmp(&b.edge)));
    let mut out: Vec<PlaceCrossing> = Vec::new();
    // Each merged zebra keeps the edges it is made of.
    let mut edges: Vec<Vec<usize>> = Vec::new();
    for z in zs {
        if z.kind != CrossingKind::Zebra {
            out.push(z);
            edges.push(Vec::new());
            continue;
        }
        let twin = (0..out.len()).find(|&i| {
            let o = &out[i];
            o.kind == CrossingKind::Zebra
                && o.place == z.place
                && !edges[i].contains(&z.edge)
                && ((o.at[0] - z.at[0]).powi(2) + (o.at[1] - z.at[1]).powi(2)).sqrt()
                    <= TWIN_ZEBRA_M
        });
        let Some(i) = twin else {
            edges.push(vec![z.edge]);
            out.push(z);
            continue;
        };
        let o = &mut out[i];
        let r = [-o.dir[1], o.dir[0]];
        let rz = [-z.dir[1], z.dir[0]];
        let d = [z.at[0] - o.at[0], z.at[1] - o.at[1]];
        let across = d[0] * r[0] + d[1] * r[1];
        let along = d[0] * o.dir[0] + d[1] * o.dir[1];
        let reach = z.half * (rz[0] * r[0] + rz[1] * r[1]).abs();
        let (lo, hi) = ((-o.half).min(across - reach), o.half.max(across + reach));
        let mid = 0.5 * (lo + hi);
        o.at = [
            o.at[0] + r[0] * mid + o.dir[0] * 0.5 * along,
            o.at[1] + r[1] * mid + o.dir[1] * 0.5 * along,
        ];
        o.half = 0.5 * (hi - lo);
        o.side = Half::Both;
        o.merged += z.merged;
        edges[i].push(z.edge);
    }
    out
}

/// The main member of a place: the highest class, then the lowest edge.
fn main_member(rec: &StoredPlace, g: &RoadGraph) -> usize {
    (0..rec.members.len())
        .min_by_key(|&i| {
            let e = rec.members[i].edge as usize;
            (g.edges.get(e).map(|x| x.class), e)
        })
        .unwrap_or(0)
}

/// A place's surface (spec 4.8.10 W2c (2b-4)): the drawn triangles at
/// their heights, in the main member's layer and colour, uv in its frame
/// (across, along), no lines (the members' lines are overlays).
pub fn place_mesh(m: &mut MeshArrays, g: &RoadGraph, d: &PlaceDraw<'_>, ctx: &RoadContext<'_>) {
    let main = main_member(d.rec, g);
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
    let half = (0.5 * e.width_m) as f32;
    let layer = look.surface.code();
    let far = ctx.colour(layer, {
        let c = crate::package::road_colour(look.class, look.surface);
        [c[0], c[1], c[2]]
    });
    let code = MarkCode::of(&look.dress, look.class, look.surface, &look.condition);
    let b = [
        code_b(layer, Kind::Surface, code.plain_extra_code()),
        // No lines, the road's damage seed.
        (code.lines_code() & !((1 << 12) - 1)) as f32,
    ];
    let lift = crate::ROAD_SURFACE_LIFT_M;
    let base = m.positions.len() as u32;
    for v in &d.surface.vertices {
        let q = [v[0] - c[0], v[2] - c[1]];
        let u = q[0] * r[0] + q[1] * r[1];
        let along = v0 + rho * (q[0] * f[0] + q[1] * f[1]);
        vertex(
            m,
            Vec3::new(v[0] as f32, v[1] as f32 + lift, v[2] as f32),
            far,
            half,
            [u as f32, along as f32],
            b,
        );
    }
    for t in &d.surface.triangles {
        push_up(m, t.map(|i| base + i));
    }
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
            if s.sidewalk_m > 0.0 {
                (s.sidewalk_m, s.kerb_m)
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
    let w = look.dress.sidewalk_m[si];
    Some(if w > 0.0 {
        (w, look.dress.kerb_m)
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
    let main = main_member(d.rec, g);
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
        let kerbs: Vec<(f32, f32)> = kerbs.iter().map(|x| x.kerb).collect();
        let sidewalk = kerbs.iter().any(|k| k.0 > 0.0);
        let decks: Vec<bool> = edge
            .iter()
            .map(|t| (ctx.deck)([t.x, t.y - lift, t.z]))
            .collect();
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

/// A member's band, for the lines.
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

    /// Whether this band's lines give way to `o`'s.
    fn below(&self, o: &Band) -> bool {
        (o.class, o.edge) < (self.class, self.edge)
    }
}

/// A point of a marking ribbon's grid: where, and its (across, along).
type GridPoint = (Vec3, [f32; 2]);

/// Every member's lane lines on the place (Q3 (a)): along its own lane,
/// as on its strip (the same code, uv and dashes), ending where they meet
/// another member's lane – a line inside a higher road's carriageway is
/// not drawn, and an edge line breaks where a lower road leaves (its
/// carriageway reaches the line); a through road's centre line runs on.
pub fn place_markings(m: &mut MeshArrays, g: &RoadGraph, d: &PlaceDraw<'_>, ctx: &RoadContext<'_>) {
    let bands: Vec<Band> = d
        .rec
        .members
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
        .collect();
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
        let steps = ((b.s1 - b.s0) / LINE_STEP_M).ceil().max(1.0) as usize;
        let s_at = |k: usize| b.s0 + (b.s1 - b.s0) * k as f64 / steps as f64;
        for k in 0..steps {
            let (sa, sb) = (s_at(k), s_at(k + 1));
            let sm = 0.5 * (sa + sb);
            // The edge side's line meets another lane: blocked.
            let edge_off = |sign: f64| {
                let q = point(sm, sign * (b.half - 0.3));
                others.iter().any(|o| o.holds(g, q))
            };
            let centre_off = {
                let q = point(sm, 0.0);
                others.iter().any(|o| b.below(o) && o.holds(g, q))
            };
            for sign in [-1.0f64, 1.0] {
                let mut c = code;
                if edge_off(sign) {
                    c.edge_lines = false;
                }
                if centre_off {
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
                for s in [sa, sb] {
                    rows.push(std::array::from_fn(|j| {
                        let q = point(s, cols[j]);
                        if b.half - cols[j].abs() > EDGE_LINE_M
                            && others.iter().any(|o| b.below(o) && o.holds(g, q))
                        {
                            return None;
                        }
                        d.surface
                            .height_at(q)
                            .map(|h| Vec3::new(q[0] as f32, h as f32 + lift, q[1] as f32))
                    }));
                }
                let along = |s: f64| {
                    if look.reversed {
                        total - strip_along(e, s)
                    } else {
                        strip_along(e, s)
                    }
                };
                let (va, vb) = (along(sa) as f32, along(sb) as f32);
                for j in 0..3 {
                    let quad = [rows[0][j], rows[0][j + 1], rows[1][j], rows[1][j + 1]];
                    let Some(ps) = quad.into_iter().collect::<Option<Vec<Vec3>>>() else {
                        continue;
                    };
                    let u = |x: f64| (if look.reversed { -x } else { x }) as f32;
                    let base = m.positions.len() as u32;
                    for (p, uv) in ps.into_iter().zip([
                        [u(cols[j]), va],
                        [u(cols[j + 1]), va],
                        [u(cols[j]), vb],
                        [u(cols[j + 1]), vb],
                    ]) {
                        vertex(
                            m,
                            p,
                            ctx.style.line_colour,
                            b.half as f32,
                            uv,
                            [
                                code_b(0, Kind::Crossing, c.extra_code() | LANE_LINES_EXTRA),
                                c.lines_code() as f32,
                            ],
                        );
                    }
                    push_up(m, [base, base + 1, base + 2]);
                    push_up(m, [base + 1, base + 3, base + 2]);
                }
            }
        }
    }
}

/// The crossings on places (zebras merged first, [`merge_twin_zebras`]):
/// overlays on the place's surface square to the road, as a strip's
/// (`road_mesh::crossing_overlays`).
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
        let cols = 8usize;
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
