//! `world-builder gradient-check` (realism plan P11, spec 4.3 *Gradient
//! fidelity*): the solved roads of a region against its raw elevation data
//! ([`ocw_worldgen::gradient_check`]). Reads a `.ocwroads` file and the
//! DEM it was built from, runs the profile stage again beside it (the
//! steps, and the options with a smaller radius) and writes the numbers;
//! `scripts/gradient_check_report.py` makes the tables and charts of them.

use std::io::Write;
use std::path::{Path, PathBuf};

use ocw_world::geo::Projection;
use ocw_world::graph::{PROFILE_STEP_M, RoadClass, RoadGraph};
use ocw_worldgen::build::Region;
use ocw_worldgen::chains::through_chains;
use ocw_worldgen::dem::Dem;
use ocw_worldgen::gradient_check::{self as gc, Climb, Field, Line};
use ocw_worldgen::profile::{Rules, Trace, add_profiles_by, change_limit, grade_limit};
use serde_json::{Value, json};

/// The heights compared with the raw DEM, in the order of every list.
const FIELDS: [&str; 10] = [
    "median",
    "gaussian",
    "ends",
    "cap",
    "ease",
    "junctions",
    "built",
    "a",
    "b30",
    "b20",
];
/// An automatic climb: at least this gain (m) …
const CLIMB_GAIN_M: f64 = 100.0;
/// … and average grade, without a descent of more than [`CLIMB_DIP_M`].
const CLIMB_GRADE: f64 = 0.05;
const CLIMB_DIP_M: f64 = 10.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum Caps {
    /// 30 % on roads, none on paths and tracks (since 2026-12-20).
    Now,
    /// 15 / 20 / 25 % by class (builds before that).
    Old,
}

#[derive(Debug, clap::Args)]
pub struct Args {
    /// The region's solved roads (`.ocwroads`).
    #[arg(long)]
    roads: PathBuf,
    /// The elevation sources the roads were built from, as `roads --dem`.
    #[arg(long = "dem")]
    dem: Vec<PathBuf>,
    /// The SRTM tiles of the build.
    #[arg(long = "hgt")]
    hgt: Vec<PathBuf>,
    /// The grade limits the roads were built with.
    #[arg(long, value_enum, default_value = "now")]
    caps: Caps,
    /// The climbs: lines `NAME ; LAT,LON ; LAT,LON …` from foot to top.
    #[arg(long)]
    climbs: Option<PathBuf>,
    /// The folder of the results (climbs.json, ramps.tsv).
    #[arg(long)]
    out: PathBuf,
    /// The DTM's memory (MB); more of it is parked in --out.
    #[arg(long, value_name = "MB", default_value_t = 9000)]
    dem_cache_mb: u64,
}

/// A line of the climb list.
#[derive(Debug, Clone, PartialEq)]
struct Named {
    name: String,
    via: Vec<(f64, f64)>,
}

fn parse_climbs(text: &str) -> Result<Vec<Named>, String> {
    text.lines()
        .enumerate()
        .map(|(i, l)| (i + 1, l.split('#').next().unwrap_or("").trim()))
        .filter(|(_, l)| !l.is_empty())
        .map(|(i, l)| {
            let mut parts = l.split(';').map(str::trim);
            let name = parts.next().unwrap_or("").to_owned();
            let via = parts
                .map(|p| {
                    let (a, b) = p.split_once(',').ok_or("LAT,LON expected")?;
                    let n = |t: &str| t.trim().parse::<f64>().map_err(|e| format!("{t}: {e}"));
                    Ok((n(a)?, n(b)?))
                })
                .collect::<Result<Vec<_>, String>>()
                .map_err(|e| format!("line {i}: {e}"))?;
            if name.is_empty() || via.len() < 2 {
                return Err(format!("line {i}: a name and at least two points"));
            }
            Ok(Named { name, via })
        })
        .collect()
}

fn fail(e: impl std::fmt::Display) -> ! {
    eprintln!("gradient-check: {e}");
    std::process::exit(1);
}

/// The box of the graph in degrees.
fn region_of(g: &RoadGraph, proj: &Projection) -> Region {
    let mut b = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
    for &p in &g.vertices {
        let (lat, lon) = proj.unproject(p);
        b = (b.0.min(lat), b.1.min(lon), b.2.max(lat), b.3.max(lon));
    }
    Region::bbox(b.0, b.1, b.2, b.3)
}

fn profiles(g: &RoadGraph) -> Field {
    g.edges.iter().map(|e| e.profile.clone()).collect()
}

/// `a + (b - c)` sample by sample.
fn moved(a: &Field, b: &Field, c: &Field) -> Field {
    let one = |((a, b), c): ((&Vec<f64>, &Vec<f64>), &Vec<f64>)| {
        a.iter()
            .zip(b)
            .zip(c)
            .map(|((a, b), c)| a + (b - c))
            .collect()
    };
    a.iter().zip(b).zip(c).map(one).collect()
}

fn quantile(v: &mut [f64], q: f64) -> f64 {
    if v.is_empty() {
        return 0.0;
    }
    let k = ((v.len() - 1) as f64 * q).round() as usize;
    *v.select_nth_unstable_by(k, f64::total_cmp).1
}

/// How fast the grade changes along the roads' own samples: the 99th and
/// 99.9th percentile per metre and the share over the class's limit.
fn changes(g: &RoadGraph, f: &Field) -> Value {
    let (mut all, mut over) = (Vec::new(), 0usize);
    for (e, p) in g.edges.iter().zip(f) {
        if e.class > RoadClass::Residential || e.bridge || e.tunnel || p.len() < 4 {
            continue;
        }
        // The last interval is shorter: left out.
        for w in p[..p.len() - 1].windows(3) {
            let c = (w[2] - 2.0 * w[1] + w[0]).abs() / (PROFILE_STEP_M * PROFILE_STEP_M);
            over += usize::from(c > change_limit(e.class) + 1e-4);
            all.push(c);
        }
    }
    let n = all.len().max(1);
    json!({
        "samples": all.len(),
        "p99": quantile(&mut all, 0.99),
        "p999": quantile(&mut all, 0.999),
        "over_limit": over as f64 / n as f64,
    })
}

/// How far the solve moved the roads from the profile stage's heights (m).
fn solve_moves(g: &RoadGraph, built: &Field, own: &Field) -> Value {
    let mut d: Vec<f64> = g
        .edges
        .iter()
        .enumerate()
        .filter(|(_, e)| e.class <= RoadClass::Residential && !e.bridge && !e.tunnel)
        .flat_map(|(i, _)| built[i].iter().zip(&own[i]).map(|(a, b)| (a - b).abs()))
        .collect();
    json!({
        "p50": quantile(&mut d, 0.5),
        "p95": quantile(&mut d, 0.95),
        "p99": quantile(&mut d, 0.99),
        "max": quantile(&mut d, 1.0),
    })
}

/// `road`: the name (else the way) and class of the road at a sample.
fn climb_json(
    c: &Climb,
    place: impl Fn(usize) -> (f64, f64),
    road: impl Fn(usize) -> String,
) -> Value {
    let by_field = |v: &[f64]| -> Value {
        FIELDS
            .iter()
            .zip(v)
            .map(|(k, v)| ((*k).to_owned(), json!(v)))
            .collect::<serde_json::Map<_, _>>()
            .into()
    };
    json!({
        "length_m": c.length_m,
        "gain_raw": c.gain_raw,
        "gain": by_field(&c.gain),
        "trust": {"good": c.trust[0], "doubtful": c.trust[1], "structure": c.trust[2], "coarse": c.trust[3]},
        "windows": c.steepest.iter().map(|s| json!({
            "window_m": s.window_m,
            "raw_any": s.raw_any,
            "raw": s.raw.map(|(g, i, err)| {
                let mid = i + (s.window_m / PROFILE_STEP_M / 2.0) as usize;
                let (lat, lon) = place(mid);
                json!({"grade": g, "at_m": i as f64 * PROFILE_STEP_M, "error": err, "lat": lat, "lon": lon, "road": road(mid)})
            }),
            "max": by_field(&s.max),
            "there": by_field(&s.there),
        })).collect::<Vec<_>>(),
    })
}

pub fn run(a: &Args) {
    let climbs = a.climbs.as_ref().map_or(Vec::new(), |p| {
        let text = std::fs::read_to_string(p).unwrap_or_else(|e| fail(format!("{p:?}: {e}")));
        parse_climbs(&text).unwrap_or_else(|e| fail(format!("{p:?}: {e}")))
    });
    std::fs::create_dir_all(&a.out).unwrap_or_else(|e| fail(e));
    let solved = crate::roads_cmd::read(&a.roads).unwrap_or_else(|e| fail(e));
    let proj = solved.pkg.projection();
    let graph = solved
        .pkg
        .graph
        .as_deref()
        .cloned()
        .unwrap_or_else(|| fail("no road graph in the roads file"));
    let mut spans: Vec<(usize, f64, f64)> = solved
        .spans
        .iter()
        .map(|s| (s.edge, s.from_m, s.to_m))
        .collect();
    drop(solved);
    let crossings = gc::crossing_spans(&graph);
    println!(
        "{} edges, {} bridge spans, {} crossings",
        graph.edges.len(),
        spans.len(),
        crossings.len() / 2
    );
    spans.extend(crossings);
    let near = region_of(&graph, &proj);
    let mut dem = crate::load_dem_parked(
        &crate::SourceArgs {
            pbf: Vec::new(),
            poly: Vec::new(),
            hgt: a.hgt.clone(),
            dem: a.dem.clone(),
            dem_cell: None,
        },
        &near,
        Some(&a.out),
    );
    crate::park_dem(&mut dem, a.dem_cache_mb, None, &a.out.join("x"));
    if dem.grids.is_empty() {
        fail("no --dem grid near the roads");
    }
    let caps = match a.caps {
        Caps::Now => grade_limit,
        Caps::Old => gc::old_grade_limit,
    };
    let built = profiles(&graph);
    let (own, trace, now, b30, b20) = again(&graph, &dem, &proj, caps, a.caps == Caps::Now);
    let odd = built.iter().zip(&own).filter(|(a, b)| a.len() != b.len());
    if odd.count() > 0 {
        fail("the roads file's profiles have other samples than the profile stage makes");
    }
    // The options: their own profiles moved as the solve moved the build's.
    let estimate = |f: &Field| moved(f, &built, &own);
    let (est_a, est_30, est_20) = (estimate(&now), estimate(&b30), estimate(&b20));
    println!("ground beside the roads …");
    let ground = gc::ground(&graph, &dem, &proj, &spans);
    let fields: [&Field; 10] = [
        &trace.median,
        &trace.gaussian,
        &trace.ends,
        &trace.capped,
        &trace.eased,
        &own,
        &built,
        &est_a,
        &est_30,
        &est_20,
    ];
    let heights = |l: &Line| -> (Vec<f64>, Vec<Vec<f64>>) {
        (
            l.heights(&graph, &trace.raw),
            fields.iter().map(|f| l.heights(&graph, f)).collect(),
        )
    };
    let place = |l: &Line, i: usize| {
        let (e, s) = l.place(i.min(l.len() - 1));
        proj.unproject(ocw_worldgen::surface_solve::point_along(
            &graph.edges[e].points,
            s,
        ))
    };
    let road = |l: &Line, i: usize| {
        let e = &graph.edges[l.place(i.min(l.len() - 1)).0];
        let name = e
            .name
            .clone()
            .unwrap_or_else(|| format!("way {}", e.osm_way));
        format!("{name}, {}", format!("{:?}", e.class).to_lowercase())
    };
    write_ramps(&a.out.join("ramps.tsv"), &graph, &ground, &heights, &place)
        .unwrap_or_else(|e| fail(e));

    let mut named = Vec::new();
    for c in &climbs {
        let via: Vec<[f64; 2]> = c.via.iter().map(|&(la, lo)| proj.project(la, lo)).collect();
        let Some(l) = gc::line_through(&graph, &via) else {
            eprintln!("{}: no way through its points", c.name);
            continue;
        };
        let (raw, h) = heights(&l);
        let marks = l.ground(&ground);
        let mut j = climb_json(
            &gc::climb(&raw, &h, &marks),
            |i| place(&l, i),
            |i| road(&l, i),
        );
        j["name"] = json!(c.name);
        let round =
            |v: &[f64]| -> Vec<f64> { v.iter().map(|x| (x * 100.0).round() / 100.0).collect() };
        j["line"] = json!({
            "raw": round(&raw),
            "built": round(&h[6]),
            "a": round(&h[7]),
            "b30": round(&h[8]),
            "b20": round(&h[9]),
            // Per 100 m window: 0 good, 1 doubtful, 2 bridge, crossing, coarse.
            "trust": gc::trusts(&raw, &marks, 20).into_iter().map(|t| match t {
                gc::Trust::Good => 0u8,
                gc::Trust::Doubtful => 1,
                _ => 2,
            }).collect::<Vec<_>>(),
        });
        named.push(j);
    }
    let mut found = Vec::new();
    for chain in through_chains(&graph, |e| {
        e.class <= RoadClass::Residential && !e.bike.is_closed()
    }) {
        let l = Line::new(&graph, chain);
        if l.length_m < CLIMB_GAIN_M {
            continue;
        }
        let (raw, h) = heights(&l);
        let marks = l.ground(&ground);
        for (foot, top) in gc::find_climbs(&h[4], CLIMB_GAIN_M, CLIMB_DIP_M) {
            let (lo, hi) = (foot.min(top), foot.max(top));
            let run = (hi - lo) as f64 * PROFILE_STEP_M;
            if (h[4][hi] - h[4][lo]).abs() / run < CLIMB_GRADE {
                continue;
            }
            fn cut<T: Clone>(v: &[T], lo: usize, hi: usize, back: bool) -> Vec<T> {
                let mut v = v[lo..=hi].to_vec();
                if back {
                    v.reverse();
                }
                v
            }
            let back = foot > top;
            let c = gc::climb(
                &cut(&raw, lo, hi, back),
                &h.iter().map(|h| cut(h, lo, hi, back)).collect::<Vec<_>>(),
                &cut(&marks, lo, hi, back),
            );
            let at = |i: usize| if back { foot - i } else { foot + i };
            let mut j = climb_json(&c, |i| place(&l, at(i)), |i| road(&l, at(i)));
            // The name most of its samples carry, and its class.
            let mut names = std::collections::BTreeMap::new();
            for i in lo..=hi {
                let e = &graph.edges[l.place(i).0];
                let name = e.name.clone().unwrap_or_else(|| format!("w{}", e.osm_way));
                *names
                    .entry((name, format!("{:?}", e.class)))
                    .or_insert(0u32) += 1;
            }
            if let Some(((name, class), _)) = names.into_iter().max_by_key(|(_, n)| *n) {
                j["name"] = json!(name);
                j["class"] = json!(class);
            }
            let (f, t) = (place(&l, foot), place(&l, top));
            j["foot"] = json!([f.0, f.1]);
            j["top"] = json!([t.0, t.1]);
            found.push(j);
        }
    }
    println!("{} named climbs, {} found", named.len(), found.len());
    let out = json!({
        "roads": a.roads.file_name().map(|n| n.to_string_lossy()),
        "caps": format!("{:?}", a.caps),
        "fields": FIELDS,
        "dem": dem.grids.iter().map(|g| json!({"cell_m": g.cell, "tiles": g.len()})).collect::<Vec<_>>(),
        "km": length_km(&graph, &ground),
        "solve_moves_m": solve_moves(&graph, &built, &own),
        "changes": {
            "raw": changes(&graph, &trace.raw),
            "built": changes(&graph, &built),
            "a": changes(&graph, &now),
            "b30": changes(&graph, &b30),
            "b20": changes(&graph, &b20),
        },
        "named": named,
        "found": found,
    });
    std::fs::write(a.out.join("climbs.json"), out.to_string()).unwrap_or_else(|e| fail(e));
}

/// The profile stage again: with the build's limits (its heights and every
/// step), with today's, and with the options' smaller radius.
fn again(
    graph: &RoadGraph,
    dem: &Dem,
    proj: &Projection,
    caps: fn(RoadClass) -> Option<f64>,
    same: bool,
) -> (Field, Trace, Field, Field, Field) {
    let by = |rules: Rules, trace: Option<&mut Trace>| {
        let mut g = graph.clone();
        add_profiles_by(&mut g, dem, proj, &rules, trace);
        profiles(&g)
    };
    let steep = |sigma_m| Rules {
        steep: Some(gc::option_b(sigma_m)),
        ..Rules::default()
    };
    std::thread::scope(|s| {
        let now = (!same).then(|| s.spawn(|| by(Rules::default(), None)));
        let b30 = s.spawn(|| by(steep(30.0), None));
        let b20 = s.spawn(|| by(steep(20.0), None));
        let mut trace = Trace::default();
        let own = by(
            Rules {
                grade_limit: caps,
                ..Rules::default()
            },
            Some(&mut trace),
        );
        let now = now.map_or_else(|| own.clone(), |h| h.join().expect("profiles"));
        let (b30, b20) = (b30.join().expect("profiles"), b20.join().expect("profiles"));
        (own, trace, now, b30, b20)
    })
}

/// Kilometres of road per class, and of them on trusted ground.
fn length_km(g: &RoadGraph, ground: &[Vec<gc::Ground>]) -> Value {
    let mut by = std::collections::BTreeMap::<String, [f64; 2]>::new();
    for (e, m) in g.edges.iter().zip(ground) {
        let km = e.length_m() / 1000.0;
        let b = by.entry(format!("{:?}", e.class)).or_default();
        b[0] += km;
        b[1] += km * m.iter().filter(|m| m.coarse).count() as f64 / m.len().max(1) as f64;
    }
    json!(
        by.into_iter()
            .map(|(c, [km, coarse])| (c, json!({"km": km, "coarse_km": coarse})))
            .collect::<serde_json::Map<_, _>>()
    )
}

/// Every ramp of every road (each edge lies in one through road), one line
/// each.
fn write_ramps(
    path: &Path,
    graph: &RoadGraph,
    ground: &[Vec<gc::Ground>],
    heights: &(impl Fn(&Line) -> (Vec<f64>, Vec<Vec<f64>>) + Sync),
    place: &(impl Fn(&Line, usize) -> (f64, f64) + Sync),
) -> std::io::Result<()> {
    let degree: Vec<usize> = graph.adjacency().iter().map(Vec::len).collect();
    let lines: Vec<Line> = through_chains(graph, |_| true)
        .into_iter()
        .map(|c| Line::new(graph, c))
        .collect();
    let rows = ocw_worldgen::par::map(&lines, ocw_worldgen::par::threads(), |l| {
        let (raw, h) = heights(l);
        let marks = l.ground(ground);
        let mut out = String::new();
        for window in gc::WINDOWS_M {
            for r in gc::ramps(&raw, &h, &marks, window) {
                let last = r.at + (window / PROFILE_STEP_M) as usize;
                let (e, _) = l.place((r.at + last) / 2);
                let e = &graph.edges[e];
                // A junction inside the window: where the line changes edges
                // at a vertex with a third road.
                let junction = (r.at..last).any(|i| {
                    let ((a, _), (b, _)) = (l.place(i), l.place(i + 1));
                    a != b && {
                        let (a, b) = (&graph.edges[a], &graph.edges[b]);
                        let v = if a.from == b.from || a.from == b.to {
                            a.from
                        } else {
                            a.to
                        };
                        degree[v.0 as usize] > 2
                    }
                });
                let (lat, lon) = place(l, (r.at + last) / 2);
                out.push_str(&format!(
                    "{window:.0}\t{:?}\t{}\t{}\t{}\t{:.4}\t{:.4}\t{:.4}",
                    e.class,
                    r.trust.name(),
                    u8::from(junction),
                    u8::from(e.bike.is_closed()),
                    r.raw,
                    r.error,
                    r.around
                ));
                for g in &r.grades {
                    out.push_str(&format!("\t{g:.4}"));
                }
                out.push_str(&format!(
                    "\t{lat:.5}\t{lon:.5}\t{}\t{}\n",
                    e.osm_way,
                    e.name.as_deref().unwrap_or("").replace('\t', " ")
                ));
            }
        }
        out
    });
    let mut f = std::io::BufWriter::new(std::fs::File::create(path)?);
    writeln!(
        f,
        "window\tclass\ttrust\tjunction\tclosed\traw\terror\taround\t{}\tlat\tlon\tway\tname",
        FIELDS.join("\t")
    )?;
    for r in rows {
        f.write_all(r.as_bytes())?;
    }
    f.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_climb_lists_parse() {
        let c = parse_climbs("# climbs\nA road ; 48.5,8.2 ; 48.6, 8.3 # top\n\n").unwrap();
        assert_eq!(c[0].name, "A road");
        assert_eq!(c[0].via, vec![(48.5, 8.2), (48.6, 8.3)]);
        assert!(parse_climbs("A road ; 48.5,8.2").is_err());
        assert!(parse_climbs("A road ; 48.5 ; 1,2").is_err());
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("climbs");
        for f in ["blackforest-north.txt", "tenerife.txt"] {
            let text = std::fs::read_to_string(dir.join(f)).unwrap();
            assert!(parse_climbs(&text).unwrap().len() >= 5, "{f}");
        }
    }

    #[test]
    fn an_estimate_moves_an_option_as_the_solve_moved_the_build() {
        let f = |v: &[f64]| vec![v.to_vec()];
        assert_eq!(
            moved(&f(&[1.0, 2.0]), &f(&[5.0, 5.5]), &f(&[4.0, 5.0])),
            f(&[2.0, 2.5])
        );
    }
}
