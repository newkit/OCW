//! The steering debug log in both apps (spec 5.2.1 *Steering debug
//! log*; the line format in [`ocw_client::steering_log`]).
//!
//! On by the setting `debug.steering_log` (saved), for this session by
//! the console's `steering.log on|off` (and `ocw-desktop --steering-log`,
//! which overrides the setting until the next `set` of it); `steering.log
//! status` says where it writes. While on, the desktop appends a line per
//! frame (at most 50 a second) and the client's events to
//! `<data dir>/ocw/logs/steering-YYYYMMDD-HHMMSS.jsonl` on a background
//! thread (`OCW_DATA_DIR` moves it to `$OCW_DATA_DIR/logs`;
//! `OCW_STEERING_LOG_DIR` names the folder itself and wins, e.g. the
//! kiosk's `/var/tmp/ocw/logs`; a folder that cannot be written falls back
//! to the default one, with a warning); the browser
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

/// The environment variable that names the log folder itself (spec 5.2.1
/// *Steering debug log*); the kiosk script sets it to `/var/tmp/ocw/logs`.
pub const ENV_DIR: &str = "OCW_STEERING_LOG_DIR";

/// The folder of the log files: `$OCW_STEERING_LOG_DIR`, else
/// `$OCW_DATA_DIR/logs`, else `<data dir>/ocw/logs`.
#[cfg(not(target_arch = "wasm32"))]
pub fn default_dir() -> Option<PathBuf> {
    log_dirs().into_iter().next()
}

/// The folders to try for a log file, in order ([`default_dir`], then the
/// app's own one); the desktop's app log lies beside the steering logs.
#[cfg(not(target_arch = "wasm32"))]
pub fn log_dirs() -> Vec<PathBuf> {
    folders(
        std::env::var_os(ENV_DIR),
        std::env::var_os(ocw_worldstore::home::ENV_DATA),
        dirs::data_dir(),
    )
}

/// The folders to try, in order: the override (when set and not empty),
/// then the default (`$OCW_DATA_DIR/logs`, else `<data dir>/ocw/logs`).
#[cfg(not(target_arch = "wasm32"))]
fn folders(
    over: Option<std::ffi::OsString>,
    data_env: Option<std::ffi::OsString>,
    data_dir: Option<PathBuf>,
) -> Vec<PathBuf> {
    let mut v = Vec::new();
    if let Some(o) = over.filter(|o| !o.is_empty()) {
        v.push(PathBuf::from(o));
    }
    let base = match data_env {
        Some(d) => Some(PathBuf::from(d)),
        None => data_dir.map(|d| d.join("ocw")),
    };
    if let Some(b) = base {
        v.push(b.join("logs"));
    }
    v
}

/// Opens the log in the first folder that works; a folder that cannot be
/// written is warned about and the next one tried, so the log is not lost.
#[cfg(not(target_arch = "wasm32"))]
fn open_in(
    dirs: &[PathBuf],
    header: &str,
) -> Result<ocw_client::steering_log::writer::FileLog, String> {
    use ocw_client::steering_log::writer::{FileLog, Rotation};
    let mut last = "no data folder".to_owned();
    for (i, dir) in dirs.iter().enumerate() {
        match FileLog::open(Rotation::new(dir), header.to_owned()) {
            Ok(f) => return Ok(f),
            Err(e) => {
                last = format!("cannot write to {}: {e}", dir.display());
                if i + 1 < dirs.len() {
                    warn!("steering log: {last}; trying the default folder");
                }
            }
        }
    }
    Err(last)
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
    let dirs = match world.resource::<SteeringLog>().dir.clone() {
        Some(d) => vec![d],
        None => log_dirs(),
    };
    let f = open_in(&dirs, &header)?;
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

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use std::ffi::OsString;

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("ocw-steerlog-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn the_env_override_wins_over_the_data_folders() {
        let v = folders(
            Some(OsString::from("/var/tmp/ocw/logs")),
            Some(OsString::from("/d")),
            Some(PathBuf::from("/home/u/.local/share")),
        );
        assert_eq!(v[0], PathBuf::from("/var/tmp/ocw/logs"));
        assert_eq!(v[1], PathBuf::from("/d/logs"));
        let v = folders(None, None, Some(PathBuf::from("/h")));
        assert_eq!(v, vec![PathBuf::from("/h/ocw/logs")]);
        // An empty override is none.
        let v = folders(Some(OsString::new()), Some(OsString::from("/d")), None);
        assert_eq!(v, vec![PathBuf::from("/d/logs")]);
    }

    #[test]
    fn the_override_folder_gets_the_file() {
        let root = scratch("override");
        let over = root.join("var-tmp-logs");
        let dflt = root.join("default");
        let f = open_in(&[over.clone(), dflt.clone()], "{}").unwrap();
        assert!(f.path().starts_with(&over));
        assert!(!dflt.exists());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn an_unwritable_override_falls_back_to_the_default() {
        let root = scratch("fallback");
        // A file where the folder should be: it cannot be created.
        let blocked = root.join("blocked");
        std::fs::write(&blocked, b"x").unwrap();
        let dflt = root.join("default");
        let f = open_in(&[blocked.join("logs"), dflt.clone()], "{}").unwrap();
        assert!(f.path().starts_with(&dflt));
        // With no fallback the error names the folder.
        let e = open_in(&[blocked.join("logs")], "{}").err().unwrap();
        assert!(e.contains("cannot write to"), "{e}");
        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(unix)]
    #[test]
    fn the_log_file_is_readable_by_others() {
        use std::os::unix::fs::PermissionsExt;
        let root = scratch("mode");
        let f = open_in(&[root.join("logs")], "{}").unwrap();
        let mode = std::fs::metadata(f.path()).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o644);
        let _ = std::fs::remove_dir_all(root);
    }
}
