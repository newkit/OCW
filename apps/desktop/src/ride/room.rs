//! Between the start room and a ride (spec 3.2.8 stage 2, desktop).
//!
//! **There:** a ride started in the room loads behind it: [`strip`] says
//! what loads and how far (`super::progress`), `ride.cancel` gives it up –
//! the load itself runs to its next check, its result is not taken –, and a
//! ride that did not start says why on a page of the room
//! (`ocw_ui::room::failed`). The loaded ride comes in under the ride's
//! cover ([`cover`]).
//!
//! **Back:** `ride.end room` ([`to_room`], [`go_to_room`]) saves the ride, ends its server
//! (a hosted one with its port, voice server and router ports), takes the
//! client, the world and everything else of the session out and shows the
//! room; `ride.end quit` saves and quits. A host others ride with is asked
//! first (`--yes` answers it, the menu's question runs that). Which rides
//! may end there: [`access`].
//!
//! The end card comes at a route's end, only in a ride out of the room
//! (`ocw_ui::room::RoomAccess::Home`): never in a kiosk.

use std::sync::atomic::Ordering;

use bevy::prelude::*;
use clap::{Arg, ArgAction, Command};
use ocw_client::menu::model::{Action, EndTo};
use ocw_client::menu::room::{
    FinishWatch, Keeping, LoadStrip, RoomList, TrainerNow, WITHOUT_TRAINER, ride_numbers,
    saved_note,
};
use ocw_client::recording::RecordingId;
use ocw_render::console::{ConsoleAppExt, ConsoleCommand, ConsoleState, Permission};
use ocw_ui::join::JoinUi;
use ocw_ui::menu::MenuState;
use ocw_ui::room::{RoomAccess, RoomPages, in_room};
use ocw_ui::start_cover::{CoverFor, RideReady, StartCover};

use super::{Pending, Then, host, join, public};
use crate::Args;
use crate::connection::{self, ClientState, Link, SessionStart};
use crate::recording::{Ended, Recording};

/// Whether this start's rides may end in the room: a start in the room and
/// its rides, always; a start that rode at once when the rider asks for it
/// (*End ride*), nothing opens it there by itself. A kiosk (`--no-hearts`),
/// VR and a portrait never have it.
pub fn access(args: &Args) -> RoomAccess {
    if args.no_hearts || args.vr || args.vr_sim || args.portrait.is_some() {
        RoomAccess::Never
    } else if crate::start::start_mode(args) == crate::start::StartMode::Room {
        RoomAccess::Home
    } else {
        RoomAccess::Asked
    }
}

pub(super) fn build(app: &mut App) {
    let access = access(app.world().resource::<Args>());
    app.insert_resource(access)
        .add_systems(First, go_to_room)
        .add_systems(PreUpdate, show_load.after(super::finish_switch))
        // (After the strip: the ride it starts takes the strip over.)
        .add_systems(PreUpdate, super::retired::answered.after(show_load))
        .add_systems(
            Update,
            (ride_ready, end_card, keeping.run_if(ocw_ui::room::in_ride)),
        )
        .console_command(ConsoleCommand::new(
            Permission::User,
            Command::new("ride.end")
                .about("End the ride (it is saved first): back to the start room, or quit the app")
                .arg(
                    Arg::new("to")
                        .value_parser(["room", "quit"])
                        .default_value("room"),
                )
                .arg(
                    Arg::new("yes")
                        .long("yes")
                        .action(ArgAction::SetTrue)
                        .help("Do not ask, also when others ride on this app's server"),
                ),
            |world, m| {
                let to = match m.get_one::<String>("to").map(String::as_str) {
                    Some("quit") => EndTo::Quit,
                    _ => EndTo::Room,
                };
                end(world, to, m.get_flag("yes"))
            },
        ))
        .console_command(ConsoleCommand::new(
            Permission::User,
            Command::new("ride.cancel").about("Give up the ride being loaded in the start room"),
            |world, _| cancel(world),
        ))
        .console_command(ConsoleCommand::new(
            Permission::User,
            Command::new(WITHOUT_TRAINER)
                .about("Ride now, without waiting for the trainer that is connecting: the test rider pedals until it is there"),
            |world, _| {
                let waited = world
                    .get_resource_mut::<RoomPages>()
                    .and_then(|mut p| p.waiting.take());
                let name = waited.ok_or("no ride waits for a trainer")?;
                test_rider(world);
                Ok(format!("riding without {name} until it is connected"))
            },
        ))
        .add_systems(
            PreUpdate,
            fill_list.after(super::finish_switch).before(show_load),
        );
}

/// Somebody pedals: the test rider, until a trainer is connected.
fn test_rider(world: &mut World) {
    if let Some(mut d) = world.get_resource_mut::<crate::devices::Devices>() {
        d.ensure_virtual();
    }
}

/// What only the app knows of the room's list (spec 3.2.8): who rides, the
/// last ride, whether there is a public server and whether the test rider
/// was asked for.
fn fill_list(world: &mut World) {
    if !in_room(world) {
        return;
    }
    let args = world.resource::<Args>();
    // `--name` gave another name than the rider's?
    let own = world
        .get_resource::<super::RoomRider>()
        .is_none_or(|r| r.0 == args.name);
    let list = RoomList {
        rider: if own {
            crate::settings::local_rider(world).name
        } else {
            args.name.clone()
        },
        again: super::again::shown(world),
        trainer: if args.virtual_trainer {
            TrainerNow::TestRider
        } else {
            TrainerNow::Missing
        },
        public: public::url(world).is_some(),
        // Filled where the list is shown.
        rooms: String::new(),
        planned: String::new(),
    };
    let mut pages = world.get_resource_or_init::<RoomPages>();
    if pages.list != list {
        pages.list = list;
    }
}

// ---------------------------------------------------------------- there

/// What is being loaded for the rider waiting in the room; `None`: nothing
/// (or a question is open about it).
fn strip(world: &World) -> Option<LoadStrip> {
    if let Some(p) = &world.resource::<Pending>().0 {
        let now = p.progress.now();
        let hosting = p.follow.as_ref().is_some_and(|f| f.then == Then::Host);
        // Loaded, but the voice server or the router are not done.
        let services = now.text == super::LOADED && hosting && !host::services_ready(world);
        return Some(LoadStrip {
            place: p.place.clone(),
            step: if services {
                "starting your server".into()
            } else {
                now.text
            },
            fraction: now.fraction,
        });
    }
    if let Some(place) = super::retired::asking(world) {
        return Some(LoadStrip {
            place,
            step: "asking the map server where it starts".into(),
            fraction: None,
        });
    }
    if let Some(place) = ocw_ui::rooms::asking(world) {
        return Some(LoadStrip {
            place,
            step: "asking whether it is open".into(),
            fraction: None,
        });
    }
    if let Some(s) = public::loading(world) {
        return Some(s);
    }
    if world
        .get_resource::<JoinUi>()
        .is_some_and(|j| j.info.flow.busy())
        && !join::waits_for_trust(world)
    {
        return Some(LoadStrip {
            place: "Shared ride".into(),
            step: "connecting to the server".into(),
            fraction: None,
        });
    }
    None
}

/// Whether something leads to another ride now: a load, the public server's
/// answer, a join (its question of trust too).
pub(super) fn ride_on_the_way(world: &World) -> bool {
    strip(world).is_some()
        || world
            .get_resource::<JoinUi>()
            .is_some_and(|j| j.info.flow.busy())
}

fn show_load(world: &mut World) {
    if !in_room(world) {
        return;
    }
    let now = strip(world);
    let mut pages = world.get_resource_or_init::<RoomPages>();
    if pages.loading != now {
        pages.loading = now;
    }
}

/// `ride.cancel`: the rider stays in the room. A load that runs goes on to
/// its next check and nobody takes its result; a join's connection and a
/// host start's port and services are closed.
fn cancel(world: &mut World) -> Result<String, String> {
    // Loaded, but not in sight yet: nothing of it was ridden.
    if !in_room(world)
        && ocw_ui::room::ends_in_room(world)
        && world
            .get_resource::<StartCover>()
            .is_some_and(|c| c.cover == CoverFor::Ride && c.covered())
    {
        to_room(world, ToRoom::default());
        return Ok("cancelled".into());
    }
    if !in_room(world) || strip(world).is_none() {
        return Err("no ride is being loaded in the start room".into());
    }
    give_up(world);
    info!("start room: the load was cancelled");
    Ok("cancelled".into())
}

/// The load for `then` ends, if that is the one that runs.
pub(super) fn drop_load(world: &mut World, then: Then) {
    let p = world.resource::<Pending>();
    let its = |p: &super::Load| p.follow.as_ref().is_some_and(|f| f.then == then);
    if p.0.as_ref().is_some_and(its) {
        end_load(world);
    }
}

fn end_load(world: &mut World) {
    if let Some(p) = world.resource_mut::<Pending>().0.take() {
        p.progress.cancel();
    }
    world.resource_mut::<super::Loading>().0 = None;
    uncover(world);
}

/// Ends whatever leads to another ride: the load, a join, a host start.
fn give_up(world: &mut World) {
    end_load(world);
    super::retired::cancel(world);
    ocw_ui::rooms::cancel(world);
    public::cancel(world);
    host::cancel_start(world);
    if world.contains_resource::<JoinUi>() {
        join::left(world);
    }
}

/// A ride out of the room comes in under the ride's cover: until its server
/// answered and the frames are steady.
pub(crate) fn cover(world: &mut World) {
    // Without a trainer the test rider pedals: the rider was asked.
    if matches!(
        ocw_ui::room::trainer(world),
        TrainerNow::Missing | TrainerNow::TestRider
    ) {
        test_rider(world);
    }
    world.insert_resource(RideReady(false));
    world.insert_resource(StartCover::new(CoverFor::Ride));
}

/// The cover of a ride that does not come after all goes.
pub(super) fn uncover(world: &mut World) {
    if in_room(world)
        && world
            .get_resource::<StartCover>()
            .is_some_and(|c| c.cover == CoverFor::Ride)
    {
        world.remove_resource::<StartCover>();
    }
}

/// The ride is there: its server placed the rider, and the trainer it waits
/// for (spec 3.2.8) is connected or not waited for any more.
fn ride_ready(
    client: Option<Res<ClientState>>,
    pages: Option<Res<RoomPages>>,
    ready: Option<ResMut<RideReady>>,
) {
    let on = client.is_some_and(|c| c.0.rider_id().is_some())
        && pages.is_none_or(|p| p.waiting.is_none());
    if let Some(mut r) = ready
        && r.0 != on
    {
        r.0 = on;
    }
}

// ----------------------------------------------------------------- back

/// Whether the ride would be saved if it ended now (the pages' text).
fn keeping(world: &mut World) {
    let Some(rec) = world.get_resource::<Recording>() else {
        return;
    };
    let rule = crate::recording::keep_rule(world);
    let r = &rec.recorder;
    let now = if !rec.enabled {
        Keeping::Off
    } else if rule.keeps(r.duration_s(), r.distance_m()) {
        Keeping::Saved
    } else {
        Keeping::Short(rule.limits(ocw_ui::settings::units(world)))
    };
    let mut pages = world.get_resource_or_init::<RoomPages>();
    if pages.keeping != now {
        pages.keeping = now;
    }
}

/// The last try to end the ride of this recording could not save it: the
/// next one ends that ride – no other – all the same.
#[derive(Resource, PartialEq)]
struct NotSaved(Option<RecordingId>);

/// Which ride [`NotSaved`] is about.
fn recording_id(world: &World) -> Option<RecordingId> {
    world
        .get_resource::<Recording>()
        .and_then(|r| r.recorder.id())
}

/// `ride.end` (see the module docs).
fn end(world: &mut World, to: EndTo, yes: bool) -> Result<String, String> {
    if in_room(world) {
        return match to {
            EndTo::Room => Err(ocw_ui::room::NOT_RIDING.into()),
            EndTo::Quit => Ok(quit(world)),
        };
    }
    if to == EndTo::Room && !ocw_ui::room::ends_in_room(world) {
        return Err("this start has no start room: the ride ends with the app (quit)".into());
    }
    let others = world
        .get_resource::<connection::HostCounts>()
        .map_or(0, |c| c.0.riders.load(Ordering::Relaxed).saturating_sub(1));
    if others > 0 && world.contains_resource::<host::Hosting>() && !yes {
        world
            .resource_mut::<MenuState>()
            .queue(Action::AskEndHosted(to));
        return Ok(format!("{others} on your server: asking first"));
    }
    match to {
        EndTo::Room => {
            to_room(world, ToRoom::default());
            Ok("ending the ride".into())
        }
        EndTo::Quit => {
            save(world)?;
            Ok(quit(world))
        }
    }
}

fn quit(world: &mut World) -> String {
    // Nothing more is recorded in this last frame.
    if let Some(mut r) = world.get_resource_mut::<Recording>() {
        r.enabled = false;
    }
    if let Some(p) = &world.resource::<Pending>().0 {
        p.progress.cancel();
    }
    world.write_message(AppExit::Success);
    "bye".into()
}

/// Saves the ride before it ends; says what became of it. `Err`: it could
/// not be written – the ride goes on, with its recording; ended once more
/// it ends anyway (its file so far is closed at the next start).
fn save(world: &mut World) -> Result<String, String> {
    let (m, s) = world.get_resource::<Recording>().map_or((0.0, 0.0), |r| {
        (r.recorder.distance_m(), r.recorder.duration_s())
    });
    let units = ocw_ui::settings::units(world);
    let this = NotSaved(recording_id(world));
    // (Also where nothing is recorded: a Strava recording has its own file.)
    crate::strava::recording::stop(world);
    match super::try_save_ride(world) {
        Ok(ended) => {
            world.remove_resource::<NotSaved>();
            Ok(match ended {
                Ended::Saved(_) => saved_note(m, s, units),
                Ended::Short(note) => note,
                Ended::Nothing => String::new(),
            })
        }
        Err(e) => {
            error!("cannot save ride: {e}");
            if world.remove_resource::<NotSaved>().as_ref() == Some(&this) {
                return Ok(format!("The ride could not be saved: {e}"));
            }
            world.insert_resource(this);
            let msg = format!(
                "The ride could not be saved, so it goes on: {e}. End it again to end it without saving."
            );
            super::show_app_message(world, msg.clone());
            Err(msg)
        }
    }
}

/// The ride ends in the start room, at the head of the next frame
/// ([`go_to_room`]).
#[derive(Resource, Debug, Clone, Default)]
pub(super) struct ToRoom {
    /// The rider left a shared ride (the log line the kiosk scripts read).
    pub left: bool,
    /// Why the ride cannot go on, also when it cannot be saved: said in the
    /// room.
    pub why: Option<String>,
}

pub(super) fn to_room(world: &mut World, how: ToRoom) {
    world.insert_resource(how);
}

/// Ends the ride for [`to_room`]. At the very head of a frame: later the
/// ride's and the drawing systems have already asked whether there is a ride
/// or a world, and it must not be gone when they run.
pub(crate) fn go_to_room(world: &mut World) {
    let Some(how) = world.remove_resource::<ToRoom>() else {
        return;
    };
    if in_room(world) {
        return;
    }
    if how.why.is_some() {
        let this = NotSaved(recording_id(world));
        world.insert_resource(this);
    }
    let said = match leave_ride(world) {
        Ok(said) if how.left => format!("{}{said}", join::LEFT_MARK),
        Ok(said) => said,
        Err(e) => e,
    };
    info!("{said}");
    world.resource_mut::<ConsoleState>().print(said);
    if let Some(why) = how.why {
        ocw_ui::room::say(world, why);
    }
}

/// The ride is saved, then everything of it ends; the room opens.
fn leave_ride(world: &mut World) -> Result<String, String> {
    let note = save(world)?;
    super::again::left(world);
    let rider = world
        .get_resource::<crate::settings::RiderProfiles>()
        .map(|p| p.riding.name.clone());
    give_up(world);
    let hosted = world.remove_resource::<host::Hosting>().is_some();
    // The workout and the trainer: no last climb or target power.
    end_workout(world);
    // The server first: a local or hosted one's thread ends here (its port
    // closes), a joined one hears the goodbye. Then the client.
    world.remove_resource::<Link>();
    host::stop_services(world);
    world.remove_resource::<ClientState>();
    world.remove_resource::<SessionStart>();
    world.remove_resource::<connection::HostCounts>();
    world.remove_resource::<connection::NetSim>();
    world.insert_resource(connection::HostStart::default());
    world.insert_resource(connection::PendingLink::default());
    world.insert_resource(connection::Replay::default());
    world.insert_resource(connection::WorldChangeInbox::default());
    world.insert_resource(connection::LinkNotice::default());
    world.insert_resource(super::PendingFollow::default());
    world.insert_resource(super::SharedRestart::default());
    crate::reconnect::on_new_session(world, false);
    // The world and its stream (its tile thread).
    world.remove_resource::<super::CurrentRide>();
    world.remove_resource::<connection::FreeRideSetup>();
    super::remove_world(world);
    world.remove_resource::<crate::activities::SessionFolder>();
    world.remove_resource::<StartCover>();
    super::off_the_server(&mut world.resource_mut::<Args>());
    world.resource_mut::<ConsoleState>().permission = Permission::Dev;

    ocw_ui::room::back_to_room(world);
    if let Some(r) = rider {
        world.insert_resource(super::RoomRider(r));
    }
    // A rider chosen or changed in the ride counts from the next one: from
    // now on, as in the room (unless the command line named one).
    if world.resource::<Args>().rider.is_none()
        && !ocw_ui::profiles::account_rider(world)
        && let Some(mut p) = world.get_resource_mut::<crate::settings::RiderProfiles>()
    {
        let chosen = p.riders.active();
        if p.riding != chosen {
            p.riding = chosen;
        }
    }
    ocw_render::rebuild_scene(world);
    super::refresh_catalog(world);
    if !note.is_empty() {
        ocw_ui::room::say(world, note.clone());
    }
    info!(hosted, "start room: back from the ride");
    Ok(match note.as_str() {
        "" => "back in the room".into(),
        n => format!("back in the room. {n}"),
    })
}

/// A running workout ends with its ride, and the trainer gets a flat road.
fn end_workout(world: &mut World) {
    if !world.contains_resource::<crate::devices::Trainer>() {
        return;
    }
    world.resource_scope(|world, mut t: Mut<crate::devices::Trainer>| {
        if let Some(mut w) = world.get_resource_mut::<crate::workout::Workouts>()
            && w.0.run().is_some()
        {
            let _ = w.0.stop(&mut t.0);
        }
        let browser = world
            .get_resource::<crate::bridge::Bridge>()
            .is_some_and(|b| b.browser_controls());
        if let Some(cmd) = t.0.rest()
            && !browser
            && let Some(d) = world.get_resource::<crate::devices::Devices>()
        {
            d.command_all(cmd);
        }
    });
}

/// The end card at a route's end, once per ride, when nothing else is open.
fn end_card(world: &mut World, mut watch: Local<(u64, FinishWatch, bool)>) {
    if !ocw_ui::room::from_room(world) {
        *watch = default();
        return;
    }
    let (Some(c), Some(start)) = (
        world.get_resource::<ClientState>(),
        world.get_resource::<SessionStart>(),
    ) else {
        return;
    };
    let key = start.0.to_bits();
    if watch.0 != key {
        *watch = (key, FinishWatch::default(), false);
    }
    if watch.1.step(c.0.route_to_go_m()) {
        watch.2 = true;
    }
    let now = crate::recording::game_now(world);
    let busy = c.0.results_showing(now)
        || world.resource::<Pending>().0.is_some()
        || world
            .get_resource::<StartCover>()
            .is_some_and(StartCover::covered)
        || world
            .get_resource::<MenuState>()
            .is_none_or(|m| m.menu.is_open())
        || world
            .get_resource::<ocw_ui::workshop::WorkshopState>()
            .is_some_and(|w| w.scene.is_some())
        || world.resource::<ConsoleState>().is_open();
    if !watch.2 || busy {
        return;
    }
    watch.2 = false;
    let units = ocw_ui::settings::units(world);
    let numbers = world
        .get_resource::<Recording>()
        .map(|r| ride_numbers(r.recorder.records(), units))
        .unwrap_or_default();
    info!("the route's end: the end card");
    ocw_ui::room::show_end_card(world, numbers);
}
