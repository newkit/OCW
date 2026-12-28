//! A tile built again while it is on screen (spec 4.6.1 *A replaced tile
//! stays until the new one is drawn*): the season or the world date moved
//! on, the lanes through the fields changed, a package came or went.
//!
//! A tile's terrain, roads and houses come with their meshes, but its
//! plants, ground detail and close trees are recipes whose meshes are
//! built near a camera only (`vegetation::lazy_plants`,
//! `close_plants::close_plants`, `ground_detail::lazy_ground`). Replaced at
//! once, the new tile stood without its trees for a frame and without its
//! ground detail for many (seen 2026-12-22). So the new tile is spawned
//! **hidden** ([`IncomingTile`]) beside the old one, its lazy meshes are
//! built ahead on the task pool a few a frame, and when everything a
//! camera sees of it has its mesh, [`finish_swaps`] shows it and despawns
//! the old one **in the same frame**: nothing missing, nothing twice.

use bevy::platform::time::Instant;
use bevy::prelude::*;
use std::time::Duration;

use crate::close_plants::ClosePlants;
use crate::ground::TerrainMaterial;
use crate::ground_detail::{GroundChunks, GroundDetailMaterials, GroundDetailSettings, LazyGround};
use crate::package::{MemoryHeadroom, TileStreamer};
use crate::vegetation::{FAR_HEADROOM_BYTES, LazyPlants, LazyStep};

/// Tiles handed over at a time: each is in memory twice meanwhile (a
/// phone's [`crate::package::TileBuildPace`] allows one).
pub const MAX_SWAPS: usize = 2;
/// The new tile is shown after this long whatever is still missing (a
/// build that never comes must not keep the old season).
/// The tests run many apps at once on busy machines, where a build may
/// take longer than that: they wait for it (two of them failed now and then).
pub const SWAP_TIMEOUT: Duration = Duration::from_secs(if cfg!(test) { 600 } else { 10 });

/// A rebuilt tile that is still hidden, on its parent entity.
#[derive(Component, Debug, Clone, Copy)]
pub struct IncomingTile {
    /// The old tile it takes the place of.
    pub replaces: Entity,
}

/// The old tile of a rebuilt one, drawn until the new one is ready.
pub(crate) struct Swap {
    pub old: Entity,
    /// Its terrain material (follows the level blend like the others).
    pub old_terrain: Option<Handle<TerrainMaterial>>,
    started: Instant,
    /// The new tile was there in an earlier frame (its chunks have their
    /// global positions since that frame's end).
    placed: bool,
}

impl Swap {
    pub fn new(old: Entity, old_terrain: Option<Handle<TerrainMaterial>>) -> Self {
        Self {
            old,
            old_terrain,
            started: Instant::now(),
            placed: false,
        }
    }
}

/// Whether the memory guard leaves room to hold a tile of `cost` bytes
/// twice; without it the new tile replaces the old one at once (a phone
/// near its budget: a frame without plants rather than a killed page).
pub fn room_for_both(headroom: Option<u64>, cost: u64) -> bool {
    headroom.is_none_or(|left| left >= FAR_HEADROOM_BYTES.max(cost))
}

/// The positions of the active 3D cameras.
pub(crate) fn eyes(cameras: &Query<(&Camera, &GlobalTransform), With<Camera3d>>) -> Vec<Vec3> {
    cameras
        .iter()
        .filter(|(c, _)| c.is_active)
        .map(|(_, g)| g.translation())
        .collect()
}

/// The distance from `at` to the nearest of `eyes`.
pub(crate) fn nearest(eyes: &[Vec3], at: Vec3) -> f32 {
    eyes.iter()
        .map(|p| p.distance(at))
        .fold(f32::INFINITY, f32::min)
}

/// Shows each rebuilt tile whose plants, close trees and ground detail near
/// the cameras all have their meshes, and despawns its old one (after the
/// systems that build them, in the same frame).
#[allow(clippy::too_many_arguments, clippy::type_complexity)] // a Bevy system
pub(crate) fn finish_swaps(
    mut commands: Commands,
    mut streamer: ResMut<TileStreamer>,
    cameras: Query<(&Camera, &GlobalTransform), With<Camera3d>>,
    children: Query<&Children>,
    plants: Query<(&GlobalTransform, &LazyPlants, Has<Mesh3d>)>,
    ground: Query<(
        &GlobalTransform,
        &LazyGround,
        Has<crate::ground_plants::RealPlants>,
        Has<MeshMaterial3d<crate::ground_plants::GroundPlantMaterial>>,
    )>,
    far_ground: Query<(&GlobalTransform, &GroundChunks)>,
    close: Option<Res<ClosePlants>>,
    quality: Option<Res<crate::quality::RenderQuality>>,
    (settings, ground_materials, real_plants): (
        Option<Res<GroundDetailSettings>>,
        Option<Res<GroundDetailMaterials>>,
        Option<Res<crate::ground_plants::GroundPlants>>,
    ),
    headroom: Option<Res<MemoryHeadroom>>,
) {
    if streamer.swaps.is_empty() {
        return;
    }
    let eyes = eyes(&cameras);
    let preset = quality.map(|q| q.0).unwrap_or_default();
    // How far the ground detail is drawn (0: none of it is built).
    let ground_m = match (settings, ground_materials) {
        (Some(s), Some(_)) => crate::ground_detail::level(&preset, &s).1,
        _ => 0.0,
    };
    let plants_m = real_plants.map_or(0.0, |p| p.range(&preset));
    let room = room_for_both(headroom.and_then(|h| h.0), 0);
    let waits = |e: Entity| {
        if let Ok((g, lazy, built)) = plants.get(e) {
            let d = nearest(&eyes, g.translation());
            let wanted = !lazy.capped && lazy.step(d, false) != LazyStep::Keep;
            return wanted && !built || close.as_ref().is_some_and(|c| c.waits(e));
        }
        if let Ok((g, lazy, real, plants)) = ground.get(e) {
            let d = nearest(&eyes, g.translation());
            return match lazy.built {
                None => d < ground_m,
                // Its real plants near the camera (spec 4.6.2).
                Some(_) => plants && !real && crate::ground_plants::within(d, plants_m),
            };
        }
        if let Ok((g, list)) = far_ground.get(e) {
            return list.any_within(g, &eyes, ground_m);
        }
        false
    };
    let TileStreamer { swaps, loaded, .. } = &mut *streamer;
    swaps.retain(|id, swap| {
        let new = loaded.get(id).copied();
        if !std::mem::replace(&mut swap.placed, true) {
            return true;
        }
        let ready = || {
            new.and_then(|e| children.get(e).ok())
                .is_none_or(|c| !c.iter().any(&waits))
        };
        if room && swap.started.elapsed() < SWAP_TIMEOUT && !ready() {
            return true;
        }
        if let Some(e) = new {
            commands
                .entity(e)
                .try_insert(Visibility::Inherited)
                .try_remove::<IncomingTile>();
        }
        commands.entity(swap.old).try_despawn();
        false
    });
}
