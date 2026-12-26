//! The roundabouts of a world and what a rider with no input does on them
//! (spec 2.2.1 rule 0): how many rings `RoadNetwork::ring_of` finds, how
//! they compare with the roads the traffic rules flag as a roundabout, and
//! on how many of them a rider circles for ever by the rules without
//! rule 0 and with it. `cargo run --release -p ocw-world --example
//! ring_probe -- FILE.ocwpkg | GRID_DIR…` (a grid's version folder with
//! `blocks/`: every block is read on its own, a ring cut by a block's
//! edge is not counted). `OCW_PROBE_LIST=1` lists each ring,
//! `OCW_PROBE_AT=LAT,LON` the roads ridden with no input from a place.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ocw_world::network::ARRIVAL_HEADING_M;
use ocw_world::traffic::TrafficData;
use ocw_world::{RidePath, RoadNetwork, Segment, WorldPackage};

fn files(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        if p.is_dir() {
            files(&p, out);
        } else {
            out.push(p);
        }
    }
}

#[derive(Default)]
struct Count {
    rings: usize,
    flagged_loops: usize,
    flagged: usize,
    flagged_found: usize,
    before: usize,
    after: usize,
    starts: usize,
    entries: usize,
    entries_before: usize,
    entries_after: usize,
    turned_back: usize,
    minor_out: usize,
    asked: u32,
    asked_s: f64,
    ask_max_s: f64,
    missed: Vec<String>,
    missed_stuck: usize,
}

/// Whether a rider with no input on `ring`'s road `at` never leaves it by
/// the rules without rule 0.
fn circles_before(net: &RoadNetwork, ring: &[(usize, bool)], at: usize) -> bool {
    (0..ring.len()).all(|k| {
        let (e, f) = ring[(at + k) % ring.len()];
        let next = ring[(at + k + 1) % ring.len()];
        let v = net.end_vertex(e, f);
        let heading = net.arriving_direction(e, f, ARRIVAL_HEADING_M);
        let exits = net.exits(v, Some((e, f)), heading);
        let i = net.default_exit(&exits, Some(e));
        i.is_some_and(|i| (exits[i].edge, exits[i].forward) == next)
    })
}

/// The exit a rider with no input leaves `ring` by, from `offset` on
/// `edge`; `None`: a lap and more later still on it.
fn leaves(
    net: &Arc<RoadNetwork>,
    ring: &ocw_world::network::ring::Ring,
    (edge, forward): (usize, bool),
) -> Option<(usize, bool)> {
    let len = net.geometry(edge).length();
    let to_go = 10f64.min(len);
    let offset = if forward { len - to_go } else { to_go };
    let mut p = RidePath::start(net.clone(), edge, offset, forward, 0.0, 0);
    let mut d = 0.0;
    while d < ring.length_m + 30.0 {
        p.extend(d, &mut |j| j.default);
        d += 2.0;
    }
    let mut on = false;
    for (i, s) in p.segments_from(0).into_iter().enumerate() {
        let Segment::Edge { edge, from_m, to_m } = s else {
            break;
        };
        let r = (edge, to_m >= from_m);
        if ring.has(r.0, r.1) {
            on = true;
        } else if on || i > 0 {
            // Also straight across the ring's vertex it came to.
            return Some(r);
        }
    }
    None
}

fn probe(pkg: &WorldPackage, traffic: Option<&TrafficData>, c: &mut Count) {
    let Some(g) = pkg.graph.clone() else { return };
    let net = Arc::new(RoadNetwork::new(g).with_driving_side_of(pkg));
    let g = net.graph();
    let list = std::env::var_os("OCW_PROBE_LIST").is_some();
    let flagged = |e: usize| {
        traffic.is_some_and(|t| t.edges.get(&g.edges[e].id).is_some_and(|r| r.roundabout))
    };
    let place = |p: [f64; 2]| match &pkg.projection {
        Some(f) => {
            let (lat, lon) = f.unproject(p);
            format!("{lat:.5},{lon:.5}")
        }
        None => format!("x {:.0} z {:.0}", p[0], p[1]),
    };
    // `OCW_PROBE_AT=LAT,LON`: the ride with no input from there.
    let at = std::env::var("OCW_PROBE_AT").ok().and_then(|v| {
        let (lat, lon) = v.split_once(',')?;
        Some((lat.parse().ok()?, lon.parse().ok()?))
    });
    if let (Some((lat, lon)), Some(f)) = (at, &pkg.projection) {
        let q = f.project(lat, lon);
        if let Some((e, s)) = net.nearest_open(q) {
            let on = net.geometry(e).point_at(s);
            let d = (on[0] - q[0]).hypot(on[2] - q[1]);
            if d < 50.0 {
                let fwd = g.edges[e].oneway.allows(true);
                let mut p = RidePath::start(net.clone(), e, s, fwd, 0.0, 0);
                for m in 0..150 {
                    p.extend(f64::from(m), &mut |j| j.default);
                }
                println!("  from {d:.1} m beside {lat},{lon}, {s:.1} m along the first road:");
                for r in p.edges().take(12) {
                    println!(
                        "    {:?} {:?} {:.0} m, on a ring {}",
                        g.edges[r].class,
                        g.edges[r].name.as_deref().unwrap_or("-"),
                        g.edges[r].length_m(),
                        net.ring_of(r, g.edges[r].oneway.allows(true)).is_some()
                    );
                }
            }
        }
    }
    let mut seen = BTreeSet::new();
    for e in 0..g.edges.len() {
        if g.edges[e].is_tombstone() {
            continue;
        }
        let f = g.edges[e].oneway.allows(true);
        let ring = net.ring_of(e, f);
        if flagged(e) {
            c.flagged += 1;
            c.flagged_found += usize::from(ring.is_some());
            if ring.is_none() {
                // Cut by the block's edge, too long or not round: does a
                // rider with no input still circle there?
                let p = RidePath::start(net.clone(), e, 0.0, f, 0.0, 0);
                let p = p.preview(0.0, 1500.0, None).unwrap_or(p);
                let stays = p.edges().all(&flagged) && p.end_m() > 1000.0;
                c.missed_stuck += usize::from(stays);
                if stays && list {
                    for r in p.edges().take(12) {
                        let x = &g.edges[r];
                        println!(
                            "  circles: way {} {:?} {:?} {:.0} m from {} ({} roads there) {:?}",
                            x.osm_way,
                            x.name,
                            x.oneway,
                            x.length_m(),
                            place(x.points[0]),
                            net.edges_at(x.from).len(),
                            x.points
                        );
                    }
                }
                c.missed.push(format!(
                    "{} {:?} {:.0} m{}",
                    place(g.edges[e].points[0]),
                    g.edges[e].class,
                    g.edges[e].length_m(),
                    if stays { ", CIRCLES" } else { "" }
                ));
            }
        }
        let Some(ring) = ring else { continue };
        if !seen.insert(ring.edges.iter().map(|r| r.0).min()) {
            continue;
        }
        c.rings += 1;
        let real = ring.edges.iter().any(|r| flagged(r.0));
        c.flagged_loops += usize::from(real);
        let before = (0..ring.edges.len()).any(|k| circles_before(&net, &ring.edges, k));
        c.before += usize::from(before);
        // Whether anything leaves it at all.
        let mut stuck = false;
        let mut started = Vec::new();
        for &r in &ring.edges {
            c.starts += 1;
            let out = leaves(&net, &ring, r);
            stuck |= out.is_none();
            if list {
                started.push(match out {
                    Some((o, _)) => format!(
                        "{:?} {:?}",
                        g.edges[o].class,
                        g.edges[o].name.as_deref().unwrap_or("-")
                    ),
                    None => "stays".into(),
                });
            }
            // What the decision costs (asked every tick of a ride).
            let p = RidePath::start(net.clone(), r.0, 0.0, r.1, 0.0, 0);
            let _ = p.next_junction();
            let t0 = std::time::Instant::now();
            for _ in 0..10 {
                std::hint::black_box(p.next_junction());
            }
            let s = t0.elapsed().as_secs_f64() / 10.0;
            c.asked += 1;
            c.asked_s += s;
            c.ask_max_s = c.ask_max_s.max(s);
        }
        c.after += usize::from(stuck);
        let mut told = Vec::new();
        for (k, &(re, rf)) in ring.edges.iter().enumerate() {
            let v = net.end_vertex(re, rf);
            for &a in net.edges_at(v) {
                let x = &g.edges[a];
                let fwd = x.to == v;
                if ring.has(a, true) || ring.has(a, false) || !x.oneway.allows(fwd) {
                    continue;
                }
                c.entries += 1;
                c.entries_before += usize::from(circles_before(
                    &net,
                    &ring.edges,
                    (k + 1) % ring.edges.len(),
                ));
                let out = leaves(&net, &ring, (a, fwd));
                c.entries_after += usize::from(out.is_none());
                if let Some((o, _)) = out {
                    c.turned_back += usize::from(o == a);
                    c.minor_out += usize::from(
                        g.edges[o].class > ocw_world::graph::RoadClass::Residential
                            && x.class <= ocw_world::graph::RoadClass::Residential,
                    );
                }
                told.push(format!(
                    "{:?} {:?} -> {}",
                    x.class,
                    x.name.as_deref().unwrap_or("-"),
                    out.map_or("stays".into(), |(o, _)| format!(
                        "{:?} {:?}",
                        g.edges[o].class,
                        g.edges[o].name.as_deref().unwrap_or("-")
                    ))
                ));
            }
        }
        if list {
            println!(
                "ring {} {:.0} m, {} roads, round {:.2}, flagged {real}, circled before {before}, now {stuck}: {}; started on it: {}",
                place(ring.centre),
                ring.length_m,
                ring.edges.len(),
                ring.roundness,
                told.join("; "),
                started.join(", ")
            );
            for &(r, rf) in &ring.edges {
                let v = net.end_vertex(r, rf);
                for &a in net
                    .edges_at(v)
                    .iter()
                    .filter(|&&a| !ring.has(a, true) && !ring.has(a, false))
                {
                    let x = &g.edges[a];
                    println!(
                        "    at {}: {:?} {:?} {:?} {:.0} m, leaving {}, dead end {:?}, {:?}",
                        place(g.vertices[v.0 as usize]),
                        x.class,
                        x.name.as_deref().unwrap_or("-"),
                        x.oneway,
                        x.length_m(),
                        x.from == v,
                        x.dead_end_m,
                        x.bike
                    );
                }
            }
        }
    }
}

fn main() {
    for arg in std::env::args().skip(1) {
        let mut c = Count::default();
        let path = Path::new(&arg);
        let mut units = 0;
        if path.is_file() {
            let bytes = std::fs::read(path).unwrap();
            let pkg = WorldPackage::from_bytes(&bytes).unwrap();
            probe(&pkg, pkg.traffic.as_deref(), &mut c);
            units = 1;
        } else {
            let mut list = Vec::new();
            files(&path.join("blocks"), &mut list);
            list.sort();
            for p in list {
                let bytes = std::fs::read(&p).unwrap();
                let Ok(f) = ocw_world::grid::files::read_block(&bytes) else {
                    continue;
                };
                let sp =
                    ocw_world::package::StreamedPackage::from_parts(f.header, f.sections).unwrap();
                probe(sp.base(), sp.traffic().map(|t| &**t), &mut c);
                units += 1;
            }
        }
        println!("{arg}: {units} graphs");
        println!(
            "  {} rings ({} with a road flagged as a roundabout); {} roads flagged, {} of them on a ring found",
            c.rings, c.flagged_loops, c.flagged, c.flagged_found
        );
        println!(
            "  a rider with no input circles for ever: before on {} rings, now on {} ({} starts tried)",
            c.before, c.after, c.starts
        );
        println!(
            "  {} entries: before {} kept circling, now {}; {} go back out the road they came by, {} from a road into a service road, track or cycleway",
            c.entries, c.entries_before, c.entries_after, c.turned_back, c.minor_out
        );
        println!(
            "  the next junction's default on a ring takes {:.1} µs, at most {:.1} µs",
            1e6 * c.asked_s / f64::from(c.asked.max(1)),
            1e6 * c.ask_max_s
        );
        let mut n: BTreeMap<String, usize> = BTreeMap::new();
        for m in c.missed {
            *n.entry(m).or_default() += 1;
        }
        println!(
            "  flagged roads on no ring found: {}, a rider with no input circles on {} of them",
            n.len(),
            c.missed_stuck
        );
        for m in n.keys() {
            println!("    {m}");
        }
    }
}
