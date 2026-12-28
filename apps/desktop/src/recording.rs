//! Ride recording and FIT export (spec §2.8): the local rider's state is
//! sampled once per second; every ride records (spec 3.2.4a) and is
//! written to disk from its start as a FIT activity in its own folder of
//! the activities, `~/OCW/Activities/<name>/<name>.fit` (`<name>` =
//! `YYYY-MM-DD_HH-MM_<route or freeride>`: the session's folder, whose
//! `media/` has the ride's photos and videos; `crate::ride_file`:
//! `<name>.fit.part`, flushed every minute, finished and renamed when the
//! ride ends – app exit, a switch, `ride.save`), with the virtual GPS track
//! when the route lies on real roads. A ride under 5 min and 1 km (settings
//! `activities.min_duration`, `activities.min_distance`) is not kept;
//! rides a crash left unfinished are closed at the next start.
//!
//! [`RideRecorder`] is engine-independent and unit-tested; the plugin below
//! only feeds it from [`ClientState`] and saves on exit.
//!
//! Each saved ride also goes into the rider's **training history** (spec
//! §14 Phase 7, `ocw_ui::history`): `~/OCW/Profiles/history/<rider>.json`,
//! with the world, the hearts it earned, the damage at the end and the
//! workout ([`save_now`]); an entry's FIT file is `<name>/<name>.fit` in
//! the activities, or – rides before v9.07 – a bare name in the ride
//! records `Profiles/rides/` ([`fit_path`]); `history.import` adds FIT
//! files of both that are in no history, `history.export N` copies a ride's FIT file to the
//! downloads folder, `history.delete N` deletes its FIT file and sidecar
//! (its Strava recordings and photos stay; spec 14 Phase 7, 7A)
//! ([`HistoryHooks`]).

use std::path::{Path, PathBuf};

use bevy::prelude::*;
use clap::Command;
use ocw_render::console::{ConsoleAppExt, ConsoleCommand, Permission};

use ocw_client::history::{EndDamage, RideContext, RideEntry};
use ocw_ui::history::HistoryHooks;
use ocw_ui::settings::FileStore;

use crate::Args;
use crate::connection::ClientState;

pub use ocw_client::recording::*;

use crate::ride_file::{RideFile, RideNotice, RideTarget};

/// The ride records: `~/OCW/Profiles/rides` (spec 3.2.4a; `OCW_DATA_DIR`
/// overrides `Profiles`).
pub fn default_rides_dir() -> Option<PathBuf> {
    Some(ocw_worldstore::home::UserDirs::resolve()?.rides())
}

/// Writes `<dir>/<stem>.fit` and its `.toml` sidecar; returns the FIT path.
/// The FIT file is written last, through a temporary name, so the Strava
/// sync never sees a half-written ride.
pub fn save_ride(dir: &Path, ride: &FinishedRide) -> Result<PathBuf, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let mut stem = file_stem(ride.activity.start_unix_s);
    let mut n = 1;
    while dir.join(format!("{stem}.fit")).exists() {
        n += 1;
        stem = format!("{}-{n}", file_stem(ride.activity.start_unix_s));
    }
    let meta = toml::to_string_pretty(&ride.meta).map_err(|e| e.to_string())?;
    let meta_path = dir.join(format!("{stem}.toml"));
    std::fs::write(&meta_path, meta).map_err(|e| format!("{}: {e}", meta_path.display()))?;
    let path = dir.join(format!("{stem}.fit"));
    let tmp = dir.join(format!("{stem}.fit.part"));
    std::fs::write(&tmp, ocw_fit::encode(&ride.activity))
        .map_err(|e| format!("{}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, &path).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(path)
}

/// Whether the rides also get a GPX file (setting `recording.gpx`, on).
pub fn gpx_on(world: &World) -> bool {
    world
        .get_resource::<crate::settings::UserSettings>()
        .is_none_or(|s| ocw_client::ride_gpx::enabled(&s.settings))
}

/// Writes the GPX file beside the FIT file `fit` (same name, `.gpx`),
/// through a temporary name; the path, or `None` when there is nothing to
/// write (no positions) or it failed (logged: the FIT file stays).
pub fn write_gpx(fit: &Path, name: &str, activity: &ocw_fit::Activity) -> Option<PathBuf> {
    let text = ocw_client::ride_gpx::gpx_text(name, activity)?;
    let path = fit.with_extension("gpx");
    let tmp = fit.with_extension("gpx.part");
    match std::fs::write(&tmp, text).and_then(|()| std::fs::rename(&tmp, &path)) {
        Ok(()) => Some(path),
        Err(e) => {
            warn!("GPX file {}: {e}", path.display());
            let _ = std::fs::remove_file(&tmp);
            None
        }
    }
}

/// Reads a ride's sidecar, if there is one.
pub fn load_meta(fit_path: &Path) -> Option<RideMeta> {
    let text = std::fs::read_to_string(fit_path.with_extension("toml")).ok()?;
    toml::from_str(&text).ok()
}

/// The game time now (s).
pub fn game_now(world: &World) -> f64 {
    world
        .get_resource::<Time>()
        .map_or(0.0, |t| t.elapsed_secs_f64())
}

pub(crate) fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// A history entry's FIT file (`RideEntry::fit`): `<folder>/<file>.fit`
/// in the `activities` (rides since v9.07), or a bare file name in the
/// ride records `rides` (older rides, also after the first start's move,
/// which moves both folders whole). Anything else – a path out of them –
/// is refused.
pub fn fit_path(
    rides: Option<&Path>,
    activities: Option<&Path>,
    name: &str,
) -> Result<PathBuf, String> {
    use std::path::Component;
    let parts: Vec<&std::ffi::OsStr> = Path::new(name)
        .components()
        .map(|c| match c {
            Component::Normal(p) => Some(p),
            _ => None,
        })
        .collect::<Option<_>>()
        .ok_or_else(|| format!("not a ride file: {name}"))?;
    match parts.as_slice() {
        [file] => Ok(rides.ok_or("no rides folder")?.join(file)),
        [folder, file] => Ok(activities
            .ok_or("no activities folder")?
            .join(folder)
            .join(file)),
        _ => Err(format!("not a ride file: {name}")),
    }
}

/// The history's reference of the FIT file `fit` (see [`fit_path`]):
/// `<folder>/<file>` below `activities` (always with `/`), else its name.
pub fn fit_ref(fit: &Path, activities: Option<&Path>) -> Option<String> {
    if let Some(rel) = activities.and_then(|a| fit.strip_prefix(a).ok())
        && rel.components().count() == 2
    {
        let parts: Vec<String> = rel
            .components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect();
        return Some(parts.join("/"));
    }
    fit.file_name().map(|n| n.to_string_lossy().into_owned())
}

/// The history entry's id of a ride started at `start_unix_s` kept in
/// `fit`: the UTC start's stem (`2026-12-09_10-05-00`, the name its
/// photos' records in `rides/<id>/photos/` use) for a ride in its own
/// folder; the file's stem in the rides folder (`…-2` for a second ride
/// in the same second).
pub fn ride_id(fit: &Path, activities: Option<&Path>, start_unix_s: i64) -> String {
    if activities.is_some_and(|a| fit.starts_with(a)) {
        return file_stem(start_unix_s);
    }
    fit.file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// `id`, or `id-2`, `id-3`, … when the history has another ride (another
/// FIT file `fit`) under it – two rides started in the same second.
fn free_id(world: &World, id: String, fit: Option<&str>) -> String {
    let Some(h) = world.get_resource::<ocw_ui::history::TrainingHistory>() else {
        return id;
    };
    let other = |c: &str| {
        h.history
            .rides
            .iter()
            .any(|r| r.id == c && r.fit.as_deref() != fit)
    };
    let mut out = id.clone();
    let mut n = 1;
    while other(&out) {
        n += 1;
        out = format!("{id}-{n}");
    }
    out
}

/// The ride records' folder and the activities (spec 3.2.4a).
pub fn ride_dirs(world: &World) -> (Option<PathBuf>, Option<PathBuf>) {
    (
        world
            .get_resource::<Recording>()
            .and_then(|r| r.dir.clone()),
        world
            .get_resource::<crate::activities::ActivitiesFolder>()
            .map(|a| a.dir.clone()),
    )
}

// ---------------------------------------------------------------------------
// Bevy glue

/// Records the local rider; `dir` overrides [`default_rides_dir`].
#[derive(Default)]
pub struct RecordingPlugin {
    pub dir: Option<PathBuf>,
}

#[derive(Resource)]
pub struct Recording {
    pub recorder: RideRecorder,
    pub dir: Option<PathBuf>,
    pub enabled: bool,
    /// The server's hearts count at the ride's first record (the hearts
    /// the ride earned are the difference at its end).
    pub hearts_start: Option<u32>,
    /// The last workout ridden in this ride.
    pub workout: Option<String>,
    /// Per record: its power was virtual (the account's ride summary
    /// counts no power then, spec 14 Phase 4, 4O).
    pub virtual_s: Vec<bool>,
}

impl Plugin for RecordingPlugin {
    fn build(&self, app: &mut App) {
        let args = app.world().resource::<Args>().clone();
        // Scripted screenshot / capture runs do not fill the ride history.
        let enabled = args
            .record
            .unwrap_or(args.screenshot.is_none() && args.capture.is_none());
        // No route yet in the start room (spec 3.2.8): the recorder is
        // made anew with the ride.
        let route = app
            .world()
            .get_resource::<ClientState>()
            .map(|c| c.0.course_name().to_string())
            .unwrap_or_default();
        app.insert_resource(Recording {
            recorder: RideRecorder::new(route),
            dir: self.dir.clone().or_else(default_rides_dir),
            enabled,
            hearts_start: None,
            workout: None,
            virtual_s: Vec::new(),
        })
        .init_resource::<RideFile>()
        .init_resource::<RideNotice>()
        .insert_resource(HistoryHooks {
            store: history_store,
            rider: riding_name,
            export: export_fit,
            import: Some(import_rides),
            refresh: refresh_history,
            // The simple Strava upload (spec §2.8.1 *Simple upload*).
            upload: Some(crate::strava::manual::upload),
            marked: Some(crate::strava::manual::marked),
            delete: Some(delete_files),
        })
        .add_systems(
            Update,
            (
                (mark_laps, record, follow_file)
                    .chain()
                    .run_if(ocw_ui::room::in_ride),
                recover_once,
            ),
        )
        .add_systems(Last, save_on_exit.run_if(ocw_ui::room::in_ride));
        register_commands(app);
    }
}

pub(crate) fn record(
    time: Res<Time>,
    client: Res<ClientState>,
    workouts: Option<Res<crate::workout::Workouts>>,
    mut rec: ResMut<Recording>,
    strava: Option<ResMut<crate::strava::recording::StravaRec>>,
) {
    // The Strava recording (spec §2.8.1): the same samples, its own FIT.
    if let Some(mut s) = strava
        && s.0.is_recording()
        && client.0.rider_id().is_some()
        && !client.0.waits_at_start()
    {
        let t = time.elapsed_secs_f64();
        let c = &client.0;
        s.0.observe(c.track(), c.geo_frames().as_ref(), sample(c, t), unix_now());
        if let Some(crash) = c.own_crash(t) {
            s.0.mark_crash(t - crash.elapsed_s);
        }
    }
    if !rec.enabled {
        return;
    }
    let started = rec.recorder.records().is_empty();
    observe_client(
        &mut rec.recorder,
        &client.0,
        time.elapsed_secs_f64(),
        unix_now(),
    );
    if started && !rec.recorder.records().is_empty() {
        rec.hearts_start = Some(client.0.server_hearts());
        rec.workout = None;
        rec.virtual_s.clear();
    }
    let n = rec.recorder.records().len();
    let v = client.0.virtual_power();
    while rec.virtual_s.len() < n {
        rec.virtual_s.push(v);
    }
    if let Some((name, _)) = workouts.and_then(|w| w.0.now())
        && rec.workout.as_deref() != Some(name.as_str())
    {
        rec.workout = Some(name);
    }
}

/// The ride's FIT file on disk from the start, flushed every minute
/// (spec 3.2.4a).
fn follow_file(world: &mut World) {
    let now = game_now(world);
    follow_file_at(world, now);
}

/// [`follow_file`] at game time `game_s`.
pub fn follow_file_at(world: &mut World, game_s: f64) {
    let Some(rec) = world.get_resource::<Recording>() else {
        return;
    };
    let start = rec.recorder.start_unix_s();
    if !rec.enabled || !world.contains_resource::<RideFile>() {
        return;
    }
    let target = match start {
        Some(s) if world.resource::<RideFile>().wants_target() => ride_target_in(world, s),
        _ => None,
    };
    world.resource_scope(|world, mut file: Mut<RideFile>| {
        let rec = world.resource::<Recording>();
        file.follow(&rec.recorder, target, game_s);
    });
}

/// Where the ride started at `start_unix_s` is written (spec 3.2.4a):
/// the session's folder in the activities when it is this ride's and
/// holds no ride yet – its photos and videos are in its `media/` –, else
/// a new session's folder (`YYYY-MM-DD_HH-MM_<route or freeride>`, a
/// free name), which then takes the media too. Without an activities
/// folder the rides folder as before.
pub fn ride_target_in(world: &mut World, start_unix_s: i64) -> Option<RideTarget> {
    use crate::activities::{ActivitiesFolder, SessionFolder};
    use crate::ride_file::{activity_target, taken};
    let Some(root) = world.get_resource::<ActivitiesFolder>().cloned() else {
        let rides = world.get_resource::<Recording>()?.dir.clone()?;
        return Some(crate::ride_file::ride_target(&rides, start_unix_s));
    };
    // The route as the session's folder names it (`None`: free ride).
    let (route, offset) = crate::activities::route_and_offset(world, start_unix_s);
    if let Some(t) = world
        .get_resource::<SessionFolder>()
        .filter(|s| s.route == route)
        .map(|s| activity_target(&root.dir, &s.name))
        .filter(|t| !taken(t))
    {
        return Some(t);
    }
    let session = SessionFolder::new(&root, start_unix_s, offset, route.as_deref());
    let target = activity_target(&root.dir, &session.name);
    world.insert_resource(session);
    Some(target)
}

/// The rider riding now (their history).
pub fn riding_name(world: &World) -> String {
    world
        .get_resource::<crate::settings::RiderProfiles>()
        .map_or_else(
            || crate::settings::riders::Rider::default().name,
            |r| r.riding.name.clone(),
        )
}

/// `<data dir>/ocw/history` (next to the rides folder).
fn history_dir(world: &World) -> Option<PathBuf> {
    let rides = world.get_resource::<Recording>()?.dir.clone()?;
    Some(rides.parent()?.join("history"))
}

fn history_store(world: &World, rider: &str) -> Option<Box<dyn ocw_ui::settings::TextStore>> {
    let dir = history_dir(world)?;
    Some(Box::new(FileStore(
        dir.join(ocw_client::history::file_name(rider)),
    )))
}

/// What the app knows of the ride ending now beyond its records.
fn ride_context(world: &World, hearts_start: Option<u32>, workout: Option<String>) -> RideContext {
    let client = world.get_resource::<ClientState>().map(|c| &c.0);
    let args = world.get_resource::<Args>();
    let earns = args.is_some_and(|a| {
        crate::workshop::wallet::earns(a.server.is_none(), a.capture.is_some(), a.no_hearts)
    });
    RideContext {
        world: world
            .get_resource::<crate::ride::RideCatalog>()
            .map(|c| crate::ride::world::current_name(&c.0))
            .filter(|n| n != "-")
            .unwrap_or_default(),
        route: client
            .map(|c| c.course_name().to_string())
            .unwrap_or_default(),
        hearts: client.map(|c| {
            if earns {
                c.server_hearts().saturating_sub(hearts_start.unwrap_or(0))
            } else {
                0
            }
        }),
        damage: client
            .filter(|c| c.damage_on())
            .and_then(|c| c.own_damage())
            .map(|d| EndDamage {
                rider: d.rider,
                bike: d.bike(),
            }),
        workout,
        ..RideContext::default()
    }
}

/// How a ride ended ([`save_now`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ended {
    /// Kept: its FIT file.
    Saved(PathBuf),
    /// Under both limits of the [`KeepRule`]: not kept; the note to say.
    Short(String),
    /// Nothing recorded.
    Nothing,
}

/// The short-ride rule of the settings (spec 3.2.4a).
pub fn keep_rule(world: &World) -> KeepRule {
    world
        .get_resource::<crate::settings::UserSettings>()
        .map_or_else(KeepRule::default, |s| KeepRule::from_settings(&s.settings))
}

/// Ends the ride: kept by `rule`, its FIT file is finished (the file
/// written since the start, or written now) and the ride goes into the
/// rider's training history and to the account; a short ride's file is
/// deleted (spec 3.2.4a).
pub fn save_now(world: &mut World, rule: KeepRule) -> Result<Ended, String> {
    // The ride ends: a Strava recording in it ends and is saved too (spec
    // §2.8.1), the photographer starts counting again (spec §2.11).
    crate::strava::recording::stop(world);
    if let Some(mut p) = world.get_resource_mut::<ocw_ui::photographer::RidePhotographer>() {
        p.new_ride();
    }
    let Some(rec) = world.get_resource::<Recording>() else {
        return Ok(Ended::Nothing);
    };
    let keep = rule.keeps(rec.recorder.duration_s(), rec.recorder.distance_m());
    let gpx = gpx_on(world);
    let ctx = ride_context(world, rec.hearts_start, rec.workout.clone());
    let mut rec = world.resource_mut::<Recording>();
    // Kept until the file is written: a ride that cannot be saved is not
    // lost (the recording goes on with it).
    let before = (rec.recorder.clone(), rec.hearts_start, rec.workout.clone());
    let id = rec.recorder.id();
    let ride = rec.recorder.finish();
    rec.hearts_start = None;
    rec.workout = None;
    let virtual_s = std::mem::take(&mut rec.virtual_s);
    let dir = rec.dir.clone();
    // The next ride (and its media) gets a session folder of its own.
    if world
        .get_resource::<RideFile>()
        .and_then(RideFile::target)
        .is_some_and(|t| t.own_folder)
    {
        world.remove_resource::<crate::activities::SessionFolder>();
    }
    let (Some(ride), true) = (ride, keep) else {
        if let Some(mut f) = world.get_resource_mut::<RideFile>() {
            f.discard(id);
        }
        return Ok(if keep {
            Ended::Nothing
        } else {
            Ended::Short(rule.short_note(ocw_ui::settings::units(world)))
        });
    };
    let written = world
        .get_resource_mut::<RideFile>()
        .and_then(|mut f| f.finish(&ride));
    let written = written.unwrap_or_else(|| {
        dir.ok_or_else(|| "no data directory for rides".to_owned())
            .and_then(|d| save_ride(&d, &ride))
    });
    let path = match written {
        Ok(p) => p,
        Err(e) => {
            let mut rec = world.resource_mut::<Recording>();
            (rec.recorder, rec.hearts_start, rec.workout) = before;
            rec.virtual_s = virtual_s;
            return Err(e);
        }
    };
    if let Some(mut f) = world.get_resource_mut::<RideFile>() {
        f.written(id);
    }
    if gpx {
        write_gpx(&path, &ride.meta.name, &ride.activity);
    }
    queue_account_ride(world, &ride, &virtual_s, &path);
    let (_, activities) = ride_dirs(world);
    let entry = RideEntry::from_activity(
        &ride.activity,
        RideContext {
            id: free_id(
                world,
                ride_id(&path, activities.as_deref(), ride.activity.start_unix_s),
                fit_ref(&path, activities.as_deref()).as_deref(),
            ),
            fit: fit_ref(&path, activities.as_deref()),
            ..ctx
        },
    );
    if let Err(e) = ocw_ui::history::add_ride(world, entry, None) {
        warn!("training history: {e}");
    }
    Ok(Ended::Saved(path))
}

/// At the start (the first frame, once the rider's history is loaded):
/// the rides a crash left unfinished are closed (spec 3.2.4a).
fn recover_once(world: &mut World, mut done: Local<bool>) {
    if std::mem::replace(&mut *done, true) {
        return;
    }
    recover_unfinished(world);
}

/// Closes the rides a crash left unfinished in the activities (and in the
/// rides folder, where they go without one): kept ones into the training
/// history, with the notice "Recovered an unfinished ride from … (N
/// min)."; short ones deleted.
pub fn recover_unfinished(world: &mut World) {
    let (rides, activities) = ride_dirs(world);
    let rule = keep_rule(world);
    let now = std::time::SystemTime::now();
    let mut found = Vec::new();
    for root in activities.iter().chain(rides.iter()) {
        found.extend(crate::ride_file::recover(root, rule, now));
    }
    for r in found {
        match r {
            crate::ride_file::Recovered::Kept {
                fit,
                activity,
                route,
            } => {
                let duration = activity.records.last().map_or(0.0, |r| r.elapsed_s);
                let offset = ocw_render::media::local_offset_s(activity.start_unix_s);
                if gpx_on(world) {
                    let name = if route.is_empty() {
                        "Open Cycling World".to_string()
                    } else {
                        format!("Open Cycling World: {route}")
                    };
                    write_gpx(&fit, &name, &activity);
                }
                let note = recovered_note(activity.start_unix_s, offset, duration);
                crate::ride_file::notify(world, &note);
                let entry = RideEntry::from_activity(
                    &activity,
                    RideContext {
                        id: free_id(
                            world,
                            ride_id(&fit, activities.as_deref(), activity.start_unix_s),
                            fit_ref(&fit, activities.as_deref()).as_deref(),
                        ),
                        route,
                        fit: fit_ref(&fit, activities.as_deref()),
                        ..RideContext::default()
                    },
                );
                if let Err(e) = ocw_ui::history::add_ride(world, entry, None) {
                    warn!("training history: {e}");
                }
            }
            crate::ride_file::Recovered::Short(p) => {
                info!(path = %p.display(), "unfinished short ride deleted");
            }
            crate::ride_file::Recovered::Unreadable(p, e) => {
                warn!(path = %p.display(), "unfinished ride not readable: {e}");
            }
        }
    }
}

/// Signed in (spec 14 Phase 4, 4O Q19 / Q20): the ride's summary goes to
/// the account – queued and uploaded by the account thread, credited once
/// after the backend's checks – unless a certified server credited it
/// already, or it is a capture or the kiosk's show.
fn queue_account_ride(world: &World, ride: &FinishedRide, virtual_s: &[bool], fit: &Path) {
    let Some(account) = world.get_resource::<crate::account::Account>() else {
        return;
    };
    let args = world.get_resource::<Args>();
    let credited = world
        .get_resource::<ClientState>()
        .is_some_and(|c| c.0.hearts_credited());
    // Training mode's free garage counts only while signed out: signed
    // in, the workshop is the account's (spec 14 Phase 4, 4O).
    let training = !account.signed_in()
        && world.get_resource::<crate::workshop::PlayMode>()
            == Some(&crate::workshop::PlayMode::Training);
    if !ocw_client::ride_summary::uploads(
        account.signed_in(),
        credited,
        args.is_some_and(|a| a.capture.is_some()),
        args.is_some_and(|a| a.no_hearts),
        training,
    ) {
        return;
    }
    let rider = crate::settings::local_rider(world);
    let bike = world
        .get_resource::<crate::workshop::WorkshopState>()
        .and_then(|s| s.wallet.get(&rider.name).map(|g| g.active.clone()));
    let mut r = [0u8; 6];
    let _ = getrandom::fill(&mut r);
    let stem = fit
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let id = format!(
        "{stem}-{}",
        r.iter().map(|b| format!("{b:02x}")).collect::<String>()
    );
    match ocw_client::ride_summary::summary(&ride.activity, virtual_s, &id, rider.weight_kg, bike) {
        Some(s) => {
            info!(ride = %id, "ride summary queued for the account");
            account.send_ride(s);
        }
        None => info!("no real power in this ride: no summary for the account"),
    }
}

/// The rides of every rider's history (an imported FIT file is in none):
/// their ids and their FIT files' references.
#[derive(Default)]
struct Known {
    ids: std::collections::BTreeSet<String>,
    fits: std::collections::BTreeSet<String>,
}

impl Known {
    fn add<'a>(&mut self, rides: impl IntoIterator<Item = &'a RideEntry>) {
        for r in rides {
            self.ids.insert(r.id.clone());
            self.fits.extend(r.fit.clone());
        }
    }

    /// Whether the FIT file `f` is a ride of a history.
    fn has(&self, f: &FitFile) -> bool {
        self.fits.contains(&f.rel) || (!f.rel.contains('/') && self.ids.contains(&f.stem))
    }
}

fn known_rides(world: &World) -> Known {
    let mut known = Known::default();
    if let Some(h) = world.get_resource::<ocw_ui::history::TrainingHistory>() {
        known.add(&h.history.rides);
    }
    if let Some(dir) = history_dir(world)
        && let Ok(files) = std::fs::read_dir(dir)
    {
        for f in files.flatten() {
            if let Ok(text) = std::fs::read_to_string(f.path())
                && let Ok(h) = ocw_client::history::History::parse(&text)
            {
                known.add(&h.rides);
            }
        }
    }
    known
}

/// A ride's FIT file found on disk.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct FitFile {
    /// Its file name without `.fit`.
    pub stem: String,
    /// As the history names it ([`fit_ref`]).
    pub rel: String,
    pub path: PathBuf,
}

/// The rides' FIT files (oldest first): those of the ride records `rides`
/// (rides before v9.07) and the ride files in the `activities`' folders –
/// a FIT file with its sidecar `<name>.toml` beside it (a Strava
/// recording's copy has none).
pub fn fit_files_in(rides: Option<&Path>, activities: Option<&Path>) -> Vec<FitFile> {
    let fits = |dir: &Path| -> Vec<PathBuf> {
        std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_file() && p.extension().is_some_and(|x| x == "fit"))
            .collect()
    };
    let file = |p: PathBuf| {
        Some(FitFile {
            stem: p.file_stem()?.to_string_lossy().into_owned(),
            rel: fit_ref(&p, activities)?,
            path: p,
        })
    };
    let mut out: Vec<FitFile> = rides
        .map(fits)
        .unwrap_or_default()
        .into_iter()
        .filter_map(file)
        .collect();
    if let Some(a) = activities {
        for e in std::fs::read_dir(a).into_iter().flatten().flatten() {
            let dir = e.path();
            if !dir.is_dir() {
                continue;
            }
            out.extend(
                fits(&dir)
                    .into_iter()
                    .filter(|p| p.with_extension("toml").is_file())
                    .filter_map(file),
            );
        }
    }
    out.sort();
    out
}

fn fit_files(world: &World) -> Vec<FitFile> {
    let (rides, activities) = ride_dirs(world);
    fit_files_in(rides.as_deref(), activities.as_deref())
}

/// The Strava recordings (start, end: UTC Unix s) in `rides/strava/`.
pub fn strava_recordings(rides: &Path) -> Vec<(i64, i64)> {
    std::fs::read_dir(crate::strava::recording::strava_dir(rides))
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "fit"))
        .filter_map(|p| {
            let a = ocw_fit::decode(&std::fs::read(p).ok()?).ok()?;
            let end = a.start_unix_s + a.records.last()?.elapsed_s.ceil() as i64;
            Some((a.start_unix_s, end))
        })
        .collect()
}

/// The photos of every ride in the history (spec §2.11) and those taken
/// in its Strava recordings (§2.8.1 ST3).
fn rides_photos(
    world: &World,
) -> std::collections::BTreeMap<String, ocw_client::menu::history::RidePhotos> {
    let out = std::collections::BTreeMap::new();
    let Some(dir) = world
        .get_resource::<Recording>()
        .and_then(|r| r.dir.clone())
    else {
        return out;
    };
    let Some(h) = world.get_resource::<ocw_ui::history::TrainingHistory>() else {
        return out;
    };
    let rides: Vec<(String, i64, f64)> = h
        .history
        .rides
        .iter()
        .map(|r| (r.id.clone(), r.start_unix_s, r.elapsed_s))
        .collect();
    photos_of_rides(&dir, &rides)
}

/// The photos of the rides (id, start, elapsed s) kept in `dir` – in the
/// photos folder or, for rides before v4.73, beside their sidecars – and
/// how many of them lie in a Strava recording (§2.8.1 ST3).
pub fn photos_of_rides(
    dir: &Path,
    rides: &[(String, i64, f64)],
) -> std::collections::BTreeMap<String, ocw_client::menu::history::RidePhotos> {
    let mut out = std::collections::BTreeMap::new();
    let recordings = strava_recordings(dir);
    for (id, start, elapsed) in rides {
        let r = HistoryRide {
            id,
            start_unix_s: *start,
            elapsed_s: *elapsed,
        };
        let files = crate::photos::ride_photos(dir, r.id);
        if files.is_empty() {
            continue;
        }
        let end = r.start_unix_s + r.elapsed_s.ceil() as i64;
        let within: Vec<&(i64, i64)> = recordings
            .iter()
            .filter(|(a, b)| *a <= end && *b >= r.start_unix_s)
            .collect();
        let in_strava = files
            .iter()
            .filter(|(_, _, t)| within.iter().any(|(a, b)| (*a..=*b).contains(t)))
            .count();
        out.insert(
            r.id.clone(),
            ocw_client::menu::history::RidePhotos {
                files: files.into_iter().map(|(f, s, _)| (f, s)).collect(),
                in_strava,
                recordings: within.len(),
            },
        );
    }
    out
}

/// How many Strava recordings lie within each ride of the history.
fn strava_recordings_by_ride(world: &World) -> std::collections::BTreeMap<String, usize> {
    let mut out = std::collections::BTreeMap::new();
    let Some(dir) = world
        .get_resource::<Recording>()
        .and_then(|r| r.dir.clone())
    else {
        return out;
    };
    let recordings = strava_recordings(&dir);
    if recordings.is_empty() {
        return out;
    }
    if let Some(h) = world.get_resource::<ocw_ui::history::TrainingHistory>() {
        for r in &h.history.rides {
            let end = r.start_unix_s + r.elapsed_s.ceil() as i64;
            let n = recordings
                .iter()
                .filter(|(a, _)| *a + 1 >= r.start_unix_s && *a <= end)
                .count();
            if n > 0 {
                out.insert(r.id.clone(), n);
            }
        }
    }
    out
}

struct HistoryRide<'a> {
    id: &'a String,
    start_unix_s: i64,
    elapsed_s: f64,
}

/// The rides whose laps and track were looked for in their FIT files.
#[derive(Resource, Default)]
struct Backfilled(std::collections::BTreeSet<String>);

/// Rides of the history from before the laps and the map (spec 14
/// Phase 7, 7A) get them from their FIT files, once each, and the
/// history is saved when one changed.
fn backfill_laps_and_tracks(world: &mut World) {
    let (rides, activities) = ride_dirs(world);
    let tried = world
        .get_resource_or_insert_with(Backfilled::default)
        .0
        .clone();
    let todo: Vec<(String, String)> = world
        .get_resource::<ocw_ui::history::TrainingHistory>()
        .map(|h| {
            h.history
                .rides
                .iter()
                .filter(|r| r.laps.is_empty() && r.track.is_empty() && !tried.contains(&r.id))
                .filter_map(|r| Some((r.id.clone(), r.fit.clone()?)))
                .collect()
        })
        .unwrap_or_default();
    if todo.is_empty() {
        return;
    }
    let mut found = Vec::new();
    for (id, name) in &todo {
        if let Some(a) = fit_path(rides.as_deref(), activities.as_deref(), name)
            .ok()
            .and_then(|p| std::fs::read(p).ok())
            .and_then(|b| ocw_fit::decode(&b).ok())
        {
            let (laps, track) = (
                ocw_client::history::laps(&a),
                ocw_client::history::track(&a),
            );
            if !laps.is_empty() || !track.is_empty() {
                found.push((id.clone(), laps, track));
            }
        }
    }
    world
        .resource_mut::<Backfilled>()
        .0
        .extend(todo.into_iter().map(|(id, _)| id));
    if found.is_empty() {
        return;
    }
    if let Some(mut h) = world.get_resource_mut::<ocw_ui::history::TrainingHistory>() {
        for (id, laps, track) in found {
            if let Some(r) = h.history.ride_mut(&id) {
                r.laps = laps;
                r.track = track;
            }
        }
        if let Err(e) = h.save() {
            warn!("training history: {e}");
        }
    }
}

/// What can be imported and exported now.
fn refresh_history(world: &mut World) {
    backfill_laps_and_tracks(world);
    let files = fit_files(world);
    let known = known_rides(world);
    let importable = files.iter().filter(|f| !known.has(f)).count();
    let names: std::collections::BTreeSet<String> = files.into_iter().map(|f| f.rel).collect();
    let photos = rides_photos(world);
    // The Strava upload's way (API or browser) and each ride's Strava
    // recordings (spec §2.8.1 *Simple upload*).
    let strava_api = world
        .get_resource::<crate::strava::Strava>()
        .is_some_and(|s| s.api());
    // The automatic upload of the Strava recordings (spec 2.8.1 Q6).
    let strava_auto_off = world
        .get_resource::<crate::strava::Strava>()
        .is_some_and(|s| !s.auto());
    let recordings = strava_recordings_by_ride(world);
    // Each ride's Strava state and the open question (spec §2.8.1
    // *Recording without Strava set up, uploaded later*).
    let (strava, question) = crate::strava::history_states(world);
    if let Some(mut h) = world.get_resource_mut::<ocw_ui::history::TrainingHistory>() {
        h.photos = photos;
        h.strava_api = strava_api;
        h.strava_auto_off = strava_auto_off;
        h.recordings = recordings;
        h.strava = strava;
        h.strava_question = question;
        h.importable = Some(importable);
        h.exportable = h
            .history
            .rides
            .iter()
            .filter(|r| r.fit.as_ref().is_some_and(|f| names.contains(f)))
            .map(|r| r.id.clone())
            .collect();
    }
}

/// `history.import`: the rides folder's FIT files in no history yet go
/// into the riding rider's (marked imported: no hearts, damage or world).
fn import_rides(world: &mut World) -> Result<String, String> {
    let mut known = known_rides(world);
    let mut added = 0;
    let mut failed = Vec::new();
    let (_, activities) = ride_dirs(world);
    for f in fit_files(world) {
        if known.has(&f) {
            continue;
        }
        let FitFile { stem, rel, path } = f;
        let read = std::fs::read(&path)
            .map_err(|e| e.to_string())
            .and_then(|b| ocw_fit::decode(&b).map_err(|e| e.to_string()));
        match read {
            Ok(a) => {
                let id = ride_id(&path, activities.as_deref(), a.start_unix_s);
                // A ride of a history under another file (the same start).
                if known.ids.contains(&id) {
                    continue;
                }
                let route = load_meta(&path).map(|m| m.route).unwrap_or_default();
                let entry = RideEntry::from_activity(
                    &a,
                    RideContext {
                        id,
                        route,
                        fit: Some(rel),
                        imported: true,
                        ..RideContext::default()
                    },
                );
                known.add([&entry]);
                if let Some(mut h) = world.get_resource_mut::<ocw_ui::history::TrainingHistory>() {
                    h.history.add(entry);
                }
                added += 1;
            }
            Err(e) => failed.push(format!("{stem}: {e}")),
        }
    }
    let saved = world
        .get_resource_mut::<ocw_ui::history::TrainingHistory>()
        .map(|mut h| h.save());
    refresh_history(world);
    let mut out = format!(
        "{added} rides imported into {}'s training history",
        riding_name(world)
    );
    if let Some(Err(e)) = saved {
        out.push_str(&format!(" (not saved: {e})"));
    }
    if !failed.is_empty() {
        out.push_str(&format!("; not readable: {}", failed.join(", ")));
    }
    Ok(out)
}

/// `history.export N [--to DIR]`: copies the ride's FIT file (to the
/// downloads folder by default) as `ocw-ride-<start>.fit`.
fn export_fit(world: &mut World, ride: &RideEntry, to: Option<&str>) -> Result<String, String> {
    let (rides, activities) = ride_dirs(world);
    let name = ride
        .fit
        .as_ref()
        .ok_or("this ride's FIT file is not kept")?;
    let from = fit_path(rides.as_deref(), activities.as_deref(), name)?;
    let target = match to {
        Some(t) => PathBuf::from(t),
        None => dirs::download_dir()
            .or_else(|| {
                rides
                    .as_deref()
                    .and_then(Path::parent)
                    .map(Path::to_path_buf)
            })
            .ok_or("no downloads folder (use --to DIR)")?,
    };
    std::fs::create_dir_all(&target).map_err(|e| format!("{}: {e}", target.display()))?;
    let out = target.join(download_name(ride.start_unix_s));
    std::fs::copy(&from, &out).map_err(|e| format!("{}: {e}", from.display()))?;
    Ok(format!("exported to {}", out.display()))
}

/// `history.delete N`: the ride's FIT file and its sidecar – in its
/// folder of the activities, or in the rides folder for older rides
/// (spec 14 Phase 7, 7A). Its Strava recordings (`rides/strava/`, their
/// folders in the activities) and photos stay: a recording waiting for
/// Strava is still uploaded by the sync, which reads the folder.
fn delete_files(world: &mut World, ride: &RideEntry) -> Result<String, String> {
    let (rides, activities) = ride_dirs(world);
    delete_ride_files(rides.as_deref(), activities.as_deref(), ride)
}

/// Deletes `ride`'s FIT file and sidecar ([`fit_path`]; one already gone
/// is fine) and its own folder when nothing else is left in it; what was
/// done.
pub fn delete_ride_files(
    rides: Option<&Path>,
    activities: Option<&Path>,
    ride: &RideEntry,
) -> Result<String, String> {
    let Some(name) = ride.fit.as_deref() else {
        return Ok("it kept no FIT file".into());
    };
    // Only a ride file of the two folders (the name comes from a file).
    let fit = fit_path(rides, activities, name)?;
    let gone = |r: std::io::Result<()>, p: &Path| match r {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(format!("{}: {e}", p.display())),
    };
    let deleted = gone(std::fs::remove_file(&fit), &fit)?;
    let meta = fit.with_extension("toml");
    gone(std::fs::remove_file(&meta), &meta)?;
    let gpx = fit.with_extension("gpx");
    gone(std::fs::remove_file(&gpx), &gpx)?;
    // Its own folder, when empty now (photos and videos keep it).
    if name.contains('/')
        && let Some(folder) = fit.parent()
    {
        let _ = std::fs::remove_dir(folder);
    }
    Ok(if deleted {
        format!("{name} deleted")
    } else {
        format!("{name} was gone already")
    })
}

/// Marks FIT laps at workout steps and event starts, laps and finishes.
fn mark_laps(
    time: Res<Time>,
    client: Res<ClientState>,
    workouts: Option<Res<crate::workout::Workouts>>,
    mut rec: ResMut<Recording>,
    strava: Option<ResMut<crate::strava::recording::StravaRec>>,
    mut last: Local<LapKey>,
) {
    let now = (
        workouts.map_or(0, |w| w.0.lap_count()),
        client.0.event_lap_segment(),
    );
    if starts_lap(*last, now) {
        let t = time.elapsed_secs_f64();
        rec.recorder.mark_lap(t);
        if let Some(mut s) = strava {
            s.0.mark_lap(t);
        }
    }
    *last = now;
}

fn save_on_exit(mut exit: MessageReader<AppExit>, rec: Res<Recording>, mut commands: Commands) {
    if exit.read().next().is_none() || !rec.enabled {
        return;
    }
    commands.queue(|world: &mut World| {
        let rule = keep_rule(world);
        match save_now(world, rule) {
            Ok(Ended::Saved(path)) => {
                info!(path = %path.display(), "ride saved");
                // Uploaded on the next start if the app exits first.
                if let Some(s) = world.get_resource::<crate::strava::Strava>() {
                    s.ride_saved();
                }
            }
            Ok(Ended::Short(note)) => info!("{note}"),
            Ok(Ended::Nothing) => info!("nothing recorded"),
            Err(e) => error!("cannot save ride: {e}"),
        }
    });
}

fn register_commands(app: &mut App) {
    app.console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("ride.save")
            .about("End the ride, save it as a FIT file for the training history (a running Strava recording stops and is saved; whole rides never go to Strava); a new recording starts"),
        |world, _| {
            if ocw_ui::room::in_room(world) {
                return Err(ocw_ui::room::NOT_RIDING.into());
            }
            // Asked for: kept whatever its length.
            let saved = save_now(world, KeepRule::ALL)?;
            match saved {
                Ended::Saved(path) => {
                    info!(path = %path.display(), "ride saved");
                    // Whole rides never go to Strava (spec 2.8.1 Q6): the
                    // Strava recording's stop has said where it goes.
                    if let Some(s) = world.get_resource::<crate::strava::Strava>() {
                        s.ride_saved();
                    }
                    Ok(format!("ride saved to {}", path.display()))
                }
                Ended::Short(note) => Ok(note),
                Ended::Nothing => Err("nothing recorded yet".into()),
            }
        },
    ))
    .console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("history.photos")
            .about("Open the folder with the ride photographer's photos of ride N (1 = the newest) – to add them in Strava by hand")
            .arg(clap::Arg::new("n").required(true)),
        |world, m| {
            let n: usize = m
                .get_one::<String>("n")
                .expect("required")
                .parse()
                .map_err(|_| "expected a ride number".to_string())?;
            let id = world
                .get_resource::<ocw_ui::history::TrainingHistory>()
                .and_then(|h| h.history.nth_newest(n.saturating_sub(1)).map(|r| r.id.clone()))
                .ok_or("no such ride")?;
            let dir = world
                .get_resource::<Recording>()
                .and_then(|r| r.dir.clone())
                .ok_or("no rides folder")?;
            // The activities folder (or an older Pictures/OCW), or the ride's own folder
            // for rides before v4.73 (spec §2.11 Q3).
            let folder = crate::photos::ride_photo_folder(&dir, &id)
                .ok_or("this ride has no photos")?;
            crate::strava::auth::open_browser(&folder.to_string_lossy())?;
            Ok(format!("opened {}", folder.display()))
        },
    ))
    .console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("ride.status").about("Show the ride recording"),
        |world, _| {
            let rec = world.resource::<Recording>();
            if !rec.enabled {
                return Ok("recording off (a scripted test run; --record true turns it on)".into());
            }
            let r = &rec.recorder;
            let file = world
                .get_resource::<RideFile>()
                .and_then(|f| f.target())
                .map(|t| format!("; writing {}", t.part().display()))
                .unwrap_or_default();
            Ok(format!(
                "recording: {} records, {:.0} s, {:.2} km{}; rides go to {}{file}",
                r.records().len(),
                r.duration_s(),
                r.distance_m() / 1000.0,
                if r.records().last().is_some_and(|r| r.position.is_some()) {
                    ", with GPS track"
                } else {
                    ""
                },
                rec.dir
                    .as_deref()
                    .map_or("(no data directory)".into(), |d| d.display().to_string())
            ))
        },
    ));
}

#[cfg(test)]
mod tests {
    use super::*;
    use ocw_world::Route;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("ocw-rec-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    fn sample(t: f64, distance: f64) -> Sample {
        Sample {
            game_s: t,
            distance,
            speed: 8.0,
            power_w: 210.0,
            cadence_rpm: Some(90.0),
            heart_rate_bpm: Some(130.0),
            ..Sample::default()
        }
    }

    #[test]
    fn saved_rides_are_valid_fit_files_with_a_sidecar() {
        let dir = temp_dir("save");
        let route = Route::test_loop();
        let mut r = RideRecorder::new("Loop");
        for i in 0..3 {
            r.observe(
                &route,
                route
                    .geo_projection()
                    .map(ocw_world::ride_frame::ZoneFrames::single)
                    .as_ref(),
                sample(f64::from(i), f64::from(i) * 8.0),
                0,
            );
        }
        let ride = r.finish().unwrap();
        let a = save_ride(&dir, &ride).unwrap();
        let b = save_ride(&dir, &ride).unwrap();
        assert_eq!(a, dir.join("1970-01-01_00-00-00.fit"));
        assert_eq!(b, dir.join("1970-01-01_00-00-00-2.fit"), "never overwrites");
        let bytes = std::fs::read(&a).unwrap();
        assert_eq!(&bytes[8..12], b".FIT");
        assert_eq!(ocw_fit::crc16(0, &bytes), 0);
        assert_eq!(load_meta(&a), Some(ride.meta));
        assert!(!dir.join("1970-01-01_00-00-00.fit.part").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The Strava recordings find the ride's photos (spec §2.8.1 ST3,
    /// §2.11 Q3): those in the photos folder through the ride's sidecars
    /// and an older ride's beside them; only the ones taken within a
    /// Strava recording count for it.
    #[test]
    fn strava_recordings_find_the_photos_in_the_photos_folder() {
        use ocw_render::media::MediaTime;
        let dir = temp_dir("photos");
        let route = Route::test_loop();
        // A Strava recording from 0 to 2 s (Unix time; test samples).
        let mut r = RideRecorder::new("Loop");
        for i in 0..3 {
            r.observe(
                &route,
                route
                    .geo_projection()
                    .map(ocw_world::ride_frame::ZoneFrames::single)
                    .as_ref(),
                sample(f64::from(i), f64::from(i) * 8.0),
                0,
            );
        }
        let strava = crate::strava::recording::strava_dir(&dir);
        save_ride(&strava, &r.finish().unwrap()).unwrap();
        // (FIT counts from 1989-12-31: the test samples start there.)
        let recs = strava_recordings(&dir);
        assert_eq!(recs.len(), 1);
        let (t0, t1) = recs[0];
        assert_eq!(t1 - t0, 2);
        let at = |s: i64| MediaTime {
            unix_s: t0 + s,
            offset_s: 0,
        };
        let rgb = vec![50u8; 16 * 9 * 3];
        // The new ride: one photo in the recording, one after it, both in
        // the photos folder.
        let side = crate::photos::photos_dir(&dir, "new");
        for (n, t) in [(1usize, 1i64), (2, 60)] {
            let p = dir.join(format!("Pictures/OCW/OCW-new-photo-{n}.jpg"));
            let m = crate::photos::tests::meta(
                n,
                format!("OCW-new-photo-{n}.jpg"),
                Some(p.to_string_lossy().into_owned()),
                &at(t),
            );
            crate::photos::write_photo(&p, Some(&side), &rgb, 16, 9, &m, &at(t), "OCW").unwrap();
        }
        // An older ride: its photo beside the sidecar.
        let old = crate::photos::photos_dir(&dir, "old");
        let m = crate::photos::tests::meta(1, "photo-1.jpg".into(), None, &at(2));
        crate::photos::write_photo(
            &old.join("photo-1.jpg"),
            Some(&old),
            &rgb,
            16,
            9,
            &m,
            &at(2),
            "OCW",
        )
        .unwrap();
        let rides = [
            ("new".to_string(), t0, 100.0),
            ("old".to_string(), t0, 10.0),
            ("none".to_string(), t0, 10.0),
        ];
        let photos = photos_of_rides(&dir, &rides);
        let new = &photos["new"];
        assert_eq!(
            new.files,
            vec![
                ("OCW-new-photo-1.jpg".to_string(), 1501.0),
                ("OCW-new-photo-2.jpg".to_string(), 1502.0)
            ]
        );
        assert_eq!((new.in_strava, new.recordings), (1, 1));
        assert_eq!(new.summary(), "2 photos, 1 in 1 Strava recording");
        assert_eq!(
            photos["old"].files,
            vec![("photo-1.jpg".to_string(), 1501.0)]
        );
        assert_eq!(photos["old"].in_strava, 1);
        assert!(!photos.contains_key("none"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Deleting a ride (spec 14 Phase 7, 7A): its FIT file and sidecar
    /// go, the Strava recordings and other rides stay; a file already
    /// gone is fine; a name outside the folder is refused.
    #[test]
    fn deleting_a_ride_removes_its_fit_file_only() {
        let dir = temp_dir("delete");
        let route = Route::test_loop();
        let mut rec = RideRecorder::new("Loop");
        for i in 0..5 {
            rec.observe(
                &route,
                route
                    .geo_projection()
                    .map(ocw_world::ride_frame::ZoneFrames::single)
                    .as_ref(),
                sample(f64::from(i), f64::from(i) * 8.0),
                0,
            );
        }
        let ride = rec.finish().unwrap();
        let path = save_ride(&dir, &ride).unwrap();
        let other = save_ride(&dir, &ride).unwrap();
        let strava = dir.join("strava");
        std::fs::create_dir_all(&strava).unwrap();
        std::fs::write(strava.join("rec.fit"), b"waiting").unwrap();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let entry = RideEntry {
            id: path.file_stem().unwrap().to_string_lossy().into_owned(),
            fit: Some(name.clone()),
            ..RideEntry::default()
        };
        let out = delete_ride_files(Some(&dir), None, &entry).unwrap();
        assert!(out.contains("deleted"), "{out}");
        assert!(!path.exists() && !path.with_extension("toml").exists());
        assert!(other.exists() && strava.join("rec.fit").exists());
        assert!(
            delete_ride_files(Some(&dir), None, &entry)
                .unwrap()
                .contains("gone already")
        );
        let none = RideEntry::default();
        assert!(
            delete_ride_files(Some(&dir), None, &none)
                .unwrap()
                .contains("no FIT file")
        );
        let outside = RideEntry {
            fit: Some("../history/Ada Rider.json".into()),
            ..RideEntry::default()
        };
        assert!(delete_ride_files(Some(&dir), None, &outside).is_err());
        std::fs::remove_dir_all(&dir).ok();
    }

    // --- Every ride records, on disk from the start (spec 3.2.4a) ---

    /// A scratch OCW folder's ride records and activities.
    fn home(dir: &Path) -> (PathBuf, crate::activities::ActivitiesFolder) {
        let d = ocw_worldstore::home::UserDirs::at(dir, ocw_worldstore::home::Source::Env);
        (
            d.rides(),
            crate::activities::ActivitiesFolder {
                dir: d.activities,
                label: "OCW/Activities".into(),
            },
        )
    }

    fn recording(rides: &Path) -> Recording {
        Recording {
            recorder: RideRecorder::new("Loop"),
            dir: Some(rides.to_path_buf()),
            enabled: true,
            hearts_start: None,
            workout: None,
            virtual_s: Vec::new(),
        }
    }

    /// The app's recording as the plugins set it up, without a window, in
    /// the scratch OCW folder `dir`.
    fn glue(dir: &Path) -> World {
        let (rides, acts) = home(dir);
        let mut w = World::new();
        w.insert_resource(recording(&rides));
        w.insert_resource(acts);
        w.init_resource::<RideFile>();
        w.init_resource::<RideNotice>();
        w.init_resource::<ocw_ui::history::TrainingHistory>();
        w.insert_resource(ocw_render::console::ConsoleState::default());
        crate::activities::session_folder(&mut w);
        w
    }

    /// Rides `secs` s at `speed` m/s in 0.5 s frames, recording and
    /// following the file and the session's folder as the app's systems
    /// do.
    fn ride_in(w: &mut World, secs: u32, speed: f64) {
        ride_in_geo(w, secs, speed, None);
    }

    /// [`ride_in`] on a world with a geo projection (positions in the FIT).
    fn ride_in_geo(w: &mut World, secs: u32, speed: f64, geo: Option<ocw_world::geo::Projection>) {
        let route = Route::test_loop();
        for i in 0..=secs * 2 {
            let t = f64::from(i) * 0.5;
            let s = Sample {
                game_s: t,
                distance: speed * t,
                speed,
                power_w: 200.0,
                ..Sample::default()
            };
            w.resource_mut::<Recording>().recorder.observe(
                &route,
                geo.map(ocw_world::ride_frame::ZoneFrames::single).as_ref(),
                s,
                1_796_810_700,
            );
            follow_file_at(w, t);
            crate::activities::session_folder(w);
        }
    }

    /// The files below `dir` (relative, with `/`), sorted.
    fn files(dir: &Path) -> Vec<String> {
        let mut v: Vec<String> = ocw_worldstore::home::tree_steps(dir, dir)
            .into_iter()
            .map(|(p, _)| {
                p.strip_prefix(dir)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/")
            })
            .collect();
        v.sort();
        v
    }

    fn acts(w: &World) -> PathBuf {
        w.resource::<crate::activities::ActivitiesFolder>()
            .dir
            .clone()
    }

    fn notices(w: &mut World) -> Vec<String> {
        let mut out = Vec::new();
        let mut t = 0.0;
        let mut n = w.resource_mut::<RideNotice>();
        while let Some(m) = n.message(t) {
            if out.last() != Some(&m.to_string()) {
                out.push(m.to_string());
            }
            t += 1.0;
        }
        out
    }

    /// The history's references: a ride in its own folder of the
    /// activities, an older one by its bare name in the rides folder;
    /// nothing outside the two.
    #[test]
    fn history_entries_name_their_fit_file_in_either_folder() {
        let rides = Path::new("/h/OCW/Profiles/rides");
        let acts = Path::new("/h/OCW/Activities");
        let new = acts.join("2026-12-09_10-05_Loop/2026-12-09_10-05_Loop.fit");
        let rel = fit_ref(&new, Some(acts)).unwrap();
        assert_eq!(rel, "2026-12-09_10-05_Loop/2026-12-09_10-05_Loop.fit");
        assert_eq!(fit_path(Some(rides), Some(acts), &rel).unwrap(), new);
        assert_eq!(
            ride_id(&new, Some(acts), 1_796_810_700),
            "2026-12-09_10-05-00"
        );
        let old = rides.join("2026-11-18_10-05-00-2.fit");
        assert_eq!(
            fit_ref(&old, Some(acts)).unwrap(),
            "2026-11-18_10-05-00-2.fit"
        );
        assert_eq!(
            fit_path(Some(rides), Some(acts), "2026-11-18_10-05-00-2.fit").unwrap(),
            old
        );
        assert_eq!(ride_id(&old, Some(acts), 0), "2026-11-18_10-05-00-2");
        for bad in [
            "../history/Ada Rider.json",
            "a/../../b.fit",
            "/etc/passwd",
            "a/b/c.fit",
            "",
        ] {
            assert!(fit_path(Some(rides), Some(acts), bad).is_err(), "{bad}");
        }
    }

    /// Deleting a ride kept in its own folder: the FIT file and sidecar
    /// go, the folder too when nothing else is in it – its photos keep it.
    #[test]
    fn deleting_a_ride_in_its_folder_keeps_its_media() {
        let dir = temp_dir("delete-own");
        let (rides, a) = home(&dir);
        for media in [false, true] {
            let name = format!("2026-12-09_10-05_Loop-{media}");
            let folder = a.dir.join(&name);
            std::fs::create_dir_all(folder.join("media")).unwrap();
            std::fs::write(folder.join(format!("{name}.fit")), b"fit").unwrap();
            std::fs::write(folder.join(format!("{name}.toml")), b"route = 'Loop'").unwrap();
            if media {
                std::fs::write(folder.join("media/p.jpg"), b"jpg").unwrap();
            } else {
                std::fs::remove_dir(folder.join("media")).unwrap();
            }
            let entry = RideEntry {
                fit: Some(format!("{name}/{name}.fit")),
                ..RideEntry::default()
            };
            let out = delete_ride_files(Some(&rides), Some(&a.dir), &entry).unwrap();
            assert!(out.contains("deleted"), "{out}");
            assert_eq!(folder.exists(), media);
            if media {
                assert_eq!(files(&folder), vec!["media/p.jpg".to_string()]);
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A ride switch (the app's end of a ride) with a short ride: its
    /// file and its folder go, the note shows on the screen and in the
    /// console, the history (and so Strava and the account) get nothing.
    #[test]
    fn a_short_ride_ends_with_the_note_and_no_file() {
        let dir = temp_dir("glue-short");
        let mut w = glue(&dir);
        ride_in(&mut w, 120, 5.0);
        let t = w.resource::<RideFile>().target().unwrap().clone();
        assert!(t.own_folder && t.folder.starts_with(acts(&w)));
        assert_eq!(
            files(&acts(&w)),
            vec![
                format!("{}/{}.fit.part", t.stem, t.stem),
                format!("{}/{}.toml", t.stem, t.stem)
            ],
            "the .fit.part and its sidecar from the start, in the ride's folder"
        );
        crate::ride::save_ride(&mut w);
        assert!(files(&acts(&w)).is_empty(), "{:?}", files(&acts(&w)));
        assert!(!t.folder.exists(), "its folder went too");
        assert_eq!(
            notices(&mut w),
            vec!["Short ride – not saved (under 5 min and 1 km).".to_string()]
        );
        assert!(
            w.resource::<ocw_render::console::ConsoleState>()
                .log()
                .iter()
                .any(|l| l.contains("Short ride – not saved"))
        );
        assert!(
            w.resource::<ocw_ui::history::TrainingHistory>()
                .history
                .rides
                .is_empty()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Either limit over keeps the ride: the file written since the
    /// start is finished in `Activities/<name>/<name>.fit`, the history
    /// has it by that path.
    #[test]
    fn a_ride_over_either_limit_is_kept() {
        for (secs, speed) in [(310, 1.0), (60, 20.0)] {
            let dir = temp_dir(&format!("glue-kept-{secs}"));
            let mut w = glue(&dir);
            let session = w
                .resource::<crate::activities::SessionFolder>()
                .name
                .clone();
            ride_in(&mut w, secs, speed);
            crate::ride::save_ride(&mut w);
            assert_eq!(
                files(&acts(&w)),
                vec![
                    format!("{session}/{session}.fit"),
                    format!("{session}/{session}.toml")
                ],
                "the session's folder takes the ride"
            );
            let fit = acts(&w).join(&session).join(format!("{session}.fit"));
            let bytes = std::fs::read(&fit).unwrap();
            assert_eq!(ocw_fit::crc16(0, &bytes), 0);
            assert_eq!(
                ocw_fit::decode(&bytes).unwrap().records.len(),
                secs as usize + 1
            );
            let h = &w.resource::<ocw_ui::history::TrainingHistory>().history;
            assert_eq!(h.rides.len(), 1);
            let rel = format!("{session}/{session}.fit");
            assert_eq!(h.rides[0].fit.as_deref(), Some(rel.as_str()));
            assert_eq!(h.rides[0].id, "2026-12-09_10-05-00");
            assert!(notices(&mut w).is_empty());
            // The next ride's media go to a new session's folder.
            assert!(!w.contains_resource::<crate::activities::SessionFolder>());
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    /// Ending a ride writes the GPX file beside the FIT file, same stem;
    /// it matches the FIT's points and times; deleting the ride takes
    /// both.
    #[test]
    fn ending_a_ride_writes_the_gpx_beside_the_fit() {
        let dir = temp_dir("glue-gpx");
        let mut w = glue(&dir);
        let session = w
            .resource::<crate::activities::SessionFolder>()
            .name
            .clone();
        let geo = ocw_world::geo::LocalProjection::new(28.4, -16.5).into();
        ride_in_geo(&mut w, 310, 5.0, Some(geo));
        crate::ride::save_ride(&mut w);
        let folder = acts(&w).join(&session);
        let fit = folder.join(format!("{session}.fit"));
        let gpx = folder.join(format!("{session}.gpx"));
        assert!(fit.is_file() && gpx.is_file(), "{:?}", files(&acts(&w)));
        let a = ocw_fit::decode(&std::fs::read(&fit).unwrap()).unwrap();
        let text = std::fs::read_to_string(&gpx).unwrap();
        let g = ocw_world::gpx::Gpx::parse(&text).unwrap();
        let with_pos: Vec<_> = a.records.iter().filter(|r| r.position.is_some()).collect();
        assert_eq!(g.points.len(), with_pos.len());
        assert!(!g.points.is_empty());
        for (p, r) in g.points.iter().zip(&with_pos) {
            let (lat, lon) = r.position.unwrap();
            assert!((p.lat - lat).abs() < 1e-4 && (p.lon - lon).abs() < 1e-4);
        }
        assert_eq!(text.matches("<time>").count(), with_pos.len() + 1);
        assert!(text.contains("creator=\"Open Cycling World\""));
        // Deleting the ride takes the GPX with it.
        let entry = w
            .resource::<ocw_ui::history::TrainingHistory>()
            .history
            .rides[0]
            .clone();
        let (rides, activities) = ride_dirs(&w);
        delete_ride_files(rides.as_deref(), activities.as_deref(), &entry).unwrap();
        assert!(!fit.exists() && !gpx.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `ride.save` keeps any ride (the rider asked for it), and 0 in the
    /// settings keeps every ride at its end; each ride its own folder.
    #[test]
    fn asked_for_or_zero_limits_keep_a_short_ride() {
        let dir = temp_dir("glue-zero");
        let mut w = glue(&dir);
        ride_in(&mut w, 20, 5.0);
        let out = save_now(&mut w, KeepRule::ALL).unwrap();
        assert!(matches!(out, Ended::Saved(_)), "{out:?}");
        let mut settings = crate::settings::UserSettings::default();
        settings
            .settings
            .set("activities.min_duration", "0")
            .unwrap();
        w.insert_resource(settings);
        crate::activities::session_folder(&mut w);
        ride_in(&mut w, 20, 5.0);
        crate::ride::save_ride(&mut w);
        let fits: Vec<String> = files(&acts(&w))
            .into_iter()
            .filter(|f| f.ends_with(".fit"))
            .collect();
        assert_eq!(fits.len(), 2, "{fits:?}");
        assert_ne!(fits[0].split('/').next(), fits[1].split('/').next());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A ride's photos go to its folder's `media/` (the session's folder,
    /// the same as its FIT file's); a short ride keeps the folder with
    /// only its `media/`, a short ride without photos leaves no folder.
    #[test]
    fn a_short_ride_keeps_its_folder_only_for_its_media() {
        for photo in [true, false] {
            let dir = temp_dir(&format!("glue-media-{photo}"));
            let mut w = glue(&dir);
            ride_in(&mut w, 30, 5.0);
            let target = w.resource::<RideFile>().target().unwrap().clone();
            if photo {
                // The photographer's way (`photos::photo_target`).
                let folder = w.resource::<ocw_render::stamp::PhotoFolder>().clone();
                let (path, said) =
                    crate::photos::photo_target(Some(&folder), None, "2026-12-09_10-05-00", 1)
                        .unwrap();
                assert_eq!(path.parent(), Some(target.folder.join("media").as_path()));
                assert!(said.contains(&target.stem), "{said}");
                std::fs::write(&path, b"jpg").unwrap();
            }
            crate::ride::save_ride(&mut w);
            assert_eq!(target.folder.exists(), photo);
            let left = files(&acts(&w));
            if photo {
                assert_eq!(left.len(), 1, "{left:?}");
                assert!(
                    left[0].starts_with(&format!("{}/media/", target.stem)),
                    "{left:?}"
                );
            } else {
                assert!(left.is_empty(), "{left:?}");
            }
            assert_eq!(
                notices(&mut w),
                vec!["Short ride – not saved (under 5 min and 1 km).".to_string()]
            );
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    /// At the start a ride a crash left behind in its folder of the
    /// activities is closed there, goes into the history, and the notice
    /// says so.
    #[test]
    fn the_start_recovers_a_crashed_ride_with_the_notice() {
        let dir = temp_dir("glue-crash");
        let mut w = glue(&dir);
        ride_in(&mut w, 6 * 60 + 10, 8.0);
        let target = w.resource::<RideFile>().target().unwrap().clone();
        // The crash: the app is gone, its file as last flushed.
        drop(w);
        std::fs::File::options()
            .write(true)
            .open(target.part())
            .unwrap()
            .set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(900))
            .unwrap();
        let (rides, a) = home(&dir);
        let mut app = App::new();
        app.insert_resource(recording(&rides))
            .insert_resource(a.clone())
            .init_resource::<RideNotice>()
            .init_resource::<ocw_ui::history::TrainingHistory>()
            .add_systems(Update, recover_once);
        app.update();
        app.update();
        let s = &target.stem;
        assert_eq!(
            files(&a.dir),
            vec![format!("{s}/{s}.fit"), format!("{s}/{s}.toml")]
        );
        let offset = ocw_render::media::local_offset_s(1_796_810_700);
        assert_eq!(
            notices(app.world_mut()),
            vec![recovered_note(1_796_810_700, offset, 360.0)]
        );
        let h = &app
            .world()
            .resource::<ocw_ui::history::TrainingHistory>()
            .history;
        assert_eq!(h.rides.len(), 1, "recovered once");
        assert_eq!(h.rides[0].route, "Loop");
        assert_eq!(
            h.rides[0].fit.as_deref(),
            Some(format!("{s}/{s}.fit").as_str())
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `history.import` finds the ride files in the activities' folders
    /// (with their sidecars; a Strava recording's copy has none) and the
    /// older ones in the rides folder, once each.
    #[test]
    fn import_finds_rides_in_both_folders() {
        let dir = temp_dir("import");
        let (rides, a) = home(&dir);
        let mut w = glue(&dir);
        ride_in(&mut w, 60, 20.0);
        crate::ride::save_ride(&mut w);
        // An older ride in the rides folder and a Strava recording's copy.
        let mut rec = RideRecorder::new("Hills");
        for i in 0..400 {
            rec.observe(
                &Route::test_loop(),
                None,
                sample(f64::from(i), f64::from(i) * 8.0),
                1_700_000_000,
            );
        }
        let old = save_ride(&rides, &rec.finish().unwrap()).unwrap();
        let s_copy = a.dir.join("2026-12-09_11-00_Loop");
        std::fs::create_dir_all(&s_copy).unwrap();
        std::fs::copy(&old, s_copy.join("2026-12-09_11-00_Loop.fit")).unwrap();
        let found: Vec<String> = fit_files_in(Some(&rides), Some(&a.dir))
            .into_iter()
            .map(|f| f.rel)
            .collect();
        assert_eq!(found.len(), 2, "{found:?}");
        // Forget the history: both come back once.
        w.insert_resource(ocw_ui::history::TrainingHistory::default());
        let out = import_rides(&mut w).unwrap();
        assert!(out.starts_with("2 rides imported"), "{out}");
        let h = &w.resource::<ocw_ui::history::TrainingHistory>().history;
        let mut fits: Vec<String> = h.rides.iter().filter_map(|r| r.fit.clone()).collect();
        fits.sort();
        let mut want = found.clone();
        want.sort();
        assert_eq!(fits, want);
        assert!(import_rides(&mut w).unwrap().starts_with("0 rides"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
