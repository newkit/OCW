//! `world-builder road-places` (spec 4.8.10 W2c (2b-1)): the grouping of a
//! package's carriageways into places (`ocw_worldgen::road_places`),
//! report only – the numbers that tell whether the grouping merges what it
//! should before the outline is built on it. The package's OSM `layer` is
//! not stored: layers count as equal (bridges and tunnels are known).

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Instant;

use ocw_world::junction::JunctionSet;
use ocw_world::junction::plan::SurfacePlan;
use ocw_worldgen::road_places::{Place, Places, Why, group};

/// The sorted percentile `q` (0..1) of `v`.
fn pct(v: &[f64], q: f64) -> f64 {
    if v.is_empty() {
        return 0.0;
    }
    v[((v.len() - 1) as f64 * q).round() as usize]
}

fn dist_line(name: &str, mut v: Vec<f64>) -> String {
    v.sort_by(f64::total_cmp);
    format!(
        "  {name}: median {:.1}, p90 {:.1}, p99 {:.1}, max {:.1}",
        pct(&v, 0.5),
        pct(&v, 0.9),
        pct(&v, 0.99),
        pct(&v, 1.0)
    )
}

/// The report's lines.
pub fn summary(p: &Places, secs: f64) -> Vec<String> {
    let mut out = Vec::new();
    let cut = p.places.iter().filter(|x| x.cut).count();
    let over = p.places.iter().filter(|x| x.oversize).count();
    let inner = p
        .places
        .iter()
        .flat_map(|x| &x.members)
        .filter(|m| m.inner)
        .count();
    out.push(format!(
        "places (4.8.10 W2c (2b-1)): {} places ({cut} made by cutting, {over} still over the limit), {inner} inner edges, {secs:.1} s",
        p.places.len()
    ));
    out.push(dist_line(
        "arms",
        p.places.iter().map(|x| x.arms as f64).collect(),
    ));
    out.push(dist_line(
        "extent (m)",
        p.places.iter().map(|x| x.extent_m).collect(),
    ));
    out.push(dist_line(
        "edges",
        p.places.iter().map(|x| x.members.len() as f64).collect(),
    ));
    out.push(dist_line(
        "surfaces",
        p.places.iter().map(|x| x.surfaces.len() as f64).collect(),
    ));
    let mut by = std::collections::BTreeMap::<Why, usize>::new();
    for a in &p.apart {
        *by.entry(a.why).or_default() += 1;
    }
    out.push(format!(
        "kept apart: {} pairs/cuts ({})",
        p.apart.len(),
        by.iter()
            .map(|(w, n)| format!("{} {n}", w.name()))
            .collect::<Vec<_>>()
            .join(", ")
    ));
    out
}

fn describe(pkg: &ocw_world::WorldPackage, pl: &Place) -> String {
    let proj = pkg.projection();
    let (lat, lon) = proj.unproject(pl.centre);
    format!(
        "{} edges, {} surfaces, {} arms, {:.0} m across at ({:.1}, {:.1}) {lat:.5},{lon:.5}{}{}",
        pl.members.len(),
        pl.surfaces.len(),
        pl.arms,
        pl.extent_m,
        pl.centre[0],
        pl.centre[1],
        if pl.cut { " [cut]" } else { "" },
        if pl.oversize { " [oversize]" } else { "" },
    )
}

/// `world-builder road-places`.
pub fn run(world: &Path, csv: Option<&PathBuf>, top: usize, max_minutes: f64, at: Option<&str>) {
    let pkg = crate::read_package(world);
    let Some(g) = pkg.graph.clone() else {
        eprintln!("{}: no road graph", world.display());
        std::process::exit(1);
    };
    let t = Instant::now();
    let js = match pkg.junctions.as_ref() {
        Some(j) => JunctionSet::with_index(&g, j.index_for(&g)),
        None => JunctionSet::new(&g),
    };
    let plan = SurfacePlan::of(&g, &js);
    let t_plan = t.elapsed().as_secs_f64();
    let t = Instant::now();
    let p = group(&g, &plan.surfaces, |_| 0);
    let secs = t.elapsed().as_secs_f64();
    println!(
        "{} edges, {} junction surfaces (plan {t_plan:.1} s, grouping {secs:.1} s on {} threads)",
        g.edges.len(),
        plan.surfaces.len(),
        ocw_worldgen::par::threads()
    );
    for l in summary(&p, secs) {
        println!("{l}");
    }
    let mut order: Vec<usize> = (0..p.places.len()).collect();
    order.sort_by(|&a, &b| {
        p.places[b]
            .extent_m
            .total_cmp(&p.places[a].extent_m)
            .then(a.cmp(&b))
    });
    println!("the largest places:");
    for &i in order.iter().take(top) {
        println!("  {}", describe(&pkg, &p.places[i]));
    }
    println!("kept apart (first {top} per reason):");
    for why in [
        Why::Height,
        Why::Layer,
        Why::Bridge,
        Why::Tunnel,
        Why::Limit,
    ] {
        for a in p.apart.iter().filter(|a| a.why == why).take(top) {
            let b = a.b.map_or("-".to_string(), |b| b.to_string());
            println!(
                "  {}: edges {} and {b} at ({:.1}, {:.1}), height difference {:.2} m",
                why.name(),
                a.a,
                a.at[0],
                a.at[1],
                a.dh
            );
        }
    }
    if let Some(path) = csv {
        let mut f = std::fs::File::create(path).unwrap_or_else(|e| {
            eprintln!("{}: {e}", path.display());
            std::process::exit(2);
        });
        let _ = writeln!(
            f,
            "place,x,z,arms,extent_m,edges,surfaces,inner,cut,oversize"
        );
        for (i, pl) in p.places.iter().enumerate() {
            let _ = writeln!(
                f,
                "{i},{:.1},{:.1},{},{:.1},{},{},{},{},{}",
                pl.centre[0],
                pl.centre[1],
                pl.arms,
                pl.extent_m,
                pl.members.len(),
                pl.surfaces.len(),
                pl.members.iter().filter(|m| m.inner).count(),
                pl.cut,
                pl.oversize
            );
        }
        let _ = writeln!(f, "\napart_a,apart_b,why,x,z,dh_m");
        for a in &p.apart {
            let _ = writeln!(
                f,
                "{},{},{},{:.1},{:.1},{:.2}",
                a.a,
                a.b.map_or(String::new(), |b| b.to_string()),
                a.why.name(),
                a.at[0],
                a.at[1],
                a.dh
            );
        }
    }
    if let Some(at) = at {
        let xz: Vec<f64> = at
            .split(',')
            .filter_map(|v| v.trim().parse().ok())
            .collect();
        if xz.len() == 2 {
            println!("places within 60 m of ({}, {}):", xz[0], xz[1]);
            for pl in &p.places {
                let d = ((pl.centre[0] - xz[0]).powi(2) + (pl.centre[1] - xz[1]).powi(2)).sqrt();
                if d > 60.0 {
                    continue;
                }
                println!("  {}", describe(&pkg, pl));
                let verts: Vec<u32> = pl
                    .surfaces
                    .iter()
                    .map(|&i| plan.surfaces[i as usize].vertex)
                    .collect();
                println!("    patches at vertices {verts:?}");
                for m in &pl.members {
                    println!(
                        "    edge {} run {:.1} - {:.1} m{}",
                        m.edge,
                        m.s0,
                        m.s1,
                        if m.inner { " inner" } else { "" }
                    );
                }
            }
        }
    }
    let total = (t_plan + secs) / 60.0;
    if total > max_minutes {
        eprintln!("{total:.1} min for the plan and the grouping: over {max_minutes} min");
        std::process::exit(1);
    }
}
