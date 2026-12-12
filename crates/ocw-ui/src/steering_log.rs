//! The steering debug log in both apps (spec 5.2.1 *Steering debug
//! log*; the line format in [`ocw_client::steering_log`]).
//!
//! On by the setting `debug.steering_log` (saved), for this session by
//! the console's `steering.log on|off` (and `ocw-desktop --steering-log`,
//! which overrides the setting until the next `set` of it); `steering.log
//! status` says where it writes. While on, the desktop appends a line per
//! frame (at most 50 a second) and the client's events to
//! `<data dir>/ocw/logs/steering-YYYYMMDD-HHMMSS.jsonl` on a background
//! thread (`OCW_DATA_DIR` moves it to `$OCW_DATA_DIR/logs`); the browser
//! keeps the last [`MEMORY_LINES`] lines in memory (no files there).
//!
//! The lines are written in `Last`, after the apps' input and
//! `send_steer`, so a line has the intent of its own frame.

#[cfg(not(target_arch = "wasm32"))]
use std::path::PathBuf;

use bevy::prelude::*;
use clap::{Arg, Command};
use ocw_client::steering_log::{self as fmt, RateMeter, SETTING, TICK_HZ};
use ocw_render::console::{ConsoleAppExt, ConsoleCommand, Permission};

/// Lines the browser keeps.
pub const MEMORY_LINES: usize = 5000;

pub struct SteeringLogPlugin;

impl Plugin for SteeringLogPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<SteeringLog>()
            .add_systems(Last, write_frame);
        register_command(app);
    }
}

enum Sink {
    #[cfg(not(target_arch = "wasm32"))]
    File(ocw_client::steering_log::writer::FileLog),
    #[allow(dead_code)] // the browser's; native only in tests
    Memory(std::collections::VecDeque<String>),
}

/// The log's state.
#[derive(Resource)]
pub struct SteeringLog {
    /// This session's switch (console, `--steering-log`); `None`: the
    /// setting decides.
    pub session: Option<bool>,
    /// The folder for the files (`None`: `<data dir>/ocw/logs`).
    #[cfg(not(target_arch = "wasm32"))]
    pub dir: Option<PathBuf>,
    /// The setting's value last seen (a `set` of it ends the session's
    /// switch).
    setting_seen: Option<bool>,
    sink: Option<Sink>,
    rate: RateMeter,
    last_line_s: Option<f64>,
    lines: u64,
    error: Option<String>,
    buf: String,
}

impl Default for SteeringLog {
    fn default() -> Self {
        Self {
            session: None,
            #[cfg(not(target_arch = "wasm32"))]
            dir: None,
            setting_seen: None,
            sink: None,
            rate: RateMeter::default(),
            last_line_s: None,
            lines: 0,
            error: None,
            buf: String::with_capacity(768),
        }
    }
}

impl SteeringLog {
    /// Writes on (an open file or memory).
    pub fn writing(&self) -> bool {
        self.sink.is_some()
    }

    /// The file written now (the desktop).
    #[cfg(not(target_arch = "wasm32"))]
    pub fn path(&self) -> Option<PathBuf> {
        match &self.sink {
            Some(Sink::File(f)) => Some(f.path()),
            _ => None,
        }
    }

    /// The lines kept in memory (the browser; empty on the desktop).
    pub fn memory(&self) -> Vec<String> {
        match &self.sink {
            Some(Sink::Memory(m)) => m.iter().cloned().collect(),
            _ => Vec::new(),
        }
    }

    pub fn lines(&self) -> u64 {
        self.lines
    }

    /// One line (without its newline); `make` fills a buffer.
    fn put(&mut self, make: impl FnOnce(&mut String)) {
        let Some(sink) = &mut self.sink else {
            return;
        };
        self.lines += 1;
        match sink {
            #[cfg(not(target_arch = "wasm32"))]
            Sink::File(f) => {
                let mut b = f.buffer();
                make(&mut b);
                f.send(b);
            }
            Sink::Memory(m) => {
                self.buf.clear();
                make(&mut self.buf);
                if m.len() >= MEMORY_LINES {
                    m.pop_front();
                }
                m.push_back(self.buf.clone());
            }
        }
    }

    fn close(&mut self) {
        // Dropping the file log writes what is queued and flushes.
        self.sink = None;
        self.last_line_s = None;
        self.rate = RateMeter::default();
    }
}

/// The folder of the log files: `$OCW_DATA_DIR/logs`, else
/// `<data dir>/ocw/logs`.
#[cfg(not(target_arch = "wasm32"))]
pub fn default_dir() -> Option<PathBuf> {
    let base = match std::env::var_os(ocw_worldstore::home::ENV_DATA) {
        Some(d) => PathBuf::from(d),
        None => dirs::data_dir()?.join("ocw"),
    };
    Some(base.join("logs"))
}

fn app_name(world: &World) -> String {
    let platform = match world.get_resource::<crate::UiPlatform>().map(|p| p.0) {
        Some(crate::Platform::Browser) => "ocw-web",
        _ => "ocw-desktop",
    };
    format!("{platform} {}", env!("CARGO_PKG_VERSION"))
}

/// Whether the log should be on now: the session's switch, else the
/// setting (a change of the setting ends the session's switch).
fn wanted(world: &mut World) -> bool {
    let setting = crate::settings::setting_on(world, SETTING);
    let mut log = world.resource_mut::<SteeringLog>();
    if log.setting_seen.is_some_and(|s| s != setting) {
        log.session = None;
    }
    log.setting_seen = Some(setting);
    log.session.unwrap_or(setting)
}

/// Opens or closes the sink as wanted; the header goes first. Needs a
/// ride (the header's facts).
fn sync(world: &mut World) {
    let want = wanted(world);
    let open = world.resource::<SteeringLog>().writing();
    if !want {
        if open {
            world.resource_mut::<SteeringLog>().close();
        }
        if let Some(mut c) = crate::client_mut(world)
            && c.steer_log_on()
        {
            c.set_steer_log(false);
        }
        return;
    }
    let now = crate::now(world);
    let app = app_name(world);
    let Some(mut c) = crate::client_mut(world) else {
        return;
    };
    // A new ride's client (a world switch) starts with the tap off: on
    // again, and its header into the file.
    let fresh = !c.steer_log_on();
    if fresh {
        c.set_steer_log(true);
    }
    let header = fmt::header_line(&c.steer_log_header(&app, now, fmt::wall_ms()));
    if open {
        if fresh {
            world
                .resource_mut::<SteeringLog>()
                .put(|b| b.push_str(&header));
        }
        return;
    }
    let sink = open_sink(world, header.clone());
    let mut log = world.resource_mut::<SteeringLog>();
    match sink {
        Ok(s) => {
            log.error = None;
            log.sink = Some(s);
            log.lines = 0;
            if matches!(log.sink, Some(Sink::Memory(_))) {
                log.put(|b| b.push_str(&header));
            }
        }
        Err(e) => {
            warn!("steering log: {e}");
            log.error = Some(e);
            log.session = Some(false);
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn open_sink(world: &World, header: String) -> Result<Sink, String> {
    let dir = world
        .resource::<SteeringLog>()
        .dir
        .clone()
        .or_else(default_dir)
        .ok_or("no data folder")?;
    let f = ocw_client::steering_log::writer::FileLog::open(
        ocw_client::steering_log::writer::Rotation::new(&dir),
        header,
    )
    .map_err(|e| format!("cannot write to {}: {e}", dir.display()))?;
    info!("steering log: writing {}", f.path().display());
    Ok(Sink::File(f))
}

#[cfg(target_arch = "wasm32")]
fn open_sink(_: &World, _header: String) -> Result<Sink, String> {
    Ok(Sink::Memory(Default::default()))
}

/// Once a frame (in `Last`): the client's events and, at most
/// [`TICK_HZ`] a second, the frame's line.
fn write_frame(world: &mut World) {
    if world.get_resource::<SteeringLog>().is_none() {
        return;
    }
    sync(world);
    if !world.resource::<SteeringLog>().writing() {
        return;
    }
    let now = crate::now(world);
    let due = world
        .resource::<SteeringLog>()
        .last_line_s
        .is_none_or(|l| now - l >= 0.95 / TICK_HZ);
    if !due {
        return;
    }
    world.resource_scope(|world, mut log: Mut<SteeringLog>| {
        let Some(mut c) = crate::client_mut(world) else {
            return;
        };
        let wall = fmt::wall_ms();
        let tick = c.steer_log_tick(now, wall, &mut log.rate);
        let (events, dropped) = c.steer_log_tap().take();
        for e in &events {
            log.put(|b| b.push_str(&fmt::event_line(wall, now, e)));
        }
        if dropped > 0 {
            let e = fmt::Event {
                what: "dropped",
                text: format!(
                    "{dropped} events dropped (more than {} in a frame)",
                    fmt::MAX_EVENTS
                ),
                rssi: None,
                value: None,
            };
            log.put(|b| b.push_str(&fmt::event_line(wall, now, &e)));
        }
        log.put(|b| tick.write_json(b));
        log.last_line_s = Some(now);
    });
}

fn status(world: &World) -> String {
    let log = world.resource::<SteeringLog>();
    let setting = crate::settings::setting_on(world, SETTING);
    let why = match log.session {
        Some(true) => "this session".to_owned(),
        Some(false) => "off for this session".to_owned(),
        None => format!("setting {SETTING} {}", if setting { "on" } else { "off" }),
    };
    if let Some(e) = &log.error {
        return format!("steering log off ({why}): {e}");
    }
    match &log.sink {
        #[cfg(not(target_arch = "wasm32"))]
        Some(Sink::File(f)) => format!(
            "steering log on ({why}): {} ({} lines){}",
            f.path().display(),
            log.lines,
            f.error()
                .map(|e| format!("; write error: {e}"))
                .unwrap_or_default()
        ),
        Some(Sink::Memory(m)) => format!(
            "steering log on ({why}): {} lines in memory (the last {MEMORY_LINES} kept)",
            m.len()
        ),
        None if log.session.unwrap_or(setting) => {
            format!("steering log on ({why}): waiting for a ride")
        }
        None => format!("steering log off ({why})"),
    }
}

fn register_command(app: &mut App) {
    app.console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("steering.log")
            .about("The steering debug log (spec 5.2.1): on or off for this session (the setting debug.steering_log keeps it), or status: where it writes")
            .arg(
                Arg::new("what")
                    .value_parser(["on", "off", "status"])
                    .default_value("status"),
            ),
        |world, m| {
            match m.get_one::<String>("what").map(String::as_str) {
                Some("on") => world.resource_mut::<SteeringLog>().session = Some(true),
                Some("off") => world.resource_mut::<SteeringLog>().session = Some(false),
                _ => {}
            }
            sync(world);
            Ok(status(world))
        },
    ));
}
