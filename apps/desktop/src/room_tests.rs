//! The start room in the desktop app (spec 3.2.8 stage 1): with
//! `--start-room` the app's plugins run without a ride – no client, no
//! server link, no recording, no ride sound – and a ride can start from
//! there. Headless, with the plugins of [`crate::walk_tests`].

use std::path::Path;
use std::time::Duration;

use bevy::prelude::*;
use bevy::time::TimeUpdateStrategy;
use ocw_render::RideView;
use ocw_render::console::ConsoleState;
use ocw_ui::workshop::WorkshopState;

use crate::connection::{ClientState, Link};
use crate::ride::CurrentRide;
use crate::walk_tests::{app_with, temp};

/// Every file under `dir`.
fn files(dir: &Path) -> Vec<String> {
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
fn loudest(app: &App, seconds: f32) -> f32 {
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

fn no_ride(app: &App) {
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
    for _ in 0..600 {
        app.update();
        if app.world().contains_resource::<ClientState>() {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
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
    let v = app.world().resource::<RideView>();
    assert!(!v.riders.is_empty(), "the rider rides");
    // (The measurement of the silence above hears a ride.)
    assert!(loudest(&app, 1.0) > 0.0, "the ride has its sound");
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
