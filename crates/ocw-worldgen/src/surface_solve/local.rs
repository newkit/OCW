//! The block-local height solve (spec 4.7.5 E1, Q3 (b)): the road graph
//! is solved **uncut** – the 8 km lines are cut into it only after the
//! solve ([`crate::road_blocks::cut_solved`]) – so the solve sees no
//! difference at a cut point: smoothing, grade and curvature limits,
//! junction surfaces, bridges and ties continue across a line as if the
//! road were whole, and the contracts at the cut points are the road's
//! own heights.
//!
//! - **First build ([`Mode::Auto`], nothing on disk):** the region solved
//!   whole, exactly as without blocks ([`blocks::solve_blocks`]).
//! - **Block by block ([`Mode::Local`]; a rebuild):** the 8 km blocks
//!   solved one after the other in the fixed order of the joint solve
//!   (4.8.10 B3), each with a **margin** of its neighbours' roads
//!   ([`crate::road_blocks::LocalInput::margin_m`]: free where not
//!   solved yet, held where solved), so a block's roads near a line are
//!   solved as the whole road would be, and a block's problem stays a
//!   block's size (memory). A road crossing a line is one road of the
//!   solve: its pieces never meet at a contract inside the solve.
//! - **A rebuild:** only the dirty blocks ([`dirty_blocks`]) are solved;
//!   every node of a clean block – a road sample, a vertex – is **held at
//!   its stored height** ([`crate::road_blocks::StateBook`]), also where
//!   the road continues into a dirty block, so the dirty block meets its
//!   clean neighbours with the solve's own rows (no step, the grade and
//!   curvature limits across the line); the clean blocks' pieces get their
//!   stored heights back byte for byte after the cut.

use std::collections::{BTreeMap, BTreeSet};

use super::blocks::{self, Solved, State};
use super::*;
use crate::road_blocks::{BlockKey, LocalInput, LocalReport, Mode, profile_at, stored_heights};

/// How near a seam between held and solved nodes a relaxed limit counts
/// as the seam's (m).
const NEAR_SEAM_M: f64 = 10.0;

/// Per junction surface: the blocks of every place on it – its vertex,
/// members, inner roads and its arms up to one sample past their mouths
/// (spec 4.7.5 Q2 (a): a rebuild solves a surface whole, with every block
/// it reaches into).
fn plane_blocks(m: &Model<'_>, li: &LocalInput) -> Vec<Vec<BlockKey>> {
    let g = m.g;
    let l = &li.lines;
    let ne = g.edges.len();
    m.plan
        .junctions
        .iter()
        .map(|jp| {
            let mut b = vec![l.block_of(g.vertices[jp.vertex as usize])];
            for &v in &jp.members {
                b.push(l.block_of(g.vertices[v as usize]));
            }
            for &e in jp.inner.iter().filter(|&&e| e < ne) {
                b.extend(m.samples[e].pos.iter().map(|&p| l.block_of(p)));
            }
            for arm in jp.arms.iter().filter(|a| a.edge < ne) {
                let s = &m.samples[arm.edge];
                let reach = arm.mouth_m + PROFILE_STEP_M;
                for (i, &p) in s.pos.iter().enumerate() {
                    let d = if arm.at_from {
                        s.arcs[i]
                    } else {
                        s.len - s.arcs[i]
                    };
                    if d <= reach {
                        b.push(l.block_of(p));
                    }
                }
            }
            b.sort_unstable();
            b.dedup();
            b
        })
        .collect()
}

/// Adds every block of a junction surface that reaches into `set` (until
/// nothing changes), with the reason `why`.
fn close_surfaces(
    set: &mut BTreeMap<BlockKey, &'static str>,
    planes: &[Vec<BlockKey>],
    present: &BTreeSet<BlockKey>,
    why: &'static str,
) {
    loop {
        let before = set.len();
        for pb in planes {
            if pb.len() > 1 && pb.iter().any(|b| set.contains_key(b)) {
                for b in pb.iter().filter(|b| present.contains(b)) {
                    set.entry(*b).or_insert(why);
                }
            }
        }
        if set.len() == before {
            break;
        }
    }
}

/// What the solve holds from the start: per vertex its stored height, per
/// edge its interior samples (NaN where free), the number of nodes held.
struct Held {
    vertex: Vec<Option<f64>>,
    samples: Vec<Vec<f64>>,
    nodes: usize,
}

/// The stored heights of every node of the uncut graph that lies on a
/// piece of a block not in `run` with a stored state (a sample on a line
/// belongs to both pieces: held if either is).
fn held_nodes(m: &Model<'_>, li: &LocalInput, run: &BTreeSet<BlockKey>) -> Held {
    let g = m.g;
    let mut held = Held {
        vertex: vec![None; g.vertices.len()],
        samples: vec![Vec::new(); g.edges.len()],
        nodes: 0,
    };
    for e in 0..g.edges.len() {
        let ps = &li.cut.by_edge[e];
        let stored: Vec<Option<Vec<f64>>> = ps
            .iter()
            .map(|&i| {
                let p = &li.cut.pieces[i];
                if run.contains(&p.block) {
                    None
                } else {
                    stored_heights(li, p)
                }
            })
            .collect();
        if stored.iter().all(Option::is_none) {
            continue;
        }
        let edge = &g.edges[e];
        if let Some(Some(hs)) = stored.first() {
            let v = &mut held.vertex[edge.from.0 as usize];
            if v.is_none() {
                *v = Some(hs[0]);
                held.nodes += 1;
            }
        }
        if let Some(Some(hs)) = stored.last() {
            let v = &mut held.vertex[edge.to.0 as usize];
            if v.is_none() {
                *v = hs.last().copied();
                held.nodes += 1;
            }
        }
        let n = m.n(e);
        let arcs = &m.samples[e].arcs;
        let mut row = vec![f64::NAN; n];
        let mut any = false;
        for (i, &a) in arcs.iter().enumerate().take(n.saturating_sub(1)).skip(1) {
            for (k, &pi) in ps.iter().enumerate() {
                let p = &li.cut.pieces[pi];
                let inside = a >= p.start_m - 1e-6 && a <= p.start_m + p.len_m + 1e-6;
                if let (true, Some(hs)) = (inside, &stored[k]) {
                    row[i] = profile_at(hs, p.len_m, a - p.start_m);
                    any = true;
                    held.nodes += 1;
                    break;
                }
            }
        }
        if any {
            held.samples[e] = row;
        }
    }
    held
}

/// The seams of a run: every held node next to a solved one along its
/// road (positions).
fn seams(m: &Model<'_>, held: &Held) -> Vec<[f64; 2]> {
    let g = m.g;
    let mut out = Vec::new();
    for (e, edge) in g.edges.iter().enumerate() {
        let n = m.n(e);
        if n < 2 {
            continue;
        }
        let is_held = |i: usize| {
            if i == 0 {
                held.vertex[edge.from.0 as usize].is_some()
            } else if i + 1 == n {
                held.vertex[edge.to.0 as usize].is_some()
            } else {
                held.samples[e].get(i).is_some_and(|h| !h.is_nan())
            }
        };
        let flags: Vec<bool> = (0..n).map(is_held).collect();
        if flags.iter().all(|&f| f) || !flags.iter().any(|&f| f) {
            continue;
        }
        for i in 0..n {
            let next = (i > 0 && !flags[i - 1]) || (i + 1 < n && !flags[i + 1]);
            if flags[i] && next {
                out.push(m.samples[e].pos[i]);
            }
        }
    }
    out
}

pub(super) fn solve_local(
    m: &Model<'_>,
    opt: &Options,
    li: &LocalInput,
    stats: &mut Stats,
) -> Solved {
    let present = li.cut.blocks();
    let planes = plane_blocks(m, li);
    let mut report = LocalReport {
        blocks: present.len(),
        border_vertices: li.cut.border.len(),
        straddling_surfaces: planes.iter().filter(|b| b.len() > 1).count(),
        mode: "local",
        ..Default::default()
    };
    let mut dirty = BTreeMap::new();
    let mut gone = Vec::new();
    if li.mode == Mode::Auto {
        let setters: BTreeSet<BlockKey> = li.book.by_key.values().map(|c| c.set_by).collect();
        let built = present
            .iter()
            .any(|k| li.states.blocks.contains_key(k) || setters.contains(k));
        if !built {
            // A first build: the region solved whole.
            let solved = blocks::solve_blocks(m, opt, stats);
            report.mode = "fresh";
            report.written = present;
            stats.local = Some(report);
            return solved;
        }
        report.mode = "rebuild";
        (dirty, gone) = dirty_blocks(li, &planes, &present);
    }
    let run_set: BTreeSet<BlockKey> = match li.mode {
        Mode::Auto => dirty.keys().copied().collect(),
        Mode::Local => match &li.only {
            None => present.clone(),
            Some(only) => {
                let mut set: BTreeMap<BlockKey, &'static str> = only
                    .iter()
                    .filter(|b| present.contains(b))
                    .map(|&b| (b, "named"))
                    .collect();
                close_surfaces(&mut set, &planes, &present, "surface");
                dirty = set.clone();
                set.into_keys().collect()
            }
        },
    };
    // Disk contracts on a border of this run whose road is gone; roads
    // crossing to a block built elsewhere without a contract.
    let keys: BTreeSet<u64> = li.cut.border.iter().map(|b| b.0).collect();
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
    for (key, bs) in &li.cut.border {
        if bs.iter().any(|b| run_set.contains(b))
            && bs.iter().any(|b| !run_set.contains(b))
            && !li.book.by_key.contains_key(key)
        {
            report.new_crossings.push(*key);
        }
    }
    // What the run holds: the stored heights of the blocks not in it; the
    // surfaces wholly outside it are left out.
    let held = held_nodes(m, li, &run_set);
    report.held_nodes = held.nodes;
    let seam = seams(m, &held);
    let plane_off: Vec<bool> = planes
        .iter()
        .map(|pb| !pb.iter().any(|b| run_set.contains(b)))
        .collect();
    let start = State::held(m, held.vertex, held.samples, plane_off);
    let lopt = Options {
        block_m: li.lines.block_m,
        anchor: Some(li.lines.anchor()),
        ring_m: li.margin_m.min(li.lines.block_m),
        stage_blocks: opt.threads == 1,
        ..*opt
    };
    let first_relaxed = stats.relaxed.len();
    let first_block = stats.blocks.len();
    let solved = blocks::solve_from(m, &lopt, start, stats);
    report.block_solves = stats.blocks.len() - first_block;
    if !seam.is_empty() {
        report.border_relaxed = stats.relaxed[first_relaxed..]
            .iter()
            .filter(|r| {
                r.over > 2.0 * VIOLATION_M && seam.iter().any(|&p| seg_len(p, r.at) <= NEAR_SEAM_M)
            })
            .count();
    }
    report.dirty = dirty.into_iter().collect();
    report.gone = gone.clone();
    report.written = run_set.iter().chain(&gone).copied().collect();
    stats.local = Some(report);
    solved
}

/// A rebuild's dirty blocks (spec 4.7.5 E1 *Dirty blocks*) and the blocks
/// of the state book whose roads are all gone: a block whose pieces (ids
/// and [`crate::road_blocks::edge_signature`]s) differ from its stored
/// state, or that has none; then, until nothing changes, every block of a
/// junction surface shared with a dirty block (Q2 (a)), and both sides of
/// a border vertex of a dirty block whose contract on disk is missing (a
/// new crossing) or set by neither side, and of a contract on disk whose
/// road is gone next to a dirty or gone block.
fn dirty_blocks(
    li: &LocalInput,
    planes: &[Vec<BlockKey>],
    present: &BTreeSet<BlockKey>,
) -> (BTreeMap<BlockKey, &'static str>, Vec<BlockKey>) {
    let mut cur: BTreeMap<BlockKey, BTreeMap<u64, u64>> = BTreeMap::new();
    for p in &li.cut.pieces {
        cur.entry(p.block).or_default().insert(p.id, p.sig);
    }
    let mut dirty: BTreeMap<BlockKey, &'static str> = BTreeMap::new();
    for (k, es) in &cur {
        match li.states.blocks.get(k) {
            None => {
                dirty.insert(*k, "new");
            }
            Some(st) => {
                let same = st.edges.len() == es.len()
                    && st
                        .edges
                        .iter()
                        .all(|(id, (sig, _))| es.get(id) == Some(sig));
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
        .filter(|k| !present.contains(k))
        .copied()
        .collect();
    let keys: BTreeSet<u64> = li.cut.border.iter().map(|b| b.0).collect();
    let lines = &li.lines;
    loop {
        let before = dirty.len();
        close_surfaces(&mut dirty, planes, present, "surface");
        for (key, bs) in &li.cut.border {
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
                    if present.contains(&b) {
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
