//! How many km of OSM highways an extract has by what the road filter
//! does with them (spec 2.2.1, decision 2026-12-17: every road is in the
//! world and rideable): the roads added by the decision (before it they
//! were left out for access reasons) by reason and class, the ones with
//! sign posts, and what still stays out, by `highway` value.
//!
//! ```text
//! cargo run -p ocw-worldgen --release --example road_access_km -- PBF
//! cargo run -p ocw-worldgen --release --example road_access_km -- PBF WAY…
//! ```
//!
//! With way ids: their tags and the (lat, lon) of their first and last
//! node instead.

use std::collections::BTreeMap;

use ocw_worldgen::filter::{BikeSign, bike_sign, rideable};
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

/// Why the filter before the decision left a way out (`None`: it kept it).
fn left_out_before(w: &Way) -> Option<&'static str> {
    let bike = w.tag("bicycle");
    let allowed = matches!(bike, Some("yes" | "designated" | "permissive"));
    match bike {
        Some("no") => return Some("bicycle=no"),
        Some("dismount") => return Some("bicycle=dismount"),
        Some("use_sidepath") => return Some("bicycle=use_sidepath"),
        _ => {}
    }
    if w.tag("area") == Some("yes") {
        return Some("other");
    }
    if matches!(w.tag("access"), Some("no" | "private")) && !allowed {
        return Some("access=no|private");
    }
    if matches!(w.tag("highway"), Some("motorway" | "motorway_link")) {
        return Some("motorway");
    }
    rideable(w).is_none().then_some("other")
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some((pbf, ids)) = args.split_first() else {
        eprintln!("usage: road_access_km PBF [WAY…]");
        std::process::exit(2);
    };
    let osm = OsmData::read_pbfs(&[pbf.into()]).expect("pbf");
    if !ids.is_empty() {
        for id in ids {
            let id: i64 = id.parse().expect("a way id");
            let Some(w) = osm.ways.iter().find(|w| w.id == id) else {
                println!("way {id}: not in the extract");
                continue;
            };
            let at = |n: Option<&i64>| n.and_then(|n| osm.nodes.get(n)).copied();
            println!(
                "way {id}: {:.3} km, {:?} → {:?}, {:?}",
                km(&osm, w),
                at(w.nodes.first()),
                at(w.nodes.last()),
                w.tags
            );
        }
        return;
    }
    let mut added: BTreeMap<(&str, String), f64> = BTreeMap::new();
    let mut signed: BTreeMap<String, f64> = BTreeMap::new();
    let mut out: BTreeMap<String, f64> = BTreeMap::new();
    let mut total = (0.0, 0.0);
    for w in &osm.ways {
        let l = km(&osm, w);
        let h = w.tag("highway").unwrap_or("?").to_string();
        let before = left_out_before(w);
        match rideable(w) {
            Some(class) => {
                total.1 += l;
                if let Some(why) = before {
                    *added.entry((why, format!("{class:?}"))).or_default() += l;
                } else {
                    total.0 += l;
                }
                match bike_sign(w) {
                    Some(BikeSign::NoBicycles) => {
                        *signed.entry(format!("no bicycles ({h})")).or_default() += l
                    }
                    Some(BikeSign::Dismount) => {
                        *signed.entry(format!("dismount ({h})")).or_default() += l
                    }
                    None => {}
                }
            }
            None => {
                let what = if w.tag("area") == Some("yes") {
                    format!("{h} (area=yes)")
                } else if h == "service" {
                    format!("service={}", w.tag("service").unwrap_or("?"))
                } else {
                    h
                };
                *out.entry(what).or_default() += l;
            }
        }
    }
    println!(
        "rideable before: {:.1} km, now: {:.1} km (+{:.1} km)",
        total.0,
        total.1,
        total.1 - total.0
    );
    println!("\nadded (left out before for access), by reason and class:");
    let mut by_reason: BTreeMap<&str, f64> = BTreeMap::new();
    for ((why, class), l) in &added {
        println!("  {why:22} {class:12} {l:9.1} km");
        *by_reason.entry(why).or_default() += l;
    }
    for (why, l) in by_reason {
        println!("  {why:22} {:12} {l:9.1} km", "(all)");
    }
    println!("\nwith sign posts:");
    for (what, l) in &signed {
        println!("  {what:40} {l:9.1} km");
    }
    println!("\nstill left out, by highway value:");
    let mut v: Vec<_> = out.into_iter().collect();
    v.sort_by(|a, b| b.1.total_cmp(&a.1));
    for (what, l) in v {
        println!("  {what:40} {l:9.1} km");
    }
}
