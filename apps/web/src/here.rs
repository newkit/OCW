//! *Where I am* in the browser (spec 3.2.9): the page's location button
//! (`web/ocw-here.js`: the browser gives the location only to a click on
//! the page) as the shared UI's [`LocationSource`], and the way to a place
//! without loading the page again – a new address would hold the place, and
//! a new page would have to ask the rider once more.
//!
//! In the map that is loaded the local server puts the rider on the road
//! there ([`ocw_server::local::FrameServer::place_rider`]). Else the ride ends
//! (saved), a shared one is left, and a ride of one's own starts there on
//! the published map: the driver, the world and the session are new, the
//! trainer stays connected.
//!
//! The world's address names the middle of a map block (8 km). Only a tile
//! centre (1 km) goes to the road loader. Once the roads arrive, the local
//! road picker reads the live marker without storing a fix in the session.

use std::sync::Mutex;

use bevy::prelude::*;
use ocw_client::here::{Event, Fix, Found, Refusal, RideNow, Target};
use ocw_render::RideView;
use ocw_render::console::ConsoleState;
use ocw_ui::here::{HereHost, HereIcon, LocationSource};
use ocw_ui::start_cover::{CoverFor, StartCover};
use ocw_world::grid::GridBlock;
use ocw_worldstore::world_list::{ListedArea, ListedWorld, START_REACH_M, locate};

use crate::plugin::{Place, RideCount, Session};
use crate::session::{ServerLink, SessionConfig, WebSession};
use crate::world::{WorldOptions, WorldStream};

/// The rider's own place as a ride's start (degrees): no value in `Debug`.
#[derive(Clone, Copy, PartialEq)]
pub struct OwnPlace(pub f64, pub f64);

impl OwnPlace {
    /// Only the centre of a 1 km tile goes to the map readers. The live
    /// marker is consulted locally when the roads are ready.
    fn tile_centre(lat: f64, lon: f64) -> Self {
        let zone = ocw_world::geo::UtmZone::of(lat, lon);
        let (e, n) = zone.forward(lat, lon);
        let middle = |m: f64| (m / 1000.0).floor() * 1000.0 + 500.0;
        let (lat, lon) = zone.inverse(middle(e), middle(n));
        Self(lat, lon)
    }
}

impl std::fmt::Debug for OwnPlace {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("OwnPlace(kept to this device)")
    }
}

/// What the page said since the last frame.
static SAID: Mutex<Vec<Event>> = Mutex::new(Vec::new());

/// The page's word for what happened (`ocw-here.js`).
pub fn event_of(kind: &str, lat: f64, lon: f64, accuracy_m: f64) -> Option<Event> {
    Some(match kind {
        "on" => Event::Started,
        "off" => Event::Stopped,
        "fix" => Event::Fix(Fix::read(lat, lon, accuracy_m)?),
        "denied" => Event::Failed(Refusal::Denied),
        "none" => Event::Failed(Refusal::NoFix),
        "insecure" => Event::Failed(Refusal::Insecure),
        "yes" => Event::Answer(true),
        "no" => Event::Answer(false),
        "read" => Event::Read,
        _ => return None,
    })
}

/// `window.ocw.hereEvent(kind, lat, lon, accuracy)`.
pub fn say(kind: &str, lat: f64, lon: f64, accuracy_m: f64) {
    if let Some(e) = event_of(kind, lat, lon, accuracy_m)
        && let Ok(mut q) = SAID.lock()
    {
        // A hidden page may draw no frame for a long time. Drop the
        // previous watch's fixes immediately, including on pagehide.
        if matches!(e, Event::Started | Event::Stopped) {
            q.clear();
        } else if matches!(e, Event::Failed(Refusal::Denied | Refusal::Insecure)) {
            q.retain(|v| !matches!(v, Event::Fix(_)));
        } else if q.len() >= 32
            && let Some(i) = q.iter().position(|v| matches!(v, Event::Fix(_)))
        {
            q.remove(i);
        }
        q.push(e);
    }
}

/// The page's button.
struct PageSource;

impl LocationSource for PageSource {
    fn poll(&mut self) -> Vec<Event> {
        SAID.lock()
            .map(|mut q| std::mem::take(&mut *q))
            .unwrap_or_default()
    }
    fn stop(&mut self) {
        page_call("ocwHereStop", None);
    }
    fn show(&mut self, json: &str) {
        page_call("ocwHereShow", Some(json));
    }
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn page_call(name: &str, arg: Option<&str>) {
    use wasm_bindgen::{JsCast, JsValue};
    let Some(w) = web_sys::window() else { return };
    let f = js_sys::Reflect::get(&w, &name.into()).ok();
    if let Some(f) = f.and_then(|f| f.dyn_into::<js_sys::Function>().ok()) {
        let _ = match arg {
            Some(a) => f.call1(&JsValue::NULL, &a.into()),
            None => f.call0(&JsValue::NULL),
        };
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn page_call(_name: &str, _arg: Option<&str>) {}

/// The page's own options, for a ride that starts in the page.
#[derive(Resource)]
pub struct PageRide(SessionConfig);

impl PageRide {
    /// A ride of one's own never needs credentials or a room. Do not retain
    /// either in an extra copy of the page's options.
    pub fn local(mut config: SessionConfig) -> Self {
        config.remote = None;
        config.room = None;
        config.join_info = None;
        config.start_at = None;
        config.access_token = None;
        Self(config)
    }
}

/// The ride that starts at the head of the next frame.
#[derive(Resource)]
struct NextRide(SessionConfig);

/// What the next session takes over from the last: the devices stay
/// connected, the virtual power stays as set.
#[derive(Resource)]
pub struct CarryOver {
    devices: crate::devices::WebDevices,
    trainer: ocw_devices::FrameVirtualTrainer,
}

/// The new session's devices, its look and its settings.
pub fn carry_over(world: &mut World) {
    let Some(old) = world.remove_resource::<CarryOver>() else {
        return;
    };
    if let Some(mut s) = world.get_resource_mut::<Session>() {
        s.0.devices = old.devices;
        s.0.trainer = old.trainer;
    }
    let lines = world
        .get_resource::<crate::settings::WebSettings>()
        .map(|s| s.startup_commands(ocw_ui::Platform::Browser))
        .unwrap_or_default();
    if let Some(mut c) = world.get_resource_mut::<ConsoleState>() {
        for l in lines {
            c.queue(l);
        }
    }
    if world.contains_resource::<ocw_ui::workshop::WorkshopState>() {
        ocw_ui::workshop::bike_for_next_ride(world);
    }
}

pub struct WebHerePlugin;

impl Plugin for WebHerePlugin {
    fn build(&self, app: &mut App) {
        let here = ocw_client::here::Here::for_device(device());
        app.insert_resource(HereIcon::new(here, Box::new(PageSource)))
            .insert_resource(HereHost {
                ride: ride_now,
                loaded,
                go,
            })
            .add_plugins(ocw_ui::here::HerePlugin)
            .add_systems(First, start_next);
    }
}

/// Whose settings the page's help names.
#[cfg(target_arch = "wasm32")]
fn device() -> ocw_client::here::Device {
    let nav = web_sys::window().map(|w| w.navigator());
    let ua = nav.as_ref().and_then(|n| n.user_agent().ok());
    device_of(
        &ua.unwrap_or_default(),
        nav.map_or(0, |n| n.max_touch_points()),
    )
}

#[cfg(not(target_arch = "wasm32"))]
fn device() -> ocw_client::here::Device {
    device_of("", 0)
}

/// By the browser's name (an iPad calls itself a Mac, with fingers).
pub fn device_of(user_agent: &str, touch_points: i32) -> ocw_client::here::Device {
    use ocw_client::here::Device;
    let has = |s: &str| user_agent.contains(s);
    if has("iPhone") || has("iPad") || (has("Macintosh") && touch_points > 1) {
        Device::Iphone
    } else if has("Android") {
        Device::Android
    } else {
        Device::Other
    }
}

/// The ride that is on, as far as leaving it matters.
fn ride_now(world: &World) -> Option<RideNow> {
    world.get_resource::<Place>()?;
    let s = &world.get_resource::<Session>()?.0;
    s.client.rider_id()?;
    let ridden_m = world
        .get_resource::<crate::ui::WebRecording>()
        .filter(|r| r.enabled)
        .map_or(0.0, |r| r.recorder.distance_m());
    Some(RideNow {
        shared: s.is_remote(),
        race: s.client.in_running_event(),
        workout: s.devices.workout.now().is_some(),
        ridden_m,
    })
}

/// How far both the device and the rider are from the nearest road point.
fn loaded(world: &World, lat: f64, lon: f64) -> Option<Found> {
    let stream = world.get_resource::<WorldStream>()?;
    let client = &world.get_resource::<Session>()?.0.client;
    let projection = client.geo_projection()?;
    let p = projection.project(lat, lon);
    let r = stream.resident.as_ref().filter(|_| stream.started)?;
    if !r.is_resident(r.tile_at(p)) {
        return None;
    }
    let roads = client.free_network()?;
    let Some((edge, at, road_m, _)) = roads.nearest_within(p, START_REACH_M) else {
        return Some(Found::NoRoad { drawn: true });
    };
    let (lat, lon) = ocw_ui::places::here(world)?;
    let rider = projection.project(lat, lon);
    let road = roads.geometry(edge).point_at(at);
    // Two distant road points can be equally far from the device.
    let rider_m = (rider[0] - road[0]).hypot(rider[1] - road[2]);
    Some(Found::Loaded { road_m, rider_m })
}

/// The ride so far ends: saved when there is something to save.
fn end_ride(world: &mut World) {
    let ridden = ride_now(world).map_or(0.0, |r| r.ridden_m);
    if ridden >= ocw_client::here::RIDDEN_M {
        match crate::ui::save_ride(world) {
            Ok(line) | Err(line) => info!("{line}"),
        }
    } else if let Some(mut r) = world.get_resource_mut::<crate::ui::WebRecording>() {
        // (A few metres: a new recording, nothing to keep.)
        let _ = r.recorder.finish();
        r.virtual_s.clear();
    }
    if let Some(mut s) = world.get_resource_mut::<Session>() {
        let d = &mut s.0.devices;
        if d.workout.now().is_some() {
            let _ = d.workout.stop(&mut d.trainer);
        }
    }
}

fn go(world: &mut World, to: &Target, reload: bool) -> Result<(), String> {
    if !reload && to.own && in_this_map(world, to) {
        return Ok(());
    }
    let next = ride_at(world, to)?;
    world.insert_resource(NextRide(next));
    Ok(())
}

/// The rider onto the road there, in the ride that is on.
fn in_this_map(world: &mut World, to: &Target) -> bool {
    let p = {
        let Some(s) = world.get_resource::<Session>() else {
            return false;
        };
        let c = &s.0.client;
        let ordinary =
            !s.0.is_remote() && c.is_free_ride() && c.route_plan().is_none() && !c.god().flying();
        match c.geo_projection() {
            Some(g) if ordinary => {
                let p = g.project(to.lat, to.lon);
                let start = c.free_network().and_then(|n| {
                    let (edge, at, _) = ocw_client::here::run_up(n, p)?;
                    Some(n.geometry(edge).point_at(at))
                });
                match start {
                    Some(q) => [q[0], q[2]],
                    None => return false,
                }
            }
            _ => return false,
        }
    };
    end_ride(world);
    if let Some(mut w) = world.get_resource_mut::<WorldStream>() {
        w.keep_quiet();
    }
    let Some(mut s) = world.get_resource_mut::<Session>() else {
        return false;
    };
    let Some(id) = s.0.client.rider_id() else {
        return false;
    };
    match &mut s.0.server {
        ServerLink::Local(server) => server.place_rider(id, p),
        ServerLink::Remote(_) => false,
    }
}

/// The middle of the map block of `w` a place lies in: all that the
/// ride's address says of it.
fn block_middle(w: &ListedWorld, lat: f64, lon: f64) -> Option<(f64, f64)> {
    let Some(ListedArea::Blocks { frame, blocks }) = &w.area else {
        return None;
    };
    let p = frame.project(lat, lon);
    blocks.iter().find_map(|&[e_km, n_km, size]| {
        let (lo, hi) = GridBlock {
            zone: frame.zone,
            e_km,
            n_km,
            size,
        }
        .rect_in(frame);
        let inside = (lo[0]..=hi[0]).contains(&p[0]) && (lo[1]..=hi[1]).contains(&p[1]);
        inside.then(|| frame.unproject([(lo[0] + hi[0]) / 2.0, (lo[1] + hi[1]) / 2.0]))
    })
}

/// The options of a ride of one's own at `to` on the published map.
fn ride_at(world: &World, to: &Target) -> Result<SessionConfig, String> {
    let worlds = world
        .get_resource::<ocw_ui::world_list::StreamedWorldsMenu>()
        .map(|m| m.0.globe_worlds().to_vec())
        .unwrap_or_default();
    let not_there = || "the map there is not in the list".to_owned();
    let (i, _) = locate(&worlds, to.lat, to.lon).ok_or_else(not_there)?;
    let (lat, lon) = block_middle(&worlds[i], to.lat, to.lon).ok_or_else(not_there)?;
    let page = world
        .get_resource::<PageRide>()
        .ok_or("this page cannot start a ride")?;
    let mut config = page.0.clone();
    // The options of the map ridden now (its trust, a phone's memory).
    let was = world
        .get_resource::<WorldStream>()
        .map(|s| s.options.clone());
    let first = was.is_none() && config.world.is_none();
    let was = was
        .or(config.world.take())
        .unwrap_or_else(|| WorldOptions::new(""));
    config.world = Some(WorldOptions {
        spec: ocw_worldstore::stream::grid::spec_from(&worlds[i].spec, lat, lon),
        place: Some(
            if to.own {
                "the map where you are"
            } else {
                "the map there"
            }
            .into(),
        ),
        route: None,
        route_from_server: false,
        shared: false,
        free_ride: true,
        far_view: was.far_view.clone().filter(|f| f == "off"),
        library: None,
        near: None,
        at: (!to.own).then_some((to.lat, to.lon)),
        pick: None,
        lean: true,
        own: to.own.then(|| OwnPlace::tile_centre(to.lat, to.lon)),
        ..was
    });
    if first {
        crate::apply_memory_mode(&mut config, &crate::device_info());
    }
    Ok(config)
}

/// Ends the ride that is on and starts the next. At the very head of a
/// frame: later the ride's systems have already asked whether there is one.
fn start_next(world: &mut World) {
    let Some(NextRide(config)) = world.remove_resource::<NextRide>() else {
        return;
    };
    let Some(options) = config.world.clone() else {
        return;
    };
    end_ride(world);
    let mut was_shared = false;
    if let Some(mut s) = world.remove_resource::<Session>() {
        was_shared = s.0.is_remote();
        s.0.close();
        let WebSession {
            devices, trainer, ..
        } = s.0;
        world.insert_resource(CarryOver { devices, trainer });
    }
    world.remove_resource::<Place>();
    world.remove_resource::<ocw_render::package::PackageWorld>();
    if let Some(old) = world.remove_resource::<WorldStream>() {
        old.end();
    }
    ocw_ui::god::set_status(world, Default::default());
    let page_s = match world.get_resource::<crate::loading::PageClock>() {
        Some(c) => (c.0)(),
        None => world.resource::<Time>().elapsed_secs_f64(),
    };
    if let Some(mut l) = world.get_resource_mut::<crate::loading::Loading>() {
        l.since_s = page_s;
    }
    if let Some(mut m) = world.get_resource_mut::<ocw_ui::menu::MenuState>() {
        m.menu.hide();
    }
    if let Some(mut v) = world.get_resource_mut::<RideView>() {
        // As at the page's start: the test route until the map is here.
        v.route = config.route.clone();
        v.free_ride = false;
        v.riders.clear();
        v.paths.clear();
        v.off_road.clear();
        v.vehicles.clear();
        v.parked.clear();
        v.unicorns.clear();
        v.flight = None;
        v.junction = None;
        v.notice = None;
        v.route_status = None;
        v.position = None;
        v.event = None;
        v.here = None;
        v.look_around = None;
        v.look_waiting = false;
    }
    if config.waits {
        world.insert_resource(StartCover::new(CoverFor::Ride));
    }
    ocw_render::rebuild_scene(world);
    world.resource_mut::<RideCount>().0 += 1;
    let far = crate::world::far_view_loader(&options);
    let same = |a: &ocw_ui::far_view::FarViewLoader| {
        far.as_ref().is_some_and(|b| b.index_url == a.index_url)
    };
    if !world
        .get_resource::<ocw_ui::far_view::FarViewLoader>()
        .is_some_and(same)
        && let Some(far) = far
    {
        world.insert_resource(far);
    }
    world.insert_resource(WorldStream::new(options.clone(), config));
    info!("where I am: a ride of one's own starts on the published map");
    #[cfg(target_arch = "wasm32")]
    {
        if was_shared {
            crate::browser::replace_query(&crate::leave_query(&crate::ui::page_query()));
        }
        crate::browser::drive_world(world, &options);
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        // The old map's driver knows only that map (tests put the next in).
        let _ = was_shared;
        world.remove_resource::<crate::world::NativeGridDriver>();
    }
}

#[cfg(test)]
#[path = "here_tests.rs"]
mod tests;
