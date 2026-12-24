//! The sky without compute shaders (spec 14 Phase 9, 9B *The sky without
//! compute shaders*; realism plan L1): where Bevy's atmosphere cannot run (WebGL 2,
//! phones, a headset's browser) or is switched off (`display.sky simple`),
//! a dome behind everything shows the sky of [`ocw_sky::radiance`] – blue
//! overhead, pale at the horizon, red and orange round a low sun, the
//! twilight's bands – instead of one flat colour.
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
use crate::sky::{AirFog, AtmosphereSupport, SkyMode, SkySettings};
use crate::texture_patch::{TexturePatch, TexturePatchPlugin, TexturePatches};
use crate::weather::SceneLight;
use crate::weather::clouds::{DOME_RADIUS_M, dome_mesh};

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

pub struct SkyDomePlugin;

impl Plugin for SkyDomePlugin {
    fn build(&self, app: &mut App) {
        embedded_asset!(app, "sky_dome.wesl");
        if !app.is_plugin_added::<TexturePatchPlugin>() {
            app.add_plugins(TexturePatchPlugin);
        }
        app.add_plugins(MaterialPlugin::<SkyDomeMaterial>::default())
            .init_resource::<SkyDomeState>()
            .add_systems(Update, update.after(crate::sky::apply_sky));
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
}

/// The uniform for the light now.
pub fn uniform(l: &DomeLight) -> SkyDomeUniform {
    let el = l.sun_el_deg;
    let (grey, direct) = l.clouds.map_or((0.0, 1.0), |c| (c.grey, c.direct));
    // Between heaps the sky is blue; a deck leaves none.
    let grey = grey * grey;
    let night = smoothstep(NIGHT_DEG.0, NIGHT_DEG.1, el as f32);
    let disc = DISC * direct * ocw_sky::light::sun_visible(el) as f32;
    SkyDomeUniform {
        sun: l
            .towards_sun
            .extend(l.light.sun_lux_space * radiance::level(el)),
        grey: l.haze.extend(grey),
        land: l.land.extend(LAND_SHARE),
        glow: l.glow.extend(ocw_sky::haze::GLOW_EXPONENT),
        night: (l.haze * night).extend(0.0),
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
    support: Res<AtmosphereSupport>,
    scene: Option<Res<SceneLight>>,
    air: Option<Res<AirFog>>,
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
        .filter(|_| settings.dome && !(settings.mode == SkyMode::Atmosphere && support.0));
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
    });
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
