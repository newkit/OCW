//! Light on the ground as measured outdoors (spec 4.6.3 item 8): the shine
//! of the ground had hidden how little light a road, a lava slope and a
//! street lamp gave; without it (item 7) the lamps' pools were gone and
//! shaded slopes black.

use bevy::camera::Exposure;
use bevy::prelude::*;
use ocw_assets::materials::{GROUND_IDS, MaterialManifest, ROAD_IDS, SHIPPED};
use std::f32::consts::PI;

use crate::hemisphere::{Ground, Hemisphere, Sources, on_level, sky_colour};
use crate::street_lamps::{LampSpots, StreetLampsPlugin};

fn luma(c: [f32; 3]) -> f32 {
    0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]
}

/// The mean colour material `id` is drawn in.
fn albedo(id: &str) -> f32 {
    let m = MaterialManifest::parse(SHIPPED).unwrap();
    let m = m.get(id).unwrap();
    luma(m.base_colour(m.mean.unwrap()))
}

fn exposure(ev100: f32) -> f32 {
    Exposure { ev100 }.exposure()
}

/// What a spot light gives a surface at `p` facing `n` (lux), as the shader
/// (`spot_light`, with the range's soft end).
fn lux(light: &SpotLight, at: &Transform, p: Vec3, n: Vec3) -> f32 {
    let d = p - at.translation;
    let cos = d.normalize().dot(*at.forward());
    let (a, b) = (light.inner_angle.cos(), light.outer_angle.cos());
    let cone = ((cos - b) / (a - b)).clamp(0.0, 1.0).powi(2);
    let to = -d.normalize();
    let end = (d.length_squared() / light.range.powi(2)).powi(2);
    let reach = (1.0 - end).max(0.0).powi(2);
    light.intensity / (4.0 * PI) * cone * reach / d.length_squared() * n.dot(to).max(0.0)
}

/// Every ground and road material of every region sends back at least what
/// the darkest natural ground does (basalt, 5 %; wet humus 4 %) – one of
/// them was a lava at 1 %, darker than charcoal – and none more than snow.
#[test]
fn no_ground_is_darker_than_real_ground() {
    let m = MaterialManifest::parse(SHIPPED).unwrap();
    let mut ids: Vec<String> = GROUND_IDS
        .iter()
        .chain(&ROAD_IDS)
        .map(|s| (*s).into())
        .collect();
    for r in &m.regions {
        ids.extend(GROUND_IDS.iter().map(|s| r.layer(s)));
    }
    for id in ids {
        let a = albedo(&id);
        // Black sand is the one that is a little under it.
        let least = if id == "black_sand" { 0.035 } else { 0.045 };
        assert!((least..0.9).contains(&a), "{id}: {a:.3}");
    }
}

/// The stones lying on the lava are as bright as the lava they broke from:
/// they were charcoal, 3 % of the light.
#[test]
fn the_stones_on_the_lava_are_its_rock() {
    use ocw_world::flora::FloraRegion;
    for alt_m in [300.0, 2_100.0] {
        let (rock, _, _) = crate::ground_detail::stone_srgb(FloraRegion::Tenerife, alt_m);
        let l = Color::srgb(rock[0], rock[1], rock[2]).to_linear();
        let stone = luma([l.red, l.green, l.blue]);
        let share = stone / albedo("lava_rock");
        assert!((0.9..1.1).contains(&share), "{alt_m} m: {share}");
    }
}

/// Open shade under a clear sky has a tenth to a quarter of the sunlit
/// ground's light, and the darkest rock in it is dark, not black: a steep
/// lava slope beyond the light grid, turned away from the sun, in the
/// afternoon of a winter's day on Tenerife and at a summer's noon.
#[test]
fn a_shaded_slope_is_dark_but_not_black() {
    for el in [31.0, 66.0] {
        let l = ocw_sky::light::light(el, 0.1);
        let flat = Vec3::from(l.ambient_rgb) * l.ambient;
        let sun = on_level(
            l.sun_lux,
            Vec3::from(l.sun_rgb),
            (el as f32).to_radians().sin(),
        );
        let s = Sources {
            flat,
            sky: Vec3::from(sky_colour(l.ambient_rgb)) * l.ambient,
            sun,
            floor: Vec3::ZERO,
        };
        let h = Hemisphere::new(&s, &Ground::default());
        // 60° steep.
        let rock = albedo("lava_rock");
        // What the ground sends back of the ambient light, as drawn.
        let back = |light: f32| crate::wet::dry_ambient(rock, 0.0, 1.0, 0.5, light).own;
        let shade = back(luma((h.factor(0.5, 1.0) * flat).to_array()));
        let lit = back(luma((h.sky * flat).to_array())) + rock * luma(sun.to_array());
        let share = shade / lit;
        assert!((0.08..0.27).contains(&share), "{el}: {share}");
        // Of a white wall's light in the picture, before the tonemapper:
        // it shows 0.0115 as 30 of 255, 0.02 as 41, 0.006 as 20: black.
        let seen = shade * exposure(l.ev100);
        assert!(seen > 0.02, "{el}: {seen:.4}");
    }
}

/// The street lamps through their plugin: a road in the town at night has
/// the light of a real one under its lamps (5 to 30 lux), it is seen as a
/// pool on dry asphalt, and nothing shines up.
#[test]
fn street_lamps_light_the_road_and_not_the_sky() {
    let mut view = crate::status_line::tests::full_view();
    view.sky = Some(crate::sky::tests::sky_at("night"));
    let light = view.sky.as_ref().unwrap().sky.light;
    let mut app = App::new();
    app.add_plugins(MinimalPlugins)
        .init_resource::<crate::night_sky::LightPollution>()
        .insert_resource(Assets::<StandardMaterial>::default())
        .insert_resource(view)
        .add_plugins(StreetLampsPlugin);
    let head = Vec3::new(0.0, 6.0, 0.0);
    app.world_mut()
        .spawn((LampSpots(vec![head]), GlobalTransform::default()));
    app.world_mut().spawn((
        crate::camera::FollowCamera,
        GlobalTransform::from_xyz(0.0, 2.0, 8.0),
    ));
    app.update();
    app.update();
    let w = app.world_mut();
    let lit: Vec<_> = w
        .query::<(&SpotLight, &Transform, &Visibility)>()
        .iter(w)
        .filter(|(_, _, v)| **v != Visibility::Hidden)
        .map(|(l, t, _)| (*l, *t))
        .collect();
    let [(lamp, at)] = lit[..] else {
        panic!("one lamp, one light: {}", lit.len())
    };
    assert_eq!(at.translation, head);
    let road = |x: f32| lux(&lamp, &at, Vec3::new(x, 0.0, 0.0), Vec3::Y);
    assert!((5.0..30.0).contains(&road(0.0)), "{}", road(0.0));
    assert!(road(6.0) > 2.0, "{}", road(6.0));
    // The pools of two lamps nearly meet: a glimmer is left between them.
    assert!(road(12.0) > 0.5, "{}", road(12.0));
    // The house front above the lamp is dark, below it is lit.
    let front = |y: f32| lux(&lamp, &at, Vec3::new(0.0, y, -4.0), Vec3::Z);
    assert!(front(2.0) > 2.0 && front(7.0) == 0.0);
    // The pool as displayed, against the road the lamps do not reach (the
    // night brightness): twenty times the light, a visible grey.
    let seen = |lux: f32| albedo("asphalt") * lux / PI * exposure(light.ev100);
    let night = light.ambient * exposure(light.ev100);
    let unlit = crate::wet::dry_ambient(albedo("asphalt"), 0.0, 1.0, 0.5, night).own;
    assert!(seen(road(0.0)) > 0.06, "{}", seen(road(0.0)));
    assert!(seen(road(0.0)) > 10.0 * unlit);
}
