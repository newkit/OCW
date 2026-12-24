//! The sky (spec 14 Phase 9, 9B *The sky without compute shaders*, *The
//! desktop's sky*; realism plan L1, L1b): a dome behind everything shows the
//! sky of [`ocw_sky::radiance`] – blue overhead, pale at the horizon, red and
//! orange round a low sun, the twilight's bands. It is the sky in every
//! mode: alone where Bevy's atmosphere cannot run (WebGL 2, phones, a
//! headset's browser) or is switched off (`display.sky simple`), and over the
//! atmosphere's own sky on the desktop, which is brighter than the scene's
//! light, and black once the sun is down.
//!
//! **One small texture.** The CPU makes a 64 × 32 table of the clear sky
//! ([`SkyTable`], relative to the sun) for every 0.25° of the sun and every
//! step of the air's haze; the shader looks it up once a pixel. What changes
//! smoothly – how bright the sky is, where the sun stands, the clouds' grey,
//! the exposure – is a uniform and needs no new table.
//!
//! **No hitch, no step** ([`SkyFade`]): a table is made a few rows a frame
//! ([`PIECES`]; the browser has no threads), and the shown one cross-fades to
//! it. Only a jump (the time machine, a new ride) makes one at once.
//!
//! **The horizon** ([`LAND_SHARE`]): the sky's lowest degrees take on the
//! colour far land has in the haze, so the two meet without an edge.
//!
//! The dome is drawn before the moon, the planets and the clouds, which
//! are added over it, and writes no depth. A view without a tonemapping pass
//! (8 bits: WebGL 2) maps and dithers it in the shader.

use std::path::{Path, PathBuf};

use bevy::asset::io::embedded::EmbeddedAssetRegistry;
use bevy::asset::{AssetPath, RenderAssetUsages, embedded_asset, embedded_path};
use bevy::camera::visibility::NoFrustumCulling;
use bevy::image::ImageSampler;
use bevy::light::{NotShadowCaster, NotShadowReceiver};
use bevy::material::descriptor::RenderPipelineDescriptor;
use bevy::mesh::MeshVertexBufferLayoutRef;
use bevy::pbr::{DistanceFog, Material, MaterialPipeline, MaterialPipelineKey, MaterialPlugin};
use bevy::prelude::*;
use bevy::render::render_resource::{
    AsBindGroup, Extent3d, ShaderType, SpecializedMeshPipelineError, TextureDimension,
    TextureFormat,
};
use bevy::shader::ShaderRef;
use ocw_sky::radiance::{self, COLUMNS, ROWS, SkyBuild, SkyKey, SkyTable};

use crate::RideView;
use crate::camera::FollowCamera;
use crate::sky::{AirFog, AtmosphereSupport, ExposureState, SkyMode, SkySettings};
use crate::texture_patch::{TexturePatch, TexturePatchPlugin, TexturePatches};
use crate::weather::SceneLight;
use crate::weather::clouds::{DOME_RADIUS_M, dome_mesh};
use crate::wet::HORIZON;
use crate::world_globals::WorldGlobals;

/// Drawn first of everything transparent: behind the Milky Way (420 km).
const SORT_BIAS: f32 = -1_000_000.0;
/// Pieces of a new table ([`SkyBuild::work`]) made a frame.
pub const PIECES: usize = 2;
/// The cross-fade to a new table (s) …
const FADE_S: f32 = 1.0;
/// … and the shortest, when the sun runs ahead (the time machine).
const FADE_MIN_S: f32 = 0.15;
/// From this many steps of the sun on, the table is made at once.
const JUMP_STEPS: i32 = 12;
/// How much of the hazy land's colour the sky has at the horizon.
pub const LAND_SHARE: f32 = 0.6;
/// The night's floor (the light model's colour) comes in between these sun
/// elevations (°): above, the twilight's own light is enough.
const NIGHT_DEG: (f32, f32) = (-4.0, -12.0);
/// The sun's disc: its luminance in display units, before the tonemapping.
const DISC: f32 = 12.0;

/// Uniform of `sky_dome.wesl`.
#[derive(Debug, Clone, Copy, PartialEq, Default, ShaderType)]
pub struct SkyDomeUniform {
    /// xyz: towards the sun; w: the sky's mean luminance (scene units).
    pub sun: Vec4,
    /// rgb: the sky under closed clouds (linear, as displayed); w: its share.
    pub grey: Vec4,
    /// rgb: far land wholly in the haze; w: its share at the horizon.
    pub land: Vec4,
    /// rgb: the haze's glow towards the sun; w: its exponent.
    pub glow: Vec4,
    /// rgb: the night sky's own light.
    pub night: Vec4,
    /// rgb: the sun's disc.
    pub disc: Vec4,
}

#[derive(Asset, TypePath, AsBindGroup, Debug, Clone)]
pub struct SkyDomeMaterial {
    #[uniform(0)]
    pub dome: SkyDomeUniform,
    #[texture(1)]
    #[sampler(2)]
    pub table: Handle<Image>,
}

impl Material for SkyDomeMaterial {
    fn fragment_shader() -> ShaderRef {
        ShaderRef::Path(
            AssetPath::from_path_buf(embedded_path!("sky_dome.wesl")).with_source("embedded"),
        )
    }
    fn alpha_mode(&self) -> AlphaMode {
        AlphaMode::Blend
    }
    fn depth_bias(&self) -> f32 {
        SORT_BIAS
    }
    fn enable_prepass() -> bool {
        false
    }
    fn enable_shadows() -> bool {
        false
    }
    fn specialize(
        _pipeline: &MaterialPipeline,
        descriptor: &mut RenderPipelineDescriptor,
        _layout: &MeshVertexBufferLayoutRef,
        _key: MaterialPipelineKey<Self>,
    ) -> Result<(), SpecializedMeshPipelineError> {
        // Among the transparent things only for its place in the order: it
        // covers what is behind, nothing has to be read back.
        if let Some(f) = &mut descriptor.fragment {
            for t in f.targets.iter_mut().flatten() {
                t.blend = None;
            }
        }
        Ok(())
    }
}

/// The shader of Bevy's sky pass (`embedded://`), replaced by
/// `render_sky.wesl`: no bright line along the land's edge.
const BEVY_SKY_SHADER: &str = "bevy_pbr/atmosphere/render_sky.wesl";

/// Marks the sky dome.
#[derive(Component)]
pub struct SkyDome;

/// The table as shown, on its way to the one for now.
#[derive(Debug, Default)]
pub struct SkyFade {
    shown: Vec<[f32; 3]>,
    from: Vec<[f32; 3]>,
    table: Option<SkyTable>,
    build: Option<SkyBuild>,
    /// The cross-fade: done (0 … 1) and its length (s); `None`: it is over.
    fade: Option<(f32, f32)>,
}

impl SkyFade {
    /// The texels as shown ([`COLUMNS`] × [`ROWS`]).
    pub fn shown(&self) -> &[[f32; 3]] {
        &self.shown
    }

    /// A frame of `dt` s under the sky of `key`; whether the shown texels
    /// changed.
    pub fn step(&mut self, key: SkyKey, dt: f32, pieces: usize) -> bool {
        if self
            .table
            .as_ref()
            .is_none_or(|t| (t.key.sun - key.sun).abs() >= JUMP_STEPS)
        {
            let t = SkyBuild::new(key, self.table.as_ref()).finish();
            self.shown.clone_from(&t.texels);
            self.table = Some(t);
            self.build = None;
            self.fade = None;
            return true;
        }
        let table = self.table.as_ref().expect("made above");
        if self.build.is_none() && table.key != key {
            self.build = Some(SkyBuild::new(key, Some(table)));
        }
        if let Some(b) = self.build.take_if(|b| b.work(pieces)) {
            let behind = (b.key().sun - table.key.sun).abs().max(1) as f32;
            self.table = Some(b.finish());
            self.from.clone_from(&self.shown);
            self.fade = Some((0.0, (FADE_S / behind).max(FADE_MIN_S)));
        }
        let Some((t, length)) = &mut self.fade else {
            return false;
        };
        *t = (*t + dt / *length).min(1.0);
        let k = *t;
        let to = &self.table.as_ref().expect("made above").texels;
        for ((s, a), b) in self.shown.iter_mut().zip(&self.from).zip(to) {
            *s = std::array::from_fn(|c| a[c] + (b[c] - a[c]) * k);
        }
        if k >= 1.0 {
            self.fade = None;
        }
        true
    }

    /// The texels as the texture's bytes (`Rgba16Float`).
    fn bytes(&self) -> Vec<u8> {
        self.shown
            .iter()
            .flat_map(|t| [t[0], t[1], t[2], 1.0])
            .flat_map(|v| half::f16::from_f32(v).to_le_bytes())
            .collect()
    }
}

/// The dome's state (main world).
#[derive(Resource, Default)]
pub struct SkyDomeState {
    pub fade: SkyFade,
    material: Option<(Handle<SkyDomeMaterial>, Handle<Image>)>,
}

/// Puts `render_sky.wesl` in the place of Bevy's own, which is read when the
/// renderer starts (after Bevy's plugins, before the app runs).
fn replace_bevys_sky_shader(app: &App) {
    if let Some(r) = app.world().get_resource::<EmbeddedAssetRegistry>() {
        r.insert_asset(
            PathBuf::from(file!()).with_file_name("render_sky.wesl"),
            Path::new(BEVY_SKY_SHADER),
            include_bytes!("render_sky.wesl"),
        );
    }
}

pub struct SkyDomePlugin;

impl Plugin for SkyDomePlugin {
    fn build(&self, app: &mut App) {
        embedded_asset!(app, "sky_dome.wesl");
        if !app.is_plugin_added::<TexturePatchPlugin>() {
            app.add_plugins(TexturePatchPlugin);
        }
        app.add_plugins(MaterialPlugin::<SkyDomeMaterial>::default())
            .init_resource::<SkyDomeState>()
            .init_resource::<DrawnSky>()
            .add_systems(
                Update,
                (update, share_colours).chain().after(crate::sky::apply_sky),
            );
        replace_bevys_sky_shader(app);
    }
}

/// The table's texture, showing `bytes`.
fn table_image(bytes: Vec<u8>) -> Image {
    let mut image = Image::new(
        Extent3d {
            width: COLUMNS as u32,
            height: ROWS as u32,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        bytes,
        // Filtered everywhere, WebGL 2 and Safari included (only 32-bit
        // floats need an extension there).
        TextureFormat::Rgba16Float,
        RenderAssetUsages::RENDER_WORLD,
    );
    image.sampler = ImageSampler::linear();
    image
}

fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// How much of the night's floor (the light model's colour) the sky has at a
/// sun elevation (°): 0 by day … 1 at night.
pub fn night_share(sun_el_deg: f64) -> f32 {
    smoothstep(NIGHT_DEG.0, NIGHT_DEG.1, sun_el_deg as f32)
}

/// The drawn sky's colours for what stands beside it or mirrors it, where
/// the dome is drawn over Bevy's atmosphere (the desktop): the haze over the
/// land at a low sun ([`crate::sky`]) and the water ([`WorldGlobals`]). `None`
/// elsewhere: the light model's horizon stands in for the sky.
#[derive(Resource, Debug, Clone, Copy, PartialEq, Default)]
pub struct DrawnSky(pub Option<SkyColours>);

/// Colours of the drawn sky (linear, as displayed), without the haze of the
/// far land at its horizon and without the sun's disc.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SkyColours {
    /// Low over the horizon, away from the sun …
    pub away: Vec3,
    /// … and below it: the haze over the land.
    pub sun: Vec3,
    /// The same two higher up, over the hills ([`MIRROR_DEG`]): what the water
    /// mirrors at a flat angle.
    pub mirror_away: Vec3,
    pub mirror_sun: Vec3,
    /// High up.
    pub high: Vec3,
    /// The unit vector towards the sun across the ground (x, z).
    pub towards: Vec2,
}

/// The elevations (°) of [`SkyColours`]' colours. The water's: at the flattest
/// angles it mirrors the hills and trees, so not the sky just over the
/// horizon, which is yellow at sunset while the sky over the hills is not.
const LOW_DEG: f32 = 5.0;
const MIRROR_DEG: f32 = 15.0;
const HIGH_DEG: f32 = 60.0;

/// The colours of the sky as drawn with `u` at the camera's `ev100`.
pub fn colours(u: &SkyDomeUniform, table: &SkyTable, ev100: f32) -> SkyColours {
    let u = SkyDomeUniform {
        land: Vec4::ZERO,
        glow: Vec4::ZERO,
        ..*u
    };
    let sun = Vec2::new(u.sun.x, u.sun.z).normalize_or(Vec2::NEG_Y);
    let at = |across: Vec2, el_deg: f32| {
        let (s, c) = el_deg.to_radians().sin_cos();
        shown_at(&u, table, Vec3::new(across.x * c, s, across.y * c), ev100)
    };
    // All but the sun's side: a little nearer to it than opposite.
    let away = Vec2::from_angle(2.0).rotate(sun);
    SkyColours {
        away: at(away, LOW_DEG),
        sun: at(sun, LOW_DEG),
        mirror_away: at(away, MIRROR_DEG),
        mirror_sun: at(sun, MIRROR_DEG),
        high: at(sun.perp(), HIGH_DEG),
        towards: sun,
    }
}

/// How much the haze over the land takes the drawn sky's horizon colour, by
/// the sun's elevation (°): all of it at sunset and in the dusk, none by day
/// and at night (there the two fit as they are).
pub fn horizon_fit(sun_el_deg: f64) -> f32 {
    let el = sun_el_deg as f32;
    smoothstep(-10.0, -6.0, el) * (1.0 - smoothstep(4.0, 12.0, el))
}

/// [`DrawnSky`] for the water.
fn share_colours(sky: Res<DrawnSky>, globals: Option<ResMut<WorldGlobals>>) {
    let Some(mut g) = globals else { return };
    let want = sky.0.map_or([Vec4::ZERO; 3], |s| {
        [
            (s.mirror_away * HORIZON).extend(1.0),
            (s.mirror_sun * HORIZON).extend(s.towards.x),
            s.high.extend(s.towards.y),
        ]
    });
    if [g.sky_away, g.sky_sun, g.sky_high] != want {
        [g.sky_away, g.sky_sun, g.sky_high] = want;
    }
}

/// What the dome's uniform is made of.
#[derive(Debug, Clone, Copy)]
pub struct DomeLight<'a> {
    pub light: &'a ocw_sky::Light,
    pub sun_el_deg: f64,
    /// Towards the sun (scene axes).
    pub towards_sun: Vec3,
    /// The light model's fog colour, greyed by the weather (linear): the
    /// flat sky's.
    pub haze: Vec3,
    /// The distance fog's colour over the land (linear).
    pub land: Vec3,
    /// The fog's glow towards the sun ([`ocw_sky::haze::Haze::glow`]).
    pub glow: Vec3,
    pub clouds: Option<ocw_weather::light::CloudLight>,
    /// The moonlit sky ([`moonlit`]), over Bevy's atmosphere only.
    pub moon: Vec3,
}

/// The clear sky's light in the moonlight (linear, as displayed at the
/// camera's `ev100`): the sky's mean colour for a sun where the moon is, the
/// same in every direction.
pub fn moonlit(moon: &ocw_sky::night::Moonlight, moon_el_deg: f64, ev100: f32) -> Vec3 {
    let exposure = 2f32.powf(-ev100) / 1.2;
    Vec3::from(radiance::mean_colour(moon_el_deg, 0.0))
        * (moon.lux_space * radiance::level(moon_el_deg) * exposure)
}

/// The uniform for the light now.
pub fn uniform(l: &DomeLight) -> SkyDomeUniform {
    let el = l.sun_el_deg;
    let (grey, direct) = l.clouds.map_or((0.0, 1.0), |c| (c.grey, c.direct));
    // Between heaps the sky is blue; a deck leaves none.
    let grey = grey * grey;
    let night = night_share(el);
    let disc = DISC * direct * ocw_sky::light::sun_visible(el) as f32;
    SkyDomeUniform {
        sun: l
            .towards_sun
            .extend(l.light.sun_lux_space * radiance::level(el)),
        grey: l.haze.extend(grey),
        land: l.land.extend(LAND_SHARE),
        glow: l.glow.extend(ocw_sky::haze::GLOW_EXPONENT),
        night: ((l.haze + l.moon * direct) * night).extend(0.0),
        disc: (Vec3::from(l.light.sun_rgb) * disc).extend(0.0),
    }
}

/// The sky towards `d` as `sky_dome.wesl` draws it, before the tonemapping
/// and without the sun's disc (its CPU twin), at the camera's `ev100`.
pub fn shown_at(u: &SkyDomeUniform, table: &SkyTable, d: Vec3, ev100: f32) -> Vec3 {
    let sun = u.sun.truncate();
    let clear = table.radiance(d.to_array(), sun.to_array(), 0.0);
    let exposure = 2f32.powf(-ev100) / 1.2;
    let el = d.y.clamp(-1.0, 1.0).asin();
    let rgb = Vec3::from(clear) * u.sun.w * exposure + u.night.truncate();
    let rgb = rgb.lerp(u.grey.truncate(), u.grey.w);
    let land = u.land.truncate() + u.glow.truncate() * d.dot(sun).max(0.0).powf(u.glow.w);
    let low = u.land.w * (-el.max(0.0) / 0.0524).exp();
    let below = smoothstep(0.0, 0.026, -el);
    rgb.lerp(land, low + (1.0 - low) * below)
}

/// The sun's direction and elevation in steps of about 0.02° (a fraction of
/// its disc): in real time a new uniform every few seconds, not every frame.
fn stepped(deg: f64) -> f64 {
    (deg * 50.0).round() / 50.0
}

#[allow(clippy::too_many_arguments)] // a Bevy system: one parameter per resource
fn update(
    mut commands: Commands,
    view: Option<Res<RideView>>,
    settings: Res<SkySettings>,
    scene: Option<Res<SceneLight>>,
    air: Option<Res<AirFog>>,
    (support, exposure): (Res<AtmosphereSupport>, Res<ExposureState>),
    mut drawn: ResMut<DrawnSky>,
    time: Res<Time>,
    mut state: ResMut<SkyDomeState>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<SkyDomeMaterial>>,
    mut images: ResMut<Assets<Image>>,
    mut patches: ResMut<TexturePatches>,
    cameras: Query<(&GlobalTransform, Option<&DistanceFog>), With<FollowCamera>>,
    mut domes: Query<(&mut Transform, &mut Visibility), With<SkyDome>>,
) {
    let sky = view
        .as_ref()
        .and_then(|v| v.sky.as_ref())
        .filter(|_| settings.dome);
    let camera = cameras.iter().next();
    for (mut t, mut vis) in &mut domes {
        vis.set_if_neq(if sky.is_some() {
            Visibility::Visible
        } else {
            Visibility::Hidden
        });
        if let Some((eye, _)) = camera
            && t.translation != eye.translation()
        {
            t.translation = eye.translation();
        }
    }
    let (Some(view), Some(sky), Some(scene)) = (view.as_deref(), sky, scene) else {
        drawn.set_if_neq(DrawnSky(None));
        return;
    };
    let sun = &sky.sky.sun;
    let weather = view.weather.as_ref().map(|w| &w.state);
    let key = SkyKey::new(
        sun.elevation_deg,
        weather.map_or(f32::INFINITY, |w| w.visibility_m()),
    );
    let changed = state.fade.step(key, time.delta_secs(), PIECES);
    let el = stepped(sun.elevation_deg);
    let haze = scene.fog;
    let over_atmosphere = settings.mode == SkyMode::Atmosphere && support.0;
    let moon = &sky.sky.moon;
    let moon = match exposure.0 {
        Some(ev) if over_atmosphere => {
            let el = stepped(moon.elevation_deg);
            let light = ocw_sky::night::moonlight(el, moon.phase_angle_deg.round());
            moonlit(&light, el, ev)
        }
        _ => Vec3::ZERO,
    };
    let u = uniform(&DomeLight {
        light: &sky.sky.light,
        sun_el_deg: el,
        towards_sun: crate::sky::grid_rotation(view.grid_north_deg)
            * crate::sky::sun_direction(stepped(sun.azimuth_deg), el),
        haze,
        land: camera
            .and_then(|(_, fog)| fog)
            .map_or(haze, |f| f.color.to_linear().to_vec3()),
        glow: air
            .and_then(|a| a.0)
            .map_or(Vec3::ZERO, |a| Vec3::from(a.haze.glow)),
        clouds: weather.map(ocw_weather::light::cloud_light),
        moon,
    });
    drawn.set_if_neq(DrawnSky(
        state
            .fade
            .table
            .as_ref()
            .zip(exposure.0)
            .filter(|_| over_atmosphere)
            .map(|(table, ev)| colours(&u, table, ev)),
    ));
    let Some((material, image)) = state.material.clone() else {
        let image = images.add(table_image(state.fade.bytes()));
        let material = materials.add(SkyDomeMaterial {
            dome: u,
            table: image.clone(),
        });
        commands.spawn((
            SkyDome,
            Mesh3d(meshes.add(dome_mesh())),
            MeshMaterial3d(material.clone()),
            Transform::from_translation(camera.map_or(Vec3::ZERO, |(t, _)| t.translation()))
                .with_scale(Vec3::splat(DOME_RADIUS_M)),
            Visibility::Visible,
            NoFrustumCulling,
            NotShadowCaster,
            NotShadowReceiver,
        ));
        state.material = Some((material, image));
        return;
    };
    if changed {
        patches.push(TexturePatch {
            image: image.id(),
            at: UVec2::ZERO,
            size: UVec2::new(COLUMNS as u32, ROWS as u32),
            data: state.fade.bytes(),
        });
    }
    if materials.get(&material).is_some_and(|m| m.dome != u)
        && let Some(mut m) = materials.get_mut(&material)
    {
        m.dome = u;
    }
}

#[cfg(test)]
mod tests;
