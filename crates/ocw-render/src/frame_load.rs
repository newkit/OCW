//! What a frame costs besides drawing (spec 11.4.2 *Upload pacing*), for
//! the frame-time recorder: the main world's and the render thread's time,
//! the meshes and textures uploaded, the mesh slabs made or grown for them
//! and the entities alive – so a slow frame's cause can be read from
//! `frames.json` instead of guessed.
//!
//! The render thread's numbers are those of the frame it finished last
//! (one behind with pipelined rendering): the main world waits for that
//! frame before it hands over the next one, so they stand in the frame
//! they made late.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use bevy::platform::time::Instant;
use bevy::prelude::*;
use bevy::render::mesh::upload_count;

/// The load of the frame (see the module docs).
#[derive(Resource, Debug, Clone, Copy, Default, PartialEq)]
pub struct FrameLoad {
    /// The main world's schedules, `First` to `Last` (ms).
    pub main_ms: f32,
    /// The render thread's preparation (uploads, bind groups, batches)
    /// and its passes with the submit and the present (ms).
    pub prepare_ms: f32,
    pub passes_ms: f32,
    /// Of the preparation: the mesh allocator (ms).
    pub alloc_ms: f32,
    /// Meshes uploaded, their and the textures' bytes.
    pub meshes: u32,
    pub mesh_bytes: u64,
    pub image_bytes: u64,
    /// Slab buffers made (new or grown) and the bytes copied into them.
    pub slab_bytes: u64,
    pub slab_copied_bytes: u64,
    /// Entities alive in the main world.
    pub entities: u32,
    /// World materials changed ([`WorldMaterialChanges`]).
    pub materials: u32,
}

/// The world materials (terrain, far terrain, roads, houses, trees, water)
/// changed since the last frame was counted. A changed material is cloned
/// into the render world, gets a new uniform buffer and bind group, and
/// every entity drawn with it is specialised again; a value that every
/// material shares belongs into [`crate::world_globals`] instead.
#[derive(Resource, Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WorldMaterialChanges(pub u32);

fn count_changes<M: Asset>(
    events: Option<MessageReader<AssetEvent<M>>>,
    mut changes: ResMut<WorldMaterialChanges>,
) {
    let Some(mut events) = events else { return };
    changes.0 += events
        .read()
        .filter(|e| matches!(e, AssetEvent::Modified { .. }))
        .count() as u32;
}

/// The systems that fill [`FrameLoad`] (Last): the recorder reads it after.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct FrameLoadSet;

#[derive(Resource, Default)]
struct MainStart(Option<Instant>);

/// The render thread's marks of the frame it is in: start, passes' start.
static MARKS: Mutex<[Option<Instant>; 2]> = Mutex::new([None; 2]);
static PREPARE_NS: AtomicU64 = AtomicU64::new(0);
static PASSES_NS: AtomicU64 = AtomicU64::new(0);

/// Named main-thread work of this frame, for the recorder's *work*
/// markers.
static WORK: Mutex<Vec<(&'static str, f32)>> = Mutex::new(Vec::new());

/// Notes that `what` took `t` of the main thread. Short work is not kept.
pub fn note_work(what: &'static str, t: std::time::Duration) {
    let ms = t.as_secs_f32() * 1000.0;
    if ms >= WORK_KEEP_MS {
        let mut w = WORK.lock().unwrap_or_else(|e| e.into_inner());
        // Nobody reads them without a recorder.
        if w.len() < 256 {
            w.push((what, ms));
        }
    }
}

const WORK_KEEP_MS: f32 = 1.0;

/// The work noted since the last call.
pub fn take_work() -> Vec<(&'static str, f32)> {
    std::mem::take(&mut *WORK.lock().unwrap_or_else(|e| e.into_inner()))
}

/// Notes the time from here to its end ([`note_work`]).
pub struct Work(&'static str, Instant);

impl Work {
    pub fn start(what: &'static str) -> Self {
        Self(what, Instant::now())
    }
}

impl Drop for Work {
    fn drop(&mut self) {
        note_work(self.0, self.1.elapsed());
    }
}

pub struct FrameLoadPlugin;

impl Plugin for FrameLoadPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<FrameLoad>()
            .init_resource::<MainStart>()
            .add_systems(First, |mut s: ResMut<MainStart>| s.0 = Some(Instant::now()))
            .init_resource::<WorldMaterialChanges>()
            .add_systems(
                Last,
                (
                    count_changes::<crate::ground::TerrainMaterial>,
                    count_changes::<crate::far_terrain::FarMaterial>,
                    count_changes::<crate::road_material::RoadMaterial>,
                    count_changes::<crate::building_material::BuildingMaterial>,
                    count_changes::<crate::see_through::SeeThroughMaterial>,
                    count_changes::<crate::water::WaterMaterial>,
                    count_changes::<crate::tunnel_material::TunnelLitMaterial>,
                )
                    .in_set(FrameLoadSet)
                    .before(read_load),
            )
            .add_systems(Last, read_load.in_set(FrameLoadSet));
        if let Some(render) = app.get_sub_app_mut(bevy::render::RenderApp) {
            use bevy::render::{Render, RenderSystems};
            render.add_systems(
                Render,
                (
                    (|| mark(0)).before(RenderSystems::ExtractCommands),
                    (|| mark(1))
                        .after(RenderSystems::Prepare)
                        .before(RenderSystems::Render),
                    finish.in_set(RenderSystems::Cleanup),
                ),
            );
        }
    }
}

fn mark(i: usize) {
    MARKS.lock().unwrap_or_else(|e| e.into_inner())[i] = Some(Instant::now());
}

fn finish() {
    let m = std::mem::take(&mut *MARKS.lock().unwrap_or_else(|e| e.into_inner()));
    if let [Some(start), Some(passes)] = m {
        PREPARE_NS.store(passes.duration_since(start).as_nanos() as u64, Relaxed);
        PASSES_NS.store(passes.elapsed().as_nanos() as u64, Relaxed);
    }
    upload_count::finish_frame();
}

fn read_load(world: &mut World) {
    let main_ms = world
        .resource::<MainStart>()
        .0
        .map_or(0.0, |t| t.elapsed().as_secs_f32() * 1000.0);
    let ms = |ns: u64| ns as f32 / 1e6;
    let u = upload_count::last();
    let materials = std::mem::take(&mut world.resource_mut::<WorldMaterialChanges>().0);
    let load = FrameLoad {
        main_ms,
        prepare_ms: ms(PREPARE_NS.load(Relaxed)),
        passes_ms: ms(PASSES_NS.load(Relaxed)),
        alloc_ms: ms(u.alloc_ns),
        meshes: u.meshes.min(u64::from(u32::MAX)) as u32,
        mesh_bytes: u.mesh_bytes,
        image_bytes: u.image_bytes,
        slab_bytes: u.slab_bytes,
        slab_copied_bytes: u.slab_copied_bytes,
        entities: world.entities().count_spawned(),
        materials,
    };
    *world.resource_mut::<FrameLoad>() = load;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_frames_main_time_and_entities_are_counted_without_a_render_world() {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins).add_plugins(FrameLoadPlugin);
        app.add_systems(Update, || {
            std::thread::sleep(std::time::Duration::from_millis(5))
        });
        app.update();
        let before = app.world().resource::<FrameLoad>().entities;
        app.world_mut().spawn_batch((0..50).map(|_| Name::new("x")));
        app.update();
        let l = *app.world().resource::<FrameLoad>();
        assert!(l.main_ms >= 5.0, "{l:?}");
        assert_eq!(l.entities, before + 50);
    }
}
