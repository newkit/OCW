//! The close level of the plants (spec 4.6.1 *Close plant models*, T2):
//! the detailed models of `artwork/3dmodels/flora/close/` (T1) drawn in
//! place of the basic ones for the trees nearest the camera.
//!
//! *Which trees:* every tree of a species with close files whose foot is
//! nearer the camera (across the ground) than the **close radius** `R`:
//! the preset's range ([`crate::quality::ClosePlantLevel`]), or less where
//! more than its `max_trees` trees stand within it – then `R` is the
//! distance of the next tree past the cap, so never more than `max_trees`
//! are drawn close ([`target_radius`]). `R` shrinks at once and grows only
//! when the target is [`HYSTERESIS_M`] beyond it, at most
//! [`GROW_M_PER_S`] ([`step_radius`]): a camera standing in a forest keeps
//! its radius, a tree does not flick between the levels.
//!
//! *How:* the near meshes of the chunks carry each plant's foot, and
//! whether it has a close model, in their second texture coordinates
//! ([`crate::tree_path::encode`]). Each chunk with trees
//! within reach gets a child mesh of their close models
//! ([`build_close`]); both are drawn with the same tree material, the
//! close one marked by its side. The shader (`see_through.wesl`) drops a
//! basic tree's fragments within `R` and a close tree's beyond it, in the
//! same ordered 4 × 4 dither over a band of [`BAND_M`] – a cross-fade with
//! exactly complementary pixels, like the near / far fade of the
//! visibility ranges – so a tree changes level without a pop and is never
//! drawn twice or not at all. Only the trees in the band go through that
//! test, the others are drawn or left out whole ([`crate::tree_path`]).
//! The shadow pass does the same with the
//! shadow radius (`see_through_prepass.wesl`): the close model casts only
//! within it, the basic model beyond.
//!
//! *Look:* the same place, turn, scale, sway height (`TEXCOORD_0.x`),
//! shade, hue and season tint per tree on both levels (the crown slot is
//! tinted as [`crate::flora_files::draw`] tints it); a bare deciduous
//! crown draws only the `bark` primitive (the detailed wood is the winter
//! tree), a thinning one its crown smaller and see-through as the basic
//! model ([`crate::flora::crown_form`]). A tree keeps its shape: close
//! variant `variant_of(pick, 3)` is the file whose `matches` is the basic
//! variant of the same pick (close a ↔ basic a, b ↔ c, c ↔ e).
//!
//! The close files are in the desktop build only (Q3): in the browser
//! [`close_model`] finds none and nothing here runs.

use std::collections::HashMap;
use std::sync::Arc;

use bevy::prelude::*;
use bevy::tasks::{AsyncComputeTaskPool, Task, futures::check_ready};
use ocw_assets::model::Model;
use ocw_world::flora::Species;

use crate::flora::{CrownForm, PlantAt, PlantLook, crown_colour, crown_form};
use crate::flora_files::{crown_slot, stem, variant_of};
use crate::package::MeshArrays;
use crate::quality::ClosePlantLevel;
use crate::see_through::SeeThroughMaterial;
use crate::tree_path::{TreeArrays, TreeMaterials};
use crate::vegetation::{LazyPlants, NearPlants};

/// The close files per species (`-a`, `-b`, `-c`).
pub const CLOSE_VARIANTS: usize = 3;
/// The cross-fade band at the close radius (m): within `R - BAND_M` a
/// tree is all close, beyond `R` all basic, between dithered.
pub const BAND_M: f32 = 6.0;
/// The same band at the shadow radius (m): none, a tree's shadow changes
/// its model at once. So no shadow needs the test per pixel, and the twins
/// ([`crate::tree_path`]) cast none: they made every near tree's shadow
/// triangles twice.
pub const SHADOW_BAND_M: f32 = 0.0;
/// `R` grows only when the target is this much beyond it (m).
pub const HYSTERESIS_M: f32 = 4.0;
/// … and then at most this fast (m/s): the band sweeps over the trees.
pub const GROW_M_PER_S: f32 = 25.0;
/// A chunk's close mesh holds its trees up to this far beyond `R` (m),
/// so `R` and the camera can move a while before it is built again.
pub const BUILD_MARGIN_M: f32 = 14.0;
/// It is built again when a tree within `R` and this margin is not in it.
pub const NEED_MARGIN_M: f32 = 4.0;
/// A camera that moved farther than this in a frame jumped (m).
pub const JUMP_M: f32 = 20.0;
/// The close meshes built ahead on the task pool at a time.
pub const MAX_TASKS: usize = 3;

/// The close model of a plant of `sp` with `pick` (`None`: the species
/// has no close files, or this build has none – the browser).
pub fn close_model(sp: Species, pick: f32) -> Option<Arc<Model>> {
    static CACHE: std::sync::OnceLock<Vec<Vec<Arc<Model>>>> = std::sync::OnceLock::new();
    let all = CACHE.get_or_init(|| {
        let lib = ocw_assets::library::library();
        Species::ALL
            .iter()
            .map(|sp| {
                (0..CLOSE_VARIANTS)
                    .map_while(|i| lib.get(&close_id(*sp, i)).ok())
                    .collect()
            })
            .collect()
    });
    let list = &all[Species::ALL.iter().position(|s| *s == sp)?];
    (list.len() == CLOSE_VARIANTS).then(|| list[close_variant(pick)].clone())
}

/// Whether `sp` has close files in this build.
pub fn has_close(sp: Species) -> bool {
    close_model(sp, 0.5).is_some()
}

/// The close variant of a plant's `pick`: the file whose `matches` is the
/// basic variant the same pick draws.
pub fn close_variant(pick: f32) -> usize {
    variant_of(pick, CLOSE_VARIANTS)
}

/// The model id of close variant `i` of `sp`.
pub fn close_id(sp: Species, i: usize) -> String {
    format!("flora/close/{}-{}", stem(sp), (b'a' + i as u8) as char)
}

/// Draws the close model `model` of `sp` at `at` with `look` into `m`
/// (with the feet); returns whether anything was drawn.
pub fn draw_close(
    m: &mut MeshArrays,
    model: &Model,
    sp: Species,
    at: &PlantAt,
    look: &PlantLook,
) -> bool {
    let from = m.positions.len();
    let crown = crown_colour(sp, look, at.shade, at.hue);
    let slot = crown_slot(sp);
    // A deciduous crown by the season, as the basic models draw it.
    let form = match crate::flora::leaf_type(sp) {
        ocw_sky::season::LeafType::Evergreen => None,
        _ => Some(crown_form(sp, look)),
    };
    let rot = Quat::from_rotation_y(-at.turn);
    let s = at.scale;
    let shade = model.shade_scale();
    let wrap = crate::bark::Wrap::of(sp, at);
    for p in &model.nodes[0].primitives {
        let mat = &model.materials[p.material];
        let is_crown = mat.name == slot;
        let (size, alpha) = match (is_crown, form) {
            (true, Some(CrownForm::Twigs { .. })) => continue,
            (true, Some(CrownForm::Leaves { size, opacity })) => (size, opacity),
            _ => (1.0, 1.0),
        };
        let tint = if is_crown {
            crown
        } else if mat.name == "bark" {
            // (The generator's colour of today, not the file's.)
            crate::flora::bark_colour(sp)
        } else {
            [mat.color[0], mat.color[1], mat.color[2]]
        };
        // A smaller crown shrinks to its own middle.
        let mid = if size < 1.0 && !p.positions.is_empty() {
            p.positions.iter().map(|q| Vec3::from(*q)).sum::<Vec3>() / p.positions.len() as f32
        } else {
            Vec3::ZERO
        };
        // The wood with its bark.
        if mat.name == "bark"
            && let Some(wrap) = &wrap
            && let Some(tubes) = crate::bark::wood_tubes(p)
        {
            crate::bark::draw_wood(m, p, &tubes, wrap, s, |v| {
                let q = Vec3::from(p.positions[v]);
                let h = p.uvs.get(v).map_or(q.y, |uv| uv[0]);
                let c = p
                    .colors
                    .get(v)
                    .map_or([1.0; 4], |c| ocw_assets::model::shaded(*c, shade));
                (
                    at.base + rot * (q * s),
                    rot * Vec3::from(p.normals[v]),
                    h * s,
                    [tint[0] * c[0], tint[1] * c[1], tint[2] * c[2], alpha],
                )
            });
            continue;
        }
        let b = m.positions.len() as u32;
        // The crown's leaves or needles.
        let pattern = crate::crowns::layer_of(sp)
            .ok()
            .filter(|_| is_crown)
            .map_or(0.0, crate::crowns::code);
        for v in 0..p.positions.len() {
            let q = Vec3::from(p.positions[v]);
            let q = if size < 1.0 {
                mid + (q - mid) * size
            } else {
                q
            };
            let pos = at.base + rot * (q * s);
            m.positions.push(pos.to_array());
            m.normals.push((rot * Vec3::from(p.normals[v])).to_array());
            let uv = p.uvs.get(v).copied().unwrap_or([q.y, 0.0]);
            let h = if size < 1.0 { q.y } else { uv[0] };
            m.uvs.push([h * s, pattern]);
            let c = p
                .colors
                .get(v)
                .map_or([1.0; 4], |c| ocw_assets::model::shaded(*c, shade));
            m.colors
                .push([tint[0] * c[0], tint[1] * c[1], tint[2] * c[2], alpha]);
        }
        m.indices.extend(p.indices.iter().map(|i| b + i));
    }
    if m.positions.len() == from {
        return false;
    }
    crate::tree_path::add_feet(m, from, at.base, true);
    true
}

/// The render counters' plants of a close mesh (spec 11.4.2 *Render
/// counters*): the trees it draws within the close radius. The chunk's near
/// mesh still counts them too (it draws their pixels beyond the radius).
fn close_count(n: usize) -> crate::render_counts::PlantInstances {
    crate::render_counts::PlantInstances {
        count: n as u32,
        level: crate::render_counts::PlantLevel::Close,
    }
}

/// Size the arrays for the whole chunk before appending the first tree.
/// A large mesh can otherwise copy hundreds of thousands of vertices as
/// each attribute grows.
fn close_arrays(plants: &NearPlants, members: &[u32]) -> MeshArrays {
    let trees = members.iter().filter_map(|&i| {
        let p = plants.plants.get(i as usize)?;
        Some((p, close_model(p.sp, p.at.pick)?))
    });
    let (mut vertices, mut indices) = (0, 0);
    for (p, model) in trees {
        let bare = matches!(crown_form(p.sp, &p.look), CrownForm::Twigs { .. });
        for part in &model.nodes[0].primitives {
            let name = &model.materials[part.material].name;
            if bare && name == crown_slot(p.sp) {
                continue;
            }
            // Allow one extra vertex and index per two wood vertices
            // for the bark seam and extra rings at the trunk's foot.
            // This is a hint. Other geometry can still grow the arrays.
            let extra = if name == "bark" {
                part.positions.len() / 2
            } else {
                0
            };
            vertices += part.positions.len() + extra;
            indices += part.indices.len() + extra;
        }
    }
    let mut m = MeshArrays::default();
    m.positions.reserve(vertices);
    m.normals.reserve(vertices);
    m.colors.reserve(vertices);
    m.uvs.reserve(vertices);
    m.uvs_b.reserve(vertices);
    m.indices.reserve(indices);
    m
}

/// The close mesh of the plants `members` (indices into `plants.plants`)
/// of a chunk (chunk-relative, as the near mesh).
pub fn build_close(plants: &NearPlants, members: &[u32]) -> MeshArrays {
    let mut m = close_arrays(plants, members);
    for &i in members {
        let Some(p) = plants.plants.get(i as usize) else {
            continue;
        };
        if let Some(model) = close_model(p.sp, p.at.pick) {
            draw_close(&mut m, &model, p.sp, &p.at, &p.look);
        }
    }
    m.shrink_to_fit();
    m
}

/// The close radius the cap and the range allow: of the distances of the
/// trees with close models (any order), at most `max_trees` lie within it.
pub fn target_radius(distances: &mut [f32], level: &ClosePlantLevel) -> f32 {
    let n = level.max_trees;
    if distances.len() <= n {
        return level.range_m;
    }
    let (_, nth, _) = distances.select_nth_unstable_by(n, f32::total_cmp);
    level.range_m.min(*nth)
}

/// The next close radius from `r` towards `target` over `dt` seconds:
/// down at once (the cap is never broken), up only past the hysteresis
/// and at most [`GROW_M_PER_S`].
pub fn step_radius(r: f32, target: f32, dt: f32) -> f32 {
    if target < r {
        target
    } else if target > r + HYSTERESIS_M {
        (r + GROW_M_PER_S * dt.max(0.0)).min(target)
    } else {
        r
    }
}

/// How much of a tree at `d` m from the camera the basic model draws at
/// the close radius `r` with the band `band` (0: all close, 1: all basic);
/// mirrors `close_share` in `see_through.wesl`. A pixel with the dither
/// threshold `t` shows the basic model when `share >= t`, the close one
/// otherwise.
pub fn basic_share(d: f32, r: f32, band: f32) -> f32 {
    if band <= 0.0 {
        return if d >= r { 1.0 } else { 0.0 };
    }
    ((d - (r - band)) / band).clamp(0.0, 1.0)
}

/// The close level's state (a resource).
#[derive(Resource, Debug, Clone, Default)]
pub struct ClosePlants {
    /// The level that runs (`None`: off).
    pub level: Option<ClosePlantLevel>,
    /// `plants.close on|off` (`None`: the preset's).
    pub forced: Option<bool>,
    /// The close radius and the shadow radius now (m).
    pub r_m: f32,
    pub shadow_m: f32,
    /// Trees drawn close (within `R`) and those with close models within
    /// reach, in the last frame.
    pub drawn: usize,
    pub candidates: usize,
    /// Close meshes and their trees.
    pub meshes: usize,
    pub mesh_trees: usize,
    /// Chunks of a hidden rebuilt tile ([`crate::tile_swap`]) whose close
    /// mesh misses a tree within `R`.
    waiting: std::collections::HashSet<Entity>,
    eye: Option<Vec3>,
    materials: HashMap<AssetId<SeeThroughMaterial>, Handle<SeeThroughMaterial>>,
}

impl ClosePlants {
    /// Whether a hidden rebuilt tile's `chunk` still waits for close trees.
    pub fn waits(&self, chunk: Entity) -> bool {
        self.waiting.contains(&chunk)
    }
}

/// The close mesh of a chunk (a child of the chunk's entity).
#[derive(Component)]
pub struct CloseMesh {
    /// The plants in the built mesh (sorted).
    pub members: Vec<u32>,
    /// The plants of the mesh being built.
    pending: Option<(Vec<u32>, Task<TreeArrays>)>,
    /// The recipes it was built from.
    plants: Arc<NearPlants>,
}

/// The chunk's close mesh entity.
#[derive(Component)]
pub struct CloseChild(pub Entity);

/// The level that runs: the preset's on this build, or the console's.
pub fn effective_level(
    preset: Option<&crate::quality::QualityPreset>,
    forced: Option<bool>,
) -> Option<ClosePlantLevel> {
    let preset = preset.copied().unwrap_or_default();
    match forced {
        Some(false) => None,
        Some(true) if !cfg!(target_arch = "wasm32") => Some(
            preset
                .close_plants
                .unwrap_or(crate::quality::CLOSE_PLANTS_HIGH),
        ),
        _ => crate::quality::close_plants_for(&preset),
    }
}

/// The tree material's uniform for the close level: x, z the camera
/// (across the ground), the close and the shadow radius.
fn uniform(eye: Vec3, r: f32, shadow: f32) -> Vec4 {
    Vec4::new(eye.x, eye.z, r, shadow)
}

/// The camera the levels are chosen for: the ride's camera, else the
/// first active 3D camera.
fn eye_of(
    follow: &Query<&GlobalTransform, With<crate::camera::FollowCamera>>,
    cameras: &Query<(&Camera, &GlobalTransform), With<Camera3d>>,
) -> Option<Vec3> {
    follow
        .iter()
        .next()
        .or_else(|| {
            cameras
                .iter()
                .filter(|(c, _)| c.is_active)
                .map(|(_, g)| g)
                .next()
        })
        .map(GlobalTransform::translation)
}

/// Prepare a close mesh on a worker. At speed, a new tree in the
/// need margin can enter view within a handful of frames. Don't queue
/// it behind a full terrain tile when there are enough compute threads
/// for the frame too. Hidden and stale meshes can wait.
fn build_ahead(plants: &Arc<NearPlants>, want: &[u32], urgent: bool) -> Task<TreeArrays> {
    let plants = plants.clone();
    let members = want.to_vec();
    let build = async move { TreeArrays::for_upload(build_close(&plants, &members)) };
    if urgent
        && !cfg!(target_arch = "wasm32")
        && let Some(pool) = bevy::tasks::ComputeTaskPool::try_get()
        && pool.thread_num() > MAX_TASKS
    {
        return pool.spawn(build);
    }
    AsyncComputeTaskPool::get().spawn(build)
}

/// Chooses the close trees and builds the chunks' close meshes (Update,
/// after `vegetation::lazy_plants`); [`close_view`] hands the radii to the
/// tree materials. A rebuilt tile still hidden ([`crate::tile_swap`]) gets
/// its close meshes ahead, on the task pool only; its trees never count
/// for the cap and the radius – the old tile's, which are drawn, do.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub fn close_plants(
    mut commands: Commands,
    time: Res<Time>,
    mut state: ResMut<ClosePlants>,
    quality: Option<Res<crate::quality::RenderQuality>>,
    follow: Query<&GlobalTransform, With<crate::camera::FollowCamera>>,
    cameras: Query<(&Camera, &GlobalTransform), With<Camera3d>>,
    chunks: Query<(
        Entity,
        Ref<GlobalTransform>,
        &LazyPlants,
        Option<&CloseChild>,
        Option<&ChildOf>,
    )>,
    incoming: Query<(), With<crate::tile_swap::IncomingTile>>,
    mut closes: Query<&mut CloseMesh>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<SeeThroughMaterial>>,
    mut paths: ResMut<TreeMaterials>,
) {
    state.waiting.clear();
    let level = effective_level(quality.as_deref().map(|q| &q.0), state.forced);
    state.level = level;
    let eye = eye_of(&follow, &cameras);
    let (Some(level), Some(eye)) = (level, eye) else {
        // Off: every close mesh goes, the basic models draw everything.
        for (e, _, _, child, _) in &chunks {
            if let Some(c) = child {
                commands.entity(c.0).try_despawn();
                commands.entity(e).try_remove::<CloseChild>();
            }
        }
        state.r_m = 0.0;
        state.shadow_m = 0.0;
        state.drawn = 0;
        state.candidates = 0;
        state.meshes = 0;
        state.mesh_trees = 0;
        state.eye = None;
        return;
    };
    // The trees with close models within reach: (distance, chunk, index).
    let reach = level.range_m + BUILD_MARGIN_M;
    let mut trees: Vec<(f32, Entity, u32)> = Vec::new();
    // … and those of rebuilt tiles that are still hidden.
    let mut ahead: Vec<(f32, Entity, u32)> = Vec::new();
    let hidden = |p: Option<&ChildOf>| p.is_some_and(|p| incoming.contains(p.parent()));
    for (e, g, lazy, _, parent) in &chunks {
        // (Spawned in this frame: no global position yet.)
        if lazy.far || g.is_added() {
            continue;
        }
        let trees = if hidden(parent) {
            &mut ahead
        } else {
            &mut trees
        };
        let c = g.translation();
        // A chunk's trees lie within its half diagonal of its centre.
        if Vec2::new(c.x - eye.x, c.z - eye.z).length() > reach + crate::vegetation::CHUNK_REACH_M {
            continue;
        }
        for (i, p) in lazy.plants.plants.iter().enumerate() {
            if !has_close(p.sp) {
                continue;
            }
            let f = g.transform_point(p.at.base);
            let d = Vec2::new(f.x - eye.x, f.z - eye.z).length();
            if d < reach {
                trees.push((d, e, i as u32));
            }
        }
    }
    let mut ds: Vec<f32> = trees.iter().map(|t| t.0).collect();
    let target = target_radius(&mut ds, &level);
    // A jump (teleport, a new world) or the start: the radius at once.
    let jumped = state.eye.is_none_or(|p| p.distance(eye) > JUMP_M);
    state.r_m = if jumped {
        target
    } else {
        step_radius(state.r_m, target, time.delta_secs())
    };
    state.shadow_m = level.shadow_m.min(state.r_m);
    state.eye = Some(eye);
    let r = state.r_m;
    // The close meshes hold the nearest trees up to the cap and a half
    // within the build margin.
    trees.sort_by(|a, b| a.0.total_cmp(&b.0));
    ahead.sort_by(|a, b| a.0.total_cmp(&b.0));
    let keep = level.max_trees + level.max_trees / 2;
    let mut wanted: HashMap<Entity, Vec<u32>> = HashMap::new();
    // Which of them each chunk needs now (within `R` and the need
    // margin), with their distances.
    let mut needed: HashMap<Entity, Vec<(u32, f32)>> = HashMap::new();
    for list in [&trees, &ahead] {
        for &(d, e, i) in list.iter().take(keep) {
            if d > r + BUILD_MARGIN_M {
                break;
            }
            wanted.entry(e).or_default().push(i);
            if d < r + NEED_MARGIN_M {
                needed.entry(e).or_default().push((i, d));
            }
        }
    }
    let mut base_material = |state: &mut ClosePlants,
                             materials: &mut Assets<SeeThroughMaterial>,
                             base: &Handle<SeeThroughMaterial>| {
        if let Some(h) = state.materials.get(&base.id()) {
            return h.clone();
        }
        let mut m = materials
            .get(base)
            .cloned()
            .unwrap_or_else(|| crate::see_through::see_through(StandardMaterial::default()));
        m.extension.close_side.x = 1.0;
        let h = materials.add(m);
        paths.prepare(materials, &h);
        state.materials.insert(base.id(), h.clone());
        h
    };
    let mut started = closes.iter().filter(|c| c.pending.is_some()).count();
    let (mut drawn, mut n_meshes, mut mesh_trees) = (0, 0, 0);
    for (e, _, lazy, child, parent) in &chunks {
        if lazy.far {
            continue;
        }
        let hidden = hidden(parent);
        let Some(mut want) = wanted.remove(&e) else {
            if let Some(c) = child {
                commands.entity(c.0).try_despawn();
                commands.entity(e).try_remove::<CloseChild>();
            }
            continue;
        };
        want.sort_unstable();
        let need = needed.remove(&e).unwrap_or_default();
        let covers = |members: &[u32]| need.iter().all(|(i, _)| members.binary_search(i).is_ok());
        // A tree within `R` without its close model would be a hole.
        let hole = |members: &[u32]| {
            need.iter()
                .any(|(i, d)| *d < r && members.binary_search(i).is_err())
        };
        let within = |members: &[u32]| {
            need.iter()
                .filter(|(i, d)| *d < r && members.binary_search(i).is_ok())
                .count()
        };
        match child.and_then(|c| closes.get_mut(c.0).ok().map(|cm| (c.0, cm))) {
            Some((ce, mut cm)) if Arc::ptr_eq(&cm.plants, &lazy.plants) => {
                // A finished build replaces the mesh.
                if let Some((_, task)) = cm.pending.as_mut()
                    && let Some(arrays) = check_ready(task)
                {
                    let (members, _) = cm.pending.take().unwrap();
                    let base = base_material(&mut state, &mut materials, &lazy.material);
                    commands.entity(ce).insert(arrays.components(
                        &mut meshes,
                        base,
                        "plants close",
                    ));
                    cm.members = members;
                }
                if hidden && hole(&cm.members) {
                    state.waiting.insert(e);
                }
                if hole(&cm.members) && !hidden {
                    // In this frame.
                    let arrays = TreeArrays::of(build_close(&lazy.plants, &want));
                    let base = base_material(&mut state, &mut materials, &lazy.material);
                    commands.entity(ce).insert(arrays.components(
                        &mut meshes,
                        base,
                        "plants close",
                    ));
                    cm.members = want;
                    cm.pending = None;
                } else if cm.pending.is_none() && started < MAX_TASKS {
                    let stale = cm
                        .members
                        .iter()
                        .filter(|i| want.binary_search(i).is_err())
                        .count();
                    // Ahead: a tree near `R` is missing, or many in it are
                    // no longer wanted.
                    let missing = !covers(&cm.members);
                    if missing || stale > 32.max(cm.members.len() / 2) {
                        started += 1;
                        let task = build_ahead(&lazy.plants, &want, missing && !hidden);
                        cm.pending = Some((want, task));
                    }
                }
                n_meshes += 1;
                mesh_trees += cm.members.len();
                let n = within(&cm.members);
                drawn += if hidden { 0 } else { n };
                commands.entity(ce).insert(close_count(n));
            }
            _ => {
                // A new close mesh (or the chunk's recipes changed): built
                // in this frame when a tree is within `R`, else ahead.
                if hidden && hole(&[]) {
                    state.waiting.insert(e);
                }
                if hidden && child.is_none() && started >= MAX_TASKS {
                    continue;
                }
                if let Some(c) = child {
                    commands.entity(c.0).try_despawn();
                }
                let material = base_material(&mut state, &mut materials, &lazy.material);
                let mut cm = CloseMesh {
                    members: Vec::new(),
                    pending: None,
                    plants: lazy.plants.clone(),
                };
                let mut bundle = commands.spawn((
                    Transform::IDENTITY,
                    Visibility::default(),
                    MeshMaterial3d(material.clone()),
                    crate::camera::CameraInteraction::SeeThrough,
                    ChildOf(e),
                    Name::new("plants close"),
                ));
                if hole(&[]) && !hidden {
                    let arrays = TreeArrays::of(build_close(&lazy.plants, &want));
                    bundle.insert(arrays.components(&mut meshes, material, "plants close"));
                    cm.members = want;
                    let n = within(&cm.members);
                    drawn += n;
                    bundle.insert(close_count(n));
                } else {
                    bundle.insert(close_count(0));
                    started += 1;
                    let urgent = !hidden && !need.is_empty() && started <= MAX_TASKS;
                    let task = build_ahead(&lazy.plants, &want, urgent);
                    cm.pending = Some((want, task));
                }
                mesh_trees += cm.members.len();
                n_meshes += 1;
                let id = bundle.insert(cm).id();
                commands.entity(e).insert(CloseChild(id));
            }
        }
    }
    state.drawn = drawn;
    state.candidates = trees.len();
    state.meshes = n_meshes;
    state.mesh_trees = mesh_trees;
}

/// The radii the shader gets for a camera at `eye` when the close meshes
/// were chosen for one at `chosen`: none (all basic) for the frame of a
/// jump – the new place has no close meshes yet, and its trees would be
/// holes.
pub fn drawn_radii(state: &ClosePlants, chosen: Option<Vec3>, eye: Vec3) -> (f32, f32) {
    match chosen {
        Some(p) if p.distance(eye) <= JUMP_M => (state.r_m, state.shadow_m),
        _ => (0.0, 0.0),
    }
}

/// Hands this frame's camera and the radii to the tree materials
/// (PostUpdate, after the ride camera has moved).
pub fn close_view(
    state: Res<ClosePlants>,
    drawn: Option<Res<crate::drawn::DrawnFrame>>,
    mut rebases: Local<u64>,
    follow: Query<&Transform, With<crate::camera::FollowCamera>>,
    mut globals: ResMut<crate::world_globals::WorldGlobals>,
) {
    // The ride frame rebased at a zone seam (spec 4.7.5 E3 part 2): the
    // camera and the trees moved together, no jump.
    let rebased = drawn.is_some_and(|d| d.rebased_since(&mut rebases).is_some());
    let Some(eye) = follow.iter().next().map(|t| t.translation).or(state.eye) else {
        return;
    };
    let chosen = if rebased {
        state.eye.map(|_| eye)
    } else {
        state.eye
    };
    let (r, shadow) = drawn_radii(&state, chosen, eye);
    globals.close = uniform(eye, r, shadow);
}

/// `plants.close [on|off|auto]`.
pub fn register_commands(app: &mut App) {
    use crate::console::{ConsoleAppExt, ConsoleCommand, Permission};
    app.console_command(ConsoleCommand::new(
        Permission::User,
        clap::Command::new("plants.close")
            .about("The close plant models (spec 4.6.1 T2): on, off or auto (the quality preset's: High and Medium on the desktop); without an argument: the radius, the trees drawn close and the meshes")
            .arg(clap::Arg::new("state").value_parser(["on", "off", "auto"])),
        |world, m| {
            let mut s = world.get_resource_or_insert_with(ClosePlants::default);
            if let Some(v) = m.get_one::<String>("state") {
                s.forced = match v.as_str() {
                    "on" => Some(true),
                    "off" => Some(false),
                    _ => None,
                };
                return Ok(format!("close plants: {v} from the next frame"));
            }
            Ok(match s.level {
                Some(l) => format!(
                    "close plants on (range {:.0} m, at most {} trees, shadows within {:.0} m{}): radius {:.1} m, shadows {:.1} m, {} trees drawn close of {} within reach, {} meshes with {} trees",
                    l.range_m,
                    l.max_trees,
                    l.shadow_m,
                    match s.forced {
                        Some(true) => ", forced on",
                        _ => "",
                    },
                    s.r_m,
                    s.shadow_m,
                    s.drawn,
                    s.candidates,
                    s.meshes,
                    s.mesh_trees
                ),
                None => format!(
                    "close plants off{}",
                    match s.forced {
                        Some(false) => " (forced)",
                        _ => "",
                    }
                ),
            })
        },
    ));
}

#[cfg(test)]
mod tests;
