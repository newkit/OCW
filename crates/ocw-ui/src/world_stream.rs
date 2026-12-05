//! What both apps do with the tiles of a streamed world as they come and
//! go (spec 4.5, 14 Phase 10 B2 in the browser, 4.7.4 S-1 on the
//! desktop): the ride's road feel and street lamp poles get the resident
//! tiles, and the renderer's world set the new package.

use std::sync::Arc;

use bevy::prelude::*;
use ocw_render::package::PackageWorld;
use ocw_world::WorldPackage;
use ocw_world::package::TileKey;

/// The street lamps' poles are placed for the resident tiles within this
/// ring around the rider's tile (the 3 × 3 a phone meshes), and only
/// while the own rider is in wild mode: a pole is only hit there, and
/// placing them needs the junctions of their roads, which stay in memory
/// (v5.64: all 49 resident tiles of Liechtenstein took 14 MB more heap).
pub const LAMP_RING: i32 = 1;

/// The resident tiles the ride's road feel does not have yet (spec Phase 8
/// Q12): the server and the prediction share the map, so both feel them
/// from the same tick on.
pub fn feel_tiles(feel: Option<&ocw_world::road_feel::RoadFeelMap>, pkg: &WorldPackage) {
    let Some(feel) = feel else {
        return;
    };
    for (key, tile) in &pkg.tiles {
        if !feel.has_tile(*key) {
            feel.add_tile(tile);
        }
    }
}

/// Drops every streamed pole (the own rider is back on the road).
pub fn drop_lamp_tiles(obstacles: Option<&ocw_world::obstacles::WorldObstacles>) {
    if let Some(o) = obstacles
        && !o.streamed_lamp_tiles().is_empty()
    {
        o.sync_streamed_lamps(&[], |_| Vec::new());
    }
}

/// The street lamps' poles of the resident tiles near `centre`
/// (package metres; [`LAMP_RING`], spec 14 Phase 12 K3; `None`: all
/// resident tiles): the tiles that came are placed as the renderer places
/// their lamps (`ocw_render::street_lamps::placed_lamps`, with the
/// package's cached junctions), those that went are dropped – the local
/// server and the prediction share the obstacles, so both have them from
/// the same tick.
pub fn lamp_tiles(
    obstacles: Option<&ocw_world::obstacles::WorldObstacles>,
    pkg: &Arc<WorldPackage>,
    centre: Option<[f64; 2]>,
) {
    let Some(o) = obstacles else {
        return;
    };
    let size = f64::from(pkg.tile_size_m);
    let wanted: Vec<TileKey> = pkg
        .tiles
        .keys()
        .copied()
        .filter(|k| centre.is_none_or(|c| k.ring(TileKey::containing(c, size)) <= LAMP_RING))
        .collect();
    // The junctions only when a tile is placed (the renderer's, cached).
    let junctions = std::cell::OnceCell::new();
    let (placed, dropped) = o.sync_streamed_lamps(&wanted, |key| {
        let j = junctions.get_or_init(|| ocw_render::junction_mesh::package_junctions(pkg));
        ocw_render::street_lamps::placed_lamps(pkg, key, j.as_deref())
    });
    if placed + dropped > 0 {
        debug!(
            "world obstacles: street lamps of {placed} tiles placed, {dropped} dropped; {} poles, {} KB",
            o.lamp_count(),
            o.approx_bytes() / 1024
        );
    }
}

/// New resident tiles of member `member` for the renderer (no re-mesh of
/// the tiles already there; the far terrain is rebuilt from them unless
/// the member has its coarse far level), the ride's road feel and the
/// trees off the road; the ground and sidewalk resources follow.
pub fn publish(
    world: &mut World,
    member: usize,
    pkg: Arc<WorldPackage>,
    feel: Option<&ocw_world::road_feel::RoadFeelMap>,
    woods: Option<&ocw_world::woods::Woods>,
) {
    feel_tiles(feel, &pkg);
    let Some(mut pw) = world.get_resource_mut::<PackageWorld>() else {
        return;
    };
    if let Some(w) = woods {
        w.set_package(pkg.clone());
    }
    Arc::make_mut(&mut pw.set).set_streamed(member, Some(pkg));
    let ground = pw.ground();
    let pavement = pw.pavement();
    world.insert_resource(ground);
    world.insert_resource(pavement);
}
