//! The streaming sequence as small async steps (spec §14 Phase 10 B2),
//! independent of how it is run: the browser app loops over
//! [`StreamDriver::step`] in a `spawn_local` task (sleeping when idle),
//! tests call it until it is idle. The app and the driver share a
//! [`StreamShared`]: the progress for the loading screen, the decoded
//! base once it is there, the app's tile requests and the arrived tiles.
//!
//! 1. the cache is opened (its index read);
//! 2. `?world=ID`: `<base>/ID/latest` gives the version;
//! 3. the manifest is fetched and its signature chain checked
//!    ([`super::accept_manifest`]);
//!    A package signed by a user key nobody here trusts (spec §4.7 *User
//!    keys*) waits here: [`StreamShared::consent`] holds the trust
//!    dialog's request until the app answers (trusted keys go on,
//!    declined fails);
//! 4. the base (header and sections) is loaded, verified and decoded;
//! 5. then the tiles the app asks for, batch by batch;
//! 6. when no tile is asked for, the **prefetch** (spec 4.7.4 *Prefetch*,
//!    S-2): the chunks the app listed in [`StreamShared::prefetch`] (the
//!    route's corridor to its end, the junctions' exits) are fetched into
//!    the chunk cache only – verified and stored, not decoded – so a
//!    network drop later finds them on the device.
//!
//! **Offline** ([`RangeFetch::online`] false, spec 4.7.4 *When the network
//! drops mid-ride*): the tiles asked for come from the cache only (a
//! missing one is answered with an error starting with [`OFFLINE`], which
//! the apps ask for again when the network is back), nothing is
//! prefetched, and [`StreamShared::cached`] lists the tile chunks on the
//! device – the cached area the ride stays in.

use std::sync::{Arc, Mutex};

use ocw_world::TileKey;
use ocw_world::manifest::{
    FileEntry, Manifest, RootKey, SignedManifest, TrustStatus, TrustStore, UnsignedPolicy,
};
use ocw_world::package::StreamedPackage;

use super::cache::{ChunkCache, ChunkStore};
use super::load::{LoadStats, RangeFetch, StreamError, load_chunks, load_chunks_logged};
use super::plan::{RangeParams, base_batches, base_chunks};
use super::progress::{LoadProgress, Stage, Storage};
use super::{MAX_MANIFEST_BYTES, WorldRef, accept_manifest, sibling_url};

/// Chooses, from the package's road graph and routes, the tiles whose
/// per-tile parts the decoded base keeps (`None`: all); a phone keeps its
/// course only (spec 14 Phase 10 B7, the iPhone's memory, v5.42;
/// `StreamedPackage::from_chunks_kept`).
#[derive(Clone)]
pub struct KeepTiles(pub Arc<KeepFn>);

/// [`KeepTiles`]' function.
pub type KeepFn =
    dyn Fn(&ocw_world::WorldPackage) -> Option<std::collections::BTreeSet<TileKey>> + Send + Sync;

/// The base chunks [`StreamConfig::slice_bytes`] may fetch in slices: the
/// sections `ocw_world::package::BaseDecoder` reads as they come.
pub const SLICED_SECTIONS: &[&str] = &[
    "section LUSE",
    "section SEAS",
    "section WATR",
    "section WDET",
];

/// The base is fetched and decoded in batches of about this many bytes
/// (a section larger than this comes alone).
pub const BASE_BATCH_BYTES: u64 = 8 << 20;

/// Errors of tiles that could not be fetched because the source is
/// offline start with this (not a damaged tile: asked for again later).
pub const OFFLINE: &str = "offline: ";

/// Whether a tile's error is [`OFFLINE`] (try again when online).
pub fn is_offline_error(e: &str) -> bool {
    e.starts_with(OFFLINE)
}

/// Chunks prefetched per step (one merged range request at most).
pub const PREFETCH_BATCH: usize = 8;

/// Where the driver tells the stages of a world's load (the browser's
/// page log, spec 14 Phase 10, 10G *Bisecting a phone's crash*: the phone
/// that closed the page while the base was decoded). The app adds the
/// memory to each line.
#[derive(Clone)]
pub struct StageLog(pub Arc<dyn Fn(&str) + Send + Sync>);

impl std::fmt::Debug for StageLog {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("StageLog(..)")
    }
}

impl std::fmt::Debug for KeepTiles {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("KeepTiles(..)")
    }
}

/// What to stream and how.
#[derive(Debug, Clone)]
pub struct StreamConfig {
    /// What the page asked for (`?world=`), for the loading screen.
    pub world: String,
    pub source: WorldRef,
    pub trust: TrustStore,
    pub policy: UnsignedPolicy,
    pub now_unix_s: i64,
    pub ranges: RangeParams,
    /// The chunk cache's size budget (bytes).
    pub cache_budget: u64,
    /// Most tiles in one batch of requests.
    pub batch_tiles: usize,
    /// The tiles the base keeps its per-tile parts for (`None`: all).
    pub keep: Option<KeepTiles>,
    /// Base sections this client neither fetches nor decodes (the
    /// browser: the road traffic's `TRFC`, spec 14 Phase 18 Q9 (b) – it
    /// shows no road traffic; 10G, the iPhone's memory).
    pub skip_sections: Vec<[u8; 4]>,
    /// Told of each stage of the base's load (`None`: silent).
    pub log: Option<StageLog>,
    /// A base chunk of a section the decoder reads as it comes
    /// ([`SLICED_SECTIONS`]: the land use) larger than this is fetched in
    /// range requests of this size, hashed as it comes and each slice
    /// decoded and dropped at once – never held whole – and not cached
    /// (`None`: whole chunks; spec 14 Phase 10, 10G: Tenerife's land use is
    /// one 75 MB chunk, and a phone that held it closed the page). The
    /// browser's phone memory modes.
    pub slice_bytes: Option<u64>,
}

impl StreamConfig {
    /// The base chunks this client loads: [`base_chunks`] without
    /// [`StreamConfig::skip_sections`].
    pub fn base_wanted(&self, file: &FileEntry) -> Vec<usize> {
        base_chunks(file)
            .into_iter()
            .filter(|&i| !self.skips_chunk(&file.chunks[i].name))
            .collect()
    }

    fn skips_chunk(&self, name: &str) -> bool {
        name.strip_prefix("section ").is_some_and(|tag| {
            let tag = tag.split('#').next().unwrap_or(tag);
            self.skip_sections
                .iter()
                .any(|t| t.as_slice() == tag.as_bytes())
        })
    }

    fn say(&self, line: &str) {
        if let Some(l) = &self.log {
            (l.0)(line);
        }
    }
}

/// The decoded base of the package, handed to the app once.
#[derive(Debug, Clone)]
pub struct StreamBase {
    pub package: StreamedPackage,
    pub manifest: Manifest,
    pub trust: TrustStatus,
    /// The package file's entry (its chunks).
    pub file: FileEntry,
    pub file_url: String,
}

/// Between the app and the driver.
#[derive(Debug, Default)]
pub struct StreamShared {
    pub progress: LoadProgress,
    /// The base, until the app takes it.
    pub base: Option<StreamBase>,
    /// Tiles the app wants: key and chunk index.
    pub requests: Vec<(TileKey, usize)>,
    /// Fetched and verified tile chunks, or why not.
    pub arrived: Vec<(TileKey, Result<Vec<u8>, String>)>,
    /// What the tiles transferred while riding.
    pub tile_stats: LoadStats,
    /// The browser's storage quota and persistence (set by the app).
    pub quota: Option<u64>,
    pub persisted: Option<bool>,
    /// The trust dialog's question and its answer (spec §4.7 *User keys*).
    pub consent: Consent,
    /// Chunk indices to fetch into the cache only, in order (spec 4.7.4
    /// *Prefetch*); the app replaces the list as the rider moves, the
    /// driver takes from its front while no tile is asked for.
    pub prefetch: Vec<usize>,
    /// What the prefetch transferred.
    pub prefetch_stats: LoadStats,
    /// The source does not answer (spec 4.7.4: the network dropped).
    pub offline: bool,
    /// While offline: the indices of the tile chunks on the device (the
    /// cached area); `None` while online.
    pub cached: Option<std::sync::Arc<std::collections::BTreeSet<usize>>>,
    /// Bytes the pinned (downloaded) regions hold, beside the cache's
    /// limit ([`Storage`]).
    pub pinned_bytes: u64,
    /// A grid world: the version, root and blocks the ride pinned (spec
    /// 4.7.4 S-3c), set with the base.
    pub grid: Option<crate::stream::grid::GridWorldId>,
    /// A lean grid ride (spec 4.7.4 *The browser's lean grid ride*): the
    /// zone and the part of its graph the base holds, set with the base
    /// (the app takes them) …
    /// (`true`: a route ride's blocks, [`crate::stream::grid::route_open`].)
    pub lean: Option<(
        crate::stream::grid::LeanZone,
        ocw_world::grid::part::GraphPart,
        bool,
    )>,
    /// … the zone, for the task that fetches the next blocks …
    pub lean_zone: Option<std::sync::Arc<crate::stream::grid::LeanZone>>,
    /// … the graph blocks the app asks for next (places in the zone's
    /// list) …
    pub block_requests: Vec<usize>,
    /// … and those fetched and checked, or why not.
    pub blocks_arrived: Vec<(usize, Result<Vec<u8>, String>)>,
    /// The ride ended for another in the same page: the tasks end.
    pub ended: bool,
}

/// A user-signed package waiting for the user (spec §4.7 *User keys*).
#[derive(Debug, Default, Clone, PartialEq)]
pub enum Consent {
    #[default]
    None,
    /// The driver waits: ask the user this.
    Asking(Box<crate::userkeys::TrustRequest>),
    /// The user agreed: these keys are trusted now (the driver goes on).
    Granted(Vec<RootKey>),
    /// The user declined: the driver stops.
    Declined,
}

enum State {
    Start,
    Resolve,
    Manifest(String),
    /// Waiting for the user to trust the manifest's key.
    AwaitTrust(String),
    Base,
    Tiles,
    Failed,
}

/// Runs the sequence over `F` and an optional chunk store `S`.
pub struct StreamDriver<F, S> {
    fetch: F,
    store: Option<S>,
    cache: Option<ChunkCache<S>>,
    config: StreamConfig,
    state: State,
    manifest: Option<(Manifest, TrustStatus, FileEntry, String)>,
    clock: Box<dyn Fn() -> f64 + Send + Sync>,
    started_ms: f64,
    pinned: Option<Arc<dyn super::cache::PinnedChunks>>,
    /// The source's state at the last step (offline transitions).
    was_online: bool,
    /// The base is known already (a grid's joined blocks, spec 4.7.4
    /// S-3a): the driver only serves tiles.
    known_base: bool,
    /// The next requests are fetched one by one: one of them failed its
    /// whole batch (a missing or damaged file, a server error).
    singly: usize,
}

impl<F: RangeFetch, S: ChunkStore> StreamDriver<F, S> {
    /// The same driver whose cache also reads `pinned` chunks (the
    /// downloaded regions, never evicted; spec 4.7.4).
    pub fn with_pinned(mut self, pinned: Option<Arc<dyn super::cache::PinnedChunks>>) -> Self {
        self.pinned = pinned;
        self
    }

    /// `clock` gives milliseconds (the browser's `performance.now()`).
    pub fn new(
        fetch: F,
        store: Option<S>,
        config: StreamConfig,
        clock: Box<dyn Fn() -> f64 + Send + Sync>,
    ) -> Self {
        let started_ms = clock();
        Self {
            fetch,
            store,
            cache: None,
            config,
            state: State::Start,
            manifest: None,
            clock,
            started_ms,
            pinned: None,
            was_online: true,
            known_base: false,
            singly: 0,
        }
    }

    /// The same driver for a base that is known already (a grid's joined
    /// blocks, spec 4.7.4 S-3a): no manifest or base is fetched, only the
    /// tiles of `file` – each checked against its SHA-256 in it.
    pub fn with_known_base(
        mut self,
        manifest: Manifest,
        trust: TrustStatus,
        file: FileEntry,
        file_url: String,
    ) -> Self {
        self.manifest = Some((manifest, trust, file, file_url));
        self.known_base = true;
        self
    }

    pub fn cache(&self) -> Option<&ChunkCache<S>> {
        self.cache.as_ref()
    }

    pub fn failed(&self) -> bool {
        matches!(self.state, State::Failed)
    }

    fn elapsed(&self) -> f64 {
        (self.clock)() - self.started_ms
    }

    fn storage(&self, shared: &StreamShared) -> Storage {
        match &self.cache {
            Some(c) => Storage {
                used: c.used(),
                budget: c.budget(),
                quota: shared.quota,
                persisted: shared.persisted,
                unavailable: false,
            },
            None => Storage {
                unavailable: true,
                ..Storage::default()
            },
        }
    }

    fn fail(&mut self, shared: &Mutex<StreamShared>, e: impl std::fmt::Display) {
        let mut s = shared.lock().expect("not poisoned");
        s.progress.stage = Stage::Failed;
        s.progress.error = Some(e.to_string());
        self.state = State::Failed;
    }

    /// One step. Returns whether there was work (false: idle or failed;
    /// call again later, e.g. when the app asked for tiles).
    pub async fn step(&mut self, shared: &Mutex<StreamShared>) -> bool {
        match std::mem::replace(&mut self.state, State::Failed) {
            State::Start => {
                if let Some(store) = self.store.take() {
                    self.cache = Some(
                        ChunkCache::open(store, self.config.cache_budget)
                            .await
                            .with_pinned(self.pinned.clone()),
                    );
                }
                {
                    let mut s = shared.lock().expect("not poisoned");
                    if s.progress.world.is_empty() {
                        s.progress.world = self.config.world.clone();
                    }
                    let st = self.storage(&s);
                    s.progress.storage = Some(st);
                }
                self.state = if self.known_base {
                    State::Tiles
                } else {
                    State::Resolve
                };
                true
            }
            State::Resolve => {
                match self.config.source.clone() {
                    WorldRef::Manifest(url) => self.state = State::Manifest(url),
                    WorldRef::Latest { latest_url, .. } => {
                        match self.fetch.get(&latest_url, None).await {
                            Ok(r) if r.status == 200 => {
                                let text = String::from_utf8_lossy(&r.body);
                                match WorldRef::manifest_url_from_latest(&latest_url, &text) {
                                    Ok(url) => self.state = State::Manifest(url),
                                    Err(e) => self.fail(shared, e),
                                }
                            }
                            Ok(r) => self.fail(
                                shared,
                                StreamError::Status(
                                    format!("{latest_url} (no such world?)"),
                                    r.status,
                                ),
                            ),
                            Err(e) => self.fail(shared, StreamError::Transport(e)),
                        }
                    }
                }
                true
            }
            State::Manifest(url) => {
                match self.manifest_step(&url, shared).await {
                    Ok(true) => self.state = State::Base,
                    Ok(false) => self.state = State::AwaitTrust(url),
                    Err(e) => self.fail(shared, e),
                }
                true
            }
            State::AwaitTrust(url) => {
                let answer = std::mem::take(&mut shared.lock().expect("not poisoned").consent);
                match answer {
                    Consent::Granted(keys) => {
                        let trust = std::mem::take(&mut self.config.trust);
                        self.config.trust = crate::userkeys::with_user_keys(trust, &keys);
                        self.state = State::Manifest(url);
                        true
                    }
                    Consent::Declined => {
                        self.fail(
                            shared,
                            "not loaded: you did not trust the key that signed this world",
                        );
                        true
                    }
                    waiting => {
                        shared.lock().expect("not poisoned").consent = waiting;
                        self.state = State::AwaitTrust(url);
                        false
                    }
                }
            }
            State::Base => {
                match self.base_step(shared).await {
                    Ok(()) => self.state = State::Tiles,
                    Err(e) => self.fail(shared, e),
                }
                true
            }
            State::Tiles => {
                self.state = State::Tiles;
                self.watch_online(shared);
                if self.tiles_step(shared).await {
                    return true;
                }
                self.prefetch_step(shared).await
            }
            State::Failed => false,
        }
    }

    /// `Ok(false)`: waiting for the user to trust the key.
    async fn manifest_step(
        &mut self,
        url: &str,
        shared: &Mutex<StreamShared>,
    ) -> Result<bool, StreamError> {
        let r = self
            .fetch
            .get(url, None)
            .await
            .map_err(StreamError::Transport)?;
        if r.status != 200 {
            return Err(StreamError::Status(url.into(), r.status));
        }
        if r.body.len() as u64 > MAX_MANIFEST_BYTES {
            return Err(StreamError::Decode(format!("{url}: manifest too large")));
        }
        let text = String::from_utf8(r.body)
            .map_err(|_| StreamError::Decode(format!("{url}: the manifest is not UTF-8")))?;
        let c = &self.config;
        let (signed, trust) = match accept_manifest(&text, &c.trust, c.policy, c.now_unix_s) {
            Err(e) if e.needs_consent() => {
                let request = SignedManifest::parse(&text)
                    .ok()
                    .as_ref()
                    .and_then(crate::userkeys::TrustRequest::of)
                    .ok_or(StreamError::Verify(e))?;
                let mut s = shared.lock().expect("not poisoned");
                s.progress.package = Some(format!(
                    "{} ({}@{})",
                    request.world, request.id, request.version
                ));
                s.progress.trust = Some(format!(
                    "UNOFFICIAL: {}; waiting for you to check its key",
                    request.claimed()
                ));
                s.consent = Consent::Asking(Box::new(request));
                return Ok(false);
            }
            r => r?,
        };
        let m = signed.manifest;
        let file = m
            .package_file()
            .filter(|f| !f.chunks.is_empty())
            .cloned()
            .ok_or_else(|| {
                StreamError::Decode(format!(
                    "{url}: the manifest lists no world package chunks (rebuild it with `world-builder sign`)"
                ))
            })?;
        let base_total = self
            .config
            .base_wanted(&file)
            .iter()
            .map(|&i| file.chunks[i].size)
            .sum();
        let elapsed = self.elapsed();
        {
            let mut s = shared.lock().expect("not poisoned");
            let p = &mut s.progress;
            p.package = Some(format!("{} ({}@{})", m.name, m.id, m.version));
            p.trust = Some(trust.to_string());
            p.manifest_bytes = text.len() as u64;
            p.manifest_ms = Some(elapsed);
            p.base_total = base_total;
            p.package_bytes = file.size;
            p.stage = Stage::Base;
            p.stats.requests += 1;
        }
        let file_url = sibling_url(url, &file.path);
        self.manifest = Some((m, trust, file, file_url));
        Ok(true)
    }

    async fn base_step(&mut self, shared: &Mutex<StreamShared>) -> Result<(), StreamError> {
        let (m, trust, file, file_url) = self.manifest.clone().expect("after the manifest");
        let wanted = self.config.base_wanted(&file);
        let all = base_chunks(&file);
        let left_out: u64 = all
            .iter()
            .filter(|i| !wanted.contains(i))
            .map(|&i| file.chunks[i].size)
            .sum();
        let size: u64 = wanted.iter().map(|&i| file.chunks[i].size).sum();
        self.config.say(&format!(
            "base: {} chunks, {:.1} MB to load{}",
            wanted.len(),
            size as f64 / 1e6,
            if left_out > 0 {
                format!(
                    " ({:.2} MB of sections not needed here left out)",
                    left_out as f64 / 1e6
                )
            } else {
                String::new()
            }
        ));
        // Fetched a few MB at a time and each batch decoded at once, its
        // bytes dropped as soon as their sections are read (spec 14 Phase
        // 10 B7, 10G: before, all of Tenerife's 146 MB of chunks were held
        // while the sections were decoded – the wasm memory keeps its
        // peak; the iPhone that closed the page while a base was decoded,
        // 2026-11-27). The header chunk comes first (lowest offset).
        let config = &self.config;
        let mut say = |line: String| config.say(&format!("base: {line}"));
        let mut decode = ocw_world::package::BaseDecode {
            skip: config.skip_sections.clone(),
            log: Some(&mut say),
        };
        let keep = config.keep.clone();
        let mut chooser: Option<ocw_world::package::KeepChooser<'_>> =
            keep.map(|k| -> ocw_world::package::KeepChooser<'_> { Box::new(move |p| (k.0)(p)) });
        let mut decoder: Option<ocw_world::package::BaseDecoder<'_, '_>> = None;
        let mut decode = Some(&mut decode);
        let mut stats = LoadStats::default();
        let mut loaded = 0u64;
        // A chunk to fetch in slices comes alone (between the batches).
        let sliced = |i: usize| {
            config.slice_bytes.is_some_and(|s| {
                file.chunks[i].size > s && SLICED_SECTIONS.contains(&file.chunks[i].name.as_str())
            })
        };
        let batches: Vec<Vec<usize>> = base_batches(&file, &wanted, BASE_BATCH_BYTES)
            .into_iter()
            .flat_map(|b| {
                let mut out: Vec<Vec<usize>> = vec![Vec::new()];
                for i in b {
                    if sliced(i) {
                        out.push(vec![i]);
                        out.push(Vec::new());
                    } else {
                        out.last_mut().expect("one").push(i);
                    }
                }
                out.into_iter().filter(|b| !b.is_empty())
            })
            .collect();
        for batch in batches {
            if let (Some(slice), [i]) = (config.slice_bytes, batch.as_slice())
                && sliced(*i)
                && let Some(d) = decoder.as_mut()
            {
                let c = &file.chunks[*i];
                let st = super::load::stream_chunk(
                    &self.fetch,
                    &m,
                    &file,
                    &file_url,
                    *i,
                    slice,
                    &mut |part| {
                        shared.lock().expect("not poisoned").progress.base_done +=
                            part.len() as u64;
                        d.push(part.to_vec())
                    },
                )
                .await?;
                stats.add(&st);
                loaded += c.size;
                config.say(&format!(
                    "base: {} ({:.1} MB) fetched in slices of {:.1} MB, verified and decoded as it came (not cached)",
                    c.name,
                    c.size as f64 / 1e6,
                    slice as f64 / 1e6
                ));
                config.say(&format!(
                    "base: {:.1} of {:.1} MB loaded and decoded",
                    loaded as f64 / 1e6,
                    size as f64 / 1e6
                ));
                continue;
            }
            let (chunks, st) = load_chunks_logged(
                &self.fetch,
                self.cache.as_ref(),
                &m,
                &file,
                &file_url,
                &batch,
                config.ranges,
                &mut |bytes, _| {
                    shared.lock().expect("not poisoned").progress.base_done += bytes;
                },
                &mut |line| config.say(&format!("base: {line}")),
            )
            .await?;
            stats.add(&st);
            for c in chunks {
                loaded += c.bytes.len() as u64;
                if file.chunks[c.index].name == "header" {
                    let d = decode.take().expect("one header chunk");
                    decoder = Some(
                        ocw_world::package::BaseDecoder::new(&c.bytes, chooser.take(), d)
                            .map_err(StreamError::Decode)?,
                    );
                    continue;
                }
                let d = decoder
                    .as_mut()
                    .ok_or_else(|| StreamError::Decode("the package has no header chunk".into()))?;
                d.push(c.bytes).map_err(StreamError::Decode)?;
            }
            config.say(&format!(
                "base: {:.1} of {:.1} MB loaded and decoded",
                loaded as f64 / 1e6,
                size as f64 / 1e6
            ));
        }
        let package = decoder
            .ok_or_else(|| StreamError::Decode("the package has no header chunk".into()))?
            .finish()
            .map_err(StreamError::Decode)?;
        self.config.say("base decoded");
        let elapsed = self.elapsed();
        let mut s = shared.lock().expect("not poisoned");
        let st = self.storage(&s);
        let p = &mut s.progress;
        p.stats.add(&stats);
        p.base_ms = Some(elapsed);
        p.stage = Stage::FirstTiles;
        p.storage = Some(st);
        s.base = Some(StreamBase {
            package,
            manifest: m,
            trust,
            file,
            file_url,
        });
        Ok(())
    }

    /// Notes the source going offline or coming back (spec 4.7.4): while
    /// offline, [`StreamShared::cached`] lists the tile chunks here.
    fn watch_online(&mut self, shared: &Mutex<StreamShared>) {
        let online = self.fetch.reachable();
        let pinned = self.cache.as_ref().map_or(0, ChunkCache::pinned_bytes);
        if online == self.was_online {
            let mut s = shared.lock().expect("not poisoned");
            s.offline = !online;
            s.pinned_bytes = pinned;
            return;
        }
        self.was_online = online;
        let cached = (!online).then(|| Arc::new(self.cached_tiles()));
        let mut s = shared.lock().expect("not poisoned");
        s.offline = !online;
        s.pinned_bytes = pinned;
        s.cached = cached;
    }

    /// The indices of the tile chunks on the device (cache or pinned).
    pub fn cached_tiles(&self) -> std::collections::BTreeSet<usize> {
        let (Some((_, _, file, _)), Some(cache)) = (&self.manifest, &self.cache) else {
            return Default::default();
        };
        super::plan::tile_chunks(file)
            .into_values()
            .filter(|&i| cache.contains(&file.chunks[i]))
            .collect()
    }

    /// Fetches the front of [`StreamShared::prefetch`] into the cache.
    async fn prefetch_step(&mut self, shared: &Mutex<StreamShared>) -> bool {
        if !self.fetch.online() {
            return false;
        }
        let (Some((m, _, file, file_url)), Some(cache)) = (&self.manifest, &self.cache) else {
            shared.lock().expect("not poisoned").prefetch.clear();
            return false;
        };
        let batch: Vec<usize> = {
            let mut s = shared.lock().expect("not poisoned");
            let mut out = Vec::new();
            while out.len() < PREFETCH_BATCH && !s.prefetch.is_empty() {
                let i = s.prefetch.remove(0);
                if file.chunks.get(i).is_some_and(|c| !cache.contains(c)) {
                    out.push(i);
                }
            }
            out
        };
        if batch.is_empty() {
            return false;
        }
        let r = load_chunks(
            &self.fetch,
            Some(cache),
            m,
            file,
            file_url,
            &batch,
            self.config.ranges,
            &mut |_, _| {},
        )
        .await;
        let mut s = shared.lock().expect("not poisoned");
        match r {
            Ok((_, stats)) => s.prefetch_stats.add(&stats),
            // Not fetched because the network went: the batch waits at
            // the front (a damaged chunk is not asked for again).
            Err(_) if !self.fetch.online() => {
                for i in batch.into_iter().rev() {
                    s.prefetch.insert(0, i);
                }
            }
            Err(_) => {}
        }
        true
    }

    async fn tiles_step(&mut self, shared: &Mutex<StreamShared>) -> bool {
        let batch: Vec<(TileKey, usize)> = {
            let mut s = shared.lock().expect("not poisoned");
            let most = match self.singly {
                0 => self.config.batch_tiles.max(1),
                _ => 1,
            };
            self.singly = self.singly.saturating_sub(1);
            let n = s.requests.len().min(most);
            s.requests.drain(..n).collect()
        };
        if batch.is_empty() {
            return false;
        }
        let (m, _, file, file_url) = self.manifest.clone().expect("after the manifest");
        let wanted: Vec<usize> = batch.iter().map(|&(_, i)| i).collect();
        // Offline: what the cache has, the rest asked for again later.
        if !self.fetch.online() {
            let mut got = Vec::new();
            for &(key, i) in &batch {
                let hit = match &self.cache {
                    Some(c) => c.get(&file.chunks[i]).await,
                    None => None,
                };
                got.push((
                    key,
                    hit.ok_or_else(|| format!("{OFFLINE}tile {},{} is not cached", key.x, key.z)),
                ));
            }
            let mut s = shared.lock().expect("not poisoned");
            s.arrived.extend(got);
            return true;
        }
        let result = load_chunks(
            &self.fetch,
            self.cache.as_ref(),
            &m,
            &file,
            &file_url,
            &wanted,
            self.config.ranges,
            &mut |_, _| {},
        )
        .await;
        let elapsed = self.elapsed();
        let mut s = shared.lock().expect("not poisoned");
        match result {
            Ok((chunks, stats)) => {
                let first = s.progress.stage == Stage::FirstTiles;
                if first {
                    s.progress.stats.add(&stats);
                }
                s.tile_stats.add(&stats);
                for (key, i) in batch {
                    match chunks.iter().find(|c| c.index == i) {
                        Some(c) => {
                            if first {
                                s.progress.tiles_done += 1;
                            }
                            s.arrived.push((key, Ok(c.bytes.clone())));
                        }
                        None => s.arrived.push((key, Err("not loaded".into()))),
                    }
                }
                let p = &mut s.progress;
                if first && p.tiles_wanted > 0 && p.tiles_done >= p.tiles_wanted {
                    p.first_tiles_ms = Some(elapsed);
                    p.stage = Stage::Riding;
                }
            }
            Err(e) => {
                // The network failed (not a damaged tile): asked for again.
                let msg = match &e {
                    StreamError::Transport(_) => format!("{OFFLINE}{e}"),
                    StreamError::Status(_, code) if *code >= 500 => format!("{OFFLINE}{e}"),
                    _ => e.to_string(),
                };
                // One bad file is one missing tile, not a batch of them
                // (an answer of the server; not a network that is away).
                if batch.len() > 1 && !matches!(e, StreamError::Transport(_)) {
                    self.singly = batch.len();
                    s.requests.splice(0..0, batch);
                    return true;
                }
                for (key, _) in batch {
                    s.arrived.push((key, Err(msg.clone())));
                }
                if s.progress.stage == Stage::FirstTiles && !is_offline_error(&msg) {
                    s.progress.stage = Stage::Failed;
                    s.progress.error = Some(msg);
                }
            }
        }
        let st = self.storage(&s);
        s.progress.storage = Some(st);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stream::cache::{MemoryStore, ready};
    use crate::stream::load::MemoryFetch;
    use crate::stream::load::tests::published;
    use crate::stream::plan::tile_chunks;
    use ocw_world::manifest::SignedManifest;

    const BASE: &str = "https://w.example/worlds/";

    fn config(policy: UnsignedPolicy) -> StreamConfig {
        StreamConfig {
            world: "test/mini".into(),
            source: WorldRef::parse("test/mini", BASE).unwrap(),
            trust: TrustStore::default(),
            policy,
            now_unix_s: 1000,
            // No gaps: the base is the header and the sections alone.
            ranges: RangeParams {
                max_gap: 0,
                max_len: 1 << 20,
            },
            cache_budget: 1 << 20,
            batch_tiles: 4,
            keep: None,
            skip_sections: Vec::new(),
            log: None,
            slice_bytes: None,
        }
    }

    fn server() -> (MemoryFetch, Vec<u8>) {
        let (bytes, m) = published();
        let dir = format!("{BASE}test/mini/3/");
        let fetch = MemoryFetch::with([
            (format!("{BASE}test/mini/latest"), b"3\n".to_vec()),
            (
                format!("{dir}manifest.json"),
                SignedManifest::unsigned(&m).to_json().into_bytes(),
            ),
            (format!("{dir}mini.ocwpkg"), bytes.clone()),
        ]);
        (fetch, bytes)
    }

    /// Runs steps until the driver is idle; returns the steps taken.
    fn run<F: RangeFetch, S: ChunkStore>(
        d: &mut StreamDriver<F, S>,
        shared: &Mutex<StreamShared>,
    ) -> u32 {
        let mut n = 0;
        while ready(d.step(shared)) {
            n += 1;
            assert!(n < 100);
        }
        n
    }

    fn clock() -> Box<dyn Fn() -> f64 + Send + Sync> {
        let t = std::sync::atomic::AtomicU64::new(0);
        Box::new(move || (t.fetch_add(10, std::sync::atomic::Ordering::Relaxed) + 10) as f64)
    }

    #[test]
    fn a_world_streams_from_its_id_to_the_first_tiles() {
        let (fetch, _) = server();
        let store = MemoryStore::default();
        let shared = Mutex::new(StreamShared::default());
        let mut d = StreamDriver::new(&fetch, Some(&store), config(UnsignedPolicy::Warn), clock());
        run(&mut d, &shared);
        let base = shared
            .lock()
            .unwrap()
            .base
            .take()
            .expect("the base is there");
        assert_eq!(base.manifest.id, "test/mini");
        assert!(!base.trust.is_trusted());
        assert!(base.package.base().tiles.is_empty());
        {
            let s = shared.lock().unwrap();
            assert_eq!(s.progress.stage, Stage::FirstTiles);
            assert_eq!(s.progress.package.as_deref(), Some("Mini (test/mini@3)"));
            assert!(s.progress.trust.as_deref().unwrap().contains("NOT TRUSTED"));
            assert_eq!(s.progress.base_done, s.progress.base_total);
            assert!(s.progress.manifest_ms.is_some() && s.progress.base_ms.is_some());
        }
        // The app asks for the first tiles.
        let tiles = tile_chunks(&base.file);
        {
            let mut s = shared.lock().unwrap();
            s.requests = tiles.iter().take(6).map(|(k, i)| (*k, *i)).collect();
            s.progress.tiles_wanted = 6;
        }
        let steps = run(&mut d, &shared);
        assert_eq!(steps, 2, "two batches of at most 4");
        let s = shared.lock().unwrap();
        assert_eq!(s.arrived.len(), 6);
        assert!(s.arrived.iter().all(|(_, r)| r.is_ok()));
        assert_eq!(s.progress.stage, Stage::Riding);
        assert_eq!(s.progress.tiles_done, 6);
        assert!(s.progress.first_tiles_ms.unwrap() > s.progress.base_ms.unwrap());
        let st = s.progress.storage.unwrap();
        assert!(st.used > 0 && !st.unavailable);
        assert!(
            s.progress
                .lines()
                .iter()
                .any(|l| l.starts_with("storage: "))
        );
    }

    /// The browser's base without the road traffic (spec 14 Phase 10,
    /// 10G; Phase 18 Q9 (b)): a section of `skip_sections` is neither
    /// fetched nor decoded, the loading screen counts only what is
    /// loaded, and the stage log hears of each step in order.
    #[test]
    fn a_skipped_section_is_not_fetched_and_the_stages_are_logged() {
        let pkg = ocw_world::WorldPackage {
            traffic: Some(Arc::new(ocw_world::traffic::TrafficData::default())),
            ..crate::stream::load::tests::package()
        };
        let bytes = pkg.to_bytes();
        let mut m = Manifest::new("test/mini", "Mini", 3, 0, "test", vec![]).unwrap();
        m.add_file("mini.ocwpkg", &bytes).unwrap();
        let dir = format!("{BASE}test/mini/3/");
        let fetch = MemoryFetch::with([
            (format!("{BASE}test/mini/latest"), b"3\n".to_vec()),
            (
                format!("{dir}manifest.json"),
                SignedManifest::unsigned(&m).to_json().into_bytes(),
            ),
            (format!("{dir}mini.ocwpkg"), bytes.clone()),
        ]);
        let file = m.package_file().unwrap().clone();
        let trfc = file
            .chunks
            .iter()
            .find(|c| c.name == "section TRFC")
            .expect("the package has its traffic section")
            .clone();
        let lines = Arc::new(Mutex::new(Vec::<String>::new()));
        let sink = lines.clone();
        let mut config = config(UnsignedPolicy::Warn);
        config.skip_sections = vec![*ocw_world::traffic::TRAFFIC_TAG];
        config.log = Some(StageLog(Arc::new(move |l| {
            sink.lock().unwrap().push(l.to_string())
        })));
        let store = MemoryStore::default();
        let shared = Mutex::new(StreamShared::default());
        let mut d = StreamDriver::new(&fetch, Some(&store), config, clock());
        run(&mut d, &shared);
        let s = shared.lock().unwrap();
        let base = s.base.as_ref().expect("the base is there");
        assert!(base.package.base().traffic.is_none());
        assert_eq!(
            base.package.base().time_zone.as_deref(),
            Some("Europe/Vaduz")
        );
        // No request touched the traffic section's bytes.
        let pkg_url = format!("{dir}mini.ocwpkg");
        for (url, range) in fetch.requests() {
            if url == pkg_url {
                let r = range.expect("ranges");
                assert!(
                    r.end <= trfc.offset || r.start >= trfc.offset + trfc.size,
                    "{r:?} overlaps TRFC at {}",
                    trfc.offset
                );
            }
        }
        assert_eq!(s.progress.base_done, s.progress.base_total);
        let all: u64 = base_chunks(&file)
            .iter()
            .map(|&i| file.chunks[i].size)
            .sum();
        assert_eq!(s.progress.base_total, all - trfc.size);
        let lines = lines.lock().unwrap().clone();
        let at = |p: &str| {
            lines
                .iter()
                .position(|l| l.starts_with(p))
                .unwrap_or_else(|| panic!("no {p:?} in {lines:?}"))
        };
        assert!(
            lines[0].contains("MB of sections not needed here left out"),
            "{lines:?}"
        );
        let verified = lines
            .iter()
            .position(|l| l.contains("chunks verified"))
            .unwrap();
        let cached = lines
            .iter()
            .position(|l| l.contains("written to the cache"))
            .unwrap();
        let section = at("base: section TZID");
        let decoded = at("base decoded");
        assert!(
            verified < cached && cached < section && section < decoded,
            "{lines:?}"
        );
        assert!(!lines.iter().any(|l| l.contains("TRFC")), "{lines:?}");
    }

    /// A phone's big land-use chunk (10G: Tenerife's is 75 MB) comes in
    /// range requests of `slice_bytes`, is verified over its slices and
    /// indexed as it comes – the same land use as a whole chunk – and is
    /// not cached; a damaged byte fails the load.
    #[test]
    fn a_big_land_use_chunk_comes_in_slices() {
        use ocw_world::landuse::{LandClass, LandUse, LandUseTile};
        let base = crate::stream::load::tests::package();
        let classes = [LandClass::Forest, LandClass::Meadow, LandClass::Water];
        let landuse = LandUse {
            cells: 4,
            tiles: base
                .tiles
                .keys()
                .enumerate()
                .map(|(i, &k)| {
                    let t = LandUseTile {
                        classes: (0..16).map(|j| classes[(i + j) % 3]).collect(),
                        water: if i == 5 {
                            vec![(1, 0.0)]
                        } else {
                            vec![(2, 4.5)]
                        },
                    };
                    (k, t)
                })
                .collect(),
        };
        let pkg = ocw_world::WorldPackage {
            landuse: Some(landuse.clone()),
            ..base
        };
        let bytes = pkg.to_bytes();
        let mut m = Manifest::new("test/mini", "Mini", 3, 0, "test", vec![]).unwrap();
        m.add_file("mini.ocwpkg", &bytes).unwrap();
        let dir = format!("{BASE}test/mini/3/");
        let serve = |bytes: Vec<u8>| {
            MemoryFetch::with([
                (format!("{BASE}test/mini/latest"), b"3\n".to_vec()),
                (
                    format!("{dir}manifest.json"),
                    SignedManifest::unsigned(&m).to_json().into_bytes(),
                ),
                (format!("{dir}mini.ocwpkg"), bytes),
            ])
        };
        let file = m.package_file().unwrap().clone();
        let luse = file
            .chunks
            .iter()
            .find(|c| c.name == "section LUSE")
            .expect("the land-use section")
            .clone();
        assert!(luse.size > 200, "{}", luse.size);
        let load = |fetch: &MemoryFetch, slice: Option<u64>| {
            let lines = Arc::new(Mutex::new(Vec::<String>::new()));
            let sink = lines.clone();
            let mut config = config(UnsignedPolicy::Warn);
            config.slice_bytes = slice;
            config.log = Some(StageLog(Arc::new(move |l| {
                sink.lock().unwrap().push(l.to_string())
            })));
            let store = MemoryStore::default();
            let shared = Mutex::new(StreamShared::default());
            let mut d = StreamDriver::new(fetch, Some(&store), config, clock());
            run(&mut d, &shared);
            let s = shared.lock().unwrap();
            let lines = lines.lock().unwrap().clone();
            (
                s.base.as_ref().map(|b| b.package.clone()),
                s.progress.error.clone(),
                store.names(),
                lines,
            )
        };
        let fetch = serve(bytes.clone());
        let (whole, ..) = load(&fetch, None);
        let whole = whole.expect("loaded whole");
        let fetch = serve(bytes.clone());
        let (sliced, err, cached, lines) = load(&fetch, Some(64));
        let sliced = sliced.unwrap_or_else(|| panic!("loaded in slices: {err:?}"));
        let (a, b) = (whole.land_use().unwrap(), sliced.land_use().unwrap());
        assert_eq!(a.len(), b.len());
        assert_eq!(a.sea_tile, b.sea_tile);
        for (k, t) in &landuse.tiles {
            assert_eq!(b.tile(*k).as_ref(), Some(t));
        }
        // Only requests of at most 64 bytes touched the land use.
        let pkg_url = format!("{dir}mini.ocwpkg");
        let parts: Vec<_> = fetch
            .requests()
            .into_iter()
            .filter(|(u, r)| {
                *u == pkg_url
                    && r.as_ref()
                        .is_some_and(|r| r.start < luse.offset + luse.size && r.end > luse.offset)
            })
            .map(|(_, r)| r.unwrap())
            .collect();
        assert_eq!(parts.len() as u64, luse.size.div_ceil(64), "{parts:?}");
        assert!(parts.iter().all(|r| r.end - r.start <= 64));
        assert!(!cached.iter().any(|n| n.contains("LUSE")), "{cached:?}");
        assert!(
            lines
                .iter()
                .any(|l| l.contains("section LUSE") && l.contains("in slices")),
            "{lines:?}"
        );
        assert!(
            lines.iter().any(|l| l.contains("decoded as it came")),
            "{lines:?}"
        );
        // A damaged byte in the land use: the load fails at its end.
        let mut bad = bytes.clone();
        bad[(luse.offset + luse.size - 3) as usize] ^= 0x55;
        let (pkg, err, ..) = load(&serve(bad), Some(64));
        assert!(pkg.is_none());
        assert!(err.is_some_and(|e| e.contains("LUSE")));
    }

    /// The second visit loads the base and the tiles from the cache: only
    /// the small files (latest, manifest) come over the network.
    #[test]
    fn the_second_visit_uses_the_cache() {
        let (fetch, _) = server();
        let store = MemoryStore::default();
        let mut starts = Vec::new();
        for visit in 0..2 {
            starts.push(fetch.requests().len());
            let shared = Mutex::new(StreamShared::default());
            let mut d =
                StreamDriver::new(&fetch, Some(&store), config(UnsignedPolicy::Warn), clock());
            run(&mut d, &shared);
            let base = shared.lock().unwrap().base.take().unwrap();
            shared.lock().unwrap().requests = tile_chunks(&base.file)
                .iter()
                .map(|(k, i)| (*k, *i))
                .collect();
            run(&mut d, &shared);
            let s = shared.lock().unwrap();
            let p = &s.progress;
            let tiles = &s.tile_stats;
            if visit == 0 {
                assert_eq!(p.stats.cache_bytes, 0);
                // The first tiles count for the loading screen too.
                assert_eq!(p.stats.network_bytes, p.base_total + tiles.network_bytes);
                assert!(tiles.network_bytes > 0);
            } else {
                assert_eq!(p.stats.network_bytes, 0, "{p:?}");
                assert_eq!(p.stats.cache_bytes, p.base_total + tiles.cache_bytes);
                assert_eq!(tiles.network_bytes, 0);
                assert_eq!(tiles.cache_chunks, 12);
            }
        }
        // Visit 2 only asked for `latest` and the manifest.
        let second: Vec<String> = fetch.requests()[starts[1]..]
            .iter()
            .map(|(u, _)| u.clone())
            .collect();
        assert_eq!(second.len(), 2, "{second:?}");
        assert!(second.iter().all(|u| !u.ends_with(".ocwpkg")));
    }

    #[test]
    fn untrusted_or_missing_worlds_fail_with_a_message() {
        // Unsigned under Refuse: stops after the manifest.
        let (fetch, _) = server();
        let shared = Mutex::new(StreamShared::default());
        let mut d = StreamDriver::<_, MemoryStore>::new(
            &fetch,
            None,
            config(UnsignedPolicy::Refuse),
            clock(),
        );
        run(&mut d, &shared);
        assert!(d.failed());
        let s = shared.lock().unwrap();
        assert_eq!(s.progress.stage, Stage::Failed);
        assert!(s.progress.error.as_deref().unwrap().contains("not signed"));
        assert!(s.base.is_none());
        assert!(
            fetch
                .requests()
                .iter()
                .all(|(u, _)| !u.ends_with(".ocwpkg"))
        );
        // No OPFS: the storage line says so.
        assert!(s.progress.storage.unwrap().unavailable);
        drop(s);
        // An unknown id: the HTTP error of `latest`.
        let shared = Mutex::new(StreamShared::default());
        let mut c = config(UnsignedPolicy::Warn);
        c.source = WorldRef::parse("test/none", BASE).unwrap();
        let mut d = StreamDriver::<_, MemoryStore>::new(&fetch, None, c, clock());
        run(&mut d, &shared);
        let e = shared.lock().unwrap().progress.error.clone().unwrap();
        assert!(e.contains("404") && e.contains("no such world"), "{e}");
    }

    /// A world signed by a user key nobody here trusts (spec §4.7 *User
    /// keys*): the driver waits with the trust dialog's request; trusted,
    /// it goes on; declined, it stops before any package bytes.
    #[test]
    fn a_user_signed_world_waits_for_the_users_trust() {
        use ocw_world::manifest::{RootKeyPair, SigningKeyPair};
        let root = RootKeyPair::from_seed("Ada Rider", [101; 32]);
        let cert = root.certify(
            "Ada Rider",
            SigningKeyPair::public_key_of([102; 32]),
            0,
            1 << 20,
        );
        let key = SigningKeyPair::new([102; 32], cert)
            .unwrap()
            .with_root(root.public())
            .unwrap();
        let (bytes, m) = published();
        let dir = format!("{BASE}test/mini/3/");
        let fetch = MemoryFetch::with([
            (format!("{BASE}test/mini/latest"), b"3\n".to_vec()),
            (
                format!("{dir}manifest.json"),
                SignedManifest::signed(&m, &key).to_json().into_bytes(),
            ),
            (format!("{dir}mini.ocwpkg"), bytes),
        ]);
        for agree in [true, false] {
            let shared = Mutex::new(StreamShared::default());
            // Even under the warn policy: never loaded without the user.
            let mut d = StreamDriver::<_, MemoryStore>::new(
                &fetch,
                None,
                config(UnsignedPolicy::Warn),
                clock(),
            );
            run(&mut d, &shared);
            assert!(!d.failed());
            {
                let s = shared.lock().unwrap();
                let Consent::Asking(r) = &s.consent else {
                    panic!("{:?}", s.consent);
                };
                assert_eq!(r.claimed_signer, "Ada Rider");
                assert_eq!(r.fingerprint(), root.public().fingerprint());
                assert!(s.base.is_none());
                assert!(s.progress.trust.as_deref().unwrap().contains("UNOFFICIAL"));
            }
            // Idle while nobody answers.
            assert_eq!(run(&mut d, &shared), 0);
            shared.lock().unwrap().consent = if agree {
                Consent::Granted(vec![root.public()])
            } else {
                Consent::Declined
            };
            run(&mut d, &shared);
            let s = shared.lock().unwrap();
            if agree {
                let base = s.base.as_ref().expect("loaded once trusted");
                assert!(base.trust.is_trusted());
                assert!(base.trust.to_string().contains("UNOFFICIAL"));
            } else {
                assert!(d.failed());
                assert!(
                    s.progress
                        .error
                        .as_deref()
                        .unwrap()
                        .contains("did not trust")
                );
                assert!(s.base.is_none());
            }
        }
    }

    /// A tile damaged on the server: refetched, then reported as an
    /// error; the base and the other tiles of its batch are unaffected.
    #[test]
    fn a_damaged_tile_on_the_server_is_reported() {
        let (fetch, _) = server();
        let shared = Mutex::new(StreamShared::default());
        let mut d = StreamDriver::<_, MemoryStore>::new(
            &fetch,
            None,
            config(UnsignedPolicy::Warn),
            clock(),
        );
        run(&mut d, &shared);
        let base = shared.lock().unwrap().base.take().unwrap();
        let tiles = tile_chunks(&base.file);
        let (k, i) = tiles.iter().next().map(|(k, i)| (*k, *i)).unwrap();
        let c = &base.file.chunks[i];
        fetch.corrupt_at(&base.file_url, c.offset + 3, 9);
        {
            let mut s = shared.lock().unwrap();
            // In one batch with its neighbours, which come all the same.
            s.requests = tiles.iter().map(|(k, i)| (*k, *i)).collect();
            s.progress.tiles_wanted = 1;
        }
        run(&mut d, &shared);
        let s = shared.lock().unwrap();
        assert!(tiles.len() > 1 && s.arrived.len() == tiles.len());
        assert!(s.arrived[1..].iter().all(|(_, r)| r.is_ok()));
        let (key, r) = &s.arrived[0];
        assert_eq!(*key, k);
        let e = r.as_ref().unwrap_err();
        assert!(e.contains(&c.name) && e.contains("damaged"), "{e}");
        assert_eq!(s.progress.stage, Stage::Failed);
        assert!(s.progress.lines().last().unwrap().starts_with("Error: "));
    }
}
