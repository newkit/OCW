//! Measures the seam between two separately built neighbouring packages
//! (pieces of one region, spec 4.7.3): what a rider would meet where one
//! package's ground hands over to the other's.
//!
//!   cargo run --release -p world-builder --example seam -- A.ocwpkg B.ocwpkg \
//!       lat=49.03:8.1867:8.5633 | lon=8.5633:48.72:49.03
//!
//! `lat=LAT:LON0:LON1` is a border along a line of latitude, `lon=LON:LAT0:
//! LAT1` one along a meridian. Prints, along the border line (every 5 m)
//! and over the shared tiles: the terrain step between the two packages'
//! surfaces, land use and water that disagree, and for the roads crossing
//! the border: boundary vertices, links (same road, same point within 8 m),
//! their gaps and the road height steps at the links.
use std::sync::Arc;

use ocw_world::WorldPackage;
use ocw_world::border::{Placed, match_border};
use ocw_world::landuse::LandClass;
use ocw_world::package::TileKey;

fn load(path: &str) -> WorldPackage {
    let bytes = std::fs::read(path).unwrap_or_else(|e| panic!("{path}: {e}"));
    WorldPackage::from_bytes(&bytes).unwrap_or_else(|e| panic!("{path}: {e}"))
}

struct Stats {
    v: Vec<f64>,
}

impl Stats {
    fn new() -> Self {
        Self { v: Vec::new() }
    }
    fn push(&mut self, x: f64) {
        self.v.push(x.abs());
    }
    fn line(&mut self, what: &str, unit: &str, limits: &[f64]) -> String {
        if self.v.is_empty() {
            return format!("{what}: no samples");
        }
        self.v.sort_by(f64::total_cmp);
        let n = self.v.len();
        let mean = self.v.iter().sum::<f64>() / n as f64;
        let q = |p: f64| self.v[((n - 1) as f64 * p).round() as usize];
        let over: Vec<String> = limits
            .iter()
            .map(|l| {
                let c = self.v.iter().filter(|x| **x > *l).count();
                format!(">{l}{unit}: {c} ({:.1} %)", 100.0 * c as f64 / n as f64)
            })
            .collect();
        format!(
            "{what}: {n} samples, mean {mean:.3}{unit}, median {:.3}{unit}, p95 {:.3}{unit}, max {:.3}{unit}; {}",
            q(0.5),
            q(0.95),
            q(1.0),
            over.join(", ")
        )
    }
}

/// The border line's end points as (lat, lon) for `lat=LAT:LON0:LON1` or
/// `lon=LON:LAT0:LAT1`.
fn border_ends(kind: &str, nums: &[f64]) -> ((f64, f64), (f64, f64)) {
    assert!(nums.len() == 3, "three numbers after the =");
    match kind {
        "lat" => ((nums[0], nums[1]), (nums[0], nums[2])),
        "lon" => ((nums[1], nums[0]), (nums[2], nums[0])),
        _ => panic!("lat=… or lon=…"),
    }
}

/// The distance in metres of a (lat, lon) point from the border line.
fn border_distance_m(kind: &str, line: f64, lat: f64, lon: f64) -> f64 {
    match kind {
        "lat" => (lat - line).abs() * 111_000.0,
        _ => (lon - line).abs() * 111_000.0 * lat.to_radians().cos(),
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    assert!(
        args.len() == 3,
        "usage: seam A.ocwpkg B.ocwpkg lat=LAT:LON0:LON1|lon=LON:LAT0:LAT1"
    );
    let (a, b) = (load(&args[0]), load(&args[1]));
    let (kind, spec) = args[2].split_once('=').expect("lat=… or lon=…");
    let nums: Vec<f64> = spec
        .split(':')
        .map(|s| s.parse().expect("number"))
        .collect();
    let (pa, pb) = (a.projection(), b.projection());
    // The border line as (lat, lon) points every ~5 m.
    let (p0, p1) = border_ends(kind, &nums);
    let len = {
        let (x, y) = (pa.project(p0.0, p0.1), pa.project(p1.0, p1.1));
        ((x[0] - y[0]).powi(2) + (x[1] - y[1]).powi(2)).sqrt()
    };
    let steps = (len / 5.0).ceil() as usize;
    let size = f64::from(a.tile_size_m);
    println!(
        "A: {} ({} tiles), B: {} ({} tiles)",
        args[0],
        a.tiles.len(),
        args[1],
        b.tiles.len()
    );
    println!(
        "border {kind}={spec}: {:.1} km, {steps} samples",
        len / 1000.0
    );

    let mut terrain = Stats::new();
    let mut worst = (0.0f64, (0.0, 0.0), 0.0, 0.0);
    let (mut both, mut class_same, mut class_diff, mut water_diff) =
        (0usize, 0usize, 0usize, 0usize);
    let mut water_level = Stats::new();
    let mut class_pairs: std::collections::BTreeMap<(u8, u8), usize> = Default::default();
    for i in 0..=steps {
        let t = i as f64 / steps as f64;
        let ll = (p0.0 + (p1.0 - p0.0) * t, p0.1 + (p1.1 - p0.1) * t);
        let (xa, xb) = (pa.project(ll.0, ll.1), pb.project(ll.0, ll.1));
        let (Some(ha), Some(hb)) = (
            a.surface_height(xa[0], xa[1]),
            b.surface_height(xb[0], xb[1]),
        ) else {
            continue;
        };
        both += 1;
        terrain.push(ha - hb);
        if (ha - hb).abs() > worst.0 {
            worst = ((ha - hb).abs(), ll, ha, hb);
        }
        if let (Some(la), Some(lb)) = (&a.landuse, &b.landuse) {
            let (ca, cb) = (
                la.class_at(size, xa[0], xa[1]),
                lb.class_at(size, xb[0], xb[1]),
            );
            if let (Some(ca), Some(cb)) = (ca, cb) {
                if ca == cb {
                    class_same += 1;
                } else {
                    class_diff += 1;
                    *class_pairs.entry((ca as u8, cb as u8)).or_default() += 1;
                }
                if (ca == LandClass::Water) != (cb == LandClass::Water) {
                    water_diff += 1;
                }
            }
        }
        let wl = |p: &WorldPackage, x: [f64; 2]| -> Option<f32> {
            let lu = p.landuse.as_ref()?;
            let key = TileKey::containing(x, size);
            let o = key.origin(size);
            let n = p.samples as usize;
            let s = p.spacing_m();
            let (ii, kk) = (
                ((x[0] - o[0]) / s).round() as usize,
                ((x[1] - o[1]) / s).round() as usize,
            );
            lu.tiles
                .get(&key)?
                .water_level((kk.min(n - 1) * n + ii.min(n - 1)) as u32)
        };
        if let (Some(wa), Some(wb)) = (wl(&a, xa), wl(&b, xb)) {
            water_level.push(f64::from(wa - wb));
        }
    }
    println!("border samples with ground in both: {both}");
    println!(
        "{}",
        terrain.line("terrain step at the border", " m", &[0.05, 0.25, 1.0, 3.0])
    );
    println!(
        "  largest at {:.5},{:.5}: A {:.2} m, B {:.2} m",
        worst.1.0, worst.1.1, worst.2, worst.3
    );
    println!(
        "land use at the border: {class_same} cells agree, {class_diff} differ ({:.1} %), water in one only: {water_diff}",
        100.0 * class_diff as f64 / (class_same + class_diff).max(1) as f64
    );
    let mut pairs: Vec<_> = class_pairs.into_iter().collect();
    pairs.sort_by_key(|x| std::cmp::Reverse(x.1));
    for ((ca, cb), c) in pairs.iter().take(6) {
        println!(
            "  A {:?} / B {:?}: {c}",
            LandClass::ALL[*ca as usize],
            LandClass::ALL[*cb as usize]
        );
    }
    println!(
        "{}",
        water_level.line("water level step at the border", " m", &[0.05, 0.5])
    );

    // The shared tiles (one UTM zone: B's tiles are A's shifted by whole km).
    let mut shared = Stats::new();
    let (mut tiles_shared, mut tiles_same) = (0usize, 0usize);
    if a.samples == b.samples {
        for (ka, ta) in &a.tiles {
            let oa = ka.origin(size);
            let ll = pa.unproject([oa[0] + size / 2.0, oa[1] + size / 2.0]);
            let xb = pb.project(ll.0, ll.1);
            let kb = TileKey::containing(xb, size);
            let Some(tb) = b.tiles.get(&kb) else { continue };
            tiles_shared += 1;
            if ta.heights == tb.heights {
                tiles_same += 1;
            }
            for (ha, hb) in ta.heights.iter().zip(&tb.heights) {
                shared.push(f64::from(ha - hb));
            }
        }
    }
    println!("shared tiles: {tiles_shared}, identical terrain in {tiles_same}");
    println!(
        "{}",
        shared.line(
            "terrain difference over the shared tiles",
            " m",
            &[0.05, 0.25, 1.0, 3.0]
        )
    );

    // Roads across the border.
    let (Some(ga), Some(gb)) = (a.graph.clone(), b.graph.clone()) else {
        println!("no road graph");
        return;
    };
    let near = |p: &ocw_world::geo::Projection, g: &Arc<ocw_world::graph::RoadGraph>| -> usize {
        g.boundary_vertices
            .iter()
            .filter(|v| {
                let ll = p.unproject(g.vertices[v.0 as usize]);
                border_distance_m(kind, nums[0], ll.0, ll.1) < 30.0
            })
            .count()
    };
    let (na, nb) = (near(&pa, &ga), near(&pb, &gb));
    let links = match_border(
        Placed {
            graph: &ga,
            projection: pa,
        },
        Placed {
            graph: &gb,
            projection: pb,
        },
    );
    let mut gaps = Stats::new();
    let mut road = Stats::new();
    let mut road_terrain = Stats::new();
    let mut no_height = 0usize;
    for l in &links {
        gaps.push(l.gap_m);
        let xa = ga.vertices[l.here.0 as usize];
        let ll = pa.unproject(xa);
        let xb = pb.project(ll.0, ll.1);
        let (ra, rb) = (a.road_heights(xa[0], xa[1]), b.road_heights(xb[0], xb[1]));
        let best = ra
            .iter()
            .flat_map(|x| rb.iter().map(move |y| (x - y).abs()))
            .min_by(f64::total_cmp);
        match best {
            Some(d) => road.push(d),
            None => no_height += 1,
        }
        if let (Some(ta), Some(tb)) = (
            a.surface_height(xa[0], xa[1]),
            b.surface_height(xb[0], xb[1]),
        ) {
            road_terrain.push(ta - tb);
        }
    }
    println!(
        "roads: boundary vertices within 30 m of the border: A {na}, B {nb}; linked pairs {} (unlinked: A {}, B {})",
        links.len(),
        na.saturating_sub(links.len()),
        nb.saturating_sub(links.len())
    );
    println!(
        "{}",
        gaps.line("link gap (same road, both ends)", " m", &[0.01, 0.5, 2.0])
    );
    println!(
        "{}",
        road.line("road height step at the links", " m", &[0.02, 0.1, 0.5])
    );
    println!("  links without a road height on one side: {no_height}");
    println!(
        "{}",
        road_terrain.line("terrain step under the links", " m", &[0.05, 0.25, 1.0])
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stats_of_known_values() {
        let mut s = Stats::new();
        for x in [-1.0, 0.0, 0.5, 2.0, 4.0] {
            s.push(x);
        }
        let line = s.line("step", " m", &[0.25, 1.0, 3.0]);
        assert!(line.contains("5 samples"), "{line}");
        assert!(line.contains("mean 1.500 m"), "{line}");
        assert!(line.contains("median 1.000 m"), "{line}");
        assert!(line.contains("max 4.000 m"), "{line}");
        assert!(line.contains(">0.25 m: 4 (80.0 %)"), "{line}");
        assert!(line.contains(">1 m: 2 (40.0 %)"), "{line}");
        assert!(line.contains(">3 m: 1 (20.0 %)"), "{line}");
    }

    #[test]
    fn stats_keeps_the_sign_out_and_handles_no_samples() {
        let mut s = Stats::new();
        assert_eq!(s.line("x", " m", &[1.0]), "x: no samples");
        s.push(-2.0);
        assert!(s.line("x", " m", &[1.0]).contains("max 2.000 m"));
    }

    #[test]
    fn border_ends_for_both_kinds() {
        assert_eq!(
            border_ends("lat", &[49.0, 8.0, 8.5]),
            ((49.0, 8.0), (49.0, 8.5))
        );
        assert_eq!(
            border_ends("lon", &[8.5, 48.7, 49.0]),
            ((48.7, 8.5), (49.0, 8.5))
        );
    }

    #[test]
    fn border_distance_along_a_parallel_and_a_meridian() {
        let d = border_distance_m("lat", 49.0, 49.001, 8.2);
        assert!((d - 111.0).abs() < 1e-6, "{d}");
        // A degree of longitude is shorter at 60 N (cos 60 = 0.5).
        let d = border_distance_m("lon", 8.0, 60.0, 8.001);
        assert!((d - 55.5).abs() < 1e-6, "{d}");
        assert_eq!(border_distance_m("lon", 8.0, 50.0, 8.0), 0.0);
    }
}
