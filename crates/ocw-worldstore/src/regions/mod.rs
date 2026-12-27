//! Region downloads for offline rides (spec 4.7.4 *Region downloads*,
//! milestone R-2): an area of the area index – a district, a state, a
//! ready-made region – kept on the device, never evicted until the rider
//! deletes it.
//!
//! **Package-based regions (before the global grid, S-3).** A world is
//! still a package; a region download fetches, of every package the area
//! touches, the package's base (header and the package-wide sections,
//! [`crate::stream::plan::base_chunks`]) and the chunks of the area's
//! tiles and margin (`tile X,Z`). Every chunk is checked against the
//! package's SHA-256 before it is stored, and stored **content-addressed**
//! (its SHA-256 in hex): a chunk two regions or two versions share is
//! stored and fetched once, a delete keeps what another region holds.
//!
//! **The seams** (so the engine is pure, wasm-safe and tested without a
//! network):
//!
//! - [`RegionSource`] – where packages come from: local package files
//!   ([`files::PackageFiles`], desktop), the files site over HTTP
//!   (`region_http::HttpRegionSource`, S-2: its manifests verified by the
//!   trust store before their chunk hashes are believed), the two in order
//!   ([`FirstOf`]: the desktop takes a package it has, else the site's)
//!   and [`MemorySource`] (tests).
//! - [`RegionStore`] – where chunks and the record go: a directory
//!   ([`files::DirStore`], `<world cache>/regions/`, the layout the
//!   streamed world reads first, S-2's `RegionChunks`) or memory.
//! - [`RegionDownloader`] – what the apps' menus talk to: commands in,
//!   [`Status`] out. [`files::Worker`] runs an [`Engine`] on a thread.
//!
//! A download goes a chunk at a time ([`Engine::step`]), so pause, cancel
//! and a quit cut it only between verified chunks; after a restart the
//! record brings back what was downloading and it goes on at the next
//! missing chunk. An update fetches a newer package version's changed
//! chunks beside the old ones and switches only when all are there (never
//! half old, half new).

use std::collections::{BTreeMap, BTreeSet};

use ocw_world::manifest::{Chunk, FileEntry, sha256};
use serde::{Deserialize, Serialize};

#[cfg(not(target_arch = "wasm32"))]
pub mod files;

/// The record's file name in the store.
pub const RECORD_FILE: &str = "regions.json";

/// 4.7.1's disk check: a download needs its size, 10 % more and 200 MB
/// free.
pub fn disk_needed(bytes: u64) -> u64 {
    bytes + bytes / 10 + 200_000_000
}

/// What the rider asked to keep: a region's tiles per world.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RegionRequest {
    /// The area's id (`osm-r62587`, `DE-BW`), `ready:<id>` for a ready-made
    /// region, `all` for every country.
    pub id: String,
    /// Its name for people ("Landkreis Lörrach").
    pub name: String,
    /// World (package) id → the tiles (area and margin), `(x, z)`.
    pub worlds: BTreeMap<String, Vec<(i32, i32)>>,
    /// The index's estimate of its size (bytes), shown until the plan
    /// knows the exact one.
    pub estimate: u64,
    /// Points of the area (lat, lon): the far view's pyramid tiles around
    /// them are kept too (spec 4.7.4 S-3b), when a world has a `lod.json`.
    /// Empty: none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub far_points: Vec<(f64, f64)>,
    /// How far around them (km): the render distance's upper limit when
    /// the download was asked for (spec 4.7.4 Q12: the data follow the
    /// setting – L1 to about a quarter of it, at most 30 km, L2 to 120 km,
    /// L3 beyond to at most 400 km). `None`: 120 km (a request from before
    /// Q12: L1 30 km, L2 120 km).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub far_km: Option<f64>,
}

impl RegionRequest {
    /// The radii (m) of L1, L2 and L3 kept around the far points.
    pub fn far_radii(&self) -> [f64; 3] {
        ocw_world::lod::index::fetch_radii(Some(self.far_km.unwrap_or(120.0) * 1000.0))
    }
}

/// A far-view file's chunk name in a plan: this prefix and its path in
/// the pyramid (`far:lod/L1/32N/456_5424.ocwlod`).
pub const FAR_PREFIX: &str = "far:";

/// A package as a [`RegionSource`] offers it.
#[derive(Debug, Clone, PartialEq)]
pub struct SourcePackage {
    /// The package's id and build number.
    pub id: String,
    pub version: u64,
    /// The package file with its chunks and their SHA-256.
    pub file: FileEntry,
}

/// Where packages come from (see the module docs).
pub trait RegionSource {
    /// The newest package of `world` (the area index's world id).
    fn package(&mut self, world: &str) -> Result<SourcePackage, String>;
    /// The bytes of `chunk` of that package (checked by the caller).
    fn chunk(&mut self, world: &str, version: u64, chunk: &Chunk) -> Result<Vec<u8>, String>;
    /// The far view's pyramid index of `world` (spec 4.7.4 S-3b), if it
    /// has one.
    fn far_view(&mut self, _world: &str) -> Option<ocw_world::lod::index::LodIndex> {
        None
    }
    /// A file of that pyramid (its path in the index; checked by the
    /// caller).
    fn far_file(&mut self, world: &str, path: &str) -> Result<Vec<u8>, String> {
        Err(format!("{world}: no far view here ({path})"))
    }
}

/// The far view's files a region keeps of `world` (see
/// [`RegionRequest::far_points`]): each level within `radii` (m: L1, L2,
/// L3; [`RegionRequest::far_radii`]).
pub fn plan_far_view(
    world: &str,
    index: &ocw_world::lod::index::LodIndex,
    points: &[(f64, f64)],
    radii: [f64; 3],
) -> PackagePlan {
    PackagePlan {
        world: world.into(),
        id: format!("far-view/{}", index.version),
        version: 0,
        chunks: index
            .for_region(points, radii)
            .into_iter()
            .map(|e| PlannedChunk {
                name: format!("{FAR_PREFIX}{}", e.path),
                size: e.size,
                key: e.sha256.to_string(),
            })
            .collect(),
    }
}

/// Where chunks and the record go. Keys are SHA-256 hex strings.
pub trait RegionStore {
    fn has(&self, key: &str) -> bool;
    /// Stores `bytes` under `key` completely or not at all.
    fn put(&mut self, key: &str, bytes: &[u8]) -> Result<(), String>;
    fn remove(&mut self, key: &str);
    fn load_record(&self) -> Option<Vec<u8>>;
    fn save_record(&mut self, bytes: &[u8]) -> Result<(), String>;
    /// Free bytes where the chunks go (`None`: unknown).
    fn free_bytes(&self) -> Option<u64>;
}

/// A region's state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum State {
    /// Waiting for its turn (one region downloads at a time).
    Queued,
    Downloading,
    Paused,
    /// Every chunk is here: it rides offline.
    Done,
    /// Fetching a newer version's changed chunks; the old one rides.
    Updating,
    /// Stopped by an error (no space, the source has no such world);
    /// *Resume* tries again.
    Failed(String),
}

impl State {
    /// Still to be fetched by [`Engine::step`].
    pub fn active(&self) -> bool {
        matches!(self, Self::Queued | Self::Downloading | Self::Updating)
    }

    pub fn label(&self) -> &str {
        match self {
            Self::Queued => "waiting",
            Self::Downloading => "downloading",
            Self::Paused => "paused",
            Self::Done => "downloaded",
            Self::Updating => "updating",
            Self::Failed(_) => "stopped",
        }
    }
}

/// One chunk of a plan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlannedChunk {
    pub name: String,
    pub size: u64,
    /// Its SHA-256 (hex): the store's key.
    pub key: String,
}

/// What a region takes of one package.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackagePlan {
    pub world: String,
    pub id: String,
    pub version: u64,
    pub chunks: Vec<PlannedChunk>,
}

/// The chunks of `pkg` a region with `tiles` takes: the base, then its
/// tiles (those the package has).
pub fn plan_package(world: &str, pkg: &SourcePackage, tiles: &[(i32, i32)]) -> PackagePlan {
    use crate::stream::plan::{base_chunks, tile_chunks};
    let file = &pkg.file;
    let by_tile = tile_chunks(file);
    let mut idx = base_chunks(file);
    let wanted: BTreeSet<(i32, i32)> = tiles.iter().copied().collect();
    idx.extend(
        by_tile
            .iter()
            .filter(|(k, _)| wanted.contains(&(k.x, k.z)))
            .map(|(_, &i)| i),
    );
    PackagePlan {
        world: world.into(),
        id: pkg.id.clone(),
        version: pkg.version,
        chunks: idx
            .into_iter()
            .map(|i| {
                let c = &file.chunks[i];
                PlannedChunk {
                    name: c.name.clone(),
                    size: c.size,
                    key: c.sha256.to_string(),
                }
            })
            .collect(),
    }
}

/// A region in the record.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RegionRecord {
    pub request: RegionRequest,
    pub state: State,
    /// Its packages' chunks (empty until planned).
    #[serde(default)]
    pub plan: Vec<PackagePlan>,
    /// A newer version being fetched ([`State::Updating`]) or found
    /// ([`Engine::check_updates`]).
    #[serde(default)]
    pub update: Option<Vec<PackagePlan>>,
}

impl RegionRecord {
    fn keys(&self) -> impl Iterator<Item = &PlannedChunk> {
        self.plan
            .iter()
            .chain(self.update.iter().flatten())
            .flat_map(|p| &p.chunks)
    }
}

/// The saved record: every region the rider keeps or is downloading.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Record {
    pub regions: Vec<RegionRecord>,
}

/// What the menu shows of one region.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RegionStatus {
    pub id: String,
    pub name: String,
    pub state: Option<State>,
    /// Bytes here and of the whole download (the plan's, else the
    /// estimate).
    pub done: u64,
    pub total: u64,
    /// A newer version's changed bytes, when one was found.
    pub update: Option<u64>,
    /// The worlds it takes.
    pub worlds: Vec<String>,
    /// A finished one's tiles: what can be ridden offline.
    pub tiles: std::sync::Arc<Tiles>,
}

/// World (package) id → tiles `(x, z)`.
pub type Tiles = BTreeMap<String, Vec<(i32, i32)>>;

impl RegionStatus {
    pub fn percent(&self) -> u32 {
        if self.total == 0 {
            return 0;
        }
        ((self.done as f64 / self.total as f64) * 100.0)
            .floor()
            .min(100.0) as u32
    }
}

/// What the menu shows of all downloads.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Status {
    /// In the order they were asked for.
    pub regions: Vec<RegionStatus>,
    /// Free space where the regions go (`None`: unknown).
    pub free: Option<u64>,
    /// Bytes the kept regions take (shared chunks once).
    pub stored: u64,
    /// The download's speed (bytes per second) while one runs.
    pub speed: Option<f64>,
    /// The last thing that went wrong (a world missing, a damaged chunk).
    pub message: Option<String>,
}

impl Status {
    pub fn region(&self, id: &str) -> Option<&RegionStatus> {
        self.regions.iter().find(|r| r.id == id)
    }

    /// Regions downloading or waiting.
    pub fn running(&self) -> usize {
        self.regions
            .iter()
            .filter(|r| r.state.as_ref().is_some_and(State::active))
            .count()
    }
}

/// What the menu (or the console's `region …`) asks for.
#[derive(Debug, Clone, PartialEq)]
pub enum Command {
    Download(RegionRequest),
    Pause(String),
    Resume(String),
    /// Stops a download and removes what it fetched (chunks another
    /// region holds stay).
    Cancel(String),
    /// Removes a kept region (chunks another region holds stay).
    Delete(String),
    /// Looks for newer package versions of the kept regions.
    CheckUpdates,
    Update(String),
}

/// What the menus talk to: the apps' downloader (the desktop's
/// [`files::Worker`]; the browser has none yet – its *Keep for offline* is
/// R-4 with 4.7.1 Q8).
pub trait RegionDownloader: Send + Sync {
    fn send(&self, command: Command);
    fn status(&self) -> Status;
}

/// The download engine (pure): the record, the chunks here, one chunk at a
/// time.
pub struct Engine<Src, St> {
    pub source: Src,
    pub store: St,
    record: Record,
    /// Chunk keys known to be in the store, with their sizes.
    present: BTreeMap<String, u64>,
    message: Option<String>,
    /// [`RegionStatus::tiles`] by region, made once.
    tiles: std::sync::Mutex<BTreeMap<String, std::sync::Arc<Tiles>>>,
}

impl<Src: RegionSource, St: RegionStore> Engine<Src, St> {
    /// Opens the record in `store` (a damaged record starts empty) and
    /// checks which planned chunks are there.
    pub fn open(source: Src, store: St) -> Self {
        let record: Record = store
            .load_record()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        let mut e = Self {
            source,
            store,
            record,
            present: BTreeMap::new(),
            message: None,
            tiles: Default::default(),
        };
        let keys: Vec<(String, u64)> = e
            .record
            .regions
            .iter()
            .flat_map(|r| r.keys())
            .map(|c| (c.key.clone(), c.size))
            .collect();
        for (k, s) in keys {
            if e.store.has(&k) {
                e.present.insert(k, s);
            }
        }
        // A finished region whose chunk went missing downloads it again.
        for r in &mut e.record.regions {
            if r.state == State::Done
                && r.plan
                    .iter()
                    .flat_map(|p| &p.chunks)
                    .any(|c| !e.present.contains_key(&c.key))
            {
                r.state = State::Queued;
            }
        }
        e
    }

    pub fn record(&self) -> &Record {
        &self.record
    }

    fn find(&mut self, id: &str) -> Option<&mut RegionRecord> {
        self.record.regions.iter_mut().find(|r| r.request.id == id)
    }

    fn save(&mut self) {
        if let Ok(json) = serde_json::to_vec_pretty(&self.record)
            && let Err(e) = self.store.save_record(&json)
        {
            self.message = Some(format!("could not save the region list: {e}"));
        }
    }

    /// Bytes of a region's plan (or estimate) still missing.
    fn missing(&self, r: &RegionRecord) -> u64 {
        if r.plan.is_empty() {
            return r.request.estimate;
        }
        r.plan
            .iter()
            .flat_map(|p| &p.chunks)
            .filter(|c| !self.present.contains_key(&c.key))
            .map(|c| c.size)
            .sum()
    }

    /// The disk check before a region goes on (4.7.1: size + 10 % +
    /// 200 MB).
    fn room_for(&self, bytes: u64) -> Result<(), String> {
        match self.store.free_bytes() {
            Some(free) if free < disk_needed(bytes) => Err(format!(
                "not enough space: needs {} ({} + 10 % + 200 MB), {} free",
                ocw_world::area_index::format_size(disk_needed(bytes)),
                ocw_world::area_index::format_size(bytes),
                ocw_world::area_index::format_size(free)
            )),
            _ => Ok(()),
        }
    }

    pub fn handle(&mut self, command: Command) {
        self.message = None;
        match command {
            Command::Download(req) => {
                let id = req.id.clone();
                match self.find(&id).map(|r| r.state.clone()) {
                    Some(State::Done | State::Updating) => {}
                    Some(_) => self.resume(&id),
                    None => {
                        let mut r = RegionRecord {
                            request: req,
                            state: State::Queued,
                            plan: Vec::new(),
                            update: None,
                        };
                        if let Err(e) = self.room_for(self.missing(&r)) {
                            r.state = State::Failed(e);
                        }
                        self.record.regions.push(r);
                    }
                }
            }
            Command::Pause(id) => {
                if let Some(r) = self.find(&id)
                    && matches!(r.state, State::Queued | State::Downloading)
                {
                    r.state = State::Paused;
                }
            }
            Command::Resume(id) => self.resume(&id),
            Command::Cancel(id) | Command::Delete(id) => self.remove(&id),
            Command::CheckUpdates => self.check_updates(),
            Command::Update(id) => {
                if let Some(r) = self.find(&id)
                    && r.state == State::Done
                    && r.update.is_some()
                {
                    r.state = State::Updating;
                }
            }
        }
        self.save();
    }

    fn resume(&mut self, id: &str) {
        let missing = match self.record.regions.iter().find(|r| r.request.id == id) {
            Some(r) if matches!(r.state, State::Paused | State::Failed(_)) => self.missing(r),
            _ => return,
        };
        let room = self.room_for(missing);
        if let Some(r) = self.find(id) {
            r.state = match room {
                Ok(()) => State::Queued,
                Err(e) => State::Failed(e),
            };
        }
    }

    /// Removes a region and the chunks no other region holds.
    fn remove(&mut self, id: &str) {
        let Some(at) = self.record.regions.iter().position(|r| r.request.id == id) else {
            return;
        };
        let gone = self.record.regions.remove(at);
        let kept: BTreeSet<&str> = self
            .record
            .regions
            .iter()
            .flat_map(|r| r.keys())
            .map(|c| c.key.as_str())
            .collect();
        let drop: Vec<String> = gone
            .keys()
            .filter(|c| !kept.contains(c.key.as_str()))
            .map(|c| c.key.clone())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        for k in drop {
            self.store.remove(&k);
            self.present.remove(&k);
        }
    }

    /// Looks for newer versions of the kept regions' packages; a region
    /// with one gets its plan in `update` (shown as *Update – N MB*).
    pub fn check_updates(&mut self) {
        let mut found: Vec<(usize, Vec<PackagePlan>)> = Vec::new();
        for (i, r) in self.record.regions.iter().enumerate() {
            if r.state != State::Done {
                continue;
            }
            let mut newer = false;
            let mut plan = Vec::new();
            for (world, tiles) in &r.request.worlds {
                match self.source.package(world) {
                    Ok(pkg) => {
                        let old = r.plan.iter().find(|p| &p.world == world);
                        newer |= old.is_none_or(|o| pkg.version > o.version);
                        plan.push(plan_package(world, &pkg, tiles));
                    }
                    Err(_) => {
                        newer = false;
                        break;
                    }
                }
            }
            if newer {
                found.push((i, plan));
            }
        }
        for (i, plan) in found {
            self.record.regions[i].update = Some(plan);
        }
    }

    /// Does one piece of work: plans a region or fetches chunks until
    /// about `max_bytes` came. Returns the bytes fetched, `None` when
    /// there is nothing to do.
    pub fn step(&mut self, max_bytes: u64) -> Option<u64> {
        let at = self.record.regions.iter().position(|r| r.state.active())?;
        // Plan first (the source's packages).
        if self.record.regions[at].plan.is_empty() {
            let req = self.record.regions[at].request.clone();
            let mut plan = Vec::new();
            for (world, tiles) in &req.worlds {
                match self.source.package(world) {
                    Ok(pkg) => plan.push(plan_package(world, &pkg, tiles)),
                    Err(e) => {
                        self.record.regions[at].state = State::Failed(format!("{world}: {e}"));
                        self.save();
                        return Some(0);
                    }
                }
                // The far view around the area (spec 4.7.4 S-3b).
                if !req.far_points.is_empty()
                    && let Some(ix) = self.source.far_view(world)
                {
                    plan.push(plan_far_view(world, &ix, &req.far_points, req.far_radii()));
                }
            }
            let r = &mut self.record.regions[at];
            r.plan = plan;
            r.state = State::Downloading;
            let missing = self.missing(&self.record.regions[at]);
            if let Err(e) = self.room_for(missing) {
                self.record.regions[at].state = State::Failed(e);
            }
            for c in self.record.regions[at].plan.iter().flat_map(|p| &p.chunks) {
                if !self.present.contains_key(&c.key) && self.store.has(&c.key) {
                    self.present.insert(c.key.clone(), c.size);
                }
            }
            self.save();
            return Some(0);
        }
        if self.record.regions[at].state == State::Queued {
            self.record.regions[at].state = State::Downloading;
        }
        let updating = self.record.regions[at].state == State::Updating;
        let todo: Vec<(String, u64, PlannedChunk)> = {
            let r = &self.record.regions[at];
            let plan = if updating {
                r.update.as_deref().unwrap_or(&[])
            } else {
                &r.plan
            };
            let mut seen = BTreeSet::new();
            let mut out = Vec::new();
            let mut bytes = 0;
            for p in plan {
                for c in &p.chunks {
                    if self.present.contains_key(&c.key) || !seen.insert(c.key.clone()) {
                        continue;
                    }
                    if !out.is_empty() && bytes + c.size > max_bytes {
                        break;
                    }
                    bytes += c.size;
                    out.push((p.world.clone(), p.version, c.clone()));
                }
            }
            out
        };
        let mut got = 0;
        for (world, version, c) in todo {
            let chunk = Chunk {
                name: c.name.clone(),
                offset: 0,
                size: c.size,
                sha256: match ocw_world::manifest::Hex::parse(&c.key) {
                    Ok(h) => h,
                    Err(e) => {
                        self.record.regions[at].state = State::Failed(e);
                        break;
                    }
                },
            };
            let fetched = match c.name.strip_prefix(FAR_PREFIX) {
                Some(path) => self.source.far_file(&world, path),
                None => self.source.chunk(&world, version, &chunk),
            };
            let bytes = match fetched {
                Ok(b) => b,
                Err(e) => {
                    self.record.regions[at].state = State::Failed(format!("{world}: {e}"));
                    break;
                }
            };
            if bytes.len() as u64 != c.size || sha256(&bytes).to_string() != c.key {
                // Never stored: a damaged chunk is fetched again next time.
                self.message = Some(format!("{world}: {} did not match its hash", c.name));
                self.record.regions[at].state =
                    State::Failed(format!("{world}: {} damaged – try again", c.name));
                break;
            }
            if let Err(e) = self.store.put(&c.key, &bytes) {
                self.record.regions[at].state = State::Failed(e);
                break;
            }
            self.present.insert(c.key.clone(), c.size);
            got += c.size;
        }
        // Complete?
        let r = &self.record.regions[at];
        let plan = if updating {
            r.update.as_deref().unwrap_or(&[])
        } else {
            &r.plan
        };
        let complete = plan
            .iter()
            .flat_map(|p| &p.chunks)
            .all(|c| self.present.contains_key(&c.key));
        if complete && r.state.active() {
            if updating {
                // Switch to the new version, then drop what only the old
                // one held.
                let mut old = self.record.regions[at].clone();
                let new = old.update.take().unwrap_or_default();
                self.record.regions[at].plan = new;
                self.record.regions[at].update = None;
                self.record.regions[at].state = State::Done;
                let kept: BTreeSet<String> = self
                    .record
                    .regions
                    .iter()
                    .flat_map(|r| r.keys())
                    .map(|c| c.key.clone())
                    .collect();
                for c in old.plan.iter().flat_map(|p| &p.chunks) {
                    if !kept.contains(&c.key) {
                        self.store.remove(&c.key);
                        self.present.remove(&c.key);
                    }
                }
            } else {
                self.record.regions[at].state = State::Done;
            }
        }
        self.save();
        Some(got)
    }

    /// A finished region's tiles.
    fn tiles_of(&self, r: &RegionRecord) -> std::sync::Arc<Tiles> {
        let Ok(mut kept) = self.tiles.lock() else {
            return Default::default();
        };
        if r.state != State::Done {
            kept.remove(&r.request.id);
            return Default::default();
        }
        kept.entry(r.request.id.clone())
            .or_insert_with(|| std::sync::Arc::new(r.request.worlds.clone()))
            .clone()
    }

    pub fn status(&self) -> Status {
        let regions = self
            .record
            .regions
            .iter()
            .map(|r| {
                let updating = r.state == State::Updating;
                let plan = if updating {
                    r.update.as_deref().unwrap_or(&[])
                } else {
                    &r.plan
                };
                let (done, total) = if plan.is_empty() {
                    (0, r.request.estimate)
                } else {
                    let mut seen = BTreeSet::new();
                    let mut done = 0;
                    let mut total = 0;
                    for c in plan.iter().flat_map(|p| &p.chunks) {
                        if seen.insert(&c.key) {
                            total += c.size;
                            if self.present.contains_key(&c.key) {
                                done += c.size;
                            }
                        }
                    }
                    (done, total)
                };
                let update = (!updating).then_some(r.update.as_ref()).flatten().map(|u| {
                    u.iter()
                        .flat_map(|p| &p.chunks)
                        .filter(|c| !self.present.contains_key(&c.key))
                        .map(|c| c.size)
                        .sum()
                });
                RegionStatus {
                    id: r.request.id.clone(),
                    name: r.request.name.clone(),
                    state: Some(r.state.clone()),
                    done,
                    total,
                    update,
                    worlds: r.request.worlds.keys().cloned().collect(),
                    tiles: self.tiles_of(r),
                }
            })
            .collect();
        let keys: BTreeSet<&str> = self
            .record
            .regions
            .iter()
            .flat_map(|r| r.keys())
            .map(|c| c.key.as_str())
            .collect();
        Status {
            regions,
            free: self.store.free_bytes(),
            stored: keys.iter().filter_map(|k| self.present.get(*k)).sum(),
            speed: None,
            message: self.message.clone().or_else(|| {
                self.record.regions.iter().find_map(|r| match &r.state {
                    State::Failed(e) => Some(format!("{}: {e}", r.request.name)),
                    _ => None,
                })
            }),
        }
    }
}

/// Two sources in order: a world's package from `first` (the desktop:
/// the packages on this computer), else from `second` (the files site,
/// `region_http::HttpRegionSource`); its chunks then come from the one
/// that had it.
pub struct FirstOf<A, B> {
    pub first: A,
    pub second: B,
    from_second: std::collections::BTreeSet<String>,
}

impl<A, B> FirstOf<A, B> {
    pub fn new(first: A, second: B) -> Self {
        Self {
            first,
            second,
            from_second: Default::default(),
        }
    }
}

impl<A: RegionSource, B: RegionSource> RegionSource for FirstOf<A, B> {
    fn package(&mut self, world: &str) -> Result<SourcePackage, String> {
        match self.first.package(world) {
            Ok(p) => {
                self.from_second.remove(world);
                Ok(p)
            }
            Err(a) => match self.second.package(world) {
                Ok(p) => {
                    self.from_second.insert(world.to_string());
                    Ok(p)
                }
                Err(b) => Err(format!("{b} ({a})")),
            },
        }
    }

    fn chunk(&mut self, world: &str, version: u64, chunk: &Chunk) -> Result<Vec<u8>, String> {
        if self.from_second.contains(world) {
            self.second.chunk(world, version, chunk)
        } else {
            self.first.chunk(world, version, chunk)
        }
    }

    fn far_view(&mut self, world: &str) -> Option<ocw_world::lod::index::LodIndex> {
        if self.from_second.contains(world) {
            self.second.far_view(world)
        } else {
            self.first.far_view(world)
        }
    }

    fn far_file(&mut self, world: &str, path: &str) -> Result<Vec<u8>, String> {
        if self.from_second.contains(world) {
            self.second.far_file(world, path)
        } else {
            self.first.far_file(world, path)
        }
    }
}

/// Packages in memory (tests; a page's own packages later).
#[derive(Debug, Default, Clone)]
pub struct MemorySource {
    /// World id → (id, version, the package bytes).
    pub packages: BTreeMap<String, (String, u64, Vec<u8>)>,
    /// Chunks served so far (tests count them).
    pub served: usize,
    /// Serve damaged bytes (tests).
    pub damage: bool,
    /// World id → its pyramid index and files by path (spec 4.7.4 S-3b).
    pub far: BTreeMap<String, (ocw_world::lod::index::LodIndex, BTreeMap<String, Vec<u8>>)>,
}

impl MemorySource {
    /// Adds a package's bytes under the world id (its chunks from
    /// `ocw_world::manifest::package_chunks`).
    pub fn add(&mut self, world: &str, id: &str, version: u64, bytes: Vec<u8>) {
        self.packages
            .insert(world.into(), (id.into(), version, bytes));
    }
}

impl RegionSource for MemorySource {
    fn package(&mut self, world: &str) -> Result<SourcePackage, String> {
        let (id, version, bytes) = self
            .packages
            .get(world)
            .ok_or_else(|| "no package for it here".to_string())?;
        let chunks = ocw_world::manifest::package_chunks(bytes)?
            .into_iter()
            .map(|(name, r)| Chunk {
                name,
                offset: r.start as u64,
                size: r.len() as u64,
                sha256: sha256(&bytes[r]),
            })
            .collect();
        Ok(SourcePackage {
            id: id.clone(),
            version: *version,
            file: FileEntry {
                path: format!("{}.ocwpkg", id.replace('/', "-")),
                size: bytes.len() as u64,
                sha256: sha256(bytes),
                chunks,
            },
        })
    }

    fn chunk(&mut self, world: &str, version: u64, chunk: &Chunk) -> Result<Vec<u8>, String> {
        let (_, v, bytes) = self
            .packages
            .get(world)
            .ok_or_else(|| "no package for it here".to_string())?;
        if *v != version {
            return Err(format!("version {version} is gone (now {v})"));
        }
        let all = ocw_world::manifest::package_chunks(bytes)?;
        let (_, r) = all
            .into_iter()
            .find(|(n, _)| *n == chunk.name)
            .ok_or_else(|| format!("no chunk {}", chunk.name))?;
        self.served += 1;
        let mut out = bytes[r].to_vec();
        if self.damage
            && let Some(b) = out.first_mut()
        {
            *b ^= 0xff;
        }
        Ok(out)
    }

    fn far_view(&mut self, world: &str) -> Option<ocw_world::lod::index::LodIndex> {
        self.far.get(world).map(|(ix, _)| ix.clone())
    }

    fn far_file(&mut self, world: &str, path: &str) -> Result<Vec<u8>, String> {
        self.served += 1;
        self.far
            .get(world)
            .and_then(|(_, f)| f.get(path).cloned())
            .ok_or_else(|| format!("no far file {path}"))
    }
}

/// A store in memory (tests; the browser until R-4).
#[derive(Debug, Default, Clone)]
pub struct MemoryRegionStore {
    pub chunks: BTreeMap<String, Vec<u8>>,
    pub record: Option<Vec<u8>>,
    pub free: Option<u64>,
}

impl RegionStore for MemoryRegionStore {
    fn has(&self, key: &str) -> bool {
        self.chunks.contains_key(key)
    }
    fn put(&mut self, key: &str, bytes: &[u8]) -> Result<(), String> {
        if let Some(f) = &mut self.free {
            if *f < bytes.len() as u64 {
                return Err("the disk is full".into());
            }
            *f -= bytes.len() as u64;
        }
        self.chunks.insert(key.into(), bytes.to_vec());
        Ok(())
    }
    fn remove(&mut self, key: &str) {
        if let Some(b) = self.chunks.remove(key)
            && let Some(f) = &mut self.free
        {
            *f += b.len() as u64;
        }
    }
    fn load_record(&self) -> Option<Vec<u8>> {
        self.record.clone()
    }
    fn save_record(&mut self, bytes: &[u8]) -> Result<(), String> {
        self.record = Some(bytes.to_vec());
        Ok(())
    }
    fn free_bytes(&self) -> Option<u64> {
        self.free
    }
}

#[cfg(test)]
mod tests;
