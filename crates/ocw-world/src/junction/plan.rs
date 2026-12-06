//! The road surface model's plan (spec 4.8.10 B1, milestone W2): **every
//! junction that needs a surface gets one**, and the plan is the documented
//! interface between the junction surfaces and the road heights (B3, the
//! joint height solve `surface_solve` of W3).
//!
//! **Which junctions need a surface** ([`needs_surface`]): a vertex where
//! three or more roads meet on the ground, and a way split that bends by
//! more than [`super::MITRE_MAX_BEND_DEG`] or changes the width – not at a
//! bridge, a tunnel, a loop or the region border (the lint's I4, 4.8.10
//! part 7). Straight way splits keep their mitre or nothing.
//!
//! **How the surface is found:** the rules J1 – J9 (4.8.8) first, as
//! before; where they leave a junction without a surface (the outline is
//! not star-shaped, an acute corner beyond the mouth limits, a fork below
//! 4°, more arms than [`super::MAX_ARMS`]) the plan makes one
//! ([`plan_patch`]):
//!
//! 1. **J5 – J9's outline as any simple polygon** – corner arcs along the
//!    arms' real edge lines, acute corners and forks closed by the chord
//!    between their mouths, the mouths out to where the two strips part
//!    (up to [`super::FORK_MAX_MOUTH_M`], never past
//!    [`super::MOUTH_SHARE`] of the edge);
//! 2. else **the outline of the arms' carriageways** ([`union_outline`]):
//!    each arm's carriageway from the vertex to its mouth, the mouth out to
//!    where its strip clears the other arms; the boundary of their union,
//!    ordered round the vertex – along the arms' real centre lines, so a
//!    road that curves within the junction is covered as drawn.
//!
//! A surface is kept only if it covers its arms' carriageways from the
//! vertex to the mouths ([`covers`]: the strips stop there, a part left
//! out would be a hole, I14). Where an arm still lies on another at its
//! cap (a fork of a few degrees, two ways drawn on each other) or the
//! arms' mouths interleave round the vertex, the junction keeps no
//! surface and is reported (I4) – never a surface with an arm's strip
//! drawn through it.
//!
//! Either is meshed by the constrained Delaunay triangulation of
//! [`super::plane_mesh`] (interior points about [`super::RING_M`] apart),
//! so an outline need only be a simple polygon. The strips stop at the
//! mouths; nothing overlaps inside the junction.
//!
//! **The interface to the heights (W3).** [`SurfacePlan`] lists every
//! junction surface with what a height solve needs and nothing more: its
//! vertex (and cluster members), the outline in the plane, the arms (edge,
//! end, mouth distance, mouth row in the plane), the through road
//! (4.8.8 Q1) and the height model of the surface ([`HeightModel`]: a plane,
//! three unknowns – a quadratic surface, six, for clusters and long forks).
//! The heights themselves are **not** part of the plan: the surface takes
//! them from the road profiles at its mouths (C1, the field of
//! [`super::Patch::field`]), so a solver that writes the profiles (and, at
//! W3, the model's parameters) changes the drawn and ridden surface
//! without changing the plan. Everything here is pure, deterministic and
//! wasm-safe.

use super::{
    FORK_MAX_MOUTH_M, MAX_ARMS, MITRE_MAX_BEND_DEG, MITRE_MIN_BEND_DEG, MOUTH_SHARE, P2, Patch,
    Raw, Site, WIDTH_CHANGE_M, add, angle, assemble, dot, finish, make_arm, mul, norm, outline_at,
    quantised, raw_arm, seg_dist, side_pos, sub, unit, xz,
};
use crate::graph::{RoadGraph, VertexId};

/// The most arms a plan surface takes (J1 – J9 stop at
/// [`super::MAX_ARMS`]).
pub const PLAN_MAX_ARMS: usize = 16;
/// A plan surface stays within this height of each arm's profile along
/// its centre line (m): where the arms disagree more (a vertex height
/// mismatch, I5) one surface cannot hold them – the joint height solve
/// (W3) does; until then the junction keeps no surface and is reported.
pub const MAX_DEVIATION_M: f64 = 1.0;
/// The union outline samples the arms' edge lines this far apart (m).
const EDGE_STEP_M: f64 = 0.5;
/// A point of one arm's edge counts as inside another arm's carriageway
/// this far within its edge (m).
const INSIDE_M: f64 = 0.02;

/// Whether vertex `v` (its drawn edges `adj`, every edge there `degree`)
/// needs a junction surface (I4): three or more roads, or a way split that
/// bends by more than [`MITRE_MAX_BEND_DEG`] or changes the width; not at a
/// bridge, a tunnel, a loop or the region border.
pub fn needs_surface(g: &RoadGraph, adj: &[usize], v: usize) -> bool {
    if adj.len() < 2
        || g.boundary_vertices.contains(&VertexId(v as u32))
        || adj.iter().any(|&e| {
            let e = &g.edges[e];
            e.bridge || e.tunnel || e.from == e.to
        })
    {
        return false;
    }
    if adj.len() >= 3 {
        return true;
    }
    let (e1, e2) = (&g.edges[adj[0]], &g.edges[adj[1]]);
    if adj[0] == adj[1] || e1.points.len() < 2 || e2.points.len() < 2 {
        return false;
    }
    if (e1.width_m - e2.width_m).abs() > WIDTH_CHANGE_M {
        return true;
    }
    let out = |e: &crate::graph::Edge| {
        let p = &e.points;
        if e.from.0 as usize == v {
            unit(sub(p[1], p[0]))
        } else {
            unit(sub(p[p.len() - 2], p[p.len() - 1]))
        }
    };
    let bend = std::f64::consts::PI - dot(out(e1), out(e2)).clamp(-1.0, 1.0).acos();
    bend > MITRE_MAX_BEND_DEG.to_radians() && bend >= MITRE_MIN_BEND_DEG.to_radians()
}

/// The plan's surface for junction `v` (its drawn edges `adj`) where the
/// rules J1 – J9 give none: J5 – J9's outline as any simple polygon, else
/// the outline of the arms' carriageways (module docs). The patch is the
/// same kind as theirs: stored in `JNCT` by its arms and outline and made
/// again from them on load ([`super::stored_patch`]).
pub fn plan_patch(
    g: &RoadGraph,
    adj: &[usize],
    v: usize,
    grid: &EdgeGrid,
    side: &[bool],
) -> Result<Patch, &'static str> {
    if adj.len() < 2 {
        return Err("a dead end");
    }
    if adj.len() > PLAN_MAX_ARMS {
        return Err("more than 16 arms");
    }
    let c = g.vertices[v];
    let all: Vec<Result<Raw, &'static str>> = adj.iter().map(|&ei| raw_arm(g, c, v, ei)).collect();
    let short = all.iter().any(Result::is_err);
    // An edge shorter than a metre (or without a profile) takes no part:
    // its strip stays as drawn.
    let raws: Vec<Raw> = all.into_iter().filter_map(Result::ok).collect();
    if raws.len() < 2 {
        return Err("a short edge or no profile");
    }
    let site = Site {
        plan: true,
        ..Site::single(g, v)
    };
    if !short && adj.len() <= MAX_ARMS {
        for grow in [true, false] {
            let site = Site {
                grow,
                ..site.clone_site()
            };
            if let Ok((patch, outline)) = outline_at(g, &site, raws.clone(), false, false)
                && let Ok(p) = finish(patch, outline)
                && covers(g, &p)
                && !covers_another(g, grid, side, &p, v)
                && !arms_beside(g, &p)
            {
                return Ok(p);
            }
        }
    }
    let p = union_patch(g, &site, raws)?;
    if !covers(g, &p) {
        Err("the surface leaves part of an arm uncovered or more than 1 m off its profile")
    } else if covers_another(g, grid, side, &p, v) {
        Err("the surface would cover another road")
    } else if arms_beside(g, &p) {
        Err("its arms run beside each other at different heights")
    } else {
        Ok(p)
    }
}

/// How far out from the vertex [`arms_beside`] looks (m).
const BESIDE_REACH_M: f64 = 40.0;
/// Arms closer than their half widths and this (m) run beside each other …
const BESIDE_GAP_M: f64 = 1.0;
/// … and fail [`arms_beside`] where their heights differ by more (m) …
const BESIDE_DH_M: f64 = 0.5;
/// … for at least this much of an arm (m).
const BESIDE_RUN_M: f64 = 5.0;

/// Whether two arms of patch `p` run beside each other beyond both their
/// mouths (within [`BESIDE_REACH_M`] of the vertex, their carriageways
/// less than [`BESIDE_GAP_M`] apart, for [`BESIDE_RUN_M`] or more) at
/// heights more than [`BESIDE_DH_M`] apart: a
/// road on a terrace above another that it joins further on. A surface
/// there would pull the upper road's corner down to the lower road's edge
/// along their whole run side by side (J3) – the junction keeps none and is
/// reported (Andorra: a street 3 m above the main road beside it for
/// 30 m, drawn on the main road's level).
pub fn arms_beside(g: &RoadGraph, p: &Patch) -> bool {
    let lines: Vec<Vec<(P2, f64, f64)>> = p
        .arms
        .iter()
        .map(|a| {
            let e = &g.edges[a.edge];
            let len = super::cumulative(&e.points).last().copied().unwrap_or(0.0);
            let upto = BESIDE_REACH_M.min(len);
            let line = centre_line(g, a.edge, a.at_from, upto);
            let n = line.len().saturating_sub(1).max(1);
            line.into_iter()
                .enumerate()
                .map(|(k, (q, _))| {
                    let m = upto * k as f64 / n as f64;
                    (q, super::height(e, if a.at_from { m } else { len - m }), m)
                })
                .collect()
        })
        .collect();
    p.arms.iter().enumerate().any(|(i, a)| {
        p.arms.iter().enumerate().any(|(j, b)| {
            if i == j {
                return false;
            }
            let reach = a.half + b.half + BESIDE_GAP_M;
            // Both beyond their mouths (outside the surface), for at least
            // BESIDE_RUN_M of this arm.
            let other: Vec<&[(P2, f64, f64)]> =
                lines[j].windows(2).filter(|w| w[0].2 > b.mouth_m).collect();
            let close = lines[i]
                .iter()
                .filter(|x| x.2 > a.mouth_m)
                .filter(|&&(q, h, _)| {
                    other.iter().any(|w| {
                        seg_dist(q, w[0].0, w[1].0) < reach
                            && (h - 0.5 * (w[0].1 + w[1].1)).abs() > BESIDE_DH_M
                    })
                })
                .count();
            close as f64 * EDGE_STEP_M >= BESIDE_RUN_M
        })
    })
}

/// The cell of [`EdgeGrid`] (m).
const GRID_CELL_M: f64 = 25.0;

/// The edges of a graph by place: per 25 m cell the edges with a segment
/// reaching into it.
#[derive(Debug, Default)]
pub struct EdgeGrid {
    cells: std::collections::HashMap<(i32, i32), Vec<u32>>,
}

impl EdgeGrid {
    pub fn new(g: &RoadGraph) -> Self {
        let mut cells: std::collections::HashMap<(i32, i32), Vec<u32>> = Default::default();
        let cell = |x: f64| (x / GRID_CELL_M).floor() as i32;
        for (ei, e) in g.edges.iter().enumerate() {
            for w in e.points.windows(2) {
                let (x0, x1) = (cell(w[0][0].min(w[1][0])), cell(w[0][0].max(w[1][0])));
                let (z0, z1) = (cell(w[0][1].min(w[1][1])), cell(w[0][1].max(w[1][1])));
                for x in x0..=x1 {
                    for z in z0..=z1 {
                        let list = cells.entry((x, z)).or_default();
                        if list.last() != Some(&(ei as u32)) {
                            list.push(ei as u32);
                        }
                    }
                }
            }
        }
        Self { cells }
    }

    /// The edges with a segment reaching into the box `min` – `max`
    /// (sorted, each once).
    pub fn near(&self, min: P2, max: P2) -> Vec<usize> {
        let cell = |x: f64| (x / GRID_CELL_M).floor() as i32;
        let mut out: Vec<usize> = Vec::new();
        for x in cell(min[0])..=cell(max[0]) {
            for z in cell(min[1])..=cell(max[1]) {
                if let Some(l) = self.cells.get(&(x, z)) {
                    out.extend(l.iter().map(|&e| e as usize));
                }
            }
        }
        out.sort_unstable();
        out.dedup();
        out
    }
}

/// Whether patch `p` at vertex `v` lies over another road: a centre line
/// of an edge that is neither its arm nor at `v` (nor a path drawn as a
/// band of a road's side, `side`, nor a bridge or a tunnel) passing under
/// the surface at any height – the renderer would hide that road's strip
/// under it, or draw the two through each other.
pub fn covers_another(g: &RoadGraph, grid: &EdgeGrid, side: &[bool], p: &Patch, v: usize) -> bool {
    let pts: Vec<P2> = p.outline.iter().map(|o| xz(o.p)).collect();
    if pts.is_empty() {
        return false;
    }
    let (mut min, mut max) = (pts[0], pts[0]);
    for q in &pts {
        min = [min[0].min(q[0]), min[1].min(q[1])];
        max = [max[0].max(q[0]), max[1].max(q[1])];
    }
    let arms: Vec<usize> = p.arms.iter().map(|a| a.edge).collect();
    grid.near(min, max).into_iter().any(|ei| {
        let e = &g.edges[ei];
        if arms.contains(&ei)
            || e.from.0 as usize == v
            || e.to.0 as usize == v
            || side.get(ei).copied().unwrap_or(false)
            || e.bridge
            || e.tunnel
        {
            return false;
        }
        let cum = super::cumulative(&e.points);
        let len = cum.last().copied().unwrap_or(0.0);
        let steps = (len / 1.0).ceil().max(1.0) as usize;
        (0..=steps).any(|k| {
            let s = len * k as f64 / steps as f64;
            let (q, _) = super::frame_at(&e.points, &cum, s);
            if q[0] < min[0] || q[1] < min[1] || q[0] > max[0] || q[1] > max[1] {
                return false;
            }
            p.height_at(q).is_some()
        })
    })
}

/// Whether patch `p` covers its arms' carriageways from the vertex to
/// their mouths (along their real centre lines, sampled every metre on
/// the centre and 0.15 m inside both edges): the strips stop at the
/// mouths, so a part left out would be a hole in the road (I14); and
/// whether its surface stays within [`MAX_DEVIATION_M`] of each arm's own
/// profile along the centre line.
pub fn covers(g: &RoadGraph, p: &Patch) -> bool {
    p.arms.iter().all(|a| {
        let e = &g.edges[a.edge];
        let cum = super::cumulative(&e.points);
        let len = cum.last().copied().unwrap_or(0.0);
        let steps = ((a.mouth_m - 0.3) / 1.0).floor().max(0.0) as usize;
        (1..=steps).all(|k| {
            let m = (k as f64).min(a.mouth_m - 0.3);
            let (c, fwd) = super::frame_at(&e.points, &cum, if a.at_from { m } else { len - m });
            let across = (a.half - 0.15).max(0.0);
            let own = super::height(e, if a.at_from { m } else { len - m });
            [-1.0, 0.0, 1.0].iter().all(|k| {
                p.height_at(add(c, mul(side_pos(fwd), k * across)))
                    .is_some_and(|h| *k != 0.0 || (h - own).abs() <= MAX_DEVIATION_M)
            })
        })
    })
}

impl Site {
    fn clone_site(&self) -> Site {
        Site {
            centre: self.centre,
            members: self.members.clone(),
            inner: self.inner.clone(),
            run_on: self.run_on.clone(),
            grow: self.grow,
            free: self.free,
            plan: self.plan,
        }
    }
}

/// The patch whose outline is the boundary of the arms' carriageways
/// ([`union_outline`]).
fn union_patch(g: &RoadGraph, site: &Site, mut raws: Vec<Raw>) -> Result<Patch, &'static str> {
    raws.sort_by(|a, b| {
        let (pa, pb) = (a.dir[1].atan2(a.dir[0]), b.dir[1].atan2(b.dir[0]));
        pa.total_cmp(&pb).then(a.edge.cmp(&b.edge))
    });
    // An arm that still lies on another at its cap (a fork of a few
    // degrees, two ways drawn on each other) cannot bound the surface, and
    // leaving it out would leave its strip drawn through the surface: the
    // junction keeps no surface (reported, I4). So does one whose mouth
    // splits another's round the vertex.
    if clear_mouths(g, &raws).iter().any(|m| !m.1) {
        return Err("its arms lie on each other");
    }
    union_try(g, site, &raws).map_err(|e| match e {
        Some(_) => "the arms' mouths interleave round the vertex",
        None => "the outline could not be meshed",
    })
}

/// The union patch of `raws`; `Err(Some(arms))`: the arms (edge, end)
/// whose mouths are split round the vertex, `Err(None)`: the outline
/// could not be meshed.
type Split = Option<Vec<(usize, bool)>>;

fn union_try(g: &RoadGraph, site: &Site, raws: &[Raw]) -> Result<Patch, Split> {
    let c = site.centre;
    let mouths: Vec<f64> = clear_mouths(g, raws).into_iter().map(|m| m.0).collect();
    let arms: Vec<_> = raws
        .iter()
        .zip(&mouths)
        .map(|(r, &m)| make_arm(g, r, m, None))
        .collect();
    // The arms by the polar angle of their mouth (an arm that curves
    // within the junction keeps its place round the vertex).
    let mut order: Vec<usize> = (0..arms.len()).collect();
    order.sort_by(|&a, &b| {
        angle(c, arms[a].centre)
            .total_cmp(&angle(c, arms[b].centre))
            .then(arms[a].edge.cmp(&arms[b].edge))
    });
    let arms: Vec<_> = order.iter().map(|&i| arms[i].clone()).collect();
    let patch = assemble(g, site, arms).map_err(|_| None)?;
    let outline = match outline_runs(g, &patch) {
        Ok(o) => o,
        Err(split) => {
            return Err(Some(
                split
                    .into_iter()
                    .map(|i| (patch.arms[i].edge, patch.arms[i].at_from))
                    .collect(),
            ));
        }
    };
    let outline = outline
        .into_iter()
        .map(|(p, m)| (quantised(c, p), m))
        .collect();
    finish(patch, outline).map_err(|_| None)
}

/// An arm's centre line from its vertex out to `upto` metres along its
/// edge: points [`EDGE_STEP_M`] apart with the outward direction there.
fn centre_line(g: &RoadGraph, edge: usize, at_from: bool, upto: f64) -> Vec<(P2, P2)> {
    let e = &g.edges[edge];
    let cum = super::cumulative(&e.points);
    let len = cum.last().copied().unwrap_or(0.0);
    let upto = upto.clamp(0.0, len);
    let steps = (upto / EDGE_STEP_M).ceil().max(1.0) as usize;
    (0..=steps)
        .map(|k| {
            let m = upto * k as f64 / steps as f64;
            let (p, fwd) = super::frame_at(&e.points, &cum, if at_from { m } else { len - m });
            (p, if at_from { fwd } else { mul(fwd, -1.0) })
        })
        .collect()
}

/// The distance from `p` to a centre line.
fn line_dist(p: P2, line: &[(P2, P2)]) -> f64 {
    match line {
        [] => f64::INFINITY,
        [(a, _)] => norm(sub(p, *a)),
        _ => line
            .windows(2)
            .map(|w| seg_dist(p, w[0].0, w[1].0))
            .fold(f64::INFINITY, f64::min),
    }
}

/// Whether a corner of arm `r`'s row `m` metres out lies within `half`
/// (less [`INSIDE_M`]) of `line`.
fn row_on(g: &RoadGraph, r: &Raw, m: f64, line: &[(P2, P2)], half: f64) -> bool {
    let e = &g.edges[r.edge];
    let (p, fwd) = super::frame_at(&e.points, &r.cum, if r.at_from { m } else { r.len - m });
    let side = mul(side_pos(fwd), r.half);
    [add(p, side), sub(p, side)]
        .iter()
        .any(|&q| line_dist(q, line) < half - INSIDE_M)
}

/// Per arm the mouth distance (m) where its strip has cleared every other
/// arm's carriageway (along their real centre lines), at least the widest
/// other half width, at most [`FORK_MAX_MOUTH_M`] and [`MOUTH_SHARE`] of
/// its edge – and whether it cleared them there.
fn clear_mouths(g: &RoadGraph, raws: &[Raw]) -> Vec<(f64, bool)> {
    let n = raws.len();
    let lines: Vec<Vec<(P2, P2)>> = raws
        .iter()
        .map(|o| centre_line(g, o.edge, o.at_from, FORK_MAX_MOUTH_M.min(o.len)))
        .collect();
    (0..n)
        .map(|i| {
            let r = &raws[i];
            let cap = FORK_MAX_MOUTH_M.min(MOUTH_SHARE * r.len).max(0.5);
            let widest = (0..n)
                .filter(|&k| k != i)
                .map(|k| raws[k].half)
                .fold(1.0f64, f64::max);
            let mut m = widest.min(cap);
            // Step out while a corner of the row lies on another arm.
            let on_other = |m: f64| {
                (0..n)
                    .filter(|&k| k != i)
                    .any(|k| row_on(g, r, m, &lines[k], raws[k].half))
            };
            while m < cap && on_other(m) {
                m = (m + EDGE_STEP_M).min(cap);
            }
            (m, !on_other(m))
        })
        .collect()
}

/// Where segments `a0`–`a1` and `b0`–`b1` cross (inside both).
fn seg_cross(a0: P2, a1: P2, b0: P2, b1: P2) -> Option<P2> {
    let (da, db) = (sub(a1, a0), sub(b1, b0));
    let den = super::cross(da, db);
    if den.abs() < 1e-12 {
        return None;
    }
    let w = sub(b0, a0);
    let (t, u) = (super::cross(w, db) / den, super::cross(w, da) / den);
    ((0.0..=1.0).contains(&t) && (0.0..=1.0).contains(&u)).then(|| add(a0, mul(da, t)))
}

/// The outline of the union of the arms' carriageways from the vertex to
/// their mouths: each arm's two edge lines (straight from its vertex along
/// its direction, then its mouth row) where they lie outside the other
/// arms, and where neighbouring edge lines cross; ordered by the polar
/// angle round the vertex – a star-shaped polygon, because every
/// carriageway reaches the vertex. The mouth rows stay whole, from
/// [`super::Arm::p`] to [`super::Arm::q`].
pub fn union_outline(
    g: &RoadGraph,
    patch: &Patch,
) -> Result<Vec<(P2, Option<usize>)>, &'static str> {
    outline_runs(g, patch).map_err(|_| "the arms' mouths interleave round the vertex")
}

/// [`union_outline`]; `Err`: the arms whose mouths are split round the
/// vertex (and those that split them).
fn outline_runs(g: &RoadGraph, patch: &Patch) -> Result<Vec<(P2, Option<usize>)>, Vec<usize>> {
    let c = xz(patch.centre);
    let arms = &patch.arms;
    let n = arms.len();
    // An arm's carriageway: along its centre line from the vertex out to
    // its mouth (a road that curves within the junction is covered as
    // drawn, not by the chord).
    let lines: Vec<Vec<(P2, P2)>> = arms
        .iter()
        .map(|a| centre_line(g, a.edge, a.at_from, a.mouth_m))
        .collect();
    let inside = |q: P2, k: usize| line_dist(q, &lines[k]) < arms[k].half - INSIDE_M;
    let inside_other = |q: P2, i: usize| (0..n).filter(|&k| k != i).any(|k| inside(q, k));
    // Its two edge lines: (the side whose end is nearer the mouth's P,
    // the points from the vertex out, the mouth's last excluded).
    let sides: Vec<[(usize, Vec<P2>); 2]> = arms
        .iter()
        .zip(&lines)
        .map(|(a, line)| {
            let off = |k: f64| -> Vec<P2> {
                line.iter()
                    .map(|&(p, t)| add(p, mul(side_pos(t), k * a.half)))
                    .collect()
            };
            let (l, r) = (off(1.0), off(-1.0));
            let p = xz(a.p());
            let l_is_p = norm(sub(*l.last().unwrap(), p)) <= norm(sub(*r.last().unwrap(), p));
            if l_is_p {
                [(0, l), (1, r)]
            } else {
                [(0, r), (1, l)]
            }
        })
        .collect();
    let mut pts: Vec<(f64, P2, Option<usize>, usize)> = Vec::new();
    for (i, a) in arms.iter().enumerate() {
        // The mouth row, P to Q.
        let (p, q) = (xz(a.p()), xz(a.q()));
        let pieces = (norm(sub(q, p)) / super::MOUTH_STEP_M).ceil().max(1.0) as usize;
        for k in 0..=pieces {
            let x = add(p, mul(sub(q, p), k as f64 / pieces as f64));
            pts.push((0.0, x, Some(i), k));
        }
        // The two edge lines, from the vertex out to the mouth corners.
        for (side, pts_side) in &sides[i] {
            let k0 = if *side == 0 { 0 } else { pieces };
            for &x in &pts_side[..pts_side.len() - 1] {
                if !inside_other(x, i) && norm(sub(x, c)) > 0.3 {
                    pts.push((0.0, x, None, k0));
                }
            }
        }
    }
    // Where two arms' edge lines cross, outside every other arm.
    for i in 0..n {
        for j in i + 1..n {
            for (_, li) in &sides[i] {
                for (_, lj) in &sides[j] {
                    for a in li.windows(2) {
                        for b in lj.windows(2) {
                            if let Some(x) = seg_cross(a[0], a[1], b[0], b[1])
                                && norm(sub(x, c)) > 0.3
                                && !(0..n).filter(|&k| k != i && k != j).any(|k| inside(x, k))
                            {
                                pts.push((0.0, x, None, 0));
                            }
                        }
                    }
                }
            }
        }
    }
    let first = pts
        .iter()
        .find(|p| p.2.is_some())
        .map_or(0.0, |p| angle(c, p.1));
    let tau = std::f64::consts::TAU;
    for p in &mut pts {
        let mut a = angle(c, p.1) - first;
        while a < -1e-9 {
            a += tau;
        }
        while a >= tau - 1e-9 {
            a -= tau;
        }
        p.0 = a;
    }
    pts.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.3.cmp(&b.3)));
    // Drop points within 5 cm of the one before (a mouth point wins).
    let mut out: Vec<(P2, Option<usize>)> = Vec::with_capacity(pts.len());
    for (_, x, m, _) in pts {
        if let Some(last) = out.last_mut()
            && norm(sub(last.0, x)) < 0.05
        {
            if m.is_some() && last.1.is_none() {
                *last = (x, m);
            }
            continue;
        }
        out.push((x, m));
    }
    if out.len() >= 2 && norm(sub(out[0].0, out[out.len() - 1].0)) < 0.05 {
        out.pop();
    }
    // Every arm's mouth one run, in the arms' order.
    let runs: Vec<usize> = {
        let mut r: Vec<usize> = Vec::new();
        for o in &out {
            if let Some(m) = o.1
                && r.last() != Some(&m)
            {
                r.push(m);
            }
        }
        if r.len() > 1 && r.first() == r.last() {
            r.pop();
        }
        r
    };
    if runs.len() != n {
        // The arms seen more than once, and those between their runs.
        let mut count = vec![0usize; n];
        for &a in &runs {
            count[a] += 1;
        }
        let mut split: Vec<usize> = (0..n).filter(|&a| count[a] != 1).collect();
        for (k, &a) in runs.iter().enumerate() {
            if count[a] > 1 {
                let next = runs[(k + 1) % runs.len()];
                if !split.contains(&next) {
                    split.push(next);
                }
            }
        }
        return Err(split);
    }
    Ok(out)
}

/// How a junction surface's height varies (4.8.10 part 6): the unknowns
/// a height solve gives it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeightModel {
    /// A plane: the height at the centre and the two slopes (3 numbers).
    Plane,
    /// A smooth quadratic surface (6 numbers): clusters, roundabouts and
    /// forks with mouths beyond 25 m.
    Quadratic,
}

/// One arm of a planned junction surface.
#[derive(Debug, Clone, PartialEq)]
pub struct PlannedArm {
    pub edge: usize,
    /// The edge's `from` end is at the junction.
    pub at_from: bool,
    /// The mouth: metres from the arm's vertex along the edge; from the
    /// edge's `from` vertex: [`PlannedArm::s_edge`].
    pub mouth_m: f64,
    pub edge_len: f64,
    /// The mouth row in the plane [left, right] in the strip's direction.
    pub row: [P2; 2],
    /// One of the through road's two arms (4.8.8 Q1).
    pub main: bool,
}

impl PlannedArm {
    /// The mouth's distance from the edge's `from` vertex (the profile's
    /// coordinate: its sample `k` lies at `k ×` [`crate::graph::PROFILE_STEP_M`]).
    pub fn s_edge(&self) -> f64 {
        if self.at_from {
            self.mouth_m
        } else {
            self.edge_len - self.mouth_m
        }
    }
}

/// One junction surface of the plan.
#[derive(Debug, Clone, PartialEq)]
pub struct PlannedSurface {
    /// The vertex the surface is stored at (a cluster's first member).
    pub vertex: u32,
    /// Every vertex it covers (a cluster's members, the way splits its
    /// arms run on past); `[vertex]` for one junction.
    pub members: Vec<u32>,
    /// Edges inside the surface (no strip: the surface all along).
    pub inner: Vec<usize>,
    /// The centre (the vertex, or a cluster's centroid) in the plane.
    pub centre: P2,
    /// The outline, counter-clockwise, in the plane.
    pub outline: Vec<P2>,
    pub arms: Vec<PlannedArm>,
    pub model: HeightModel,
    /// Made by the plan (W2) where J1 – J9 gave none.
    pub by_plan: bool,
}

/// The road surface model's plan of a graph (4.8.10 B1): every junction
/// surface, and the junctions that need one and still have none (the
/// plan check's I4 – empty when the plan holds).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SurfacePlan {
    pub surfaces: Vec<PlannedSurface>,
    /// (vertex, why) of the junctions without a surface.
    pub without: Vec<(u32, &'static str)>,
}

impl SurfacePlan {
    /// The plan of `g` as `set` (made for `g`) has it.
    pub fn of(g: &RoadGraph, set: &super::JunctionSet) -> Self {
        let mut plan = SurfacePlan::default();
        for v in 0..g.vertices.len() {
            if let Some(p) = set.own_patch(g, v) {
                plan.surfaces.push(planned(g, p, set.is_plan(g, v)));
            } else if set.rule(g, v).is_none() && needs_surface(g, set.edges_at(v), v) {
                plan.without
                    .push((v as u32, set.fallback_reason(g, v).unwrap_or("no surface")));
            }
        }
        plan
    }
}

fn planned(g: &RoadGraph, p: &Patch, by_plan: bool) -> PlannedSurface {
    let main = |i: usize| p.through.is_some_and(|t| t.contains(&i));
    PlannedSurface {
        vertex: p.vertex,
        members: p.members.clone(),
        inner: p.inner.clone(),
        centre: xz(p.centre),
        outline: p.outline.iter().map(|o| xz(o.p)).collect(),
        arms: p
            .arms
            .iter()
            .enumerate()
            .map(|(i, a)| PlannedArm {
                edge: a.edge,
                at_from: a.at_from,
                mouth_m: a.mouth_m,
                edge_len: g.edges[a.edge].length_m(),
                row: [xz(a.row[0]), xz(a.row[1])],
                main: main(i),
            })
            .collect(),
        model: if p.is_cluster() || p.arms.iter().any(|a| a.mouth_m > super::MAX_MOUTH_M) {
            HeightModel::Quadratic
        } else {
            HeightModel::Plane
        },
        by_plan,
    }
}

/// How two roads that cross without a shared vertex are kept apart
/// (4.8.10 B1: grade-separated crossings by OSM `bridge`, `tunnel` and
/// `layer`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Separation {
    /// One of them is a bridge (the other passes under it).
    Bridge,
    /// One of them is a tunnel (the other passes over it).
    Tunnel,
    /// Their OSM `layer` differs (the higher one passes over).
    Layer,
    /// Neither: one road drawn through the other – a data error the plan
    /// check reports (`crossing.untagged`).
    Untagged,
}

/// Two roads whose centre lines cross without a shared vertex.
#[derive(Debug, Clone, PartialEq)]
pub struct PlannedCrossing {
    /// The crossing point in the plane.
    pub at: P2,
    /// The two edges and the distance of the crossing from each one's
    /// `from` vertex (m).
    pub edges: [(usize, f64); 2],
    pub separation: Separation,
    /// The edge that passes over (`None`: untagged, or two bridges or two
    /// tunnels): a height solve keeps it the clearance above the other
    /// (4.8.10 B3, 4.5 m).
    pub upper: Option<usize>,
}

/// Grid cell of the crossing search (m).
const CROSS_CELL_M: f64 = 25.0;

/// Every place where the centre lines of two edges of `g` cross without a
/// shared vertex, with how they are kept apart: a bridge, a tunnel, a
/// different OSM `layer` (`layer(e)`: the edge's layer, 0 where untagged
/// or unknown), else [`Separation::Untagged`]. Sorted by edges and place
/// (deterministic).
pub fn crossings(g: &RoadGraph, layer: impl Fn(usize) -> i8) -> Vec<PlannedCrossing> {
    use std::collections::HashMap;
    let cell = |v: f64| (v / CROSS_CELL_M).floor() as i64;
    // Every segment by cell: (edge, segment index).
    let mut grid: HashMap<(i64, i64), Vec<(u32, u32)>> = HashMap::new();
    let mut cums: Vec<Vec<f64>> = Vec::with_capacity(g.edges.len());
    for (ei, e) in g.edges.iter().enumerate() {
        let mut cum = Vec::with_capacity(e.points.len());
        let mut s = 0.0;
        for (k, p) in e.points.iter().enumerate() {
            if k > 0 {
                s += norm(sub(*p, e.points[k - 1]));
            }
            cum.push(s);
        }
        cums.push(cum);
        for (k, w) in e.points.windows(2).enumerate() {
            let (lo, hi) = (
                [w[0][0].min(w[1][0]), w[0][1].min(w[1][1])],
                [w[0][0].max(w[1][0]), w[0][1].max(w[1][1])],
            );
            for x in cell(lo[0])..=cell(hi[0]) {
                for z in cell(lo[1])..=cell(hi[1]) {
                    grid.entry((x, z)).or_default().push((ei as u32, k as u32));
                }
            }
        }
    }
    let mut seen: std::collections::HashSet<(u32, u32, u32, u32)> = Default::default();
    let mut out = Vec::new();
    let mut keys: Vec<&(i64, i64)> = grid.keys().collect();
    keys.sort_unstable();
    for key in keys {
        let segs = &grid[key];
        for (i, &(ea, ka)) in segs.iter().enumerate() {
            for &(eb, kb) in &segs[i + 1..] {
                if ea == eb {
                    continue;
                }
                let (ea, ka, eb, kb) = if ea < eb {
                    (ea, ka, eb, kb)
                } else {
                    (eb, kb, ea, ka)
                };
                if !seen.insert((ea, ka, eb, kb)) {
                    continue;
                }
                let (a, b) = (&g.edges[ea as usize], &g.edges[eb as usize]);
                let (a0, a1) = (a.points[ka as usize], a.points[ka as usize + 1]);
                let (b0, b1) = (b.points[kb as usize], b.points[kb as usize + 1]);
                let (da, db) = (sub(a1, a0), sub(b1, b0));
                let den = super::cross(da, db);
                if den.abs() < 1e-12 {
                    continue;
                }
                let w = sub(b0, a0);
                let (s, t) = (super::cross(w, db) / den, super::cross(w, da) / den);
                if !(0.0..=1.0).contains(&s) || !(0.0..=1.0).contains(&t) {
                    continue;
                }
                let at = add(a0, mul(da, s));
                // At a vertex they share: a junction, not a crossing.
                let shared = [a.from, a.to]
                    .iter()
                    .filter(|v| **v == b.from || **v == b.to)
                    .any(|v| norm(sub(g.vertices[v.0 as usize], at)) < 0.5);
                if shared {
                    continue;
                }
                let sa = cums[ea as usize][ka as usize] + s * norm(da);
                let sb = cums[eb as usize][kb as usize] + t * norm(db);
                let (la, lb) = (layer(ea as usize), layer(eb as usize));
                let (ea, eb) = (ea as usize, eb as usize);
                let (separation, upper) = if a.bridge != b.bridge {
                    (Separation::Bridge, Some(if a.bridge { ea } else { eb }))
                } else if a.tunnel != b.tunnel {
                    (Separation::Tunnel, Some(if a.tunnel { eb } else { ea }))
                } else if la != lb {
                    (Separation::Layer, Some(if la > lb { ea } else { eb }))
                } else if a.bridge {
                    (Separation::Bridge, None)
                } else if a.tunnel {
                    (Separation::Tunnel, None)
                } else {
                    (Separation::Untagged, None)
                };
                out.push(PlannedCrossing {
                    at,
                    edges: [(ea, sa), (eb, sb)],
                    separation,
                    upper,
                });
            }
        }
    }
    out.sort_by(|x, y| {
        (x.edges[0].0, x.edges[1].0)
            .cmp(&(y.edges[0].0, y.edges[1].0))
            .then(x.edges[0].1.total_cmp(&y.edges[0].1))
    });
    out
}

#[cfg(test)]
#[path = "plan_tests.rs"]
mod tests;
