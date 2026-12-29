//! The road rules' findings of one place: the ways under roads, the tunnels'
//! portals and the clear profile, of the tile at X,Z alone (spec 4.8.6; the
//! whole package's: `world-builder walls-check`).
//!
//! ```text
//! cargo run -p ocw-render --release --example rule-probe -- PKG.ocwpkg [--cut | --water] X,Z[,R]...
//! ```
//!
//! `--cut`: the roads and the ground within R of the place instead, moved to
//! (500, 500), as the fixtures of `world-builder`'s `roads_free_tests` hold
//! them. `--water`: the grid's heights there, with the water over (+) or
//! under (-) them in cm. `--ponds NEW.ocwpkg`: the standing waters of PKG (cells
//! coloured as water that touch, with a level) that show water in one of the
//! two packages only.

use std::collections::{BTreeMap, BTreeSet};

use ocw_render::passages::measure_passages;
use ocw_render::portal_rules::measure_portals;
use ocw_render::road_rules::clear::measure_clear;
use ocw_world::{TileKey, WorldPackage};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let pkg = WorldPackage::from_bytes(&std::fs::read(&args[0]).expect("package")).expect("pkg");
    if args.get(1).is_some_and(|a| a == "--ponds") {
        let new =
            WorldPackage::from_bytes(&std::fs::read(&args[2]).expect("package")).expect("pkg");
        ponds(&pkg, &new);
        return;
    }
    let cut = args.iter().any(|a| a == "--cut");
    for at in args[1..].iter().filter(|a| !a.starts_with("--")) {
        let p: Vec<f64> = at.split(',').map(|t| t.parse().expect("x,z")).collect();
        let r = p.get(2).copied().unwrap_or(30.0);
        if args.iter().any(|a| a == "--water") {
            water(&pkg, [p[0], p[1]], r);
            continue;
        }
        if cut {
            cut_out(&pkg, [p[0], p[1]], r);
            continue;
        }
        let size = f64::from(pkg.tile_size_m);
        let tiles: BTreeSet<TileKey> = [(-r, -r), (r, -r), (-r, r), (r, r)]
            .iter()
            .map(|d| TileKey::containing([p[0] + d.0, p[1] + d.1], size))
            .collect();
        println!("== {at}");
        for (what, rep) in [
            ("passages", measure_passages(&pkg, Some(&tiles)).0),
            ("portals", measure_portals(&pkg, Some(&tiles)).0),
            ("clear", measure_clear(&pkg, Some(&tiles))),
        ] {
            for f in &rep.findings {
                if (f.at[0] - p[0]).hypot(f.at[2] - p[1]) < r {
                    println!(
                        "{what} {} {:.1},{:.1},{:.1} value {:.2} {:?} {:?}: {}",
                        f.key, f.at[0], f.at[1], f.at[2], f.value, f.who, f.other, f.note
                    );
                }
            }
        }
    }
}

/// Prints the roads and the ground within `r` of `at`.
fn cut_out(pkg: &WorldPackage, at: [f64; 2], r: f64) {
    let g = pkg.graph.as_deref().expect("roads");
    let to = [500.0 - at[0], 500.0 - at[1]];
    let mut names: BTreeMap<u32, usize> = BTreeMap::new();
    let mut vertices: Vec<[f64; 2]> = Vec::new();
    let mut lines = Vec::new();
    for e in &g.edges {
        let len = e.length_m();
        let n = (len / 0.5).ceil().max(1.0) as usize;
        let on = |k: usize| len * k as f64 / n as f64;
        let near = |k: &usize| {
            let p = ocw_world::tunnels::point_dir(&e.points, on(*k)).0;
            (p[0] - at[0]).hypot(p[1] - at[1]) < r
        };
        let Some(a) = (0..=n).find(near) else {
            continue;
        };
        let b = (a..=n).take_while(near).last().unwrap_or(a);
        if b - a < 4 {
            continue;
        }
        let mut vertex = |whole: Option<u32>, p: [f64; 2]| {
            let new = vertices.len();
            let i = match whole {
                Some(v) => *names.entry(v).or_insert(new),
                None => new,
            };
            if i == new {
                vertices.push([p[0] + to[0], p[1] + to[1]]);
            }
            i
        };
        let (sa, sb) = (on(a), on(b));
        let point = |s: f64| ocw_world::tunnels::point_dir(&e.points, s).0;
        let from = vertex((a == 0).then_some(e.from.0), point(sa));
        let end = vertex((b == n).then_some(e.to.0), point(sb));
        let mut points = vec![point(sa)];
        let mut walked = 0.0;
        for w in e.points.windows(2) {
            walked += (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1]);
            if walked > sa + 0.05 && walked < sb - 0.05 {
                points.push(w[1]);
            }
        }
        points.push(point(sb));
        let m = ((sb - sa) / 5.0).ceil().max(1.0) as usize;
        let list = |l: Vec<f64>| -> String {
            let l: Vec<String> = l.iter().map(|v| format!("{v:.3}")).collect();
            l.join(" ")
        };
        lines.push(format!(
            "e {from} {end} {:?} {} {} {} {:?} {}; {}; {}",
            e.class,
            e.width_m,
            u8::from(e.bridge),
            u8::from(e.tunnel),
            e.oneway,
            e.osm_way,
            list(
                points
                    .iter()
                    .flat_map(|p| [p[0] + to[0], p[1] + to[1]])
                    .collect()
            ),
            list(
                (0..=m)
                    .map(|k| {
                        e.height_at(sa + (sb - sa) * k as f64 / m as f64)
                            .unwrap_or(0.0)
                    })
                    .collect()
            ),
        ));
    }
    for v in &vertices {
        println!("v {:.3} {:.3}", v[0], v[1]);
    }
    lines.iter().for_each(|l| println!("{l}"));
    let n = (r / 5.0).ceil() as i64;
    for k in 100 - n..=100 + n {
        let row: Vec<String> = (100 - n..=100 + n)
            .map(|i| {
                let q = [i as f64 * 5.0 - to[0], k as f64 * 5.0 - to[1]];
                format!("{:.2}", pkg.surface_height(q[0], q[1]).unwrap_or(0.0))
            })
            .collect();
        println!("h {k} {} {}", 100 - n, row.join(" "));
    }
}

/// Prints the grid within `r` of `at`, a line for each row.
fn water(pkg: &WorldPackage, at: [f64; 2], r: f64) {
    let sp = pkg.spacing_m();
    let n = i64::from(pkg.samples) - 1;
    let of = |a: f64| (a / sp).round() as i64;
    for k in of(at[1] - r)..=of(at[1] + r) {
        let mut line = format!("z {:>7}", k as f64 * sp);
        for i in of(at[0] - r)..=of(at[0] + r) {
            let key = TileKey {
                x: i.div_euclid(n) as i32,
                z: k.div_euclid(n) as i32,
            };
            let idx = k.rem_euclid(n) * (n + 1) + i.rem_euclid(n);
            let h = pkg
                .tiles
                .get(&key)
                .map_or(f32::NAN, |t| t.heights[idx as usize]);
            let w = (pkg.landuse.as_ref())
                .and_then(|l| l.tiles.get(&key)?.water_level(idx as u32))
                .map_or("     ".into(), |l| format!("{:+5.0}", (l - h) * 100.0));
            line += &format!(" {h:7.1}{w}");
        }
        println!("{line}");
    }
}

/// Whether the grid's water shows over the ground at a place.
fn shows(pkg: &WorldPackage, x: f64, z: f64) -> bool {
    let sp = pkg.spacing_m();
    let n = i64::from(pkg.samples) - 1;
    let v = [(x / sp).floor() as i64, (z / sp).floor() as i64];
    let (u, w) = (x / sp - v[0] as f64, z / sp - v[1] as f64);
    let level = |i: i64, k: i64| -> Option<f64> {
        let key = TileKey {
            x: i.div_euclid(n) as i32,
            z: k.div_euclid(n) as i32,
        };
        let idx = k.rem_euclid(n) * (n + 1) + i.rem_euclid(n);
        let t = pkg.landuse.as_ref()?.tiles.get(&key)?;
        t.water_level(idx as u32).map(f64::from)
    };
    let l = [(0, 0), (1, 0), (0, 1), (1, 1)].map(|(a, b)| level(v[0] + a, v[1] + b));
    let [Some(a), Some(b), Some(c), Some(d)] = l else {
        return false;
    };
    let y = a * (1.0 - u) * (1.0 - w) + b * u * (1.0 - w) + c * (1.0 - u) * w + d * u * w;
    pkg.surface_height(x, z).is_some_and(|h| y > h + 0.02)
}

fn ponds(old: &WorldPackage, new: &WorldPackage) {
    use ocw_world::landuse::LandClass;
    let lu = old.landuse.as_ref().expect("land use");
    let n = i64::from(lu.cells);
    let cell = f64::from(old.tile_size_m) / n as f64;
    let mut open: BTreeSet<(i64, i64)> = (lu.tiles.iter())
        .flat_map(|(key, t)| {
            let o = (i64::from(key.x) * n, i64::from(key.z) * n);
            (t.classes.iter().enumerate())
                .filter(|(_, c)| **c == LandClass::Water)
                .map(move |(i, _)| (o.0 + i as i64 % n, o.1 + i as i64 / n))
        })
        .collect();
    let mut all = [0usize; 4];
    let mut area = [0.0; 2];
    let mut gone: Vec<(f64, [f64; 2], [f64; 2])> = Vec::new();
    while let Some(first) = open.pop_first() {
        let mut body = vec![first];
        let mut at = 0;
        while at < body.len() {
            let c = body[at];
            at += 1;
            for d in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                let c = (c.0 + d.0, c.1 + d.1);
                if open.remove(&c) {
                    body.push(c);
                }
            }
        }
        let mid = |c: &(i64, i64)| [(c.0 as f64 + 0.5) * cell, (c.1 as f64 + 0.5) * cell];
        let wet = [old, new].map(|p| {
            body.iter()
                .map(mid)
                .filter(|q| shows(p, q[0], q[1]))
                .count() as f64
                * cell
                * cell
        });
        area[0] += wet[0];
        area[1] += wet[1];
        all[usize::from(wet[0] > 0.0) + 2 * usize::from(wet[1] > 0.0)] += 1;
        if wet[1] < 0.5 * wet[0] {
            gone.push((
                body.len() as f64 * cell * cell,
                mid(&body[body.len() / 2]),
                wet,
            ));
        }
    }
    println!(
        "waters: {} show in both, {} only before, {} only now, {} in none; {:.0} m² -> {:.0} m²",
        all[3], all[1], all[2], all[0], area[0], area[1]
    );
    gone.sort_by(|a, b| b.2[0].total_cmp(&a.2[0]));
    println!("less than half left of {}:", gone.len());
    for (a, q, w) in gone.iter().take(25) {
        println!(
            "  {:.0},{:.0}: area {a:.0} m², {:.0} -> {:.0} m²",
            q[0], q[1], w[0], w[1]
        );
    }
}
