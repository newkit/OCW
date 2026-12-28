//! The tiles round a ride's start, built before the ride is there (spec
//! 3.2.8 stage 10).
//!
//! The first frame of a ride builds the nine tiles round the rider at once
//! ([`crate::package::stream_tiles`]): 2.1 s on marge at Puerto de la Cruz
//! in which the window stood still. [`build`] does that work on the thread
//! that loads the ride, with the same system on a small world of its own;
//! [`give`] hands the finished meshes to the ride's first frame. A tile
//! built for another season, other settings of the picture or another world is
//! not used: that frame builds it then, as before.

use std::sync::Arc;

use bevy::ecs::system::RunSystemOnce;
use bevy::prelude::*;
use ocw_core::RiderId;
use ocw_world::Route;

use crate::package::{
    self, FlightRadiusMax, GroundMissing, NearTileReach, PackageWorld, PlantThinning, StreamRadius,
    TileStreamer,
};
use crate::sky::SkyView;
use crate::{RideView, RiderView};

/// The ride's render pipelines are compiled while the rider is in the
/// start room: its camera draws the warm-up's specimens
/// ([`crate::warmup`]) into the room's small picture of the ride, which
/// nobody sees. `ocw_ui::start_cover` turns it on once and off again.
#[derive(Resource, Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WarmAhead(pub bool);

/// The warm-up's light.
#[derive(Component)]
struct WarmSun;

/// Turns [`WarmAhead`] on or off: with a sun at noon and its sky, as a ride
/// has them, else the ride's camera asks for other pipelines (without
/// atmosphere and shadows). The room has its own lights and camera.
pub fn warm_ahead(world: &mut World, on: bool) {
    world.insert_resource(WarmAhead(on));
    let suns: Vec<Entity> = world
        .query_filtered::<Entity, With<WarmSun>>()
        .iter(world)
        .collect();
    for e in suns {
        world.despawn(e);
    }
    if on {
        let quality = world.get_resource::<crate::quality::RenderQuality>();
        let sun = crate::world::sun(quality.map(|q| q.0).unwrap_or_default());
        world.spawn((WarmSun, sun));
    }
    // (A ride that came meanwhile has its own.)
    if let Some(mut v) = world.get_resource_mut::<RideView>()
        && v.no_ride
    {
        // (A day in June, noon at 9 degrees east.)
        const NOON_MS: i64 = 1_781_954_640_000;
        v.sky = on.then(|| SkyView {
            sky: ocw_sky::Sky::at(NOON_MS, &ocw_sky::Zone::utc(), (47.0, 9.0), 0.0),
            hud: String::new(),
        });
    }
}

/// What the renderer's settings say of a tile's look, taken from the app
/// when the load begins. `None` without a renderer (headless tests).
#[derive(Clone)]
pub struct Looks {
    library: Option<crate::materials::MaterialLibrary>,
    quality: Option<crate::quality::RenderQuality>,
    thinning: Option<PlantThinning>,
    radius: Option<StreamRadius>,
    reach: Option<NearTileReach>,
    flight: Option<FlightRadiusMax>,
    seasons: bool,
    observed: Option<ocw_sky::season::SnowObservation>,
}

impl Looks {
    pub fn of(world: &World) -> Option<Self> {
        world.get_resource::<TileStreamer>()?;
        // (A phone builds its tiles between the frames instead.)
        if world.contains_resource::<package::TileBuildPace>() {
            return None;
        }
        let seasons = world.get_resource::<crate::season::SeasonCache>()?;
        Some(Self {
            library: world.get_resource().cloned(),
            quality: world.get_resource().copied(),
            thinning: world.get_resource().copied(),
            radius: world.get_resource().copied(),
            reach: world.get_resource().copied(),
            flight: world.get_resource().copied(),
            seasons: seasons.enabled,
            observed: seasons.observed,
        })
    }

    /// Whether the plants are drawn the same now: the rider may have
    /// changed the picture's settings since. (The material library and the
    /// season are the streamer's own question.)
    fn same_plants(&self, world: &World) -> bool {
        self.quality == world.get_resource().copied()
            && self.thinning == world.get_resource().copied()
            && self.observed
                == (world.get_resource::<crate::season::SeasonCache>()).and_then(|s| s.observed)
    }
}

/// The built tiles of one ride's start.
pub struct TilesAhead {
    streamer: TileStreamer,
    looks: Looks,
    set: Arc<ocw_world::world_set::WorldSet>,
}

impl TilesAhead {
    /// How many tiles are built.
    pub fn len(&self) -> usize {
        self.streamer.built_ahead()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// Builds the tiles round `at` (home metres) of `world` under `sky`; takes
/// as long as it takes: never on the app's own thread.
pub fn build(looks: &Looks, world: &PackageWorld, at: [f64; 3], sky: ocw_sky::Sky) -> TilesAhead {
    let route = Route::from_points(
        "start",
        "start",
        vec![at, [at[0] + 1.0, at[1], at[2]]],
        false,
        6.0,
    );
    let mut w = World::new();
    if let Ok(route) = route {
        let mut view = RideView::new(route);
        view.riders.push(standing());
        view.sky = Some(SkyView {
            sky,
            hud: String::new(),
        });
        let mut seasons = crate::season::SeasonCache::new();
        seasons.enabled = looks.seasons;
        seasons.observed = looks.observed;
        w.insert_resource(view);
        w.insert_resource(world.clone());
        w.insert_resource(seasons);
        w.init_resource::<TileStreamer>();
        w.init_resource::<GroundMissing>();
        w.init_resource::<crate::camera::CameraObstacles>();
        w.init_resource::<crate::flight_world::FlightObstacles>();
        put(&mut w, looks.library.clone());
        put(&mut w, looks.quality);
        put(&mut w, looks.thinning);
        put(&mut w, looks.radius);
        put(&mut w, looks.reach);
        put(&mut w, looks.flight);
        if let Err(e) = w.run_system_once(package::stream_tiles) {
            warn!("the tiles round the start are not built ahead: {e}");
        }
    }
    let mut streamer = w.remove_resource::<TileStreamer>().unwrap_or_default();
    streamer.keep_built();
    TilesAhead {
        streamer,
        looks: looks.clone(),
        set: world.set.clone(),
    }
}

fn put<R: Resource>(w: &mut World, r: Option<R>) {
    if let Some(r) = r {
        w.insert_resource(r);
    }
}

/// The rider at the start.
fn standing() -> RiderView {
    RiderView {
        id: RiderId(0),
        name: String::new(),
        state: Default::default(),
        power_w: 0.0,
        cadence_rpm: None,
        heart_rate_bpm: None,
        is_local: true,
        bike: Default::default(),
        look: None,
        parts: Vec::new(),
        crash: None,
        wobble: 0.0,
        damage: None,
        cue: Default::default(),
        signs: Default::default(),
    }
}

/// The ride's world is new ([`crate::rebuild_scene`] ran): its first frame
/// takes the tiles of `ahead`, if they are of the same world.
pub fn give(world: &mut World, ahead: TilesAhead) {
    let same = world
        .get_resource::<PackageWorld>()
        .is_some_and(|w| Arc::ptr_eq(&w.set, &ahead.set));
    if same && !ahead.looks.same_plants(world) {
        info!("the tiles round the start are built anew: the picture's settings changed");
    } else if same && let Some(mut s) = world.get_resource_mut::<TileStreamer>() {
        *s = ahead.streamer;
    }
}
