//! The road rules' detectors (spec 4.8.10 part 6, R1 – R10; part 7, I18 –
//! I23 and I14 across UTM-zone borders; W2c (0) "count first"): the
//! package's tiles meshed as both apps draw them, each triangle with its
//! owner (`ocw_render::road_rules::measure_package`). Every place becomes a
//! finding of its class: `world-builder quality` (unless
//! `--no-road-rules`), the last check of `package` and the `junctions` and
//! `obstacles` / `barriers` post-steps ([`check`]; since W2c (7) the classes
//! that are gates fail the build like I1 and I14, the others are reported,
//! `ocw_worldgen::findings::classify`) and `world-builder road-rules --world
//! PKG` (the counts per class and the largest places, CSV).

use std::collections::BTreeSet;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Instant;

use ocw_render::road_rules::{RuleFinding, RuleReport, Who, measure_package};
use ocw_world::WorldPackage;
use ocw_world::package::TileKey;
use ocw_worldgen::lint::{Case, LintReport, Place};

/// Measures `pkg` (all tiles, or `tiles`) and prints the counts.
pub fn measure(
    pkg: &WorldPackage,
    tiles: Option<&BTreeSet<TileKey>>,
    across: &[&WorldPackage],
) -> RuleReport {
    let t = Instant::now();
    let r = measure_package(pkg, tiles, across);
    println!("{}", summary(&r, t.elapsed().as_secs_f64()));
    r
}

/// The counts per class (one line each) after a headline.
pub fn summary(r: &RuleReport, secs: f64) -> String {
    let mut s = format!(
        "road rules (R1 – R10, I18 – I23, the drawn meshes): {} places over {:.1} km of strips, {} tiles in {secs:.1} s",
        r.findings.len(),
        r.km,
        r.tiles
    );
    for (key, n, size) in r.counts() {
        let unit = ocw_worldgen::findings::classify(key).map_or("", |c| c.unit);
        s.push_str(&format!("\n  {key}: {n} ({size:.1} {unit})"));
    }
    s
}

/// The OSM way of a finding's piece.
fn osm(pkg: &WorldPackage, who: Who) -> i64 {
    who.edge()
        .and_then(|e| pkg.graph.as_deref().and_then(|g| g.edges.get(e)))
        .map_or(0, |e| e.osm_way)
}

/// The place of a finding: a junction surface's vertex, else a point.
fn place(f: &RuleFinding) -> Place {
    match f.who {
        Who::Patch(v) => Place::Vertex(v),
        _ => match f.other {
            Some(Who::Patch(v)) => Place::Vertex(v),
            _ => Place::Point,
        },
    }
}

/// What a step finding's strip end is (I19, W2c (1)): the junction rule
/// of the edge's end nearest to the place – a junction surface's arm
/// (side or through, blended, leaning), a mitre, or no surface (why) –
/// and the distance to its vertex.
pub fn end_kind(
    g: &ocw_world::graph::RoadGraph,
    pj: &ocw_render::junction_mesh::PackageJunctions,
    f: &RuleFinding,
) -> Option<String> {
    use ocw_world::junction::EndRule;
    if !matches!(f.key, "road.end_step" | "junction.mouth_step") {
        return None;
    }
    let ei = f.who.edge()?;
    let e = g.edges.get(ei)?;
    let at = [f.at[0], f.at[2]];
    let d = |v: ocw_world::graph::VertexId| {
        let p = g.vertices[v.0 as usize];
        ((p[0] - at[0]).powi(2) + (p[1] - at[1]).powi(2)).sqrt()
    };
    let (k, v, dist) = if d(e.from) <= d(e.to) {
        (0, e.from, d(e.from))
    } else {
        (1, e.to, d(e.to))
    };
    let other = match f.other {
        Some(Who::Edge(o)) => {
            let o = &g.edges[o as usize];
            if o.from == v || o.to == v {
                "other at the vertex"
            } else {
                "other elsewhere"
            }
        }
        Some(Who::Patch(_)) => "a surface",
        _ => "other",
    };
    let rule = match pj.set.ends(g, ei)[k] {
        Some(EndRule::Patch(p, i)) => {
            let a = &p.arms[i];
            let side = p.through.is_some_and(|t| !t.contains(&i));
            // The drawn surface 5 cm inside each mouth corner against
            // the row (a corner standing above or below the surface).
            let h = |q: [f64; 2]| p.height_at(q).unwrap_or_else(|| p.field(q));
            let off: Vec<String> = a
                .row
                .iter()
                .map(|r| {
                    format!(
                        "{:+.2}",
                        r[1] - h([r[0] - a.t[0] * 0.05, r[2] - a.t[1] * 0.05])
                    )
                })
                .collect();
            format!(
                "arm ({}{}{}, grade {:.0} %, corners {} m)",
                if p.through.is_none() {
                    "no through road"
                } else if side {
                    "side"
                } else {
                    "through"
                },
                if a.blend_m > 0.0 { ", blended" } else { "" },
                if a.cross != 0.0 { ", leaning" } else { "" },
                a.grade * 100.0,
                off.join(" / ")
            )
        }
        Some(EndRule::Mitre(..)) => "mitre".into(),
        Some(EndRule::Inside(_)) => "inside".into(),
        None => format!(
            "no surface: {} ({} roads)",
            pj.set
                .fallback_reason(g, v.0 as usize)
                .unwrap_or("a plain end"),
            pj.set.edges_at(v.0 as usize).len()
        ),
    };
    Some(format!("end: {rule}, {other}, {dist:.1} m from the vertex"))
}

/// What an overlap or sliver lies between (W2c (2)): the two edges'
/// shared vertex and its rule (a surface, a mitre, none and why) with the
/// angle between them there, or two roads that do not meet (side by
/// side, crossing); a strip on a surface it is no arm of.
pub fn pair_kind(
    g: &ocw_world::graph::RoadGraph,
    pj: &ocw_render::junction_mesh::PackageJunctions,
    f: &RuleFinding,
) -> Option<String> {
    use ocw_world::junction::VertexRule;
    if !matches!(f.key, "road.overlap" | "road.sliver") {
        return None;
    }
    let (Some(a), other) = (f.who.edge(), f.other) else {
        return None;
    };
    let b = match other {
        Some(Who::Patch(_)) => return Some("pair: on a surface".into()),
        Some(Who::Edge(b)) => b as usize,
        _ => return Some("pair: other".into()),
    };
    let (ea, eb) = (g.edges.get(a)?, g.edges.get(b)?);
    let shared = [ea.from, ea.to]
        .into_iter()
        .find(|v| *v == eb.from || *v == eb.to);
    let Some(v) = shared else {
        let layer = if ea.bridge || eb.bridge || ea.tunnel || eb.tunnel {
            ", a bridge or tunnel"
        } else {
            ""
        };
        return Some(format!("pair: apart{layer}"));
    };
    // The directions out of the shared vertex.
    let out = |e: &ocw_world::graph::Edge| {
        let p = &e.points;
        let (q0, q1) = if e.from == v {
            (p[0], p[1.min(p.len() - 1)])
        } else {
            (p[p.len() - 1], p[p.len().saturating_sub(2)])
        };
        (q1[1] - q0[1]).atan2(q1[0] - q0[0])
    };
    let mut ang = (out(ea) - out(eb)).abs().to_degrees();
    if ang > 180.0 {
        ang = 360.0 - ang;
    }
    let vi = v.0 as usize;
    let rule = match pj.set.rule(g, vi) {
        Some(VertexRule::Patch(_)) => "surface".to_string(),
        Some(VertexRule::Mitre(_)) => "mitre".to_string(),
        None => format!(
            "none: {}",
            pj.set.fallback_reason(g, vi).unwrap_or("a plain end")
        ),
    };
    Some(format!(
        "pair: at a vertex ({} roads, {rule}), {ang:.0}° apart",
        pj.set.edges_at(vi).len()
    ))
}

/// The note of a finding: its own, the other piece's OSM way, the tile.
fn note(pkg: &WorldPackage, f: &RuleFinding) -> String {
    let other = f.other.map(|o| osm(pkg, o)).filter(|w| *w != 0);
    format!(
        "{}{} (tile {},{})",
        f.note,
        other.map_or(String::new(), |w| format!(", other way {w}")),
        f.tile.x,
        f.tile.z
    )
}

/// Every place as a finding of `r`.
pub fn add_findings(pkg: &WorldPackage, rep: &RuleReport, r: &mut LintReport) {
    for f in &rep.findings {
        r.add_at(
            f.key,
            f64::from(f.value),
            Case {
                value: f64::from(f.value),
                at: [f.at[0], f.at[2]],
                osm: osm(pkg, f.who),
                note: note(pkg, f),
            },
            place(f),
        );
    }
}

/// Measures `pkg` (all tiles) and adds its findings to `r` (the build's
/// checks, W2c (7)).
pub fn check(pkg: &WorldPackage, r: &mut LintReport) {
    let rep = measure(pkg, None, &[]);
    add_findings(pkg, &rep, r);
}

/// Which of the classes `gate` were found in `rep`, in the report's order.
pub fn gated(rep: &RuleReport, gate: &[String]) -> Vec<&'static str> {
    let mut out: Vec<&'static str> = Vec::new();
    for f in &rep.findings {
        if gate.iter().any(|g| g == f.key) && !out.contains(&f.key) {
            out.push(f.key);
        }
    }
    out
}

/// `world-builder road-rules`: the counts and the largest places per
/// class; exits 1 where one of the classes `gate` is found.
pub fn run(
    world: &Path,
    tiles: Option<&str>,
    across: &[PathBuf],
    csv: Option<&PathBuf>,
    top: usize,
    gate: &[String],
) {
    if let Some(k) = gate
        .iter()
        .find(|k| ocw_worldgen::findings::classify(k).is_none())
    {
        eprintln!("road-rules: no class {k}");
        std::process::exit(2);
    }
    let read = |p: &Path| {
        crate::lod_cmd::read_world(p).unwrap_or_else(|e| {
            eprintln!("{e}");
            std::process::exit(1);
        })
    };
    let pkg = read(world);
    let tiles = tiles.map(|t| {
        crate::holes_cmd::parse_tiles(t).unwrap_or_else(|e| {
            eprintln!("--tiles: {e}");
            std::process::exit(2);
        })
    });
    let others: Vec<WorldPackage> = across.iter().map(|p| read(p)).collect();
    let others: Vec<&WorldPackage> = others.iter().collect();
    let mut rep = measure(&pkg, tiles.as_ref(), &others);
    if let (Some(g), Some(pj)) = (
        pkg.graph.as_deref(),
        ocw_render::junction_mesh::PackageJunctions::new(&pkg),
    ) {
        for f in &mut rep.findings {
            if let Some(k) = end_kind(g, &pj, f) {
                f.note = format!("{}; {k}", f.note);
            }
            if let Some(k) = pair_kind(g, &pj, f) {
                f.note = format!("{}; {k}", f.note);
            }
        }
        // The overlaps and slivers by what they lie between.
        for key in ["road.overlap", "road.sliver"] {
            let mut by: std::collections::BTreeMap<String, (usize, f64)> = Default::default();
            for f in rep.findings.iter().filter(|f| f.key == key) {
                let k = pair_kind(g, &pj, f).unwrap_or_else(|| "pair: other".into());
                // Coarse: the rule and the angle in 15° steps.
                let k = match k.rfind(", ") {
                    Some(i) if k.ends_with("° apart") => {
                        let deg: f64 = k[i + 2..k.len() - "° apart".len()].parse().unwrap_or(0.0);
                        let b = (deg / 15.0).floor() * 15.0;
                        format!("{} {b:.0}–{:.0}°", &k[..i], b + 15.0)
                    }
                    _ => k,
                };
                let e = by.entry(k).or_default();
                e.0 += 1;
                e.1 += f64::from(f.value);
            }
            for (k, (n, a)) in by {
                println!("  {key} by {k}: {n} ({a:.1})");
            }
        }
    }
    let proj = pkg.projection();
    for key in ocw_render::road_rules::reported_keys() {
        let mut f: Vec<&RuleFinding> = rep.findings.iter().filter(|f| f.key == key).collect();
        f.sort_by(|a, b| b.value.total_cmp(&a.value));
        for f in f.iter().take(top) {
            let (lat, lon) = proj.unproject([f.at[0], f.at[2]]);
            println!(
                "  {key} {:.2} at ({:.1}, {:.1}) {lat:.5},{lon:.5} way {}: {}",
                f.value,
                f.at[0],
                f.at[2],
                osm(&pkg, f.who),
                note(&pkg, f)
            );
        }
    }
    if let Some(path) = csv {
        let mut out = std::fs::File::create(path).unwrap_or_else(|e| {
            eprintln!("{}: {e}", path.display());
            std::process::exit(2);
        });
        let _ = writeln!(
            out,
            "key,x,y,z,lat,lon,value,samples,tile_x,tile_z,osm_way,who,other,note"
        );
        for f in &rep.findings {
            let (lat, lon) = proj.unproject([f.at[0], f.at[2]]);
            let _ = writeln!(
                out,
                "{},{:.2},{:.2},{:.2},{lat:.6},{lon:.6},{:.3},{},{},{},{},{:?},{:?},\"{}\"",
                f.key,
                f.at[0],
                f.at[1],
                f.at[2],
                f.value,
                f.samples,
                f.tile.x,
                f.tile.z,
                osm(&pkg, f.who),
                f.who,
                f.other,
                note(&pkg, f).replace('"', "'")
            );
        }
    }
    let gated = gated(&rep, gate);
    if !gated.is_empty() {
        eprintln!("road-rules: {} must not be there", gated.join(", "));
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A place of each detector is a safety finding with its class, size
    /// and place: a road on a road (v-next) and an open island (W2c (7)) fail
    /// a default build.
    #[test]
    fn places_are_safety_findings() {
        let pkg = WorldPackage {
            name: "Test land".into(),
            origin: (47.0, 9.0),
            tile_size_m: 1000.0,
            samples: 2,
            tiles: Default::default(),
            graph: None,
            landuse: None,
            buildings: None,
            bridges: None,
            routes: Vec::new(),
            region: None,
            time_zone: None,
            look: Default::default(),
            obstacles: None,
            places: None,
            junctions: None,
            traffic: None,
            aero: None,
            projection: None,
        };
        let rep = RuleReport {
            tiles: 1,
            km: 1.0,
            findings: vec![
                RuleFinding {
                    key: "road.overlap",
                    at: [10.0, 1.0, -20.0],
                    value: 3.5,
                    samples: 56,
                    tile: TileKey { x: 0, z: -1 },
                    who: Who::Edge(4),
                    other: Some(Who::Edge(7)),
                    note: "Edge(4) on Edge(7)".into(),
                },
                RuleFinding {
                    key: "island.open",
                    at: [12.0, 1.0, -22.0],
                    value: 40.0,
                    samples: 1,
                    tile: TileKey { x: 0, z: -1 },
                    who: Who::Patch(3),
                    other: None,
                    note: "open".into(),
                },
            ],
        };
        let mut r = LintReport {
            keep_all: true,
            ..Default::default()
        };
        add_findings(&pkg, &rep, &mut r);
        assert_eq!(r.found.len(), 2);
        assert_eq!(r.found[0].key, "road.overlap");
        assert_eq!(r.found[0].case.value, 3.5);
        assert_eq!(r.found[0].case.at, [10.0, -20.0]);
        assert_eq!(r.found[1].place, Place::Vertex(3));
        let records = ocw_worldgen::findings::records(&pkg, &r);
        assert_eq!(records[0].class, "road_overlap");
        assert_eq!(records[0].invariant, "I18");
        assert_eq!(records[1].class, "island_open");
        let c = ocw_worldgen::findings::check_report(
            "quality",
            &pkg,
            &r,
            ocw_worldgen::findings::Mode::Fail,
        );
        assert_eq!(
            c.failure.as_ref().map(|f| f.0.as_str()),
            Some("road_overlap"),
            "{c:?}"
        );
        // The road on the road fails it (v-next), and so does the island.
        r.found.retain(|f| f.key == "island.open");
        let c = ocw_worldgen::findings::check_report(
            "quality",
            &pkg,
            &r,
            ocw_worldgen::findings::Mode::Fail,
        );
        assert_eq!(
            c.failure.as_ref().map(|f| f.0.as_str()),
            Some("island_open"),
            "{c:?}"
        );
        let gate = ["road.overlap", "road.sliver"].map(String::from);
        assert_eq!(gated(&rep, &gate), vec!["road.overlap"]);
        assert!(gated(&rep, &[]).is_empty());
        assert!(summary(&rep, 1.0).contains("road.overlap: 1 (3.5 m²)"));
    }
}
