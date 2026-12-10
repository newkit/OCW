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
    Belongs, BuildingClass, DEPTH_BUCKETS, Fix, Found, LEFT_OUT_BELOW, OsmFacts, Over, SurfaceKind,
    TAPER_M, WidthSource, classify, depth_bucket, measure_package, osm_buildings, osm_roads,
    read_pois, remaining_width_m, share_left,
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
    let mut facts = OsmFacts::new(roads, buildings, passages);
    match read_pois(pbf, &proj) {
        Ok(p) => {
            println!("  OSM: {} fuel stations, shops and amenities", p.list.len());
            facts.pois = p;
        }
        Err(e) => eprintln!("pois: {e}"),
    }
    Some(facts)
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

pub fn run(
    world: &Path,
    pbf: &[PathBuf],
    list: usize,
    near: Option<[f64; 3]>,
    json: Option<&Path>,
    ids: &[i64],
    sketches: Option<&Path>,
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
    rule_report(f, list);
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
    if !ids.is_empty() {
        println!("  requested OSM ids:");
        for id in ids {
            match f.iter().find(|x| x.osm_id == Some(*id)) {
                Some(x) => println!("    way/{id}: {} -> {}", line(x), rule_text(x)),
                None => println!("    way/{id}: not on a drawn road surface in this package"),
            }
        }
    }
    if let Some(dir) = sketches {
        sketch_cases(&pkg, osm.as_ref(), f, dir);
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

fn bucket(v: f64, edges: &[f64]) -> usize {
    edges.iter().position(|e| v < *e).unwrap_or(edges.len())
}

fn dist_line(title: &str, labels: &[&str], counts: &[usize]) {
    let n: usize = counts.iter().sum();
    let parts: Vec<String> = labels
        .iter()
        .zip(counts)
        .map(|(l, c)| format!("{l} {}", pct(*c, n)))
        .collect();
    println!("        {title}: {}", parts.join(", "));
}

/// What the rule does with a building, in words.
fn rule_text(x: &Found) -> String {
    let fix = classify(x);
    let r = &x.rule;
    let w = x.width_m.unwrap_or(0.0);
    match fix {
        Fix::Narrowed => format!(
            "NARROWED: road {w:.1} m -> {:.2} m for {:.0} m (+{:.0} m taper), kerb/sidewalk dropped (sidewalk there: {})",
            remaining_width_m(w, r.intrusion_m),
            r.along_m,
            2.0 * TAPER_M,
            r.sidewalk_there
        ),
        Fix::SidewalkDropped => format!("SIDEWALK DROPPED over {:.0} m", r.along_m),
        Fix::CutOnPlace => format!(
            "CUT BACK on a place: {:.0} % of the footprint on it ({:.2} m deep)",
            100.0 * x.overlap_m2 / x.area_m2.max(1e-6),
            x.depth_m
        ),
        Fix::CutOnStrip => format!(
            "CUT BACK: 1 m not enough (road {w:.1} m); to the drawn edge {:.2} m / {:.0} % off, to the 1 m carriageway {:.2} m / {:.0} % off",
            x.depth_m,
            100.0 * r.cut_edge_m2 / x.area_m2.max(1e-6),
            r.cut_1m_depth_m,
            100.0 * r.cut_1m_m2 / x.area_m2.max(1e-6)
        ),
        Fix::RaisedCanopy => {
            let c = x.canopy.as_ref();
            format!(
                "RAISED CANOPY ({}, {}, belongs to {})",
                c.map_or("", |c| c.kind.as_str()),
                c.map_or("", |c| c.over.label()),
                c.map_or("", |c| c.belongs.label())
            )
        }
        Fix::Underground => "UNDERGROUND: left out of the ground".to_string(),
    }
}

fn rule_report(f: &[Found], list: usize) {
    let n = f.len();
    let fixes: Vec<Fix> = f.iter().map(classify).collect();
    println!("  THE 1 m RULE (spec 4.8.13; each building once):");
    for k in Fix::ALL {
        let c = fixes.iter().filter(|x| **x == k).count();
        println!("    {:<64} {}", k.label(), pct(c, n));
    }
    let of = |k: Fix| -> Vec<&Found> {
        f.iter()
            .zip(&fixes)
            .filter(|(_, x)| **x == k)
            .map(|(b, _)| b)
            .collect()
    };
    let nar = of(Fix::Narrowed);
    println!("    narrowed ({}):", nar.len());
    let mut rem = [0usize; 4];
    let mut len = [0usize; 4];
    let mut by_src = BTreeMap::<&str, usize>::new();
    let mut metres = 0.0;
    let mut sw_there = 0;
    for x in &nar {
        let w = x.width_m.unwrap_or(0.0);
        rem[bucket(remaining_width_m(w, x.rule.intrusion_m), &[2.0, 3.0, 4.0])] += 1;
        len[bucket(x.rule.along_m, &[5.0, 10.0, 20.0])] += 1;
        metres += x.rule.along_m;
        sw_there += usize::from(x.rule.sidewalk_there);
        *by_src
            .entry(x.width_source.map_or("-", WidthSource::label))
            .or_default() += 1;
    }
    dist_line(
        "remaining carriageway",
        &["1-2 m", "2-3 m", "3-4 m", ">=4 m"],
        &rem,
    );
    dist_line(
        "narrowed length (house)",
        &["<5 m", "5-10 m", "10-20 m", ">=20 m"],
        &len,
    );
    println!(
        "        width source: {}",
        by_src
            .iter()
            .map(|(k, v)| format!("{k} {v}"))
            .collect::<Vec<_>>()
            .join(", ")
    );
    let sw = of(Fix::SidewalkDropped);
    let sw_m: f64 = sw.iter().map(|x| x.rule.along_m).sum();
    println!(
        "    kerb+sidewalk dropped: {} buildings ({} narrowed, {} sidewalk-only); {:.0} m of building length ({:.0} m narrowed + {:.0} m sidewalk-only), {:.0} m with the {:.0} m tapers; a sidewalk was really beside {} of {} narrowed",
        nar.len() + sw.len(),
        nar.len(),
        sw.len(),
        metres + sw_m,
        metres,
        sw_m,
        metres + sw_m + 2.0 * TAPER_M * nar.len() as f64,
        TAPER_M,
        sw_there,
        nar.len()
    );
    for (k, name) in [(Fix::CutOnStrip, "strip"), (Fix::CutOnPlace, "place")] {
        let cut = of(k);
        println!("    cut back on a {name} ({}):", cut.len());
        if cut.is_empty() {
            continue;
        }
        // Two readings of "to the road's edge": the drawn edge, or the
        // carriageway narrowed to 1 m (strips only).
        let readings: Vec<(&str, Vec<(f64, f64)>)> = if k == Fix::CutOnStrip {
            vec![
                (
                    "to the drawn edge",
                    cut.iter()
                        .map(|x| (x.depth_m, x.rule.cut_edge_m2))
                        .collect(),
                ),
                (
                    "to the 1 m carriageway",
                    cut.iter()
                        .map(|x| (x.rule.cut_1m_depth_m, x.rule.cut_1m_m2))
                        .collect(),
                ),
            ]
        } else {
            vec![(
                "to the place's edge",
                cut.iter().map(|x| (x.depth_m, x.overlap_m2)).collect(),
            )]
        };
        for (name, v) in readings {
            let mut depth = [0usize; 4];
            let mut area = [0usize; 4];
            let mut gone = 0;
            let mut sum_pct = 0.0;
            for (x, (d, a)) in cut.iter().zip(&v) {
                depth[bucket(*d, &[0.5, 1.0, 2.0])] += 1;
                let pc = 100.0 * a / x.area_m2.max(1e-6);
                sum_pct += pc;
                area[bucket(pc, &[10.0, 25.0, 50.0])] += 1;
                if share_left(x.area_m2, *a) < LEFT_OUT_BELOW {
                    gone += 1;
                }
            }
            println!("      {name}:");
            dist_line(
                "cut depth",
                &["<0.5 m", "0.5-1 m", "1-2 m", ">=2 m"],
                &depth,
            );
            dist_line(
                "footprint cut off",
                &["<10 %", "10-25 %", "25-50 %", ">=50 %"],
                &area,
            );
            println!(
                "        mean {:.0} % of the footprint; left out entirely (< {:.0} % left): {}",
                sum_pct / cut.len() as f64,
                100.0 * LEFT_OUT_BELOW,
                pct(gone, cut.len())
            );
        }
    }
    let places = f.iter().filter(|x| x.surface.is_junction()).count();
    println!("    on places (any kind of building): {}", pct(places, n));
    let can: Vec<&Found> = f.iter().filter(|x| x.canopy.is_some()).collect();
    println!(
        "  CANOPIES (kind x over/beside x belongs to; {} buildings):",
        can.len()
    );
    let mut cells: BTreeMap<(String, Over, Belongs), usize> = BTreeMap::new();
    let mut per_kind: BTreeMap<(String, Over), Vec<&Found>> = BTreeMap::new();
    for x in &can {
        let c = x.canopy.as_ref().expect("canopy");
        *cells
            .entry((c.kind.clone(), c.over, c.belongs))
            .or_default() += 1;
        per_kind
            .entry((c.kind.clone(), c.over))
            .or_default()
            .push(x);
    }
    for ((kind, over, bel), v) in &cells {
        println!(
            "    {kind:<36} {:<20} {:<14} {v}",
            over.label(),
            bel.label()
        );
    }
    println!("  EXAMPLES per rule outcome (deepest first, {list} each):");
    let mut sorted: Vec<&Found> = f.iter().collect();
    sorted.sort_by(|a, b| b.depth_m.total_cmp(&a.depth_m));
    for k in Fix::ALL {
        for x in sorted.iter().filter(|x| classify(x) == k).take(list) {
            println!("    [{k:?}] {} -> {}", line(x), rule_text(x));
        }
    }
    println!("  EXAMPLES per canopy kind x over/beside:");
    for ((kind, over), v) in &per_kind {
        let mut v = v.clone();
        v.sort_by(|a, b| b.depth_m.total_cmp(&a.depth_m));
        for x in v.into_iter().take(list) {
            println!(
                "    [{kind} / {}] {} -> {}",
                over.label(),
                line(x),
                rule_text(x)
            );
        }
    }
}

/// Plan sketches (SVG) of four typical cases, from the data.
fn sketch_cases(pkg: &ocw_world::WorldPackage, osm: Option<&OsmFacts>, f: &[Found], dir: &Path) {
    let s = ocw_worldgen::buildings_on_roads::package_surfaces(pkg, osm);
    let Some(bs) = pkg.buildings.as_ref() else {
        return;
    };
    let _ = std::fs::create_dir_all(dir);
    let fixes: Vec<Fix> = f.iter().map(classify).collect();
    let rem = |x: &Found| remaining_width_m(x.width_m.unwrap_or(0.0), x.rule.intrusion_m);
    let ordinary = |x: &Found| x.class == BuildingClass::Ordinary && x.rule.along_m >= 8.0;
    let near = |target: f64| {
        f.iter()
            .zip(&fixes)
            .filter(|(x, k)| **k == Fix::Narrowed && ordinary(x) && x.area_m2 > 40.0)
            .min_by(|a, b| {
                (rem(a.0) - target)
                    .abs()
                    .total_cmp(&(rem(b.0) - target).abs())
            })
            .map(|(x, _)| x)
    };
    let cut = f
        .iter()
        .zip(&fixes)
        .filter(|(x, k)| {
            **k == Fix::CutOnStrip
                && ordinary(x)
                && x.depth_m > 1.5
                && (60.0..400.0).contains(&x.area_m2)
        })
        .max_by(|a, b| a.0.rule.cut_1m_m2.total_cmp(&b.0.rule.cut_1m_m2))
        .map(|(x, _)| x);
    let fuel = f.iter().find(|x| {
        x.canopy
            .as_ref()
            .is_some_and(|c| c.over.is_over() && c.belongs == Belongs::Fuel)
    });
    let cases: [(&str, Option<&Found>, &str); 4] = [
        (
            "narrowed-3m",
            near(3.0),
            "Road narrowed to about 3 m beside the house",
        ),
        (
            "narrowed-1m",
            near(1.0),
            "Road narrowed to about 1 m beside the house",
        ),
        (
            "cut-back",
            cut,
            "House cut back: 1 m of carriageway is not enough",
        ),
        ("fuel-canopy", fuel, "Fuel-station canopy over the road"),
    ];
    for (name, x, title) in cases {
        let Some(x) = x else {
            println!("  sketch {name}: no case in this package");
            continue;
        };
        let key = ocw_world::package::TileKey {
            x: x.tile[0],
            z: x.tile[1],
        };
        let Some(b) = bs.get(&key).and_then(|v| v.get(x.index)) else {
            continue;
        };
        let svg = ocw_worldgen::buildings_on_roads::plan_svg(&s, b, x, title, &rule_text(x));
        let path = dir.join(format!("{name}.svg"));
        match std::fs::write(&path, svg) {
            Ok(()) => println!(
                "  sketch {name}: {} (osm {})",
                path.display(),
                x.osm_id.unwrap_or(0)
            ),
            Err(e) => eprintln!("{}: {e}", path.display()),
        }
    }
}
