//! `world-builder roofs-check`: do the roofs cover their buildings? Every
//! building and part is triangulated like the renderer does
//! (`ocw_world::buildings::triangulate`: ear clipping, constrained
//! Delaunay where that fails) and the triangles' area is compared with the
//! footprint's (outline minus holes). Report only: `check`, `verify` and
//! `publish` print the line, the build does not fail (spec 4.8 roofs).

use std::path::Path;
use std::time::Instant;

use ocw_world::buildings::{
    Building, ROOF_AREA_TOLERANCE, ear_clip, footprint_area, roof_area_error, triangulate_checked,
};

/// One roof that is still off: tile x, z, index in the tile, part index,
/// area error, footprint m2, points, holes.
pub type Off = (i32, i32, usize, Option<usize>, f64, f64, usize, usize);

/// Counts of one run.
#[derive(Debug, Default)]
pub struct Roofs {
    pub buildings: usize,
    /// Ear clipping alone is off by more than the tolerance.
    pub ear_clip_off: usize,
    /// Took the Delaunay fallback.
    pub fallback: usize,
    /// Still off after the fallback.
    pub off: Vec<Off>,
    pub seconds: f64,
    /// Time of `triangulate` alone.
    pub triangulate_seconds: f64,
}

fn visit(t: (i32, i32), i: usize, part: Option<usize>, b: &Building, r: &mut Roofs) {
    r.buildings += 1;
    let clipped = ear_clip(&b.outline, &b.holes);
    if roof_area_error(&b.outline, &b.holes, &clipped) > ROOF_AREA_TOLERANCE {
        r.ear_clip_off += 1;
    }
    let t0 = Instant::now();
    let (tris, fell_back) = triangulate_checked(&b.outline, &b.holes);
    r.triangulate_seconds += t0.elapsed().as_secs_f64();
    if fell_back {
        r.fallback += 1;
    }
    let err = roof_area_error(&b.outline, &b.holes, &tris);
    if err > ROOF_AREA_TOLERANCE {
        r.off.push((
            t.0,
            t.1,
            i,
            part,
            err,
            footprint_area(&b.outline, &b.holes),
            b.outline.len(),
            b.holes.len(),
        ));
    }
}

/// Measures all buildings and parts of the package (the time includes the
/// ear clipping counted for the comparison).
pub fn measure(pkg: &ocw_world::WorldPackage) -> Roofs {
    let mut r = Roofs::default();
    let t = Instant::now();
    for (key, list) in pkg.buildings.iter().flatten() {
        for (i, b) in list.iter().enumerate() {
            visit((key.x, key.z), i, None, b, &mut r);
            for (pi, p) in b.parts.list.iter().enumerate() {
                visit((key.x, key.z), i, Some(pi), p, &mut r);
            }
        }
    }
    r.seconds = t.elapsed().as_secs_f64();
    r
}

pub fn text(name: &str, r: &Roofs, list: usize) -> String {
    use std::fmt::Write;
    let mut out = String::new();
    let _ = writeln!(
        out,
        "roofs off by more than {:.0} %: {} of {} buildings and parts in {} (ear clipping alone: {}; Delaunay fallback used: {})",
        ROOF_AREA_TOLERANCE * 100.0,
        r.off.len(),
        r.buildings,
        name,
        r.ear_clip_off,
        r.fallback
    );
    for o in r.off.iter().take(list) {
        let _ = writeln!(
            out,
            "  tile {},{} #{}{}: roof area off {:.1} %, footprint {:.0} m2, {} points, {} holes",
            o.0,
            o.1,
            o.2,
            o.3.map_or(String::new(), |p| format!(" part {p}")),
            o.4 * 100.0,
            o.5,
            o.6,
            o.7
        );
    }
    if r.off.len() > list {
        let _ = writeln!(out, "  … and {} more", r.off.len() - list);
    }
    out
}

/// `roofs-check`: report only. `dump` = `x,z,i` prints that building's rings.
pub fn run(world: &Path, list: usize, dump: Option<&str>) {
    let pkg = crate::read_package(world);
    if let Some(d) = dump {
        let v: Vec<i64> = d.split(',').filter_map(|s| s.trim().parse().ok()).collect();
        if let [x, z, i] = v[..] {
            for (key, l) in pkg.buildings.iter().flatten() {
                if i64::from(key.x) == x
                    && i64::from(key.z) == z
                    && let Some(b) = l.get(i as usize)
                {
                    println!("outline: {:?}", b.outline);
                    println!("holes: {:?}", b.holes);
                }
            }
        }
        return;
    }
    let r = measure(&pkg);
    print!("{}", text(&world.display().to_string(), &r, list));
    println!(
        "  triangulate: {:.1} ms in all ({:.3} ms per tile of {}); the whole check {:.2} s",
        r.triangulate_seconds * 1e3,
        r.triangulate_seconds * 1e3 / pkg.buildings.as_ref().map_or(1, |b| b.len().max(1)) as f64,
        pkg.buildings.as_ref().map_or(0, |b| b.len()),
        r.seconds
    );
}

/// The line of `check`, `verify` and `publish` (never fails the build).
pub fn report(world: &Path) {
    let pkg = crate::read_package(world);
    let r = measure(&pkg);
    print!("{}", text(&world.display().to_string(), &r, 5));
}
