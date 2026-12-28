//! File rendezvous for scripts/ocw_profile.py. Only accept a fresh lease
//! addressed to this process incarnation and a recorder-created session in
//! the explicitly selected private root. No commands or caller-chosen paths.

use std::collections::VecDeque;
use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant, SystemTime};

use serde::Deserialize;
use serde_json::{Value, json};
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};

use super::{Entry, Payload, Role, State};

const POLL: Duration = Duration::from_millis(200);
const LEASE: Duration = Duration::from_secs(5);
const SAMPLE: Duration = Duration::from_secs(1);
const PRELUDE: usize = 200;
const MAX_VIDEO_FPS: u32 = 30;

#[derive(Deserialize)]
struct Request {
    started_us: u64,
    session: String,
    frame_ms: u32,
    #[serde(default)]
    video_fps: u32,
    #[serde(default)]
    video_size: u32,
    logs: bool,
    limit_mib: u32,
}

impl Request {
    fn valid(&self, started_us: u64) -> bool {
        self.started_us == started_us
            && self.session.len() == 24
            && self.session.bytes().all(|c| c.is_ascii_hexdigit())
            && (self.frame_ms == 0 || (250..=60_000).contains(&self.frame_ms))
            && (self.video_fps == 0
                || (self.frame_ms == 0
                    && self.video_fps <= MAX_VIDEO_FPS
                    && (256..=1920).contains(&self.video_size)))
            && (1..=16_384).contains(&self.limit_mib)
    }
}

pub(super) struct Endpoint {
    root: PathBuf,
    role: Role,
    descriptor: PathBuf,
    heartbeat: File,
    request: PathBuf,
}

fn private_dir(dir: &Path) -> io::Result<()> {
    let meta = dir.symlink_metadata()?;
    if !meta.is_dir() {
        return Err(io::Error::other("expected a directory, not a link"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o077 != 0 {
            return Err(io::Error::other("choose a private directory (mode 0700)"));
        }
    }
    Ok(())
}

fn create_dir(dir: &Path, recursive: bool) -> io::Result<()> {
    let mut builder = DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.recursive(recursive).create(dir)?;
    private_dir(dir)
}

fn create(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.write(true).create_new(true).open(path)
}

impl Endpoint {
    pub(super) fn new(dir: &Path, role: Role, state: &State) -> io::Result<Self> {
        create_dir(dir, true)?;
        let root = dir.canonicalize()?;
        let pid = std::process::id();
        let base = format!("{}-{pid}-{}", role.name(), state.started_us);
        let descriptor = root.join(format!("{base}.json"));
        let request = root.join(format!("{base}.attach"));
        let mut heartbeat = create(&descriptor)?;
        let info = json!({
            "schema": 1, "role": role.name(), "pid": pid,
            "started_us": state.started_us, "version": env!("CARGO_PKG_VERSION"),
            "max_video_fps": if role == Role::Desktop { MAX_VIDEO_FPS } else { 0 },
        });
        writeln!(heartbeat, "{info}")?;
        Ok(Self {
            root,
            role,
            descriptor,
            heartbeat,
            request,
        })
    }

    fn lease(&self, started_us: u64) -> Option<Request> {
        let meta = self.request.symlink_metadata().ok()?;
        if !meta.is_file()
            || meta.len() > 1024
            || meta
                .modified()
                .ok()?
                .elapsed()
                .unwrap_or_else(|e| e.duration())
                >= LEASE
        {
            return None;
        }
        let file = File::open(&self.request).ok()?.take(1024);
        let request: Request = serde_json::from_reader(file).ok()?;
        request.valid(started_us).then_some(request)
    }

    pub(super) fn run(self, state: &State, rx: Receiver<Entry>) {
        let mut history = VecDeque::with_capacity(PRELUDE);
        let mut active: Option<Session> = None;
        let mut generation = 0;
        let mut previous = String::new();
        let mut poll = Instant::now();
        let mut beat = poll;
        loop {
            let now = Instant::now();
            let stop = state.stop.load(Ordering::Acquire);
            if now >= poll || stop {
                poll = now + POLL;
                if now >= beat {
                    let _ = self.heartbeat.set_modified(SystemTime::now());
                    beat = now + SAMPLE;
                }
                let request = self.lease(state.started_us);
                let name = request.as_ref().map_or("", |r| r.session.as_str());
                if stop || name != previous {
                    state.generation.store(0, Ordering::Release);
                    state.frame_ms.store(0, Ordering::Relaxed);
                    state.video_fps.store(0, Ordering::Relaxed);
                    if let Some(mut session) = active.take() {
                        // Bounded even if other threads continue logging.
                        for event in rx.try_iter().take(512) {
                            if session.accept(event, &mut history).is_err() {
                                break;
                            }
                        }
                        let reason = if stop {
                            "exit"
                        } else if request.is_none() && self.request.exists() {
                            "expired"
                        } else {
                            "detached"
                        };
                        session.finish(reason);
                    }
                    if stop {
                        break;
                    }
                    previous = name.to_owned();
                    if let Some(r) = request {
                        generation += 1;
                        match Session::open(&self, r, state, generation, &history) {
                            Ok(session) => active = Some(session),
                            Err(e) => eprintln!("OCW diagnostics attach failed: {e}"),
                        }
                    }
                }
            }
            let event = rx
                .recv_timeout(poll.saturating_duration_since(Instant::now()))
                .ok();
            if let Some(session) = active.as_mut() {
                let result = event
                    .map_or(Ok(()), |e| session.accept(e, &mut history))
                    .and_then(|_| session.sample());
                if let Err(e) = result {
                    eprintln!("OCW diagnostics stopped: {e}");
                    state.generation.store(0, Ordering::Release);
                    session.finish("error");
                    active = None;
                } else if session.bytes >= session.limit {
                    state.generation.store(0, Ordering::Release);
                    session.finish("limit");
                    active = None;
                }
            } else if let Some(e) = event {
                remember(e, &mut history);
            }
        }
    }
}

impl Drop for Endpoint {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.descriptor);
    }
}

fn remember(e: Entry, history: &mut VecDeque<Entry>) {
    if matches!(e.payload, Payload::Log(_)) {
        if history.len() == PRELUDE {
            history.pop_front();
        }
        history.push_back(e);
    }
}

struct Session<'a> {
    state: &'a State,
    /// UTC in microseconds at the process's monotonic zero, taken when the
    /// recorder attached: the monotonic clock does not count the time a
    /// computer slept and does not follow a corrected system clock, so the
    /// time of arming would put the events beside the recorder's own.
    epoch_us: u64,
    generation: u64,
    dir: PathBuf,
    events: File,
    logs: Option<File>,
    bytes: u64,
    limit: u64,
    system: System,
    next_sample: Instant,
    primed: bool,
    dropped: u64,
    last_progress_us: Option<u64>,
}

impl<'a> Session<'a> {
    fn open(
        endpoint: &Endpoint,
        request: Request,
        state: &'a State,
        generation: u64,
        history: &VecDeque<Entry>,
    ) -> io::Result<Self> {
        let session = endpoint.root.join(&request.session);
        private_dir(&session)?;
        let dir = session.join(endpoint.role.name());
        create_dir(&dir, false)?;
        let desktop = endpoint.role == Role::Desktop;
        let frames = desktop && (request.frame_ms != 0 || request.video_fps != 0);
        if frames {
            create_dir(&dir.join("frames"), false)?;
        }
        let mut s = Self {
            state,
            epoch_us: super::clock_us().saturating_sub(state.elapsed_us()),
            generation,
            events: create(&dir.join("events.jsonl"))?,
            logs: request
                .logs
                .then(|| create(&dir.join("app.log")))
                .transpose()?,
            dir,
            bytes: 0,
            limit: u64::from(request.limit_mib) << 20,
            system: System::new(),
            next_sample: Instant::now(),
            primed: false,
            dropped: state.dropped.load(Ordering::Relaxed),
            last_progress_us: None,
        };
        s.write(
            state.elapsed_us(),
            "start",
            json!({
                "schema": 1, "role": endpoint.role.name(), "pid": std::process::id(),
                "started_us": state.started_us, "os": std::env::consts::OS,
                "arch": std::env::consts::ARCH, "version": env!("CARGO_PKG_VERSION"),
                "debug_assertions": cfg!(debug_assertions),
            }),
        )?;
        if request.logs {
            for e in history {
                if let Payload::Log(line) = &e.payload {
                    s.log(e.elapsed_us, line)?;
                }
            }
        }
        state
            .frame_ms
            .store(if frames { request.frame_ms } else { 0 }, Ordering::Relaxed);
        state
            .video_size
            .store(request.video_size, Ordering::Relaxed);
        state.video_fps.store(
            if desktop { request.video_fps } else { 0 },
            Ordering::Relaxed,
        );
        state.generation.store(generation, Ordering::Release);
        Ok(s)
    }

    fn write(&mut self, elapsed_us: u64, kind: &str, data: Value) -> io::Result<()> {
        let mut line = serde_json::to_vec(&json!({
            "at_us": self.epoch_us + elapsed_us, "uptime_us": elapsed_us,
            "kind": kind, "data": data
        }))?;
        line.push(b'\n');
        self.events.write_all(&line)?;
        self.bytes += line.len() as u64;
        Ok(())
    }

    fn log(&mut self, elapsed_us: u64, message: &str) -> io::Result<()> {
        if let Some(log) = self.logs.as_mut() {
            let at = self.epoch_us + elapsed_us;
            let line = format!("{at} {message}\n");
            log.write_all(line.as_bytes())?;
            self.bytes += line.len() as u64;
        }
        Ok(())
    }

    fn accept(&mut self, e: Entry, history: &mut VecDeque<Entry>) -> io::Result<()> {
        if self.bytes >= self.limit {
            return Ok(());
        }
        if let Payload::Log(line) = &e.payload {
            if self.generation == e.generation || e.generation == 0 {
                self.log(e.elapsed_us, line)?;
            }
            remember(e, history);
            return Ok(());
        }
        if self.generation != e.generation {
            return Ok(());
        }
        match e.payload {
            Payload::Event(kind, data) => {
                if matches!(kind, "frame" | "tick") {
                    self.last_progress_us = Some(e.elapsed_us);
                }
                self.write(e.elapsed_us, kind, data)
            }
            Payload::Image {
                frame,
                source,
                encode,
            } => {
                let started = Instant::now();
                match encode() {
                    Ok(bytes) => {
                        let name = format!("frames/{}-{frame}.jpg", e.elapsed_us);
                        if self.bytes + bytes.len() as u64 > self.limit {
                            self.bytes = self.limit;
                            return Ok(());
                        }
                        create(&self.dir.join(&name))?.write_all(&bytes)?;
                        self.bytes += bytes.len() as u64;
                        self.write(
                            e.elapsed_us,
                            "image",
                            json!({
                                "file": name, "frame": frame, "source": source, "bytes": bytes.len(),
                                "encode_write_us": started.elapsed().as_micros(),
                                "latency_us": self.state.elapsed_us().saturating_sub(e.elapsed_us),
                            }),
                        )
                    }
                    Err(message) => {
                        self.write(e.elapsed_us, "image_error", json!({"message":message}))
                    }
                }
            }
            Payload::Log(_) => unreachable!(),
        }
    }

    fn sample(&mut self) -> io::Result<()> {
        let now = Instant::now();
        if now < self.next_sample {
            return Ok(());
        }
        self.next_sample = now + SAMPLE;
        let pid = Pid::from_u32(std::process::id());
        self.system.refresh_processes_specifics(
            ProcessesToUpdate::Some(&[pid]),
            true,
            ProcessRefreshKind::nothing()
                .without_tasks()
                .with_memory()
                .with_cpu()
                .with_disk_usage(),
        );
        let p = self.system.process(pid);
        // A stalled frame cannot report its own duration until it ends.
        // This worker keeps showing the time since the last frame or tick.
        let at = self.state.elapsed_us();
        let sample = json!({
            "cpu_pct": p.filter(|_| self.primed).map(|p| p.cpu_usage()),
            "rss_bytes": p.map(|p| p.memory()),
            "virtual_bytes": p.map(|p| p.virtual_memory()),
            "read_bytes": p.map(|p| p.disk_usage().total_read_bytes),
            "written_bytes": p.map(|p| p.disk_usage().total_written_bytes),
            "progress_age_ms": self.last_progress_us.map(|t| at.saturating_sub(t) / 1000),
            "dropped": self.drops(),
        });
        self.primed = p.is_some();
        self.write(at, "process", sample)
    }

    fn drops(&self) -> u64 {
        self.state
            .dropped
            .load(Ordering::Relaxed)
            .saturating_sub(self.dropped)
    }

    fn finish(&mut self, reason: &str) {
        let _ = self.write(
            self.state.elapsed_us(),
            "end",
            json!({"reason": reason, "dropped": self.drops(), "bytes": self.bytes}),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The computer slept for an hour (or its clock was set) between the
    /// app's start and the recording: the recorder's timeline starts at the
    /// wall clock of the attachment, and so must every event and log line.
    #[test]
    fn a_recording_after_a_sleep_is_on_the_recorders_clock() {
        let hour = 3_600_000_000;
        let dir = std::env::temp_dir().join(format!("ocw-diag-sleep-{}", std::process::id()));
        let (tx, rx) = std::sync::mpsc::sync_channel(512);
        // Armed an hour ago by the wall clock, just now by the monotonic one.
        let state = State::new(tx, super::super::clock_us() - hour);
        let endpoint = Endpoint::new(&dir, Role::Desktop, &state).expect("an endpoint");
        let name = "a".repeat(24);
        let session = dir.canonicalize().expect("the root").join(&name);
        create_dir(&session, false).expect("the recorder's folder");
        let request = endpoint.request.clone();
        let until = |done: &dyn Fn() -> bool| {
            let start = Instant::now();
            while !done() {
                assert!(start.elapsed() < Duration::from_secs(20), "no answer");
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        state.send(0, state.elapsed_us(), Payload::Log("before".into()));
        let attached = super::super::clock_us();
        std::thread::scope(|threads| {
            threads.spawn(|| endpoint.run(&state, rx));
            let lease = json!({
                "started_us": state.started_us, "session": name, "frame_ms": 0,
                "logs": true, "limit_mib": 1,
            });
            // (Whole at once: a half-written lease would be no lease.)
            let part = dir.join("lease");
            fs::write(&part, lease.to_string()).expect("a lease");
            fs::rename(&part, &request).expect("the lease in place");
            until(&|| state.generation.load(Ordering::Acquire) != 0);
            let generation = state.generation.load(Ordering::Acquire);
            state.send(
                generation,
                state.elapsed_us(),
                Payload::Event("frame", json!({"dt_ms": 17})),
            );
            let events = session.join("desktop/events.jsonl");
            until(&|| fs::read_to_string(&events).is_ok_and(|t| t.contains("\"frame\"")));
            state.stop.store(true, Ordering::Release);
        });
        let done = super::super::clock_us();
        let near = attached - 5_000_000..=done + 5_000_000;
        let events = fs::read_to_string(session.join("desktop/events.jsonl")).expect("events");
        let mut kinds = Vec::new();
        for line in events.lines() {
            let e: Value = serde_json::from_str(line).expect("an event");
            let at = e["at_us"].as_u64().expect("a time");
            assert!(
                near.contains(&at),
                "{} us off: {line}",
                at.abs_diff(attached)
            );
            kinds.push(e["kind"].as_str().expect("a kind").to_owned());
        }
        assert!(kinds.iter().any(|k| k == "frame"), "{kinds:?}");
        assert_eq!(kinds.last().map(String::as_str), Some("end"));
        let log = fs::read_to_string(session.join("desktop/app.log")).expect("the log");
        let (at, text) = log.trim_end().split_once(' ').expect("a log line");
        assert_eq!(text, "before");
        assert!(near.contains(&at.parse().expect("a time")), "{log}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_a_bounded_request_for_this_process_is_valid() {
        let mut r = Request {
            started_us: 2,
            session: "a".repeat(24),
            frame_ms: 500,
            video_fps: 0,
            video_size: 0,
            logs: false,
            limit_mib: 8,
        };
        assert!(r.valid(2));
        assert!(!r.valid(1));
        r.video_fps = 15;
        r.video_size = 1280;
        assert!(!r.valid(2)); // simultaneous stills and video
        r.frame_ms = 0;
        assert!(r.valid(2));
        r.video_size = 1921;
        assert!(!r.valid(2));
        r.video_size = 255;
        assert!(!r.valid(2));
        r.video_size = 640;
        r.video_fps = 31;
        assert!(!r.valid(2));
        r.video_fps = 0;
        r.frame_ms = 1;
        assert!(!r.valid(2));
        r.frame_ms = 0;
        assert!(r.valid(2));
        r.limit_mib = 0;
        assert!(!r.valid(2));
        r.limit_mib = 1;
        r.session = "../".repeat(8);
        assert!(!r.valid(2));
    }
}
