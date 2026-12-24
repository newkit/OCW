//! What the app holds in memory (spec 11.4.2 S9 *World switch frees the
//! old world*): entities, the asset stores' counts and main-world bytes,
//! and how many world sets and home packages are still alive – the current
//! one plus any a world switch failed to free. `perf memory` prints it in
//! both apps; the world-switch tests count with it.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Weak};

use bevy::asset::Asset;
use bevy::prelude::*;
use ocw_world::WorldSet;
use ocw_world::package::WorldPackage;

use crate::package::PackageWorld;

/// The world sets and home packages the app has ridden, as weak links:
/// alive ones beyond the current are what a switch left behind.
#[derive(Resource, Default)]
pub struct WorldTrail {
    sets: Vec<Weak<WorldSet>>,
    homes: Vec<Weak<WorldPackage>>,
}

impl WorldTrail {
    /// Notes the current world (once per distinct set / home package).
    pub fn note(&mut self, set: &Arc<WorldSet>) {
        self.sets.retain(|w| w.strong_count() > 0);
        self.homes.retain(|w| w.strong_count() > 0);
        if !self
            .sets
            .iter()
            .any(|w| std::ptr::eq(w.as_ptr(), Arc::as_ptr(set)))
        {
            self.sets.push(Arc::downgrade(set));
        }
        if let Some(home) = set.home().package()
            && !self
                .homes
                .iter()
                .any(|w| std::ptr::eq(w.as_ptr(), Arc::as_ptr(home)))
        {
            self.homes.push(Arc::downgrade(home));
        }
    }

    /// World sets still alive (the current one included).
    pub fn sets_alive(&self) -> usize {
        self.sets.iter().filter(|w| w.strong_count() > 0).count()
    }

    /// Home packages still alive (the current one included).
    pub fn homes_alive(&self) -> usize {
        self.homes.iter().filter(|w| w.strong_count() > 0).count()
    }
}

/// Notes each world the app rides ([`WorldTrail`]).
pub fn note_world(pw: Option<Res<PackageWorld>>, mut trail: ResMut<WorldTrail>) {
    if let Some(pw) = pw
        && pw.is_changed()
    {
        trail.note(&pw.set);
    }
}

/// One asset store: the assets in it and the bytes still in the main world
/// (meshes and images uploaded for the render world only have none).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Store {
    pub count: usize,
    pub bytes: usize,
}

/// What the app holds now.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Census {
    pub entities: usize,
    /// Entities of the ride's world ([`crate::world::SceneEntity`]).
    pub scene: usize,
    pub meshes: Store,
    pub images: Store,
    /// Every material store: standard, terrain, road, building, far,
    /// water, gear, see-through, vehicle.
    pub materials: usize,
    /// World sets and home packages alive (the current one included).
    pub world_sets: usize,
    pub home_packages: usize,
    /// Meshes in the kind table ([`crate::mesh_kind`]).
    pub mesh_kinds: usize,
    /// The render world: the mesh allocator's slabs (count, bytes) and the
    /// GPU textures and buffers Bevy holds (bytes now, the peak; the
    /// vendored `gpu_allocated` sums), 0 without a render world.
    pub slabs: u64,
    pub slab_bytes: u64,
    pub gpu_bytes: u64,
    pub gpu_peak_bytes: u64,
}

static SLABS: AtomicU64 = AtomicU64::new(0);
static SLAB_BYTES: AtomicU64 = AtomicU64::new(0);

/// The slabs of one kind (vertex data of a stride, indices of a size).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SlabUse {
    /// "vertex 28", "index 2", …
    pub kind: String,
    pub slabs: u64,
    pub bytes: u64,
    /// The bytes meshes use in them; the rest is room.
    pub used: u64,
}

/// The slabs by kind as last read (every [`SLAB_READ_FRAMES`] frames: the
/// sum walks every mesh).
static SLAB_USES: std::sync::Mutex<Vec<SlabUse>> = std::sync::Mutex::new(Vec::new());
const SLAB_READ_FRAMES: u32 = 60;

/// The mesh allocator's slabs by kind, largest first.
pub fn slab_uses() -> Vec<SlabUse> {
    SLAB_USES.lock().map(|u| u.clone()).unwrap_or_default()
}

/// Sums `(kind, bytes, used)` slabs by kind, largest first.
fn sum_slabs(slabs: impl IntoIterator<Item = (String, u64, u64)>) -> Vec<SlabUse> {
    let mut by: std::collections::BTreeMap<String, SlabUse> = Default::default();
    for (kind, bytes, used) in slabs {
        let s = by
            .entry(kind.clone())
            .or_insert_with(|| SlabUse { kind, ..default() });
        s.slabs += 1;
        s.bytes += bytes;
        s.used += used;
    }
    let mut out: Vec<SlabUse> = by.into_values().collect();
    out.sort_by_key(|s| std::cmp::Reverse(s.bytes));
    out
}

/// One line per kind for the console.
pub fn slab_lines(uses: &[SlabUse]) -> String {
    let mb = |b: u64| b as f64 / (1024.0 * 1024.0);
    uses.iter()
        .map(|s| {
            format!(
                "{}: {} slabs, {:.1} MB, {:.1} MB used",
                s.kind,
                s.slabs,
                mb(s.bytes),
                mb(s.used)
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The mesh allocator's slabs, read in the render world.
fn read_slabs(
    allocator: Res<bevy::render::mesh::allocator::MeshAllocator>,
    mut frames: Local<u32>,
) {
    use bevy::render::slab_allocator::SlabItemLayout;
    SLABS.store(allocator.slab_count() as u64, Relaxed);
    SLAB_BYTES.store(allocator.slabs_size(), Relaxed);
    if (*frames).is_multiple_of(SLAB_READ_FRAMES) {
        let uses = sum_slabs(allocator.slab_uses().into_iter().map(|(l, bytes, used)| {
            let kind = format!("{:?} {}", l.class(), l.size()).to_lowercase();
            (kind, bytes, used)
        }));
        if let Ok(mut u) = SLAB_USES.lock() {
            *u = uses;
        }
    }
    *frames = frames.wrapping_add(1);
}

fn count<A: Asset>(world: &World) -> usize {
    world.get_resource::<Assets<A>>().map_or(0, Assets::len)
}

/// Counts what `world` holds.
pub fn census(world: &mut World) -> Census {
    let meshes = world
        .get_resource::<Assets<Mesh>>()
        .map_or_else(Store::default, |a| Store {
            count: a.len(),
            bytes: a
                .iter()
                .map(|(_, m)| {
                    let v: usize = m
                        .try_attributes()
                        .map(|it| it.map(|(_, v)| v.get_bytes().len()).sum())
                        .unwrap_or(0);
                    let i = m
                        .try_indices_option()
                        .ok()
                        .flatten()
                        .map_or(0, |i| match i {
                            bevy::mesh::Indices::U16(v) => v.len() * 2,
                            bevy::mesh::Indices::U32(v) => v.len() * 4,
                        });
                    v + i
                })
                .sum(),
        });
    let images = world
        .get_resource::<Assets<Image>>()
        .map_or_else(Store::default, |a| Store {
            count: a.len(),
            bytes: a
                .iter()
                .map(|(_, i)| i.data.as_ref().map_or(0, Vec::len))
                .sum(),
        });
    let materials = count::<StandardMaterial>(world)
        + count::<crate::ground::TerrainMaterial>(world)
        + count::<crate::road_material::RoadMaterial>(world)
        + count::<crate::building_material::BuildingMaterial>(world)
        + count::<crate::far_terrain::FarMaterial>(world)
        + count::<crate::water::WaterMaterial>(world)
        + count::<crate::tunnel_material::TunnelLitMaterial>(world)
        + count::<crate::gear::GearMaterial>(world)
        + count::<crate::see_through::SeeThroughMaterial>(world)
        + count::<crate::traffic::models::VehicleMaterial>(world);
    let scene = world
        .query_filtered::<(), With<crate::world::SceneEntity>>()
        .iter(world)
        .count();
    // The world ridden now counts even if it came this frame.
    if let Some(set) = world
        .get_resource::<PackageWorld>()
        .map(|pw| pw.set.clone())
    {
        world.get_resource_or_init::<WorldTrail>().note(&set);
    }
    let (world_sets, home_packages) = world
        .get_resource::<WorldTrail>()
        .map_or((0, 0), |t| (t.sets_alive(), t.homes_alive()));
    let gpu = bevy::render::render_resource::gpu_allocated();
    Census {
        entities: world.entities().count_spawned() as usize,
        scene,
        meshes,
        images,
        materials,
        world_sets,
        home_packages,
        mesh_kinds: crate::mesh_kind::tagged(),
        slabs: SLABS.load(Relaxed),
        slab_bytes: SLAB_BYTES.load(Relaxed),
        gpu_bytes: gpu.total_bytes(),
        gpu_peak_bytes: gpu.peak_bytes,
    }
}

/// One line for the console and the log.
pub fn census_line(c: &Census) -> String {
    let mb = |b: usize| b as f64 / (1024.0 * 1024.0);
    format!(
        "entities {} (world {}), meshes {} ({:.0} MB in RAM), images {} ({:.0} MB), materials {}, world sets alive {}, home packages alive {}, mesh kinds {}; GPU allocated {:.0} MB (peak {:.0} MB), mesh slabs {} ({:.0} MB)",
        c.entities,
        c.scene,
        c.meshes.count,
        mb(c.meshes.bytes),
        c.images.count,
        mb(c.images.bytes),
        c.materials,
        c.world_sets,
        c.home_packages,
        c.mesh_kinds,
        mb(c.gpu_bytes as usize),
        mb(c.gpu_peak_bytes as usize),
        c.slabs,
        mb(c.slab_bytes as usize),
    )
}

pub struct MemoryPlugin;

impl Plugin for MemoryPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<WorldTrail>()
            .add_systems(Last, note_world)
            .add_systems(
                Last,
                crate::mesh_kind::forget_removed
                    .run_if(resource_exists::<Messages<AssetEvent<Mesh>>>),
            );
        if let Some(render) = app.get_sub_app_mut(bevy::render::RenderApp) {
            render.add_systems(
                bevy::render::Render,
                read_slabs
                    .in_set(bevy::render::RenderSystems::Cleanup)
                    .run_if(resource_exists::<bevy::render::mesh::allocator::MeshAllocator>),
            );
        }
    }
}
