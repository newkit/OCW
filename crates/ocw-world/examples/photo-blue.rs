//! Where the roadside photo (section `ORTC`) paints dry ground blue: the
//! share of the 4 m squares near the roads whose photo colour is bluer than
//! ground is, and the worst places (spec 4.6). The colours are the ones the
//! ground is drawn with ([`ocw_world::ortho::dry_ground`]), so it finds none:
//!
//! ```text
//! cargo run --release -p ocw-world --example photo-blue -- PKG [--at X,Z | --at ROUTE@KM] [--threads N]
//! ```

use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use ocw_world::landuse::LandClass;
use ocw_world::package::WorldPackage;
use ocw_world::{RidePath, RoadNetwork, TileKey, Track};

const CELLS: usize = 250;

/// `X,Z` or `ROUTE@KM`.
fn place(pkg: &WorldPackage, at: &str) -> Option<[f64; 2]> {
    if let Some((route, km)) = at.rsplit_once('@') {
        let net = Arc::new(RoadNetwork::new(pkg.graph.clone()?));
        let plan = Arc::new(pkg.route(route)?.resolve(&net).ok()?);
        let mut path = RidePath::on_route(net, plan, 0.0, 0);
        let (mut d, to) = (0.0, km.parse::<f64>().ok()? * 1000.0);
        while d < to {
            path.extend(d, &mut |j| j.default);
            d += 5.0;
        }
        path.extend(to, &mut |j| j.default);
        let p = path.sample(to).offset_position(0.0);
        return Some([p[0], p[2]]);
    }
    let (x, z) = at.split_once(',')?;
    Some([x.parse().ok()?, z.parse().ok()?])
}

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    let Some(path) = args.next() else {
        eprintln!("usage: photo-blue PKG [--at X,Z | --at ROUTE@KM] [--threads N]");
        return ExitCode::from(2);
    };
    let (mut at, mut threads) = (None, 6);
    while let (Some(a), Some(v)) = (args.next(), args.next()) {
        match a.as_str() {
            "--at" => {
                at = Some(v);
            }
            _ => threads = v.parse().unwrap_or(threads),
        }
    }
    let pkg = match std::fs::read(&path)
        .map_err(|e| e.to_string())
        .and_then(|b| WorldPackage::from_bytes(&b))
    {
        Ok(p) => p,
        Err(e) => {
            eprintln!("{path}: {e}");
            return ExitCode::FAILURE;
        }
    };
    let Some(o) = &pkg.look.ortho else {
        println!("{path}: no photo");
        return ExitCode::SUCCESS;
    };
    let size = pkg.tile_size_m;
    let step = size / CELLS as f32;
    let cells = |key: TileKey| -> Vec<([f64; 2], [u8; 3], LandClass)> {
        let Some(Ok(c)) = o.cell_colours(key, size, CELLS) else {
            return Vec::new();
        };
        let org = key.origin(f64::from(size));
        c.iter()
            .enumerate()
            .filter(|(_, (_, w))| *w > 0.5)
            .map(|(i, (rgb, _))| {
                let p = [
                    org[0] + (f64::from((i % CELLS) as u32) + 0.5) * f64::from(step),
                    org[1] + (f64::from((i / CELLS) as u32) + 0.5) * f64::from(step),
                ];
                let class = pkg
                    .landuse
                    .as_ref()
                    .and_then(|l| l.class_at(f64::from(size), p[0], p[1]))
                    .unwrap_or_default();
                (p, ocw_world::light::weather::bytes(*rgb), class)
            })
            .collect()
    };
    if let Some(at) = at {
        let Some(at) = place(&pkg, &at) else {
            eprintln!("no such place: {at}");
            return ExitCode::from(2);
        };
        println!("at {:.0},{:.0}", at[0], at[1]);
        let key = TileKey::containing(at, f64::from(size));
        for (p, c, class) in cells(key) {
            if (p[0] - at[0]).abs() < 24.0 && (p[1] - at[1]).abs() < 24.0 {
                println!("{:.0},{:.0} {c:?} {class:?}", p[0], p[1]);
            }
        }
        return ExitCode::SUCCESS;
    }
    let keys: Vec<TileKey> = o.tiles.keys().copied().collect();
    let next = AtomicUsize::new(0);
    // Per tile: dry squares, by how blue they are (b over the mean of r and
    // g, in steps of 5 %), and the tile's number of blue ones.
    type Found = (Vec<usize>, Vec<(usize, TileKey, [f64; 2], [u8; 3])>);
    let parts: Vec<Found> = std::thread::scope(|s| {
        let work = || {
            let (mut hist, mut worst) = (vec![0usize; 40], Vec::new());
            while let Some(&key) = keys.get(next.fetch_add(1, Ordering::Relaxed)) {
                let (mut n, mut top) = (0, (0.0, [0.0; 2], [0; 3]));
                for (p, c, class) in cells(key) {
                    if matches!(class, LandClass::Water | LandClass::Wetland) {
                        continue;
                    }
                    let [r, g, b] = c.map(f32::from);
                    let blue = 2.0 * b / (r + g).max(1.0);
                    hist[((blue * 20.0) as usize).min(39)] += 1;
                    if blue > 1.05 {
                        n += 1;
                        if blue > top.0 {
                            top = (blue, p, c);
                        }
                    }
                }
                if n > 0 {
                    worst.push((n, key, top.1, top.2));
                }
            }
            (hist, worst)
        };
        let hs: Vec<_> = (0..threads).map(|_| s.spawn(work)).collect();
        hs.into_iter()
            .map(|h| h.join().expect("no panic"))
            .collect()
    });
    let hist: Vec<usize> = (0..40)
        .map(|i| parts.iter().map(|p| p.0[i]).sum())
        .collect();
    let total: usize = hist.iter().sum();
    println!(
        "{path}: {} tiles with a photo, {total} dry squares of {step} m",
        keys.len()
    );
    for (i, n) in hist.iter().enumerate().filter(|(_, n)| **n > 0) {
        println!("  b / mean(r, g) {:.2}: {n}", i as f32 / 20.0);
    }
    let mut worst: Vec<_> = parts.into_iter().flat_map(|p| p.1).collect();
    worst.sort_by_key(|w| std::cmp::Reverse(w.0));
    println!(
        "  blue (> 1.05): {} squares in {} tiles",
        worst.iter().map(|w| w.0).sum::<usize>(),
        worst.len()
    );
    for (n, k, p, c) in worst.iter().take(15) {
        println!(
            "  tile {} {}: {n}, worst at {:.0},{:.0} {c:?}",
            k.x, k.z, p[0], p[1]
        );
    }
    ExitCode::SUCCESS
}
