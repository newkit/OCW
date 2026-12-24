//! The light grid against the exact light of the test places, and what it
//! costs:
//!
//! ```text
//! cargo run --release -p ocw-world --example light_grid -- accuracy FOLDER [browser] [KEY=VALUE …]
//! cargo run --release -p ocw-world --example light_grid -- ride FOLDER PLACE MAP [browser] [KEY=VALUE …]
//! cargo run --release -p ocw-world --example light_grid -- dump FOLDER OUT
//! cargo run --release -p ocw-world --example light_grid -- diff OUT OUT2
//! ```
//!
//! FOLDER: `crates/ocw-world/tests/fixtures/light` (the table), MAP: a map to
//! ride through (`world-builder light-places --wide`), lit as PLACE. For wasm:
//! build for `wasm32-wasip1` and run with `light.mjs`.

use std::time::Instant;

use glam::Vec3;
use ocw_world::light::map::Reach;
use ocw_world::light::places::{Place, read};
use ocw_world::light::texels::unpack;
use ocw_world::light::trace::{SIX, SIX_NAMES, Sky, Tracer};
use ocw_world::light::{GridSpec, LightGrid, LightMap};
use ocw_world::looks::colour::lum;

struct Args {
    spec: GridSpec,
    browser: bool,
    only: String,
    all: bool,
    /// Under a clear sky (brighter at the horizon and round the sun) instead
    /// of the table's even one; the exact light is traced for it.
    clear: bool,
    phases: u32,
    speed: f32,
    /// Probes a frame (60 a second); 0: as many as there are.
    probes: usize,
    /// Milliseconds a frame instead; 0: no limit.
    ms: f64,
}

fn args(list: &[String]) -> Args {
    let mut a = Args {
        spec: GridSpec::DESKTOP,
        browser: false,
        only: String::new(),
        all: false,
        clear: false,
        phases: 4,
        speed: 10.0,
        probes: 0,
        ms: 0.0,
    };
    if list.iter().any(|v| v == "browser") {
        a.spec = GridSpec::BROWSER;
        a.browser = true;
    }
    for v in list {
        let (k, v) = v.split_once('=').unwrap_or((v, ""));
        let n = || v.parse::<f32>().expect("a number");
        match k {
            "browser" => {}
            "all" => a.all = true,
            "clear" => a.clear = true,
            "only" => a.only = v.into(),
            "full" => a.spec.full = n() as u32,
            "first" => a.spec.first = n() as u32,
            "rounds" => a.spec.rounds = n() as u8,
            "lift" => a.spec.lift = n(),
            "phases" => a.phases = n() as u32,
            "speed" => a.speed = n(),
            "ms" => a.ms = v.parse().expect("milliseconds"),
            "probes" => a.probes = n() as usize,
            _ => panic!("{k}?"),
        }
    }
    a
}

fn table(folder: &str) -> Vec<Place> {
    let text = std::fs::read_to_string(format!("{folder}/reference.csv")).expect("the table");
    read(&text).expect("the table")
}

fn load(path: &str) -> LightMap {
    LightMap::unpack(&std::fs::read(path).expect(path)).expect(path)
}

/// The table's surfaces read off settled grids, their probes at `phases`
/// different places against the map.
fn accuracy(folder: &str, a: &Args) {
    let places: Vec<Place> = table(folder)
        .into_iter()
        .filter(|p| p.name.contains(&a.only))
        .collect();
    // One thread per place, where there are threads.
    let done: Vec<(String, [f32; 3])> = if cfg!(target_family = "wasm") {
        places.iter().map(|p| compare(folder, p, a)).collect()
    } else {
        std::thread::scope(|s| {
            let work: Vec<_> = places
                .iter()
                .map(|p| s.spawn(move || compare(folder, p, a)))
                .collect();
            work.into_iter().map(|w| w.join().expect("place")).collect()
        })
    };
    let mut all = [0.0f32; 3];
    for (text, sums) in done {
        print!("{text}");
        all = std::array::from_fn(|i| all[i] + sums[i]);
    }
    println!(
        "{} of {} outside the limits, rms {:.2} of the limit",
        all[1],
        all[0],
        (all[2] / all[0].max(1.0)).sqrt()
    );
}

/// One place: the text, and how many surfaces, how many of them outside the
/// limit, the sum of the squares of their share of the limit.
fn compare(folder: &str, p: &Place, a: &Args) -> (String, [f32; 3]) {
    use std::fmt::Write;
    let mut text = String::new();
    let mut sums = [0.0f32; 3];
    let m = load(&format!("{folder}/{}.map", p.map));
    let mut p = p.clone();
    if a.clear
        && let Some(k) = p.light.key
    {
        p.light.sky = Sky::clear(p.light.sky.mean(), k.dir);
        let tracer = Tracer::new(&m, p.light);
        for (i, r) in p.rows.iter_mut().enumerate() {
            r.rgb = tracer.on(r.at, r.normal, 16384, 40 + i as u64).rgb;
        }
    }
    let p = &p;
    let mut rows: Vec<Vec<f32>> = vec![Vec::new(); p.rows.len()];
    let (t, mut probes, mut rays) = (Instant::now(), 0, 0);
    for ph in 0..a.phases {
        let f = |step: f32| (ph as f32 * step + 0.1).fract();
        let mut g = LightGrid::shifted(a.spec, Vec3::new(f(0.381), f(0.25), f(0.618)));
        loop {
            let w = g.work(&m, &p.light, p.rows[0].at, 1 << 14);
            probes += w.probes;
            rays += w.rays;
            if w.probes == 0 {
                break;
            }
        }
        g.blend(&p.light, 0.1, usize::MAX);
        if a.probes > 0 {
            // The probes themselves against the path tracer.
            let tracer = Tracer::new(&m, p.light);
            let flat = p.rows[0].flat;
            let (mut n, mut mean, mut square) = (0.0f32, 0.0f32, 0.0f32);
            for (i, (at, six)) in g
                .near(0, p.rows[0].at, 2, &m, &p.light)
                .into_iter()
                .enumerate()
            {
                for (want, got) in tracer
                    .six(at, a.probes as u32, i as u64 * 7)
                    .iter()
                    .zip(six)
                {
                    let off = (lum(got) - want.value()) / flat;
                    n += 1.0;
                    mean += off;
                    square += off * off;
                }
            }
            let _ = writeln!(
                text,
                "   {:14} probes nearby: {:+.2} % of today in the mean, rms {:.2} %",
                p.name,
                mean / n * 100.0,
                (square / n).sqrt() * 100.0
            );
        }
        for (r, out) in p.rows.iter().zip(&mut rows) {
            let free = SIX_NAMES.contains(&r.surface.as_str());
            let lift = if free { 0.0 } else { a.spec.lift };
            out.push(lum(g.shade(r.at, r.normal, lift).rgb));
        }
    }
    let _ = writeln!(
        text,
        "{:14} {:7} probes {:9} rays {:.2} s",
        p.name,
        probes / a.phases as usize,
        rays / a.phases as usize,
        t.elapsed().as_secs_f32() / a.phases as f32
    );
    for (r, got) in p.rows.iter().zip(&rows) {
        let want = lum(r.rgb);
        let share = want / r.flat;
        let (by, limit) = if share > 0.3 {
            (want, 0.1)
        } else {
            (r.flat, 0.03)
        };
        let off: Vec<f32> = got.iter().map(|g| (g - want) / by).collect();
        let worst = off.iter().fold(0.0f32, |a, b| a.max(b.abs()));
        sums[0] += off.len() as f32;
        sums[1] += off.iter().filter(|o| o.abs() > limit).count() as f32;
        sums[2] += off.iter().map(|o| (o / limit).powi(2)).sum::<f32>();
        if a.all || worst > limit {
            let list: Vec<_> = off.iter().map(|o| format!("{:+5.1}", o * 100.0)).collect();
            let _ = writeln!(
                text,
                "   {:8} {share:5.3} of today: {} %{}",
                r.surface,
                list.join(" "),
                if worst > limit { " <<" } else { "" }
            );
        }
    }
    (text, sums)
}

/// The grid of the platform comparison.
const DUMP: GridSpec = GridSpec {
    probes: [20, 10, 20],
    below: 3,
    ..GridSpec::BROWSER
};

/// Rides 20 m to each place under a clear sky and writes what the grid shows then, all its
/// texels, to `out`: the same rides on another platform must show the same.
fn dump(folder: &str, out: &str) {
    let mut all = Vec::new();
    for mut p in table(folder) {
        let m = load(&format!("{folder}/{}.map", p.map));
        if let Some(k) = p.light.key {
            p.light.sky = Sky::clear(p.light.sky.mean(), k.dir);
        }
        let mut g = LightGrid::new(DUMP);
        for i in 0..40 {
            let at = p.rows[0].at - Vec3::X * (20.0 - 0.5 * i as f32);
            g.work(&m, &p.light, at, 512);
            g.blend(&p.light, 0.05, usize::MAX);
        }
        all.extend(g.texels().iter().flat_map(|t| t.to_le_bytes()));
    }
    std::fs::write(out, all).expect(out);
}

/// How far two [`dump`]s are apart.
fn diff(a: &str, b: &str) {
    let read = |p: &str| -> Vec<[f32; 3]> {
        let b = std::fs::read(p).expect(p);
        b.as_chunks::<4>()
            .0
            .iter()
            .map(|t| unpack(u32::from_le_bytes(*t)))
            .collect()
    };
    let (a, b) = (read(a), read(b));
    assert_eq!(a.len(), b.len());
    let mut off: Vec<f32> = a
        .iter()
        .zip(&b)
        .map(|(a, b)| {
            let most = |c: &[f32; 3]| c.iter().copied().fold(0.0, f32::max);
            let d: [f32; 3] = std::array::from_fn(|j| (a[j] - b[j]).abs());
            most(&d) / most(a).max(most(b)).max(1e-9)
        })
        .collect();
    let same = off.iter().filter(|d| **d == 0.0).count();
    off.sort_by(f32::total_cmp);
    let at = |q: f64| off[((off.len() - 1) as f64 * q) as usize] * 100.0;
    println!(
        "{} texels: {:.2} % the same; off by (%): 99 of 100 {:.2}, 999 of 1000 {:.2}, most {:.2}",
        off.len(),
        same as f64 / off.len() as f64 * 100.0,
        at(0.99),
        at(0.999),
        at(1.0)
    );
}

/// Seconds, and what `f` gives.
fn took<T>(f: impl FnOnce() -> T) -> (f64, T) {
    let t = Instant::now();
    let v = f();
    (t.elapsed().as_secs_f64(), v)
}

/// 800 m through the map at a steady speed, 60 frames a second.
fn ride(folder: &str, place: &str, map: &str, a: &Args) {
    let light = table(folder)
        .into_iter()
        .find(|p| p.name == place)
        .expect("a place of the table")
        .light;
    let wide = load(map);
    let mid = wide.middle();
    let at = |s: f32| {
        let (x, z) = (mid.x - 400.0 + s, mid.z + 3.0);
        Vec3::new(x, wide.ground(x, z).unwrap_or(mid.y) + 1.2, z)
    };
    let reach = if a.browser {
        Reach::BROWSER
    } else {
        Reach::DESKTOP
    };
    let mut m = LightMap::new(wide.origin, wide.tile_m, reach);
    m.follow(at(0.0));
    m.fill(&wide);
    let mut g = LightGrid::new(a.spec);
    // The first fill, to where the grid takes over, and to the end.
    let (mut s, mut n, mut rays) = (0.0, 0, 0);
    let mut over = None;
    loop {
        let (t, w) = took(|| g.work(&m, &light, at(0.0), 64));
        g.blend(&light, 1e-3, usize::MAX);
        g.take_patches();
        s += t;
        n += w.probes;
        rays += w.rays;
        if over.is_none() && g.mix() > 0.0 {
            over = Some((s, n));
        }
        if w.probes == 0 {
            break;
        }
    }
    let (first_s, first_n) = over.unwrap_or_default();
    println!(
        "{place}: first fill {first_n} probes {first_s:.2} s, all {n} probes {rays} rays {s:.2} s; grid {} KB, map {} KB",
        g.bytes() / 1024,
        m.bytes() / 1024
    );
    let (sweep, ()) = took(|| g.blend(&light, 0.1, usize::MAX));
    println!("  all probes blended {:.2} ms", sweep * 1e3);
    // Standing still, the sun two minutes on.
    let mut later = light;
    if let Some(k) = &mut later.key {
        k.dir = (k.dir + Vec3::new(0.012, 0.0, 0.0)).normalize();
    }
    let (t, w) = took(|| g.work(&m, &later, at(0.0), usize::MAX));
    println!(
        "  two minutes later: {} probes {} rays {t:.2} s",
        w.probes, w.rays
    );
    g.work(&m, &light, at(0.0), usize::MAX);
    let dt = 1.0 / 60.0;
    let frames = (800.0 / a.speed / dt) as usize;
    let (mut work_s, mut blend_s, mut most) = (0.0, 0.0, 0.0f64);
    let (mut probes, mut rays, mut late, mut off, mut looked) = (0, 0, 0, Vec::new(), 0);
    for f in 0..frames {
        let p = at(f as f32 * dt * a.speed);
        m.follow(p);
        m.fill(&wide);
        let (began, mut left) = (Instant::now(), a.probes);
        let (t, w) = took(|| {
            g.work_while(&m, &light, p, || {
                left = left.saturating_sub(1);
                (a.probes == 0 || left > 0)
                    && (a.ms == 0.0 || began.elapsed().as_secs_f64() * 1e3 < a.ms)
            })
        });
        let (b, ()) = took(|| g.blend(&light, dt, if a.browser { 1024 } else { usize::MAX }));
        work_s += t;
        blend_s += b;
        most = most.max(t + b);
        probes += w.probes;
        rays += w.rays;
        late = late.max(g.waiting()[0]);
        if (a.probes > 0 || a.ms > 0.0) && f % 600 == 599 && looked < 6 {
            // What a grid with all the time in the world shows here.
            looked += 1;
            let mut best = LightGrid::new(a.spec);
            while best.work(&m, &light, p, 1 << 14).probes > 0 {}
            best.blend(&light, 0.1, usize::MAX);
            for n in SIX {
                let (a, b) = (g.shade(p, n, 0.0).rgb, best.shade(p, n, 0.0).rgb);
                off.push((lum(a) / lum(b).max(1e-3) - 1.0).abs());
            }
        }
    }
    let ride = frames as f64 * f64::from(dt);
    println!(
        "  {} m/s: {:.0} probes/s, {:.0} rays/s, {:.1} % of a core + blend {:.1} %, longest call {:.2} ms, most waiting {late}{}",
        a.speed,
        probes as f64 / ride,
        rays as f64 / ride,
        work_s / ride * 100.0,
        blend_s / ride * 100.0,
        most * 1e3,
        if off.is_empty() {
            String::new()
        } else {
            format!(
                ", at the rider off by {:.1} % (most {:.1})",
                off.iter().sum::<f32>() / off.len() as f32 * 100.0,
                off.iter().fold(0.0f32, |a, b| a.max(*b)) * 100.0
            )
        }
    );
}

fn main() {
    let list: Vec<String> = std::env::args().skip(1).collect();
    match list.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["accuracy", folder, ..] => accuracy(folder, &args(&list[2..])),
        ["ride", folder, place, map, ..] => ride(folder, place, map, &args(&list[4..])),
        ["dump", folder, out] => dump(folder, out),
        ["diff", a, b] => diff(a, b),
        _ => eprintln!(
            "light_grid accuracy FOLDER … | ride FOLDER PLACE MAP … | dump FOLDER OUT | diff A B"
        ),
    }
}
