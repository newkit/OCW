use std::collections::BTreeMap;

use ocw_world::WorldPackage;
use ocw_world::buildings::{Building, BuildingKind, Roof};
use ocw_world::light::grid::{FADE, GridSpec, LEAST, LightGrid};
use ocw_world::light::map::Reach;
use ocw_world::light::texels::{Patch, unpack};
use ocw_world::light::trace::Tracer;
use ocw_world::looks::colour::lum;
use ocw_world::package::{Tile, TileKey};

use super::*;
use crate::hemisphere::{Ground, Hemisphere, Sources};

/// The graphics card's texture, filled by nothing but the patches.
struct Card {
    size: [u32; 3],
    texels: Vec<u32>,
}

impl Card {
    fn new(size: &Size) -> Self {
        let size = layout(size).size();
        Self {
            size,
            texels: vec![0; size.iter().product::<u32>() as usize],
        }
    }

    fn write(&mut self, patches: &[Patch]) {
        let [w, h, _] = self.size;
        for p in patches {
            for (i, row) in p.texels.chunks(p.size[0] as usize).enumerate() {
                let (y, z) = (
                    p.at[1] + i as u32 % p.size[1],
                    p.at[2] + i as u32 / p.size[1],
                );
                let from = ((z * h + y) * w + p.at[0]) as usize;
                self.texels[from..from + row.len()].copy_from_slice(row);
            }
        }
    }

    /// `textureSampleLevel` with the grid's sampler.
    fn sample(&self, uvw: Vec3) -> Vec3 {
        let size = UVec3::from(self.size).as_ivec3();
        let t = uvw * size.as_vec3() - 0.5;
        let lo = t.floor();
        let f = t - lo;
        let mut out = Vec3::ZERO;
        for c in 0..8 {
            let b = IVec3::new(c & 1, c >> 1 & 1, c >> 2);
            let k = Vec3::select(b.cmpeq(IVec3::ONE), f, 1.0 - f);
            let mut at = lo.as_ivec3() + b;
            at.x = at.x.rem_euclid(size.x);
            at.y = at.y.clamp(0, size.y - 1);
            at.z = at.z.rem_euclid(size.z);
            let v = self.texels[((at.z * size.y + at.y) * size.x + at.x) as usize];
            out += Vec3::from(unpack(v)) * k.x * k.y * k.z;
        }
        out
    }
}

/// `light_grid.wesl`'s `at`, line by line.
fn read(g: &LightGridUniform, card: &Card, p: Vec3, surface: Vec3, n: Vec3) -> Vec4 {
    let most = g.share.w;
    if most <= 0.0 {
        return Vec4::ZERO;
    }
    let f = g.frame;
    let turned = |d: Vec3| Vec3::new(f.x * d.x + f.y * d.z, d.y, -f.y * d.x + f.x * d.z);
    let q = turned(p) + Vec3::new(f.z, 0.0, f.w);
    let off = turned(surface) * g.floor.w;
    let d = turned(n);
    let k = d * d;
    let k = (k - LEAST).max(Vec3::ZERO);
    let k = k / k.element_sum().max(1e-6);
    let face = Vec3::new(0.0, 2.0, 4.0) + Vec3::select(d.cmplt(Vec3::ZERO), Vec3::ONE, Vec3::ZERO);
    let size = g.size.xyz();
    let rows = size.y + 2.0;
    let height = rows * 6.0 * g.size.w;
    let low = Vec3::new(size.x * 0.5, g.middle.w + 0.5, size.z * 0.5) - 1.0;
    let high = size - 3.0 - low;
    let (mut rgb, mut left) = (Vec3::ZERO, 1.0f32);
    for i in 0..g.size.w as usize {
        let first = g.first[i];
        let c = (q - g.middle.xyz()) * first.w + off;
        let edge = (c + low).min(high - c) / Vec3::from(FADE);
        let w = left * edge.min_element().clamp(0.0, 1.0);
        if w <= 0.0 {
            continue;
        }
        let u = (q - first.xyz()) * first.w + off;
        let wrap = g.wrap[i];
        let mut row = u.y + wrap.y;
        if row >= size.y {
            row -= size.y;
        }
        let t = Vec3::new(
            (u.x + wrap.x + 0.5) / size.x,
            (wrap.w + 1.0 + row + 0.5) / height,
            (u.z + wrap.z + 0.5) / size.z,
        );
        for a in 0..3 {
            if w * k[a] > 0.0 {
                let band = Vec3::Y * (face[a] * rows / height);
                rgb += w * k[a] * card.sample(t + band);
            }
        }
        left -= w;
        if left <= 0.0 {
            break;
        }
    }
    let there = 1.0 - left;
    let light = (rgb / there.max(1e-6)).max(g.floor.xyz()) * g.share.xyz();
    light.extend(there * most)
}

const KEY: TileKey = TileKey { x: 0, z: 0 };
/// The ground's height in [`town`].
const Y: f32 = 500.0;
const SMALL: Size = Size {
    grid: GridSpec {
        cells: &[2.0, 8.0],
        probes: [30, 12, 30],
        below: 4,
        ..GridSpec::DESKTOP
    },
    reach: Reach::BROWSER,
};

/// Flat grass with two long houses 4 m apart (an alley from west to east
/// between z = 510 and 514) and a bridge 6 m over the ground at x = 580.
fn town() -> WorldPackage {
    use ocw_world::bridges::{Bridge, BridgeMaterial, BridgeSource, BridgeStructure, Railing};
    let mut p = ocw_world::woods::fixture::wood_package();
    let n = 101u32;
    p.samples = n;
    p.landuse = None;
    p.look = Default::default();
    p.tiles = BTreeMap::from([(
        KEY,
        Tile {
            key: KEY,
            heights: vec![Y; (n * n) as usize],
            roads: Vec::new(),
        },
    )]);
    let house = |z: f32| Building {
        kind: BuildingKind::House,
        outline: vec![[440.0, z], [490.0, z], [490.0, z + 10.0], [440.0, z + 10.0]],
        holes: Vec::new(),
        base_y: Y - 0.5,
        eave_y: Y + 10.0,
        roof: Roof::Flat,
        tags: Default::default(),
        parts: Default::default(),
    };
    p.buildings = Some(BTreeMap::from([(KEY, vec![house(500.0), house(514.0)])]));
    p.bridges = Some(BTreeMap::from([(
        KEY,
        vec![Bridge {
            edge: ocw_world::graph::EdgeId(1),
            osm_way: 1,
            structure: BridgeStructure::Beam,
            material: BridgeMaterial::Concrete,
            source: BridgeSource::Tagged,
            railing: Railing::Rail,
            width_m: 9.0,
            deck_m: 0.8,
            points: vec![[540.0, Y + 6.0, 512.0], [620.0, Y + 6.0, 512.0]],
            abutment_foot_y: [Y - 1.0; 2],
            piers: Vec::new(),
            arches: Vec::new(),
            rails: None,
        }],
    )]));
    p
}

fn noon() -> Feed {
    Feed {
        towards: Vec3::new(0.2, 0.75, 0.6).normalize(),
        key: Vec3::new(9000.0, 8500.0, 7600.0),
        sky: Vec3::new(1700.0, 2000.0, 2500.0),
        overcast: 0.0,
        flat: Vec3::splat(2000.0),
        floor: Vec3::splat(150.0),
    }
}

fn order(pkg: &Arc<WorldPackage>, feed: &Feed, at: Vec3, dt: f32, budget: Budget) -> Order {
    Order {
        pkg: pkg.clone(),
        look: Arc::default(),
        look_version: 0,
        scene: 1,
        at: at.as_dvec3().to_array(),
        light: lighting(feed, feed.towards, Default::default(), &mut None),
        dt,
        budget,
    }
}

/// Everything measured and shown for a rider at `at`: what the shaders get.
fn settled(
    e: &mut Engine,
    card: &mut Card,
    pkg: &Arc<WorldPackage>,
    feed: &Feed,
    at: Vec3,
) -> LightGridUniform {
    let mut shown = Shown::default();
    for _ in 0..80 {
        shown = e.step(&order(pkg, feed, at, 0.1, Budget::Probes(1 << 20)));
        card.write(&shown.patches);
    }
    assert_eq!((shown.stats.waiting, shown.mix), ([0, 0], 1.0));
    LightGridUniform::new(&shown, &SMALL, &Frame::IDENTITY, feed, 1.0)
}

/// Under a turned and shifted drawn world and over the seams of the
/// windows, through the patches and the uniform alone, the shader reads
/// what the grid says.
#[test]
fn the_card_reads_what_the_grid_shows() {
    let (pkg, feed) = (Arc::new(town()), noon());
    let (mut e, mut card) = (Engine::new(SMALL), Card::new(&SMALL));
    settled(
        &mut e,
        &mut card,
        &pkg,
        &feed,
        Vec3::new(470.0, 501.2, 512.0),
    );
    let at = Vec3::new(497.0, 501.2, 519.0);
    let mut shown = Shown::default();
    for _ in 0..40 {
        shown = e.step(&order(&pkg, &feed, at, 0.1, Budget::Probes(1 << 20)));
        card.write(&shown.patches);
    }
    // The package lies turned and far away in the drawn world.
    let member = Frame {
        scale_x: 1.0,
        rotation: 0.05,
        offset: [31_000.0, -12_000.0],
    };
    let u = LightGridUniform::new(&shown, &SMALL, &member.inverse(), &feed, 1.0);
    let mut inside = 0;
    for i in 0..600 {
        let f = |k: u32| (i as f32 * 0.1031 * k as f32).fract() - 0.5;
        let q = at + Vec3::new(f(1) * 260.0, f(3) * 60.0, f(7) * 260.0);
        let n = Vec3::new(f(2), f(5), f(11)).normalize_or(Vec3::Y);
        let to = |v: Vec3, place: bool| {
            let p = [f64::from(v.x), f64::from(v.z)];
            let d = if place {
                member.apply(p)
            } else {
                member.turn(p)
            };
            Vec3::new(d[0] as f32, v.y, d[1] as f32)
        };
        let got = read(&u, &card, to(q, true), to(n, false), to(n, false));
        let local = e.map().local(q.as_dvec3().to_array());
        let want = e.grid().shade(local, n, SMALL.grid.lift);
        assert!((got.w - want.weight).abs() < 0.01, "{q}: {got} {want:?}");
        if want.weight < 0.05 {
            continue;
        }
        inside += 1;
        let light = Vec3::from(want.rgb).max(feed.floor) / feed.flat;
        assert!(
            (got.xyz() - light).abs().max_element() < 0.02 * light.max_element() + 0.01,
            "{q} {n}: {got} {light}"
        );
    }
    assert!(inside > 100, "{inside}");
}

/// Spots on the bigger triangles of a mesh that stands at `o`, and which way
/// they face.
fn faces(m: &crate::package::MeshArrays, o: Vec3) -> Vec<(Vec3, Vec3)> {
    let (triangles, _) = m.indices.as_chunks::<3>();
    triangles
        .iter()
        .filter_map(|t| {
            let [a, b, c] = t.map(|i| o + Vec3::from(m.positions[i as usize]));
            let area = (b - a).cross(c - a);
            let n = Vec3::from(m.normals[t[0] as usize]);
            // Spots all over a triangle, away from its edges.
            let spots = (1..9).flat_map(|i| (1..10 - i).map(move |j| (i, j)));
            (area.length() > 1.0).then(|| {
                spots.map(move |(i, j)| {
                    let (u, v) = (i as f32 * 0.1, j as f32 * 0.1);
                    (a + (b - a) * u + (c - a) * v, n)
                })
            })
        })
        .flatten()
        .collect()
}

/// The walls and decks as they are drawn, against the exact light: neither
/// the sun behind a wall nor the one on a deck shines through it.
#[test]
fn no_light_leaks_through_a_wall_or_a_deck_as_drawn() {
    let (pkg, feed) = (Arc::new(town()), noon());
    let t = crate::package::build_tile_meshes(&pkg, KEY).unwrap();
    let mut walls = Vec::new();
    for h in &t.houses.near {
        walls.extend(faces(&h.mesh, h.origin.into()));
    }
    // The alley's two walls, and the bridge's underside (not its rails').
    let alley: Vec<_> = walls
        .into_iter()
        .filter(|(p, n)| {
            (509.5..514.5).contains(&p.z)
                && n.z.abs() > 0.95
                && (n.z > 0.0) == (p.z < 512.0)
                && (445.0..485.0).contains(&p.x)
                && (Y + 0.7..Y + 9.0).contains(&p.y)
        })
        .collect();
    let deck: Vec<_> = faces(&t.bridges, Vec3::ZERO)
        .into_iter()
        .filter(|(p, n)| {
            n.y < -0.95 && (560.0..600.0).contains(&p.x) && (Y + 4.0..Y + 6.0).contains(&p.y)
        })
        .collect();
    for (what, spots, at) in [
        ("alley", alley, Vec3::new(465.0, Y + 1.2, 512.0)),
        ("deck", deck, Vec3::new(580.0, Y + 1.2, 512.0)),
    ] {
        assert!(spots.len() >= 8, "{what}: {}", spots.len());
        let (mut e, mut card) = (Engine::new(SMALL), Card::new(&SMALL));
        let u = settled(&mut e, &mut card, &pkg, &feed, at);
        let light = lighting(&feed, feed.towards, Default::default(), &mut None);
        let exact = Tracer::new(e.map(), light);
        let flat = lum(feed.flat.to_array());
        let (mut sum, mut want_sum, mut n) = (0.0, 0.0, 0.0);
        for (i, (p, normal)) in spots.iter().enumerate().step_by(spots.len().div_ceil(60)) {
            let got = read(&u, &card, *p, *normal, *normal);
            assert!(got.w > 0.999, "{what} {p}");
            let got = lum((got.xyz() * feed.flat).to_array()) / flat;
            let local = e.map().local(p.as_dvec3().to_array());
            // The map's walls stand up to a cell off the drawn ones.
            let o = local + normal * 1.0;
            let want = exact.on(o, *normal, 1024, i as u64).value() / flat;
            // What leaks shows where it should be dark; high up in the alley,
            // where the sun shines on the wall opposite, light changes fast.
            let most = want * 1.15 + 0.1;
            assert!(got < most, "{what} {p} {normal}: {got} of {want}");
            sum += got;
            want_sum += want;
            n += 1.0;
        }
        let (got, want) = (sum / n, want_sum / n);
        println!("{what}: {got:.3}, exact {want:.3} of the flat light at {n} spots");
        assert!((got - want).abs() < 0.08, "{what}: {got} {want}");
    }
}

/// The ambient light of a surface as `terrain_shadow::ambient` mixes it.
fn drawn(u: &LightGridUniform, card: &Card, far: &Hemisphere, p: Vec3, n: Vec3) -> f32 {
    let g = read(u, card, p, n, n);
    let light = far.factor(n.y, 1.0).lerp(g.xyz(), g.w);
    lum(light.to_array())
}

fn beyond(feed: &Feed) -> Hemisphere {
    Hemisphere::new(
        &Sources {
            flat: feed.flat,
            sky: feed.sky,
            sun: feed.key * feed.towards.y,
            floor: feed.floor,
        },
        &Ground::default(),
    )
}

/// Riding along the alley at 12 m/s the light on the walls, the ground and
/// the bridge changes in no frame by more than the eye passes over: not
/// when the grid moves on by a cell, not when probes are new.
#[test]
fn the_picture_does_not_jump_when_the_grid_moves() {
    let (pkg, feed) = (Arc::new(town()), noon());
    let far = beyond(&feed);
    let (mut e, mut card) = (Engine::new(SMALL), Card::new(&SMALL));
    let start = Vec3::new(440.0, Y + 1.2, 512.0);
    settled(&mut e, &mut card, &pkg, &feed, start);
    let mut spots = Vec::new();
    for i in 0..60 {
        let x = 400.0 + i as f32 * 4.0;
        spots.push((Vec3::new(x, Y, 512.0), Vec3::Y));
        spots.push((Vec3::new(x, Y, 530.0), Vec3::Y));
        if (440.0..490.0).contains(&x) {
            spots.push((Vec3::new(x, Y + 3.0, 510.0), Vec3::Z));
            spots.push((Vec3::new(x, Y + 3.0, 514.0), Vec3::NEG_Z));
        }
        if (540.0..620.0).contains(&x) {
            spots.push((Vec3::new(x, Y + 5.0, 512.0), Vec3::NEG_Y));
        }
    }
    let mut last: Vec<f32> = Vec::new();
    let mut moved = 0;
    let mut place = Vec4::ZERO;
    for frame in 0..600 {
        let at = start + Vec3::X * (frame as f32 * 0.2);
        let shown = e.step(&order(&pkg, &feed, at, 1.0 / 60.0, Budget::Probes(48)));
        card.write(&shown.patches);
        let u = LightGridUniform::new(&shown, &SMALL, &Frame::IDENTITY, &feed, 1.0);
        moved += u32::from(u.first[0] != place);
        place = u.first[0];
        let now: Vec<f32> = spots
            .iter()
            .map(|(p, n)| drawn(&u, &card, &far, *p, *n))
            .collect();
        for ((a, b), (p, n)) in last.iter().zip(&now).zip(&spots) {
            assert!((a - b).abs() < 0.035, "frame {frame} {p} {n}: {a} {b}");
        }
        last = now;
    }
    assert!(moved > 50, "{moved}");
}

/// From the rider to beyond the grid the light on open land changes without
/// a line, and ends as the hemisphere's.
#[test]
fn the_edge_fades_into_the_light_beyond() {
    let (pkg, feed) = (Arc::new(town()), noon());
    let far = beyond(&feed);
    let (mut e, mut card) = (Engine::new(SMALL), Card::new(&SMALL));
    let at = Vec3::new(500.0, Y + 1.2, 700.0);
    let u = settled(&mut e, &mut card, &pkg, &feed, at);
    for n in [Vec3::Y, Vec3::X, Vec3::NEG_Z] {
        let mut last = None;
        let mut weights = Vec::new();
        for i in 0..200 {
            let p = at.with_y(Y + 0.1) + Vec3::X * i as f32;
            weights.push(read(&u, &card, p, n, n).w);
            let now = drawn(&u, &card, &far, p, n);
            if let Some(last) = last {
                let step: f32 = now - last;
                assert!(step.abs() < 0.025, "{n} {i} m: {last} {now}");
            }
            last = Some(now);
        }
        assert_eq!((weights[0], weights[199]), (1.0, 0.0));
    }
    // Without the grid the light is the one beyond, to the bit.
    let off = LightGridUniform::default();
    let p = at.with_y(Y);
    let want = lum(far.factor(1.0, 1.0).to_array());
    assert_eq!(drawn(&off, &card, &far, p, Vec3::Y), want);
}

/// The 12 places with exact light (spec 4.6.6): the flat light, the
/// hemisphere and the grid as drawn.
#[test]
fn it_is_nearer_the_exact_light_than_the_hemisphere() {
    let dir =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../ocw-world/tests/fixtures/light");
    let table = std::fs::read_to_string(dir.join("reference.csv")).unwrap();
    let places = ocw_world::light::places::read(&table).unwrap();
    let one = |p: &ocw_world::light::places::Place| {
        let file = std::fs::read(dir.join(format!("{}.map", p.map))).unwrap();
        let m = ocw_world::light::LightMap::unpack(&file).unwrap();
        let mean = Vec3::from(p.light.sky.mean());
        let key = p.light.key.map_or(Vec3::ZERO, |k| Vec3::from(k.white));
        let up = p.light.key.map_or(0.0, |k| k.dir.y.max(0.0));
        let feed = Feed {
            flat: mean,
            floor: Vec3::ZERO,
            ..default()
        };
        let sources = Sources {
            flat: mean,
            sky: mean,
            sun: key * up,
            floor: Vec3::ZERO,
        };
        let far = Hemisphere::new(&sources, &crate::hemisphere::tests::ground_at(&m, p));
        let mut g = LightGrid::new(SMALL.grid);
        while g.work(&m, &p.light, p.rows[0].at, 4096).probes > 0 {}
        g.blend(&p.light, 0.1, usize::MAX);
        let mut card = Card::new(&SMALL);
        // (A little at a time: the grid does not count yet.)
        loop {
            let patches = g.take_patches();
            if patches.is_empty() {
                break;
            }
            card.write(&patches);
        }
        let shown = Shown {
            views: g.views().collect(),
            middle: g.middle(),
            ..default()
        };
        let u = LightGridUniform::new(&shown, &SMALL, &Frame::IDENTITY, &feed, 1.0);
        let mut off = [0.0f32; 3];
        let mut lines = String::new();
        for r in &p.rows {
            let sun = f32::from(p.name != "street-shade");
            // The table's free points are read at their place, not off a
            // surface.
            let free = !["road", "wall", "ceiling"].contains(&r.surface.as_str());
            let lift = if free { Vec3::ZERO } else { r.normal };
            let s = read(&u, &card, r.at, lift, r.normal);
            assert!(s.w > 0.999, "{} {}", p.name, r.surface);
            // In the air beside the road, as stage L2 compares it.
            let h = match r.surface.as_str() {
                "down" => far.ground + far.sun * sun,
                _ => far.factor(r.normal.y, sun),
            };
            let h = lum((h * mean).to_array()) / r.flat;
            let got = lum((s.xyz() * mean).to_array()) / r.flat;
            let want = lum(r.rgb) / r.flat;
            lines += &format!(
                "{:14}{:9} exact {want:.2} hemisphere {h:.2} grid {got:.2}\n",
                p.name, r.surface
            );
            for (o, v) in off.iter_mut().zip([1.0, h, got]) {
                *o += (v - want).powi(2);
            }
        }
        (p.name.clone(), off, p.rows.len() as f32, lines)
    };
    let found: Vec<_> = std::thread::scope(|s| {
        let work: Vec<_> = places.iter().map(|p| s.spawn(|| one(p))).collect();
        work.into_iter().map(|w| w.join().unwrap()).collect()
    });
    let (mut all, mut n) = ([0.0f32; 3], 0.0);
    for (name, off, k, lines) in found {
        print!("{lines}");
        let [f, h, g] = off.map(|v| (v / k).sqrt());
        println!("{name:14} rms flat {f:.3}, hemisphere {h:.3}, grid {g:.3}");
        assert!(g < 0.08, "{name}: {g}");
        all = std::array::from_fn(|i| all[i] + off[i]);
        n += k;
    }
    let [flat, hemisphere, grid] = all.map(|v| (v / n).sqrt());
    println!("all: rms flat {flat:.3}, hemisphere {hemisphere:.3}, grid {grid:.3}");
    assert!(grid < 0.15 * hemisphere, "{grid} {hemisphere}");
}

/// A neighbour tile that comes later is taken in, a new look colours the
/// squares anew, another scene starts from nothing, and with nothing new
/// nothing is sent.
#[test]
fn the_engine_follows_tiles_looks_and_scenes() {
    let mut west = town();
    west.tiles.insert(
        TileKey { x: 1, z: 0 },
        Tile {
            key: TileKey { x: 1, z: 0 },
            heights: vec![Y; 101 * 101],
            roads: Vec::new(),
        },
    );
    let (all, alone) = (Arc::new(west), Arc::new(town()));
    let feed = noon();
    let at = Vec3::new(950.0, Y + 1.2, 512.0);
    let mut e = Engine::new(SMALL);
    let go = |e: &mut Engine, o: &Order| {
        let mut sent = 0;
        let mut s = Shown::default();
        for _ in 0..60 {
            s = e.step(o);
            sent += s.patches.iter().map(|p| p.texels.len()).sum::<usize>();
        }
        (s, sent)
    };
    let o = order(&alone, &feed, at, 0.1, Budget::Probes(1 << 20));
    let (s, _) = go(&mut e, &o);
    // 2 × 3 blocks of 125 m and the tile.
    assert_eq!(s.stats.squares, [7, 7]);
    let mut o = Order { pkg: all, ..o };
    let (s, sent) = go(&mut e, &o);
    assert_eq!(s.stats.squares, [11, 11]);
    assert!(sent > 0);
    // Settled: nothing is made and nothing is sent.
    let (s, sent) = go(&mut e, &o);
    assert_eq!((s.stats.waiting, sent), ([0, 0], 0));
    // Snowy white materials.
    let white = LightLook {
        palette: Some(vec![[1.0; 3]; 32]),
        ..Default::default()
    };
    let up = |e: &Engine| {
        let p = e.map().local(at.as_dvec3().to_array());
        e.grid().shade(p, Vec3::NEG_Y, 0.0).rgb[1]
    };
    let before = up(&e);
    (o.look, o.look_version) = (Arc::new(white), 1);
    go(&mut e, &o);
    println!("from below: {before} then {}", up(&e));
    // The other place takes over softly, and only when the card has all of
    // it.
    o.scene = 2;
    o.dt = 0.01;
    let (mut s, mut all, mut most) = (e.step(&o), 0, 0);
    while s.mix == 0.0 {
        let n = s.patches.iter().map(|p| p.texels.len()).sum::<usize>();
        (all, most) = (all + n, most.max(n));
        s = e.step(&o);
    }
    assert!(s.mix < 0.02);
    assert!(
        all >= layout(&SMALL).texels(),
        "the whole texture at a start"
    );
    assert!(most < all / 2, "{most} at once of {all}");
    o.dt = 0.1;
    // By the clock it comes to the same, in small steps.
    let mut e = Engine::new(SMALL);
    o.budget = Budget::Time(Duration::from_millis(3));
    let mut steps = 0;
    while e.step(&o).mix < 1.0 {
        steps += 1;
        assert!(steps < 20_000);
    }
    assert!(steps > 3);
}

/// The switch, the state and the numbers for the shaders through the ride's
/// own systems; off, nothing is computed, sent or kept.
#[test]
fn the_switch_turns_everything_on_and_off() {
    let mut view = RideView::new(ocw_world::Route::test_loop());
    view.guided_camera = Some(crate::GuidedCamera {
        eye: [465.0, f64::from(Y) + 1.2, 512.0],
        look: [1.0, 0.0, 0.0],
        velocity: [0.0; 2],
    });
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, AssetPlugin::default()))
        .init_asset::<bevy::shader::Shader>()
        .add_plugins(crate::console::ConsoleCorePlugin)
        .add_plugins(LightGridPlugin)
        .insert_resource(bevy::time::TimeUpdateStrategy::ManualDuration(
            Duration::from_millis(100),
        ))
        .insert_resource(PackageWorld::single(Arc::new(town())))
        .insert_resource(noon())
        .insert_resource(view);
    let grid = |app: &App| app.world().resource::<WorldGlobals>().grid;
    let say = |app: &mut App, c: &str| {
        app.world_mut()
            .resource_mut::<crate::console::ConsoleState>()
            .queue(c);
        app.update();
    };
    const { assert!(DEFAULT_ON, "decided on the pictures and the cost") };
    assert!(app.world().resource::<GridLight>().on);
    say(&mut app, "light.grid off");
    app.world_mut().resource_mut::<GridLight>().supported = Some(true);
    app.update();
    assert_eq!(grid(&app), LightGridUniform::default());
    assert!(app.world().resource::<GridLight>().runner.is_none());
    say(&mut app, "light.grid on");
    // A run with a fixed step makes pictures: it is there at once, in full.
    for _ in 0..2 {
        app.update();
    }
    assert_eq!(grid(&app).share.w, 1.0);
    assert!(app.world().resource::<GridLight>().in_pictures());
    let u = grid(&app);
    assert_eq!(u.size, Vec4::new(48.0, 16.0, 48.0, 3.0));
    assert!(app.world().resource::<GridLight>().sent > 2 << 20);
    say(&mut app, "light.grid 40");
    app.update();
    assert_eq!(grid(&app).share.w, 0.4);
    // The drawn world turns under it: only the frame changes.
    say(&mut app, "light.grid off");
    app.update();
    assert_eq!(grid(&app), LightGridUniform::default());
    assert!(app.world().resource::<GridLight>().runner.is_none());
    say(&mut app, "light.grid 100");
    // Not at Low, not in a headset, not where the card cannot.
    app.insert_resource(crate::quality::RenderQuality(
        crate::quality::QualityPreset::of(crate::quality::QualityLevel::Low),
    ));
    app.update();
    app.update();
    assert!(app.world().resource::<GridLight>().runner.is_none());
}

#[test]
fn only_strong_enough_cards_get_it() {
    // WebGL 2: no storage buffers, 16 textures.
    assert!(!enough(0, 16));
    assert!(!enough(8, 15));
    // What WebGPU promises.
    assert!(enough(8, 16));
    use crate::quality::{QualityLevel, QualityPreset, RenderQuality, ShadowMapCap};
    let at = |l| RenderQuality(QualityPreset::of(l));
    for l in QualityLevel::NAMED {
        let on = matches!(l, QualityLevel::Medium | QualityLevel::High);
        assert_eq!(wanted(Some(&at(l)), None, false), on, "{l}");
        assert!(!wanted(Some(&at(l)), None, true));
        assert!(!wanted(
            Some(&at(l)),
            Some(&ShadowMapCap(Some(1024))),
            false
        ));
    }
    assert_eq!(parse_state("off"), Ok(Set::On(false)));
    assert_eq!(parse_state("55%"), Ok(Set::Percent(55.0)));
    assert!(parse_state("120").is_err() && parse_state("much").is_err());
}

/// The ground's shader is the fullest: Bevy's view binds two shadow maps and
/// a look-up table, the standard material six pictures.
#[test]
fn the_grounds_textures_fit() {
    let count = |s: &str| {
        s.lines()
            .filter(|l| l.trim_start().starts_with("var ") && l.contains(": texture_"))
            .count()
    };
    let own = count(include_str!("../ground.wesl"));
    let shadow = count(include_str!("../terrain_shadow.wesl"));
    let grid = count(include_str!("../light_grid.wesl"));
    assert_eq!((own, shadow, grid), (5, 1, 1));
    let bevy = 3 + 6;
    assert_eq!((bevy + own + shadow + grid) as u32, GROUND_TEXTURES);
}

/// The shader says what [`read`] does, the surfaces ask it in one place, and
/// nothing here can change a material.
#[test]
fn the_shader_follows_the_twin() {
    let s = include_str!("../light_grid.wesl");
    let [a, b, c] = FADE;
    for line in [
        &format!("const FADE: vec3<f32> = vec3<f32>({a:.1}, {b:.1}, {c:.1});"),
        &format!("const LEAST: f32 = {LEAST:.2};"),
        "k = max(k - LEAST, vec3<f32>(0.0));",
        &format!("@binding({})", gpu::TEXTURE),
        &format!("@binding({})", gpu::SAMPLER),
        "let q = vec3<f32>(f.x * p.x + f.y * p.z + f.z, p.y, -f.y * p.x + f.x * p.z + f.w);",
        "let u = (q - first.xyz) * first.w + off;",
        "let edge = min(c + low, high - c) / FADE;",
        "let high = size - 3.0 - low;",
        "(wrap.w + 1.0 + row + 0.5) / height",
        "max(rgb / max(there, 1e-6), world.grid.floor.rgb) * world.grid.share.rgb",
    ] {
        assert!(s.contains(line), "{line}");
    }
    let t = include_str!("../terrain_shadow.wesl");
    assert!(t.contains("light = mix(light, grid.rgb * bare, grid.a);"));
    // The canopy's shade is taken out of the ground's colour only where it
    // was put in, and only for the grid's light.
    let g = include_str!("../ground.wesl");
    assert!(g.contains("albedo = albedo * canopy;"));
    assert!(g.contains("bare = mix(1.0 / max(canopy, 0.1), 1.0, t);"));
    assert!(g.contains("wet::lit_bare(pbr_input, film, bare)"));
    for code in [include_str!("../light_grid.rs"), include_str!("gpu.rs")] {
        assert!(!code.contains("Assets<"), "no asset is touched");
    }
}
