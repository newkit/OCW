use super::*;
use crate::sky::{SkyPlugin, SkyView};
use crate::weather::tests::view_of;

const CLEAR_M: f32 = 150_000.0;

fn luminance(c: Vec3) -> f32 {
    c.dot(Vec3::new(0.2126, 0.7152, 0.0722))
}

/// 21 June in Vaduz at (hour, minute).
fn sky_at(h: i32, m: i32) -> SkyView {
    let zone = ocw_sky::Zone::get("Europe/Vaduz").unwrap();
    let (ms, _) = zone.instant((2026, 6, 21), (h as _, m as _, 0)).unwrap();
    let sky = ocw_sky::Sky::at(ms, &zone, ocw_sky::zone::DEFAULT_PLACE, 0.1);
    SkyView {
        hud: sky.hud_clock(),
        sky,
    }
}

fn dome_light(light: &ocw_sky::Light, el: f64) -> DomeLight<'_> {
    let lin = |c: [f32; 3]| Color::srgb(c[0], c[1], c[2]).to_linear().to_vec3();
    let haze = ocw_sky::haze::haze(el, 0.0);
    let land = ocw_sky::light::land_fog_srgb(light.fog_srgb, el, crate::sky::AIR_FOG_LAND_HAZE);
    DomeLight {
        light,
        sun_el_deg: el,
        towards_sun: crate::sky::sun_direction(180.0, el),
        haze: lin(light.fog_srgb),
        land: lin(crate::sky::tinted(land, haze.tint)),
        glow: Vec3::from(haze.glow),
        clouds: None,
        moon: Vec3::ZERO,
    }
}

/// The sun moves a step: the sky changes over a second, a little each
/// frame, and ends at the new table; meanwhile the next step may come.
#[test]
fn a_new_table_fades_in_without_a_step() {
    let mut f = SkyFade::default();
    let at = |el: f64| SkyKey::new(el, CLEAR_M);
    assert!(f.step(at(10.0), 0.016, PIECES), "the first at once");
    assert!(
        !f.step(at(10.0), 0.016, PIECES),
        "a steady sky does nothing"
    );
    let mut before = f.shown().to_vec();
    let mut frames = 0;
    let largest = |a: &[[f32; 3]], b: &[[f32; 3]]| {
        a.iter()
            .zip(b)
            .flat_map(|(a, b)| (0..3).map(move |c| (a[c] - b[c]).abs() / a[c].max(0.3)))
            .fold(0.0, f32::max)
    };
    let whole = largest(&before, &SkyTable::new(at(9.75)).texels);
    loop {
        f.step(at(9.75), 0.016, PIECES);
        let step = largest(&before, f.shown());
        assert!(
            step < 0.03 * whole.max(0.01),
            "{step} of {whole} in a frame"
        );
        before = f.shown().to_vec();
        frames += 1;
        if f.shown() == SkyTable::new(at(9.75)).texels {
            break;
        }
        assert!(frames < 100, "never there");
    }
    assert!(frames > 50, "over a second: {frames}");
    assert!(!f.step(at(9.75), 0.016, PIECES));
}

/// The time machine: noon to night at once (the exposure jumps with it: a
/// noon sky at the night's exposure would flash white); a running clock is
/// followed closely.
#[test]
fn a_jump_is_taken_at_once_and_a_fast_clock_followed() {
    let mut f = SkyFade::default();
    let at = |el: f64| SkyKey::new(el, CLEAR_M);
    f.step(at(60.0), 0.016, PIECES);
    assert!(f.step(at(-10.0), 0.016, PIECES));
    assert_eq!(f.shown(), SkyTable::new(at(-10.0)).texels);
    // 600 times as fast: 2.5° a second towards sunrise.
    f.step(at(-2.0), 0.016, PIECES);
    let mut el = -2.0;
    for _ in 0..240 {
        el += 2.5 / 60.0;
        f.step(at(el), 1.0 / 60.0, PIECES);
    }
    let behind = |lag: f64| {
        let t = SkyTable::new(at(el - lag));
        let off: f32 = f
            .shown()
            .iter()
            .zip(&t.texels)
            .map(|(a, b)| (Vec3::from(*a) - Vec3::from(*b)).length())
            .sum();
        off
    };
    assert!(behind(0.75) < behind(3.0), "less than 2° behind");
}

/// The horizon against far land wholly in the haze, before the tonemapping:
/// by day at most as far apart as the flat sky was as displayed (its colour
/// went to the screen as it is, 1.3 – 1.6 times the land's shown one), and
/// below the horizon the same.
#[test]
fn the_sky_meets_the_hazy_land() {
    for el in [60.0, 30.0, 10.0, 3.0] {
        let light = ocw_sky::light::light(el, 0.1);
        let l = dome_light(&light, el);
        let u = uniform(&l);
        let t = SkyTable::new(SkyKey::new(el, CLEAR_M));
        for az in [0.0, 60.0, 120.0, 180.0] {
            let d = |up: f64| crate::sky::sun_direction(180.0 + az, up);
            let land = l.land
                + l.glow
                    * d(0.0)
                        .dot(l.towards_sun)
                        .max(0.0)
                        .powf(ocw_sky::haze::GLOW_EXPONENT);
            let ratio = luminance(shown_at(&u, &t, d(0.2), light.ev100)) / luminance(land);
            assert!(
                (0.9..2.6).contains(&ratio),
                "sun {el}°, {az}° round: {ratio}"
            );
            let below = shown_at(&u, &t, d(-2.0), light.ev100);
            let there = l.land
                + l.glow
                    * d(-2.0)
                        .dot(l.towards_sun)
                        .max(0.0)
                        .powf(ocw_sky::haze::GLOW_EXPONENT);
            assert!((below - there).length() < 1e-3, "{below} {there}");
        }
    }
}

/// The night stays what it was: the light model's dark blue all over.
#[test]
fn the_night_keeps_its_floor() {
    let light = ocw_sky::light::light(-25.0, 0.1);
    let l = dome_light(&light, -25.0);
    let u = uniform(&l);
    let t = SkyTable::new(SkyKey::new(-25.0, CLEAR_M));
    for (az, up) in [(180.0, 5.0), (0.0, 40.0), (90.0, 90.0)] {
        let c = shown_at(&u, &t, crate::sky::sun_direction(az, up), light.ev100);
        assert!((c - l.haze).length() < 2e-3, "{c} {}", l.haze);
    }
    assert_eq!(u.disc, Vec4::ZERO);
}

/// A moonlit night's sky is bluer and brighter than a moonless one on the
/// desktop (as its atmosphere drew it); by day the moon adds nothing.
#[test]
fn the_moon_lights_the_desktops_sky() {
    let night = ocw_sky::light::light(-20.0, 0.1);
    let full = ocw_sky::night::moonlight(30.0, 0.0);
    let glow = moonlit(&full, 30.0, night.ev100);
    let mut l = dome_light(&night, -20.0);
    let dark = uniform(&l).night;
    l.moon = glow;
    let lit = uniform(&l).night;
    assert!(
        luminance(lit.truncate()) > 1.3 * luminance(dark.truncate()),
        "{dark} {lit}"
    );
    assert!(luminance(lit.truncate()) < 0.05, "still a night: {lit}");
    assert!(lit.z / lit.x > dark.z / dark.x);
    let day = ocw_sky::light::light(40.0, 0.1);
    let mut l = dome_light(&day, 40.0);
    l.moon = Vec3::ONE;
    assert_eq!(uniform(&l).night, Vec4::ZERO);
    let new = ocw_sky::night::moonlight(30.0, 180.0);
    assert!(luminance(moonlit(&new, 30.0, night.ev100)) < 0.01 * luminance(glow));
}

/// The shader's uniform is this one, field by field.
#[test]
fn the_shader_has_the_same_fields() {
    let src = include_str!("../sky_dome.wesl");
    let body = src.split("struct SkyDome {").nth(1).unwrap();
    let body = body.split('}').next().unwrap();
    let fields: Vec<_> = body
        .lines()
        .filter_map(|l| l.trim().strip_suffix(": vec4<f32>,"))
        .collect();
    assert_eq!(fields, ["sun", "grey", "land", "glow", "night", "disc"]);
}

fn app(supported: bool) -> App {
    let mut view = RideView::new(ocw_world::Route::test_loop());
    view.sky = Some(sky_at(13, 23));
    view.weather = Some(view_of("clear"));
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, AssetPlugin::default()))
        .init_asset::<Mesh>()
        .init_asset::<StandardMaterial>()
        .init_asset::<Image>()
        .init_asset::<SkyDomeMaterial>()
        .insert_resource(view)
        .insert_resource(ClearColor::default())
        .init_resource::<SceneLight>()
        .init_resource::<SkyDomeState>()
        .init_resource::<DrawnSky>()
        .init_resource::<WorldGlobals>()
        .add_plugins(crate::console::ConsoleCorePlugin)
        .add_plugins((TexturePatchPlugin, SkyPlugin))
        .add_systems(
            Update,
            (update, share_colours).chain().after(crate::sky::apply_sky),
        );
    app.insert_resource(AtmosphereSupport(supported));
    app.world_mut().spawn((
        FollowCamera,
        Transform::default(),
        GlobalTransform::from_xyz(10.0, 700.0, -20.0),
        DistanceFog::default(),
    ));
    app
}

fn dome(app: &mut App) -> Option<(Visibility, Transform)> {
    let w = app.world_mut();
    w.query_filtered::<(&Visibility, &Transform), With<SkyDome>>()
        .iter(w)
        .next()
        .map(|(v, t)| (*v, *t))
}

fn dome_uniform(app: &App) -> SkyDomeUniform {
    let m = app.world().resource::<Assets<SkyDomeMaterial>>();
    m.iter().next().expect("the dome's material").1.dome
}

/// What a rider without compute shaders sees: the dome around the camera,
/// by day and night, whatever `display.sky` says.
#[test]
fn the_dome_is_drawn_where_the_atmosphere_cannot_run() {
    let mut a = app(false);
    a.update();
    a.update();
    let (vis, at) = dome(&mut a).expect("a dome on WebGL 2");
    assert_eq!(vis, Visibility::Visible);
    assert_eq!(at.translation, Vec3::new(10.0, 700.0, -20.0));
    let noon = dome_uniform(&a);
    assert!(noon.sun.y > 0.85 && noon.sun.w > 200.0, "{noon:?}");
    a.world_mut().resource_mut::<RideView>().sky = Some(sky_at(23, 50));
    a.update();
    let night = dome_uniform(&a);
    assert!(night.sun.w < 1e-3 && night.disc.x == 0.0 && night.night.z > 0.0);
    // The old flat colour for comparisons.
    a.world_mut()
        .resource_mut::<crate::console::ConsoleState>()
        .queue("sky.dome off");
    a.update();
    a.update();
    a.update();
    assert_eq!(dome(&mut a).unwrap().0, Visibility::Hidden);
}

fn queue(app: &mut App, line: &str) {
    app.world_mut()
        .resource_mut::<crate::console::ConsoleState>()
        .queue(line);
    // The command, the frame that follows it, and what reads the last
    // frame's sky.
    for _ in 0..3 {
        app.update();
    }
}

fn clear(app: &App) -> Vec3 {
    app.world().resource::<ClearColor>().0.to_linear().to_vec3()
}

fn fog(app: &mut App) -> DistanceFog {
    let w = app.world_mut();
    w.query::<&DistanceFog>().single(w).unwrap().clone()
}

/// Regression (realism plan L1b): the camera's clear colour was the light
/// model's flat sky also under Bevy's atmosphere, which is laid over it, so
/// the desktop's sky was too bright and too pale. Now it is black by day
/// whenever the atmosphere is drawn, and the dome is the sky: after every
/// switch of the mode, on a new world, and never the flat colour.
#[test]
fn nothing_shines_through_the_desktops_sky() {
    let mut a = app(true);
    for _ in 0..3 {
        a.update();
    }
    let sky = |a: &mut App| {
        assert_eq!(dome(a).expect("a dome").0, Visibility::Visible);
        clear(a)
    };
    assert_eq!(sky(&mut a), Vec3::ZERO, "at the start");
    queue(&mut a, "sky.mode simple");
    let flat = sky(&mut a);
    assert!(luminance(flat) > 0.3, "the simple sky has no atmosphere");
    queue(&mut a, "sky.mode atmosphere");
    assert_eq!(sky(&mut a), Vec3::ZERO, "back from the simple sky");
    // Another world: a new ride view, a frame without a sky.
    a.insert_resource(RideView::new(ocw_world::Route::test_loop()));
    a.update();
    assert_eq!(clear(&a), Vec3::ZERO, "between two worlds");
    a.world_mut().resource_mut::<RideView>().sky = Some(sky_at(13, 23));
    a.world_mut().resource_mut::<RideView>().weather = Some(view_of("clear"));
    a.update();
    assert_eq!(sky(&mut a), Vec3::ZERO, "in another world");
    // No compute shaders (found out late): the flat colour is behind the dome.
    a.world_mut().resource_mut::<AtmosphereSupport>().0 = false;
    a.update();
    assert_eq!(sky(&mut a), flat);
    a.world_mut().resource_mut::<AtmosphereSupport>().0 = true;
    a.update();
    assert_eq!(sky(&mut a), Vec3::ZERO);
    // Sunset and dusk; at night the floor the atmosphere does not know.
    for (h, m, dark) in [(21, 20, true), (21, 45, true), (23, 50, false)] {
        a.world_mut().resource_mut::<RideView>().sky = Some(sky_at(h, m));
        a.update();
        assert_eq!(sky(&mut a) == Vec3::ZERO, dark, "{h}:{m}");
    }
    // The look before, for comparisons.
    a.world_mut().resource_mut::<RideView>().sky = Some(sky_at(13, 23));
    queue(&mut a, "sky.dome off");
    assert_eq!(dome(&mut a).unwrap().0, Visibility::Hidden);
    assert_eq!(clear(&a), Vec3::ZERO, "the atmosphere's own sky");
    queue(&mut a, "sky.backing on");
    assert_eq!(clear(&a), flat);
}

/// At sunset the hills' haze and the water take the drawn sky's colours (the
/// hills were pink and the water orange under a grey-blue sky); by day the
/// fog stays as it was, and so do phones.
#[test]
fn at_sunset_the_haze_and_the_water_belong_to_the_sky() {
    let warmth = |c: Vec3| c.x / c.z.max(1e-4);
    let at = |supported: bool, h, m, line: &str| {
        let mut a = app(supported);
        a.world_mut().resource_mut::<RideView>().sky = Some(sky_at(h, m));
        queue(&mut a, line);
        let fog = fog(&mut a).color.to_linear().to_vec3();
        let w = a.world();
        (
            fog,
            w.resource::<DrawnSky>().0,
            *w.resource::<WorldGlobals>(),
        )
    };
    // The sun on the horizon.
    let (old, none, globals) = at(true, 21, 22, "sky.dome off");
    assert!(none.is_none() && globals.sky_away.w == 0.0);
    assert!(warmth(old) > 3.0, "{old}");
    let (new, drawn, globals) = at(true, 21, 22, "sky.dome on");
    let drawn = drawn.expect("the drawn sky's colours");
    assert!(
        (0.5..2.0).contains(&(warmth(new) / warmth(drawn.away))),
        "haze {new}, sky {}",
        drawn.away
    );
    // Between the eye and the land the air is darker than against the sky.
    let share = luminance(new) / luminance(drawn.away);
    assert!((0.4..=1.0).contains(&share), "{share}");
    assert_eq!(globals.sky_away, (drawn.mirror_away * HORIZON).extend(1.0));
    assert_eq!(globals.sky_sun.truncate(), drawn.mirror_sun * HORIZON);
    // No orange or yellow water under a grey-blue sky.
    for c in [drawn.mirror_away, drawn.mirror_sun] {
        assert!(warmth(c) < 1.3, "{c}");
    }
    let towards = Vec2::new(globals.sky_sun.w, globals.sky_high.w);
    assert!(
        (towards.length() - 1.0).abs() < 1e-3 && towards.x < 0.0,
        "{towards}"
    );
    // Warmer and brighter below the sun than away from it, bluer high up.
    assert!(warmth(drawn.sun) > warmth(drawn.away));
    assert!(luminance(drawn.sun) > luminance(drawn.away));
    assert!(warmth(drawn.high) < warmth(drawn.away));
    // By day the fog is not touched.
    let noon = |line| at(true, 13, 23, line).0;
    assert_eq!(noon("sky.dome off"), noon("sky.dome on"));
    // Phones: neither fog nor water.
    let (fog, drawn, globals) = at(false, 21, 22, "sky.dome on");
    assert!(drawn.is_none() && globals.sky_away == Vec4::ZERO);
    assert_eq!(fog, at(false, 21, 22, "sky.dome off").0);
}

/// Bevy's sky pass runs our copy of its shader (no bright line along the
/// land's edge), and the copy belongs to the Bevy in use.
#[test]
fn bevys_sky_shader_is_replaced() {
    let lock = include_str!("../../../../Cargo.lock");
    assert!(
        lock.contains("name = \"bevy_pbr\"\nversion = \"0.20.1\""),
        "a new Bevy: compare render_sky.wesl with its atmosphere/render_sky.wesl"
    );
    let mut a = App::new();
    a.add_plugins((MinimalPlugins, AssetPlugin::default()));
    replace_bevys_sky_shader(&a);
    let server = a.world().resource::<AssetServer>().clone();
    let source = server.get_source("embedded").unwrap();
    let bytes = bevy::tasks::block_on(async {
        let mut r = source
            .reader()
            .read(Path::new(BEVY_SKY_SHADER))
            .await
            .unwrap();
        let mut b = Vec::new();
        r.read_to_end(&mut b).await.unwrap();
        b
    });
    assert!(String::from_utf8(bytes).unwrap().contains("nearest_depth"));
}

/// In real time the dome's material changes every few seconds, not every
/// frame (a changed material is prepared again), and the texture only while
/// it fades.
#[test]
fn a_steady_sky_changes_no_material() {
    #[derive(Resource, Default)]
    struct Changes(usize);
    let mut a = app(false);
    a.init_resource::<Changes>().add_systems(
        PostUpdate,
        |mut m: MessageReader<AssetEvent<SkyDomeMaterial>>, mut n: ResMut<Changes>| {
            n.0 += m
                .read()
                .filter(|e| matches!(e, AssetEvent::Modified { .. }))
                .count();
        },
    );
    for _ in 0..5 {
        a.update();
    }
    a.world_mut().resource_mut::<Changes>().0 = 0;
    let start = a.world().resource::<RideView>().sky.clone().unwrap();
    let zone = ocw_sky::Zone::get("Europe/Vaduz").unwrap();
    // Ten seconds at 60 frames a second.
    for i in 0..600 {
        let ms = start.sky.instant + i * 1000 / 60;
        a.world_mut()
            .resource_mut::<RideView>()
            .sky
            .as_mut()
            .unwrap()
            .sky = ocw_sky::Sky::at(ms, &zone, ocw_sky::zone::DEFAULT_PLACE, 0.1);
        a.update();
    }
    let n = a.world().resource::<Changes>().0;
    assert!(n <= 12, "{n} changes in 10 s");
}
