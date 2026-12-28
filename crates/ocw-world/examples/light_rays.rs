//! How many rays a second the light's geometry takes, on one core:
//! `cargo run --release -p ocw-world --example light_rays -- PLACE.map …`
//! (maps: `tests/fixtures/light/`, or from `world-builder light-places`).
//! For wasm: build it for `wasm32-wasip1` and run it with a WASI host.
//!
//! The rays are the light grid's: from points 2 m apart around the map's
//! middle, up to 30 m over the ground, evenly in all directions; what they
//! hit sends a second ray to the sun.

use std::time::{Duration, Instant};

use glam::Vec3;
use ocw_world::light::trace::Rng;
use ocw_world::light::{Crowns, LightMap};

const BATCH: usize = 1 << 14;

fn main() {
    println!(
        "{:22} {:>9} {:>9} {:>9} {:>6} {:>6}",
        "map", "grid M/s", "sun M/s", "both M/s", "hits", "m"
    );
    for path in std::env::args().skip(1) {
        let name = path.rsplit('/').next().unwrap_or(&path).to_owned();
        let m = match std::fs::read(&path)
            .map_err(|e| e.to_string())
            .and_then(|b| LightMap::unpack(&b))
        {
            Ok(m) => m,
            Err(e) => {
                eprintln!("{path}: {e}");
                std::process::exit(1);
            }
        };
        let mid = m.middle();
        let mut rng = Rng::new(1);
        let mut rays = Vec::with_capacity(BATCH);
        while rays.len() < BATCH {
            let at = |v: f32| ((v - 0.5) * 48.0).floor() * 2.0;
            let (x, z) = (mid.x + at(rng.unit()), mid.z + at(rng.unit()));
            let Some(g) = m.ground(x, z) else { continue };
            let o = Vec3::new(x, g + 0.5 + 2.0 * (rng.unit() * 15.0).floor(), z);
            if m.inside(o) {
                continue;
            }
            // A probe sends its rays together.
            for _ in 0..64 {
                let y = 1.0 - 2.0 * rng.unit();
                let (s, c) = (rng.unit() * std::f32::consts::TAU).sin_cos();
                let r = (1.0 - y * y).sqrt();
                rays.push((o, Vec3::new(r * c, y, r * s)));
            }
        }
        let sun = Vec3::new(0.5, 0.7, 0.4).normalize();
        let mut hits = Vec::new();
        let mut way = 0.0;
        for &(o, d) in &rays {
            if let Some(h) = m.trace(o, d, 4000.0, Crowns::Thin).hit {
                hits.push(o + d * h.t + h.normal * 0.01);
                way += h.t;
            }
        }
        let mut sink = 0.0;
        // Millions a second over at least a second.
        let mut rate = |n: usize, f: &dyn Fn() -> f32| {
            sink += f();
            let t = Instant::now();
            let mut done = 0;
            while t.elapsed() < Duration::from_secs(1) {
                sink += f();
                done += n;
            }
            done as f64 / t.elapsed().as_secs_f64() / 1e6
        };
        let first = || {
            rays.iter()
                .map(|&(o, d)| m.trace(o, d, 4000.0, Crowns::Thin).through)
                .sum()
        };
        let second = || hits.iter().map(|&p| m.light_through(p, sun, 4000.0)).sum();
        let a = rate(rays.len(), &first);
        let b = rate(hits.len().max(1), &second);
        let both = rays.len() as f64 / (rays.len() as f64 / a + hits.len() as f64 / b);
        println!(
            "{name:22} {a:9.2} {b:9.2} {both:9.2} {:5.0}% {:6.1}{}",
            100.0 * hits.len() as f64 / rays.len() as f64,
            way / hits.len().max(1) as f32,
            if sink.is_nan() { "!" } else { "" }
        );
    }
}
