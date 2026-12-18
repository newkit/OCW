//! The block-local height solve (spec 4.7.5 E1): every 8 km block solved
//! on its own – its own roads only, no context ring – and the blocks
//! meeting at their **border contracts** ([`crate::road_blocks`]).
//!
//! - **Order:** the blocks run in waves (wave = 2 · row + column, rows
//!   north to south): a block's neighbours to the north and west are in
//!   earlier waves, so it sees their contracts; the blocks of one wave
//!   share no border and run on all cores. The result does not depend on
//!   the number of threads.
//! - **A block's solve:** every border vertex whose neighbour block was
//!   solved before (in this run, or – for a neighbour not in this run – on
//!   disk) is a contract: its height and the first grade into the block
//!   are equality rows ([`super::Kind::Pin`]). The other border vertices
//!   are free, and the block sets their contracts from its result.
//! - **When a contract cannot hold** (the block's own solution misses it
//!   by more than the solve's tolerance, or a limit near it gives way):
//!   that contract is relaxed to [`RELAX_M`] and the block solved again;
//!   if it still fails, the block and the neighbour that set the contract
//!   are solved together as one problem after the wave (their other
//!   borders held), and both are written again. A contract from disk
//!   that fails is reported (its neighbour must be rebuilt with it).
//! - **The shared height:** a contract's vertex keeps the height of the
//!   block that set it; the follower's own value (within the contract)
//!   only shapes its first step.
//! - **First build and rebuild ([`Mode::Auto`], the default):** a region
//!   none of whose blocks was built before is solved whole (exactly the
//!   solve without blocks) and its contracts are set from that solution
//!   ([`solve_fresh`]); a region built before solves only its dirty
//!   blocks ([`dirty_blocks`]) as above, and every clean block gets its
//!   stored heights back.

use std::collections::{BTreeMap, BTreeSet};

use super::blocks::{self, BlockOut, Layout, Pin, Solved, State};
use super::*;
use crate::road_blocks::{BlockKey, Contract, LocalInput, LocalReport, Mode, RELAX_M, vertex_key};

/// How near a pinned vertex a relaxed limit counts as the contract's
/// failure (m).
const NEAR_PIN_M: f64 = 25.0;

/// The shortest base of a contract's grade (m).
const GRADE_BASE_M: f64 = 2.5;

/// The blocks of the graph.
struct Geo {
    blocks: BTreeMap<BlockKey, Vec<usize>>,
    /// Per vertex: the blocks of its roads (sorted).
    vblocks: Vec<Vec<BlockKey>>,
    /// The border vertices (in two or more blocks) and their keys.
    key_of: BTreeMap<usize, u64>,
    /// Per junction surface: the blocks of its vertex, members and roads.
    plane_blocks: Vec<Vec<BlockKey>>,
    lines: crate::road_blocks::Lines,
}

fn geo(m: &Model<'_>, li: &LocalInput) -> Geo {
    let g = m.g;
    let lines = &li.lines;
    let mut edge_block: Vec<BlockKey> = g
        .edges
        .iter()
        .enumerate()
        .map(|(e, edge)| lines.block_of(point_along(&edge.points, m.samples[e].len / 2.0)))
        .collect();
    // A junction surface whose roads lie in two blocks goes whole to the
    // block of its vertex (its arms and inner edges with it), so one
    // block solves it; the shared vertices move out to its arms' ends.
    let plane_edges = |jp: &crate::surface_plan::JunctionPlan| -> Vec<usize> {
        jp.arms
            .iter()
            .map(|a| a.edge)
            .chain(jp.inner.iter().copied())
            .filter(|&e| e < g.edges.len())
            .collect()
    };
    let mut moved = vec![false; g.edges.len()];
    for jp in &m.plan.junctions {
        let es = plane_edges(jp);
        let owner = lines.block_of(g.vertices[jp.vertex as usize]);
        if es.iter().all(|&e| edge_block[e] == owner) {
            continue;
        }
        for e in es {
            if !moved[e] {
                moved[e] = true;
                edge_block[e] = owner;
            }
        }
    }
    let mut blocks: BTreeMap<BlockKey, Vec<usize>> = BTreeMap::new();
    for (e, &b) in edge_block.iter().enumerate() {
        blocks.entry(b).or_default().push(e);
    }
    let mut vblocks: Vec<Vec<BlockKey>> = vec![Vec::new(); g.vertices.len()];
    for (v, list) in vblocks.iter_mut().enumerate() {
        for &e in &m.adj[v] {
            list.push(edge_block[e]);
        }
        list.sort_unstable();
        list.dedup();
    }
    let key_of = vblocks
        .iter()
        .enumerate()
        .filter(|(_, b)| b.len() >= 2)
        .map(|(v, _)| {
            (
                v,
                li.keys
                    .get(&(v as u32))
                    .copied()
                    .unwrap_or_else(|| vertex_key(lines, g.vertices[v])),
            )
        })
        .collect();
    let mut plane_blocks: Vec<Vec<BlockKey>> = m
        .plan
        .junctions
        .iter()
        .map(|jp| {
            let mut b: Vec<BlockKey> = plane_edges(jp).iter().map(|&e| edge_block[e]).collect();
            if b.is_empty() {
                b.push(lines.block_of(g.vertices[jp.vertex as usize]));
            }
            b
        })
        .collect();
    for b in &mut plane_blocks {
        b.sort_unstable();
        b.dedup();
    }
    Geo {
        blocks,
        vblocks,
        key_of,
        plane_blocks,
        lines: *lines,
    }
}

/// Where a contract comes from.
#[derive(Clone, Copy, PartialEq)]
enum Source {
    Run,
    Disk,
}

/// A contract a unit holds, with what is needed to check it.
#[derive(Clone, Copy)]
struct Held {
    pin: Pin,
    key: u64,
    contract: Contract,
    source: Source,
    /// The unit's one road at the vertex: edge, at its `from` end, the
    /// index of its next sample, the distance to it.
    road: Option<(usize, bool, usize, f64)>,
}

/// What the blocks solved so far hold.
struct Run<'a> {
    li: &'a LocalInput,
    run_set: BTreeSet<BlockKey>,
    solved: BTreeSet<BlockKey>,
    book: crate::road_blocks::ContractBook,
    vertex: Vec<Option<f64>>,
    interior: Vec<Vec<f64>>,
}

/// Every shared vertex of the unit's roads (those between two blocks of
/// a joint unit too).
fn border_vertices(geo: &Geo, unit: &[BlockKey], m: &Model<'_>) -> BTreeSet<usize> {
    let mut vs: BTreeSet<usize> = BTreeSet::new();
    for k in unit {
        for &e in &geo.blocks[k] {
            let edge = &m.g.edges[e];
            for v in [edge.from.0 as usize, edge.to.0 as usize] {
                if geo.key_of.contains_key(&v) {
                    vs.insert(v);
                }
            }
        }
    }
    vs
}

/// The unit's border vertices (with their other blocks).
fn borders(geo: &Geo, unit: &[BlockKey], m: &Model<'_>) -> Vec<(usize, Vec<BlockKey>)> {
    let vs = border_vertices(geo, unit, m);
    vs.into_iter()
        .map(|v| {
            let others: Vec<BlockKey> = geo.vblocks[v]
                .iter()
                .copied()
                .filter(|b| !unit.contains(b))
                .collect();
            (v, others)
        })
        .filter(|(_, o)| !o.is_empty())
        .collect()
}

/// The unit's one usable road at `v`: edge, at_from, next index, distance.
fn one_road(
    m: &Model<'_>,
    geo: &Geo,
    unit: &[BlockKey],
    v: usize,
) -> Option<(usize, bool, usize, f64)> {
    let mine: Vec<usize> = m.adj[v]
        .iter()
        .copied()
        .filter(|&e| m.usable(e) && unit.iter().any(|k| geo.blocks[k].binary_search(&e).is_ok()))
        .collect();
    let [f] = mine[..] else {
        return None;
    };
    let at_from = m.g.edges[f].from.0 as usize == v;
    // The first sample at least [`GRADE_BASE_M`] from the vertex (a
    // piece's last interval may be a few millimetres: a grade over it
    // would be noise of the millimetre rounding).
    let n = m.n(f);
    let mut k = 1;
    while k + 1 < n && m.dist(f, at_from, m.idx(f, at_from, k)) < GRADE_BASE_M {
        k += 1;
    }
    let i1 = m.idx(f, at_from, k);
    let ds = m.dist(f, at_from, i1);
    (ds > 1e-6).then_some((f, at_from, i1, ds))
}

/// The contracts unit `unit` holds, at tolerances `tol` (by vertex; 0
/// where not given), and the borders it sets.
fn contracts_for(
    m: &Model<'_>,
    geo: &Geo,
    run: &Run<'_>,
    unit: &[BlockKey],
    tol: &BTreeMap<usize, f64>,
) -> Vec<Held> {
    let mut out = Vec::new();
    for (v, others) in borders(geo, unit, m) {
        let key = geo.key_of[&v];
        let in_run = others.iter().any(|b| run.run_set.contains(b));
        let found = if in_run {
            if others.iter().any(|b| run.solved.contains(b)) {
                run.book.by_key.get(&key).map(|c| (*c, Source::Run))
            } else {
                None
            }
        } else {
            run.li.book.by_key.get(&key).map(|c| (*c, Source::Disk))
        };
        let Some((c, source)) = found else {
            continue;
        };
        let road = one_road(m, geo, unit, v);
        // The grade runs from the setter's side into the other: a unit
        // that holds its own side again (a block rebuilt, a joint pair)
        // goes back up it.
        let sign = if unit.contains(&c.set_by) { -1.0 } else { 1.0 };
        let next = match (road, c.grade) {
            (Some((f, _, i1, ds)), Some(gr)) => Some((m.node(f, i1), sign * gr * ds)),
            _ => None,
        };
        out.push(Held {
            pin: Pin {
                vertex: v,
                height: c.height,
                tol: tol.get(&v).copied().unwrap_or(0.0),
                next,
            },
            key,
            contract: c,
            source,
            road,
        });
    }
    out
}

/// The context ring of a unit: the roads within `ring_m` of it in
/// neighbouring blocks of this run not solved yet – free, solved again in
/// their own block; they let the unit set its contracts looking ahead, as
/// the whole-region solve's ring does (blocks solved before, and blocks
/// not in this run, are seen only through their contracts).
fn ring(m: &Model<'_>, geo: &Geo, run: &Run<'_>, unit: &[BlockKey], ring_m: f64) -> Vec<usize> {
    if ring_m <= 0.0 {
        return Vec::new();
    }
    let l = &geo.lines;
    let bm = l.block_m;
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    for &(r, c) in unit {
        // The block's square in local metres, widened by the ring.
        let (x0, x1) = (
            c as f64 * bm - l.e0 - ring_m,
            (c + 1) as f64 * bm - l.e0 + ring_m,
        );
        let (z0, z1) = (
            l.n0 + r as f64 * bm - ring_m,
            l.n0 + (r + 1) as f64 * bm + ring_m,
        );
        for dr in -1..=1 {
            for dc in -1..=1 {
                let k = (r + dr, c + dc);
                if unit.contains(&k)
                    || !run.run_set.contains(&k)
                    || run.solved.contains(&k)
                    || !seen.insert(k)
                {
                    continue;
                }
                let Some(list) = geo.blocks.get(&k) else {
                    continue;
                };
                for &e in list {
                    let near = m.g.edges[e]
                        .points
                        .iter()
                        .any(|p| p[0] >= x0 && p[0] <= x1 && p[1] >= z0 && p[1] <= z1);
                    if near {
                        out.push(e);
                    }
                }
            }
        }
    }
    out.sort_unstable();
    out.dedup();
    out
}

/// One unit's solve (its own roads, the contracts as rows).
fn solve_unit(
    m: &Model<'_>,
    lay: &Layout,
    opt: &Options,
    geo: &Geo,
    run: &Run<'_>,
    unit: &[BlockKey],
    held: &[Held],
) -> BlockOut {
    let g = m.g;
    let mut own: Vec<usize> = unit
        .iter()
        .flat_map(|k| geo.blocks[k].iter().copied())
        .collect();
    own.sort_unstable();
    let context = ring(m, geo, run, unit, opt.ring_m);
    let plane_ok = |j: usize| geo.plane_blocks[j].iter().all(|b| unit.contains(b));
    let pins = held.iter().map(|h| h.pin).collect();
    let sel = blocks::select_local(m, lay, unit[0], own, context, &plane_ok, pins);
    let empty = State::new(g.vertices.len(), m.plan.junctions.len(), g.edges.len());
    let tb = std::time::Instant::now();
    let prep = blocks::prepare_sel(m, lay, &empty, sel);
    let sol = qp::solve(&prep.prob, &opt.qp);
    blocks::finish(m, &empty, prep, &sol, tb)
}

/// The residuals of a held contract in a unit's result: height (m) and
/// first step (m).
fn residuals(out: &BlockOut, h: &Held) -> (f64, f64) {
    let v = h.pin.vertex;
    let vertex = out
        .v_values
        .iter()
        .find(|x| x.0 == v)
        .map_or(h.contract.height, |x| x.1);
    let rh = vertex - h.contract.height;
    let rs = match (h.road, h.pin.next) {
        (Some((f, at_from, i1, _)), Some((_, rise))) => out
            .s_values
            .iter()
            .find(|x| x.0 == f)
            .map_or(0.0, |(_, p)| {
                let end = if at_from { 0 } else { p.len() - 1 };
                (p[i1] - p[end]) - rise
            }),
        _ => 0.0,
    };
    (rh, rs)
}

/// The held contracts that failed in `out` (index into `held`, badness).
fn failures(m: &Model<'_>, out: &BlockOut, held: &[Held]) -> Vec<(usize, f64)> {
    let mut bad = Vec::new();
    for (k, h) in held.iter().enumerate() {
        let (rh, rs) = residuals(out, h);
        let lim = h.pin.tol + VIOLATION_M;
        let mut worst = (rh.abs() - lim).max(rs.abs() - lim);
        let p = m.g.vertices[h.pin.vertex];
        for r in &out.stats.relaxed {
            if r.kind != Kind::Pin.name()
                && r.over > 2.0 * VIOLATION_M
                && seg_len(r.at, p) <= NEAR_PIN_M
            {
                worst = worst.max(r.over);
            }
        }
        if worst > 0.0 {
            bad.push((k, worst));
        }
    }
    bad
}

/// A unit solved: its result, the contracts it held, the ones relaxed,
/// and – when a contract still failed – the worst one.
struct Attempt {
    out: BlockOut,
    held: Vec<Held>,
    relaxed: Vec<u64>,
    failed: Option<Held>,
}

fn attempt(
    m: &Model<'_>,
    lay: &Layout,
    opt: &Options,
    geo: &Geo,
    run: &Run<'_>,
    unit: &[BlockKey],
) -> Attempt {
    let mut tol = BTreeMap::new();
    let held = contracts_for(m, geo, run, unit, &tol);
    let out = solve_unit(m, lay, opt, geo, run, unit, &held);
    let bad = failures(m, &out, &held);
    if bad.is_empty() {
        return Attempt {
            out,
            held,
            relaxed: Vec::new(),
            failed: None,
        };
    }
    for &(k, _) in &bad {
        tol.insert(held[k].pin.vertex, RELAX_M);
    }
    let relaxed: Vec<u64> = bad.iter().map(|&(k, _)| held[k].key).collect();
    let held = contracts_for(m, geo, run, unit, &tol);
    let out = solve_unit(m, lay, opt, geo, run, unit, &held);
    let bad = failures(m, &out, &held);
    let failed = bad
        .iter()
        .max_by(|a, b| a.1.total_cmp(&b.1).then(b.0.cmp(&a.0)))
        .map(|&(k, _)| held[k]);
    Attempt {
        out,
        held,
        relaxed,
        failed,
    }
}

fn round6(x: f64) -> f64 {
    (x * 1e6).round() / 1e6
}

impl Run<'_> {
    /// Writes a unit's result and sets its free borders' contracts.
    fn commit(
        &mut self,
        m: &Model<'_>,
        geo: &Geo,
        unit: &[BlockKey],
        a: &Attempt,
        report: &mut LocalReport,
    ) {
        let g = m.g;
        let pinned: BTreeMap<usize, &Held> = a.held.iter().map(|h| (h.pin.vertex, h)).collect();
        for (e, p) in &a.out.s_values {
            self.interior[*e] = p.clone();
        }
        for &(v, h) in &a.out.v_values {
            self.vertex[v] = Some(match pinned.get(&v) {
                Some(c) => c.contract.height,
                None => h,
            });
        }
        for h in &a.held {
            let (rh, rs) = residuals(&a.out, h);
            report.height_residual_max_m = report.height_residual_max_m.max(rh.abs());
            report.grade_residual_max_m = report.grade_residual_max_m.max(rs.abs());
            match h.source {
                Source::Run => report.pinned_run += 1,
                Source::Disk => report.pinned_disk += 1,
            }
        }
        for b in unit {
            self.solved.insert(*b);
        }
        // A contract the unit set before and held again (a block rebuilt)
        // stays the unit's contract.
        for h in &a.held {
            if unit.contains(&h.contract.set_by) {
                self.book.by_key.insert(h.key, h.contract);
            }
        }
        // The contracts of the borders it set (the setter: the first of
        // the unit's blocks with a road there).
        let lines = &self.li.lines;
        for v in border_vertices(geo, unit, m) {
            if pinned.contains_key(&v) {
                continue;
            }
            let Some(height) = self.vertex[v] else {
                continue;
            };
            let setter = geo.vblocks[v]
                .iter()
                .copied()
                .find(|b| unit.contains(b))
                .expect("a block of the unit");
            let grade = one_road(m, geo, &[setter], v).and_then(|(f, _, i1, ds)| {
                let p = &self.interior[f];
                (p.len() == m.n(f)).then(|| round6((height - p[i1]) / ds))
            });
            let at = lines.abs(g.vertices[v]);
            let key = geo.key_of[&v];
            if geo.vblocks[v].iter().any(|b| !self.run_set.contains(b))
                && !self.li.book.by_key.contains_key(&key)
            {
                report.new_crossings.push(key);
            }
            self.book.by_key.insert(
                key,
                Contract {
                    key,
                    at: [round_mm(at[0]), round_mm(at[1])],
                    height,
                    grade,
                    set_by: setter,
                },
            );
        }
    }
}

pub(super) fn solve_local(
    m: &Model<'_>,
    opt: &Options,
    li: &LocalInput,
    stats: &mut Stats,
) -> Solved {
    let g = m.g;
    let lopt = Options {
        block_m: li.lines.block_m,
        anchor: Some(li.lines.anchor()),
        ..*opt
    };
    let lay = blocks::layout(m, &lopt);
    let geo = geo(m, li);
    let mut mode = "local";
    let mut dirty = BTreeMap::new();
    let mut gone = Vec::new();
    if li.mode == Mode::Auto {
        let setters: BTreeSet<BlockKey> = li.book.by_key.values().map(|c| c.set_by).collect();
        let built = geo
            .blocks
            .keys()
            .any(|k| li.states.blocks.contains_key(k) || setters.contains(k));
        if !built {
            return solve_fresh(m, opt, li, &geo, stats);
        }
        mode = "rebuild";
        (dirty, gone) = dirty_blocks(m, li, &geo);
    }
    let run_set: BTreeSet<BlockKey> = match li.mode {
        Mode::Auto => dirty.keys().copied().collect(),
        Mode::Local => geo
            .blocks
            .keys()
            .copied()
            .filter(|k| li.only.as_ref().is_none_or(|o| o.contains(k)))
            .collect(),
    };
    let mut report = LocalReport {
        blocks: run_set.len(),
        border_vertices: geo.key_of.len(),
        straddling_surfaces: geo.plane_blocks.iter().filter(|b| b.len() > 1).count(),
        mode,
        dirty: dirty.into_iter().collect(),
        gone: gone.clone(),
        edge_blocks: edge_blocks(&geo, g.edges.len()),
        written: run_set.iter().chain(&gone).copied().collect(),
        ..Default::default()
    };
    // Disk contracts on a border of this run whose road is gone.
    let keys: BTreeSet<u64> = geo.key_of.values().copied().collect();
    for c in li.book.by_key.values() {
        if keys.contains(&c.key) || run_set.contains(&c.set_by) {
            continue;
        }
        let p = [c.at[0] - li.lines.e0, li.lines.n0 - c.at[1]];
        let touches = [[-0.5, -0.5], [-0.5, 0.5], [0.5, -0.5], [0.5, 0.5]]
            .iter()
            .any(|d| run_set.contains(&li.lines.block_of([p[0] + d[0], p[1] + d[1]])));
        if touches {
            report.orphan_contracts.push(c.key);
        }
    }
    let mut run = Run {
        li,
        run_set: run_set.clone(),
        solved: BTreeSet::new(),
        book: Default::default(),
        vertex: vec![None; g.vertices.len()],
        interior: vec![Vec::new(); g.edges.len()],
    };
    let threads = if opt.threads == 0 {
        crate::par::threads()
    } else {
        opt.threads
    };
    // The waves (none in a rebuild with nothing dirty).
    let (rmin, cmin) = run_set
        .iter()
        .fold((i64::MAX, i64::MAX), |(r, c), k| (r.min(k.0), c.min(k.1)));
    let mut waves: BTreeMap<i64, Vec<BlockKey>> = BTreeMap::new();
    for &k in &run_set {
        waves
            .entry(2 * (k.0 - rmin) + (k.1 - cmin))
            .or_default()
            .push(k);
    }
    let mut outs: BTreeMap<BlockKey, Stats> = BTreeMap::new();
    for keys in waves.values() {
        let attempts = crate::par::map(keys, threads, |&k| {
            attempt(m, &lay, &lopt, &geo, &run, &[k])
        });
        let mut joints: Vec<(BlockKey, BlockKey)> = Vec::new();
        for (&k, a) in keys.iter().zip(attempts) {
            run.commit(m, &geo, &[k], &a, &mut report);
            report.relaxed.extend(a.relaxed.iter().map(|&key| (key, k)));
            if let Some(f) = a.failed {
                match f.source {
                    Source::Run if f.contract.set_by != k => joints.push((f.contract.set_by, k)),
                    _ => report.failed_disk.push((f.key, k)),
                }
            }
            outs.insert(k, a.out.stats);
        }
        // The pairs whose contract failed even relaxed: solved together.
        for (s, b) in joints {
            let unit = [s.min(b), s.max(b)];
            let a = attempt(m, &lay, &lopt, &geo, &run, &unit);
            run.commit(m, &geo, &unit, &a, &mut report);
            report
                .relaxed
                .extend(a.relaxed.iter().map(|&key| (key, unit[1])));
            report.joint.push((unit[0], unit[1]));
            outs.remove(&unit[1]);
            outs.insert(unit[0], a.out.stats);
        }
    }
    for part in outs.into_values() {
        blocks::merge(stats, part);
    }
    report.book = run.book;
    report.solved_edges = (0..g.edges.len())
        .filter(|&e| !run.interior[e].is_empty())
        .collect();
    // A rebuild: every clean block gets its stored heights back (its
    // roads are the same as when they were solved; its borders with the
    // dirty blocks were held at the contracts made from them).
    if li.mode == Mode::Auto {
        for (k, es) in &geo.blocks {
            if run_set.contains(k) {
                continue;
            }
            let Some(st) = li.states.blocks.get(k) else {
                continue;
            };
            for &e in es {
                if !run.interior[e].is_empty() {
                    continue;
                }
                let Some((sig, hs)) = st.edges.get(&g.edges[e].id.0) else {
                    continue;
                };
                if li.sigs.get(e) == Some(sig) && hs.len() == g.edges[e].profile.len() {
                    run.interior[e] = hs.iter().map(|&h| h as f64 / 1000.0).collect();
                    report.restored_edges += 1;
                }
            }
        }
    }
    stats.local = Some(report);
    Solved {
        vertex: run.vertex,
        interior: run.interior,
    }
}

/// Each edge's block in the solve's assignment.
fn edge_blocks(geo: &Geo, edges: usize) -> Vec<BlockKey> {
    let mut out = vec![(0, 0); edges];
    for (k, es) in &geo.blocks {
        for &e in es {
            out[e] = *k;
        }
    }
    out
}

/// A first build ([`Mode::Auto`] with no block built before): the
/// region solved whole, exactly as without blocks, and the contracts of
/// every border vertex set from that solution by the block that comes
/// first in the waves – a later rebuild of any block holds them.
fn solve_fresh(
    m: &Model<'_>,
    opt: &Options,
    li: &LocalInput,
    geo: &Geo,
    stats: &mut Stats,
) -> Solved {
    let g = m.g;
    let solved = blocks::solve_blocks(m, opt, stats);
    let all: BTreeSet<BlockKey> = geo.blocks.keys().copied().collect();
    let (rmin, cmin) = all
        .iter()
        .fold((i64::MAX, i64::MAX), |(r, c), k| (r.min(k.0), c.min(k.1)));
    let wave = |k: &BlockKey| (2 * (k.0 - rmin) + (k.1 - cmin), *k);
    let mut book = crate::road_blocks::ContractBook::default();
    for (&v, &key) in &geo.key_of {
        let height = solved.vertex[v].or_else(|| {
            m.adj[v].iter().find_map(|&e| {
                let p = &solved.interior[e];
                let at_from = g.edges[e].from.0 as usize == v;
                if at_from { p.first() } else { p.last() }.copied()
            })
        });
        let Some(height) = height else {
            continue;
        };
        let Some(&setter) = geo.vblocks[v].iter().min_by_key(|k| wave(k)) else {
            continue;
        };
        let grade = one_road(m, geo, &[setter], v).and_then(|(f, _, i1, ds)| {
            let p = &solved.interior[f];
            (p.len() == m.n(f)).then(|| round6((height - p[i1]) / ds))
        });
        let at = li.lines.abs(g.vertices[v]);
        book.by_key.insert(
            key,
            Contract {
                key,
                at: [round_mm(at[0]), round_mm(at[1])],
                height,
                grade,
                set_by: setter,
            },
        );
    }
    stats.local = Some(LocalReport {
        blocks: all.len(),
        border_vertices: geo.key_of.len(),
        straddling_surfaces: geo.plane_blocks.iter().filter(|b| b.len() > 1).count(),
        book,
        solved_edges: (0..g.edges.len())
            .filter(|&e| !solved.interior[e].is_empty())
            .collect(),
        mode: "fresh",
        edge_blocks: edge_blocks(geo, g.edges.len()),
        written: all,
        ..Default::default()
    });
    solved
}

/// A rebuild's dirty blocks (spec 4.7.5 E1 *Dirty blocks*) and the blocks
/// of the state book whose roads are all gone: a block whose roads (ids
/// and [`crate::road_blocks::edge_signature`]s) differ from its stored
/// state, or that has none; then, until nothing changes, every block of a
/// junction surface shared with a dirty block, and both sides of a border
/// vertex of a dirty block whose contract on disk is missing (a new
/// crossing) or set by neither side, and of a contract on disk whose road
/// is gone next to a dirty or gone block.
fn dirty_blocks(
    m: &Model<'_>,
    li: &LocalInput,
    geo: &Geo,
) -> (BTreeMap<BlockKey, &'static str>, Vec<BlockKey>) {
    let g = m.g;
    let mut dirty: BTreeMap<BlockKey, &'static str> = BTreeMap::new();
    for (k, es) in &geo.blocks {
        let cur: BTreeMap<u64, u64> = es
            .iter()
            .map(|&e| (g.edges[e].id.0, li.sigs.get(e).copied().unwrap_or(0)))
            .collect();
        match li.states.blocks.get(k) {
            None => {
                dirty.insert(*k, "new");
            }
            Some(st) => {
                let same = st.edges.len() == cur.len()
                    && st
                        .edges
                        .iter()
                        .all(|(id, (sig, _))| cur.get(id) == Some(sig));
                if !same {
                    dirty.insert(*k, "changed");
                }
            }
        }
    }
    let gone: Vec<BlockKey> = li
        .states
        .blocks
        .keys()
        .filter(|k| !geo.blocks.contains_key(k))
        .copied()
        .collect();
    let keys: BTreeSet<u64> = geo.key_of.values().copied().collect();
    let lines = &li.lines;
    loop {
        let before = dirty.len();
        for pb in &geo.plane_blocks {
            if pb.len() > 1 && pb.iter().any(|b| dirty.contains_key(b)) {
                for b in pb {
                    dirty.entry(*b).or_insert("surface");
                }
            }
        }
        for (&v, key) in &geo.key_of {
            let bs = &geo.vblocks[v];
            if !bs.iter().any(|b| dirty.contains_key(b)) {
                continue;
            }
            let held = li
                .book
                .by_key
                .get(key)
                .is_some_and(|c| bs.contains(&c.set_by));
            if !held {
                for b in bs {
                    dirty.entry(*b).or_insert("contract");
                }
            }
        }
        for c in li.book.by_key.values() {
            if keys.contains(&c.key) {
                continue;
            }
            let p = [c.at[0] - lines.e0, lines.n0 - c.at[1]];
            let touching: BTreeSet<BlockKey> = [[-0.5, -0.5], [-0.5, 0.5], [0.5, -0.5], [0.5, 0.5]]
                .iter()
                .map(|d| lines.block_of([p[0] + d[0], p[1] + d[1]]))
                .collect();
            if touching
                .iter()
                .any(|b| dirty.contains_key(b) || gone.contains(b))
            {
                for b in touching {
                    if geo.blocks.contains_key(&b) {
                        dirty.entry(b).or_insert("contract");
                    }
                }
            }
        }
        if dirty.len() == before {
            break;
        }
    }
    (dirty, gone)
}
