//! Where the railings of a package's bridges stand (spec 4.8.6): how many
//! sides are whole, cut at an end, left as stubs, short pieces or with gaps,
//! and where the barriers of two bridges stand in each other – as stored
//! (`before`) and as this source's clip cuts them (`after`).
//!
//! `bridge-rails PACKAGE...` prints the counts of each package;
//! `--near LAT,LON,R` lists the bridges within R metres with their runs,
//! `--list N` the first N sides with one of these before or after, and what
//! is there now; `--out FILE` writes the package as cut anew.

use ocw_world::bridge_clip::{clip_bridges, structure_conflicts};
use ocw_world::bridges::Bridge;
use ocw_world::package::WorldPackage;
use std::collections::HashMap;

/// A run shorter than this and than half of the side is a stub (m).
const STUB_M: f32 = 3.0;
/// One shorter than this and than half of the side is a short piece (m).
const SHORT_M: f32 = 8.0;
/// Barriers of two bridges nearer than this stand in each other (m), from
/// this length on (m).
const DOUBLE_M: f32 = 0.45;
const DOUBLE_FROM_M: f32 = 2.0;

#[derive(Default)]
struct Count {
    sides: usize,
    cut: usize,
    none: usize,
    stubs: usize,
    short: usize,
    double: (usize, f32),
    gaps: usize,
    either: usize,
}

type Run = [f32; 2];
type Point = [f32; 3];

fn runs(b: &Bridge, side: usize) -> Vec<Run> {
    let all = b.barriers(side).into_iter();
    all.map(|r| [r.from_m(), r.to_m()]).collect()
}

/// Whether a cut left a stub on a side, a gap, and a short piece.
fn broken(runs: &[Run], len: f32) -> [bool; 3] {
    let least = runs.iter().map(|r| r[1] - r[0]).fold(len, f32::min);
    let part = least < len / 2.0 - 0.05;
    [
        part && least < STUB_M,
        runs.len() > 1,
        part && (STUB_M..SHORT_M).contains(&least),
    ]
}

/// A side: its bridge's index, 0 or 1.
type Side = (usize, usize);

/// Per side how much of its barriers stands in another bridge's (m), and
/// where.
fn doubles(pkg: &WorldPackage) -> HashMap<Side, (f32, [f32; 3])> {
    const STEP: f32 = 0.25;
    let mut at: HashMap<(i32, i32), Vec<(Point, usize)>> = HashMap::new();
    let mut all = Vec::new();
    let cell = |p: [f32; 3]| (p[0].floor() as i32, p[2].floor() as i32);
    for (i, b) in bridges(pkg).enumerate() {
        for side in 0..2 {
            for r in b.barriers(side) {
                let mut s = r.from_m();
                while s <= r.to_m() {
                    let p = b.side_point(s, r.off_at(s));
                    all.push((p, i, side));
                    at.entry(cell(p)).or_default().push((p, i));
                    s += STEP;
                }
            }
        }
    }
    // (Two bridges going on in each other meet at one place only.)
    let near = |p: [f32; 3], i: usize| {
        let (x, z) = cell(p);
        let round = (-1..=1).flat_map(|a| (-1..=1).map(move |b| (x + a, z + b)));
        round.filter_map(|c| at.get(&c)).flatten().any(|(q, j)| {
            *j != i && (q[0] - p[0]).hypot(q[2] - p[2]) < DOUBLE_M && (q[1] - p[1]).abs() < 1.5
        })
    };
    let mut out: HashMap<Side, (f32, [f32; 3])> = HashMap::new();
    for (p, i, side) in all {
        if near(p, i) {
            out.entry((i, side)).or_insert((0.0, p)).0 += STEP;
        }
    }
    out.retain(|_, v| v.0 >= DOUBLE_FROM_M);
    out
}

fn bridges(pkg: &WorldPackage) -> impl Iterator<Item = &Bridge> {
    pkg.bridges.iter().flat_map(|t| t.values().flatten())
}

fn count(pkg: &WorldPackage) -> Count {
    let mut c = Count::default();
    for b in bridges(pkg) {
        for side in 0..2 {
            let (runs, len) = (runs(b, side), b.length_m());
            let kept: f32 = runs.iter().map(|r| r[1] - r[0]).sum();
            c.sides += 1;
            c.cut += usize::from(kept < len - 0.2);
            c.none += usize::from(runs.is_empty());
            let [stub, gap, short] = broken(&runs, len);
            c.short += usize::from(short);
            c.stubs += usize::from(stub);
            c.gaps += usize::from(gap);
            c.either += usize::from(stub || gap);
        }
    }
    let d = doubles(pkg);
    c.double = (d.len(), d.values().map(|v| v.0).sum());
    c
}

fn line(what: &str, c: &Count) {
    println!(
        "  {what}: {} sides, {} cut, {} without railing, {} with stubs under {STUB_M} m, {} with gaps, {} with either; {} with pieces under {SHORT_M} m and half of the side; {:.0} m of {} standing in another bridge's",
        c.sides, c.cut, c.none, c.stubs, c.gaps, c.either, c.short, c.double.1, c.double.0
    );
}

/// The bridges within `r` metres of a place.
fn list(pkg: &WorldPackage, [lat, lon, r]: [f64; 3]) {
    let p = pkg.projection().project(lat, lon);
    println!("  at {:.1} {:.1}", p[0], p[1]);
    let close = |b: &Bridge| {
        b.deck_near(p[0] as f32, p[1] as f32)
            .is_some_and(|(d, _)| f64::from(d) < r)
    };
    for (k, l) in pkg.bridges.iter().flatten() {
        for (i, b) in l.iter().enumerate().filter(|(_, b)| close(b)) {
            println!("  {},{}#{i} length {:.2} {b:?}", k.x, k.z, b.length_m());
        }
    }
}

fn main() -> Result<(), String> {
    let mut near: Option<[f64; 3]> = None;
    let mut most = 0;
    let mut out = None;
    let mut files = Vec::new();
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        if a == "--list" {
            let n = args.next().and_then(|n| n.parse().ok());
            most = n.ok_or("--list N")?;
        } else if a == "--out" {
            out = Some(args.next().ok_or("--out FILE")?);
        } else if a == "--near" {
            let v: Vec<f64> = args
                .next()
                .ok_or("--near LAT,LON,R")?
                .split(',')
                .map(|t| t.parse().map_err(|e| format!("{e}")))
                .collect::<Result<_, String>>()?;
            near = Some([v[0], v[1], v[2]]);
        } else {
            files.push(a);
        }
    }
    for f in files {
        println!("{f}");
        let bytes = std::fs::read(&f).map_err(|e| e.to_string())?;
        let mut pkg = match WorldPackage::from_bytes(&bytes) {
            Ok(p) => p,
            Err(e) => {
                println!("  not read: {e}");
                continue;
            }
        };
        drop(bytes);
        if let Some(n) = near {
            list(&pkg, n);
        }
        line("before", &count(&pkg));
        let was: Vec<[Vec<Run>; 2]> = bridges(&pkg)
            .map(|b| [0, 1].map(|side| runs(b, side)))
            .collect();
        let all = pkg.bridges.iter_mut();
        for b in all.flat_map(|t| t.values_mut().flatten()) {
            b.rails = None;
            b.sides = Default::default();
        }
        println!("  {}", clip_bridges(&mut pkg).summary());
        line("after", &count(&pkg));
        println!(
            "  {} structure(s) on a road",
            structure_conflicts(&pkg).len()
        );
        let proj = pkg.projection();
        let double = doubles(&pkg);
        for ((i, side), (m, p)) in &double {
            let (lat, lon) = proj.unproject([f64::from(p[0]), f64::from(p[2])]);
            let b = bridges(&pkg).nth(*i).expect("bridge");
            if most > 0 {
                println!(
                    "    {lat:.5} {lon:.5} way {} side {side}: {m:.1} m double",
                    b.osm_way
                );
            }
        }
        let mut left = most;
        for (b, was) in bridges(&pkg).zip(&was) {
            for (side, was) in was.iter().enumerate() {
                let len = b.length_m();
                let is = broken(&runs(b, side), len).contains(&true);
                if left == 0 || !(is || broken(was, len).contains(&true)) {
                    continue;
                }
                left -= 1;
                let (p, _) = b.at(len / 2.0);
                let (lat, lon) = proj.unproject([f64::from(p[0]), f64::from(p[2])]);
                let now = b.barriers(side);
                let now: Vec<_> = now
                    .iter()
                    .map(|r| (r.railing, r.from_m(), r.to_m()))
                    .collect();
                println!(
                    "    {lat:.5} {lon:.5} way {} side {side} of {len:.1} m: {was:.1?} -> {now:.1?}{}",
                    b.osm_way,
                    if is { " STILL" } else { "" }
                );
            }
        }
        if let Some(n) = near {
            list(&pkg, n);
        }
        if let Some(f) = &out {
            std::fs::write(f, pkg.to_bytes()).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}
