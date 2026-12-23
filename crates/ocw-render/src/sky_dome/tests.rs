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
        .add_plugins(crate::console::ConsoleCorePlugin)
        .add_plugins((TexturePatchPlugin, SkyPlugin))
        .add_systems(Update, update.after(crate::sky::apply_sky));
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
/// by day and night, whatever `display.sky` says; with the atmosphere none.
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

    // A desktop with its atmosphere has none, until the simple sky is set.
    let mut b = app(true);
    b.update();
    b.update();
    assert!(dome(&mut b).is_none());
    b.world_mut().resource_mut::<SkySettings>().mode = SkyMode::Simple;
    b.update();
    b.update();
    assert_eq!(dome(&mut b).unwrap().0, Visibility::Visible);
    b.world_mut().resource_mut::<SkySettings>().mode = SkyMode::Atmosphere;
    b.update();
    assert_eq!(dome(&mut b).unwrap().0, Visibility::Hidden);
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
