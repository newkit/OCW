//! The Strava recording on the desktop (spec §2.8.1, ST1): S (or its
//! pad button, Ride → Strava recording, `strava.record`) starts and
//! stops it; the part of the ride between S and S is saved as its own FIT
//! activity to `<data dir>/ocw/rides/strava/` and queued with the upload
//! (`strava-sync.toml`, the same thread as the rides). Start and stop each
//! set a lap mark in the ride and show a notice; the HUD shows the badge.
//! Leaving the ride, saving it or quitting stops and saves it. Every
//! recording is also written **always** into its own folder in the
//! activities folder (`~/Activities/OCW/2026-11-18 Puerto de la Cruz/`,
//! spec §2.8.1 *Where an S recording is written*, [`crate::activities`]):
//! the folder is made at the start (named by the date and the place it
//! starts at), the photographer's photos go there while it runs, the FIT
//! file at its stop; the stop notice names it. Without the
//! API set-up (`strava.toml`) S records the same and its stop points to
//! the simple upload in the browser (`ocw_client::strava::NOT_SET_UP`,
//! spec §2.8.1 *Simple upload*) and the recording **waits** in the sync
//! state until Strava is set up (*Recording without Strava set up,
//! uploaded later*: [`super::sync::RideSync::Waiting`]); `--strava-dry-run`
//! (test runs) opens no file manager or browser for that upload.

use std::path::PathBuf;

use bevy::prelude::*;
use clap::{Arg, Command};
use ocw_client::strava::{Outcome, StravaRecording};
use ocw_render::RideView;
use ocw_render::console::{ConsoleAppExt, ConsoleCommand, Permission};

use crate::connection::ClientState;
use crate::recording::Recording;

/// The ride's Strava recording and, while it runs, its folder in the
/// activities folder (spec §2.8.1 *Where an S recording is written*).
#[derive(Resource)]
pub struct StravaRec(
    pub StravaRecording,
    pub Option<crate::activities::RecordingDir>,
);

/// `<rides>/strava`: the Strava recordings' FIT files.
pub fn strava_dir(rides: &std::path::Path) -> PathBuf {
    rides.join("strava")
}

pub(super) fn build(app: &mut App, api: bool, auto: bool) {
    let route = app
        .world()
        .get_resource::<ClientState>()
        .map(|c| c.0.course_name().to_string())
        .unwrap_or_default();
    let mut rec = StravaRecording::new(api, route);
    // Without the set-up a recording waits for it (spec §2.8.1).
    rec.waits = true;
    // The automatic upload (setting `strava.auto_upload`, spec 2.8.1 Q6):
    // the stop notice says whether it goes by itself.
    rec.auto = auto;
    app.insert_resource(StravaRec(rec, None))
        .add_systems(
            Update,
            (strava_key.run_if(ocw_ui::room::in_ride), show_in_hud),
        )
        .add_systems(Last, stop_on_exit);
    app.console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("strava.record")
            .about("Start or stop the Strava recording (key S): the part between start and stop is its own Strava activity")
            .arg(Arg::new("what").default_value("toggle").help("start, stop, toggle or status")),
        |world, m| {
            let what = m.get_one::<String>("what").map_or("toggle", String::as_str);
            let now = crate::recording::game_now(world);
            match what {
                "status" => {
                    let s = &world.resource::<StravaRec>().0;
                    return Ok(match s.elapsed_s(now) {
                        Some(e) => format!("Strava recording: {}", ocw_client::history::hms(e)),
                        None if s.api && s.auto => "Strava recording: off (S starts it; uploaded by your API app)".into(),
                        None if s.api => "Strava recording: off (S starts it; automatic upload off: upload it from the ride's page)".into(),
                        None => format!(
                            "Strava recording: off (S starts it). {}",
                            ocw_client::strava::NOT_SET_UP
                        ),
                    });
                }
                "start" | "stop" | "toggle" => {}
                other => return Err(format!("expected start, stop, toggle or status, not {other:?}")),
            }
            if ocw_ui::room::in_room(world) {
                return Err(ocw_ui::room::NOT_RIDING.into());
            }
            let out = {
                let mut s = world.resource_mut::<StravaRec>();
                match what {
                    "start" => s.0.start(now),
                    "stop" => s.0.stop(now),
                    _ => s.0.toggle(now),
                }
            };
            handle(world, out, now)
        },
    ));
}

/// What a start or stop does in the app: the ride's lap mark, the save
/// and the upload; the console's answer.
pub fn handle(world: &mut World, out: Outcome, now: f64) -> Result<String, String> {
    match out {
        Outcome::Started => {
            if let Some(mut rec) = world.get_resource_mut::<Recording>() {
                rec.recorder.mark_lap(now);
            }
            // Its own folder in the activities folder, named by the date,
            // the time and the route (spec 3.2.4a).
            let dir = world
                .get_resource::<crate::activities::ActivitiesFolder>()
                .cloned()
                .map(|root| {
                    let unix_s = crate::recording::unix_now();
                    let (route, offset) = crate::activities::route_and_offset(world, unix_s);
                    crate::activities::RecordingDir::create(&root, unix_s, offset, route.as_deref())
                });
            let mut out = "Strava recording started".to_string();
            let dir = match dir {
                Some(Ok(d)) => {
                    out.push_str(&format!(", writing to {}", d.dir.display()));
                    Some(d)
                }
                Some(Err(e)) => {
                    warn!("Strava recording's folder: {e}");
                    None
                }
                None => None,
            };
            let mut s = world.resource_mut::<StravaRec>();
            s.0.set_folder(dir.as_ref().map(|d| d.label.clone()));
            s.1 = dir;
            Ok(out)
        }
        Outcome::Stopped(ride) => {
            if let Some(mut rec) = world.get_resource_mut::<Recording>() {
                rec.recorder.mark_lap(now);
            }
            let folder = world
                .get_resource_mut::<StravaRec>()
                .and_then(|mut s| s.1.take());
            let Some(mut ride) = ride else {
                if let Some(f) = &folder {
                    f.discard();
                }
                return Ok("Strava recording too short, not saved".into());
            };
            // Always into its folder in the activities folder (with the
            // photos taken while it ran) …
            let mut copy = None;
            let gpx = crate::recording::gpx_on(world);
            if let Some(f) = &folder {
                match f.write_fit(&ocw_fit::encode(&ride.activity)) {
                    Ok(p) => {
                        info!(path = %p.display(), "Strava recording written to its folder");
                        if gpx {
                            crate::recording::write_gpx(&p, &ride.meta.name, &ride.activity);
                        }
                        ride.meta.folder = Some(p.to_string_lossy().into_owned());
                        copy = Some(p);
                    }
                    Err(e) => error!("Strava recording's folder: {e}"),
                }
            }
            // … and the history's own record (the API sync's file).
            let dir = world
                .get_resource::<Recording>()
                .and_then(|r| r.dir.clone())
                .ok_or("no data directory for rides")?;
            let path = crate::recording::save_ride(&strava_dir(&dir), &ride)?;
            if gpx {
                crate::recording::write_gpx(&path, &ride.meta.name, &ride.activity);
            }
            info!(path = %path.display(), "Strava recording saved");
            let api = world
                .get_resource::<super::Strava>()
                .is_some_and(|s| s.api());
            if !api {
                // Not set up: it waits for the credentials (spec §2.8.1
                // *Recording without Strava set up, uploaded later*).
                let name = path
                    .file_name()
                    .map(|n| format!("strava/{}", n.to_string_lossy()))
                    .unwrap_or_default();
                if let Err(e) = super::sync::mark_waiting(
                    &super::state_file(&dir),
                    &[name],
                    crate::recording::unix_now(),
                ) {
                    warn!("Strava recording's waiting mark: {e}");
                }
            }
            if let Some(s) = world.get_resource::<super::Strava>() {
                s.ride_saved();
            }
            let mut out = format!(
                "Strava recording saved to {}",
                copy.as_deref().unwrap_or(&path).display()
            );
            let auto = world
                .get_resource::<super::Strava>()
                .is_none_or(|s| s.auto());
            match (api, auto) {
                (true, true) => {
                    out.push_str(&format!(". {}", ocw_client::strava::UPLOADS_AUTOMATICALLY));
                }
                (true, false) => {
                    out.push_str(&format!(". {}", ocw_client::strava::WAITS_FOR_UPLOAD));
                }
                (false, true) => out.push_str(&format!(
                    ". {}. {}",
                    ocw_client::strava::WAITS_FOR_SET_UP,
                    ocw_client::strava::NOT_SET_UP
                )),
                (false, false) => {
                    out.push_str(&format!(". {}", ocw_client::strava::NOT_SET_UP));
                }
            }
            Ok(out)
        }
        Outcome::Unchanged => Ok("unchanged".into()),
    }
}

/// Stops the recording (the ride ends: saved, switched, quit) and saves it.
pub fn stop(world: &mut World) {
    let now = crate::recording::game_now(world);
    let Some(mut s) = world.get_resource_mut::<StravaRec>() else {
        return;
    };
    if !s.0.is_recording() {
        return;
    }
    let out = s.0.stop(now);
    if let Err(e) = handle(world, out, now) {
        error!("Strava recording: {e}");
    }
}

fn strava_key(
    input: ocw_ui::bindings::ActionInput,
    context: Option<Res<ocw_render::menu::InputContext>>,
    mut commands: Commands,
) {
    if !ocw_render::menu::ride_input(context) {
        return;
    }
    if input.just_pressed(ocw_client::bindings::Action::Strava) {
        commands.queue(|world: &mut World| {
            let now = crate::recording::game_now(world);
            let out = world.resource_mut::<StravaRec>().0.toggle(now);
            match handle(world, out, now) {
                Ok(m) => info!("{m}"),
                Err(e) => info!("{e}"),
            }
        });
    }
}

fn show_in_hud(
    time: Res<Time>,
    mut s: ResMut<StravaRec>,
    view: Option<ResMut<RideView>>,
    units: Option<Res<ocw_render::hud::Units>>,
) {
    if let Some(u) = units {
        s.0.units = *u;
    }
    let Some(mut view) = view else {
        return;
    };
    let now = time.elapsed_secs_f64();
    let rec = s.0.elapsed_s(now);
    let msg = s.0.notice(now).map(str::to_string);
    if view.strava_s != rec {
        view.strava_s = rec;
    }
    if view.strava_message != msg {
        view.strava_message = msg;
    }
}

fn stop_on_exit(mut exit: MessageReader<AppExit>, mut commands: Commands) {
    if exit.read().next().is_some() {
        commands.queue(stop);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::activities::ActivitiesFolder;
    use ocw_client::recording::{RideRecorder, Sample};
    use ocw_world::Route;

    fn world(name: &str) -> (World, PathBuf) {
        let base =
            std::env::temp_dir().join(format!("ocw-strava-folder-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let mut w = World::new();
        w.insert_resource(Recording {
            recorder: RideRecorder::new("Loop"),
            dir: Some(base.join("data/rides")),
            enabled: true,
            hearts_start: None,
            workout: None,
            virtual_s: Vec::new(),
        });
        w.insert_resource(ActivitiesFolder {
            dir: base.join("home/OCW/Activities"),
            label: "OCW/Activities".into(),
        });
        w.insert_resource(StravaRec(StravaRecording::new(false, "Loop"), None));
        (w, base)
    }

    fn feed(w: &mut World, from: i64, n: i64) {
        let route = Route::test_loop();
        let mut s = w.resource_mut::<StravaRec>();
        for i in 0..n {
            s.0.observe(
                &route,
                None,
                Sample {
                    game_s: i as f64,
                    distance: i as f64 * 8.0,
                    speed: 8.0,
                    power_w: 200.0,
                    ..Sample::default()
                },
                from + i,
            );
        }
    }

    /// S starts: the recording's folder is made in the activities folder;
    /// a photo while it runs goes there (once, its sidecar pointing
    /// there, the history finding it); S stops: the FIT file is written
    /// there too, the internal record keeps its path, the notice names the
    /// folder. The end of a ride stops and writes a running one; a second
    /// recording in the same minute gets `_2`; a too-short one leaves no
    /// folder.
    #[test]
    fn a_recording_is_written_to_its_folder_on_stop_and_at_ride_end() {
        let (mut w, base) = world("stop");
        let root = w.resource::<ActivitiesFolder>().dir.clone();
        let out = w.resource_mut::<StravaRec>().0.start(0.0);
        let said = handle(&mut w, out, 0.0).unwrap();
        assert!(said.contains("writing to"), "{said}");
        let rec = w.resource::<StravaRec>().1.clone().expect("its folder");
        assert!(rec.dir.is_dir() && rec.dir.starts_with(&root));
        // No ride here: free ride; the world's local date and time.
        assert!(rec.name.ends_with("_freeride"), "{}", rec.name);
        assert!(rec.label.starts_with("OCW/Activities/20"), "{}", rec.label);
        // A photo while it runs: in its media/.
        let (photo, went) = crate::photos::recording_target(&mut w).unwrap();
        assert_eq!(photo.parent(), Some(rec.dir.join("media").as_path()));
        assert!(photo.to_string_lossy().ends_with("_freeride_photo-1.jpg"));
        assert_eq!(went, format!("Saved to {}", rec.label));
        let time = ocw_render::media::MediaTime {
            unix_s: 1_794_992_710,
            offset_s: 0,
        };
        let rides = base.join("data/rides");
        let side = crate::photos::photos_dir(&rides, "ride-1");
        let m = crate::photos::tests::meta(
            1,
            photo.file_name().unwrap().to_string_lossy().into_owned(),
            Some(photo.to_string_lossy().into_owned()),
            &time,
        );
        crate::photos::write_photo(
            &photo,
            Some(&side),
            &[90u8; 16 * 9 * 3],
            16,
            9,
            &m,
            &time,
            "OCW",
        )
        .unwrap();
        let found = crate::photos::ride_photo_files(&rides, "ride-1");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].1, photo, "the history and the sync find it there");
        assert_eq!(
            crate::photos::ride_photo_folder(&rides, "ride-1"),
            Some(rec.dir.join("media"))
        );
        // S stops.
        feed(&mut w, 1_794_992_700, 30);
        let out = w.resource_mut::<StravaRec>().0.stop(30.0);
        let said = handle(&mut w, out, 30.0).unwrap();
        let fit = rec.fit_path();
        assert_eq!(fit, rec.dir.join(format!("{}.fit", rec.name)));
        assert!(said.contains(&fit.display().to_string()), "{said}");
        assert!(fit.is_file());
        let notice = w
            .resource::<StravaRec>()
            .0
            .notice(30.0)
            .unwrap()
            .to_string();
        assert!(
            notice.starts_with(&format!("Strava recording saved to {}: 0:30", rec.label)),
            "{notice}"
        );
        assert!(w.resource::<StravaRec>().1.is_none());
        // The internal record (history, API sync) points to it.
        let internal = std::fs::read_dir(strava_dir(&rides))
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .find(|p| p.extension().is_some_and(|x| x == "fit"))
            .unwrap();
        assert_eq!(
            std::fs::read(&internal).unwrap(),
            std::fs::read(&fit).unwrap()
        );
        assert_eq!(
            crate::recording::load_meta(&internal).unwrap().folder,
            Some(fit.to_string_lossy().into_owned())
        );
        // In the folder: the FIT file and media/ with the photo, each once.
        let list = |d: &std::path::Path| -> Vec<String> {
            let mut n: Vec<String> = std::fs::read_dir(d)
                .unwrap()
                .flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect();
            n.sort();
            n
        };
        assert_eq!(
            list(&rec.dir),
            [format!("{}.fit", rec.name), "media".to_string()]
        );
        assert_eq!(
            list(&rec.dir.join("media")),
            [format!("{}_photo-1.jpg", rec.name)]
        );
        // A second recording that day, ended by the end of the ride.
        let out = w.resource_mut::<StravaRec>().0.start(40.0);
        handle(&mut w, out, 40.0).unwrap();
        let second = w.resource::<StravaRec>().1.clone().unwrap();
        assert_ne!(second.name, rec.name);
        if second.name[..16] == rec.name[..16] {
            assert_eq!(second.name, format!("{}_2", rec.name), "the same minute");
        }
        feed(&mut w, 1_794_992_800, 10);
        crate::recording::save_now(
            &mut w,
            ocw_client::recording::KeepRule {
                min_duration_s: 1e9,
                min_distance_m: 1e9,
            },
        )
        .unwrap();
        assert!(!w.resource::<StravaRec>().0.is_recording());
        assert!(second.fit_path().is_file(), "written at the ride's end");
        // Too short: no folder left.
        let out = w.resource_mut::<StravaRec>().0.start(60.0);
        handle(&mut w, out, 60.0).unwrap();
        let short = w.resource::<StravaRec>().1.clone().unwrap();
        stop(&mut w);
        assert!(!short.dir.exists());
        let _ = std::fs::remove_dir_all(&base);
    }
}
