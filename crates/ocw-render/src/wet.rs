//! Wet surfaces (spec 14 Phase 9, S4 *Wet surfaces*, realism plan L10a): how much of
//! the ambient light a wet road, verge or roof mirrors. The CPU twin of
//! `wet.wesl`.
//!
//! Without an environment map Bevy's uniform ambient light stands in for
//! the reflected sky. Under clouds that light – what the scene is exposed
//! for – is several times brighter than the sky that is drawn, and a wet
//! road mirrors more than half of it at a flat angle: a road in the rain
//! was nearly white and brighter than the sky above it (Vaduz, 2026-12-22).
//! The film mirrors the ambient light only up to the brightness of the sky
//! at the horizon ([`sky_share`]: the fog's colour as displayed, which every
//! camera carries on every quality level and in both browser builds), and
//! what it mirrors does not light the ground under it as well. The light of
//! lamps and of the sun is untouched, and so is every dry surface.
//!
//! `wet.reflection sky|ambient|none` switches it for comparisons.

use bevy::prelude::*;

/// What a wet surface mirrors of the ambient light.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Reflection {
    /// Up to the brightness of the sky at the horizon.
    #[default]
    Sky,
    /// All of it: Bevy's own ambient light, the look before L10a.
    Ambient,
    /// None of it.
    None,
}

impl Reflection {
    /// The names on the console, in [`Self::code`]'s order.
    pub const NAMES: [&str; 3] = ["sky", "ambient", "none"];

    /// The shader's code (`terrain_shadow::wet_mode`).
    pub fn code(self) -> f32 {
        self as u8 as f32
    }

    pub fn name(self) -> &'static str {
        Self::NAMES[self as usize]
    }

    pub fn named(name: &str) -> Option<Self> {
        [Self::Sky, Self::Ambient, Self::None]
            .into_iter()
            .find(|r| r.name() == name)
    }
}

/// Crossing paint's colour factor when it is fully wet: it soaks less than
/// the road under it. (How dark and how glossy the wet ground and the wet
/// roads are: the table in [`crate::sheen`].)
pub const PAINT_DARKEN: f32 = 0.72;

/// Bevy's `F_AB` without its lookup table (the polynomial fit for mobile).
pub fn f_ab(roughness: f32, n_dot_v: f32) -> [f32; 2] {
    let r = [
        1.0 - roughness,
        0.0425 - 0.0275 * roughness,
        1.04 - 0.572 * roughness,
        0.022 * roughness - 0.04,
    ];
    let a = (r[0] * r[0]).min((-9.28 * n_dot_v).exp2()) * r[0] + r[1];
    [(r[2] - 1.04 * a).max(5e-5), (r[3] + 1.04 * a).max(5e-5)]
}

/// The share of a uniform light that a surface of normal reflectance `f0`
/// mirrors towards the eye (Bevy's ambient specular).
pub fn mirrored(f0: f32, roughness: f32, n_dot_v: f32) -> f32 {
    let [a, b] = f_ab(roughness, n_dot_v);
    (f0 * a + b) * (f0 * 3.0 * 50.0 * 0.33).clamp(0.0, 1.0)
}

/// At a flat angle a road mirrors the horizon, where hills, trees and
/// houses stand before a part of the sky: the brightness of what it mirrors
/// there, against the open sky's.
pub const HORIZON: f32 = 0.85;

/// The share of the ambient light a wet film mirrors: up to the horizon's
/// brightness. Both as displayed (exposed, linear luminance).
pub fn sky_share(sky: f32, ambient: f32) -> f32 {
    (HORIZON * sky / ambient.max(1e-6)).min(1.0)
}

/// What the ambient light gives a surface: the light it mirrors and the
/// light of its own colour.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Lit {
    pub mirrored: f32,
    pub own: f32,
}

impl Lit {
    pub fn total(self) -> f32 {
        self.mirrored + self.own
    }
}

/// The ambient light on a dry surface (`pbr_ambient::ambient_light`): its
/// colour times the light, and Bevy's mirrored part.
pub fn dry_ambient(albedo: f32, f0: f32, roughness: f32, n_dot_v: f32, ambient: f32) -> Lit {
    Lit {
        mirrored: mirrored(f0, roughness, n_dot_v) * ambient,
        own: albedo * ambient,
    }
}

/// The ambient light on a surface with the share `film` of a water film
/// under a horizon sky of brightness `sky` (`wet::lit` in the shader).
pub fn film_ambient(
    albedo: f32,
    f0: f32,
    roughness: f32,
    n_dot_v: f32,
    ambient: f32,
    sky: f32,
    film: f32,
) -> Lit {
    let dry = dry_ambient(albedo, f0, roughness, n_dot_v, ambient);
    let m = mirrored(f0, roughness, n_dot_v);
    Lit {
        mirrored: dry.mirrored * (1.0 + film * (sky_share(sky, ambient) - 1.0)),
        own: dry.own * (1.0 - film * m.min(1.0)),
    }
}

/// The shader library and the console command (`TerrainShadowPlugin`, whose
/// uniform carries the switch).
pub(crate) fn register(app: &mut App) {
    use crate::console::{ConsoleAppExt, ConsoleCommand, Permission};
    use crate::terrain_shadow::TerrainShadowMap;
    bevy::shader::load_shader_library!(app, "wet.wesl");
    app.console_command(ConsoleCommand::new(
        Permission::User,
        clap::Command::new("wet.reflection")
            .about("What wet roads, verges and roofs mirror of the ambient light (spec 14 Phase 9 S4): sky (default: up to the brightness of the sky at the horizon), ambient (all of it, the look before, for comparisons) or none; without an argument: which")
            .arg(clap::Arg::new("what").value_parser(Reflection::NAMES)),
        |world, m| {
            let mut map = world.resource_mut::<TerrainShadowMap>();
            if let Some(r) = m.get_one::<String>("what").and_then(|s| Reflection::named(s)) {
                map.set_wet(r);
            }
            Ok(format!("wet surfaces mirror: {}", map.wet.name()))
        },
    ));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::RideView;
    use crate::sheen::Sheen;
    use crate::sky::{SkyPlugin, SkyView, Sun};
    use bevy::camera::Exposure;
    use bevy::light::GlobalAmbientLight;
    use bevy::pbr::DistanceFog;

    const F0: f32 = 0.04;
    /// The angle between the view and the surface's normal, as its cosine:
    /// the far road (a flat view) to straight down.
    const ANGLES: [f32; 9] = [0.01, 0.03, 0.06, 0.1, 0.2, 0.35, 0.5, 0.75, 1.0];

    fn luma(c: LinearRgba) -> f32 {
        0.2126 * c.red + 0.7152 * c.green + 0.0722 * c.blue
    }

    /// The ambient light and the horizon sky, both as displayed, that the
    /// app's sky system gives the shaders at a summer hour in a weather.
    fn drawn(weather: &str, (h, m): (u32, u32)) -> (f32, f32) {
        let zone = ocw_sky::Zone::get("Europe/Vaduz").unwrap();
        let (ms, _) = zone.instant((2026, 5, 20), (h, m, 0)).unwrap();
        let sky = ocw_sky::Sky::at(ms, &zone, ocw_sky::zone::DEFAULT_PLACE, 0.1);
        let mut view = RideView::new(ocw_world::Route::test_loop());
        view.sky = Some(SkyView {
            hud: sky.hud_clock(),
            sky,
        });
        view.weather = Some(crate::weather::tests::view_of(weather));
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default()))
            .init_asset::<Mesh>()
            .init_asset::<StandardMaterial>()
            .insert_resource(view)
            .insert_resource(GlobalAmbientLight::default())
            .insert_resource(ClearColor::default())
            .add_plugins(crate::console::ConsoleCorePlugin)
            .add_plugins(SkyPlugin);
        app.world_mut()
            .spawn((Sun, DirectionalLight::default(), Transform::default()));
        let cam = app
            .world_mut()
            .spawn((
                crate::camera::FollowCamera,
                Transform::default(),
                crate::world::fog(),
            ))
            .id();
        app.update();
        app.update();
        let w = app.world();
        let a = w.resource::<GlobalAmbientLight>();
        let exposure = w.get::<Exposure>(cam).unwrap().exposure();
        let fog = w.get::<DistanceFog>(cam).unwrap().color;
        (
            luma(a.color.to_linear()) * a.brightness * exposure,
            luma(fog.to_linear()),
        )
    }

    /// The sky at the horizon as `clouds.wesl` draws it under a closed deck
    /// (its horizon band), under an ambient light of `ambient`.
    fn cloud_horizon(weather: &str, ambient: f32) -> f32 {
        let s = ocw_weather::presets::preset(weather).unwrap();
        let dark = ocw_weather::light::cloud_light(&s).darkness;
        ambient * 0.85 * (1.0 - darkness_share(dark))
    }

    fn darkness_share(dark: f32) -> f32 {
        dark * 0.6
    }

    /// Every ground and road of the table and a roof (`building.wesl`),
    /// with the brightness of its colour.
    fn surfaces() -> Vec<(&'static str, f32, Sheen)> {
        let bright = |id: &str| match id {
            "farmland" | "volcanic_ash" | "lava_rock" => 0.07,
            "black_sand" => 0.03,
            "snow" => 0.4,
            "paving" | "sidewalk" | "kerb" => 0.35,
            _ => 0.2,
        };
        let roof = Sheen {
            reflectance: 0.5,
            roughness: 0.85,
            wet_reflectance: 0.5,
            wet_roughness: 0.85 * 0.7,
            wet_colour: 0.82,
        };
        let table = crate::sheen::TABLE.iter();
        table
            .map(|(id, s)| (*id, bright(id), *s))
            .chain([("roof", 0.3, roof)])
            .collect()
    }

    /// The mirror head on of a reflectance (`calculate_F0`).
    fn f0(reflectance: f32) -> f32 {
        0.16 * reflectance * reflectance
    }

    /// The ambient light on `s`, dry …
    fn dry_light(albedo: f32, s: &Sheen, v: f32, ambient: f32) -> Lit {
        dry_ambient(albedo, f0(s.reflectance), s.roughness, v, ambient)
    }

    /// … and soaked, under a horizon sky of brightness `sky`.
    fn wet_light(albedo: f32, s: &Sheen, v: f32, ambient: f32, sky: f32) -> Lit {
        let (f, p) = (f0(s.wet_reflectance), s.wet_roughness);
        film_ambient(albedo * s.wet_colour, f, p, v, ambient, sky, 1.0)
    }

    /// The finding (2026-12-22, Vaduz in the rain): seen at a flat angle a
    /// wet road was brighter than the sky it reflects. The light a wet
    /// surface mirrors is never brighter than the sky, from any angle, in
    /// any wet weather, by day, at dusk and at night.
    #[test]
    fn a_wet_surface_never_mirrors_more_than_the_sky() {
        for weather in ["light-rain", "rain", "heavy-rain", "thunderstorm", "clear"] {
            for hour in [(6, 0), (12, 0), (15, 0), (20, 50), (21, 40), (23, 50)] {
                let (ambient, sky) = drawn(weather, hour);
                assert!(ambient > 0.0 && sky > 0.0, "{weather} {hour:?}");
                let horizon = if weather == "clear" {
                    sky
                } else {
                    sky.min(cloud_horizon(weather, ambient))
                };
                for v in ANGLES {
                    for (name, albedo, s) in surfaces() {
                        let wet = wet_light(albedo, &s, v, ambient, sky);
                        assert!(
                            wet.mirrored <= horizon * 1.001,
                            "{weather} {hour:?} {name} at {v}: mirrors {} of a sky of {horizon}",
                            wet.mirrored
                        );
                        // By day the whole road, its own colour included.
                        assert!(
                            name != "asphalt" || sky < 0.1 || wet.total() < horizon,
                            "{weather} {hour:?} {name} at {v}: {wet:?} under {horizon}"
                        );
                    }
                    // Standing water, the smoothest.
                    let water = film_ambient(0.05, F0, 0.089, v, ambient, sky, 1.0);
                    assert!(water.mirrored <= horizon * 1.001, "{weather} {hour:?} {v}");
                }
            }
        }
        // The look before broke it, at the finding's place and hour.
        let (ambient, sky) = drawn("rain", (15, 0));
        let road = crate::sheen::of("asphalt");
        let (dark, rough) = (0.2 * road.wet_colour, road.wet_roughness);
        let before = dry_ambient(dark, f0(road.wet_reflectance), rough, 0.05, ambient);
        assert!(
            before.mirrored > 2.0 * sky,
            "{before:?} under a sky of {sky}"
        );
    }

    /// Wet ground is darker than dry ground in the same light, from every
    /// angle; so is a paved road where the rider looks down on it. Flat
    /// ahead it mirrors the sky and may be brighter than the matt dry road
    /// (never than the sky, the test above) – it still shines: the flatter
    /// the view, the more it mirrors.
    #[test]
    fn a_wet_surface_is_darker_than_dry_and_still_shines() {
        for weather in ["light-rain", "rain", "heavy-rain", "thunderstorm"] {
            for hour in [(6, 0), (12, 0), (15, 0), (20, 50), (23, 50)] {
                let (ambient, sky) = drawn(weather, hour);
                for (name, albedo, s) in surfaces() {
                    let paved = s.wet_roughness < 0.5;
                    for v in ANGLES.into_iter().filter(|v| !paved || *v >= 0.5) {
                        let dry = dry_light(albedo, &s, v, ambient).total();
                        let wet = wet_light(albedo, &s, v, ambient, sky).total();
                        assert!(
                            wet < dry,
                            "{weather} {hour:?} {name} at {v}: wet {wet}, dry {dry}"
                        );
                    }
                }
                let road = crate::sheen::of("asphalt");
                let [flat, down] = [0.05, 1.0].map(|v| wet_light(0.2, &road, v, ambient, sky));
                assert!(flat.mirrored > 5.0 * down.mirrored, "{weather} {hour:?}");
            }
        }
    }

    /// The bits by the road (`ground_detail`, Bevy's own material: it takes
    /// all of the ambient light) are rough enough not to turn light when
    /// they are wet.
    #[test]
    fn wet_stones_do_not_turn_light() {
        let (k, _) = crate::ground_detail::wet_look(1.0);
        let bits = crate::sheen::GROUND_DETAIL;
        let [dry, soaked] = [0.0, 1.0].map(|w| bits.at(1.0, w));
        for albedo in [0.1, 0.2, 0.35, 0.5] {
            for v in ANGLES {
                let dry = dry_ambient(albedo, f0(dry.0), dry.1, v, 1.0).total();
                let wet = dry_ambient(albedo * k, f0(soaked.0), soaked.1, v, 1.0).total();
                assert!(wet < dry, "{albedo} at {v}: wet {wet}, dry {dry}");
            }
        }
    }

    /// No film, no change; between dry and wet it goes over evenly.
    #[test]
    fn a_dry_surface_keeps_its_ambient_light() {
        for v in ANGLES {
            let bevy = dry_ambient(0.2, F0, 0.85, v, 1.9);
            assert_eq!(film_ambient(0.2, F0, 0.85, v, 1.9, 0.3, 0.0), bevy);
            let half = film_ambient(0.2, F0, 0.85, v, 1.9, 0.3, 0.5).total();
            let full = film_ambient(0.2, F0, 0.85, v, 1.9, 0.3, 1.0).total();
            assert!((half - 0.5 * (full + bevy.total())).abs() < 1e-5);
        }
        // Under a sky brighter than the ambient light (after the rain, in
        // the sun) all of the ambient light is mirrored, as before.
        assert_eq!(sky_share(1.5, 0.6), 1.0);
    }

    /// The shaders use these numbers, and every wet surface the film.
    #[test]
    fn the_shaders_follow_the_rule() {
        let wet = include_str!("wet.wesl");
        assert!(wet.contains("if film <= 0.0 || mode == 1u {\n        return c;"));
        assert!(wet.contains("dot(F0, vec3<f32>(50.0 * 0.33))"));
        // What it takes away is the ambient light that was added.
        assert!(wet.contains("let diffuse = pbr_ambient::matt(diffuse_color, NdotV);"));
        assert!(wet.contains(&format!("const HORIZON: f32 = {HORIZON};")));
        let road = include_str!("road.wesl");
        // The road's edge darkens as its road does, the crossing paint less.
        assert!(road.contains("select(soaked, mix(1.0, WET_PAINT, wet), kind == 5u);"));
        assert!(road.contains(&format!("const WET_PAINT: f32 = {PAINT_DARKEN};")));
        assert!(road.contains("rough = mix(rough, sheen.w, wet);"));
        let lit = "out.color = wet::lit(pbr_input, film);";
        for (name, src, lit) in [
            ("road", road, lit),
            (
                "ground",
                include_str!("ground.wesl"),
                "out.color = wet::lit_bare(pbr_input, film, bare);",
            ),
            (
                "building",
                include_str!("building.wesl"),
                "out.color = wet::lit_building(pbr_input, film);",
            ),
        ] {
            assert!(src.contains(lit), "{name}");
        }
    }

    /// `wet.reflection` reaches the materials' uniform and survives a map
    /// made again.
    #[test]
    fn the_switch_reaches_the_uniform() {
        let mut map = crate::terrain_shadow::TerrainShadowMap::default();
        assert_eq!(map.uniform.params.w, 0.0, "the sky's rule by default");
        for r in [Reflection::Ambient, Reflection::None, Reflection::Sky] {
            let before = map.generation;
            map.set_wet(r);
            assert_eq!(map.uniform.params.w, r.code());
            assert_ne!(map.generation, before, "the materials are told");
            assert_eq!(Reflection::named(r.name()), Some(r));
        }
        assert_eq!(Reflection::named("glass"), None);
    }
}
