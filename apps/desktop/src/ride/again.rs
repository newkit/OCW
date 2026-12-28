//! *Ride again* of the start room (spec 3.2.8): the last ride, kept in
//! `ocw.toml [start]`. Every ride writes it when it begins ([`rode`]; one
//! named on the command line when it ends in the room, [`left`]), and
//! `ride.again [--alone]` starts it: the same start point, route or own GPX,
//! the workout, alone or in the same room – not the time of day or the
//! weather.
//!
//! What is kept are console lines, but only those of a ride are run
//! ([`LastRide::is_valid`]): `ride.switch …`, `room.join ID [LAT LON]` (a
//! room of the public server, at a place), `join public`, `join LINK`.

use bevy::prelude::*;
use clap::{Arg, ArgAction, Command};
use ocw_client::menu::room::{self, Again};
use ocw_client::menu::rooms;
use ocw_render::console::{ConsoleAppExt, ConsoleCommand, ConsoleState, Permission, split_line};
use serde::{Deserialize, Serialize};

use super::choice::{RideChoice, SwitchArgs, WorldMode};
use super::{CurrentRide, Then, public};
use crate::config::{self, ConfigFiles};

/// The last ride (see the module's documentation).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LastRide {
    /// Its console line.
    pub again: String,
    /// Where it was: a place, a route.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub place: String,
    /// The room or server it was ridden in; empty: alone.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub with: String,
    /// The same place alone, for a ride with others.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub alone: Option<String>,
    /// The workout ridden there: its `workout start` line.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub workout: Option<String>,
}

impl LastRide {
    /// Whether every line is one of a ride's: the file is the rider's own,
    /// but nothing else is run from it.
    pub fn is_valid(&self) -> bool {
        let first = |l: &str| split_line(l).into_iter().next().unwrap_or_default();
        let one_line = |l: &str| !l.contains(['\n', '\r']);
        ["ride.switch", rooms::JOIN_COMMAND, "join"].contains(&first(&self.again).as_str())
            && self
                .alone
                .as_ref()
                .is_none_or(|l| first(l) == "ride.switch")
            && self
                .workout
                .as_ref()
                .is_none_or(|l| split_line(l).starts_with(&["workout".into(), "start".into()]))
            && [
                Some(&self.again),
                self.alone.as_ref(),
                self.workout.as_ref(),
            ]
            .into_iter()
            .flatten()
            .all(|l| one_line(l))
    }

    /// What the row says: "Vaduz, sweet-spot, alone".
    pub fn says(&self) -> String {
        let place = match self.place.as_str() {
            "" => "the last ride",
            p => p,
        };
        let with = match self.with.as_str() {
            "" => "alone",
            w => w,
        };
        [Some(place), self.workout_name().as_deref(), Some(with)]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(", ")
    }

    fn workout_name(&self) -> Option<String> {
        let last = split_line(self.workout.as_ref()?).pop()?;
        let stem = std::path::Path::new(&last).file_stem()?;
        Some(stem.to_string_lossy().into_owned())
    }

    fn shown(&self) -> Again {
        Again {
            says: self.says(),
            alone: self.alone.is_some(),
        }
    }
}

/// The last ride and where it is kept.
#[derive(Resource, Default)]
pub struct LastRides {
    last: Option<LastRide>,
    files: Option<ConfigFiles>,
    /// The ride now is in `last`.
    current: bool,
    /// The workout loaded in this session, as its line.
    workout: Option<String>,
    /// The workout that starts with the ride of this line, while `ride.again`
    /// brings it ([`settle`]).
    starts: Option<(String, String)>,
}

#[cfg(test)]
impl LastRides {
    pub(crate) fn set_last(&mut self, last: LastRide) {
        self.last = Some(last);
    }

    pub(crate) fn last(&self) -> Option<&LastRide> {
        self.last.as_ref()
    }
}

/// How the shared ride now was joined, when it was the public server's
/// (`room.join`, `join public`).
#[derive(Resource, Debug, Clone, PartialEq)]
pub struct JoinedPublic(pub Option<public::Pick>);

pub(super) fn build(app: &mut App) {
    let files = app.world().get_resource::<ConfigFiles>().cloned();
    let last = files.as_ref().and_then(config::load_last_ride);
    app.insert_resource(LastRides {
        last,
        files,
        ..default()
    })
    .add_systems(PreUpdate, settle.after(super::finish_switch))
    .console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("ride.again")
            .about("Ride the last ride once more: its start point or route, its workout, alone or in the same room")
            .arg(
                Arg::new("alone")
                    .long("alone")
                    .action(ArgAction::SetTrue)
                    .help("The same place alone, not in its room"),
            ),
        |world, m| {
            again(world, m.get_flag("alone")).inspect_err(|e| {
                if ocw_ui::room::in_room(world) {
                    ocw_ui::room::failed(world, e.clone());
                }
            })
        },
    ));
}

/// What the room's list shows of it.
pub(super) fn shown(world: &World) -> Option<Again> {
    world
        .get_resource::<LastRides>()?
        .last
        .as_ref()
        .map(LastRide::shown)
}

/// The last ride alone, as its console line (none: there was none, or only
/// with others).
pub(super) fn alone_line(world: &World) -> Option<String> {
    let last = world.get_resource::<LastRides>()?.last.as_ref()?;
    let line = last.alone.as_ref().unwrap_or(&last.again);
    line.starts_with("ride.switch ").then(|| line.clone())
}

/// The workout of a *Ride again* that was cancelled, failed or refused goes
/// with it: the next ride – the same place chosen by hand too – has none
/// that nobody asked for.
fn settle(world: &mut World) {
    if world.resource::<LastRides>().starts.is_none() || super::room::ride_on_the_way(world) {
        return;
    }
    world.resource_mut::<LastRides>().starts = None;
}

/// `ride.again`.
fn again(world: &mut World, alone: bool) -> Result<String, String> {
    let last = world
        .resource::<LastRides>()
        .last
        .clone()
        .ok_or("there is no last ride yet")?;
    let line = if alone {
        let alone = last.alone.clone();
        alone.ok_or("the last ride was alone already")?
    } else {
        last.again.clone()
    };
    world.resource_mut::<LastRides>().starts = last.workout.clone().map(|w| (line.clone(), w));
    let words = split_line(&line);
    let num = |i: usize| -> Result<f64, String> {
        words
            .get(i)
            .and_then(|w| w.parse().ok())
            .ok_or_else(|| format!("{line}: LAT LON in degrees"))
    };
    match words.first().map(String::as_str) {
        Some("ride.switch") => {
            let m = super::choice::command()
                .try_get_matches_from(&words)
                .map_err(|e| e.to_string())?;
            let choice = RideChoice::from_switch(&SwitchArgs::from_matches(&m))?;
            // One of an older app, in a map that is gone: its place.
            let hint = super::retired::Hint {
                place: Some(last.place.as_str()).filter(|p| !p.is_empty()),
                at: joined_at(&last.again),
            };
            // Once an unknown world key is trusted, or the world list came:
            // this again, with its workout.
            let this = if alone {
                room::AGAIN_ALONE
            } else {
                room::RIDE_AGAIN
            };
            let here = match super::retired::place(world, choice.clone(), hint, this)? {
                super::retired::Placed::Ride(c) => c,
                super::retired::Placed::Asked(said) => return Ok(said),
            };
            if here != choice
                && let Some(s) = &mut world.resource_mut::<LastRides>().starts
            {
                s.0 = here.to_line();
            }
            super::begin_switch_as(world, here, this.into())
        }
        Some(rooms::JOIN_COMMAND) => {
            let pick = public::Pick {
                room: words.get(1).cloned().unwrap_or_default(),
                at: match words.len() {
                    0..=2 => None,
                    _ => Some((num(2)?, num(3)?)),
                },
            };
            public::start_room(world, pick)
        }
        Some("join") => {
            let to = words.get(1).cloned().unwrap_or_default();
            ocw_ui::join::join_line(world, &to, "")
        }
        _ => Err(format!("{line}: not a ride")),
    }
}

/// Where a `room.join ID LAT LON` line joins.
fn joined_at(line: &str) -> Option<(f64, f64)> {
    let words = split_line(line);
    let [join, _, lat, lon] = words.as_slice() else {
        return None;
    };
    (join == rooms::JOIN_COMMAND).then_some(())?;
    Some((lat.parse().ok()?, lon.parse().ok()?))
}

/// The place or route of `choice` for the row.
fn label(world: &World, choice: &RideChoice) -> String {
    if let Some(l) =
        super::streamed::route_label(choice).or_else(|| super::streamed::place_label(world, choice))
    {
        return l;
    }
    match choice {
        RideChoice::World {
            mode: WorldMode::Route(r),
            ..
        } => std::path::Path::new(r)
            .file_stem()
            .map_or_else(|| r.clone(), |s| s.to_string_lossy().into_owned()),
        c => c.describe(),
    }
}

/// The shared ride's line and its name for the row.
fn shared(world: &World) -> Option<(String, String)> {
    let link = crate::reconnect::link(world)?;
    Some(match world.get_resource::<JoinedPublic>() {
        Some(JoinedPublic(Some(p))) => (
            match p.at {
                Some((lat, lon)) => rooms::join_line(&p.room, lat, lon),
                None => rooms::join_there(&p.room),
            },
            room_name(world, &p.room),
        ),
        Some(JoinedPublic(None)) => ("join public".into(), room_name(world, "")),
        None => (
            format!("join \"{}\"", link.to_link().replace('"', "")),
            "shared ride".into(),
        ),
    })
}

pub(super) fn room_name(world: &World, id: &str) -> String {
    if rooms::is_main(id) {
        return rooms::MAIN_NAME.into();
    }
    let known = world.get_resource::<ocw_ui::open_rooms::ServerRooms>();
    if let Some(n) = known.and_then(|r| r.0.name(id)) {
        return n.to_owned();
    }
    world
        .get_resource::<ocw_ui::world_list::StreamedWorldsMenu>()
        .and_then(|m| {
            let info = m.0.rooms.info.as_ref()?;
            info.open_rooms().into_iter().find(|r| r.id == id)
        })
        .map_or_else(|| id.to_owned(), |r| r.name())
}

/// A ride began (`then`: what its load was for).
pub(super) fn rode(world: &mut World, choice: &RideChoice, then: Option<Then>) {
    let joined = matches!(then, Some(Then::Join | Then::Follow));
    if !joined {
        world.remove_resource::<JoinedPublic>();
    }
    keep(world, choice, joined);
    let mut l = world.resource_mut::<LastRides>();
    let starts = l.starts.take();
    let line = l.last.as_ref().map(|r| r.again.clone());
    if let Some((ride, workout)) = starts
        && Some(ride) == line
    {
        world.resource_mut::<ConsoleState>().queue(workout);
    }
}

fn keep(world: &mut World, choice: &RideChoice, joined: bool) {
    let place = label(world, choice);
    let last = if joined {
        let Some((again, with)) = shared(world) else {
            return;
        };
        LastRide {
            again,
            place,
            with,
            alone: Some(choice.to_line()),
            workout: None,
        }
    } else {
        LastRide {
            again: choice.to_line(),
            place,
            ..default()
        }
    };
    let running = world
        .get_resource::<crate::workout::Workouts>()
        .is_some_and(|w| w.0.run().is_some());
    let mut l = world.resource_mut::<LastRides>();
    let workout = l.workout.clone().filter(|_| running);
    l.current = true;
    set(&mut l, LastRide { workout, ..last });
}

fn set(l: &mut LastRides, last: LastRide) {
    if !last.is_valid() || l.last.as_ref() == Some(&last) {
        return;
    }
    if let Some(f) = &l.files
        && let Err(e) = config::save_last_ride(f, &last)
    {
        warn!("the last ride is not kept: {e}");
    }
    l.last = Some(last);
}

/// The ride ends in the room: one that the command line named is kept now.
pub(super) fn left(world: &mut World) {
    if !world.contains_resource::<LastRides>() {
        return;
    }
    if !world.resource::<LastRides>().current {
        let choice = world
            .get_resource::<CurrentRide>()
            .map(|c| c.choice.clone());
        if let Some(c) = choice {
            keep(world, &c, super::on_shared_ride(world));
        }
    }
    world.resource_mut::<LastRides>().current = false;
}

/// A workout was loaded (`line` starts it) …
pub fn workout_loaded(world: &mut World, line: String) {
    if let Some(mut l) = world.get_resource_mut::<LastRides>() {
        l.workout = Some(line);
    }
}

/// … or started: it is part of the ride now.
pub fn workout_started(world: &mut World) {
    if ocw_ui::room::in_room(world) {
        return;
    }
    let Some(mut l) = world.get_resource_mut::<LastRides>() else {
        return;
    };
    if l.current
        && let Some(last) = l.last.clone()
    {
        let workout = l.workout.clone();
        set(&mut l, LastRide { workout, ..last });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_lines_of_a_ride_are_kept() {
        let ok = |again: &str| {
            LastRide {
                again: again.into(),
                ..default()
            }
            .is_valid()
        };
        assert!(ok("ride.switch --route hills"));
        assert!(ok("room.join tuesday 47.1 9.5"));
        assert!(ok("join public") && ok("join \"ocw://127.0.0.1:47800\""));
        for bad in ["", "quit", "exec /x", "ride.switched", "join public\nquit"] {
            assert!(!ok(bad), "{bad:?}");
        }
        let with = |alone: Option<&str>, workout: Option<&str>| {
            LastRide {
                again: "join public".into(),
                alone: alone.map(Into::into),
                workout: workout.map(Into::into),
                ..default()
            }
            .is_valid()
        };
        assert!(with(
            Some("ride.switch --route loop"),
            Some("workout start --example short-demo")
        ));
        assert!(!with(Some("quit"), None) && !with(None, Some("quit")));
        assert!(!with(None, Some("workout stop")));
    }

    #[test]
    fn the_row_says_where_what_and_with_whom() {
        let mut r = LastRide {
            again: "ride.switch --route hills".into(),
            place: "Vaduz".into(),
            ..default()
        };
        assert_eq!(r.says(), "Vaduz, alone");
        r.workout = Some("workout start \"/home/ada/OCW/Workouts/Hill repeats.erg\"".into());
        assert_eq!(r.says(), "Vaduz, Hill repeats, alone");
        r.with = "Tuesday ride".into();
        r.workout = None;
        assert_eq!(r.says(), "Vaduz, Tuesday ride");
        assert!(!r.shown().alone);
        r.alone = Some("ride.switch --route hills".into());
        assert!(r.shown().alone);
    }
}
