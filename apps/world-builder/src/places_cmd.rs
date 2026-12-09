//! `world-builder road-places` (spec 4.8.10 W2c (2b-1), (2b-2)): the
//! grouping of a package's carriageways into places
//! (`ocw_worldgen::road_places`) and each place's outline, report only –
//! the numbers that tell whether the grouping merges what it should and
//! whether the outlines are clean, before they are stored and solved. The
//! package's OSM `layer` is not stored: layers count as equal (bridges and
//! tunnels are known).

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Instant;

use ocw_world::junction::JunctionSet;
use ocw_world::junction::plan::SurfacePlan;
use ocw_worldgen::road_places::{
    Place, PlaceOutline, Places, SideDress, Tag, Why, group, outline_all,
};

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
        "places (4.8.10 W2c (2b-1)): {} places ({cut} made by cutting, {} of them long stretches, {over} still over the limit), {inner} inner edges, {} long mouths brought back, {secs:.1} s",
        p.places.len(),
        p.stretch_cuts,
        p.long_mouths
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

/// The outline report's lines (W2c (2b-2)).
pub fn outline_summary(o: &[PlaceOutline], secs: f64) -> Vec<String> {
    let sum = |f: &dyn Fn(&PlaceOutline) -> usize| o.iter().map(f).sum::<usize>();
    let with = |f: &dyn Fn(&PlaceOutline) -> usize| o.iter().filter(|x| f(x) > 0).count();
    let mut out = vec![format!(
        "outlines (4.8.10 W2c (2b-2)): {} places, {:.0} m² of surface, {} holes (kerbed islands), {} painted islands, {} mouth rows, {secs:.1} s",
        o.len(),
        o.iter().map(|x| x.area_m2).sum::<f64>(),
        sum(&|x| x.holes.len()),
        sum(&|x| x.painted.len()),
        sum(&|x| x.mouths.len()),
    )];
    out.push(format!(
        "  checks: {} places in more than one piece, {} sharp corners (> 60°) in {} places, {} mouth kinks in {} places, {} lost mouths in {} places, {} mouths joined, {} hub fillets",
        with(&|x| x.checks.extra_pieces),
        sum(&|x| x.checks.sharp),
        with(&|x| x.checks.sharp),
        sum(&|x| x.checks.kinks),
        with(&|x| x.checks.kinks),
        sum(&|x| x.checks.lost_mouths),
        with(&|x| x.checks.lost_mouths),
        sum(&|x| x.checks.joined_mouths),
        sum(&|x| x.checks.fillets),
    ));
    let mut tags = [0usize; 5];
    for r in o.iter().flat_map(|x| x.outer.iter().chain(&x.holes)) {
        for t in &r.tags {
            tags[match t {
                Tag::Mouth(_) => 0,
                Tag::Side { .. } => 1,
                Tag::Fillet => 2,
                Tag::Island => 3,
                Tag::Painted => 4,
            }] += 1;
        }
    }
    out.push(format!(
        "  pieces: {} mouth, {} side, {} fillet, {} island",
        tags[0], tags[1], tags[2], tags[3]
    ));
    out
}

/// Every edge's dress from the package's strips (the first strip of each
/// edge; the class default where it has none).
fn edge_dress(pkg: &ocw_world::WorldPackage, g: &ocw_world::graph::RoadGraph) -> Vec<SideDress> {
    let mut d: Vec<Option<SideDress>> = vec![None; g.edges.len()];
    for (key, strips) in ocw_worldgen::package::road_strips(g, f64::from(pkg.tile_size_m)) {
        let Some(tile) = pkg.tiles.get(&key) else {
            continue;
        };
        for (road, (ei, _)) in tile.roads.iter().zip(strips) {
            if d[ei].is_none() {
                d[ei] = Some(SideDress {
                    sidewalk_m: road.dress.sidewalk_m,
                    kerb_m: road.dress.kerb_m,
                });
            }
        }
    }
    d.into_iter()
        .enumerate()
        .map(|(e, x)| {
            x.unwrap_or_else(|| {
                let r = ocw_world::RoadDress::of_class(g.edges[e].class, g.edges[e].width_m as f32);
                SideDress {
                    sidewalk_m: r.sidewalk_m,
                    kerb_m: r.kerb_m,
                }
            })
        })
        .collect()
}

fn ring_json(r: &ocw_worldgen::road_places::Ring) -> serde_json::Value {
    let tags: Vec<serde_json::Value> = r
        .tags
        .iter()
        .map(|t| match t {
            Tag::Mouth(m) => serde_json::json!({"mouth": m}),
            Tag::Side {
                edge,
                left,
                sidewalk_m,
                kerb_m,
            } => serde_json::json!({"side": edge, "left": left, "sidewalk_m": sidewalk_m, "kerb_m": kerb_m}),
            Tag::Fillet => serde_json::json!("fillet"),
            Tag::Island => serde_json::json!("island"),
            Tag::Painted => serde_json::json!("painted"),
        })
        .collect();
    serde_json::json!({"pts": r.pts, "tags": tags})
}

/// One place with its outline, its members' centre lines and its
/// surfaces, for plots.
fn place_json(
    g: &ocw_world::graph::RoadGraph,
    plan: &SurfacePlan,
    pl: &Place,
    o: &PlaceOutline,
) -> serde_json::Value {
    let members: Vec<serde_json::Value> = pl
        .members
        .iter()
        .map(|m| {
            let e = &g.edges[m.edge as usize];
            serde_json::json!({"edge": m.edge, "s0": m.s0, "s1": m.s1, "inner": m.inner, "open": m.open,
                "width": e.width_m, "class": format!("{:?}", e.class), "points": e.points})
        })
        .collect();
    let surfaces: Vec<serde_json::Value> = pl
        .surfaces
        .iter()
        .map(|&s| {
            let s = &plan.surfaces[s as usize];
            serde_json::json!({"vertex": s.vertex, "outline": s.outline})
        })
        .collect();
    serde_json::json!({
        "centre": pl.centre, "arms": pl.arms, "extent": pl.extent_m, "cut": pl.cut, "stretch_cut": pl.stretch_cut,
        "members": members, "surfaces": surfaces,
        "outer": o.outer.iter().map(ring_json).collect::<Vec<_>>(),
        "holes": o.holes.iter().map(ring_json).collect::<Vec<_>>(),
        "painted": o.painted.iter().map(ring_json).collect::<Vec<_>>(),
        "mouths": o.mouths.iter().map(|m| serde_json::json!({"edges": m.edges, "row": m.row, "out": m.out})).collect::<Vec<_>>(),
        "area_m2": o.area_m2, "cell_m": o.cell_m,
        "checks": {"extra_pieces": o.checks.extra_pieces, "sharp": o.checks.sharp, "kinks": o.checks.kinks,
            "lost_mouths": o.checks.lost_mouths, "joined_mouths": o.checks.joined_mouths, "fillets": o.checks.fillets},
    })
}

/// `world-builder road-places`.
pub fn run(
    world: &Path,
    csv: Option<&PathBuf>,
    top: usize,
    max_minutes: f64,
    at: Option<&str>,
    json: Option<&PathBuf>,
) {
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
    let t = Instant::now();
    let dress = edge_dress(&pkg, &g);
    let outlines = outline_all(&g, &plan.surfaces, &p.places, &|e| dress[e]);
    let t_outline = t.elapsed().as_secs_f64();
    for l in outline_summary(&outlines, t_outline) {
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
            "place,x,z,arms,extent_m,edges,surfaces,inner,cut,oversize,area_m2,holes,painted,mouths,sharp,kinks,lost_mouths"
        );
        for (i, (pl, o)) in p.places.iter().zip(&outlines).enumerate() {
            let _ = writeln!(
                f,
                "{i},{:.1},{:.1},{},{:.1},{},{},{},{},{},{:.1},{},{},{},{},{},{}",
                pl.centre[0],
                pl.centre[1],
                pl.arms,
                pl.extent_m,
                pl.members.len(),
                pl.surfaces.len(),
                pl.members.iter().filter(|m| m.inner).count(),
                pl.cut,
                pl.oversize,
                o.area_m2,
                o.holes.len(),
                o.painted.len(),
                o.mouths.len(),
                o.checks.sharp,
                o.checks.kinks,
                o.checks.lost_mouths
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
            let mut dumped = Vec::new();
            for (pl, o) in p.places.iter().zip(&outlines) {
                let d = ((pl.centre[0] - xz[0]).powi(2) + (pl.centre[1] - xz[1]).powi(2)).sqrt();
                if d > 60.0 {
                    continue;
                }
                dumped.push(place_json(&g, &plan, pl, o));
                println!("  {}", describe(&pkg, pl));
                println!(
                    "    outline: {} piece(s), {:.0} m², {} holes ({}), {} painted, {} mouths, sharp {}, kinks {}, lost mouths {}, joined {}, fillets {}, cell {:.2} m",
                    o.outer.len(),
                    o.area_m2,
                    o.holes.len(),
                    o.holes
                        .iter()
                        .map(|h| format!("{:.0} m²", h.area()))
                        .collect::<Vec<_>>()
                        .join(", "),
                    o.painted.len(),
                    o.mouths.len(),
                    o.checks.sharp,
                    o.checks.kinks,
                    o.checks.lost_mouths,
                    o.checks.joined_mouths,
                    o.checks.fillets,
                    o.cell_m
                );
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
            if let Some(path) = json
                && let Err(e) = std::fs::write(path, serde_json::Value::Array(dumped).to_string())
            {
                eprintln!("{}: {e}", path.display());
                std::process::exit(2);
            }
        }
    }
    let total = (t_plan + secs + t_outline) / 60.0;
    if total > max_minutes {
        eprintln!(
            "{total:.1} min for the plan, the grouping and the outlines: over {max_minutes} min"
        );
        std::process::exit(1);
    }
}
