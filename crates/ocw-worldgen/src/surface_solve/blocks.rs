//! The blocks of the joint height solve and their schedule (spec 4.8.10
//! B3, W3; 4.7 *Build profile*).
//!
//! The blocks are defined in a fixed order (by rows of growing z, west to
//! east inside a row): a block sees the heights its predecessors committed
//! and solves the rest of its ring free. That order is the result's
//! definition. Since v9.35 the blocks run on all cores without changing a
//! bit of it: every block's *footprint* – every vertex, edge and junction
//! surface it may read or write – is found first, with nothing committed
//! (the largest set any state can give: a committed height only takes
//! nodes out of a block). Two blocks whose footprints meet run in the
//! fixed order; two that do not meet neither read nor write anything of
//! each other, so they may run at the same time. A block starts once
//! every earlier block whose footprint meets its own has committed – it
//! sees exactly the heights it sees in the fixed order. With one thread
//! ([`Options::threads`] = 1) the blocks run one after the other in the
//! fixed order, as before.

use std::collections::BTreeMap;
use std::sync::{Condvar, Mutex, RwLock};

use super::*;

/// The committed heights.
pub(super) struct Solved {
    /// Per vertex; per edge its whole profile, both ends included (empty:
    /// not solved).
    pub vertex: Vec<Option<f64>>,
    pub interior: Vec<Vec<f64>>,
}

/// Where a node's value comes from in a block.
#[derive(Clone, Copy)]
enum Var {
    Free(u32),
    Fixed(f64),
    Absent,
}

/// The blocks and the inputs by edge, shared by every block.
pub(super) struct Layout {
    minx: f64,
    minz: f64,
    bm: f64,
    bbox: Vec<([f64; 2], [f64; 2])>,
    blocks: BTreeMap<(i64, i64), Vec<usize>>,
    keys: Vec<(i64, i64)>,
    ties_of: Vec<Vec<usize>>,
    ties_at: Vec<Vec<usize>>,
    targets_of: Vec<Vec<usize>>,
    clearances_of: Vec<Vec<usize>>,
    levels_of: Vec<Vec<usize>>,
    held: Vec<bool>,
    width: Vec<f64>,
    base_v: Vec<Option<f64>>,
    pub(super) planes_of: Vec<Vec<u32>>,
}

/// What the blocks committed so far.
pub(super) struct State {
    vertex: Vec<Option<f64>>,
    plane: Vec<Option<[f64; 5]>>,
    interior: Vec<Vec<f64>>,
    edge_done: Vec<bool>,
}

impl State {
    pub(super) fn new(nv: usize, np: usize, ne: usize) -> Self {
        Self {
            vertex: vec![None; nv],
            plane: vec![None; np],
            interior: vec![Vec::new(); ne],
            edge_done: vec![false; ne],
        }
    }
}

/// A block's free nodes: its edges, vertices and surfaces and their
/// variables.
pub(super) struct Sel<'b> {
    pub(super) key: (i64, i64),
    pub(super) own: std::borrow::Cow<'b, [usize]>,
    free: Vec<usize>,
    context: usize,
    n: u32,
    vlist: Vec<usize>,
    plist: Vec<usize>,
    vvar: Vec<u32>,
    pvar: Vec<u32>,
    ebase: Vec<u32>,
    in_block: Vec<bool>,
    /// The border contracts this selection holds (spec 4.7.5 E1; only in
    /// the block-local solve).
    pub(super) pins: Vec<Pin>,
}

/// A border contract as rows of a block-local solve (spec 4.7.5 E1): the
/// vertex's height within `tol` of `height`, and – where the block has one
/// road at the vertex – that road's next sample within `tol` of
/// `height + next.1` (the contract's grade continued into the block).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Pin {
    pub vertex: usize,
    pub height: f64,
    pub tol: f64,
    pub next: Option<(Node, f64)>,
}

/// Every vertex, sample and surface of `own` and `context` free (nothing
/// committed; `context` solved but not committed): the selection of the
/// block-local solve (spec 4.7.5 E1).
/// `plane_ok` says which junction surfaces the unit solves (those wholly
/// in it); the others are absent, their rows left out.
pub(super) fn select_local<'b>(
    m: &Model<'_>,
    lay: &Layout,
    key: (i64, i64),
    own: Vec<usize>,
    context: Vec<usize>,
    plane_ok: &dyn Fn(usize) -> bool,
    pins: Vec<Pin>,
) -> Sel<'b> {
    let g = m.g;
    let (ne, nv, np) = (g.edges.len(), g.vertices.len(), m.plan.junctions.len());
    let mut vvar = vec![u32::MAX; nv];
    let mut pvar = vec![u32::MAX; np];
    let mut ebase = vec![u32::MAX; ne];
    let mut in_block = vec![false; ne];
    let mut n = 0u32;
    let mut vlist: Vec<usize> = Vec::new();
    let mut plist: Vec<usize> = Vec::new();
    let touch_v = |v: usize, vvar: &mut Vec<u32>, n: &mut u32, vlist: &mut Vec<usize>| {
        if vvar[v] == u32::MAX {
            vvar[v] = *n;
            *n += 1;
            vlist.push(v);
        }
    };
    let add_plane = |j: usize, pvar: &mut Vec<u32>, n: &mut u32, plist: &mut Vec<usize>| {
        if pvar[j] == u32::MAX && plane_ok(j) {
            pvar[j] = *n;
            *n += m.plan.junctions[j].kind.unknowns() as u32;
            plist.push(j);
        }
    };
    let mut free: Vec<usize> = own.iter().chain(&context).copied().collect();
    free.sort_unstable();
    free.dedup();
    for &e in &free {
        in_block[e] = true;
        let edge = &g.edges[e];
        touch_v(edge.from.0 as usize, &mut vvar, &mut n, &mut vlist);
        touch_v(edge.to.0 as usize, &mut vvar, &mut n, &mut vlist);
        let k = m.n(e).saturating_sub(2);
        if k > 0 {
            ebase[e] = n;
            n += k as u32;
        }
        for &j in &lay.planes_of[e] {
            add_plane(j as usize, &mut pvar, &mut n, &mut plist);
        }
    }
    for &v in &vlist {
        if let Some(j) = m.plan_of[v] {
            add_plane(j as usize, &mut pvar, &mut n, &mut plist);
        }
    }
    plist.sort_unstable();
    for &j in &plist {
        for &mv in &m.plan.junctions[j].members {
            touch_v(mv as usize, &mut vvar, &mut n, &mut vlist);
        }
    }
    Sel {
        key,
        free,
        own: std::borrow::Cow::Owned(own),
        context: context.len(),
        n,
        vlist,
        plist,
        vvar,
        pvar,
        ebase,
        in_block,
        pins,
    }
}

pub(super) fn layout(m: &Model<'_>, opt: &Options) -> Layout {
    let g = m.g;
    let ne = g.edges.len();
    let nv = g.vertices.len();
    // Blocks by the edges' middles.
    let (mut minx, mut minz) = (f64::INFINITY, f64::INFINITY);
    for p in &g.vertices {
        minx = minx.min(p[0]);
        minz = minz.min(p[1]);
    }
    if !minx.is_finite() {
        minx = 0.0;
        minz = 0.0;
    }
    if let Some([ax, az]) = opt.anchor {
        (minx, minz) = (ax, az);
    }
    let bm = opt.block_m.max(1.0);
    let mut bbox = Vec::with_capacity(ne);
    let mut blocks: BTreeMap<(i64, i64), Vec<usize>> = BTreeMap::new();
    for (e, edge) in g.edges.iter().enumerate() {
        let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
        for p in &edge.points {
            lo = [lo[0].min(p[0]), lo[1].min(p[1])];
            hi = [hi[0].max(p[0]), hi[1].max(p[1])];
        }
        bbox.push((lo, hi));
        let (a, b) = (
            g.vertices[edge.from.0 as usize],
            g.vertices[edge.to.0 as usize],
        );
        let mid = [0.5 * (a[0] + b[0]), 0.5 * (a[1] + b[1])];
        let key = (
            ((mid[1] - minz) / bm).floor() as i64,
            ((mid[0] - minx) / bm).floor() as i64,
        );
        blocks.entry(key).or_default().push(e);
    }
    // Ties and targets by edge, ties by vertex.
    let mut ties_of: Vec<Vec<usize>> = vec![Vec::new(); ne];
    let mut ties_at: Vec<Vec<usize>> = vec![Vec::new(); nv];
    for (k, t) in m.ties.iter().enumerate() {
        if t.onto < ne && (t.vertex as usize) < nv {
            ties_of[t.onto].push(k);
            ties_at[t.vertex as usize].push(k);
        }
    }
    let mut targets_of: Vec<Vec<usize>> = vec![Vec::new(); ne];
    for (k, t) in m.targets.iter().enumerate() {
        if t.edge < ne {
            targets_of[t.edge].push(k);
        }
    }
    let mut clearances_of: Vec<Vec<usize>> = vec![Vec::new(); ne];
    for (k, c) in m.clearances.iter().enumerate() {
        if c.upper.0 < ne && c.lower.0 < ne {
            clearances_of[c.upper.0].push(k);
            clearances_of[c.lower.0].push(k);
        }
    }
    let mut levels_of: Vec<Vec<usize>> = vec![Vec::new(); ne];
    for (k, l) in m.levels.iter().enumerate() {
        if l.a.0 < ne && l.b.0 < ne {
            levels_of[l.a.0].push(k);
            levels_of[l.b.0].push(k);
        }
    }
    // The edges the bound holds: those with level rows and their
    // neighbours (a road dragged at its end drags the next one), and the
    // base heights of their vertices. A held edge may move up to 2 m if it
    // is no heavier than a minor road of the rows on it or beside it (it
    // takes the ramp), else as little as a main road's cap.
    let mut held = vec![false; ne];
    let mut width = vec![MAIN_CAP_M; ne];
    let mut base_v: Vec<Option<f64>> = vec![None; nv];
    if let Some(base) = m.base {
        let mut taker = vec![0.0f64; ne];
        for l in m.levels.iter().filter(|l| l.a.0 < ne && l.b.0 < ne) {
            let w = class_weight(g.edges[l.a.0].class);
            for e in [l.a.0, l.b.0] {
                held[e] = true;
                taker[e] = taker[e].max(w);
            }
            let edge = &g.edges[l.a.0];
            for v in [edge.from.0 as usize, edge.to.0 as usize] {
                for &f in &m.adj[v] {
                    taker[f] = taker[f].max(w);
                }
            }
        }
        for e in (0..ne).filter(|&e| !levels_of[e].is_empty()) {
            let edge = &g.edges[e];
            for v in [edge.from.0 as usize, edge.to.0 as usize] {
                for &f in &m.adj[v] {
                    held[f] = true;
                }
            }
        }
        for e in 0..ne {
            if class_weight(g.edges[e].class) <= taker[e] {
                width[e] = crate::junction_heights::MAX_STEP_M;
            }
        }
        for (e, edge) in g.edges.iter().enumerate() {
            let (b, n) = (&base[e], m.n(e));
            if held[e] && b.len() == n && n > 0 {
                base_v[edge.from.0 as usize].get_or_insert(b[0]);
                base_v[edge.to.0 as usize].get_or_insert(b[n - 1]);
            } else {
                held[e] = false;
            }
        }
    }
    // Planes touching each edge.
    let mut planes_of: Vec<Vec<u32>> = vec![Vec::new(); ne];
    for (j, jp) in m.plan.junctions.iter().enumerate() {
        for e in jp
            .arms
            .iter()
            .map(|a| a.edge)
            .chain(jp.inner.iter().copied())
        {
            if e < ne && !planes_of[e].contains(&(j as u32)) {
                planes_of[e].push(j as u32);
            }
        }
    }
    let keys = blocks.keys().copied().collect();
    Layout {
        minx,
        minz,
        bm,
        bbox,
        blocks,
        keys,
        ties_of,
        ties_at,
        targets_of,
        clearances_of,
        levels_of,
        held,
        width,
        base_v,
        planes_of,
    }
}

/// The free nodes of block `key` given what is committed.
fn select<'b>(
    m: &Model<'_>,
    lay: &'b Layout,
    opt: &Options,
    st: &State,
    key: (i64, i64),
) -> Sel<'b> {
    let g = m.g;
    let (ne, nv, np) = (g.edges.len(), g.vertices.len(), m.plan.junctions.len());
    let own = &lay.blocks[&key][..];
    let (z0, x0) = (
        lay.minz + key.0 as f64 * lay.bm,
        lay.minx + key.1 as f64 * lay.bm,
    );
    let (lo, hi) = (
        [x0 - opt.ring_m, z0 - opt.ring_m],
        [x0 + lay.bm + opt.ring_m, z0 + lay.bm + opt.ring_m],
    );
    // The free edges: own, and the context not solved yet.
    let mut free: Vec<usize> = own.to_vec();
    let mut context = 0;
    for dz in -1..=1 {
        for dx in -1..=1 {
            if dz == 0 && dx == 0 {
                continue;
            }
            let Some(list) = lay.blocks.get(&(key.0 + dz, key.1 + dx)) else {
                continue;
            };
            for &e in list {
                let (a, b) = lay.bbox[e];
                if st.edge_done[e] || b[0] < lo[0] || b[1] < lo[1] || a[0] > hi[0] || a[1] > hi[1] {
                    continue;
                }
                free.push(e);
                context += 1;
            }
        }
    }
    free.sort_unstable();
    let mut in_block = vec![false; ne];
    for &e in &free {
        in_block[e] = true;
    }
    // Variables: vertices, samples, planes.
    let mut vvar = vec![u32::MAX; nv];
    let mut pvar = vec![u32::MAX; np];
    let mut ebase = vec![u32::MAX; ne];
    let mut n = 0u32;
    let mut vlist: Vec<usize> = Vec::new();
    let mut plist: Vec<usize> = Vec::new();
    let touch_v = |v: usize, vvar: &mut Vec<u32>, n: &mut u32, vlist: &mut Vec<usize>| {
        if st.vertex[v].is_none() && vvar[v] == u32::MAX {
            vvar[v] = *n;
            *n += 1;
            vlist.push(v);
        }
    };
    for &e in &free {
        let edge = &g.edges[e];
        touch_v(edge.from.0 as usize, &mut vvar, &mut n, &mut vlist);
        touch_v(edge.to.0 as usize, &mut vvar, &mut n, &mut vlist);
        let k = m.n(e).saturating_sub(2);
        if k > 0 {
            ebase[e] = n;
            n += k as u32;
        }
        for &j in &lay.planes_of[e] {
            let j = j as usize;
            if st.plane[j].is_none() && pvar[j] == u32::MAX {
                pvar[j] = n;
                n += m.plan.junctions[j].kind.unknowns() as u32;
                plist.push(j);
            }
        }
    }
    for &v in &vlist {
        if let Some(j) = m.plan_of[v] {
            let j = j as usize;
            if st.plane[j].is_none() && pvar[j] == u32::MAX {
                pvar[j] = n;
                n += m.plan.junctions[j].kind.unknowns() as u32;
                plist.push(j);
            }
        }
    }
    plist.sort_unstable();
    for &j in &plist {
        for &mv in &m.plan.junctions[j].members {
            touch_v(mv as usize, &mut vvar, &mut n, &mut vlist);
        }
    }
    Sel {
        key,
        own: std::borrow::Cow::Borrowed(own),
        free,
        context,
        n,
        vlist,
        plist,
        vvar,
        pvar,
        ebase,
        in_block,
        pins: Vec::new(),
    }
}

fn var(st: &State, sel: &Sel<'_>, node: Node) -> Var {
    match node {
        Node::V(v) => {
            let v = v as usize;
            if let Some(h) = st.vertex[v] {
                Var::Fixed(h)
            } else if sel.vvar[v] != u32::MAX {
                Var::Free(sel.vvar[v])
            } else {
                Var::Absent
            }
        }
        Node::S(e, i) => {
            let e = e as usize;
            if st.edge_done[e] {
                Var::Fixed(st.interior[e][i as usize])
            } else if sel.in_block[e] {
                Var::Free(sel.ebase[e] + i - 1)
            } else {
                Var::Absent
            }
        }
        Node::P(j, k) => {
            let j = j as usize;
            if let Some(s) = st.plane[j] {
                Var::Fixed(s[k as usize])
            } else if sel.pvar[j] != u32::MAX {
                Var::Free(sel.pvar[j] + u32::from(k))
            } else {
                Var::Absent
            }
        }
    }
}

/// Where the rows and squares of a block go: kept for its problem, or
/// read for its footprint and dropped (`flush` is called between the
/// groups, never inside one).
trait Sink {
    fn flush(&mut self, rows: &mut Vec<RowDef>, squares: &mut Vec<SquareDef>);
}

/// Keeps every row.
struct Keep;

impl Sink for Keep {
    fn flush(&mut self, _: &mut Vec<RowDef>, _: &mut Vec<SquareDef>) {}
}

/// The block's rows and squares in their fixed order; returns the
/// surfaces whose rows it holds.
fn rows_of(
    m: &Model<'_>,
    lay: &Layout,
    sel: &Sel<'_>,
    rows: &mut Vec<RowDef>,
    squares: &mut Vec<SquareDef>,
    sink: &mut impl Sink,
) -> Vec<usize> {
    let g = m.g;
    let free = &sel.free;
    for &e in free {
        let first = rows.len();
        m.edge_rows(e, rows, squares);
        if lay.held[e] {
            m.hold_edge(e, first, &lay.base_v, lay.width[e], rows);
        }
        sink.flush(rows, squares);
    }
    // The bound's vertices (once each).
    let mut hv: Vec<usize> = Vec::new();
    for &e in free.iter().filter(|&&e| lay.held[e]) {
        hv.push(g.edges[e].from.0 as usize);
        hv.push(g.edges[e].to.0 as usize);
    }
    hv.sort_unstable();
    hv.dedup();
    for v in hv {
        if let Some(b) = lay.base_v[v] {
            let mut lin = Lin::default();
            lin.add(Node::V(v as u32), 1.0);
            let owner = m.adj[v].iter().copied().find(|&e| lay.held[e]).unwrap_or(0);
            // The narrowest of its held roads' bounds.
            let wv = m.adj[v]
                .iter()
                .filter(|&&e| lay.held[e])
                .map(|&e| lay.width[e])
                .fold(crate::junction_heights::MAX_STEP_M, f64::min);
            rows.push(RowDef {
                lin,
                lo: b - wv,
                hi: b + wv,
                kind: Kind::Bound,
                owner: Owner::Held(owner as u32),
            });
        }
    }
    sink.flush(rows, squares);
    let mut vseen: Vec<usize> = Vec::new();
    for &e in free {
        let edge = &g.edges[e];
        vseen.push(edge.from.0 as usize);
        vseen.push(edge.to.0 as usize);
    }
    vseen.sort_unstable();
    vseen.dedup();
    for &v in &vseen {
        m.vertex_rows(v, rows);
        sink.flush(rows, squares);
    }
    // The border contracts (spec 4.7.5 E1): hard rows, the height and
    // the grade into the block.
    for p in &sel.pins {
        let owner = Owner::Vertex(p.vertex as u32);
        let mut lin = Lin::default();
        lin.add(Node::V(p.vertex as u32), 1.0);
        rows.push(RowDef {
            lin,
            lo: p.height - p.tol,
            hi: p.height + p.tol,
            kind: Kind::Pin,
            owner,
        });
        if let Some((node, rise)) = p.next {
            let mut lin = Lin::default();
            lin.add(node, 1.0).add(Node::V(p.vertex as u32), -1.0);
            rows.push(RowDef {
                lin,
                lo: rise - p.tol,
                hi: rise + p.tol,
                kind: Kind::Pin,
                owner,
            });
        }
    }
    sink.flush(rows, squares);
    // Every surface the block touches, solved already or not: a fixed
    // plane still holds the free samples of its arms.
    let mut relevant: Vec<usize> = sel.plist.clone();
    for &e in free {
        relevant.extend(lay.planes_of[e].iter().map(|&j| j as usize));
    }
    for &v in &vseen {
        relevant.extend(m.plan_of[v].map(|j| j as usize));
    }
    relevant.sort_unstable();
    relevant.dedup();
    for &j in &relevant {
        m.plane_rows(j, rows);
        sink.flush(rows, squares);
    }
    // A quadratic surface bends only as far as its roads ask.
    for &j in &sel.plist {
        if m.plan.junctions[j].kind == SurfaceKind::Quadratic {
            for k in 2..5u8 {
                let mut lin = Lin::default();
                lin.add(Node::P(j as u32, k), 1.0);
                squares.push(SquareDef {
                    lin,
                    target: 0.0,
                    weight: QUAD_WEIGHT,
                });
            }
        }
    }
    // Vertex data.
    for &v in &sel.vlist {
        let mut lin = Lin::default();
        lin.add(Node::V(v as u32), 1.0);
        squares.push(SquareDef {
            lin,
            target: m.ref_v[v],
            weight: m.weight_v[v].max(1.0),
        });
    }
    sink.flush(rows, squares);
    // Ties (once each).
    let mut tie_list: Vec<usize> = Vec::new();
    for &e in free {
        tie_list.extend_from_slice(&lay.ties_of[e]);
    }
    for &v in &sel.vlist {
        tie_list.extend_from_slice(&lay.ties_at[v]);
    }
    tie_list.sort_unstable();
    tie_list.dedup();
    for k in tie_list {
        let t = m.ties[k];
        let mut lin = Lin::default();
        lin.add(Node::V(t.vertex), 1.0);
        m.height_lin(t.onto, t.along, &mut lin, -1.0);
        rows.push(RowDef {
            lin,
            lo: 0.0,
            hi: 0.0,
            kind: Kind::Tie,
            owner: Owner::Vertex(t.vertex),
        });
    }
    for &e in free {
        for &k in &lay.targets_of[e] {
            let t = m.targets[k];
            let mut lin = Lin::default();
            m.height_lin(e, t.arc, &mut lin, 1.0);
            squares.push(SquareDef {
                lin,
                target: t.height,
                weight: TARGET_WEIGHT,
            });
        }
    }
    sink.flush(rows, squares);
    // Clearances at grade-separated crossings (once each; elastic, by
    // the heavier road's weight: where fixed heights leave no room the
    // shortfall is listed, never infeasible).
    let mut clear_list: Vec<usize> = Vec::new();
    for &e in free {
        clear_list.extend_from_slice(&lay.clearances_of[e]);
    }
    clear_list.sort_unstable();
    clear_list.dedup();
    for k in clear_list {
        let c = m.clearances[k];
        let mut lin = Lin::default();
        m.height_lin(c.upper.0, c.upper.1, &mut lin, 1.0);
        m.height_lin(c.lower.0, c.lower.1, &mut lin, -1.0);
        let heavier =
            if class_weight(g.edges[c.upper.0].class) >= class_weight(g.edges[c.lower.0].class) {
                c.upper.0
            } else {
                c.lower.0
            };
        // 2 cm over what it needs: the ADMM ends within about 1 cm of
        // a row's bound (Liechtenstein: one crossing 1.1 cm short).
        rows.push(RowDef {
            lin,
            lo: c.min_m + CLEARANCE_MARGIN_M,
            hi: f64::INFINITY,
            kind: Kind::Clearance,
            owner: Owner::Edge(heavier as u32),
        });
    }
    sink.flush(rows, squares);
    // Touching roads at one height (W2c junction heights; once each;
    // elastic, by the heavier road's weight: the minor road's own
    // grade gives way first – it takes the ramp – and where fixed
    // heights leave no room the step is listed, never infeasible).
    let mut level_list: Vec<usize> = Vec::new();
    for &e in free {
        level_list.extend_from_slice(&lay.levels_of[e]);
    }
    level_list.sort_unstable();
    level_list.dedup();
    for k in level_list {
        let l = m.levels[k];
        let mut lin = Lin::default();
        m.height_lin(l.a.0, l.a.1, &mut lin, 1.0);
        m.height_lin(l.b.0, l.b.1, &mut lin, -1.0);
        let heavier = if class_weight(g.edges[l.a.0].class) >= class_weight(g.edges[l.b.0].class) {
            l.a.0
        } else {
            l.b.0
        };
        let tol = crate::junction_heights::LEVEL_TOL_M;
        rows.push(RowDef {
            lin,
            lo: -tol,
            hi: tol,
            kind: Kind::Level,
            owner: Owner::Edge(heavier as u32),
        });
    }
    sink.flush(rows, squares);
    relevant
}

/// Everything a block may read or write: vertices, edges, surfaces
/// (sorted).
#[derive(Debug, Default, PartialEq)]
struct Footprint {
    vertices: Vec<u32>,
    edges: Vec<u32>,
    planes: Vec<u32>,
}

/// Collects the nodes of the rows and squares it is given.
struct Nodes {
    v: Vec<bool>,
    e: Vec<bool>,
    p: Vec<bool>,
}

impl Nodes {
    fn mark(&mut self, lin: &Lin) {
        for &(node, _) in &lin.terms {
            match node {
                Node::V(v) => self.v[v as usize] = true,
                Node::S(e, _) => self.e[e as usize] = true,
                Node::P(j, _) => self.p[j as usize] = true,
            }
        }
    }
}

impl Sink for Nodes {
    fn flush(&mut self, rows: &mut Vec<RowDef>, squares: &mut Vec<SquareDef>) {
        for r in rows.drain(..) {
            self.mark(&r.lin);
        }
        for s in squares.drain(..) {
            self.mark(&s.lin);
        }
    }
}

/// Block `key`'s footprint: its nodes with nothing committed (`empty`) –
/// the most any state gives it.
fn footprint(
    m: &Model<'_>,
    lay: &Layout,
    opt: &Options,
    empty: &State,
    key: (i64, i64),
) -> Footprint {
    let g = m.g;
    let sel = select(m, lay, opt, empty, key);
    let mut nodes = Nodes {
        v: vec![false; g.vertices.len()],
        e: vec![false; g.edges.len()],
        p: vec![false; m.plan.junctions.len()],
    };
    let (mut rows, mut squares) = (Vec::new(), Vec::new());
    let relevant = rows_of(m, lay, &sel, &mut rows, &mut squares, &mut nodes);
    for &v in &sel.vlist {
        nodes.v[v] = true;
    }
    for &e in &sel.free {
        nodes.e[e] = true;
        // The values a block commits for its own edges (and reports).
        let edge = &g.edges[e];
        nodes.v[edge.from.0 as usize] = true;
        nodes.v[edge.to.0 as usize] = true;
    }
    for &j in sel.plist.iter().chain(&relevant) {
        nodes.p[j] = true;
    }
    let list = |b: &[bool]| -> Vec<u32> {
        b.iter()
            .enumerate()
            .filter(|p| *p.1)
            .map(|p| p.0 as u32)
            .collect()
    };
    Footprint {
        vertices: list(&nodes.v),
        edges: list(&nodes.e),
        planes: list(&nodes.p),
    }
}

/// A block's problem, ready for the solver.
pub(super) struct Prepared<'b> {
    sel: Sel<'b>,
    pub(super) prob: qp::Problem,
    kinds: Vec<(Kind, Owner)>,
    slack_of: Vec<u32>,
    placed: Vec<[f64; 2]>,
    nu: usize,
    n_rows: usize,
}

/// What a block commits, and its part of the report.
pub(super) struct BlockOut {
    pub(super) v_values: Vec<(usize, f64)>,
    pub(super) p_values: Vec<(usize, [f64; 5])>,
    pub(super) s_values: Vec<(usize, Vec<f64>)>,
    pub(super) stats: Stats,
}

fn prepare<'b>(
    m: &Model<'_>,
    lay: &'b Layout,
    opt: &Options,
    st: &State,
    key: (i64, i64),
) -> Prepared<'b> {
    let sel = select(m, lay, opt, st, key);
    prepare_sel(m, lay, st, sel)
}

pub(super) fn prepare_sel<'b>(
    m: &Model<'_>,
    lay: &Layout,
    st: &State,
    sel: Sel<'b>,
) -> Prepared<'b> {
    let g = m.g;
    let (mut rows, mut squares) = (Vec::new(), Vec::new());
    rows_of(m, lay, &sel, &mut rows, &mut squares, &mut Keep);
    // The caps (an extra unknown per capped free height).
    let mut caps: Vec<(u32, f64)> = Vec::new();
    for &v in &sel.vlist {
        if m.vertex_capped(v) {
            caps.push((sel.vvar[v], m.weight_v[v].max(1.0)));
        }
    }
    for &e in &sel.free {
        if sel.ebase[e] == u32::MAX {
            continue;
        }
        let w = class_weight(g.edges[e].class);
        for i in 1..m.n(e) - 1 {
            if m.capped(e, i) {
                caps.push((sel.ebase[e] + i as u32 - 1, w));
            }
        }
    }
    let n_main = sel.n as usize;
    // Elastic inequality rows (grades, curvature, junction changes,
    // cross slopes): a slack each, its square weighted far above the
    // roads' own profiles – the limits hold wherever they can, and
    // where they cannot all hold (fixed heights too far apart) the
    // stretch is relaxed and listed, never infeasible. The equalities
    // (surfaces, decks, ties) always hold together (all flat does).
    let mut slack_of: Vec<u32> = Vec::new();
    let mut n_slack = 0u32;
    let mut row_info: Vec<(f64, [f64; 2])> = Vec::with_capacity(rows.len());
    for r in &rows {
        let soft = matches!(
            r.kind,
            Kind::Grade
                | Kind::Curvature
                | Kind::Junction
                | Kind::CrossSlope
                | Kind::Clearance
                | Kind::Level
                | Kind::Bound
        );
        let w = match r.owner {
            // R2 (W2c (1)): a connecting road's grade and curvature are
            // goals that give way – it takes the whole height between
            // the roads it joins (a steep ramp) before they move.
            Owner::Edge(e)
                if m.connector[e as usize]
                    && matches!(r.kind, Kind::Grade | Kind::Curvature | Kind::Junction) =>
            {
                class_weight(g.edges[e as usize].class) * CONNECTOR_YIELD
            }
            Owner::Edge(e) => class_weight(g.edges[e as usize].class),
            Owner::Held(_) => HOLD_WEIGHT,
            Owner::Vertex(v) => m.weight_v[v as usize].max(1.0),
            Owner::Plane(j) => m.weight_v[m.plan.junctions[j as usize].vertex as usize].max(1.0),
        };
        let at = r
            .lin
            .terms
            .first()
            .map_or([0.0, 0.0], |&(node, _)| match node {
                Node::S(e, i) => m.samples[e as usize].pos[i as usize],
                Node::V(v) => g.vertices[v as usize],
                Node::P(j, _) => g.vertices[m.plan.junctions[j as usize].vertex as usize],
            });
        row_info.push((if soft { w } else { 0.0 }, at));
    }
    let soft_count = row_info.iter().filter(|r| r.0 > 0.0).count();
    let nu = n_main + caps.len() + soft_count;
    // Assemble the problem in deviations x = h − reference.
    let mut prob = qp::Problem {
        n: nu,
        q: vec![0.0; nu],
        a: qp::Rows::new(),
        ..Default::default()
    };
    let mut kinds: Vec<(Kind, Owner)> = Vec::new();
    let resolve = |lin: &Lin, terms: &mut Vec<(u32, f64)>| -> Option<f64> {
        terms.clear();
        let mut c = 0.0;
        for &(node, coef) in &lin.terms {
            match var(st, &sel, node) {
                Var::Free(k) => {
                    terms.push((k, coef));
                    c += coef * m.reference(node);
                }
                Var::Fixed(h) => c += coef * h,
                Var::Absent => return None,
            }
        }
        Some(c)
    };
    let mut terms = Vec::new();
    let mut placed: Vec<[f64; 2]> = Vec::new();
    let slack_base = (n_main + caps.len()) as u32;
    for (r, &(w, at)) in rows.iter().zip(&row_info) {
        let Some(c) = resolve(&r.lin, &mut terms) else {
            continue;
        };
        if terms.is_empty() {
            continue;
        }
        if w > 0.0 {
            let sv = slack_base + n_slack;
            n_slack += 1;
            terms.push((sv, -1.0));
            prob.p.push((sv, sv, 2.0 * SOFT_WEIGHT * w));
            slack_of.push(sv);
        } else {
            slack_of.push(u32::MAX);
        }
        prob.a.push(terms.iter().copied());
        prob.l.push(r.lo - c);
        prob.u.push(r.hi - c);
        kinds.push((r.kind, r.owner));
        placed.push(at);
    }
    prob.n = (slack_base + n_slack) as usize;
    prob.q.truncate(prob.n);
    for s in &squares {
        let Some(c) = resolve(&s.lin, &mut terms) else {
            continue;
        };
        if terms.is_empty() {
            continue;
        }
        // w (aᵀx + b)²: P += 2w a aᵀ, q += 2w b a.
        let b = c - s.target;
        for (x, &(k1, c1)) in terms.iter().enumerate() {
            prob.q[k1 as usize] += 2.0 * s.weight * b * c1;
            for (y, &(k2, c2)) in terms.iter().enumerate().skip(x) {
                let mut v = 2.0 * s.weight * c1 * c2;
                if y != x && k1 == k2 {
                    v += v;
                }
                prob.p.push((k1, k2, v));
            }
        }
    }
    for (k, &(xv, w)) in caps.iter().enumerate() {
        let a = (n_main + k) as u32;
        let wc = 2.0 * CAP_WEIGHT * w;
        prob.p.push((xv, xv, wc));
        prob.p.push((a, a, wc));
        prob.p.push((xv, a, -wc));
        prob.a.push([(a, 1.0)]);
        prob.l.push(-MAIN_CAP_M);
        prob.u.push(MAIN_CAP_M);
        kinds.push((Kind::Grade, Owner::Vertex(u32::MAX)));
        slack_of.push(u32::MAX);
        placed.push([0.0, 0.0]);
    }
    let n_rows = prob.m();
    drop(rows);
    drop(squares);
    Prepared {
        sel,
        prob,
        kinds,
        slack_of,
        placed,
        nu,
        n_rows,
    }
}

/// The block's values from the solution, and its report.
pub(super) fn finish(
    m: &Model<'_>,
    st: &State,
    prep: Prepared<'_>,
    sol: &qp::Solution,
    tb: std::time::Instant,
) -> BlockOut {
    let Prepared {
        sel,
        prob,
        kinds,
        slack_of,
        placed,
        nu,
        n_rows,
    } = prep;
    let g = m.g;
    let own = &sel.own[..];
    let mut stats = Stats::default();
    // Values of the free heights.
    let value = |node: Node| -> f64 {
        match var(st, &sel, node) {
            Var::Free(k) => match node {
                Node::P(..) => sol.x[k as usize],
                _ => m.reference(node) + sol.x[k as usize],
            },
            Var::Fixed(h) => h,
            Var::Absent => m.reference(node),
        }
    };
    // Commit: own edges' samples, their vertices, the planes of those.
    let mut newly_v: Vec<usize> = Vec::new();
    let mut v_values: Vec<(usize, f64)> = Vec::new();
    let mut s_values: Vec<(usize, Vec<f64>)> = Vec::new();
    for &e in own {
        let nn = m.n(e);
        let mut p = Vec::with_capacity(nn);
        for i in 0..nn {
            p.push(round_mm(value(m.node(e, i))));
        }
        s_values.push((e, p));
        let edge = &g.edges[e];
        for v in [edge.from.0 as usize, edge.to.0 as usize] {
            if st.vertex[v].is_none() && !newly_v.contains(&v) {
                newly_v.push(v);
                v_values.push((v, round_mm(value(Node::V(v as u32)))));
            }
        }
    }
    let mut p_values: Vec<(usize, [f64; 5])> = Vec::new();
    for &j in &sel.plist {
        let v0 = m.plan.junctions[j].vertex as usize;
        if newly_v.contains(&v0) {
            let mut s = [0.0; 5];
            for (k, x) in s
                .iter_mut()
                .enumerate()
                .take(m.plan.junctions[j].kind.unknowns())
            {
                *x = (value(Node::P(j as u32, k as u8)) * 1e6).round() / 1e6;
            }
            p_values.push((j, s));
        }
    }
    // Report: rows violated, owned by what this block commits.
    for (r, &(kind, owner)) in kinds.iter().enumerate() {
        if owner == Owner::Vertex(u32::MAX) {
            continue;
        }
        let mine = match owner {
            Owner::Edge(e) | Owner::Held(e) => own.binary_search(&(e as usize)).is_ok(),
            Owner::Vertex(v) => newly_v.contains(&(v as usize)),
            Owner::Plane(j) => p_values.iter().any(|p| p.0 == j as usize),
        };
        if !mine {
            continue;
        }
        // The row without its slack.
        let ax = sol.ax[r]
            + if slack_of[r] != u32::MAX {
                sol.x[slack_of[r] as usize]
            } else {
                0.0
            };
        let over = (prob.l[r] - ax).max(ax - prob.u[r]);
        if over > VIOLATION_M {
            let s = stats.violated.entry(kind.name()).or_insert((0, 0.0));
            s.0 += 1;
            s.1 = f64::max(s.1, over);
            stats.relaxed.push(Relaxed {
                kind: kind.name(),
                at: placed[r],
                over,
            });
        }
    }
    for &e in own {
        for i in 1..m.n(e).saturating_sub(1) {
            let node = m.node(e, i);
            if let Var::Free(k) = var(st, &sel, node) {
                let x = sol.x[k as usize].abs();
                stats.moved_max_m = stats.moved_max_m.max(x);
                if x > 1.0 {
                    stats.worst_moves.push(Moved {
                        edge: e,
                        at_m: m.samples[e].arcs[i],
                        moved_m: sol.x[k as usize],
                        capped: m.capped(e, i),
                    });
                }
                if m.capped(e, i) {
                    stats.main_moved_max_m = stats.main_moved_max_m.max(x);
                    if x > MAIN_CAP_M + 0.01 {
                        stats.main_over_cap += 1;
                    }
                }
            }
        }
    }
    for &(v, _) in &v_values {
        if let Var::Free(k) = var(st, &sel, Node::V(v as u32)) {
            let x = sol.x[k as usize].abs();
            stats.moved_max_m = stats.moved_max_m.max(x);
            if m.vertex_capped(v) {
                stats.main_moved_max_m = stats.main_moved_max_m.max(x);
                if x > MAIN_CAP_M + 0.01 {
                    stats.main_over_cap += 1;
                }
            }
        }
    }
    stats.blocks.push(BlockStats {
        block: sel.key,
        own_edges: own.len(),
        context_edges: sel.context,
        unknowns: nu,
        rows: n_rows,
        nnz_l: sol.nnz_l,
        iterations: sol.iterations,
        factorisations: sol.factorisations,
        solved: sol.status == qp::Status::Solved,
        prim_res: sol.prim_res,
        seconds: tb.elapsed().as_secs_f64(),
    });
    BlockOut {
        v_values,
        p_values,
        s_values,
        stats,
    }
}

impl State {
    fn commit(&mut self, out: &mut BlockOut) {
        for &(v, h) in &out.v_values {
            self.vertex[v] = Some(h);
        }
        for &(j, s) in &out.p_values {
            self.plane[j] = Some(s);
        }
        for (e, p) in out.s_values.drain(..) {
            self.interior[e] = p;
            self.edge_done[e] = true;
        }
    }
}

/// One block from start to commit-ready.
fn run_block(
    m: &Model<'_>,
    lay: &Layout,
    opt: &Options,
    st: &RwLock<State>,
    key: (i64, i64),
) -> BlockOut {
    let tb = std::time::Instant::now();
    let prep = prepare(m, lay, opt, &st.read().expect("state"), key);
    let sol = qp::solve(&prep.prob, &opt.qp);
    finish(m, &st.read().expect("state"), prep, &sol, tb)
}

/// Adds a block's report to the solve's (in the blocks' fixed order).
pub(super) fn merge(stats: &mut Stats, part: Stats) {
    for (k, (c, w)) in part.violated {
        let s = stats.violated.entry(k).or_insert((0, 0.0));
        s.0 += c;
        s.1 = f64::max(s.1, w);
    }
    stats.relaxed.extend(part.relaxed);
    stats.worst_moves.extend(part.worst_moves);
    stats.moved_max_m = stats.moved_max_m.max(part.moved_max_m);
    stats.main_moved_max_m = stats.main_moved_max_m.max(part.main_moved_max_m);
    stats.main_over_cap += part.main_over_cap;
    stats.blocks.extend(part.blocks);
}

/// For every block, the earlier blocks it must wait for: the last earlier
/// block whose footprint holds each of its nodes.
fn dependencies(fps: &[Footprint], nv: usize, ne: usize, np: usize) -> Vec<Vec<usize>> {
    let (mut lv, mut le, mut lp) = (vec![u32::MAX; nv], vec![u32::MAX; ne], vec![u32::MAX; np]);
    let mut deps = Vec::with_capacity(fps.len());
    for (b, fp) in fps.iter().enumerate() {
        let mut d: Vec<usize> = Vec::new();
        for (last, items) in [
            (&mut lv, &fp.vertices),
            (&mut le, &fp.edges),
            (&mut lp, &fp.planes),
        ] {
            for &i in items {
                let i = i as usize;
                if last[i] != u32::MAX {
                    d.push(last[i] as usize);
                }
                last[i] = b as u32;
            }
        }
        d.sort_unstable();
        d.dedup();
        deps.push(d);
    }
    deps
}

/// The most blocks that must run one after the other (the levels of the
/// schedule).
fn longest_chain(deps: &[Vec<usize>]) -> usize {
    let mut level = vec![0usize; deps.len()];
    for (b, d) in deps.iter().enumerate() {
        level[b] = 1 + d.iter().map(|&a| level[a]).max().unwrap_or(0);
    }
    level.into_iter().max().unwrap_or(0)
}

/// The blocks' queue: those whose predecessors have committed.
struct Queue {
    ready: std::collections::BTreeSet<usize>,
    waiting: Vec<usize>,
    left: usize,
    failed: bool,
}

/// Wakes the other workers when one fails (a panic in a block), so none
/// waits for a block that never commits.
struct FailGuard<'a>(&'a Mutex<Queue>, &'a Condvar);

impl Drop for FailGuard<'_> {
    fn drop(&mut self) {
        if std::thread::panicking() {
            if let Ok(mut q) = self.0.lock() {
                q.failed = true;
            }
            self.1.notify_all();
        }
    }
}

pub(super) fn solve_blocks(m: &Model<'_>, opt: &Options, stats: &mut Stats) -> Solved {
    let g = m.g;
    let (ne, nv, np) = (g.edges.len(), g.vertices.len(), m.plan.junctions.len());
    let lay = layout(m, opt);
    let nb = lay.keys.len();
    let threads = if opt.threads == 0 {
        crate::par::threads()
    } else {
        opt.threads
    }
    .min(nb);
    let mut outs: Vec<Option<Stats>> = (0..nb).map(|_| None).collect();
    // The blocks' dependencies (none needed with one thread).
    let deps = if threads > 1 {
        let empty = State::new(nv, np, ne);
        let fps = crate::par::map(&lay.keys, threads, |&key| {
            footprint(m, &lay, opt, &empty, key)
        });
        dependencies(&fps, nv, ne, np)
    } else {
        Vec::new()
    };
    let state = if threads <= 1 || longest_chain(&deps) == nb {
        // The fixed order, one block after the other (also where every
        // block waits for the one before: nothing to run together, and
        // one thread keeps the memory of one block).
        let st = RwLock::new(State::new(nv, np, ne));
        for (b, &key) in lay.keys.iter().enumerate() {
            let mut out = run_block(m, &lay, opt, &st, key);
            st.write().expect("state").commit(&mut out);
            outs[b] = Some(out.stats);
        }
        st.into_inner().expect("state")
    } else {
        let mut next: Vec<Vec<usize>> = vec![Vec::new(); nb];
        for (b, d) in deps.iter().enumerate() {
            for &a in d {
                next[a].push(b);
            }
        }
        let queue = Mutex::new(Queue {
            ready: (0..nb).filter(|&b| deps[b].is_empty()).collect(),
            waiting: deps.iter().map(Vec::len).collect(),
            left: nb,
            failed: false,
        });
        let wake = Condvar::new();
        let st = RwLock::new(State::new(nv, np, ne));
        let done: Mutex<Vec<Option<Stats>>> = Mutex::new(std::mem::take(&mut outs));
        std::thread::scope(|s| {
            for _ in 0..threads {
                s.spawn(|| {
                    let _guard = FailGuard(&queue, &wake);
                    loop {
                        let b = {
                            let mut q = queue.lock().expect("queue");
                            loop {
                                if q.failed || q.left == 0 {
                                    return;
                                }
                                if let Some(b) = q.ready.pop_first() {
                                    break b;
                                }
                                q = wake.wait(q).expect("queue");
                            }
                        };
                        let mut out = run_block(m, &lay, opt, &st, lay.keys[b]);
                        st.write().expect("state").commit(&mut out);
                        done.lock().expect("reports")[b] = Some(out.stats);
                        let mut q = queue.lock().expect("queue");
                        q.left -= 1;
                        for &c in &next[b] {
                            q.waiting[c] -= 1;
                            if q.waiting[c] == 0 {
                                q.ready.insert(c);
                            }
                        }
                        drop(q);
                        wake.notify_all();
                    }
                });
            }
        });
        outs = done.into_inner().expect("reports");
        st.into_inner().expect("state")
    };
    for part in outs {
        merge(stats, part.expect("every block solved"));
    }
    Solved {
        vertex: state.vertex,
        interior: state.interior,
    }
}

#[cfg(test)]
mod tests {
    use super::super::synthetic;
    use super::*;

    fn options(threads: usize) -> Options {
        Options {
            block_m: 500.0,
            ring_m: 200.0,
            threads,
            ..Default::default()
        }
    }

    /// The blocks on all cores give the bits of the fixed order (one
    /// thread), and the same report but for the times.
    #[test]
    fn threads_give_the_same_bits_as_the_fixed_order() {
        let (g0, plan) = synthetic::network(14, 14, 150.0, 5);
        let inputs = Inputs {
            plan: Some(&plan),
            ..Default::default()
        };
        let run = |threads: usize| {
            let mut g = g0.clone();
            let mut st = surface_solve(&mut g, &inputs, &options(threads));
            st.seconds = 0.0;
            st.blocks.iter_mut().for_each(|b| b.seconds = 0.0);
            (synthetic::profile_hash(&g), g, st)
        };
        let (h1, g1, s1) = run(1);
        assert!(s1.blocks.len() >= 16, "{}", s1.blocks.len());
        for threads in [2, 3, 8] {
            let (h, g, s) = run(threads);
            assert_eq!(h, h1, "{threads} threads");
            for (a, b) in g.edges.iter().zip(&g1.edges) {
                assert_eq!(a.profile, b.profile);
            }
            assert_eq!(s, s1, "{threads} threads");
        }
    }

    /// The footprints: a block's own edges are in it, neighbouring blocks
    /// meet (they wait for each other), and blocks two apart run together.
    #[test]
    fn neighbours_wait_and_distant_blocks_run_together() {
        let opt = options(4);
        let (g, plan) = synthetic::network(14, 14, 150.0, 5);
        let deps = with_model(&g, &plan, &opt, |m, lay| {
            let empty = State::new(g.vertices.len(), plan.junctions.len(), g.edges.len());
            let fps: Vec<Footprint> = lay
                .keys
                .iter()
                .map(|&k| footprint(m, lay, &opt, &empty, k))
                .collect();
            for (fp, k) in fps.iter().zip(&lay.keys) {
                for &e in &lay.blocks[k] {
                    assert!(fp.edges.binary_search(&(e as u32)).is_ok());
                }
            }
            (
                lay.keys.clone(),
                dependencies(&fps, g.vertices.len(), g.edges.len(), plan.junctions.len()),
            )
        });
        let (keys, deps) = deps;
        let index = |k: (i64, i64)| keys.iter().position(|&x| x == k);
        // A block waits for its western neighbour; blocks far apart do
        // not wait for each other.
        let mut waits_west = 0;
        for (b, &(z, x)) in keys.iter().enumerate() {
            if let Some(w) = index((z, x - 1)) {
                waits_west += 1;
                let mut reach = deps[b].clone();
                // Directly or through another block.
                let mut k = 0;
                while k < reach.len() {
                    let more = deps[reach[k]].clone();
                    reach.extend(more);
                    k += 1;
                }
                assert!(
                    reach.contains(&w),
                    "{:?} does not wait for its west",
                    (z, x)
                );
            }
        }
        assert!(waits_west > 0);
        // Some block has no predecessor besides the first: the schedule is
        // not a chain.
        let chain = (1..keys.len()).all(|b| deps[b].contains(&(b - 1)));
        assert!(!chain, "the blocks form a chain");
    }

    /// Builds the model of `surface_solve` for `g` and calls `f` with it.
    fn with_model<R>(
        g: &RoadGraph,
        plan: &SurfacePlan,
        opt: &Options,
        f: impl FnOnce(&Model<'_>, &Layout) -> R,
    ) -> R {
        let inputs = Inputs {
            plan: Some(plan),
            ..Default::default()
        };
        let m = model(g, &inputs).expect("profiles");
        let lay = layout(&m, opt);
        f(&m, &lay)
    }
}
