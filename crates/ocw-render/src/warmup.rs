//! The pipeline warm-up under the start cover (spec 14 Phase 10, 10G
//! *Pipelines under the cover*).
//!
//! Bevy compiles a render pipeline the first time something with that
//! material, vertex layout and view is drawn. WebGL 2 compiles on the
//! page's thread: the user's Firefox log of 2026-12-14 (an older Linux
//! laptop, the Black Forest north grid) shows about 30 pipelines compiled
//! during the ride at 1 – 1.8 s each – frozen frames, and the tile
//! streaming stalled meanwhile. Most were the start's own pipelines (the
//! cover went after its 8 s while they still came); the rest came with
//! the first house, the first lake and the far plants of a later tile,
//! minutes into the ride.
//!
//! While [`PipelineWarmup::wanted`] (the app: a ride's start cover is
//! on), a few small *specimens* stand just in front of the
//! [`FollowCamera`] – one for each material and vertex layout the world
//! draws later, [`SPECIMENS`] – so their pipelines compile under the
//! cover, with the ride's own view (MSAA, fog, shadows, tonemapping). The
//! warm-up is done ([`PipelineWarmup::done`]) once the scene is ready
//! ([`PipelineWarmup::scene_ready`]), the specimens were drawn
//! [`MIN_FRAMES`] frames and no pipeline waited for [`CLEAR_FRAMES`]
//! frames in a row, at the latest [`MAX_S`] after it began; then the
//! specimens go. On WebGL 2 a pipeline whose shader and shader defs were
//! compiled before costs nearly nothing (the GL program is cached), so
//! the specimens need only the right material and the right *set* of
//! vertex attributes.

use bevy::prelude::*;

use crate::building_material::HouseMaterial;
use crate::camera::FollowCamera;
use crate::gear::GearMaterial;
use crate::ground::TerrainMaterial;
use crate::ground_plants::GroundPlantMaterials;
use crate::package::{MeshArrays, PackageMaterials};
use crate::road_material::{RoadMaterial, RoadMaterials};
use crate::traffic::models::VehicleMaterial;

/// The specimens are drawn at least this many frames after the scene is
/// ready (a new mesh's pipeline is queued a frame or two after it shows).
pub const MIN_FRAMES: u32 = 8;
/// … and then the warm-up waits for this many frames in a row with no
/// pipeline waiting.
pub const CLEAR_FRAMES: u32 = 3;
/// The warm-up gives up this long after it began (s): a pipeline that
/// never compiles must not keep the cover on.
pub const MAX_S: f32 = 120.0;
/// How far in front of the camera the specimens stand (m) and their size.
const AHEAD_M: f32 = 3.0;
const SIZE_M: f32 = 0.25;

/// The material a specimen is drawn with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum SpecimenMaterial {
    /// The shared house material ([`HouseMaterial`], `building.wesl`).
    House,
    /// The water ([`PackageMaterials::water`], `water.wesl`, blended).
    Water,
    /// The far view's and far plants' material (`far.wesl`, double-sided).
    Far,
    /// The tiles' vertex-coloured standard material (bridges, the props
    /// without a material of their own).
    VertexColoured,
    /// Galleries, portals and wing walls ([`crate::tunnel_material`]).
    Tunnel,
    /// Rain, snow and hail (`precipitation.wesl`).
    Precipitation,
    /// The spray behind the wheels on a wet road (`spray.wesl`).
    Spray,
    /// The trees that need no test per pixel (`see_through.wesl` with
    /// `TREE_SOLID`, [`crate::tree_path`]) …
    TreeSolid,
    /// … and those that do.
    TreeTested,
    /// The road strips (`road.wesl`) and the overlays on them (blended).
    Road,
    RoadOverlay,
    /// The tiles' terrain (`ground.wesl`).
    Ground,
    /// The riders and bikes (`gear.wesl`): plain parts, paint (a clear
    /// coat), brushed metal and lenses (blended).
    Gear,
    GearPaint,
    GearMetal,
    GearLens,
    /// The grass and stones beside the road where real plants are drawn near
    /// the camera (`ground_plants.wesl`): the simple bits …
    GroundBits,
    /// … and the real plants.
    GroundPlants,
    /// The road vehicles (`vehicle.wesl`).
    Vehicle,
}

impl SpecimenMaterial {
    /// The gear shader's variants by their base material.
    fn gear(self) -> Option<GearMaterial> {
        let base = StandardMaterial::default();
        let base = match self {
            Self::Gear => base,
            Self::GearPaint => StandardMaterial {
                clearcoat: 1.0,
                ..base
            },
            Self::GearMetal => StandardMaterial {
                anisotropy_strength: 0.5,
                ..base
            },
            Self::GearLens => StandardMaterial {
                alpha_mode: AlphaMode::Blend,
                ..base
            },
            _ => return None,
        };
        Some(GearMaterial {
            base,
            extension: crate::gear::GearExtension::plain(),
        })
    }
}

/// A vertex attribute of a specimen's mesh ([`MeshArrays`]' arrays).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Attr {
    Normal,
    /// Vertex colours (as the houses have them: codes in the alpha, 32-bit
    /// floats).
    Color,
    /// Vertex colours within 0 – 1 (as the bridges have them), packed in 16
    /// bits: another vertex layout, so another pipeline.
    PackedColor,
    Uv0,
    /// Second coordinates that are whole codes (houses, streets), packed in
    /// 16 bits.
    Uv1,
    /// Second coordinates that are not (the ground's offsets to the far
    /// level, the verges' and walls' depths): 32-bit floats.
    Uv1Exact,
}

/// One specimen: a material and the attributes of its mesh (positions
/// always).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Specimen {
    pub name: &'static str,
    pub material: SpecimenMaterial,
    pub attrs: &'static [Attr],
    /// Drawn with a visibility range that fades (a shader variant of its
    /// own).
    pub ranged: bool,
    /// Only the desktop draws it (the plants' feet, the close plants).
    pub desktop: bool,
}

impl Specimen {
    const fn new(name: &'static str, material: SpecimenMaterial, attrs: &'static [Attr]) -> Self {
        Self {
            name,
            material,
            attrs,
            ranged: false,
            desktop: false,
        }
    }

    /// A tree's, or one with a range.
    const fn tree(
        name: &'static str,
        material: SpecimenMaterial,
        attrs: &'static [Attr],
        ranged: bool,
        desktop: bool,
    ) -> Self {
        Self {
            name,
            material,
            attrs,
            ranged,
            desktop,
        }
    }

    /// Whether this build draws it.
    fn here(&self) -> bool {
        !self.desktop || !cfg!(target_arch = "wasm32")
    }

    fn is_tree(&self) -> bool {
        matches!(
            self.material,
            SpecimenMaterial::TreeSolid | SpecimenMaterial::TreeTested
        )
    }
}

use Attr::{Color, Normal, PackedColor, Uv0, Uv1, Uv1Exact};

/// What the world draws that the start may not have shown yet, measured
/// in headless Chromium on WebGL 2 (Black Forest north grid, 4 minutes
/// at Low and High, 2026-12-15): the houses, the water and the far plants
/// with their second coordinates came minutes into the ride; the
/// vertex-coloured layouts and the weather's particles are drawn by props
/// and weathers a start may lack.
pub const SPECIMENS: &[Specimen] = &[
    Specimen::new(
        "houses",
        SpecimenMaterial::House,
        &[Normal, Color, Uv0, Uv1],
    ),
    Specimen::new(
        "bridges",
        SpecimenMaterial::House,
        &[Normal, PackedColor, Uv0, Uv1],
    ),
    // With a range that fades: fences, gates and guard rails.
    Specimen::tree(
        "obstacles",
        SpecimenMaterial::House,
        &[Normal, PackedColor, Uv0, Uv1],
        true,
        false,
    ),
    Specimen::new("water", SpecimenMaterial::Water, &[Normal, Color, Uv0]),
    Specimen::new("far view", SpecimenMaterial::Far, &[Normal, Color, Uv0]),
    Specimen::new(
        "far plants",
        SpecimenMaterial::Far,
        &[Normal, Color, Uv0, Uv1],
    ),
    Specimen::new(
        "coloured",
        SpecimenMaterial::VertexColoured,
        &[Normal, Color],
    ),
    Specimen::new(
        "coloured, mapped",
        SpecimenMaterial::VertexColoured,
        &[Normal, Color, Uv0],
    ),
    Specimen::new(
        "coloured, coded",
        SpecimenMaterial::VertexColoured,
        &[Normal, Color, Uv0, Uv1],
    ),
    Specimen::new("plain", SpecimenMaterial::VertexColoured, &[Normal]),
    Specimen::new(
        "plain, mapped",
        SpecimenMaterial::VertexColoured,
        &[Normal, Uv0],
    ),
    Specimen::new(
        "plain, coded",
        SpecimenMaterial::VertexColoured,
        &[Normal, Uv0, Uv1],
    ),
    Specimen::new(
        "galleries",
        SpecimenMaterial::Tunnel,
        &[Normal, PackedColor, Uv0],
    ),
    Specimen::new(
        "precipitation",
        SpecimenMaterial::Precipitation,
        &[Uv0, Uv1],
    ),
    Specimen::new("spray", SpecimenMaterial::Spray, &[Uv0]),
    // The trees' two pipelines: a tree comes to the tested one when the
    // camera is near it, a bare crown only in winter.
    Specimen::tree(
        "trees, solid",
        SpecimenMaterial::TreeSolid,
        &[Normal, Color, Uv0],
        true,
        false,
    ),
    Specimen::tree(
        "near trees, solid",
        SpecimenMaterial::TreeSolid,
        &[Normal, Color, Uv0, Uv1],
        true,
        true,
    ),
    Specimen::tree(
        "close trees, solid",
        SpecimenMaterial::TreeSolid,
        &[Normal, Color, Uv0, Uv1],
        false,
        true,
    ),
    Specimen::tree(
        "trees, tested",
        SpecimenMaterial::TreeTested,
        &[Normal, Color, Uv0],
        true,
        false,
    ),
    Specimen::tree(
        "near trees, tested",
        SpecimenMaterial::TreeTested,
        &[Normal, Color, Uv0, Uv1],
        true,
        true,
    ),
    Specimen::tree(
        "close trees, tested",
        SpecimenMaterial::TreeTested,
        &[Normal, Color, Uv0, Uv1],
        false,
        true,
    ),
    // The ride's own first pipelines: the first tiles and the riders bring
    // them anyway, but only after the world is there. A Quest 3 compiled
    // them for 32 s then, while its GPU had nothing to do for the 16 s the
    // tiles took to come (2026-12-26). (The near plants': the trees above.)
    Specimen::new(
        "roads",
        SpecimenMaterial::Road,
        &[Normal, PackedColor, Uv0, Uv1],
    ),
    // (With a verge or a wall beside them.)
    Specimen::new(
        "roads with verges",
        SpecimenMaterial::Road,
        &[Normal, PackedColor, Uv0, Uv1Exact],
    ),
    Specimen::new(
        "road overlays",
        SpecimenMaterial::RoadOverlay,
        &[Normal, PackedColor, Uv0, Uv1],
    ),
    // (The land use's colour map colours the ground: no vertex colours.)
    Specimen::new(
        "terrain",
        SpecimenMaterial::Ground,
        &[Normal, Uv0, Uv1Exact],
    ),
    Specimen::new("gear", SpecimenMaterial::Gear, &[Normal, Uv0, Uv1]),
    Specimen::new(
        "gear, coloured",
        SpecimenMaterial::Gear,
        &[Normal, Color, Uv0, Uv1],
    ),
    Specimen::new(
        "gear, paint",
        SpecimenMaterial::GearPaint,
        &[Normal, Uv0, Uv1],
    ),
    Specimen::new(
        "gear, metal",
        SpecimenMaterial::GearMetal,
        &[Normal, Uv0, Uv1],
    ),
    Specimen::new(
        "gear, lens",
        SpecimenMaterial::GearLens,
        &[Normal, Uv0, Uv1],
    ),
    // Only the desktop draws real ground plants and road traffic: a first
    // meadow, a first car.
    Specimen::tree(
        "ground plants, simple",
        SpecimenMaterial::GroundBits,
        &[Normal, PackedColor, Uv0],
        true,
        true,
    ),
    Specimen::tree(
        "ground plants",
        SpecimenMaterial::GroundPlants,
        &[Normal, PackedColor, Uv0],
        false,
        true,
    ),
    Specimen::tree(
        "vehicles",
        SpecimenMaterial::Vehicle,
        &[Normal, Color, Uv0, Uv1],
        false,
        true,
    ),
];

/// The warm-up's state; the app sets [`Self::wanted`] and
/// [`Self::scene_ready`] (`ocw_ui::start_cover`).
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct PipelineWarmup {
    /// Warm up now (a ride's start cover is on).
    pub wanted: bool,
    /// The ride's scene is there (the rider joined, the world loaded).
    pub scene_ready: bool,
    /// The specimens stand (indices into [`SPECIMENS`]).
    pub shown: Vec<usize>,
    /// Since the warm-up began (s).
    pub elapsed_s: f32,
    /// Frames drawn since the scene was ready, and frames in a row with
    /// nothing to compile.
    pub frames: u32,
    pub clear: u32,
    /// Pipelines waiting in the last frame.
    pub pending: usize,
    /// Pipelines compiled when the warm-up began and when it ended.
    pub compiled_at_start: Option<u64>,
    pub compiled_at_end: Option<u64>,
    /// Done: the specimens are gone, the cover may go.
    pub done: bool,
    /// It gave up after [`MAX_S`].
    pub gave_up: bool,
}

impl PipelineWarmup {
    /// The cover waits for the warm-up.
    pub fn holds(&self) -> bool {
        self.wanted && !self.done
    }

    /// One frame of `dt_s` with `pending` pipelines waiting (the pure
    /// rule). Returns `true` the frame it is done.
    pub fn step(&mut self, dt_s: f32, pending: usize) -> bool {
        if self.done || !self.wanted {
            return false;
        }
        self.elapsed_s += dt_s;
        self.pending = pending;
        // (No camera, no specimens: nothing to warm up but the scene's own.)
        if self.scene_ready {
            self.frames += 1;
            self.clear = if pending == 0 { self.clear + 1 } else { 0 };
        } else {
            self.clear = 0;
        }
        if self.frames >= MIN_FRAMES && self.clear >= CLEAR_FRAMES {
            self.done = true;
        } else if self.elapsed_s >= MAX_S {
            self.done = true;
            self.gave_up = true;
        }
        self.done
    }

    /// The state as JSON (the start cover's, `window.ocw.startCover()`).
    pub fn json(&self) -> serde_json::Value {
        serde_json::json!({
            "wanted": self.wanted,
            "done": self.done,
            "gave_up": self.gave_up,
            "specimens": self.shown.iter().map(|i| SPECIMENS[*i].name).collect::<Vec<_>>(),
            "elapsed_s": self.elapsed_s,
            "frames": self.frames,
            "pending": self.pending,
            "compiled": self.compiled_at_end
                .zip(self.compiled_at_start)
                .map(|(e, s)| e.saturating_sub(s)),
        })
    }
}

/// Where the warm-up reads the pipelines waiting: the pipeline cache's
/// count ([`crate::switches::pipelines_pending`]); tests put in their own.
#[derive(Resource, Clone, Copy)]
pub struct PendingProbe(pub fn() -> usize);

impl Default for PendingProbe {
    fn default() -> Self {
        Self(crate::switches::pipelines_pending)
    }
}

/// A specimen in front of the camera.
#[derive(Component, Debug)]
pub struct WarmSpecimen(pub usize);

/// The specimen's mesh: one quad with the arrays [`Specimen::attrs`]
/// names, through [`MeshArrays::mesh`] as the tiles' meshes (the same
/// packed formats).
pub fn specimen_mesh(s: &Specimen) -> Mesh {
    let has = |a: Attr| s.attrs.contains(&a);
    let q = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];
    let arrays = MeshArrays {
        positions: q.iter().map(|[x, y]| [x - 0.5, y - 0.5, 0.0]).collect(),
        normals: vec![[0.0, 0.0, 1.0]; 4],
        // Alpha 3: a code, as in the houses' colours (kept as floats; a
        // colour within 0 – 1 would be packed – the same shader defs). The
        // trees' are packed, their feet are not.
        colors: if has(Color) {
            vec![[0.6, 0.6, 0.6, if s.is_tree() { 1.0 } else { 3.0 }]; 4]
        } else if has(PackedColor) {
            vec![[0.6, 0.6, 0.6, 1.0]; 4]
        } else {
            Vec::new()
        },
        uvs: if has(Uv0) { q.to_vec() } else { Vec::new() },
        uvs_b: if has(Uv1) || has(Uv1Exact) {
            let exact = s.is_tree() || has(Uv1Exact);
            vec![[1.0, if exact { 0.5 } else { 0.0 }]; 4]
        } else {
            Vec::new()
        },
        indices: vec![0, 1, 2, 0, 2, 3],
        packed: None,
    };
    if s.material == SpecimenMaterial::Vehicle {
        return crate::traffic::models::plain_mesh(arrays);
    }
    let mut m = arrays.mesh();
    if !has(Normal) {
        m.remove_attribute(Mesh::ATTRIBUTE_NORMAL);
    }
    m
}

pub struct PipelineWarmupPlugin;

impl Plugin for PipelineWarmupPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<PipelineWarmup>()
            .init_resource::<PendingProbe>()
            .add_systems(PostUpdate, warm_up.before(TransformSystems::Propagate));
    }
}

/// The materials of the ride's own specimens (a renderer without the
/// package's plugins has none).
type RideMaterials<'w> = (
    Option<ResMut<'w, Assets<RoadMaterial>>>,
    Option<ResMut<'w, Assets<TerrainMaterial>>>,
    Option<ResMut<'w, Assets<GearMaterial>>>,
    Option<ResMut<'w, Assets<VehicleMaterial>>>,
    Option<Res<'w, GroundPlantMaterials>>,
    Option<Res<'w, crate::quality::RenderQuality>>,
);

/// Spawns the specimens in front of the follow camera while wanted (each
/// once its material is there), steps the rule, removes them when done.
#[allow(clippy::too_many_arguments)] // a Bevy system
fn warm_up(
    mut commands: Commands,
    time: Res<Time>,
    mut warm: ResMut<PipelineWarmup>,
    probe: Res<PendingProbe>,
    camera: Query<Entity, With<FollowCamera>>,
    specimens: Query<Entity, With<WarmSpecimen>>,
    mut meshes: Option<ResMut<Assets<Mesh>>>,
    house: Option<Res<HouseMaterial>>,
    package: Option<Res<PackageMaterials>>,
    mut far: Option<ResMut<Assets<crate::far_terrain::FarMaterial>>>,
    mut precip: Option<ResMut<Assets<crate::weather::precipitation::PrecipMaterial>>>,
    mut spray: Option<ResMut<Assets<crate::weather::spray::SprayMaterial>>>,
    mut tunnel: Option<ResMut<Assets<crate::tunnel_material::TunnelLitMaterial>>>,
    (mut roads, mut ground, mut gear, mut vehicles, plants, quality): RideMaterials,
    library: Option<Res<crate::shader_ready::ShaderLibrary>>,
    paths: Option<Res<crate::tree_path::TreeMaterials>>,
) {
    if !warm.wanted || warm.done {
        for e in &specimens {
            commands.entity(e).despawn();
        }
        warm.shown.clear();
        return;
    }
    if warm.compiled_at_start.is_none() {
        warm.compiled_at_start = Some(crate::switches::compiled_total());
    }
    // Bevy's shader library first (`crate::shader_ready`): a specimen
    // drawn before `bevy_pbr::render::mesh_bindings` is loaded queues a
    // pipeline that cannot resolve it ("module not found" in the page log,
    // a WESL compile retried every other frame).
    let library_ready = library.is_none_or(|l| l.ready);
    if let (Some(cam), Some(meshes), true) =
        (camera.iter().next(), meshes.as_deref_mut(), library_ready)
    {
        let n = SPECIMENS.len() as f32;
        for (i, s) in SPECIMENS.iter().enumerate() {
            if warm.shown.contains(&i) || !s.here() {
                continue;
            }
            let mesh = Mesh3d(meshes.add(specimen_mesh(s)));
            // Side by side across the view, a little below its middle.
            let x = (i as f32 - 0.5 * (n - 1.0)) * SIZE_M * 1.2;
            let at = Transform::from_xyz(x, -0.3, -AHEAD_M).with_scale(Vec3::splat(SIZE_M));
            let tag = (WarmSpecimen(i), at, ChildOf(cam));
            let tree = |solid: bool| {
                let base = &package.as_deref()?.trees;
                if solid {
                    paths.as_deref()?.solid(base)
                } else {
                    Some(base.clone())
                }
            };
            let mut spawned = match s.material {
                SpecimenMaterial::House => house
                    .as_deref()
                    .map(|h| commands.spawn((tag, mesh, MeshMaterial3d(h.handle.clone())))),
                SpecimenMaterial::Water => package
                    .as_deref()
                    .map(|p| commands.spawn((tag, mesh, MeshMaterial3d(p.water.clone())))),
                SpecimenMaterial::VertexColoured => package.as_deref().map(|p| {
                    commands.spawn((tag, mesh, MeshMaterial3d(p.vertex_coloured.clone())))
                }),
                SpecimenMaterial::Road | SpecimenMaterial::RoadOverlay => {
                    roads.as_deref_mut().map(|a| {
                        let style = &crate::road_style::styles()[0];
                        let m = RoadMaterials::new(a, None, style);
                        let m = match s.material {
                            SpecimenMaterial::Road => m.strips,
                            _ => m.overlays,
                        };
                        commands.spawn((tag, mesh, MeshMaterial3d(m)))
                    })
                }
                SpecimenMaterial::Ground => ground.as_deref_mut().map(|a| {
                    let m = a.add(crate::ground::terrain_material(default(), &default()));
                    commands.spawn((tag, mesh, MeshMaterial3d(m)))
                }),
                SpecimenMaterial::Gear
                | SpecimenMaterial::GearPaint
                | SpecimenMaterial::GearMetal
                | SpecimenMaterial::GearLens => gear
                    .as_deref_mut()
                    .zip(s.material.gear())
                    .map(|(a, m)| commands.spawn((tag, mesh, MeshMaterial3d(a.add(m))))),
                SpecimenMaterial::GroundBits => plants
                    .as_deref()
                    .map(|p| commands.spawn((tag, mesh, MeshMaterial3d(p.simple.clone())))),
                SpecimenMaterial::GroundPlants => plants
                    .as_deref()
                    .map(|p| commands.spawn((tag, mesh, MeshMaterial3d(p.real.clone())))),
                SpecimenMaterial::Vehicle => vehicles.as_deref_mut().map(|a| {
                    let level = quality.as_deref().map_or(default(), |q| q.0.level);
                    let m = a.add(crate::traffic::models::plain_material(level));
                    commands.spawn((tag, mesh, MeshMaterial3d(m)))
                }),
                SpecimenMaterial::Far => far.as_deref_mut().map(|a| {
                    let m = a.add(crate::far_terrain::far_material());
                    commands.spawn((tag, mesh, MeshMaterial3d(m)))
                }),
                SpecimenMaterial::Tunnel => tunnel.as_deref_mut().map(|a| {
                    let m = a.add(crate::tunnel_material::tunnel_lit_material(None));
                    commands.spawn((tag, mesh, MeshMaterial3d(m)))
                }),
                SpecimenMaterial::Precipitation => precip.as_deref_mut().map(|a| {
                    let m =
                        a.add(crate::weather::precipitation::PrecipMaterial { precip: default() });
                    commands.spawn((tag, mesh, MeshMaterial3d(m)))
                }),
                SpecimenMaterial::Spray => spray.as_deref_mut().map(|a| {
                    let m = a.add(crate::weather::spray::SprayMaterial { spray: default() });
                    commands.spawn((tag, mesh, MeshMaterial3d(m)))
                }),
                SpecimenMaterial::TreeSolid | SpecimenMaterial::TreeTested => {
                    tree(s.material == SpecimenMaterial::TreeSolid)
                        .map(|m| commands.spawn((tag, mesh, MeshMaterial3d(m))))
                }
            };
            if let (Some(e), true) = (&mut spawned, s.ranged) {
                e.insert(crate::quality::near_tree_range());
            }
            if spawned.is_some() {
                warm.shown.push(i);
            }
        }
    }
    // While the library loads, the held views' pipelines wait too.
    let pending = (probe.0)().max(usize::from(!library_ready));
    if warm.step(time.delta_secs(), pending) {
        warm.compiled_at_end = Some(crate::switches::compiled_total());
        let w = &*warm;
        info!(
            "pipeline warm-up {} after {:.1} s: {} specimens, {} pipelines compiled meanwhile",
            if w.gave_up { "gave up" } else { "done" },
            w.elapsed_s,
            w.shown.len(),
            w.compiled_at_end
                .unwrap_or(0)
                .saturating_sub(w.compiled_at_start.unwrap_or(0))
        );
        for e in &specimens {
            commands.entity(e).despawn();
        }
        warm.shown.clear();
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::collections::BTreeSet;

    /// The rule: nothing before the scene is ready; then [`MIN_FRAMES`] and [`CLEAR_FRAMES`] without anything
    /// waiting; a waiting pipeline starts the count again; [`MAX_S`] ends
    /// it anyway.
    #[test]
    fn the_warm_up_waits_for_the_scene_and_its_pipelines() {
        let mut w = PipelineWarmup {
            wanted: true,
            ..default()
        };
        for _ in 0..100 {
            assert!(!w.step(0.1, 0), "the scene is not ready yet");
        }
        w.scene_ready = true;
        w.shown = vec![0, 1];
        // Compiling: one pipeline after the other, 1.5 s each.
        for _ in 0..20 {
            assert!(!w.step(1.5, 4));
        }
        assert!(w.holds());
        let n = (0..100).take_while(|_| !w.step(0.016, 0)).count() + 1;
        assert_eq!(n as u32, CLEAR_FRAMES, "the frames were counted meanwhile");
        // Without anything waiting: MIN_FRAMES after the scene is ready.
        let mut quick = PipelineWarmup {
            wanted: true,
            scene_ready: true,
            ..default()
        };
        let n = (0..100).take_while(|_| !quick.step(0.016, 0)).count() + 1;
        assert_eq!(n as u32, MIN_FRAMES);
        assert!(w.done && !w.gave_up && !w.holds());
        // Never clear: it gives up.
        let mut stuck = PipelineWarmup {
            wanted: true,
            scene_ready: true,
            shown: vec![0],
            ..default()
        };
        let mut t = 0.0;
        while !stuck.step(0.5, 1) {
            t += 0.5;
            assert!(t < MAX_S + 1.0);
        }
        assert!(stuck.gave_up);
        // Not wanted (no ride cover): nothing holds.
        let idle = PipelineWarmup::default();
        assert!(!idle.holds());
    }

    /// Regression (the page log of 2026-12-16, Liechtenstein: Vaduz –
    /// Malbun, "module not found: bevy_pbr::render::mesh_bindings" three
    /// times): the specimens wait for Bevy's shader library, and the
    /// warm-up counts the wait as a pipeline waiting.
    #[test]
    fn the_specimens_wait_for_the_shader_library() {
        use crate::shader_ready::ShaderLibrary;
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, bevy::asset::AssetPlugin::default()))
            .init_asset::<Mesh>()
            .init_asset::<crate::far_terrain::FarMaterial>()
            .init_asset::<crate::weather::precipitation::PrecipMaterial>()
            .init_asset::<crate::weather::spray::SprayMaterial>()
            .add_plugins(PipelineWarmupPlugin)
            .insert_resource(PendingProbe(|| 0))
            .insert_resource(ShaderLibrary::default())
            .insert_resource(PipelineWarmup {
                wanted: true,
                scene_ready: true,
                ..default()
            });
        app.world_mut().spawn((Transform::default(), FollowCamera));
        let count = |app: &mut App| {
            app.world_mut()
                .query::<&WarmSpecimen>()
                .iter(app.world())
                .count()
        };
        for _ in 0..(2 * (MIN_FRAMES + CLEAR_FRAMES)) {
            app.update();
        }
        assert_eq!(count(&mut app), 0, "no specimen before the library");
        let w = app.world().resource::<PipelineWarmup>();
        assert!(!w.done && w.pending == 1, "{w:?}");
        app.world_mut().resource_mut::<ShaderLibrary>().ready = true;
        app.update();
        app.update();
        // The far view, far plants, rain and spray (no package, no houses).
        assert_eq!(count(&mut app), 4);
    }

    pub(crate) fn attr_set(m: &Mesh) -> BTreeSet<String> {
        m.attributes().map(|(a, _)| format!("{:?}", a.id)).collect()
    }

    /// The specimens' meshes have the attributes they name, in the tiles'
    /// formats (positions always; the specimen list's variants differ).
    #[test]
    fn the_specimens_have_the_layouts_they_name() {
        let mut seen = BTreeSet::new();
        for s in SPECIMENS {
            let m = specimen_mesh(s);
            let mut want: BTreeSet<String> = [format!("{:?}", Mesh::ATTRIBUTE_POSITION.id)].into();
            for a in s.attrs {
                want.insert(format!(
                    "{:?}",
                    match a {
                        Attr::Normal => Mesh::ATTRIBUTE_NORMAL,
                        Attr::Color | Attr::PackedColor => Mesh::ATTRIBUTE_COLOR,
                        Attr::Uv0 => Mesh::ATTRIBUTE_UV_0,
                        Attr::Uv1 | Attr::Uv1Exact => Mesh::ATTRIBUTE_UV_1,
                    }
                    .id
                ));
            }
            assert_eq!(attr_set(&m), want, "{}", s.name);
            assert!(
                seen.insert((s.material, s.attrs, s.ranged)),
                "{}: twice the same variant",
                s.name
            );
        }
    }

    /// The variants the ride compiled late in the measurement of
    /// 2026-12-15 (headless Chromium, WebGL 2, Black Forest north, 4 min
    /// at Low and High; `scripts/web-lean-grid.py`): each has a specimen
    /// of its material with the same vertex attributes – and those are the
    /// attributes the tiles' own meshes of that kind have.
    #[test]
    fn every_variant_the_ride_compiled_late_has_a_specimen() {
        let has = |m: SpecimenMaterial, attrs: &[Attr]| {
            SPECIMENS.iter().any(|s| {
                s.material == m && s.attrs.iter().collect::<BTreeSet<_>>() == attrs.iter().collect()
            })
        };
        // building.wesl: VERTEX_COLORS, VERTEX_UVS_A, VERTEX_UVS_B.
        assert!(has(SpecimenMaterial::House, &[Normal, Color, Uv0, Uv1]));
        // water.wesl: VERTEX_COLORS, VERTEX_UVS_A.
        assert!(has(SpecimenMaterial::Water, &[Normal, Color, Uv0]));
        // far.wesl: VERTEX_COLORS, VERTEX_UVS_A, VERTEX_UVS_B.
        assert!(has(SpecimenMaterial::Far, &[Normal, Color, Uv0, Uv1]));
        // pbr.wesl: VERTEX_COLORS only.
        assert!(has(SpecimenMaterial::VertexColoured, &[Normal, Color]));
        // see_through.wesl, both pipelines (O4a): with and without feet.
        for m in [SpecimenMaterial::TreeSolid, SpecimenMaterial::TreeTested] {
            assert!(has(m, &[Normal, Color, Uv0]));
            assert!(has(m, &[Normal, Color, Uv0, Uv1]));
        }
        // The Quest 3's page log of 2026-12-26: only once the world was
        // there came gear.wesl (four), road.wesl (both), ground.wesl and
        // see_through.wesl (the trees above), 1.2 – 2.4 s each.
        for m in [SpecimenMaterial::Road, SpecimenMaterial::RoadOverlay] {
            assert!(has(m, &[Normal, PackedColor, Uv0, Uv1]), "{m:?}");
        }
        assert!(has(
            SpecimenMaterial::Road,
            &[Normal, PackedColor, Uv0, Uv1Exact]
        ));
        assert!(has(SpecimenMaterial::Ground, &[Normal, Uv0, Uv1Exact]));
        for m in [
            SpecimenMaterial::Gear,
            SpecimenMaterial::GearPaint,
            SpecimenMaterial::GearMetal,
            SpecimenMaterial::GearLens,
        ] {
            assert!(has(m, &[Normal, Uv0, Uv1]) && m.gear().is_some(), "{m:?}");
        }
        // That the tiles' own house and water meshes have these sets:
        // package::tests::the_warm_up_specimens_have_the_tiles_layouts.
    }
}
