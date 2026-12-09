//! `world-builder road-places` (spec 4.8.10 W2c (2b-1) – (2b-3)): the
//! grouping of a package's carriageways into places
//! (`ocw_worldgen::road_places`), each place's outline and its solved
//! surface – the numbers that tell whether the grouping merges what it
//! should, whether the outlines are clean and how the one field lies
//! against today's surfaces; `--out NEW` stores the places in the
//! package's `JNCT` (layout 6) and checks the stored ridden height against
//! the drawn one. The
//! package's OSM `layer` is not stored: layers count as equal (bridges and
//! tunnels are known).

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Instant;

use ocw_world::junction::JunctionSet;
use ocw_world::junction::plan::SurfacePlan;
use ocw_worldgen::road_places::{
    Place, PlaceOutline, Places, SolveStats, Tag, Why, edge_dress, group, outline_all, solve_all,
    solve_summary,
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
#[allow(clippy::too_many_arguments)]
pub fn run(
    world: &Path,
    csv: Option<&PathBuf>,
    top: usize,
    max_minutes: f64,
    at: Option<&str>,
    json: Option<&PathBuf>,
    out: Option<&PathBuf>,
    places_jsonl: Option<&PathBuf>,
) {
    let mut pkg = crate::read_package(world);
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
    let t = Instant::now();
    let solved = solve_all(&g, &js, &plan.surfaces, &p.places, &outlines);
    let t_solve = t.elapsed().as_secs_f64();
    for l in solve_summary(&solved, t_solve) {
        println!("{l}");
    }
    let held_max = p.held.iter().map(|h| h.dh).fold(0.0, f64::max);
    println!(
        "  held by the shared-vertex allowance (over {} m): {} pairs, {} over 0.5 m, largest {held_max:.2} m",
        ocw_worldgen::road_places::HEIGHT_M,
        p.held.len(),
        p.held.iter().filter(|h| h.dh > 0.5).count()
    );
    if let Some(path) = places_jsonl {
        write_places_jsonl(path, &pkg, &g, &plan, &p, &outlines, &solved);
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
            for (i, (pl, o)) in p.places.iter().zip(&outlines).enumerate() {
                let d = ((pl.centre[0] - xz[0]).powi(2) + (pl.centre[1] - xz[1]).powi(2)).sqrt();
                if d > 60.0 {
                    continue;
                }
                let mut v = place_json(&g, &plan, pl, o);
                v["surface"] = surface_json(&g, &js, &solved[i].0, &solved[i].1);
                dumped.push(v);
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
    if let Some(path) = out {
        store(world, &mut pkg, &g, &js, solved, path);
    }
    let total = (t_plan + secs + t_outline) / 60.0;
    if total > max_minutes {
        eprintln!(
            "{total:.1} min for the plan, the grouping and the outlines: over {max_minutes} min"
        );
        std::process::exit(1);
    }
}

/// The height of edge `e`'s profile at the point of its centre line nearest
/// to `p` (m) and that point's distance (m).
fn edge_height_near(g: &ocw_world::graph::RoadGraph, e: u32, p: [f64; 2]) -> Option<(f64, f64)> {
    let ed = g.edges.get(e as usize)?;
    let mut best: Option<(f64, f64)> = None; // (distance, s)
    let mut acc = 0.0;
    for w in ed.points.windows(2) {
        let (a, b) = (w[0], w[1]);
        let d = [b[0] - a[0], b[1] - a[1]];
        let l2 = d[0] * d[0] + d[1] * d[1];
        let l = l2.sqrt();
        let t = if l2 > 0.0 {
            (((p[0] - a[0]) * d[0] + (p[1] - a[1]) * d[1]) / l2).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let q = [a[0] + d[0] * t, a[1] + d[1] * t];
        let dist = (p[0] - q[0]).hypot(p[1] - q[1]);
        if best.is_none_or(|b| dist < b.0) {
            best = Some((dist, acc + t * l));
        }
        acc += l;
    }
    let (dist, s) = best?;
    Some((ed.height_at(s)?, dist))
}

/// One JSON line per place, for comparing builds (rule variants).
fn write_places_jsonl(
    path: &Path,
    pkg: &ocw_world::WorldPackage,
    g: &ocw_world::graph::RoadGraph,
    plan: &SurfacePlan,
    p: &Places,
    outlines: &[PlaceOutline],
    solved: &[(ocw_world::junction::place::StoredPlace, SolveStats)],
) {
    let proj = pkg.projection();
    let mut f = std::io::BufWriter::new(std::fs::File::create(path).unwrap_or_else(|e| {
        eprintln!("{}: {e}", path.display());
        std::process::exit(2);
    }));
    for (i, ((pl, o), (_, st))) in p.places.iter().zip(outlines).zip(solved).enumerate() {
        let (lat, lon) = proj.unproject(pl.centre);
        let mut edges: Vec<u32> = pl.members.iter().map(|m| m.edge).collect();
        edges.sort_unstable();
        let has = |e: u32| edges.binary_search(&e).is_ok();
        let held = p
            .held
            .iter()
            .filter(|h| has(h.a) && h.b.is_some_and(has))
            .max_by(|a, b| a.dh.total_cmp(&b.dh));
        let line = serde_json::json!({
            "i": i, "centre": pl.centre, "lat": lat, "lon": lon, "arms": pl.arms,
            "extent": pl.extent_m, "cut": pl.cut,
            "members": pl.members.iter().map(|m| serde_json::json!([m.edge, (m.s0 * 10.0).round() / 10.0, (m.s1 * 10.0).round() / 10.0])).collect::<Vec<_>>(),
            "classes": pl.members.iter().map(|m| format!("{:?}", g.edges[m.edge as usize].class)).collect::<Vec<_>>(),
            "vertices": pl.surfaces.iter().map(|&s| plan.surfaces[s as usize].vertex).collect::<Vec<_>>(),
            "area": (o.area_m2 * 10.0).round() / 10.0, "pieces": o.outer.len(), "holes": o.holes.len(),
            "mouths": o.mouths.len(),
            "steps": st.steps, "failed": st.failed,
            "worst_step": st.worst_step.map(|s| serde_json::json!({"at": s.at, "dh": s.dh, "len": s.len,
                "h": pl.members.iter().filter_map(|m| edge_height_near(g, m.edge, s.at))
                    .min_by(|a, b| a.1.total_cmp(&b.1)).map(|x| x.0)})),
            "held": held.map(|h| serde_json::json!({"a": h.a, "b": h.b, "at": h.at, "dh": h.dh,
                "h_a": edge_height_near(g, h.a, h.at).map(|x| x.0),
                "h_b": h.b.and_then(|b| edge_height_near(g, b, h.at)).map(|x| x.0)})),
            // The members' heights nearest the centre (m): for cameras.
            "h_centre": pl.members.iter().filter_map(|m| edge_height_near(g, m.edge, pl.centre))
                .min_by(|a, b| a.1.total_cmp(&b.1)).map(|x| x.0),
        });
        let _ = writeln!(f, "{line}");
    }
}

/// A solved place's surface for plots: its points (x, height, z), its
/// triangles and the solve's measures.
fn surface_json(
    g: &ocw_world::graph::RoadGraph,
    js: &JunctionSet,
    rec: &ocw_world::junction::place::StoredPlace,
    st: &SolveStats,
) -> serde_json::Value {
    let surf = ocw_world::junction::place::PlaceSurface::of(rec);
    // Per member every 0.5 m: s, the place's ridden / drawn height, today's
    // ridden height (junction surfaces and profile), the profile.
    let profiles: Vec<serde_json::Value> = rec
        .members
        .iter()
        .enumerate()
        .map(|(i, m)| {
            let e = m.edge as usize;
            let ed = &g.edges[e];
            let mut cum = vec![0.0];
            for w in ed.points.windows(2) {
                let l = ((w[1][0] - w[0][0]).powi(2) + (w[1][1] - w[0][1]).powi(2)).sqrt();
                cum.push(cum.last().copied().unwrap_or(0.0) + l);
            }
            let mut rows = Vec::new();
            let (s0, s1) = (f64::from(m.s0), f64::from(m.s1));
            let n = ((s1 - s0) / 0.5).ceil().max(1.0) as usize;
            for k in 0..=n {
                let s = s0 + (s1 - s0) * k as f64 / n as f64;
                if ed.points.len() < 2 {
                    break;
                }
                let p = ocw_world::junction::frame_at(&ed.points, &cum, s).0;
                let field = surf
                    .as_ref()
                    .and_then(|x| x.height_on(rec, i, s, p, || js.strip_height(g, e, s, p)));
                let profile = ed.height_at(s);
                let today = js.drawn_height(g, e, s, p).or(profile);
                // What lies under the point: the members whose band holds
                // it (edge, its strip's height there) and the junction
                // surfaces (vertex, height).
                let mut under: Vec<serde_json::Value> = Vec::new();
                for (j, mj) in rec.members.iter().enumerate() {
                    let ej = mj.edge as usize;
                    let pts = &g.edges[ej].points;
                    let mut acc = 0.0;
                    let mut best = (f64::INFINITY, 0.0);
                    for w in pts.windows(2) {
                        let d = [w[1][0] - w[0][0], w[1][1] - w[0][1]];
                        let l = (d[0] * d[0] + d[1] * d[1]).sqrt().max(1e-12);
                        let t = (((p[0] - w[0][0]) * d[0] + (p[1] - w[0][1]) * d[1]) / (l * l))
                            .clamp(0.0, 1.0);
                        let q = [w[0][0] + d[0] * t, w[0][1] + d[1] * t];
                        let dist = ((p[0] - q[0]).powi(2) + (p[1] - q[1]).powi(2)).sqrt();
                        if dist < best.0 {
                            best = (dist, acc + t * l);
                        }
                        acc += l;
                    }
                    let sj = best.1;
                    if j != i
                        && best.0 <= g.edges[ej].width_m / 2.0 + 0.1
                        && sj >= f64::from(mj.s0) - 0.05
                        && sj <= f64::from(mj.s1) + 0.05
                    {
                        under.push(serde_json::json!([
                            mj.edge,
                            js.strip_height(g, ej, sj, p),
                            format!("{:?}", g.edges[ej].class)
                        ]));
                    }
                }
                for &v in &rec.surfaces {
                    if let Some(h) = js.patch_height(g, v as usize, p) {
                        under.push(serde_json::json!([format!("v{v}"), h]));
                    }
                }
                let own = js.strip_height(g, e, s, p);
                rows.push(serde_json::json!([s, field, today, profile, own, under]));
            }
            serde_json::json!({"edge": m.edge, "open": m.open, "inner": m.inner, "rows": rows})
        })
        .collect();
    serde_json::json!({
        "profiles": profiles,
        "failed": st.failed,
        "vertices": surf.as_ref().map(|s| s.vertices.clone()).unwrap_or_default(),
        "triangles": surf.as_ref().map(|s| s.triangles.clone()).unwrap_or_default(),
        "hard": st.hard, "data": st.data, "free": st.free, "iterations": st.iterations,
        "hard_dev_m": st.hard_dev_m, "slope_dev": st.slope_dev,
        "to_today_max": st.to_today.iter().copied().fold(0.0f32, f32::max),
        "mouths": rec.mouths.iter().map(|m| serde_json::json!({"edges": m.edges, "row": [rec.at(m.row[0]), rec.at(m.row[1])]})).collect::<Vec<_>>(),
    })
}

/// `--out`: the places stored in the package's `JNCT` (layout 6), the
/// package written and read back, and the ridden height of the stored
/// places (`JunctionSet::place_height`, as the simulation asks) compared
/// with the surface of the record as read (as the renderer will draw it).
fn store(
    world: &Path,
    pkg: &mut ocw_world::WorldPackage,
    g: &ocw_world::graph::RoadGraph,
    js: &JunctionSet,
    solved: Vec<(ocw_world::junction::place::StoredPlace, SolveStats)>,
    path: &Path,
) {
    use ocw_world::junction::section::{FLAG_PLAN, JunctionData, JunctionIndex};
    let t = Instant::now();
    let old = pkg.junctions.as_ref().and_then(|j| j.index_for(g));
    let mut index = match &old {
        Some(i) => (**i).clone(),
        None => JunctionIndex::of_set(g, js, FLAG_PLAN),
    };
    let size = |i: &JunctionIndex| {
        let mut b = Vec::new();
        ocw_world::junction::section::write_junctions(i, &mut b);
        b.len()
    };
    let jnct_before = size(&index);
    index.places = solved.into_iter().map(|x| x.0).collect();
    let jnct_after = size(&index);
    let data = match pkg.junctions.as_ref() {
        Some(j) => JunctionData {
            index: Some(std::sync::Arc::new(index)),
            ..(**j).clone()
        },
        None => JunctionData {
            index: Some(std::sync::Arc::new(index)),
            ..Default::default()
        },
    };
    pkg.junctions = Some(std::sync::Arc::new(data));
    let bytes = pkg.to_bytes();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    std::fs::write(path, &bytes).unwrap_or_else(|e| {
        eprintln!("{}: {e}", path.display());
        std::process::exit(2);
    });
    println!(
        "stored: JNCT {:.2} MB -> {:.2} MB (layout 6), package {:.1} MB, written to {} in {:.1} s",
        jnct_before as f64 / 1e6,
        jnct_after as f64 / 1e6,
        bytes.len() as f64 / 1e6,
        path.display(),
        t.elapsed().as_secs_f64()
    );
    let _ = world;
    // Read back: the ridden height (the simulation's lookup on the stored
    // record) against the drawn one (the mesh of the record as read).
    let t = Instant::now();
    let back = ocw_world::WorldPackage::from_bytes(&bytes).unwrap_or_else(|e| {
        eprintln!("read back: {e}");
        std::process::exit(2);
    });
    let Some(index) = back.junctions.as_ref().and_then(|j| j.index_for(g)) else {
        eprintln!("read back: no JNCT for the graph");
        std::process::exit(2);
    };
    let js2 = JunctionSet::with_index(g, Some(index.clone()));
    let (mut n, mut worst, mut missing, mut unsolved) = (0usize, 0.0f64, 0usize, 0usize);
    // Where the runs of two places overlap, the deeper one is ridden and
    // drawn (`Places::place_on`): those points are counted apart.
    let lookup = ocw_world::junction::place::Places::new(g, &index.places);
    let mut other = 0usize;
    // The drawn surface (W2c (2b-4)) against the hand-over's design (the
    // field blended into the strip by the smoothstep).
    let mut design: Vec<f64> = Vec::new();
    let mut design_worst = (0.0f64, [0.0f64; 2], 0usize);
    for (pi, pl) in index.places.iter().enumerate() {
        let Some(surf) = ocw_world::junction::place::PlaceSurface::of(pl) else {
            unsolved += 1;
            continue;
        };
        let Some(shown) = js2.place_shown(g, pi) else {
            unsolved += 1;
            continue;
        };
        for (i, m) in pl.members.iter().enumerate() {
            let e = m.edge as usize;
            let ed = &g.edges[e];
            if ed.points.len() < 2 {
                continue;
            }
            let mut cum = vec![0.0];
            for w in ed.points.windows(2) {
                let l = ((w[1][0] - w[0][0]).powi(2) + (w[1][1] - w[0][1]).powi(2)).sqrt();
                cum.push(cum.last().copied().unwrap_or(0.0) + l);
            }
            let (s0, s1) = (f64::from(m.s0), f64::from(m.s1));
            let k = (s1 - s0).ceil().max(1.0) as usize;
            for j in 0..=k {
                let s = s0 + (s1 - s0) * j as f64 / k as f64;
                let p = ocw_world::junction::frame_at(&ed.points, &cum, s).0;
                let Some(want) = surf.height_on(pl, i, s, p, || js2.strip_height(g, e, s, p))
                else {
                    continue;
                };
                if lookup
                    .place_on(&index.places, e, s, p)
                    .is_some_and(|(o, _)| o != pi)
                {
                    other += 1;
                    continue;
                }
                let Some(drawn) = shown.height_at(p) else {
                    continue;
                };
                let off = (drawn - want).abs();
                design.push(off);
                if off > design_worst.0 {
                    design_worst = (off, p, pi);
                }
                n += 1;
                match js2.place_height(g, e, s, p) {
                    Some(ridden) => worst = worst.max((ridden - drawn).abs()),
                    None => missing += 1,
                }
            }
        }
    }
    println!(
        "read back: {} places ({unsolved} without a surface), ridden against drawn at {n} points: largest difference {worst:.6} m, {missing} without a ridden height; {other} points of runs that overlap another place's (ridden and drawn on that one); {:.1} s",
        index.places.len(),
        t.elapsed().as_secs_f64()
    );
    design.sort_by(f64::total_cmp);
    let q = |f: f64| {
        design
            .get(((design.len() as f64 - 1.0) * f) as usize)
            .copied()
            .unwrap_or(0.0)
    };
    println!(
        "drawn against the hand-over's design: median {:.4} m, p99 {:.4}, p999 {:.4}, max {:.3} at ({:.1}, {:.1}) in place {}; {} over 2 cm",
        q(0.5),
        q(0.99),
        q(0.999),
        design_worst.0,
        design_worst.1[0],
        design_worst.1[1],
        design_worst.2,
        design.iter().filter(|d| **d > 0.02).count()
    );
}
