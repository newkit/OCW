//! The app's log files (spec 11.3 *Log file*).
//!
//! Started from Finder or the Dock, the app has no terminal and its stderr
//! goes nowhere. So when the binary runs from `….app/Contents/MacOS/` and
//! stderr is not a terminal, the log goes to
//! `~/Library/Logs/OCW/ocw-desktop.log` instead (Console.app lists it under
//! "Log Reports"); the previous run's log is kept as `ocw-desktop.old.log`.
//! On Windows the same for a start from Explorer, whose console window the
//! app closes (`winconsole`): `%LOCALAPPDATA%\OCW\Logs\ocw-desktop.log`.
//! On Linux the log stays on stderr and goes to a file as well, however
//! the app was started ([`custom_layer`]): an AppImage started from the
//! desktop leaves its stderr nowhere a user finds it. One file per start,
//! `ocw-desktop-YYYYMMDD-HHMMSS.log` (UTC), beside the steering logs:
//! `$OCW_STEERING_LOG_DIR` (the kiosk's `/var/tmp/ocw/logs`), else
//! `$OCW_DATA_DIR/logs`, else `~/.local/share/ocw/logs`; the newest
//! [`file::KEEP`] are kept, so R (restart) does not lose the last ride's.

use bevy::log::BoxedFmtLayer;
#[cfg(not(any(target_os = "macos", windows)))]
use bevy::log::BoxedLayer;
use bevy::prelude::*;

/// The log levels of the voice libraries (LiveKit's engine, signalling,
/// API and WebRTC): warnings and errors only.
pub const VOICE_LIBS_FILTER: &str =
    "livekit=warn,livekit_api=warn,livekit_signaling=warn,livekit_protocol=warn,libwebrtc=warn";

/// For [`bevy::log::LogPlugin::fmt_layer`]: the log file layer in an app
/// bundle on macOS, otherwise `None` (Bevy's default stderr layer).
#[cfg(target_os = "macos")]
pub fn fmt_layer(_app: &mut App) -> Option<BoxedFmtLayer> {
    use std::io::IsTerminal;
    if std::io::stderr().is_terminal() {
        return None;
    }
    let path = bundle_log_path(&std::env::current_exe().ok()?, &dirs::home_dir()?)?;
    let file = std::sync::Arc::new(open_log(&path).ok()?);
    // Panic messages go to stderr too: log them first.
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        error!("{info}");
        default_hook(info);
    }));
    Some(Box::new(
        bevy::log::tracing_subscriber::fmt::Layer::default()
            .with_ansi(false)
            .with_writer(file),
    ))
}

/// Windows: the log file when the app closed the console window of a start
/// from Explorer (`winconsole`): `%LOCALAPPDATA%\OCW\Logs\ocw-desktop.log`;
/// started from a terminal the log stays on stderr.
#[cfg(windows)]
pub fn fmt_layer(_app: &mut App) -> Option<BoxedFmtLayer> {
    if !crate::winconsole::log_to_file() {
        return None;
    }
    let path = dirs::data_local_dir()?.join("OCW/Logs/ocw-desktop.log");
    let file = std::sync::Arc::new(open_log(&path).ok()?);
    Some(Box::new(
        bevy::log::tracing_subscriber::fmt::Layer::default()
            .with_ansi(false)
            .with_writer(file),
    ))
}

#[cfg(not(any(target_os = "macos", windows)))]
pub fn fmt_layer(_app: &mut App) -> Option<BoxedFmtLayer> {
    None
}

/// For [`bevy::log::LogPlugin::custom_layer`]: the lines kept in memory
/// ([`ocw_ui::log_ring`]) and, on Linux, the log file.
#[cfg(not(any(target_os = "macos", windows)))]
pub fn custom_layer(app: &mut App) -> Option<BoxedLayer> {
    let mut layers: Vec<BoxedLayer> = ocw_ui::log_ring::layer(app).into_iter().collect();
    if let Some((layer, path)) = file::layer(&ocw_ui::steering_log::log_dirs()) {
        layers.push(layer);
        // Said once the log is up.
        app.add_systems(Startup, move || info!("log file: {}", path.display()));
    }
    Some(Box::new(layers))
}

#[cfg(any(target_os = "macos", windows))]
pub use ocw_ui::log_ring::layer as custom_layer;

/// The Linux log file.
#[cfg(not(any(target_os = "macos", windows)))]
pub mod file {
    use std::fs::{self, File, OpenOptions, Permissions};
    use std::io::{self, Write};
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Mutex, PoisonError};

    use bevy::log::{BoxedLayer, tracing_subscriber};
    use ocw_client::steering_log::{stamp, wall_ms};

    const PREFIX: &str = "ocw-desktop-";
    const SUFFIX: &str = ".log";
    /// Files kept, this start's among them.
    pub const KEEP: usize = 8;
    /// A file ends here and the next one starts (bytes).
    pub const MAX_BYTES: u64 = 20 << 20;

    /// The log file, a new one beyond its cap.
    pub struct LogFile {
        dir: PathBuf,
        max_bytes: u64,
        now: Mutex<(File, u64)>,
    }

    impl LogFile {
        fn open(dir: &Path, max_bytes: u64) -> io::Result<(Self, PathBuf)> {
            fs::create_dir_all(dir)?;
            let (file, path) = create(dir)?;
            let log = Self {
                dir: dir.into(),
                max_bytes,
                now: Mutex::new((file, 0)),
            };
            Ok((log, path))
        }
    }

    impl Write for &LogFile {
        /// One event's whole line.
        fn write(&mut self, line: &[u8]) -> io::Result<usize> {
            let mut now = self.now.lock().unwrap_or_else(PoisonError::into_inner);
            if now.1 + line.len() as u64 > self.max_bytes
                && now.1 > 0
                && let Ok((next, _)) = create(&self.dir)
            {
                *now = (next, 0);
            }
            now.0.write_all(line)?;
            now.1 += line.len() as u64;
            Ok(line.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    /// A new file named by the time (a number added when the name is
    /// taken), readable by others whatever the umask, as the steering
    /// logs: the kiosk's are read by another account. Then the oldest go.
    fn create(dir: &Path) -> io::Result<(File, PathBuf)> {
        let stamp = stamp(wall_ms().div_euclid(1000));
        let mut n = 1;
        let (file, path) = loop {
            let name = if n == 1 {
                format!("{PREFIX}{stamp}{SUFFIX}")
            } else {
                format!("{PREFIX}{stamp}_{n:04}{SUFFIX}")
            };
            let path = dir.join(name);
            match OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o644)
                .open(&path)
            {
                Ok(f) => break (f, path),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists && n < 9999 => n += 1,
                Err(e) => return Err(e),
            }
        };
        let _ = fs::set_permissions(&path, Permissions::from_mode(0o644));
        let mut logs: Vec<PathBuf> = fs::read_dir(dir)?
            .filter_map(|e| {
                let p = e.ok()?.path();
                let name = p.file_name()?.to_str()?;
                (name.starts_with(PREFIX) && name.ends_with(SUFFIX) && p != path).then_some(p)
            })
            .collect();
        // The names sort by time ('.' before '_').
        logs.sort();
        for old in &logs[..(logs.len() + 1).saturating_sub(KEEP)] {
            let _ = fs::remove_file(old);
        }
        Ok((file, path))
    }

    /// The layer that writes the file, in the first folder that works.
    pub fn layer(dirs: &[PathBuf]) -> Option<(BoxedLayer, PathBuf)> {
        let (log, path) = dirs.iter().find_map(|d| LogFile::open(d, MAX_BYTES).ok())?;
        let layer = tracing_subscriber::fmt::Layer::default()
            .with_ansi(false)
            .with_writer(Arc::new(log));
        Some((Box::new(layer), path))
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn logs(dir: &Path) -> Vec<PathBuf> {
            let mut v: Vec<_> = fs::read_dir(dir)
                .unwrap()
                .map(|e| e.unwrap().path())
                .collect();
            v.sort();
            v
        }

        #[test]
        fn the_newest_files_are_kept_and_others_can_read_them() {
            let dir = std::env::temp_dir().join(format!("ocw-log-keep-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("steering-20260101-000000.jsonl"), "kept").unwrap();
            fs::write(dir.join("ocw-desktop-20260101-000000.log"), "oldest").unwrap();
            // A cap of 10 bytes: every line of 8 starts a new file.
            let (log, first) = LogFile::open(&dir, 10).unwrap();
            for k in 0..KEEP - 1 {
                (&log)
                    .write_all(format!("line {k:02}\n").as_bytes())
                    .unwrap();
            }
            let files = logs(&dir);
            assert_eq!(files.len(), KEEP + 1, "{files:?}");
            assert!(files.contains(&first), "{files:?}");
            assert!(!files.contains(&dir.join("ocw-desktop-20260101-000000.log")));
            let mode = fs::metadata(&first).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o644);
            assert_eq!(fs::read_to_string(&first).unwrap(), "line 00\n");
            fs::remove_dir_all(&dir).unwrap();
        }

        #[test]
        fn a_folder_that_cannot_be_written_falls_back() {
            let dir = std::env::temp_dir().join(format!("ocw-log-fall-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            let file = dir.join("a-file");
            fs::write(&file, "").unwrap();
            let (_, path) = layer(&[file.join("logs"), dir.join("own")]).unwrap();
            assert_eq!(path.parent(), Some(dir.join("own").as_path()));
            fs::remove_dir_all(&dir).unwrap();
        }
    }
}

/// `HOME/Library/Logs/OCW/ocw-desktop.log` if `exe` is the executable of an
/// app bundle (`X.app/Contents/MacOS/exe`), else `None`.
#[cfg(any(target_os = "macos", test))]
fn bundle_log_path(exe: &std::path::Path, home: &std::path::Path) -> Option<std::path::PathBuf> {
    let macos = exe.parent()?;
    let contents = macos.parent()?;
    let bundle = contents.parent()?;
    (macos.file_name()? == "MacOS"
        && contents.file_name()? == "Contents"
        && bundle.extension()? == "app")
        .then(|| home.join("Library/Logs/OCW/ocw-desktop.log"))
}

/// Creates the log file (and its directory), keeping the previous one as
/// `*.old.log`.
#[cfg(any(target_os = "macos", windows, test))]
fn open_log(path: &std::path::Path) -> std::io::Result<std::fs::File> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    if path.exists() {
        std::fs::rename(path, path.with_extension("old.log"))?;
    }
    std::fs::File::create(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn only_an_app_bundle_logs_to_a_file() {
        let home = Path::new("/Users/me");
        assert_eq!(
            bundle_log_path(
                Path::new("/Applications/Open Cycling World.app/Contents/MacOS/ocw-desktop"),
                home
            ),
            Some(home.join("Library/Logs/OCW/ocw-desktop.log"))
        );
        for exe in [
            "/Users/me/OCW/target/release/ocw-desktop",
            "/opt/Contents/MacOS/ocw-desktop",
            "/x.app/MacOS/ocw-desktop",
            "ocw-desktop",
        ] {
            assert_eq!(bundle_log_path(Path::new(exe), home), None, "{exe}");
        }
    }

    #[test]
    fn the_previous_log_is_kept() {
        let dir = std::env::temp_dir().join(format!("ocw-logfile-test-{}", std::process::id()));
        let path = dir.join("Logs/OCW/ocw-desktop.log");
        use std::io::Write;
        open_log(&path).unwrap().write_all(b"first").unwrap();
        open_log(&path).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "");
        let old = dir.join("Logs/OCW/ocw-desktop.old.log");
        assert_eq!(std::fs::read_to_string(old).unwrap(), "first");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
