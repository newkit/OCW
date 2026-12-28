//! HTTP(S) for world downloads and streaming on the desktop (spec 4.7.1
//! *Security*, *Failure and retry*, *Mirrors*; 4.7.4 S-2):
//!
//! - **Pinned hosts** ([`HostList`]): only `https://` to the compiled list
//!   (the files site on the standard port 443, GitHub's release hosts, the
//!   preview's pages) and the hosts the user adds (`worlds.extra_hosts`);
//!   `http://` only to this computer (test servers). Redirects are
//!   followed by hand, each target checked against the list.
//! - **Ranges with `If-Range`**: the `ETag` of a file is remembered, and a
//!   range request carries it, so a file replaced on the server restarts
//!   instead of mixing two builds ([`HttpRangeFetch`]).
//! - **Back-off**: a source that does not answer (connection refused,
//!   10 s without an answer, 5xx) is *offline* for 2, 4, 8 … 60 s; in that
//!   time requests fail at once without touching the network, and the
//!   stream rides on what is cached ([`crate::stream::RangeFetch::online`]).
//! - **Mirrors** (4.7.1 Q4 (a)): a URL with a mirror (the GitHub release
//!   asset of the same bytes, from the catalogue) is fetched from there
//!   when the files site does not answer, answers 5xx, or a chunk failed
//!   its hash twice.
//! - **Privacy:** no cookies, no query strings added; the `User-Agent` is
//!   `OpenCyclingWorld/<version>` only.

use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::ops::Range;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::stream::{HttpResponse, RangeFetch};

/// The download hosts trusted without asking (spec 4.7.1 *Pinned hosts*).
pub const DEFAULT_HOSTS: &[&str] = &[
    "ocw-files.newk.it",
    "github.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
    "newkit.github.io",
];

/// The files site's world catalogue (spec 4.7.1; `worlds.catalogue =
/// "default"`).
pub const DEFAULT_CATALOGUE_URL: &str = "https://ocw-files.newk.it/worlds/catalogue.json";

/// The User-Agent of every request (spec 4.7.1 *Privacy*).
pub const USER_AGENT: &str = concat!("OpenCyclingWorld/", env!("CARGO_PKG_VERSION"));

/// The parts of a URL the host check needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UrlParts {
    pub scheme: String,
    /// Lower case, without the port.
    pub host: String,
    pub port: Option<u16>,
}

impl UrlParts {
    /// `scheme://host[:port]/…` (no user info, no IPv6 zone ids).
    pub fn parse(url: &str) -> Result<Self, String> {
        let (scheme, rest) = url
            .split_once("://")
            .ok_or_else(|| format!("{url}: not a URL"))?;
        let scheme = scheme.to_ascii_lowercase();
        let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
        if authority.is_empty() || authority.contains('@') {
            return Err(format!("{url}: no host, or a user name in the URL"));
        }
        let (host, port) = if let Some(v6) = authority.strip_prefix('[') {
            let (h, after) = v6
                .split_once(']')
                .ok_or_else(|| format!("{url}: bad host"))?;
            let port = match after.strip_prefix(':') {
                Some(p) => Some(p.parse().map_err(|_| format!("{url}: bad port"))?),
                None if after.is_empty() => None,
                None => return Err(format!("{url}: bad host")),
            };
            (format!("[{h}]"), port)
        } else {
            match authority.rsplit_once(':') {
                Some((h, p)) => (
                    h.to_string(),
                    Some(p.parse().map_err(|_| format!("{url}: bad port"))?),
                ),
                None => (authority.to_string(), None),
            }
        };
        Ok(Self {
            scheme,
            host: host.to_ascii_lowercase(),
            port,
        })
    }

    /// The port, or the scheme's default.
    pub fn effective_port(&self) -> u16 {
        self.port
            .unwrap_or(if self.scheme == "http" { 80 } else { 443 })
    }

    pub fn is_local(&self) -> bool {
        matches!(self.host.as_str(), "localhost" | "127.0.0.1" | "[::1]")
    }
}

/// The hosts downloads may come from (spec 4.7.1 *Pinned hosts*).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostList {
    /// `host` (port 443) or `host:port`, lower case.
    entries: Vec<String>,
}

impl Default for HostList {
    fn default() -> Self {
        Self::builtin()
    }
}

impl HostList {
    /// [`DEFAULT_HOSTS`].
    pub fn builtin() -> Self {
        Self {
            entries: DEFAULT_HOSTS.iter().map(|h| h.to_string()).collect(),
        }
    }

    /// No host at all (only this computer's test servers).
    pub fn local_only() -> Self {
        Self {
            entries: Vec::new(),
        }
    }

    /// Adds the hosts of `worlds.extra_hosts` (comma separated `host` or
    /// `host:port`; empty items ignored).
    pub fn with_extra(mut self, csv: &str) -> Self {
        for h in csv
            .split([',', ' '])
            .map(str::trim)
            .filter(|h| !h.is_empty())
        {
            let h = h.to_ascii_lowercase();
            if !self.entries.contains(&h) {
                self.entries.push(h);
            }
        }
        self
    }

    pub fn hosts(&self) -> &[String] {
        &self.entries
    }

    /// Whether `url` may be fetched: `https://` to a listed host (a
    /// listed host without a port means 443), or `http(s)://` to this
    /// computer (test servers).
    pub fn check(&self, url: &str) -> Result<(), String> {
        // An old catalogue entry may still name the port 44433 of our hosts.
        let u = UrlParts::parse(&crate::catalogue::drop_legacy_port(url))?;
        if u.is_local() && (u.scheme == "http" || u.scheme == "https") {
            return Ok(());
        }
        if u.scheme != "https" {
            return Err(format!(
                "{url}: only https:// is used for downloads (http:// only on this computer)"
            ));
        }
        let port = u.effective_port();
        let ok = self.entries.iter().any(|e| match e.rsplit_once(':') {
            Some((h, p)) => h == u.host && p.parse() == Ok(port),
            None => *e == u.host && port == 443,
        });
        if ok {
            Ok(())
        } else {
            Err(format!(
                "{url}: {} is not a known download site (worlds.extra_hosts adds one)",
                match u.port {
                    Some(p) => format!("{}:{p}", u.host),
                    None => u.host,
                }
            ))
        }
    }
}

/// How the client behaves.
#[derive(Debug, Clone)]
pub struct HttpConfig {
    pub hosts: HostList,
    /// No connection or no answer within this: the site is down (Q4: 10 s).
    pub answer_timeout: Duration,
    /// The back-off after failures (2, 4, 8 … 60 s; the last repeats).
    pub backoff: Vec<Duration>,
    pub max_redirects: u32,
    /// Set: nobody wants the answers any more ([`STOPPED`]; the desktop's
    /// cancelled load, spec 3.2.8). No request starts, and a body being
    /// read ends at its next piece.
    pub stop: Option<Arc<AtomicBool>>,
    /// Set: a load the rider did not press for, with what it may fetch.
    pub unasked: Option<Unasked>,
}

/// What a load may fetch before the rider asks for it (spec 3.2.8 stage
/// 10): so many bytes, or nothing. A request that would need more waits
/// until the rider asks ([`Unasked::ask`]) or [`HttpConfig::stop`] is set;
/// it never fails for it, so a load taken over goes on where it is.
#[derive(Debug, Clone)]
pub struct Unasked {
    asked: Arc<AtomicBool>,
    /// The bytes left, shared by all loads between two presses. `None`:
    /// only the files on this computer.
    left: Option<Arc<AtomicU64>>,
}

impl Unasked {
    /// Fetches what `left` (bytes) still allows.
    pub fn at_most(left: Arc<AtomicU64>) -> Self {
        Self {
            asked: Arc::default(),
            left: Some(left),
        }
    }

    /// Reads only what is on this computer.
    pub fn files_only() -> Self {
        Self {
            asked: Arc::default(),
            left: None,
        }
    }

    /// The rider asked for it: no limit any more.
    pub fn ask(&self) {
        self.asked.store(true, Ordering::Relaxed);
    }

    pub fn asked(&self) -> bool {
        self.asked.load(Ordering::Relaxed)
    }

    /// Whether the small files are read as kept here instead of asked for
    /// again (`latest`, the manifests).
    pub fn reads_kept(&self) -> bool {
        self.left.is_none() && !self.asked()
    }

    fn pay(&self, bytes: u64) -> bool {
        self.asked()
            || self.left.as_ref().is_some_and(|l| {
                l.try_update(Ordering::Relaxed, Ordering::Relaxed, |n| {
                    n.checked_sub(bytes)
                })
                .is_ok()
            })
    }

    /// Waits until `bytes` may be fetched.
    fn wait(&self, bytes: u64, config: &HttpConfig) -> Result<(), NetError> {
        while !self.pay(bytes) {
            if config.stopped() {
                return Err(NetError::Refused(STOPPED.into()));
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        Ok(())
    }
}

/// What a request answers once [`HttpConfig::stop`] is set.
pub const STOPPED: &str = "stopped";

impl Default for HttpConfig {
    fn default() -> Self {
        Self {
            hosts: HostList::builtin(),
            answer_timeout: Duration::from_secs(10),
            backoff: crate::retry::BACKOFF_S
                .into_iter()
                .map(Duration::from_secs)
                .collect(),
            max_redirects: 5,
            stop: None,
            unasked: None,
        }
    }
}

impl HttpConfig {
    /// Fast back-offs for tests (ms instead of seconds). The answer
    /// timeout is long: a test server that is down closes the connection
    /// at once, and one on a busy machine may need seconds to answer.
    pub fn fast(hosts: HostList) -> Self {
        Self {
            hosts,
            answer_timeout: Duration::from_secs(60),
            backoff: vec![Duration::from_millis(50), Duration::from_millis(100)],
            max_redirects: 5,
            stop: None,
            unasked: None,
        }
    }

    fn stopped(&self) -> bool {
        self.stop
            .as_ref()
            .is_some_and(|s| s.load(Ordering::Relaxed))
    }
}

/// A body that ends with [`STOPPED`] once `stop` is set.
struct UntilStopped<R> {
    body: R,
    stop: Arc<AtomicBool>,
}

impl<R: Read> Read for UntilStopped<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.stop.load(Ordering::Relaxed) {
            return Err(std::io::Error::other(STOPPED));
        }
        self.body.read(buf)
    }
}

/// Why a request failed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum NetError {
    /// No answer (refused, timed out, reset) or a 5xx: the site is down
    /// or the network is gone. Retried after the back-off.
    #[error("{0}")]
    Down(String),
    /// Not allowed (a host off the list, a redirect to one, a bad URL).
    #[error("{0}")]
    Refused(String),
    /// An answer that is not what was asked for (404, 416 …).
    #[error("{0}: HTTP status {1}")]
    Status(String, u16),
    /// The file changed on the server since its `ETag` was seen (a range
    /// with `If-Range` got the whole new file): start the file again.
    #[error("{0}: the file changed on the server")]
    Changed(String),
}

impl NetError {
    pub fn is_down(&self) -> bool {
        matches!(self, Self::Down(_))
    }
}

/// An answer, its body still to be read.
pub struct Answer {
    pub status: u16,
    pub etag: Option<String>,
    /// For 206: the first byte (`Content-Range`).
    pub range_start: Option<u64>,
    /// The body's length, when the server says it.
    pub len: Option<u64>,
    /// The final URL (after redirects).
    pub url: String,
    pub body: Box<dyn Read + Send>,
}

/// The agent all requests go through (no cookies, no redirects by itself).
pub fn agent(config: &HttpConfig) -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_connect(Some(config.answer_timeout))
        .timeout_recv_response(Some(config.answer_timeout))
        .http_status_as_error(false)
        .max_redirects(0)
        .user_agent(USER_AGENT)
        .build()
        .into()
}

/// One GET with the host checks, the redirects (each target checked),
/// `Range: bytes=FROM-[END]` and `If-Range` when given. 5xx and transport
/// errors are [`NetError::Down`].
pub fn request(
    agent: &ureq::Agent,
    config: &HttpConfig,
    url: &str,
    range: Option<Range<u64>>,
    open_end: bool,
    if_range: Option<&str>,
) -> Result<Answer, NetError> {
    send(agent, config, url, range, open_end, if_range, None)
}

/// A whole file, only if it changed: `If-None-Match` with `etag` (304: it
/// did not), revalidated by every cache on the way.
pub fn request_if_changed(
    agent: &ureq::Agent,
    config: &HttpConfig,
    url: &str,
    etag: Option<&str>,
) -> Result<Answer, NetError> {
    send(agent, config, url, None, false, None, Some(etag))
}

fn send(
    agent: &ureq::Agent,
    config: &HttpConfig,
    url: &str,
    range: Option<Range<u64>>,
    open_end: bool,
    if_range: Option<&str>,
    if_changed: Option<Option<&str>>,
) -> Result<Answer, NetError> {
    let mut url = url.to_string();
    for _ in 0..=config.max_redirects {
        if config.stopped() {
            return Err(NetError::Refused(STOPPED.into()));
        }
        config.hosts.check(&url).map_err(NetError::Refused)?;
        // Never a compressed body: a CDN (GitHub Pages) compresses on the
        // fly and then answers a range request with `Content-Range` of
        // the compressed size and a piece of a gzip stream, which the
        // client cannot unpack ("incomplete deflate stream"; found on
        // the first real join, spec 4.7.4 *Stream on join*).
        let mut req = agent.get(&url).header("Accept-Encoding", "identity");
        if let Some(r) = &range {
            let h = if open_end {
                format!("bytes={}-", r.start)
            } else {
                format!("bytes={}-{}", r.start, r.end.saturating_sub(1))
            };
            req = req.header("Range", h);
            if let Some(tag) = if_range {
                req = req.header("If-Range", tag);
            }
        }
        if let Some(tag) = if_changed {
            req = req.header("Cache-Control", "no-cache");
            if let Some(tag) = tag {
                req = req.header("If-None-Match", tag);
            }
        }
        let resp = req
            .call()
            .map_err(|e| NetError::Down(format!("{url}: {e}")))?;
        let status = resp.status().as_u16();
        let header = |name: &str| {
            resp.headers()
                .get(name)
                .and_then(|v| v.to_str().ok())
                .map(str::to_string)
        };
        if (300..400).contains(&status) && status != 304 {
            let to = header("location").ok_or_else(|| NetError::Status(url.clone(), status))?;
            url = absolute(&url, &to);
            continue;
        }
        if status >= 500 {
            return Err(NetError::Down(format!("{url}: HTTP status {status}")));
        }
        let etag = header("etag");
        let len = header("content-length").and_then(|v| v.parse().ok());
        let range_start = header("content-range").and_then(|v| content_range_start(&v));
        let body = resp.into_body().into_reader();
        return Ok(Answer {
            status,
            etag,
            range_start,
            len,
            url,
            body: match &config.stop {
                Some(stop) => Box::new(UntilStopped {
                    body,
                    stop: stop.clone(),
                }),
                None => Box::new(body),
            },
        });
    }
    Err(NetError::Refused(format!("{url}: too many redirects")))
}

/// `Location` against the URL it came from.
fn absolute(base: &str, location: &str) -> String {
    if location.contains("://") {
        return location.to_string();
    }
    let (scheme, rest) = base.split_once("://").unwrap_or(("https", base));
    let host = rest.split('/').next().unwrap_or("");
    if location.starts_with('/') {
        format!("{scheme}://{host}{location}")
    } else {
        crate::stream::sibling_url(base, location)
    }
}

/// `bytes 100-199/200` → 100.
pub fn content_range_start(v: &str) -> Option<u64> {
    v.trim()
        .strip_prefix("bytes ")?
        .split('-')
        .next()?
        .trim()
        .parse()
        .ok()
}

/// The source's health (spec 4.7.4: online, or offline until a time).
#[derive(Debug, Default)]
struct Health {
    failures: u32,
    retry_at: Option<Instant>,
    last_error: Option<String>,
}

/// Range requests for the stream (spec 4.7.4 S-2): [`RangeFetch`] over
/// [`request`] with the remembered `ETag`s, the back-off and the mirrors.
pub struct HttpRangeFetch {
    agent: ureq::Agent,
    config: HttpConfig,
    etags: Mutex<HashMap<String, String>>,
    /// The sizes known of whole files ([`RangeFetch::sized`]).
    sizes: Mutex<HashMap<String, u64>>,
    /// (prefix of a URL, the same file's prefix elsewhere).
    mirrors: Mutex<Vec<(String, String)>>,
    /// URLs whose chunks failed their hash twice: served by the mirror.
    damaged: Mutex<HashSet<String>>,
    health: Mutex<Health>,
    /// Bytes received and requests made.
    pub received: AtomicU64,
    pub requests: AtomicU64,
    /// Requests answered by a mirror.
    pub mirrored: AtomicU64,
}

/// The trace never contains an address, object name, query or error text.
#[cfg(feature = "ocw-diagnostics")]
fn resource_kind(url: &str, range: bool) -> &'static str {
    let path = url.split(['?', '#']).next().unwrap_or_default();
    if path.contains("/supers/") {
        "super"
    } else if path.contains("/manifests/") {
        "square"
    } else if path.contains("/objects/") {
        if range { "object_range" } else { "object" }
    } else if path.contains("/versions/")
        || path.ends_with("/root.json")
        || path.ends_with("/latest")
    {
        "root"
    } else {
        "other"
    }
}

impl HttpRangeFetch {
    pub fn new(config: HttpConfig) -> Self {
        Self {
            agent: agent(&config),
            config,
            etags: Mutex::default(),
            sizes: Mutex::default(),
            mirrors: Mutex::default(),
            damaged: Mutex::default(),
            health: Mutex::default(),
            received: AtomicU64::new(0),
            requests: AtomicU64::new(0),
            mirrored: AtomicU64::new(0),
        }
    }

    pub fn config(&self) -> &HttpConfig {
        &self.config
    }

    /// URLs starting with `prefix` are also served under `alt` + the rest
    /// (a whole URL for one file: a GitHub release asset).
    pub fn add_mirror(&self, prefix: &str, alt: &str) {
        self.mirrors
            .lock()
            .expect("not poisoned")
            .push((prefix.into(), alt.into()));
    }

    fn mirror_of(&self, url: &str) -> Option<String> {
        self.mirrors
            .lock()
            .expect("not poisoned")
            .iter()
            .find_map(|(p, alt)| {
                url.strip_prefix(p.as_str())
                    .map(|rest| format!("{alt}{rest}"))
            })
    }

    /// The last failure, while offline.
    pub fn last_error(&self) -> Option<String> {
        let h = self.health.lock().expect("not poisoned");
        h.retry_at.and(h.last_error.clone())
    }

    /// Lets the next request try the network at once (the app's *Try
    /// again*; tests).
    pub fn retry_now(&self) {
        let mut h = self.health.lock().expect("not poisoned");
        if h.retry_at.is_some() {
            h.retry_at = Some(Instant::now());
        }
    }

    fn mark_ok(&self) {
        let mut h = self.health.lock().expect("not poisoned");
        h.failures = 0;
        h.retry_at = None;
        h.last_error = None;
    }

    fn mark_down(&self, e: &str) {
        let mut h = self.health.lock().expect("not poisoned");
        h.failures += 1;
        let i = (h.failures as usize - 1).min(self.config.backoff.len().saturating_sub(1));
        let wait = self
            .config
            .backoff
            .get(i)
            .copied()
            .unwrap_or(Duration::from_secs(60));
        h.retry_at = Some(Instant::now() + wait);
        h.last_error = Some(e.to_string());
    }

    /// Whether the back-off holds requests back now.
    fn waiting(&self) -> Option<String> {
        let h = self.health.lock().expect("not poisoned");
        match h.retry_at {
            Some(t) if Instant::now() < t => Some(h.last_error.clone().unwrap_or_default()),
            _ => None,
        }
    }

    fn fetch_one(&self, url: &str, range: Option<Range<u64>>) -> Result<HttpResponse, NetError> {
        #[cfg(feature = "ocw-diagnostics")]
        if let Some(recording) = ocw_diagnostics::attached() {
            let start = Instant::now();
            let ranged = range.is_some();
            let mut headers = None;
            let result = self.read_one(url, range, |status| {
                headers = Some((status, start.elapsed().as_micros()));
            });
            let elapsed = start.elapsed().as_micros();
            recording.event(
                "world_http",
                serde_json::json!({
                    "resource": resource_kind(url, ranged), "range": ranged,
                    "status": headers.map(|h| h.0), "headers_us": headers.map(|h| h.1),
                    "elapsed_us": elapsed,
                    "bytes": result.as_ref().ok().map(|r| r.body.len()),
                    "ok": result.as_ref().is_ok_and(|r| (200..300).contains(&r.status)),
                }),
            );
            return result;
        }
        self.read_one(url, range, |_| {})
    }

    fn read_one(
        &self,
        url: &str,
        range: Option<Range<u64>>,
        headers: impl FnOnce(u16),
    ) -> Result<HttpResponse, NetError> {
        self.requests.fetch_add(1, Ordering::Relaxed);
        let tag = range
            .as_ref()
            .and_then(|_| self.etags.lock().expect("not poisoned").get(url).cloned());
        let limit = match &range {
            Some(r) => r.end - r.start,
            None => crate::stream::MAX_BLOCK_BYTES,
        };
        let ask = || {
            request(
                &self.agent,
                &self.config,
                url,
                range.clone(),
                false,
                tag.as_deref(),
            )
        };
        let unasked = self.config.unasked.as_ref().filter(|u| !u.asked());
        let known = match range {
            Some(_) => Some(limit),
            None => self.sizes.lock().expect("not poisoned").remove(url),
        };
        if let Some(u) = unasked {
            u.wait(known.unwrap_or(0), &self.config)?;
        }
        let mut a = ask()?;
        // (Of the small lists only the answer says how long they are.)
        if let Some(u) = unasked
            && known.is_none()
            && !u.pay(a.len.unwrap_or(limit))
        {
            drop(a);
            u.wait(u64::MAX, &self.config)?;
            a = ask()?;
        }
        headers(a.status);
        if let Some(t) = &a.etag {
            self.etags
                .lock()
                .expect("not poisoned")
                .insert(url.into(), t.clone());
        }
        if range.is_some() && a.status == 200 {
            // A range answered with the whole file: it changed (If-Range)
            // or the server ignores ranges – never read a whole package
            // for one chunk.
            self.etags.lock().expect("not poisoned").remove(url);
            return Err(NetError::Changed(url.into()));
        }
        let mut body = Vec::new();
        a.body
            .by_ref()
            .take(limit + 1)
            .read_to_end(&mut body)
            .map_err(|e| NetError::Down(format!("{url}: {e}")))?;
        if body.len() as u64 > limit {
            return Err(NetError::Refused(if range.is_some() {
                format!("{url}: more bytes than asked for (cut off)")
            } else {
                format!(
                    "{url}: larger than the {} MB limit for a whole file (cut off)",
                    crate::stream::MAX_BLOCK_BYTES >> 20
                )
            }));
        }
        self.received
            .fetch_add(body.len() as u64, Ordering::Relaxed);
        Ok(HttpResponse {
            status: a.status,
            body,
        })
    }

    /// GET with the back-off and the mirror (blocking).
    pub fn get_blocking(
        &self,
        url: &str,
        range: Option<Range<u64>>,
    ) -> Result<HttpResponse, String> {
        if let Some(e) = self.waiting() {
            return Err(format!("offline ({e}); trying again shortly"));
        }
        let mirror = self.mirror_of(url);
        let use_mirror = self.damaged.lock().expect("not poisoned").contains(url);
        if use_mirror && let Some(m) = &mirror {
            self.mirrored.fetch_add(1, Ordering::Relaxed);
            return self.fetch_one(m, range).map_err(|e| e.to_string());
        }
        match self.fetch_one(url, range.clone()) {
            Ok(r) => {
                self.mark_ok();
                Ok(r)
            }
            Err(e) if e.is_down() => match &mirror {
                Some(m) => match self.fetch_one(m, range) {
                    Ok(r) => {
                        self.mirrored.fetch_add(1, Ordering::Relaxed);
                        self.mark_ok();
                        Ok(r)
                    }
                    Err(e2) => {
                        let msg = format!("{e}; mirror: {e2}");
                        if e2.is_down() {
                            self.mark_down(&msg);
                        }
                        Err(msg)
                    }
                },
                None => {
                    self.mark_down(&e.to_string());
                    Err(e.to_string())
                }
            },
            Err(e) => Err(e.to_string()),
        }
    }
}

impl RangeFetch for HttpRangeFetch {
    async fn get(&self, url: &str, range: Option<Range<u64>>) -> Result<HttpResponse, String> {
        self.get_blocking(url, range)
    }

    fn online(&self) -> bool {
        self.waiting().is_none()
    }

    fn reachable(&self) -> bool {
        self.health.lock().expect("not poisoned").failures == 0
    }

    fn sized(&self, url: &str, bytes: u64) {
        if self.config.unasked.is_some() {
            (self.sizes.lock().expect("not poisoned")).insert(url.into(), bytes);
        }
    }

    fn damaged(&self, url: &str) -> bool {
        if self.mirror_of(url).is_none() {
            return false;
        }
        self.damaged
            .lock()
            .expect("not poisoned")
            .insert(url.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::serve::RangeServer;

    #[test]
    #[cfg(feature = "ocw-diagnostics")]
    fn diagnostics_only_name_the_class_of_world_data() {
        assert_eq!(
            resource_kind("https://example.test/earth/versions/1.json", false),
            "root"
        );
        assert_eq!(
            resource_kind("https://example.test/supers/abc.json", false),
            "super"
        );
        assert_eq!(
            resource_kind("https://example.test/manifests/abc.json", false),
            "square"
        );
        assert_eq!(
            resource_kind("https://example.test/objects/ab/abcdef?private", true),
            "object_range"
        );
        assert_eq!(
            resource_kind("https://example.test/objects/ab/abcdef", false),
            "object"
        );
        assert_eq!(
            resource_kind("https://example.test/x?where=/objects/abc", true),
            "other"
        );
    }

    /// Spec 3.2.8 stage 10: a load nobody pressed for fetches at most what
    /// it may, over all its requests and all such loads together; what
    /// needs more waits for the press or the stop, and never fails.
    #[test]
    fn an_unasked_load_waits_with_what_is_too_much() {
        let site = RangeServer::memory([("a".to_string(), vec![7u8; 1000])]);
        let url = format!("{}/a", site.url());
        let left = Arc::new(AtomicU64::new(1500));
        let load = || {
            let (unasked, stop) = (Unasked::at_most(left.clone()), Arc::<AtomicBool>::default());
            let h = Arc::new(HttpRangeFetch::new(HttpConfig {
                unasked: Some(unasked.clone()),
                stop: Some(stop.clone()),
                ..HttpConfig::fast(HostList::local_only())
            }));
            (h, unasked, stop)
        };
        let waits = |h: &Arc<HttpRangeFetch>, range: Option<Range<u64>>| {
            let (h, url) = (h.clone(), url.clone());
            let t = std::thread::spawn(move || h.get_blocking(&url, range));
            std::thread::sleep(Duration::from_millis(150));
            assert!(!t.is_finished(), "it waits");
            t
        };
        let (h, unasked, _) = load();
        assert_eq!(h.get_blocking(&url, None).unwrap().body.len(), 1000);
        assert_eq!(h.get_blocking(&url, Some(0..400)).unwrap().body.len(), 400);
        // (A whole file of a known size is not even begun.)
        let before = site.log().len();
        h.sized(&url, 1000);
        let (part, whole) = (waits(&h, Some(0..101)), waits(&h, None));
        assert_eq!(site.log().len(), before);
        assert_eq!(h.received.load(Ordering::Relaxed), 1400);
        // Another load has no more of its own.
        let (other, _, stop) = load();
        let t = waits(&other, Some(0..101));
        stop.store(true, Ordering::Relaxed);
        assert!(t.join().unwrap().unwrap_err().contains(STOPPED));
        assert!(other.online(), "a stop is no outage");
        unasked.ask();
        assert_eq!(part.join().unwrap().unwrap().body.len(), 101);
        assert_eq!(whole.join().unwrap().unwrap().body.len(), 1000);
        // Only this computer's files: not one request.
        let before = site.log().len();
        let files = Arc::new(HttpRangeFetch::new(HttpConfig {
            unasked: Some(Unasked::files_only()),
            ..HttpConfig::fast(HostList::local_only())
        }));
        let t = waits(&files, None);
        assert_eq!(site.log().len(), before);
        files.config().unasked.as_ref().unwrap().ask();
        assert_eq!(t.join().unwrap().unwrap().body.len(), 1000);
    }

    /// A request never accepts a compressed body: GitHub Pages answers a
    /// ranged request that accepts gzip with a gzip piece the client
    /// cannot unpack (the production join streaming from the mirror
    /// failed with "incomplete deflate stream").
    #[test]
    fn requests_ask_for_an_uncompressed_body() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = std::thread::spawn(move || {
            let (mut c, _) = listener.accept().unwrap();
            let mut buf = [0u8; 2048];
            let n = c.read(&mut buf).unwrap();
            c.write_all(b"HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-1/10\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok")
                .unwrap();
            String::from_utf8_lossy(&buf[..n]).to_ascii_lowercase()
        });
        let cfg = HttpConfig::default();
        let mut a = request(
            &agent(&cfg),
            &cfg,
            &format!("http://127.0.0.1:{port}/x.ocwpkg"),
            Some(0..2),
            false,
            None,
        )
        .unwrap();
        let mut body = String::new();
        a.body.read_to_string(&mut body).unwrap();
        assert_eq!((a.status, body.as_str()), (206, "ok"));
        let head = seen.join().unwrap();
        assert!(head.contains("accept-encoding: identity"), "{head}");
        assert!(head.contains("range: bytes=0-1"), "{head}");
    }

    #[test]
    fn only_pinned_hosts_and_local_test_servers() {
        let h = HostList::builtin();
        assert!(
            h.check("https://ocw-files.newk.it/worlds/catalogue.json")
                .is_ok()
        );
        // The files site on another port, or over http: refused.
        assert!(h.check("https://ocw-files.newk.it:8443/worlds/x").is_err());
        assert!(h.check("http://ocw-files.newk.it/x").is_err());
        assert!(
            h.check("https://github.com/newkit/OCW/releases/download/v1/a")
                .is_ok()
        );
        assert!(
            h.check("https://worlds.example.org/w/manifest.json")
                .is_err()
        );
        assert!(h.check("https://user@github.com/x").is_err());
        assert!(h.check("ftp://github.com/x").is_err());
        // This computer, any port, http or https.
        for u in [
            "http://127.0.0.1:8080/w",
            "http://localhost/w",
            "http://[::1]:9/w",
        ] {
            assert!(h.check(u).is_ok(), "{u}");
        }
        let extra = HostList::builtin().with_extra("Worlds.Example.org, files.example.net:8443");
        assert!(extra.check("https://worlds.example.org/w").is_ok());
        assert!(extra.check("https://files.example.net:8443/w").is_ok());
        assert!(extra.check("https://files.example.net/w").is_err());
        let u = UrlParts::parse("https://ocw-files.newk.it/worlds/").unwrap();
        assert_eq!((u.host.as_str(), u.port), ("ocw-files.newk.it", None));
        assert!(
            h.check("https://ocw-files.newk.it:44433/worlds/catalogue.json")
                .is_ok(),
            "an old catalogue entry with the old port"
        );
    }

    fn files() -> Vec<(String, Vec<u8>)> {
        vec![
            ("w/a.bin".into(), (0..=255u8).cycle().take(5000).collect()),
            ("w/b.txt".into(), b"hello".to_vec()),
        ]
    }

    #[test]
    fn ranges_carry_if_range_and_a_changed_file_restarts() {
        let srv = RangeServer::memory(files());
        let f = HttpRangeFetch::new(HttpConfig::fast(HostList::local_only()));
        let url = format!("{}/w/a.bin", srv.url());
        let r = f.get_blocking(&url, Some(100..200)).unwrap();
        assert_eq!(r.status, 206);
        assert_eq!(r.body.len(), 100);
        assert_eq!(r.body[0], 100);
        // The second range sends the ETag it saw.
        f.get_blocking(&url, Some(200..300)).unwrap();
        let log = srv.log();
        assert!(log[0].if_range.is_none());
        assert!(log[1].if_range.is_some());
        // The file changes on the server: the If-Range range gets the
        // whole file (200), which is refused, not read.
        srv.put("w/a.bin", vec![7u8; 6000]);
        let e = f.get_blocking(&url, Some(300..400)).unwrap_err();
        assert!(e.contains("changed on the server"), "{e}");
        // Afterwards the new file's ranges come (a fresh ETag).
        let r = f.get_blocking(&url, Some(300..400)).unwrap();
        assert_eq!(r.body, vec![7u8; 100]);
        assert!(f.online());
    }

    #[test]
    fn a_dead_site_is_offline_with_back_off_and_comes_back() {
        let srv = RangeServer::memory(files());
        let f = HttpRangeFetch::new(HttpConfig::fast(HostList::local_only()));
        let url = format!("{}/w/b.txt", srv.url());
        assert_eq!(f.get_blocking(&url, None).unwrap().body, b"hello");
        srv.set_down(true);
        assert!(f.get_blocking(&url, None).is_err());
        assert!(!f.online());
        // Within the back-off: no request reaches the server.
        let before = srv.log().len();
        let e = f.get_blocking(&url, None).unwrap_err();
        assert!(e.starts_with("offline"), "{e}");
        assert_eq!(srv.log().len(), before);
        // A 503 counts as down too.
        srv.set_down(false);
        srv.fail_next(1, 503);
        f.retry_now();
        assert!(f.get_blocking(&url, None).is_err());
        assert!(!f.online());
        // Its back-off over, it may try again, but it is not reachable
        // until an answer comes (the ride stays in the cached area).
        f.retry_now();
        assert!(f.online() && !f.reachable());
        assert_eq!(f.get_blocking(&url, None).unwrap().body, b"hello");
        assert!(f.online() && f.reachable());
    }

    #[test]
    fn the_mirror_serves_when_the_site_is_down_or_damaged() {
        let site = RangeServer::memory(files());
        let mirror = RangeServer::memory(files());
        let f = HttpRangeFetch::new(HttpConfig::fast(HostList::local_only()));
        f.add_mirror(
            &format!("{}/w/", site.url()),
            &format!("{}/w/", mirror.url()),
        );
        let url = format!("{}/w/a.bin", site.url());
        site.set_down(true);
        let r = f.get_blocking(&url, Some(0..10)).unwrap();
        assert_eq!(r.body, (0..10u8).collect::<Vec<_>>());
        assert_eq!(f.mirrored.load(Ordering::Relaxed), 1);
        assert!(f.online());
        // Twice damaged: the mirror from then on.
        site.set_down(false);
        assert!(f.damaged(&url));
        f.get_blocking(&url, Some(0..10)).unwrap();
        assert_eq!(f.mirrored.load(Ordering::Relaxed), 2);
        // Without a mirror nothing changes.
        assert!(!f.damaged("http://127.0.0.1:1/x"));
    }

    /// Stopped (the rider cancelled the load): no request goes out any
    /// more, also to no mirror, a body being read ends, and the source does
    /// not count as offline.
    #[test]
    fn a_stopped_source_asks_for_nothing_more() {
        let srv = RangeServer::memory(files());
        let stop = Arc::new(AtomicBool::new(false));
        let cfg = HttpConfig {
            stop: Some(stop.clone()),
            ..HttpConfig::fast(HostList::local_only())
        };
        let url = format!("{}/w/b.txt", srv.url());
        let mut open = request(&agent(&cfg), &cfg, &url, None, false, None).unwrap();
        let f = HttpRangeFetch::new(cfg);
        f.add_mirror(&format!("{}/w/", srv.url()), &format!("{}/w/", srv.url()));
        assert_eq!(f.get_blocking(&url, None).unwrap().body, b"hello");
        let asked = srv.log().len();
        stop.store(true, Ordering::Relaxed);
        assert_eq!(f.get_blocking(&url, None).unwrap_err(), STOPPED);
        let e = open.body.read_to_end(&mut Vec::new()).unwrap_err();
        assert_eq!(e.to_string(), STOPPED);
        assert_eq!(srv.log().len(), asked);
        assert!(f.online());
    }

    #[test]
    fn redirects_only_to_listed_hosts() {
        let srv = RangeServer::memory(files());
        srv.redirect("w/away", "https://worlds.example.org/w/a.bin");
        srv.redirect("w/here", "/w/b.txt");
        let f = HttpRangeFetch::new(HttpConfig::fast(HostList::local_only()));
        let e = f
            .get_blocking(&format!("{}/w/away", srv.url()), None)
            .unwrap_err();
        assert!(e.contains("not a known download site"), "{e}");
        // Refused is not "offline".
        assert!(f.online());
        let r = f
            .get_blocking(&format!("{}/w/here", srv.url()), None)
            .unwrap();
        assert_eq!(r.body, b"hello");
    }

    #[test]
    fn a_server_sending_more_than_asked_is_cut_off() {
        let srv = RangeServer::memory(files());
        srv.set_extra_bytes("", 50);
        let f = HttpRangeFetch::new(HttpConfig::fast(HostList::local_only()));
        let e = f
            .get_blocking(&format!("{}/w/a.bin", srv.url()), Some(0..100))
            .unwrap_err();
        assert!(e.contains("more bytes than asked"), "{e}");
    }

    /// A graph block between the old 16 MB cap and the 64 MB block limit
    /// loads; one over the limit is refused with a clear message.
    #[test]
    fn a_block_over_16_mb_loads_and_one_over_64_mb_is_refused() {
        use crate::stream::{MAX_BLOCK_BYTES, MAX_MANIFEST_BYTES};
        assert_eq!(MAX_MANIFEST_BYTES, 16 << 20);
        assert_eq!(MAX_BLOCK_BYTES, 64 << 20);
        let big = vec![7u8; 34 << 20];
        let huge = vec![7u8; (MAX_BLOCK_BYTES + 1) as usize];
        let srv = RangeServer::memory([
            ("w/big.ocwblock".to_string(), big.clone()),
            ("w/huge.ocwblock".to_string(), huge),
        ]);
        let f = HttpRangeFetch::new(HttpConfig::fast(HostList::local_only()));
        let r = f
            .get_blocking(&format!("{}/w/big.ocwblock", srv.url()), None)
            .unwrap();
        assert_eq!(r.body.len(), big.len());
        let e = f
            .get_blocking(&format!("{}/w/huge.ocwblock", srv.url()), None)
            .unwrap_err();
        assert!(e.contains("64 MB limit"), "{e}");
    }

    #[test]
    fn a_manifest_is_still_capped_at_16_mb() {
        let text = " ".repeat((crate::stream::MAX_MANIFEST_BYTES + 1) as usize);
        let e = crate::stream::accept_manifest(
            &text,
            &ocw_world::manifest::TrustStore::default(),
            ocw_world::manifest::UnsignedPolicy::Warn,
            0,
        )
        .unwrap_err();
        assert!(e.to_string().contains("too large"), "{e}");
    }

    /// The files server answers a range with 206 and the part (what a
    /// block fetched in parts relies on, also `world-builder serve`'s).
    #[test]
    fn a_block_over_loopback_comes_in_parts() {
        let data: Vec<u8> = (0..30usize << 20).map(|i| (i % 253) as u8).collect();
        let srv = RangeServer::memory([("w/b.ocwblock".to_string(), data.clone())]);
        let f = HttpRangeFetch::new(HttpConfig::fast(HostList::local_only()));
        let url = format!("{}/w/b.ocwblock", srv.url());
        let got = crate::stream::cache::ready(crate::stream::grid::get_block(
            &f,
            &url,
            data.len() as u64,
        ))
        .unwrap();
        assert!(got == data);
        let log = srv.log();
        assert_eq!(log.len(), 8, "{log:?}");
        assert!(log.iter().all(|l| l.status == 206 && l.range.is_some()));
    }
}
