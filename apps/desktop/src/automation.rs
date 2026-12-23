//! Automated runs (CI smoke test, agent driver) on a virtual display:
//! - `--screenshot`: ride for a while, save a screenshot, exit.
//! - `--capture`: save every frame with a fixed game-time step per frame, exit.
//!
//! Every picture carries its time and the build (spec §11.4): screenshots
//! as JPEG with EXIF (PNG with text chunks for a `.png` path), the capture
//! frames as lossless PNG with text chunks (they are the input of the
//! video). The frame capture itself is shared with OCW Studio
//! ([`ocw_render::capture`]: the frames, `metadata.txt`, `still.jpg`, the
//! stepped clocks); the desktop adds `audio.wav`, the game sound rendered
//! exactly one frame's worth per frame ([`crate::audio::record`]).

use bevy::prelude::*;
use ocw_render::capture::{
    CaptureAction, CaptureRun, CaptureSet, FrameCapture, FrameCapturePlugin,
};

use crate::Args;
use crate::audio::GameAudio;
use crate::audio::record::{AudioCapture, samples_for_frame};

pub struct AutomationPlugin;

impl Plugin for AutomationPlugin {
    fn build(&self, app: &mut App) {
        let args = app.world().resource::<Args>().clone();
        if let Some(path) = args.screenshot.clone() {
            app.insert_resource(ocw_render::autoshot::AutoScreenshot {
                path,
                delay_s: args.screenshot_delay,
                hdr: args.screenshot_hdr,
            })
            .add_plugins(ocw_render::autoshot::AutoScreenshotPlugin);
        }
        if let Some(dir) = args.capture {
            app.add_plugins(FrameCapturePlugin(FrameCapture {
                dir,
                fps: args.capture_fps,
                warmup_s: args.capture_warmup,
                seconds: args.capture_seconds,
            }))
            .init_resource::<CaptureSound>()
            .add_systems(PostUpdate, capture_sound.before(CaptureSet));
        }
    }
}

/// The game sound of a capture run, rendered one frame's worth per frame.
#[derive(Resource, Default)]
struct CaptureSound {
    audio: Option<AudioCapture>,
    tried: bool,
}

/// Renders this frame's sound (before the frame is saved) and, once every
/// frame is saved, writes `audio.wav`.
fn capture_sound(
    run: Res<CaptureRun>,
    mut sound: ResMut<CaptureSound>,
    game_audio: Option<Res<GameAudio>>,
) {
    let action = run.action();
    if !sound.tried
        && let Some(a) = game_audio
    {
        sound.tried = true;
        match AudioCapture::exact(a.recording_source().0, run.dir.join("audio.wav")) {
            Ok(c) => sound.audio = Some(c),
            Err(e) => warn!("capture: no sound ({e})"),
        }
    }
    if action != CaptureAction::Finish {
        if let Some(audio) = &sound.audio {
            let n = samples_for_frame(u64::from(run.frame), audio.rate, run.fps);
            audio.render_frame(n, matches!(action, CaptureAction::Capture(_)));
        }
    } else if run.all_saved()
        && let Some(audio) = sound.audio.take()
    {
        match audio.stop().wait() {
            Ok(n) => info!(samples = n, "capture sound saved"),
            Err(e) => warn!("capture sound failed: {e}"),
        }
    }
}
