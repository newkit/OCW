//! From *Ride* to the ride in sight (spec 3.2.8 stage 10): the ride begins
//! with its first picture, the strip goes on over the cover, and what is
//! loaded ahead in the room. Headless, with the desktop's plugins and the
//! app's own cover (as `there_and_back_tests`).

use std::sync::atomic::Ordering;

use bevy::prelude::*;
use ocw_client::menu::model::Page;
use ocw_ui::menu::MenuState;
use ocw_ui::room::RoomPages;
use ocw_ui::start_cover::{CoverFor, StartCover};

use crate::connection::ClientState;
use crate::recording::Recording;
use crate::ride::ahead::LoadsAhead;
use crate::room_tests::{no_ride, run};
use crate::there_and_back_tests::{frames, log, page, riding, room, slow, until};
use crate::walk_tests::temp;

fn covered(w: &World) -> bool {
    w.get_resource::<StartCover>().is_some_and(|c| c.covered())
}

/// The world's file and the line that rides it alone.
fn town(dir: &std::path::Path) -> String {
    let world = dir.join("streamtown.ocwpkg");
    std::fs::write(&world, crate::world_stream::tests::package().to_bytes()).unwrap();
    format!(
        "ride.switch --world {} --free-ride --start 4000,500",
        world.display()
    )
}

/// However long the cover stays (here a trainer pedals 150 W under it), the
/// first picture has the clock at 0:00:00 and the rider at the start; time,
/// distance and the recording begin there.
#[test]
fn the_ride_begins_with_its_first_picture() {
    let dir = temp("sight-first");
    let mut app = room(&dir);
    let line = town(&dir);
    run(&mut app, &[&line]);
    until(&mut app, "the ride's client", riding);
    // *Ride again* brings its workout, and S is pressed at once.
    run(
        &mut app,
        &["workout start --example short-demo", "strava.record start"],
    );
    let strava = |w: &World| {
        w.resource::<crate::strava::recording::StravaRec>()
            .0
            .samples()
    };
    let workout = |w: &World| w.resource::<ocw_render::RideView>().workout.clone();
    let first_step = workout(app.world());
    assert!(first_step.is_some(), "{}", log(&app));
    let mut under = 0;
    let at = |w: &World| {
        let c = &w.resource::<ClientState>().0;
        (
            w.resource::<ocw_render::RideView>().elapsed_s,
            c.state().distance,
            c.state().speed,
        )
    };
    while covered(app.world()) {
        if under < 250 {
            // (A slow computer: 5 s.)
            app.insert_resource(StartCover::new(CoverFor::Ride));
        }
        frames(&mut app, 1);
        under += 1;
        assert!(under < 5000, "{}", log(&app));
        if covered(app.world()) {
            assert_eq!(at(app.world()), (0.0, 0.0, 0.0), "under the cover");
            let r = &app.world().resource::<Recording>().recorder;
            assert!(r.records().is_empty(), "recorded under the cover");
            assert_eq!(strava(app.world()), 0, "recorded for Strava");
            assert_eq!(workout(app.world()), first_step, "the workout stands");
        }
    }
    assert!(under > 250, "there was a cover");
    // The first picture.
    let (t, s, _) = at(app.world());
    assert!(t < 0.2, "the clock stands at {t} s");
    assert!(s < 0.2, "{s} m ridden already");
    until(&mut app, "the ride", |w| {
        at(w).0 >= 3.0 && at(w).1 > 1.0 && w.resource::<Recording>().recorder.duration_s() >= 2.0
    });
    let (t, ..) = at(app.world());
    let r = app.world().resource::<Recording>().recorder.duration_s();
    assert!((t - r).abs() < 1.5, "clock {t} s, recorded {r} s");
    assert!(strava(app.world()) >= 2);
    assert_ne!(workout(app.world()), first_step);
    // A restart on a server: the clock begins again too.
    app.world_mut().resource_mut::<crate::Args>().server = Some("127.0.0.1:47800".into());
    run(&mut app, &["ride.restart"]);
    until(&mut app, "the clock at the start", |w| at(w).0 < 1.0);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The strip with its *Cancel* stays over the cover; *Cancel* leads to the
/// room at once, and nothing of the ride is kept.
#[test]
fn cancel_works_until_the_ride_is_in_sight() {
    let dir = temp("sight-cancel");
    let mut app = room(&dir);
    let line = town(&dir);
    run(&mut app, &[&line]);
    until(&mut app, "the ride behind its cover", |w| {
        riding(w) && covered(w)
    });
    frames(&mut app, 2);
    assert!(covered(app.world()));
    assert_eq!(page(&app), Some(Page::LoadingRide));
    let strip = app.world().resource::<RoomPages>().loading.clone().unwrap();
    assert!(
        !strip.place.is_empty() && !strip.step.is_empty(),
        "{strip:?}"
    );
    assert!(
        app.world()
            .resource::<ocw_render::menu::MenuView>()
            .over_cover
    );
    let said = run(&mut app, &["ride.cancel"]);
    assert!(said.contains("cancelled"), "{said}");
    no_ride(&app);
    assert!(!covered(app.world()));
    let fit = crate::room_tests::files(&dir)
        .iter()
        .filter(|f| f.ends_with(".fit"))
        .count();
    assert_eq!(fit, 0, "a file of a ride nobody saw");
    // In sight there is nothing to cancel, and no strip.
    run(&mut app, &[&line]);
    until(&mut app, "the ride in sight", |w| riding(w) && !covered(w));
    frames(&mut app, 2);
    assert_eq!(page(&app), None);
    assert!(app.world().resource::<RoomPages>().loading.is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

/// The last ride is loaded while the rider looks round the room; the press
/// takes that load over. Another ride drops it, `off` loads nothing.
#[test]
fn the_last_ride_is_loaded_before_the_press() {
    let dir = temp("sight-ahead");
    let mut app = room(&dir);
    let line = town(&dir);
    run(&mut app, &[&line]);
    until(&mut app, "the ride", |w| riding(w) && !covered(w));
    run(&mut app, &["ride.end"]);
    no_ride(&app);
    let (slow, go) = slow(&mut app);
    let loads = || slow.started.load(Ordering::SeqCst);
    app.insert_resource(LoadsAhead);
    // Nothing unasked with `off`.
    run(&mut app, &["set worlds.prepare off"]);
    let t = std::time::Instant::now();
    while t.elapsed().as_secs_f64() < 6.0 {
        frames(&mut app, 5);
    }
    assert_eq!(loads(), 0, "loaded with the setting off");
    // The rider sees nothing of the load ahead: no strip, no ride.
    run(&mut app, &["set worlds.prepare kept"]);
    until(&mut app, "the load ahead", |_| loads() == 1);
    frames(&mut app, 5);
    assert!(app.world().resource::<RoomPages>().loading.is_none());
    assert_ne!(page(&app), Some(Page::LoadingRide));
    assert!(!app.world().contains_resource::<ClientState>());
    // The press during the load: the same load goes on, now with its strip.
    run(&mut app, &[&line]);
    frames(&mut app, 3);
    assert_eq!(page(&app), Some(Page::LoadingRide));
    go.send(Ok(())).unwrap();
    until(&mut app, "the prepared ride", |w| riding(w) && !covered(w));
    assert_eq!(loads(), 1, "loaded twice");
    run(&mut app, &["ride.end"]);
    no_ride(&app);
    until(&mut app, "the next load ahead", |_| loads() == 2);
    // Another ride: the one prepared is dropped, never ridden.
    run(&mut app, &["ride.switch --route hills"]);
    go.send(Ok(())).unwrap();
    go.send(Ok(())).unwrap();
    until(&mut app, "the other ride", |w| riding(w) && !covered(w));
    assert_eq!(
        app.world().resource::<ClientState>().0.course_name(),
        "Test Hills"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// The hello of a join says that its course still has to load: the server
/// leaves the rider at the start.
#[test]
fn a_join_asks_to_be_held() {
    use ocw_protocol::v1::client_message::Msg;
    let dir = temp("sight-hello");
    let mut app = room(&dir);
    let hello = crate::connection::rider_hello(app.world_mut());
    match ocw_protocol::decode_client(&hello) {
        Ok(Msg::Hello(h)) => assert!(h.holds_start && h.world.is_none()),
        other => panic!("{other:?}"),
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// A load ahead that fails says nothing; the press loads again.
#[test]
fn a_failed_load_ahead_is_silent_and_the_press_tries_again() {
    let dir = temp("sight-failed");
    let mut app = room(&dir);
    let line = town(&dir);
    run(&mut app, &[&line]);
    until(&mut app, "the ride", |w| riding(w) && !covered(w));
    run(&mut app, &["ride.end"]);
    let (slow, go) = slow(&mut app);
    app.insert_resource(LoadsAhead);
    until(&mut app, "the load ahead", |_| {
        slow.started.load(Ordering::SeqCst) == 1
    });
    go.send(Err("no connection".into())).unwrap();
    let t = std::time::Instant::now();
    while t.elapsed().as_secs_f64() < 2.0 {
        frames(&mut app, 5);
    }
    assert_ne!(
        app.world().resource::<MenuState>().menu.page(),
        Some(Page::NotStarted)
    );
    assert_eq!(slow.started.load(Ordering::SeqCst), 1, "not over and over");
    go.send(Ok(())).unwrap();
    run(&mut app, &[&line]);
    until(&mut app, "the ride", riding);
    assert_eq!(slow.started.load(Ordering::SeqCst), 2);
    let _ = std::fs::remove_dir_all(&dir);
}
