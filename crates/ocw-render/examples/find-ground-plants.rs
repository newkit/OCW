//! Finds where a rider's camera sees the most real ground plants along a
//! route (for scenes of spec 4.6.2 *Real plants near the camera*):
//!
//! ```text
//! cargo run --release -p ocw-render --example find-ground-plants -- PKG ROUTE FROM_KM TO_KM [PITCH_DEG DIST_M]
//! ```
//!
//! ROUTE is a route's name in the package or a `.route` file. Every 5 m
//! and for a few turns of `camera.orbit` round the rider it adds up how
//! large each plant stands in the picture (its height over its distance),
//! and prints the best places for each plant: `plant sum number km yaw`.

use std::collections::{BTreeMap, HashMap};
use std::process::ExitCode;
use std::sync::Arc;

use bevy::math::Vec3;
use ocw_render::camera::CameraOrbit;
use ocw_render::ground_detail::{Bit, DetailSource, Params};
use ocw_render::ground_plants::GroundPlant;
use ocw_world::package::WorldPackage;
use ocw_world::{RidePath, RoadNetwork, TileKey, Track};

/// How far a camera sees a plant as a plant (m).
const FAR_M: f32 = 14.0;
/// Nearer than this a plant is out of the picture's bottom (m).
const NEAR_M: f32 = 1.0;
const YAWS: [f32; 8] = [35.0, 60.0, 90.0, 120.0, -35.0, -60.0, -90.0, -120.0];

/// The plants of one tile.
fn plants(pkg: &Arc<WorldPackage>, key: TileKey) -> Vec<Bit> {
    let Some(t) = ocw_render::package::build_tile_meshes(pkg, key) else {
        return Vec::new();
    };
    let src = DetailSource {
        pkg: Arc::downgrade(pkg),
        member: 0,
        tile: t.ground_detail,
    };
    src.tile
        .chunks
        .iter()
        .flat_map(|c| src.bits(pkg, c, &Params::FULL))
        .filter(|b| b.plant.is_some())
        .collect()
}

fn run() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [path, route, from, to, rest @ ..] = args.as_slice() else {
        return Err("usage: find-ground-plants PKG ROUTE FROM_KM TO_KM [PITCH_DEG DIST_M]".into());
    };
    let num = |s: &String| s.parse::<f64>().map_err(|e| format!("{s}: {e}"));
    let (from, to) = (num(from)? * 1000.0, num(to)? * 1000.0);
    let pitch = rest.first().map(num).transpose()?.unwrap_or(8.0) as f32;
    let distance = rest.get(1).map(num).transpose()?.unwrap_or(5.5) as f32;
    let bytes = std::fs::read(path).map_err(|e| format!("{path}: {e}"))?;
    let pkg = WorldPackage::from_bytes(&bytes)?;
    // Where the rider is every 5 m, on the right side of the road, and the
    // way they look.
    let steps = ((to - from) / 5.0).max(0.0) as usize;
    let metres = |i: usize| from + 5.0 * i as f64;
    let place = |t: &dyn Track, d: f64| {
        let q = t.sample(d);
        let p = q.offset_position(1.5);
        let v = Vec3::new(p[0] as f32, p[1] as f32, p[2] as f32);
        let f = Vec3::new(q.direction[0] as f32, 0.0, q.direction[1] as f32);
        (v, f)
    };
    let spots: Vec<(Vec3, Vec3)> = if route.ends_with(".route") {
        let text = std::fs::read_to_string(route).map_err(|e| format!("{route}: {e}"))?;
        let track = ocw_world::RouteFile::parse(&text)?
            .to_route()
            .map_err(|e| format!("{route}: {e:?}"))?;
        (0..=steps).map(|i| place(&track, metres(i))).collect()
    } else {
        let net = Arc::new(RoadNetwork::new(pkg.graph.clone().ok_or("no graph")?));
        let plan = pkg.route(route).ok_or("no such route")?.resolve(&net);
        let plan = Arc::new(plan.map_err(|e| format!("{route}: {e}"))?);
        let mut path = RidePath::on_route(net, plan, 0.0, 0);
        // (The path grows ahead of the rider and is cut behind them.)
        let mut d = 0.0;
        while d < from {
            path.extend(d, &mut |j| j.default);
            d += 5.0;
        }
        (0..=steps)
            .map(|i| {
                path.extend(metres(i), &mut |j| j.default);
                place(&path, metres(i))
            })
            .collect()
    };
    let pkg = Arc::new(pkg);
    let size = f64::from(pkg.tile_size_m);
    let mut tiles: HashMap<TileKey, Vec<Bit>> = HashMap::new();
    let mut best: BTreeMap<&'static str, Vec<(f32, u32, f64, f32)>> = BTreeMap::new();
    for (i, (at, forward)) in spots.into_iter().enumerate() {
        let d = metres(i);
        let mut near: Vec<&Bit> = Vec::new();
        let keys: Vec<TileKey> = [-20.0, 20.0]
            .into_iter()
            .flat_map(|x| [-20.0, 20.0].map(|z| (f64::from(at.x) + x, f64::from(at.z) + z)))
            .map(|(x, z)| TileKey {
                x: (x / size).floor() as i32,
                z: (z / size).floor() as i32,
            })
            .collect();
        for k in &keys {
            tiles.entry(*k).or_insert_with(|| plants(&pkg, *k));
        }
        let mut seen = keys.clone();
        seen.sort_by_key(|k| (k.x, k.z));
        seen.dedup();
        for k in &seen {
            near.extend(tiles[k].iter().filter(|b| b.pos.distance(at) < 22.0));
        }
        for yaw in YAWS {
            let orbit = CameraOrbit {
                yaw: yaw.to_radians().rem_euclid(std::f32::consts::TAU),
                pitch: pitch.to_radians(),
                distance,
            };
            let (eye, target) = orbit.eye_and_target(at, forward);
            let look = (target - eye).normalize_or_zero();
            let mut sums: BTreeMap<&'static str, (f32, u32)> = BTreeMap::new();
            for b in &near {
                let to = b.pos + Vec3::Y * 0.15 - eye;
                let dist = to.length();
                // (The picture is about 80° wide and 50° high.)
                let flat = look.with_y(0.0).normalize_or_zero();
                let side = to.with_y(0.0).normalize_or_zero().dot(flat);
                let down = (to.y / dist).asin() - look.y.asin();
                if !(NEAR_M..FAR_M).contains(&dist)
                    || side < 38f32.to_radians().cos()
                    || down.abs() > 24f32.to_radians()
                {
                    continue;
                }
                let Some(plant) = b.plant else { continue };
                let s = sums.entry(plant.stem()).or_default();
                s.0 += b.size / dist;
                s.1 += 1;
            }
            let all = sums.values().fold((0.0, 0), |a, s| (a.0 + s.0, a.1 + s.1));
            sums.insert("all", all);
            for (k, (sum, n)) in sums {
                best.entry(k).or_default().push((sum, n, d, yaw));
            }
        }
        tiles.retain(|k, _| keys.contains(k));
    }
    for plant in GroundPlant::ALL
        .map(GroundPlant::stem)
        .into_iter()
        .chain(["all"])
    {
        let Some(list) = best.get_mut(plant) else {
            continue;
        };
        list.sort_by(|a, b| b.0.total_cmp(&a.0));
        // Not the same spot over and over.
        let mut kept: Vec<f64> = Vec::new();
        for (sum, n, d, yaw) in list.iter() {
            if kept.len() == 5 {
                break;
            }
            if kept.iter().any(|k| (k - d).abs() < 30.0) {
                continue;
            }
            kept.push(*d);
            println!("{plant} {sum:.2} {n} {:.3} {yaw:.0}", d / 1000.0);
        }
    }
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}
