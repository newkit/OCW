//! `world-builder junction-steps` (spec 4.8.10 W2c, junction heights): the
//! steps between touching roads of a package – the pairs
//! [`ocw_worldgen::junction_heights::pairs`] finds on its finished road
//! heights, by what the build does with them (levelled, real by tag, too
//! large) – and with `--before` the comparison with a build without the
//! levelling (same sources, `OCW_JUNCTION_HEIGHTS=off`): how many steps
//! the ramps fixed, how many are left, and the ramps themselves (length,
//! added grade, height change) from the two packages' profiles.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use ocw_world::graph::{PROFILE_STEP_M, RoadGraph};
use ocw_worldgen::junction_heights::{self as jh, MAX_STEP_M, Pair, STEP_M, Verdict};

/// A profile change below this (m) is no change.
const CHANGED_M: f64 = 0.02;
/// Steps whose worst points lie within this (m) are one junction.
const SPOT_M: f64 = 30.0;

fn pct(v: &mut [f64], q: f64) -> f64 {
    if v.is_empty() {
        return 0.0;
    }
    v.sort_by(f64::total_cmp);
    v[((v.len() - 1) as f64 * q).round() as usize]
}

fn dist(name: &str, mut v: Vec<f64>, unit: &str) -> String {
    format!(
        "  {name}: {} values, median {:.3}{unit}, p90 {:.3}{unit}, max {:.3}{unit}",
        v.len(),
        pct(&mut v, 0.5),
        pct(&mut v, 0.9),
        pct(&mut v, 1.0)
    )
}

/// The number of junctions (clusters of worst points within [`SPOT_M`]).
fn spots(points: &[[f64; 2]]) -> usize {
    let n = points.len();
    let mut parent: Vec<usize> = (0..n).collect();
    fn find(p: &mut [usize], i: usize) -> usize {
        let mut r = i;
        while p[r] != r {
            r = p[r];
        }
        p[i] = r;
        r
    }
    let mut grid: HashMap<(i64, i64), Vec<usize>> = HashMap::new();
    let key = |p: [f64; 2]| {
        (
            (p[0] / SPOT_M).floor() as i64,
            (p[1] / SPOT_M).floor() as i64,
        )
    };
    for (i, p) in points.iter().enumerate() {
        grid.entry(key(*p)).or_default().push(i);
    }
    for (i, p) in points.iter().enumerate() {
        let (x, z) = key(*p);
        for dx in -1..=1 {
            for dz in -1..=1 {
                for &j in grid.get(&(x + dx, z + dz)).into_iter().flatten() {
                    let q = points[j];
                    if j != i && (p[0] - q[0]).hypot(p[1] - q[1]) <= SPOT_M {
                        let (a, b) = (find(&mut parent, i), find(&mut parent, j));
                        parent[a] = b;
                    }
                }
            }
        }
    }
    (0..n).filter(|&i| find(&mut parent, i) == i).count()
}

fn load(path: &Path) -> (RoadGraph, ocw_world::geo::Projection) {
    let pkg = crate::read_package(path);
    let proj = pkg.projection();
    let Some(g) = pkg.graph.clone() else {
        eprintln!("{}: no road graph", path.display());
        std::process::exit(1);
    };
    ((*g).clone(), proj)
}

fn worst_at(p: &Pair) -> [f64; 2] {
    p.worst().map_or([0.0; 2], |s| s.at)
}

fn report(name: &str, ps: &[Pair]) {
    let c = jh::counts(ps);
    let steps: Vec<&Pair> = ps.iter().filter(|p| p.max_dh() > STEP_M).collect();
    println!(
        "{name}: {} touching pairs, {} with a step over {STEP_M} m at {} junctions ({}); steps over 1 m {}, over {MAX_STEP_M} m {}",
        c.pairs,
        c.steps,
        spots(&steps.iter().map(|p| worst_at(p)).collect::<Vec<_>>()),
        c.by.iter()
            .map(|(k, n)| format!("{k} {n}"))
            .collect::<Vec<_>>()
            .join(", "),
        steps.iter().filter(|p| p.max_dh() > 1.0).count(),
        steps.iter().filter(|p| p.max_dh() > MAX_STEP_M).count(),
    );
}

/// `world-builder junction-steps`.
pub fn run(world: &Path, before: Option<&PathBuf>, pbfs: &[PathBuf], list: usize) {
    let (g, proj) = load(world);
    let layers = if pbfs.is_empty() {
        HashMap::new()
    } else {
        ocw_worldgen::plan_check::read_layers_all(pbfs).unwrap_or_else(|e| {
            eprintln!("{e}");
            std::process::exit(1);
        })
    };
    let mut lines = Vec::new();
    for p in pbfs {
        match jh::read_walls(p, (-90.0, -180.0, 90.0, 180.0)) {
            Ok(w) => lines.extend(w),
            Err(e) => eprintln!("{}: {e}", p.display()),
        }
    }
    let walls = jh::Walls::new(lines.into_iter().map(|(k, pts)| {
        (
            k,
            pts.into_iter()
                .map(|(la, lo)| proj.project(la, lo))
                .collect::<Vec<_>>(),
        )
    }));
    println!(
        "{} roads, {} layered ways, {} wall / embankment / cliff segments",
        g.edges.len(),
        layers.len(),
        walls.len()
    );
    let layer_of = |g: &RoadGraph, e: usize| layers.get(&g.edges[e].osm_way).copied().unwrap_or(0);
    let plan = ocw_worldgen::surface_plan::of_graph(&g);
    let after = jh::pairs_in(&g, |e| layer_of(&g, e), &walls, &plan);
    let Some(before) = before else {
        report("package", &after);
        return;
    };
    let (gb, _) = load(before);
    if gb.edges.len() != g.edges.len()
        || gb
            .edges
            .iter()
            .zip(&g.edges)
            .any(|(a, b)| a.points != b.points || a.osm_way != b.osm_way)
    {
        eprintln!("the two packages' road graphs differ (not one build's sources)");
        std::process::exit(1);
    }
    let bef = jh::pairs_in(&gb, |e| layer_of(&gb, e), &walls, &plan);
    report("before", &bef);
    report("after", &after);
    let after_of: BTreeMap<(usize, usize), &Pair> =
        after.iter().map(|p| ((p.minor, p.major), p)).collect();
    // The steps of the build without levelling, and what became of them.
    let mut by: BTreeMap<&str, Vec<&Pair>> = BTreeMap::new();
    let mut real: BTreeMap<&str, usize> = BTreeMap::new();
    for p in bef.iter().filter(|p| p.max_dh() > STEP_M) {
        let now = after_of
            .get(&(p.minor, p.major))
            .map_or(0.0, |a| a.max_dh());
        let k = match p.verdict() {
            Verdict::Real(r) => {
                *real.entry(r.name()).or_default() += 1;
                "excluded as real"
            }
            Verdict::TooLarge => "left: too large (over the limit before)",
            _ if now <= STEP_M => "fixed",
            _ if now <= 0.5 => "left: 0.3 – 0.5 m after",
            _ => "left: over 0.5 m after",
        };
        by.entry(k).or_default().push(p);
    }
    let stepped: std::collections::BTreeSet<(usize, usize)> = bef
        .iter()
        .filter(|b| b.max_dh() > STEP_M)
        .map(|b| (b.minor, b.major))
        .collect();
    let new: Vec<&Pair> = after
        .iter()
        .filter(|a| a.max_dh() > STEP_M && !stepped.contains(&(a.minor, a.major)))
        .collect();
    println!(
        "steps over {STEP_M} m before: {} pairs at {} junctions",
        by.values().map(Vec::len).sum::<usize>(),
        spots(
            &by.values()
                .flatten()
                .map(|p| worst_at(p))
                .collect::<Vec<_>>()
        )
    );
    for (k, v) in &by {
        println!(
            "  {k}: {} pairs at {} junctions",
            v.len(),
            spots(&v.iter().map(|p| worst_at(p)).collect::<Vec<_>>())
        );
    }
    println!(
        "  excluded as real by tag: {}",
        real.iter()
            .map(|(k, n)| format!("{k} {n}"))
            .collect::<Vec<_>>()
            .join(", ")
    );
    println!("  new steps after (not a step before): {} pairs", new.len());
    for (k, v) in &by {
        if k.starts_with("left") {
            for p in v.iter().take(list) {
                let a = worst_at(p);
                let (lat, lon) = proj.unproject(a);
                println!(
                    "    {k}: edges {} / {} at ({:.1}, {:.1}) {lat:.5},{lon:.5}: {:.2} m before, {:.2} m after",
                    p.minor,
                    p.major,
                    a[0],
                    a[1],
                    p.max_dh(),
                    after_of
                        .get(&(p.minor, p.major))
                        .map_or(0.0, |x| x.max_dh())
                );
            }
        }
    }
    // The ramps: the roads whose profile changed.
    let (mut lens, mut grades, mut dhs, mut over_limit) = (Vec::new(), Vec::new(), Vec::new(), 0);
    let mut worst_grade: Vec<(f64, usize)> = Vec::new();
    for (e, (a, b)) in g.edges.iter().zip(&gb.edges).enumerate() {
        if a.profile.len() != b.profile.len() || a.profile.len() < 2 {
            continue;
        }
        let d: Vec<f64> = a
            .profile
            .iter()
            .zip(&b.profile)
            .map(|(x, y)| x - y)
            .collect();
        let changed: Vec<usize> = (0..d.len()).filter(|&i| d[i].abs() > CHANGED_M).collect();
        let (Some(&i0), Some(&i1)) = (changed.first(), changed.last()) else {
            continue;
        };
        let len = a.length_m();
        let arc = |i: usize| (i as f64 * PROFILE_STEP_M).min(len);
        lens.push(arc(i1) - arc(i0) + PROFILE_STEP_M.min(len));
        dhs.push(d.iter().map(|x| x.abs()).fold(0.0, f64::max));
        let mut added = 0.0f64;
        let (mut ga, mut gbm) = (0.0f64, 0.0f64);
        for i in 0..d.len() - 1 {
            let ds = arc(i + 1) - arc(i);
            if ds < 1.0 {
                continue;
            }
            added = added.max((d[i + 1] - d[i]).abs() / ds);
            ga = ga.max(((a.profile[i + 1] - a.profile[i]) / ds).abs());
            gbm = gbm.max(((b.profile[i + 1] - b.profile[i]) / ds).abs());
        }
        grades.push(added * 100.0);
        worst_grade.push((added, e));
        let (limit, _) = ocw_worldgen::profile::limits(a.class);
        if ga > limit + 0.01 + 1e-3 && gbm <= limit + 0.01 + 1e-3 {
            over_limit += 1;
        }
    }
    println!(
        "ramps: {} roads changed by over {CHANGED_M} m; {over_limit} of them now steeper than their class grade + 1 % (they were not)",
        lens.len()
    );
    println!("{}", dist("ramp length (m)", lens, " m"));
    println!("{}", dist("added grade (%)", grades.clone(), " %"));
    println!(
        "  roads moved over {MAX_STEP_M} m (+ 10 cm): {}",
        dhs.iter().filter(|&&d| d > MAX_STEP_M + 0.1).count()
    );
    println!("{}", dist("height change (m)", dhs, " m"));
    let mut hist = [0usize; 6];
    for g in &grades {
        let k = match *g {
            x if x <= 2.0 => 0,
            x if x <= 5.0 => 1,
            x if x <= 10.0 => 2,
            x if x <= 15.0 => 3,
            x if x <= 25.0 => 4,
            _ => 5,
        };
        hist[k] += 1;
    }
    println!(
        "  added grade: up to 2 % {}, 2 – 5 % {}, 5 – 10 % {}, 10 – 15 % {}, 15 – 25 % {}, over 25 % {}",
        hist[0], hist[1], hist[2], hist[3], hist[4], hist[5]
    );
    worst_grade.sort_by(|a, b| b.0.total_cmp(&a.0));
    for &(x, e) in worst_grade.iter().take(list) {
        let ed = &g.edges[e];
        let mid = ed.points[ed.points.len() / 2];
        println!(
            "    steepest ramp: edge {e} ({:?}, {:.0} m) +{:.1} % near ({:.1}, {:.1})",
            ed.class,
            ed.length_m(),
            x * 100.0,
            mid[0],
            mid[1]
        );
    }
}
