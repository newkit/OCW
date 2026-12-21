//! `world-builder parked-check`: how the parked cars of a world stand
//! (spec 14 Phase 18, 18B *Parked cars stand on the ground*). Every spot
//! of the world is placed as the game does (`ocw_sim::traffic::parked`)
//! and its tyres are held against what is drawn under them: the road
//! meshes of the tiles (strips, junction surfaces, places, verges) and the
//! terrain. Prints the cars as they were before they were set on the
//! ground (level on the road's height, tilted as a moving vehicle) and as
//! they are, how many moved or are left out and why, and the worst cases
//! with their coordinates. Fails when a car's tyre is off the ground.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use ocw_render::junction_mesh::PackageJunctions;
use ocw_render::road_rules::{Near, TileRoads, tile_roads};
use ocw_render::traffic::{BodyTilt, body_tilt, stand_tilt, tilted_root};
use ocw_sim::traffic::parked::{CELL_M, ParkedCar, ParkedCars};
use ocw_sim::traffic::stand::{Refusal, Wheels};
use ocw_world::package::TileKey;
use ocw_world::{RoadNetwork, WorldPackage};

/// A tyre farther than this from the drawn ground hangs or sinks (m).
const GAP_M: f64 = 0.02;

/// One car measured: its worst gap (m; + in the air, − in the ground).
#[derive(Clone, Copy)]
struct Measured {
    car: ParkedCar,
    high: f64,
    low: f64,
}

#[derive(Default)]
struct Tally {
    before: Vec<Measured>,
    after: Vec<Measured>,
    shifted: Vec<f64>,
    dropped: BTreeMap<Refusal, usize>,
    place_ms: Vec<f64>,
}

/// What is drawn under the tyres.
struct Drawn<'a> {
    pkg: &'a WorldPackage,
    near: Near<'a>,
}

impl Drawn<'_> {
    /// The highest drawn surface at (x, z) up to 0.6 m above `y`.
    fn under(&self, p: [f64; 2], y: f64) -> Option<f64> {
        let mut top = self.pkg.surface_height(p[0], p[1]);
        self.near
            .each_at([p[0] as f32, p[1] as f32].into(), |_, h| {
                let h = f64::from(h);
                if h < y + 0.6 && top.is_none_or(|t| h > t) {
                    top = Some(h);
                }
            });
        top
    }

    fn measure(&self, car: &ParkedCar, stands: bool) -> Option<Measured> {
        let w = Wheels::of(car.class, car.look);
        let (base, track, back) = (w.half_base as f32, w.half_track as f32, w.back as f32);
        // The model's frame about the middle of its body: the front at −z.
        let tilt: BodyTilt = if stands {
            stand_tilt(car.pos, car.stand, -back)
        } else {
            body_tilt(
                car.pos,
                car.heading,
                base - back,
                -base - back,
                track,
                &|x, z| self.pkg.surface_height(x, z),
            )
        };
        let yaw = (-car.heading[0]).atan2(-car.heading[1]) as f32;
        let root = tilted_root([0.0, car.pos[1], 0.0], yaw, 0.0, back, 0.0, tilt);
        let (mut high, mut low) = (f64::NEG_INFINITY, f64::INFINITY);
        for z in [back - base, back + base] {
            for x in [-track, track] {
                let mut gap = f64::INFINITY;
                for t in [-0.11, 0.0, 0.11] {
                    let q = root.transform_point([x + t, 0.0, z].into());
                    let y = f64::from(q.y);
                    let p = [car.pos[0] + f64::from(q.x), car.pos[2] + f64::from(q.z)];
                    gap = gap.min(y - self.under(p, y)?);
                }
                high = high.max(gap);
                low = low.min(gap);
            }
        }
        Some(Measured {
            car: *car,
            high,
            low,
        })
    }
}

/// The cars that touch an earlier one left out, as the placement does.
fn apart(cars: Vec<ParkedCar>) -> Vec<ParkedCar> {
    let mut kept: Vec<ParkedCar> = Vec::new();
    for c in cars {
        let clash = kept.iter().any(|k| {
            (k.pos[0] - c.pos[0]).hypot(k.pos[2] - c.pos[2]) < 6.0
                && (c.corners().iter().any(|p| k.touches(*p, 0.1))
                    || k.corners().iter().any(|p| c.touches(*p, 0.1)))
        });
        if !clash {
            kept.push(c);
        }
    }
    kept
}

fn network(pkg: &WorldPackage) -> Result<RoadNetwork, String> {
    let graph = pkg.graph.clone().ok_or("no road graph")?;
    Ok(RoadNetwork::new(graph)
        .with_package_junctions(pkg)
        .with_obstacles(ocw_world::obstacles::WorldObstacles::from_package(pkg).map(Arc::new))
        .with_ground(Some(Arc::new(ocw_world::ground::GroundMap::from_package(
            pkg,
        ))))
        .with_traffic_of(pkg))
}

/// The measurements of tiles `keys`.
fn tiles(
    pkg: &WorldPackage,
    pj: Option<&PackageJunctions>,
    parked: &ParkedCars,
    keys: &[TileKey],
) -> Tally {
    let mut t = Tally::default();
    let mut roads: BTreeMap<TileKey, TileRoads> = BTreeMap::new();
    let per = (f64::from(pkg.tile_size_m) / CELL_M).round() as i32;
    for key in keys {
        let cells: Vec<_> = (0..per)
            .flat_map(|x| (0..per).map(move |z| (key.x * per + x, key.z * per + z)))
            .collect();
        let t0 = std::time::Instant::now();
        let spots: Vec<_> = cells.iter().map(|c| parked.survey(*c)).collect();
        if std::env::var_os("PC_DEBUG").is_some() {
            let first = t0.elapsed();
            let t1 = std::time::Instant::now();
            for c in &cells {
                parked.survey(*c);
            }
            let n: usize = spots.iter().map(Vec::len).sum();
            if first.as_millis() > 200 {
                println!(
                    "DBG tile {key:?} spots {n} first {first:?} again {:?}",
                    t1.elapsed()
                );
            }
        }
        t.place_ms
            .push(t0.elapsed().as_secs_f64() * 1000.0 / cells.len() as f64);
        if spots.iter().all(Vec::is_empty) {
            continue;
        }
        let around: Vec<TileKey> = (-1..=1)
            .flat_map(|dx| {
                (-1..=1).map(move |dz| TileKey {
                    x: key.x + dx,
                    z: key.z + dz,
                })
            })
            .collect();
        roads.retain(|k, _| around.contains(k));
        for k in &around {
            roads.entry(*k).or_insert_with(|| tile_roads(pkg, pj, *k));
        }
        let drawn = Drawn {
            pkg,
            near: Near(roads.values().map(|r| &r.index).collect()),
        };
        for (cell, spots) in cells.iter().zip(spots) {
            let meant = apart(spots.iter().map(|s| s.meant).collect());
            t.before
                .extend(meant.iter().filter_map(|c| drawn.measure(c, false)));
            for s in &spots {
                match s.stands {
                    Ok((_, by)) if by > 0.0 => t.shifted.push(by),
                    Ok(_) => {}
                    Err(why) => *t.dropped.entry(why).or_default() += 1,
                }
            }
            if std::env::var_os("PC_DEBUG").is_some() {
                for c in parked.cell(*cell).iter() {
                    let Some(m) = drawn.measure(c, true) else {
                        continue;
                    };
                    if m.high < 0.03 && m.low > -0.03 {
                        continue;
                    }
                    let w = Wheels::of(c.class, c.look);
                    let site = ocw_sim::traffic::stand::Site::new(
                        parked.network(),
                        &mut Default::default(),
                        [c.pos[0], c.pos[2]],
                        4.0,
                        0.0,
                    );
                    let mut l = format!(
                        "DBG {:.1},{:.1} e{:?} hi {:.2} lo {:.2}:",
                        c.pos[0], c.pos[2], c.edge, m.high, m.low
                    );
                    for f in [1.0, -1.0] {
                        for s in [1.0, -1.0] {
                            let (a, b) = (f * w.half_base - w.back, s * w.half_track);
                            let p = [
                                c.pos[0] + c.heading[0] * a - c.heading[1] * b,
                                c.pos[2] + c.heading[1] * a + c.heading[0] * b,
                            ];
                            let y = c.pos[1] + c.stand.along * a + c.stand.across * b + 0.02;
                            let g = pkg.surface_height(p[0], p[1]).unwrap_or(0.0);
                            let mut best = (g, "terrain".to_string());
                            drawn
                                .near
                                .each_at([p[0] as f32, p[1] as f32].into(), |t, h| {
                                    let h = f64::from(h);
                                    if h < y + 0.6 && h > best.0 {
                                        best = (h, format!("{:?}/k{}", t.who, t.kind));
                                    }
                                });
                            let _ = std::fmt::Write::write_fmt(
                                &mut l,
                                format_args!(
                                    " [y0 pred {:+.2} drawn {:+.2} terr {:+.2} {}]",
                                    site.height(p).unwrap_or(f64::NAN) - y,
                                    best.0 - y,
                                    g - y,
                                    best.1
                                ),
                            );
                        }
                    }
                    println!("{l}");
                }
            }
            t.after.extend(
                parked
                    .cell(*cell)
                    .iter()
                    .filter_map(|c| drawn.measure(c, true)),
            );
        }
    }
    t
}

fn line(name: &str, cars: &[Measured]) {
    let hang = cars.iter().filter(|m| m.high > GAP_M).count();
    let sink = cars.iter().filter(|m| m.low < -GAP_M).count();
    let worst = cars.iter().map(|m| m.high).fold(0.0, f64::max);
    let deep = cars.iter().map(|m| m.low).fold(0.0, f64::min);
    println!(
        "{name}: {} parked cars; {hang} ({:.1} %) with a tyre more than {:.0} cm in the air, worst {:.2} m; {sink} with one in the ground, worst {:.2} m",
        cars.len(),
        100.0 * hang as f64 / cars.len().max(1) as f64,
        GAP_M * 100.0,
        worst,
        -deep,
    );
}

pub fn run(world: &Path, list: usize, report_only: bool, threads: usize) {
    if let Err(e) = check(world, list, report_only, threads) {
        eprintln!("{e}");
        std::process::exit(1);
    }
}

fn check(world: &Path, list: usize, report_only: bool, threads: usize) -> Result<(), String> {
    let pkg = crate::lod_cmd::read_world(world)?;
    let net = Arc::new(network(&pkg)?);
    let Some(parked) = ParkedCars::new(net) else {
        println!("no traffic data (TRFC): no parked cars");
        return Ok(());
    };
    let pj = PackageJunctions::new(&pkg);
    let keys: Vec<TileKey> = pkg.tiles.keys().copied().collect();
    let chunks: Vec<&[TileKey]> = keys.chunks(16).collect();
    let next = AtomicUsize::new(0);
    let threads = std::thread::available_parallelism()
        .map_or(4, |n| n.get())
        .min(16)
        .min(threads);
    let parts: Vec<Tally> = std::thread::scope(|s| {
        let run = || {
            let mut out = Vec::new();
            while let Some(c) = chunks.get(next.fetch_add(1, Ordering::Relaxed)) {
                out.push(tiles(&pkg, pj.as_ref(), &parked, c));
            }
            out
        };
        let hs: Vec<_> = (0..threads).map(|_| s.spawn(run)).collect();
        hs.into_iter()
            .flat_map(|h| h.join().expect("measured"))
            .collect()
    });
    let mut all = Tally::default();
    for p in parts {
        all.before.extend(p.before);
        all.after.extend(p.after);
        all.shifted.extend(p.shifted);
        all.place_ms.extend(p.place_ms);
        for (k, n) in p.dropped {
            *all.dropped.entry(k).or_default() += n;
        }
    }
    println!("{} ({} tiles)", pkg.name, keys.len());
    line("before", &all.before);
    line("after", &all.after);
    println!(
        "moved towards the road: {} (at most {:.1} m); left out: {} {:?}",
        all.shifted.len(),
        all.shifted.iter().copied().fold(0.0, f64::max),
        all.dropped.values().sum::<usize>(),
        all.dropped
    );
    all.place_ms.sort_by(f64::total_cmp);
    if let Some(max) = all.place_ms.last() {
        println!(
            "placing a cell: {:.2} ms at the median, {:.2} ms at the 99th percentile, {max:.2} ms at most (tiles' means)",
            all.place_ms[all.place_ms.len() / 2],
            all.place_ms[all.place_ms.len() * 99 / 100],
        );
    }
    let proj = pkg.projection();
    for (name, cars) in [("before", &mut all.before), ("after", &mut all.after)] {
        cars.sort_by(|a, b| b.high.total_cmp(&a.high));
        for m in cars.iter().filter(|m| m.high > GAP_M).take(list) {
            let (lat, lon) = proj.unproject([m.car.pos[0], m.car.pos[2]]);
            println!(
                "  {name} {:.2} m: {lat:.6},{lon:.6} (x {:.1}, z {:.1}, y {:.2}) {:?} edge {:?} lateral {:.2}",
                m.high,
                m.car.pos[0],
                m.car.pos[2],
                m.car.pos[1],
                m.car.class,
                m.car.edge,
                m.car.lateral
            );
        }
    }
    let bad = all
        .after
        .iter()
        .filter(|m| m.high > GAP_M || m.low < -GAP_M)
        .count();
    if bad > 0 && !report_only {
        return Err(format!(
            "{bad} parked cars do not stand on the drawn ground"
        ));
    }
    Ok(())
}
