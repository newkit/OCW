//! The steering log's files (native only): [`Rotator`] appends lines to
//! `steering-STAMP.jsonl`, starts a new file beyond its size cap (the
//! header line again at its top) and keeps the newest files;
//! [`FileLog`] runs it on a background thread fed by a channel, flushing
//! at least every [`super::FLUSH_S`], so the frame never waits for the
//! disk and `tail -F` shows the lines live.

use std::fs::{self, File, OpenOptions};
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use super::{KEEP_FILES, MAX_FILE_BYTES, file_name, prune, stamp};

/// Where the files go and how big they get.
#[derive(Debug, Clone)]
pub struct Rotation {
    pub dir: PathBuf,
    pub max_bytes: u64,
    pub keep: usize,
}

impl Rotation {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self {
            dir: dir.into(),
            max_bytes: MAX_FILE_BYTES,
            keep: KEEP_FILES,
        }
    }
}

/// Appends lines to the current file; rotates and prunes.
pub struct Rotator {
    rot: Rotation,
    header: String,
    file: BufWriter<File>,
    path: PathBuf,
    written: u64,
    /// The stamp of the newest file and its number within that second.
    last: (String, u32),
}

fn now_unix() -> i64 {
    super::wall_ms().div_euclid(1000)
}

impl Rotator {
    /// Creates the folder and the first file (with `header`, one line
    /// without its newline).
    pub fn open(rot: Rotation, header: String) -> io::Result<Self> {
        fs::create_dir_all(&rot.dir)?;
        let (file, path, last) = Self::create(&rot.dir, None)?;
        let mut r = Self {
            rot,
            header,
            file,
            path,
            written: 0,
            last,
        };
        r.write_raw_header()?;
        r.prune();
        Ok(r)
    }

    /// A new file named by the time now (a number added within the same
    /// second as `last`, or when the name is taken).
    fn create(
        dir: &Path,
        last: Option<&(String, u32)>,
    ) -> io::Result<(BufWriter<File>, PathBuf, (String, u32))> {
        let st = stamp(now_unix());
        let mut n = match last {
            Some((s, n)) if *s == st => n + 1,
            _ => 1,
        };
        loop {
            let path = dir.join(file_name(&st, n));
            let mut oo = OpenOptions::new();
            oo.write(true).create_new(true);
            #[cfg(unix)]
            std::os::unix::fs::OpenOptionsExt::mode(&mut oo, 0o644);
            match oo.open(&path) {
                Ok(f) => {
                    // Readable by others whatever the umask: the log is
                    // read by another account (the kiosk's /var/tmp/ocw/logs).
                    #[cfg(unix)]
                    {
                        let _ = fs::set_permissions(
                            &path,
                            std::os::unix::fs::PermissionsExt::from_mode(0o644),
                        );
                    }
                    return Ok((BufWriter::with_capacity(64 * 1024, f), path, (st, n)));
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists && n < 10_000 => n += 1,
                Err(e) => return Err(e),
            }
        }
    }

    fn write_raw_header(&mut self) -> io::Result<()> {
        self.file.write_all(self.header.as_bytes())?;
        self.file.write_all(b"\n")?;
        self.written += self.header.len() as u64 + 1;
        Ok(())
    }

    /// Appends one line (without its newline); a new file first when this
    /// one would grow beyond the cap.
    pub fn write_line(&mut self, line: &str) -> io::Result<()> {
        let len = line.len() as u64 + 1;
        if self.written + len > self.rot.max_bytes && self.written > self.header.len() as u64 + 1 {
            self.rotate()?;
        }
        self.file.write_all(line.as_bytes())?;
        self.file.write_all(b"\n")?;
        self.written += len;
        Ok(())
    }

    fn rotate(&mut self) -> io::Result<()> {
        self.file.flush()?;
        let (file, path, last) = Self::create(&self.rot.dir, Some(&self.last))?;
        (self.file, self.path, self.last, self.written) = (file, path, last, 0);
        self.write_raw_header()?;
        self.prune();
        Ok(())
    }

    /// Deletes the oldest log files beyond `keep` (never the current one).
    fn prune(&self) {
        let Ok(rd) = fs::read_dir(&self.rot.dir) else {
            return;
        };
        let names: Vec<String> = rd
            .filter_map(|e| e.ok()?.file_name().into_string().ok())
            .collect();
        for n in prune(&names, self.rot.keep) {
            let p = self.rot.dir.join(&n);
            if p != self.path {
                let _ = fs::remove_file(p);
            }
        }
    }

    pub fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

enum Msg {
    Line(String),
    Close,
}

/// The log's background writer.
pub struct FileLog {
    tx: Sender<Msg>,
    /// Buffers back from the writer, to be filled again.
    spare: Mutex<Receiver<String>>,
    path: Arc<Mutex<PathBuf>>,
    lines: u64,
    errors: Arc<Mutex<Option<String>>>,
    join: Option<JoinHandle<()>>,
}

impl FileLog {
    /// Opens the first file (with `header`) and starts the writer thread.
    pub fn open(rot: Rotation, header: String) -> io::Result<Self> {
        let mut r = Rotator::open(rot, header)?;
        r.flush()?;
        let path = Arc::new(Mutex::new(r.path().to_path_buf()));
        let errors = Arc::new(Mutex::new(None));
        let (tx, rx) = mpsc::channel::<Msg>();
        let (spare_tx, spare) = mpsc::channel::<String>();
        let (p, errs) = (path.clone(), errors.clone());
        let join = std::thread::Builder::new()
            .name("ocw-steering-log".into())
            .spawn(move || run(r, rx, spare_tx, p, errs))?;
        Ok(Self {
            tx,
            spare: Mutex::new(spare),
            path,
            lines: 0,
            errors,
            join: Some(join),
        })
    }

    /// An empty buffer for the next line (one the writer gave back, or
    /// new).
    pub fn buffer(&self) -> String {
        match self
            .spare
            .lock()
            .map_err(|_| ())
            .and_then(|r| r.try_recv().map_err(|_| ()))
        {
            Ok(mut s) => {
                s.clear();
                s
            }
            Err(_) => String::with_capacity(768),
        }
    }

    /// Queues one line (without its newline).
    pub fn send(&mut self, line: String) {
        if self.tx.send(Msg::Line(line)).is_ok() {
            self.lines += 1;
        }
    }

    /// The file written now.
    pub fn path(&self) -> PathBuf {
        self.path.lock().map(|p| p.clone()).unwrap_or_default()
    }

    /// Lines queued since it opened.
    pub fn lines(&self) -> u64 {
        self.lines
    }

    /// The last write error, if any.
    pub fn error(&self) -> Option<String> {
        self.errors.lock().ok()?.clone()
    }

    /// Writes what is queued, flushes and ends the thread.
    pub fn close(mut self) {
        self.stop();
    }

    fn stop(&mut self) {
        let _ = self.tx.send(Msg::Close);
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}

impl Drop for FileLog {
    fn drop(&mut self) {
        self.stop();
    }
}

fn run(
    mut r: Rotator,
    rx: Receiver<Msg>,
    spare: Sender<String>,
    path: Arc<Mutex<PathBuf>>,
    errors: Arc<Mutex<Option<String>>>,
) {
    let every = Duration::from_secs_f64(super::FLUSH_S);
    let mut flushed = Instant::now();
    let mut dirty = false;
    let note = |e: io::Error| {
        if let Ok(mut g) = errors.lock() {
            *g = Some(e.to_string());
        }
    };
    loop {
        let wait = every.saturating_sub(flushed.elapsed());
        match rx.recv_timeout(wait) {
            Ok(Msg::Line(line)) => {
                if let Err(e) = r.write_line(&line) {
                    note(e);
                }
                dirty = true;
                let _ = spare.send(line);
                if let Ok(mut p) = path.lock()
                    && *p != r.path()
                {
                    *p = r.path().to_path_buf();
                }
            }
            Ok(Msg::Close) | Err(RecvTimeoutError::Disconnected) => {
                if let Err(e) = r.flush() {
                    note(e);
                }
                return;
            }
            Err(RecvTimeoutError::Timeout) => {}
        }
        if dirty && flushed.elapsed() >= every {
            if let Err(e) = r.flush() {
                note(e);
            }
            dirty = false;
            flushed = Instant::now();
        } else if !dirty {
            flushed = Instant::now();
        }
    }
}
