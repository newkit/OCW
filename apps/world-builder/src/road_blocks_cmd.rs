//! The block-local roads pass (spec 4.7.5 E1): `world-builder roads
//! --block-km 8` cuts the region's road graph at the 8 km block lines
//! before the height solve. With `--contracts DIR` (the default mode,
//! `--block-mode auto`): a region none of whose blocks is in DIR yet is
//! solved whole and its border contracts and block states (`.roads`:
//! each block's roads with their signatures and solved heights) are
//! written from that solution; a region built before is a rebuild – only
//! its dirty blocks are solved, block-locally against the contracts, and
//! the other blocks keep their stored heights (`ocw_worldgen::road_blocks`,
//! `surface_solve`'s block-local solve). `--block-mode local` (or
//! `--only-blocks`) solves every block (those named) on its own (E1 part
//! 1). The edge ids are checked against the global index; `world-builder
//! roads-compare` measures a block-local roads file against the
//! whole-region reference and a block rebuilt later.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use ocw_world::graph::RoadGraph;
use ocw_worldgen::road_blocks::{self as rb, BlockKey, Cut, Lines, LocalInput, Mode};

/// The options of the block-local pass (set once by `roads`).
#[derive(Debug, Clone, Default)]
pub struct BlockLocal {
    /// The contracts' folder: read before the solve (blocks built before),
    /// written after it (this run's blocks).
    pub contracts: Option<PathBuf>,
    /// The edge id index's folder (W2 (a)).
    pub ids: Option<PathBuf>,
    /// Solve only these blocks (`32N/456/5400/8`, …).
    pub only: Vec<String>,
    /// The pass's report as JSON.
    pub report: Option<PathBuf>,
    /// Every block solved on its own (E1 part 1) instead of the first
    /// build / rebuild rule.
    pub local: bool,
    /// A test hook (`--test-road-change WAY`): the reference profile of
    /// this OSM way's edges lifted by a smooth bump of up to 0.5 m, as a
    /// new DEM or a moved road would change it – a one-road rebuild
    /// measured on real data without a second source.
    pub test_change_way: Option<i64>,
}

static BLOCK_LOCAL: std::sync::OnceLock<BlockLocal> = std::sync::OnceLock::new();

/// Turns the block-local pass on for this run.
pub fn enable(b: BlockLocal) {
    let _ = BLOCK_LOCAL.set(b);
}

fn options() -> Option<&'static BlockLocal> {
    BLOCK_LOCAL.get()
}

/// The pass's state between the cut and the solve's end.
pub struct Prepared {
    pub cut: Cut,
    pub input: LocalInput,
    t0: std::time::Instant,
}

/// Cuts `g` at the 8 km lines (block-local pass only; a UTM projection
/// needed) and moves the snapped ends onto their pieces.
pub fn cut(
    g: &mut RoadGraph,
    proj: &ocw_world::geo::Projection,
    snaps: &mut [ocw_worldgen::clean::Snap],
) -> Option<Prepared> {
    let opt = options()?;
    let ocw_world::geo::Projection::Utm(frame) = proj else {
        eprintln!("--block-km needs --projection utm (the block lines are the grid's)");
        std::process::exit(2);
    };
    let t0 = std::time::Instant::now();
    let lines = Lines::of_frame(frame);
    let (edges, vertices) = (g.edges.len(), g.vertices.len());
    let cut = rb::cut_at_lines(g, &lines);
    for s in snaps.iter_mut() {
        let (e, a) = cut.remap(s.onto, s.along);
        s.onto = e;
        s.along = a;
        // The snapped road end: its own edge index stays (piece 0 keeps
        // it), its end may now be another piece's – only `onto` matters
        // to the solve.
    }
    let mut input = LocalInput::new(lines, &cut);
    if let Some(dir) = &opt.contracts {
        input.book = rb::ContractBook::read_dir(dir, &lines).unwrap_or_else(|e| {
            eprintln!("--contracts: {e}");
            std::process::exit(1);
        });
        input.states = rb::StateBook::read_dir(dir, &lines).unwrap_or_else(|e| {
            eprintln!("--contracts (block states): {e}");
            std::process::exit(1);
        });
    }
    // The first build / rebuild rule needs the contracts' folder (where
    // the block states are kept).
    input.mode = if opt.local || !opt.only.is_empty() || opt.contracts.is_none() {
        Mode::Local
    } else {
        Mode::Auto
    };
    if let Some(mut way) = opt.test_change_way {
        if way == 0 {
            // `0`: the longest road wholly inside one block, 300 m and
            // more from its lines.
            let inner = |p: [f64; 2]| {
                let a = lines.abs(p);
                a.iter().all(|&x| {
                    let r = x.rem_euclid(lines.block_m);
                    r.min(lines.block_m - r) > 300.0
                })
            };
            way = g
                .edges
                .iter()
                .filter(|e| {
                    let b = lines.block_of(e.points[0]);
                    e.points.iter().all(|&p| lines.block_of(p) == b && inner(p))
                })
                .max_by(|a, b| a.length_m().total_cmp(&b.length_m()).then(b.id.cmp(&a.id)))
                .map_or(-1, |e| e.osm_way);
            if let Some(e) = g.edges.iter().find(|e| e.osm_way == way) {
                println!(
                    "block-local: test hook: OSM way {way} picked ({:.0} m in block {})",
                    e.length_m(),
                    lines.name(lines.block_of(e.points[0]))
                );
            }
        }
        let mut n = 0;
        for e in g.edges.iter_mut().filter(|e| e.osm_way == way) {
            let len = e.profile.len().max(2) as f64 - 1.0;
            for (i, h) in e.profile.iter_mut().enumerate() {
                *h += 0.5 * (std::f64::consts::PI * i as f64 / len).sin();
            }
            n += 1;
        }
        println!("block-local: test hook: {n} edges of OSM way {way} lifted by up to 0.5 m");
    }
    input.sigs = g
        .edges
        .iter()
        .map(|e| rb::edge_signature(&lines, e))
        .collect();
    if !opt.only.is_empty() {
        let mut only = BTreeSet::new();
        for n in &opt.only {
            match lines.parse(n) {
                Some(b) => {
                    only.insert(b);
                }
                None => {
                    eprintln!(
                        "--only-blocks: {n:?} is no 8 km block of zone {:?}",
                        lines.zone.map(|z| z.label())
                    );
                    std::process::exit(2);
                }
            }
        }
        input.only = Some(only);
    }
    println!(
        "block-local: {} of {edges} road edges cut at the 8 km block lines ({} cut vertices, {} → {} edges, {} → {} vertices); {} contracts and {} block states of blocks built before; mode {}",
        cut.edges_cut(),
        cut.keys.len(),
        edges,
        g.edges.len(),
        vertices,
        g.vertices.len(),
        input.book.by_key.len(),
        input.states.blocks.len(),
        match input.mode {
            Mode::Auto => "auto (first build: whole; else the dirty blocks)",
            Mode::Local => "local (every block on its own)",
        },
    );
    Some(Prepared { cut, input, t0 })
}

/// After the solve: the report, the contracts and the id check.
pub fn finish(p: &Prepared, g: &mut RoadGraph, stats: &ocw_worldgen::surface_solve::Stats) {
    let opt = options().expect("block-local pass");
    let lines = p.input.lines;
    let Some(r) = &stats.local else {
        return;
    };
    println!("{}", r.summary());
    match r.mode {
        "fresh" => println!(
            "block-local: a first build – the region solved whole ({} blocks), its {} border contracts set from that solution",
            r.blocks,
            r.book.by_key.len()
        ),
        "rebuild" => {
            println!(
                "block-local: a rebuild – {} dirty blocks solved, {} edges of the clean blocks kept their stored heights, {} blocks gone",
                r.dirty.len(),
                r.restored_edges,
                r.gone.len()
            );
            for &(b, why) in &r.dirty {
                println!("  dirty: {} ({why})", lines.name(b));
            }
        }
        _ => {}
    }
    for &(k, b) in r.relaxed.iter().take(20) {
        println!("  relaxed: contract {k:016x} in block {}", lines.name(b));
    }
    for &(a, b) in &r.joint {
        println!("  solved together: {} and {}", lines.name(a), lines.name(b));
    }
    for &(k, b) in &r.failed_disk {
        println!(
            "  REBUILD NEEDED: contract {k:016x} from disk fails in block {} even relaxed – its neighbour must be rebuilt with it",
            lines.name(b)
        );
    }
    let blocks_per = stats
        .blocks
        .iter()
        .map(|b| b.seconds)
        .fold((0.0f64, 0.0f64), |(s, m), x| (s + x, m.max(x)));
    println!(
        "block-local: {} block solves, {:.1} s in all, the longest {:.1} s",
        stats.blocks.len(),
        blocks_per.0,
        blocks_per.1
    );
    let mut files_changed = (0, 0);
    if let Some(dir) = &opt.contracts {
        // The contracts and block states of the blocks this run solved (a
        // first build: all; a rebuild: the dirty ones) – every other file
        // keeps its bytes.
        let states = rb::StateBook::of_graph(g, &r.edge_blocks, &p.input.sigs, &r.written);
        let written = r
            .book
            .write_only(dir, &lines, &r.written)
            .and_then(|c| Ok((c, states.write_blocks(dir, &lines, &r.written)?)));
        match written {
            Ok((c, s)) => {
                files_changed = (c, s);
                println!(
                    "contracts: {} set by the {} blocks of this run, {c} contract files and {s} block state files changed in {}",
                    r.book.by_key.len(),
                    r.written.len(),
                    dir.display()
                );
            }
            Err(e) => {
                eprintln!("{}: {e}", dir.display());
                std::process::exit(1);
            }
        }
    }
    let mut ids = None;
    if let Some(dir) = &opt.ids {
        let mut index = rb::IdIndex::read_dir(dir).unwrap_or_else(|e| {
            eprintln!("--ids: {e}");
            std::process::exit(1);
        });
        let (rep, changed) = rb::check_ids(g, &lines, &mut index);
        if let Err(e) = index.write_squares(dir, &changed) {
            eprintln!("{}: {e}", dir.display());
            std::process::exit(1);
        }
        println!(
            "edge ids: {} checked against the global index ({} squares of 64 km), {} re-salted, {} squares written",
            rep.checked,
            index.squares.len(),
            rep.resalted.len(),
            rep.squares_changed
        );
        ids = Some(rep);
    }
    if let Some(path) = &opt.report {
        let j = serde_json::json!({
            "blocks": r.blocks,
            "border_vertices": r.border_vertices,
            "edges_cut": p.cut.edges_cut(),
            "cut_vertices": p.cut.keys.len(),
            "pinned_run": r.pinned_run,
            "pinned_disk": r.pinned_disk,
            "relaxed": r.relaxed.len(),
            "joint": r.joint.iter().map(|&(a, b)| [lines.name(a), lines.name(b)]).collect::<Vec<_>>(),
            "failed_disk": r.failed_disk.len(),
            "height_residual_max_m": r.height_residual_max_m,
            "grade_residual_max_m": r.grade_residual_max_m,
            "straddling_surfaces": r.straddling_surfaces,
            "orphan_contracts": r.orphan_contracts.len(),
            "new_crossings": r.new_crossings.len(),
            "contracts_set": r.book.by_key.len(),
            "block_solves": stats.blocks.len(),
            "block_seconds_sum": blocks_per.0,
            "block_seconds_max": blocks_per.1,
            "solve_seconds": stats.seconds,
            "pass_seconds": p.t0.elapsed().as_secs_f64(),
            "ids_checked": ids.as_ref().map(|i| i.checked),
            "ids_resalted": ids.as_ref().map(|i| i.resalted.len()),
            "solved_edges": if opt.only.is_empty() && r.mode != "rebuild" { serde_json::Value::Null } else { serde_json::json!(r.solved_edges) },
            "mode": r.mode,
            "dirty": r.dirty.iter().map(|&(b, why)| [lines.name(b), why.to_string()]).collect::<Vec<_>>(),
            "gone": r.gone.iter().map(|&b| lines.name(b)).collect::<Vec<_>>(),
            "restored_edges": r.restored_edges,
            "written_blocks": r.written.iter().map(|&b| lines.name(b)).collect::<Vec<_>>(),
            "contract_files_changed": files_changed.0,
            "state_files_changed": files_changed.1,
        });
        if let Err(e) = std::fs::write(path, serde_json::to_string_pretty(&j).expect("json")) {
            eprintln!("{}: {e}", path.display());
        }
    }
}

// --- roads-compare -----------------------------------------------------------------

/// An original edge's height at `arc` in a graph that may hold it cut into
/// pieces (`road_blocks::piece_id`).
struct Pieces<'a> {
    g: &'a RoadGraph,
    by_id: BTreeMap<u64, usize>,
}

impl<'a> Pieces<'a> {
    fn new(g: &'a RoadGraph) -> Self {
        Self {
            g,
            by_id: g
                .edges
                .iter()
                .enumerate()
                .map(|(i, e)| (e.id.0, i))
                .collect(),
        }
    }

    /// The pieces of edge `id` in order (the edge itself if whole).
    fn of(&self, id: ocw_world::graph::EdgeId) -> Vec<usize> {
        if let Some(&i) = self.by_id.get(&id.0) {
            return vec![i];
        }
        let mut out = Vec::new();
        for k in 0u16.. {
            match self.by_id.get(&rb::piece_id(id, k).0) {
                Some(&i) => out.push(i),
                None => break,
            }
        }
        out
    }

    fn height(&self, pieces: &[usize], arc: f64) -> Option<f64> {
        let mut start = 0.0;
        for (k, &i) in pieces.iter().enumerate() {
            let len = self.g.edges[i].length_m();
            if arc <= start + len + 1e-9 || k + 1 == pieces.len() {
                return self.g.edges[i].height_at(arc - start);
            }
            start += len;
        }
        None
    }
}

fn stats_of(mut v: Vec<f64>) -> serde_json::Value {
    if v.is_empty() {
        return serde_json::json!({"n": 0});
    }
    v.sort_by(f64::total_cmp);
    let q = |f: f64| v[((v.len() - 1) as f64 * f).round() as usize];
    let mean = v.iter().sum::<f64>() / v.len() as f64;
    serde_json::json!({
        "n": v.len(), "mean": mean, "p50": q(0.5), "p95": q(0.95), "p99": q(0.99), "max": q(1.0),
        "over_0_1m": v.iter().filter(|&&x| x > 0.1).count(),
        "over_0_5m": v.iter().filter(|&&x| x > 0.5).count(),
    })
}

/// The steps and grade kinks at the vertices on block lines with two
/// roads (the cut vertices): (step m, kink per metre) each.
fn border_joins(
    g: &RoadGraph,
    lines: &Lines,
    only: Option<&BTreeSet<BlockKey>>,
) -> (Vec<f64>, Vec<f64>) {
    let adj = g.adjacency();
    let on_line = |p: [f64; 2]| {
        let [e, n] = lines.abs(p);
        let r =
            |u: f64| (u / lines.block_m - (u / lines.block_m).round()).abs() * lines.block_m < 1e-6;
        r(e) || r(n)
    };
    let (mut steps, mut kinks) = (Vec::new(), Vec::new());
    for (v, es) in adj.iter().enumerate() {
        if es.len() != 2 || !on_line(g.vertices[v]) {
            continue;
        }
        if let Some(o) = only {
            let touches = es.iter().any(|&e| {
                let edge = &g.edges[e];
                let mid =
                    ocw_worldgen::surface_solve::point_along(&edge.points, edge.length_m() / 2.0);
                o.contains(&lines.block_of(mid))
            });
            if !touches {
                continue;
            }
        }
        // Height at the vertex and the grade over the first 2.5 m leaving it.
        let end = |e: usize| {
            let edge = &g.edges[e];
            let len = edge.length_m();
            if edge.profile.len() < 2 || len < 1e-6 {
                return None;
            }
            let d = 2.5f64.min(len);
            let (h0, h1) = if edge.from.0 as usize == v {
                (edge.height_at(0.0)?, edge.height_at(d)?)
            } else {
                (edge.height_at(len)?, edge.height_at(len - d)?)
            };
            Some((h0, (h1 - h0) / d))
        };
        let (Some(a), Some(b)) = (end(es[0]), end(es[1])) else {
            continue;
        };
        steps.push((a.0 - b.0).abs());
        kinks.push((a.1 + b.1).abs());
    }
    (steps, kinks)
}

/// `world-builder roads-compare`.
pub fn compare(
    reference: &Path,
    local: &Path,
    rebuilt: Option<(&Path, &Path)>,
    blocks: &[String],
    json: Option<&Path>,
) {
    let read = |p: &Path| {
        crate::roads_cmd::read(p).unwrap_or_else(|e| {
            eprintln!("{}: {e}", p.display());
            std::process::exit(1);
        })
    };
    let (r0, r1) = (read(reference), read(local));
    let ocw_world::geo::Projection::Utm(frame) = r1.pkg.projection() else {
        eprintln!("{}: not a UTM roads file", local.display());
        std::process::exit(2);
    };
    let lines = Lines::of_frame(&frame);
    let (g0, g1) = (
        r0.pkg.graph.as_deref().expect("graph"),
        r1.pkg.graph.as_deref().expect("graph"),
    );
    // Heights of the block-local roads against the whole-region solve,
    // every 5 m of every road; apart: within 100 m of a block line.
    let p1 = Pieces::new(g1);
    let near_line = |p: [f64; 2]| {
        let [e, n] = lines.abs(p);
        let d = |u: f64| (u - (u / lines.block_m).round() * lines.block_m).abs();
        d(e).min(d(n)) < 100.0
    };
    let (mut all, mut near, mut missing) = (Vec::new(), Vec::new(), 0usize);
    let mut worst = (0.0f64, [0.0; 2]);
    for e in &g0.edges {
        let ps = p1.of(e.id);
        if ps.is_empty() {
            missing += 1;
            continue;
        }
        let len = e.length_m();
        let mut s = 0.0;
        while s <= len {
            if let (Some(a), Some(b)) = (e.height_at(s), p1.height(&ps, s)) {
                let d = (b - a).abs();
                let at = ocw_worldgen::surface_solve::point_along(&e.points, s);
                if d > worst.0 {
                    worst = (d, at);
                }
                all.push(d);
                if near_line(at) {
                    near.push(d);
                }
            }
            s += ocw_world::graph::PROFILE_STEP_M;
        }
    }
    let (steps, kinks) = border_joins(g1, &lines, None);
    let [we, wn] = lines.abs(worst.1);
    let mut out = serde_json::json!({
        "reference": reference.display().to_string(),
        "local": local.display().to_string(),
        "edges_reference": g0.edges.len(),
        "edges_local": g1.edges.len(),
        "edges_missing": missing,
        "height_diff_m": stats_of(all),
        "height_diff_near_lines_m": stats_of(near),
        "worst_at_utm": [we.round(), wn.round()],
        "border_steps_m": stats_of(steps),
        "border_grade_kinks": stats_of(kinks),
    });
    if let Some((rp, report)) = rebuilt {
        let r2 = read(rp);
        // The edges the rebuilt run solved (its --block-report).
        let solved: BTreeSet<usize> = std::fs::read_to_string(report)
            .ok()
            .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
            .and_then(|j| j["solved_edges"].as_array().cloned())
            .unwrap_or_else(|| {
                eprintln!(
                    "{}: no solved_edges (a --block-report of an --only-blocks run)",
                    report.display()
                );
                std::process::exit(1);
            })
            .iter()
            .filter_map(|v| v.as_u64().map(|x| x as usize))
            .collect();
        let g2 = r2.pkg.graph.as_deref().expect("graph");
        let only: BTreeSet<BlockKey> = blocks
            .iter()
            .map(|n| {
                lines.parse(n).unwrap_or_else(|| {
                    eprintln!("--blocks: {n:?} is no 8 km block");
                    std::process::exit(2);
                })
            })
            .collect();
        if g2.edges.len() != g1.edges.len() || g2.vertices.len() != g1.vertices.len() {
            eprintln!("{}: another graph than {}", rp.display(), local.display());
            std::process::exit(1);
        }
        // The run's blocks, put into the first build: a block rebuilt later
        // beside its published neighbours.
        let mut merged = g1.clone();
        let mut diffs = Vec::new();
        for (i, e) in g2.edges.iter().enumerate() {
            if solved.contains(&i) {
                for (a, b) in e.profile.iter().zip(&g1.edges[i].profile) {
                    diffs.push((a - b).abs());
                }
                merged.edges[i] = e.clone();
            }
        }
        let (steps, kinks) = border_joins(&merged, &lines, Some(&only));
        out["rebuilt"] = serde_json::json!({
            "file": rp.display().to_string(),
            "blocks": blocks,
            "height_diff_to_first_build_m": stats_of(diffs),
            "border_steps_m": stats_of(steps),
            "border_grade_kinks": stats_of(kinks),
        });
    }
    let text = serde_json::to_string_pretty(&out).expect("json");
    println!("{text}");
    if let Some(p) = json
        && let Err(e) = std::fs::write(p, &text)
    {
        eprintln!("{}: {e}", p.display());
    }
}
