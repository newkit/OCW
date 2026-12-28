//! Sun, sky and night (spec §14 Phase 9, S1 / S2): draws the sky state the
//! app puts into [`crate::RideView::sky`] – the sun's direction, colour and
//! strength, the ambient light, the camera exposure (auto-exposure from
//! the light model, eased like an eye), the fog colour, Bevy's physically
//! based atmosphere (Hillaire 2020: the sunlight through the air and the
//! haze over the land; off with `display.sky simple`; the sky itself is
//! [`crate::sky_dome`]), shadows following the sun; at night the same
//! directional light is the moon (bluish, by phase and height, soft
//! shadows when it is bright; S2), and the bike lights of every rider
//! (decision Q3: the default lamps or a fitted light set; every rider's
//! the same way – halos, a beam and a red rear light within the light
//! budget, a drawn light pool beyond it; the bug of 2026-11-30). The light
//! model itself is
//! pure (`ocw_sky::light`, `ocw_sky::night`); moon disc, planets and Milky
//! Way are in [`crate::night_sky`], street lamps in
//! [`crate::street_lamps`].
//!
//! Without a sky state (`RideView::sky` is `None`, e.g. headless tests) the
//! scene keeps the fixed daylight it was built with.

use bevy::camera::Exposure;
use bevy::light::atmosphere::ScatteringMedium;
use bevy::light::{Atmosphere, GlobalAmbientLight, NotShadowCaster, SunDisk};
use bevy::pbr::{AtmosphereSettings, DistanceFog};
use bevy::prelude::*;
use clap::{Arg, Command};

use crate::RideView;
use crate::camera::FollowCamera;
use crate::console::{ConsoleAppExt, ConsoleCommand, Permission};
use crate::riders::{Avatar, GHOST_ID};

/// What the app computed for this frame (spec §14 Phase 9).
#[derive(Debug, Clone, PartialEq)]
pub struct SkyView {
    /// Local time, sun position and light at the rider.
    pub sky: ocw_sky::Sky,
    /// The HUD clock: "☼ 18:42", "☼ 18:42 x600", "◐ 21:40 paused".
    pub hud: String,
}

/// How the sky is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkyMode {
    /// Bevy's atmosphere (the air's haze over the land, the sunlight through
    /// it; needs compute shaders) under the sky of [`crate::sky_dome`].
    Atmosphere,
    /// The sky of [`crate::sky_dome`] alone: for GPUs without compute
    /// shaders and weak ones.
    Simple,
}

/// When the bike lights are on – on bikes with lights fitted in the
/// workshop (slot `lights`, decision Q3; bikes without have none).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LightsMode {
    /// From dusk to dawn (the sun below 1°) and in tunnels.
    Auto,
    On,
    Off,
}

/// Whether a bike with these parts (catalogue ids) has a light set fitted
/// (spec §14 Phase 4, `lights.set`): the upgrade of the small default
/// lamps every bike carries (Phase 9 Q3, changed 2026-11-19).
pub fn has_light_set(parts: &[String]) -> bool {
    fitted_lights(parts).is_some()
}

/// Sky settings (Settings → Display, `display.night_brightness`,
/// `display.sky`, `display.bike_lights`).
#[derive(Resource, Debug, Clone, Copy, PartialEq)]
pub struct SkySettings {
    /// Least displayed ambient light at night, share of daylight (0–1).
    pub night_floor: f32,
    pub mode: SkyMode,
    pub lights: LightsMode,
    /// The fog's colour (sRGB, before the weather greys it) instead of the
    /// light model's (`sky.fog R G B`: comparisons and calibration).
    pub fog_override: Option<[f32; 3]>,
    /// The light model's fog colour also under the atmosphere, no sun glow
    /// and no far-terrain hiding: the look before 10G (`sky.fog legacy`,
    /// **the default** – decided by the user 2026-11-17: "make fog.legacy
    /// the default but keep the new mode as fog.new"); `false` is the new
    /// mode (`sky.fog new`: the sky's horizon colour, the glow towards a low
    /// sun, far tiles beyond a limited view hidden).
    pub legacy_fog: bool,
    /// How much of the land haze the fog over the land takes at a low sun
    /// (0 … 1, `sky.haze`; spec 4.6.3, v6.72): 1 by default, 0 the look
    /// before (the sky's warm horizon colour over the far hills).
    pub land_haze: f32,
    /// Atmospheric fog (spec 4.6.4, `sky.atmospheric-fog on|off`): the
    /// distance fades into blue and the haze glows towards the sun; `false`
    /// is the distance fog of `legacy_fog` (comparisons).
    pub atmospheric_fog: bool,
    /// The sky is drawn from the CPU's table ([`crate::sky_dome`],
    /// `sky.dome on|off`) in every mode; `false` (comparisons): the
    /// atmosphere's own sky, without one the flat colour of before.
    pub dome: bool,
    /// With the atmosphere's own sky (`dome` off): the light model's flat
    /// colour behind it, which shines through and makes it too bright and
    /// too pale, as before realism stage L1b (`sky.backing on`, comparisons).
    pub backing: bool,
}

impl Default for SkySettings {
    fn default() -> Self {
        Self {
            night_floor: ocw_sky::light::DEFAULT_NIGHT_FLOOR,
            mode: SkyMode::Atmosphere,
            lights: LightsMode::Auto,
            fog_override: None,
            legacy_fog: true,
            land_haze: 1.0,
            atmospheric_fog: true,
            dome: true,
            backing: false,
        }
    }
}

/// The atmospheric fog now (spec 4.6.4), for the distance the fog reaches
/// (`far_terrain::package_view`); `None`: switched off, or no sky yet.
#[derive(Resource, Debug, Clone, Copy, PartialEq, Default)]
pub struct AirFog(pub Option<AirHaze>);

/// [`AirFog`]'s haze.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AirHaze {
    pub haze: ocw_sky::haze::Haze,
    /// Bevy's atmosphere draws the sky (it hazes the land too).
    pub under_atmosphere: bool,
}

/// The share of the land haze (v6.72) the atmospheric fog takes at a low
/// sun: half, so the far hills do not glow and the sunset stays orange.
pub const AIR_FOG_LAND_HAZE: f32 = 0.5;

/// `c` (sRGB, values above 1 allowed) times the linear factors `tint`.
pub fn tinted(c: [f32; 3], tint: [f32; 3]) -> [f32; 3] {
    let l = Color::srgb(c[0], c[1], c[2]).to_linear();
    let t = Color::linear_rgb(l.red * tint[0], l.green * tint[1], l.blue * tint[2]).to_srgba();
    [t.red, t.green, t.blue]
}

/// Whether this GPU can draw Bevy's atmosphere: compute shaders and
/// storage textures of `Rgba16Float` (Bevy's own conditions). WebGL 2 has
/// neither (spec §14 Phase 10 B7): there the sky is drawn simple, whatever
/// `display.sky` says – the camera with the atmosphere would need a
/// storage buffer in the fragment stage, which WebGL 2 lacks.
#[derive(Resource, Debug, Clone, Copy, PartialEq, Eq)]
pub struct AtmosphereSupport(pub bool);

impl Default for AtmosphereSupport {
    fn default() -> Self {
        Self(true)
    }
}

/// The adapter's answer to [`AtmosphereSupport`].
pub fn atmosphere_supported(adapter: &bevy::render::renderer::RenderAdapter) -> bool {
    use bevy::render::render_resource::{DownlevelFlags, TextureFormat, TextureUsages};
    adapter
        .get_downlevel_capabilities()
        .flags
        .contains(DownlevelFlags::COMPUTE_SHADERS)
        && adapter
            .get_texture_format_features(TextureFormat::Rgba16Float)
            .allowed_usages
            .contains(TextureUsages::STORAGE_BINDING)
}

fn detect_atmosphere_support(
    adapter: Option<Res<bevy::render::renderer::RenderAdapter>>,
    mut support: ResMut<AtmosphereSupport>,
) {
    if let Some(adapter) = adapter
        && adapter.is_changed()
    {
        let ok = atmosphere_supported(&adapter);
        if support.0 != ok {
            if !ok {
                info!("sky: no atmosphere on this GPU (no compute shaders): the simple sky");
            }
            support.0 = ok;
        }
    }
}

/// Marks the sun (the scene's directional light).
#[derive(Component)]
pub struct Sun;

/// Marks the atmosphere entity.
#[derive(Component)]
struct SkyAtmosphere;

/// The bike lights of a rider were built (for these lamp anchors).
#[derive(Component)]
struct BikeLamps(Option<crate::riders::LampAnchors>);

/// One lamp of an avatar's bike (its default lamps or the fitted light
/// set): shown while the lights are on.
#[derive(Component, Debug, Clone, Copy)]
pub struct BikeLamp {
    /// The avatar whose bike it is on.
    pub avatar: Entity,
    pub kind: LampKind,
}

/// The current exposure (eased between frames).
#[derive(Resource, Default)]
pub(crate) struct ExposureState(pub(crate) Option<f32>);

pub struct SkyPlugin;

impl Plugin for SkyPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<SkySettings>()
            .init_resource::<ExposureState>()
            .init_resource::<AtmosphereSupport>()
            .init_resource::<AirFog>()
            .add_systems(
                Update,
                (
                    detect_atmosphere_support,
                    apply_sky,
                    crate::hemisphere::update,
                    atmosphere,
                    add_bike_lamps,
                    bike_lamps,
                )
                    .chain(),
            );
        crate::hemisphere::register(app);
        register_commands(app);
    }
}

/// Unit vector towards the sun in the scene (x east, y up, z south: the
/// local metres of routes and packages) from azimuth (clockwise from
/// north) and elevation.
pub fn sun_direction(azimuth_deg: f64, elevation_deg: f64) -> Vec3 {
    let (az, el) = (azimuth_deg.to_radians(), elevation_deg.to_radians());
    Vec3::new(
        (el.cos() * az.sin()) as f32,
        el.sin() as f32,
        -(el.cos() * az.cos()) as f32,
    )
}

/// A direction of true bearings (x east, y up, z south as
/// [`sun_direction`] makes it) in the drawn grid, whose true north is
/// `grid_north_deg` clockwise from its −z ([`crate::RideView::grid_north_deg`],
/// spec 4.7.5 E3 part 2): turned about the vertical, so a sun at azimuth
/// `a` stands at `a + grid_north_deg` in the scene.
pub fn grid_rotation(grid_north_deg: f64) -> Quat {
    Quat::from_rotation_y(-(grid_north_deg.to_radians()) as f32)
}

/// The sun light's transform: shining from `towards_sun` (its -Z axis
/// points away from the sun).
pub fn sun_transform(towards_sun: Vec3) -> Transform {
    let up = if towards_sun.y.abs() > 0.99 {
        Vec3::Z
    } else {
        Vec3::Y
    };
    Transform::default().looking_to(-towards_sun, up)
}

fn srgb(c: [f32; 3]) -> Color {
    Color::srgb(c[0], c[1], c[2])
}

/// `a` → `b` by `t` (0 … 1), mixed in linear light; sRGB in and out
/// (values above 1 allowed).
pub fn mix_linear(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    let t = t.clamp(0.0, 1.0);
    let to = |c: f32| {
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    let from = |l: f32| {
        if l <= 0.003_130_8 {
            12.92 * l
        } else {
            1.055 * l.powf(1.0 / 2.4) - 0.055
        }
    };
    [0, 1, 2].map(|i| from(to(a[i]) + (to(b[i]) - to(a[i])) * t))
}

/// `c` (sRGB, values above 1 allowed) times `k` (0 … 1) in linear light.
pub fn scale_linear(c: [f32; 3], k: f32) -> [f32; 3] {
    mix_linear([0.0; 3], c, k)
}

fn linear(c: [f32; 3]) -> Color {
    Color::linear_rgb(c[0], c[1], c[2])
}

type CameraParts = (
    Entity,
    Option<&'static mut DistanceFog>,
    Option<&'static mut Exposure>,
    Option<&'static mut AtmosphereSettings>,
);
/// Halo and pool meshes, white and red halo materials.
type LampAssets = (
    Handle<Mesh>,
    Handle<Mesh>,
    Handle<StandardMaterial>,
    Handle<StandardMaterial>,
);

#[allow(clippy::too_many_arguments)] // a Bevy system: one parameter per resource
pub(crate) fn apply_sky(
    view: Option<Res<RideView>>,
    settings: Res<SkySettings>,
    time: Res<Time>,
    mut exposure: ResMut<ExposureState>,
    ambient: Option<ResMut<GlobalAmbientLight>>,
    clear: Option<ResMut<ClearColor>>,
    mut suns: Query<
        (
            Entity,
            &mut DirectionalLight,
            &mut Transform,
            Option<&SunDisk>,
        ),
        With<Sun>,
    >,
    mut cameras: Query<CameraParts, With<FollowCamera>>,
    tunnels: Option<Res<crate::tunnel::Tunnels>>,
    clouds: Option<Res<crate::weather::clouds::CloudState>>,
    mut scene: Option<ResMut<crate::weather::SceneLight>>,
    mut commands: Commands,
    support: Res<AtmosphereSupport>,
    quality: Option<Res<crate::quality::RenderQuality>>,
    (air_fog, drawn): (
        Option<ResMut<AirFog>>,
        Option<Res<crate::sky_dome::DrawnSky>>,
    ),
    (mut hemisphere, feed, pollution): (
        ResMut<crate::hemisphere::HemisphereLight>,
        Option<ResMut<crate::light_grid::Feed>>,
        Option<Res<crate::night_sky::LightPollution>>,
    ),
) {
    let Some(sky) = view.as_ref().and_then(|v| v.sky.as_ref()) else {
        return;
    };
    // In a tunnel the hill above shades the rider (the terrain casts no
    // shadows in the renderer, only the thin tube would).
    let daylight = daylight_at_rider(view.as_deref(), tunnels.as_deref());
    let light = ocw_sky::light::light(sky.sky.sun.elevation_deg, settings.night_floor);
    let moon = &sky.sky.moon;
    let moonlight = ocw_sky::night::moonlight(moon.elevation_deg, moon.phase_angle_deg);
    let atmosphere = settings.mode == SkyMode::Atmosphere && support.0;
    let mut key = key_light(&sky.sky, &light, &moonlight, atmosphere);
    // True bearings in the drawn grid (spec 4.7.5 E3 part 2).
    key.towards = grid_rotation(view.as_ref().map_or(0.0, |v| v.grid_north_deg)) * key.towards;
    // The weather (spec §14 Phase 9, S4): clouds take the direct light
    // (a passing heap in front of the sun: its shadow sweeps over the
    // rider), overcast leaves a flat grey sky light, storms are dark.
    let weather = view.as_ref().and_then(|v| v.weather.as_ref());
    let cl = weather.map(|w| ocw_weather::light::cloud_light(&w.state));
    let direct = match (weather, &cl) {
        (Some(w), Some(cl)) => {
            let rider = view
                .as_deref()
                .and_then(crate::weather::clouds::rider_position);
            let shade = match (rider, clouds.as_deref()) {
                (Some(r), Some(c)) => crate::weather::clouds::sun_shade(
                    &w.state,
                    r,
                    c.ground_y.unwrap_or(r.y),
                    key.towards,
                    c.drift,
                ),
                _ => 1.0,
            };
            if shade < 1.0 || partly_cumulus(&w.state) {
                let haze = (-3.912 * 120.0 / w.state.visibility_m().max(1.0)).exp();
                shade * ocw_weather::light::sun_gaps(&w.state) * haze
            } else {
                cl.direct
            }
        }
        _ => 1.0,
    };
    let (flash, flash_towards) = weather.map_or((0.0, Vec3::Y), |w| {
        crate::weather::flash_now(w, view.as_ref().map_or(0.0, |v| v.elapsed_s))
    });
    for (e, mut sun, mut transform, disk) in &mut suns {
        let t = sun_transform(key.towards);
        if transform.rotation != t.rotation {
            transform.rotation = t.rotation;
        }
        // Written only when they change (realism plan O7), as everything
        // below: a paused sky in steady weather marks nothing as changed.
        let lux = key.lux * daylight * direct;
        let shadows = key.shadows && daylight > 0.0 && cl.is_none_or(|c| c.shadows);
        if sun.illuminance != lux || sun.color != key.colour || sun.shadow_maps_enabled != shadows {
            sun.illuminance = lux;
            sun.color = key.colour;
            sun.shadow_maps_enabled = shadows;
        }
        // The atmosphere draws a sun disc at the light: not at the moon
        // (it has its own disc, `night_sky`).
        let want = if key.moon {
            SunDisk {
                intensity: 0.0,
                ..SunDisk::EARTH
            }
        } else {
            SunDisk::EARTH
        };
        if disk.is_none_or(|d| d.intensity != want.intensity) {
            commands.entity(e).insert(want);
        }
    }
    let diffuse = cl.map_or(1.0, |c| c.diffuse);
    let grey = cl.map_or(0.0, |c| c.grey);
    let ambient_rgb = greyed(light.ambient_rgb, grey, 0.0);
    let ambient_now = (light.ambient + moonlight.ambient) * diffuse;
    if let Some(mut a) = ambient {
        let brightness = ambient_now + flash * crate::weather::FLASH_AMBIENT;
        // No alpha: the ride's ambient light, which the sky and the ground
        // share out (`pbr_ambient.wesl`); other scenes' own light stays flat.
        let color = linear(ambient_rgb).with_alpha(0.0);
        if a.brightness != brightness || a.color != color {
            a.brightness = brightness;
            a.color = color;
        }
    }
    // Grey fog and plain sky under clouds, darker in a storm.
    // The fog's colour: with the atmosphere its horizon as drawn (distant
    // terrain fades into the sky, spec §14 Phase 10, 10G), with the simple
    // sky the light model's (the sky is that colour).
    // Only where the view is limited (the render distance, a preset): the
    // unlimited view keeps the look it had.
    // A weather fog nearer than the view distance keeps its own colour
    // (the clouds' haze mixes the same into the sky).
    let weather_vis = view
        .as_deref()
        .and_then(|v| crate::weather::fog_visibility(v, clouds.as_deref()));
    let share = quality.as_deref().map_or(0.0, |q| {
        crate::quality::horizon_fog_share(q.0.view_m, weather_vis)
    });
    let air = settings
        .atmospheric_fog
        .then(|| ocw_sky::haze::haze(sky.sky.sun.elevation_deg, grey));
    // At sunset and in the dusk the land's haze is the drawn sky's horizon
    // (as drawn in the last frame), so the hills and the sky beside them
    // belong together (9B *The desktop's sky*); not in the weather's own
    // haze and under clouds.
    let drawn = drawn
        .and_then(|d| d.0)
        .filter(|_| atmosphere && settings.fog_override.is_none());
    let fit = if drawn.is_some() && air.is_some() {
        crate::sky_dome::horizon_fit(sky.sky.sun.elevation_deg)
            * land_haze_share(1.0, 0.0, weather_vis, grey)
    } else {
        0.0
    };
    let air = air.map(|h| match drawn {
        Some(d) if fit > 0.0 => fitted_haze(h, &d, fit),
        _ => h,
    });
    if let Some(mut f) = air_fog {
        let want = AirFog(air.map(|haze| AirHaze {
            haze,
            under_atmosphere: atmosphere,
        }));
        if *f != want {
            *f = want;
        }
    }
    // The atmospheric fog has one colour rule whatever the view distance.
    let share = if air.is_some() { 0.0 } else { share };
    let base_fog = match settings.fog_override {
        Some(c) => c,
        None if atmosphere && air.is_some() => mix_linear(
            light.fog_srgb,
            ocw_sky::light::atmosphere_fog_srgb(sky.sky.sun.elevation_deg),
            air.map_or(0.0, |h| h.horizon_share),
        ),
        None if atmosphere && !settings.legacy_fog && share > 0.0 => mix_linear(
            light.fog_srgb,
            scale_linear(
                ocw_sky::light::atmosphere_fog_srgb(sky.sky.sun.elevation_deg),
                quality
                    .as_deref()
                    .map_or(1.0, |q| crate::quality::horizon_fog_scale(q.0.view_m)),
            ),
            share,
        ),
        None => light.fog_srgb,
    };
    let base_fog = match drawn {
        Some(d) if fit > 0.0 => {
            let c = linear(d.away.to_array()).to_srgba();
            mix_linear(base_fog, [c.red, c.green, c.blue], fit)
        }
        _ => base_fog,
    };
    // Over the land a low sun's haze is darker and bluer than the sky's
    // horizon (spec 4.6.3, v6.72): only in a clear, unlimited view – a
    // limited view and the weather's fog keep the sky's colour, the land
    // fades into them.
    let land = match settings.fog_override {
        Some(_) => 0.0,
        None => land_haze_share(settings.land_haze, share, weather_vis, grey),
    };
    let land = if air.is_some() {
        land * AIR_FOG_LAND_HAZE
    } else {
        land
    };
    let base_fog = ocw_sky::light::land_fog_srgb(base_fog, sky.sky.sun.elevation_deg, land);
    let base_fog = match air {
        Some(h) if settings.fog_override.is_none() => tinted(base_fog, h.tint),
        _ => base_fog,
    };
    let darkness = cl.map_or(0.0, |c| c.darkness);
    // A flash lights the rain and the haze too.
    let fog_srgb = flashed(greyed(base_fog, grey, darkness), flash);
    // The plain sky and the weather's haze in the clouds keep the light
    // model's colour (the clouds' haze is the sky's, not the view's limit).
    let haze_srgb = flashed(greyed(light.fog_srgb, grey, darkness), flash);
    if let Some(mut c) = clear {
        let want = if atmosphere && !settings.backing {
            behind_atmosphere(haze_srgb, sky.sky.sun.elevation_deg)
        } else {
            srgb(haze_srgb)
        };
        if c.0 != want {
            c.0 = want;
        }
    }
    // The exposure follows part of the clouds' darkening, as the eye does.
    let target_ev = light.ev100 + cl.map_or(0.0, |c| c.stops * 0.7);
    let ev = ocw_sky::light::adapt_ev(
        exposure.0.unwrap_or(target_ev),
        target_ev,
        time.delta_secs(),
    );
    if exposure.0 != Some(ev) {
        exposure.0 = Some(ev);
    }
    let (key_lux, key_rgb) = if key.moon {
        (moonlight.lux, Vec3::from(moonlight.rgb))
    } else {
        (light.sun_lux, Vec3::from(light.sun_rgb))
    };
    // The same ambient light by where it comes from: the sky above, the
    // ground below (spec 4.6.7).
    {
        use crate::hemisphere::{Sources, night_floor, on_level, sky_colour, town_tint};
        let flat = Vec3::from(ambient_rgb);
        let sky_rgb = Vec3::from(greyed(sky_colour(light.ambient_rgb), grey, 0.0));
        let flash = flash * crate::weather::FLASH_AMBIENT;
        let el = sky.sky.sun.elevation_deg;
        let pollution = pollution.map_or(0.0, |p| p.0);
        let parts = ocw_sky::night::sky_parts(el, &light, &moonlight, pollution, grey);
        let tint = town_tint(&parts, sky_rgb);
        let want = Some(Sources {
            flat: flat * (ambient_now + flash),
            sky: sky_rgb * tint * ambient_now + flat * flash,
            sun: on_level(key_lux * daylight * direct, key_rgb, key.towards.y),
            floor: flat * tint * night_floor(settings.night_floor, light.ev100) * diffuse,
        });
        if hemisphere.sources != want {
            hemisphere.sources = want;
        }
        // The same for the light grid, which finds the shade of a tunnel
        // by itself and is too slow for a heap's shadow or a flash.
        if let (Some(mut feed), Some(s)) = (feed, want) {
            let turn = grid_rotation(view.as_ref().map_or(0.0, |v| v.grid_north_deg));
            let sides = [
                sun_direction(sky.sky.sun.azimuth_deg, el),
                sun_direction(moon.azimuth_deg, moon.elevation_deg),
            ]
            .map(|d| turn * d);
            let (own, sky_side, base) = crate::light_grid::sky_of(&parts, sky_rgb, diffuse, sides);
            let want = crate::light_grid::Feed {
                towards: key.towards,
                key: crate::light_grid::white(key_lux * cl.map_or(1.0, |c| c.direct), key_rgb),
                moon: key.moon,
                sky: own,
                sky_side,
                base,
                overcast: grey,
                flat: flat * ambient_now,
                floor: s.floor,
            };
            if *feed != want {
                *feed = want;
            }
        }
    }
    if let Some(scene) = scene.as_deref_mut() {
        let want = crate::weather::SceneLight {
            towards: key.towards,
            key_lux: key_lux * daylight,
            key_rgb,
            ambient: ambient_now,
            ambient_rgb: Vec3::from(ambient_rgb),
            fog: {
                let l = srgb(haze_srgb).to_linear();
                Vec3::new(l.red, l.green, l.blue)
            },
            flash,
            flash_towards,
        };
        if *scene != want {
            *scene = want;
        }
    }
    // Towards a low sun the horizon is warmer and brighter: the fog's
    // directional-light term (10G), where the horizon colour is used.
    // The atmospheric fog (4.6.4) has its own glow, with every sky.
    let horizon_glow =
        (share > 0.0 && atmosphere && !settings.legacy_fog && settings.fog_override.is_none())
            .then(|| {
                ocw_sky::light::sun_glow_lin(sky.sky.sun.elevation_deg)
                    .map(|c| c * share * (1.0 - grey))
            });
    let (glow, glow_exponent) = match air {
        Some(h) => (Some(h.glow), ocw_sky::haze::GLOW_EXPONENT),
        None => (horizon_glow, ocw_sky::light::SUN_GLOW_EXPONENT),
    };
    let glow = glow.filter(|_| !key.moon).and_then(|g| {
        let l = key.colour.to_linear();
        ocw_sky::light::fog_light_colour(g, [l.red, l.green, l.blue], key.lux * daylight, ev)
    });
    let glow_colour = glow.map_or(Color::NONE, |c| Color::linear_rgba(c[0], c[1], c[2], 1.0));
    // The atmosphere's own haze over the land (its aerial perspective)
    // reaches less far at a low sun (v6.72): the far hills keep more of
    // their colour.
    let aerial_m = ocw_sky::light::land_aerial_m(sky.sky.sun.elevation_deg, land);
    for (e, fog, cam_exposure, atmosphere_settings) in &mut cameras {
        if let Some(mut a) = atmosphere_settings
            && (a.aerial_view_lut_max_distance - aerial_m).abs() > 50.0
        {
            a.aerial_view_lut_max_distance = aerial_m;
        }
        if let Some(mut fog) = fog {
            let colour = srgb(fog_srgb);
            if fog.color != colour {
                fog.color = colour;
            }
            if fog.directional_light_color != glow_colour
                || fog.directional_light_exponent != glow_exponent
            {
                fog.directional_light_color = glow_colour;
                fog.directional_light_exponent = glow_exponent;
            }
        }
        match cam_exposure {
            Some(mut x) => {
                if x.ev100 != ev {
                    x.ev100 = ev;
                }
            }
            None => {
                commands.entity(e).insert(Exposure { ev100: ev });
            }
        }
    }
}

/// The haze `h` moved by `fit` (0 … 1) to the drawn sky's horizon: no tint of
/// its own, no colour added before the others, its glow towards the sun the
/// sky's.
fn fitted_haze(
    h: ocw_sky::haze::Haze,
    sky: &crate::sky_dome::SkyColours,
    fit: f32,
) -> ocw_sky::haze::Haze {
    let to = |a: [f32; 3], b: [f32; 3]| std::array::from_fn(|i| a[i] + (b[i] - a[i]) * fit);
    ocw_sky::haze::Haze {
        inscattering: to(h.inscattering, h.extinction),
        glow: to(h.glow, (sky.sun - sky.away).max(Vec3::ZERO).to_array()),
        tint: to(h.tint, [1.0; 3]),
        ..h
    }
}

/// The camera's clear colour behind Bevy's atmosphere. The atmosphere adds
/// its light to `clear × what the air lets through`, so a bright colour here
/// shines through its sky: black, but for the night's floor (the light
/// model's colour, `haze_srgb`), which the atmosphere does not know. Seen
/// only where the sky dome is not drawn (yet).
pub fn behind_atmosphere(haze_srgb: [f32; 3], sun_el_deg: f64) -> Color {
    srgb(scale_linear(
        haze_srgb,
        crate::sky_dome::night_share(sun_el_deg),
    ))
}

/// The weather's visibility (m) from which the land haze is all there, and
/// below which it is gone (mist, fog, rain: the weather's own colour).
pub const LAND_HAZE_VIS_M: (f32, f32) = (8_000.0, 20_000.0);

/// How much of the land haze the fog takes (0 … 1): the setting `k`,
/// none where the fog has the sky's horizon colour for a limited view
/// (`horizon_share`, [`crate::quality::horizon_fog_share`]), fading out
/// with the weather's visibility (`weather_vis_m`, [`LAND_HAZE_VIS_M`])
/// and under an overcast sky (`grey`, the clouds' grey).
pub fn land_haze_share(k: f32, horizon_share: f32, weather_vis_m: Option<f32>, grey: f32) -> f32 {
    let (lo, hi) = LAND_HAZE_VIS_M;
    let by_weather = weather_vis_m.map_or(1.0, |v| ((v - lo) / (hi - lo)).clamp(0.0, 1.0));
    k.clamp(0.0, 1.0)
        * (1.0 - horizon_share.clamp(0.0, 1.0))
        * by_weather
        * (1.0 - grey.clamp(0.0, 1.0))
}

/// Broken heaps: the sun is either out or behind a cloud (the shade at the
/// rider), not the average of the cover.
fn partly_cumulus(w: &ocw_weather::WeatherState) -> bool {
    matches!(
        w.cloud_type,
        ocw_weather::CloudType::Cumulus | ocw_weather::CloudType::Cumulonimbus
    ) && w.cloud_cover > 0.02
        && w.cloud_cover < 0.97
}

/// The fog colour during a lightning flash: towards a bluish white.
pub fn flashed(rgb: [f32; 3], flash: f32) -> [f32; 3] {
    let k = (flash * 0.7).clamp(0.0, 0.85);
    let white = [0.82, 0.85, 0.95];
    [0, 1, 2].map(|i| rgb[i] + (white[i] - rgb[i]) * k)
}

/// `rgb` towards its own grey by `grey` (0–1), darkened by `dark` (storm
/// clouds: up to 45 %).
pub fn greyed(rgb: [f32; 3], grey: f32, dark: f32) -> [f32; 3] {
    let l = 0.2126 * rgb[0] + 0.7152 * rgb[1] + 0.0722 * rgb[2];
    let g = grey.clamp(0.0, 1.0);
    let k = 1.0 - 0.45 * dark.clamp(0.0, 1.0) * g;
    rgb.map(|c| (c + (l - c) * g) * k)
}

/// The scene's one directional light: the sun, or at night the moon.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct KeyLight {
    /// Unit vector towards the light (scene axes).
    pub towards: Vec3,
    pub lux: f32,
    pub colour: Color,
    pub shadows: bool,
    /// The moon is the light.
    pub moon: bool,
}

/// Whether the key light is the moon: from the sun 1° down on (its last limb
/// is long gone), while the moon is up. The one rule for the light, the
/// mountains' shadow ([`crate::terrain_shadow`]) and the far forests.
pub fn moon_is_key(sky: &ocw_sky::Sky) -> bool {
    sky.sun.elevation_deg <= -1.0 && ocw_sky::light::sun_visible(sky.moon.elevation_deg) > 0.0
}

/// Towards the key light, by true bearings.
pub fn key_direction(sky: &ocw_sky::Sky) -> Vec3 {
    if moon_is_key(sky) {
        sun_direction(sky.moon.azimuth_deg, sky.moon.elevation_deg)
    } else {
        sun_direction(sky.sun.azimuth_deg, sky.sun.elevation_deg)
    }
}

/// The key light for a sky: the sun while it is up (or brighter), else
/// the moon. With Bevy's atmosphere the light is given above the
/// atmosphere (it reddens and dims it itself).
pub fn key_light(
    sky: &ocw_sky::Sky,
    light: &ocw_sky::Light,
    moonlight: &ocw_sky::Moonlight,
    atmosphere: bool,
) -> KeyLight {
    let sun_up = sky.sun.elevation_deg > -1.0;
    if moon_is_key(sky) {
        let rgb = ocw_sky::night::MOON_RGB;
        let (lux, colour) = if atmosphere {
            (moonlight.lux_space, linear(rgb))
        } else {
            (moonlight.lux, linear(moonlight.rgb))
        };
        return KeyLight {
            towards: key_direction(sky),
            lux,
            colour,
            shadows: moonlight.shadows,
            moon: true,
        };
    }
    let (lux, colour) = if atmosphere {
        (light.sun_lux_space * sun_up as u8 as f32, Color::WHITE)
    } else {
        (light.sun_lux, linear(light.sun_rgb))
    };
    KeyLight {
        towards: key_direction(sky),
        lux,
        colour,
        shadows: light.shadows,
        moon: false,
    }
}

/// Spawns or removes Bevy's atmosphere with the sky mode.
fn atmosphere(
    mut commands: Commands,
    view: Option<Res<RideView>>,
    settings: Res<SkySettings>,
    media: Option<ResMut<Assets<ScatteringMedium>>>,
    existing: Query<Entity, With<SkyAtmosphere>>,
    cameras: Query<(Entity, Has<AtmosphereSettings>), With<FollowCamera>>,
    support: Res<AtmosphereSupport>,
) {
    let want = settings.mode == SkyMode::Atmosphere
        && support.0
        && view.as_ref().is_some_and(|v| v.sky.is_some());
    let Some(mut media) = media else { return };
    if want && existing.is_empty() {
        let medium = media.add(ScatteringMedium::default());
        commands.spawn((SkyAtmosphere, Atmosphere::earth(medium)));
    } else if !want {
        for e in &existing {
            commands.entity(e).despawn();
        }
    }
    for (cam, has) in &cameras {
        if want && !has {
            commands.entity(cam).insert(AtmosphereSettings::default());
        } else if !want && has {
            commands.entity(cam).remove::<AtmosphereSettings>();
        }
    }
}

/// Colours of the front and rear lamps (linear, above 1: they glow).
pub const LAMP_WHITE: LinearRgba = LinearRgba::rgb(6.0, 5.7, 5.1);
pub const LAMP_RED: LinearRgba = LinearRgba::rgb(5.0, 0.12, 0.06);

/// The reference light set's lamps (lm): the catalogue's StVZO set
/// (`lights.set`) glows like [`LAMP_WHITE`] / [`LAMP_RED`] and its beam
/// is [`BEAM_LM_PER_LM`] × 300 lm.
pub const REF_FRONT_LM: f32 = 300.0;
pub const REF_REAR_LM: f32 = 15.0;
/// The local rider's beam (Bevy lm) per lamp lm: tuned with the night's
/// exposure and floor (`display.night_brightness`), not photometric.
pub const BEAM_LM_PER_LM: f32 = 40.0;

/// How far from the camera another rider's lamps may be real light
/// sources (m; the light budget, [`crate::quality::QualityPreset::rider_lights`]).
pub const RIDER_LIGHT_RANGE_M: f32 = 60.0;
/// How far from the camera a rider's drawn light pool shows (m).
pub const POOL_VIEW_M: f32 = 300.0;
/// From this distance from the camera (m) on, a lamp's halo grows with the
/// distance, so it stays a few pixels wide: a lamp is seen from afar.
pub const HALO_REF_M: f32 = 20.0;
/// The halos' radius at [`HALO_REF_M`] (m), front and rear, for a lamp of
/// size 1 ([`LampLook::front_size`]).
const HALO_FRONT_M: f32 = 0.045;
const HALO_REAR_M: f32 = 0.035;
/// The halo's glow: a share of the lens's.
const HALO_SHARE: f32 = 0.5;
/// The rear light's red light on the road: Bevy lm per lamp lm and reach.
const REAR_LM_PER_LM: f32 = 8.0;
const REAR_REACH_M: f32 = 4.0;
/// The rear light's cone (outer half angle, rad): wide, backwards.
const REAR_CONE: f32 = 0.9;
/// The drawn light pool's glow for the reference set (linear, added to
/// the road's colour; unlit, so tuned against the night's exposure).
const POOL_GLOW: f32 = 0.22;

/// What a bike's lamps look like in the ride (spec §14 Phase 9 Q3:
/// brightness and colour from the part – the default lamps or the fitted
/// light set).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LampLook {
    /// The lenses' glow (linear, above 1: they glow).
    pub front: LinearRgba,
    pub rear: LinearRgba,
    /// The far glows' size (1: the light set's lamp).
    pub front_size: f32,
    pub rear_size: f32,
    /// The local rider's beam on the road: power, reach, colour and its
    /// cone (outer and inner half angles, rad).
    pub beam_lm: f32,
    pub beam_range_m: f32,
    pub beam_colour: Color,
    pub beam_outer: f32,
    pub beam_inner: f32,
    /// How steeply the beam points down (drop per metre ahead): a small
    /// lamp lights the road just ahead, a strong one farther on.
    pub beam_drop: f32,
    /// The rear lamp's red light on the road behind (Bevy lm, reach m).
    pub rear_light_lm: f32,
    pub rear_light_range_m: f32,
    /// The drawn light pool on the road ahead (riders without a real beam,
    /// beyond the light budget): its glow (linear, added) and its length (m).
    pub pool: LinearRgba,
    pub pool_m: f32,
}

fn hex_linear(c: u32) -> LinearRgba {
    let [_, r, g, b] = c.to_be_bytes();
    LinearRgba::from(Color::srgb_u8(r, g, b))
}

/// The lamps of light set `spec` (pure): the glow grows with the square
/// root of the flux (as the eye sees it), the beam with the flux, its reach
/// with its square root (the inverse-square law), its cone a little wider
/// for a stronger lamp (a small commuter lamp lights a short, narrower
/// cone); a dark lamp (0 lm) does not glow.
pub fn lamp_look(spec: &ocw_assets::parts::LightSpec) -> LampLook {
    let glow = |c: u32, lm: u32, reference: f32, k: f32| {
        hex_linear(c) * (k * (lm as f32 / reference).sqrt())
    };
    let front = spec.front_lm as f32 / REF_FRONT_LM;
    let rear = spec.rear_lm as f32 / REF_REAR_LM;
    // Far away a lamp reads as a point of light: the small default lamps
    // stay at least 0.8 of the set's glow box (else under a pixel).
    let size = |share: f32| share.sqrt().clamp(0.8, 1.5);
    let cone = front.sqrt().min(1.5);
    LampLook {
        front: glow(spec.front_colour, spec.front_lm, REF_FRONT_LM, 6.0),
        rear: glow(spec.rear_colour, spec.rear_lm, REF_REAR_LM, 5.0),
        front_size: size(front),
        rear_size: size(rear),
        beam_lm: spec.front_lm as f32 * BEAM_LM_PER_LM,
        beam_range_m: (45.0 * front.sqrt()).clamp(15.0, 90.0),
        beam_colour: Color::from(hex_linear(spec.front_colour)),
        beam_outer: 0.3 + 0.12 * cone,
        beam_inner: 0.14 + 0.08 * cone,
        beam_drop: 0.2 - 0.08 * cone,
        rear_light_lm: spec.rear_lm as f32 * REAR_LM_PER_LM,
        rear_light_range_m: REAR_REACH_M * rear.sqrt().clamp(0.6, 1.5),
        pool: hex_linear(spec.front_colour) * (POOL_GLOW * front.sqrt().clamp(0.5, 1.6)),
        pool_m: (0.5 * (45.0 * front.sqrt()).clamp(15.0, 90.0)).max(6.0),
    }
}

/// The small default lamps every bike carries (Phase 9 Q3, changed
/// 2026-11-19): the base part of the slot `lights` for the bike's type
/// (`lights.none.base`, "Basic lights": a ~60 lm commuter lamp, a small
/// red LED).
pub fn default_lights(bike: ocw_core::ProfileId) -> ocw_assets::parts::LightSpec {
    ocw_assets::shipped::catalogue()
        .base(ocw_assets::parts::Slot::Lights, bike.bike())
        .and_then(|p| p.light)
        .unwrap_or(ocw_assets::parts::LightSpec {
            front_lm: 60,
            rear_lm: 4,
            front_colour: 0xFFF4E6,
            rear_colour: 0xFF2614,
        })
}

/// The lamps of a bike with these parts: the fitted light set (the
/// upgrade) or else the bike's default lamps – every bike has lights.
pub fn bike_lights(bike: ocw_core::ProfileId, parts: &[String]) -> ocw_assets::parts::LightSpec {
    fitted_lights(parts).unwrap_or_else(|| default_lights(bike))
}

/// The light set fitted to a bike with these parts (catalogue ids), if
/// any: the first part of the slot `lights` that is not the base (whose
/// default lamps every bike has, [`default_lights`]).
pub fn fitted_lights(parts: &[String]) -> Option<ocw_assets::parts::LightSpec> {
    let cat = ocw_assets::shipped::catalogue();
    parts.iter().find_map(|id| {
        cat.get(id)
            .filter(|p| p.slot == ocw_assets::parts::Slot::Lights && !p.is_base())
            .and_then(|p| p.light)
    })
}

/// What a [`BikeLamp`] is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LampKind {
    /// The front / rear lamp's halo: a glow around the lens that grows with
    /// the distance from the camera, so a lamp is seen from afar.
    FrontGlow,
    RearGlow,
    /// The front lamp's beam on the road (a spot light, no shadows): every
    /// rider has one, lit for the own rider and the nearest others within
    /// the light budget ([`lit_riders`]).
    Beam,
    /// The rear lamp's red light on the road behind (a dim spot light backwards and down,
    /// no shadows), under the same budget as the beam.
    RearLight,
    /// The drawn light pool on the road ahead of a rider beyond the budget
    /// (no real beam): its light still shows on the road.
    Pool,
}

impl LampKind {
    /// A real light source (under the light budget).
    pub fn is_light(self) -> bool {
        matches!(self, Self::Beam | Self::RearLight)
    }
}

/// Unlit: the base colour is what shows (an unlit material ignores the
/// emissive – the lamps were black before S2).
fn lamp_material(c: LinearRgba) -> StandardMaterial {
    StandardMaterial {
        base_color: c.into(),
        emissive: c,
        unlit: true,
        fog_enabled: false,
        ..default()
    }
}

/// How a lamp's glow material is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum GlowKind {
    /// The lens itself (opaque).
    Lens,
    /// The halo around it: added to what is behind, through the fog.
    Halo,
    /// The light pool on the road: added, in the fog.
    Pool,
}

fn glow_material(c: LinearRgba, kind: GlowKind) -> StandardMaterial {
    match kind {
        GlowKind::Lens => lamp_material(c),
        GlowKind::Halo | GlowKind::Pool => StandardMaterial {
            alpha_mode: AlphaMode::Add,
            fog_enabled: kind == GlowKind::Pool,
            cull_mode: None,
            ..lamp_material(c)
        },
    }
}

/// The drawn light pool (unit size): a fan on the ground from the front
/// wheel (z 0) to 1 ahead (-Z), half as wide as long at the far end
/// (scaled by the beam's cone), brightest near the bike and in its middle,
/// fading to nothing at the sides and the far end (vertex colours; added).
pub fn pool_mesh() -> Mesh {
    use bevy::asset::RenderAssetUsages;
    use bevy::mesh::{Indices, PrimitiveTopology};
    const ROWS: u32 = 10;
    let (mut positions, mut colours) = (Vec::new(), Vec::new());
    for i in 0..=ROWS {
        let t = i as f32 / ROWS as f32;
        let half = 0.15 + 0.85 * t;
        // Fades in over the first tenth, out towards the far end.
        let k = (t / 0.1).min(1.0) * (1.0 - t).powf(1.4);
        for (x, c) in [
            (-half, 0.0),
            (-0.45 * half, 0.6 * k),
            (0.0, k),
            (0.45 * half, 0.6 * k),
            (half, 0.0),
        ] {
            positions.push([x, 0.0, -t]);
            colours.push([c, c, c, 1.0]);
        }
    }
    let mut indices = Vec::new();
    for i in 0..ROWS {
        for j in 0..4 {
            let a = i * 5 + j;
            let (b, c, d) = (a + 1, a + 5, a + 6);
            // Counter-clockwise seen from above (+Y).
            indices.extend([a, c, b, b, c, d]);
        }
    }
    let n = positions.len();
    Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::default(),
    )
    .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, positions)
    .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, vec![[0.0, 1.0, 0.0]; n])
    .with_inserted_attribute(Mesh::ATTRIBUTE_COLOR, colours)
    .with_inserted_indices(Indices::U32(indices))
}

/// Gives every rider (the avatar's [`crate::riders::LampAnchors`], from
/// the lenses of its bike model – every exported bike has its default
/// lamps, Phase 9 Q3; not the ghost) the same lamps: halos around its
/// front and rear lens, a front beam (spot light) and a red rear light
/// (a dim spot light backwards), both lit only within the light budget, and the drawn
/// light pool on the road for when they are not (spec 14 Phase 9, 9I-S2
/// *Bike lights*; the bug of 2026-11-30: before, only the own rider had a
/// beam and the others' lamps were tiny lenses). The near lenses glow
/// themselves ([`crate::riders::BikeLens`]). A model without lenses gets
/// none.
///
/// The lamps follow the anchors: an avatar whose lamp anchors change (or
/// arrive late) gets its lamps again – the old ones go – so no rebuild of
/// a rider's model ever leaves it without lamps (a rebuilt avatar is a new
/// entity anyway, [`crate::riders`]).
fn add_bike_lamps(
    mut commands: Commands,
    avatars: Query<(
        Entity,
        &Avatar,
        Option<&crate::riders::LampAnchors>,
        Option<&BikeLamps>,
    )>,
    existing: Query<(Entity, &BikeLamp)>,
    meshes: Option<ResMut<Assets<Mesh>>>,
    materials: Option<ResMut<Assets<StandardMaterial>>>,
    mut cache: Local<Option<LampAssets>>,
) {
    let stale: Vec<Entity> = avatars
        .iter()
        .filter(|(_, _, anchors, built)| built.is_none_or(|b| b.0 != anchors.copied()))
        .map(|(e, ..)| e)
        .collect();
    if stale.is_empty() {
        return;
    }
    let (Some(mut meshes), Some(mut materials)) = (meshes, materials) else {
        return;
    };
    // Lamps built for other anchors (still alive if their nodes are).
    for (l, lamp) in &existing {
        if stale.contains(&lamp.avatar) {
            commands.entity(l).try_despawn();
        }
    }
    let (halo, pool, white, red) = cache
        .get_or_insert_with(|| {
            (
                meshes.add(Sphere::new(1.0).mesh().ico(2).expect("ico sphere")),
                meshes.add(pool_mesh()),
                materials.add(glow_material(LAMP_WHITE * HALO_SHARE, GlowKind::Halo)),
                materials.add(glow_material(LAMP_RED * HALO_SHARE, GlowKind::Halo)),
            )
        })
        .clone();
    for (e, avatar, anchors, _) in stale.iter().filter_map(|e| avatars.get(*e).ok()) {
        commands.entity(e).insert(BikeLamps(anchors.copied()));
        let Some(anchors) = anchors.filter(|_| avatar.id != GHOST_ID) else {
            continue;
        };
        for (anchor, kind, material) in [
            (anchors.front, LampKind::FrontGlow, white.clone()),
            (anchors.rear, LampKind::RearGlow, red.clone()),
        ] {
            let Some((node, at)) = anchor else { continue };
            commands.spawn((
                BikeLamp { avatar: e, kind },
                Mesh3d(halo.clone()),
                MeshMaterial3d(material),
                Transform::from_translation(at).with_scale(Vec3::splat(HALO_FRONT_M)),
                Visibility::Hidden,
                NotShadowCaster,
                bevy::light::NotShadowReceiver,
                ChildOf(node),
            ));
        }
        if let Some((node, at)) = anchors.front {
            commands.spawn((
                BikeLamp {
                    avatar: e,
                    kind: LampKind::Beam,
                },
                SpotLight {
                    color: Color::srgb(1.0, 0.96, 0.9),
                    intensity: 60.0 * BEAM_LM_PER_LM,
                    range: 20.0,
                    outer_angle: 0.35,
                    inner_angle: 0.18,
                    shadow_maps_enabled: false,
                    ..default()
                },
                // Ahead and a little down onto the road.
                Transform::from_translation(at).looking_to(beam_dir(0.16), Vec3::Y),
                Visibility::Hidden,
                ChildOf(node),
            ));
            // On the avatar's root (on the road), held level against the
            // lean every frame.
            commands.spawn((
                BikeLamp {
                    avatar: e,
                    kind: LampKind::Pool,
                },
                Mesh3d(pool.clone()),
                MeshMaterial3d(white.clone()),
                Transform::default(),
                Visibility::Hidden,
                NotShadowCaster,
                bevy::light::NotShadowReceiver,
                ChildOf(e),
            ));
        }
        if let Some((node, at)) = anchors.rear {
            commands.spawn((
                BikeLamp {
                    avatar: e,
                    kind: LampKind::RearLight,
                },
                // A wide cone backwards and down (+Z is behind): onto the road,
                // not onto the rider's own legs.
                SpotLight {
                    color: Color::srgb(1.0, 0.1, 0.05),
                    intensity: 4.0 * REAR_LM_PER_LM,
                    range: REAR_REACH_M,
                    radius: 0.02,
                    outer_angle: REAR_CONE,
                    inner_angle: 0.5 * REAR_CONE,
                    shadow_maps_enabled: false,
                    ..default()
                },
                // Just behind the lens.
                Transform::from_translation(at + Vec3::Z * 0.04)
                    .looking_to(Vec3::new(0.0, -0.45, 1.0), Vec3::Y),
                Visibility::Hidden,
                ChildOf(node),
            ));
        }
    }
}

/// The beam's direction in the lamp node's frame: ahead (-Z), dropping
/// `drop` per metre.
fn beam_dir(drop: f32) -> Vec3 {
    Vec3::new(0.0, -drop, -1.0)
}

/// Whether the bike lights are on (the viewer's `display.bike_lights` and
/// the light of the shared world clock: the same on every client).
pub fn lamps_on(mode: LightsMode, light: Option<&ocw_sky::Light>) -> bool {
    match mode {
        LightsMode::On => true,
        LightsMode::Off => false,
        LightsMode::Auto => light.is_some_and(|l| l.lights_on),
    }
}

/// Whether a rider's lamps are on: [`lamps_on`], or in `auto` while the
/// rider is in a tunnel (`daylight` its share of direct sunlight there,
/// [`crate::tunnel::daylight_share`]; 1 outside) – each rider by its own
/// place, so a rider in a tunnel switches on alone.
pub fn rider_lamps_on(mode: LightsMode, light: Option<&ocw_sky::Light>, daylight: f32) -> bool {
    lamps_on(mode, light) || (mode == LightsMode::Auto && light.is_some() && daylight < 1.0)
}

/// The riders whose lamps are real light sources (the light budget):
/// every local one, and of the others (`(id, local, distance from the
/// camera in m)`, lights on) the `budget` nearest within `range_m`.
pub fn lit_riders<T: Copy>(riders: &[(T, bool, f32)], budget: usize, range_m: f32) -> Vec<T> {
    let mut out: Vec<T> = riders.iter().filter(|r| r.1).map(|r| r.0).collect();
    let mut others: Vec<&(T, bool, f32)> =
        riders.iter().filter(|r| !r.1 && r.2 <= range_m).collect();
    others.sort_by(|a, b| a.2.total_cmp(&b.2));
    out.extend(others.into_iter().take(budget).map(|r| r.0));
    out
}

/// A lamp halo's scale: its radius at the lamp's `size`, growing with the
/// `distance` from the camera beyond [`HALO_REF_M`].
pub fn halo_scale(rear: bool, size: f32, distance: f32) -> f32 {
    let r = if rear { HALO_REAR_M } else { HALO_FRONT_M };
    r * size * (distance / HALO_REF_M).max(1.0)
}

/// Share of direct sunlight at the local rider: 0 deep in a tunnel
/// ([`crate::tunnel::daylight_share`]), else 1.
pub fn daylight_at_rider(view: Option<&RideView>, tunnels: Option<&crate::tunnel::Tunnels>) -> f32 {
    match (view.and_then(RideView::local), tunnels) {
        (Some(local), Some(t)) => crate::tunnel::daylight_share(&t.stretches, local.state.distance),
        _ => 1.0,
    }
}

/// [`daylight_at_rider`] of every rider (the tunnels are known on the
/// local rider's track: for the riders on it, the others are outside).
pub fn daylight_at_riders<'a>(
    view: &'a RideView,
    tunnels: Option<&'a crate::tunnel::Tunnels>,
) -> impl Iterator<Item = (ocw_core::RiderId, f32)> + 'a {
    let local_track = view
        .local()
        .map(|l| view.track(l.id) as *const dyn ocw_world::Track);
    view.riders.iter().map(move |r| {
        let same = local_track.is_some_and(|t| std::ptr::addr_eq(t, view.track(r.id) as *const _));
        let daylight = match tunnels {
            Some(t) if same => crate::tunnel::daylight_share(&t.stretches, r.state.distance),
            _ => 1.0,
        };
        (r.id, daylight)
    })
}

/// The glow materials of the lamps, by colour and kind.
#[derive(Default)]
struct GlowMaterials(std::collections::HashMap<([u32; 3], GlowKind), Handle<StandardMaterial>>);

impl GlowMaterials {
    fn get(
        &mut self,
        assets: &mut Assets<StandardMaterial>,
        c: LinearRgba,
        kind: GlowKind,
    ) -> Handle<StandardMaterial> {
        let key = ([c.red.to_bits(), c.green.to_bits(), c.blue.to_bits()], kind);
        self.0
            .entry(key)
            .or_insert_with(|| assets.add(glow_material(c, kind)))
            .clone()
    }
}

/// An avatar's lamps in a frame.
#[derive(Clone, Copy)]
struct LampState {
    look: LampLook,
    on: bool,
    /// Where the avatar is.
    at: GlobalTransform,
}

/// What [`bike_lamps`] keeps between frames.
#[derive(Default)]
struct LampScratch {
    index: crate::riders::ViewIndex,
    states: bevy::ecs::entity::EntityHashMap<LampState>,
    /// The look of the lamps of an avatar without a rider in the view.
    fallback: Option<LampLook>,
    /// The last frame found (and left) every lamp dark.
    dark: bool,
}

/// Per frame: which riders' lamps are on (each by its own place), which
/// of them get real lights (the budget), and every lamp's look.
#[allow(clippy::type_complexity, clippy::too_many_arguments)] // a Bevy system
fn bike_lamps(
    view: Option<Res<RideView>>,
    settings: Res<SkySettings>,
    tunnels: Option<Res<crate::tunnel::Tunnels>>,
    quality: Option<Res<crate::quality::RenderQuality>>,
    avatars: Query<(Entity, &Avatar, &GlobalTransform)>,
    cameras: Query<&GlobalTransform, With<FollowCamera>>,
    mut lamps: Query<(
        &BikeLamp,
        &mut Visibility,
        &mut Transform,
        &GlobalTransform,
        Option<&mut SpotLight>,
        Option<&mut MeshMaterial3d<StandardMaterial>>,
    )>,
    mut lenses: Query<
        (
            &crate::riders::BikeLens,
            &mut MeshMaterial3d<StandardMaterial>,
        ),
        Without<BikeLamp>,
    >,
    new_lamps: Query<(), Or<(Added<BikeLamp>, Added<crate::riders::BikeLens>)>>,
    materials: Option<ResMut<Assets<StandardMaterial>>>,
    mut glows: Local<GlowMaterials>,
    mut scratch: Local<LampScratch>,
) {
    let scratch = &mut *scratch;
    let light = view
        .as_ref()
        .and_then(|v| v.sky.as_ref())
        .map(|s| s.sky.light);
    let sky_on = lamps_on(settings.lights, light.as_ref());
    let riders = view.as_ref().map_or(&[][..], |v| &v.riders);
    // Each rider by its own place: in a tunnel the lights go on, as
    // cyclists switch them on there (the tunnels are known on the local
    // rider's track: for the riders on it).
    let local_track = view.as_ref().and_then(|v| {
        v.local()
            .map(|l| v.track(l.id) as *const dyn ocw_world::Track)
    });
    let on = |v: &RideView, r: &crate::RiderView| {
        let daylight = match tunnels.as_deref() {
            Some(t)
                if !t.stretches.is_empty()
                    && local_track
                        .is_some_and(|l| std::ptr::addr_eq(l, v.track(r.id) as *const _)) =>
            {
                crate::tunnel::daylight_share(&t.stretches, r.state.distance)
            }
            _ => 1.0,
        };
        rider_lamps_on(settings.lights, light.as_ref(), daylight)
    };
    scratch.index.fill(riders);
    let (index, states) = (&scratch.index, &mut scratch.states);
    let fallback = *scratch
        .fallback
        .get_or_insert_with(|| lamp_look(&default_lights(ocw_core::ProfileId::Road)));
    // Per avatar: its lamps' look and whether they are on.
    states.clear();
    states.extend(avatars.iter().map(|(e, a, g)| {
        let rider = view
            .as_deref()
            .and_then(|v| Some((v, &riders[index.get(a.id)?])));
        let on = rider.map_or(sky_on, |(v, r)| on(v, r));
        // Every bike has lamps (Q3, changed 2026-11-19): the fitted light
        // set (the upgrade) or its default ones, as bright as the part
        // says (asked only of lamps that are on).
        let look = match rider {
            Some((_, r)) if on => lamp_look(&bike_lights(r.bike, &r.parts)),
            _ => fallback,
        };
        let state = LampState { look, on, at: *g };
        (e, state)
    }));
    // By day nothing is on: all lamps and lenses are dark already since
    // the first such frame (new ones are looked at when they come).
    let dark = states.values().all(|s| !s.on);
    if dark && scratch.dark && new_lamps.is_empty() {
        return;
    }
    scratch.dark = dark;
    let states = &scratch.states;
    let state_of = |avatar: Entity| states.get(&avatar);
    // The light budget: the own rider's lamps and the nearest others'.
    let camera = cameras
        .iter()
        .next()
        .map(GlobalTransform::translation)
        .or_else(|| {
            avatars
                .iter()
                .find(|(_, a, _)| a.is_local)
                .map(|(_, _, g)| g.translation())
        });
    let distance = |p: Vec3| camera.map_or(0.0, |c| p.distance(c));
    let candidates: Vec<(Entity, bool, f32)> = avatars
        .iter()
        .filter(|(e, a, _)| a.id != GHOST_ID && state_of(*e).is_some_and(|s| s.on))
        .map(|(e, a, g)| (e, a.is_local, distance(g.translation())))
        .collect();
    let budget = quality.map_or(crate::quality::QualityPreset::default().rider_lights, |q| {
        q.0.rider_lights
    });
    let lit = lit_riders(&candidates, budget, RIDER_LIGHT_RANGE_M);
    let mut materials = materials;
    for (lamp, mut v, mut t, g, spot, material) in &mut lamps {
        let state = state_of(lamp.avatar);
        let shown = state.is_some_and(|s| {
            s.on && match lamp.kind {
                LampKind::Beam | LampKind::RearLight => lit.contains(&lamp.avatar),
                LampKind::Pool => {
                    !lit.contains(&lamp.avatar) && distance(s.at.translation()) <= POOL_VIEW_M
                }
                LampKind::FrontGlow | LampKind::RearGlow => true,
            }
        });
        let want = if shown {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        };
        if *v != want {
            *v = want;
        }
        let Some(LampState { look, at: ag, .. }) = state else {
            continue;
        };
        if !shown {
            continue;
        }
        if let Some(mut s) = spot {
            if lamp.kind == LampKind::RearLight {
                if s.intensity != look.rear_light_lm || s.range != look.rear_light_range_m {
                    s.intensity = look.rear_light_lm;
                    s.range = look.rear_light_range_m;
                }
            } else if s.intensity != look.beam_lm
                || s.range != look.beam_range_m
                || s.outer_angle != look.beam_outer
            {
                s.intensity = look.beam_lm;
                s.range = look.beam_range_m;
                s.color = look.beam_colour;
                s.outer_angle = look.beam_outer;
                s.inner_angle = look.beam_inner;
                t.look_to(beam_dir(look.beam_drop), Vec3::Y);
            }
            continue;
        }
        let (colour, kind) = match lamp.kind {
            LampKind::Pool => {
                // Level on the road ahead: the bike's heading and the road's
                // pitch, not its lean (its -Z keeps those).
                let rot = ag.rotation();
                let level = Transform::default()
                    .looking_to(rot * Vec3::NEG_Z, Vec3::Y)
                    .rotation;
                let local = rot.inverse() * level;
                let to = local * Vec3::new(0.0, 0.04, -0.5);
                let scale = Vec3::new(look.pool_m * look.beam_outer.tan(), 1.0, look.pool_m);
                if t.rotation != local || t.translation != to || t.scale != scale {
                    *t = Transform {
                        translation: to,
                        rotation: local,
                        scale,
                    };
                }
                (look.pool, GlowKind::Pool)
            }
            kind => {
                let rear = kind == LampKind::RearGlow;
                let size = if rear {
                    look.rear_size
                } else {
                    look.front_size
                };
                let s = halo_scale(rear, size, distance(g.translation()));
                if (t.scale.x - s).abs() > 1e-4 * s {
                    t.scale = Vec3::splat(s);
                }
                let c = if rear { look.rear } else { look.front };
                (c * HALO_SHARE, GlowKind::Halo)
            }
        };
        if let (Some(mut m), Some(assets)) = (material, materials.as_deref_mut()) {
            let h = glows.get(assets, colour, kind);
            if m.0 != h {
                m.0 = h;
            }
        }
    }
    // The near lenses glow while the rider's lights are on.
    for (lens, mut m) in &mut lenses {
        let state = state_of(lens.avatar);
        let h = match (state, materials.as_deref_mut()) {
            (Some(LampState { look, on: true, .. }), Some(assets)) => glows.get(
                assets,
                if lens.rear { look.rear } else { look.front },
                GlowKind::Lens,
            ),
            _ => lens.off.clone(),
        };
        if m.0 != h {
            m.0 = h;
        }
    }
}

fn register_commands(app: &mut App) {
    app.console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("sky.night")
            .about("Night brightness: the least light at night in % of daylight (0-50; setting display.night_brightness)")
            .arg(Arg::new("percent").value_parser(clap::value_parser!(u32).range(0..=50))),
        |world, m| {
            let mut s = world.resource_mut::<SkySettings>();
            if let Some(p) = m.get_one::<u32>("percent") {
                s.night_floor = *p as f32 / 100.0;
            }
            Ok(format!("night brightness {:.0} %", s.night_floor * 100.0))
        },
    ))
    .console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("sky.mode")
            .about("How the air is drawn: atmosphere (physically based haze over the land and sunlight) or simple (without; setting display.sky)")
            .arg(Arg::new("mode").value_parser(["atmosphere", "simple"])),
        |world, m| {
            let mut s = world.resource_mut::<SkySettings>();
            match m.get_one::<String>("mode").map(String::as_str) {
                Some("atmosphere") => s.mode = SkyMode::Atmosphere,
                Some(_) => s.mode = SkyMode::Simple,
                None => {}
            }
            let mode = s.mode;
            let supported = world
                .get_resource::<AtmosphereSupport>()
                .is_none_or(|a| a.0);
            Ok(match mode {
                SkyMode::Atmosphere if !supported => {
                    "sky atmosphere (this GPU has no compute shaders – WebGL 2: drawn simple)".into()
                }
                SkyMode::Atmosphere => "sky atmosphere".into(),
                SkyMode::Simple => "sky simple".into(),
            })
        },
    ))
    .console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("sky.fog")
            .about("The fog with sky.atmospheric-fog off: legacy (default: the light model's colour, as before 10G), new (the sky's horizon colour, the glow towards a low sun and far terrain hidden beyond a limited view; `auto` is the same), or R G B in sRGB 0-4 (comparisons); without an argument: what runs")
            .arg(Arg::new("rgb").num_args(0..=3)),
        |world, m| {
            let words: Vec<String> = m
                .get_many::<String>("rgb")
                .map(|v| v.cloned().collect())
                .unwrap_or_default();
            let mut s = world.resource_mut::<SkySettings>();
            match words.as_slice() {
                [] => {}
                [w] if w == "new" || w == "auto" => {
                    s.fog_override = None;
                    s.legacy_fog = false;
                }
                [w] if w == "legacy" => {
                    s.fog_override = None;
                    s.legacy_fog = true;
                }
                [r, g, b] => {
                    let p = |t: &String| {
                        t.parse::<f32>()
                            .ok()
                            .filter(|v| (0.0..=4.0).contains(v))
                            .ok_or_else(|| format!("not a colour value: {t}"))
                    };
                    s.fog_override = Some([p(r)?, p(g)?, p(b)?]);
                }
                _ => return Err("sky.fog legacy | new | R G B".into()),
            }
            Ok(match (s.fog_override, s.legacy_fog) {
                (Some(c), _) => format!("fog colour {:.3} {:.3} {:.3} (chosen)", c[0], c[1], c[2]),
                (None, true) => "fog legacy (the light model's colour; the default)".into(),
                (None, false) => "fog new (the sky's horizon, the glow towards a low sun, far terrain hidden)".into(),
            })
        },
    ))
    .console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("sky.atmospheric-fog")
            .about("Atmospheric fog (on by default): the distance fades into blue and the haze glows warmer towards the sun; off: the distance fog of sky.fog (comparisons); without an argument: what runs")
            .arg(Arg::new("mode").value_parser(["on", "off"])),
        |world, m| {
            let mut s = world.resource_mut::<SkySettings>();
            if let Some(mode) = m.get_one::<String>("mode") {
                s.atmospheric_fog = mode == "on";
            }
            Ok(format!(
                "atmospheric fog {}",
                if s.atmospheric_fog { "on" } else { "off" }
            ))
        },
    ))
    .console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("sky.dome")
            .about("The sky's colours by direction from a small table made on the CPU: on (default), off the atmosphere's own sky, with sky.mode simple one flat colour (comparisons); without an argument: what runs")
            .arg(Arg::new("mode").value_parser(["on", "off"])),
        |world, m| {
            let mut s = world.resource_mut::<SkySettings>();
            if let Some(mode) = m.get_one::<String>("mode") {
                s.dome = mode == "on";
            }
            Ok(format!("sky dome {}", if s.dome { "on" } else { "off" }))
        },
    ))
    .console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("sky.backing")
            .about("What is behind the atmosphere's own sky (sky.mode atmosphere, sky.dome off): off (default) nothing by day, on the flat sky colour that shines through and makes it paler, as before (comparisons); without an argument: what runs")
            .arg(Arg::new("mode").value_parser(["on", "off"])),
        |world, m| {
            let mut s = world.resource_mut::<SkySettings>();
            if let Some(mode) = m.get_one::<String>("mode") {
                s.backing = mode == "on";
            }
            Ok(format!("sky backing {}", if s.backing { "on" } else { "off" }))
        },
    ))
    .console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("sky.haze")
            .about("The land haze at a low sun (0 – 1; 1 the default: the fog over the land darker and bluer than the sky's horizon, 0 the look before v6.72); without an argument: what runs")
            .arg(Arg::new("k").value_parser(clap::value_parser!(f32))),
        |world, m| {
            let mut s = world.resource_mut::<SkySettings>();
            if let Some(k) = m.get_one::<f32>("k") {
                if !(0.0..=1.0).contains(k) {
                    return Err(format!("sky.haze takes 0 – 1, not {k}"));
                }
                s.land_haze = *k;
            }
            Ok(format!("land haze {:.2}", s.land_haze))
        },
    ))
    .console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("sky.lights")
            .about("Bike lights: auto (dusk to dawn), on or off (setting display.bike_lights)")
            .arg(Arg::new("mode").value_parser(["auto", "on", "off"])),
        |world, m| {
            let mut s = world.resource_mut::<SkySettings>();
            match m.get_one::<String>("mode").map(String::as_str) {
                Some("auto") => s.lights = LightsMode::Auto,
                Some("on") => s.lights = LightsMode::On,
                Some(_) => s.lights = LightsMode::Off,
                None => {}
            }
            Ok(format!(
                "bike lights {}",
                match s.lights {
                    LightsMode::Auto => "auto",
                    LightsMode::On => "on",
                    LightsMode::Off => "off",
                }
            ))
        },
    ))
    .console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("sky").about("Show the sun, the moon, the planets and the light at the rider"),
        |world, _| {
            let view = world.resource::<RideView>();
            let Some(s) = &view.sky else {
                return Err("no sky yet (waiting for the server's clock)".into());
            };
            let l = &s.sky.light;
            let planets: Vec<String> = s
                .sky
                .planets
                .iter()
                .filter(|p| p.elevation_deg > 0.0)
                .map(|p| {
                    format!(
                        "{} {:.0}°/{:.0}° mag {:.1}",
                        p.planet.name(),
                        p.azimuth_deg,
                        p.elevation_deg,
                        p.magnitude()
                    )
                })
                .collect();
            let pollution = world
                .get_resource::<crate::night_sky::LightPollution>()
                .map_or(0.0, |p| p.0);
            Ok(format!(
                "{} local, sun azimuth {:.1}° elevation {:.2}°, sun {:.0} lx, ambient {:.2}, EV100 {:.1}, lights {}; {}; planets up: {}; light pollution {:.0} %",
                s.sky.local.hh_mm(),
                s.sky.sun.azimuth_deg,
                s.sky.sun.elevation_deg,
                l.sun_lux,
                l.ambient,
                l.ev100,
                if l.lights_on { "on" } else { "off" },
                s.sky.moon_line(),
                if planets.is_empty() { "none".to_owned() } else { planets.join(", ") },
                pollution * 100.0
            ))
        },
    ));
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    fn close(a: Vec3, b: Vec3) -> bool {
        (a - b).length() < 1e-4
    }

    fn lum_lin(srgb: [f32; 3]) -> f32 {
        let c = Color::srgb(srgb[0], srgb[1], srgb[2]).to_linear();
        0.2126 * c.red + 0.7152 * c.green + 0.0722 * c.blue
    }

    /// Regression (spec 4.6.3, v6.72, the Hornisgrinde at 18:15 in October):
    /// looking into a low sun the far hills glowed gold like sand – the
    /// sky's warm horizon colour was the fog over the land. Now the fully
    /// fogged far land stays well below the sky's brightness at the horizon
    /// and bluer, with the simple sky (the WebGL 2 path) and with the
    /// atmosphere's fog alike; the day, the night, a limited view, the
    /// weather's fog and an overcast sky keep the fog they had.
    #[test]
    fn far_land_at_sunset_is_darker_and_bluer_than_the_sky() {
        let clear = land_haze_share(1.0, 0.0, Some(40_000.0), 0.0);
        assert_eq!(clear, 1.0);
        let br = |c: [f32; 3]| {
            let l = Color::srgb(c[0], c[1], c[2]).to_linear();
            l.blue / l.red.max(1e-4)
        };
        for el in [-1.0, 0.0, 1.0, 2.5, 4.0, 6.0, 8.0] {
            let light = ocw_sky::light::light(el, ocw_sky::light::DEFAULT_NIGHT_FLOOR);
            for sky in [light.fog_srgb, ocw_sky::light::atmosphere_fog_srgb(el)] {
                let land = ocw_sky::light::land_fog_srgb(sky, el, clear);
                // The fully fogged far land: at most 55 % of the sky's
                // brightness at the horizon …
                assert!(
                    lum_lin(land) <= 0.55 * lum_lin(sky),
                    "{el}°: land {land:?} sky {sky:?}"
                );
                // … not black (a haze, not a silhouette cut out) …
                assert!(lum_lin(land) >= 0.4 * lum_lin(sky), "{el}°: {land:?}");
                // … and bluer than the horizon.
                assert!(br(land) > br(sky) * 1.2, "{el}°: {land:?} vs {sky:?}");
                // A forest half fogged at sunset: darker than under the old
                // fog, and no longer brighter than the sky's horizon / 2.
                let forest = [0.10f32, 0.14, 0.08];
                let half = mix_linear(forest, land, 0.5);
                let before = mix_linear(forest, sky, 0.5);
                assert!(lum_lin(half) < lum_lin(before) * 0.8, "{el}°");
                assert!(lum_lin(half) < 0.5 * lum_lin(sky), "{el}°");
            }
        }
        // The day, the deep twilight and the night keep the sky's colour.
        for el in [25.0, 45.0, 70.0, -6.0, -12.0, -30.0] {
            let sky = ocw_sky::light::light(el, ocw_sky::light::DEFAULT_NIGHT_FLOOR).fog_srgb;
            assert_eq!(ocw_sky::light::land_fog_srgb(sky, el, clear), sky, "{el}°");
        }
        // A limited view (Medium, Low: the land fades into the sky), the
        // weather's fog and rain, an overcast sky, `sky.haze 0`: no land
        // haze.
        assert_eq!(land_haze_share(1.0, 1.0, None, 0.0), 0.0);
        assert_eq!(land_haze_share(1.0, 0.0, Some(300.0), 0.0), 0.0);
        assert_eq!(land_haze_share(1.0, 0.0, Some(5_000.0), 0.0), 0.0);
        assert_eq!(land_haze_share(1.0, 0.0, None, 1.0), 0.0);
        assert_eq!(land_haze_share(0.0, 0.0, None, 0.0), 0.0);
        let s = land_haze_share(1.0, 0.0, Some(14_000.0), 0.3);
        assert!(s > 0.0 && s < 0.6, "{s}");
        let sky = ocw_sky::light::light(3.0, 0.1).fog_srgb;
        assert_eq!(ocw_sky::light::land_fog_srgb(sky, 3.0, 0.0), sky);
        // The atmosphere's haze over the land reaches 12 km at a low sun,
        // its 32 km by day, at night and without the land haze.
        use ocw_sky::light::{AERIAL_M, LAND_AERIAL_M, land_aerial_m};
        assert_eq!(land_aerial_m(3.0, 1.0), LAND_AERIAL_M);
        for (el, k) in [(45.0, 1.0), (-12.0, 1.0), (3.0, 0.0)] {
            assert_eq!(land_aerial_m(el, k), AERIAL_M, "{el} {k}");
        }
    }

    #[test]
    fn the_sun_shines_from_its_azimuth() {
        // East at the horizon: +x; south high: -z is north, so +z.
        assert!(close(sun_direction(90.0, 0.0), Vec3::X));
        assert!(close(sun_direction(180.0, 0.0), Vec3::Z));
        assert!(close(sun_direction(0.0, 0.0), -Vec3::Z));
        assert!(close(sun_direction(123.0, 90.0), Vec3::Y));
        // The light travels away from the sun.
        let d = sun_direction(200.0, 35.0);
        let t = sun_transform(d);
        assert!(close(t.forward().as_vec3(), -d));
        let top = sun_transform(Vec3::Y);
        assert!(close(top.forward().as_vec3(), -Vec3::Y));
    }

    #[test]
    fn lamps_follow_the_mode_and_the_dark() {
        let night = ocw_sky::light::light(-10.0, 0.1);
        let day = ocw_sky::light::light(30.0, 0.1);
        assert!(lamps_on(LightsMode::Auto, Some(&night)));
        assert!(!lamps_on(LightsMode::Auto, Some(&day)));
        assert!(!lamps_on(LightsMode::Auto, None));
        assert!(lamps_on(LightsMode::On, Some(&day)));
        assert!(!lamps_on(LightsMode::Off, Some(&night)));
    }

    fn rider_view(id: u32, parts: &[&str]) -> crate::RiderView {
        crate::RiderView {
            id: ocw_core::RiderId(id),
            name: format!("r{id}"),
            state: Default::default(),
            power_w: 200.0,
            cadence_rpm: None,
            heart_rate_bpm: None,
            is_local: id == 1,
            bike: Default::default(),
            look: None,
            parts: parts.iter().map(|p| p.to_string()).collect(),
            crash: None,
            wobble: 0.0,
            damage: None,
            cue: Default::default(),
            signs: Default::default(),
        }
    }

    /// Gives a test avatar a fitted light set's lamp anchors (on itself,
    /// where the lenses of a road bike are).
    fn anchor(app: &mut App, avatar: Entity) {
        app.world_mut()
            .entity_mut(avatar)
            .insert(crate::riders::LampAnchors {
                front: Some((avatar, Vec3::new(0.06, 0.93, -0.6))),
                rear: Some((avatar, Vec3::new(0.0, 0.72, 0.42))),
            });
    }

    /// Phase 9 Q3: the lamps are the fitted set's – its brightness and
    /// colour: the catalogue's StVZO set gives the tuned reference glow
    /// and beam; a brighter set glows brighter and reaches farther; the
    /// rear lamp is red; the base part is no light set (its default lamps
    /// come from [`default_lights`]).
    #[test]
    fn the_lamps_are_as_bright_and_coloured_as_the_fitted_set() {
        let set = fitted_lights(&["tyres.road.race".into(), "lights.set".into()]).unwrap();
        assert_eq!(
            (set.front_lm, set.rear_lm),
            (REF_FRONT_LM as u32, REF_REAR_LM as u32)
        );
        let l = lamp_look(&set);
        assert!((l.beam_lm - 12_000.0).abs() < 1.0, "{}", l.beam_lm);
        assert!((l.beam_range_m - 45.0).abs() < 1e-3);
        for (c, reference) in [(l.front, LAMP_WHITE), (l.rear, LAMP_RED)] {
            assert!(
                (c.red - reference.red).abs() < 0.5,
                "{c:?} vs {reference:?}"
            );
        }
        assert!(
            l.rear.red > 5.0 * l.rear.green && l.rear.red > 5.0 * l.rear.blue,
            "red"
        );
        let bright = ocw_assets::parts::LightSpec {
            front_lm: 1200,
            ..set
        };
        let b = lamp_look(&bright);
        assert!(b.beam_lm > 3.9 * l.beam_lm && b.beam_range_m > l.beam_range_m);
        assert!(b.front.red > l.front.red && b.rear == l.rear);
        let dim = ocw_assets::parts::LightSpec { rear_lm: 0, ..set };
        let r = lamp_look(&dim).rear;
        assert_eq!((r.red, r.green, r.blue), (0.0, 0.0, 0.0), "a dark lamp");
        assert!(fitted_lights(&["lights.none.base".into()]).is_none());
        assert!(fitted_lights(&[]).is_none());
    }

    /// Q3 (changed 2026-11-19): every bike has a white front and a red
    /// rear lamp – the default ones, or the fitted light set as the
    /// upgrade: a stronger, longer and wider beam and a bigger, brighter
    /// rear lamp.
    #[test]
    fn the_light_set_is_an_upgrade_of_the_default_lamps() {
        assert!(has_light_set(&["lights.set".into()]));
        assert!(!has_light_set(&[]));
        assert!(!has_light_set(&["lights.none.base".into()]));
        for p in ocw_core::ProfileId::ALL {
            let d = bike_lights(p, &[]);
            assert_eq!(d, default_lights(p), "{p:?}");
            assert_eq!(bike_lights(p, &["lights.none.base".into()]), d);
            let (dl, sl) = (
                lamp_look(&d),
                lamp_look(&bike_lights(p, &["lights.set".into()])),
            );
            assert!(dl.front.red > 1.0 && dl.rear.red > 1.0, "{p:?}: they glow");
            assert!(
                dl.rear.red > 5.0 * dl.rear.green && dl.front.blue > 0.5 * dl.front.red,
                "{p:?}: white front, red rear"
            );
            assert!(sl.beam_lm > 4.0 * dl.beam_lm, "{p:?}: stronger beam");
            assert!(sl.beam_range_m > 1.8 * dl.beam_range_m, "{p:?}: longer");
            assert!(sl.beam_outer > dl.beam_outer && sl.beam_inner > dl.beam_inner);
            assert!(
                sl.beam_drop < dl.beam_drop,
                "{p:?}: the set reaches farther"
            );
            assert!(sl.rear.red > dl.rear.red && sl.rear_size > dl.rear_size);
            // The default: a commuter lamp's short cone of road.
            assert!(
                (15.0..=25.0).contains(&dl.beam_range_m) && dl.beam_outer < 0.4,
                "{p:?}: {dl:?}"
            );
        }
    }

    fn avatar(app: &mut App, id: u32, local: bool) -> Entity {
        app.world_mut()
            .spawn((
                Avatar {
                    id: ocw_core::RiderId(id),
                    is_local: local,
                },
                Transform::default(),
                Visibility::default(),
            ))
            .id()
    }

    fn glow_of(app: &App, lens: Entity) -> Handle<StandardMaterial> {
        app.world()
            .get::<MeshMaterial3d<StandardMaterial>>(lens)
            .unwrap()
            .0
            .clone()
    }

    /// Q3 (changed 2026-11-19): at night every rider's bike – the own and
    /// the others', with or without a light set – shows its lamps; the
    /// others' as glowing lenses and far glows only (one spot light: the
    /// own beam); by day and with `sky.lights off` none.
    #[test]
    fn every_bike_shows_its_lamps_at_night() {
        let mut view = RideView::new(ocw_world::Route::test_loop());
        view.sky = Some(sky_at("night"));
        view.riders.push(rider_view(1, &[]));
        view.riders.push(rider_view(2, &["lights.set"]));
        view.riders.push(rider_view(3, &[]));
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default()))
            .init_asset::<Mesh>()
            .init_asset::<StandardMaterial>()
            .insert_resource(view)
            .insert_resource(GlobalAmbientLight::default())
            .insert_resource(ClearColor::default())
            .add_plugins(crate::console::ConsoleCorePlugin)
            .add_plugins(SkyPlugin);
        let own = avatar(&mut app, 1, true);
        let set = avatar(&mut app, 2, false);
        let other = avatar(&mut app, 3, false);
        for a in [own, set, other] {
            anchor(&mut app, a);
        }
        // A model without lenses gets no lamps at all.
        let dark = avatar(&mut app, 4, false);
        // The front lenses of the set's bike and of a bike without a set,
        // with their own material when off.
        let off = app
            .world_mut()
            .resource_mut::<Assets<StandardMaterial>>()
            .add(StandardMaterial::default());
        let lens = |app: &mut App, avatar: Entity, rear: bool| {
            app.world_mut()
                .spawn((
                    crate::riders::BikeLens {
                        avatar,
                        rear,
                        off: off.clone(),
                    },
                    MeshMaterial3d(off.clone()),
                    ChildOf(avatar),
                ))
                .id()
        };
        let set_front = lens(&mut app, set, false);
        let other_front = lens(&mut app, other, false);
        let other_rear = lens(&mut app, other, true);
        app.update();
        app.update();
        let lamps = |app: &mut App| {
            let w = app.world_mut();
            w.query::<(&BikeLamp, &Visibility, &ChildOf, Has<SpotLight>)>()
                .iter(w)
                .map(|(l, v, c, spot)| (l.kind, *v, c.parent(), spot))
                .collect::<Vec<_>>()
        };
        let l = lamps(&mut app);
        assert!(!l.iter().any(|x| x.2 == dark), "no lenses, no lamps");
        for a in [own, set, other] {
            for kind in [LampKind::FrontGlow, LampKind::RearGlow] {
                assert!(l.iter().any(|x| x.2 == a && x.0 == kind), "{a:?} {kind:?}");
            }
        }
        // Every rider has the same lamps (the bug of 2026-11-30: only the
        // own rider had a beam): a beam, a rear light, a light pool.
        for a in [own, set, other] {
            for kind in [LampKind::Beam, LampKind::RearLight, LampKind::Pool] {
                assert_eq!(
                    l.iter().filter(|x| x.2 == a && x.0 == kind).count(),
                    1,
                    "{a:?} {kind:?}"
                );
            }
        }
        let spots: Vec<_> = l.iter().filter(|x| x.3).collect();
        assert_eq!(spots.len(), 6, "a beam and a rear light each");
        // Near together and within the budget: every rider's lamps are
        // real lights, so no drawn pool.
        assert!(
            l.iter()
                .all(|x| (x.1 == Visibility::Inherited) == (x.0 != LampKind::Pool)),
            "night: on"
        );
        // The own beam: the default commuter lamp's.
        let beam = {
            let w = app.world_mut();
            *w.query::<(&SpotLight, &BikeLamp)>()
                .iter(w)
                .find(|(_, b)| b.avatar == own)
                .unwrap()
                .0
        };
        let d = lamp_look(&default_lights(ocw_core::ProfileId::Road));
        assert_eq!((beam.intensity, beam.range), (d.beam_lm, d.beam_range_m));
        // The lenses glow: the set's front, the default front and rear.
        let mats = |app: &App, h: &Handle<StandardMaterial>| {
            app.world()
                .resource::<Assets<StandardMaterial>>()
                .get(h)
                .unwrap()
                .base_color
                .to_linear()
        };
        let s = lamp_look(&fitted_lights(&["lights.set".into()]).unwrap());
        assert_eq!(mats(&app, &glow_of(&app, set_front)), s.front);
        assert_eq!(mats(&app, &glow_of(&app, other_front)), d.front);
        assert_eq!(mats(&app, &glow_of(&app, other_rear)), d.rear);
        // The set's far glows are bigger than the default's.
        let size = |app: &mut App, a: Entity| {
            let w = app.world_mut();
            w.query::<(&BikeLamp, &Transform, &ChildOf)>()
                .iter(w)
                .find(|(b, _, c)| c.parent() == a && b.kind == LampKind::RearGlow)
                .map(|(_, t, _)| t.scale.x)
                .unwrap()
        };
        assert!(size(&mut app, set) > size(&mut app, other));
        // By day: all off, the lenses their own material again.
        app.world_mut().resource_mut::<RideView>().sky = Some(sky_at("noon"));
        app.update();
        assert!(lamps(&mut app).iter().all(|x| x.1 == Visibility::Hidden));
        for e in [set_front, other_front, other_rear] {
            assert_eq!(glow_of(&app, e), off);
        }
        // At night again, but `sky.lights off` (display.bike_lights off).
        app.world_mut().resource_mut::<RideView>().sky = Some(sky_at("night"));
        app.update();
        assert!(
            lamps(&mut app)
                .iter()
                .all(|x| (x.1 == Visibility::Inherited) == (x.0 != LampKind::Pool))
        );
        app.world_mut()
            .resource_mut::<crate::console::ConsoleState>()
            .queue("sky.lights off");
        app.update();
        app.update();
        assert!(lamps(&mut app).iter().all(|x| x.1 == Visibility::Hidden));
        assert_eq!(glow_of(&app, other_front), off);
        // Regression: the unlit lamps show their base colour, so it must
        // be the lamp's (it was black).
        let w = app.world_mut();
        let handles: Vec<Handle<StandardMaterial>> = w
            .query::<(&MeshMaterial3d<StandardMaterial>, &BikeLamp)>()
            .iter(w)
            .filter(|(_, b)| b.kind != LampKind::Pool)
            .map(|(m, _)| m.0.clone())
            .collect();
        let mats = app.world().resource::<Assets<StandardMaterial>>();
        assert!(!handles.is_empty());
        for h in handles {
            let m = mats.get(&h).unwrap();
            assert!(
                m.unlit && m.base_color.to_linear().red > 1.0,
                "{:?}",
                m.base_color
            );
        }
    }

    /// The light budget (bug 2026-11-30): the own rider and the nearest
    /// others within 60 m of the camera get real lights, at most the
    /// preset's number; the rest are drawn (halos and pools).
    #[test]
    fn the_light_budget_takes_the_own_and_the_nearest_riders() {
        let riders: Vec<(u32, bool, f32)> =
            (0..20).map(|i| (i, i == 7, 5.0 + 9.0 * i as f32)).collect();
        let lit = lit_riders(&riders, 4, RIDER_LIGHT_RANGE_M);
        assert_eq!(lit, vec![7, 0, 1, 2, 3], "the own first, then the nearest");
        // Fewer within reach than the budget: only those.
        // (5 + 9 i ≤ 60: riders 0 – 6, the own one beyond.)
        assert_eq!(lit_riders(&riders, 40, RIDER_LIGHT_RANGE_M).len(), 1 + 7);
        // A budget of none: the own rider only.
        assert_eq!(lit_riders(&riders, 0, RIDER_LIGHT_RANGE_M), vec![7]);
        // Every preset has a budget, smaller for weaker GPUs.
        use crate::quality::{QualityLevel, QualityPreset};
        let b = |l| QualityPreset::of(l).rider_lights;
        assert!(b(QualityLevel::High) >= b(QualityLevel::Medium));
        assert!(b(QualityLevel::Medium) >= b(QualityLevel::Low));
        assert!(b(QualityLevel::Low) >= b(QualityLevel::Quest1) && b(QualityLevel::Quest1) >= 1);
        assert!(b(QualityLevel::High) <= 4, "a few lights per rider only");
    }

    /// Each rider's lamps by its own place: a rider in a tunnel switches
    /// on alone (auto), never with `off`; the halo stays a few pixels wide
    /// far away.
    #[test]
    fn each_rider_switches_by_its_own_place() {
        let night = ocw_sky::light::light(-10.0, 0.1);
        let day = ocw_sky::light::light(30.0, 0.1);
        assert!(rider_lamps_on(LightsMode::Auto, Some(&day), 0.2));
        assert!(!rider_lamps_on(LightsMode::Auto, Some(&day), 1.0));
        assert!(!rider_lamps_on(LightsMode::Off, Some(&day), 0.0));
        assert!(!rider_lamps_on(LightsMode::Off, Some(&night), 1.0));
        assert!(rider_lamps_on(LightsMode::Auto, Some(&night), 1.0));
        assert!(!rider_lamps_on(LightsMode::Auto, None, 0.0), "no sky yet");
        assert_eq!(
            halo_scale(false, 1.0, 5.0),
            halo_scale(false, 1.0, HALO_REF_M)
        );
        let far = halo_scale(false, 1.0, 200.0);
        assert!((far / halo_scale(false, 1.0, 100.0) - 2.0).abs() < 1e-4);
        assert!(halo_scale(true, 1.0, 50.0) < halo_scale(false, 1.0, 50.0));
    }

    /// 20 riders at night in a row ahead of the camera: the light budget
    /// holds (own + the preset's number of spot lights for beams and rear lights, no
    /// shadows), the riders beyond it show a drawn light pool, and every
    /// rider's halos show; a rider in a tunnel on the same track lights up
    /// alone by day.
    #[test]
    fn the_light_budget_holds_with_twenty_riders() {
        let mut view = RideView::new(ocw_world::Route::test_loop());
        view.sky = Some(sky_at("night"));
        for i in 1..=20 {
            view.riders.push(rider_view(i, &[]));
        }
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, TransformPlugin, AssetPlugin::default()))
            .init_asset::<Mesh>()
            .init_asset::<StandardMaterial>()
            .insert_resource(view)
            .insert_resource(GlobalAmbientLight::default())
            .insert_resource(ClearColor::default())
            .insert_resource(crate::quality::RenderQuality(
                crate::quality::QualityPreset::of(crate::quality::QualityLevel::Low),
            ))
            .add_plugins(crate::console::ConsoleCorePlugin)
            .add_plugins(SkyPlugin);
        app.world_mut()
            .spawn((FollowCamera, Transform::from_xyz(0.0, 2.0, 5.0)));
        // Rider i at 15 m × (i − 1) ahead: 1–5 within 60 m.
        let mut avatars = Vec::new();
        for i in 1..=20u32 {
            let a = app
                .world_mut()
                .spawn((
                    Avatar {
                        id: ocw_core::RiderId(i),
                        is_local: i == 1,
                    },
                    Transform::from_xyz(0.0, 0.0, -15.0 * (i - 1) as f32),
                    Visibility::default(),
                ))
                .id();
            anchor(&mut app, a);
            avatars.push(a);
        }
        for _ in 0..3 {
            app.update();
        }
        let shown = |app: &mut App, kind: LampKind| {
            let w = app.world_mut();
            let mut q = w.query::<(&BikeLamp, &Visibility)>();
            q.iter(w)
                .filter(|(b, v)| b.kind == kind && **v != Visibility::Hidden)
                .map(|(b, _)| b.avatar)
                .collect::<Vec<_>>()
        };
        let budget =
            crate::quality::QualityPreset::of(crate::quality::QualityLevel::Low).rider_lights;
        let beams = shown(&mut app, LampKind::Beam);
        let rears = shown(&mut app, LampKind::RearLight);
        assert_eq!(beams.len(), 1 + budget, "{beams:?}");
        assert_eq!(rears.len(), 1 + budget);
        assert!(beams.contains(&avatars[0]) && beams.contains(&avatars[1]));
        assert!(!beams.contains(&avatars[budget + 1]), "the nearest only");
        // No lamp light casts shadows.
        let w = app.world_mut();
        assert!(
            w.query::<&SpotLight>()
                .iter(w)
                .all(|s| !s.shadow_maps_enabled)
        );
        assert!(
            w.query::<&PointLight>()
                .iter(w)
                .all(|p| !p.shadow_maps_enabled)
        );
        // The others have a drawn pool on the road (within 300 m), halos
        // for all 20.
        let pools = shown(&mut app, LampKind::Pool);
        assert_eq!(pools.len(), 20 - 1 - budget, "{pools:?}");
        assert!(!pools.iter().any(|a| beams.contains(a)));
        assert_eq!(shown(&mut app, LampKind::FrontGlow).len(), 20);
        assert_eq!(shown(&mut app, LampKind::RearGlow).len(), 20);
        // The far halos are bigger (a few pixels from afar).
        let scale_of = |app: &mut App, a: Entity| {
            let w = app.world_mut();
            w.query::<(&BikeLamp, &Transform)>()
                .iter(w)
                .find(|(b, _)| b.avatar == a && b.kind == LampKind::FrontGlow)
                .map(|(_, t)| t.scale.x)
                .unwrap()
        };
        assert!(scale_of(&mut app, avatars[19]) > 5.0 * scale_of(&mut app, avatars[0]));
        // The pool lies on the road ahead of its bike: level, forward.
        let w = app.world_mut();
        let pool = w
            .query::<(&BikeLamp, &GlobalTransform)>()
            .iter(w)
            .find(|(b, _)| b.avatar == avatars[10] && b.kind == LampKind::Pool)
            .map(|(_, g)| g.compute_transform())
            .unwrap();
        assert!((pool.translation.y - 0.04).abs() < 1e-3, "{pool:?}");
        assert!(pool.translation.z < -150.0, "ahead of rider 11: {pool:?}");
        assert!((pool.rotation * Vec3::Y).y > 0.999, "level");
        // A Quest 1's budget: the own rider and one other.
        app.insert_resource(crate::quality::RenderQuality(
            crate::quality::QualityPreset::of(crate::quality::QualityLevel::Quest1),
        ));
        app.update();
        assert_eq!(shown(&mut app, LampKind::Beam).len(), 2);
        // By day, rider 3 alone in a tunnel on the local rider's track.
        {
            let mut v = app.world_mut().resource_mut::<RideView>();
            v.sky = Some(sky_at("noon"));
            v.riders[2].state.distance = 1000.0;
        }
        let mut tunnels = crate::tunnel::Tunnels::default();
        tunnels.stretches = vec![(800.0, 1200.0)];
        app.insert_resource(tunnels);
        app.update();
        assert_eq!(shown(&mut app, LampKind::FrontGlow), vec![avatars[2]]);
        assert_eq!(shown(&mut app, LampKind::Beam), vec![avatars[2]]);
    }

    /// Lamp anchors that arrive late or change on the same avatar build its
    /// lamps (again): one set, at the new anchors.
    #[test]
    fn late_or_changed_anchors_build_the_lamps_again() {
        let mut view = RideView::new(ocw_world::Route::test_loop());
        view.sky = Some(sky_at("night"));
        view.riders.push(rider_view(1, &[]));
        view.riders.push(rider_view(2, &[]));
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default()))
            .init_asset::<Mesh>()
            .init_asset::<StandardMaterial>()
            .insert_resource(view)
            .insert_resource(GlobalAmbientLight::default())
            .insert_resource(ClearColor::default())
            .add_plugins(crate::console::ConsoleCorePlugin)
            .add_plugins(SkyPlugin);
        let own = avatar(&mut app, 1, true);
        anchor(&mut app, own);
        let remote = avatar(&mut app, 2, false);
        app.update();
        let kinds = |app: &mut App, a: Entity| {
            let w = app.world_mut();
            let mut k: Vec<String> = w
                .query::<&BikeLamp>()
                .iter(w)
                .filter(|b| b.avatar == a)
                .map(|b| format!("{:?}", b.kind))
                .collect();
            k.sort();
            k
        };
        assert!(kinds(&mut app, remote).is_empty(), "no anchors yet");
        anchor(&mut app, remote);
        app.update();
        app.update();
        let all = ["Beam", "FrontGlow", "Pool", "RearGlow", "RearLight"];
        assert_eq!(kinds(&mut app, remote), all, "built when they arrive");
        app.world_mut()
            .entity_mut(remote)
            .insert(crate::riders::LampAnchors {
                front: Some((remote, Vec3::new(0.0, 1.0, -0.7))),
                rear: Some((remote, Vec3::new(0.0, 0.8, 0.5))),
            });
        app.update();
        app.update();
        assert_eq!(kinds(&mut app, remote), all, "one set again");
        let w = app.world_mut();
        let beam = w
            .query::<(&BikeLamp, &Transform)>()
            .iter(w)
            .find(|(b, _)| b.avatar == remote && b.kind == LampKind::Beam)
            .map(|(_, t)| t.translation)
            .unwrap();
        assert_eq!(beam, Vec3::new(0.0, 1.0, -0.7), "at the new anchor");
        assert_eq!(kinds(&mut app, own), all, "the own untouched");
    }

    /// At night the one directional light is the moon: bluish, shadows
    /// at full moon, no sun disc drawn at it; by day the sun.
    #[test]
    fn the_moon_is_the_key_light_at_night() {
        let zone = ocw_sky::Zone::get("Europe/Vaduz").unwrap();
        let place = ocw_sky::zone::DEFAULT_PLACE;
        // The night of the full moon of 24 Nov 2026.
        let (ms, _) = zone.instant((2026, 11, 25), (0, 0, 0)).unwrap();
        let sky = ocw_sky::Sky::at(ms, &zone, place, 0.1);
        let k = key_light(&sky, &sky.light, &sky.moonlight, false);
        assert!(k.moon && k.shadows, "{k:?}");
        assert!(k.lux > 0.5 && k.lux < 5.0, "{k:?}");
        let c = k.colour.to_linear();
        assert!(c.blue > c.red, "bluish");
        let up = sun_direction(sky.moon.azimuth_deg, sky.moon.elevation_deg);
        assert!((k.towards - up).length() < 1e-5 && k.towards.y > 0.5);
        // The new moon of 9 Dec: no moon, a dark key light.
        let (ms, _) = zone.instant((2026, 12, 9), (0, 0, 0)).unwrap();
        let dark = ocw_sky::Sky::at(ms, &zone, place, 0.1);
        let k = key_light(&dark, &dark.light, &dark.moonlight, true);
        assert!(!k.moon && k.lux == 0.0 && !k.shadows, "{k:?}");
        // Noon: the sun.
        let noon = sky_at("noon").sky;
        let k = key_light(&noon, &noon.light, &noon.moonlight, true);
        assert!(!k.moon && k.lux > 10_000.0);
    }

    /// Regression: from 1° to 4° of sun below the horizon the moon was the
    /// light, but the mountains' shadow and the far forests still had the
    /// sun's side, so the moonlight came in with a step at 4°.
    #[test]
    fn the_mountains_shade_the_light_that_shines() {
        let zone = ocw_sky::Zone::get("Europe/Vaduz").unwrap();
        let place = ocw_sky::zone::DEFAULT_PLACE;
        let mut view = RideView::new(ocw_world::Route::test_loop());
        let (mut suns, mut moons) = (0, 0);
        // Dusk and night with the moon up, a dawn, and its setting.
        for (day, from) in [(22, 15), (26, 4), (20, 23)] {
            let (start, _) = zone.instant((2026, 11, day), (from, 0, 0)).unwrap();
            for m in 0..300 {
                let sky = ocw_sky::Sky::at(start + m * 60_000, &zone, place, 0.1);
                let k = key_light(&sky, &sky.light, &sky.moonlight, false);
                let what = (sky.sun.elevation_deg, sky.moon.elevation_deg);
                view.sky = Some(SkyView {
                    hud: String::new(),
                    sky,
                });
                let shade = crate::terrain_shadow::key_towards(&view).unwrap();
                assert!((shade - k.towards).length() < 1e-6, "{what:?}");
                if k.moon {
                    moons += 1;
                    assert!(k.lux > 0.0);
                } else {
                    suns += 1;
                }
            }
        }
        assert!(suns > 100 && moons > 100, "{suns} {moons}");
    }

    pub(crate) fn sky_at(elevation_target: &str) -> SkyView {
        let zone = ocw_sky::Zone::get("Europe/Vaduz").unwrap();
        let (ms, _) = zone
            .instant(
                (2026, 6, 21),
                match elevation_target {
                    "noon" => (13, 23, 0),
                    // The sun about 4° down.
                    "dusk" => (21, 57, 0),
                    _ => (23, 50, 0),
                },
            )
            .unwrap();
        let sky = ocw_sky::Sky::at(ms, &zone, ocw_sky::zone::DEFAULT_PLACE, 0.1);
        SkyView {
            hud: sky.hud_clock(),
            sky,
        }
    }

    /// Regression (user, 2026-11-13): deep in a tunnel the rider gets no
    /// direct sun at noon (the terrain above casts no shadows in the
    /// renderer; light leaked through the tube in squares), and the bike
    /// lamps are on; back outside the sun is full again.
    #[test]
    fn no_direct_sun_on_the_rider_in_a_tunnel() {
        let mut view = RideView::new(ocw_world::Route::test_loop());
        view.sky = Some(sky_at("noon"));
        view.riders.push(crate::RiderView {
            id: ocw_core::RiderId(1),
            name: "me".into(),
            state: ocw_sim::RiderState {
                distance: 1000.0,
                ..Default::default()
            },
            power_w: 200.0,
            cadence_rpm: None,
            heart_rate_bpm: None,
            is_local: true,
            bike: Default::default(),
            look: None,
            parts: vec!["lights.set".into()],
            crash: None,
            wobble: 0.0,
            damage: None,
            cue: Default::default(),
            signs: Default::default(),
        });
        let mut tunnels = crate::tunnel::Tunnels::default();
        tunnels.stretches = vec![(800.0, 1200.0)];
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default()))
            .init_asset::<Mesh>()
            .init_asset::<StandardMaterial>()
            .insert_resource(view)
            .insert_resource(tunnels)
            .insert_resource(GlobalAmbientLight::default())
            .insert_resource(ClearColor::default())
            .add_plugins(crate::console::ConsoleCorePlugin)
            .add_plugins(SkyPlugin);
        app.world_mut().resource_mut::<SkySettings>().mode = SkyMode::Simple;
        let sun = app
            .world_mut()
            .spawn((Sun, DirectionalLight::default(), Transform::default()))
            .id();
        let rider = app
            .world_mut()
            .spawn((
                Avatar {
                    id: ocw_core::RiderId(1),
                    is_local: true,
                },
                Transform::default(),
                Visibility::default(),
            ))
            .id();
        anchor(&mut app, rider);
        app.update();
        app.update();
        let light = |app: &App| *app.world().get::<DirectionalLight>(sun).unwrap();
        assert_eq!(light(&app).illuminance, 0.0, "sun in the tunnel");
        assert!(!light(&app).shadow_maps_enabled);
        let w = app.world_mut();
        let mut q = w.query::<(&Visibility, &BikeLamp)>();
        let lamps: Vec<_> = q.iter(w).map(|(v, b)| (*v, b.kind)).collect();
        assert_eq!(lamps.len(), 5, "halos, beam, rear light, pool");
        assert!(
            lamps
                .iter()
                .all(|(v, k)| (*v == Visibility::Inherited) == (*k != LampKind::Pool))
        );
        // Out of the tunnel: full noon sun with shadows, lamps off.
        app.world_mut().resource_mut::<RideView>().riders[0]
            .state
            .distance = 1500.0;
        app.update();
        assert!(light(&app).illuminance > 10_000.0);
        assert!(light(&app).shadow_maps_enabled);
        let w = app.world_mut();
        let mut q = w.query_filtered::<&Visibility, With<BikeLamp>>();
        assert!(q.iter(w).all(|v| *v == Visibility::Hidden));
    }

    /// Headless: the sky state drives sun, ambient light, exposure and the
    /// bike lamps of every rider but the ghost.
    #[test]
    fn the_sky_state_drives_light_exposure_and_lamps() {
        let mut view = RideView::new(ocw_world::Route::test_loop());
        view.sky = Some(sky_at("noon"));
        view.riders.push(rider_view(1, &["lights.set"]));
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default()))
            .init_asset::<Mesh>()
            .init_asset::<StandardMaterial>()
            .insert_resource(view)
            .insert_resource(GlobalAmbientLight::default())
            .insert_resource(ClearColor::default())
            .add_plugins(crate::console::ConsoleCorePlugin)
            .add_plugins(SkyPlugin);
        app.world_mut().resource_mut::<SkySettings>().mode = SkyMode::Simple;
        let sun = app
            .world_mut()
            .spawn((Sun, DirectionalLight::default(), Transform::default()))
            .id();
        let cam = app
            .world_mut()
            .spawn((FollowCamera, Transform::default()))
            .id();
        let rider = app
            .world_mut()
            .spawn((
                Avatar {
                    id: ocw_core::RiderId(1),
                    is_local: true,
                },
                Transform::default(),
                Visibility::default(),
            ))
            .id();
        let ghost = app
            .world_mut()
            .spawn((
                Avatar {
                    id: GHOST_ID,
                    is_local: false,
                },
                Transform::default(),
                Visibility::default(),
            ))
            .id();
        anchor(&mut app, rider);
        anchor(&mut app, ghost);
        app.update();
        app.update();
        let noon_lux = app
            .world()
            .get::<DirectionalLight>(sun)
            .unwrap()
            .illuminance;
        assert!(noon_lux > 10_000.0, "{noon_lux}");
        let fwd = app
            .world()
            .get::<Transform>(sun)
            .unwrap()
            .forward()
            .as_vec3();
        assert!(fwd.y < -0.8 && fwd.z < 0.0, "from high in the south: {fwd}");
        let day_ev = app.world().get::<Exposure>(cam).unwrap().ev100;
        let lamps = |app: &mut App| {
            let w = app.world_mut();
            let mut q = w.query::<(&BikeLamp, &Visibility, &ChildOf)>();
            // The own rider's pool shows only without its real beam.
            q.iter(w)
                .filter(|(b, _, _)| b.kind != LampKind::Pool)
                .map(|(_, v, c)| (*v, c.parent()))
                .collect::<Vec<_>>()
        };
        let l = lamps(&mut app);
        assert_eq!(
            l.len(),
            4,
            "front and rear halo, beam and rear light of the local rider"
        );
        assert!(
            l.iter()
                .all(|(v, p)| *v == Visibility::Hidden && *p == rider)
        );
        assert!(!l.iter().any(|(_, p)| *p == ghost));
        // Night: no sun – only the dim light of the crescent moon (six
        // days old, low in the west) –, darker exposure target (brighter
        // EV) and lamps on.
        app.world_mut().resource_mut::<RideView>().sky = Some(sky_at("night"));
        app.update();
        let night_lux = app
            .world()
            .get::<DirectionalLight>(sun)
            .unwrap()
            .illuminance;
        assert!(night_lux < 1.0, "{night_lux}");
        assert!(
            !app.world()
                .get::<DirectionalLight>(sun)
                .unwrap()
                .shadow_maps_enabled
        );
        let night_ev = app.world().get::<Exposure>(cam).unwrap().ev100;
        assert!(night_ev < day_ev - 5.0, "{night_ev} vs {day_ev}");
        assert!(
            lamps(&mut app)
                .iter()
                .all(|(v, _)| *v == Visibility::Inherited)
        );
        let floor = app.world().resource::<GlobalAmbientLight>().brightness;
        assert!(floor > 0.0);
        // The console switches them off.
        app.world_mut()
            .resource_mut::<crate::console::ConsoleState>()
            .queue("sky.lights off");
        app.update();
        app.update();
        assert!(
            lamps(&mut app)
                .iter()
                .all(|(v, _)| *v == Visibility::Hidden)
        );
    }

    /// A steady state writes nothing (realism plan O7): under a paused sky,
    /// with the exposure settled, no light, fog, lamp or camera counts as
    /// changed – by day and by night –, and the next change is written.
    #[test]
    fn a_steady_sky_writes_nothing() {
        #[derive(Resource, Default)]
        struct Written(Vec<&'static str>);
        #[allow(clippy::type_complexity, clippy::too_many_arguments)]
        fn watch(
            mut out: ResMut<Written>,
            sun: Query<(), Or<(Changed<DirectionalLight>, Changed<SunDisk>)>>,
            fog: Query<(), Changed<DistanceFog>>,
            exposure: Query<(), Changed<Exposure>>,
            lamps: Query<
                (),
                (
                    With<BikeLamp>,
                    Or<(Changed<Visibility>, Changed<Transform>, Changed<SpotLight>)>,
                ),
            >,
            ambient: Res<GlobalAmbientLight>,
            clear: Res<ClearColor>,
            state: Res<ExposureState>,
        ) {
            out.0.clear();
            for (what, changed) in [
                ("sun", !sun.is_empty()),
                ("fog", !fog.is_empty()),
                ("exposure", !exposure.is_empty()),
                ("lamps", !lamps.is_empty()),
                ("ambient", ambient.is_changed()),
                ("clear colour", clear.is_changed()),
                ("exposure state", state.is_changed()),
            ] {
                if changed {
                    out.0.push(what);
                }
            }
        }
        let mut view = RideView::new(ocw_world::Route::test_loop());
        view.sky = Some(sky_at("noon"));
        view.riders.push(rider_view(1, &["lights.set"]));
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default()))
            .init_asset::<Mesh>()
            .init_asset::<StandardMaterial>()
            .insert_resource(bevy::time::TimeUpdateStrategy::ManualDuration(
                std::time::Duration::from_millis(100),
            ))
            .insert_resource(view)
            .insert_resource(GlobalAmbientLight::default())
            .insert_resource(ClearColor::default())
            .init_resource::<Written>()
            .add_plugins(crate::console::ConsoleCorePlugin)
            .add_plugins(SkyPlugin)
            .add_systems(Last, watch);
        app.world_mut().resource_mut::<SkySettings>().mode = SkyMode::Simple;
        app.world_mut()
            .spawn((Sun, DirectionalLight::default(), Transform::default()));
        app.world_mut().spawn((
            FollowCamera,
            DistanceFog::default(),
            Transform::default(),
            GlobalTransform::default(),
        ));
        let rider = app
            .world_mut()
            .spawn((
                Avatar {
                    id: ocw_core::RiderId(1),
                    is_local: true,
                },
                Transform::default(),
                Visibility::default(),
            ))
            .id();
        anchor(&mut app, rider);
        for time in ["noon", "night", "noon"] {
            app.world_mut().resource_mut::<RideView>().sky = Some(sky_at(time));
            app.update();
            let first = app.world().resource::<Written>().0.clone();
            assert!(
                first.contains(&"sun") && first.contains(&"fog"),
                "{first:?}"
            );
            assert!(first.contains(&"lamps"), "{time}: {first:?}");
            // The exposure eases for a while.
            for _ in 0..1200 {
                app.update();
            }
            let still = &app.world().resource::<Written>().0;
            assert!(still.is_empty(), "{time}: {still:?} written");
            // Left as the light says.
            let lit = {
                let w = app.world_mut();
                let mut q = w.query::<(&BikeLamp, &Visibility)>();
                q.iter(w)
                    .filter(|(l, _)| l.kind != LampKind::Pool)
                    .all(|(_, v)| (*v == Visibility::Inherited) == (time == "night"))
            };
            assert!(lit, "{time}");
        }
    }

    /// The legacy fog is the default (decided by the user 2026-11-17);
    /// `sky.fog new` (and its old name `auto`) switches to the new fog of
    /// 10G, `sky.fog legacy` back.
    #[test]
    fn the_legacy_fog_is_the_default_and_new_switches() {
        assert!(SkySettings::default().legacy_fog);
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .add_plugins(crate::console::ConsoleCorePlugin)
            .insert_resource(SkySettings::default());
        register_commands(&mut app);
        let mut run = |line: &str| {
            app.world_mut()
                .resource_mut::<crate::console::ConsoleState>()
                .queue(line);
            app.update();
            app.world().resource::<SkySettings>().legacy_fog
        };
        assert!(!run("sky.fog new"));
        assert!(run("sky.fog legacy"));
        assert!(!run("sky.fog auto"));
        assert!(run("sky.fog legacy"));
    }

    /// Spec 4.6.4: the atmospheric fog is on, `sky.atmospheric-fog off`
    /// switches it off (before / after pictures from one build).
    #[test]
    fn the_atmospheric_fog_is_on_and_switches_off() {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .add_plugins(crate::console::ConsoleCorePlugin)
            .insert_resource(SkySettings::default());
        register_commands(&mut app);
        assert!(SkySettings::default().atmospheric_fog);
        let mut run = |line: &str| {
            app.world_mut()
                .resource_mut::<crate::console::ConsoleState>()
                .queue(line);
            app.update();
            app.world().resource::<SkySettings>().atmospheric_fog
        };
        assert!(!run("sky.atmospheric-fog off"));
        assert!(!run("sky.atmospheric-fog"));
        assert!(run("sky.atmospheric-fog on"));
    }
}
