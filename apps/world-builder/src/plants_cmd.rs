//! `world-builder plants-check`: no plant on a road (the world-building
//! rule of 2026-11-28, `ocw_world::road_clear`). Every plant the package
//! draws – the tree grid, the mapped trees and tree rows, the plantations'
//! rows, the fields' stands – is tested against the drawn road surfaces
//! (strips, graph edges, junction surfaces, bridges at their height); a
//! package with any plant on a road fails. `check`, `verify` and `publish`
//! run the same test and refuse such a package, and so do `package` and
//! the post-steps at their end (spec 4.6.1, decision 2026-12-11).
//! OSM-mapped trees are the exception: they stand where mapped, also on a
//! road, and are only listed (counts by where they stand, examples).

use std::path::Path;

use ocw_world::WorldPackage;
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
    println!(
        "  in tunnels: {} plants inside the clear profile; left out: {} OSM-mapped trees, {} stored trunks (out of the riders' reach)",
        r.in_tunnels(),
        r.mapped_in_tunnels(),
        r.trunks_in_tunnels
    );
    mapped_text(&mut out, pkg, r, list);
    water_text(&mut out, pkg, r, list);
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
    let proj = pkg.projection();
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

/// The plants in detailed water (each generated one fails) and on the
/// plain streams' ribbons (only counted).
fn water_text(out: &mut String, pkg: &WorldPackage, r: &Report, list: usize) {
    use std::fmt::Write;
    let _ = writeln!(
        out,
        "  in detailed water: {} generated plants; {} OSM-mapped trees, where mapped",
        r.in_water.len(),
        r.mapped_in_water
    );
    let proj = pkg.projection();
    for v in r.in_water.iter().take(list) {
        let f = v.plant.foot;
        let (lat, lon) = proj.unproject([f[0], f[2]]);
        let _ = writeln!(
            out,
            "    in water x {:.1} z {:.1} ({lat:.6},{lon:.6}): {}",
            f[0],
            f[2],
            v.plant.source.label()
        );
    }
    let by: Vec<String> = r
        .on_ribbons
        .iter()
        .map(|(s, n)| format!("{} {n}", s.label()))
        .collect();
    if !by.is_empty() {
        let _ = writeln!(
            out,
            "  on plain streams (listed, no failure): {}",
            by.join(", ")
        );
    }
}

/// The OSM-mapped trees at or on a road (they stand where mapped and
/// never fail; decision 2026-12-11): the counts by where they stand and
/// the first `list` on a carriageway or junction surface.
fn mapped_text(out: &mut String, pkg: &WorldPackage, r: &Report, list: usize) {
    use std::fmt::Write;
    let n = r.mapped_drawn().count();
    if n == 0 {
        return;
    }
    let spots: Vec<String> = r
        .mapped_by_spot()
        .into_iter()
        .map(|(s, n)| format!("{} {n}", s.label()))
        .collect();
    let _ = writeln!(
        out,
        "  OSM-mapped trees at or on a road (stand where mapped, not a failure; carriageway rule {:?}): {n} – {}",
        ocw_world::road_clear::MAPPED_ON_CARRIAGEWAY,
        spots.join(", ")
    );
    let mut by_class = std::collections::BTreeMap::new();
    for v in r.mapped_drawn().filter(|v| v.spot().on_carriageway()) {
        *by_class.entry(v.conflict.surface).or_insert(0usize) += 1;
    }
    if !by_class.is_empty() {
        let classes: Vec<String> = by_class
            .into_iter()
            .map(|(s, n)| format!("{} {n}", s.label()))
            .collect();
        let _ = writeln!(
            out,
            "    on a carriageway or junction surface by road: {}",
            classes.join(", ")
        );
    }
    let proj = pkg.projection();
    for v in r
        .mapped_drawn()
        .filter(|v| v.spot().on_carriageway())
        .take(list)
    {
        let f = v.plant.foot;
        let (lat, lon) = proj.unproject([f[0], f[2]]);
        let _ = writeln!(
            out,
            "    mapped x {:.1} z {:.1} ({lat:.6},{lon:.6}): {} {}, foot {:.2} m from the edge{}",
            f[0],
            f[2],
            v.spot().label(),
            v.conflict.surface.label(),
            v.conflict.edge_m,
            v.plant
                .species
                .map_or(String::new(), |s| format!(", {}", s.name())),
        );
    }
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
    if !(r.violations.is_empty() && r.in_water.is_empty()) && !report_only {
        refuse(world, &r);
    }
}

fn refuse(world: &Path, r: &Report) -> ! {
    eprintln!(
        "{}: {} plants stand on a road, {} in detailed water – no tree or plant may stand on a road surface in any world, OSM-mapped trees excepted (world-builder plants-check, ocw_world::road_clear); rebuild the package with this world-builder",
        world.display(),
        r.violations.len(),
        r.in_water.len()
    );
    std::process::exit(1);
}

/// The test of `check`, `verify` and `publish`: a package with a plant
/// on a road is refused (exit 1) with its first cases.
pub fn enforce(world: &Path) {
    let pkg = crate::read_package(world);
    let r = check_package(&pkg);
    if r.violations.is_empty() && r.in_water.is_empty() {
        println!(
            "  plants on roads or in detailed water: none ({} plants; {} OSM-mapped trees at or on a road, where mapped)",
            r.plants,
            r.mapped_drawn().count()
        );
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
    let proj = pkg.projection();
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
