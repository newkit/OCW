//! The road vehicles drawn with their models (spec 14 Phase 18, 18A, 18B
//! *Models*, 18E T7): what [`RideView::vehicles`] holds, with the T6 files
//! of `artwork/3dmodels/vehicles/`.
//!
//! - **Instanced:** each model's meshes are merged by level of detail into
//!   one mesh (the near body, `lod1`, the box beyond; wheels and the
//!   articulated lorry's trailer apart, to turn), all drawn with one
//!   material ([`VehicleMaterial`], `vehicle.wesl`): the paint and the
//!   lamps of a vehicle come from its instance tag ([`lamps::tag`]), so
//!   every vehicle of a model and level is in one instanced draw.
//! - **Level of detail:** [`super::lod::plan`] within the quality level's
//!   budget (18A's table); shadows only from near vehicles within
//!   [`super::lod::SHADOW_M`] on Medium and High.
//! - **Lights:** the lamps glow from [`lamps::lamps`] (night, dusk, rain,
//!   fog, tunnels; brakes; indicators; a bus's windows); the near
//!   vehicles' headlights shine as faint cones in the air, the nearest
//!   few light the road (spot lights without shadows, none on Low), and
//!   far away the lamps stay dots of a few pixels.
//! - **Moving parts:** wheels turn with the distance driven; the trailer
//!   follows the kingpin's track ([`lamps::trailer_yaw`]).
//! - **Buses at their stops** (18B): the doors (`door_*` nodes, apart
//!   like the wheels) slide open along the body while the view says so,
//!   in [`DOOR_S`].
//! - **Parked cars** (18B, [`RideView::parked`]): the same models,
//!   static and dark, within their own budget ([`lod::parked_budget`]).
//! - **Spray:** on a wet road the riders' spray plumes behind the rear
//!   wheels, bigger behind lorries and buses
//!   ([`crate::weather::spray::amount`]).

use std::collections::HashMap;
use std::sync::Arc;

use bevy::asset::{AssetPath, RenderAssetUsages, embedded_asset, embedded_path};
use bevy::camera::visibility::NoFrustumCulling;
use bevy::ecs::system::SystemParam;
use bevy::image::{ImageFilterMode, ImageSampler, ImageSamplerDescriptor};
use bevy::light::{NotShadowCaster, NotShadowReceiver};
use bevy::mesh::{Indices, MeshTag, MeshVertexBufferLayoutRef, PrimitiveTopology};
use bevy::pbr::{
    ExtendedMaterial, MaterialExtension, MaterialExtensionKey, MaterialExtensionPipeline,
    MaterialPlugin,
};
use bevy::prelude::*;
use bevy::render::render_resource::{
    AsBindGroup, Extent3d, RenderPipelineDescriptor, SpecializedMeshPipelineError,
    TextureDescriptor, TextureDimension, TextureFormat, TextureUsages, TextureViewDescriptor,
    TextureViewDimension,
};
use bevy::shader::ShaderRef;
use bevy::tasks::futures::check_ready;
use bevy::tasks::{AsyncComputeTaskPool, Task};
use ocw_assets::model::Model;
use ocw_sim::traffic::VehicleClass;

use super::lamps::{self, LampScene, LampState, Role};
use super::lod::{self, Budget, Lod};
use super::look::{PaletteRegion, VehicleModel, paint};
use super::sheet::{self, PlateStyle, Sheet};
use super::skin::{Builder, Dress, box_mesh, cone_mesh};
use super::{TrafficDebug, VehicleView};
use crate::RideView;
use crate::camera::FollowCamera;
use crate::console::{ConsoleAppExt, ConsoleCommand, Permission};
use crate::quality::QualityLevel;
use crate::weather::SceneLight;
use crate::weather::spray::{SprayMaterial, SprayUniform, amount, plume_mesh};

/// The vehicles' material: the standard PBR one with `vehicle.wesl`.
pub type VehicleMaterial = ExtendedMaterial<StandardMaterial, VehicleGlow>;

/// What the vehicles' shader needs of this frame and place (one uniform for
/// every vehicle), their picture sheets ([`super::sheet`]) and how much of
/// their materials is drawn.
#[derive(Asset, AsBindGroup, Reflect, Debug, Clone, PartialEq)]
#[bind_group_data(Dressed)]
pub struct VehicleGlow {
    /// x headlamps, y brake / tail, z indicators, w interior
    /// (display-referred emission).
    #[uniform(100)]
    pub level: Vec4,
    /// The drawn sky the paint and the glass mirror (linear, as displayed):
    /// low, away from the sun; w: how wet the vehicles are.
    #[uniform(100)]
    pub sky_away: Vec4,
    /// Low, towards the sun; w and `sky_high`'s w: the direction to it
    /// across the ground (x, z).
    #[uniform(100)]
    pub sky_sun: Vec4,
    #[uniform(100)]
    pub sky_high: Vec4,
    /// x: the number plates' style ([`sheet::PlateStyle`]).
    #[uniform(100)]
    pub place: Vec4,
    /// Per layer of the sheets ([`sheet::Sheet::scales`]).
    #[uniform(100)]
    pub scales: [Vec4; sheet::LAYERS],
    #[texture(101, dimension = "2d_array")]
    #[sampler(102)]
    pub sheet: Option<Handle<Image>>,
    pub dressed: Dressed,
}

impl Default for VehicleGlow {
    fn default() -> Self {
        let sky = SceneLight::default().fog;
        Self {
            level: glow_levels(false),
            sky_away: sky.extend(0.0),
            sky_sun: sky.extend(0.0),
            sky_high: high_sky(sky).extend(1.0),
            place: Vec4::ZERO,
            scales: [Vec4::ONE; sheet::LAYERS],
            sheet: None,
            dressed: Dressed::Fine,
        }
    }
}

/// The vehicles' material without its sheets, as a quality level draws it
/// (the pipeline warm-up's specimen, [`crate::warmup`]).
pub(crate) fn plain_material(level: QualityLevel) -> VehicleMaterial {
    VehicleMaterial {
        base: StandardMaterial {
            base_color: Color::WHITE,
            perceptual_roughness: 0.5,
            ..default()
        },
        extension: VehicleGlow {
            dressed: Dressed::at(level),
            ..default()
        },
    }
}

/// `m` in the vertex formats of the vehicles' meshes ([`Builder::mesh`]).
pub(crate) fn plain_mesh(m: crate::package::MeshArrays) -> Mesh {
    Mesh::new(PrimitiveTopology::TriangleList, default())
        .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, m.positions)
        .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, m.normals)
        .with_inserted_attribute(Mesh::ATTRIBUTE_COLOR, m.colors)
        .with_inserted_attribute(Mesh::ATTRIBUTE_UV_0, m.uvs)
        .with_inserted_attribute(Mesh::ATTRIBUTE_UV_1, m.uvs_b)
        .with_inserted_indices(Indices::U32(m.indices))
}

/// How much of the vehicles' materials is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Reflect, Default)]
pub enum Dressed {
    /// One flat colour a slot, as before there were materials
    /// (`traffic.look plain`, for comparisons).
    Plain,
    /// The picture sheets, lacquer and glass that mirror the sky, dirt by
    /// height: Low, phones, the headsets.
    Simple,
    /// And dirt in patches, metallic flakes, the inside behind the glass.
    #[default]
    Fine,
}

impl Dressed {
    /// At a quality level.
    pub fn at(level: QualityLevel) -> Self {
        match level {
            QualityLevel::High | QualityLevel::Medium | QualityLevel::Vr => Self::Fine,
            QualityLevel::Low | QualityLevel::Quest1 | QualityLevel::Headset => Self::Simple,
        }
    }
}

impl From<&VehicleGlow> for Dressed {
    fn from(g: &VehicleGlow) -> Self {
        g.dressed
    }
}

/// The sheets' size (texels a side) at a quality level; a browser takes half.
pub fn sheet_px(level: QualityLevel) -> usize {
    let px = match level {
        QualityLevel::High => 1024,
        QualityLevel::Medium | QualityLevel::Vr => 512,
        QualityLevel::Low | QualityLevel::Quest1 | QualityLevel::Headset => 256,
    };
    if cfg!(target_arch = "wasm32") {
        (px / 2).max(256)
    } else {
        px
    }
}

/// The sky overhead from its colour at the horizon, where the drawn one is
/// not known (the browser): bluer and darker.
fn high_sky(low: Vec3) -> Vec3 {
    low * Vec3::new(0.35, 0.52, 0.85)
}

impl MaterialExtension for VehicleGlow {
    fn fragment_shader() -> ShaderRef {
        ShaderRef::Path(
            AssetPath::from_path_buf(embedded_path!("vehicle.wesl")).with_source("embedded"),
        )
    }

    fn specialize(
        _: &MaterialExtensionPipeline,
        descriptor: &mut RenderPipelineDescriptor,
        _: &MeshVertexBufferLayoutRef,
        key: MaterialExtensionKey<Self>,
    ) -> Result<(), SpecializedMeshPipelineError> {
        if let Some(f) = descriptor.fragment.as_mut() {
            let d = key.bind_group_data;
            for (on, def) in [
                (d != Dressed::Plain, "VEHICLE_SHEET"),
                (d == Dressed::Fine, "VEHICLE_FINE"),
            ] {
                if on {
                    f.shader_defs.push(def.into());
                }
            }
        }
        Ok(())
    }
}

/// The lamps' glow by the light of the scene: by day the lamps must be
/// brighter to show at all, at night less is plenty.
pub fn glow_levels(dark: bool) -> Vec4 {
    if dark {
        Vec4::new(9.0, 6.0, 8.0, 2.5)
    } else {
        Vec4::new(14.0, 10.0, 14.0, 0.0)
    }
}

/// The kingpin to the semi-trailer's middle axle (m).
pub const TRAILER_AXLES_M: f32 = 9.7;
/// Far lamps stay this big on the screen (px).
pub const DOT_PX: f32 = 2.0;
/// A bus's doors open or close in this long (s).
pub const DOOR_S: f32 = 1.2;
/// An open door stands this far out of the body and slides this far
/// back along it (m).
pub const DOOR_OUT_M: f32 = 0.14;
pub const DOOR_SLIDE_M: f32 = 0.85;

/// Where a door leaf is when `open` (0 shut … 1 open) of a door at
/// `pivot` (model metres; the doors are on the side of the pivot's x).
pub fn door_offset(pivot: Vec3, open: f32) -> Vec3 {
    let k = open.clamp(0.0, 1.0);
    // Out first, then along: a plug door.
    let out = (k * 3.0).min(1.0) * DOOR_OUT_M * pivot.x.signum();
    let along = ((k - 0.25) / 0.75).clamp(0.0, 1.0) * DOOR_SLIDE_M;
    Vec3::new(out, 0.0, along)
}

pub struct VehicleModelsPlugin;

impl Plugin for VehicleModelsPlugin {
    fn build(&self, app: &mut App) {
        embedded_asset!(app, "vehicle.wesl");
        app.add_plugins(MaterialPlugin::<VehicleMaterial>::default());
        app.init_resource::<VehicleAssets>()
            .init_resource::<TrafficDebug>()
            .init_resource::<Drawn>()
            .init_resource::<TrafficDrawStats>()
            .add_systems(
                PostUpdate,
                (sync_vehicles.before(TransformSystems::Propagate), dress).chain(),
            )
            .init_resource::<VehicleLook>()
            .console_command(ConsoleCommand::new(
                Permission::User,
                clap::Command::new("traffic.look")
                    .about("The road vehicles' materials (spec 18E): full (default) or plain (one flat colour a part, as before them) or none (no vehicles drawn), for comparisons")
                    .arg(
                        clap::Arg::new("look")
                            .value_parser(["full", "plain", "none"])
                            .help("full | plain | none (without: what it is)"),
                    ),
                look_command,
            ));
    }
}

/// A wheel of a model: its mesh about its own pivot (the axle along x).
#[derive(Clone)]
struct WheelPart {
    mesh: Handle<Mesh>,
    pivot: Vec3,
    radius: f32,
    on_trailer: bool,
}

/// One model's meshes.
#[derive(Clone)]
struct ModelParts {
    near: Handle<Mesh>,
    lod1: Handle<Mesh>,
    boxed: Handle<Mesh>,
    wheels: Vec<WheelPart>,
    /// A bus's door leaves about their nodes' places.
    doors: Vec<(Handle<Mesh>, Vec3)>,
    /// The trailer's mesh about the kingpin, and the kingpin.
    trailer: Option<(Handle<Mesh>, Vec3)>,
    /// Both headlights' cones in one mesh.
    cones: Handle<Mesh>,
    /// The lamps' middle at the front and the back (for the far dots and
    /// the spot lights; the back on the trailer for the articulated lorry).
    front: Vec3,
    back: Vec3,
    /// The rear wheels' contact points (spray).
    rear: Vec<Vec3>,
    /// Model z of the middle of its length: the view's position is the
    /// middle of the vehicle.
    centre_z: f32,
    /// Model z of the front and rear axle (the body's own wheels, not the
    /// trailer's) and the wheels' half track: what the body's tilt on a
    /// slope is taken from.
    axle_front_z: f32,
    axle_rear_z: f32,
    half_track: f32,
    /// Model y of the lowest point of the body's own wheels (their axle
    /// height less their radius, from the wheel meshes): what stands on
    /// the road.
    ground_y: f32,
}

/// The vehicles' shared assets.
#[derive(Resource, Default)]
pub struct VehicleAssets {
    models: HashMap<VehicleModel, ModelParts>,
    material: Option<Handle<VehicleMaterial>>,
    /// What the sheets are drawn from, their size (0: the placeholder) and
    /// the drawing of others under way.
    sheets: Arc<Vec<Sheet>>,
    sheet_px: usize,
    drawing: Option<(usize, Task<Vec<u8>>)>,
    cone_material: Option<Handle<StandardMaterial>>,
    dot: Option<(
        Handle<Mesh>,
        Handle<StandardMaterial>,
        Handle<StandardMaterial>,
    )>,
    spray: Option<(Handle<Mesh>, Handle<SprayMaterial>)>,
}

/// What is drawn of one vehicle.
struct Shown {
    root: Entity,
    body: Entity,
    model: VehicleModel,
    lod: Lod,
    paint: u32,
    wheels: Vec<(Entity, Vec3, f32, bool)>,
    /// The door leaves and their places; how far they are open (0 – 1).
    doors: Vec<(Entity, Vec3)>,
    door_open: f32,
    trailer: Option<(Entity, Entity, Vec3)>,
    cones: Entity,
    dots: [Entity; 2],
    plumes: Vec<Entity>,
    travelled: f32,
    trail: Vec<[f32; 2]>,
    shadows: bool,
    tag: u32,
}

#[derive(Resource, Default)]
struct Drawn {
    shown: HashMap<u32, Shown>,
    spots: Vec<Entity>,
}

/// What was drawn last frame (tests, `traffic.draw`).
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct TrafficDrawStats {
    pub near: usize,
    pub lod1: usize,
    pub boxes: usize,
    /// Vehicles in the view but not drawn (beyond the budget or range).
    pub culled: usize,
    /// Spot lights in use.
    pub spots: usize,
    /// Lamps lit: headlights, brake lamps, indicators lit now.
    pub head: usize,
    pub brake: usize,
    pub blinking: usize,
    /// Plumes of spray shown.
    pub spray: usize,
    /// Parked cars drawn, and buses with their doors open (18B).
    pub parked: usize,
    pub doors_open: usize,
}

/// A vehicle part of the body mesh.
#[derive(Component)]
pub struct VehicleBody {
    pub id: u32,
}

fn model_parts(
    id: VehicleModel,
    model: &Model,
    sheets: &[Sheet],
    meshes: &mut Assets<Mesh>,
) -> ModelParts {
    let lod = model.node("lod1");
    let trailer_node = model.node("trailer");
    let shade = model.shade_scale();
    let mut near = Builder::default();
    let mut far = Builder::default();
    let mut trailer = Builder::default();
    let mut wheels = Vec::new();
    let mut doors = Vec::new();
    let mut heads = Vec::new();
    let mut brakes = Vec::new();
    let kingpin = trailer_node.map(|t| Vec3::from(model.world(t).translation));
    let dress = Dress::new(id, sheets, shade, kingpin);
    for (i, n) in model.nodes.iter().enumerate() {
        if model.under_named(i, |s| s.starts_with("col_")) {
            continue;
        }
        let in_far = lod.is_some_and(|l| model.is_below(i, l));
        let on_trailer = trailer_node.is_some_and(|t| model.is_below(i, t));
        let world = model.world(i);
        if !in_far {
            if n.name.starts_with("light_head") {
                heads.push(Vec3::from(world.translation));
            }
            if n.name.starts_with("light_brake") {
                brakes.push(Vec3::from(world.translation));
            }
        }
        if n.primitives.is_empty() {
            continue;
        }
        if in_far {
            for p in &n.primitives {
                far.add(
                    p,
                    &model.materials[p.material],
                    world,
                    Vec3::ZERO,
                    &dress.far(),
                );
            }
            continue;
        }
        if n.name.starts_with("door_") && !on_trailer {
            let pivot = Vec3::from(world.translation);
            let mut b = Builder::default();
            let local = bevy::math::Affine3A::from_translation(-pivot) * world;
            for p in &n.primitives {
                b.add(p, &model.materials[p.material], local, pivot, &dress);
            }
            // The doorway behind the leaf: dark, seen once it slides away.
            if !b.pos.is_empty() {
                let (mut lo, mut hi) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
                for q in &b.pos {
                    let w = Vec3::from(*q) + pivot;
                    lo = lo.min(w);
                    hi = hi.max(w);
                }
                let c = |x: f32, y: f32, z: f32| Vec3::new(x, y, z);
                let dark = [0.03, 0.03, 0.035, 1.0];
                if pivot.x >= 0.0 {
                    let x = lo.x - 0.01;
                    near.quad(
                        [
                            c(x, lo.y, hi.z),
                            c(x, lo.y, lo.z),
                            c(x, hi.y, lo.z),
                            c(x, hi.y, hi.z),
                        ],
                        Vec3::X,
                        Role::Fixed,
                        dark,
                        0.8,
                    );
                } else {
                    let x = hi.x + 0.01;
                    near.quad(
                        [
                            c(x, lo.y, lo.z),
                            c(x, lo.y, hi.z),
                            c(x, hi.y, hi.z),
                            c(x, hi.y, lo.z),
                        ],
                        Vec3::NEG_X,
                        Role::Fixed,
                        dark,
                        0.8,
                    );
                }
            }
            doors.push((meshes.add(b.mesh()), pivot));
            continue;
        }
        if n.name.starts_with("wheel_") {
            let pivot = Vec3::from(world.translation);
            let mut b = Builder::default();
            let local = bevy::math::Affine3A::from_translation(-pivot) * world;
            let r = n
                .primitives
                .iter()
                .flat_map(|p| &p.positions)
                .map(|v| (local.transform_point3(Vec3::from(*v))).yz().length())
                .fold(0.1f32, f32::max);
            for p in &n.primitives {
                b.add(
                    p,
                    &model.materials[p.material],
                    local,
                    pivot,
                    &dress.wheel(r),
                );
            }
            let radius = b
                .pos
                .iter()
                .map(|v| (v[1] * v[1] + v[2] * v[2]).sqrt())
                .fold(0.0f32, f32::max);
            let (pivot, on) = match kingpin {
                Some(k) if on_trailer => (pivot - k, true),
                _ => (pivot, false),
            };
            wheels.push(WheelPart {
                mesh: meshes.add(b.mesh()),
                pivot,
                radius: radius.max(0.1),
                on_trailer: on,
            });
            continue;
        }
        if on_trailer && let Some(k) = kingpin {
            let local = bevy::math::Affine3A::from_translation(-k) * world;
            for p in &n.primitives {
                trailer.add(p, &model.materials[p.material], local, k, &dress.trailer());
            }
            continue;
        }
        for p in &n.primitives {
            near.add(p, &model.materials[p.material], world, Vec3::ZERO, &dress);
        }
    }
    let (lo, hi) = model
        .near_bounds()
        .unwrap_or((Vec3::new(-1.0, 0.0, -2.0), Vec3::new(1.0, 1.5, 2.0)));
    let class = match id {
        VehicleModel::RigidLorry | VehicleModel::ArticulatedLorry => VehicleClass::Lorry,
        VehicleModel::Bus => VehicleClass::Bus,
        _ => VehicleClass::Car,
    };
    let mid = |v: &[Vec3], fallback: Vec3| {
        if v.is_empty() {
            fallback
        } else {
            v.iter().copied().sum::<Vec3>() / v.len() as f32
        }
    };
    let front = mid(&heads, Vec3::new(0.0, 0.7, lo.z));
    let back = mid(&brakes, Vec3::new(0.0, 0.9, hi.z));
    // The rear wheels: the axle farthest back (on the trailer's own frame
    // for the articulated lorry: drawn straight behind).
    let mut rear: Vec<Vec3> = Vec::new();
    let back_z = wheels
        .iter()
        .map(|w| {
            w.pivot.z
                + if w.on_trailer {
                    kingpin.map_or(0.0, |k| k.z)
                } else {
                    0.0
                }
        })
        .fold(f32::MIN, f32::max);
    for w in &wheels {
        let z = w.pivot.z
            + if w.on_trailer {
                kingpin.map_or(0.0, |k| k.z)
            } else {
                0.0
            };
        if (z - back_z).abs() < 0.3 {
            let x = w.pivot.x;
            rear.push(Vec3::new(x, 0.0, z + w.radius * 0.6));
        }
    }
    let own: Vec<&WheelPart> = wheels.iter().filter(|w| !w.on_trailer).collect();
    let axle_front_z = own
        .iter()
        .map(|w| w.pivot.z)
        .fold(f32::MAX, f32::min)
        .min(hi.z);
    let axle_rear_z = own
        .iter()
        .map(|w| w.pivot.z)
        .fold(f32::MIN, f32::max)
        .max(lo.z);
    let half_track = own
        .iter()
        .map(|w| w.pivot.x.abs())
        .fold(0.0_f32, f32::max)
        .max(0.2);
    let ground_y = own
        .iter()
        .map(|w| w.pivot.y - w.radius)
        .fold(f32::MAX, f32::min);
    let ground_y = if ground_y == f32::MAX { 0.0 } else { ground_y };
    let cone_len = if class == VehicleClass::Car {
        9.0
    } else {
        11.0
    };
    ModelParts {
        near: meshes.add(near.mesh()),
        lod1: if far.pos.is_empty() {
            meshes.add(box_mesh(lo, hi, id))
        } else {
            meshes.add(far.mesh())
        },
        boxed: meshes.add(box_mesh(lo, hi, id)),
        wheels,
        doors,
        trailer: kingpin
            .filter(|_| !trailer.pos.is_empty())
            .map(|k| (meshes.add(trailer.mesh()), k)),
        cones: meshes.add(cone_mesh(&heads, cone_len, 2.2)),
        front,
        back,
        rear,
        centre_z: (lo.z + hi.z) * 0.5,
        axle_front_z,
        axle_rear_z,
        half_track,
        ground_y,
    }
}

fn ensure_assets(
    a: &mut VehicleAssets,
    meshes: &mut Assets<Mesh>,
    materials: &mut Assets<VehicleMaterial>,
    standard: &mut Assets<StandardMaterial>,
    spray: Option<&mut Assets<SprayMaterial>>,
) {
    if a.material.is_some() {
        return;
    }
    let sheets = sheet::sheets();
    for m in VehicleModel::ALL {
        let model = ocw_assets::shipped::model(m.id());
        a.models.insert(m, model_parts(m, &model, &sheets, meshes));
    }
    let mut scales = [Vec4::ONE; sheet::LAYERS];
    for s in &sheets {
        scales[s.layer] = Vec4::from_array(s.scales());
    }
    a.sheets = Arc::new(sheets);
    a.material = Some(materials.add(ExtendedMaterial {
        extension: VehicleGlow {
            scales,
            ..default()
        },
        ..plain_material(default())
    }));
    a.cone_material = Some(standard.add(StandardMaterial {
        base_color: Color::srgb(0.25, 0.24, 0.22),
        unlit: true,
        alpha_mode: AlphaMode::Add,
        double_sided: true,
        cull_mode: None,
        fog_enabled: true,
        ..default()
    }));
    let dot = |c: LinearRgba| StandardMaterial {
        base_color: c.into(),
        emissive: c,
        unlit: true,
        fog_enabled: false,
        ..default()
    };
    a.dot = Some((
        meshes.add(Sphere::new(1.0).mesh().ico(1).expect("ico sphere")),
        standard.add(dot(LinearRgba::rgb(9.0, 8.6, 7.6))),
        standard.add(dot(LinearRgba::rgb(7.0, 0.35, 0.2))),
    ));
    if let Some(s) = spray {
        a.spray = Some((
            meshes.add(plume_mesh()),
            s.add(SprayMaterial {
                spray: SprayUniform::default(),
            }),
        ));
    }
}

/// The camera's eye and its pixels per radian.
fn eye_and_focal(
    cams: &Query<(&Camera, &GlobalTransform, &Projection), With<FollowCamera>>,
) -> Option<(Vec3, f32)> {
    let (cam, t, proj) = cams.iter().next()?;
    let h = cam.logical_viewport_size().map_or(720.0, |s| s.y);
    let fov = match proj {
        Projection::Perspective(p) => p.fov,
        _ => 0.8,
    };
    Some((t.translation(), h / (2.0 * (fov / 2.0).tan())))
}

fn lod_mesh(p: &ModelParts, lod: Lod) -> Handle<Mesh> {
    match lod {
        Lod::Near => p.near.clone(),
        Lod::Lod1 => p.lod1.clone(),
        Lod::Box => p.boxed.clone(),
    }
}

fn show(mut v: Mut<Visibility>, on: bool) {
    v.set_if_neq(if on {
        Visibility::Inherited
    } else {
        Visibility::Hidden
    });
}

#[allow(clippy::too_many_arguments)]
fn spawn_vehicle(
    commands: &mut Commands,
    a: &VehicleAssets,
    v: &VehicleView,
    model: VehicleModel,
    lod: Lod,
    paint: u32,
    root_tf: Transform,
) -> Shown {
    let parts = &a.models[&model];
    let mat = a.material.clone().expect("vehicle material");
    let tag = MeshTag::new(paint);
    let root = commands
        .spawn((
            root_tf,
            Visibility::default(),
            Name::new("vehicle"),
            crate::profile::ProfileGroup(crate::profile::Category::Traffic),
        ))
        .id();
    let body = commands
        .spawn((
            Mesh3d(lod_mesh(parts, lod)),
            MeshMaterial3d(mat.clone()),
            tag.clone(),
            Transform::default(),
            VehicleBody { id: v.id },
            NotShadowCaster,
            ChildOf(root),
        ))
        .id();
    let trailer = parts.trailer.as_ref().map(|(mesh, k)| {
        let pivot = commands
            .spawn((
                Transform::from_translation(*k),
                Visibility::default(),
                ChildOf(root),
            ))
            .id();
        let tb = commands
            .spawn((
                Mesh3d(mesh.clone()),
                MeshMaterial3d(mat.clone()),
                tag.clone(),
                Transform::default(),
                VehicleBody { id: v.id },
                NotShadowCaster,
                ChildOf(pivot),
            ))
            .id();
        (pivot, tb, *k)
    });
    let wheels = parts
        .wheels
        .iter()
        .map(|w| {
            let parent = match (&trailer, w.on_trailer) {
                (Some((p, _, _)), true) => *p,
                _ => root,
            };
            let e = commands
                .spawn((
                    Mesh3d(w.mesh.clone()),
                    MeshMaterial3d(mat.clone()),
                    tag.clone(),
                    Transform::from_translation(w.pivot),
                    Visibility::Hidden,
                    NotShadowCaster,
                    ChildOf(parent),
                ))
                .id();
            (e, w.pivot, w.radius, w.on_trailer)
        })
        .collect();
    let doors = parts
        .doors
        .iter()
        .map(|(mesh, pivot)| {
            let e = commands
                .spawn((
                    Mesh3d(mesh.clone()),
                    MeshMaterial3d(mat.clone()),
                    tag.clone(),
                    Transform::from_translation(*pivot),
                    Visibility::Hidden,
                    NotShadowCaster,
                    ChildOf(root),
                ))
                .id();
            (e, *pivot)
        })
        .collect();
    let cones = commands
        .spawn((
            Mesh3d(parts.cones.clone()),
            MeshMaterial3d(a.cone_material.clone().expect("cone material")),
            Transform::default(),
            Visibility::Hidden,
            NotShadowCaster,
            NotShadowReceiver,
            ChildOf(root),
        ))
        .id();
    let (dot_mesh, white, red) = a.dot.clone().expect("dot");
    let dots = [(parts.front, white), (parts.back, red)].map(|(at, m)| {
        commands
            .spawn((
                Mesh3d(dot_mesh.clone()),
                MeshMaterial3d(m),
                Transform::from_translation(at),
                Visibility::Hidden,
                NotShadowCaster,
                NotShadowReceiver,
                ChildOf(root),
            ))
            .id()
    });
    let plumes = match &a.spray {
        Some((mesh, m)) => parts
            .rear
            .iter()
            .map(|at| {
                commands
                    .spawn((
                        Mesh3d(mesh.clone()),
                        MeshMaterial3d(m.clone()),
                        Transform::from_translation(*at),
                        Visibility::Hidden,
                        NoFrustumCulling,
                        NotShadowCaster,
                        NotShadowReceiver,
                        ChildOf(root),
                    ))
                    .id()
            })
            .collect(),
        None => Vec::new(),
    };
    Shown {
        root,
        body,
        model,
        lod,
        paint,
        wheels,
        doors,
        door_open: if v.doors { 1.0 } else { 0.0 },
        trailer,
        cones,
        dots,
        plumes,
        travelled: 0.0,
        trail: Vec::new(),
        shadows: false,
        tag: paint,
    }
}

/// The root transform of a vehicle: on its position, facing its heading,
/// the model's middle of its length on the view's point.
fn root_transform(
    v: &VehicleView,
    parts: &ModelParts,
    ground: Option<&crate::Ground>,
) -> Transform {
    let mid_z = 0.5 * (parts.axle_front_z + parts.axle_rear_z);
    if let Some(stand) = v.stand {
        let tilt = super::stand_tilt(v.pos, stand, parts.centre_z - mid_z);
        return super::tilted_root(v.pos, v.yaw(), parts.centre_z, mid_z, parts.ground_y, tilt);
    }
    let (df, dr) = (
        parts.centre_z - parts.axle_front_z,
        parts.centre_z - parts.axle_rear_z,
    );
    let tilt = match (v.road, ground) {
        // A driving vehicle stands on the drawn road.
        (Some(r), _) => r.tilt(v.pos[1], df, dr),
        (None, Some(g)) => super::body_tilt(v.pos, v.heading, df, dr, parts.half_track, &*g.0),
        (None, None) => super::BodyTilt::LEVEL,
    };
    super::tilted_root(v.pos, v.yaw(), parts.centre_z, mid_z, parts.ground_y, tilt)
}

/// How the road vehicles are drawn (`traffic.look`, for comparisons).
#[derive(Resource, Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum VehicleLook {
    #[default]
    Full,
    /// Without their materials.
    Plain,
    /// Not at all (their cost).
    None,
}

fn look_command(world: &mut World, m: &clap::ArgMatches) -> Result<String, String> {
    if let Some(v) = m.get_one::<String>("look") {
        *world.resource_mut::<VehicleLook>() = match v.as_str() {
            "plain" => VehicleLook::Plain,
            "none" => VehicleLook::None,
            _ => VehicleLook::Full,
        };
    }
    let look = match world.resource::<VehicleLook>() {
        VehicleLook::Full => "full",
        VehicleLook::Plain => "plain",
        VehicleLook::None => "none",
    };
    let px = world.resource::<VehicleAssets>().sheet_px;
    Ok(format!(
        "vehicles' materials: {} (sheets of {px} x {px} texels, {:.1} MB)",
        look,
        if px > 0 {
            sheet::memory(px) as f64 / 1_048_576.0
        } else {
            0.0
        }
    ))
}

/// The sheets' array from its bytes ([`sheet::bytes`]).
fn sheet_image(data: Vec<u8>, px: usize, mips: usize) -> Image {
    Image {
        data: Some(data),
        texture_descriptor: TextureDescriptor {
            label: Some("vehicle sheets"),
            size: Extent3d {
                width: px as u32,
                height: px as u32,
                depth_or_array_layers: sheet::LAYERS as u32,
            },
            mip_level_count: mips as u32,
            sample_count: 1,
            dimension: TextureDimension::D2,
            format: TextureFormat::Rg8Unorm,
            usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
            view_formats: &[],
        },
        sampler: ImageSampler::Descriptor(ImageSamplerDescriptor {
            mag_filter: ImageFilterMode::Linear,
            min_filter: ImageFilterMode::Linear,
            mipmap_filter: ImageFilterMode::Linear,
            anisotropy_clamp: 4,
            ..default()
        }),
        texture_view_descriptor: Some(TextureViewDescriptor {
            label: Some("vehicle sheets"),
            dimension: Some(TextureViewDimension::D2Array),
            ..default()
        }),
        asset_usage: RenderAssetUsages::RENDER_WORLD,
        ..default()
    }
}

/// Undrawn sheets: every surface in its own colour.
pub fn sheet_placeholder() -> Image {
    let texel = [(sheet::NEUTRAL * 255.0).round() as u8, 0];
    sheet_image(texel.repeat(sheet::LAYERS), 1, 1)
}

/// Dresses the vehicles for the frame: their sheets in the size of the
/// quality level (drawn beside the ride), the sky they mirror, the rain on
/// them, the region's number plates.
#[allow(clippy::too_many_arguments)]
fn dress(
    view: Res<RideView>,
    quality: Option<Res<crate::quality::RenderQuality>>,
    plain: Option<Res<VehicleLook>>,
    light: Option<Res<SceneLight>>,
    sky: Option<Res<crate::sky_dome::DrawnSky>>,
    mut assets: ResMut<VehicleAssets>,
    materials: Option<ResMut<Assets<VehicleMaterial>>>,
    images: Option<ResMut<Assets<Image>>>,
) {
    let (Some(handle), Some(mut materials), Some(mut images)) =
        (assets.material.clone(), materials, images)
    else {
        return;
    };
    let level = quality.map_or(Default::default(), |q| q.0.level);
    let Some(now) = materials.get(&handle).map(|m| m.extension.clone()) else {
        return;
    };
    let mut want = now.clone();
    if want.sheet.is_none() {
        want.sheet = Some(images.add(sheet_placeholder()));
    }
    let done = assets
        .drawing
        .as_mut()
        .and_then(|(px, t)| check_ready(t).map(|d| (*px, d)));
    if let Some((px, data)) = done {
        assets.drawing = None;
        assets.sheet_px = px;
        want.sheet = Some(images.add(sheet_image(data, px, sheet::mips(px))));
    }
    let px = sheet_px(level);
    if px != assets.sheet_px && assets.drawing.is_none() {
        let sheets = assets.sheets.clone();
        let task = AsyncComputeTaskPool::get().spawn(async move { sheet::bytes(&sheets, px) });
        assets.drawing = Some((px, task));
    }
    want.dressed = if plain.is_some_and(|p| *p == VehicleLook::Plain) {
        Dressed::Plain
    } else {
        Dressed::at(level)
    };
    if let Some((lat, lon, _)) = view.position {
        want.place.x = PlateStyle::of(lat, lon) as u8 as f32;
    }
    let wet = view.weather.as_ref().map_or(0.0, |w| w.ground.wetness());
    let fog = light.map_or(SceneLight::default().fog, |l| l.fog);
    let (away, sun, high, towards) = match sky.and_then(|s| s.0) {
        Some(s) => (s.away, s.sun, s.high, s.towards),
        None => (fog, fog, high_sky(fog), Vec2::Y),
    };
    want.sky_away = away.extend(wet);
    want.sky_sun = sun.extend(towards.x);
    want.sky_high = high.extend(towards.y);
    // The sky changes a little every frame: only what shows is handed on.
    let shows = |a: Vec4, b: Vec4| (a - b).abs().max_element() > 0.01 * b.abs().max_element();
    let sky_same = !shows(want.sky_away, now.sky_away)
        && !shows(want.sky_sun, now.sky_sun)
        && !shows(want.sky_high, now.sky_high);
    if sky_same {
        want.sky_away = now.sky_away;
        want.sky_sun = now.sky_sun;
        want.sky_high = now.sky_high;
    }
    if want != now
        && let Some(mut m) = materials.get_mut(&handle)
    {
        m.extension = want;
    }
}

/// What the vehicles' system reads of the scene.
#[derive(SystemParam)]
struct Scene<'w> {
    view: Res<'w, RideView>,
    debug: Res<'w, TrafficDebug>,
    time: Res<'w, Time>,
    quality: Option<Res<'w, crate::quality::RenderQuality>>,
    ground: Option<Res<'w, crate::Ground>>,
    demo: Option<Res<'w, super::TrafficDemo>>,
    light: Option<Res<'w, crate::weather::SceneLight>>,
    fx: Option<Res<'w, crate::weather::WeatherFx>>,
    look: Option<Res<'w, VehicleLook>>,
}

/// The assets the vehicles' system makes and changes.
#[derive(SystemParam)]
struct Stores<'w> {
    meshes: Option<ResMut<'w, Assets<Mesh>>>,
    materials: Option<ResMut<'w, Assets<VehicleMaterial>>>,
    standard: Option<ResMut<'w, Assets<StandardMaterial>>>,
    spray: Option<ResMut<'w, Assets<SprayMaterial>>>,
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn sync_vehicles(
    mut commands: Commands,
    scene_in: Scene,
    stores: Stores,
    mut assets: ResMut<VehicleAssets>,
    mut drawn: ResMut<Drawn>,
    mut stats: ResMut<TrafficDrawStats>,
    cams: Query<(&Camera, &GlobalTransform, &Projection), With<FollowCamera>>,
    mut tfs: Query<&mut Transform>,
    mut vis: Query<&mut Visibility>,
    mut mesh3d: Query<&mut Mesh3d>,
    mut tags: Query<&mut MeshTag>,
    mut spots: Query<&mut SpotLight>,
) {
    let Scene {
        view,
        debug,
        time,
        quality,
        ground,
        demo,
        light,
        fx,
        look,
    } = scene_in;
    let Stores {
        meshes,
        materials,
        standard,
        spray: spray_materials,
    } = stores;
    // The moving vehicles, then the parked cars (18B).
    let hidden = debug.boxes || look.is_some_and(|l| *l == VehicleLook::None);
    let all: Vec<VehicleView> = if hidden {
        Vec::new()
    } else {
        let demo = super::demo_vehicles(&view, demo.map_or_else(Default::default, |d| *d));
        view.vehicles
            .iter()
            .chain(&view.parked)
            .chain(&demo)
            .copied()
            .collect()
    };
    let moving = if hidden { 0 } else { view.vehicles.len() };
    let list: &[VehicleView] = &all;
    // Gone: despawn.
    drawn.shown.retain(|id, s| {
        let keep = list.iter().any(|v| v.id == *id);
        if !keep && let Ok(mut c) = commands.get_entity(s.root) {
            c.despawn();
        }
        keep
    });
    let (Some(mut meshes), Some(mut materials), Some(mut standard)) = (meshes, materials, standard)
    else {
        return;
    };
    if list.is_empty() {
        *stats = TrafficDrawStats::default();
        for e in &drawn.spots {
            if let Ok(v) = vis.get_mut(*e) {
                show(v, false);
            }
        }
        return;
    }
    let mut spray_materials = spray_materials;
    ensure_assets(
        &mut assets,
        &mut meshes,
        &mut materials,
        &mut standard,
        spray_materials.as_deref_mut(),
    );
    let assets = &*assets;
    let eye_focal = eye_and_focal(&cams);
    let eye = eye_focal.map_or_else(|| Vec3::ZERO, |e| e.0);
    let focal = eye_focal.map_or(900.0, |e| e.1);
    let level = quality.map_or(Default::default(), |q| q.0.level);
    let budget: Budget = lod::budget(level);
    let region = view
        .position
        .map_or(PaletteRegion::default(), |(lat, lon, _)| {
            PaletteRegion::of(lat, lon)
        });
    // The scene's light for the lamps.
    let sky_light = view.sky.as_ref().map(|s| s.sky.light);
    let dark = sky_light.is_some_and(|l| l.lights_on);
    let (precip, visibility) = view.weather.as_ref().map_or((0.0, 30_000.0), |w| {
        let falling = if w.state.precipitating() {
            w.state.precip_mm_h
        } else {
            0.0
        };
        (falling, w.state.visibility_m())
    });
    let scene = LampScene {
        dark,
        precip_mm_h: precip,
        visibility_m: visibility,
    };
    if let Some(mut m) = assets.material.as_ref().and_then(|h| materials.get_mut(h)) {
        let want = glow_levels(dark);
        if m.extension.level != want {
            m.extension.level = want;
        }
    }
    let wet = view.weather.as_ref().map_or(0.0, |w| w.ground.wetness());
    let puddles = view.weather.as_ref().map_or(0.0, |w| w.ground.puddles());
    let spray_on = fx.as_ref().is_none_or(|f| f.spray);
    if let (Some(light), Some((_, h)), Some(sm)) = (
        light.as_ref(),
        assets.spray.as_ref(),
        spray_materials.as_mut(),
    ) && wet > 0.0
        && let Some(mut m) = sm.get_mut(h)
    {
        let colour = 0.6 * light.ambient_rgb * light.ambient
            + 0.2 * light.key_rgb * light.key_lux * light.towards.y.max(0.0) / std::f32::consts::PI;
        m.spray = SprayUniform {
            colour: colour.extend(0.09 + 0.08 * puddles),
            misc: Vec4::new(time.elapsed_secs() % 3600.0, 0.0, 0.0, 0.0),
        };
    }
    // Levels within the budget.
    let input: Vec<(u32, f32, Option<Lod>)> = list
        .iter()
        .map(|v| {
            (
                v.id,
                eye.distance(crate::to_vec3(v.pos)),
                drawn.shown.get(&v.id).map(|s| s.lod),
            )
        })
        .collect();
    let mut levels = lod::plan(&input[..moving], budget);
    levels.extend(lod::plan(&input[moving..], lod::parked_budget(level)));
    let t = time.elapsed_secs_f64();
    let dt = time.delta_secs();
    let mut st = TrafficDrawStats::default();
    // Candidates for the spot lights: (distance, root transform, front).
    let mut beams: Vec<(f32, Transform, Vec3)> = Vec::new();
    for (i, v) in list.iter().enumerate() {
        let model = VehicleModel::of(v.class, v.look);
        let Some(lod) = levels[i] else {
            st.culled += 1;
            if let Some(s) = drawn.shown.remove(&v.id)
                && let Ok(mut c) = commands.get_entity(s.root)
            {
                c.despawn();
            }
            continue;
        };
        match lod {
            _ if v.parked => st.parked += 1,
            Lod::Near => st.near += 1,
            Lod::Lod1 => st.lod1 += 1,
            Lod::Box => st.boxes += 1,
        }
        let dist = input[i].1;
        let parts = &assets.models[&model];
        let tf = root_transform(v, parts, ground.as_deref());
        let colour = paint(model, v.look, region);
        let variant = lamps::variant(v.look) << lamps::VARIANT_SHIFT;
        // A new vehicle (or an id that came back as another model).
        if drawn.shown.get(&v.id).is_some_and(|s| s.model != model)
            && let Some(old) = drawn.shown.remove(&v.id)
            && let Ok(mut c) = commands.get_entity(old.root)
        {
            c.despawn();
        }
        let s = drawn
            .shown
            .entry(v.id)
            .or_insert_with(|| spawn_vehicle(&mut commands, assets, v, model, lod, colour, tf));
        if let Ok(mut root) = tfs.get_mut(s.root) {
            *root = tf;
        }
        // The level: the body's mesh, the wheels and trailer with it.
        if s.lod != lod {
            if let Ok(mut m) = mesh3d.get_mut(s.body) {
                m.0 = lod_mesh(parts, lod);
            }
            s.lod = lod;
        }
        let near = lod == Lod::Near;
        for (e, ..) in &s.wheels {
            if let Ok(v) = vis.get_mut(*e) {
                show(v, near);
            }
        }
        if let Some((pivot, _, _)) = s.trailer
            && let Ok(v) = vis.get_mut(pivot)
        {
            show(v, near);
        }
        // A bus's doors: shown with the near model, sliding open at a stop.
        if !s.doors.is_empty() {
            let want = if v.doors { 1.0 } else { 0.0 };
            let step = dt / DOOR_S;
            s.door_open += (want - s.door_open).clamp(-step, step);
            st.doors_open += usize::from(v.doors);
            for (e, pivot) in &s.doors {
                if let Ok(d) = vis.get_mut(*e) {
                    show(d, near);
                }
                if near && let Ok(mut t) = tfs.get_mut(*e) {
                    *t = Transform::from_translation(*pivot + door_offset(*pivot, s.door_open));
                }
            }
        }
        let shadows = near && !v.parked && budget.shadows && dist <= lod::SHADOW_M;
        if shadows != s.shadows {
            let mut set = |e: Entity| {
                if let Ok(mut c) = commands.get_entity(e) {
                    if shadows {
                        c.remove::<NotShadowCaster>();
                    } else {
                        c.insert(NotShadowCaster);
                    }
                }
            };
            set(s.body);
            // A motorbike's wheels are half of its shadow (other vehicles'
            // stand in the body's).
            if model == VehicleModel::Motorbike {
                for (e, ..) in &s.wheels {
                    set(*e);
                }
            }
            if let Some((_, tb, _)) = s.trailer {
                set(tb);
            }
            s.shadows = shadows;
        }
        // Wheels turn, the trailer follows.
        s.travelled += v.speed.max(0.0) as f32 * dt;
        if near {
            for (e, pivot, r, _) in &s.wheels {
                if let Ok(mut w) = tfs.get_mut(*e) {
                    // Forward (−Z) rolls the top ahead: about −X.
                    *w = Transform::from_translation(*pivot)
                        .with_rotation(Quat::from_rotation_x(-lamps::wheel_turn(s.travelled, *r)));
                }
            }
        }
        if let Some((pivot, _, k)) = s.trailer {
            let king = tf.transform_point(k);
            lamps::push_trail(&mut s.trail, [king.x, king.z], 0.5, 64);
            let yaw = lamps::trailer_yaw(&s.trail, [king.x, king.z], TRAILER_AXLES_M, v.yaw());
            if let Ok(mut p) = tfs.get_mut(pivot) {
                *p = Transform::from_translation(k)
                    .with_rotation(Quat::from_rotation_y(yaw - v.yaw()));
            }
        }
        // The lamps.
        let in_tunnel = ground
            .as_ref()
            .and_then(|g| (g.0)(v.pos[0], v.pos[2]))
            .is_some_and(|h| h > v.pos[1] + 4.0);
        let l: LampState = lamps::lamps(&scene, v, in_tunnel, t);
        st.head += usize::from(l.head);
        st.brake += usize::from(l.brake);
        st.blinking += usize::from(v.indicator != super::Indicator::Off);
        let tag = lamps::tag(colour, &l) | variant;
        if tag != s.tag || colour != s.paint {
            let mut ents = vec![s.body];
            ents.extend(s.wheels.iter().map(|w| w.0));
            ents.extend(s.doors.iter().map(|d| d.0));
            if let Some((_, tb, _)) = s.trailer {
                ents.push(tb);
            }
            // Spawned this frame: the entities come after the commands, the
            // tag is set next frame.
            let mut all = true;
            for e in ents {
                if let Ok(mut m) = tags.get_mut(e) {
                    m.value = tag;
                } else {
                    all = false;
                }
            }
            if all {
                s.tag = tag;
                s.paint = colour;
            }
        }
        let lit = l.head && (dark || in_tunnel);
        if let Ok(c) = vis.get_mut(s.cones) {
            show(c, near && lit && budget.cones);
        }
        if near && lit {
            beams.push((dist, tf, parts.front));
        }
        // Far: the lamps as dots of a few pixels, the end facing us.
        let to_eye = (eye - tf.translation).normalize_or_zero();
        let ahead = tf.rotation * Vec3::NEG_Z;
        let facing = to_eye.dot(ahead);
        for (k, e) in s.dots.iter().enumerate() {
            let on = !near && l.head && if k == 0 { facing > -0.2 } else { facing < 0.2 };
            if let Ok(d) = vis.get_mut(*e) {
                show(d, on);
            }
            if on && let Ok(mut d) = tfs.get_mut(*e) {
                let at = if k == 0 { parts.front } else { parts.back };
                let r = (DOT_PX * dist / focal).max(0.3);
                *d = Transform::from_translation(at).with_scale(Vec3::splat(r));
            }
        }
        // Spray behind the rear wheels on a wet road.
        let class_k = match v.class {
            VehicleClass::Lorry | VehicleClass::Bus => 1.8,
            VehicleClass::Van | VehicleClass::Tractor => 1.3,
            VehicleClass::Motorbike => 0.7,
            VehicleClass::Car => 1.0,
        };
        let k = if spray_on && lod != Lod::Box {
            amount(wet, puddles, v.speed as f32)
        } else {
            0.0
        };
        for (p, at) in s.plumes.iter().zip(&parts.rear) {
            if let Ok(pv) = vis.get_mut(*p) {
                show(pv, k > 0.03);
            }
            if k > 0.03 {
                st.spray += 1;
                if let Ok(mut pt) = tfs.get_mut(*p) {
                    *pt = Transform::from_translation(*at)
                        .with_scale(Vec3::splat((0.4 + 0.6 * k) * class_k));
                }
            }
        }
    }
    // The nearest headlights light the road (no shadows).
    beams.sort_by(|a, b| a.0.total_cmp(&b.0));
    beams.truncate(budget.spot_lights);
    while drawn.spots.len() < beams.len() {
        let e = commands
            .spawn((
                SpotLight {
                    color: Color::srgb(1.0, 0.95, 0.85),
                    intensity: 45_000.0, // was 80 000: too bright on a wet road at dusk (first T7 video)
                    range: 45.0,
                    outer_angle: 0.55,
                    inner_angle: 0.3,
                    shadow_maps_enabled: false,
                    ..default()
                },
                Transform::default(),
                Visibility::Hidden,
            ))
            .id();
        drawn.spots.push(e);
    }
    for (i, e) in drawn.spots.iter().enumerate() {
        let on = i < beams.len();
        if let Ok(v) = vis.get_mut(*e) {
            show(v, on);
        }
        if on {
            let (_, tf, front) = beams[i];
            let at = tf.transform_point(front);
            let dir = tf.rotation * Vec3::new(0.0, -0.12, -1.0);
            if let Ok(mut t) = tfs.get_mut(*e) {
                *t = Transform::from_translation(at).looking_to(dir, Vec3::Y);
            }
            if let Ok(mut s) = spots.get_mut(*e)
                && s.range != 45.0
            {
                s.range = 45.0;
            }
        }
    }
    st.spots = beams.len();
    *stats = st;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::traffic::Indicator;

    fn app() -> App {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default()))
            .init_asset::<Mesh>()
            .init_asset::<StandardMaterial>()
            .init_asset::<VehicleMaterial>()
            .init_asset::<SprayMaterial>()
            .init_asset::<Image>()
            .insert_resource(RideView::new(ocw_world::Route::test_loop()))
            .init_resource::<TrafficDebug>()
            .init_resource::<VehicleAssets>()
            .init_resource::<Drawn>()
            .init_resource::<TrafficDrawStats>()
            .add_systems(PostUpdate, (sync_vehicles, dress).chain());
        app.insert_resource(TrafficDebug { boxes: false });
        app
    }

    /// The start compiles the vehicles' pipeline (`warmup::SPECIMENS`): the
    /// specimen has the vertex layout of every vehicle mesh.
    #[test]
    fn the_warm_up_specimen_has_the_vehicles_layout() {
        let layout = |m: &Mesh| {
            m.attributes()
                .map(|(a, _)| (a.id, a.format))
                .collect::<Vec<_>>()
        };
        let specimen = crate::warmup::SPECIMENS
            .iter()
            .find(|s| s.name == "vehicles")
            .map(crate::warmup::specimen_mesh)
            .unwrap();
        let body = box_mesh(Vec3::NEG_ONE, Vec3::ONE, VehicleModel::ALL[0]);
        assert_eq!(layout(&specimen), layout(&body));
    }

    fn vehicle(id: u32, class: VehicleClass, look: u32, z: f64) -> VehicleView {
        VehicleView {
            id,
            class,
            look,
            pos: [1.5, 0.0, z],
            heading: [0.0, -1.0],
            lateral: 1.5,
            lane: 0,
            speed: 14.0,
            braking: false,
            indicator: Indicator::Off,
            line: 0,
            doors: false,
            parked: false,
            stand: None,
            road: None,
        }
    }

    /// Regression (user, 2026-12-21: cars bump up and down on a road that
    /// looks flat): a driving car stands on the road drawn under it, not on
    /// the terrain mesh, whose facets lie anywhere below the road.
    #[test]
    fn a_driving_car_stands_on_the_road_not_on_the_terrain() {
        let mut app = app();
        app.insert_resource(crate::Ground(std::sync::Arc::new(|_, z: f64| {
            Some(-0.05 - 0.6 * (z / 5.0).floor().rem_euclid(2.0))
        })));
        let half = 1.0f32;
        let road = |slope: f32| super::super::RoadUnder {
            reach_m: 1.3,
            ahead: 1.3 * slope,
            behind: -1.3 * slope,
            half_m: half,
            right: 0.0,
            left: 0.0,
        };
        for slope in [0.0f32, 0.08] {
            let mut ys = Vec::new();
            for k in 0..40 {
                let z = -10.0 - f64::from(k) * 0.5;
                let mut v = vehicle(1, VehicleClass::Car, 0, z);
                // Driving towards -z, up the slope.
                v.pos[1] = f64::from(slope) * -z;
                v.road = Some(road(slope));
                app.world_mut().resource_mut::<RideView>().vehicles = vec![v];
                app.update();
                let root = app.world().resource::<Drawn>().shown[&1].root;
                let t = *app.world().get::<Transform>(root).expect("drawn");
                let up = t.rotation * Vec3::Z;
                assert!((up.y.abs() / up.z.abs() - slope).abs() < 2e-3, "{up:?}");
                ys.push(t.translation.y - v.pos[1] as f32);
            }
            let (lo, hi) = ys
                .iter()
                .fold((f32::MAX, f32::MIN), |(l, h), y| (l.min(*y), h.max(*y)));
            assert!(
                hi - lo < 1e-3,
                "the car bumps {} m on a slope of {slope}",
                hi - lo
            );
        }
    }

    #[test]
    fn one_instanced_group_per_model_and_level() {
        let mut app = app();
        // 40 cars, lorries and buses from 10 m to 1.2 km of the rider (no
        // camera: the local rider's place, here the route start).
        let classes = [
            VehicleClass::Car,
            VehicleClass::Lorry,
            VehicleClass::Bus,
            VehicleClass::Van,
            VehicleClass::Motorbike,
        ];
        let vs: Vec<VehicleView> = (0..40u32)
            .map(|i| {
                vehicle(
                    i,
                    classes[i as usize % 5],
                    i * 7919,
                    -10.0 - f64::from(i) * 30.0,
                )
            })
            .collect();
        let want: std::collections::BTreeSet<(VehicleModel, Lod)> = {
            let input: Vec<(u32, f32, Option<Lod>)> = vs
                .iter()
                .map(|v| (v.id, (v.pos[2].abs().hypot(1.5)) as f32, None))
                .collect();
            let lv = lod::plan(&input, lod::budget(Default::default()));
            vs.iter()
                .zip(lv)
                .filter_map(|(v, l)| Some((VehicleModel::of(v.class, v.look), l?)))
                .collect()
        };
        app.world_mut().resource_mut::<RideView>().vehicles = vs;
        app.update();
        app.update();
        // Every vehicle body of a model and level shares one mesh and the
        // one material: Bevy batches them into one instanced draw.
        let mut groups = std::collections::BTreeSet::new();
        let mut materials = std::collections::BTreeSet::new();
        let w = app.world_mut();
        let mut q = w.query::<(
            &VehicleBody,
            &Mesh3d,
            &MeshMaterial3d<VehicleMaterial>,
            &ChildOf,
        )>();
        let bodies: Vec<_> = q
            .iter(w)
            .map(|(b, m, mat, p)| (b.id, m.0.id(), mat.0.id(), p.parent()))
            .collect();
        for (_, mesh, mat, _) in &bodies {
            groups.insert(*mesh);
            materials.insert(*mat);
        }
        assert_eq!(materials.len(), 1);
        // The trailer bodies of the articulated lorries are one more group.
        let artics = usize::from(
            want.iter()
                .any(|(m, _)| *m == VehicleModel::ArticulatedLorry),
        );
        assert_eq!(groups.len(), want.len() + artics, "{want:?}");
        let stats = w.resource::<TrafficDrawStats>().clone();
        assert_eq!(stats.near + stats.lod1 + stats.boxes + stats.culled, 40);
        assert!(
            stats.near > 0 && stats.lod1 > 0 && stats.boxes > 0,
            "{stats:?}"
        );
        // The same seed gives the same colour in the tag.
        let mut tq = w.query::<(&VehicleBody, &MeshTag)>();
        for (b, t) in tq.iter(w) {
            let v = w.resource::<RideView>().vehicles[b.id as usize];
            let m = VehicleModel::of(v.class, v.look);
            assert_eq!(
                t.value & 0xFF_FFFF,
                paint(m, v.look, PaletteRegion::Central)
            );
        }
    }

    /// The regression test at the layer the rider saw (spec 11.4): the
    /// vehicle system in a headless app over a sloped road. The *drawn
    /// wheel meshes'* lowest points, in the world, lie on the road surface
    /// (within 2 cm), for every class, uphill, downhill and level, with the
    /// terrain mesh 0.3 m under the drawn road.
    #[test]
    fn vehicles_on_a_slope_have_all_wheels_on_the_road() {
        let lift = f64::from(crate::ROAD_SURFACE_LIFT_M);
        for (grade, heading) in [
            (0.10_f64, [0.0, -1.0]),
            (0.10, [0.0, 1.0]),
            (-0.10, [0.0, -1.0]),
            (0.0, [0.0, -1.0]),
        ] {
            let mut app = app();
            let road = move |_x: f64, z: f64| -grade * z;
            app.insert_resource(crate::Ground(std::sync::Arc::new(move |x, z| {
                Some(road(x, z) - 0.3)
            })));
            let classes = [
                VehicleClass::Car,
                VehicleClass::Van,
                VehicleClass::Bus,
                VehicleClass::Lorry,
                VehicleClass::Motorbike,
            ];
            let vs: Vec<VehicleView> = classes
                .iter()
                .enumerate()
                .map(|(i, c)| {
                    let mut v = vehicle(i as u32, *c, i as u32 * 31, -10.0 - 12.0 * i as f64);
                    v.pos[1] = road(0.0, v.pos[2]);
                    v.heading = heading;
                    v
                })
                .collect();
            app.world_mut().resource_mut::<RideView>().vehicles = vs.clone();
            app.update();
            app.update();
            let w = app.world_mut();
            let mut checked = 0;
            for v in &vs {
                let (root_e, wheels) = {
                    let s = &w.resource::<Drawn>().shown[&v.id];
                    (s.root, s.wheels.clone())
                };
                let root = *w.get::<Transform>(root_e).unwrap();
                for (e, _pivot, _r, on_trailer) in &wheels {
                    if *on_trailer {
                        continue;
                    }
                    let wheel = *w.get::<Transform>(*e).unwrap();
                    let handle = w.get::<Mesh3d>(*e).unwrap().0.clone();
                    let meshes = w.resource::<Assets<Mesh>>();
                    let mesh = meshes.get(&handle).unwrap();
                    let Some(bevy::mesh::VertexAttributeValues::Float32x3(pos)) =
                        mesh.attribute(Mesh::ATTRIBUTE_POSITION)
                    else {
                        panic!("wheel mesh without positions");
                    };
                    // The smallest gap between a vertex of the drawn wheel
                    // and the road surface straight under it.
                    let gap = pos
                        .iter()
                        .map(|p| {
                            let q = root.transform_point(wheel.transform_point(Vec3::from(*p)));
                            f64::from(q.y) - (road(f64::from(q.x), f64::from(q.z)) + lift)
                        })
                        .fold(f64::MAX, f64::min);
                    assert!(
                        gap > -0.02 && gap < 0.02,
                        "{:?} on {grade} {heading:?}: the wheel's lowest point is {gap:.3} m off the road",
                        v.class,
                    );
                    checked += 1;
                }
            }
            assert!(checked >= 14, "{checked} wheels");
        }
    }

    /// The wheels the simulation stands a parked car on are the model's.
    #[test]
    fn the_simulation_knows_the_models_wheels() {
        use ocw_sim::traffic::stand::Wheels;
        let mut app = app();
        app.world_mut().resource_mut::<RideView>().vehicles =
            vec![vehicle(1, VehicleClass::Car, 1, -10.0)];
        app.update();
        let assets = app.world().resource::<VehicleAssets>();
        let mut seen = std::collections::BTreeSet::new();
        for look in 0..64 {
            for class in [VehicleClass::Car, VehicleClass::Van] {
                let id = VehicleModel::of(class, look);
                let (p, w) = (&assets.models[&id], Wheels::of(class, look));
                let near = |a: f32, b: f64| (f64::from(a) - b).abs() < 0.01;
                assert!(near(0.5 * (p.axle_rear_z - p.axle_front_z), w.half_base));
                assert!(near(p.half_track, w.half_track), "{id:?}");
                let mid = 0.5 * (p.axle_rear_z + p.axle_front_z);
                assert!(near(mid - p.centre_z, w.back), "{id:?}");
                seen.insert(id);
            }
        }
        assert_eq!(seen.len(), 4);
    }

    /// The regression test at the layer the rider saw: parked cars from
    /// the simulation, drawn by the vehicle system beside a road *as it is
    /// meshed* (the carriageway, its verge, the terrain falling away):
    /// every drawn wheel's lowest point lies on what is drawn under it.
    /// Level on the road's height, as they were, they hung in the air.
    #[test]
    fn parked_cars_have_all_wheels_on_the_drawn_ground() {
        use crate::road_holes::tri_at;
        use ocw_sim::traffic::parked::ParkedCars;
        use ocw_world::graph::{EdgeId, Oneway, PROFILE_STEP_M, RoadGraph, VertexId};
        use ocw_world::package::{RoadStrip, Tile, TileKey};
        use ocw_world::traffic::{Country, EdgeRules, TrafficData};
        // A town street of 5.5 m climbing 6 %, the cars beside it on ground
        // that falls away 8 %.
        let road = |x: f64| 10.0 + 0.06 * x;
        let terrain =
            move |x: f64, z: f64| road(x) - 0.1 - 0.08 * ((z - 500.0).abs() - 5.0).max(0.0);
        let class = ocw_world::graph::RoadClass::Residential;
        let edge = ocw_world::graph::Edge {
            id: EdgeId(7),
            from: VertexId(0),
            to: VertexId(1),
            points: vec![[100.0, 500.0], [400.0, 500.0]],
            class,
            name: None,
            width_m: 5.5,
            bridge: false,
            tunnel: false,
            dead_end_m: None,
            boundary: false,
            oneway: Oneway::No,
            bike: Default::default(),
            osm_way: 1,
            profile: (0..=(300.0 / PROFILE_STEP_M) as usize)
                .map(|i| road(100.0 + i as f64 * PROFILE_STEP_M))
                .collect(),
        };
        let graph = RoadGraph {
            vertices: vec![[100.0, 500.0], [400.0, 500.0]],
            edges: vec![edge],
            boundary_vertices: Default::default(),
        };
        let ground = std::sync::Arc::new(ocw_world::ground::GroundMap::new(1000.0, 201));
        let heights = (0..201 * 201)
            .map(|i| terrain(f64::from(i % 201) * 5.0, f64::from(i / 201) * 5.0) as f32)
            .collect();
        ground.add_tile(
            &Tile {
                key: TileKey { x: 0, z: 0 },
                heights,
                roads: Vec::new(),
            },
            None,
            &[],
        );
        let rule = EdgeRules::implied(class, Country::Li, true);
        let data = TrafficData {
            country: Country::Li,
            edges: std::collections::BTreeMap::from([(EdgeId(7), rule)]),
            ..Default::default()
        };
        let net = ocw_world::RoadNetwork::new(graph)
            .with_traffic(Some(std::sync::Arc::new(data)), Country::Li)
            .with_ground(Some(ground.clone()));
        let cars = ParkedCars::new(std::sync::Arc::new(net))
            .unwrap()
            .near([250.0, 500.0], 200.0);
        assert!(cars.len() > 10, "{} cars", cars.len());
        // The road and its verge as the tiles mesh them.
        let strip = RoadStrip {
            class,
            width_m: 5.5,
            points: (0..=300)
                .map(|i| [100.0 + i as f32, road(100.0 + f64::from(i)) as f32, 500.0])
                .collect(),
            surface: ocw_world::RoadSurface::Asphalt,
            dress: ocw_world::road_dress::RoadDress::of_class(class, 5.5),
            lit: Default::default(),
            condition: ocw_world::road_condition::RoadCondition::UNKNOWN,
        };
        let style = ocw_world::road_dress::MarkingStyle::default();
        let height = |x: f32, z: f32| ground.height(f64::from(x), f64::from(z)).map(|h| h as f32);
        let mesh = crate::road_mesh::road_meshes(
            &[strip],
            &crate::road_mesh::RoadContext {
                colours: None,
                ground: &height,
                deck: &|_| false,
                style: &style,
                dead_ends: &[],
                clip: None,
                passages: None,
            },
        )
        .roads;
        let tris: Vec<[Vec3; 3]> = mesh
            .indices
            .chunks(3)
            .map(|t| [0, 1, 2].map(|i| Vec3::from(mesh.positions[t[i] as usize])))
            .collect();
        let under = |q: Vec3| {
            tris.iter()
                .filter_map(|t| tri_at(t, Vec2::new(q.x, q.z)).map(|h| h.0))
                .fold(height(q.x, q.z).unwrap(), f32::max)
        };
        let mut hung = 0;
        for stands in [true, false] {
            let mut app = app();
            let g = ground.clone();
            app.insert_resource(crate::Ground(std::sync::Arc::new(move |x, z| {
                g.height(x, z)
            })));
            let mut view = app.world_mut().resource_mut::<RideView>();
            view.parked = cars
                .iter()
                .map(|c| VehicleView {
                    id: c.id,
                    class: c.class,
                    look: c.look,
                    // As before: the road's height, no plane.
                    pos: if stands {
                        c.pos
                    } else {
                        [c.pos[0], road(c.pos[0]), c.pos[2]]
                    },
                    heading: c.heading,
                    lateral: c.lateral,
                    speed: 0.0,
                    parked: true,
                    stand: stands.then_some(c.stand),
                    ..vehicle(0, c.class, 0, 0.0)
                })
                .collect();
            app.update();
            app.update();
            let w = app.world_mut();
            let shown: Vec<_> = w
                .resource::<Drawn>()
                .shown
                .values()
                .map(|s| (s.root, s.wheels.clone()))
                .collect();
            assert!(shown.len() > 10);
            for (root, wheels) in shown {
                let root = *w.get::<Transform>(root).unwrap();
                assert_eq!(wheels.len(), 4);
                for (e, ..) in wheels {
                    let wheel = *w.get::<Transform>(e).unwrap();
                    let handle = w.get::<Mesh3d>(e).unwrap().0.clone();
                    let mesh = w.resource::<Assets<Mesh>>().get(&handle).unwrap();
                    let Some(bevy::mesh::VertexAttributeValues::Float32x3(pos)) =
                        mesh.attribute(Mesh::ATTRIBUTE_POSITION)
                    else {
                        panic!("wheel mesh without positions");
                    };
                    let gap = pos
                        .iter()
                        .map(|p| {
                            let q = root.transform_point(wheel.transform_point(Vec3::from(*p)));
                            q.y - under(q)
                        })
                        .fold(f32::MAX, f32::min);
                    if stands {
                        assert!(gap.abs() < 0.02, "a wheel {gap:.3} m off the ground");
                    } else {
                        hung += usize::from(gap > 0.05);
                    }
                }
            }
        }
        assert!(hung > 10, "the old pose hangs: {hung} wheels");
    }

    #[test]
    fn lamps_light_up_in_the_tag_and_vehicles_go() {
        let mut app = app();
        let mut v = vehicle(5, VehicleClass::Car, 42, -20.0);
        v.braking = true;
        v.indicator = Indicator::Right;
        app.world_mut().resource_mut::<RideView>().vehicles = vec![v];
        app.update();
        app.update();
        let w = app.world_mut();
        let tag = w
            .query::<(&VehicleBody, &MeshTag)>()
            .iter(w)
            .next()
            .unwrap()
            .1
            .value;
        assert!(tag & lamps::TAG_BRAKE != 0);
        assert!(tag & lamps::TAG_DRL != 0, "daylight: running lights");
        assert_eq!(w.resource::<TrafficDrawStats>().blinking, 1);
        // Gone from the view: despawned.
        w.resource_mut::<RideView>().vehicles.clear();
        app.update();
        let w = app.world_mut();
        assert_eq!(w.query::<&VehicleBody>().iter(w).count(), 0);
    }

    /// Low, the phones' and the headsets' levels take the small set: no
    /// patches, flakes or inside, sheets of at most 256 texels.
    #[test]
    fn the_materials_follow_the_quality_level() {
        use QualityLevel::{Headset, High, Low, Medium, Quest1, Vr};
        for l in [Low, Quest1, Headset] {
            assert_eq!(Dressed::at(l), Dressed::Simple, "{l:?}");
            assert_eq!(sheet_px(l), 256, "{l:?}");
            assert!(sheet::memory(sheet_px(l)) < 2 << 20);
        }
        for l in [Medium, High, Vr] {
            assert_eq!(Dressed::at(l), Dressed::Fine, "{l:?}");
        }
        assert!(sheet::memory(sheet_px(High)) < 32 << 20);
    }

    /// The first vehicle draws the sheets beside the ride: a plain texture
    /// until they are there, `traffic.look none` draws no vehicle.
    #[test]
    fn the_sheets_are_drawn_beside_the_ride() {
        let mut app = app();
        app.init_resource::<VehicleLook>();
        app.insert_resource(crate::quality::RenderQuality(
            crate::quality::QualityPreset::of(QualityLevel::Low),
        ));
        app.world_mut().resource_mut::<RideView>().vehicles =
            vec![vehicle(1, VehicleClass::Car, 1, -20.0)];
        app.update();
        let sheet_of = |app: &App| {
            let a = app.world().resource::<VehicleAssets>();
            let m = app.world().resource::<Assets<VehicleMaterial>>();
            let e = &m.get(a.material.as_ref().unwrap()).unwrap().extension;
            assert_eq!(e.dressed, Dressed::Simple);
            let i = app.world().resource::<Assets<Image>>();
            (a.sheet_px, i.get(e.sheet.as_ref().unwrap()).unwrap().size())
        };
        assert_eq!(sheet_of(&app), (0, UVec2::ONE));
        for _ in 0..600 {
            if sheet_of(&app).0 != 0 {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
            app.update();
        }
        assert_eq!(sheet_of(&app), (256, UVec2::splat(256)));
        let shown = |app: &mut App| app.world().resource::<Drawn>().shown.len();
        assert_eq!(shown(&mut app), 1);
        app.insert_resource(VehicleLook::None);
        app.update();
        assert_eq!(shown(&mut app), 0);
    }

    /// Far away a vehicle is a box in its own paint, a lorry's load in the
    /// colour it has near.
    #[test]
    fn the_far_boxes_keep_the_colours() {
        for id in VehicleModel::ALL {
            let m = box_mesh(Vec3::new(-1.0, 0.0, -4.0), Vec3::new(1.0, 3.0, 4.0), id);
            let Some(bevy::mesh::VertexAttributeValues::Float32x2(uv)) =
                m.attribute(Mesh::ATTRIBUTE_UV_0)
            else {
                panic!("no roles");
            };
            let has = |r: Role| {
                uv.iter()
                    .any(|u| super::super::skin::decode(u[0]).0 == r as u32)
            };
            assert!(has(Role::Paint), "{id:?}");
            let lorry = matches!(
                id,
                VehicleModel::RigidLorry | VehicleModel::ArticulatedLorry
            );
            assert_eq!(has(Role::Cargo), lorry, "{id:?}");
        }
    }

    /// The trailer follows its own middle axle.
    #[test]
    fn the_trailers_axles_are_where_it_is_steered_from() {
        let m = ocw_assets::shipped::model(VehicleModel::ArticulatedLorry.id());
        let t = m.node("trailer").unwrap();
        let king = m.world(t).translation.z;
        let mut axles: Vec<f32> = (0..m.nodes.len())
            .filter(|&i| i != t && m.is_below(i, t) && m.nodes[i].name.starts_with("wheel_"))
            .filter(|&i| !m.under_named(i, ocw_assets::model::is_far_level))
            .map(|i| (m.world(i).translation.z - king).abs())
            .collect();
        axles.sort_by(f32::total_cmp);
        let mid = axles[axles.len() / 2];
        assert!((mid - TRAILER_AXLES_M).abs() < 0.01, "{axles:?}");
    }

    #[test]
    fn every_model_has_its_parts() {
        let mut meshes = Assets::<Mesh>::default();
        let sheets = sheet::sheets();
        for m in VehicleModel::ALL {
            let model = ocw_assets::shipped::model(m.id());
            let p = model_parts(m, &model, &sheets, &mut meshes);
            let wheels = p.wheels.len();
            let want = match m {
                VehicleModel::Motorbike => 2,
                VehicleModel::ArticulatedLorry => 10,
                _ => 4,
            };
            assert!(wheels >= want, "{m:?}: {wheels} wheels");
            assert!(
                p.wheels.iter().all(|w| w.radius > 0.2 && w.radius < 1.2),
                "{m:?}"
            );
            assert_eq!(
                p.trailer.is_some(),
                m == VehicleModel::ArticulatedLorry,
                "{m:?}"
            );
            assert!(!p.rear.is_empty(), "{m:?}");
            // Headlamps at the front (−Z), lamps at the back.
            assert!(p.front.z < p.back.z, "{m:?}");
            for h in [&p.near, &p.lod1, &p.boxed] {
                let mesh = meshes.get(h).unwrap();
                assert!(mesh.count_vertices() > 0, "{m:?}");
                assert!(mesh.attribute(Mesh::ATTRIBUTE_UV_0).is_some());
            }
        }
    }
}
