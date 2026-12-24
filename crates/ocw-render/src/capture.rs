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
//! [`CaptureRun`] (it reads `frame`, `plan` and `fps`, before
//! [`CaptureSet`]).

use std::path::PathBuf;
use std::time::Duration;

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

/// The capture system's set (the desktop's sound runs before it).
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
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
            // After Update: a screenshot asked for there (the console's
            // `screenshot`, `--at`) is seen and shares its frame.
            .add_systems(PostUpdate, capture_frames.in_set(CaptureSet));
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
}

impl CaptureRun {
    pub fn new(plan: CapturePlan, fps: u32, dir: PathBuf) -> Self {
        Self {
            plan,
            fps,
            dir,
            frame: 0,
            captured: 0,
            frames_after_done: 0,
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
}

/// Another screenshot of the window waiting for this frame.
type OtherShot = (With<Screenshot>, Without<Capturing>);

fn capture_frames(
    mut commands: Commands,
    others: Query<(Entity, &Screenshot), OtherShot>,
    mut run: ResMut<CaptureRun>,
    now: Res<MediaNow>,
    label: Option<Res<VersionLabel>>,
    gate: Option<ResMut<crate::picture_gate::PictureGate>>,
    mut exit: MessageWriter<AppExit>,
) {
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
    let meta = ShotMeta::new(&now, label.as_deref());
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
            let path = run.dir.join(format!("frame_{n:05}.png"));
            // Bevy takes one screenshot per window and frame and drops the
            // others: a photo asked for this frame (`screenshot`) is this
            // frame of the video too (the run waited for a dropped one).
            let other = others
                .iter()
                .find(|(_, s)| !matches!(s.0, bevy::camera::RenderTarget::Image(_)))
                .map(|(e, _)| e);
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
                },
            );
        }
        CaptureAction::Finish => {
            // Wait until every requested frame was captured and written.
            if run.all_saved() {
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
