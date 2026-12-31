//! *Where I am* in the app (spec 3.2.9): the glue between the device's
//! location ([`LocationSource`]), the rules ([`ocw_client::here`]), the
//! maps the server lists, the app's way to go somewhere ([`HereHost`]) and
//! the marker in the view ([`RideView::here`]). An app without a source has
//! no icon; the browser app gives one (`apps/web/src/here.rs`).
//!
//! The place is never logged, sent or saved here: of the maps only the
//! blocks around it are read, as for a ride there.

use bevy::prelude::*;
use ocw_client::here::{
    Act, Event, Fix, Found, Here, Light, Nearest, RideNow, Target, nearest_built,
};
use ocw_client::menu::streamed::ListState;
use ocw_render::RideView;
use ocw_render::here::HereView;
use ocw_world::grid::GridBlock;
use ocw_worldstore::globe_blocks::{BlockJobs, GlobeBlocks, RoadHere};
use ocw_worldstore::names::NameView;
use ocw_worldstore::world_list::{self, ListedArea, ListedWorld, START_REACH_M};

use crate::globe_roads::GlobeBlockFetch;
use crate::world_list::StreamedWorldsMenu;

/// The device's location. It is asked only by the rider's tap on the icon
/// (the browser gives it only then); what comes waits for [`Self::poll`].
pub trait LocationSource: Send + Sync + 'static {
    fn poll(&mut self) -> Vec<Event>;
    /// Stop asking the device.
    fn stop(&mut self);
    /// The icon, the note and the question changed ([`Here::json`]).
    fn show(&mut self, json: &str);
}

/// What only the app knows.
#[derive(Resource, Clone, Copy)]
pub struct HereHost {
    /// The ride that is on; `None`: none to look from yet.
    pub ride: fn(&World) -> Option<RideNow>,
    /// Distances to the nearest road, or `None` outside the loaded ground.
    pub loaded: fn(&World, f64, f64) -> Option<Found>,
    /// Takes the rider there; the ride so far is saved first.
    pub go: fn(&mut World, &Target, bool) -> Result<(), String>,
}

/// The icon's state and its source.
#[derive(Resource)]
pub struct HereIcon {
    pub here: Here,
    source: Box<dyn LocationSource>,
    look: Option<Look>,
    shown: String,
    /// The seconds in which the rider sees the ride: the notes and the
    /// search run in them, not under the loading screen.
    now_s: f64,
}

impl HereIcon {
    pub fn new(here: Here, source: Box<dyn LocationSource>) -> Self {
        Self {
            here,
            source,
            look: None,
            shown: String::new(),
            now_s: 0.0,
        }
    }
}

/// The maps looked at for a place.
struct Look {
    fix: Fix,
    since_s: f64,
    blocks: GlobeBlocks,
    jobs: BlockJobs,
    /// The list was asked for.
    asked: bool,
    /// Off the map: the region offered, its roads being read.
    nearest: Option<Nearest>,
    /// Blocks on the edge of a map can hold only ground.
    empty: Vec<GridBlock>,
}

/// Give up on the maps after this long (s).
const LOOK_S: f64 = 25.0;

/// The systems of this module: the look-around view comes after them.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct HereSet;

pub struct HerePlugin;

impl Plugin for HerePlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(
            Update,
            (step, mark)
                .chain()
                .in_set(crate::ViewExtrasSet)
                .in_set(HereSet)
                .run_if(resource_exists::<HereIcon>)
                .run_if(resource_exists::<HereHost>),
        );
    }
}

fn step(world: &mut World) {
    let mut button = world.resource_mut::<HereIcon>();
    let events = button.source.poll();
    if events.is_empty()
        && !button.shown.is_empty()
        && matches!(button.here.light(), Light::Off | Light::Refused)
        && button.here.note().is_none()
    {
        // Waiting for a tap: no ride lookup, timers or JSON work.
        return;
    }
    let host = *world.resource::<HereHost>();
    let Some(mut icon) = world.remove_resource::<HereIcon>() else {
        return;
    };
    let units = crate::settings::units(world);
    let i = &mut icon;
    i.here.units = units;
    let ride = (host.ride)(world).filter(|_| !crate::start_cover::holds_ride(world));
    let dt = world.resource::<Time>().delta_secs_f64();
    if ride.is_some() {
        // Waiting for the browser or a map takes real seconds, even if a
        // slow frame is capped at 250 ms in the simulation. Keep the
        // capped step for the marker's movement.
        i.now_s += world
            .get_resource::<Time<Real>>()
            .map_or(dt, Time::delta_secs_f64);
    }
    let now = i.now_s;
    let mut acts = Vec::new();
    for e in events {
        if matches!(e, Event::Started | Event::Stopped) {
            i.look = None;
            // A second tap can arrive in the same frame as the answer
            // to a question. It cancels the previous watch's actions.
            acts.clear();
        }
        let act = i.here.event(e, now);
        if matches!(act, Some(Act::Stop)) {
            // Permission may also be withdrawn after an answer but
            // before the next frame. That cancels the move too.
            i.look = None;
            acts.clear();
        }
        acts.extend(act);
    }
    if let Some(ride) = &ride {
        acts.extend(i.here.tick(now, dt));
        if let Some(found) = i.look.as_mut().and_then(|l| look(world, &host, l, now)) {
            i.look = None;
            acts.extend(i.here.found(found, ride, now));
        }
    }
    for act in acts {
        match act {
            Act::Stop => {
                i.look = None;
                i.source.stop();
            }
            Act::Look(fix) => {
                i.look = Some(Look {
                    fix,
                    since_s: now,
                    blocks: GlobeBlocks::default(),
                    jobs: BlockJobs::default(),
                    asked: false,
                    nearest: None,
                    empty: Vec::new(),
                });
            }
            Act::Go { to, reload } => {
                if let Err(why) = (host.go)(world, &to, reload) {
                    i.here.failed(&why, now);
                    i.source.stop();
                }
            }
        }
    }
    let json = i.here.json();
    if json != i.shown {
        i.source.show(&json);
        i.shown = json;
    }
    world.insert_resource(icon);
}

/// The maps that are read by their graph blocks (the earth's zones).
fn by_blocks(w: &ListedWorld) -> bool {
    matches!(w.area, Some(ListedArea::Blocks { .. }))
}

/// One frame of looking at the maps.
fn look(world: &mut World, host: &HereHost, l: &mut Look, now: f64) -> Option<Found> {
    let at = l.fix;
    let loaded = (host.loaded)(world, at.lat, at.lon);
    if let Some(found @ Found::Loaded { .. }) = loaded {
        return Some(found);
    }
    if now - l.since_s > LOOK_S {
        return Some(Found::NoList);
    }
    let mut worlds: Vec<ListedWorld> = {
        let menu = &world.get_resource::<StreamedWorldsMenu>()?.0;
        let listed: Vec<_> = (menu.globe_worlds().iter())
            .filter(|w| by_blocks(w))
            .cloned()
            .collect();
        let state = matches!(menu.state, ListState::Loading);
        if listed.is_empty() {
            if l.asked && !state {
                return Some(Found::NoList);
            }
            if !l.asked {
                l.asked = true;
                if crate::world_list::refresh(world).is_err() {
                    return Some(Found::NoList);
                }
            }
            return None;
        }
        listed
    };
    if l.nearest.is_none() && world_list::locate(&worlds, at.lat, at.lon).is_none() {
        for w in &mut worlds {
            if let Some(area @ ListedArea::Blocks { .. }) = &mut w.area {
                skip_empty(area, &l.empty);
                w.routes.retain(|r| {
                    r.start
                        .is_some_and(|(lat, lon)| area.locate(lat, lon).is_some())
                });
            }
        }
        let index = crate::regions::index(world);
        match nearest_built(&worlds, index.as_deref(), at.lat, at.lon) {
            Some(n) => l.nearest = Some(n),
            None => return Some(Found::Outside(None)),
        }
    }
    // The roads there.
    let (lat, lon, reach, candidate) = match &l.nearest {
        Some(n) => {
            // Check one whole block at a time. A 6 km radius otherwise
            // touches up to nine blocks while the globe asks for four.
            let (lat, lon) = (n.to.lat, n.to.lon);
            let Some(b) = only_candidate(&mut worlds, lat, lon) else {
                return Some(Found::NoList);
            };
            (lat, lon, f64::from(b.size) * 1_500.0, Some(b))
        }
        None => (at.lat, at.lon, START_REACH_M, None),
    };
    let road = match read_roads(world, l, &worlds, lat, lon, reach) {
        Ok(RoadHere::Unknown) => return None,
        Ok(r) => r,
        Err(()) => return Some(Found::NoList),
    };
    Some(match (l.nearest.take(), road) {
        (Some(mut n), RoadHere::At { lat, lon, .. }) => {
            (n.to.lat, n.to.lon) = (lat, lon);
            n.distance_m =
                ocw_client::menu::places::distance_km((at.lat, at.lon), (lat, lon)) * 1000.0;
            Found::Outside(Some(n))
        }
        (Some(_), _) => {
            l.empty.extend(candidate);
            return None;
        }
        (None, RoadHere::At { distance_m, .. }) => Found::Built { road_m: distance_m },
        (None, _) => Found::NoRoad {
            drawn: loaded.is_some(),
        },
    })
}

fn skip_empty(area: &mut ListedArea, empty: &[GridBlock]) {
    if let ListedArea::Blocks { frame, blocks } = area {
        blocks.retain(|&[e_km, n_km, size]| {
            !empty.contains(&GridBlock {
                zone: frame.zone,
                e_km,
                n_km,
                size,
            })
        });
    }
}

/// Restrict this frame's copy of the list to the suggested block, so
/// finding no road there can never take the rider to an empty map.
fn only_candidate(worlds: &mut [ListedWorld], lat: f64, lon: f64) -> Option<GridBlock> {
    let (i, _) = world_list::locate(worlds, lat, lon)?;
    let ListedArea::Blocks { frame, blocks } = worlds[i].area.as_mut()? else {
        return None;
    };
    let p = frame.project(lat, lon);
    blocks.retain(|&[e, n, size]| {
        let b = GridBlock::at_size(frame, p, size);
        (b.e_km, b.n_km) == (e, n)
    });
    Some(GridBlock::at_size(frame, p, blocks.first()?[2]))
}

/// The blocks round the place asked for and read; `Err`: they do not come.
fn read_roads(
    world: &World,
    l: &mut Look,
    worlds: &[ListedWorld],
    lat: f64,
    lon: f64,
    reach_m: f64,
) -> Result<RoadHere, ()> {
    let i = world_list::locate(worlds, lat, lon).map_or(0, |(i, _)| i);
    let w = &worlds[i];
    for (key, r) in l.jobs.take() {
        if let Err(e) = l.blocks.feed(&key, r) {
            warn!("where I am: a map block did not come: {e}");
            return Err(());
        }
    }
    let road = l.blocks.road_near(w, lat, lon, reach_m);
    if road != RoadHere::Unknown {
        return Ok(road);
    }
    let fetch = world.get_resource::<GlobeBlockFetch>().ok_or(())?;
    let view = NameView {
        lat,
        lon,
        radius_km: reach_m / 1000.0,
        altitude_km: 1.0,
    };
    let step = (l.blocks).plan(std::slice::from_ref(w), &view, &|_| false);
    l.jobs.apply(&step);
    for a in step.fetch {
        fetch.0.request(a, l.jobs.clone());
    }
    Ok(RoadHere::Unknown)
}

/// The marker into the frame's view, in drawn metres.
fn mark(world: &mut World) {
    let fix = world.resource::<HereIcon>().here.marker();
    let here = fix.and_then(|f| {
        let p = crate::client(world)?
            .geo_projection()?
            .project(f.lat, f.lon);
        let mut v = HereView {
            at: p,
            accuracy_m: f.accuracy_m,
        };
        if let Some(d) = world.get_resource::<ocw_render::drawn::DrawnFrame>() {
            d.map(&mut v);
        }
        Some(v)
    });
    if let Some(mut view) = world.get_resource_mut::<RideView>()
        && view.here != here
    {
        view.here = here;
    }
}
