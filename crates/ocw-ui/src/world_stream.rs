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
/// from the same tick on. The tiles that left the package go (as on the
/// lean server): before, every tile a long ride passed stayed in the map.
pub fn feel_tiles(feel: Option<&ocw_world::road_feel::RoadFeelMap>, pkg: &WorldPackage) {
    let Some(feel) = feel else {
        return;
    };
    feel.retain(|k| pkg.tiles.contains_key(&k));
    for (key, tile) in &pkg.tiles {
        if !feel.has_tile(*key) {
            feel.add_tile(tile);
        }
    }
}

/// The ride's ground map has the tiles of `pkg` (the resident tiles near
/// the rider): the new ones are added, those that left go – before, every
/// tile a long ride passed stayed in the map.
pub fn ground_tiles(ground: Option<&ocw_world::ground::GroundMap>, pkg: &WorldPackage) {
    if let Some(g) = ground {
        g.retain(|k| pkg.tiles.contains_key(&k));
        g.add_package_tiles(pkg);
    }
}

/// Makes the ride's obstacles and leaf map take the resident tiles'
/// details ([`detail_tiles`]) when `on` – the base of a grid zone whose
/// tiles carry them (spec 4.7.4 Q11 (a),
/// `StreamedPackage::carries_tile_details`).
pub fn stream_tile_details(net: Option<&ocw_world::RoadNetwork>, on: bool) {
    let Some(net) = net.filter(|_| on) else {
        return;
    };
    if let Some(o) = net.obstacles() {
        o.set_streamed_details(true);
    }
    if let Some(l) = net.leaves() {
        l.set_streamed_tiles(true);
    }
}

/// The resident tiles' details for the ride (spec 4.7.4 Q11 (a): a grid
/// zone whose graph blocks hold no tile details – the buildings, railings,
/// `OBST` obstacles and the leaves on the roads come with the tiles): the
/// network's obstacles and leaf map get the tiles of `pkg` and drop those
/// that went. Nothing for a package (its base has them all).
pub fn detail_tiles(net: Option<&ocw_world::RoadNetwork>, pkg: &WorldPackage) {
    let Some(net) = net else {
        return;
    };
    let (placed, dropped) = net
        .obstacles()
        .map_or((0, 0), |o| o.sync_streamed_details(pkg));
    let (mapped, gone) = net.leaves().map_or((0, 0), |l| l.sync_streamed(pkg));
    if placed + dropped + mapped + gone > 0 {
        debug!(
            "world details: obstacles of {placed} tiles placed, {dropped} dropped; leaves of {mapped} tiles mapped, {gone} dropped"
        );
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

/// The tiles of the road ahead of the own rider (home metres; spec 4.7.4
/// *Prefetch*, shared by both apps): while flying, around the point ahead;
/// on a route (`routed`) its corridor for the reach at this speed
/// ([`ocw_worldstore::stream::schedule::ahead_m`]: 10 minutes, at least
/// 5 km); in free ride every exit of the junctions ahead for that reach.
pub fn road_ahead(
    view: &ocw_render::RideView,
    net: Option<&ocw_world::RoadNetwork>,
    routed: bool,
    centre: [f64; 2],
    tile_size_m: f64,
) -> Vec<TileKey> {
    let identity = ocw_world::world_set::Frame::IDENTITY;
    match road_ahead_work(view, net, routed, centre, tile_size_m, &identity) {
        AheadWork::Done(t) => t,
        AheadWork::Fan(f) => net.map_or_else(Vec::new, |n| f.run(n)),
    }
}

/// The road ahead ([`road_ahead`]) in two steps: what needs the ride's
/// view now, and the walk over the junctions ahead of a free ride, which
/// may take a while (a free ride's fan for 5 km and more through the Black
/// Forest north grid took 18 ms of the desktop's frame every second,
/// 2026-12-15) and runs on the task pool there ([`AheadFan::run`]).
pub enum AheadWork {
    Done(Vec<TileKey>),
    Fan(AheadFan),
}

/// The free ride's walk over every exit of the junctions ahead.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AheadFan {
    pub edge: usize,
    pub offset_m: f64,
    pub forward: bool,
    pub reach_m: f64,
    pub tile_size_m: f64,
}

impl AheadFan {
    /// The tiles of the fan's corridor on `net`.
    pub fn run(self, net: &ocw_world::RoadNetwork) -> Vec<TileKey> {
        use ocw_worldstore::stream::schedule::{CORRIDOR_M, STEP_M, corridor_tiles, junction_fan};
        let points = junction_fan(
            net,
            self.edge,
            self.offset_m,
            self.forward,
            self.reach_m,
            STEP_M,
        );
        corridor_tiles(&points, CORRIDOR_M, self.tile_size_m)
    }
}

/// [`road_ahead`]'s first step: the tiles at once, or the fan to walk.
///
/// `to_home` maps the view's metres (drawn) into the home metres of
/// `centre`, `net` and the tiles (the session's; spec 4.7.5 E3 part 2:
/// they differ after the ride frame's rebase at a zone seam).
pub fn road_ahead_work(
    view: &ocw_render::RideView,
    net: Option<&ocw_world::RoadNetwork>,
    routed: bool,
    centre: [f64; 2],
    tile_size_m: f64,
    to_home: &ocw_world::world_set::Frame,
) -> AheadWork {
    use ocw_worldstore::stream::schedule::{
        CORRIDOR_M, STEP_M, ahead_m, corridor_tiles, track_ahead,
    };
    let focus = ocw_render::flight_world::stream_focus(view);
    if let Some(a) = focus.as_ref().and_then(|f| f.ahead) {
        return AheadWork::Done(corridor_tiles(
            &[to_home.apply(a)],
            tile_size_m,
            tile_size_m,
        ));
    }
    let Some(local) = view.local() else {
        return AheadWork::Done(Vec::new());
    };
    let track = view.track(local.id);
    let d = local.state.distance;
    let reach = ahead_m(local.state.speed);
    if routed || !view.free_ride {
        let points = track_ahead(
            |s| {
                let p = track.sample(s).position;
                to_home.apply([p[0], p[2]])
            },
            d,
            reach,
            None,
            STEP_M,
        );
        return AheadWork::Done(corridor_tiles(&points, CORRIDOR_M, tile_size_m));
    }
    let Some(net) = net else {
        return AheadWork::Done(Vec::new());
    };
    let Some((edge, offset)) = net.nearest(centre) else {
        return AheadWork::Done(Vec::new());
    };
    let dir = to_home.turn(track.sample(d).direction);
    let g = net.geometry(edge);
    let (a, b) = (
        g.point_at(offset),
        g.point_at((offset + 5.0).min(g.length())),
    );
    let along = [b[0] - a[0], b[2] - a[2]];
    let forward = along[0] * dir[0] + along[1] * dir[1] >= 0.0;
    AheadWork::Fan(AheadFan {
        edge,
        offset_m: offset,
        forward,
        reach_m: reach,
        tile_size_m,
    })
}
