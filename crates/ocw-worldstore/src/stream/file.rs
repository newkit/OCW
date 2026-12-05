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
//! No disk cache (that is S-2), no HTTP.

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

use super::cache::MemoryStore;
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

impl<F: RangeFetch> RangeFetch for Arc<F> {
    async fn get(&self, url: &str, range: Option<Range<u64>>) -> Result<HttpResponse, String> {
        (**self).get(url, range).await
    }
}

/// Runs a future of a fetch that never waits (files) to its end.
fn now<F: std::future::Future>(f: F) -> F::Output {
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
        }))
    }

    pub fn has(&self, key: TileKey) -> bool {
        self.spans.contains_key(&key)
    }

    pub fn tile_count(&self) -> usize {
        self.spans.len()
    }

    /// Tile `key`'s part, read through `fetch` (`None`: none there).
    pub fn read(&self, fetch: &FileFetch, key: TileKey) -> Option<Result<OrthoTile, String>> {
        let r = self.spans.get(&key)?.clone();
        Some(fetch.read(r).and_then(|b| {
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
    driver: StreamDriver<Arc<FileFetch>, MemoryStore>,
    pub fetch: Arc<FileFetch>,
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
    })
}

/// Opens `spec` (a path or a cache id) for streaming, verified like
/// [`crate::load_world`] (spec 4.7, 4.7.4 S-1).
pub fn open_package(
    spec: &str,
    opts: &LoadOptions,
    params: OpenParams,
) -> Result<OpenedPackage, LoadError> {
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
    let fetch = Arc::new(FileFetch::new(
        &path,
        &manifest_url,
        SignedManifest::unsigned(&copy).to_json().into_bytes(),
    ));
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
    let mut driver: StreamDriver<Arc<FileFetch>, MemoryStore> = StreamDriver::new(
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
            far_level(&fetch, &base, sp, params.far_batch.max(1))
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
        },
        base,
        far,
        ortho,
        driver,
        fetch,
        open_ms: started.elapsed().as_secs_f64() * 1000.0,
    })
}

/// The coarse far level: every tile read and verified once, its heights
/// kept at the far grid.
fn far_level(
    fetch: &Arc<FileFetch>,
    base: &StreamBase,
    spacing_m: f64,
    batch: usize,
) -> Result<WorldPackage, String> {
    let head = &base.package.head;
    let spacing = f64::from(head.tile_size_m) / f64::from(head.samples.max(2) - 1);
    let (stride, samples) = ocw_world::package::coarse_stride(head.samples, spacing, spacing_m);
    let chunks = tile_chunks(&base.file);
    let indices: Vec<usize> = chunks.values().copied().collect();
    let mut tiles: BTreeMap<TileKey, Tile> = BTreeMap::new();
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
            tiles.insert(t.key, t);
        }
    }
    Ok(base.package.far_package(tiles, samples))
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
    pub fetch: Arc<FileFetch>,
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
