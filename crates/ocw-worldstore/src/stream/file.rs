//! A world package streamed from its file (spec 4.7.4 S-1, = 4.7.3 K1b):
//! the desktop no longer decodes the whole package. The same driver as
//! the browser's HTTP streaming ([`super::driver::StreamDriver`]) runs
//! over a [`FileFetch`] – range reads of the package file – so every chunk
//! is checked against its SHA-256 before it is used, as over the network:
//!
//! 1. the manifest's signature is checked as [`crate::load_world`] does
//!    (the same policy for paths and cache ids, the same errors); a package
//!    without a manifest, or with an older manifest without chunks, is
//!    scanned once (its chunks and hashes computed while it is read, never
//!    held whole; with a manifest the whole file's hash must match it);
//! 2. the base – header and the package-wide sections – is loaded,
//!    verified and decoded ([`StreamedPackage`]); the orthophoto corridor
//!    (`ORTC`, 40 % of a package) is not decoded but indexed: its hash is
//!    checked as it is read once, and each resident tile's part is read
//!    from the file with the tile ([`OrthoFile`]);
//! 3. the **coarse far level**: every tile's heights at the far terrain's
//!    grid (100 m), read and verified once at the start, with the land use
//!    and look the far meshes read ([`StreamedPackage::far_package`]) – the
//!    far view of the whole package without its full tiles;
//! 4. then a background thread serves the tiles the app asks for
//!    ([`TileService`]): the driver's tile batches and their orthophotos.
//!
//! **Over HTTP (spec 4.7.4 S-2):** [`open_http`] opens a package on a
//! files site the same way – the manifest fetched and its signature
//! checked against the trusted roots (never an unsigned package from the
//! network), the base and the tiles fetched by range requests through
//! [`crate::http::HttpRangeFetch`] (pinned hosts, `If-Range`, back-off,
//! mirrors) into the chunk cache on disk ([`super::disk::DiskStore`],
//! `world.cache_gb`, the downloaded regions pinned). Its far level is
//! built from the tiles already on the device (a kept region: all of
//! them), its orthophotos are left out (as in the browser: the corridor's
//! hash covers the whole section, so it cannot be checked per tile before
//! S-3). While the source is offline the tiles come from the cache only
//! ([`super::driver::OFFLINE`]).

use std::collections::BTreeMap;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ocw_world::WorldPackage;
use ocw_world::manifest::{
    Chunk, FileEntry, Manifest, PackageIdentity, SignedManifest, TrustStatus, TrustStore,
    UnsignedPolicy, VerifyError, apply_policy,
};
use ocw_world::ortho::{OrthoCorridor, OrthoTile};
use ocw_world::package::{StreamedPackage, Tile, TileKey};
use sha2::{Digest, Sha256};

use super::cache::{MemoryStore, PinnedChunks};
use super::disk::DiskStore;
use super::driver::{StreamBase, StreamConfig, StreamDriver, StreamShared};
use super::load::{HttpResponse, RangeFetch, load_chunks};
use super::plan::{RangeParams, tile_chunks};
use super::{MANIFEST_FILE, WorldRef};
use crate::{LoadError, LoadOptions, LoadedWorld, manifest_path_for};

/// Range reads of one package file, and its (unsigned, already checked)
/// manifest at a URL of its own: what the driver fetches.
pub struct FileFetch {
    manifest_url: String,
    manifest: Vec<u8>,
    path: PathBuf,
    file: Mutex<Option<std::fs::File>>,
    /// Each read waits this many µs first (tests: a slow disk).
    pub delay_us: std::sync::atomic::AtomicU64,
    /// Bytes read so far.
    pub read_bytes: std::sync::atomic::AtomicU64,
}

impl FileFetch {
    pub fn new(path: &Path, manifest_url: &str, manifest: Vec<u8>) -> Self {
        Self {
            manifest_url: manifest_url.into(),
            manifest,
            path: path.into(),
            file: Mutex::new(None),
            delay_us: Default::default(),
            read_bytes: Default::default(),
        }
    }

    /// `range` of the package file.
    pub fn read(&self, range: Range<u64>) -> Result<Vec<u8>, String> {
        let d = self.delay_us.load(Ordering::Relaxed);
        if d > 0 {
            std::thread::sleep(Duration::from_micros(d));
        }
        let mut guard = self.file.lock().map_err(|_| "file lock poisoned")?;
        if guard.is_none() {
            *guard = Some(
                std::fs::File::open(&self.path)
                    .map_err(|e| format!("{}: {e}", self.path.display()))?,
            );
        }
        let f = guard.as_mut().expect("opened");
        f.seek(SeekFrom::Start(range.start))
            .map_err(|e| format!("{}: {e}", self.path.display()))?;
        let mut buf = Vec::with_capacity((range.end - range.start) as usize);
        f.take(range.end - range.start)
            .read_to_end(&mut buf)
            .map_err(|e| format!("{}: {e}", self.path.display()))?;
        self.read_bytes
            .fetch_add(buf.len() as u64, Ordering::Relaxed);
        Ok(buf)
    }
}

/// Where a package's bytes come from: its file, or a files site (with
/// the folder where its last manifest and version pointer are kept, so a
/// ride starts offline from what is cached; the manifest's signature is
/// checked again on every open).
pub enum PackageFetch {
    File(FileFetch),
    Http(Box<crate::http::HttpRangeFetch>, Option<PathBuf>),
    /// A zone of a grid version on this computer (spec 4.7.4 S-3a): its
    /// virtual package file over the tile files.
    Grid(super::grid::GridFetch<LocalFiles>),
    /// A zone of a grid version on a files site (spec 4.7.4 S-3e): the
    /// virtual package file over the tile files fetched by range requests
    /// (through [`MetaHttp`], which keeps the root, `latest` and the block
    /// manifests for an offline start).
    GridHttp(super::grid::GridFetch<MetaHttp>),
}

/// Range reads of local files named by their path (a grid's tile files).
#[derive(Debug, Default)]
pub struct LocalFiles {
    /// Bytes read so far.
    pub read_bytes: std::sync::atomic::AtomicU64,
}

impl LocalFiles {
    /// `range` of the file at `path` (all of it without a range).
    pub fn read(&self, path: &str, range: Option<Range<u64>>) -> Result<Vec<u8>, String> {
        let mut f = std::fs::File::open(path).map_err(|e| format!("{path}: {e}"))?;
        let mut buf = Vec::new();
        match range {
            Some(r) => {
                f.seek(SeekFrom::Start(r.start))
                    .map_err(|e| format!("{path}: {e}"))?;
                f.take(r.end - r.start)
                    .read_to_end(&mut buf)
                    .map_err(|e| format!("{path}: {e}"))?;
            }
            None => {
                f.read_to_end(&mut buf)
                    .map_err(|e| format!("{path}: {e}"))?;
            }
        }
        self.read_bytes
            .fetch_add(buf.len() as u64, Ordering::Relaxed);
        Ok(buf)
    }
}

impl RangeFetch for LocalFiles {
    async fn get(&self, url: &str, range: Option<Range<u64>>) -> Result<HttpResponse, String> {
        let partial = range.is_some();
        let body = self.read(url, range)?;
        Ok(HttpResponse {
            status: if partial { 206 } else { 200 },
            body,
        })
    }
}

/// The kept copy of a small file of the site (`latest`, a manifest).
fn meta_path(dir: &Path, url: &str) -> PathBuf {
    dir.join(format!(
        "{}.meta",
        ocw_world::manifest::sha256(url.as_bytes())
    ))
}

/// Keeps a small file of a site (a root or block manifest, a `latest`,
/// spec 4.7.4 S-3c) in the stream's `meta` folder under its URL, written
/// atomically – read back by [`kept_meta`] when the site does not answer
/// (an offline ride; the file is checked again like a fetched one).
pub fn keep_meta(dir: &Path, url: &str, bytes: &[u8]) -> Result<(), String> {
    super::disk::write_atomic(&meta_path(dir, url), bytes)
}

/// The kept copy of `url`, if any ([`keep_meta`]).
pub fn kept_meta(dir: &Path, url: &str) -> Option<Vec<u8>> {
    std::fs::read(meta_path(dir, url)).ok()
}

/// A GET from a files site; the small files (`latest`, the JSON
/// manifests) are kept in `meta` and read back from there when the site
/// does not answer (an offline start; checked again like a fetched one).
async fn http_get(
    h: &crate::http::HttpRangeFetch,
    meta: Option<&Path>,
    url: &str,
    range: Option<Range<u64>>,
) -> Result<HttpResponse, String> {
    let small = range.is_none() && (url.ends_with("/latest") || url.ends_with(".json"));
    // Nobody pressed for this load: the kept copy, no request.
    if small
        && h.config().unasked.as_ref().is_some_and(|u| u.reads_kept())
        && let Some(body) = meta.and_then(|dir| kept_meta(dir, url))
    {
        return Ok(HttpResponse { status: 200, body });
    }
    let r = h.get(url, range).await;
    let (true, Some(dir)) = (small, meta) else {
        return r;
    };
    let path = meta_path(dir, url);
    match &r {
        Ok(a) if a.status == 200 => {
            let tmp = path.with_extension("tmp");
            if std::fs::create_dir_all(dir).is_ok() && std::fs::write(&tmp, &a.body).is_ok() {
                let _ = std::fs::rename(&tmp, &path);
            }
        }
        // Not reachable (no answer, a 5xx, the back-off): the kept copy,
        // checked like a fetched one.
        Err(_) if !h.online() || h.last_error().is_some() => {
            if let Ok(body) = std::fs::read(&path) {
                return Ok(HttpResponse { status: 200, body });
            }
        }
        _ => {}
    }
    r
}

/// A files site with the folder where its small files are kept
/// ([`http_get`]): what a grid on a files site reads through (spec 4.7.4
/// S-3e).
pub struct MetaHttp {
    pub http: Box<crate::http::HttpRangeFetch>,
    pub meta: Option<PathBuf>,
}

impl RangeFetch for MetaHttp {
    async fn get(&self, url: &str, range: Option<Range<u64>>) -> Result<HttpResponse, String> {
        http_get(&self.http, self.meta.as_deref(), url, range).await
    }
    fn online(&self) -> bool {
        self.http.online()
    }
    fn reachable(&self) -> bool {
        self.http.reachable()
    }
    fn damaged(&self, url: &str) -> bool {
        self.http.damaged(url)
    }
    fn sized(&self, url: &str, bytes: u64) {
        self.http.sized(url, bytes);
    }
}

impl PackageFetch {
    /// The file source (tests slow it down).
    pub fn file(&self) -> Option<&FileFetch> {
        match self {
            Self::File(f) => Some(f),
            Self::Http(..) | Self::Grid(_) | Self::GridHttp(_) => None,
        }
    }

    /// The HTTP source (its counters, *Try again*).
    pub fn http(&self) -> Option<&crate::http::HttpRangeFetch> {
        match self {
            Self::Http(h, _) => Some(h.as_ref()),
            Self::GridHttp(g) => Some(g.inner.http.as_ref()),
            Self::File(_) | Self::Grid(_) => None,
        }
    }

    /// The grid source (spec 4.7.4 S-3a).
    pub fn grid(&self) -> Option<&super::grid::GridFetch<LocalFiles>> {
        match self {
            Self::Grid(g) => Some(g),
            _ => None,
        }
    }
}

impl RangeFetch for PackageFetch {
    async fn get(&self, url: &str, range: Option<Range<u64>>) -> Result<HttpResponse, String> {
        match self {
            Self::File(f) => f.get(url, range).await,
            Self::Grid(g) => g.get(url, range).await,
            Self::GridHttp(g) => g.get(url, range).await,
            Self::Http(h, meta) => http_get(h, meta.as_deref(), url, range).await,
        }
    }
    fn online(&self) -> bool {
        match self {
            Self::File(_) | Self::Grid(_) => true,
            Self::Http(h, _) => h.online(),
            Self::GridHttp(g) => g.inner.online(),
        }
    }
    fn reachable(&self) -> bool {
        match self {
            Self::File(_) | Self::Grid(_) => true,
            Self::Http(h, _) => h.reachable(),
            Self::GridHttp(g) => g.inner.reachable(),
        }
    }
    fn damaged(&self, url: &str) -> bool {
        match self {
            Self::File(_) | Self::Grid(_) => false,
            Self::Http(h, _) => h.damaged(url),
            Self::GridHttp(g) => g.inner.damaged(url),
        }
    }
}

impl RangeFetch for FileFetch {
    async fn get(&self, url: &str, range: Option<Range<u64>>) -> Result<HttpResponse, String> {
        if url == self.manifest_url {
            return Ok(HttpResponse {
                status: 200,
                body: self.manifest.clone(),
            });
        }
        match range {
            // The package itself, a range at a time (never whole).
            Some(r) => Ok(HttpResponse {
                status: 206,
                body: self.read(r)?,
            }),
            None => Ok(HttpResponse {
                status: 416,
                body: Vec::new(),
            }),
        }
    }
}

/// Runs a future of a fetch that never waits (files) to its end.
pub(crate) fn now<F: std::future::Future>(f: F) -> F::Output {
    let mut f = std::pin::pin!(f);
    let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
    loop {
        if let std::task::Poll::Ready(v) = f.as_mut().poll(&mut cx) {
            return v;
        }
        std::thread::yield_now();
    }
}

/// Reads through `r`, hashing every byte into `hashes` (the file's and
/// the current chunk's).
struct Scan<R> {
    r: R,
    file: Sha256,
    chunk: Sha256,
    pos: u64,
}

impl<R: Read> Scan<R> {
    fn take(&mut self, n: usize) -> Result<Vec<u8>, String> {
        let mut b = vec![0u8; n];
        self.r
            .read_exact(&mut b)
            .map_err(|e| format!("package truncated: {e}"))?;
        self.file.update(&b);
        self.chunk.update(&b);
        self.pos += n as u64;
        Ok(b)
    }

    fn pass(&mut self, mut n: u64) -> Result<(), String> {
        let mut buf = vec![0u8; 1 << 16];
        while n > 0 {
            let k = n.min(buf.len() as u64) as usize;
            self.r
                .read_exact(&mut buf[..k])
                .map_err(|e| format!("package truncated: {e}"))?;
            self.file.update(&buf[..k]);
            self.chunk.update(&buf[..k]);
            self.pos += k as u64;
            n -= k as u64;
        }
        Ok(())
    }

    fn u32(&mut self) -> Result<u32, String> {
        let b = self.take(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    /// Ends the current chunk: its name, range and hash.
    fn chunk(&mut self, name: String, start: u64) -> Chunk {
        let h = std::mem::take(&mut self.chunk).finalize();
        Chunk {
            name,
            offset: start,
            size: self.pos - start,
            sha256: ocw_world::manifest::Hex(h.into()),
        }
    }
}

/// The chunks of a package file with their hashes, and the whole file's
/// hash, read once (spec 4.7.4 S-1: a package without a manifest, or with
/// an older one without chunks). Like
/// [`ocw_world::manifest::package_chunks`], without holding the file.
pub fn scan_package(path: &Path) -> Result<FileEntry, String> {
    let f = std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let size = f.metadata().map_err(|e| e.to_string())?.len();
    let mut s = Scan {
        r: BufReader::with_capacity(1 << 20, f),
        file: Sha256::new(),
        chunk: Sha256::new(),
        pos: 0,
    };
    let magic = s.take(8)?;
    let version = match magic.as_slice() {
        b"OCWPKG01" => 1,
        b"OCWPKG02" => 2,
        _ => return Err("not an OCW world package (OCWPKG01/02)".into()),
    };
    let name_len = s.u32()?;
    s.pass(u64::from(name_len))?;
    s.pass(16 + 4)?;
    let samples = u64::from(s.u32()?);
    let tiles = s.u32()?;
    let mut chunks = vec![s.chunk("header".into(), 0)];
    let heights = samples * samples * 4;
    for _ in 0..tiles {
        let start = s.pos;
        let x = s.u32()? as i32;
        let z = s.u32()? as i32;
        s.pass(heights)?;
        for _ in 0..s.u32()? {
            s.pass(5)?;
            let pts = s.u32()?;
            s.pass(u64::from(pts) * 12)?;
        }
        chunks.push(s.chunk(format!("tile {x},{z}"), start));
    }
    if version >= 2 {
        let start = s.pos;
        let n = s.u32()?;
        chunks.push(s.chunk("sections".into(), start));
        for _ in 0..n {
            let start = s.pos;
            let tag = s.take(4)?;
            let len = s.take(8)?;
            s.pass(u64::from_le_bytes(len.try_into().expect("8 bytes")))?;
            let tag = String::from_utf8_lossy(&tag).into_owned();
            let mut name = format!("section {tag}");
            let mut k = 2;
            while chunks.iter().any(|c| c.name == name) {
                name = format!("section {tag}#{k}");
                k += 1;
            }
            chunks.push(s.chunk(name, start));
        }
    }
    if s.pos != size {
        return Err("trailing bytes after the last tile or section".into());
    }
    Ok(FileEntry {
        path: path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("world.ocwpkg")
            .into(),
        size,
        sha256: ocw_world::manifest::Hex(s.file.finalize().into()),
        chunks,
    })
}

/// The orthophoto corridor of a package file (spec 4.7.4 S-1): its header
/// and where each tile's part lies; a tile's part is read when the tile
/// is.
#[derive(Debug, Clone)]
pub struct OrthoFile {
    pub head: OrthoCorridor,
    spans: BTreeMap<TileKey, Range<u64>>,
    /// A grid's orthophotos (spec 4.7.4 S-3a): each tile's part in its own
    /// file, checked against its own SHA-256 (no whole-section hash).
    grid: Option<Arc<super::grid::GridLayout>>,
}

impl OrthoFile {
    /// Indexes the `section ORTC` chunk of `entry`, checking its SHA-256
    /// as it is read (`Ok(None)`: the package has none, or a layout this
    /// reader does not know – drawn without it, as the browser does).
    pub fn index(path: &Path, entry: &FileEntry) -> Result<Option<Self>, String> {
        let Some(c) = entry.chunks.iter().find(|c| c.name == "section ORTC") else {
            return Ok(None);
        };
        let mut f = std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
        f.seek(SeekFrom::Start(c.offset))
            .map_err(|e| e.to_string())?;
        struct Hashing<R> {
            r: R,
            h: Sha256,
        }
        impl<R: Read> Read for Hashing<R> {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                let n = self.r.read(buf)?;
                self.h.update(&buf[..n]);
                Ok(n)
            }
        }
        let mut r = Hashing {
            r: BufReader::with_capacity(1 << 20, f.take(c.size)),
            h: Sha256::new(),
        };
        let mut head = [0u8; 12];
        r.read_exact(&mut head).map_err(|e| e.to_string())?;
        let payload_len = u64::from_le_bytes(head[4..12].try_into().expect("8 bytes"));
        let indexed = ocw_world::ortho::index_ortho(&mut r);
        // The rest (a layout this reader stopped early in) still counts.
        std::io::copy(&mut r, &mut std::io::sink()).map_err(|e| e.to_string())?;
        if ocw_world::manifest::Hex(r.h.finalize().into()) != c.sha256 {
            return Err(format!(
                "{}: chunk \"section ORTC\" does not match its SHA-256 in the manifest (refusing to use it)",
                path.display()
            ));
        }
        let (head, spans) = match indexed {
            Ok(v) => v,
            Err(e) if e.contains("not supported") => return Ok(None),
            Err(e) => return Err(e),
        };
        if spans.last().is_some_and(|(_, r)| r.end != payload_len) {
            return Err("orthophoto corridor: records do not fill the section".into());
        }
        let base = c.offset + 12;
        Ok(Some(Self {
            head,
            spans: spans
                .into_iter()
                .map(|(k, r)| (k, base + r.start..base + r.end))
                .collect(),
            grid: None,
        }))
    }

    /// The orthophotos of a grid zone's tiles (`Ok(None)`: none has one):
    /// the corridor's header from the first tile's part, each tile's part
    /// read with the tile.
    pub fn of_grid(
        layout: &Arc<super::grid::GridLayout>,
        files: &LocalFiles,
        base: &str,
    ) -> Result<Option<Self>, String> {
        let Some((key, (path, range, sha))) = layout.ortho.iter().next() else {
            return Ok(None);
        };
        let b = files.read(&format!("{base}{path}"), Some(range.clone()))?;
        let t = super::grid::ortho_tile(&b, sha, *key);
        let mut head = ocw_world::ortho::read_ortho(&b)?;
        head.tiles.clear();
        t?;
        Ok(Some(Self {
            head,
            spans: layout
                .ortho
                .iter()
                .map(|(k, (_, r, _))| (*k, r.clone()))
                .collect(),
            grid: Some(layout.clone()),
        }))
    }

    pub fn has(&self, key: TileKey) -> bool {
        self.spans.contains_key(&key)
    }

    pub fn tile_count(&self) -> usize {
        self.spans.len()
    }

    /// Tile `key`'s part, read through `fetch` (`None`: none there).
    pub fn read(&self, fetch: &PackageFetch, key: TileKey) -> Option<Result<OrthoTile, String>> {
        if let (Some(layout), Some(g)) = (&self.grid, fetch.grid()) {
            let (path, range, sha) = layout.ortho.get(&key)?;
            return Some(
                g.inner
                    .read(&format!("{}{path}", g.base), Some(range.clone()))
                    .and_then(|b| super::grid::ortho_tile(&b, sha, key)),
            );
        }
        let r = self.spans.get(&key)?.clone();
        Some(fetch.file()?.read(r).and_then(|b| {
            let (k, t) = ocw_world::ortho::read_ortho_tile(&b, &self.head)?;
            if k == key {
                Ok(t)
            } else {
                Err(format!(
                    "orthophoto record of tile {},{} holds {},{}",
                    key.x, key.z, k.x, k.z
                ))
            }
        }))
    }
}

/// How to open a streamed package.
#[derive(Debug, Clone, Copy)]
pub struct OpenParams {
    /// Build the coarse far level with this grid spacing (m; the far
    /// terrain's 100 m), `None`: no far level.
    pub far_spacing_m: Option<f64>,
    /// Tiles per range request batch of the far level.
    pub far_batch: usize,
}

impl Default for OpenParams {
    fn default() -> Self {
        Self {
            far_spacing_m: Some(100.0),
            far_batch: 64,
        }
    }
}

/// A package opened for streaming, its base decoded.
pub struct OpenedPackage {
    /// What [`crate::load_world`] would say about it (identity, manifest,
    /// trust, path); its `package` is light – the road graph, routes,
    /// region, places and the coarse tiles, no per-tile parts.
    pub world: LoadedWorld,
    pub base: StreamBase,
    /// The coarse far level ([`OpenParams::far_spacing_m`]).
    pub far: Option<WorldPackage>,
    pub ortho: Option<Arc<OrthoFile>>,
    /// What served the base; serves the tiles ([`OpenedPackage::serve`]).
    driver: StreamDriver<Arc<PackageFetch>, DiskStore>,
    pub fetch: Arc<PackageFetch>,
    /// Streamed over HTTP (spec 4.7.4 S-2): the manifest's URL.
    pub url: Option<String>,
    /// The time the base and the far level took (ms).
    pub open_ms: f64,
}

/// A package file checked like [`crate::load_world`] checks it, before
/// any of its chunks is read: the manifest's signature under the policy
/// of its source, its size, the chunk list (scanned when the manifest has
/// none, or there is no manifest).
struct Verified {
    path: PathBuf,
    manifest: Option<Manifest>,
    manifest_path: Option<PathBuf>,
    trust: TrustStatus,
    entry: FileEntry,
    /// The (unsigned) manifest the driver checks every chunk against.
    copy: Manifest,
}

fn verified(spec: &str, opts: &LoadOptions) -> Result<Verified, LoadError> {
    let path = crate::load::resolve(spec, opts)?;
    let from_cache = !Path::new(spec).is_file();
    let policy = opts.policy(from_cache);
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("")
        .to_string();
    let size = std::fs::metadata(&path)
        .map_err(|e| LoadError::Io(path.clone(), e.to_string()))?
        .len();
    let manifest_path = manifest_path_for(&path);
    let (manifest, trust, entry) = match &manifest_path {
        Some(mp) => {
            let text = std::fs::read_to_string(mp)
                .map_err(|e| LoadError::Io(mp.clone(), e.to_string()))?;
            let verify = |e| LoadError::Verify(mp.clone(), e);
            let signed = SignedManifest::parse(&text).map_err(verify)?;
            let f = signed.manifest.file(&name).cloned().ok_or_else(|| {
                LoadError::Verify(path.clone(), VerifyError::MissingFile(name.clone()))
            })?;
            if f.size != size {
                return Err(LoadError::Verify(
                    path.clone(),
                    VerifyError::SizeMismatch {
                        path: name.clone(),
                        expected: f.size,
                        actual: size,
                    },
                ));
            }
            let trust = apply_policy(
                signed.verify_signature(&opts.trust, opts.now_unix_s),
                policy,
            )
            .map_err(verify)?;
            // An older manifest without chunks: the file is read once for
            // them, and must be the file the manifest names.
            let entry = if f.chunks.is_empty() {
                let scanned =
                    scan_package(&path).map_err(|e| LoadError::Package(path.clone(), e))?;
                if scanned.sha256 != f.sha256 {
                    return Err(LoadError::Verify(
                        path.clone(),
                        VerifyError::HashMismatch(name.clone()),
                    ));
                }
                scanned
            } else {
                f
            };
            (Some(signed.manifest), trust, entry)
        }
        None => {
            let trust = apply_policy(Err(VerifyError::Unsigned), policy)
                .map_err(|e| LoadError::Verify(path.clone(), e))?;
            let entry = scan_package(&path).map_err(|e| LoadError::Package(path.clone(), e))?;
            (None, trust, entry)
        }
    };
    if from_cache && let Some(entry_c) = opts.cache.resolve(spec) {
        let m = manifest.as_ref();
        if m.map(|m| (m.id.as_str(), m.version)) != Some((entry_c.id.as_str(), entry_c.version)) {
            return Err(LoadError::Verify(
                entry_c.manifest_path(),
                VerifyError::Malformed(format!(
                    "the manifest is not for {}@{}",
                    entry_c.id, entry_c.version
                )),
            ));
        }
    }
    // The driver checks every chunk against this (already checked) list.
    let mut copy = match &manifest {
        Some(m) => m.clone(),
        None => Manifest::new("local/package", "local package", 0, 0, "local", Vec::new())
            .map_err(|e| LoadError::Package(path.clone(), e))?,
    };
    copy.files = vec![FileEntry {
        path: name.clone(),
        ..entry.clone()
    }];
    Ok(Verified {
        path,
        manifest,
        manifest_path,
        trust,
        entry,
        copy,
    })
}

/// A neighbour's skeleton (spec 2.2.2, 4.7.4 S-1): the road graph,
/// routes, region and the other small sections, read chunk by chunk and
/// verified – the file is never read whole (it was, by
/// `load_world_skeleton`, before S-1).
pub fn open_skeleton(spec: &str, opts: &LoadOptions) -> Result<LoadedWorld, LoadError> {
    if let Some(g) = grid_spec(spec) {
        return Ok(grid_base(&g, opts)?.0);
    }
    let v = verified(spec, opts)?;
    // No manifest is fetched: its URL is one no chunk read asks for.
    let fetch = FileFetch::new(&v.path, "manifest:none", Vec::new());
    let file = &v.copy.files[0];
    let wanted: Vec<usize> = file
        .chunks
        .iter()
        .enumerate()
        .filter(|(_, c)| {
            c.name == "header"
                || c.name == "sections"
                || c.name.strip_prefix("section ").is_some_and(|t| {
                    let t = t.split('#').next().unwrap_or(t).as_bytes();
                    WorldPackage::SKELETON_SECTIONS
                        .iter()
                        .any(|s| s.as_slice() == t)
                })
        })
        .map(|(i, _)| i)
        .collect();
    let (chunks, _) = now(load_chunks(
        &fetch,
        None::<&super::ChunkCache<MemoryStore>>,
        &v.copy,
        file,
        &v.path.to_string_lossy(),
        &wanted,
        RangeParams::default(),
        &mut |_, _| {},
    ))
    .map_err(|e| LoadError::Package(v.path.clone(), e.to_string()))?;
    let mut header = Vec::new();
    let mut sections = Vec::new();
    let mut by_offset: Vec<_> = chunks.into_iter().collect();
    by_offset.sort_by_key(|c| file.chunks[c.index].offset);
    for c in by_offset {
        if file.chunks[c.index].name == "header" {
            header = c.bytes;
        } else {
            sections.extend(c.bytes);
        }
    }
    let tiles = tile_chunks(file).into_keys();
    let package = WorldPackage::skeleton_from_parts(&header, tiles, &sections)
        .map_err(|e| LoadError::Package(v.path.clone(), e))?;
    let identity = match &v.manifest {
        Some(m) => PackageIdentity {
            id: m.id.clone(),
            version: m.version,
            content_hash: v.entry.sha256,
        },
        None => PackageIdentity::local_hashed(&package.name, v.entry.sha256),
    };
    Ok(LoadedWorld {
        package,
        identity,
        manifest: v.manifest,
        trust: v.trust,
        path: v.path,
        manifest_path: v.manifest_path,
        grid: None,
    })
}

/// Opens `spec` (a path or a cache id) for streaming, verified like
/// [`crate::load_world`] (spec 4.7, 4.7.4 S-1).
pub fn open_package(
    spec: &str,
    opts: &LoadOptions,
    params: OpenParams,
) -> Result<OpenedPackage, LoadError> {
    open_package_with(spec, opts, params, &mut |_| {})
}

/// [`open_package`]; `on_block`: how far a grid's graph blocks are (the
/// loading strip, spec 3.2.8; a package has none).
pub fn open_package_with(
    spec: &str,
    opts: &LoadOptions,
    params: OpenParams,
    on_block: &mut dyn FnMut(&super::grid::BlockProgress),
) -> Result<OpenedPackage, LoadError> {
    if let Some(g) = grid_spec(spec) {
        return open_grid_with(&g, opts, params, on_block);
    }
    let Verified {
        path,
        manifest,
        manifest_path,
        trust,
        entry,
        copy,
    } = verified(spec, opts)?;
    let dir = path.parent().map(Path::to_path_buf).unwrap_or_default();
    let manifest_url = format!("{}/{MANIFEST_FILE}", dir.to_string_lossy());
    let fetch = Arc::new(PackageFetch::File(FileFetch::new(
        &path,
        &manifest_url,
        SignedManifest::unsigned(&copy).to_json().into_bytes(),
    )));
    let started = std::time::Instant::now();
    let clock_start = started;
    let config = StreamConfig {
        world: spec.into(),
        source: WorldRef::Manifest(manifest_url),
        trust: TrustStore::default(),
        policy: UnsignedPolicy::Warn,
        now_unix_s: opts.now_unix_s,
        ranges: RangeParams::default(),
        cache_budget: 0,
        batch_tiles: 16,
        keep: None,
        skip_sections: Vec::new(),
        log: None,
        slice_bytes: None,
    };
    let shared = Mutex::new(StreamShared::default());
    let mut driver: StreamDriver<Arc<PackageFetch>, DiskStore> = StreamDriver::new(
        fetch.clone(),
        None,
        config,
        Box::new(move || clock_start.elapsed().as_secs_f64() * 1000.0),
    );
    let base = loop {
        let worked = now(driver.step(&shared));
        if let Some(b) = shared.lock().expect("not poisoned").base.take() {
            break b;
        }
        if driver.failed() || !worked {
            let e = shared
                .lock()
                .expect("not poisoned")
                .progress
                .error
                .clone()
                .unwrap_or_else(|| "the package's base did not load".into());
            return Err(LoadError::Package(path.clone(), e));
        }
    };
    let ortho = OrthoFile::index(&path, &entry)
        .map_err(|e| LoadError::Package(path.clone(), e))?
        .map(Arc::new);
    let far = match params.far_spacing_m {
        Some(sp) => Some(
            far_level(&fetch, None, &base, sp, params.far_batch.max(1))
                .map_err(|e| LoadError::Package(path.clone(), e))?,
        ),
        None => None,
    };
    let identity = match &manifest {
        Some(m) => PackageIdentity {
            id: m.id.clone(),
            version: m.version,
            content_hash: entry.sha256,
        },
        None => PackageIdentity::local_hashed(&base.package.head.name, entry.sha256),
    };
    let light = light_package(&base.package, far.as_ref());
    Ok(OpenedPackage {
        world: LoadedWorld {
            package: light,
            identity,
            manifest,
            trust,
            path: path.clone(),
            manifest_path,
            grid: None,
        },
        base,
        far,
        ortho,
        driver,
        fetch,
        url: None,
        open_ms: started.elapsed().as_secs_f64() * 1000.0,
    })
}

/// A grid version on this computer named by a spec (spec 4.7.4 S-3a,
/// S-3c): its folder, its index file (`root.json`, `latest` or the
/// unsigned `grid.json`) and the zone asked for.
#[derive(Debug, Clone)]
pub struct GridSpec {
    pub dir: PathBuf,
    pub index: PathBuf,
    pub zone: Option<String>,
    /// An earth ride's start (`#LAT,LON`, spec 4.7.5 *E4c – built*).
    pub start: Option<(f64, f64)>,
}

impl GridSpec {
    /// The spec [`super::grid::open_index`] reads (`INDEX[#ZONE]`).
    pub fn spec(&self) -> String {
        let p = self.index.to_string_lossy().into_owned();
        match (&self.zone, self.start) {
            (Some(z), _) => format!("{p}{}{z}", super::grid::ZONE_SEP),
            (None, Some((lat, lon))) => format!("{p}{}", super::grid::start_suffix(lat, lon)),
            (None, None) => p,
        }
    }
}

/// `spec` names a grid version: a folder with `root.json` (a signed
/// version), `latest` (a grid's versions: the newest is pinned) or
/// `grid.json` (unsigned), or one of those files, with an optional
/// `#ZONE`.
pub fn grid_spec(spec: &str) -> Option<GridSpec> {
    let (path, zone, start) = super::grid::split_suffix(spec);
    let p = Path::new(path);
    let index = if p.is_dir() {
        [
            ocw_world::grid::root::ROOT_FILE,
            ocw_world::grid::root::LATEST_FILE,
            ocw_world::grid::files::INDEX_FILE,
        ]
        .iter()
        .map(|n| p.join(n))
        .find(|f| f.is_file() && super::grid::source_of(&f.to_string_lossy()).is_some())?
    } else if p.is_file() && super::grid::source_of(path).is_some() {
        p.to_path_buf()
    } else {
        return None;
    };
    let dir = index.parent().map(Path::to_path_buf).unwrap_or_default();
    Some(GridSpec {
        dir,
        index,
        zone,
        start,
    })
}

/// The grid version opened from this computer's files (its root checked
/// against `opts`' trust store, local builds' unsigned roots and
/// `grid.json` with a warning unless `--require-signed`), the zone and its
/// blocks joined into the base (each checked against its SHA-256), with
/// what [`crate::load_world`] would say about it.
pub(crate) fn grid_base(
    g: &GridSpec,
    opts: &LoadOptions,
) -> Result<(LoadedWorld, super::grid::GridOpened), LoadError> {
    grid_base_with_part(g, opts, false, &mut |_| {}).map(|(w, o, _)| (w, o))
}

/// [`grid_base`], also giving back the zone's graph part for `OCWBLK03`
/// blocks when `keep_part` (spec 4.7.5 E2: the server's block feed).
pub(crate) fn grid_base_with_part(
    g: &GridSpec,
    opts: &LoadOptions,
    keep_part: bool,
    on_block: &mut dyn FnMut(&super::grid::BlockProgress),
) -> Result<
    (
        LoadedWorld,
        super::grid::GridOpened,
        Option<ocw_world::grid::part::GraphPart>,
    ),
    LoadError,
> {
    let (opened, part) = now(super::grid::open_base_with_part(
        &LocalFiles::default(),
        &g.spec(),
        &local_index_params(opts),
        None::<&MemoryStore>,
        None,
        on_block,
        keep_part,
    ))
    .map_err(|e| LoadError::Package(g.index.clone(), e))?;
    let world = grid_world(&g.index, &opened)?;
    Ok((world, opened, part))
}

/// How a grid version on this computer is checked: `opts`' trust store,
/// local builds' unsigned roots with a warning unless `--require-signed`.
pub(crate) fn local_index_params(opts: &LoadOptions) -> super::grid::IndexParams {
    super::grid::IndexParams {
        trust: opts.trust.clone(),
        now_unix_s: opts.now_unix_s,
        policy: opts.policy(false),
    }
}

/// What [`crate::load_world`] would say about an opened grid zone: its
/// identity (the root's hash), trust, and the skeleton of its base.
pub(crate) fn grid_world(
    index: &Path,
    opened: &super::grid::GridOpened,
) -> Result<LoadedWorld, LoadError> {
    let zone = &opened.zone;
    let identity = match opened.version.root_sha256 {
        Some(sha) => PackageIdentity {
            id: super::grid::world_id_of(zone, &opened.version.version, Some(sha)),
            version: 0,
            content_hash: sha,
        },
        None => PackageIdentity::local_hashed(
            &format!("{} {}", zone.name, zone.zone),
            opened.version.index_sha256,
        ),
    };
    let keys = zone
        .tile_keys()
        .map_err(|e| LoadError::Package(index.to_path_buf(), e))?;
    Ok(LoadedWorld {
        package: grid_skeleton(opened.base.package.base(), keys.keys().copied()),
        identity,
        manifest: None,
        trust: opened.version.trust.clone(),
        path: index.to_path_buf(),
        manifest_path: None,
        grid: Some(opened.world_id()),
    })
}

/// A zone of a grid version loaded whole (spec 4.7.4 S-3a): the blocks
/// joined, every tile read from its file and checked – what
/// [`crate::load_world`] gives for a grid (a route file fitted to the
/// whole world, a neighbour reloaded, the server's world).
pub fn load_grid(g: &GridSpec, opts: &LoadOptions) -> Result<LoadedWorld, LoadError> {
    let (mut world, opened) = grid_base(g, opts)?;
    let err = |p: &Path, e: String| LoadError::Package(p.to_path_buf(), e);
    let mut tiles = Vec::with_capacity(opened.zone.tiles.len());
    let mut base = opened.base.package;
    for t in &opened.zone.tiles {
        let path = PathBuf::from(format!("{}{}", opened.base_url, t.path));
        let bytes = std::fs::read(&path).map_err(|e| LoadError::Io(path.clone(), e.to_string()))?;
        if ocw_world::manifest::sha256(&bytes) != t.sha256 {
            return Err(LoadError::Verify(
                path,
                VerifyError::HashMismatch(t.path.clone()),
            ));
        }
        if !base.carries_tile_details() {
            let (_, one) = ocw_world::grid::files::read_tile(&bytes).map_err(|e| err(&path, e))?;
            ocw_world::grid::files::same_grid(&one, base.head.samples)
                .map_err(|e| err(&path, e))?;
            tiles.extend(one.tiles.into_values());
            continue;
        }
        // Spec 4.7.4 Q11 (a): the tile's details from its own file (the
        // stream's chunk: the record and the sections).
        let Some(p) = t.stream else {
            return Err(err(&path, "no stream part in the index".into()));
        };
        let chunk = bytes
            .get(p.offset as usize..(p.offset + p.size) as usize)
            .ok_or_else(|| err(&path, "tile file truncated".into()))?;
        if ocw_world::manifest::sha256(chunk) != p.sha256 {
            return Err(LoadError::Verify(
                path,
                VerifyError::HashMismatch(t.path.clone()),
            ));
        }
        tiles.push(base.arrive_tile(chunk).map_err(|e| err(&path, e))?);
    }
    world.package = base.package(tiles);
    Ok(world)
}

/// The other zones of the grid version `spec` names, as specs
/// (`INDEX#ZONE`) – a ride's neighbours across the zone borders.
pub fn grid_zone_specs(spec: &str) -> Vec<String> {
    let Some(g) = grid_spec(spec) else {
        return Vec::new();
    };
    // The zones' names only: the neighbour's own open checks everything.
    let params = super::grid::IndexParams {
        trust: TrustStore::default(),
        now_unix_s: 0,
        policy: UnsignedPolicy::Warn,
    };
    let Ok(version) = now(super::grid::open_index(
        &LocalFiles::default(),
        &GridSpec {
            zone: None,
            ..g.clone()
        }
        .spec(),
        &params,
        None::<&MemoryStore>,
    )) else {
        return Vec::new();
    };
    let index = version.index;
    let home = g
        .zone
        .clone()
        .or_else(|| index.zones.first().map(|z| z.zone.clone()));
    index
        .zones
        .iter()
        .filter(|z| Some(&z.zone) != home.as_ref())
        .map(|z| format!("{}{}{}", g.index.display(), super::grid::ZONE_SEP, z.zone))
        .collect()
}

/// What a grid zone's skeleton holds ([`open_skeleton`]): the base without
/// its bulk (land use, buildings, looks, junctions), the tiles by key.
fn grid_skeleton(b: &WorldPackage, keys: impl Iterator<Item = TileKey>) -> WorldPackage {
    let look = ocw_world::look::RegionLook {
        palette: b.look.palette.clone(),
        tunnels: b.look.tunnels.clone(),
        road_layers: b.look.road_layers.clone(),
        ..Default::default()
    };
    WorldPackage {
        name: b.name.clone(),
        origin: b.origin,
        tile_size_m: b.tile_size_m,
        samples: b.samples,
        tiles: keys
            .map(|key| {
                (
                    key,
                    Tile {
                        key,
                        heights: Vec::new(),
                        roads: Vec::new(),
                    },
                )
            })
            .collect(),
        graph: b.graph.clone(),
        routes: b.routes.clone(),
        region: b.region.clone(),
        time_zone: b.time_zone.clone(),
        landuse: None,
        buildings: None,
        bridges: None,
        look,
        obstacles: b.obstacles.clone(),
        places: b.places.clone(),
        junctions: None,
        traffic: b.traffic.clone(),
        aero: b.aero.clone(),
        projection: b.projection,
    }
}

/// Opens a zone of a grid version for streaming (spec 4.7.4 S-3a): the
/// blocks joined into the base now, the tiles from their files as the
/// rider needs them – through the same driver, residency and far level as
/// a package.
pub fn open_grid(
    g: &GridSpec,
    opts: &LoadOptions,
    params: OpenParams,
) -> Result<OpenedPackage, LoadError> {
    open_grid_with(g, opts, params, &mut |_| {})
}

/// [`open_grid`] with its blocks' progress.
fn open_grid_with(
    g: &GridSpec,
    opts: &LoadOptions,
    params: OpenParams,
    on_block: &mut dyn FnMut(&super::grid::BlockProgress),
) -> Result<OpenedPackage, LoadError> {
    let started = std::time::Instant::now();
    let (world, opened, _) = grid_base_with_part(g, opts, false, on_block)?;
    serve_local_grid(g, opts, params, world, opened, started, false)
}

/// A grid zone opened from this computer's files with only some of its
/// graph blocks (spec 4.7.4 *The browser's lean grid ride*; OCW Studio,
/// spec 14 Phase 16 *Built (streamed grids)*): the opened zone that
/// streams its tiles as [`open_grid`]'s, the part of the graph, and what
/// fetches the next blocks.
pub struct LeanOpened {
    pub opened: OpenedPackage,
    pub part: ocw_world::grid::part::GraphPart,
    pub blocks: LeanBlocks,
}

/// Fetches the next graph blocks of a lean zone ([`LeanOpened`]): from the
/// same files or site the zone was opened from, each checked against its
/// SHA-256 in the block manifest (signed) or the index, kept in the
/// stream's cache over HTTP. Blocking: call it off the frame.
#[derive(Clone)]
pub struct LeanBlocks {
    pub zone: super::grid::LeanZone,
    fetch: Arc<PackageFetch>,
    keep: Option<PathBuf>,
}

impl LeanBlocks {
    /// Graph block `i` of the zone (its place in the zone's list): the
    /// checked bytes and whether they came from the cache.
    pub fn get(&self, i: usize) -> Result<(Vec<u8>, bool), String> {
        let lean = &self.zone;
        let b = lean
            .zone
            .blocks
            .get(i)
            .ok_or_else(|| format!("zone {}: no graph block {i}", lean.zone.zone))?;
        match &*self.fetch {
            PackageFetch::Grid(g) => now(super::grid::fetch_block(
                &g.inner,
                &lean.base_url,
                b,
                None::<&MemoryStore>,
                lean.signed,
            )),
            PackageFetch::GridHttp(g) => {
                let keep = self.keep.as_ref().map(DiskStore::new);
                now(super::grid::fetch_block(
                    &g.inner,
                    &lean.base_url,
                    b,
                    keep.as_ref(),
                    lean.signed,
                ))
            }
            _ => Err("not a grid zone".into()),
        }
    }
}

/// [`open_grid`] with only the graph blocks near `near` (`None`: the
/// middle of the zone's tiles); the next ones through
/// [`LeanOpened::blocks`].
pub fn open_grid_lean(
    g: &GridSpec,
    opts: &LoadOptions,
    params: OpenParams,
    near: Option<[f64; 2]>,
    on_block: &mut dyn FnMut(&super::grid::BlockProgress),
) -> Result<LeanOpened, LoadError> {
    let at = near.map_or(super::grid::LeanAt::Middle, super::grid::LeanAt::Local);
    let reach = super::grid::LEAN_START_REACH_M;
    open_grid_lean_at(g, opts, params, at, reach, on_block)
}

/// [`open_grid_lean`] with the first blocks within `reach_m` of `at` (the
/// desktop's lean ride, spec 4.7.5 E2 part 2).
pub fn open_grid_lean_at(
    g: &GridSpec,
    opts: &LoadOptions,
    params: OpenParams,
    at: super::grid::LeanAt,
    reach_m: f64,
    on_block: &mut dyn FnMut(&super::grid::BlockProgress),
) -> Result<LeanOpened, LoadError> {
    let started = std::time::Instant::now();
    let (opened, zone, part) = now(super::grid::open_lean_at(
        &LocalFiles::default(),
        &g.spec(),
        &local_index_params(opts),
        None::<&MemoryStore>,
        None,
        at,
        reach_m,
        on_block,
    ))
    .map_err(|e| LoadError::Package(g.index.clone(), e))?;
    let world = grid_world(&g.index, &opened)?;
    let o = serve_local_grid(g, opts, params, world, opened, started, true)?;
    Ok(LeanOpened {
        blocks: LeanBlocks {
            zone,
            fetch: o.fetch.clone(),
            keep: None,
        },
        part,
        opened: o,
    })
}

/// The stream of an opened local grid zone: the driver over its virtual
/// package file, the orthophotos, the far level.
fn serve_local_grid(
    g: &GridSpec,
    opts: &LoadOptions,
    params: OpenParams,
    mut world: LoadedWorld,
    opened: super::grid::GridOpened,
    started: std::time::Instant,
    lean: bool,
) -> Result<OpenedPackage, LoadError> {
    let err = |e: String| LoadError::Package(g.index.clone(), e);
    let layout = opened.layout.clone();
    let manifest = opened.base.manifest.clone();
    let base_url = opened.base_url.clone();
    let file_url = opened.base.file_url.clone();
    let fetch = Arc::new(PackageFetch::Grid(opened.fetch(LocalFiles::default())));
    let manifest_url = format!("{base_url}{MANIFEST_FILE}");
    let config = StreamConfig {
        world: g.index.to_string_lossy().into_owned(),
        source: WorldRef::Manifest(manifest_url),
        trust: TrustStore::default(),
        policy: UnsignedPolicy::Warn,
        now_unix_s: opts.now_unix_s,
        ranges: RangeParams::default(),
        cache_budget: 0,
        batch_tiles: 16,
        keep: None,
        skip_sections: Vec::new(),
        log: None,
        slice_bytes: None,
    };
    let clock_start = started;
    let whole_graph = opened.whole_graph;
    let base = opened.base;
    let driver: StreamDriver<Arc<PackageFetch>, DiskStore> = StreamDriver::new(
        fetch.clone(),
        None,
        config,
        Box::new(move || clock_start.elapsed().as_secs_f64() * 1000.0),
    )
    .with_known_base(
        manifest,
        world.trust.clone(),
        layout.entry.clone(),
        file_url,
    );
    let ortho = match fetch.grid() {
        Some(gf) => OrthoFile::of_grid(&layout, &gf.inner, &base_url)
            .map_err(err)?
            .map(Arc::new),
        None => None,
    };
    let far = match params.far_spacing_m {
        Some(sp) => Some(far_level(&fetch, None, &base, sp, params.far_batch.max(1)).map_err(err)?),
        None => None,
    };
    world.package = light_package(&base.package, far.as_ref());
    // A lean zone has some of its blocks by design.
    if !whole_graph && !lean {
        eprintln!(
            "warning: grid {}: its blocks do not cover the whole graph; joined at the cut ends",
            g.index.display()
        );
    }
    Ok(OpenedPackage {
        world,
        base,
        far,
        ortho,
        driver,
        fetch,
        url: None,
        open_ms: started.elapsed().as_secs_f64() * 1000.0,
    })
}

/// How to open a package on a files site (spec 4.7.4 S-2).
pub struct HttpOpen {
    pub trust: TrustStore,
    pub now_unix_s: i64,
    /// The chunk cache's folder (`<world cache>/stream`) and its limit
    /// (`world.cache_gb`).
    pub cache_dir: PathBuf,
    pub cache_budget: u64,
    /// The downloaded regions, pinned (never evicted, read first).
    pub pinned: Option<Arc<dyn PinnedChunks>>,
    pub http: crate::http::HttpRangeFetch,
}

/// Opens the package whose manifest is at `manifest_url` (or `ID` /
/// `ID@VERSION` under a `world-builder publish` base: [`WorldRef`]) on
/// a files site, verified and cached (spec 4.7.4 S-2): the base now, the
/// far level from the tiles already on the device, the tiles as asked.
pub fn open_http(
    world: &str,
    base_url: &str,
    opts: HttpOpen,
    params: OpenParams,
) -> Result<OpenedPackage, String> {
    let source = WorldRef::parse(world, base_url)?;
    let fetch = Arc::new(PackageFetch::Http(
        Box::new(opts.http),
        Some(opts.cache_dir.join("meta")),
    ));
    let started = std::time::Instant::now();
    let config = StreamConfig {
        world: world.into(),
        source,
        trust: opts.trust,
        // Never an unsigned package from the network (4.7.1).
        policy: UnsignedPolicy::Refuse,
        now_unix_s: opts.now_unix_s,
        ranges: RangeParams::default(),
        cache_budget: opts.cache_budget,
        batch_tiles: 16,
        keep: None,
        // The orthophotos: not over HTTP (see the module docs).
        skip_sections: vec![*b"ORTC"],
        log: None,
        slice_bytes: None,
    };
    let shared = Mutex::new(StreamShared::default());
    let mut driver: StreamDriver<Arc<PackageFetch>, DiskStore> = StreamDriver::new(
        fetch.clone(),
        Some(DiskStore::new(&opts.cache_dir)),
        config,
        Box::new(move || started.elapsed().as_secs_f64() * 1000.0),
    )
    .with_pinned(opts.pinned);
    let base = loop {
        let worked = now(driver.step(&shared));
        if let Some(b) = shared.lock().expect("not poisoned").base.take() {
            break b;
        }
        let s = shared.lock().expect("not poisoned");
        if matches!(s.consent, super::driver::Consent::Asking(_)) {
            return Err(format!(
                "{world}: signed by a key you have not trusted (an unofficial world); trust its key in World → Trusted keys first"
            ));
        }
        if driver.failed() || !worked {
            return Err(s
                .progress
                .error
                .clone()
                .unwrap_or_else(|| format!("{world}: the package's base did not load")));
        }
    };
    let far = match params.far_spacing_m {
        Some(sp) => Some(far_level(
            &fetch,
            driver.cache(),
            &base,
            sp,
            params.far_batch.max(1),
        )?),
        None => None,
    };
    let m = &base.manifest;
    let identity = PackageIdentity {
        id: m.id.clone(),
        version: m.version,
        content_hash: base.file.sha256,
    };
    let light = light_package(&base.package, far.as_ref());
    let url = base.file_url.clone();
    Ok(OpenedPackage {
        world: LoadedWorld {
            package: light,
            identity,
            manifest: Some(base.manifest.clone()),
            trust: base.trust.clone(),
            path: PathBuf::from(&url),
            manifest_path: None,
            grid: None,
        },
        base,
        far,
        ortho: None,
        driver,
        fetch,
        url: Some(url),
        open_ms: started.elapsed().as_secs_f64() * 1000.0,
    })
}

/// The route list of a grid version's zone from its signed root alone
/// (spec 4.7.4 *The route list in the root*; what Ride → Host a ride and
/// the World menu list of a grid no ride opened yet): `spec` on a files
/// site (`opts.http`, the root kept in `opts.cache_dir` with its pin) or a
/// path on this computer. No block manifest and no graph block is read;
/// the root's signature is checked against `opts.trust` (never an
/// unsigned or untrusted root).
pub fn grid_root_routes(spec: &str, opts: HttpOpen) -> Result<super::grid::RootRoutes, String> {
    let params = super::grid::IndexParams {
        trust: opts.trust.clone(),
        now_unix_s: opts.now_unix_s,
        policy: UnsignedPolicy::Refuse,
    };
    if spec.starts_with("http://") || spec.starts_with("https://") {
        let inner = MetaHttp {
            http: Box::new(opts.http),
            meta: Some(opts.cache_dir.join("meta")),
        };
        let keep = DiskStore::new(&opts.cache_dir);
        now(super::grid::root_routes(&inner, spec, &params, Some(&keep)))
    } else {
        now(super::grid::root_routes(
            &LocalFiles::default(),
            spec,
            &params,
            None::<&MemoryStore>,
        ))
    }
}

/// The Change world globe's graph blocks from files sites (spec 3.2.1
/// *Start point on the globe*, [`crate::globe_blocks`]): each world's
/// signed root checked as a ride's (unsigned or untrusted roots refused),
/// its blocks from the stream cache by their SHA-256, else fetched,
/// checked and kept there – the cache a ride from there uses. Blocking
/// ([`Self::lines`]): call it on a thread of its own.
pub struct GlobeBlocksHttp {
    inner: MetaHttp,
    params: super::grid::IndexParams,
    keep: DiskStore,
    source: crate::globe_blocks::BlockSource,
}

impl GlobeBlocksHttp {
    /// `allow_unsigned`: an unsigned root is read with a warning (a local
    /// test site under `--allow-unsigned`); else refused, as a ride's.
    pub fn new(opts: HttpOpen, allow_unsigned: bool) -> Self {
        let (inner, mut params, tail) = http_grid_source(opts);
        if allow_unsigned {
            params.policy = UnsignedPolicy::Warn;
        }
        Self {
            inner,
            params,
            keep: DiskStore::new(&tail.cache_dir),
            source: Default::default(),
        }
    }

    /// The roads of `ask`'s block.
    pub fn lines(
        &self,
        ask: &crate::globe_blocks::BlockAsk,
    ) -> Result<crate::globe_blocks::BlockLines, String> {
        let spec = &ask.key.spec;
        if !(spec.starts_with("http://") || spec.starts_with("https://")) {
            return Err(format!("{spec}: not a hosted grid world"));
        }
        now(self
            .source
            .lines(&self.inner, ask, &self.params, Some(&self.keep)))
    }

    /// Where a route of the world `spec` runs.
    pub fn route(
        &self,
        spec: &str,
        name: &str,
        start_block: &str,
    ) -> Result<super::grid::route_line::RouteLine, String> {
        now(self.source.route(
            &self.inner,
            spec,
            name,
            start_block,
            &self.params,
            Some(&self.keep),
        ))
    }
}

/// GPX import onto the grid worlds `specs` (spec 2.7 *GPX routes for
/// hosted rides*; [`super::grid::gpx`]): files sites' grids through
/// `http` (their blocks kept in its stream cache, unsigned roots refused),
/// grids on this computer (a folder or index with `#ZONE`, [`grid_spec`])
/// checked as `--world` loads them. The first spec is preferred; specs
/// that cannot be opened are left out while another one opens. Returns
/// the import and the spec (of `specs`) it was matched on. Blocking: run
/// it off the frame.
pub fn import_gpx_grid(
    specs: &[String],
    local: &LoadOptions,
    http: Option<HttpOpen>,
    gpx_text: &str,
    opts: &ocw_world::gpx_import::ImportOptions,
    on_block: &mut dyn FnMut(&super::grid::BlockProgress),
) -> Result<(super::grid::gpx::GridGpxImport, String), String> {
    use super::grid::gpx;
    let prep = ocw_world::gpx_import::prepare(gpx_text, opts)?;
    let (http_fetch, http_params, keep) = match http {
        Some(h) => {
            let (inner, params, tail) = http_grid_source(h);
            let keep = DiskStore::new(&tail.cache_dir);
            (Some(inner), Some(params), Some(keep))
        }
        None => (None, None, None),
    };
    let files = LocalFiles::default();
    let local_params = local_index_params(local);
    let is_http = |s: &str| s.starts_with("http://") || s.starts_with("https://");
    let mut versions = Vec::new();
    let mut errors = Vec::new();
    for s in specs {
        let got = if is_http(s) {
            match (&http_fetch, &http_params) {
                (Some(f), Some(p)) => {
                    now(super::grid::open_index(f, s, p, keep.as_ref())).map(|v| (v, s.clone()))
                }
                _ => Err(format!("{s}: no network access for grid worlds here")),
            }
        } else {
            let resolved = grid_spec(s).map_or_else(|| s.clone(), |g| g.spec());
            now(super::grid::open_index(
                &files,
                &resolved,
                &local_params,
                None::<&MemoryStore>,
            ))
            .map(|v| (v, s.clone()))
        };
        match got {
            Ok(v) => versions.push(v),
            Err(e) => errors.push(e),
        }
    }
    if versions.is_empty() {
        return Err(if errors.is_empty() {
            "no grid world is known to import the GPX onto (ride one first)".into()
        } else {
            errors.join("; ")
        });
    }
    let prefer = specs
        .first()
        .and_then(|s| super::grid::source_of(s))
        .and_then(|s| s.zone);
    let list: Vec<super::grid::GridVersion> = versions.iter().map(|(v, _)| v.clone()).collect();
    let (vi, zi) = gpx::choose_zone(&list, prefer.as_deref(), &prep.gpx.points)?;
    let (v, spec) = &versions[vi];
    let zone = &v.index.zones[zi];
    let got = if is_http(spec) {
        let f = http_fetch.as_ref().expect("an HTTP grid opened over HTTP");
        now(gpx::import_on_zone(
            f,
            v,
            zone,
            &prep,
            opts,
            keep.as_ref(),
            on_block,
        ))
    } else {
        now(gpx::import_on_zone(
            &files,
            v,
            zone,
            &prep,
            opts,
            None::<&MemoryStore>,
            on_block,
        ))
    }?;
    Ok((got, spec.clone()))
}

/// The route list kept with a grid version a ride opened (its root in
/// the stream cache `cache_dir`, by `root_sha256`): read without the
/// network; the root's signature was checked when it was kept, and its
/// SHA-256 is checked now. `None` when it is not kept (or damaged).
pub fn kept_root_routes(
    cache_dir: &Path,
    root_sha256: &str,
    spec: &str,
) -> Option<Vec<ocw_world::grid::routes::ZoneRoute>> {
    use super::ChunkStore;
    let sha = ocw_world::manifest::Hex::<32>::parse(root_sha256).ok()?;
    let keep = DiskStore::new(cache_dir);
    let bytes = now(keep.read(&sha.to_string())).ok()??;
    if ocw_world::manifest::sha256(&bytes) != sha {
        return None;
    }
    if super::grid::earth::is_earth_root(&bytes) {
        // An earth root (spec 4.7.5 *E4e – built*): the region at the
        // spec's start.
        let start = super::grid::source_of(spec).and_then(|s| s.start);
        return super::grid::earth::kept_earth_routes(&bytes, start);
    }
    Some(kept_zone(&bytes, spec)?.routes)
}

/// The zone `spec` names in a root's bytes (else its first).
fn kept_zone(bytes: &[u8], spec: &str) -> Option<ocw_world::grid::root::RootZone> {
    let opened =
        ocw_world::grid::root::open_root(bytes, &TrustStore::default(), 0, UnsignedPolicy::Warn)
            .ok()?;
    let zone = super::grid::source_of(spec).and_then(|s| s.zone);
    opened
        .root
        .zones
        .into_iter()
        .find(|z| zone.as_ref().is_none_or(|want| *want == z.zone))
}

/// The zone of a grid version a ride opened, from its kept root (as
/// [`kept_root_routes`]): its frame says where the zone's metres are, for
/// a saved start in a grid that is gone ([`crate::retired`]).
pub fn kept_root_zone(
    cache_dir: &Path,
    root_sha256: &str,
    spec: &str,
) -> Option<ocw_world::grid::root::RootZone> {
    use super::ChunkStore;
    let sha = ocw_world::manifest::Hex::<32>::parse(root_sha256).ok()?;
    let bytes = now(DiskStore::new(cache_dir).read(&sha.to_string())).ok()??;
    (ocw_world::manifest::sha256(&bytes) == sha)
        .then(|| kept_zone(&bytes, spec))
        .flatten()
}

/// Opens a zone of a grid version on a files site (spec 4.7.4 S-3e):
/// `spec` is `…/grid/latest` (the newest version, pinned for this ride),
/// `…/grid/<version>/root.json` (that version), with an optional `#ZONE`.
/// The signed root is checked against `opts.trust` (an unsigned or
/// untrusted root is refused: never an unsigned world from the network),
/// then the block manifests, then the zone's graph blocks – kept in the
/// chunk cache with the root and the pin, so the last version ridden
/// starts offline. The tiles stream through the same driver, disk cache
/// (content-addressed: a tile unchanged between versions is fetched
/// once), residency and prefetch as a package from the site; the far
/// level is built from the tiles already on the device.
/// `expect_root`: the root manifest's SHA-256 the ride must have (the
/// session's version, spec 4.7.4 *One world version per ride*): another
/// root is refused before any block or tile is read.
/// `on_block`: the graph blocks' progress (`BlockProgress::line`, the
/// loading screen's line of both apps), after each block.
pub fn open_grid_http(
    spec: &str,
    opts: HttpOpen,
    params: OpenParams,
    expect_root: Option<ocw_world::manifest::Sha256Hash>,
    on_block: &mut dyn FnMut(&super::grid::BlockProgress),
) -> Result<OpenedPackage, String> {
    let started = std::time::Instant::now();
    let (inner, index, tail) = http_grid_source(opts);
    let keep = DiskStore::new(&tail.cache_dir);
    let opened = now(super::grid::open_base_expecting(
        &inner,
        spec,
        &index,
        Some(&keep),
        expect_root,
        on_block,
    ))?;
    serve_http_grid(spec, inner, tail, opened, params, started, false)
}

/// [`open_grid_http`] with only the graph blocks near `near` (`None`: the
/// middle of the zone's tiles), the next ones through
/// [`LeanOpened::blocks`] (kept in the stream's cache like the first).
pub fn open_grid_http_lean(
    spec: &str,
    opts: HttpOpen,
    params: OpenParams,
    near: Option<[f64; 2]>,
    on_block: &mut dyn FnMut(&super::grid::BlockProgress),
) -> Result<LeanOpened, String> {
    let at = near.map_or(super::grid::LeanAt::Middle, super::grid::LeanAt::Local);
    let reach = super::grid::LEAN_START_REACH_M;
    open_grid_http_lean_at(spec, opts, params, at, reach, on_block)
}

/// [`open_grid_http_lean`] with the first blocks within `reach_m` of `at`
/// (the desktop's lean ride, spec 4.7.5 E2 part 2).
pub fn open_grid_http_lean_at(
    spec: &str,
    opts: HttpOpen,
    params: OpenParams,
    at: super::grid::LeanAt,
    reach_m: f64,
    on_block: &mut dyn FnMut(&super::grid::BlockProgress),
) -> Result<LeanOpened, String> {
    let started = std::time::Instant::now();
    let (inner, index, tail) = http_grid_source(opts);
    let keep_dir = tail.cache_dir.clone();
    let keep = DiskStore::new(&keep_dir);
    let (opened, zone, part) = now(super::grid::open_lean_at(
        &inner,
        spec,
        &index,
        Some(&keep),
        None,
        at,
        reach_m,
        on_block,
    ))?;
    let o = serve_http_grid(spec, inner, tail, opened, params, started, true)?;
    Ok(LeanOpened {
        blocks: LeanBlocks {
            zone,
            fetch: o.fetch.clone(),
            keep: Some(keep_dir),
        },
        part,
        opened: o,
    })
}

/// What a grid on a files site is streamed with besides its fetch.
struct HttpTail {
    trust: TrustStore,
    now_unix_s: i64,
    cache_dir: PathBuf,
    cache_budget: u64,
    pinned: Option<Arc<dyn PinnedChunks>>,
}

/// A grid on a files site: the fetch keeping its small files, how its
/// root is checked (never an unsigned or untrusted grid from the network,
/// 4.7.1), and the rest of `opts`.
fn http_grid_source(opts: HttpOpen) -> (MetaHttp, super::grid::IndexParams, HttpTail) {
    let inner = MetaHttp {
        http: Box::new(opts.http),
        meta: Some(opts.cache_dir.join("meta")),
    };
    let index = super::grid::IndexParams {
        trust: opts.trust.clone(),
        now_unix_s: opts.now_unix_s,
        policy: UnsignedPolicy::Refuse,
    };
    let tail = HttpTail {
        trust: opts.trust,
        now_unix_s: opts.now_unix_s,
        cache_dir: opts.cache_dir,
        cache_budget: opts.cache_budget,
        pinned: opts.pinned,
    };
    (inner, index, tail)
}

/// The stream of a grid zone opened on a files site: the driver over its
/// virtual package file with the disk cache, the far level from the tiles
/// already on the device.
fn serve_http_grid(
    spec: &str,
    inner: MetaHttp,
    tail: HttpTail,
    opened: super::grid::GridOpened,
    params: OpenParams,
    started: std::time::Instant,
    lean: bool,
) -> Result<OpenedPackage, String> {
    let zone = opened.zone.clone();
    let world_id = opened.world_id();
    let identity = PackageIdentity {
        id: super::grid::world_id_of(&zone, &opened.version.version, opened.version.root_sha256),
        version: 0,
        content_hash: opened
            .version
            .root_sha256
            .unwrap_or(opened.version.index_sha256),
    };
    let trust = opened.version.trust.clone();
    let offline = opened.version.offline;
    let layout = opened.layout.clone();
    let manifest = opened.base.manifest.clone();
    let file_url = opened.base.file_url.clone();
    let whole_graph = opened.whole_graph;
    let fetch = Arc::new(PackageFetch::GridHttp(opened.fetch(inner)));
    let base = opened.base;
    let config = StreamConfig {
        world: spec.into(),
        source: WorldRef::Manifest(format!("{}{MANIFEST_FILE}", opened.base_url)),
        trust: tail.trust,
        policy: UnsignedPolicy::Refuse,
        now_unix_s: tail.now_unix_s,
        ranges: RangeParams::default(),
        cache_budget: tail.cache_budget,
        batch_tiles: 16,
        keep: None,
        skip_sections: Vec::new(),
        log: None,
        slice_bytes: None,
    };
    let driver: StreamDriver<Arc<PackageFetch>, DiskStore> = StreamDriver::new(
        fetch.clone(),
        Some(DiskStore::new(&tail.cache_dir)),
        config,
        Box::new(move || started.elapsed().as_secs_f64() * 1000.0),
    )
    .with_pinned(tail.pinned)
    .with_known_base(
        manifest,
        trust.clone(),
        layout.entry.clone(),
        file_url.clone(),
    );
    // Its first step opens the chunk cache: the far level reads only the
    // tiles already on the device (nothing is downloaded for it).
    let mut driver = driver;
    now(driver.step(&Mutex::new(StreamShared::default())));
    let far = match params.far_spacing_m {
        Some(sp) => Some(far_level(
            &fetch,
            driver.cache(),
            &base,
            sp,
            params.far_batch.max(1),
        )?),
        None => None,
    };
    if !whole_graph && !lean {
        eprintln!(
            "warning: grid {spec}: its blocks do not cover the whole graph; joined at the cut ends"
        );
    }
    if offline {
        eprintln!("grid {spec}: the site cannot be reached – riding the version kept here");
    }
    Ok(OpenedPackage {
        world: LoadedWorld {
            package: light_package(&base.package, far.as_ref()),
            identity,
            manifest: None,
            trust,
            path: PathBuf::from(spec),
            manifest_path: None,
            grid: Some(world_id),
        },
        base,
        far,
        ortho: None,
        driver,
        fetch,
        url: Some(file_url),
        open_ms: started.elapsed().as_secs_f64() * 1000.0,
    })
}

/// The coarse far level: every tile read and verified once, its heights
/// kept at the far grid. With a `cache` (a package over HTTP) only the
/// tiles already on the device are read – nothing is downloaded for it.
fn far_level(
    fetch: &Arc<PackageFetch>,
    cache: Option<&super::ChunkCache<DiskStore>>,
    base: &StreamBase,
    spacing_m: f64,
    batch: usize,
) -> Result<WorldPackage, String> {
    let head = &base.package.head;
    let spacing = f64::from(head.tile_size_m) / f64::from(head.samples.max(2) - 1);
    let (stride, samples) = ocw_world::package::coarse_stride(head.samples, spacing, spacing_m);
    let chunks = tile_chunks(&base.file);
    let indices: Vec<usize> = chunks
        .values()
        .copied()
        .filter(|&i| cache.is_none_or(|c| c.contains(&base.file.chunks[i])))
        .collect();
    let mut tiles: BTreeMap<TileKey, Tile> = BTreeMap::new();
    // A grid zone whose tiles carry their details (spec 4.7.4 Q11 (a)):
    // what the far meshes read of them is gathered from the same chunks.
    let mut far_src = base
        .package
        .carries_tile_details()
        .then(|| base.package.clone());
    if let Some(cache) = cache {
        for &i in &indices {
            if let Some(b) = now(cache.get(&base.file.chunks[i])) {
                let t = base.package.read_coarse_tile(&b, stride)?;
                if let Some(f) = far_src.as_mut() {
                    f.add_far_details(&b)?;
                }
                tiles.insert(t.key, t);
            }
        }
        return Ok(far_src
            .as_ref()
            .unwrap_or(&base.package)
            .far_package(tiles, samples));
    }
    for part in indices.chunks(batch) {
        let (loaded, _) = now(load_chunks(
            fetch,
            None::<&super::ChunkCache<MemoryStore>>,
            &base.manifest,
            &base.file,
            &base.file_url,
            part,
            RangeParams::default(),
            &mut |_, _| {},
        ))
        .map_err(|e| e.to_string())?;
        for c in loaded {
            let t = base.package.read_coarse_tile(&c.bytes, stride)?;
            if let Some(f) = far_src.as_mut() {
                f.add_far_details(&c.bytes)?;
            }
            tiles.insert(t.key, t);
        }
    }
    Ok(far_src
        .as_ref()
        .unwrap_or(&base.package)
        .far_package(tiles, samples))
}

/// What [`LoadedWorld::package`] holds for a streamed package: the road
/// graph (shared), routes, region, places, time zone and the coarse
/// tiles (the area, heights and box) – none of the per-tile parts.
fn light_package(s: &StreamedPackage, far: Option<&WorldPackage>) -> WorldPackage {
    let b = s.base();
    WorldPackage {
        name: b.name.clone(),
        origin: b.origin,
        tile_size_m: b.tile_size_m,
        samples: far.map_or(b.samples, |f| f.samples),
        tiles: far.map(|f| f.tiles.clone()).unwrap_or_default(),
        graph: b.graph.clone(),
        routes: b.routes.clone(),
        region: b.region.clone(),
        time_zone: b.time_zone.clone(),
        landuse: None,
        buildings: None,
        bridges: None,
        look: Default::default(),
        obstacles: None,
        places: b.places.clone(),
        junctions: None,
        traffic: None,
        aero: b.aero.clone(),
        projection: b.projection,
    }
}

/// Between the app and the tile service: orthophoto requests and their
/// answers (the tiles themselves go through the driver's
/// [`StreamShared`]).
#[derive(Debug, Default)]
pub struct OrthoQueue {
    pub requests: Vec<TileKey>,
    pub arrived: Vec<(TileKey, Result<OrthoTile, String>)>,
}

/// The background thread that serves the tiles of an opened package
/// (spec 4.7.4 S-1): the app pushes `(key, chunk)` requests into
/// [`TileService::shared`] (and orthophoto requests into
/// [`TileService::ortho`]) and takes what arrived; nothing in a frame
/// waits for the file. Stops when dropped.
pub struct TileService {
    pub shared: Arc<Mutex<StreamShared>>,
    pub ortho: Arc<Mutex<OrthoQueue>>,
    pub fetch: Arc<PackageFetch>,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl OpenedPackage {
    /// Starts the tile service (the base is taken out first: `self.base`
    /// stays as it was).
    pub fn serve(&mut self) -> TileService {
        let shared = Arc::new(Mutex::new(StreamShared::default()));
        let ortho_q = Arc::new(Mutex::new(OrthoQueue::default()));
        let stop = Arc::new(AtomicBool::new(false));
        let mut driver = std::mem::replace(
            &mut self.driver,
            // A placeholder: the opened package serves once.
            StreamDriver::new(
                self.fetch.clone(),
                None,
                placeholder_config(),
                Box::new(|| 0.0),
            ),
        );
        let (s, q, st, f, o) = (
            shared.clone(),
            ortho_q.clone(),
            stop.clone(),
            self.fetch.clone(),
            self.ortho.clone(),
        );
        let thread = std::thread::Builder::new()
            .name("ocw-world-tiles".into())
            .spawn(move || {
                while !st.load(Ordering::Relaxed) {
                    let mut worked = now(driver.step(&s));
                    let keys = std::mem::take(&mut q.lock().expect("not poisoned").requests);
                    if !keys.is_empty() {
                        worked = true;
                        let got: Vec<(TileKey, Result<OrthoTile, String>)> = keys
                            .into_iter()
                            .filter_map(|k| Some((k, o.as_ref()?.read(&f, k)?)))
                            .collect();
                        q.lock().expect("not poisoned").arrived.extend(got);
                    }
                    if !worked {
                        std::thread::sleep(Duration::from_millis(2));
                    }
                }
            })
            .expect("a thread for the world's tiles");
        TileService {
            shared,
            ortho: ortho_q,
            fetch: self.fetch.clone(),
            stop,
            thread: Some(thread),
        }
    }
}

fn placeholder_config() -> StreamConfig {
    StreamConfig {
        world: String::new(),
        source: WorldRef::Manifest(String::new()),
        trust: TrustStore::default(),
        policy: UnsignedPolicy::Refuse,
        now_unix_s: 0,
        ranges: RangeParams::default(),
        cache_budget: 0,
        batch_tiles: 1,
        keep: None,
        skip_sections: Vec::new(),
        log: None,
        slice_bytes: None,
    }
}

impl TileService {
    /// Asks for tiles (and their orthophotos).
    pub fn request(&self, tiles: &[(TileKey, usize)]) {
        if tiles.is_empty() {
            return;
        }
        self.shared
            .lock()
            .expect("not poisoned")
            .requests
            .extend_from_slice(tiles);
        self.ortho
            .lock()
            .expect("not poisoned")
            .requests
            .extend(tiles.iter().map(|(k, _)| *k));
    }

    /// What arrived since the last call: tile chunks and orthophotos.
    #[allow(clippy::type_complexity)]
    pub fn take(
        &self,
    ) -> (
        Vec<(TileKey, Result<Vec<u8>, String>)>,
        Vec<(TileKey, Result<OrthoTile, String>)>,
    ) {
        let tiles = std::mem::take(&mut self.shared.lock().expect("not poisoned").arrived);
        let ortho = std::mem::take(&mut self.ortho.lock().expect("not poisoned").arrived);
        (tiles, ortho)
    }

    /// What the service's thread is doing (for errors): running or not,
    /// and the stream's stage and error.
    pub fn state(&self) -> String {
        let alive = self.thread.as_ref().is_some_and(|t| !t.is_finished());
        let s = self.shared.lock().expect("not poisoned");
        format!(
            "thread {}, stage {:?}{}",
            if alive { "running" } else { "ended" },
            s.progress.stage,
            s.progress
                .error
                .as_deref()
                .map(|e| format!(", {e}"))
                .unwrap_or_default()
        )
    }

    /// Requests not served yet.
    pub fn queued(&self) -> usize {
        self.shared.lock().expect("not poisoned").requests.len()
    }

    /// Replaces the prefetch list (chunk indices into the cache only,
    /// nearest first; spec 4.7.4 *Prefetch*).
    pub fn prefetch(&self, chunks: Vec<usize>) {
        self.shared.lock().expect("not poisoned").prefetch = chunks;
    }

    /// Whether the source is offline now, and the tile chunks on the
    /// device while it is (spec 4.7.4).
    pub fn offline(&self) -> Option<Arc<std::collections::BTreeSet<usize>>> {
        let s = self.shared.lock().expect("not poisoned");
        if s.offline {
            Some(s.cached.clone().unwrap_or_default())
        } else {
            None
        }
    }

    /// What the tiles and the prefetch transferred, and the regions' bytes.
    pub fn transfer(&self) -> (super::load::LoadStats, super::load::LoadStats, u64) {
        let s = self.shared.lock().expect("not poisoned");
        (s.tile_stats, s.prefetch_stats, s.pinned_bytes)
    }

    /// Like `transfer`, but skip a diagnostic sample if the tile thread is busy.
    pub fn try_transfer(&self) -> Option<(super::load::LoadStats, super::load::LoadStats, u64)> {
        let s = self.shared.try_lock().ok()?;
        Some((s.tile_stats, s.prefetch_stats, s.pinned_bytes))
    }
}

impl Drop for TileService {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl std::fmt::Debug for TileService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("TileService(..)")
    }
}

/// The trust status a streamed package was opened with (for logs).
pub fn describe(o: &OpenedPackage) -> String {
    let t: &TrustStatus = &o.world.trust;
    format!(
        "{} [{t}] streamed from {} ({} tiles, base and far level in {:.0} ms)",
        o.world.identity,
        o.world.path.display(),
        o.base.package.head.tile_count,
        o.open_ms
    )
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::stream::load::tests::published;
    use crate::stream::resident::{Residency, ResidentTiles};

    /// The test package written to `dir` (with a signed-looking unsigned
    /// manifest next to it, or none).
    pub(crate) fn write(dir: &Path, manifest: bool) -> (PathBuf, Vec<u8>) {
        let (bytes, m) = published();
        let p = dir.join("mini.ocwpkg");
        std::fs::write(&p, &bytes).unwrap();
        if manifest {
            std::fs::write(
                dir.join("mini.ocwpkg.manifest.json"),
                SignedManifest::unsigned(&m).to_json(),
            )
            .unwrap();
        }
        (p, bytes)
    }

    fn opts(dir: &Path) -> LoadOptions {
        LoadOptions::new(
            TrustStore::default(),
            crate::WorldCache::new(dir.join("cache")),
        )
    }

    #[test]
    fn a_scan_gives_the_manifests_chunks() {
        let tmp = tempfile::tempdir().unwrap();
        let (p, bytes) = write(tmp.path(), false);
        let e = scan_package(&p).unwrap();
        let (_, m) = published();
        let want = m.package_file().unwrap();
        assert_eq!(e.size, bytes.len() as u64);
        assert_eq!(e.sha256, want.sha256);
        assert_eq!(e.chunks, want.chunks);
        std::fs::write(&p, &bytes[..bytes.len() - 1]).unwrap();
        assert!(scan_package(&p).is_err());
    }

    /// Spec 4.7.4 S-1: a package opened from its file has the base of
    /// the whole file, every tile in the far level, and serves its tiles
    /// from a background thread; the tiles equal the whole file's.
    #[test]
    fn a_package_streams_from_its_file() {
        for manifest in [true, false] {
            let tmp = tempfile::tempdir().unwrap();
            let (p, bytes) = write(tmp.path(), manifest);
            let mut o = open_package(
                p.to_str().unwrap(),
                &opts(tmp.path()),
                OpenParams::default(),
            )
            .unwrap();
            let full = WorldPackage::from_bytes(&bytes).unwrap();
            assert_eq!(
                o.world.identity.content_hash,
                ocw_world::manifest::sha256(&bytes)
            );
            assert!(!o.world.trust.is_trusted());
            assert_eq!(o.world.package.graph, full.graph);
            let far = o.far.as_ref().unwrap();
            assert_eq!(far.tiles.len(), full.tiles.len());
            assert!(o.base.package.base().tiles.is_empty());
            // Only the base and the far level were read, never the file
            // at once (the far level reads every tile once).
            let svc = o.serve();
            let mut r = ResidentTiles::new(
                o.base.package.clone(),
                &o.base.file,
                Residency {
                    fetch_radius: 1,
                    keep_radius: 1,
                    budget_bytes: u64::MAX,
                },
            );
            let want = r.update_ahead([100.0, 100.0], &[]);
            assert_eq!(want.len(), 4);
            svc.request(&want);
            let deadline = std::time::Instant::now() + Duration::from_secs(10);
            let mut got = 0;
            while got < 4 {
                assert!(std::time::Instant::now() < deadline, "tiles came");
                let (tiles, _) = svc.take();
                for (k, b) in tiles {
                    r.arrive(k, &b.unwrap()).unwrap();
                    got += 1;
                }
                std::thread::sleep(Duration::from_millis(1));
            }
            let pkg = r.take_package().unwrap();
            for (k, t) in &pkg.tiles {
                assert_eq!(*t, full.tiles[k]);
            }
        }
    }

    /// The test package signed and published on a local range server
    /// (`w/test/mini/3/`), and how to open it over HTTP into `cache`.
    pub(crate) struct Site {
        pub server: crate::serve::RangeServer,
        pub bytes: Vec<u8>,
        pub manifest: Manifest,
        pub root: ocw_world::manifest::RootKeyPair,
    }

    pub(crate) fn site() -> Site {
        use crate::load::tests::{NOW, keys};
        let (root, key) = keys();
        let (bytes, _) = published();
        let mut m = Manifest::new("test/mini", "Mini", 3, NOW - 5, "test", vec![]).unwrap();
        m.add_file("mini.ocwpkg", &bytes).unwrap();
        let server = crate::serve::RangeServer::memory([
            ("w/test/mini/latest".to_string(), b"3\n".to_vec()),
            (
                "w/test/mini/3/manifest.json".to_string(),
                SignedManifest::signed(&m, &key).to_json().into_bytes(),
            ),
            ("w/test/mini/3/mini.ocwpkg".to_string(), bytes.clone()),
        ]);
        Site {
            server,
            bytes,
            manifest: m,
            root,
        }
    }

    impl Site {
        pub(crate) fn open(
            &self,
            cache: &Path,
            trust: TrustStore,
            pinned: Option<Arc<dyn PinnedChunks>>,
        ) -> Result<OpenedPackage, String> {
            open_http(
                "test/mini",
                &format!("{}/w/", self.server.url()),
                HttpOpen {
                    trust,
                    now_unix_s: crate::load::tests::NOW,
                    cache_dir: cache.join(super::super::disk::STREAM_DIR),
                    cache_budget: 1 << 30,
                    pinned,
                    http: crate::http::HttpRangeFetch::new(crate::http::HttpConfig::fast(
                        crate::http::HostList::local_only(),
                    )),
                },
                OpenParams::default(),
            )
        }

        pub(crate) fn trust(&self) -> TrustStore {
            TrustStore::new([self.root.public()])
        }
    }

    /// Takes tiles from `svc` until `n` arrived (60 s at most).
    pub(crate) fn take_n(svc: &TileService, n: usize) -> Vec<(TileKey, Result<Vec<u8>, String>)> {
        let deadline = std::time::Instant::now() + Duration::from_secs(60);
        let mut out = Vec::new();
        while out.len() < n {
            assert!(
                std::time::Instant::now() < deadline,
                "{} of {n} tiles came",
                out.len()
            );
            out.extend(svc.take().0);
            std::thread::sleep(Duration::from_millis(1));
        }
        out
    }

    /// Spec 4.7.4 S-2: the same stream over HTTP – the manifest's
    /// signature checked, the base and the tiles by range requests into
    /// the disk cache; offline the cached tiles still come and the others
    /// say "offline"; a second open reads the cache, not the network.
    #[test]
    fn a_package_streams_over_http_into_the_disk_cache() {
        let site = site();
        let tmp = tempfile::tempdir().unwrap();
        let full = WorldPackage::from_bytes(&site.bytes).unwrap();
        let mut o = site.open(tmp.path(), site.trust(), None).unwrap();
        assert!(o.world.trust.is_trusted());
        assert_eq!(o.world.package.graph, full.graph);
        assert_eq!(
            o.world.identity.content_hash,
            ocw_world::manifest::sha256(&site.bytes)
        );
        // Nothing cached yet: the far level has no tiles (none downloaded
        // for it).
        assert_eq!(o.far.as_ref().unwrap().tiles.len(), 0);
        let svc = o.serve();
        let mut r = ResidentTiles::new(
            o.base.package.clone(),
            &o.base.file,
            Residency {
                fetch_radius: 0,
                keep_radius: 1,
                budget_bytes: u64::MAX,
            },
        );
        let want = r.update_ahead([100.0, 100.0], &[]);
        assert_eq!(want.len(), 1);
        svc.request(&want);
        for (k, b) in take_n(&svc, 1) {
            let t = WorldPackage::from_bytes(&site.bytes).unwrap().tiles[&k].clone();
            r.arrive(k, &b.unwrap()).unwrap();
            assert_eq!(r.take_package().unwrap().tiles[&k], t);
        }
        // A corrupt chunk on the server is fetched again and verified.
        let tile = o
            .base
            .file
            .chunks
            .iter()
            .find(|c| c.name == "tile 1,0")
            .unwrap()
            .clone();
        site.server
            .corrupt("w/test/mini/3/mini.ocwpkg", tile.offset + 3, 1);
        svc.request(&[(
            TileKey { x: 1, z: 0 },
            o.base
                .file
                .chunks
                .iter()
                .position(|c| c.name == "tile 1,0")
                .unwrap(),
        )]);
        let got = take_n(&svc, 1);
        assert!(got[0].1.is_ok(), "{:?}", got[0].1);
        // The network is cut: the cached tiles still come, the others are
        // "offline" (asked for again later), and the cached area is known.
        site.server.set_down(true);
        let i20 = o
            .base
            .file
            .chunks
            .iter()
            .position(|c| c.name == "tile 2,0")
            .unwrap();
        svc.request(&[(TileKey { x: 2, z: 0 }, i20)]);
        let got = take_n(&svc, 1);
        let e = got[0].1.clone().unwrap_err();
        assert!(super::super::driver::is_offline_error(&e), "{e}");
        // Within the back-off the driver notices it is offline.
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        let cached = loop {
            if let Some(c) = svc.offline() {
                break c;
            }
            assert!(std::time::Instant::now() < deadline, "offline noticed");
            svc.request(&[(TileKey { x: 2, z: 0 }, i20)]);
            let _ = take_n(&svc, 1);
        };
        let i00 = o
            .base
            .file
            .chunks
            .iter()
            .position(|c| c.name == "tile 0,0")
            .unwrap();
        assert!(
            cached.contains(&i00) && !cached.contains(&i20),
            "{cached:?}"
        );
        svc.request(&[(TileKey { x: 0, z: 0 }, i00)]);
        assert!(
            take_n(&svc, 1)[0].1.is_ok(),
            "a cached tile rides on offline"
        );
        // The network comes back: the tile comes.
        site.server.set_down(false);
        o.fetch.http().unwrap().retry_now();
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            svc.request(&[(TileKey { x: 2, z: 0 }, i20)]);
            if take_n(&svc, 1)[0].1.is_ok() {
                break;
            }
            assert!(std::time::Instant::now() < deadline, "back online");
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(svc.offline().is_none());
        drop(svc);
        // A second open: base and the three tiles from the disk cache, and
        // the far level has the cached tiles.
        let before = site.server.served_bytes();
        let log_before = site.server.log().len();
        let o2 = site.open(tmp.path(), site.trust(), None).unwrap();
        assert_eq!(o2.far.as_ref().unwrap().tiles.len(), 3);
        let package_bytes: u64 = site
            .server
            .log()
            .iter()
            .filter(|l| l.path.ends_with(".ocwpkg"))
            .map(|l| l.bytes)
            .sum();
        assert!(package_bytes > 0);
        // Only the version pointer and the manifest again (its signature is
        // checked on every open); nothing of the package.
        assert!(
            site.server.log()[log_before..]
                .iter()
                .all(|l| !l.path.ends_with(".ocwpkg")),
            "the second open came from the cache: {:?}",
            &site.server.log()[log_before..]
        );
        assert!(site.server.served_bytes() - before < 8000);
    }

    #[test]
    fn an_untrusted_or_unsigned_package_is_refused_over_http() {
        let site = site();
        let tmp = tempfile::tempdir().unwrap();
        let e = site
            .open(tmp.path(), TrustStore::default(), None)
            .err()
            .unwrap();
        assert!(e.contains("root") || e.contains("trust"), "{e}");
        // Nothing of the package was fetched.
        assert!(
            site.server
                .log()
                .iter()
                .all(|l| !l.path.ends_with(".ocwpkg"))
        );
        // An unsigned manifest is refused too (never from the network).
        site.server.put(
            "w/test/mini/3/manifest.json",
            SignedManifest::unsigned(&site.manifest)
                .to_json()
                .into_bytes(),
        );
        assert!(site.open(tmp.path(), site.trust(), None).is_err());
    }

    /// A downloaded region's chunks are read first and never fetched
    /// (spec 4.7.4: pinned), also with the network cut from the start.
    #[test]
    fn a_kept_region_rides_offline_from_the_start() {
        let site = site();
        let tmp = tempfile::tempdir().unwrap();
        let regions = Arc::new(super::super::disk::RegionChunks::in_cache(tmp.path()));
        // Every chunk of the package kept (Keep for offline).
        let file = site.manifest.package_file().unwrap().clone();
        for c in &file.chunks {
            let b = &site.bytes[c.offset as usize..(c.offset + c.size) as usize];
            regions.put(c, b).unwrap();
        }
        // The manifest still comes from the site (kept beside it later).
        let mut o = site
            .open(tmp.path(), site.trust(), Some(regions.clone()))
            .unwrap();
        // With the site down from the start, the kept manifest opens it.
        site.server.set_down(true);
        let offline = site
            .open(tmp.path(), site.trust(), Some(regions.clone()))
            .unwrap();
        assert_eq!(offline.world.identity, o.world.identity);
        site.server.set_down(false);
        // The far level has every tile, nothing of the package fetched.
        let full = WorldPackage::from_bytes(&site.bytes).unwrap();
        assert_eq!(o.far.as_ref().unwrap().tiles.len(), full.tiles.len());
        assert!(
            site.server
                .log()
                .iter()
                .all(|l| !l.path.ends_with(".ocwpkg"))
        );
        site.server.set_down(true);
        let svc = o.serve();
        let all: Vec<(TileKey, usize)> = tile_chunks(&o.base.file).into_iter().collect();
        svc.request(&all);
        for (_, r) in take_n(&svc, all.len()) {
            r.unwrap();
        }
    }

    /// Two packages streamed at once (a home and a neighbour, each with
    /// its own tile service): the second one's tiles arrive too.
    #[test]
    fn two_packages_stream_at_once() {
        let tmp = tempfile::tempdir().unwrap();
        let (a_dir, b_dir) = (tmp.path().join("a"), tmp.path().join("b"));
        std::fs::create_dir_all(&a_dir).unwrap();
        std::fs::create_dir_all(&b_dir).unwrap();
        let (pa, _) = write(&a_dir, true);
        let (pb, _) = write(&b_dir, false);
        let mut a = open_package(
            pa.to_str().unwrap(),
            &opts(tmp.path()),
            OpenParams::default(),
        )
        .unwrap();
        let _sa = a.serve();
        let mut b = open_package(
            pb.to_str().unwrap(),
            &opts(tmp.path()),
            OpenParams::default(),
        )
        .unwrap();
        let sb = b.serve();
        let mut r = ResidentTiles::new(
            b.base.package.take(),
            &b.base.file,
            Residency {
                fetch_radius: 1,
                keep_radius: 1,
                budget_bytes: u64::MAX,
            },
        );
        let want = r.update_ahead([100.0, 100.0], &[]);
        assert_eq!(want.len(), 4);
        sb.request(&want);
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        let mut got = 0;
        while got < want.len() {
            assert!(std::time::Instant::now() < deadline, "tiles came: {got}");
            let (tiles, _) = sb.take();
            for (k, bytes) in tiles {
                r.arrive(k, &bytes.unwrap()).unwrap();
                got += 1;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// A package with a road graph whose stored junctions (`JNCT`, `RDGE`,
    /// `JMRB`) differ from the ones computed from the graph: a crossing at
    /// the corner of four tiles, one outline point of its patch moved.
    fn junction_package() -> WorldPackage {
        use ocw_world::junction::JunctionSet;
        use ocw_world::junction::fixtures::{crossing, strips};
        use ocw_world::junction::section::{
            FLAG_SETTLED, JunctionData, JunctionIndex, MiniRoundabouts, StoredRule, strip_edges_of,
        };
        use ocw_world::package::Tile;
        let g = crossing([0.05, -0.04, 0.10, 0.0]);
        let size = 1000.0;
        let mut tiles: BTreeMap<TileKey, Tile> = BTreeMap::new();
        for (_, s) in strips(&g) {
            // Split as the world builder splits them: a run reaches one
            // point into the next tile.
            let mut runs: Vec<(TileKey, Vec<[f32; 3]>)> = Vec::new();
            for (i, p) in s.points.iter().enumerate() {
                let key = TileKey::containing([f64::from(p[0]), f64::from(p[2])], size);
                match runs.last_mut() {
                    Some((k, run)) if *k == key => run.push(*p),
                    last => {
                        if let Some((_, run)) = last {
                            run.push(*p);
                        }
                        let mut run = Vec::new();
                        if i > 0 {
                            run.push(s.points[i - 1]);
                        }
                        run.push(*p);
                        runs.push((key, run));
                    }
                }
            }
            for (key, run) in runs.into_iter().filter(|r| r.1.len() >= 2) {
                tiles
                    .entry(key)
                    .or_insert_with(|| Tile {
                        key,
                        heights: vec![0.0; 9],
                        roads: Vec::new(),
                    })
                    .roads
                    .push(ocw_world::RoadStrip {
                        points: run,
                        ..s.clone()
                    });
            }
        }
        // Two tiles more without roads, away from the crossing.
        for key in [TileKey { x: 3, z: 0 }, TileKey { x: 3, z: 1 }] {
            tiles.insert(
                key,
                Tile {
                    key,
                    heights: vec![1.0; 9],
                    roads: Vec::new(),
                },
            );
        }
        let mut pkg = crate::stream::load::tests::package();
        pkg.tiles = tiles;
        pkg.graph = Some(g.clone().into());
        let mut index = JunctionIndex::of_set(&g, &JunctionSet::new(&g), FLAG_SETTLED);
        let moved = index
            .rules
            .make_mut()
            .iter_mut()
            .find_map(|(_, r)| match r {
                StoredRule::Patch(p) => p.outline.first_mut(),
                _ => None,
            })
            .expect("the crossing has a patch");
        moved.d[0] += 0.5;
        pkg.junctions = Some(Arc::new(JunctionData {
            index: Some(Arc::new(index)),
            strip_edges: Some(strip_edges_of(&pkg, &g)),
            mini_roundabouts: Some(MiniRoundabouts {
                vertex_count: g.vertices.len() as u32,
                vertices: vec![0],
            }),
            wire: None,
        }));
        pkg
    }

    /// The package of `tiles` as the browser streams it (spec 14 Phase 10
    /// B2): the driver over HTTP, the base without the road traffic
    /// (`apps/web`'s `BROWSER_SKIPPED_SECTIONS`).
    fn browser_stream(bytes: &[u8], tiles: &[(TileKey, usize)]) -> WorldPackage {
        use crate::stream::load::MemoryFetch;
        let base_url = "https://w.example/worlds/";
        let mut m = Manifest::new("test/mini", "Mini", 3, 0, "test", vec![]).unwrap();
        m.add_file("mini.ocwpkg", bytes).unwrap();
        let dir = format!("{base_url}test/mini/3/");
        let fetch = MemoryFetch::with([
            (format!("{base_url}test/mini/latest"), b"3\n".to_vec()),
            (
                format!("{dir}manifest.json"),
                SignedManifest::unsigned(&m).to_json().into_bytes(),
            ),
            (format!("{dir}mini.ocwpkg"), bytes.to_vec()),
        ]);
        let config = StreamConfig {
            world: "test/mini".into(),
            source: WorldRef::parse("test/mini", base_url).unwrap(),
            trust: TrustStore::default(),
            policy: UnsignedPolicy::Warn,
            now_unix_s: 1000,
            ranges: RangeParams::default(),
            cache_budget: 1 << 20,
            batch_tiles: 4,
            keep: None,
            skip_sections: vec![*ocw_world::traffic::TRAFFIC_TAG],
            log: None,
            slice_bytes: None,
        };
        let store = MemoryStore::default();
        let shared = Mutex::new(StreamShared::default());
        let mut d = StreamDriver::new(&fetch, Some(&store), config, Box::new(|| 0.0));
        let step = |d: &mut StreamDriver<&MemoryFetch, &MemoryStore>| {
            for _ in 0..100 {
                if !now(d.step(&shared)) {
                    break;
                }
            }
        };
        step(&mut d);
        let base = shared.lock().unwrap().base.take().expect("the base");
        shared.lock().unwrap().requests = tiles.to_vec();
        step(&mut d);
        let mut r = ResidentTiles::new(
            base.package,
            &base.file,
            Residency {
                fetch_radius: 1,
                keep_radius: 1,
                budget_bytes: u64::MAX,
            },
        );
        for (k, b) in std::mem::take(&mut shared.lock().unwrap().arrived) {
            r.arrive(k, &b.unwrap()).unwrap();
        }
        r.take_package().unwrap()
    }

    /// Spec 4.7.4 S-1 (4.8.8 J2): a streamed ride draws the junctions the
    /// whole package draws – the stored junction rules (`JNCT`), strip
    /// edges (`RDGE`) and mini-roundabouts (`JMRB`) come with the streamed
    /// tiles, not computed from the graph; the junction surfaces of a
    /// streamed and a whole load of the same tiles are the same.
    #[test]
    fn streamed_tiles_draw_the_stored_junctions() {
        use ocw_world::junction::JunctionSet;
        let bytes = junction_package().to_bytes();
        let full = WorldPackage::from_bytes(&bytes).unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join("mini.ocwpkg");
        std::fs::write(&p, &bytes).unwrap();
        let mut o = open_package(
            p.to_str().unwrap(),
            &opts(tmp.path()),
            OpenParams::default(),
        )
        .unwrap();
        let svc = o.serve();
        let mut r = ResidentTiles::new(
            o.base.package.clone(),
            &o.base.file,
            Residency {
                fetch_radius: 1,
                keep_radius: 1,
                budget_bytes: u64::MAX,
            },
        );
        let want = r.update_ahead([0.0, 0.0], &[]);
        assert_eq!(want.len(), 3, "the crossing's three tiles: {want:?}");
        svc.request(&want);
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        let mut got = 0;
        while got < want.len() {
            assert!(std::time::Instant::now() < deadline, "tiles came");
            let (tiles, _) = svc.take();
            for (k, b) in tiles {
                r.arrive(k, &b.unwrap()).unwrap();
                got += 1;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        let streamed = r.take_package().unwrap();
        assert_eq!(streamed.tiles.len(), 3);
        // The stored sections, as the whole load has them.
        assert_eq!(streamed.junctions, full.junctions);
        let g = full.graph.as_deref().unwrap();
        let sg = streamed.graph.as_deref().unwrap();
        let stored = |p: &WorldPackage, g| {
            JunctionSet::with_index(g, p.junctions.as_ref().and_then(|j| j.index_for(g)))
        };
        let (whole_set, streamed_set) = (stored(&full, g), stored(&streamed, sg));
        assert!(whole_set.is_stored() && streamed_set.is_stored());
        let computed = JunctionSet::new(g);
        let mut differ = 0;
        for v in 0..g.vertices.len() {
            assert_eq!(streamed_set.rule(sg, v), whole_set.rule(g, v), "vertex {v}");
            differ += usize::from(computed.rule(g, v) != whole_set.rule(g, v));
        }
        assert!(
            differ > 0,
            "the stored junctions differ from the computed ones"
        );
        // The strip edges of every resident tile.
        let edges = full.junctions.as_ref().unwrap().strip_edges_for(g).unwrap();
        let s_edges = streamed
            .junctions
            .as_ref()
            .unwrap()
            .strip_edges_for(sg)
            .unwrap();
        for (k, t) in &streamed.tiles {
            assert_eq!(
                s_edges.tile(*k, t.roads.len()),
                edges.tile(*k, full.tiles[k].roads.len())
            );
        }
        // The browser's stream of the same package (the same driver over
        // HTTP, its base without the road traffic): the same junctions,
        // tile for tile (the user, 2026-12-05: both apps draw the junctions
        // built beforehand).
        let browser = browser_stream(&bytes, &want);
        assert!(
            browser
                .junctions
                .as_ref()
                .is_some_and(|j| j.index.is_some())
        );
        assert_eq!(browser.junctions, streamed.junctions);
        assert_eq!(
            browser.tiles.keys().collect::<Vec<_>>(),
            streamed.tiles.keys().collect::<Vec<_>>()
        );
        let bg = browser.graph.as_deref().unwrap();
        let browser_set = stored(&browser, bg);
        assert!(browser_set.is_stored());
        for v in 0..g.vertices.len() {
            assert_eq!(
                browser_set.rule(bg, v),
                streamed_set.rule(sg, v),
                "vertex {v}"
            );
        }
        // Every version of the streamed package shares one copy.
        let w = r.update_ahead([3500.0, 500.0], &[]);
        svc.request(&w);
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        let mut got = 0;
        while got < w.len() {
            assert!(std::time::Instant::now() < deadline, "tiles came");
            let (tiles, _) = svc.take();
            for (k, b) in tiles {
                r.arrive(k, &b.unwrap()).unwrap();
                got += 1;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        let later = r.take_package().unwrap();
        assert!(Arc::ptr_eq(
            later.junctions.as_ref().unwrap(),
            streamed.junctions.as_ref().unwrap()
        ));
    }

    /// Spec 4.7.4 S-1: the orthophoto corridor is not decoded whole; each
    /// resident tile's part is read from the file with the tile and equals
    /// the whole package's.
    #[test]
    fn the_orthophoto_comes_with_its_tile() {
        use ocw_world::ortho::{OrthoEncoding, OrthoTile};
        let (bytes, _) = published();
        let mut pkg = WorldPackage::from_bytes(&bytes).unwrap();
        let tile = |n: u8| OrthoTile {
            weights: vec![n; 7],
            chunks: [((0u8, 1u8), vec![n; 30 + n as usize]), ((2, 2), vec![9; 5])].into(),
        };
        pkg.look.ortho = Some(OrthoCorridor {
            pixel_m: 0.5,
            half_width_m: 50.0,
            chunks: 4,
            weight_cells: 4,
            encoding: OrthoEncoding::Jpeg,
            sources: vec![0],
            tiles: [
                (TileKey { x: 0, z: 0 }, tile(1)),
                (TileKey { x: 1, z: 0 }, tile(2)),
                (TileKey { x: 3, z: 2 }, tile(3)),
            ]
            .into(),
        });
        let bytes = pkg.to_bytes();
        let full = WorldPackage::from_bytes(&bytes).unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join("mini.ocwpkg");
        std::fs::write(&p, &bytes).unwrap();
        let mut o = open_package(
            p.to_str().unwrap(),
            &opts(tmp.path()),
            OpenParams::default(),
        )
        .unwrap();
        let ortho = o.ortho.clone().unwrap();
        assert_eq!(ortho.tile_count(), 3);
        assert!(
            o.base.package.base().look.ortho.is_none(),
            "not decoded whole"
        );
        let svc = o.serve();
        let mut r = ResidentTiles::new(
            o.base.package.clone(),
            &o.base.file,
            Residency {
                fetch_radius: 0,
                keep_radius: 0,
                budget_bytes: u64::MAX,
            },
        );
        r.set_ortho_head(Some(ortho.head.clone()));
        let want = r.update_ahead([1500.0, 500.0], &[]);
        assert_eq!(want.len(), 1);
        svc.request(&want);
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        let (mut tiles, mut orthos) = (0, 0);
        while tiles < 1 || orthos < 1 {
            assert!(std::time::Instant::now() < deadline);
            let (t, o) = svc.take();
            for (k, b) in t {
                r.arrive(k, &b.unwrap()).unwrap();
                tiles += 1;
            }
            for (k, x) in o {
                r.arrive_ortho(k, x.unwrap());
                orthos += 1;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        let got = r.take_package().unwrap();
        let c = got.look.ortho.unwrap();
        let k = TileKey { x: 1, z: 0 };
        assert_eq!(c.tiles.len(), 1);
        assert_eq!(c.tiles[&k], full.look.ortho.as_ref().unwrap().tiles[&k]);
        assert_eq!(c.pixel_m, 0.5);
    }

    /// A neighbour's skeleton read chunk by chunk is the skeleton of the
    /// whole file.
    #[test]
    fn a_skeleton_reads_only_its_chunks() {
        for manifest in [true, false] {
            let tmp = tempfile::tempdir().unwrap();
            let (p, bytes) = write(tmp.path(), manifest);
            let w = open_skeleton(p.to_str().unwrap(), &opts(tmp.path())).unwrap();
            assert_eq!(
                w.package,
                WorldPackage::skeleton_from_bytes(&bytes).unwrap()
            );
            assert_eq!(w.identity.content_hash, ocw_world::manifest::sha256(&bytes));
        }
    }

    /// The test package as a UTM build on the grid's kilometre lines with
    /// a made-up road across the block line x = 2000 (E 768 km), cut into
    /// grid files in `dir/grid` (spec 4.7.4 S-3a).
    fn write_grid(dir: &Path) -> (PathBuf, WorldPackage, ocw_world::grid::files::ZoneEntry) {
        let pkg = grid_package();
        let (zone, files) = ocw_world::grid::files::grid_files(&pkg).unwrap();
        let root = dir.join("grid");
        for (path, bytes) in &files {
            let p = root.join(path);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, bytes).unwrap();
        }
        let index = ocw_world::grid::files::GridIndex {
            format: ocw_world::grid::files::INDEX_FORMAT,
            version: "test".into(),
            source: pkg.name.clone(),
            zones: vec![zone.clone()],
        };
        std::fs::write(
            root.join(ocw_world::grid::files::INDEX_FILE),
            index.to_json(),
        )
        .unwrap();
        (root, pkg, zone)
    }

    /// The road graph a grid of `pkg` serves: its keyed blocks joined
    /// (spec 4.7.5 E1: the edges cut at the 8 km lines).
    pub(crate) fn grid_graph(pkg: &WorldPackage) -> ocw_world::graph::RoadGraph {
        let (zone, files) = ocw_world::grid::files::grid_files(pkg).unwrap();
        let files: BTreeMap<String, Vec<u8>> = files.into_iter().collect();
        let blocks: Vec<Vec<u8>> = zone.blocks.iter().map(|b| files[&b.path].clone()).collect();
        let a = ocw_world::grid::assemble::assemble(&zone, &blocks).unwrap();
        assert!(a.whole_graph);
        a.package.base().graph.as_deref().unwrap().clone()
    }

    /// The made-up package of the grid tests: UTM 32N on the kilometre
    /// lines, one road across a block line.
    pub(crate) fn grid_package() -> WorldPackage {
        use ocw_world::geo::{Projection, UtmFrame, UtmZone};
        use ocw_world::graph::{Edge, EdgeId, Oneway, RoadClass, RoadGraph, VertexId};
        let mut pkg = crate::stream::load::tests::package();
        pkg.set_projection(Projection::Utm(UtmFrame {
            zone: UtmZone::new(32, false).unwrap(),
            easting0: 766_000.0,
            northing0: 5_232_000.0,
        }));
        let points = vec![[100.0, 1500.0], [2000.0, 1490.0], [3900.0, 1500.0]];
        let len = 3800.5_f64;
        pkg.graph = Some(Arc::new(RoadGraph {
            vertices: vec![points[0], points[2]],
            edges: vec![Edge {
                id: EdgeId(7),
                from: VertexId(0),
                to: VertexId(1),
                points,
                class: RoadClass::Secondary,
                name: Some("Ada-Strasse".into()),
                width_m: 6.0,
                bridge: false,
                tunnel: false,
                dead_end_m: None,
                boundary: false,
                oneway: Oneway::No,
                bike: Default::default(),
                osm_way: 70,
                profile: (0..=(len / 5.0).ceil() as usize)
                    .map(|i| f64::from(400.0f32 + i as f32 * 0.1))
                    .collect(),
            }],
            boundary_vertices: Default::default(),
        }));
        // The tiles' own details (spec 4.7.4 Q11 (a): only in the tile
        // files): land use and a house in every tile.
        let mut lu = BTreeMap::new();
        let mut houses = BTreeMap::new();
        for (i, k) in pkg.tiles.keys().enumerate() {
            let (x0, z0) = (k.x as f32 * 1000.0, k.z as f32 * 1000.0);
            lu.insert(
                *k,
                ocw_world::landuse::LandUseTile {
                    classes: (0..16)
                        .map(|c| {
                            if (c + i) % 3 == 0 {
                                ocw_world::landuse::LandClass::Forest
                            } else {
                                ocw_world::landuse::LandClass::Meadow
                            }
                        })
                        .collect(),
                    water: Vec::new(),
                },
            );
            houses.insert(
                *k,
                vec![ocw_world::buildings::Building {
                    kind: ocw_world::buildings::BuildingKind::House,
                    outline: vec![
                        [x0 + 300.0, z0 + 300.0],
                        [x0 + 312.0, z0 + 300.0],
                        [x0 + 312.0, z0 + 310.0],
                        [x0 + 300.0, z0 + 310.0],
                    ],
                    holes: vec![],
                    base_y: 399.0,
                    eave_y: 406.0 + i as f32,
                    roof: ocw_world::buildings::Roof::Flat,
                    tags: Default::default(),
                    parts: Default::default(),
                }],
            );
        }
        pkg.landuse = Some(ocw_world::landuse::LandUse {
            cells: 4,
            tiles: lu,
        });
        pkg.buildings = Some(houses);
        WorldPackage::from_bytes(&pkg.to_bytes()).unwrap()
    }

    /// Spec 4.7.4 S-3a: a world rides from its grid files – the blocks
    /// joined into the base (the graph exactly as built), the tiles from
    /// their `.ocwtile` files through the same stream as a package's,
    /// each checked; loaded whole it is the package byte for byte; a
    /// damaged tile file is refused when its tile is asked for.
    #[test]
    fn a_world_streams_from_its_grid_files() {
        let tmp = tempfile::tempdir().unwrap();
        let (root, pkg, zone) = write_grid(tmp.path());
        assert_eq!(zone.blocks.len(), 2, "the road crosses a block line");
        let spec = root.to_str().unwrap();
        let mut o = open_package(spec, &opts(tmp.path()), OpenParams::default()).unwrap();
        assert!(
            !o.world.trust.is_trusted(),
            "unsigned: loads with a warning"
        );
        assert_eq!(o.world.package.graph.as_deref(), Some(&grid_graph(&pkg)));
        assert_eq!(o.base.package.base().projection, pkg.projection);
        assert_eq!(o.far.as_ref().unwrap().tiles.len(), pkg.tiles.len());
        // Spec 4.7.4 Q11 (a): the blocks hold no tile details; the far
        // level has every tile's land use from the tiles' own chunks.
        assert!(o.base.package.carries_tile_details());
        assert!(o.base.package.base().buildings.is_none());
        assert!(o.base.package.land_use().is_none());
        assert_eq!(
            o.far.as_ref().unwrap().landuse.as_ref().unwrap().tiles,
            pkg.landuse.as_ref().unwrap().tiles
        );
        let svc = o.serve();
        let mut r = ResidentTiles::new(
            o.base.package.clone(),
            &o.base.file,
            Residency {
                fetch_radius: 1,
                keep_radius: 1,
                budget_bytes: u64::MAX,
            },
        );
        let want = r.update_ahead([1900.0, 1500.0], &[]);
        assert_eq!(want.len(), 9, "the tile and its ring");
        svc.request(&want);
        for (k, b) in take_n(&svc, 9) {
            r.arrive(k, &b.unwrap()).unwrap();
        }
        let got = r.take_package().unwrap();
        assert_eq!(got.tiles.len(), 9);
        for (k, t) in &got.tiles {
            assert_eq!(*t, pkg.tiles[k], "tile {k:?}");
            // Each tile's details came with it (spec 4.7.4 Q11 (a)).
            assert_eq!(
                got.buildings.as_ref().unwrap()[k],
                pkg.buildings.as_ref().unwrap()[k],
                "tile {k:?}"
            );
            assert_eq!(
                got.landuse.as_ref().unwrap().tiles[k],
                pkg.landuse.as_ref().unwrap().tiles[k],
                "tile {k:?}"
            );
        }
        // Only the resident tiles' details are kept; they go with them.
        assert_eq!(r.streamed().land_use().unwrap().len(), 9);
        let gone: Vec<TileKey> = got.tiles.keys().copied().collect();
        let later = r.update_ahead([3500.0, 1500.0], &[]);
        assert_eq!(later.len(), 3, "the column x = 3 comes, x = 0 and 1 go");
        svc.request(&later);
        for (k, b) in take_n(&svc, later.len()) {
            r.arrive(k, &b.unwrap()).unwrap();
        }
        let moved = r.take_package().unwrap();
        for k in gone.iter().filter(|k| !moved.tiles.contains_key(k)) {
            assert!(
                !r.streamed()
                    .base()
                    .buildings
                    .as_ref()
                    .unwrap()
                    .contains_key(k),
                "the details of {k:?} went with it"
            );
        }
        for k in moved.tiles.keys() {
            assert_eq!(
                moved.buildings.as_ref().unwrap()[k],
                pkg.buildings.as_ref().unwrap()[k]
            );
        }
        // The browser's way (any RangeFetch, here the files): the same
        // base, and its virtual file serves the same tile bytes.
        let files = LocalFiles::default();
        let index = format!("{spec}/grid.json");
        let params = |policy| crate::stream::grid::IndexParams {
            trust: TrustStore::default(),
            now_unix_s: crate::load::tests::NOW,
            policy,
        };
        let g = crate::stream::cache::ready(crate::stream::grid::open_base(
            &files,
            &index,
            &params(UnsignedPolicy::Warn),
            None::<&MemoryStore>,
        ))
        .unwrap();
        assert!(g.whole_graph);
        assert_eq!(
            g.base.package.base().graph.as_deref(),
            Some(&grid_graph(&pkg))
        );
        assert_eq!(g.base.file, o.base.file);
        let gf = g.fetch(LocalFiles::default());
        let c = &g.base.file.chunks[3];
        let r = crate::stream::cache::ready(
            gf.get(&g.base.file_url, Some(c.offset..c.offset + c.size)),
        )
        .unwrap();
        assert_eq!(ocw_world::manifest::sha256(&r.body), c.sha256);
        assert!(
            crate::stream::cache::ready(crate::stream::grid::open_base(
                &files,
                &index,
                &params(UnsignedPolicy::Refuse),
                None::<&MemoryStore>,
            ))
            .is_err(),
            "unsigned grids need the unsigned switch"
        );
        // Loaded whole (a route file, a neighbour's reload): the package.
        // Its tiles, and its roads as the keyed blocks join them (spec
        // 4.7.5 E1: cut at the 8 km line).
        let w = crate::load_world(spec, &opts(tmp.path())).unwrap();
        assert_eq!(w.package.tiles, pkg.tiles);
        assert_eq!(w.package.graph.as_deref(), Some(&grid_graph(&pkg)));
        assert_eq!(w.identity, o.world.identity);
        let sk = open_skeleton(&format!("{spec}#32N"), &opts(tmp.path())).unwrap();
        assert_eq!(sk.package.graph.as_deref(), Some(&grid_graph(&pkg)));
        assert_eq!(sk.package.tiles.len(), pkg.tiles.len());
        assert!(open_skeleton(&format!("{spec}#33N"), &opts(tmp.path())).is_err());
        // A damaged tile file: its tile is refused.
        let t = &zone.tiles[0];
        let p = root.join(&t.path);
        let mut bytes = std::fs::read(&p).unwrap();
        bytes[(t.record.offset + 9) as usize] ^= 0xff;
        std::fs::write(&p, &bytes).unwrap();
        let mut o = open_package(
            spec,
            &opts(tmp.path()),
            OpenParams {
                far_spacing_m: None,
                ..OpenParams::default()
            },
        )
        .unwrap();
        let svc = o.serve();
        let key = ocw_world::grid::GridTile::parse(&t.name)
            .unwrap()
            .key_in(&zone.frame().unwrap())
            .unwrap();
        let idx = o
            .base
            .file
            .chunks
            .iter()
            .position(|c| c.name == format!("tile {},{}", key.x, key.z))
            .unwrap();
        svc.request(&[(key, idx)]);
        let (_, r) = take_n(&svc, 1).remove(0);
        assert!(r.is_err());
        assert!(crate::load_world(spec, &opts(tmp.path())).is_err());
    }

    /// Spec 4.7.4 Q11: a grid version cut before (its `OCWBLK01` blocks
    /// carry the tiles' details, its index lists no stream parts) still
    /// streams – the details from its blocks as before, the tile chunks
    /// the records alone – and loads whole byte for byte.
    #[test]
    fn an_older_grid_with_details_in_its_blocks_still_streams() {
        use ocw_world::grid::cut::cut_package_with_details;
        use ocw_world::grid::files::{block_entry, write_block};
        let tmp = tempfile::tempdir().unwrap();
        let (root, pkg, mut zone) = write_grid(tmp.path());
        let fat = cut_package_with_details(&pkg).unwrap();
        zone.blocks.clear();
        for p in &fat {
            let bytes = write_block(p).unwrap();
            zone.blocks.push(block_entry(p, &bytes));
            std::fs::write(root.join(p.block.path()), bytes).unwrap();
        }
        for t in &mut zone.tiles {
            t.stream = None;
        }
        let index = ocw_world::grid::files::GridIndex {
            format: ocw_world::grid::files::INDEX_FORMAT,
            version: "before-q11".into(),
            source: pkg.name.clone(),
            zones: vec![zone.clone()],
        };
        std::fs::write(
            root.join(ocw_world::grid::files::INDEX_FILE),
            index.to_json(),
        )
        .unwrap();
        let spec = root.to_str().unwrap();
        let mut o = open_package(spec, &opts(tmp.path()), OpenParams::default()).unwrap();
        assert!(!o.base.package.carries_tile_details());
        assert_eq!(
            o.base.package.base().buildings,
            pkg.buildings,
            "the details from the blocks"
        );
        let t = &zone.tiles[0];
        let key = ocw_world::grid::GridTile::parse(&t.name)
            .unwrap()
            .key_in(&zone.frame().unwrap())
            .unwrap();
        let c = o
            .base
            .file
            .chunks
            .iter()
            .find(|c| c.name == format!("tile {},{}", key.x, key.z))
            .unwrap();
        assert_eq!(c.size, t.record.size, "the record alone");
        let svc = o.serve();
        let mut r = ResidentTiles::new(
            o.base.package.clone(),
            &o.base.file,
            Residency {
                fetch_radius: 1,
                keep_radius: 1,
                budget_bytes: u64::MAX,
            },
        );
        let want = r.update_ahead([1900.0, 1500.0], &[]);
        svc.request(&want);
        for (k, b) in take_n(&svc, want.len()) {
            r.arrive(k, &b.unwrap()).unwrap();
        }
        let got = r.take_package().unwrap();
        for (k, t) in &got.tiles {
            assert_eq!(*t, pkg.tiles[k]);
            assert_eq!(
                got.buildings.as_ref().unwrap()[k],
                pkg.buildings.as_ref().unwrap()[k]
            );
        }
        let w = crate::load_world(spec, &opts(tmp.path())).unwrap();
        assert_eq!(w.package.to_bytes(), pkg.to_bytes());
    }

    /// A damaged tile is refused (its hash), the base is checked too.
    #[test]
    fn damaged_chunks_are_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let (p, mut bytes) = write(tmp.path(), true);
        let (_, m) = published();
        let f = m.package_file().unwrap();
        let tile = f
            .chunks
            .iter()
            .find(|c| c.name.starts_with("tile"))
            .unwrap();
        bytes[tile.offset as usize + 10] ^= 0xff;
        std::fs::write(&p, &bytes).unwrap();
        // The far level reads every tile: the damage is found at the start.
        let e = open_package(
            p.to_str().unwrap(),
            &opts(tmp.path()),
            OpenParams::default(),
        )
        .err()
        .unwrap();
        assert!(e.to_string().contains("SHA-256"), "{e}");
        // Without a far level, the tile is refused when it is asked for.
        let mut o = open_package(
            p.to_str().unwrap(),
            &opts(tmp.path()),
            OpenParams {
                far_spacing_m: None,
                ..OpenParams::default()
            },
        )
        .unwrap();
        let svc = o.serve();
        let key = super::super::plan::tile_key(&tile.name).unwrap();
        let idx = f.chunks.iter().position(|c| c.name == tile.name).unwrap();
        svc.request(&[(key, idx)]);
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            assert!(std::time::Instant::now() < deadline);
            let (tiles, _) = svc.take();
            if let Some((_, r)) = tiles.into_iter().next() {
                assert!(r.is_err());
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}
