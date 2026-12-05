//! A small HTTP/1.1 file server with byte ranges (spec 4.7.1 *Tests*,
//! 4.7.4 *Tests*: "a local range server"): what the files site's Caddy
//! answers – `206` with `Content-Range`, `416`, `ETag` and `If-Range`, the
//! CORS headers of `worlds/` – for the tests and for app runs on a build
//! machine (`world-builder serve DIR`). It can be told to go down (the
//! network cut mid-ride), to answer 5xx, to damage a byte, to redirect, to
//! send more bytes than asked for, or to answer slowly. Never for the
//! public: no TLS, one thread per connection, `Connection: close`.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// One request as the server saw it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Logged {
    pub path: String,
    pub range: Option<String>,
    pub if_range: Option<String>,
    pub status: u16,
    pub bytes: u64,
}

enum Files {
    Memory(Mutex<BTreeMap<String, (Vec<u8>, u64)>>),
    Dir(PathBuf),
}

#[derive(Default)]
struct Control {
    down: AtomicBool,
    fail_count: AtomicU32,
    fail_status: AtomicU16,
    extra_bytes: AtomicU64,
    /// Only for paths ending with this (empty: every path).
    extra_for: Mutex<String>,
    delay_ms: AtomicU64,
    stop: AtomicBool,
    /// (path, absolute offset) → times left.
    corrupt: Mutex<BTreeMap<(String, u64), u32>>,
    redirects: Mutex<BTreeMap<String, String>>,
    log: Mutex<Vec<Logged>>,
    generation: AtomicU64,
}

/// The server; stops when dropped.
pub struct RangeServer {
    addr: SocketAddr,
    files: Arc<Files>,
    ctl: Arc<Control>,
}

impl RangeServer {
    /// Serves `files` (path without the leading `/` → bytes) on
    /// 127.0.0.1 at a free port.
    pub fn memory(files: impl IntoIterator<Item = (String, Vec<u8>)>) -> Self {
        let map = files.into_iter().map(|(k, v)| (k, (v, 0))).collect();
        Self::start(Files::Memory(Mutex::new(map)), "127.0.0.1:0").expect("a local port")
    }

    /// Serves the folder `root` at `bind` (`127.0.0.1:8090`).
    pub fn dir(root: &Path, bind: &str) -> Result<Self, String> {
        Self::start(Files::Dir(root.to_path_buf()), bind)
    }

    fn start(files: Files, bind: &str) -> Result<Self, String> {
        let listener = TcpListener::bind(bind).map_err(|e| format!("{bind}: {e}"))?;
        let addr = listener.local_addr().map_err(|e| e.to_string())?;
        let files = Arc::new(files);
        let ctl = Arc::new(Control::default());
        let (f, c) = (files.clone(), ctl.clone());
        std::thread::Builder::new()
            .name("ocw-range-server".into())
            .spawn(move || {
                for stream in listener.incoming() {
                    if c.stop.load(Ordering::Relaxed) {
                        break;
                    }
                    let Ok(stream) = stream else { continue };
                    let (f, c) = (f.clone(), c.clone());
                    let _ = std::thread::Builder::new()
                        .name("ocw-range-conn".into())
                        .spawn(move || handle(stream, &f, &c));
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(Self { addr, files, ctl })
    }

    /// `http://127.0.0.1:PORT`.
    pub fn url(&self) -> String {
        format!("http://{}", self.addr)
    }

    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    /// Every request so far.
    pub fn log(&self) -> Vec<Logged> {
        self.ctl.log.lock().expect("not poisoned").clone()
    }

    /// Bytes of bodies sent so far.
    pub fn served_bytes(&self) -> u64 {
        self.log().iter().map(|l| l.bytes).sum()
    }

    /// Replaces or adds a file (memory servers; its ETag changes).
    pub fn put(&self, path: &str, bytes: Vec<u8>) {
        if let Files::Memory(m) = &*self.files {
            let g = self.ctl.generation.fetch_add(1, Ordering::Relaxed) + 1;
            m.lock()
                .expect("not poisoned")
                .insert(path.into(), (bytes, g));
        }
    }

    /// Down: connections are closed without an answer (the network cut).
    pub fn set_down(&self, down: bool) {
        self.ctl.down.store(down, Ordering::Relaxed);
    }

    /// The next `n` requests are answered with `status` (503 …).
    pub fn fail_next(&self, n: u32, status: u16) {
        self.ctl.fail_status.store(status, Ordering::Relaxed);
        self.ctl.fail_count.store(n, Ordering::Relaxed);
    }

    /// Flips the byte at `offset` of `path` in the next `times` answers
    /// that contain it.
    pub fn corrupt(&self, path: &str, offset: u64, times: u32) {
        self.ctl
            .corrupt
            .lock()
            .expect("not poisoned")
            .insert((path.into(), offset), times);
    }

    /// `path` answers 302 to `location`.
    pub fn redirect(&self, path: &str, location: &str) {
        self.ctl
            .redirects
            .lock()
            .expect("not poisoned")
            .insert(path.into(), location.into());
    }

    /// Sends this many bytes more than asked for (a broken server), for
    /// paths ending with `suffix` (empty: all).
    pub fn set_extra_bytes(&self, suffix: &str, n: u64) {
        *self.ctl.extra_for.lock().expect("not poisoned") = suffix.into();
        self.ctl.extra_bytes.store(n, Ordering::Relaxed);
    }

    /// Waits this long before each answer.
    pub fn set_delay_ms(&self, ms: u64) {
        self.ctl.delay_ms.store(ms, Ordering::Relaxed);
    }

    /// Serves until the process ends (`world-builder serve`).
    pub fn wait(self) -> ! {
        loop {
            std::thread::park();
        }
    }
}

impl Drop for RangeServer {
    fn drop(&mut self) {
        self.ctl.stop.store(true, Ordering::Relaxed);
        // Wake the accepting thread.
        let _ = TcpStream::connect(self.addr);
    }
}

fn decode(path: &str) -> String {
    let b = path.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len()
            && let Ok(v) = u8::from_str_radix(&path[i + 1..i + 3], 16)
        {
            out.push(v);
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The file's size and its ETag.
fn lookup(files: &Files, path: &str) -> Option<(u64, String)> {
    if path.split('/').any(|s| s == ".." || s.contains('\\')) {
        return None;
    }
    match files {
        Files::Memory(m) => m
            .lock()
            .expect("not poisoned")
            .get(path)
            .map(|(b, g)| (b.len() as u64, format!("\"{:x}-{g}\"", b.len()))),
        Files::Dir(root) => {
            let meta = std::fs::metadata(root.join(path))
                .ok()
                .filter(|m| m.is_file())?;
            let mtime = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_nanos());
            Some((meta.len(), format!("\"{:x}-{mtime:x}\"", meta.len())))
        }
    }
}

/// `span` of the file (only that part is read from a folder).
fn read_span(files: &Files, path: &str, span: std::ops::Range<u64>) -> Option<Vec<u8>> {
    match files {
        Files::Memory(m) => m
            .lock()
            .expect("not poisoned")
            .get(path)
            .and_then(|(b, _)| b.get(span.start as usize..span.end as usize))
            .map(<[u8]>::to_vec),
        Files::Dir(root) => {
            use std::io::Seek;
            let mut f = std::fs::File::open(root.join(path)).ok()?;
            f.seek(std::io::SeekFrom::Start(span.start)).ok()?;
            let mut out = Vec::with_capacity((span.end - span.start) as usize);
            f.take(span.end - span.start).read_to_end(&mut out).ok()?;
            Some(out)
        }
    }
}

/// `bytes=a-b` / `bytes=a-` against a file of `len` bytes.
fn parse_range(v: &str, len: u64) -> Option<std::ops::Range<u64>> {
    let spec = v.trim().strip_prefix("bytes=")?;
    let (a, b) = spec.split_once('-')?;
    let start: u64 = a.trim().parse().ok()?;
    let end = match b.trim() {
        "" => len,
        b => b.parse::<u64>().ok()?.saturating_add(1).min(len),
    };
    (start < end).then_some(start..end)
}

const CORS: &str = "Access-Control-Allow-Origin: *\r\nAccess-Control-Expose-Headers: Content-Range, Content-Length, Accept-Ranges, ETag\r\nAccess-Control-Allow-Headers: Range, If-Range\r\n";

fn handle(stream: TcpStream, files: &Files, ctl: &Control) {
    let mut reader = BufReader::new(match stream.try_clone() {
        Ok(s) => s,
        Err(_) => return,
    });
    let mut stream = stream;
    let mut line = String::new();
    if reader.read_line(&mut line).is_err() {
        return;
    }
    let mut parts = line.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let raw = parts.next().unwrap_or("/").to_string();
    let mut range = None;
    let mut if_range = None;
    loop {
        let mut h = String::new();
        if reader.read_line(&mut h).is_err() || h.trim().is_empty() {
            break;
        }
        if let Some((k, v)) = h.split_once(':') {
            match k.trim().to_ascii_lowercase().as_str() {
                "range" => range = Some(v.trim().to_string()),
                "if-range" => if_range = Some(v.trim().to_string()),
                _ => {}
            }
        }
    }
    if ctl.down.load(Ordering::Relaxed) {
        // The network is cut: no answer at all.
        let _ = stream.shutdown(std::net::Shutdown::Both);
        return;
    }
    let delay = ctl.delay_ms.load(Ordering::Relaxed);
    if delay > 0 {
        std::thread::sleep(std::time::Duration::from_millis(delay));
    }
    let path = decode(raw.split(['?', '#']).next().unwrap_or("/"))
        .trim_start_matches('/')
        .to_string();
    let asked = range.clone();
    let log = |status: u16, bytes: u64| {
        ctl.log.lock().expect("not poisoned").push(Logged {
            path: path.clone(),
            range: asked.clone(),
            if_range: if_range.clone(),
            status,
            bytes,
        });
    };
    let head = |status: u16, reason: &str, extra: &str, len: u64| {
        format!(
            "HTTP/1.1 {status} {reason}\r\nContent-Length: {len}\r\nAccept-Ranges: bytes\r\n{CORS}{extra}Connection: close\r\n\r\n"
        )
    };
    if method == "OPTIONS" {
        let _ = stream.write_all(head(204, "No Content", "", 0).as_bytes());
        log(204, 0);
        return;
    }
    let failing = ctl.fail_count.load(Ordering::Relaxed);
    if failing > 0 {
        ctl.fail_count.store(failing - 1, Ordering::Relaxed);
        let status = ctl.fail_status.load(Ordering::Relaxed);
        let _ = stream.write_all(head(status, "Failing", "", 0).as_bytes());
        log(status, 0);
        return;
    }
    if let Some(to) = ctl
        .redirects
        .lock()
        .expect("not poisoned")
        .get(&path)
        .cloned()
    {
        let _ = stream.write_all(head(302, "Found", &format!("Location: {to}\r\n"), 0).as_bytes());
        log(302, 0);
        return;
    }
    let Some((len, etag)) = lookup(files, &path) else {
        let _ = stream.write_all(head(404, "Not Found", "", 0).as_bytes());
        log(404, 0);
        return;
    };
    // If-Range with another ETag: the whole (new) file.
    let range = range.filter(|_| if_range.as_ref().is_none_or(|t| *t == etag));
    let (status, span) = match range.as_deref() {
        Some(r) => match parse_range(r, len) {
            Some(span) => (206, span),
            None => {
                let extra = format!("Content-Range: bytes */{len}\r\n");
                let _ = stream.write_all(head(416, "Range Not Satisfiable", &extra, 0).as_bytes());
                log(416, 0);
                return;
            }
        },
        None => (200, 0..len),
    };
    let Some(mut body) = read_span(files, &path, span.clone()) else {
        let _ = stream.write_all(head(404, "Not Found", "", 0).as_bytes());
        log(404, 0);
        return;
    };
    for ((p, at), n) in ctl.corrupt.lock().expect("not poisoned").iter_mut() {
        if *p == path && *n > 0 && *at >= span.start && *at < span.end {
            body[(*at - span.start) as usize] ^= 0xff;
            *n -= 1;
        }
    }
    let extra_n = if path.ends_with(ctl.extra_for.lock().expect("not poisoned").as_str()) {
        ctl.extra_bytes.load(Ordering::Relaxed)
    } else {
        0
    };
    body.extend(std::iter::repeat_n(0u8, extra_n as usize));
    let mut extra = format!("ETag: {etag}\r\nContent-Type: application/octet-stream\r\n");
    if status == 206 {
        extra += &format!(
            "Content-Range: bytes {}-{}/{len}\r\n",
            span.start,
            span.end - 1
        );
    }
    let reason = if status == 206 {
        "Partial Content"
    } else {
        "OK"
    };
    let mut out = head(status, reason, &extra, body.len() as u64).into_bytes();
    out.extend_from_slice(&body);
    log(status, body.len() as u64);
    let _ = stream.write_all(&out);
    let _ = stream.flush();
    // Drain what the client may still send.
    let _ = reader.get_mut().set_nonblocking(true);
    let mut sink = [0u8; 256];
    let _ = reader.read(&mut sink);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges_and_their_answers() {
        assert_eq!(parse_range("bytes=0-9", 100), Some(0..10));
        assert_eq!(parse_range("bytes=90-", 100), Some(90..100));
        assert_eq!(parse_range("bytes=90-200", 100), Some(90..100));
        assert_eq!(parse_range("bytes=100-", 100), None);
        assert_eq!(parse_range("lines=1-2", 100), None);
        assert_eq!(decode("/a%20b"), "/a b");
    }
}
