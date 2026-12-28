//! The tiles round a loaded ride's start, built on the loading thread
//! (spec 3.2.8 stage 10, [`ocw_render::tiles_ahead`]).

use bevy::prelude::*;
use ocw_render::tiles_ahead::{self, Looks};

use super::setup::RideSetup;

/// Builds them into `setup.tiles` (nothing without a renderer, a package,
/// or on a route with off-road parts: its tiles keep the lane free only
/// once the ride says where it is).
pub(super) fn build(looks: Option<&Looks>, setup: &mut RideSetup) {
    let (Some(looks), Some(w)) = (looks, setup.world.as_ref()) else {
        return;
    };
    let off_road = (setup.free.as_ref())
        .and_then(|f| f.plan.as_ref())
        .is_some_and(|p| !p.tracks.is_empty());
    if off_road {
        return;
    }
    super::progress::step("building the surroundings");
    let at = match &setup.free {
        Some(f) => f.net.geometry(f.start.edge).point_at(f.start.offset_m),
        None => setup.route.sample(0.0).position,
    };
    let (lat, lon) = w.projection.unproject([at[0], at[2]]);
    let zone = ocw_client::sky::position_zone_id(Some((lat, lon)))
        .and_then(|id| ocw_sky::Zone::get(&id).ok())
        .unwrap_or_else(ocw_sky::Zone::utc);
    let now = ocw_worldstore::now_unix_s() * 1000;
    let sky = ocw_sky::Sky::at(now, &zone, (lat, lon), 0.0);
    let started = std::time::Instant::now();
    let tiles = tiles_ahead::build(looks, &w.render, at, sky);
    info!(
        "{} tiles round the start built ahead in {:.0} ms",
        tiles.len(),
        started.elapsed().as_secs_f64() * 1e3
    );
    setup.tiles = Some(tiles);
}
