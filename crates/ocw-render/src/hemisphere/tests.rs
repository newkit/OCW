use super::*;
use bevy::light::GlobalAmbientLight;
use ocw_sky::light::{DAY_AMBIENT, DEFAULT_NIGHT_FLOOR, light};
use ocw_world::light::LightMap;
use ocw_world::light::ray::Crowns;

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
    l.follow(MEADOW, [0.0, 0.0], 0.02);
    assert_eq!(l.ground, MEADOW, "the first place at once");
    let mut last = lum(l.now().factor(0.0, 1.0));
    let first = last;
    for i in 1..=400 {
        l.follow(SNOW, [f64::from(i) * 0.2, 0.0], 0.02);
        let now = lum(l.now().factor(0.0, 1.0));
        assert!(now >= last && now - last < 0.03, "{i}: {last} {now}");
        last = now;
    }
    assert!(last > 1.5 * first, "{first} {last}");
    l.follow(MEADOW, [5000.0, 0.0], 0.02);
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
