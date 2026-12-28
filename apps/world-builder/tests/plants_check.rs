//! No plant on a road (the world-building rule of 2026-11-28, with the
//! decision of 2026-12-11, spec 4.6.1): `world-builder plants-check` and
//! `check` refuse a package with a generated plant on a road; OSM-mapped
//! trees stand exactly where mapped, also on a road, and are only listed;
//! `package` places the stored trees last, after the junction sections.

use std::process::Command;

use std::sync::Arc;

use ocw_world::junction::section::{JunctionData, StoredRule};
use ocw_world::obstacles::{ObstacleKind, PointObstacle};
use ocw_world::road_clear::fixture::world;
use ocw_world::road_clear::{OnSurface, Source};
use ocw_world::{TileKey, WorldPackage};

fn run(args: &[&str]) -> (i32, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_world-builder"))
        .args(args)
        .output()
        .expect("world-builder runs");
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    (out.status.code().unwrap_or(-1), text)
}

fn write(dir: &std::path::Path, name: &str, pkg: &WorldPackage) -> String {
    let p = dir.join(name);
    std::fs::write(&p, pkg.to_bytes()).unwrap();
    p.to_str().unwrap().to_string()
}

const KEY: TileKey = TileKey { x: 0, z: 0 };

#[test]
fn osm_trees_on_a_road_pass_and_are_listed() {
    let dir = tempfile::tempdir().unwrap();
    // The fixture maps eight trees on or at roads (a lane, a junction's
    // corner, a ring, a hairpin, a track, a path, the next tile's road,
    // under a bridge): they stand where mapped and never fail.
    let mut pkg = world();
    ocw_worldgen::plants::finish(&mut pkg);
    assert!(pkg.obstacles.is_none(), "no OBST without the OSM stage");
    let ok = write(dir.path(), "mapped.ocwpkg", &pkg);
    let (code, text) = run(&["plants-check", "--world", &ok]);
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("plants on roads: 0 of"), "{text}");
    assert!(
        text.contains("OSM-mapped trees at or on a road (stand where mapped"),
        "{text}"
    );
    assert!(text.contains("on a road's carriageway"), "{text}");
    assert!(text.contains("mapped x 250.0 z 301.0"), "{text}");
    let (code, text) = run(&["check", "--world", &ok]);
    assert!(
        !text.contains("plants stand on a road"),
        "check refused the mapped trees (exit {code}): {text}"
    );
}

#[test]
fn a_generated_tree_on_a_road_still_fails() {
    let dir = tempfile::tempdir().unwrap();
    let mut pkg = world();
    let data = ocw_worldgen::obstacles::BarrierData::default();
    let proj = pkg.projection();
    ocw_worldgen::obstacles::add_osm_obstacles(&mut pkg, &data, &proj);
    ocw_worldgen::plants::finish(&mut pkg).expect("OBST");
    // A stored trunk that is no mapped tree (a planted tree beside no
    // mapped foot), on the primary road's lane.
    pkg.obstacles.as_mut().unwrap().add_point(
        PointObstacle {
            kind: ObstacleKind::PlantedTree,
            flags: 0,
            pos: [260.0, 299.0],
            angle: 0.0,
            width_m: 0.5,
            height_m: 10.0,
        },
        pkg.tile_size_m,
    );
    let bad = write(dir.path(), "bad.ocwpkg", &pkg);
    let (code, text) = run(&["plants-check", "--world", &bad]);
    assert_eq!(code, 1, "{text}");
    assert!(text.contains("plants on roads: 1 of"), "{text}");
    assert!(text.contains("stored trunk (OBST)"), "{text}");
    assert!(text.contains("x 260.0 z 299.0"), "{text}");
    assert!(
        text.contains("no tree or plant may stand on a road"),
        "{text}"
    );
    let (code, text) = run(&["check", "--world", &bad]);
    assert_eq!(code, 1, "{text}");
    let (code, _) = run(&["plants-check", "--world", &bad, "--report-only"]);
    assert_eq!(code, 0);
}

/// The stored trees placed before the junction sections exist (the order
/// of `package` before 2026-12-11) and after them (`package` now: the OSM
/// objects early, [`ocw_worldgen::plants::finish`] after the JNCT stage).
/// The fixture's junction surface widened to 50 × 50 m round (400, 300),
/// so its corners off both strips hold tree-grid candidates (the
/// Liechtenstein trunk stood in such a fillet corner).
fn wide_junction(pkg: &WorldPackage) -> Option<Arc<JunctionData>> {
    let j = pkg.junctions.as_ref()?;
    let mut index = (**j.index.as_ref()?).clone();
    for (_, r) in index.rules.make_mut() {
        if let StoredRule::Patch(p) = r {
            for pt in &mut p.outline {
                pt.d = [pt.d[0] * 2.5, pt.d[1] * 2.5];
            }
        }
    }
    Some(Arc::new(JunctionData {
        index: Some(Arc::new(index)),
        ..(**j).clone()
    }))
}

fn built(old_order: bool) -> WorldPackage {
    let mut pkg = world();
    let junctions = wide_junction(&pkg);
    pkg.junctions = None;
    let data = ocw_worldgen::obstacles::BarrierData::default();
    let proj = pkg.projection();
    if old_order {
        ocw_worldgen::obstacles::add_obstacles(&mut pkg, &data, &proj);
        pkg.junctions = junctions;
    } else {
        ocw_worldgen::obstacles::add_osm_obstacles(&mut pkg, &data, &proj);
        pkg.junctions = junctions;
        ocw_worldgen::plants::finish(&mut pkg).expect("OBST");
    }
    pkg
}

/// The stored grid trunks inside the junction's surface (the widened
/// square of 25 m round (400, 300)), off both strips.
fn trunks_in_the_junction(pkg: &WorldPackage) -> usize {
    let r = ocw_world::road_clear::check_package(pkg);
    r.violations
        .iter()
        .filter(|v| {
            v.plant.source == Source::StoredTrunk && v.conflict.surface == OnSurface::Junction
        })
        .count()
}

#[test]
fn package_places_the_stored_trees_after_the_junctions() {
    let dir = tempfile::tempdir().unwrap();
    // The old order: a tree-grid cell inside the junction patch – an
    // invisible trunk riders would hit (Liechtenstein, 2026-12-11).
    let old = built(true);
    assert!(
        trunks_in_the_junction(&old) > 0,
        "the old order left no trunk in the junction"
    );
    let old_p = write(dir.path(), "old.ocwpkg", &old);
    let (code, text) = run(&["plants-check", "--world", &old_p]);
    assert_eq!(code, 1, "{text}");
    assert!(text.contains("stored trunk (OBST)"), "{text}");
    assert!(text.contains("junction"), "{text}");
    // The new order: no stored cell there, the check passes.
    let new = built(false);
    assert_eq!(trunks_in_the_junction(&new), 0);
    let o = new.obstacles.as_ref().unwrap();
    let side = ocw_world::trees::cells_per_side(new.tile_size_m);
    let trunks = o.tiles[&KEY]
        .tree_cells(side)
        .map(|c| ocw_world::trees::trunks_from_cells(KEY, new.tile_size_m, &c))
        .unwrap_or_default();
    assert!(
        trunks.len() > 50,
        "{} grid trunks beside the roads",
        trunks.len()
    );
    assert!(
        !trunks
            .iter()
            .any(|(p, _)| (p[0] - 400.0).abs() < 25.0 && (p[1] - 300.0).abs() < 25.0),
        "a grid trunk inside the junction's surface"
    );
    // The OSM tree on the lane is stored as a planted trunk at its mapped
    // foot (the server collides with what the renderer draws).
    assert!(
        o.tiles[&KEY]
            .points
            .iter()
            .any(|p| p.kind == ObstacleKind::PlantedTree && p.pos == [250.0, 301.0]),
        "the mapped tree on the lane has its trunk"
    );
    let new_p = write(dir.path(), "new.ocwpkg", &new);
    let (code, text) = run(&["plants-check", "--world", &new_p]);
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("plants on roads: 0 of"), "{text}");
}
