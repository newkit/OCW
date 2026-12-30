//! The start room in the desktop app (spec 3.2.8 stage 1): with
//! `--start-room` the app's plugins run without a ride – no client, no
//! server link, no recording, no ride sound – and a ride can start from
//! there. Headless, with the plugins of [`crate::walk_tests`].

use std::path::Path;
use std::time::Duration;

use bevy::prelude::*;
use bevy::time::TimeUpdateStrategy;
use ocw_core::ProfileId;
use ocw_render::RideView;
use ocw_render::console::ConsoleState;
use ocw_ui::workshop::WorkshopState;
use ocw_ui::workshop::model::RoomItem;

use crate::connection::{ClientState, Link};
use crate::ride::CurrentRide;
use crate::room_list_tests::until;
use crate::settings::RiderProfiles;
use crate::walk_tests::{app_with, temp};

/// Every file under `dir`.
pub(crate) fn files(dir: &Path) -> Vec<String> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        if p.is_dir() {
            out.extend(files(&p));
        } else {
            out.push(p.display().to_string());
        }
    }
    out
}

/// The loudest sample of the next `seconds` of the app's sound.
pub(crate) fn loudest(app: &App, seconds: f32) -> f32 {
    let mixer = app
        .world()
        .resource::<crate::audio::GameAudio>()
        .recording_source()
        .0;
    let mut m = mixer.lock().unwrap();
    let mut buf = vec![0.0f32; (m.sample_rate() as f32 * seconds) as usize * 2];
    m.render(&mut buf, 2);
    buf.iter().fold(0.0, |a, x| a.max(x.abs()))
}

pub(crate) fn no_ride(app: &App) {
    let w = app.world();
    assert!(ocw_ui::room::in_room(w));
    assert!(!w.contains_resource::<ClientState>(), "a client");
    // The link owns the local server's thread.
    assert!(!w.contains_resource::<Link>(), "a server");
    assert!(!w.contains_resource::<CurrentRide>(), "a ride");
    let v = w.resource::<RideView>();
    assert!(v.no_ride && v.riders.is_empty());
    let ws = w.resource::<WorkshopState>();
    assert!(ws.scene.is_some(), "the workshop's scene is the room");
}

/// Ten minutes in the room, 0.1 s of game time per frame; then a ride.
#[test]
fn ten_minutes_in_the_start_room_start_nothing_of_a_ride() {
    let dir = temp("room-ten-minutes");
    let mut app = app_with(&dir, &["--start-room", "--record", "true"]);
    app.insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_millis(
        100,
    )));
    let from = app.world().resource::<Time<Virtual>>().elapsed();
    let mut loud = 0.0f32;
    for i in 0..6000 {
        app.update();
        if i % 10 == 0 {
            no_ride(&app);
            loud = loud.max(loudest(&app, 1.0));
        }
    }
    let stayed = app.world().resource::<Time<Virtual>>().elapsed() - from;
    assert!(stayed >= Duration::from_secs(599), "{stayed:?}");
    assert_eq!(loud, 0.0, "a sound in the room");
    let written: Vec<String> = files(&dir)
        .into_iter()
        .filter(|f| f.contains("rides") || f.ends_with(".fit") || f.contains("ctivities"))
        .collect();
    assert!(written.is_empty(), "{written:?}");

    // Only the menu can be heard in the room: weather left in the view (the
    // room's is empty now) makes no rain.
    let rain = ocw_weather::presets::preset("heavy-rain").expect("a preset");
    app.world_mut().resource_mut::<RideView>().weather = Some(ocw_render::weather::WeatherView {
        ground: ocw_weather::Ground::settled(&rain),
        wind_mps: 12.0,
        gust: 0.5,
        strikes: Vec::new(),
        summary: rain.hud(),
        attribution: None,
        session_s: 0.0,
        snow: None,
        rider_wind: None,
        physics: false,
        state: rain,
    });
    for _ in 0..5 {
        app.update();
    }
    assert!(app.world().resource::<RideView>().weather.is_some());
    assert_eq!(loudest(&app, 1.0), 0.0, "rain in the room");
    app.world_mut().resource_mut::<RideView>().weather = None;

    // Closing the workshop does not leave the room, and there is no ride
    // to save.
    app.world_mut()
        .resource_mut::<ConsoleState>()
        .queue("workshop close");
    app.world_mut()
        .resource_mut::<ConsoleState>()
        .queue("ride.save");
    for _ in 0..3 {
        app.update();
    }
    no_ride(&app);
    let log = app.world().resource::<ConsoleState>().log().join("\n");
    assert!(log.contains(ocw_ui::room::NOT_RIDING), "{log}");

    // A ride starts from the room.
    app.world_mut()
        .resource_mut::<ConsoleState>()
        .queue("ride.switch --route loop");
    // (The load runs on its own thread.)
    until(&mut app, "the ride's client", |w| {
        w.contains_resource::<ClientState>()
    });
    let log = app.world().resource::<ConsoleState>().log().join("\n");
    let w = app.world();
    assert!(w.contains_resource::<ClientState>(), "{log}");
    assert!(w.contains_resource::<Link>() && w.contains_resource::<CurrentRide>());
    assert!(!ocw_ui::room::in_room(w));
    assert!(!w.resource::<RideView>().no_ride);
    assert!(w.resource::<WorkshopState>().scene.is_none());
    for _ in 0..200 {
        app.update();
        std::thread::sleep(Duration::from_millis(5));
    }
    // (The server sends from its own thread.)
    until(&mut app, "the rider", |w| {
        !w.resource::<RideView>().riders.is_empty()
    });
    let v = app.world().resource::<RideView>();
    assert!(!v.riders.is_empty(), "the rider rides");
    // (The measurement of the silence above hears a ride.)
    assert!(loudest(&app, 1.0) > 0.0, "the ride has its sound");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Runs console lines, a few frames each, and returns the log.
pub(crate) fn run(app: &mut App, lines: &[&str]) -> String {
    for l in lines {
        app.world_mut().resource_mut::<ConsoleState>().queue(*l);
        for _ in 0..3 {
            app.update();
        }
    }
    app.world().resource::<ConsoleState>().log().join("\n")
}

/// A ride on the test loop out of the room, until the server has sent it.
pub(crate) fn ride(app: &mut App) -> ocw_render::RiderView {
    run(app, &["ride.switch --route loop"]);
    for _ in 0..2000 {
        app.update();
        // (The bike with its paint follows the hello by one message.)
        if let Some(r) = app.world().resource::<RideView>().local()
            && app
                .world()
                .resource::<ConsoleState>()
                .log()
                .join("\n")
                .contains("> workshop.apply")
        {
            let r = r.clone();
            for _ in 0..100 {
                app.update();
                std::thread::sleep(Duration::from_millis(2));
            }
            let now = app.world().resource::<RideView>().local().cloned();
            assert_eq!(now.as_ref().map(|n| n.bike), Some(r.bike), "the bike stays");
            return now.unwrap();
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!(
        "no ride: {}",
        app.world().resource::<ConsoleState>().log().join("\n")
    );
}

/// The bike shown on the room's stand.
fn on_stand(app: &App) -> String {
    let w = app.world().resource::<WorkshopState>().scene.as_ref();
    let w = w.expect("the room");
    w.bikes[w.stand].clone()
}

/// The bike on the stand is the one ridden (spec 3.2.8): chosen by the
/// console, not by the scene's own swap, by a rider without a profile.
#[test]
fn the_bike_on_the_stand_is_the_one_ridden() {
    let dir = temp("room-stand");
    let mut app = app_with(&dir, &["--start-room"]);
    assert_ne!(on_stand(&app), "mtb");
    // The room's focus is on the stand's bike, before and after.
    let focus = |app: &App| {
        let s = app.world().resource::<WorkshopState>();
        s.scene.as_ref().unwrap().room_sel
    };
    let bike_on_stand = |app: &App| {
        let s = app.world().resource::<WorkshopState>();
        RoomItem::Bike(s.scene.as_ref().unwrap().stand)
    };
    for _ in 0..300 {
        app.update();
    }
    // From the list to the bikes.
    run(&mut app, &["workshop open", "workshop room"]);
    for _ in 0..100 {
        app.update();
    }
    assert_eq!(focus(&app), Some(bike_on_stand(&app)));
    run(&mut app, &["bikes.select mtb"]);
    assert_eq!(on_stand(&app), "mtb");
    for _ in 0..10 {
        app.update();
    }
    assert_eq!(
        focus(&app),
        Some(bike_on_stand(&app)),
        "not the folding bike's hook"
    );
    assert_eq!(ride(&mut app).bike, ProfileId::Mountain);
    let c = &app.world().resource::<ClientState>().0;
    assert_eq!(
        c.profile().bike,
        ProfileId::Mountain,
        "the prediction's bike"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// The same when the garage kept another bike from an earlier session than
/// the rider's: nothing was changed in the room.
#[test]
fn a_bike_kept_on_the_stand_is_the_one_ridden() {
    let dir = temp("room-kept");
    let mut app = app_with(&dir, &["--start-room"]);
    {
        // As the wallet's file brings it: on the stand from the start.
        let w = app.world_mut();
        w.resource_mut::<WorkshopState>()
            .wallet
            .select("Rider", "mtb")
            .unwrap();
        w.resource_mut::<WorkshopState>().scene = None;
    }
    app.update();
    assert_eq!(on_stand(&app), "mtb");
    let changed = |app: &App| {
        let s = app.world().resource::<WorkshopState>();
        s.scene.as_ref().unwrap().changed
    };
    assert!(!changed(&app));
    assert_eq!(ride(&mut app).bike, ProfileId::Mountain);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Profiles that can be "saved" (the test app has no file for them).
pub(crate) struct Kept;

impl ocw_ui::profiles::ProfilesStore for Kept {
    fn write(&self, _: &str) -> Result<(), String> {
        Ok(())
    }
    fn describe(&self) -> String {
        "nowhere".into()
    }
}

/// The room shows the bikes of the rider chosen now, and that rider rides
/// (spec 3.2.8): also after bikes were changed for another one before.
#[test]
fn the_room_follows_the_chosen_rider_and_they_ride() {
    let dir = temp("room-rider");
    let mut app = app_with(&dir, &["--start-room"]);
    app.world_mut().resource_mut::<RiderProfiles>().path = Some(std::sync::Arc::new(Kept));
    let shown = |app: &App| app.world().resource::<RiderProfiles>().riding.name.clone();
    assert_eq!(shown(&app), "Rider");
    run(&mut app, &["bikes.select mtb"]);
    let log = run(
        &mut app,
        &[
            "riders.add \"Bea Climber\" --weight 58 --bike gravel",
            "riders.select \"Bea Climber\"",
        ],
    );
    assert_eq!(shown(&app), "Bea Climber", "{log}");
    assert!(!log.contains("next start"), "{log}");
    assert_eq!(
        on_stand(&app),
        "gravel",
        "her bike, not the bike of \"Rider\""
    );
    // Her bike on the Riders page goes on the stand too.
    run(&mut app, &["riders.edit \"Bea Climber\" --bike tt"]);
    assert_eq!(on_stand(&app), "tt");
    run(&mut app, &["bikes.select mtb"]);
    assert_eq!(on_stand(&app), "mtb");
    let r = ride(&mut app);
    assert_eq!(
        (r.name.as_str(), r.bike),
        ("Bea Climber", ProfileId::Mountain)
    );
    let c = &app.world().resource::<ClientState>().0;
    assert_eq!(c.profile().rider_mass_kg, 58.0);
    // In the ride a choice waits for the next ride, as before.
    let log = run(&mut app, &["riders.select \"Ada Rider\""]);
    assert!(log.contains("next start"), "{log}");
    assert_eq!(shown(&app), "Bea Climber");
    let _ = std::fs::remove_dir_all(&dir);
}

/// `--name` stays the ride's name, whoever is chosen in the room.
#[test]
fn a_name_given_at_the_start_stays_out_of_the_room() {
    let dir = temp("room-name");
    let mut app = app_with(&dir, &["--start-room", "--name", "Guest"]);
    app.world_mut().resource_mut::<RiderProfiles>().path = Some(std::sync::Arc::new(Kept));
    run(&mut app, &["riders.select \"Ada Rider\""]);
    assert_eq!(ride(&mut app).name, "Guest");
    let _ = std::fs::remove_dir_all(&dir);
}

/// `sim.power` in the room sets the virtual trainer for the ride; the
/// keys' negative watts are the ride's alone.
#[test]
fn the_virtual_trainers_power_set_in_the_room_is_ridden() {
    let dir = temp("room-power");
    let mut app = app_with(&dir, &["--start-room"]);
    let log = run(&mut app, &["sim.power 123"]);
    assert!(log.contains("virtual power 123 W"), "{log}");
    let log = run(&mut app, &["sim.power -50"]);
    assert!(log.contains(ocw_ui::room::NOT_RIDING), "{log}");
    no_ride(&app);
    ride(&mut app);
    let c = &app.world().resource::<ClientState>().0;
    assert_eq!(c.device_power_w(), 123.0);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Without the option the same app rides from its first frame.
#[test]
fn without_the_option_the_app_rides_from_the_first_frame() {
    let dir = temp("room-off");
    let app = app_with(&dir, &["--start-choice", "local"]);
    let w = app.world();
    assert!(w.contains_resource::<ClientState>() && w.contains_resource::<Link>());
    assert!(!w.contains_resource::<ocw_ui::room::Whereabouts>());
    assert!(!w.resource::<RideView>().no_ride);
    assert!(w.resource::<WorkshopState>().scene.is_none());
    let _ = std::fs::remove_dir_all(&dir);
}
