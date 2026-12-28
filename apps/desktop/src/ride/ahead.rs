//! The ride that is likely next is loaded while the rider is still in the
//! start room (spec 3.2.8 stage 10): the one of the open card, else the
//! last one again. *Ride* takes it over, loaded or on its way
//! ([`take`]); any other ride drops it.
//!
//! **What it may load** (setting `worlds.prepare`): the card's ride from
//! the map server too, at most [`MOST_MB`] for all cards until the next
//! press on *Ride*, whatever it is (roads, tiles, lists); the last ride only
//! from the files on this computer; `kept`: both only from those; `off`:
//! nothing. What would need more waits where it is, and the press lets it
//! go on ([`ocw_worldstore::http::Unasked`]). One ride is held at a time, no sound, no
//! session, no recording: what [`super::setup::build`] gives and the tiles
//! round its start ([`super::tiles`]).

use std::sync::atomic::AtomicU64;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::sync::{Arc, Mutex};

use bevy::prelude::*;
use ocw_client::menu::streamed::OPEN_COMMAND;
use ocw_render::console::split_line;
use ocw_worldstore::http::Unasked;
use ocw_worldstore::stream::grid::source_of;
use ocw_worldstore::world_list::StartAt;

use super::choice::{RideChoice, SwitchArgs};
use super::{Loaded, Pending, progress};
use crate::Args;

/// Setting: what is loaded before the press.
pub const PREPARE_KEY: &str = "worlds.prepare";
/// The most that is fetched between two presses on *Ride* (MB).
pub const MOST_MB: u64 = 16;
/// The ride on the card stays the same this long before it is loaded (s).
const REST_S: f64 = 0.8;
/// The room is there this long before the last ride is (s): its own first
/// seconds are full enough.
const ROOM_S: f64 = 4.0;

/// Whether rides are loaded ahead at all: the app itself says so (tests
/// count their loads).
#[derive(Resource)]
pub(crate) struct LoadsAhead;

/// What is loaded ahead.
#[derive(Resource, Default)]
pub(crate) struct Ahead {
    now: Option<Held>,
    /// The ride seen last, and since when.
    seen: Option<(String, f64)>,
    /// Rides that could not be loaded ahead: not tried again until another
    /// one was wanted.
    failed: Option<String>,
    /// In the room since.
    room_s: Option<f64>,
    /// What may still be fetched (bytes).
    left: Budget,
}

/// [`MOST_MB`], less what was fetched since the last press.
struct Budget(Arc<AtomicU64>);

impl Default for Budget {
    fn default() -> Self {
        Self(Arc::new(AtomicU64::new(MOST_MB * 1_000_000)))
    }
}

#[cfg(test)]
impl Ahead {
    /// Another budget than [`MOST_MB`], for a small map (bytes).
    pub(crate) fn may_fetch(&mut self, bytes: u64) {
        self.left = Budget(Arc::new(AtomicU64::new(bytes)));
    }

    /// A load runs / is done.
    pub(crate) fn state(&self) -> (bool, bool) {
        let done = self.now.as_ref().is_some_and(|h| h.got.is_some());
        (self.now.is_some() && !done, done)
    }
}

struct Held {
    /// The ride with all its options ([`key`]).
    key: String,
    line: String,
    done: Mutex<Receiver<Loaded>>,
    progress: progress::Progress,
    got: Option<Loaded>,
    /// It may ask the map server.
    fetches: bool,
}

impl Drop for Held {
    fn drop(&mut self) {
        self.progress.cancel();
    }
}

/// The same options load the same ride.
fn key(args: &Args) -> String {
    format!("{args:?}")
}

pub(super) fn build(app: &mut App) {
    app.init_resource::<Ahead>()
        .add_systems(Update, follow.run_if(resource_exists::<LoadsAhead>));
}

/// The load of exactly these options, if it was begun ahead: its result
/// (there or to come), and its progress.
pub(super) fn take(
    world: &mut World,
    new: &Args,
) -> Option<(Receiver<Loaded>, Option<Loaded>, progress::Progress)> {
    let mut a = world.get_resource_mut::<Ahead>()?;
    a.left = Budget::default();
    let mut held = a.now.take()?;
    a.seen = None;
    if held.key != key(new) || held.progress.is_cancelled() {
        info!("start room: another ride than the one prepared");
        return None;
    }
    // One that failed is loaded again.
    if held.got.is_none() {
        held.got = held.done.get_mut().expect("not poisoned").try_recv().ok();
    }
    if held.got.as_ref().is_some_and(|g| g.1.is_err()) {
        return None;
    }
    info!(ready = held.got.is_some(), "start room: the prepared ride");
    let progress = std::mem::take(&mut held.progress);
    progress.ask();
    let (_, empty) = std::sync::mpsc::channel();
    let done = std::mem::replace(&mut held.done, Mutex::new(empty));
    Some((
        done.into_inner().expect("not poisoned"),
        held.got.take(),
        progress,
    ))
}

/// The ride that is likely next: its console line, and whether it is the
/// one on the open card.
fn likely(world: &World) -> Option<(String, bool)> {
    if let Some(l) = ocw_ui::where_to_ride::next_ride(world) {
        return Some((l, true));
    }
    let last = super::again::alone_line(world)?;
    Some((last, false))
}

fn follow(world: &mut World) {
    let now = (world.get_resource::<Time<Real>>()).map_or(0.0, |t| t.elapsed_secs_f64());
    let busy = super::room::ride_on_the_way(world) || world.resource::<Pending>().0.is_some();
    if !ocw_ui::room::in_room(world) || busy {
        let mut a = world.resource_mut::<Ahead>();
        a.room_s = None;
        a.seen = None;
        if !busy {
            a.now = None;
        }
        return;
    }
    let room_s = *(world.resource_mut::<Ahead>().room_s).get_or_insert(now);
    settle(world);
    let mode = (world.get_resource::<ocw_ui::settings::UserSettings>())
        .map_or_else(|| "on".into(), |u| u.value(PREPARE_KEY).to_string());
    if mode == "off" {
        world.resource_mut::<Ahead>().now = None;
        return;
    }
    let Some((line, card)) = likely(world) else {
        return;
    };
    let mut a = world.resource_mut::<Ahead>();
    if mode != "on" && a.now.as_ref().is_some_and(|h| h.fetches) {
        a.now = None;
    }
    if a.now.as_ref().is_some_and(|h| h.line == line) || a.failed.as_ref() == Some(&line) {
        return;
    }
    // (Away from a card: what it loaded stays, the rider may come back.)
    if !card && a.now.is_some() {
        return;
    }
    let since = match &a.seen {
        Some((l, t)) if *l == line => *t,
        _ => {
            a.seen = Some((line.clone(), now));
            now
        }
    };
    if now - since < REST_S || (!card && now - room_s < ROOM_S) {
        return;
    }
    a.now = None;
    a.failed = None;
    if let Err(e) = begin(world, &line, card && mode == "on") {
        info!("start room: not prepared: {e}");
        world.resource_mut::<Ahead>().failed = Some(line);
    }
}

/// A finished load is kept, a failed one forgotten (the press loads it
/// again and says why).
fn settle(world: &mut World) {
    let mut a = world.resource_mut::<Ahead>();
    let Some(h) = a.now.as_mut().filter(|h| h.got.is_none()) else {
        return;
    };
    let got = match h.done.get_mut().expect("not poisoned").try_recv() {
        Ok(r) => r,
        Err(TryRecvError::Empty) => return,
        Err(TryRecvError::Disconnected) => {
            a.failed = a.now.take().map(|h| h.line.clone());
            return;
        }
    };
    match &got.1 {
        Ok(_) => {
            info!("start room: the ride is prepared");
            h.got = Some(got);
        }
        Err(e) => {
            info!("start room: not prepared: {e}");
            a.failed = a.now.take().map(|h| h.line.clone());
        }
    }
}

/// The ride of a card's or the last ride's console line.
fn choice_of(world: &World, line: &str) -> Result<RideChoice, String> {
    let words = split_line(line);
    let after = |k: &str| {
        let i = words.iter().position(|w| w == k)?;
        words.get(i + 1)
    };
    match words.first().map(String::as_str) {
        Some("ride.switch") => {
            let m = super::choice::command()
                .try_get_matches_from(&words)
                .map_err(|e| e.to_string())?;
            RideChoice::from_switch(&SwitchArgs::from_matches(&m))
        }
        Some(OPEN_COMMAND) => {
            let spec = words.get(1).ok_or("no map")?;
            let start = match (after("--start"), after("--at")) {
                (Some(v), _) => Some(StartAt::Local(ocw_ui::world_list::parse_start(v)?)),
                (None, Some(v)) => {
                    let (lat, lon) = ocw_worldstore::stream::grid::parse_lat_lon(v)
                        .ok_or("no place in degrees")?;
                    Some(StartAt::LatLon(lat, lon))
                }
                (None, None) => None,
            };
            super::streamed::switch_choice(world, spec, start)
        }
        _ => Err("not a ride alone".into()),
    }
}

/// Begins to load `line`; `fetches`: also from the map server.
fn begin(world: &mut World, line: &str, fetches: bool) -> Result<(), String> {
    let choice = choice_of(world, line)?;
    let RideChoice::World { world: spec, .. } = &choice else {
        return Err("a test route".into());
    };
    if source_of(spec).is_some_and(|s| s.start.is_none()) {
        return Err("no start place".into());
    }
    let mut new = world.resource::<Args>().clone();
    choice.apply_to(&mut new);
    let key = key(&new);
    let may = if fetches {
        Unasked::at_most(world.resource::<Ahead>().left.0.clone())
    } else {
        Unasked::files_only()
    };
    info!("start room: preparing {}", choice.describe());
    let progress = progress::Progress::unasked(may);
    let (done, progress) = super::spawn_load(world, new, progress)?;
    world.resource_mut::<Ahead>().now = Some(Held {
        key,
        line: line.to_owned(),
        done: Mutex::new(done),
        progress,
        got: None,
        fetches,
    });
    Ok(())
}
