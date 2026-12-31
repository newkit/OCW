//! Open Cycling World's shared Bevy UI glue (spec §14 Phase 10, B6: UI
//! parity – one app, Q6 full parity). The desktop app (`apps/desktop`) and
//! the browser app (`apps/web`) add the same plugins:
//!
//! - [`menu`]: the in-game menu – keys, gamepad, mouse and touch → the
//!   Bevy-free model (`ocw_client::menu`) → `ocw_render::menu::MenuView`;
//!   menu functions are console lines,
//! - [`settings`]: the settings registry's values and their store (a file
//!   on the desktop, `localStorage` in the browser), `set` / `get`,
//! - [`timemachine`] and [`weather`]: the world clock and the session
//!   weather into the view and the menu, `time` / `weather …`;
//!   [`calendar`]: World → Time → Calendar and Season (spec §14 Phase 9
//!   S9),
//! - [`collisions`], [`events`]: the ride's rules and local events,
//! - [`riders_page`]: Navi → Riders in this ride,
//! - [`god`]: god mode – "Unicorn mode" (spec §14 Phase 13; shared since
//!   G5, v3.37): the flight's keys, gamepad, mouse and touch, the pointer
//!   capture, inspection and pins, the HUD's flight view, `god …`,
//! - [`controls`]: the Bevy input of the menu, [`bindings`]: the
//!   rebindable ride keys and buttons (M9), [`access`]: the accessibility
//!   options, [`history`]: the training history (spec §14 Phase 7),
//! - [`trust`]: the trust dialog and the trusted world keys (spec §4.7
//!   *User keys*), `world trust …`,
//! - [`touch`]: touch steering in a ride (spec §3.2.3: the screen's
//!   halves, the junction fan's arrows, two fingers for the camera),
//! - [`globe`]: the region picker's globe (spec 4.7.4 R-3) and
//!   [`region_select`]: the selection it shares with the region page,
//! - [`join`]: Ride → Join – the link field, the recent servers, `join`,
//!   `leave` (spec §3.2.1, §6.2 *Join links*),
//! - [`vr_log`]: the log on a panel in the headset (spec 14I), `vr.log`,
//! - [`room`]: the start room (spec 3.2.8) – whether the rider is in it
//!   or in a ride,
//! - [`log_ring`]: the app's own log kept for that panel (desktop VR),
//! - [`profile`]: the frame profile in the log (spec 14I *Profiling*),
//!   `vrprofile`.
//!
//! The apps differ in how they hold the ride: the desktop has
//! `ClientState` and a `Link` to its server, the browser a `WebSession`.
//! [`RideAccess`] is the one seam: how the shared code reaches the
//! [`ClientCore`] and sends messages to the server.

pub mod access;
pub mod air;
#[cfg(not(target_arch = "wasm32"))]
pub mod app_icon;
pub mod bindings;
// The browser apps' page glue: sign-in, the account's workshop, storage
// (spec 14 Phase 4, 4Q).
pub mod browser;
pub mod calendar;
pub mod character;
pub mod code_entry;
// The preview page of an imported GPX (spec 2.7, stages 2 and 3).
pub mod collisions;
pub mod controls;
pub mod dev_junction;
pub mod echo_test;
pub mod events;
pub mod far_view;
pub mod globe;
pub mod globe_names;
pub mod globe_near;
pub mod globe_roads;
pub mod god;
pub mod gpx_host;
pub mod gpx_preview;
pub mod here;
pub mod history;
pub mod hr_test;
pub mod look_around;
// The input → effect table's shared part (spec 11.4.3 T2).
pub mod input_effect;
pub mod join;
pub mod key_entry;
pub mod log_ring;
pub mod menu;
// The menu walk of spec 11.4.3 T6 (keys, pad, touch; both platforms).
pub mod menu_walk;
#[cfg(test)]
mod navi_bar_tests;
pub mod net;
// The frame-time recorder, `perf`, the performance graph (spec 11.4.2 S5).
pub mod open_rooms;
pub mod perf;
// World → Where to ride: search, featured, recent and near places, About
// this place (spec 4.7.5 E6).
pub mod offline_area;
pub mod pad_rest;
pub mod photographer;
pub mod places;
pub mod planned;
pub mod power_keys;
// The riding rider's portrait, `portrait` (spec 9.2.1 P1).
pub mod portrait;
// Where a frame's time goes, as `prof` lines in the log (spec 14I).
pub mod profile;
pub mod profiles;
pub mod quality;
// What the region page's dropdowns (R-2) and the globe (R-3) share.
pub mod region_select;
// The start room: in the room or in a ride (spec 3.2.8).
pub mod room;
pub mod rooms;
pub mod roundabout;
// World → Regions (spec 4.7.4 R-2): the page, the downloads, `region …`.
pub mod regions;
// The line when the room of a subscribed ride opens (spec 3.2.8 stage 9).
pub mod ride_line;
pub mod rider_commands;
pub mod riders_page;
pub mod settings;
// The browser's one loading screen, from the page's start to the ride
// (14 Phase 10, 10G *One loading screen*).
pub mod loading_screen;
// The start cover: nothing of a scene before it is ready (3.2 *Start*).
pub mod start_cover;
// World → Change world's globe: a ride's start point (both apps, spec
// 3.2.1 *Start point on the globe*).
pub mod start_pick;
pub mod status;
pub mod steering;
pub mod steering_log;
// Typing into the menu's text fields: never stuck, in-place letters, the
// phone keyboard's rows (spec 3.2.1 *Text fields*).
pub mod text_entry;
pub mod timemachine;
pub mod touch;
pub mod traffic;
pub mod trust;
pub mod ufo;
pub mod view_distance;
pub mod vr_log;
pub mod wall_globe;
pub mod weather;
pub mod where_to_ride;
// World → Change world's streamed worlds from the server (both apps,
// spec 3.2.1).
pub mod world_list;
// The tiles of a streamed world as they come and go (both apps; spec
// 4.7.4 S-1).
pub mod world_stream;
// The workshop scene and the garage (spec 14 Phase 4; both apps since
// 4O part 3).
pub mod workshop;
#[cfg(not(target_arch = "wasm32"))]
pub mod worlds;

use bevy::prelude::*;
use ocw_client::client::ClientCore;
pub use ocw_client::menu::model::Platform;

/// The app's client in its world, if a ride runs.
pub type ClientFn = for<'w> fn(&'w World) -> Option<&'w ClientCore>;
/// The same, mutable.
pub type ClientMutFn = for<'w> fn(&'w mut World) -> Option<Mut<'w, ClientCore>>;

/// How the shared plugins reach the app's ride client.
#[derive(Resource, Clone, Copy)]
pub struct RideAccess {
    /// The client, if a ride runs.
    pub client: ClientFn,
    pub client_mut: ClientMutFn,
    /// Sends an encoded client message to the server (local or remote).
    pub send: fn(&mut World, Vec<u8>),
}

/// The app's ride client, if a ride runs (and the app inserted
/// [`RideAccess`]).
pub fn client(world: &World) -> Option<&ClientCore> {
    let access = world.get_resource::<RideAccess>()?;
    (access.client)(world)
}

/// The app's ride client, mutable.
pub fn client_mut(world: &mut World) -> Option<Mut<'_, ClientCore>> {
    let access = *world.get_resource::<RideAccess>()?;
    (access.client_mut)(world)
}

/// Whether a ride runs (a client the shared code can reach).
pub fn riding(world: &World) -> bool {
    client(world).is_some()
}

/// Sends an encoded client message to the server; `false` without a ride.
pub fn send(world: &mut World, bytes: Vec<u8>) -> bool {
    let Some(access) = world.get_resource::<RideAccess>().copied() else {
        return false;
    };
    if (access.client)(world).is_none() {
        return false;
    }
    (access.send)(world, bytes);
    true
}

/// Runs `f` on the client and sends the message it returns.
pub fn with_client<R>(
    world: &mut World,
    f: impl FnOnce(&mut ClientCore) -> Result<(R, Option<Vec<u8>>), String>,
) -> Result<R, String> {
    let (out, msg) = {
        let mut c = client_mut(world).ok_or("not riding")?;
        f(&mut c)?
    };
    if let Some(m) = msg {
        send(world, m);
    }
    Ok(out)
}

/// Which app runs (the menu's items, the settings that apply).
#[derive(Resource, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct UiPlatform(pub Platform);

/// The app's system that writes the frame's [`ocw_render::RideView`] from
/// the client runs in this set; the shared systems that add to the view
/// (sky, weather) and read it (the menu) run after it.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct RideViewSet;

/// The shared systems that complete the view (after [`RideViewSet`]).
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct ViewExtrasSet;

/// Orders the sets (every shared plugin calls it; idempotent).
pub(crate) fn configure_sets(app: &mut App) {
    app.configure_sets(Update, ViewExtrasSet.after(RideViewSet));
    // The navi's layout follows this frame's junction.
    app.configure_sets(Update, ocw_render::navi_map::MapFitSet.after(RideViewSet));
}

/// The game time now (s).
pub(crate) fn now(world: &World) -> f64 {
    world
        .get_resource::<Time>()
        .map_or(0.0, |t| t.elapsed_secs_f64())
}
