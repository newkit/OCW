//! OCW patch (spec 11.4.2 *GPU pass times*): the GPU's time per pass, frame
//! by frame, for the app's frame-time recorder. Bevy's own diagnostics keep
//! only the last frame that came back and cannot say which frame it was;
//! here every frame's times are kept until the app takes them, with the
//! number the app gave the frame when it was extracted.
//!
//! Filled only while a [`DiagnosticsRecorder`](super::DiagnosticsRecorder)
//! exists (the `RenderDiagnosticsPlugin`) on a device with timestamp
//! queries.

use alloc::{collections::VecDeque, string::String, vec::Vec};
use core::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::Mutex;

/// Frames kept until [`take`] (an app that never takes them loses the
/// oldest).
const KEEP: usize = 256;

/// The GPU's times of one frame.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GpuFrame {
    /// The app's number of the frame ([`set_app_frame`]).
    pub app_frame: u64,
    /// Every span with a time (ms) by its path (`main_opaque_pass_3d`,
    /// `per_view_shadow_pass/shadow_directional_light_0_cascade_1`); a path
    /// can stand more than once (several cameras), and a span around others
    /// has a time of its own.
    pub passes: Vec<(String, f32)>,
    /// Spans the platform could not time.
    pub untimed: Vec<String>,
    /// From the first span's begin to the last one's end (ms).
    pub total_ms: f32,
}

static APP_FRAME: AtomicU64 = AtomicU64::new(0);
static FRAMES: Mutex<VecDeque<GpuFrame>> = Mutex::new(VecDeque::new());

/// The number of the frame being extracted (call it in the `ExtractSchedule`,
/// between the main world's frame and its rendering).
pub fn set_app_frame(n: u64) {
    APP_FRAME.store(n, Relaxed);
}

pub(crate) fn app_frame() -> u64 {
    APP_FRAME.load(Relaxed)
}

pub(crate) fn push(frame: GpuFrame) {
    let mut f = FRAMES.lock().unwrap_or_else(|e| e.into_inner());
    if f.len() == KEEP {
        f.pop_front();
    }
    f.push_back(frame);
}

/// The frames that came back since the last call, a few frames late.
pub fn take() -> Vec<GpuFrame> {
    let mut f = FRAMES.lock().unwrap_or_else(|e| e.into_inner());
    f.drain(..).collect()
}
