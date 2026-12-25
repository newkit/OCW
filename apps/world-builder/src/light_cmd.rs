//! `world-builder light-places` (global illumination, stages GI0 and GI1,
//! spec 4.6): the light geometry of listed places in streamed grid worlds.
//! For each place it reads the tiles around it as the apps do, makes their
//! columns with the colours the renderer draws, says what that costs, and
//! writes the place's map, its reference light by path tracing (one table
//! for all) and two pictures (`NAME-top.png`, `NAME-view.png`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use glam::Vec3;
use ocw_sky::season::Ramp;
use ocw_world::grid::files::{GridIndex, INDEX_FILE, ZoneEntry, read_tile};
use ocw_world::grid::{GridBlock, GridTile};
use ocw_world::landuse::LandClass;
use ocw_world::light::map::{BlockKey, Reach};
use ocw_world::light::places::{Place, Row, write};
use ocw_world::light::raster::{Around, ColumnsJob};
use ocw_world::light::shapes::ShapesJob;
use ocw_world::light::trace::{Light, Lighting, Rng, SIX, SIX_NAMES, Tracer};
use ocw_world::light::{
    Crowns, HitKind, KeyLight, LightMap, Sky, SurfaceWeather, TileShapes, weather,
};
use ocw_world::package::TileKey;
use ocw_world::{WorldPackage, light::LightLook};

#[derive(Debug, clap::Args)]
pub struct Args {
    /// The places (`crates/ocw-world/tests/fixtures/light/places.toml`).
    #[arg(
        long,
        default_value = "crates/ocw-world/tests/fixtures/light/places.toml"
    )]
    list: PathBuf,
    /// The folder of the grid worlds the list names.
    #[arg(long)]
    worlds: PathBuf,
    /// The material library's folder (its mean colours).
    #[arg(long)]
    materials: Option<PathBuf>,
    /// The folder of the results.
    #[arg(long, default_value = ".")]
    out: PathBuf,
    /// Instead: list roads under bridges, in tunnels' mouths, woods and
    /// gorges, and open land within some 2.5 km of `LAT,LON` in the world `--in` (to choose places).
    #[arg(long, value_name = "LAT,LON")]
    find: Option<String>,
    #[arg(long = "in", value_name = "WORLD", default_value = "")]
    find_in: String,
    /// Only these places.
    #[arg(long)]
    only: Vec<String>,
    /// Random paths per surface.
    #[arg(long, default_value_t = 65_536)]
    paths: u32,
    /// Paths per pixel of the view (0: no pictures).
    #[arg(long, default_value_t = 64)]
    view: u32,
    /// Also write `NAME-wide.map` with the 1 m blocks 500 m around (to ride
    /// through: `ocw-world`'s example `light_grid`).
    #[arg(long)]
    wide: bool,
}

#[derive(Debug, serde::Deserialize)]
struct List {
    place: Vec<Entry>,
}

/// One place of the list.
#[derive(Debug, Clone, serde::Deserialize)]
struct Entry {
    name: String,
    /// The grid world's folder below `--worlds`.
    world: String,
    /// Latitude, longitude.
    at: (f64, f64),
    /// `YYYY-MM-DD HH:MM`, UTC.
    utc: String,
    /// Uses the map file of this place (same spot, same date).
    #[serde(default)]
    map: Option<String>,
    /// How far (m) the map's file keeps the 8 m tiles.
    #[serde(default = "far_reach")]
    far_m: f32,
    /// The rider's height over the road (m).
    #[serde(default = "rider_height")]
    up: f32,
    #[serde(default)]
    snow: f32,
    #[serde(default)]
    wet: f32,
    /// The view's direction (degrees from north over east) and pitch.
    #[serde(default)]
    look: Option<(f64, f64)>,
}

/// Steps of a piece of a square's columns.
const PIECE: usize = 20_000;
/// The map's file keeps the 1 m blocks this far (m).
const NEAR_M: f32 = 40.0;

fn far_reach() -> f32 {
    200.0
}

fn rider_height() -> f32 {
    1.2
}

type Res<T> = Result<T, String>;

fn read(p: &Path) -> Res<Vec<u8>> {
    std::fs::read(p).map_err(|e| format!("{}: {e}", p.display()))
}

/// A grid world on disk.
struct World {
    dir: PathBuf,
    index: GridIndex,
}

impl World {
    fn open(dir: PathBuf) -> Res<Self> {
        let text = String::from_utf8(read(&dir.join(INDEX_FILE))?).map_err(|e| e.to_string())?;
        Ok(Self {
            index: GridIndex::parse(&text)?,
            dir,
        })
    }

    /// The package around `at`: the graph blocks and tiles of the 5 × 5
    /// tiles round it, and the tile it is in.
    fn around(&self, at: (f64, f64)) -> Res<(WorldPackage, TileKey, [f64; 2])> {
        let mut why = "no zone".to_owned();
        for z in &self.index.zones {
            match self.zone(z, at) {
                Ok(r) => return Ok(r),
                Err(e) => why = e,
            }
        }
        Err(why)
    }

    fn zone(&self, z: &ZoneEntry, at: (f64, f64)) -> Res<(WorldPackage, TileKey, [f64; 2])> {
        let frame = z.frame()?;
        let p = frame.project(at.0, at.1);
        let size = f64::from(z.tile_size_m);
        let here = TileKey::containing(p, size);
        let keys: Vec<TileKey> = (-2..=2)
            .flat_map(|dz| (-2..=2).map(move |dx| (dx, dz)))
            .map(|(dx, dz)| TileKey {
                x: here.x + dx,
                z: here.z + dz,
            })
            .collect();
        let mut wanted: BTreeMap<String, TileKey> = BTreeMap::new();
        for k in &keys {
            if let Some(t) = GridTile::of_key(&frame, *k) {
                wanted.insert(t.name(), *k);
            }
        }
        let tiles: Vec<_> = z
            .tiles
            .iter()
            .filter(|t| wanted.contains_key(&t.name))
            .collect();
        if !tiles.iter().any(|t| wanted[&t.name] == here) {
            return Err(format!("no tile at {at:?}"));
        }
        let blocks: Vec<Vec<u8>> = z
            .blocks
            .iter()
            .filter(|b| {
                GridBlock::parse(&b.name).is_some_and(|b| {
                    keys.iter()
                        .filter_map(|k| GridTile::of_key(&frame, *k))
                        .any(|t| b.contains(&t))
                })
            })
            .map(|b| read(&self.dir.join(&b.path)))
            .collect::<Res<_>>()?;
        let mut pkg = ocw_world::grid::assemble::assemble(z, &blocks)?
            .package
            .base()
            .clone();
        pkg.tiles.clear();
        for t in tiles {
            pkg.absorb(read_tile(&read(&self.dir.join(&t.path))?)?.1);
        }
        Ok((pkg, here, p))
    }
}

fn utc_ms(s: &str) -> Res<(i64, u32)> {
    let n: Vec<i64> = s
        .split(|c: char| !c.is_ascii_digit())
        .filter_map(|v| v.parse().ok())
        .collect();
    let [y, m, d, h, min] = n[..] else {
        return Err(format!("{s}: YYYY-MM-DD HH:MM expected"));
    };
    Ok((
        ocw_sky::time::utc_midnight(y as i32, m as u32, d as u32) + (h * 60 + min) * 60_000,
        ocw_world::look::day_of_year(y as i32, m as u32, d as u32),
    ))
}

/// The sun, else the moon, and today's flat sky at a time and place.
fn lighting(e: &Entry, ms: i64, ramp: Ramp) -> Lighting {
    let (lat, lon) = e.at;
    let sun = ocw_sky::sun::position(ms, lat, lon);
    let l = ocw_sky::light::light(sun.elevation_deg, ocw_sky::light::DEFAULT_NIGHT_FLOOR);
    let moon = ocw_sky::moon::position(ms, lat, lon);
    let m = ocw_sky::night::moonlight(moon.elevation_deg, moon.phase_angle_deg);
    let key = if l.sun_lux > m.lux {
        Some(KeyLight::new(
            sun.azimuth_deg,
            sun.elevation_deg,
            l.sun_lux,
            l.sun_rgb,
        ))
    } else {
        (m.lux > 0.0).then(|| KeyLight::new(moon.azimuth_deg, moon.elevation_deg, m.lux, m.rgb))
    };
    Lighting {
        key,
        sky: Sky::Even(l.ambient_rgb.map(|c| c * (l.ambient + m.ambient))),
        weather: SurfaceWeather {
            wet: e.wet,
            snow: e.snow,
            ramp,
        },
        base: [0.0; 3],
    }
}

/// Runs `f` for 0 – n on all cores.
fn spread<T: Send>(n: usize, f: impl Fn(usize) -> T + Sync) -> Vec<T> {
    let cores = std::thread::available_parallelism().map_or(4, usize::from);
    let next = std::sync::atomic::AtomicUsize::new(0);
    let mut out: Vec<(usize, T)> = std::thread::scope(|s| {
        let work: Vec<_> = (0..cores)
            .map(|_| {
                s.spawn(|| {
                    let mut mine = Vec::new();
                    loop {
                        let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        if i >= n {
                            return mine;
                        }
                        mine.push((i, f(i)));
                    }
                })
            })
            .collect();
        work.into_iter()
            .flat_map(|w| w.join().expect("worker"))
            .collect()
    });
    out.sort_by_key(|(i, _)| *i);
    out.into_iter().map(|(_, v)| v).collect()
}

fn ms_of<T>(f: impl FnOnce() -> T) -> (T, f64) {
    let t = Instant::now();
    let v = f();
    (v, t.elapsed().as_secs_f64() * 1000.0)
}

/// The longest piece (ms) of making a square's columns.
fn in_pieces(around: &Around, mut job: ColumnsJob) -> f64 {
    let mut most = 0.0f64;
    loop {
        let (done, ms) = ms_of(|| job.step(around, PIECE).is_some());
        most = most.max(ms);
        if done {
            return most;
        }
    }
}

/// The map round the place, and what it cost.
fn build(
    pkg: &WorldPackage,
    here: TileKey,
    p: [f64; 2],
    look: &LightLook,
    reach: Reach,
) -> Res<LightMap> {
    let ring: Vec<TileKey> = (-1..=1)
        .flat_map(|dz| (-1..=1).map(move |dx| (dx, dz)))
        .map(|(dx, dz)| TileKey {
            x: here.x + dx,
            z: here.z + dz,
        })
        .collect();
    let graph = pkg.graph.as_deref();
    let mut shapes = Vec::new();
    for k in &ring {
        let (s, ms) = ms_of(|| TileShapes::of(pkg, *k, graph, look));
        if let Some(mut job) = ShapesJob::new(pkg, *k) {
            // The longest piece of each stage.
            let mut most = [0.0f64; 16];
            loop {
                let stage = usize::from(job.stage());
                let (done, ms) = ms_of(|| job.step(pkg, graph, look));
                most[stage] = most[stage].max(ms);
                if done {
                    break;
                }
            }
            println!(
                "  in pieces, longest per stage (ms): {}",
                most[..10]
                    .iter()
                    .map(|v| format!("{v:.1}"))
                    .collect::<Vec<_>>()
                    .join(" ")
            );
        }
        if let Some(s) = s {
            let [strips, houses, spans, crowns] = s.counts();
            println!(
                "  tile {:>4} {:>4}: shapes {ms:6.1} ms, {:4} KB, {strips} road pieces, {houses} houses, {spans} spans, {crowns} crowns",
                k.x,
                k.z,
                s.bytes() / 1024,
            );
            shapes.push(s);
        }
    }
    let get = |k: TileKey| shapes.iter().find(|s| s.key == k);
    let mut m = LightMap::new(here, pkg.tile_size_m, reach);
    let at = m.local([p[0], 0.0, p[1]]);
    m.follow(at);
    let (far, near) = m.missing();
    let (mut far_ms, mut near_ms) = (Vec::new(), Vec::new());
    let (mut far_kb, mut near_kb) = (Vec::new(), Vec::new());
    let mut piece_ms = [0.0f64; 2];
    for k in far {
        if let Some(s) = get(k) {
            piece_ms[0] = piece_ms[0].max(in_pieces(&Around::new(s, get), ColumnsJob::far(s)));
            let (c, ms) = ms_of(|| Around::new(s, get).far());
            far_ms.push(ms);
            far_kb.push(c.bytes() as f64 / 1024.0);
            m.put_far(k, Arc::new(c));
        }
    }
    for k in near {
        if let Some(s) = get(k.tile().0) {
            let job = ColumnsJob::near(s, k.tile().1);
            piece_ms[1] = piece_ms[1].max(in_pieces(&Around::new(s, get), job));
            let (c, ms) = ms_of(|| Around::new(s, get).block(k).expect("its tile"));
            near_ms.push(ms);
            near_kb.push(c.bytes() as f64 / 1024.0);
            m.put_near(k, Arc::new(c));
        }
    }
    let mean = |v: &[f64]| v.iter().sum::<f64>() / v.len().max(1) as f64;
    let most = |v: &[f64]| v.iter().copied().fold(0.0, f64::max);
    println!(
        "  far tiles: {:.1} ms (most {:.1}), {:.0} KB (most {:.0}); near blocks: {:.1} ms (most {:.1}), {:.0} KB (most {:.0}); map {} KB",
        mean(&far_ms),
        most(&far_ms),
        mean(&far_kb),
        most(&far_kb),
        mean(&near_ms),
        most(&near_ms),
        mean(&near_kb),
        most(&near_kb),
        m.bytes() / 1024
    );
    println!(
        "  columns in pieces of {PIECE}: longest {:.2} ms far, {:.2} ms near",
        piece_ms[0], piece_ms[1]
    );
    if m.missing().1.iter().any(|k: &BlockKey| k.tile().0 == here) {
        return Err("blocks of the place's own tile are missing".into());
    }
    Ok(m)
}

/// The surfaces of a place: rider height all round, the road, the walls
/// beside it, the ceiling over it.
fn surfaces(m: &LightMap, foot: Vec3, up: f32) -> Vec<(String, Vec3, Vec3)> {
    let rider = foot + Vec3::Y * up;
    let mut out: Vec<(String, Vec3, Vec3)> = SIX
        .iter()
        .zip(SIX_NAMES)
        .map(|(n, name)| (name.to_owned(), rider, *n))
        .collect();
    out.push(("road".into(), foot, Vec3::Y));
    let go = |o: Vec3, d: Vec3, far: f32| m.trace(o, d, far, Crowns::Shade).hit;
    // The nearest walls on two sides of the rider.
    let mut walls: Vec<(f32, Vec3, Vec3)> = [Vec3::X, Vec3::NEG_X, Vec3::Z, Vec3::NEG_Z]
        .iter()
        .filter_map(|&d| {
            let o = foot + Vec3::Y * 2.0;
            let h = go(o, d, 25.0).filter(|h| h.kind == HitKind::Wall)?;
            Some((h.t, o + d * h.t, h.normal))
        })
        .collect();
    walls.sort_by(|a, b| a.0.total_cmp(&b.0));
    for (i, (_, p, n)) in walls.iter().take(2).enumerate() {
        out.push((format!("wall{}", i + 1), *p, *n));
        let high = *p + Vec3::Y * 6.0;
        if let Some(h) = go(high + *n * 1.0, -*n, 2.0)
            && h.kind == HitKind::Wall
        {
            out.push((format!("wall{}-8m", i + 1), high, *n));
        }
    }
    if let Some(h) = go(rider, Vec3::Y, 20.0)
        && h.kind == HitKind::Under
    {
        out.push(("ceiling".into(), rider + Vec3::Y * h.t, Vec3::NEG_Y));
    }
    out
}

/// The view's display colour of radiance `c`: the exposure a sunlit road
/// scene has (white: a white wall in the light there is), sRGB.
fn display(c: [f32; 3], white: f32) -> [u8; 3] {
    let v = c.map(|v| {
        let x = v / white * 1.6;
        // A soft shoulder.
        x * (1.0 + x / 6.0) / (1.0 + x)
    });
    weather::bytes(v)
}

fn save(path: &Path, w: u32, h: u32, px: Vec<[u8; 3]>) -> Res<()> {
    image::RgbImage::from_raw(w, h, px.into_iter().flatten().collect())
        .ok_or("picture size")?
        .save(path)
        .map_err(|e| format!("{}: {e}", path.display()))
}

/// The near columns from above, 3 pixels per metre: the reflectances with
/// the weather, shaded a little by the slope and by height steps; a dot
/// where the rider is.
fn top_view(m: &LightMap, w: &SurfaceWeather, rider: Vec3) -> (u32, Vec<[u8; 3]>) {
    const SIDE: f32 = 360.0;
    const PER_M: f32 = 3.0;
    let n = (SIDE * PER_M) as usize;
    let light = Vec3::new(-0.5, 0.8, -0.4).normalize();
    let px = spread(n * n, |i| {
        let (x, z) = (
            rider.x + ((i % n) as f32 + 0.5) / PER_M - SIDE / 2.0,
            rider.z + ((i / n) as f32 + 0.5) / PER_M - SIDE / 2.0,
        );
        if (x - rider.x).hypot(z - rider.z) < 1.5 {
            return [255, 40, 40];
        }
        let o = Vec3::new(x, 5000.0, z);
        let s = m.trace(o, Vec3::NEG_Y, 6000.0, Crowns::Thin);
        let Some(h) = s.hit else { return [0; 3] };
        let y = o.y - h.t;
        let c = w.reflectance(&h, y);
        let crown = w.crown_reflectance(s.crown_colour, y + 10.0);
        let lit = 0.35 + 0.65 * m.light_through(o + Vec3::NEG_Y * (h.t - 0.05), light, 60.0);
        let k = (0.4 + 0.6 * h.normal.dot(light) / light.y) * lit;
        weather::bytes(std::array::from_fn(|j| {
            (c[j] * k * s.through + crown[j] * (1.0 - s.through)) * 1.3
        }))
    });
    (n as u32, px)
}

/// What the rider sees, by path tracing.
fn view(t: &Tracer, eye: Vec3, look: (f64, f64), samples: u32) -> (u32, u32, Vec<[u8; 3]>) {
    const W: usize = 960;
    const H: usize = 540;
    let k = KeyLight::new(look.0, look.1, 0.0, [0.0; 3]).dir;
    let right = k.cross(Vec3::Y).normalize();
    let up = right.cross(k);
    // The game's 60 degrees from top to bottom.
    let half = 30f32.to_radians().tan();
    let sun = t.light.key.map_or([0.0; 3], |s| s.white);
    let mean = t.light.sky.mean();
    let white = (sun[1] * 0.7 + mean[1]).max(1e-6);
    let px = spread(W * H, |i| {
        let mut rng = Rng::new(i as u64 + 1);
        let mut c = [0.0f32; 3];
        for _ in 0..samples {
            let x = ((i % W) as f32 + rng.unit()) / H as f32 * 2.0 - W as f32 / H as f32;
            let y = 1.0 - ((i / W) as f32 + rng.unit()) / H as f32 * 2.0;
            let d = (k + right * (x * half) + up * (y * half)).normalize();
            let v = t.along(eye, d, &mut rng);
            for j in 0..3 {
                c[j] += v[j] / samples as f32;
            }
        }
        display(c, white)
    });
    (W as u32, H as u32, px)
}

fn place(e: &Entry, args: &Args) -> Res<Place> {
    let world = World::open(args.worlds.join(&e.world))?;
    let (pkg, here, p) = world.around(e.at)?;
    let (ms, day) = utc_ms(&e.utc)?;
    let look = ocw_render::light_look::tile_look(&pkg, args.materials.as_deref(), day, e.at)?;
    let size = f64::from(pkg.tile_size_m);
    let class = |l: &ocw_world::landuse::LandUse| l.class_at(size, p[0], p[1]);
    println!(
        "{}: {:.4}, {:.4}, {} UTC, {:?}",
        e.name,
        e.at.0,
        e.at.1,
        e.utc,
        pkg.landuse.as_ref().and_then(class)
    );
    let mut m = build(&pkg, here, p, &look.light(), Reach::BROWSER)?;
    if args.wide {
        let wide = build(&pkg, here, p, &look.light(), Reach { far: 1, near: 4 })?;
        std::fs::write(args.out.join(format!("{}-wide.map", e.name)), wide.pack())
            .map_err(|e| e.to_string())?;
    }
    let light = lighting(e, ms, look.snow);
    // From just over the road under whatever is above it: the lowest open
    // floor there.
    let at = m.local([p[0], 0.0, p[1]]);
    let floor = floor(&m, at.x, at.z).ok_or("no open floor at the place")?;
    let foot = Vec3::new(at.x, floor, at.z);
    // The table is made on the map as the file keeps it, so a test can
    // trace the same light again; the pictures show the whole map.
    let whole = m.clone();
    m.crop(foot, NEAR_M, e.far_m);
    if e.map.is_none() {
        let packed = m.pack();
        std::fs::write(args.out.join(format!("{}.map", e.name)), &packed)
            .map_err(|e| e.to_string())?;
        println!("  map file {} KB", packed.len() / 1024);
    }
    let t = Tracer::new(&m, light);
    let flat = ocw_world::looks::colour::lum(light.sky.mean());
    if let Some(k) = light.key {
        println!(
            "  key light {:.0} (white), {:.1} degrees high; flat sky {flat:.1}; snow here {:.2}",
            k.white[1],
            k.dir.y.asin().to_degrees(),
            light.weather.snow_at(floor)
        );
    }
    let all = Tracer::new(&whole, light);
    let list = surfaces(&m, foot, e.up);
    let (lights, took) = ms_of(|| {
        spread(list.len(), |i| {
            let (_, p, n) = &list[i];
            let clear = light.key.map(|k| {
                let sky = Sky::clear(light.sky.mean(), k.dir);
                let t = Tracer::new(&m, Lighting { sky, ..light });
                t.on(*p, *n, args.paths / 4, 77).value()
            });
            (
                t.on(*p, *n, args.paths, 1000 + i as u64),
                t.sky_only(*p, *n, 8192, 5),
                t.direct(*p, *n),
                clear,
                all.on(*p, *n, args.paths / 4, 78).value(),
            )
        })
    });
    println!(
        "  {:9} {:>8} {:>7} {:>8} {:>7}  {:>6} {:>5} {:>5} {:>8} {:>8} {:>8}",
        "surface",
        "light",
        "noise",
        "sky only",
        "today",
        "ratio",
        "r/g",
        "b/g",
        "sun",
        "clear",
        "whole"
    );
    let mut rows = Vec::new();
    for ((name, p, n), (l, sky_only, direct, clear, all)) in list.into_iter().zip(lights) {
        let Light { rgb, noise } = l;
        println!(
            "  {name:9} {:8.2} {noise:7.2} {sky_only:8.2} {flat:7.1}  {:6.2} {:5.2} {:5.2} {:8.1} {:8.2} {all:8.2}",
            l.value(),
            l.value() / flat,
            rgb[0] / rgb[1].max(1e-6),
            rgb[2] / rgb[1].max(1e-6),
            direct[1],
            clear.unwrap_or(0.0)
        );
        rows.push(Row {
            place: e.name.clone(),
            surface: name,
            at: p,
            normal: n,
            rgb,
            noise,
            sky_only,
            flat,
        });
    }
    println!("  traced in {:.1} s", took / 1000.0);
    if args.view > 0 {
        let (n, px) = top_view(&whole, &light.weather, foot);
        save(&args.out.join(format!("{}-top.png", e.name)), n, n, px)?;
        let eye = foot + Vec3::Y * 2.0;
        let (w, h, px) = view(&all, eye, e.look.unwrap_or((0.0, 0.0)), args.view);
        save(&args.out.join(format!("{}-view.png", e.name)), w, h, px)?;
    }
    Ok(Place {
        name: e.name.clone(),
        map: e.map.clone().unwrap_or_else(|| e.name.clone()),
        light,
        rows,
    })
}

/// The height of the lowest floor with open air over it at (x, z): the
/// road in a tunnel or under a bridge, else the ground.
fn floor(m: &LightMap, x: f32, z: f32) -> Option<f32> {
    let g = m.ground(x, z)?;
    let mut y = g - 60.0;
    while y < g + 60.0 {
        if !m.inside(Vec3::new(x, y, z)) {
            let h = m.trace(Vec3::new(x, y + 0.3, z), Vec3::NEG_Y, 5.0, Crowns::Shade);
            return h.hit.map(|h| y + 0.3 - h.t);
        }
        y += 0.25;
    }
    None
}

/// Roads under bridges, tunnels' ends, woods, gorges and open land round `at`.
fn find(args: &Args, at: &str) -> Res<()> {
    let n: Vec<f64> = at
        .split(',')
        .filter_map(|v| v.trim().parse().ok())
        .collect();
    let [lat, lon] = n[..] else {
        return Err("LAT,LON expected".into());
    };
    let world = World::open(args.worlds.join(&args.find_in))?;
    let (pkg, ..) = world.around((lat, lon))?;
    let proj = pkg.projection();
    let show = |what: &str, x: f32, z: f32, more: String| {
        let (a, b) = proj.unproject([f64::from(x), f64::from(z)]);
        println!("{what} {a:.5}, {b:.5} {more}");
    };
    for t in pkg.tiles.values() {
        for b in pkg.bridges.iter().filter_map(|b| b.get(&t.key)).flatten() {
            let under = t.roads.iter().flat_map(|r| {
                r.points
                    .windows(2)
                    .map(|w| std::array::from_fn::<f32, 3, _>(|j| (w[0][j] + w[1][j]) / 2.0))
                    .map(move |p| (r, p))
            });
            for (r, p) in under {
                if let Some((d, y)) = b.deck_near(p[0], p[2])
                    && d < 1.5
                    && y - b.deck_m - p[1] > 3.0
                {
                    let more = format!(
                        "{:?} {:.1} m wide {:.1} m over {:?}",
                        b.structure,
                        b.width_m,
                        y - p[1],
                        r.class
                    );
                    show("under", p[0], p[2], more);
                    break;
                }
            }
        }
    }
    let size = f64::from(pkg.tile_size_m);
    let here = |p: [f64; 2]| pkg.tiles.contains_key(&TileKey::containing(p, size));
    for e in pkg.graph.iter().flat_map(|g| &g.edges).filter(|e| e.tunnel) {
        let len = e.length_m();
        for s in [8.0, len - 8.0] {
            let (p, _) = ocw_world::tunnels::point_dir(&e.points, s);
            if here(p) && len > 30.0 {
                let more = format!("8 m inside, {len:.0} m long {:?}", e.class);
                show("tunnel", p[0] as f32, p[1] as f32, more);
            }
        }
    }
    // Roads in a wood, and those with the least sky over the land.
    let class = |x: f64, z: f64| pkg.landuse.as_ref()?.class_at(size, x, z);
    let around = |r: f64| {
        (0..12).map(move |i| {
            let (s, c) = (f64::from(i) * std::f64::consts::TAU / 12.0).sin_cos();
            (c * r, s * r)
        })
    };
    let mut deep = Vec::new();
    for t in pkg.tiles.values() {
        let mut wood = false;
        for r in t.roads.iter().filter(|r| r.width_m >= 4.0) {
            for p in r.points.iter().step_by(4) {
                let (x, z) = (f64::from(p[0]), f64::from(p[2]));
                if !wood
                    && around(20.0)
                        .chain(around(40.0))
                        .all(|(a, b)| class(x + a, z + b) == Some(LandClass::Forest))
                {
                    wood = true;
                    show("wood", p[0], p[2], format!("{:?}", r.class));
                }
                let open: f64 = around(1.0)
                    .map(|(a, b)| {
                        let up = [10.0, 20.0, 40.0, 80.0, 160.0]
                            .iter()
                            .filter_map(|d| {
                                let h = pkg.height(x + a * d, z + b * d)?;
                                Some((h - f64::from(p[1])) / d)
                            })
                            .fold(0.0, f64::max);
                        1.0 / (1.0 + up * up)
                    })
                    .sum::<f64>()
                    / 12.0;
                deep.push((open, p[0], p[2]));
            }
        }
        // The middle of open land of one kind, with its brightness.
        let mut seen = std::collections::HashSet::new();
        let o = t.key.origin(size);
        for i in 0..400 {
            let (x, z) = (
                o[0] + 25.0 + f64::from(i % 20) * 50.0,
                o[1] + 25.0 + f64::from(i / 20) * 50.0,
            );
            let Some(c) = class(x, z) else { continue };
            if !seen.contains(&c)
                && [25.0, 50.0, 80.0, 110.0]
                    .iter()
                    .all(|r| around(*r).all(|(a, b)| class(x + a, z + b) == Some(c)))
            {
                seen.insert(c);
                show("open", x as f32, z as f32, format!("{c:?}"));
            }
        }
    }
    deep.sort_by(|a, b| a.0.total_cmp(&b.0));
    for (open, x, z) in deep.iter().step_by(5).take(6) {
        show("gorge", *x, *z, format!("{:.0} % of the sky", open * 100.0));
    }
    Ok(())
}

fn all(args: &Args) -> Res<()> {
    if let Some(at) = &args.find {
        return find(args, at);
    }
    let text = String::from_utf8(read(&args.list)?).map_err(|e| e.to_string())?;
    let list: List = toml::from_str(&text).map_err(|e| format!("{}: {e}", args.list.display()))?;
    std::fs::create_dir_all(&args.out).map_err(|e| e.to_string())?;
    let mut done = Vec::new();
    let mut failed = false;
    for e in &list.place {
        if !args.only.is_empty() && !args.only.contains(&e.name) {
            continue;
        }
        match place(e, args) {
            Ok(p) => done.push(p),
            Err(why) => {
                eprintln!("{}: {why}", e.name);
                failed = true;
            }
        }
    }
    std::fs::write(args.out.join("reference.csv"), write(&done)).map_err(|e| e.to_string())?;
    if failed {
        return Err("some places failed".into());
    }
    Ok(())
}

pub fn run(args: &Args) {
    if let Err(e) = all(args) {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}
