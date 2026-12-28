//! Cooperative, local diagnostics for the two native apps (spec 11.4).
//!
//! A launch flag arms the process. The recorder can subsequently attach and
//! detach without opening a listening port or pausing a frame or server tick.
//! Only the worker touches files, samples the OS or encodes pictures.

mod log;
mod worker;

pub use log::LogLayer;

use std::io;
use std::path::Path;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{SyncSender, sync_channel};
use std::thread;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use serde_json::Value;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Desktop,
    Server,
}

impl Role {
    fn name(self) -> &'static str {
        match self {
            Self::Desktop => "desktop",
            Self::Server => "server",
        }
    }
}

/// The wall clock, as the recorder's `clock_us`.
fn clock_us() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_micros() as u64
}

struct State {
    start: Instant,
    /// The wall clock at arming: what names this process, no time base.
    started_us: u64,
    tx: SyncSender<Entry>,
    generation: AtomicU64,
    frame_ms: AtomicU32,
    video_fps: AtomicU32,
    video_size: AtomicU32,
    dropped: AtomicU64,
    stop: AtomicBool,
}

static STATE: OnceLock<State> = OnceLock::new();

type Encode = Box<dyn FnOnce() -> Result<Vec<u8>, String> + Send>;

enum Payload {
    Log(String),
    Event(&'static str, Value),
    Image {
        frame: u32,
        source: &'static str,
        encode: Encode,
    },
}

struct Entry {
    generation: u64,
    elapsed_us: u64,
    payload: Payload,
}

impl State {
    fn new(tx: SyncSender<Entry>, started_us: u64) -> Self {
        Self {
            start: Instant::now(),
            started_us,
            tx,
            generation: AtomicU64::new(0),
            frame_ms: AtomicU32::new(0),
            video_fps: AtomicU32::new(0),
            video_size: AtomicU32::new(0),
            dropped: AtomicU64::new(0),
            stop: AtomicBool::new(false),
        }
    }

    fn elapsed_us(&self) -> u64 {
        self.start.elapsed().as_micros() as u64
    }

    fn send(&self, generation: u64, elapsed_us: u64, payload: Payload) {
        let event = Entry {
            generation,
            elapsed_us,
            payload,
        };
        if self.tx.try_send(event).is_err() {
            self.dropped.fetch_add(1, Ordering::Relaxed);
        }
    }
}

/// Keep this on the launcher's stack so a normal exit closes the stream.
pub struct Guard(Option<thread::JoinHandle<()>>);

impl Drop for Guard {
    fn drop(&mut self) {
        if let Some(state) = STATE.get() {
            state.stop.store(true, Ordering::Release);
            if let Some(worker) = self.0.take() {
                let _ = worker.join();
            }
        }
    }
}

/// Arm a single native app. The recorder only needs access to this private
/// directory. A failure here must never prevent an ordinary ride.
pub fn arm(dir: Option<&Path>, role: Role) -> Option<Guard> {
    let dir = dir?;
    let result = start(dir, role);
    match result {
        Ok(guard) => Some(guard),
        Err(error) => {
            eprintln!("OCW diagnostics unavailable: {error}");
            None
        }
    }
}

fn start(dir: &Path, role: Role) -> io::Result<Guard> {
    let (tx, rx) = sync_channel(512);
    let state = State::new(tx, clock_us());
    let endpoint = worker::Endpoint::new(dir, role, &state)?;
    STATE
        .set(state)
        .map_err(|_| io::Error::other("already armed"))?;
    thread::Builder::new()
        .name("ocw-diagnostics".into())
        .spawn(move || endpoint.run(STATE.get().unwrap(), rx))
        .map(|thread| Guard(Some(thread)))
}

/// A snapshot of one attachment. Work completed after detach must never
/// enter the next recording, even when two captures follow each other.
#[derive(Clone, Copy)]
pub struct Recording {
    state: &'static State,
    generation: u64,
}

pub fn attached() -> Option<Recording> {
    let state = STATE.get()?;
    let generation = state.generation.load(Ordering::Acquire);
    (generation != 0).then_some(Recording { state, generation })
}

impl Recording {
    pub fn generation(self) -> u64 {
        self.generation
    }

    pub fn event(self, kind: &'static str, data: Value) {
        self.state.send(
            self.generation,
            self.state.elapsed_us(),
            Payload::Event(kind, data),
        );
    }

    /// Full-size stills only. Video has its own cadence and size bound.
    pub fn frame_ms(self) -> u32 {
        self.state.frame_ms.load(Ordering::Relaxed)
    }

    /// Target frames per second and maximum long edge in pixels.
    pub fn video(self) -> Option<(u32, u32)> {
        let fps = self.state.video_fps.load(Ordering::Relaxed);
        (fps > 0).then(|| (fps, self.state.video_size.load(Ordering::Relaxed)))
    }

    /// Timestamp at render request, not after GPU readback or JPEG encoding.
    pub fn picture(self, frame: u32, source: &'static str) -> Picture {
        Picture {
            recording: self,
            frame,
            source,
            elapsed_us: self.state.elapsed_us(),
        }
    }
}

pub struct Picture {
    recording: Recording,
    frame: u32,
    source: &'static str,
    elapsed_us: u64,
}

impl Picture {
    pub fn submit(&self, encode: impl FnOnce() -> Result<Vec<u8>, String> + Send + 'static) {
        let r = self.recording;
        if r.state.generation.load(Ordering::Acquire) == r.generation {
            r.state.send(
                r.generation,
                self.elapsed_us,
                Payload::Image {
                    frame: self.frame,
                    source: self.source,
                    encode: Box::new(encode),
                },
            );
        }
    }
}
