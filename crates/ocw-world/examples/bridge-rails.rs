//! Where the railings of a package's bridges stand (spec 4.8.6): how many
//! sides are whole, cut at an end, left as stubs or with gaps – as stored
//! (`before`) and as this source's clip cuts them (`after`).
//!
//! `bridge-rails PACKAGE...` prints the counts of each package;
//! `--near LAT,LON,R` lists the bridges within R metres with their runs,
//! `--list N` the first N sides with a stub or a gap before, and what is
//! there after.

use ocw_world::bridge_clip::{clip_bridges, structure_conflicts};
use ocw_world::bridges::Bridge;
use ocw_world::package::WorldPackage;

/// A run shorter than this beside a cut is a stub (m).
const STUB_M: f32 = 3.0;

#[derive(Default)]
struct Count {
    sides: usize,
    cut: usize,
    none: usize,
    stubs: usize,
    gaps: usize,
    either: usize,
}

type Run = [f32; 2];

fn runs(b: &Bridge, side: usize) -> Vec<Run> {
    let all = b.barriers(side).into_iter();
    all.map(|r| [r.from_m(), r.to_m()]).collect()
}

/// Whether a cut left a stub on a side, and a gap.
fn broken(runs: &[Run], len: f32) -> [bool; 2] {
    let kept: f32 = runs.iter().map(|r| r[1] - r[0]).sum();
    let short = runs.iter().any(|r| r[1] - r[0] < STUB_M);
    [kept < len - 0.2 && short, runs.len() > 1]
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
            let [stub, gap] = broken(&runs, len);
            c.stubs += usize::from(stub);
            c.gaps += usize::from(gap);
            c.either += usize::from(stub || gap);
        }
    }
    c
}

fn line(what: &str, c: &Count) {
    println!(
        "  {what}: {} sides, {} cut, {} without railing, {} with stubs under {STUB_M} m, {} with gaps, {} with either",
        c.sides, c.cut, c.none, c.stubs, c.gaps, c.either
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
    let mut files = Vec::new();
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        if a == "--list" {
            let n = args.next().and_then(|n| n.parse().ok());
            most = n.ok_or("--list N")?;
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
        let mut left = most;
        for (b, was) in bridges(&pkg).zip(&was) {
            for (side, was) in was.iter().enumerate() {
                let len = b.length_m();
                if left == 0 || !broken(was, len).contains(&true) {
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
                    "    {lat:.5} {lon:.5} way {} side {side} of {len:.1} m: {was:.1?} -> {now:.1?}",
                    b.osm_way
                );
            }
        }
        if let Some(n) = near {
            list(&pkg, n);
        }
    }
    Ok(())
}
