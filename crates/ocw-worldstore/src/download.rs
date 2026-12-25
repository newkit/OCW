//! The download engine of whole world packages (spec 4.7.1 *Download*,
//! W1): one engine for the join and the World menu, Bevy-free.
//!
//! **Order:** the world's `manifest.json` (at most 16 MB) → its signature
//! chain (never an unsigned package from the network; a user key's goes
//! through the trust dialog) → for a join, **the manifest's package
//! SHA-256 must equal the join info's before a single package byte is
//! fetched** → the disk check (the files still to fetch plus 10 % plus
//! 200 MB must be free) → each file into `.partial/<id>@<version>/`,
//! resumed with `Range: bytes=N-` and `If-Range: <ETag>` (a changed file
//! restarts; a 416 restarts; never more bytes than the manifest says) →
//! every file verified → moved into the cache.
//!
//! **Failure and retry:** a site that does not answer (10 s) or answers
//! 5xx is retried after 2, 4, 8 … s, five tries per file, from the mirror
//! when there is one (4.7.1 Q4 (a)); a file that fails its SHA-256 is
//! fetched once more from the start, then from the mirror, then the
//! download fails naming the file and the source.
//!
//! **Control:** [`Control`] pauses (the partial files stay; the next
//! [`Engine::download`] resumes) or cancels (they are deleted) between
//! two reads; the progress ([`Progress`]) says the bytes done, the speed
//! and the time left.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use ocw_world::manifest::{Manifest, TrustStore, UnsignedPolicy, VerifyError};

use crate::cache::{CacheEntry, MANIFEST_FILE, WorldCache};
use crate::fetch::Fetched;
use crate::http::{HttpConfig, NetError, request};
use crate::stream::{MAX_MANIFEST_BYTES, accept_manifest, sibling_url};

/// Largest package downloaded (spec 4.7.1 *Size caps*).
pub const MAX_PACKAGE_BYTES: u64 = 4 << 30;
/// Tries per file and session (spec 4.7.1 *Failure and retry*).
pub const TRIES_PER_FILE: u32 = crate::retry::TRIES;

/// 4.7.1's disk check: the bytes, 10 % more and 200 MB.
pub fn disk_needed(bytes: u64) -> u64 {
    bytes + bytes / 10 + 200_000_000
}

/// Free bytes on the file system of `path` (its nearest existing folder).
pub fn free_space(path: &Path) -> Option<u64> {
    let mut p = path;
    loop {
        if p.exists() {
            return fs2::available_space(p).ok();
        }
        p = p.parent()?;
    }
}

/// Pause and cancel, from another thread.
#[derive(Debug, Default)]
pub struct Control {
    paused: AtomicBool,
    cancelled: AtomicBool,
}

impl Control {
    pub fn pause(&self) {
        self.paused.store(true, Ordering::Relaxed);
    }
    pub fn resume(&self) {
        self.paused.store(false, Ordering::Relaxed);
    }
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }
    pub fn is_paused(&self) -> bool {
        self.paused.load(Ordering::Relaxed)
    }
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed)
    }
}

impl DownloadRequest {
    /// The download of a catalogue's world (`catalogue_url`: where the
    /// catalogue was read; its paths are relative to it), with its
    /// mirrors and its size.
    pub fn of_catalogue(catalogue_url: &str, w: &crate::catalogue::CatalogueWorld) -> Self {
        use crate::catalogue::{file_name, resolve};
        let mut mirrors = Vec::new();
        for (f, manifest) in [(&w.manifest, true), (&w.package, false)] {
            let name = file_name(&f.path);
            for url in w.mirror_urls(name) {
                let as_named = if manifest {
                    MANIFEST_FILE.to_string()
                } else {
                    name.to_string()
                };
                mirrors.push((as_named, url));
            }
        }
        Self {
            manifest_url: resolve(catalogue_url, &w.manifest.path),
            expect_sha256: None,
            mirrors,
            catalogue_size: Some(w.package.size),
            ask_above: None,
        }
    }
}

/// What a download wants.
#[derive(Debug, Clone, Default)]
pub struct DownloadRequest {
    /// The world's manifest URL.
    pub manifest_url: String,
    /// A join's package SHA-256 (hex): the manifest must name it.
    pub expect_sha256: Option<String>,
    /// The same files elsewhere: (file name, URL) pairs (the catalogue's
    /// mirrors; the manifest's name is `manifest.json`).
    pub mirrors: Vec<(String, String)>,
    /// The catalogue's size of the package, if known: a larger one in the
    /// manifest is refused.
    pub catalogue_size: Option<u64>,
    /// Download on join (spec 4.7.1, `worlds.ask_above_mb`): a package
    /// larger than this (bytes still to fetch) is not downloaded without
    /// asking – [`DownloadError::Ask`] after the manifest, before any
    /// package byte. `None`: the rider asked already.
    pub ask_above: Option<u64>,
}

/// Where a download is.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Stage {
    #[default]
    Manifest,
    Downloading,
    /// Waiting for a retry after a failure (the message).
    Retrying(String),
    Verifying,
    Done,
}

/// For the progress UI (spec 4.7.1 *Progress UI*).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Progress {
    pub stage: Stage,
    /// "Liechtenstein (europe/liechtenstein@14)", once the manifest is in.
    pub world: String,
    pub file: String,
    pub done: u64,
    pub total: u64,
    /// Bytes per second over the last seconds.
    pub speed: f64,
    /// Where the last bytes came from (the site or a mirror's host).
    pub source: String,
}

impl Progress {
    pub fn percent(&self) -> u32 {
        if self.total == 0 {
            0
        } else {
            ((self.done as f64 / self.total as f64) * 100.0).min(100.0) as u32
        }
    }

    /// Seconds left at the current speed.
    pub fn eta_s(&self) -> Option<f64> {
        (self.speed > 1.0).then(|| self.total.saturating_sub(self.done) as f64 / self.speed)
    }

    /// "120 of 542 MB (22 %), 6.1 MB/s, about 70 s left".
    pub fn line(&self) -> String {
        let mb = |b: u64| b as f64 / 1e6;
        let mut s = format!(
            "{:.0} of {:.0} MB ({} %)",
            mb(self.done),
            mb(self.total),
            self.percent()
        );
        if self.speed > 0.0 {
            s += &format!(", {:.1} MB/s", self.speed / 1e6);
        }
        if let Some(t) = self.eta_s() {
            s += &format!(", about {:.0} s left", t.ceil());
        }
        if let Stage::Retrying(m) = &self.stage {
            s += &format!(" – retrying: {m}");
        }
        s
    }
}

/// Why a download stopped.
#[derive(Debug, thiserror::Error)]
pub enum DownloadError {
    #[error("{0}")]
    Net(#[from] NetError),
    #[error("{0}")]
    Verify(#[from] VerifyError),
    #[error(
        "the server rides another build: its package's SHA-256 is {expected}, the files site's manifest names {got} (nothing was downloaded)"
    )]
    NotTheServersWorld { expected: String, got: String },
    #[error("not enough space: {world} needs {need_mb} MB, {free_mb} MB free on {place}")]
    NoSpace {
        world: String,
        need_mb: u64,
        free_mb: u64,
        place: String,
    },
    #[error("{file} from {from}: {why}")]
    File {
        file: String,
        from: String,
        why: String,
    },
    #[error("{world} is {mb} MB: download it?")]
    Ask { world: String, mb: u64 },
    #[error("paused (the downloaded part is kept)")]
    Paused,
    #[error("cancelled (the downloaded part was deleted)")]
    Cancelled,
    #[error("{0}")]
    Io(String),
}

/// Free bytes where a path lies (tests: a fake disk).
pub type FreeSpace = Box<dyn Fn(&Path) -> Option<u64> + Send + Sync>;

/// The engine: the HTTP settings, the cache, the trust.
pub struct Engine {
    pub http: HttpConfig,
    agent: ureq::Agent,
    pub cache: WorldCache,
    pub trust: TrustStore,
    pub now_unix_s: i64,
    /// Free bytes where the cache lies (tests: a fake disk).
    pub free: FreeSpace,
    pub tries_per_file: u32,
    /// Bytes per read (pause and cancel are checked between reads).
    pub read_buf: usize,
}

impl Engine {
    pub fn new(http: HttpConfig, cache: WorldCache, trust: TrustStore, now_unix_s: i64) -> Self {
        Self {
            agent: crate::http::agent(&http),
            http,
            cache,
            trust,
            now_unix_s,
            free: Box::new(free_space),
            tries_per_file: TRIES_PER_FILE,
            read_buf: 256 << 10,
        }
    }

    fn backoff(&self, attempt: u32) -> Duration {
        let b = &self.http.backoff;
        b.get((attempt as usize).min(b.len().saturating_sub(1)))
            .copied()
            .unwrap_or(Duration::from_secs(60))
    }

    /// Sleeps `d`, waking early for pause / cancel.
    fn wait(&self, d: Duration, control: &Control) -> Result<(), DownloadError> {
        let end = Instant::now() + d;
        while Instant::now() < end {
            check(control)?;
            std::thread::sleep(Duration::from_millis(20).min(d));
        }
        check(control)
    }

    /// The manifest, from the site or a mirror.
    fn manifest(
        &self,
        req: &DownloadRequest,
        control: &Control,
    ) -> Result<(String, String), DownloadError> {
        let mirror = mirror_url(req, MANIFEST_FILE);
        let mut last = None;
        for attempt in 0..self.tries_per_file {
            check(control)?;
            let url = if attempt > 0 && mirror.is_some() {
                mirror.clone().expect("some")
            } else {
                req.manifest_url.clone()
            };
            match request(&self.agent, &self.http, &url, None, false, None) {
                Ok(a) if a.status == 200 => {
                    let mut text = String::new();
                    a.body
                        .take(MAX_MANIFEST_BYTES + 1)
                        .read_to_string(&mut text)
                        .map_err(|e| NetError::Down(format!("{url}: {e}")))?;
                    if text.len() as u64 > MAX_MANIFEST_BYTES {
                        return Err(VerifyError::Malformed("manifest too large".into()).into());
                    }
                    return Ok((text, url));
                }
                Ok(a) => return Err(NetError::Status(url, a.status).into()),
                Err(e) if e.is_down() => {
                    last = Some(e);
                    self.wait(self.backoff(attempt), control)?;
                }
                Err(e) => return Err(e.into()),
            }
        }
        Err(last
            .unwrap_or_else(|| NetError::Down(req.manifest_url.clone()))
            .into())
    }

    /// The signed world catalogue at `url` (spec 4.7.1 *Catalogue*),
    /// verified against the trust store (an unsigned one is refused).
    pub fn catalogue(&self, url: &str) -> Result<crate::catalogue::Catalogue, DownloadError> {
        let a = request(&self.agent, &self.http, url, None, false, None)?;
        if a.status != 200 {
            return Err(NetError::Status(url.into(), a.status).into());
        }
        let mut bytes = Vec::new();
        a.body
            .take(crate::catalogue::MAX_CATALOGUE_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| NetError::Down(format!("{url}: {e}")))?;
        let loaded = crate::catalogue::read(&bytes).map_err(VerifyError::Malformed)?;
        loaded.verify(&self.trust, self.now_unix_s)?;
        Ok(loaded.catalogue)
    }

    /// Downloads the world of `req` into the cache (see the module docs);
    /// `progress` is called as bytes come.
    pub fn download(
        &self,
        req: &DownloadRequest,
        control: &Control,
        progress: &mut dyn FnMut(&Progress),
    ) -> Result<Fetched, DownloadError> {
        let mut p = Progress::default();
        progress(&p);
        let (text, _) = self.manifest(req, control)?;
        // Never an unsigned package from the network (--allow-unsigned
        // does not extend to downloads); a user key asks first.
        let (signed, status) =
            accept_manifest(&text, &self.trust, UnsignedPolicy::Refuse, self.now_unix_s)?;
        let m = &signed.manifest;
        let pkg = m
            .package_file()
            .ok_or_else(|| VerifyError::Malformed("the manifest names no world package".into()))?;
        // A join: the server's package, before any package byte.
        if let Some(want) = &req.expect_sha256 {
            let got = pkg.sha256.to_string();
            if !got.eq_ignore_ascii_case(want) {
                return Err(DownloadError::NotTheServersWorld {
                    expected: want.clone(),
                    got,
                });
            }
        }
        let total: u64 = m.files.iter().map(|f| f.size).sum();
        if pkg.size > MAX_PACKAGE_BYTES || req.catalogue_size.is_some_and(|c| pkg.size > c) {
            return Err(VerifyError::Malformed(format!(
                "{}: the package is larger than the catalogue says or than 4 GB",
                pkg.path
            ))
            .into());
        }
        for f in &m.files {
            if f.path.contains(['/', '\\']) || f.path == ".." || f.path.contains(':') {
                return Err(
                    VerifyError::Malformed(format!("{:?}: not a file name", f.path)).into(),
                );
            }
        }
        p.world = format!("{} ({}@{})", m.name, m.id, m.version);
        p.total = total;
        if let Some(limit) = req.ask_above
            && total > limit
            && self.installed(m, &text).is_none()
        {
            return Err(DownloadError::Ask {
                world: m.name.clone(),
                mb: total.div_ceil(1_000_000),
            });
        }
        // Already installed.
        if let Some(entry) = self.installed(m, &text) {
            p.done = total;
            p.stage = Stage::Done;
            progress(&p);
            return Ok(Fetched {
                entry,
                trust: status,
                downloaded: 0,
            });
        }
        let staging = self.cache.partial_dir(&m.id, m.version);
        let staged_manifest = staging.join(MANIFEST_FILE);
        if std::fs::read_to_string(&staged_manifest).is_ok_and(|t| t != text) {
            std::fs::remove_dir_all(&staging).map_err(|e| io(&staging, e))?;
        }
        // The disk check: what is still to come, 10 % and 200 MB.
        let have: u64 = m
            .files
            .iter()
            .map(|f| {
                std::fs::metadata(staging.join(&f.path))
                    .or_else(|_| std::fs::metadata(staging.join(format!("{}.part", f.path))))
                    .map_or(0, |x| x.len().min(f.size))
            })
            .sum();
        let need = disk_needed(total.saturating_sub(have));
        if let Some(free) = (self.free)(self.cache.root())
            && free < need
        {
            return Err(DownloadError::NoSpace {
                world: m.name.clone(),
                need_mb: need.div_ceil(1_000_000),
                free_mb: free / 1_000_000,
                place: self.cache.root().display().to_string(),
            });
        }
        std::fs::create_dir_all(&staging).map_err(|e| io(&staging, e))?;
        std::fs::write(&staged_manifest, &text).map_err(|e| io(&staged_manifest, e))?;
        p.stage = Stage::Downloading;
        p.done = have;
        progress(&p);
        let mut downloaded = 0;
        let mut speed = Speed::default();
        for f in &m.files {
            let done = staging.join(&f.path);
            if std::fs::read(&done).is_ok_and(|b| m.verify_file(&f.path, &b).is_ok()) {
                continue;
            }
            p.file = f.path.clone();
            downloaded += self.file(req, m, f, &staging, control, &mut p, &mut speed, progress)?;
        }
        p.stage = Stage::Verifying;
        progress(&p);
        let entry = self
            .cache
            .commit(&staging, &m.id, m.version)
            .map_err(DownloadError::Io)?;
        p.stage = Stage::Done;
        p.done = total;
        progress(&p);
        Ok(Fetched {
            entry,
            trust: status,
            downloaded,
        })
    }

    fn installed(&self, m: &Manifest, text: &str) -> Option<CacheEntry> {
        let entry = self.cache.resolve(&format!("{}@{}", m.id, m.version))?;
        (std::fs::read_to_string(entry.manifest_path()).is_ok_and(|t| t == text)
            && m.files.iter().all(|f| {
                std::fs::read(entry.dir.join(&f.path))
                    .is_ok_and(|b| m.verify_file(&f.path, &b).is_ok())
            }))
        .then_some(entry)
    }

    /// One file: tries, the mirror, the hash; returns the bytes fetched.
    #[allow(clippy::too_many_arguments)]
    fn file(
        &self,
        req: &DownloadRequest,
        m: &Manifest,
        f: &ocw_world::manifest::FileEntry,
        staging: &Path,
        control: &Control,
        p: &mut Progress,
        speed: &mut Speed,
        progress: &mut dyn FnMut(&Progress),
    ) -> Result<u64, DownloadError> {
        let site = sibling_url(&req.manifest_url, &f.path);
        let mirror = mirror_url(req, &f.path);
        let part = staging.join(format!("{}.part", f.path));
        let done_path = staging.join(&f.path);
        let base_done = p.done - std::fs::metadata(&part).map_or(0, |x| x.len().min(f.size));
        let mut fetched = 0;
        let mut bad_hash = 0;
        let mut attempt = 0;
        let mut use_mirror = false;
        loop {
            check(control)?;
            let url = if use_mirror {
                mirror.clone().unwrap_or_else(|| site.clone())
            } else {
                site.clone()
            };
            p.source = crate::http::UrlParts::parse(&url).map_or(url.clone(), |u| u.host);
            let r = self.fetch_into(&url, &part, f.size, control, &mut |n| {
                p.done = base_done + n;
                p.speed = speed.add(p.done);
                p.stage = Stage::Downloading;
                progress(p);
            });
            match r {
                Ok(n) => fetched += n,
                Err(DownloadError::Net(e)) if e.is_down() => {
                    attempt += 1;
                    if attempt >= self.tries_per_file {
                        return Err(DownloadError::File {
                            file: f.path.clone(),
                            from: url,
                            why: format!("{e} (after {attempt} tries; run again to resume)"),
                        });
                    }
                    // The site does not answer: the mirror (Q4).
                    use_mirror |= mirror.is_some();
                    p.stage = Stage::Retrying(e.to_string());
                    progress(p);
                    self.wait(self.backoff(attempt - 1), control)?;
                    continue;
                }
                Err(e) => return Err(e),
            }
            let bytes = std::fs::read(&part).map_err(|e| io(&part, e))?;
            if m.verify_file(&f.path, &bytes).is_ok() {
                std::fs::rename(&part, &done_path).map_err(|e| io(&done_path, e))?;
                return Ok(fetched);
            }
            // Damaged: never resume from these bytes.
            let _ = std::fs::remove_file(&part);
            let _ = std::fs::remove_file(etag_path(&part));
            bad_hash += 1;
            p.done = base_done;
            match bad_hash {
                1 => {}
                2 if mirror.is_some() && !use_mirror => use_mirror = true,
                _ => {
                    return Err(DownloadError::File {
                        file: f.path.clone(),
                        from: url,
                        why: "does not match its SHA-256 in the signed manifest, also when fetched again (refusing it)".into(),
                    });
                }
            }
        }
    }

    /// Fetches `url` into `part`, resuming after what is there (with the
    /// file's ETag as `If-Range`); returns the bytes transferred.
    fn fetch_into(
        &self,
        url: &str,
        part: &Path,
        size: u64,
        control: &Control,
        progress: &mut dyn FnMut(u64),
    ) -> Result<u64, DownloadError> {
        let tag_file = etag_path(part);
        let mut have = std::fs::metadata(part).map_or(0, |m| m.len());
        let tag = std::fs::read_to_string(&tag_file).ok();
        if have > size || (have > 0 && tag.is_none()) {
            have = 0;
        }
        if have == size && size > 0 {
            return Ok(0);
        }
        let range = (have > 0).then_some(have..size);
        let a = request(
            &self.agent,
            &self.http,
            url,
            range,
            true,
            tag.as_deref().filter(|_| have > 0),
        )?;
        let append = match a.status {
            206 if have > 0 && a.range_start == Some(have) => true,
            // The whole file: a fresh start (or it changed: If-Range).
            200 => false,
            // Nothing more to fetch here: start the file again.
            416 => {
                let _ = std::fs::remove_file(part);
                let _ = std::fs::remove_file(&tag_file);
                return Err(NetError::Down(format!("{url}: 416, restarting the file")).into());
            }
            s => return Err(NetError::Status(url.into(), s).into()),
        };
        match &a.etag {
            Some(t) => std::fs::write(&tag_file, t).map_err(|e| io(&tag_file, e))?,
            None => {
                let _ = std::fs::remove_file(&tag_file);
            }
        }
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .append(append)
            .truncate(!append)
            .open(part)
            .map_err(|e| io(part, e))?;
        let mut at = if append { have } else { 0 };
        progress(at);
        let mut body = a.body;
        let mut buf = vec![0u8; self.read_buf.max(1)];
        let mut transferred = 0;
        loop {
            if control.is_paused() || control.is_cancelled() {
                let _ = file.sync_all();
                check(control)?;
            }
            let n = match body.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => {
                    let _ = file.sync_all();
                    return Err(
                        NetError::Down(format!("{url}: {e} (after {at} of {size} bytes)")).into(),
                    );
                }
            };
            // Never more bytes than the manifest says: cut off there.
            if at + n as u64 > size {
                drop(file);
                let _ = std::fs::remove_file(part);
                let _ = std::fs::remove_file(&tag_file);
                return Err(VerifyError::SizeMismatch {
                    path: url.into(),
                    expected: size,
                    actual: at + n as u64,
                }
                .into());
            }
            file.write_all(&buf[..n]).map_err(|e| io(part, e))?;
            at += n as u64;
            transferred += n as u64;
            progress(at);
        }
        file.sync_all().map_err(|e| io(part, e))?;
        if at < size {
            return Err(NetError::Down(format!("{url}: cut after {at} of {size} bytes")).into());
        }
        Ok(transferred)
    }

    /// Deletes a world's partial download (Cancel).
    pub fn discard(&self, id: &str, version: u64) {
        let _ = std::fs::remove_dir_all(self.cache.partial_dir(id, version));
    }

    /// Bytes of a world's partial download ("Delete the 230 MB downloaded
    /// so far?").
    pub fn partial_bytes(&self, id: &str, version: u64) -> u64 {
        std::fs::read_dir(self.cache.partial_dir(id, version))
            .map(|d| {
                d.filter_map(Result::ok)
                    .filter_map(|e| e.metadata().ok())
                    .map(|m| m.len())
                    .sum()
            })
            .unwrap_or(0)
    }
}

fn check(control: &Control) -> Result<(), DownloadError> {
    if control.is_cancelled() {
        Err(DownloadError::Cancelled)
    } else if control.is_paused() {
        Err(DownloadError::Paused)
    } else {
        Ok(())
    }
}

fn etag_path(part: &Path) -> PathBuf {
    let mut s = part.as_os_str().to_owned();
    s.push(".etag");
    PathBuf::from(s)
}

fn mirror_url(req: &DownloadRequest, name: &str) -> Option<String> {
    req.mirrors
        .iter()
        .find(|(n, _)| n == name)
        .map(|(_, u)| u.clone())
}

fn io(path: &Path, e: impl std::fmt::Display) -> DownloadError {
    DownloadError::Io(format!("{}: {e}", path.display()))
}

/// The speed over the last seconds.
#[derive(Default)]
struct Speed {
    samples: Vec<(Instant, u64)>,
}

impl Speed {
    fn add(&mut self, done: u64) -> f64 {
        let now = Instant::now();
        self.samples.push((now, done));
        self.samples
            .retain(|(t, _)| now.duration_since(*t) < Duration::from_secs(5));
        let (t0, d0) = self.samples[0];
        let dt = now.duration_since(t0).as_secs_f64();
        if dt < 0.2 {
            0.0
        } else {
            done.saturating_sub(d0) as f64 / dt
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::HostList;
    use crate::load::tests::{NOW, keys, package_bytes};
    use crate::serve::RangeServer;
    use ocw_world::manifest::SignedManifest;

    /// A signed world published at `<server>/w/test/mini/3/` and a cache.
    struct Fixture {
        site: RangeServer,
        mirror: RangeServer,
        cache_dir: tempfile::TempDir,
        engine: Engine,
        pkg: Vec<u8>,
    }

    fn fixture() -> Fixture {
        let (root, key) = keys();
        // The engine never parses a package: any 200 kB do.
        let _ = package_bytes;
        let pkg: Vec<u8> = (0..200_000u32).map(|i| (i * 7 % 251) as u8).collect();
        let mut m =
            Manifest::new("test/mini", "Fictional Valley", 3, NOW - 10, "test", vec![]).unwrap();
        m.add_file("mini.ocwpkg", &pkg).unwrap();
        let manifest = SignedManifest::signed(&m, &key).to_json().into_bytes();
        let files = vec![
            ("w/test/mini/3/manifest.json".to_string(), manifest),
            ("w/test/mini/3/mini.ocwpkg".to_string(), pkg.clone()),
        ];
        let site = RangeServer::memory(files.clone());
        let mirror = RangeServer::memory(files);
        let cache_dir = tempfile::tempdir().unwrap();
        let mut engine = Engine::new(
            HttpConfig::fast(HostList::local_only()),
            WorldCache::new(cache_dir.path().to_path_buf()),
            TrustStore::new([root.public()]),
            NOW,
        );
        engine.read_buf = 4096;
        Fixture {
            site,
            mirror,
            cache_dir,
            engine,
            pkg,
        }
    }

    impl Fixture {
        fn request(&self) -> DownloadRequest {
            DownloadRequest {
                manifest_url: format!("{}/w/test/mini/3/manifest.json", self.site.url()),
                mirrors: vec![(
                    "mini.ocwpkg".into(),
                    format!("{}/w/test/mini/3/mini.ocwpkg", self.mirror.url()),
                )],
                ..DownloadRequest::default()
            }
        }
        fn package_requests(&self, s: &RangeServer) -> usize {
            s.log()
                .iter()
                .filter(|l| l.path.ends_with(".ocwpkg"))
                .count()
        }
    }

    #[test]
    fn a_world_is_downloaded_verified_and_installed() {
        let fx = fixture();
        let mut seen = Vec::new();
        let got = fx
            .engine
            .download(&fx.request(), &Control::default(), &mut |p| {
                seen.push(p.clone())
            })
            .unwrap();
        assert_eq!(got.downloaded, fx.pkg.len() as u64);
        assert!(got.trust.is_trusted());
        assert_eq!(seen.last().unwrap().stage, Stage::Done);
        assert_eq!(seen.last().unwrap().percent(), 100);
        assert!(seen.iter().any(|p| p.world.contains("Fictional Valley")));
        // Installed: a second call fetches nothing.
        let again = fx
            .engine
            .download(&fx.request(), &Control::default(), &mut |_| {})
            .unwrap();
        assert_eq!(again.downloaded, 0);
        assert_eq!(fx.package_requests(&fx.site), 1);
        let _ = fx.cache_dir;
    }

    /// Spec 4.7.1: the signed catalogue is read and verified, its world
    /// found by the server's SHA-256 and downloaded with its mirror; an
    /// unsigned or untrusted catalogue is refused.
    #[test]
    fn the_catalogue_names_the_world_of_a_join() {
        use crate::catalogue::{Catalogue, CatalogueWorld};
        let fx = fixture();
        let (_, key) = keys();
        let sha = ocw_world::manifest::sha256(&fx.pkg).to_string();
        let world: CatalogueWorld = serde_json::from_value(serde_json::json!({
            "id": "test/mini", "name": "Fictional Valley", "version": 3,
            "package": {"path": "w/test/mini/3/mini.ocwpkg", "size": fx.pkg.len(), "sha256": sha},
            "manifest": {"path": "w/test/mini/3/manifest.json", "size": 1, "sha256": "00"},
            "mirrors": [{"kind": "url", "base": format!("{}/w/test/mini/3/", fx.mirror.url())}],
        }))
        .unwrap();
        let cat = Catalogue::new(NOW - 5, vec![world]);
        fx.site
            .put("catalogue.json", cat.to_signed_json(&key).into_bytes());
        let url = format!("{}/catalogue.json", fx.site.url());
        let got = fx.engine.catalogue(&url).unwrap();
        let (w, prev) = got.by_sha256(&sha).unwrap();
        assert!(prev.is_none());
        let mut req = DownloadRequest::of_catalogue(&url, w);
        assert_eq!(req.manifest_url, fx.request().manifest_url);
        assert_eq!(req.mirrors.len(), 2, "{:?}", req.mirrors);
        req.expect_sha256 = Some(sha.clone());
        fx.engine
            .download(&req, &Control::default(), &mut |_| {})
            .unwrap();
        // Unsigned, or signed under a root nobody here trusts: refused.
        fx.site
            .put("catalogue.json", cat.to_unsigned_json().into_bytes());
        assert!(fx.engine.catalogue(&url).is_err());
        let stranger = ocw_world::manifest::RootKeyPair::from_seed("Stranger root", [9; 32]);
        let cert = stranger.certify(
            "s",
            ocw_world::manifest::SigningKeyPair::public_key_of([8; 32]),
            NOW - 10,
            NOW + 1000,
        );
        let other = ocw_world::manifest::SigningKeyPair::new([8; 32], cert).unwrap();
        fx.site
            .put("catalogue.json", cat.to_signed_json(&other).into_bytes());
        let e = fx.engine.catalogue(&url).unwrap_err().to_string();
        assert!(
            e.contains("root") || e.contains("trust") || e.contains("key"),
            "{e}"
        );
    }

    #[test]
    fn a_join_checks_the_servers_hash_before_any_package_byte() {
        let fx = fixture();
        let mut req = fx.request();
        req.expect_sha256 = Some("00".repeat(32));
        let e = fx
            .engine
            .download(&req, &Control::default(), &mut |_| {})
            .unwrap_err();
        assert!(matches!(e, DownloadError::NotTheServersWorld { .. }), "{e}");
        assert_eq!(fx.package_requests(&fx.site), 0);
        // The right hash downloads.
        req.expect_sha256 = Some(ocw_world::manifest::sha256(&fx.pkg).to_string());
        fx.engine
            .download(&req, &Control::default(), &mut |_| {})
            .unwrap();
    }

    #[test]
    fn a_cut_connection_resumes_with_if_range_and_pause_keeps_the_part() {
        let fx = fixture();
        let control = Control::default();
        // Pause at 40 %: the part stays.
        let cut = fx.pkg.len() as u64 * 4 / 10;
        let e = fx
            .engine
            .download(&fx.request(), &control, &mut |p| {
                if p.stage == Stage::Downloading && p.done >= cut {
                    control.pause();
                }
            })
            .unwrap_err();
        assert!(matches!(e, DownloadError::Paused), "{e}");
        let partial = fx.engine.partial_bytes("test/mini", 3);
        assert!(partial > 0);
        control.resume();
        let got = fx
            .engine
            .download(&fx.request(), &control, &mut |_| {})
            .unwrap();
        assert!(
            got.downloaded < fx.pkg.len() as u64,
            "resumed, not restarted"
        );
        // The resume was a range from the bytes there, with the ETag.
        let last = fx
            .site
            .log()
            .into_iter()
            .rfind(|l| l.path.ends_with(".ocwpkg"))
            .unwrap();
        assert!(last.range.as_deref().unwrap().starts_with("bytes="));
        assert!(last.if_range.is_some());
        assert_eq!(last.status, 206);
    }

    #[test]
    fn a_changed_file_on_the_server_restarts_instead_of_mixing() {
        let fx = fixture();
        let control = Control::default();
        let _ = fx.engine.download(&fx.request(), &control, &mut |p| {
            if p.stage == Stage::Downloading && p.done > 100 {
                control.pause();
            }
        });
        control.resume();
        // The same file again, with a new ETag: the If-Range range gets the
        // whole file (200) and the part starts over.
        fx.site.put("w/test/mini/3/mini.ocwpkg", fx.pkg.clone());
        let got = fx
            .engine
            .download(&fx.request(), &control, &mut |_| {})
            .unwrap();
        assert_eq!(got.downloaded, fx.pkg.len() as u64);
        let last = fx.site.log().into_iter().last().unwrap();
        assert_eq!(last.status, 200);
    }

    #[test]
    fn cancel_deletes_the_part() {
        let fx = fixture();
        let control = Control::default();
        let e = fx
            .engine
            .download(&fx.request(), &control, &mut |p| {
                if p.stage == Stage::Downloading && p.done > 100 {
                    control.cancel();
                }
            })
            .unwrap_err();
        assert!(matches!(e, DownloadError::Cancelled));
        fx.engine.discard("test/mini", 3);
        assert_eq!(fx.engine.partial_bytes("test/mini", 3), 0);
    }

    #[test]
    fn a_damaged_file_is_fetched_again_then_from_the_mirror() {
        let fx = fixture();
        // Damaged twice on the site: the third fetch is the mirror's.
        fx.site.corrupt("w/test/mini/3/mini.ocwpkg", 50, 2);
        fx.engine
            .download(&fx.request(), &Control::default(), &mut |_| {})
            .unwrap();
        assert_eq!(fx.package_requests(&fx.site), 2);
        assert_eq!(fx.package_requests(&fx.mirror), 1);
        // Damaged everywhere: the error names the file and the source.
        let fx = fixture();
        fx.site.corrupt("w/test/mini/3/mini.ocwpkg", 50, 9);
        fx.mirror.corrupt("w/test/mini/3/mini.ocwpkg", 50, 9);
        let e = fx
            .engine
            .download(&fx.request(), &Control::default(), &mut |_| {})
            .unwrap_err()
            .to_string();
        assert!(e.contains("mini.ocwpkg") && e.contains("SHA-256"), "{e}");
        assert!(e.contains(&fx.mirror.url()), "{e}");
    }

    #[test]
    fn a_dead_site_falls_back_to_the_mirror() {
        let fx = fixture();
        // The manifest comes (a fresh site), then the site goes down.
        fx.site.fail_next(0, 503);
        let (text, _) = fx
            .engine
            .manifest(&fx.request(), &Control::default())
            .unwrap();
        assert!(text.contains("test/mini"));
        fx.site.set_down(true);
        let mut req = fx.request();
        req.mirrors.push((
            MANIFEST_FILE.into(),
            format!("{}/w/test/mini/3/manifest.json", fx.mirror.url()),
        ));
        let got = fx
            .engine
            .download(&req, &Control::default(), &mut |_| {})
            .unwrap();
        assert_eq!(got.downloaded, fx.pkg.len() as u64);
        assert_eq!(fx.package_requests(&fx.mirror), 1);
    }

    #[test]
    fn the_disk_check_and_the_size_caps() {
        let mut fx = fixture();
        fx.engine.free = Box::new(|_| Some(100_000_000));
        let e = fx
            .engine
            .download(&fx.request(), &Control::default(), &mut |_| {})
            .unwrap_err()
            .to_string();
        assert!(
            e.starts_with("not enough space: Fictional Valley needs"),
            "{e}"
        );
        assert_eq!(fx.package_requests(&fx.site), 0);
        // The catalogue said less than the manifest: refused.
        let fx = fixture();
        let mut req = fx.request();
        req.catalogue_size = Some(10);
        assert!(
            fx.engine
                .download(&req, &Control::default(), &mut |_| {})
                .is_err()
        );
        // Download on join above `worlds.ask_above_mb`: asked first, no
        // package byte fetched (spec 4.7.1).
        let fx = fixture();
        let mut req = fx.request();
        req.ask_above = Some(100_000);
        let e = fx
            .engine
            .download(&req, &Control::default(), &mut |_| {})
            .unwrap_err();
        assert!(matches!(&e, DownloadError::Ask { mb: 1, .. }), "{e}");
        assert_eq!(fx.package_requests(&fx.site), 0);
        req.ask_above = Some(10_000_000);
        fx.engine
            .download(&req, &Control::default(), &mut |_| {})
            .unwrap();
        // A server sending more bytes than the manifest says is cut off.
        let fx = fixture();
        fx.site.set_extra_bytes(".ocwpkg", 1000);
        fx.mirror.set_extra_bytes(".ocwpkg", 1000);
        let e = fx
            .engine
            .download(&fx.request(), &Control::default(), &mut |_| {})
            .unwrap_err()
            .to_string();
        assert!(e.contains("size") || e.contains("bytes"), "{e}");
    }

    #[test]
    fn unsigned_or_untrusted_worlds_are_never_installed() {
        let fx = fixture();
        let other = Engine::new(
            HttpConfig::fast(HostList::local_only()),
            WorldCache::new(fx.cache_dir.path().join("other")),
            TrustStore::default(),
            NOW,
        );
        assert!(matches!(
            other.download(&fx.request(), &Control::default(), &mut |_| {}),
            Err(DownloadError::Verify(_))
        ));
        assert_eq!(fx.package_requests(&fx.site), 0);
    }

    #[test]
    fn hosts_off_the_list_are_refused() {
        let fx = fixture();
        let mut e = Engine::new(
            HttpConfig::fast(HostList::builtin()),
            WorldCache::new(fx.cache_dir.path().to_path_buf()),
            fx.engine.trust.clone(),
            NOW,
        );
        e.tries_per_file = 1;
        let req = DownloadRequest {
            manifest_url: "https://worlds.example.org/w/manifest.json".into(),
            ..DownloadRequest::default()
        };
        let err = e
            .download(&req, &Control::default(), &mut |_| {})
            .unwrap_err()
            .to_string();
        assert!(err.contains("not a known download site"), "{err}");
    }

    #[test]
    fn progress_lines() {
        let p = Progress {
            done: 120_000_000,
            total: 542_000_000,
            speed: 6_100_000.0,
            ..Progress::default()
        };
        assert_eq!(p.line(), "120 of 542 MB (22 %), 6.1 MB/s, about 70 s left");
        assert_eq!(disk_needed(1_000_000_000), 1_300_000_000);
    }
}
