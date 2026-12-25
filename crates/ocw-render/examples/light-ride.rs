//! What the drawn light grid (spec 4.6.6) does on a ride through a world
//! package, without a window: how soon it is shown, what waits to be
//! measured, what is sent to the graphics card and how far the light the
//! rider sees is off from a grid with all the time in the world.
//!
//! ```text
//! cargo run --release -p ocw-render --example light-ride -- PKG ROUTE KM [KEY=VALUE …]
//! ```
//!
//! ROUTE is a route's name in the package or a `.route` file. Keys: `speed`
//! (m/s, 10), `seconds` (60), `fps` (60), `share` (of a core in percent, 35),
//! `looks` (how many comparisons, 4), `wobble` (percent the sun's strength
//! goes up and down in 10 s, 0), `speedup` (of the clock, 1), `browser` (1:
//! the browser's smaller grid, 0).

use std::process::ExitCode;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bevy::math::Vec3;
use ocw_render::light_grid::engine::{Budget, Engine, Order, Size};
use ocw_world::light::trace::Lighting;
use ocw_world::light::{Crowns, HitKind, KeyLight, LightGrid, LightLook, Sky};
use ocw_world::looks::colour::lum;
use ocw_world::package::WorldPackage;
use ocw_world::{RidePath, RoadNetwork, Track};

/// The distances the comparison tells apart (m).
const RINGS: [f32; 4] = [20.0, 60.0, 250.0, 800.0];

struct Args {
    speed: f64,
    seconds: f64,
    fps: f64,
    share: f64,
    looks: usize,
    wobble: f32,
    speedup: f64,
    size: Size,
}

fn light(a: &Args, t: f64) -> Lighting {
    // The sun of a June morning: 15 degrees an hour.
    let az = 120.0 + t * a.speedup / 240.0;
    let mut key = KeyLight::new(az, 48.0, 2_800.0, [1.0, 0.96, 0.9]);
    let k = 1.0 + a.wobble / 100.0 * (t as f32 * 0.63).sin();
    key.white = key.white.map(|v| v * k);
    Lighting {
        key: Some(key),
        sky: Sky::clear([170.0, 200.0, 250.0], key.dir),
        weather: Default::default(),
        base: [0.0; 3],
    }
}

/// Where the rider's head is, and where they look.
type Spot = ([f64; 3], [f64; 2]);

fn places(
    pkg: &Arc<WorldPackage>,
    route: &str,
    from: f64,
    n: usize,
    step: f64,
) -> Result<Vec<Spot>, String> {
    let place = |t: &dyn Track, d: f64| {
        let q = t.sample(d);
        let p = q.offset_position(1.5);
        ([p[0], p[1] + 1.2, p[2]], q.direction)
    };
    if route.ends_with(".route") {
        let text = std::fs::read_to_string(route).map_err(|e| format!("{route}: {e}"))?;
        let track = ocw_world::RouteFile::parse(&text)?
            .to_route()
            .map_err(|e| format!("{e:?}"))?;
        return Ok((0..n)
            .map(|i| place(&track, from + step * i as f64))
            .collect());
    }
    let net = Arc::new(RoadNetwork::new(pkg.graph.clone().ok_or("no graph")?));
    let Some(r) = pkg.route(route) else {
        let names: Vec<_> = pkg.routes.iter().map(|r| r.name.as_str()).collect();
        return Err(format!("no such route; {}", names.join(", ")));
    };
    let plan = Arc::new(r.resolve(&net).map_err(|e| format!("{route}: {e}"))?);
    let mut path = RidePath::on_route(net, plan, 0.0, 0);
    let mut d = 0.0;
    while d < from {
        path.extend(d, &mut |j| j.default);
        d += 5.0;
    }
    Ok((0..n)
        .map(|i| {
            let d = from + step * i as f64;
            path.extend(d, &mut |j| j.default);
            place(&path, d)
        })
        .collect())
}

/// What a camera behind the rider sees: root mean square of how far the
/// light is off, as a share of the sky's light, by distance, and how many
/// spots.
fn off(e: &Engine, best: &LightGrid, at: Vec3, ahead: [f64; 2]) -> [(f32, usize); 4] {
    let mut sum = [(0.0f32, 0usize); 4];
    let f = Vec3::new(ahead[0] as f32, 0.0, ahead[1] as f32).normalize_or(Vec3::X);
    let side = Vec3::new(-f.z, 0.0, f.x);
    let eye = at + Vec3::Y * 1.0;
    let flat = 200.0;
    for i in 0..3000 {
        let u = (i as f32 * 0.618_034).fract() * 2.0 - 1.0;
        let v = (i as f32 * 0.754_877_7).fract() * 2.0 - 1.0;
        let d = (f + side * u * 0.9 + Vec3::Y * (v * 0.5 - 0.1)).normalize();
        let Some(h) = e.map().trace(eye, d, 900.0, Crowns::Stop(0.7)).hit else {
            continue;
        };
        let Some(ring) = RINGS.iter().position(|r| h.t < *r) else {
            continue;
        };
        let p = eye + d * h.t;
        // Leaves are lit from above.
        let (n, lift) = match h.kind {
            HitKind::Crown => (Vec3::Y, 0.0),
            _ => (h.normal, e.grid().spec().lift),
        };
        let (a, b) = (e.grid().shade(p, n, lift), best.shade(p, n, lift));
        let w = a.weight.min(b.weight);
        sum[ring].0 += ((lum(a.rgb) - lum(b.rgb)) * w / flat).powi(2);
        sum[ring].1 += 1;
    }
    sum.map(|(s, n)| ((s / n.max(1) as f32).sqrt() * 100.0, n))
}

fn run() -> Result<(), String> {
    let list: Vec<String> = std::env::args().skip(1).collect();
    let [path, route, km, rest @ ..] = list.as_slice() else {
        return Err("light-ride PKG ROUTE KM [KEY=VALUE …]".into());
    };
    let mut a = Args {
        speed: 10.0,
        seconds: 60.0,
        fps: 60.0,
        share: 35.0,
        looks: 4,
        wobble: 0.0,
        speedup: 1.0,
        size: Size::DESKTOP,
    };
    for v in rest {
        let (k, v) = v.split_once('=').ok_or(format!("{v}?"))?;
        let n: f64 = v.parse().map_err(|_| format!("{v}?"))?;
        match k {
            "speed" => a.speed = n,
            "seconds" => a.seconds = n,
            "fps" => a.fps = n,
            "share" => a.share = n,
            "looks" => a.looks = n as usize,
            "wobble" => a.wobble = n as f32,
            "speedup" => a.speedup = n,
            "browser" => {
                if n > 0.0 {
                    a.size = Size::BROWSER;
                }
            }
            _ => return Err(format!("{k}?")),
        }
    }
    let from = km.parse::<f64>().map_err(|e| e.to_string())? * 1000.0;
    let pkg = Arc::new(WorldPackage::from_bytes(
        &std::fs::read(path).map_err(|e| e.to_string())?,
    )?);
    let frames = (a.seconds * a.fps) as usize;
    let dt = 1.0 / a.fps;
    // (Nothing falls behind while standing.)
    let at = places(&pkg, route, from, frames + 1, a.speed * dt)?;
    let mut e = Engine::new(a.size);
    let order = |at: [f64; 3], t: f64, dt: f64, ms: f64| Order {
        pkg: pkg.clone(),
        look: Arc::new(LightLook::default()),
        look_version: 0,
        scene: 1,
        at,
        light: light(&a, t),
        dt: dt as f32,
        budget: Budget::Time(Duration::from_secs_f64(ms / 1000.0)),
    };
    // The start, standing: as the app does it, a step of 12 ms a frame.
    let t0 = Instant::now();
    let (mut open, mut over, mut probes) = (None, None, 0);
    let shown = loop {
        let s = e.step(&order(at[0].0, 0.0, dt, 12.0));
        probes += s.stats.probes;
        if s.stats.probes > 0 && open.is_none() {
            open = Some(t0.elapsed().as_secs_f64());
        }
        if s.mix > 0.0 && over.is_none() {
            over = Some(t0.elapsed().as_secs_f64());
        }
        if s.ready {
            break over.unwrap_or(0.0);
        }
        if t0.elapsed().as_secs() > 120 {
            return Err("never shown".into());
        }
    };
    println!(
        "start: geometry {:.2} s, shown after {shown:.2} s of work, all bounces near the rider after {:.2} s, {probes} probes",
        open.unwrap_or(0.0),
        t0.elapsed().as_secs_f64()
    );
    let (mut sent, mut boxes, mut most, mut work) = (0usize, 0usize, 0usize, 0.0f64);
    let mut n = 0usize;
    let second = a.fps as usize;
    for (i, (p, dir)) in at.iter().enumerate().skip(1) {
        let t = i as f64 * dt;
        let began = Instant::now();
        let s = e.step(&order(*p, t, dt, a.share * 10.0 * dt));
        work += began.elapsed().as_secs_f64();
        let bytes: usize = s.patches.iter().map(|p| p.texels.len() * 4).sum();
        sent += bytes;
        boxes += s.patches.len();
        most = most.max(bytes);
        n += s.stats.probes;
        if i % (5 * second) == 0 {
            println!(
                "{t:5.0} s: {:?} waiting {:?}, {:.0} probes/s, {:.1} % of a core, sent {:.1} MB/s in {:.0} boxes a frame, most {:.2} MB",
                s.stats.waiting,
                e.grid().waiting_for(),
                n as f64 / 5.0,
                work / 5.0 * 100.0,
                sent as f64 / 5.0 / 1e6,
                boxes as f64 / (5 * second) as f64,
                most as f64 / 1e6
            );
            (sent, boxes, most, work, n) = (0, 0, 0, 0.0, 0);
        }
        if a.looks > 0 && i % (frames / a.looks) == 0 {
            let l = light(&a, t);
            let q = e.map().local(*p);
            let mut best = LightGrid::new(a.size.grid);
            while best.work(e.map(), &l, q, 1 << 14).probes > 0 {}
            best.blend(&l, 0.1, usize::MAX);
            let o = off(&e, &best, q, *dir);
            let text: Vec<_> = o
                .iter()
                .zip(RINGS)
                .map(|((v, n), r)| format!("< {r} m {v:.1} % ({n})"))
                .collect();
            println!(
                "{t:5.0} s: light seen off by (rms, of the sky's) {}",
                text.join(", ")
            );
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
