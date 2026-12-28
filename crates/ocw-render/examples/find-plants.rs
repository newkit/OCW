//! Finds where a world package's plants of some species stand, as the
//! renderer places them (for scenes and screenshots of a plant in its
//! world, spec 14 Phase 15 Q10):
//!
//! ```text
//! cargo run --release -p ocw-render --example find-plants -- PKG SPECIES… [--max N] [--near X,Z] [--road M]
//! ```
//!
//! SPECIES are the names of `ocw_world::flora::Species::name` with `-` for
//! spaces (`teide-broom`, `prickly-pear`, `agave`, `green-alder`). Prints
//! `species x z ground_y scale` for up to N plants (default 5) of each, the
//! tiles in key order (with `--near` those nearest X, Z first); stops when
//! every species has N. With `--road M` only plants at most M m from a road's
//! centre line, and after each the nearest point of that line (x z y) and the road's
//! direction there (deg, 0 = north, 90 = east): for a rider beside a trunk.

use std::collections::BTreeMap;
use std::process::ExitCode;

use ocw_world::flora::Species;
use ocw_world::package::WorldPackage;

/// The nearest point of a road's centre line on this tile, at most `most` m
/// away, and the road's direction there (deg from north, clockwise).
fn nearest_road(
    pkg: &WorldPackage,
    key: ocw_world::TileKey,
    at: [f64; 2],
    most: f64,
) -> Option<([f64; 3], f64)> {
    let mut best = (most, None);
    for s in &pkg.tiles.get(&key)?.roads {
        for w in s.points.windows(2) {
            let [a, b] = [w[0], w[1]].map(|p| [f64::from(p[0]), f64::from(p[2])]);
            let d = [b[0] - a[0], b[1] - a[1]];
            let len2 = (d[0] * d[0] + d[1] * d[1]).max(1e-9);
            let t = ((at[0] - a[0]) * d[0] + (at[1] - a[1]) * d[1]) / len2;
            let t = t.clamp(0.0, 1.0);
            let q = [a[0] + d[0] * t, a[1] + d[1] * t];
            let off = (q[0] - at[0]).hypot(q[1] - at[1]);
            if off < best.0 {
                let yaw = d[0].atan2(-d[1]).to_degrees().rem_euclid(360.0);
                let y = f64::from(w[0][1]) + f64::from(w[1][1] - w[0][1]) * t;
                best = (off, Some(([q[0], y, q[1]], yaw)));
            }
        }
    }
    best.1
}

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    let Some(path) = args.next() else {
        eprintln!("usage: find-plants PKG SPECIES… [--max N] [--near X,Z] [--road M]");
        return ExitCode::from(2);
    };
    let mut wanted: Vec<Species> = Vec::new();
    let mut max = 5usize;
    let mut near: Option<[f64; 2]> = None;
    let mut road: Option<f64> = None;
    while let Some(a) = args.next() {
        if a == "--max" {
            max = args.next().and_then(|n| n.parse().ok()).unwrap_or(max);
            continue;
        }
        if a == "--near" {
            near = args.next().and_then(|v| {
                let (x, z) = v.split_once(',')?;
                Some([x.parse().ok()?, z.parse().ok()?])
            });
            continue;
        }
        if a == "--road" {
            road = args.next().and_then(|v| v.parse().ok());
            continue;
        }
        let name = a.replace('-', " ");
        match Species::ALL
            .iter()
            .find(|s| s.name().eq_ignore_ascii_case(&name))
        {
            Some(s) => wanted.push(*s),
            None => {
                eprintln!("unknown species {a}");
                return ExitCode::from(2);
            }
        }
    }
    let bytes = match std::fs::read(&path) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("{path}: {e}");
            return ExitCode::FAILURE;
        }
    };
    let pkg = match WorldPackage::from_bytes(&bytes) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("{path}: {e}");
            return ExitCode::FAILURE;
        }
    };
    let mut found: BTreeMap<u8, usize> = BTreeMap::new();
    let mut keys: Vec<_> = pkg.tiles.keys().copied().collect();
    let off = |x: f64, z: f64| near.map_or(0.0, |[nx, nz]| (x - nx).hypot(z - nz));
    let side = f64::from(pkg.tile_size_m);
    keys.sort_by(|a, b| {
        let d = |k: &ocw_world::TileKey| {
            off((f64::from(k.x) + 0.5) * side, (f64::from(k.z) + 0.5) * side)
        };
        d(a).total_cmp(&d(b))
    });
    for key in keys {
        if wanted
            .iter()
            .all(|s| found.get(&s.code()).copied().unwrap_or(0) >= max)
        {
            break;
        }
        let Some(t) = ocw_render::package::build_tile_meshes(&pkg, key) else {
            continue;
        };
        let mut plants: Vec<_> = (t.plants.chunks.iter())
            .chain(&t.plants.details)
            .flat_map(|ch| ch.near.plants.iter().map(|p| (ch.origin, p)))
            .collect();
        plants.sort_by(|a, b| {
            let d = |(o, p): &([f32; 3], &ocw_render::vegetation::NearPlant)| {
                off(f64::from(o[0] + p.at.base.x), f64::from(o[2] + p.at.base.z))
            };
            d(a).total_cmp(&d(b))
        });
        for (origin, p) in plants {
            if !wanted.contains(&p.sp) {
                continue;
            }
            let n = found.entry(p.sp.code()).or_default();
            if *n >= max {
                continue;
            }
            let b = p.at.base + bevy::math::Vec3::from(origin);
            let mut beside = String::new();
            if let Some(m) = road {
                let at = [f64::from(b.x), f64::from(b.z)];
                let Some((q, yaw)) = nearest_road(&pkg, key, at, m) else {
                    continue;
                };
                beside = format!(" {:.1} {:.1} {:.2} {yaw:.0}", q[0], q[2], q[1]);
            }
            *n += 1;
            println!(
                "{} {:.1} {:.1} {:.2} {:.2}{beside}",
                p.sp.name().replace(' ', "-"),
                b.x,
                b.z,
                b.y,
                p.at.scale
            );
        }
    }
    ExitCode::SUCCESS
}
