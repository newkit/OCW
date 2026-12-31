//! The blocks of the joint height solve and their schedule (spec 4.8.10
//! B3, W3; 4.7 *Build profile*, *Checkerboard height solve*).
//!
//! The blocks are defined in a fixed order ([`Options::order`]): a block
//! sees the heights its predecessors committed and solves the rest of its
//! ring free. That order is the result's definition. The default order
//! is the checkerboard ([`SolveOrder::Checkerboard`]): four colours by the
//! parity of a block's row and column, colour after colour. Four, not two:
//! a block reads and solves its context ring in all eight neighbours, so
//! two diagonal neighbours (one colour of a two-colour board) would meet
//! in the corner they share – both commit its vertices. Under the four
//! colours, blocks of one colour are a whole block apart in each
//! direction, and their rings (1 km of 16 km) do not meet.
//!
//! The blocks run on all cores without changing a bit of the order's
//! result: every block's *footprint* – every vertex, edge and junction
//! surface it may read or write – is found first, with nothing committed
//! (the largest set any state can give: a committed height only takes
//! nodes out of a block). Two blocks whose footprints meet run in the
//! fixed order; two that do not meet neither read nor write anything of
//! each other, so they may run at the same time, and their commits may
//! come in either order. A block starts once every earlier block whose
//! footprint meets its own has committed – it sees exactly the heights it
//! sees in the fixed order – and once the blocks running hold less than
//! the memory budget ([`Options::mem_budget`]). The scheduler checks that
//! no two blocks with meeting footprints ever run at once. With one
//! thread ([`Options::threads`] = 1) the blocks run one after the other in
//! the fixed order.

use std::collections::BTreeMap;
use std::sync::{Condvar, Mutex, RwLock};

use super::*;
mod tunnel_window;
use tunnel_window::{Pass, Window};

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
pub(super) struct Layout<'a> {
    pass: Pass<'a>,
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

/// What the blocks committed so far (and what the solve holds from the
/// start: stored heights of blocks not solved, spec 4.7.5 E1).
pub(super) struct State {
    vertex: Vec<Option<f64>>,
    plane: Vec<Option<[f64; 5]>>,
    interior: Vec<Vec<f64>>,
    edge_done: Vec<bool>,
    /// Per edge not done: interior samples held from the start (NaN:
    /// free; empty: none held).
    held_s: Vec<Vec<f64>>,
    /// Junction surfaces left out (their rows dropped): those of blocks
    /// not solved.
    plane_off: Vec<bool>,
}

impl State {
    pub(super) fn new(nv: usize, np: usize, ne: usize) -> Self {
        Self {
            vertex: vec![None; nv],
            plane: vec![None; np],
            interior: vec![Vec::new(); ne],
            edge_done: vec![false; ne],
            held_s: vec![Vec::new(); ne],
            plane_off: vec![false; np],
        }
    }

    /// A state holding `vertex` heights and `samples` (per edge its
    /// profile with NaN where free; empty: nothing held) from the start;
    /// an edge held whole is done. `plane_off`: the surfaces left out.
    pub(super) fn held(
        m: &Model<'_>,
        vertex: Vec<Option<f64>>,
        samples: Vec<Vec<f64>>,
        plane_off: Vec<bool>,
    ) -> Self {
        let g = m.g;
        let ne = g.edges.len();
        let mut st = Self::new(g.vertices.len(), m.plan.junctions.len(), ne);
        st.vertex = vertex;
        st.plane_off = plane_off;
        for (e, row) in samples.into_iter().enumerate() {
            if row.is_empty() {
                continue;
            }
            let edge = &g.edges[e];
            let n = m.n(e);
            let ends = [edge.from.0 as usize, edge.to.0 as usize].map(|v| st.vertex[v]);
            let whole = n >= 2
                && row.len() == n
                && row[1..n.saturating_sub(1)].iter().all(|h| !h.is_nan())
                && ends.iter().all(Option::is_some);
            if whole {
                let mut p = row;
                p[0] = ends[0].expect("held");
                p[n - 1] = ends[1].expect("held");
                st.interior[e] = p;
                st.edge_done[e] = true;
            } else {
                st.held_s[e] = row;
            }
        }
        st
    }
}

/// A block's free nodes: its edges, vertices and surfaces and their
/// variables.
pub(super) struct Sel<'b> {
    pass: Pass<'b>,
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
}

fn layout<'a>(m: &Model<'_>, opt: &Options, pass: Pass<'a>) -> Layout<'a> {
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
    let active = |l: &crate::junction_heights::Level| {
        l.a.0 < ne && l.b.0 < ne && (pass.paired() || !tunnel_window::shared(m, l))
    };
    for (k, l) in m.levels.iter().enumerate() {
        if active(l) {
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
        for l in m.levels.iter().filter(|l| active(l)) {
            let w = class_weight(g.edges[l.a.0].class);
            for e in [l.a.0, l.b.0] {
                held[e] = true;
                taker[e] = taker[e].max(w);
            }
            // The approaches of a paired tunnel share the adjustment.
            // Neither of its equal-class lanes has priority by edge index.
            let paired = tunnel_window::shared(m, l);
            for e in [Some(l.a.0), paired.then_some(l.b.0)].into_iter().flatten() {
                let edge = &g.edges[e];
                for v in [edge.from.0 as usize, edge.to.0 as usize] {
                    for &f in &m.adj[v] {
                        taker[f] = taker[f].max(w);
                    }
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
    let mut keys: Vec<(i64, i64)> = blocks.keys().copied().collect();
    if opt.order == SolveOrder::Checkerboard {
        keys.sort_by_key(|&k| (colour(k), k));
    }
    Layout {
        pass,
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

/// A block's colour in the checkerboard order: 0 (even row, even column),
/// 1 (even, odd), 2 (odd, even), 3 (odd, odd).
pub(super) fn colour((z, x): (i64, i64)) -> u8 {
    (2 * z.rem_euclid(2) + x.rem_euclid(2)) as u8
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
    let all = &lay.blocks[&key][..];
    // Edges held whole from the start are not the block's to solve.
    let own: std::borrow::Cow<'b, [usize]> = if all.iter().any(|&e| st.edge_done[e]) {
        std::borrow::Cow::Owned(all.iter().copied().filter(|&e| !st.edge_done[e]).collect())
    } else {
        std::borrow::Cow::Borrowed(all)
    };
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
            if st.plane[j].is_none() && !st.plane_off[j] && pvar[j] == u32::MAX {
                pvar[j] = n;
                n += m.plan.junctions[j].kind.unknowns() as u32;
                plist.push(j);
            }
        }
    }
    for &v in &vlist {
        if let Some(j) = m.plan_of[v] {
            let j = j as usize;
            if st.plane[j].is_none() && !st.plane_off[j] && pvar[j] == u32::MAX {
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
        pass: lay.pass,
        key,
        own,
        free,
        context,
        n,
        vlist,
        plist,
        vvar,
        pvar,
        ebase,
        in_block,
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
            } else if let Some(&h) = st.held_s[e].get(i as usize)
                && !h.is_nan()
            {
                Var::Fixed(h)
            } else if sel.in_block[e] {
                Var::Free(sel.ebase[e] + i - 1)
            } else {
                Var::Absent
            }
        }
        Node::P(j, k) => {
            let j = j as usize;
            if st.plane_off[j] {
                Var::Absent
            } else if let Some(s) = st.plane[j] {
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
        // a row's bound (Liechtenstein: one crossing 1.1 cm short). A dip
        // (2026-12-21) is owned by its lower way and weighs
        // [`DIP_WEIGHT`]: it gives way before the ramps and the cap.
        rows.push(RowDef {
            lin,
            lo: c.min_m + CLEARANCE_MARGIN_M,
            hi: f64::INFINITY,
            kind: if c.dip { Kind::Dip } else { Kind::Clearance },
            owner: Owner::Edge(if c.dip { c.lower.0 } else { heavier } as u32),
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
    /// The block's unknowns with nothing committed (the most it can have):
    /// its memory estimate.
    unknowns: u64,
}

impl Footprint {
    /// Whether two footprints share a vertex, an edge or a surface.
    fn meets(&self, o: &Footprint) -> bool {
        fn any_common(a: &[u32], b: &[u32]) -> bool {
            let (mut i, mut j) = (0, 0);
            while i < a.len() && j < b.len() {
                match a[i].cmp(&b[j]) {
                    std::cmp::Ordering::Less => i += 1,
                    std::cmp::Ordering::Greater => j += 1,
                    std::cmp::Ordering::Equal => return true,
                }
            }
            false
        }
        any_common(&self.vertices, &o.vertices)
            || any_common(&self.edges, &o.edges)
            || any_common(&self.planes, &o.planes)
    }

    /// The block's estimated memory (bytes).
    fn bytes(&self) -> u64 {
        self.unknowns.max(1) * BLOCK_BYTES_PER_UNKNOWN
    }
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
        unknowns: u64::from(sel.n),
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
                | Kind::Dip
                | Kind::Level
                | Kind::Bound
                | Kind::Incline
                | Kind::ShortEnd
        );
        let w = match r.owner {
            _ if r.kind == Kind::Dip => DIP_WEIGHT,
            Owner::Ramp(e) => class_weight(g.edges[e as usize].class) * DIP_RAMP_WEIGHT,
            // R2 (W2c (1)): a connecting road's grade (and its change of
            // grade into a junction) are goals that give way – it takes
            // the whole height between the roads it joins (a steep ramp)
            // before they move; its curvature holds, widened to what the
            // ramp needs (`ramp_change`) – except on paths and tracks,
            // which follow their terrain: held, a chain of them through a
            // gorge's short tunnels left it by 80 m (Teno, Tenerife).
            Owner::Edge(e)
                if m.connector[e as usize]
                    && r.kind == Kind::Grade
                    && grade_limit(g.edges[e as usize].class).is_some() =>
            {
                class_weight(g.edges[e as usize].class) * CONNECTOR_GRADE_YIELD
            }
            Owner::Edge(e)
                if m.connector[e as usize]
                    && (matches!(r.kind, Kind::Grade | Kind::Junction)
                        || (r.kind == Kind::Curvature
                            && grade_limit(g.edges[e as usize].class).is_none())) =>
            {
                class_weight(g.edges[e as usize].class) * CONNECTOR_YIELD
            }
            Owner::Edge(_) if r.kind == Kind::ShortEnd => SHORT_END_WEIGHT,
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
    // The dips' slacks: one-sided, at a price per metre (an exact
    // penalty): the headroom is met wherever lowering the lower way
    // costs less than [`DIP_COST`] a metre, and left short – listed, not
    // faked – where only a steeper ramp or the upper road beyond its cap
    // would give it.
    let mut dip_slacks: Vec<u32> = Vec::new();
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
            if r.kind == Kind::Dip {
                // The row holds a·x − s ≥ lo: s ≤ 0 helps it; −s costs.
                prob.q[sv as usize] -= DIP_COST;
                dip_slacks.push(sv);
            }
            slack_of.push(sv);
        } else {
            slack_of.push(u32::MAX);
        }
        prob.a.push(terms.iter().copied());
        prob.l.push(r.lo - c);
        prob.u.push(r.hi - c);
        kinds.push((r.kind, sel.pass.report_owner(r)));
        placed.push(at);
    }
    prob.n = (slack_base + n_slack) as usize;
    prob.q.truncate(prob.n);
    for &sv in &dip_slacks {
        prob.a.push([(sv, 1.0)]);
        prob.l.push(f64::NEG_INFINITY);
        prob.u.push(0.0);
        kinds.push((Kind::Dip, Owner::Vertex(u32::MAX)));
        slack_of.push(u32::MAX);
        placed.push([0.0, 0.0]);
    }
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
    tb: (std::time::Instant, f64, f64),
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
    probe_dump(m, st, &sel, &prob, &kinds, &slack_of, &placed, sol);
    // Report: rows violated, owned by what this block commits.
    for (r, &(kind, owner)) in kinds.iter().enumerate() {
        if owner == Owner::Vertex(u32::MAX) {
            continue;
        }
        let mine = match owner {
            Owner::Edge(e) | Owner::Held(e) | Owner::Ramp(e) => {
                own.binary_search(&(e as usize)).is_ok()
            }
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
        // (A connecting road's bends beyond its class's limit are what its
        // ramp is made of: counted by the profile check, not here.)
        if over > VIOLATION_M {
            // A connecting road's grade gives way by design (R2's steep
            // ramp): listed apart from the grade limits that did not hold.
            let name = match owner {
                Owner::Edge(e) if kind == Kind::Grade && m.connector[e as usize] => "ramp_grade",
                _ => kind.name(),
            };
            let s = stats.violated.entry(name).or_insert((0, 0.0));
            s.0 += 1;
            s.1 = f64::max(s.1, over);
            stats.relaxed.push(Relaxed {
                kind: name,
                at: placed[r],
                over,
            });
        }
    }
    for &e in own {
        for i in 1..m.n(e).saturating_sub(1) {
            let node = m.node(e, i);
            if sel.pass.pending(node) {
                continue;
            }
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
        if sel.pass.pending(Node::V(v as u32)) {
            continue;
        }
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
        seconds: tb.0.elapsed().as_secs_f64(),
        prepare_s: tb.1,
        qp_s: tb.2,
    });
    BlockOut {
        v_values,
        p_values,
        s_values,
        stats,
    }
}

/// A column's node (the probe's names).
fn col_name(m: &Model<'_>, sel: &Sel<'_>, c: u32) -> String {
    for &v in &sel.vlist {
        if sel.vvar[v] == c {
            return format!("V{v}");
        }
    }
    for &e in &sel.free {
        let b = sel.ebase[e];
        if b != u32::MAX && c >= b && c < b + (m.n(e) as u32).saturating_sub(2) {
            return format!("S{e}.{}", c - b + 1);
        }
    }
    for &j in &sel.plist {
        let b = sel.pvar[j];
        if b != u32::MAX && c >= b && c < b + 6 {
            return format!("P{j}.{}", c - b);
        }
    }
    format!("x{c}")
}

/// A diagnostic: `OCW_SOLVE_PROBE=X,Z,R` prints every row placed within R
/// of local X, Z (kind, owner, bounds, value, slack) and the reference and
/// solved profile of every free edge passing there.
#[allow(clippy::too_many_arguments)]
fn probe_dump(
    m: &Model<'_>,
    st: &State,
    sel: &Sel<'_>,
    prob: &qp::Problem,
    kinds: &[(Kind, Owner)],
    slack_of: &[u32],
    placed: &[[f64; 2]],
    sol: &qp::Solution,
) {
    let Ok(spec) = std::env::var("OCW_SOLVE_PROBE") else {
        return;
    };
    let v: Vec<f64> = spec.split(',').filter_map(|x| x.parse().ok()).collect();
    let [x, z, r] = v[..] else {
        return;
    };
    let near = |p: [f64; 2]| (p[0] - x).hypot(p[1] - z) <= r;
    let mut out = String::new();
    use std::fmt::Write as _;
    let _ = writeln!(
        out,
        "probe block {:?} at {x},{z} r {r}: status {:?}, {} iterations",
        sel.key, sol.status, sol.iterations
    );
    for &e in &sel.free {
        let s = &m.samples[e];
        if !s.pos.iter().any(|&p| near(p)) {
            continue;
        }
        let edge = &m.g.edges[e];
        let _ = writeln!(
            out,
            "  edge {e} {:?} {:?} w{} {} -> {} len {:.1} width {:.1} bridge {} tunnel {} connector {}",
            edge.class,
            edge.name,
            edge.osm_way,
            edge.from.0,
            edge.to.0,
            s.len,
            edge.width_m,
            edge.bridge,
            edge.tunnel,
            m.connector[e]
        );
        for i in 0..m.n(e) {
            let node = m.node(e, i);
            let val = match var(st, sel, node) {
                Var::Free(k) => format!("free {:.3}", m.reference(node) + sol.x[k as usize]),
                Var::Fixed(h) => format!("fixed {h:.3}"),
                Var::Absent => "absent".into(),
            };
            let _ = writeln!(
                out,
                "    {i:3} arc {:7.2} ({:.1},{:.1}) ref {:8.3} {val}",
                s.arcs[i], s.pos[i][0], s.pos[i][1], m.refs[e][i]
            );
        }
    }
    for &j in &sel.plist {
        let jp = &m.plan.junctions[j];
        let p0 = m.g.vertices[jp.vertex as usize];
        if !near(p0) {
            continue;
        }
        let _ = writeln!(
            out,
            "  plane {j} {:?} vertex {} members {:?} inner {:?} through {:?}",
            jp.kind, jp.vertex, jp.members, jp.inner, jp.through
        );
        for &v in &jp.members {
            let p = m.g.vertices[v as usize];
            let _ = writeln!(
                out,
                "    member {v} ({:.1},{:.1}) ref {:.3} value {:.3}",
                p[0],
                p[1],
                m.ref_v[v as usize],
                match var(st, sel, Node::V(v)) {
                    Var::Free(k) => m.ref_v[v as usize] + sol.x[k as usize],
                    Var::Fixed(h) => h,
                    Var::Absent => f64::NAN,
                }
            );
        }
        for a in &jp.arms {
            let _ = writeln!(
                out,
                "    arm edge {} at_from {} mouth {:.1} dir {:?}",
                a.edge, a.at_from, a.mouth_m, a.dir
            );
        }
    }
    let wide: f64 = std::env::var("OCW_SOLVE_PROBE_SLACK")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(f64::INFINITY);
    for (row, &(kind, owner)) in kinds.iter().enumerate() {
        let sl = if slack_of[row] != u32::MAX {
            sol.x[slack_of[row] as usize].abs()
        } else {
            0.0
        };
        if !near(placed[row])
            && !(sl > wide && (placed[row][0] - x).hypot(placed[row][1] - z) < 4.0 * r)
        {
            continue;
        }
        let slack = if slack_of[row] != u32::MAX {
            sol.x[slack_of[row] as usize]
        } else {
            0.0
        };
        let ax = sol.ax[row] + slack;
        let terms: Vec<String> = prob.a.ptr.get(row..row + 2).map_or(Vec::new(), |w| {
            (w[0]..w[1])
                .filter(|&k| prob.a.cols[k] != slack_of[row])
                .map(|k| format!("{}*{:.2}", col_name(m, sel, prob.a.cols[k]), prob.a.vals[k]))
                .collect()
        });
        let _ = writeln!(out, "      terms {}", terms.join(" "));
        let _ = writeln!(
            out,
            "  row {row} {} {owner:?} at ({:.1},{:.1}) lo {:.3} hi {:.3} value {:.3} slack {:.3}",
            kind.name(),
            placed[row][0],
            placed[row][1],
            prob.l[row],
            prob.u[row],
            ax,
            slack
        );
    }
    eprint!("{out}");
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
    let prepare_s = tb.elapsed().as_secs_f64();
    let sol = qp::solve(&prep.prob, &opt.qp);
    let qp_s = tb.elapsed().as_secs_f64() - prepare_s;
    finish(
        m,
        &st.read().expect("state"),
        prep,
        &sol,
        (tb, prepare_s, qp_s),
    )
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

/// The blocks' queue: those whose predecessors have committed, and those
/// running with their memory.
struct Queue {
    ready: std::collections::BTreeSet<usize>,
    waiting: Vec<usize>,
    running: Vec<usize>,
    in_use: u64,
    left: usize,
    failed: bool,
}

/// What a schedule did (for its log line and the tests).
#[derive(Debug, Default, Clone, PartialEq)]
pub(super) struct Trace {
    /// Per block start and end, in the order they happened: `(block
    /// index, true)` at its start, `(block index, false)` at its commit.
    pub events: Vec<(usize, bool)>,
    /// The most blocks that ran at once, and the most estimated memory
    /// they held together (bytes).
    pub most_at_once: usize,
    pub most_bytes: u64,
    /// The budget it ran with (bytes) and each block's estimate.
    pub budget: u64,
    pub bytes: Vec<u64>,
    /// The blocks' keys in their fixed order.
    pub keys: Vec<(i64, i64)>,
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

/// The memory available to this process now (bytes; Linux
/// `MemAvailable`), if known.
fn available_memory() -> Option<u64> {
    let text = std::fs::read_to_string("/proc/meminfo").ok()?;
    let line = text.lines().find(|l| l.starts_with("MemAvailable:"))?;
    let kb: u64 = line.split_whitespace().nth(1)?.parse().ok()?;
    Some(kb * 1024)
}

/// The blocks' memory budget (bytes): the option's, else half of the
/// memory available (8 GB where that is not known).
fn budget(opt: &Options) -> u64 {
    if opt.mem_budget > 0 {
        opt.mem_budget
    } else {
        available_memory().map_or(8 << 30, |a| a / 2)
    }
}

/// The next block to start: the first ready one (in the fixed order) whose
/// estimate fits beside the blocks running; any block when none runs.
fn pick(q: &Queue, bytes: &[u64], budget: u64) -> Option<usize> {
    q.ready
        .iter()
        .copied()
        .find(|&b| q.running.is_empty() || q.in_use + bytes[b] <= budget)
}

pub(super) fn solve_blocks(m: &Model<'_>, opt: &Options, stats: &mut Stats) -> Solved {
    let g = m.g;
    let (ne, nv, np) = (g.edges.len(), g.vertices.len(), m.plan.junctions.len());
    solve_from(m, opt, State::new(nv, np, ne), stats)
}

/// The blocks solved from `start` (what it holds stays; spec 4.7.5 E1):
/// only the blocks with an edge not held whole run, in the fixed order.
pub(super) fn solve_from(m: &Model<'_>, opt: &Options, start: State, stats: &mut Stats) -> Solved {
    let (solved, trace) = solve_traced(m, opt, start, stats);
    if let Some(t) = trace {
        let gb = |b: u64| b as f64 / f64::from(1u32 << 30);
        eprintln!(
            "surface solve schedule: {} order, {} blocks, up to {} at once (memory budget {:.1} GB, \
             blocks estimated up to {:.1} GB, {:.1} GB at once)",
            match opt.order {
                SolveOrder::Checkerboard => "checkerboard (4 colours)",
                SolveOrder::Sequential => "sequential",
            },
            t.keys.len(),
            t.most_at_once,
            gb(t.budget),
            gb(t.bytes.iter().copied().max().unwrap_or(0)),
            gb(t.most_bytes),
        );
    }
    solved
}

/// [`solve_from`], with the trace of a parallel schedule (`None`: the
/// blocks ran one after the other).
pub(super) fn solve_traced(
    m: &Model<'_>,
    opt: &Options,
    start: State,
    stats: &mut Stats,
) -> (Solved, Option<Trace>) {
    let window = Window::new(m, &start);
    let (mut state, mut trace) = pass(m, opt, start, stats, Pass::Ordinary(&window));
    if !window.is_empty() {
        window.reopen(m, &mut state);
        let (adjusted, extra) = pass(m, opt, state, stats, Pass::Lanes(&window));
        state = adjusted;
        if let Some(extra) = extra {
            if let Some(t) = &mut trace {
                let base = t.keys.len();
                t.events
                    .extend(extra.events.into_iter().map(|(i, start)| (base + i, start)));
                t.most_at_once = t.most_at_once.max(extra.most_at_once);
                t.most_bytes = t.most_bytes.max(extra.most_bytes);
                t.keys.extend(extra.keys);
                t.bytes.extend(extra.bytes);
            } else {
                trace = Some(extra);
            }
        }
    }
    (
        Solved {
            vertex: state.vertex,
            interior: state.interior,
        },
        trace,
    )
}

fn pass(
    m: &Model<'_>,
    opt: &Options,
    start: State,
    stats: &mut Stats,
    phase: Pass<'_>,
) -> (State, Option<Trace>) {
    let g = m.g;
    let (ne, nv, np) = (g.edges.len(), g.vertices.len(), m.plan.junctions.len());
    let mut lay = layout(m, opt, phase);
    lay.keys
        .retain(|k| lay.blocks[k].iter().any(|&e| !start.edge_done[e]));
    let nb = lay.keys.len();
    let threads = if opt.threads == 0 {
        crate::par::threads()
    } else {
        opt.threads
    }
    .min(nb);
    let mut outs: Vec<Option<Stats>> = (0..nb).map(|_| None).collect();
    // The blocks' footprints and dependencies (none needed with one
    // thread).
    let (fps, deps) = if threads > 1 {
        let fps = crate::par::map(&lay.keys, threads, |&key| {
            footprint(m, &lay, opt, &start, key)
        });
        let deps = dependencies(&fps, nv, ne, np);
        (fps, deps)
    } else {
        (Vec::new(), Vec::new())
    };
    let budget = budget(opt);
    let mut trace = None;
    let state = if threads <= 1 || longest_chain(&deps) == nb {
        // The fixed order, one block after the other (also where every
        // block waits for the one before: nothing to run together, and
        // one thread keeps the memory of one block).
        let st = RwLock::new(start);
        for (b, &key) in lay.keys.iter().enumerate() {
            // The block-by-block modes: each block a stage of the build
            // profile (its time and peak memory, spec 4.7.5 E1 Q3 (b)).
            let mut out = if opt.stage_blocks {
                crate::stages::time(&format!("surface solve block {key:?}"), || {
                    run_block(m, &lay, opt, &st, key)
                })
            } else {
                run_block(m, &lay, opt, &st, key)
            };
            st.write().expect("state").commit(&mut out);
            outs[b] = Some(out.stats);
        }
        st.into_inner().expect("state")
    } else {
        let bytes: Vec<u64> = fps.iter().map(Footprint::bytes).collect();
        let mut next: Vec<Vec<usize>> = vec![Vec::new(); nb];
        for (b, d) in deps.iter().enumerate() {
            for &a in d {
                next[a].push(b);
            }
        }
        let queue = Mutex::new(Queue {
            ready: (0..nb).filter(|&b| deps[b].is_empty()).collect(),
            waiting: deps.iter().map(Vec::len).collect(),
            running: Vec::new(),
            in_use: 0,
            left: nb,
            failed: false,
        });
        let log = Mutex::new(Trace {
            budget,
            bytes: bytes.clone(),
            keys: lay.keys.clone(),
            ..Default::default()
        });
        let wake = Condvar::new();
        let st = RwLock::new(start);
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
                                if let Some(b) = pick(&q, &bytes, budget) {
                                    q.ready.remove(&b);
                                    // Never two blocks that read or write
                                    // the same node at once.
                                    for &r in &q.running {
                                        assert!(
                                            !fps[b].meets(&fps[r]),
                                            "blocks {:?} and {:?} meet but would run at once",
                                            lay.keys[b],
                                            lay.keys[r]
                                        );
                                    }
                                    q.running.push(b);
                                    q.in_use += bytes[b];
                                    let mut t = log.lock().expect("trace");
                                    t.events.push((b, true));
                                    t.most_at_once = t.most_at_once.max(q.running.len());
                                    t.most_bytes = t.most_bytes.max(q.in_use);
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
                        q.running.retain(|&r| r != b);
                        q.in_use -= bytes[b];
                        log.lock().expect("trace").events.push((b, false));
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
        trace = Some(log.into_inner().expect("trace"));
        st.into_inner().expect("state")
    };
    // The reports in the blocks' fixed order, whatever order they ran in.
    for part in outs {
        merge(stats, part.expect("every block solved"));
    }
    (state, trace)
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
            st.blocks.iter_mut().for_each(|b| {
                (b.seconds, b.prepare_s, b.qp_s) = (0.0, 0.0, 0.0);
            });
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
        // Directly or through another block.
        let reach = |b: usize| {
            let mut reach = deps[b].clone();
            let mut k = 0;
            while k < reach.len() {
                let more = deps[reach[k]].clone();
                reach.extend(more);
                k += 1;
            }
            reach
        };
        // A block and its western neighbour wait for each other (the
        // later one in the fixed order for the earlier); blocks far apart
        // do not.
        let mut waits_west = 0;
        for (b, &(z, x)) in keys.iter().enumerate() {
            if let Some(w) = index((z, x - 1)) {
                waits_west += 1;
                let (early, late) = (b.min(w), b.max(w));
                assert!(
                    reach(late).contains(&early),
                    "{:?} and its west do not wait for each other",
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

    fn bits(s: &Solved) -> (Vec<Option<u64>>, Vec<Vec<u64>>) {
        (
            s.vertex.iter().map(|h| h.map(f64::to_bits)).collect(),
            s.interior
                .iter()
                .map(|p| p.iter().map(|h| h.to_bits()).collect())
                .collect(),
        )
    }

    /// The checkerboard test network: 20 x 20 roads at 150 m in 700 m
    /// blocks (5 x 5 blocks) with a 100 m ring, so blocks of one colour
    /// (a block apart) never meet: a block reaches its ring, a road beyond
    /// it and that road's junction surface into its neighbour.
    fn net() -> (RoadGraph, SurfacePlan) {
        synthetic::network(20, 20, 150.0, 5)
    }

    fn board(threads: usize, mem_budget: u64) -> Options {
        Options {
            block_m: 700.0,
            ring_m: 100.0,
            threads,
            mem_budget,
            order: SolveOrder::Checkerboard,
            ..Default::default()
        }
    }

    /// Runs the blocks of the network with `opt`: the heights, the report
    /// (times cleared) and the schedule's trace.
    fn run_board(opt: &Options) -> (Solved, Stats, Option<Trace>) {
        let (g, plan) = net();
        let inputs = Inputs {
            plan: Some(&plan),
            ..Default::default()
        };
        let m = model(&g, &inputs).expect("profiles");
        let mut stats = Stats::default();
        let start = State::new(g.vertices.len(), plan.junctions.len(), g.edges.len());
        let (solved, trace) = solve_traced(&m, opt, start, &mut stats);
        stats.blocks.iter_mut().for_each(|b| {
            (b.seconds, b.prepare_s, b.qp_s) = (0.0, 0.0, 0.0);
        });
        (solved, stats, trace)
    }

    /// The colours: four by the parity of row and column (negative rows
    /// and columns too), and the checkerboard order sorts by colour first.
    #[test]
    fn the_checkerboard_has_four_colours_in_a_fixed_order() {
        assert_eq!(colour((0, 0)), 0);
        assert_eq!(colour((0, 1)), 1);
        assert_eq!(colour((1, 0)), 2);
        assert_eq!(colour((1, 1)), 3);
        assert_eq!(colour((-339, 27)), 3);
        assert_eq!(colour((-338, -2)), 0);
        let (g, plan) = net();
        with_model(&g, &plan, &board(1, 0), |_, lay| {
            assert!(lay.keys.len() >= 16, "{}", lay.keys.len());
            let c: Vec<u8> = lay.keys.iter().map(|&k| colour(k)).collect();
            assert!(c.windows(2).all(|w| w[0] <= w[1]), "{c:?}");
            // Inside a colour, the row order.
            for w in lay.keys.windows(2) {
                if colour(w[0]) == colour(w[1]) {
                    assert!(w[0] < w[1]);
                }
            }
        });
    }

    /// The checkerboard order gives the same bits and the same report on
    /// 1, 2 and 8 threads, and its schedule is four rounds long.
    #[test]
    fn the_checkerboard_gives_the_same_bits_on_any_thread_count() {
        let (s1, st1, t1) = run_board(&board(1, 0));
        assert!(t1.is_none(), "one thread runs the fixed order");
        assert!(st1.blocks.len() >= 16, "{}", st1.blocks.len());
        for threads in [2, 8] {
            let (s, st, t) = run_board(&board(threads, 0));
            assert_eq!(bits(&s), bits(&s1), "{threads} threads");
            assert_eq!(st, st1, "{threads} threads");
            let t = t.expect("a parallel schedule");
            assert!(t.most_at_once >= 2, "{threads} threads: {t:?}");
        }
        // Four rounds: no block waits for one of its own colour.
        let (g, plan) = net();
        let opt = board(4, 0);
        with_model(&g, &plan, &opt, |m, lay| {
            let empty = State::new(g.vertices.len(), plan.junctions.len(), g.edges.len());
            let fps: Vec<Footprint> = lay
                .keys
                .iter()
                .map(|&k| footprint(m, lay, &opt, &empty, k))
                .collect();
            let deps = dependencies(&fps, g.vertices.len(), g.edges.len(), plan.junctions.len());
            for (b, d) in deps.iter().enumerate() {
                for &a in d {
                    assert_ne!(colour(lay.keys[a]), colour(lay.keys[b]));
                }
            }
            assert_eq!(longest_chain(&deps), 4);
        });
    }

    /// The checkerboard's heights differ from the sequential order's, but
    /// only a little: the same roads, solved with other neighbours fixed.
    #[test]
    fn the_checkerboard_differs_little_from_the_sequential_order() {
        let (cb, cbs, _) = run_board(&board(1, 0));
        let (sq, sqs, _) = run_board(&Options {
            order: SolveOrder::Sequential,
            ..board(1, 0)
        });
        let mut worst = 0.0f64;
        let mut changed = 0usize;
        let mut total = 0usize;
        for (a, b) in cb.interior.iter().zip(&sq.interior) {
            for (x, y) in a.iter().zip(b) {
                total += 1;
                if x != y {
                    changed += 1;
                }
                worst = worst.max((x - y).abs());
            }
        }
        println!(
            "checkerboard vs sequential: {changed} of {total} samples differ, up to {worst:.3} m; \
             moved max {:.3} / {:.3} m",
            cbs.moved_max_m, sqs.moved_max_m
        );
        assert!(changed > 0, "the order changes the result");
        assert!(worst < 0.5, "{worst} m");
        assert_eq!(cbs.blocks.len(), sqs.blocks.len());
    }

    /// No two blocks whose footprints meet ever run at the same time (the
    /// scheduler asserts it; here checked from its trace), also with a
    /// ring wide enough that blocks of one colour meet – then they wait.
    #[test]
    fn blocks_that_meet_never_run_at_once() {
        let (g, plan) = net();
        for ring_m in [100.0, 400.0] {
            let opt = Options {
                ring_m,
                ..board(8, 0)
            };
            let (_, _, trace) = run_board(&opt);
            let t = trace.expect("a parallel schedule");
            let fps: Vec<Footprint> = with_model(&g, &plan, &opt, |m, lay| {
                assert_eq!(lay.keys, t.keys);
                let empty = State::new(g.vertices.len(), plan.junctions.len(), g.edges.len());
                lay.keys
                    .iter()
                    .map(|&k| footprint(m, lay, &opt, &empty, k))
                    .collect()
            });
            let mut running: Vec<usize> = Vec::new();
            let mut neighbours_checked = 0;
            for &(b, start) in &t.events {
                if !start {
                    running.retain(|&r| r != b);
                    continue;
                }
                for &r in &running {
                    assert!(
                        !fps[b].meets(&fps[r]),
                        "ring {ring_m}: {:?} {:?}",
                        t.keys[b],
                        t.keys[r]
                    );
                    let (kb, kr) = (t.keys[b], t.keys[r]);
                    assert!(
                        (kb.0 - kr.0).abs() > 1 || (kb.1 - kr.1).abs() > 1,
                        "ring {ring_m}: neighbours {kb:?} and {kr:?} ran at once"
                    );
                    neighbours_checked += 1;
                }
                running.push(b);
            }
            assert!(neighbours_checked > 0, "ring {ring_m}: nothing ran at once");
            assert_eq!(t.events.len(), 2 * t.keys.len());
        }
        // Neighbours always meet in this network (they share roads).
        let opt = board(1, 0);
        with_model(&g, &plan, &opt, |m, lay| {
            let empty = State::new(g.vertices.len(), plan.junctions.len(), g.edges.len());
            let fp = |k| footprint(m, lay, &opt, &empty, k);
            let (a, b) = (fp((1, 1)), fp((1, 2)));
            assert!(a.meets(&b));
            assert!(a.meets(&fp((2, 2))));
            assert!(!a.meets(&fp((1, 3))));
        });
    }

    /// The memory budget: the blocks running at once never hold more than
    /// it (a block bigger than the budget alone), and the heights stay
    /// the same bits.
    #[test]
    fn the_memory_budget_limits_the_blocks_at_once() {
        let (free, _, tf) = run_board(&board(8, u64::MAX));
        let tf = tf.expect("a parallel schedule");
        let biggest = tf.bytes.iter().copied().max().expect("blocks");
        assert!(tf.most_at_once >= 3, "{}", tf.most_at_once);
        // Room for two of the biggest.
        let (two, _, t2) = run_board(&board(8, 2 * biggest));
        let t2 = t2.expect("a parallel schedule");
        assert!(t2.most_bytes <= 2 * biggest, "{t2:?}");
        assert!(t2.most_at_once >= 2);
        assert_eq!(bits(&two), bits(&free));
        // Room for none: one block at a time.
        let (one, _, t1) = run_board(&board(8, 1));
        let t1 = t1.expect("a parallel schedule");
        assert_eq!(t1.most_at_once, 1, "{t1:?}");
        assert_eq!(bits(&one), bits(&free));
        // The estimate grows with the block's unknowns.
        assert!(tf.bytes.iter().all(|&b| b >= BLOCK_BYTES_PER_UNKNOWN));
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
        let empty = Window::default();
        let lay = layout(&m, opt, Pass::Ordinary(&empty));
        f(&m, &lay)
    }
}

#[cfg(test)]
mod tunnel_tests;
