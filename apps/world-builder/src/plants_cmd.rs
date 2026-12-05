//! `world-builder plants-check`: no plant on a road (the world-building
//! rule of 2026-11-28, `ocw_world::road_clear`). Every plant the package
//! draws – the tree grid, the mapped trees and tree rows, the plantations'
//! rows, the fields' stands – is tested against the drawn road surfaces
//! (strips, graph edges, junction surfaces, bridges at their height); a
//! package with any plant on a road fails. `check`, `verify` and `publish`
//! run the same test and refuse such a package.

use std::path::Path;

use ocw_world::WorldPackage;
use ocw_world::geo::LocalProjection;
use ocw_world::road_clear::{Report, check_package};

/// The report of `pkg` (named `name`): the counts by source, part and
/// surface, then the first `list` cases with their coordinates.
pub fn report_text(name: &str, pkg: &WorldPackage, r: &Report, list: usize) -> String {
    use std::fmt::Write;
    let mut out = String::new();
    macro_rules! println {
        ($($t:tt)*) => {{
            let _ = writeln!(out, $($t)*);
        }};
    }
    println!(
        "plants on roads: {} of {} plants in {} ({} tiles)",
        r.violations.len(),
        r.plants,
        name,
        pkg.tiles.len()
    );
    if r.violations.is_empty() {
        return out;
    }
    for ((source, part), n) in r.by_source() {
        println!("  {:<22} {:<5} {n}", source.label(), part.label());
    }
    let surfaces: Vec<String> = r
        .by_surface()
        .into_iter()
        .map(|(s, n)| format!("{} {n}", s.label()))
        .collect();
    println!("  on: {}", surfaces.join(", "));
    let proj = LocalProjection::new(pkg.origin.0, pkg.origin.1);
    for v in r.violations.iter().take(list) {
        let f = v.plant.foot;
        let (lat, lon) = proj.unproject([f[0], f[2]]);
        println!(
            "  x {:.1} z {:.1} ({lat:.6},{lon:.6}) tile {},{}: {} {} on {}, {:.2} m too near (foot {:.2} m from the edge){}",
            f[0],
            f[2],
            v.tile.x,
            v.tile.z,
            v.plant.source.label(),
            v.conflict.part.label(),
            v.conflict.surface.label(),
            v.conflict.by_m,
            v.conflict.edge_m,
            v.plant.species.map_or(String::new(), |s| format!(
                ", {} {:.1} m",
                s.name(),
                v.plant.shape.height_m
            )),
        );
    }
    if r.violations.len() > list {
        println!("  … and {} more", r.violations.len() - list);
    }
    out
}

/// `plants-check`: exits 1 when a plant stands on a road (`report_only`:
/// always 0).
pub fn run(world: &Path, list: usize, report_only: bool) {
    let pkg = crate::read_package(world);
    let t = std::time::Instant::now();
    let r = check_package(&pkg);
    print!(
        "{}",
        report_text(&world.display().to_string(), &pkg, &r, list)
    );
    println!("  checked in {:.1} s", t.elapsed().as_secs_f64());
    if !r.violations.is_empty() && !report_only {
        refuse(world, &r);
    }
}

fn refuse(world: &Path, r: &Report) -> ! {
    eprintln!(
        "{}: {} plants stand on a road – no tree or plant may stand on a road surface in any world (world-builder plants-check, ocw_world::road_clear); rebuild the package with this world-builder",
        world.display(),
        r.violations.len()
    );
    std::process::exit(1);
}

/// The test of `check`, `verify` and `publish`: a package with a plant
/// on a road is refused (exit 1) with its first cases.
pub fn enforce(world: &Path) {
    let pkg = crate::read_package(world);
    let r = check_package(&pkg);
    if r.violations.is_empty() {
        println!("  plants on roads: none ({} plants)", r.plants);
        return;
    }
    // On stderr: the build scripts filter `check`'s output.
    eprint!(
        "{}",
        report_text(&world.display().to_string(), &pkg, &r, 10)
    );
    refuse(world, &r);
}

/// The other objects on the drawn road surfaces (report only, `--others`):
/// the occupancy map's answer (spec 4.8.10 W1, I2 / I3; the lint's
/// `occupancy.*` checks give the same) – street-lamp feet as the apps
/// place them, stored posts, pylons and signs, and buildings (outline
/// corners and edge middles, 1 m inside the walls, at least 1 m on the
/// surface).
pub fn others(world: &Path) {
    let pkg = crate::read_package(world);
    let proj = LocalProjection::new(pkg.origin.0, pkg.origin.1);
    let (found, [lamps, points, houses]) = ocw_worldgen::lint::objects_on_roads(&pkg);
    let count = |k: &str| found.iter().filter(|f| f.key.starts_with(k)).count();
    println!(
        "street lamps on a road surface: {} of {lamps}",
        count("occupancy.on_road.lamp")
    );
    println!(
        "posts, pylons and signs on a road surface: {} of {points}",
        count("occupancy.on_road.") - count("occupancy.on_road.lamp")
    );
    println!(
        "buildings standing on a road surface: {} of {houses}",
        count("occupancy.building_on_road")
    );
    for f in found.iter().take(15) {
        let (lat, lon) = proj.unproject(f.at);
        println!(
            "  {} x {:.1} z {:.1} ({lat:.6},{lon:.6}) on {}, {:.2} m in",
            f.key, f.at[0], f.at[1], f.on, f.depth_m
        );
    }
}
