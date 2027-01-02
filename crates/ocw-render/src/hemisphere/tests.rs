use super::*;
use bevy::light::GlobalAmbientLight;
use ocw_sky::light::{DAY_AMBIENT, DEFAULT_NIGHT_FLOOR, light};
use ocw_world::light::LightMap;
use ocw_world::light::ray::Crowns;
use ocw_world::terrain_shadow::{HeightGrid, ShadowLines, shadow_lines};

use crate::sky::{SkyPlugin, SkyView};
use crate::weather::tests::view_of;

fn lum(c: Vec3) -> f32 {
    c.dot(LUMA)
}

/// The sources of a clear sky with the sun at `el` degrees, as
/// `sky::apply_sky` fills them.
fn clear(el: f64) -> Sources {
    let l = light(el, DEFAULT_NIGHT_FLOOR);
    let flat = Vec3::from(l.ambient_rgb);
    Sources {
        flat: flat * l.ambient,
        sky: Vec3::from(sky_colour(l.ambient_rgb)) * l.ambient,
        sun: on_level(
            l.sun_lux,
            Vec3::from(l.sun_rgb),
            el.to_radians().sin() as f32,
        ),
        floor: flat * night_floor(DEFAULT_NIGHT_FLOOR, l.ev100),
    }
}

const MEADOW: Ground = Ground {
    albedo: Vec3::new(0.18, 0.19, 0.06),
    trees: 0.0,
};
const SNOW: Ground = Ground {
    albedo: Vec3::new(0.86, 0.89, 0.93),
    trees: 0.0,
};

/// Level ground keeps its brightness at every sun height, whatever lies
/// around it: fitted colours and exposures stay valid.
#[test]
fn level_ground_keeps_its_brightness() {
    for el in [-30.0, -8.0, -3.0, 0.0, 5.0, 20.0, 45.0, 64.0] {
        for g in [MEADOW, SNOW] {
            let s = clear(el);
            let c = Hemisphere::new(&s, &g).factor(1.0, 1.0) * s.flat;
            assert!((lum(c) / lum(s.flat) - 1.0).abs() < 0.01, "{el}: {c}");
        }
    }
}

/// An open meadow at noon: upright and overhanging things are within
/// 0.3 EV of the flat light, and green from below.
#[test]
fn a_meadow_at_noon_is_as_bright_as_before() {
    let s = clear(62.0);
    let h = Hemisphere::new(&s, &MEADOW);
    let side = lum(h.factor(0.0, 1.0) * s.flat) / lum(s.flat);
    assert!((side.log2()).abs() < 0.3, "{side}");
    let down = h.factor(-1.0, 1.0);
    assert!(down.y > 2.0 * down.z, "{down}");
    // Shade is blue by day.
    assert!(h.sky.z > 1.1 && h.sky.x < 0.95, "{}", h.sky);
}

/// Bright ground lights things from below, dark ground does not; in the
/// mountains' shadow the sun's part is gone.
#[test]
fn snow_shines_back_and_a_mountains_shadow_ends_it() {
    let s = clear(25.0);
    let snow = Hemisphere::new(&s, &SNOW);
    let meadow = Hemisphere::new(&s, &MEADOW);
    let up = |h: &Hemisphere, sun| lum(h.factor(-0.3, sun));
    assert!(up(&snow, 1.0) > 2.0 * up(&meadow, 1.0));
    assert!(up(&snow, 0.0) < 1.05 && up(&meadow, 0.0) < 0.7);
}

/// The rider's night brightness is the least light from every side, at
/// dusk, at night and in a forest.
#[test]
fn no_side_falls_below_the_night_brightness() {
    let wood = Ground {
        trees: 1.0,
        ..MEADOW
    };
    for tenth in -300..=300 {
        let s = clear(f64::from(tenth) / 10.0);
        let h = Hemisphere::new(&s, &wood);
        for up in [-1.0, -0.5, 0.0, 1.0] {
            let c = lum(h.factor(up, 0.0) * s.flat);
            assert!(
                c >= 0.99 * lum(s.floor),
                "{tenth} {up}: {c} under {}",
                s.floor
            );
        }
    }
    // Deep in the night all sides get the floor: the flat light of before.
    let h = Hemisphere::new(&clear(-30.0), &wood);
    for up in [-1.0, 0.0, 1.0] {
        let f = h.factor(up, 1.0);
        assert!((f - Vec3::ONE).abs().max_element() < 0.02, "{up}: {f}");
    }
}

/// From day to night no side jumps in brightness as displayed.
#[test]
fn dusk_is_even() {
    let shown = |tenth: i32, up: f32| {
        let el = f64::from(tenth) / 10.0;
        let s = clear(el);
        let ev = light(el, DEFAULT_NIGHT_FLOOR).ev100;
        lum(Hemisphere::new(&s, &MEADOW).factor(up, 1.0) * s.flat) * (-ev).exp2()
    };
    for up in [-1.0, 0.0] {
        for t in -200..200 {
            let step = (shown(t + 1, up) / shown(t, up)).log2().abs();
            assert!(step < 0.12, "{t} {up}: {step} EV in 0.1 degrees");
        }
    }
}

/// The measured colour of the ground around a place's first point, as the
/// tiles' colour maps give it: the ground and the crowns over it.
pub(crate) fn ground_at(m: &LightMap, p: &ocw_world::light::places::Place) -> Ground {
    let at = p.rows[0].at;
    let (mut mean, mut trees, mut n) = (Vec3::ZERO, 0.0, 0.0);
    for k in -14..=14 {
        for i in -14..=14 {
            let o = at + Vec3::new(i as f32 * 5.0, 200.0, k as f32 * 5.0);
            let s = m.trace(o, Vec3::NEG_Y, 1000.0, Crowns::Thin);
            let Some(h) = s.hit else { continue };
            let w = weight(5.0 * (i as f32).hypot(k as f32));
            mean += Vec3::from(p.light.weather.reflectance(&h, o.y - h.t)) * w;
            trees += (1.0 - s.through) * w;
            n += w;
        }
    }
    Ground {
        albedo: mean / n,
        trees: trees / n,
    }
}

/// Against the exact light of the 12 places (spec 4.6.6): nearer to it
/// than the flat light over snow and in the forests, and over all of them.
/// The table's free points cast no shadow on the ground, so theirs is taken
/// without [`OWN_SHADE`]; a ceiling's with it.
#[test]
fn it_is_nearer_the_exact_light_than_the_flat_one() {
    let dir =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../ocw-world/tests/fixtures/light");
    let table = std::fs::read_to_string(dir.join("reference.csv")).unwrap();
    let (mut ours, mut flat, mut n) = (0.0, 0.0, 0);
    let mut worse = Vec::new();
    for p in ocw_world::light::places::read(&table).unwrap() {
        let file = std::fs::read(dir.join(format!("{}.map", p.map))).unwrap();
        let g = ground_at(&LightMap::unpack(&file).unwrap(), &p);
        let mean = Vec3::from(p.light.sky.mean());
        let s = Sources {
            flat: mean,
            sky: mean,
            sun: p
                .light
                .key
                .map_or(Vec3::ZERO, |k| Vec3::from(k.white) * k.dir.y.max(0.0)),
            floor: Vec3::ZERO,
        };
        let h = Hemisphere::new(&s, &g);
        let (mut place, mut before) = (0.0, 0.0);
        for r in &p.rows {
            // The street and the gorge in the morning shade have no sun.
            let sun = f32::from(p.name != "street-shade");
            let factor = match r.surface.as_str() {
                "down" => h.ground + h.sun * sun,
                _ => h.factor(r.normal.y, sun),
            };
            let got = lum(factor * s.flat) / r.flat;
            let want = lum(Vec3::from(r.rgb)) / r.flat;
            place += (got - want).powi(2);
            before += (1.0 - want).powi(2);
            println!("{:14}{:9} {want:.2} got {got:.2}", p.name, r.surface);
        }
        let k = p.rows.len() as f32;
        println!(
            "{:14} rms {:.2}, flat {:.2}; ground {:.2} {:.2} {:.2}, trees {:.2}",
            p.name,
            (place / k).sqrt(),
            (before / k).sqrt(),
            g.albedo.x,
            g.albedo.y,
            g.albedo.z,
            g.trees
        );
        let nearer = [
            "snow-field",
            "moonlit-snow",
            "forest-summer",
            "forest-winter",
        ];
        if nearer.contains(&p.name.as_str()) && place > 0.5 * before {
            worse.push(p.name.clone());
        }
        ours += place;
        flat += before;
        n += p.rows.len();
    }
    let (ours, flat) = ((ours / n as f32).sqrt(), (flat / n as f32).sqrt());
    println!("all: rms {ours:.3}, flat {flat:.3}");
    assert!(worse.is_empty(), "{worse:?}");
    assert!(ours < 0.75 * flat, "{ours} {flat}");
}

/// Riding from a meadow onto snow the light changes smoothly; a teleport
/// takes the new place's at once.
#[test]
fn the_ground_follows_the_rider_without_a_jump() {
    let mut l = HemisphereLight {
        sources: Some(clear(30.0)),
        ..default()
    };
    l.follow(Some(MEADOW), None, [0.0, 0.0], 0.02);
    assert_eq!(l.ground, MEADOW, "the first place at once");
    let mut last = lum(l.now().factor(0.0, 1.0));
    let first = last;
    for i in 1..=400 {
        l.follow(Some(SNOW), None, [f64::from(i) * 0.2, 0.0], 0.02);
        let now = lum(l.now().factor(0.0, 1.0));
        assert!(now >= last && now - last < 0.03, "{i}: {last} {now}");
        last = now;
    }
    assert!(last > 1.5 * first, "{first} {last}");
    l.follow(Some(MEADOW), None, [5000.0, 0.0], 0.02);
    assert_eq!(l.ground, MEADOW);
}

fn sky_at(hour: u32) -> SkyView {
    let zone = ocw_sky::Zone::get("Europe/Vaduz").unwrap();
    let (ms, _) = zone.instant((2026, 6, 21), (hour, 30, 0)).unwrap();
    let sky = ocw_sky::Sky::at(ms, &zone, ocw_sky::zone::DEFAULT_PLACE, 0.1);
    SkyView {
        hud: sky.hud_clock(),
        sky,
    }
}

/// Through the ride's own systems: the shares reach the shaders in the
/// frame of the ambient light they belong to; the ambient light itself
/// stays for everything without them; clouds are grey; a flash lights level
/// ground as before; the switch gives the flat light back.
#[test]
fn the_sky_hands_the_light_to_the_shaders() {
    let mut view = RideView::new(ocw_world::Route::test_loop());
    view.sky = Some(sky_at(13));
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, AssetPlugin::default()))
        .init_asset::<Mesh>()
        .init_asset::<StandardMaterial>()
        .insert_resource(view)
        .insert_resource(GlobalAmbientLight::default())
        .add_plugins(crate::console::ConsoleCorePlugin)
        .add_plugins(SkyPlugin);
    let globals = |app: &App| *app.world().resource::<WorldGlobals>();
    assert_eq!(globals(&app).sky_light, Vec4::new(1.0, 1.0, 1.0, 0.0));
    app.update();
    let g = globals(&app);
    assert!(
        g.sky_light.z > 1.1 && g.sky_light.x < 1.0,
        "{}",
        g.sky_light
    );
    assert!(g.ground_light.y < 0.4 && g.ground_sun.y > 0.2, "{g:?}");
    let ambient = app.world().resource::<GlobalAmbientLight>();
    assert!((ambient.brightness - DAY_AMBIENT).abs() < 0.12 * DAY_AMBIENT);
    // Clouds: no sun on the ground, a grey sky.
    app.world_mut().resource_mut::<RideView>().weather = Some(view_of("overcast"));
    app.update();
    let g = globals(&app);
    assert!(g.ground_sun.max_element() < 0.02, "{}", g.ground_sun);
    assert!(
        (g.sky_light.z - g.sky_light.x).abs() < 0.08,
        "{}",
        g.sky_light
    );
    // Night: the floor from every side.
    app.world_mut().resource_mut::<RideView>().weather = None;
    app.world_mut().resource_mut::<RideView>().sky = Some(sky_at(23));
    app.update();
    let g = globals(&app);
    assert!(g.ground_light.min_element().min(1.0) >= 0.0);
    assert!(g.ground_light.y > 0.5, "{}", g.ground_light);
    app.world_mut()
        .resource_mut::<crate::console::ConsoleState>()
        .queue("light.hemisphere off");
    app.update();
    app.update();
    let g = globals(&app);
    assert_eq!(g.sky_light, Vec4::new(1.0, 1.0, 1.0, 0.0));
    assert_eq!(g.ground_light, g.sky_light);
    assert_eq!(g.ground_sun, Vec4::ZERO);
}

/// A flash is as bright on level ground as the flat light was.
#[test]
fn a_flash_lights_level_ground_as_before() {
    let mut s = clear(-20.0);
    let flash = Vec3::from(light(-20.0, 0.1).ambient_rgb) * crate::weather::FLASH_AMBIENT;
    s.flat += flash;
    s.sky += flash;
    let h = Hemisphere::new(&s, &MEADOW);
    assert!((h.factor(1.0, 0.0) - Vec3::ONE).abs().max_element() < 0.01);
    assert!(lum(h.factor(0.0, 0.0)) > 0.5);
}

/// The shader says the same, and every world surface asks it once.
#[test]
fn the_shader_follows_the_twin() {
    let s = include_str!("../terrain_shadow.wesl");
    assert!(s.contains(&format!("const OWN_SHADE: f32 = {OWN_SHADE};")));
    assert!(s.contains("return mix(below, world.sky_light.rgb, 0.5 * n.y + 0.5);"));
    assert!(s.contains("world.ground_light.rgb + world.ground_sun.rgb * sun * own_shade"));
    assert!(s.contains("var light = sky_light(n, sun);"));
    assert!(
        s.contains("lit_in_sun(pbr, v, ambient(p, normalize(pbr.world_normal), pbr.N, v, 1.0))")
    );
    assert!(s.contains("input.diffuse_occlusion = input.diffuse_occlusion * light;"));
    // Wet surfaces change the light the hook gave them, not the flat one.
    let wet = include_str!("../wet.wesl");
    assert!(wet.contains("terrain_shadow::lit_in_sun(pbr, sun, light)"));
    assert!(wet.contains("change * ambient * light * pbr.diffuse_occlusion"));
}

/// Display adaptation on riders and buildings. The light grid and
/// hemisphere remain measurements of the scene before this step.
#[test]
fn green_bounce_keeps_its_brightness_and_a_little_of_its_colour() {
    // CPU twin of pbr_ambient.wesl, applied before the material colour.
    let adapt = |c: Vec3| {
        let excess = c.y - c.x.max(c.z);
        let amount = 0.8 * (excess / (c.y * 0.08).max(1e-6)).clamp(0.0, 1.0);
        c.lerp(Vec3::splat(lum(c)), amount)
    };
    for c in [
        Vec3::ZERO,
        Vec3::ONE,
        Vec3::new(0.92, 1.0, 1.25),  // open sky
        Vec3::new(1.0, 0.7, 0.3),    // low sun
        Vec3::new(0.26, 0.24, 0.20), // road
    ] {
        assert_eq!(adapt(c), c);
    }
    let skin = Vec3::new(0.52, 0.32, 0.22);
    for c in [
        Vec3::new(0.30, 0.33, 0.19), // under a rider above grass
        Vec3::new(0.44, 0.85, 0.28), // in tree shade
    ] {
        let light = adapt(c);
        assert!((lum(light) - lum(c)).abs() < 1e-6);
        let spill = |c: Vec3| c.y - c.x.max(c.z);
        assert!(spill(light) > 0.0 && spill(light) < 0.21 * spill(c));
        assert!((light * skin).x > (light * skin).y);
    }
    let shader = include_str!("../pbr_ambient.wesl");
    for line in [
        "let excess = light.g - max(light.r, light.b);",
        "let amount = 0.8 * saturate(excess / max(light.g * 0.08, 1e-6));",
        "let grey = dot(light, vec3<f32>(0.2126, 0.7152, 0.0722));",
        "return mix(light, vec3<f32>(grey), amount);",
    ] {
        assert!(shader.contains(line), "{line}");
    }
    let wet = include_str!("../wet.wesl");
    assert!(wet.contains("light = pbr_ambient::adapted_bounce(light);"));
}

/// The photo drawn over the ground near the roads counts as drawn: its mean
/// where it reaches, the plain ground elsewhere, never the fill.
#[test]
fn the_photo_colours_the_ground() {
    // A 100 m tile at 1 m: a red photo on the left half, a fill beyond.
    let n = 100usize;
    let mut level = Vec::with_capacity(n * n * 4);
    for i in 0..n * n {
        let photo = i % n < n / 2;
        level.extend(if photo {
            [200, 30, 30, 255]
        } else {
            [90, 90, 90, 0]
        });
    }
    let (half, size) = crate::ortho::half_level(
        &level,
        100,
        &std::array::from_fn(|i| linear([i as u8; 3])[0]),
    );
    assert_eq!(size, 50);
    let photo = PhotoColours::of(&crate::ortho::OrthoTexture {
        size: 100,
        levels: vec![level, half],
    });
    assert_eq!(photo.0.len(), CELLS * CELLS);
    let ground = GroundColours {
        origin: Vec2::ZERO,
        cell_m: 2.0,
        n: CELLS,
        cells: vec![[60, 120, 40, 0]; CELLS * CELLS],
        heights: vec![0.0; CELLS * CELLS],
    };
    let at = |x: f32, photo: Option<&PhotoColours>| {
        let mut m = Mean::default();
        ground.add(photo, Vec2::new(x, 50.0), &mut m);
        m.ground(&SurfaceWeather::default()).unwrap().albedo
    };
    let (left, right) = (at(0.0, Some(&photo)), at(100.0, Some(&photo)));
    assert!(left.x > 4.0 * left.y, "{left}");
    assert!(right.y > 2.0 * right.x, "{right}");
    let plain = at(100.0, None);
    assert!(plain.y > right.y && plain.x < right.x, "{plain} {right}");
}

/// A ridge 600 m high across the way, its evening shadow and the shadow of
/// its lines around `p`.
fn ridge(p: [f64; 2], frame: &ocw_world::world_set::Frame) -> (ShadowLines, ShadowWindow) {
    let grid = HeightGrid::sample([0.0, 0.0, 6000.0, 2000.0], 50.0, 1024, |q| {
        Some((600.0 - 0.3 * (q[0] - 1500.0).abs()).max(0.0))
    })
    .unwrap();
    let el = 10f32.to_radians();
    let lines = shadow_lines(&grid, [-el.cos(), el.sin(), 0.0]);
    let window = ShadowWindow::around(&lines, frame, p);
    (lines, window)
}

/// The world's surfaces take the mountains' shadow from its texture, the
/// riders and cars from the nodes around the rider. A rider and a wall with
/// the same normal at the same place get the same light, in the sun, in the
/// shadow and at its edge, by day, at dusk and over snow; also while the
/// ride's metres have just been turned at a zone seam. What faces down gets
/// more than an eave: it does not shade its own ground.
#[test]
fn a_rider_and_a_wall_get_the_same_light() {
    use ocw_world::world_set::Frame;
    let still = Frame::IDENTITY;
    let turned = Frame {
        rotation: 0.02,
        offset: [320.0, -85.0],
        ..Frame::IDENTITY
    };
    let (mut lit, mut dark, mut edge) = (0, 0, 0);
    for (frame, within) in [(still, 1e-3), (turned, 0.05)] {
        for along in (3000..5400).step_by(150) {
            let rider = frame.inverse().apply([f64::from(along) + 13.7, 1007.3]);
            let (lines, window) = ridge(rider, &frame);
            for (dx, dz, y) in [(0, 0, 1.0), (-117, 40, 2.4), (90, -121, 7.0), (31, 77, 0.3)] {
                let p = [rider[0] + f64::from(dx), rider[1] + f64::from(dz)];
                let wall = lines.sun(frame.apply(p), y);
                let sun = window.sun(Vec3::new(p[0] as f32, y, p[1] as f32));
                match wall {
                    v if v > 0.99 => lit += 1,
                    v if v < 0.01 => dark += 1,
                    _ => edge += 1,
                }
                for (s, g) in [
                    (clear(25.0), SNOW),
                    (clear(3.0), MEADOW),
                    (clear(-9.0), SNOW),
                ] {
                    let h = Hemisphere::new(&s, &g);
                    for up in [0.0, 0.35, 1.0] {
                        let (a, b) = (h.factor(up, wall), h.factor_free(up, sun));
                        assert!((a - b).abs().max_element() < within, "{p:?} {up}: {a} {b}");
                    }
                    let (eave, shoe) = (h.factor(-1.0, wall), h.factor_free(-1.0, sun));
                    assert!(shoe.cmpge(eave - within).all(), "{eave} {shoe}");
                }
            }
        }
    }
    assert!(lit > 10 && dark > 10 && edge > 5, "{lit} {dark} {edge}");
}

/// A car far down the road takes the nearest node, not one made up; at the
/// world's edge nothing shades.
#[test]
fn beyond_the_nodes_the_nearest_counts() {
    let (lines, w) = ridge([4000.0, 1000.0], &ocw_world::world_set::Frame::IDENTITY);
    let last = w.sun(Vec3::new(3850.0, 1.0, 1000.0));
    assert_eq!(w.sun(Vec3::new(2000.0, 1.0, 1000.0)), last);
    assert_eq!(last, lines.sun([3850.0, 1000.0], 1.0));
    let (_, off) = ridge([-900.0, 1000.0], &ocw_world::world_set::Frame::IDENTITY);
    assert_eq!(off.sun(Vec3::new(-900.0, 1.0, 1000.0)), 1.0);
}

/// What the shader reads back from the globals is what was put in.
#[test]
fn the_globals_carry_the_light_and_the_nodes() {
    let world = WorldGlobals {
        sky_light: Vec4::new(0.9, 1.0, 1.2, 0.0),
        ground_light: Vec4::new(0.2, 0.3, 0.1, 0.0),
        ground_sun: Vec4::new(0.4, 0.5, 0.2, 0.0),
        ..default()
    };
    let (_, w) = ridge([4000.0, 1000.0], &ocw_world::world_set::Frame::IDENTITY);
    let grid = LightGridUniform {
        middle: Vec4::new(3.0, 4.0, 5.0, 6.0),
        ..default()
    };
    let lamps = std::array::from_fn(|i| Vec4::splat(i as f32));
    let road = RoadBelow {
        at: Vec3::new(1.0, 2.0, 3.0),
        dir: Vec2::X,
        half_m: 3.5,
        grade: 0.05,
        ground: Vec3::splat(0.1),
        sun: Vec3::splat(0.3),
    };
    let g = scene_globals(&world, Some(&w), &grid, &lamps, &road, FreeLight::Grid).0;
    assert_eq!(g[0], Vec4::new(0.9, 1.0, 1.2, 2.0));
    assert_eq!([g[1], g[2]], [world.ground_light, world.ground_sun]);
    assert_eq!(g[3], Vec4::new(3850.0, 850.0, 1.0 / 50.0, 1.0));
    for (n, node) in w.nodes.iter().enumerate() {
        let two = g[4 + n / 2];
        let got = if n % 2 == 1 { two.zw() } else { two.xy() };
        assert_eq!(got.to_array(), *node, "node {n}");
    }
    assert_eq!(g[GRID_AT..LAMPS_AT], grid.vectors());
    assert_eq!(g[LAMPS_AT..LAMPS_AT + lamps.len()], lamps);
    assert_eq!(g[ROAD_AT..ROAD_AT + road::VECTORS], road.vectors());
    // No mountains: the sun is everywhere.
    let none = RoadBelow::default();
    let off = scene_globals(&world, None, &grid, &lamps, &none, FreeLight::Flat).0;
    assert_eq!([off[0].w, off[3].w], [0.0; 2]);
}

/// `pbr_ambient.wesl` is Bevy's function with the light on it, says what
/// the twins say, and fits the globals; the world's `lit` tells it that it
/// has the light already.
#[test]
fn the_ambient_shader_follows_the_twins() {
    let s = include_str!("../pbr_ambient.wesl");
    for line in [
        format!(
            "const WINDOW_NODES: i32 = {};",
            crate::terrain_shadow::WINDOW_NODES
        ),
        format!(
            "const BIAS_M: f32 = {:.1};",
            ocw_world::terrain_shadow::BIAS_M
        ),
        format!(
            "const MIN_SOFT_M: f32 = {:.1};",
            ocw_world::terrain_shadow::MIN_SOFT_M
        ),
        "mix(globals.scene[1].rgb, globals.scene[ROAD].rgb, road)".into(),
        "+ mix(globals.scene[2].rgb, globals.scene[ROAD + 1u].rgb, road) * sun_past_mountains(p);"
            .into(),
        format!("const ROAD: u32 = {ROAD_AT}u;"),
        format!("const ROAD_NEAR_M: f32 = {:.1};", road::ALONG_M[0]),
        format!("const ROAD_FAR_M: f32 = {:.1};", road::ALONG_M[1]),
        format!("const ROAD_LEAST_M: f32 = {:.2};", road::LEAST_M),
        "let light = mix(below, globals.scene[0].rgb, 0.5 * n.y + 0.5);".into(),
        "if local.a >= 1.0 {".into(),
        "return adapted_bounce(local.rgb);".into(),
        "return adapted_bounce(mix(light, local.rgb, local.a));".into(),
        format!(
            "if globals.scene[0].w > {}.5 {{",
            FreeLight::Hemisphere as u8
        ),
        "let grid = light_grid::at(p, vec3<f32>(0.0), n);".into(),
        "return smoothstep(line.x - soft, line.x + soft, p.y + BIAS_M);".into(),
        "lights.ambient_color.a > 0.0".into(),
        // Shade is as bright as its light says: Bevy's own term, less than
        // half of it and nothing on dark rock, only outside the ride.
        "let diffuse_ambient = matt(diffuse_color, NdotV);".into(),
        "    if lights.ambient_color.a > 0.0 {\n        return EnvBRDFApprox(diffuse_color, F_AB(1.0, NdotV));\n    }\n    return diffuse_color;".into(),
        "return (diffuse_ambient + specular_ambient * specular_occlusion) * light * occlusion;"
            .into(),
    ] {
        assert!(s.contains(&line), "{line}");
    }
    let nodes = crate::terrain_shadow::WINDOW_NODES.pow(2);
    assert!(4 + nodes.div_ceil(2) <= GRID_AT);
    const { assert!(ROAD_AT + road::VECTORS <= SCENE_GLOBALS) };
    let globals = include_str!("../../../../vendor/bevy_render/src/globals.wesl");
    assert!(globals.contains(&format!("scene: array<vec4<f32>, {SCENE_GLOBALS}>")));
    let world = include_str!("../terrain_shadow.wesl");
    let lit = &world[world.find("fn lit_in_sun").unwrap()..];
    let told = lit.find("pbr_ambient::sky_light_is_in();").unwrap();
    assert!(told < lit.find("apply_pbr_lighting(input)").unwrap());
    let lock = include_str!("../../../../Cargo.lock");
    assert!(
        lock.contains("name = \"bevy_pbr\"\nversion = \"0.20.1\""),
        "a new Bevy: compare pbr_ambient.wesl with its render/pbr_ambient.wesl"
    );
}

/// Bevy's ambient function is ours in the frame it arrives, before the
/// renderer can read it, and nothing else is touched.
#[test]
fn bevys_ambient_light_is_replaced_when_it_arrives() {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, AssetPlugin::default()))
        .init_asset::<Shader>();
    replace_bevys_ambient_light(&mut app);
    app.update();
    let add = |app: &mut App, file: &str| {
        app.world_mut()
            .resource_mut::<Assets<Shader>>()
            .add(Shader::from_wesl(
                "fn bevys() {}",
                format!("embedded://bevy_pbr/render/{file}.wesl"),
            ))
    };
    let other = add(&mut app, "pbr_lighting");
    app.update();
    let ambient = add(&mut app, "pbr_ambient");
    app.update();
    let shaders = app.world().resource::<Assets<Shader>>();
    let text = |h| shaders.get(h).unwrap().source.as_str().to_owned();
    assert!(text(&ambient).contains("sun_past_mountains"));
    assert!(crate::shader_ready::registers(
        shaders.get(&ambient).unwrap(),
        BEVY_AMBIENT
    ));
    assert_eq!(text(&other), "fn bevys() {}");
}

/// The ride's ambient light says so (no alpha), and only that: a camera
/// with a light of its own – the workshop, the portraits – has one.
#[test]
fn only_the_rides_ambient_light_is_shared_out() {
    let mut view = RideView::new(ocw_world::Route::test_loop());
    view.sky = Some(sky_at(13));
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, AssetPlugin::default()))
        .init_asset::<Mesh>()
        .init_asset::<StandardMaterial>()
        .insert_resource(view)
        .insert_resource(GlobalAmbientLight::default())
        .init_resource::<TerrainShadowMap>()
        .init_resource::<SceneGlobals>()
        .init_resource::<LightGridUniform>()
        .add_plugins(crate::console::ConsoleCorePlugin)
        .add_plugins(SkyPlugin)
        .add_systems(PostUpdate, share);
    app.update();
    let ambient = app.world().resource::<GlobalAmbientLight>();
    assert_eq!(ambient.color.alpha(), 0.0);
    assert!(ambient.brightness > 100.0);
    assert_eq!(bevy::light::AmbientLight::default().color.alpha(), 1.0);
    // The riders' light is the world's of the same frame.
    let scene = |app: &App| app.world().resource::<SceneGlobals>().0;
    let world = *app.world().resource::<WorldGlobals>();
    let g = scene(&app);
    assert_eq!(g[0].truncate(), world.sky_light.truncate());
    assert_eq!([g[1], g[2]], [world.ground_light, world.ground_sun]);
    assert!(g[0].z > 1.1 && g[1].y < 0.4, "{} {}", g[0], g[1]);
    let switch = |app: &mut App, to: &str| {
        app.world_mut()
            .resource_mut::<crate::console::ConsoleState>()
            .queue(format!("light.hemisphere {to}"));
        app.update();
        app.update();
    };
    // The world alone: the riders' is off, the walls keep theirs, and the
    // light grid's place, which the walls read there too.
    let place = Vec4::splat(7.0);
    app.world_mut().resource_mut::<LightGridUniform>().size = place;
    assert_eq!(g[0].w, FreeLight::Grid as u8 as f32);
    switch(&mut app, "world");
    let g = scene(&app);
    assert_eq!((g[0].w, g[GRID_AT + 3]), (0.0, place));
    assert!(app.world().resource::<WorldGlobals>().sky_light.z > 1.1);
    // The switch takes it from both.
    switch(&mut app, "off");
    let g = scene(&app);
    assert_eq!([g[0], g[2]], [Vec3::ONE.extend(2.0), Vec4::ZERO]);
    assert_eq!(g[1].truncate(), Vec3::ONE);
}

/// A road along x through the origin, `half_m` to each side, asphalt, and
/// the open land beside it, at noon in June.
fn noon_road(half_m: f32, land: Vec3) -> (Sources, HemisphereLight) {
    let light = HemisphereLight {
        sources: Some(clear(62.0)),
        ground: Ground {
            albedo: land,
            trees: 0.0,
        },
        road: Some(Road {
            at: Vec3::ZERO,
            dir: Vec2::X,
            grade: 0.0,
            half_m,
            albedo: Vec3::splat(0.04),
        }),
        ..default()
    };
    (clear(62.0), light)
}

/// What a white surface at `p` with the normal `n` gets of the sky and of
/// the sunlit ground, added up over all directions.
fn exact_over(s: &Sources, land: Vec3, half_m: f32, p: Vec3, n: Vec3) -> Vec3 {
    let (rings, turns) = (400, 720);
    let mut sum = Vec3::ZERO;
    for i in 0..rings {
        let y = -1.0 + (i as f32 + 0.5) * 2.0 / rings as f32;
        for k in 0..turns {
            let a = (k as f32 + 0.5) * std::f32::consts::TAU / turns as f32;
            let r = (1.0 - y * y).sqrt();
            let w = Vec3::new(r * a.cos(), y, r * a.sin());
            let c = w.dot(n);
            if c <= 0.0 {
                continue;
            }
            let from = if y > 0.0 {
                s.sky
            } else {
                let z = p.z - w.z * p.y / y;
                let on_road = z.abs() < half_m;
                (if on_road { Vec3::splat(0.04) } else { land }) * (s.sky + s.sun)
            };
            sum += from * c;
        }
    }
    // The solid angle of a step over π.
    sum * (4.0 / (rings * turns) as f32)
}

/// The road's share of the light from below against all directions added up:
/// at a rider's chin, knee and pedal, in the middle and at the edge of the
/// road, beside it and in the air.
#[test]
fn a_rider_is_lit_by_the_road_under_them() {
    let grass = Ground::default().albedo;
    let mut worst = 0.0f32;
    for half in [1.5, 3.5] {
        let (s, light) = noon_road(half, grass);
        let (h, road) = (light.now(), light.road_now());
        for (y, z) in [
            (1.5, 0.0),
            (0.5, 0.0),
            (0.15, 0.5),
            (1.5, half - 0.3),
            (1.0, half + 1.5),
            (40.0, 0.0),
        ] {
            let p = Vec3::new(4.0, y, z);
            for n in [
                Vec3::Y,
                Vec3::NEG_Y,
                Vec3::X,
                Vec3::Z,
                Vec3::NEG_Z,
                Vec3::new(0.7, 0.0, 0.7),
                Vec3::new(0.5, -0.7, 0.3),
                Vec3::new(-0.4, -0.5, -0.6),
            ] {
                let n = n.normalize();
                let got = h.factor_over(&road, p, n, 1.0) * s.flat;
                let want = exact_over(&s, grass, half, p, n);
                let off = ((got - want).abs() / lum(s.flat)).max_element();
                worst = worst.max(off);
                assert!(off < 0.1, "road {half}, {p} {n}: {got} {want}");
            }
        }
        // High over it (the unicorn, a balloon) and far down it: the land.
        assert!(road.share(Vec3::Y * 60.0, Vec3::NEG_Y) < 0.07);
        assert_eq!(road.share(Vec3::new(61.0, 1.0, 0.0), Vec3::NEG_Y), 0.0);
    }
    println!("furthest from the exact light: {worst:.3} of the flat light");
    // Up and down a hill the road is as near.
    let hill = RoadBelow {
        grade: 0.1,
        half_m: 3.0,
        dir: Vec2::X,
        ..default()
    };
    let at = |x: f32, y: f32| hill.share(Vec3::new(x, y, 0.0), Vec3::NEG_Y);
    assert!((at(20.0, 3.5) - at(0.0, 1.5)).abs() < 1e-4);
}

/// The fault of 2026-12-24: on a route without a world shaded faces were
/// olive green. A shaded grey card on a road through grass stays grey within
/// the green a lawn really gives, light skin stays redder than green, as
/// under the exact light; also where the road is narrow and on bare grass.
#[test]
fn a_shaded_face_is_not_green() {
    let grass = Ground::default().albedo;
    let skin = Vec3::new(0.52, 0.32, 0.22);
    for half in [0.0, 1.5, 3.5] {
        let (s, light) = noon_road(half, grass);
        let (h, road) = (light.now(), light.road_now());
        for n in [Vec3::X, Vec3::Z, Vec3::NEG_Y, Vec3::new(0.6, -0.8, 0.0)] {
            let card = h.factor_over(&road, Vec3::Y * 1.5, n, 1.0) * s.flat;
            assert!(card.y < 1.55 * card.x, "{half} {n}: {card}");
            let face = card * skin;
            assert!(face.x > 1.05 * face.y, "{half} {n}: {face}");
            // As green as the exact light makes it, no greener.
            let want = exact_over(&s, grass, half, Vec3::Y * 1.5, n.normalize());
            let (got, want) = (card.y / card.x, want.y / want.x);
            assert!((got / want - 1.0).abs() < 0.06, "{half} {n}: {got} {want}");
        }
    }
    // What was assumed: a third of the green light sent back, twice what
    // any grass does, and no road.
    let (s, mut before) = noon_road(0.0, Vec3::new(0.133, 0.296, 0.06));
    before.road = None;
    let chin = before.now().factor_free(-1.0, 1.0) * s.flat * skin;
    assert!(chin.y > 1.2 * chin.x, "olive: {chin}");
    // The light has the colour of the grass that is drawn.
    let route = ocw_world::Route::test_loop();
    let terrain = ocw_world::Terrain::from_route(&route, ocw_world::TerrainParams::default());
    let (min, max) = crate::route_bounds(&route);
    let (_, middle) = crate::terrain::terrain_grids(&terrain, min, max);
    assert_eq!(Vec3::from(middle.colors[0]), grass);
}

/// A shaded grey card and light skin 1.5 m over a road seven metres wide and
/// over the open ground, on grass, red earth, sand and snow: as lit before
/// (the land alone, on a route without a world the map's flat green), as lit
/// now, and the exact light, in shares of the flat light (`--nocapture`).
#[test]
fn a_grey_card_over_grass_road_red_earth_and_snow() {
    let skin = Vec3::new(0.52, 0.32, 0.22);
    let grass = Ground::default().albedo;
    let mut off = [0.0f32; 2];
    for (name, was, land) in [
        ("grass", Vec3::new(0.133, 0.296, 0.06), grass),
        (
            "red earth",
            Vec3::new(0.25, 0.10, 0.05),
            Vec3::new(0.25, 0.10, 0.05),
        ),
        (
            "pale sand",
            Vec3::new(0.42, 0.35, 0.25),
            Vec3::new(0.42, 0.35, 0.25),
        ),
        (
            "snow",
            Vec3::new(0.80, 0.82, 0.85),
            Vec3::new(0.80, 0.82, 0.85),
        ),
    ] {
        for half in [0.0, 3.5] {
            let (s, light) = noon_road(half, land);
            let (_, old) = noon_road(0.0, was);
            for (side, n) in [("side", Vec3::Z), ("down", Vec3::NEG_Y)] {
                let p = Vec3::Y * 1.5;
                let before = old.now().factor_free(n.y, 1.0);
                let now = light.now().factor_over(&light.road_now(), p, n, 1.0);
                let exact = exact_over(&s, land, half, p, n) / s.flat;
                println!(
                    "{name:9} road {:.0} m {side}: card {before:.2} -> {now:.2} (exact {exact:.2}); \
                     skin {:.2} -> {:.2} (exact {:.2})",
                    2.0 * half,
                    before * s.flat / lum(s.flat) * skin,
                    now * s.flat / lum(s.flat) * skin,
                    exact * s.flat / lum(s.flat) * skin,
                );
                off[0] = off[0].max((before - exact).abs().max_element());
                off[1] = off[1].max((now - exact).abs().max_element());
            }
        }
    }
    println!("furthest off: {:.2} -> {:.2}", off[0], off[1]);
    assert!(off[1] < 0.12 && off[1] < 0.2 * off[0], "{off:?}");
}
