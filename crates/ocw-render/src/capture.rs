//! `--capture DIR` of the automated runs (spec 11.4; `drive.sh video`):
//! save every frame as `DIR/frame_NNNNN.png` with game time advancing
//! exactly one step per frame, however slowly the frame rendered, then
//! exit. Shared by the desktop app and OCW Studio.
//!
//! Both [`Time<Virtual>`] and [`Time<Real>`] advance by the step
//! ([`TimeUpdateStrategy::ManualDuration`]), so everything timed – the
//! flight, a studio glide, the grid stream's intervals, the HUD stamp
//! ([`MediaClockSetting::stepped_from_now`]) – runs as it would in real
//! time. The frames are lossless PNG with text chunks; the run also writes
//! `metadata.txt` (ffmpeg metadata for the video: `creation_time`,
//! `comment`) and `still.jpg` (the last frame with EXIF). The desktop's
//! game sound (`audio.wav`) is rendered by its own system in step with
//! [`CaptureRun`] (it reads `frame`, `plan` and `fps`, before the capture
//! in [`Last`]).

use std::path::PathBuf;
use std::time::Duration;

use bevy::camera::RenderTarget;
use bevy::platform::time::Instant;
use bevy::prelude::*;
use bevy::render::view::screenshot::{Capturing, Screenshot, ScreenshotCaptured};
use bevy::time::TimeUpdateStrategy;

use crate::hud::VersionLabel;
use crate::media;
use crate::stamp::{MediaClockSetting, MediaNow, ShotMeta, save_shot};

/// What to capture: the directory, the frame rate and the game seconds.
#[derive(Debug, Clone, PartialEq)]
pub struct FrameCapture {
    pub dir: PathBuf,
    pub fps: u32,
    /// Seconds of game time before the first saved frame.
    pub warmup_s: f64,
    /// Seconds of game time to save.
    pub seconds: f64,
}

/// Saves every frame of a [`FrameCapture`] and exits (add it only with
/// one).
pub struct FrameCapturePlugin(pub FrameCapture);

/// Other readers of the same frame can join a pending capture in Last.
#[derive(SystemSet, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CaptureSet;

impl Plugin for FrameCapturePlugin {
    fn build(&self, app: &mut App) {
        let c = &self.0;
        std::fs::create_dir_all(&c.dir).expect("cannot create capture directory");
        let plan = CapturePlan::new(c.fps, c.warmup_s, c.seconds);
        // Game time advances exactly one step per rendered frame, however
        // long the frame took to render.
        app.insert_resource(TimeUpdateStrategy::ManualDuration(plan.step))
            .insert_resource(MediaClockSetting::stepped_from_now())
            .insert_resource(CaptureRun::new(plan, c.fps, c.dir.clone()))
            // Last: a screenshot asked for anywhere in the frame (the
            // console's `screenshot` and `--at` in Update, the test runs'
            // chase views in PostUpdate) is seen and shares its frame.
            .add_systems(Last, capture_frames.in_set(CaptureSet));
    }
}

/// Which frames to capture: `warmup_frames` first, then `frames` frames.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CapturePlan {
    pub step: Duration,
    pub warmup_frames: u32,
    pub frames: u32,
}

/// What to do in a given frame of a capture run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptureAction {
    Warmup,
    Capture(u32),
    Finish,
}

impl CapturePlan {
    pub fn new(fps: u32, warmup_s: f64, seconds: f64) -> Self {
        let fps_f = f64::from(fps);
        Self {
            step: Duration::from_secs_f64(1.0 / fps_f),
            warmup_frames: (warmup_s * fps_f).round().max(0.0) as u32,
            frames: (seconds * fps_f).round().max(1.0) as u32,
        }
    }

    pub fn action(&self, frame: u32) -> CaptureAction {
        if frame < self.warmup_frames {
            CaptureAction::Warmup
        } else if frame - self.warmup_frames < self.frames {
            CaptureAction::Capture(frame - self.warmup_frames)
        } else {
            CaptureAction::Finish
        }
    }

    /// The last captured frame (also saved as `still.jpg`).
    pub fn is_last(&self, n: u32) -> bool {
        n + 1 == self.frames
    }
}

/// A capture run's progress.
#[derive(Resource, Debug)]
pub struct CaptureRun {
    pub plan: CapturePlan,
    pub fps: u32,
    pub dir: PathBuf,
    /// Frames since the start (this frame's number while the systems run).
    pub frame: u32,
    /// Frames saved.
    pub captured: u32,
    frames_after_done: u32,
    /// How long the end waits for a missing frame ([`GIVE_UP`]).
    give_up: Duration,
    /// Since when it waits (real time; anew with every frame that comes).
    waiting: Option<Instant>,
}

/// Real time the end of a run waits without a frame coming back before it
/// gives up: a lost frame never comes, and the run would wait for ever
/// (two hours, 2026-12-22).
const GIVE_UP: Duration = Duration::from_secs(120);

impl CaptureRun {
    pub fn new(plan: CapturePlan, fps: u32, dir: PathBuf) -> Self {
        Self {
            plan,
            fps,
            dir,
            frame: 0,
            captured: 0,
            frames_after_done: 0,
            give_up: GIVE_UP,
            waiting: None,
        }
    }

    /// This frame's action.
    pub fn action(&self) -> CaptureAction {
        self.plan.action(self.frame)
    }

    /// Every frame asked for is saved.
    pub fn all_saved(&self) -> bool {
        self.captured >= self.plan.frames
    }

    fn frame_path(&self, n: u32) -> PathBuf {
        self.dir.join(format!("frame_{n:05}.png"))
    }

    /// Whether the end has waited too long for a frame: then the message.
    fn given_up(&mut self, now: Instant) -> Option<String> {
        let since = *self.waiting.get_or_insert(now);
        if now.duration_since(since) < self.give_up {
            return None;
        }
        let missing: Vec<u32> = (0..self.plan.frames)
            .filter(|n| !self.frame_path(*n).exists())
            .collect();
        Some(format!(
            "capture given up: {} of {} frames never came back from the GPU ({} s without one; \
             missing: {:?}{})",
            self.plan.frames - self.captured,
            self.plan.frames,
            self.give_up.as_secs(),
            &missing[..missing.len().min(10)],
            if missing.len() > 10 { " …" } else { "" },
        ))
    }
}

/// Another screenshot of the window waiting for this frame.
type OtherShot = (With<Screenshot>, Without<Capturing>);

/// A screenshot of the window put off to one of the next frames
/// ([`next_shot`]).
#[derive(Component)]
struct PutOff;

/// This frame's screenshot of the window among those asked for: Bevy takes
/// one per window and frame and drops the others (a photo's file never
/// came, or the run waited for a dropped video frame), so the rest are put
/// off, one a frame.
fn next_shot(
    commands: &mut Commands,
    asked: &Query<(Entity, &Screenshot), OtherShot>,
    put_off: &Query<Entity, With<PutOff>>,
) -> Option<Entity> {
    let mut new = asked
        .iter()
        .filter(|(_, s)| !matches!(s.0, RenderTarget::Image(_)))
        .map(|(e, _)| e);
    let first = match put_off.iter().next() {
        Some(e) => {
            commands
                .entity(e)
                .remove::<PutOff>()
                .insert(Screenshot::primary_window());
            Some(e)
        }
        None => new.next(),
    };
    for e in new {
        commands.entity(e).remove::<Screenshot>().insert(PutOff);
    }
    first
}

#[allow(clippy::too_many_arguments)] // a Bevy system
fn capture_frames(
    mut commands: Commands,
    asked: Query<(Entity, &Screenshot), OtherShot>,
    put_off: Query<Entity, With<PutOff>>,
    mut run: ResMut<CaptureRun>,
    now: Res<MediaNow>,
    label: Option<Res<VersionLabel>>,
    gate: Option<ResMut<crate::picture_gate::PictureGate>>,
    mut exit: MessageWriter<AppExit>,
) {
    let meta = ShotMeta::new(&now, label.as_deref());
    let other = next_shot(&mut commands, &asked, &put_off);
    // The warm-up goes on while its light is not there yet, or another
    // picture of the run waits for it.
    if run.action() == CaptureAction::Warmup
        && let Some(mut gate) = gate
    {
        let last = run.plan.action(run.frame + 1) != CaptureAction::Warmup;
        if gate.holds() || last && !gate.ask() {
            return;
        }
    }
    match run.action() {
        CaptureAction::Warmup => {}
        CaptureAction::Capture(n) => {
            if n == 0 {
                let file = run.dir.join("metadata.txt");
                let text = media::ffmetadata(&media::video_metadata(&meta.time, &meta.software));
                if let Err(e) = std::fs::write(&file, text) {
                    warn!("capture: {}: {e}", file.display());
                }
            }
            let path = run.frame_path(n);
            // A photo asked for this frame (`screenshot`) is this frame of
            // the video too.
            let mut shot = match other {
                Some(e) => commands.entity(e),
                None => commands.spawn(Screenshot::primary_window()),
            };
            if run.plan.is_last(n) {
                shot.observe(save_shot(run.dir.join("still.jpg"), meta.clone()));
            }
            shot.observe(save_shot(path, meta)).observe(
                |_: On<ScreenshotCaptured>, mut run: ResMut<CaptureRun>| {
                    run.captured += 1;
                    run.waiting = None;
                },
            );
        }
        CaptureAction::Finish => {
            // Wait until every requested frame was captured and written.
            if !run.all_saved() {
                if let Some(why) = run.given_up(Instant::now()) {
                    error!("{why}");
                    exit.write(AppExit::error());
                }
            } else if other.is_none() {
                run.frames_after_done += 1;
                if run.frames_after_done > 3 {
                    info!(frames = run.captured, dir = %run.dir.display(), "capture finished, exiting");
                    exit.write(AppExit::Success);
                }
            }
        }
    }
    run.frame += 1;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capture_plan_warms_up_then_captures_numbered_frames() {
        let plan = CapturePlan::new(25, 2.0, 4.0);
        assert_eq!(plan.step, Duration::from_millis(40));
        assert_eq!((plan.warmup_frames, plan.frames), (50, 100));
        assert_eq!(plan.action(0), CaptureAction::Warmup);
        assert_eq!(plan.action(49), CaptureAction::Warmup);
        assert_eq!(plan.action(50), CaptureAction::Capture(0));
        assert_eq!(plan.action(149), CaptureAction::Capture(99));
        assert_eq!(plan.action(150), CaptureAction::Finish);
        assert!(plan.is_last(99) && !plan.is_last(98));
    }

    #[test]
    fn capture_plan_always_captures_at_least_one_frame() {
        let plan = CapturePlan::new(30, 0.0, 0.0);
        assert_eq!(plan.action(0), CaptureAction::Capture(0));
        assert_eq!(plan.action(1), CaptureAction::Finish);
    }

    /// Regression (photo preview, v4.73): a `screenshot` during frame
    /// capture asked for the same window and frame – Bevy dropped one of
    /// the two (a lost video frame kept the run waiting, or the photo was
    /// lost). The capture now takes that frame from the photo's
    /// screenshot.
    #[test]
    fn a_photo_during_capture_shares_its_frame() {
        let dir = std::env::temp_dir().join(format!("ocw-capture-share-{}", std::process::id()));
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .init_resource::<MediaNow>()
            .insert_resource(CaptureRun::new(
                CapturePlan::new(25, 0.0, 1.0),
                25,
                dir.clone(),
            ))
            .add_systems(PostUpdate, capture_frames);
        let shots = |app: &mut App| {
            let w = app.world_mut();
            w.query_filtered::<Entity, With<Screenshot>>()
                .iter(w)
                .count()
        };
        let photo = app.world_mut().spawn(Screenshot::primary_window()).id();
        app.update();
        assert_eq!(shots(&mut app), 1, "the photo's screenshot is the frame");
        assert!(app.world().entity(photo).contains::<Screenshot>());
        // The next frame (the photo is being captured): its own.
        app.world_mut().entity_mut(photo).insert(Capturing);
        app.update();
        assert_eq!(shots(&mut app), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Regression (2026-12-22: a photographer run under `--capture` never
    /// ended): a chase view asked for in PostUpdate, where the capture ran
    /// too, was a second screenshot of the window in the same frame, and
    /// so were a chase view and a photo preview of one frame. Bevy drops
    /// all but one: here never two are asked for at once, and each gets
    /// its frame.
    #[test]
    fn screenshots_of_late_systems_never_share_a_frame_with_the_capture() {
        let dir = std::env::temp_dir().join(format!("ocw-capture-late-{}", std::process::id()));
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .init_resource::<MediaNow>()
            .add_plugins(FrameCapturePlugin(FrameCapture {
                dir: dir.clone(),
                fps: 25,
                warmup_s: 0.04,
                seconds: 0.4,
            }));
        #[derive(Resource, Default)]
        struct Frame(u32);
        #[derive(Component)]
        struct Photo;
        app.init_resource::<Frame>()
            // Two photos at once in the frames 0 (warm-up), 2 and 10 (the
            // last captured one).
            .add_systems(PostUpdate, |mut c: Commands, mut f: ResMut<Frame>| {
                if [0, 2, 10].contains(&f.0) {
                    c.spawn((Screenshot::primary_window(), Photo));
                    c.spawn((Screenshot::primary_window(), Photo));
                }
                f.0 += 1;
            });
        let mut photos = 0;
        for frame in 0..14 {
            app.update();
            // Bevy's part: takes the frame's screenshots.
            let w = app.world_mut();
            let taken: Vec<(Entity, bool)> = w
                .query_filtered::<(Entity, Has<Photo>), OtherShot>()
                .iter(w)
                .collect();
            assert!(taken.len() <= 1, "frame {frame}: {taken:?}");
            if (1..=10).contains(&frame) {
                assert_eq!(taken.len(), 1, "frame {frame} of the video");
            }
            for (e, photo) in taken {
                photos += u32::from(photo);
                w.entity_mut(e).insert(Capturing);
            }
        }
        assert_eq!(photos, 6, "every photo was taken");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A frame that never comes back ends the run with an error that says
    /// so, not never; one that comes late starts the wait anew.
    #[test]
    fn a_lost_frame_ends_the_run_with_an_error() {
        let dir = std::env::temp_dir().join(format!("ocw-capture-lost-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut run = CaptureRun::new(CapturePlan::new(25, 0.0, 0.12), 25, dir.clone());
        std::fs::write(run.frame_path(0), "x").unwrap();
        std::fs::write(run.frame_path(2), "x").unwrap();
        run.captured = 2;
        let t0 = Instant::now();
        assert_eq!(run.given_up(t0), None);
        assert_eq!(run.given_up(t0 + GIVE_UP / 2), None);
        let why = run.given_up(t0 + GIVE_UP).expect("too long");
        assert!(why.contains("1 of 3 frames"), "{why}");
        assert!(why.contains("missing: [1]"), "{why}");
        // In the app: the error exit.
        run.give_up = Duration::ZERO;
        run.waiting = None;
        run.frame = 3;
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .init_resource::<MediaNow>()
            .insert_resource(run)
            .add_systems(Last, capture_frames);
        app.update();
        assert!(app.should_exit().is_some_and(|e| e.is_error()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The plugin steps both clocks by the frame step: the timed parts of
    /// the apps (the studio's grid stream reads [`Time<Real>`]) advance
    /// with the capture, not with the wall clock.
    #[test]
    fn real_and_virtual_time_advance_by_the_capture_step() {
        let dir = std::env::temp_dir().join(format!("ocw-capture-step-{}", std::process::id()));
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .init_resource::<MediaNow>()
            .add_plugins(FrameCapturePlugin(FrameCapture {
                dir: dir.clone(),
                fps: 25,
                warmup_s: 10.0,
                seconds: 1.0,
            }));
        for _ in 0..11 {
            app.update();
        }
        let real = app.world().resource::<Time<Real>>().elapsed_secs_f64();
        let virt = app.world().resource::<Time<Virtual>>().elapsed_secs_f64();
        // The first update starts the clocks; ten steps of 40 ms after it.
        assert!((real - 0.4).abs() < 1e-6, "real {real}");
        assert!((virt - 0.4).abs() < 1e-6, "virtual {virt}");
        assert_eq!(app.world().resource::<CaptureRun>().frame, 11);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
