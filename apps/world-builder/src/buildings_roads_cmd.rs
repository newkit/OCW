//! `world-builder buildings-on-roads`: the buildings whose drawn footprint
//! overlaps a drawn carriageway, sidewalk or junction surface (a measure,
//! report only: `ocw_worldgen::buildings_on_roads`), by depth, surface,
//! road width source and building kind, with the share each proposed fix
//! would solve. With `--pbf` the OSM extract the package was built from
//! gives the buildings' ids and tags, the roads' `width` / `lanes` /
//! `layer` and the passages (`tunnel=building_passage`, `covered=yes`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use ocw_worldgen::buildings_on_roads::{
    BuildingClass, DEPTH_BUCKETS, Found, OsmFacts, SurfaceKind, WidthSource, depth_bucket,
    measure_package, osm_buildings, osm_roads,
};

fn load_osm(pkg: &ocw_world::WorldPackage, pbf: &[PathBuf]) -> Option<OsmFacts> {
    if pbf.is_empty() {
        return None;
    }
    let t = std::time::Instant::now();
    let proj = pkg.projection();
    let areas = ocw_worldgen::areas::AreaData::read_pbfs(pbf).unwrap_or_else(|e| {
        eprintln!("{e}");
        std::process::exit(1);
    });
    let mut fps = ocw_worldgen::buildings::footprints(&areas, &proj);
    fps.extend(ocw_worldgen::buildings::part_footprints(&areas, &proj));
    drop(areas);
    let buildings = osm_buildings(&fps);
    drop(fps);
    let osm = ocw_worldgen::osm::OsmData::read_pbfs(pbf).unwrap_or_else(|e| {
        eprintln!("{e}");
        std::process::exit(1);
    });
    let (roads, passages) = osm_roads(&osm, &proj);
    println!(
        "  OSM: {} building footprints, {} roads, {} passage segments (read in {:.0} s)",
        buildings.len(),
        roads.len(),
        passages.len(),
        t.elapsed().as_secs_f64()
    );
    Some(OsmFacts::new(roads, buildings, passages))
}

fn pct(n: usize, of: usize) -> String {
    if of == 0 {
        "0".into()
    } else {
        format!("{n} ({:.0} %)", 100.0 * n as f64 / of as f64)
    }
}

fn line(f: &Found) -> String {
    let tags: Vec<String> = f
        .osm_tags
        .iter()
        .filter(|(k, _)| {
            k.starts_with("building")
                || matches!(
                    k.as_str(),
                    "layer" | "location" | "min_height" | "height" | "amenity" | "name" | "covered"
                )
        })
        .map(|(k, v)| format!("{k}={v}"))
        .collect();
    format!(
        "tile {},{} #{} ({:.6},{:.6}) x {:.1} z {:.1}: {:.2} m deep, {:.1} m² on it (sidewalk {:.2} m, {:.1} m²) on {} [{}]; road {} {:.1} m ({}) way {}{}; osm {} {}{}",
        f.tile[0],
        f.tile[1],
        f.index,
        f.lat,
        f.lon,
        f.at[0],
        f.at[1],
        f.depth_m,
        f.overlap_m2,
        f.sidewalk_depth_m,
        f.sidewalk_m2,
        f.surface.label(),
        f.class.label(),
        f.road_class.as_deref().unwrap_or("-"),
        f.width_m.unwrap_or(0.0),
        f.width_source.map_or("-", WidthSource::label),
        f.osm_road.unwrap_or(0),
        f.place.map_or(String::new(), |p| format!(", place {p}")),
        f.osm_id.map_or("-".to_string(), |i| if i < 0 {
            format!("relation/{}", -i)
        } else {
            format!("way/{i}")
        }),
        tags.join(" "),
        f.passage_way
            .map_or(String::new(), |w| format!(", passage way/{w}")),
    )
}

/// Narrowing the road would clear it: a strip, its width not tagged, the
/// clear width at least the minimum.
fn narrowable(f: &Found) -> bool {
    f.surface == SurfaceKind::Road
        && matches!(
            f.width_source,
            Some(WidthSource::Default | WidthSource::LanesOnly | WidthSource::Unknown)
        )
        && f.clear_width_m
            .zip(f.min_width_m)
            .is_some_and(|(c, m)| c >= m)
}

fn narrowable_tagged(f: &Found) -> bool {
    f.surface == SurfaceKind::Road
        && f.width_source == Some(WidthSource::WidthTag)
        && f.clear_width_m
            .zip(f.min_width_m)
            .is_some_and(|(c, m)| c >= m)
}

pub fn run(
    world: &Path,
    pbf: &[PathBuf],
    list: usize,
    near: Option<[f64; 3]>,
    json: Option<&Path>,
) {
    let pkg = crate::read_package(world);
    let osm = load_osm(&pkg, pbf);
    let t = std::time::Instant::now();
    let m = measure_package(&pkg, osm.as_ref());
    let f = &m.found;
    let n = f.len();
    println!(
        "buildings on roads: {n} of {} buildings in {} (measured in {:.0} s{})",
        m.buildings,
        world.display(),
        t.elapsed().as_secs_f64(),
        if osm.is_some() {
            format!(", {} matched to OSM", pct(m.matched_osm, m.buildings))
        } else {
            String::new()
        }
    );
    println!(
        "  left out: {} buildings only on bridges, bored tunnels or roads of another layer",
        m.only_excluded
    );
    let carriage = f
        .iter()
        .filter(|x| x.surface != SurfaceKind::Sidewalk)
        .count();
    println!(
        "  on a carriageway or junction surface: {carriage}; on a sidewalk only: {}",
        n - carriage
    );
    // By depth (carriageway/junction depth; sidewalk-only by their sidewalk depth).
    let mut depth = [0usize; 4];
    let mut depth_c = [0usize; 4];
    for x in f {
        let d = if x.surface == SurfaceKind::Sidewalk {
            x.sidewalk_depth_m
        } else {
            depth_c[depth_bucket(x.depth_m)] += 1;
            x.depth_m
        };
        depth[depth_bucket(d)] += 1;
    }
    println!("  by depth (all / carriageway+junction only):");
    for (i, (_, l)) in DEPTH_BUCKETS.iter().enumerate() {
        println!("    {l:<10} {:>6} / {:>6}", depth[i], depth_c[i]);
    }
    let area: f64 = f.iter().map(|x| x.overlap_m2).sum();
    let sw_area: f64 = f.iter().map(|x| x.sidewalk_m2).sum();
    println!(
        "  overlap area: {area:.0} m² on carriageways/junctions, {sw_area:.0} m² on sidewalks"
    );
    println!("  by surface (the deepest sample's):");
    for k in SurfaceKind::ALL {
        let c = f.iter().filter(|x| x.surface == k).count();
        if c > 0 {
            println!("    {:<24} {}", k.label(), pct(c, n));
        }
    }
    println!("  by width source (road strips and sidewalks):");
    for w in WidthSource::ALL {
        let c = f
            .iter()
            .filter(|x| !x.surface.is_junction() && x.width_source == Some(w))
            .count();
        if c > 0 {
            println!("    {:<26} {c}", w.label());
        }
    }
    let mut by_class_road: BTreeMap<String, usize> = BTreeMap::new();
    for x in f.iter().filter(|x| !x.surface.is_junction()) {
        *by_class_road
            .entry(x.road_class.clone().unwrap_or_default())
            .or_default() += 1;
    }
    println!(
        "  road classes (strips): {}",
        by_class_road
            .iter()
            .map(|(k, v)| format!("{k} {v}"))
            .collect::<Vec<_>>()
            .join(", ")
    );
    println!("  by building kind:");
    for c in BuildingClass::ALL {
        let k = f.iter().filter(|x| x.class == c).count();
        if k > 0 {
            println!("    {:<32} {}", c.label(), pct(k, n));
        }
    }
    // The fixes, each building counted once (in this order).
    let mut fix = [0usize; 6];
    for x in f {
        let i = if x.class.raisable() {
            0
        } else if narrowable(x) {
            1
        } else if narrowable_tagged(x) {
            2
        } else if x.surface == SurfaceKind::Sidewalk {
            3
        } else if x.surface.is_junction() {
            4
        } else {
            5
        };
        fix[i] += 1;
    }
    let shallow = f
        .iter()
        .filter(|x| {
            let d = if x.surface == SurfaceKind::Sidewalk {
                x.sidewalk_depth_m
            } else {
                x.depth_m
            };
            d < 0.25
        })
        .count();
    println!("  fixes (each building once, in this order):");
    println!(
        "    raised/canopy/passage/underground/layer: drawn above or left out of the ground   {}",
        pct(fix[0], n)
    );
    println!(
        "    road narrowed (default width, stays >= one lane each way)                      {}",
        pct(fix[1], n)
    );
    println!(
        "    road narrowed although its width is tagged (stays >= minimum)                  {}",
        pct(fix[2], n)
    );
    println!(
        "    sidewalk narrowed or dropped there                                             {}",
        pct(fix[3], n)
    );
    println!(
        "    building cut back or left out: on a junction surface                           {}",
        pct(fix[4], n)
    );
    println!(
        "    building cut back or left out: on a road strip (narrowing not enough)          {}",
        pct(fix[5], n)
    );
    println!(
        "    (any of them shallower than 0.25 m: a tolerance would take {})",
        pct(shallow, n)
    );
    // Examples per class.
    println!("  examples (deepest first):");
    let mut sorted: Vec<&Found> = f.iter().collect();
    sorted.sort_by(|a, b| b.depth_m.total_cmp(&a.depth_m));
    for k in SurfaceKind::ALL {
        for x in sorted.iter().filter(|x| x.surface == k).take(list) {
            println!("    [{}] {}", k.label(), line(x));
        }
    }
    for c in BuildingClass::ALL {
        for x in sorted.iter().filter(|x| x.class == c).take(list) {
            println!("    [{}] {}", c.label(), line(x));
        }
    }
    if let Some([x, z, r]) = near {
        println!("  near x {x:.1} z {z:.1} (within {r:.0} m):");
        for y in f.iter().filter(|y| (y.at[0] - x).hypot(y.at[1] - z) <= r) {
            println!("    {}", line(y));
        }
    }
    if let Some(path) = json {
        let mut out = String::new();
        for x in f {
            out.push_str(&serde_json::to_string(x).expect("json"));
            out.push('\n');
        }
        std::fs::write(path, out).unwrap_or_else(|e| eprintln!("{}: {e}", path.display()));
        println!("  wrote {} lines to {}", n, path.display());
    }
}
