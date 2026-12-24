//! The near houses of a phone's tiles, made near a camera only (spec 10G
//! *Where a phone's memory goes*).
//!
//! A tile's houses come in three levels ([`crate::houses`]); the near one,
//! windows, sills, eaves and all, is drawn up to 400 m from the centre of
//! its 250 m chunk. Made with the tile, it was the most of a village: 16 MB
//! on the heap while the tile waited, and 30 of 82 MB on the GPU for two
//! tiles whose near houses mostly stood too far away to be drawn (Black
//! Forest, 2026-12-23). A phone's tile ([`crate::package::TileLook::lean`])
//! keeps the buildings and their styles instead ([`NearHouses`]), and
//! [`lazy_houses`] makes a chunk's mesh before a camera can see it and
//! drops it when none can any more. What is drawn is the same.

use std::sync::Arc;

use bevy::camera::visibility::VisibilityRange;
use bevy::prelude::*;

use crate::building_material::BuildingMaterial;
use crate::houses::NearHouses;
use crate::late::LateCommands;
use crate::package::{TileBuildPace, TileStreamer};

/// A chunk whose range ends this near is made at once, in this frame.
pub const NOW_M: f32 = 15.0;
/// One this near is made ahead, a chunk a frame.
pub const AHEAD_M: f32 = 90.0;
/// Its mesh goes when a camera is this far beyond its range.
pub const DROP_M: f32 = 170.0;
/// How many frames after a tile that was not there before its near houses
/// come. A tile's meshes are on the heap twice in its own frame (the mesh
/// and the copy on its way to the graphics card): with the near houses in
/// it too, a dense village was the fullest moment of the page (Black
/// Forest, 219 MB of heap, 2026-12-24). A tile built again gets them in its
/// first frame: its houses were drawn a frame ago.
pub const AFTER_TILE_FRAMES: u8 = 2;

/// A near chunk of a tile's houses, on its entity (which has the chunk's
/// place and visibility range); [`lazy_houses`] gives it its mesh.
#[derive(Component)]
pub struct LazyHouses {
    pub houses: Arc<NearHouses>,
    pub chunk: usize,
    /// Frames until it may be made, with this one ([`AFTER_TILE_FRAMES`]).
    pub wait: u8,
    /// The houses' material; without it the tile's vertex-coloured one.
    pub material: Result<Handle<BuildingMaterial>, Handle<StandardMaterial>>,
}

/// What [`lazy_houses`] does with a chunk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HouseStep {
    Now,
    Ahead,
    Drop,
    Keep,
}

/// The step for a camera `d` m from a chunk drawn up to `end` m, with or
/// without its mesh.
pub fn step(d: f32, end: f32, built: bool) -> HouseStep {
    match built {
        true if d > end + DROP_M => HouseStep::Drop,
        false if d <= end + NOW_M => HouseStep::Now,
        false if d <= end + AHEAD_M => HouseStep::Ahead,
        _ => HouseStep::Keep,
    }
}

/// Makes and drops the near chunks around the cameras and the rider (after
/// a teleport the camera follows a frame later). It runs after the tiles'
/// upload: a tile built again has its near houses in its first frame, a new
/// one [`AFTER_TILE_FRAMES`] later.
#[allow(clippy::type_complexity, clippy::too_many_arguments)] // a Bevy system
pub(crate) fn lazy_houses(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    cameras: Query<(&Camera, &GlobalTransform), With<Camera3d>>,
    view: Option<Res<crate::RideView>>,
    pace: Option<Res<TileBuildPace>>,
    mut streamer: ResMut<TileStreamer>,
    mut chunks: Query<(
        Entity,
        &mut LazyHouses,
        &Transform,
        &VisibilityRange,
        Has<Mesh3d>,
        Option<&ChildOf>,
    )>,
    tiles: Query<&Transform, Without<LazyHouses>>,
) {
    if chunks.is_empty() {
        return;
    }
    let eyes = crate::tile_swap::eyes(&cameras);
    let rider = view
        .as_deref()
        .and_then(crate::package::rider_position)
        .map(|p| Vec2::new(p[0] as f32, p[1] as f32));
    let mut now = Vec::new();
    let mut ahead: Option<(f32, Entity)> = None;
    for (e, mut lazy, at, range, built, parent) in &mut chunks {
        if lazy.wait > 0 {
            lazy.wait -= 1;
            if lazy.wait > 0 {
                continue;
            }
        }
        // From the tile's own transform: the global one of a tile that came
        // in this frame is not there yet.
        let tile = parent.and_then(|p| tiles.get(p.parent()).ok());
        let at = tile.map_or(at.translation, |t| t.transform_point(at.translation));
        let d = crate::tile_swap::nearest(&eyes, at)
            .min(rider.map_or(f32::INFINITY, |p| p.distance(at.xz())));
        match step(d, range.end_margin.end, built) {
            HouseStep::Now => now.push(e),
            HouseStep::Ahead if ahead.is_none_or(|a| d < a.0) => ahead = Some((d, e)),
            HouseStep::Drop => {
                commands.entity(e).try_remove::<(
                    Mesh3d,
                    MeshMaterial3d<BuildingMaterial>,
                    MeshMaterial3d<StandardMaterial>,
                )>();
            }
            HouseStep::Ahead | HouseStep::Keep => {}
        }
    }
    if now.is_empty() {
        now.extend(ahead.map(|(_, e)| e));
    }
    if now.is_empty() {
        return;
    }
    // Their upload, too, is off the heap before the next tile is built.
    streamer.settle_again(pace.as_deref().copied().unwrap_or_default());
    for e in now {
        let Ok((_, lazy, ..)) = chunks.get(e) else {
            continue;
        };
        let mesh = lazy.houses.part(lazy.chunk).mesh.mesh();
        let mesh = Mesh3d(crate::mesh_kind::add(&mut meshes, mesh, "houses near"));
        let mut e = commands.entity(e);
        match lazy.material.clone() {
            Ok(m) => e.late_insert("houses", (mesh, MeshMaterial3d(m))),
            Err(m) => e.late_insert("houses", (mesh, MeshMaterial3d(m))),
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A chunk has its mesh before it is drawn and until it no longer is,
    /// and standing at an edge never makes and drops it in turns.
    #[test]
    fn a_chunk_is_there_wherever_it_is_drawn() {
        let end = 400.0;
        for d in 0..1000 {
            let d = d as f32;
            let (without, with) = (step(d, end, false), step(d, end, true));
            if d <= end {
                assert_eq!((without, with), (HouseStep::Now, HouseStep::Keep));
            }
            if with == HouseStep::Drop {
                assert_eq!(without, HouseStep::Keep, "{d}: not made again");
                assert!(d > end + AHEAD_M + 50.0);
            }
        }
        assert_eq!(step(end + 50.0, end, false), HouseStep::Ahead);
        assert_eq!(step(f32::INFINITY, end, true), HouseStep::Drop);
    }
}
