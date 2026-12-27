//! Real plants near the camera (spec 4.6.2 *Real plants near the camera*,
//! realism plan stage G1): the tufts, dry stalks, ferns and shrubs of the
//! ground detail ([`crate::ground_detail`]) drawn from the models of
//! `artwork/3dmodels/flora/ground/` (tools/plantgen) within
//! [`crate::quality::QualityPreset::ground_plants_m`] of the camera.
//!
//! **Nothing is placed here.** Which bits lie where, how big and in which
//! colour stays the ground detail's; a bit only names the plant that stands
//! for it ([`plant_of`]), and the model is drawn at its place, in its size,
//! turn and colour, on its slope.
//!
//! **The change with the distance.** A chunk of ground detail is one mesh of
//! simple bits. Where the real plants are on, that mesh has its plants marked
//! ([`MARK`] in the colour's alpha) and is drawn in [`GroundPlantMaterial`]. When a camera comes near
//! ([`within`]), a second mesh with the chunk's real plants is built on the
//! task pool and put under it ([`RealPlants`]); only then the chunk's
//! [`MeshTag`] tells the shader to leave out the marked bits near the eye.
//! So a plant is never missing, however late the build. Between
//! `range - BAND_M` and `range` both draw complementary pixels of one ordered
//! dither ([`simple_share`]), by the distance to the eye of each view, so
//! nothing pops and nothing is built again while the camera moves.
//!
//! The preset's range is 0 on Low, in the browser and on headsets: there the
//! ground detail has its old meshes and material.
//!
//! **Texture coordinates.** uv.x is the height above the ground and uv.y is
//! 0 in every mesh drawn here, as in the trees' material (there uv.y means
//! bark). The picture coordinates of the models (`TEXCOORD_1`,
//! `ocw_assets::model::Primitive::uvs_b`) stay in the files: [`add_plant`]
//! leaves them out until there are pictures (stage TX18).

use std::sync::{Arc, OnceLock};

use bevy::asset::{AssetPath, embedded_asset, embedded_path};
use bevy::light::NotShadowCaster;
use bevy::mesh::MeshTag;
use bevy::pbr::{ExtendedMaterial, MaterialExtension, MaterialPlugin};
use bevy::platform::time::Instant;
use bevy::prelude::*;
use bevy::render::render_resource::AsBindGroup;
use bevy::shader::ShaderRef;
use bevy::tasks::{AsyncComputeTaskPool, Task, futures::check_ready};
use ocw_assets::model::Model;
use ocw_world::flora::FloraRegion;
use ocw_world::landuse::LandClass;

use crate::ground_detail::{Bit, BuildKey, Kind, LazyGround, Place, SeasonFx};
use crate::late::LateCommands;
use crate::package::MeshArrays;
use crate::world_globals::WithGlobals;

/// The simple bits change to the real plants over this much before the
/// range (m).
pub const BAND_M: f32 = 4.0;
/// The alpha of a simple bit's vertices that has a real plant (all others
/// have 1).
pub const MARK: f32 = 0.0;
/// No triangle of a simple or a real plant is longer than this (m): what
/// lies this far on the other level's side is not rasterised.
pub const REACH_M: f32 = 1.5;
/// Half a chunk's diagonal (m; 25 m chunks) with what a plant sticks out.
pub const CHUNK_REACH_M: f32 = 18.5;
/// A chunk's real plants are built this far before a camera can see the
/// first of them (m) …
pub const BUILD_MARGIN_M: f32 = 12.0;
/// … and dropped this far behind the last.
pub const DROP_MARGIN_M: f32 = 25.0;
/// Chunks being built at a time.
pub const MAX_TASKS: usize = 3;
/// The first real plants of a run draw over the simple bits for this long
/// (s) before those make room: their pipeline may still be compiling.
pub const FIRST_S: f32 = 1.0;
/// The steepest slope (rise over run) a plant's foot follows.
const MAX_SLOPE: f32 = 0.8;
/// The share of the tufts in a green, open meadow that carry flowers.
pub const FLOWER_SHARE: f32 = 0.07;
/// From this height the low shrubs of open land are heather (m).
pub const HEATH_BLACK_FOREST_M: f64 = 850.0;
pub const HEATH_ALPS_M: f64 = 1_300.0;

/// Lying snow leaves a real plant's foot free up to this height (m) and
/// covers it from the second one (the shader's constants).
pub const SNOW_FROM_M: f32 = 0.03;
pub const SNOW_FULL_M: f32 = 0.18;
/// Heather's flowers (linear; the `petal` slot of its files has the same)
/// and their share of a plant in full bloom.
pub const HEATHER_FLOWER: [f32; 3] = [0.319, 0.117, 0.223];
pub const HEATHER_FLOWER_SHARE: f32 = 0.35;

/// A plant with models of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GroundPlant {
    GrassTuft,
    DaisyTuft,
    DryStalks,
    Fern,
    Bilberry,
    Heather,
    SmallShrub,
}

impl GroundPlant {
    pub const ALL: [GroundPlant; 7] = [
        GroundPlant::GrassTuft,
        GroundPlant::DaisyTuft,
        GroundPlant::DryStalks,
        GroundPlant::Fern,
        GroundPlant::Bilberry,
        GroundPlant::Heather,
        GroundPlant::SmallShrub,
    ];

    /// Its files are `flora/ground/<stem>-a.glb`, `-b`, ….
    pub fn stem(self) -> &'static str {
        match self {
            GroundPlant::GrassTuft => "grass-tuft-meadow",
            GroundPlant::DaisyTuft => "grass-tuft-daisy",
            GroundPlant::DryStalks => "grass-stalks-dry",
            GroundPlant::Fern => "fern-fronds-lady",
            GroundPlant::Bilberry => "shrub-bilberry-low",
            GroundPlant::Heather => "shrub-heather-low",
            GroundPlant::SmallShrub => "shrub-thicket-low",
        }
    }

    /// The most variants a plant may have.
    const VARIANTS: u8 = 3;

    /// Its models in this build (none in the browser).
    pub fn models(self) -> &'static [Arc<Model>] {
        static ALL: OnceLock<Vec<Vec<Arc<Model>>>> = OnceLock::new();
        let all = ALL.get_or_init(|| {
            let lib = ocw_assets::library::library();
            GroundPlant::ALL
                .iter()
                .map(|p| {
                    (0..GroundPlant::VARIANTS)
                        .map_while(|i| {
                            let v = char::from(b'a' + i);
                            lib.get(&format!("flora/ground/{}-{v}", p.stem())).ok()
                        })
                        .collect()
                })
                .collect()
        });
        &all[self as usize]
    }
}

/// A chance (0 … 1) of the bit at `at`, its own for each `field`.
pub fn chance(at: Vec3, field: u64) -> f32 {
    ocw_world::trees::hash(
        (at.x * 100.0) as i64,
        (at.z * 100.0) as i64,
        0x70_6c61_6e74 + field, // "plant"
    )
}

/// How much the meadow flowers bloom (0 – 1) in the season's state: from
/// about mid-May to the end of August in the Rhine valley, later and
/// shorter higher up.
pub fn bloom(s: &ocw_sky::season::State) -> f32 {
    let up = ((s.gdd - 300.0) / 200.0).clamp(0.0, 1.0);
    let over = ((s.gdd - 1_700.0) / 300.0).clamp(0.0, 1.0);
    // (High up the summer ends before its warmth is used up.)
    let cold = (s.cdd / 150.0).clamp(0.0, 1.0);
    up * (1.0 - over) * (1.0 - cold)
}

/// How much heather blooms (0 – 1): from the end of the summer's warmth
/// (about 10 August) through September, a little shorter high up.
pub fn heather_bloom(s: &ocw_sky::season::State) -> f32 {
    let open = (s.cdd / 40.0).clamp(0.0, 1.0);
    let over = ((s.cdd - 350.0) / 200.0).clamp(0.0, 1.0);
    open * (1.0 - over)
}

/// The mean colour (linear) of a heather whose twigs are `green`.
pub fn heather_in_bloom(green: [f32; 3], bloom: f32) -> [f32; 3] {
    let k = HEATHER_FLOWER_SHARE * bloom;
    [0, 1, 2].map(|i| green[i] + (HEATHER_FLOWER[i] - green[i]) * k)
}

/// The colours of its twigs and of its flowering tips, back from its mean
/// colour.
fn heather_parts(mean: [f32; 3], bloom: f32) -> ([f32; 3], [f32; 3]) {
    let k = HEATHER_FLOWER_SHARE * bloom;
    let green = [0, 1, 2].map(|i| ((mean[i] - HEATHER_FLOWER[i] * k) / (1.0 - k)).max(0.0));
    let tips = [0, 1, 2].map(|i| green[i] + (HEATHER_FLOWER[i] - green[i]) * bloom);
    (green, tips)
}

/// Whether the low shrubs of a place are heather: open land high up.
pub fn is_heath(p: &Place) -> bool {
    let from_m = match p.region {
        FloraRegion::Tenerife => return false,
        FloraRegion::BlackForest => HEATH_BLACK_FOREST_M,
        _ => HEATH_ALPS_M,
    };
    p.class != LandClass::Forest && p.alt_m >= from_m
}

/// The real plant for a bit of `kind` at `p` in the season `s`; `h` its
/// chance. `None`: it has none.
pub fn plant_of(kind: Kind, p: &Place, s: &SeasonFx, h: f32) -> Option<GroundPlant> {
    let open = matches!(
        p.class,
        LandClass::Default
            | LandClass::Meadow
            | LandClass::Park
            | LandClass::Orchard
            | LandClass::Vineyard
    );
    Some(match kind {
        Kind::Tuft => {
            let flowers = open && p.region != FloraRegion::Tenerife;
            if flowers && h < FLOWER_SHARE * s.flower * (1.0 - s.dry) {
                GroundPlant::DaisyTuft
            } else {
                GroundPlant::GrassTuft
            }
        }
        Kind::Stalks => GroundPlant::DryStalks,
        Kind::Fern => GroundPlant::Fern,
        Kind::Shrub if p.region == FloraRegion::Tenerife => GroundPlant::SmallShrub,
        Kind::Shrub if p.class == LandClass::Forest => GroundPlant::Bilberry,
        Kind::Shrub if is_heath(p) => GroundPlant::Heather,
        Kind::Shrub => GroundPlant::SmallShrub,
        _ => return None,
    })
}

/// Adds the real plant of `b` to `m`, relative to `origin` (nothing if it
/// has none).
pub fn add_plant(m: &mut MeshArrays, b: &Bit, origin: Vec3) {
    let Some(models) = b.plant.map(GroundPlant::models).filter(|l| !l.is_empty()) else {
        return;
    };
    let pick = (chance(b.pos, 1) * models.len() as f32) as usize;
    let model = &models[pick.min(models.len() - 1)];
    let made_for = model
        .ocw()
        .and_then(|o| o.get("size_m")?.as_f64())
        .unwrap_or(1.0) as f32;
    let scale = b.size / made_for.max(0.01);
    let shade = model.shade_scale();
    let rot = Quat::from_rotation_y(-b.yaw);
    let at = b.pos - origin;
    // The ground's rise along x and z under it: every part stands as high
    // over the ground as in the model.
    let slope = Vec2::new(b.normal.x, b.normal.z) / -b.normal.y.max(0.3);
    let slope = slope.clamp_length_max(MAX_SLOPE);
    let (leaf, tips) = match b.plant {
        Some(GroundPlant::Heather) => {
            let (green, tips) = heather_parts(b.colour, b.bloom);
            (green, Some(tips))
        }
        _ => (b.colour, None),
    };
    for p in &model.nodes[0].primitives {
        let mat = &model.materials[p.material];
        let tint = match (mat.name.as_str(), tips) {
            ("leaf" | "leaf_core", _) => leaf,
            ("petal", Some(tips)) => tips,
            _ => [mat.color[0], mat.color[1], mat.color[2]],
        };
        let first = m.positions.len() as u32;
        for (i, q) in p.positions.iter().enumerate() {
            let q = rot * (Vec3::from(*q) * scale);
            let foot = slope.dot(Vec2::new(q.x, q.z));
            m.positions.push((at + q + Vec3::Y * foot).to_array());
            m.normals.push((rot * Vec3::from(p.normals[i])).to_array());
            m.uvs.push([q.y, 0.0]);
            let c = p
                .colors
                .get(i)
                .map_or([1.0; 4], |c| ocw_assets::model::shaded(*c, shade));
            m.colors
                .push([0, 1, 2].map(|k| (tint[k] * c[k]).min(1.0)).into_rgba());
        }
        m.indices.extend(p.indices.iter().map(|i| first + i));
    }
}

/// `[r, g, b]` with a full alpha.
trait IntoRgba {
    fn into_rgba(self) -> [f32; 4];
}

impl IntoRgba for [f32; 3] {
    fn into_rgba(self) -> [f32; 4] {
        [self[0], self[1], self[2], 1.0]
    }
}

/// The mesh of the real plants of `bits` relative to `origin`.
pub fn real_mesh(bits: &[Bit], origin: Vec3) -> MeshArrays {
    let mut m = MeshArrays::default();
    for b in bits {
        add_plant(&mut m, b, origin);
    }
    m.shrink_to_fit();
    m
}

// --- The material -------------------------------------------------------------

/// The ground detail's material where its plants are real near the camera.
pub type GroundPlantMaterial = ExtendedMaterial<StandardMaterial, WithGlobals<GroundPlantFade>>;

/// `ground_plants.wesl`'s uniform.
#[derive(Asset, AsBindGroup, Reflect, Debug, Clone, PartialEq)]
pub struct GroundPlantFade {
    /// As [`crate::see_through::SeeThroughFade::shape`].
    #[uniform(100)]
    pub shape: Vec4,
    /// x: 0 the simple bits, 1 the real plants; y the range, z
    /// [`BAND_M`], w [`REACH_M`].
    #[uniform(100)]
    pub level: Vec4,
    /// x [`crate::ground_detail::WET_DARKEN`], y
    /// [`crate::ground_detail::WET_ROUGHNESS`], z the reflectance then
    /// ([`crate::sheen::GROUND_DETAIL`]).
    #[uniform(100)]
    pub wet: Vec4,
    /// The mountains' shadow (`terrain_shadow`).
    #[texture(121)]
    #[sampler(122)]
    pub terrain_shadow_map: Option<Handle<Image>>,
}

crate::terrain_shadowed!(GroundPlantFade);

impl GroundPlantFade {
    fn new(real: bool) -> Self {
        Self {
            shape: crate::see_through::SeeThroughFade::default().shape,
            level: Vec4::new(f32::from(u8::from(real)), 0.0, BAND_M, REACH_M),
            wet: Vec4::new(
                crate::ground_detail::WET_DARKEN,
                crate::ground_detail::WET_ROUGHNESS,
                crate::sheen::GROUND_DETAIL.wet_reflectance,
                0.0,
            ),
            terrain_shadow_map: None,
        }
    }
}

fn shader() -> ShaderRef {
    ShaderRef::Path(
        AssetPath::from_path_buf(embedded_path!("ground_plants.wesl")).with_source("embedded"),
    )
}

impl MaterialExtension for GroundPlantFade {
    fn vertex_shader() -> ShaderRef {
        shader()
    }

    fn fragment_shader() -> ShaderRef {
        shader()
    }
}

/// How much of a plant at the distance `d` from the eye its simple bit
/// draws, for the real ones' `range` (`ground_plants.wesl`): 0 the real
/// plant alone, 1 the simple bit alone.
pub fn simple_share(d: f32, range: f32) -> f32 {
    ((d - (range - BAND_M)) / BAND_M).clamp(0.0, 1.0)
}

/// The materials of the simple bits and of the real plants. There only if
/// this build has the models.
#[derive(Resource)]
pub struct GroundPlantMaterials {
    pub simple: Handle<GroundPlantMaterial>,
    pub real: Handle<GroundPlantMaterial>,
}

fn setup(mut commands: Commands, mut materials: ResMut<Assets<GroundPlantMaterial>>) {
    if GroundPlant::ALL.iter().any(|p| p.models().is_empty()) {
        return;
    }
    let base = crate::sheen::GROUND_DETAIL.material();
    let simple = materials.add(ExtendedMaterial {
        base: base.clone(),
        extension: GroundPlantFade::new(false).into(),
    });
    let real = materials.add(ExtendedMaterial {
        // Leaves are single sheets seen from both sides, lit by their one
        // normal (it leans up), like the simple blades.
        base: StandardMaterial {
            cull_mode: None,
            double_sided: false,
            ..base
        },
        extension: GroundPlantFade::new(true).into(),
    });
    commands.insert_resource(GroundPlantMaterials { simple, real });
}

// --- Drawing ------------------------------------------------------------------

/// The real plants near the camera: `ground_plants on|off|auto` and what
/// is drawn.
#[derive(Resource, Debug, Default)]
pub struct GroundPlants {
    /// The console's word (`None`: the quality preset's).
    pub forced: Option<bool>,
    /// Chunks with real plants and their triangles.
    pub chunks: usize,
    pub triangles: usize,
    /// When the run's first real plants came ([`FIRST_S`]).
    first: Option<Instant>,
}

impl GroundPlants {
    /// How far the real plants are drawn (m; 0: not).
    pub fn range(&self, preset: &crate::quality::QualityPreset) -> f32 {
        let wasm = cfg!(target_arch = "wasm32");
        match self.forced {
            Some(false) => 0.0,
            Some(true) if !wasm => {
                crate::quality::QualityPreset::of(crate::quality::QualityLevel::High)
                    .ground_plants_m
                    .max(preset.ground_plants_m)
            }
            _ => crate::quality::ground_plants_on(preset, wasm),
        }
    }
}

/// Whether a camera `d` m from a chunk's middle can see real plants of it.
pub fn within(d: f32, range: f32) -> bool {
    range > 0.0 && d <= range + CHUNK_REACH_M
}

/// The real plants of a chunk, on the chunk.
#[derive(Component, Debug)]
pub struct RealPlants {
    /// Their mesh's entity (a child; `None`: the chunk has no plants).
    pub child: Option<Entity>,
    /// What the chunk was built for when they were made.
    pub key: BuildKey,
    pub triangles: usize,
}

/// A chunk's real plants being built.
#[derive(Component)]
pub struct RealPlantsBuild(Task<MeshArrays>, BuildKey);

type InPlantMaterial = With<MeshMaterial3d<GroundPlantMaterial>>;

/// Builds the real plants of the chunks near a camera (nearest first, at
/// most [`MAX_TASKS`] at a time), drops them far behind it or when the chunk
/// was built again, and lets the simple bits make room once they are there.
#[allow(clippy::type_complexity, clippy::too_many_arguments)] // a Bevy system
pub(crate) fn ground_plants(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    handles: Option<Res<GroundPlantMaterials>>,
    materials: Option<ResMut<Assets<GroundPlantMaterial>>>,
    mut state: ResMut<GroundPlants>,
    quality: Option<Res<crate::quality::RenderQuality>>,
    world: Option<Res<crate::package::PackageWorld>>,
    cameras: Query<(&Camera, &GlobalTransform), With<Camera3d>>,
    hold: Option<Res<crate::late::HoldResults>>,
    mut budget: Option<ResMut<crate::stream_budget::FrameBudget>>,
    mut chunks: Query<
        (
            Entity,
            &GlobalTransform,
            &LazyGround,
            Has<MeshMaterial3d<GroundPlantMaterial>>,
            Option<&RealPlants>,
            Option<&mut RealPlantsBuild>,
            Option<&MeshTag>,
        ),
        Or<(InPlantMaterial, With<RealPlants>, With<RealPlantsBuild>)>,
    >,
) {
    let (Some(handles), Some(mut materials)) = (handles, materials) else {
        return;
    };
    let range = state.range(&quality.map(|q| q.0).unwrap_or_default());
    if range > 0.0 {
        for h in [&handles.simple, &handles.real] {
            if materials
                .get(h)
                .is_some_and(|m| m.extension.0.level.y != range)
                && let Some(mut m) = materials.get_mut(h)
            {
                m.extension.0.level.y = range;
            }
        }
    }
    let eyes = crate::tile_swap::eyes(&cameras);
    let settled = state
        .first
        .is_some_and(|t| t.elapsed().as_secs_f32() >= FIRST_S);
    let (mut busy, mut drawn, mut triangles) = (0, 0, 0);
    let mut todo: Vec<(f32, Entity)> = Vec::new();
    for (e, g, lazy, in_material, real, build, tag) in &mut chunks {
        let d = crate::tile_swap::nearest(&eyes, g.translation());
        let key = lazy.built.filter(|k| k.plants && in_material);
        let far = d > range + CHUNK_REACH_M + DROP_MARGIN_M || range <= 0.0;
        if let Some(real) = real {
            if far || key != Some(real.key) {
                if let Some(child) = real.child {
                    commands.entity(child).try_despawn();
                }
                commands
                    .entity(e)
                    .try_remove::<(RealPlants, MeshTag, RealPlantsBuild)>();
            } else {
                drawn += usize::from(real.child.is_some());
                triangles += real.triangles;
                if settled && real.child.is_some() && tag.is_none() {
                    commands.entity(e).try_insert(MeshTag::new(1));
                }
            }
            continue;
        }
        if let Some(mut build) = build {
            if far || key != Some(build.1) {
                commands.entity(e).try_remove::<RealPlantsBuild>();
                continue;
            }
            let kind = crate::stream_budget::StreamKind::GroundDetail;
            if hold.is_some()
                || !build.0.is_finished()
                || !budget.as_deref_mut().is_none_or(|b| b.allows(kind, false))
            {
                busy += 1;
                continue;
            }
            let Some(mesh) = check_ready(&mut build.0) else {
                busy += 1;
                continue;
            };
            let started = Instant::now();
            let key = build.1;
            let n = mesh.indices.len() / 3;
            let part = (n > 0).then(|| {
                (
                    Mesh3d(crate::mesh_kind::add(
                        &mut meshes,
                        mesh.mesh(),
                        "ground plants",
                    )),
                    MeshMaterial3d(handles.real.clone()),
                    Transform::IDENTITY,
                    Visibility::default(),
                    NotShadowCaster,
                    Name::new("ground plants"),
                )
            });
            if n > 0 && state.first.is_none() {
                state.first = Some(started);
            }
            commands.entity(e).late("ground plants", move |mut ew| {
                let e = ew.id();
                let child = ew.world_scope(|w| part.map(|p| w.spawn((p, ChildOf(e))).id()));
                ew.remove::<RealPlantsBuild>();
                ew.insert(RealPlants {
                    child,
                    key,
                    triangles: n,
                });
                // The simple bits make room in the very frame the real
                // plants are first drawn.
                if settled && child.is_some() {
                    ew.insert(MeshTag::new(1));
                }
            });
            if let Some(b) = budget.as_deref_mut() {
                b.spent(kind, started.elapsed().as_secs_f32() * 1000.0, false);
            }
            continue;
        }
        if key.is_some() && d <= range + CHUNK_REACH_M + BUILD_MARGIN_M {
            todo.push((d, e));
        }
    }
    if state.chunks != drawn || state.triangles != triangles {
        state.chunks = drawn;
        state.triangles = triangles;
    }
    todo.sort_by(|a, b| a.0.total_cmp(&b.0));
    for (_, e) in todo.into_iter().take(MAX_TASKS.saturating_sub(busy)) {
        let Ok((_, _, lazy, ..)) = chunks.get(e) else {
            continue;
        };
        let (Some(key), Some(pkg)) = (lazy.built, lazy.src.package(world.as_deref())) else {
            continue;
        };
        let (src, chunk) = (lazy.src.clone(), lazy.chunk.clone());
        let task = AsyncComputeTaskPool::get().spawn(async move {
            real_mesh(
                &src.bits(&pkg, &chunk, &key.params()),
                Vec3::from(chunk.centre),
            )
        });
        commands
            .entity(e)
            .late_insert("ground plants", RealPlantsBuild(task, key));
    }
}

/// The material, the resources and the console command (added by the
/// package plugin, which runs [`ground_plants`]).
pub fn register(app: &mut App) {
    use crate::console::{ConsoleAppExt, ConsoleCommand, Permission};
    app.init_resource::<GroundPlants>();
    if app.is_plugin_added::<bevy::pbr::PbrPlugin>() {
        embedded_asset!(app, "ground_plants.wesl");
        app.add_plugins(MaterialPlugin::<GroundPlantMaterial>::default())
            .add_systems(Startup, setup);
    }
    app.console_command(ConsoleCommand::new(
        Permission::User,
        clap::Command::new("ground_plants")
            .about("Real grass, ferns and low shrubs beside the road near the camera (spec 4.6.2): on, off or auto (the quality preset's: High and Medium on the desktop); without an argument: how far, the chunks and triangles")
            .arg(clap::Arg::new("state").value_parser(["on", "off", "auto"])),
        |world, m| {
            let preset = world
                .get_resource::<crate::quality::RenderQuality>()
                .map(|q| q.0)
                .unwrap_or_default();
            let models = world.contains_resource::<GroundPlantMaterials>();
            let mut s = world.get_resource_or_insert_with(GroundPlants::default);
            if let Some(v) = m.get_one::<String>("state") {
                s.forced = match v.as_str() {
                    "on" => Some(true),
                    "off" => Some(false),
                    _ => None,
                };
            }
            let range = s.range(&preset);
            Ok(if range > 0.0 && models {
                format!(
                    "ground plants up to {range:.0} m: {} chunks, {} triangles",
                    s.chunks, s.triangles
                )
            } else {
                "ground plants off".to_owned()
            })
        },
    ));
}

#[cfg(test)]
mod tests;
