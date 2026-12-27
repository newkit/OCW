//! The ride's FIT file on disk from the start (spec 3.2.4a *Every ride
//! writes a FIT file, to disk from the start*): at the ride's first record
//! its folder, its sidecar and `<name>.fit.part` are made; the new records
//! are appended every 60 s ([`ocw_client::recording::StreamedFit`]); at the
//! end the header's data size and the CRC are written and the file renamed
//! to `<name>.fit` – or, for a short ride ([`KeepRule`]), it is deleted
//! with its folder unless that holds photos or videos.
//!
//! At the start every `.fit.part` left by a crash is closed as a valid FIT
//! file up to its last complete record and renamed ([`recover`]), with the
//! notice "Recovered an unfinished ride from 2026-12-09 10:05 (42 min).";
//! a recovered short ride follows the same rule.
//!
//! Where the file goes: the ride's own folder in the activities
//! ([`activity_target`]: `~/OCW/Activities/<name>/<name>.fit`, `<name>` =
//! `YYYY-MM-DD_HH-MM_<route or freeride>`, the session's folder whose
//! `media/` holds the ride's photos and videos – chosen by
//! `crate::recording`); without an activities folder the rides folder as
//! before ([`ride_target`]: `<rides>/<start>.fit`).

use std::fs::{File, OpenOptions};
use std::io::{Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use bevy::prelude::*;
use ocw_client::recording::{
    FLUSH_INTERVAL_S, FinishedRide, KeepRule, RecordingId, RideMeta, RideRecorder, StreamedFit,
    file_stem,
};

/// Where a ride's FIT file goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RideTarget {
    /// The folder the file is in.
    pub folder: PathBuf,
    /// The file's name without `.fit`.
    pub stem: String,
    /// The folder is the ride's own (removed with a short ride unless it
    /// holds media); the shared rides folder is not.
    pub own_folder: bool,
}

impl RideTarget {
    pub fn fit(&self) -> PathBuf {
        self.folder.join(format!("{}.fit", self.stem))
    }

    pub fn part(&self) -> PathBuf {
        self.folder.join(format!("{}.fit.part", self.stem))
    }

    /// The sidecar (`<stem>.toml`: name, route; spec 2.8).
    pub fn sidecar(&self) -> PathBuf {
        self.folder.join(format!("{}.toml", self.stem))
    }
}

/// The ride's own folder `name` in the activities `root` (spec 3.2.4a):
/// `<root>/<name>/<name>.fit`, removed with a short ride unless it holds
/// media.
pub fn activity_target(root: &Path, name: &str) -> RideTarget {
    RideTarget {
        folder: root.join(name),
        stem: name.to_string(),
        own_folder: true,
    }
}

/// Whether `target`'s ride file (finished or not) is there already.
pub fn taken(target: &RideTarget) -> bool {
    target.fit().exists() || target.part().exists()
}

/// Without an activities folder: the ride started at `start_unix_s` (UTC)
/// is written under `rides` (the rides folder) as `<rides>/<start>.fit`,
/// with `-2`, `-3`, … when a finished or unfinished ride has the name
/// already.
pub fn ride_target(rides: &Path, start_unix_s: i64) -> RideTarget {
    let base = file_stem(start_unix_s);
    let taken = |stem: &str| {
        rides.join(format!("{stem}.fit")).exists()
            || rides.join(format!("{stem}.fit.part")).exists()
    };
    let mut stem = base.clone();
    let mut n = 1;
    while taken(&stem) {
        n += 1;
        stem = format!("{base}-{n}");
    }
    RideTarget {
        folder: rides.to_path_buf(),
        stem,
        own_folder: false,
    }
}

/// A ride's file being written.
pub struct OpenFit {
    pub target: RideTarget,
    /// The recording it holds.
    of: RecordingId,
    file: File,
    stream: StreamedFit,
}

/// The ride's open file (none before the first record, after the end, or
/// when it could not be made: then the ride is written at its end).
#[derive(Resource, Default)]
pub struct RideFile {
    pub open: Option<OpenFit>,
    /// Making the file failed for this ride (said once).
    pub failed: bool,
    /// The unfinished file of a ride whose end could not be written (which
    /// ride, where): the ride went on into another file. It goes once the
    /// whole ride is written elsewhere, else the next start would close it
    /// as a second ride. Kept when the ride ended unsaved: then it is all
    /// there is.
    left: Option<(RecordingId, RideTarget)>,
}

/// Appends `bytes`, syncs and touches the file (so a running ride's file
/// is never taken for a crashed one's).
fn append(file: &mut File, bytes: &[u8]) -> std::io::Result<()> {
    file.seek(SeekFrom::End(0))?;
    file.write_all(bytes)?;
    file.sync_data()?;
    file.set_modified(SystemTime::now())
}

impl RideFile {
    /// Whether the next [`RideFile::follow`] makes the file (and needs its
    /// target).
    pub fn wants_target(&self) -> bool {
        self.open.is_none() && !self.failed
    }

    /// One frame of the recording: the file is made at the ride's first
    /// record and fed afterwards (flushed every [`FLUSH_INTERVAL_S`] of
    /// `game_s`). `target`: where it goes (read when it is made; `None`:
    /// nowhere, the ride is written at its end).
    pub fn follow(&mut self, rec: &RideRecorder, target: Option<RideTarget>, game_s: f64) {
        if rec.records().is_empty() {
            return;
        }
        let was_open = self.open.is_some();
        self.follow_open(rec, target, game_s);
        // The new file has the ride's records so far.
        if !was_open && self.open.is_some() {
            self.drop_left(rec.id());
        }
    }

    /// [`Self::left`] goes if it is of the recording `ride`.
    fn drop_left(&mut self, ride: Option<RecordingId>) {
        let Some((of, target)) = self.left.take() else {
            return;
        };
        if Some(of) == ride {
            info!(path = %target.part().display(), "ride file: written anew elsewhere");
            remove_ride(&target);
        }
    }

    fn follow_open(&mut self, rec: &RideRecorder, target: Option<RideTarget>, game_s: f64) {
        match &mut self.open {
            Some(o) => {
                if let Some(bytes) = o.stream.feed(rec, game_s)
                    && let Err(e) = append(&mut o.file, &bytes)
                {
                    warn!(path = %o.target.part().display(), "ride file: {e}");
                }
            }
            None if !self.failed => {
                let Some(target) = target else {
                    self.failed = true;
                    return;
                };
                match open(rec, target, game_s) {
                    Ok(o) => {
                        info!(path = %o.target.part().display(), "ride recording to disk");
                        self.open = Some(o);
                    }
                    Err(e) => {
                        warn!("ride file not made ({e}): the ride is written at its end");
                        self.failed = true;
                    }
                }
            }
            None => {}
        }
    }

    /// The ride is over and kept: its file is finished and renamed to
    /// `.fit`; the path. `None`: there was no file (the caller writes it).
    pub fn finish(&mut self, ride: &FinishedRide) -> Option<Result<PathBuf, String>> {
        self.failed = false;
        let o = self.open.take()?;
        let (of, target) = (o.of, o.target.clone());
        let done = finish(o, ride);
        if done.is_err() {
            self.left = Some((of, target));
        }
        Some(done)
    }

    /// The recording `ride` is written whole.
    pub fn written(&mut self, ride: Option<RecordingId>) {
        self.drop_left(ride);
    }

    /// The ride is over and not kept: its file, sidecar and – unless it
    /// holds media – its own folder go.
    pub fn discard(&mut self, ride: Option<RecordingId>) {
        self.failed = false;
        self.drop_left(ride);
        if let Some(o) = self.open.take() {
            let target = o.target.clone();
            drop(o);
            remove_ride(&target);
        }
    }

    /// The target of the ride being written.
    pub fn target(&self) -> Option<&RideTarget> {
        self.open.as_ref().map(|o| &o.target)
    }
}

fn open(rec: &RideRecorder, target: RideTarget, game_s: f64) -> Result<OpenFit, String> {
    let of = rec.id().ok_or("no start")?;
    let err = |p: &Path, e: std::io::Error| format!("{}: {e}", p.display());
    std::fs::create_dir_all(&target.folder).map_err(|e| err(&target.folder, e))?;
    // The sidecar first: a recovered ride keeps its route's name.
    let meta = RideMeta {
        name: format!("Open Cycling World: {}", rec.route_name()),
        description: format!(
            "Virtual ride on {} in Open Cycling World. The GPS track is virtual.",
            rec.route_name()
        ),
        route: rec.route_name().to_string(),
        folder: None,
    };
    let text = toml::to_string_pretty(&meta).map_err(|e| e.to_string())?;
    std::fs::write(target.sidecar(), text).map_err(|e| err(&target.sidecar(), e))?;
    let part = target.part();
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&part)
        .map_err(|e| err(&part, e))?;
    let (stream, head) = StreamedFit::start(rec, game_s).ok_or("no start")?;
    append(&mut file, &head).map_err(|e| err(&part, e))?;
    Ok(OpenFit {
        target,
        of,
        file,
        stream,
    })
}

fn finish(mut o: OpenFit, ride: &FinishedRide) -> Result<PathBuf, String> {
    let part = o.target.part();
    let err = |e: std::io::Error| format!("{}: {e}", part.display());
    let end = o.stream.finish(ride);
    append(&mut o.file, &end.append).map_err(err)?;
    o.file.seek(SeekFrom::Start(0)).map_err(err)?;
    o.file.write_all(&end.header).map_err(err)?;
    o.file.sync_all().map_err(err)?;
    drop(o.file);
    // The sidecar as at the end (the same route; older code wrote it here).
    if let Ok(text) = toml::to_string_pretty(&ride.meta) {
        let _ = std::fs::write(o.target.sidecar(), text);
    }
    let fit = o.target.fit();
    std::fs::rename(&part, &fit).map_err(|e| format!("{}: {e}", fit.display()))?;
    Ok(fit)
}

/// Deletes a ride's `.fit.part` and sidecar, and its own folder unless
/// photos, videos or other files are left in it.
pub fn remove_ride(target: &RideTarget) {
    let _ = std::fs::remove_file(target.part());
    let _ = std::fs::remove_file(target.sidecar());
    if target.own_folder && !holds_files(&target.folder) {
        let _ = std::fs::remove_dir_all(&target.folder);
    }
}

/// Whether `dir` or a folder in it holds any file.
fn holds_files(dir: &Path) -> bool {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .any(|e| {
            let p = e.path();
            if p.is_dir() { holds_files(&p) } else { true }
        })
}

/// A `.fit.part` changed this recently may belong to a running app (it is
/// touched every [`FLUSH_INTERVAL_S`]): not taken for a crashed ride.
pub const RECOVER_AFTER_S: f64 = 3.0 * FLUSH_INTERVAL_S;

/// The `.fit.part` files under `rides` (in it and one folder down; not in
/// the Strava recordings' `strava/`).
pub fn unfinished(rides: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let look = |dir: &Path, out: &mut Vec<PathBuf>| {
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_file() && p.to_string_lossy().ends_with(".fit.part") {
                out.push(p);
            }
        }
    };
    look(rides, &mut out);
    for e in std::fs::read_dir(rides).into_iter().flatten().flatten() {
        let p = e.path();
        if p.is_dir() && e.file_name() != "strava" {
            look(&p, &mut out);
        }
    }
    out.sort();
    out
}

/// What [`recover`] did with one file.
#[derive(Debug, Clone, PartialEq)]
pub enum Recovered {
    /// Closed and renamed: the FIT file, its ride, its route (from the
    /// sidecar).
    Kept {
        fit: PathBuf,
        activity: ocw_fit::Activity,
        route: String,
    },
    /// A short ride (or nothing ridden): deleted.
    Short(PathBuf),
    /// Not readable as a FIT file: left as it is.
    Unreadable(PathBuf, String),
}

/// Closes the rides a crash left unfinished under `root` (the activities
/// or the rides folder; spec 3.2.4a *After a crash*); files touched
/// within [`RECOVER_AFTER_S`] of `now` are left (another app may be
/// writing them). A ride in a folder of `root` is that folder's own.
pub fn recover(root: &Path, rule: KeepRule, now: SystemTime) -> Vec<Recovered> {
    let mut out = Vec::new();
    for part in unfinished(root) {
        let fresh = std::fs::metadata(&part)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| now.duration_since(t).ok())
            .is_none_or(|age| age < Duration::from_secs_f64(RECOVER_AFTER_S));
        if fresh {
            continue;
        }
        let name = part
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let target = RideTarget {
            folder: part.parent().map(Path::to_path_buf).unwrap_or_default(),
            stem: name.trim_end_matches(".fit.part").to_string(),
            own_folder: part.parent() != Some(root),
        };
        let bytes = match std::fs::read(&part) {
            Ok(b) => b,
            Err(e) => {
                out.push(Recovered::Unreadable(part, e.to_string()));
                continue;
            }
        };
        let closed = match ocw_fit::close_partial(&bytes) {
            Ok(p) => p,
            Err(ocw_fit::DecodeError::NoRecords) => {
                remove_ride(&target);
                out.push(Recovered::Short(part));
                continue;
            }
            Err(e) => {
                out.push(Recovered::Unreadable(part, e.to_string()));
                continue;
            }
        };
        let a = &closed.activity;
        let duration = a.records.last().map_or(0.0, |r| r.elapsed_s);
        let distance = a.records.last().map_or(0.0, |r| r.distance_m);
        if !rule.keeps(duration, distance) {
            remove_ride(&target);
            out.push(Recovered::Short(part));
            continue;
        }
        let fit = target.fit();
        let write =
            std::fs::write(&part, &closed.bytes).and_then(|()| std::fs::rename(&part, &fit));
        match write {
            Ok(()) => {
                let route = std::fs::read_to_string(target.sidecar())
                    .ok()
                    .and_then(|t| toml::from_str::<RideMeta>(&t).ok())
                    .map(|m| m.route)
                    .unwrap_or_default();
                out.push(Recovered::Kept {
                    fit,
                    activity: closed.activity,
                    route,
                });
            }
            Err(e) => out.push(Recovered::Unreadable(part, e.to_string())),
        }
    }
    out
}

/// How long a ride notice shows (s).
pub const NOTICE_S: f64 = 8.0;

/// The ride's notices on the screen (spec 3.2.4a): the short ride not
/// saved, the ride recovered after a crash. Shown under the REC
/// indicator (the video's app message wins) for [`NOTICE_S`] from the
/// frame it first shows.
#[derive(Resource, Default)]
pub struct RideNotice {
    queue: Vec<String>,
    since: Option<f64>,
}

impl RideNotice {
    pub fn say(&mut self, text: impl Into<String>) {
        self.queue.push(text.into());
    }

    /// The notice to show at game time `now` (and when it ends, the next).
    pub fn message(&mut self, now: f64) -> Option<&str> {
        loop {
            self.queue.first()?;
            match self.since {
                None => {
                    self.since = Some(now);
                    break;
                }
                Some(t) if now - t < NOTICE_S => break,
                Some(_) => {
                    self.queue.remove(0);
                    self.since = None;
                }
            }
        }
        self.queue.first().map(String::as_str)
    }
}

/// Says `text` on the screen and in the console.
pub fn notify(world: &mut World, text: &str) {
    info!("{text}");
    world
        .get_resource_or_insert_with(RideNotice::default)
        .say(text);
    if let Some(mut c) = world.get_resource_mut::<ocw_render::console::ConsoleState>() {
        c.print(text.to_owned());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ocw_client::recording::Sample;
    use ocw_world::Route;

    pub(crate) fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("ocw-ridefile-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    pub(crate) fn sample(t: f64, speed: f64) -> Sample {
        Sample {
            game_s: t,
            distance: speed * t,
            speed,
            power_w: 210.0,
            cadence_rpm: Some(90.0),
            heart_rate_bpm: Some(130.0),
            ..Sample::default()
        }
    }

    /// The test rides' activity folder (UTC start 2026-12-09 10:05).
    const NAME: &str = "2026-12-09_10-05_Loop";

    /// Rides `secs` seconds in 0.5 s frames at `speed`, following the
    /// file as the app does, into its own folder in the activities `root`.
    fn ride(root: &Path, secs: u32, speed: f64) -> (RideRecorder, RideFile) {
        let route = Route::test_loop();
        let mut rec = RideRecorder::new("Loop");
        let mut file = RideFile::default();
        for i in 0..=secs * 2 {
            let t = f64::from(i) * 0.5;
            rec.observe(&route, None, sample(t, speed), 1_796_810_700);
            let target = file.wants_target().then(|| activity_target(root, NAME));
            file.follow(&rec, target, t);
        }
        (rec, file)
    }

    fn age(path: &Path, secs: u64) {
        let f = File::options().write(true).open(path).unwrap();
        f.set_modified(SystemTime::now() - Duration::from_secs(secs))
            .unwrap();
    }

    #[test]
    fn the_part_file_exists_from_the_start_and_grows_every_minute() {
        let dir = temp_dir("grow");
        let (rec, file) = ride(&dir, 1, 8.0);
        let target = file.target().unwrap().clone();
        assert_eq!(target.stem, NAME);
        assert_eq!(
            target.part(),
            dir.join(NAME).join(format!("{NAME}.fit.part"))
        );
        let part = target.part();
        let head = std::fs::metadata(&part).unwrap().len();
        assert!(head > 14, "the head and the first record at once");
        assert!(target.sidecar().is_file());
        drop((rec, file));
        // A minute later: flushed once more.
        let _ = std::fs::remove_dir_all(&dir);
        let (_, file) = ride(&dir, 59, 8.0);
        let at_59 = std::fs::metadata(file.target().unwrap().part())
            .unwrap()
            .len();
        drop(file);
        let _ = std::fs::remove_dir_all(&dir);
        let (_, file) = ride(&dir, 61, 8.0);
        let at_61 = std::fs::metadata(file.target().unwrap().part())
            .unwrap()
            .len();
        assert_eq!(at_59, head, "nothing written within the minute");
        assert!(
            at_61 > at_59 + 50 * 20,
            "the minute's records: {at_59} -> {at_61}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_kept_ride_ends_as_a_valid_fit_file() {
        let dir = temp_dir("kept");
        let (mut rec, mut file) = ride(&dir, 150, 8.0);
        let target = file.target().unwrap().clone();
        let ride = rec.finish().unwrap();
        let fit = file.finish(&ride).unwrap().unwrap();
        assert_eq!(fit, target.fit());
        assert!(!target.part().exists());
        let bytes = std::fs::read(&fit).unwrap();
        let len = u32::from_le_bytes(bytes[4..8].try_into().unwrap()) as usize;
        assert_eq!(bytes.len(), 14 + len + 2, "the header's data size");
        assert_eq!(ocw_fit::crc16(0, &bytes), 0, "the CRC");
        // The same ride as the whole-file writer gives (FIT's resolutions).
        let whole = ocw_fit::decode(&ocw_fit::encode(&ride.activity)).unwrap();
        let back = ocw_fit::decode(&bytes).unwrap();
        assert_eq!(back.records, whole.records);
        assert_eq!(back.records.len(), 151);
        assert_eq!(crate::recording::load_meta(&fit).unwrap().route, "Loop");
        // Its folder is taken now (the next ride gets another).
        assert!(taken(&activity_target(&dir, NAME)));
        assert!(!taken(&activity_target(&dir, "2026-12-09_10-05_Loop_2")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A ride whose end cannot be written leaves its unfinished file until
    /// the ride is written whole somewhere else – also without another
    /// streamed file –, and only for that ride, not for another one that
    /// began in the same second.
    #[test]
    fn the_unfinished_file_goes_once_the_ride_is_written() {
        let dir = temp_dir("left");
        let (mut rec, mut file) = ride(&dir, 150, 8.0);
        let target = file.target().unwrap().clone();
        let id = rec.id();
        std::fs::create_dir_all(target.fit().join("in-the-way")).unwrap();
        let ride_done = rec.finish().unwrap();
        assert!(file.finish(&ride_done).unwrap().is_err());
        assert!(target.part().exists());
        file.written(id);
        assert!(!target.part().exists());
        // Another ride's end does not touch it.
        let _ = std::fs::remove_dir_all(&dir);
        let (mut rec, mut file) = ride(&dir, 150, 8.0);
        std::fs::create_dir_all(target.fit().join("in-the-way")).unwrap();
        let ride_done = rec.finish().unwrap();
        assert!(file.finish(&ride_done).unwrap().is_err());
        let (mut other, _) = ride(&dir.join("other"), 150, 8.0);
        let id = other.id();
        assert!(id.is_some());
        assert_eq!(
            other.finish().unwrap().activity.start_unix_s,
            ride_done.activity.start_unix_s
        );
        file.written(id);
        assert!(target.part().exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Without an activities folder the ride goes to the rides folder as
    /// before, `-2` when the name is taken.
    #[test]
    fn without_activities_the_rides_folder_takes_the_file() {
        let dir = temp_dir("rides");
        let first = ride_target(&dir, 1_796_810_700);
        assert_eq!(first.stem, "2026-12-09_10-05-00");
        assert!(!first.own_folder);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(first.fit(), b"fit").unwrap();
        assert_eq!(
            ride_target(&dir, 1_796_810_700).stem,
            "2026-12-09_10-05-00-2"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_short_ride_is_deleted_with_its_own_folder_unless_it_holds_media() {
        let dir = temp_dir("short");
        let (rec, mut file) = ride(&dir, 20, 8.0);
        let target = file.target().unwrap().clone();
        file.discard(rec.id());
        assert!(!target.part().exists() && !target.sidecar().exists());
        assert!(!dir.join(NAME).exists(), "its own folder goes");
        assert!(dir.is_dir(), "the activities folder stays");
        // A ride's own folder: removed when empty, kept with a photo.
        for media in [false, true] {
            let own = dir.join(format!("own-{media}"));
            std::fs::create_dir_all(own.join("media")).unwrap();
            if media {
                std::fs::write(own.join("media/photo-1.jpg"), b"jpg").unwrap();
            }
            let t = RideTarget {
                folder: own.clone(),
                stem: "x".into(),
                own_folder: true,
            };
            std::fs::write(t.part(), b"part").unwrap();
            std::fs::write(t.sidecar(), b"route = 'Loop'").unwrap();
            remove_ride(&t);
            assert!(!t.part().exists() && !t.sidecar().exists());
            assert_eq!(own.exists(), media, "media keeps the folder");
            if media {
                assert!(own.join("media/photo-1.jpg").is_file());
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A crash (the app gone without finishing) leaves the `.fit.part` as
    /// last flushed; the next start closes it as a valid FIT file – also
    /// when the crash cut a record in half.
    #[test]
    fn a_crashed_ride_is_recovered_at_the_next_start() {
        let dir = temp_dir("crash");
        let (_, file) = ride(&dir, 7 * 60 + 30, 8.0);
        let target = file.target().unwrap().clone();
        // The crash: the file is never finished.
        drop(file);
        let part = target.part();
        let full = std::fs::read(&part).unwrap();
        // Mid-record: half a record more at the end (a record message is
        // 25 bytes: its header and 24 bytes of fields; the last message
        // flushed is one).
        let mut cut = full.clone();
        cut.extend_from_slice(&full[full.len() - 25..full.len() - 12]);
        std::fs::write(&part, &cut).unwrap();
        // Still being written (touched just now): left alone.
        assert!(recover(&dir, KeepRule::default(), SystemTime::now()).is_empty());
        age(&part, 600);
        let out = recover(&dir, KeepRule::default(), SystemTime::now());
        let [
            Recovered::Kept {
                fit,
                activity,
                route,
            },
        ] = out.as_slice()
        else {
            panic!("{out:?}")
        };
        assert_eq!(fit, &target.fit());
        assert_eq!(route, "Loop");
        assert!(!part.exists());
        // Flushed at 60, 120, …, 420 s: the ride up to 7 min.
        assert_eq!(activity.records.last().unwrap().elapsed_s, 420.0);
        let bytes = std::fs::read(fit).unwrap();
        assert_eq!(ocw_fit::crc16(0, &bytes), 0);
        assert_eq!(ocw_fit::decode(&bytes).unwrap().records.len(), 421);
        assert_eq!(
            ocw_client::recording::recovered_note(activity.start_unix_s, 0, 420.0),
            "Recovered an unfinished ride from 2026-12-09 10:05 (7 min)."
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_recovered_short_ride_is_deleted() {
        let dir = temp_dir("crash-short");
        // 2 minutes at 5 m/s: under 5 min and 1 km.
        let (_, file) = ride(&dir, 130, 5.0);
        let target = file.target().unwrap().clone();
        drop(file);
        age(&target.part(), 600);
        let out = recover(&dir, KeepRule::default(), SystemTime::now());
        assert_eq!(out, vec![Recovered::Short(target.part())]);
        assert!(!target.part().exists() && !target.fit().exists());
        assert!(!target.sidecar().exists());
        assert!(!target.folder.exists(), "its folder went with it");
        // 0 keeps all: the same ride is kept.
        let (_, file) = ride(&dir, 130, 5.0);
        let target = file.target().unwrap().clone();
        drop(file);
        age(&target.part(), 600);
        let out = recover(&dir, KeepRule::ALL, SystemTime::now());
        assert!(
            matches!(out.as_slice(), [Recovered::Kept { .. }]),
            "{out:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn notices_show_one_after_another() {
        let mut n = RideNotice::default();
        assert_eq!(n.message(0.0), None);
        n.say("first");
        n.say("second");
        assert_eq!(n.message(10.0), Some("first"));
        assert_eq!(n.message(17.9), Some("first"));
        assert_eq!(n.message(18.0), Some("second"));
        assert_eq!(n.message(26.5), None);
    }
}
