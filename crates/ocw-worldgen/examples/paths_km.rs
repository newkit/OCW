//! How many km (and ways) of paths, footways, bridleways, hiking paths and
//! pedestrian streets the road filter takes in since the decision of
//! 2026-12-17 (spec 2.2.1: "take highway=path and bridleway, footpath, as
//! well as hiking paths … do not include the sidewalks or driveways"),
//! what it keeps out, and how many km are closed for bikes (sign posts;
//! never a default exit or a route).
//!
//! ```text
//! cargo run -p ocw-worldgen --release --example paths_km -- [--box S,W,N,E] [--spots N] PBF…
//! ```
//!
//! With `--box`, only ways whose first node lies in the box count (the
//! extracts overlap: a way in two of them counts once). With `--spots N`,
//! up to N places per kind where a newly taken way leaves a road rideable
//! before (lat, lon, way id, tags) – for pictures.

use std::collections::{BTreeMap, HashSet};

use ocw_worldgen::filter::{bike_sign, rideable, sidewalk_network};
use ocw_worldgen::osm::{OsmData, Way};

/// The length of a way (km).
fn km(osm: &OsmData, w: &Way) -> f64 {
    let pts: Vec<(f64, f64)> = w
        .nodes
        .iter()
        .filter_map(|n| osm.nodes.get(n).copied())
        .collect();
    pts.windows(2)
        .map(|p| {
            let (a, b) = (p[0], p[1]);
            let m = 111.195;
            let dx = (b.1 - a.1) * m * a.0.to_radians().cos();
            let dz = (b.0 - a.0) * m;
            dx.hypot(dz)
        })
        .sum()
}

/// Whether the filter before the decision took the way.
fn rideable_before(w: &Way) -> bool {
    let bike_allowed = matches!(w.tag("bicycle"), Some("yes" | "designated" | "permissive"));
    match w.tag("highway") {
        Some("path" | "footway" | "bridleway" | "pedestrian") => {
            bike_allowed && w.tag("area") != Some("yes")
        }
        _ => rideable(w).is_some(),
    }
}

/// The kind a newly taken way is counted as.
fn kind(w: &Way) -> String {
    let h = w.tag("highway").unwrap_or("?");
    if w.tag("sac_scale").is_some() {
        format!("hiking path ({h}, sac_scale)")
    } else {
        h.to_string()
    }
}

/// Why a foot way stays out.
fn kept_out(w: &Way) -> Option<String> {
    let h = w.tag("highway")?;
    if !matches!(
        h,
        "path" | "footway" | "bridleway" | "pedestrian" | "steps" | "service" | "corridor"
    ) {
        return None;
    }
    if rideable(w).is_some() {
        return None;
    }
    Some(if w.tag("area") == Some("yes") {
        format!("{h} area=yes")
    } else if h == "service" {
        format!("service={}", w.tag("service").unwrap_or("?"))
    } else if sidewalk_network(w) {
        let v = w.tag("footway").or(w.tag("path")).unwrap_or("?");
        format!("footway={v} ({h})")
    } else if matches!(h, "steps" | "corridor") {
        h.to_string()
    } else {
        format!("{h} indoor={}", w.tag("indoor").unwrap_or("?"))
    })
}

fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let mut bbox: Option<[f64; 4]> = None;
    if args.first().map(String::as_str) == Some("--box") {
        let b: Vec<f64> = args[1]
            .split(',')
            .map(|v| v.parse().expect("S,W,N,E"))
            .collect();
        bbox = Some([b[0], b[1], b[2], b[3]]);
        args.drain(..2);
    }
    let mut spots = 0usize;
    if args.first().map(String::as_str) == Some("--spots") {
        spots = args[1].parse().expect("a number");
        args.drain(..2);
    }
    if args.is_empty() {
        eprintln!("usage: paths_km [--box S,W,N,E] PBF…");
        std::process::exit(2);
    }
    let paths: Vec<std::path::PathBuf> = args.iter().map(Into::into).collect();
    let osm = OsmData::read_pbfs(&paths).expect("pbf");
    let inside = |w: &Way| {
        let Some(b) = bbox else { return true };
        w.nodes
            .first()
            .and_then(|n| osm.nodes.get(n))
            .is_some_and(|&(lat, lon)| lat >= b[0] && lat <= b[2] && lon >= b[1] && lon <= b[3])
    };
    let road_nodes: HashSet<i64> = osm
        .ways
        .iter()
        .filter(|w| rideable_before(w))
        .flat_map(|w| w.nodes.iter().copied())
        .collect();
    let mut places: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut seen = HashSet::new();
    let mut added: BTreeMap<String, (f64, usize)> = BTreeMap::new();
    let mut out: BTreeMap<String, (f64, usize)> = BTreeMap::new();
    let mut kept_sidewalks = (0.0, 0usize);
    let mut closed: BTreeMap<String, (f64, usize)> = BTreeMap::new();
    let (mut before, mut now) = (0.0, 0.0);
    for w in &osm.ways {
        if !seen.insert(w.id) || !inside(w) {
            continue;
        }
        let l = km(&osm, w);
        let was = rideable_before(w);
        let is = rideable(w).is_some();
        if was {
            before += l;
        }
        if is {
            now += l;
        }
        if is && !was {
            let e = added.entry(kind(w)).or_default();
            e.0 += l;
            e.1 += 1;
            let p = places.entry(kind(w)).or_default();
            if p.len() < spots
                && let Some(n) = [w.nodes.first(), w.nodes.last()]
                    .into_iter()
                    .flatten()
                    .find(|n| road_nodes.contains(n))
                && let Some(&(lat, lon)) = osm.nodes.get(n)
            {
                p.push(format!("{lat:.5},{lon:.5} way {} {:?}", w.id, w.tags));
            }
        }
        if is && sidewalk_network(w) {
            kept_sidewalks.0 += l;
            kept_sidewalks.1 += 1;
        }
        if let Some(why) = kept_out(w) {
            let e = out.entry(why).or_default();
            e.0 += l;
            e.1 += 1;
        }
        if let Some(s) = bike_sign(w) {
            let e = closed
                .entry(format!("{s:?} ({})", w.tag("highway").unwrap_or("?")))
                .or_default();
            e.0 += l;
            e.1 += 1;
        }
    }
    println!(
        "rideable before: {before:.1} km, now: {now:.1} km (+{:.1} km)",
        now - before
    );
    println!("\nadded, by kind:");
    let (mut ak, mut an) = (0.0, 0);
    for (k, (l, n)) in &added {
        println!("  {k:40} {l:9.1} km {n:8} ways");
        ak += l;
        an += n;
    }
    println!("  {:40} {ak:9.1} km {an:8} ways", "(all)");
    println!(
        "\nsidewalk network kept rideable (opened for bikes, as before): {:.1} km, {} ways",
        kept_sidewalks.0, kept_sidewalks.1
    );
    println!("\nkept out:");
    let mut v: Vec<_> = out.into_iter().collect();
    v.sort_by(|a, b| b.1.0.total_cmp(&a.1.0));
    for (k, (l, n)) in v {
        println!("  {k:40} {l:9.1} km {n:8} ways");
    }
    for (k, p) in &places {
        if !p.is_empty() {
            println!("\nwhere {k} leaves a road:");
            for x in p {
                println!("  {x}");
            }
        }
    }
    println!("\nclosed for bikes (sign posts; never a default or a route):");
    for (k, (l, n)) in &closed {
        println!("  {k:40} {l:9.1} km {n:8} ways");
    }
}
