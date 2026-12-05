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
//!    ordered round the vertex.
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
pub fn plan_patch(g: &RoadGraph, adj: &[usize], v: usize) -> Result<Patch, &'static str> {
    if adj.len() < 2 {
        return Err("a dead end");
    }
    if adj.len() > PLAN_MAX_ARMS {
        return Err("more than 16 arms");
    }
    let c = g.vertices[v];
    let all: Vec<Result<Raw, &'static str>> =
        adj.iter().map(|&ei| raw_arm(g, c, v, ei)).collect();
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
            {
                return Ok(p);
            }
        }
    }
    union_patch(g, &site, raws)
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
    // Arms that lie on another all the way out to their cap (a fork of a
    // few degrees, two ways drawn on each other) cannot both bound the
    // surface: the one of the higher class (then the wider, then the
    // lower edge) is the surface's arm, the other keeps its strip as it
    // is drawn, along the first.
    let first = clear_mouths(&raws);
    if first.iter().any(|m| !m.1) {
        let mut order: Vec<usize> = (0..raws.len()).collect();
        order.sort_by(|&a, &b| {
            let (ra, rb) = (&raws[a], &raws[b]);
            ra.class
                .cmp(&rb.class)
                .then(rb.half.total_cmp(&ra.half))
                .then(ra.edge.cmp(&rb.edge))
        });
        let mut kept: Vec<usize> = Vec::new();
        for i in order {
            if first[i].1 || !kept.iter().any(|&k| on_arm(&raws[i], first[i].0, &raws[k])) {
                kept.push(i);
            }
        }
        if kept.len() < 2 {
            return Err("its arms lie on each other");
        }
        kept.sort_unstable();
        raws = kept.into_iter().map(|i| raws[i].clone()).collect();
    }
    // Where an arm's mouth still splits another's round the vertex (two
    // arms that part only partly within their caps), or the outline
    // cannot be meshed, the least of the arms in the way keeps its strip
    // as drawn and the others make the surface.
    let prio = |r: &Raw| (r.class, std::cmp::Reverse(OrdF(r.half)), r.edge);
    loop {
        let blocking: Vec<usize> = match union_try(g, site, &raws) {
            Ok(p) => return Ok(p),
            Err(None) => (0..raws.len()).collect(),
            Err(Some(arms)) => (0..raws.len())
                .filter(|&i| arms.contains(&(raws[i].edge, raws[i].at_from)))
                .collect(),
        };
        if raws.len() <= 2 || blocking.is_empty() {
            return Err("the arms' mouths interleave round the vertex");
        }
        let worst = *blocking
            .iter()
            .max_by_key(|&&i| prio(&raws[i]))
            .expect("not empty");
        raws.remove(worst);
    }
}

/// A float ordered for sorting keys (no NaN in the half widths).
#[derive(Debug, Clone, Copy, PartialEq, PartialOrd)]
struct OrdF(f64);
impl Eq for OrdF {}
impl Ord for OrdF {
    fn cmp(&self, o: &Self) -> std::cmp::Ordering {
        self.0.total_cmp(&o.0)
    }
}

/// The union patch of `raws`; `Err(Some(arms))`: the arms (edge, end)
/// whose mouths are split round the vertex, `Err(None)`: the outline
/// could not be meshed.
type Split = Option<Vec<(usize, bool)>>;

fn union_try(g: &RoadGraph, site: &Site, raws: &[Raw]) -> Result<Patch, Split> {
    let c = site.centre;
    let mouths: Vec<f64> = clear_mouths(raws).into_iter().map(|m| m.0).collect();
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
    let outline = match outline_runs(&patch) {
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

/// Whether a corner of arm `r`'s row `m` metres out lies on arm `o`'s
/// carriageway (straight from its vertex along its direction).
fn on_arm(r: &Raw, m: f64, o: &Raw) -> bool {
    let p = add(r.origin, mul(r.dir, m));
    let side = mul(side_pos(r.dir), r.half);
    let end = add(o.origin, mul(o.dir, FORK_MAX_MOUTH_M.min(o.len)));
    [add(p, side), sub(p, side)]
        .iter()
        .any(|&q| seg_dist(q, o.origin, end) < o.half - INSIDE_M)
}

/// Per arm the mouth distance (m) where its strip has cleared every other
/// arm's carriageway (straight from the vertex along its direction), at
/// least the widest other half width, at most [`FORK_MAX_MOUTH_M`] and
/// [`MOUTH_SHARE`] of its edge – and whether it cleared them there.
fn clear_mouths(raws: &[Raw]) -> Vec<(f64, bool)> {
    let n = raws.len();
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
            let on_other = |m: f64| (0..n).filter(|&k| k != i).any(|k| on_arm(r, m, &raws[k]));
            while m < cap && on_other(m) {
                m = (m + EDGE_STEP_M).min(cap);
            }
            (m, !on_other(m))
        })
        .collect()
}

/// The outline of the union of the arms' carriageways from the vertex to
/// their mouths: each arm's two edge lines (straight from its vertex along
/// its direction, then its mouth row) where they lie outside the other
/// arms, and where neighbouring edge lines cross; ordered by the polar
/// angle round the vertex – a star-shaped polygon, because every
/// carriageway reaches the vertex. The mouth rows stay whole, from
/// [`super::Arm::p`] to [`super::Arm::q`].
pub fn union_outline(patch: &Patch) -> Result<Vec<(P2, Option<usize>)>, &'static str> {
    outline_runs(patch).map_err(|_| "the arms' mouths interleave round the vertex")
}

/// [`union_outline`]; `Err`: the arms whose mouths are split round the
/// vertex (and those that split them).
fn outline_runs(patch: &Patch) -> Result<Vec<(P2, Option<usize>)>, Vec<usize>> {
    let c = xz(patch.centre);
    let arms = &patch.arms;
    let n = arms.len();
    // An arm's carriageway: from the vertex straight out to its mouth's
    // centre.
    let inside_other = |q: P2, i: usize| {
        (0..n).filter(|&k| k != i).any(|k| {
            let o = &arms[k];
            seg_dist(q, o.origin, o.centre) < o.half - INSIDE_M
        })
    };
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
        for (corner, k0) in [(p, 0usize), (q, pieces)] {
            let start = add(a.origin, sub(corner, a.centre));
            let len = norm(sub(corner, start));
            let steps = (len / EDGE_STEP_M).ceil().max(1.0) as usize;
            for s in 0..steps {
                let x = add(start, mul(sub(corner, start), s as f64 / steps as f64));
                if !inside_other(x, i) && norm(sub(x, c)) > 0.3 {
                    pts.push((0.0, x, None, k0));
                }
            }
        }
    }
    // Where neighbouring arms' edge lines cross, outside every arm.
    for i in 0..n {
        for j in 0..n {
            if i == j {
                continue;
            }
            let (a, b) = (&arms[i], &arms[j]);
            for (pa, pb) in [(xz(a.q()), xz(b.p())), (xz(a.p()), xz(b.q()))] {
                let la = add(a.origin, sub(pa, a.centre));
                let lb = add(b.origin, sub(pb, b.centre));
                if let Some((x, sa, sb)) = super::intersect(la, a.dir, lb, b.dir)
                    && sa > 0.0
                    && sb > 0.0
                    && sa < a.mouth_m
                    && sb < b.mouth_m
                    && !(0..n)
                        .filter(|&k| k != i && k != j)
                        .any(|k| seg_dist(x, arms[k].origin, arms[k].centre) < arms[k].half - INSIDE_M)
                    && norm(sub(x, c)) > 0.3
                {
                    pts.push((0.0, x, None, 0));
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
