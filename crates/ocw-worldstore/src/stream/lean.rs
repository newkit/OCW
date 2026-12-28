//! The server's lean world load of a grid zone (spec 4.7.4 *The server's
//! lean world load*): the game server keeps the zone's graph blocks – the
//! road network, routes, junction surfaces, traffic rules – and reads the
//! 1 km tiles from the version's files only around its riders, like an
//! app streams them; tiles nobody is near are dropped again.
//!
//! What the riders' physics reads per tile – the ground, the damaged
//! roads, the leaves, the obstacles (buildings, railings, `OBST`, street
//! lamp poles) and the trees off the road – lives in the maps of the
//! [`LeanParts`] the network is built with; [`LeanGrid`] (the network's
//! [`TileFeed`]) fills them for the *active* tiles: the tiles within
//! [`ACTIVE_RING`] of a rider (kept while one is within one ring more).
//! The ring around the active tiles is read too, so every active tile's
//! map entries are made exactly as from the whole zone (a tile's
//! buildings reach into the next one, a lamp's space looks at the
//! neighbours): a ride on a lean world is the ride on the whole zone, bit
//! for bit (`services/server/tests/lean_grid.rs`).
//!
//! Every tile is checked against its SHA-256 in the zone's index (itself
//! checked against the version's signed root when it was opened).
//! **Reading is a prefetch (spec 4.7.5 E2):** a reader thread reads and
//! checks the tiles one ring beyond those the maps need ([`PREFETCH_RING`])
//! while the riders are still a kilometre away, so [`TileFeed::around`]
//! finds them read and only decodes them; a tile not read in time is read
//! at once (counted in [`LeanStats::stalls`]: the game loop waited for a
//! file).
//!
//! **Graph blocks around the riders (spec 4.7.5 E2, `OCWBLK03` zones):**
//! the zone opens with all its blocks (the start is chosen on the whole
//! graph, as before), then the blocks no rider has been within 10 km of
//! for 2 minutes are dropped and those within 4 km of a rider read again
//! by the reader thread ([`ocw_world::grid::feed::BlockFeed`], at most
//! [`ocw_world::grid::feed::SERVER_MAX_BLOCKS`]); a block a rider's path,
//! the start or a route room's route is on stays. [`TileFeed::regrow`]
//! gives the game server the network on the changed graph (every live
//! index kept: [`ocw_world::grid::part::GraphPart`]). A free-ride room
//! loads no block beyond 150 km of its start, a route room none beyond its
//! route's corridor (W5 (c), [`LeanGrid::set_bound`]).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, mpsc};

use ocw_world::grid::GridBlock;
use ocw_world::grid::assemble::PartBlock;
use ocw_world::grid::feed::{BlockFeed, RoomBound, SERVER_MAX_BLOCKS};
use ocw_world::grid::files::{TileEntry, ZoneEntry};
use ocw_world::grid::part::GraphPart;
use ocw_world::junction::JunctionSet;
use ocw_world::network::TileFeed;
use ocw_world::package::{StreamedPackage, Tile, TileKey};
use ocw_world::{WorldPackage, ground, leaves, obstacles, road_feel, woods};

use super::file::GridSpec;
use crate::{LoadError, LoadOptions, LoadedWorld};

/// The tiles within this many rings of a rider's tile are active (their
/// maps filled): 1 – everything a rider reads lies within metres of them.
pub const ACTIVE_RING: i32 = 1;
/// The tiles within this many rings of a rider's tile are read ahead by the
/// reader thread (one ring beyond the active tiles' neighbours: spec 4.7.5
/// E2, no file read on the game loop while a rider rides on).
pub const PREFETCH_RING: i32 = ACTIVE_RING + 2;
/// How often the block feed looks at the riders (s of session time).
pub const BLOCK_CHECK_S: f64 = 3.0;
/// The roads at a place are known when every graph block within this of it
/// is held (m; [`TileFeed::has_roads_at`]).
pub const ROADS_AT_M: f64 = 500.0;

/// The maps of the riders' physics a lean world fills (shared with the
/// [`ocw_world::RoadNetwork`] built with them).
#[derive(Debug, Clone)]
pub struct LeanParts {
    pub obstacles: Arc<obstacles::WorldObstacles>,
    pub road_feel: Arc<road_feel::RoadFeelMap>,
    pub leaves: Arc<leaves::LeafMap>,
    pub ground: Arc<ground::GroundMap>,
    pub woods: Option<Arc<woods::Woods>>,
}

/// What the lean world did (the server's log, the tests).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LeanStats {
    /// Tiles read from their files so far.
    pub loads: u64,
    /// Tiles dropped so far.
    pub drops: u64,
    /// Time spent reading and decoding tiles (ms).
    pub load_ms: f64,
    /// Tiles in memory now, and the most there were.
    pub resident: usize,
    pub peak_resident: usize,
    /// Active tiles now (in the maps).
    pub active: usize,
    /// Tiles whose file could not be read or failed its check.
    pub failed: u64,
    /// Tiles the reader thread read ahead, and those the game loop had to
    /// read itself because they were not read in time (spec 4.7.5 E2).
    pub prefetched: u64,
    pub stalls: u64,
    /// Graph blocks held now and the most there were, read again and
    /// dropped so far, and the time joining them took (ms; spec 4.7.5 E2).
    pub blocks: usize,
    pub peak_blocks: usize,
    pub block_loads: u64,
    pub block_drops: u64,
    pub block_ms: f64,
    /// Riders outside the room's bound now (W5 (c)).
    pub out_of_bound: usize,
}

/// A grid zone loaded lean (see the module).
pub struct LeanGrid {
    /// The part's wire numbering when the zone was opened around its start
    /// (the network is built with it; a whole zone's has none).
    wire: Option<Arc<ocw_world::grid::part::WireNumbering>>,
    name: String,
    tile_size_m: f64,
    files: Arc<Files>,
    index: BTreeMap<TileKey, TileEntry>,
    parts: LeanParts,
    /// The reader thread (tiles ahead, graph blocks).
    reader: Reader,
    state: Mutex<State>,
}

/// What the reader thread reads from: the version's files.
struct Files {
    base_url: String,
    index: BTreeMap<TileKey, TileEntry>,
    details: bool,
    zone: ZoneEntry,
}

enum Job {
    Tile(TileKey),
    Block(usize),
}

enum Done {
    Tile(TileKey, Result<Vec<u8>, String>),
    Block(usize, Box<Result<PartBlock, String>>),
}

/// The reader thread's ends (it ends when the grid is dropped).
struct Reader {
    jobs: Mutex<mpsc::Sender<Job>>,
    done: Mutex<mpsc::Receiver<Done>>,
}

impl Reader {
    fn start(files: Arc<Files>) -> Self {
        let (jobs, rx) = mpsc::channel::<Job>();
        let (tx, done) = mpsc::channel::<Done>();
        let spawned = std::thread::Builder::new()
            .name("ocw-lean-reader".into())
            .spawn(move || {
                while let Ok(job) = rx.recv() {
                    let out = match job {
                        Job::Tile(k) => Done::Tile(k, files.read_file(k)),
                        Job::Block(i) => Done::Block(i, Box::new(files.read_block(i))),
                    };
                    if tx.send(out).is_err() {
                        break;
                    }
                }
            });
        if let Err(e) = spawned {
            eprintln!("warning: lean world: no reader thread ({e}): tiles are read when needed");
        }
        Self {
            jobs: Mutex::new(jobs),
            done: Mutex::new(done),
        }
    }

    fn ask(&self, job: Job) -> bool {
        self.jobs
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .send(job)
            .is_ok()
    }

    fn take(&self) -> Vec<Done> {
        self.done
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .try_iter()
            .collect()
    }
}

struct State {
    streamed: StreamedPackage,
    loaded: BTreeMap<TileKey, Tile>,
    active: BTreeSet<TileKey>,
    /// Tiles a [`TileFeed::cover`] asked for since the last `around`.
    covered: BTreeSet<TileKey>,
    failed: BTreeSet<TileKey>,
    /// Tiles asked of the reader, and those it read (checked bytes).
    reading: BTreeSet<TileKey>,
    read: HashMap<TileKey, Result<Vec<u8>, String>>,
    /// Each tile's graph edges and the junction surfaces, made again when
    /// the graph changes: the street lamps of a tile are placed with them.
    tile_edges: HashMap<TileKey, Vec<u32>>,
    junctions: Option<JunctionSet>,
    /// The graph blocks around the riders (`OCWBLK03` zones).
    blocks: Option<Blocks>,
    stats: LeanStats,
}

/// The block feed of a lean zone (spec 4.7.5 E2).
struct Blocks {
    frame: ocw_world::geo::UtmFrame,
    names: Vec<Option<GridBlock>>,
    part: GraphPart,
    feed: BlockFeed,
    /// Places in the zone's list asked of the reader.
    asked: BTreeSet<usize>,
    arrived: Vec<PartBlock>,
    last_s: f64,
}

impl std::fmt::Debug for LeanGrid {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LeanGrid")
            .field("name", &self.name)
            .field("tiles", &self.index.len())
            .field("stats", &self.stats())
            .finish()
    }
}

/// Opens grid zone `g` lean: its root, index and graph blocks checked and
/// joined as [`super::file::load_grid`] does, no tile read yet. The
/// world's package is the zone's skeleton (graph, routes, places); the
/// network's base parts come from [`LeanGrid::with_base`].
pub fn open_lean_grid(
    g: &GridSpec,
    opts: &LoadOptions,
) -> Result<(LoadedWorld, Arc<LeanGrid>), LoadError> {
    open_lean_grid_at(g, opts, None)
}

/// [`open_lean_grid`] from a start place known before the load (spec
/// 4.7.5 E2 part 2: `--start`, a room's `start`, a globe pick): only the
/// graph blocks within [`ocw_world::grid::feed::KEEP_REACH_M`] of `at` are
/// read (an `OCWBLK03` zone; any other is read whole), the rest as the
/// riders near them. `None`: the whole zone first, then dropped.
pub fn open_lean_grid_at(
    g: &GridSpec,
    opts: &LoadOptions,
    at: Option<super::grid::LeanAt>,
) -> Result<(LoadedWorld, Arc<LeanGrid>), LoadError> {
    let err = |e: String| LoadError::Package(g.index.clone(), e);
    let near = match at {
        Some(at) => {
            let (opened, zone, part) = super::file::now(super::grid::open_lean_at(
                &super::file::LocalFiles::default(),
                &g.spec(),
                &super::file::local_index_params(opts),
                None::<&super::MemoryStore>,
                None,
                at,
                ocw_world::grid::feed::KEEP_REACH_M,
                &mut |_| {},
            ))
            .map_err(err)?;
            // Only a zone of keyed blocks drops and reads blocks again.
            (part.is_keyed() && zone.zone.block_km() == 8).then_some((opened, part))
        }
        None => None,
    };
    let lean_open = near.is_some();
    let (world, opened, part) = match near {
        Some((opened, part)) => {
            let world = super::file::grid_world(&g.index, &opened)?;
            (world, opened, Some(part))
        }
        None => super::file::grid_base_with_part(g, opts, true, &mut |_| {})?,
    };
    let wire = part
        .as_ref()
        .filter(|_| lean_open)
        .map(|p| Arc::new(p.numbering().clone()));
    let index: BTreeMap<TileKey, TileEntry> = opened
        .zone
        .tile_keys()
        .map_err(err)?
        .into_iter()
        .map(|(k, t)| (k, t.clone()))
        .collect();
    let mut streamed = opened.base.package;
    // The traffic rules block by block only: they go with the blocks.
    streamed.slim_traffic();
    let details = streamed.carries_tile_details();
    let base = streamed.base();
    let obstacles = Arc::new(
        obstacles::WorldObstacles::from_streamed_base(base).with_streamed_details(details),
    );
    let road_feel = Arc::new(road_feel::RoadFeelMap::new(base.tile_size_m));
    let ground = Arc::new(ground::GroundMap::new(base.tile_size_m, base.samples));
    let woods = (streamed.land_use().is_some() || details)
        .then(|| Arc::new(woods::Woods::empty(base.tile_size_m)));
    let leaves = Arc::new(
        leaves::LeafMap::from_streamed(base, streamed.land_use()).with_streamed_tiles(details),
    );
    let size = f64::from(base.tile_size_m);
    let tile_edges = base
        .graph
        .as_deref()
        .map(|gr| ocw_world::junction::section::tile_edges(gr, size))
        .unwrap_or_default();
    let junctions = base.graph.as_deref().map(|gr| {
        JunctionSet::with_index(gr, base.junctions.as_ref().and_then(|j| j.index_for(gr)))
    });
    let frame = opened.zone.frame().map_err(err)?;
    let blocks = part.map(|part| {
        let names = opened
            .zone
            .blocks
            .iter()
            .map(|b| GridBlock::parse(&b.name))
            .collect();
        Blocks {
            frame,
            names,
            part,
            feed: BlockFeed::new(SERVER_MAX_BLOCKS),
            asked: BTreeSet::new(),
            arrived: Vec::new(),
            last_s: f64::NEG_INFINITY,
        }
    });
    let held = blocks.as_ref().map_or(0, |b| b.part.blocks().len());
    let files = Arc::new(Files {
        base_url: opened.base_url.clone(),
        index: index.clone(),
        details,
        zone: opened.zone.clone(),
    });
    let lean = LeanGrid {
        wire,
        name: g.spec(),
        tile_size_m: size,
        reader: Reader::start(files.clone()),
        files,
        index,
        parts: LeanParts {
            obstacles,
            road_feel,
            leaves,
            ground,
            woods,
        },
        state: Mutex::new(State {
            streamed,
            loaded: BTreeMap::new(),
            active: BTreeSet::new(),
            covered: BTreeSet::new(),
            failed: BTreeSet::new(),
            reading: BTreeSet::new(),
            read: HashMap::new(),
            tile_edges,
            junctions,
            blocks,
            stats: LeanStats {
                blocks: held,
                peak_blocks: held,
                ..LeanStats::default()
            },
        }),
    };
    Ok((world, Arc::new(lean)))
}

impl Files {
    fn read_file(&self, key: TileKey) -> Result<Vec<u8>, String> {
        use std::io::{Read, Seek, SeekFrom};
        let t = self.index.get(&key).ok_or("not in the zone")?;
        let path = PathBuf::from(format!("{}{}", self.base_url, t.path));
        let shown = path.display();
        if !self.details {
            let bytes = std::fs::read(&path).map_err(|e| format!("{shown}: {e}"))?;
            if ocw_world::manifest::sha256(&bytes) != t.sha256 {
                return Err(format!("{shown}: SHA-256 does not match the index"));
            }
            return Ok(bytes);
        }
        let p = t.stream.ok_or("no stream part in the index")?;
        let mut f = std::fs::File::open(&path).map_err(|e| format!("{shown}: {e}"))?;
        f.seek(SeekFrom::Start(p.offset))
            .map_err(|e| format!("{shown}: {e}"))?;
        let mut bytes = vec![0; p.size as usize];
        f.read_exact(&mut bytes)
            .map_err(|e| format!("{shown}: tile file truncated ({e})"))?;
        if ocw_world::manifest::sha256(&bytes) != p.sha256 {
            return Err(format!("{shown}: SHA-256 does not match the index"));
        }
        Ok(bytes)
    }

    /// Graph block `i` of the zone, read, checked against its SHA-256 in
    /// the index and decoded (off the game loop).
    fn read_block(&self, i: usize) -> Result<PartBlock, String> {
        let b = self
            .zone
            .blocks
            .get(i)
            .ok_or_else(|| format!("no graph block {i}"))?;
        let path = PathBuf::from(format!("{}{}", self.base_url, b.path));
        let bytes = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        if ocw_world::manifest::sha256(&bytes) != b.sha256 || bytes.len() as u64 != b.size {
            return Err(format!(
                "{}: SHA-256 does not match the index",
                path.display()
            ));
        }
        ocw_world::grid::assemble::read_part_block(&self.zone, &bytes)
    }
}

impl LeanGrid {
    /// The wire's naming of the zone's graph when it was opened around
    /// its start (spec 4.7.5 E2 part 2; `None`: opened whole).
    pub fn wire_numbering(&self) -> Option<Arc<ocw_world::grid::part::WireNumbering>> {
        self.wire.clone()
    }

    /// The maps to build the network with.
    pub fn parts(&self) -> &LeanParts {
        &self.parts
    }

    /// `f` of the zone's base (graph, junction index, traffic rules …;
    /// without tiles and per-tile parts).
    pub fn with_base<T>(&self, f: impl FnOnce(&WorldPackage) -> T) -> T {
        f(self.lock().streamed.base())
    }

    /// The zone's tiles (all of them, resident or not).
    pub fn tile_count(&self) -> usize {
        self.index.len()
    }

    /// What it did so far.
    pub fn stats(&self) -> LeanStats {
        self.lock().stats.clone()
    }

    /// The graph blocks held now (spec 4.7.5 E2; empty for a zone of
    /// older blocks, which are all held).
    pub fn blocks(&self) -> Vec<GridBlock> {
        self.lock()
            .blocks
            .as_ref()
            .map(|b| b.part.blocks().iter().copied().collect())
            .unwrap_or_default()
    }

    /// The room's bound (spec 4.7.5 W5 (c)): no block beyond it is read,
    /// riders beyond it are counted ([`LeanStats::out_of_bound`]).
    pub fn set_bound(&self, bound: RoomBound) {
        if let Some(b) = self.lock().blocks.as_mut() {
            b.feed.bound = bound;
        }
    }

    /// Keeps the block feed only when the network is ridden on the zone's
    /// own graph (`graph`: the same roads in the same slots); a graph
    /// joined with neighbours keeps all its blocks.
    pub fn keep_blocks_if_ridden_on(&self, graph: &ocw_world::graph::RoadGraph) {
        let mut st = self.lock();
        let fits = st.streamed.base().graph.as_deref().is_some_and(|g| {
            g.edges.len() == graph.edges.len() && g.vertices.len() == graph.vertices.len()
        });
        if !fits && st.blocks.take().is_some() {
            eprintln!(
                "warning: lean world {}: the network is not the zone's own graph: all its blocks stay",
                self.name
            );
        }
    }

    /// The block rules (tests: a shorter wait, another bound of blocks).
    pub fn set_block_rules(&self, drop_after_s: f64, max_blocks: usize) {
        if let Some(b) = self.lock().blocks.as_mut() {
            b.feed.drop_after_s = drop_after_s;
            b.feed.max_blocks = max_blocks.max(1);
        }
    }

    /// One line on the blocks and tiles held (the server's log).
    pub fn status_line(&self) -> String {
        let st = self.stats();
        format!(
            "lean world {}: road blocks {} (peak {}, {} read again, {} dropped), tiles {} resident (peak {}), {} read ahead, {} read on the game loop, {} riders out of the room's bound",
            self.name,
            st.blocks,
            st.peak_blocks,
            st.block_loads,
            st.block_drops,
            st.resident,
            st.peak_resident,
            st.prefetched,
            st.stalls,
            st.out_of_bound
        )
    }

    /// Takes what the reader thread finished: read tiles, decoded blocks.
    fn collect(&self, st: &mut State) {
        for d in self.reader.take() {
            match d {
                Done::Tile(k, r) => {
                    st.reading.remove(&k);
                    st.read.insert(k, r);
                    st.stats.prefetched += 1;
                }
                Done::Block(i, r) => {
                    let Some(b) = st.blocks.as_mut() else {
                        continue;
                    };
                    b.asked.remove(&i);
                    match *r {
                        Ok(pb) => b.arrived.push(pb),
                        Err(e) => {
                            eprintln!("warning: lean world {}: graph block {i}: {e}", self.name)
                        }
                    }
                }
            }
        }
    }

    /// Asks the reader for the tiles within [`PREFETCH_RING`] of `mine`
    /// not in memory, read or asked for; forgets read tiles beyond it.
    fn prefetch(&self, st: &mut State, mine: &BTreeSet<TileKey>) {
        let ahead = self.ring_of(mine, PREFETCH_RING);
        st.read.retain(|k, _| ahead.contains(k));
        for k in ahead {
            if st.loaded.contains_key(&k)
                || st.reading.contains(&k)
                || st.read.contains_key(&k)
                || st.failed.contains(&k)
            {
                continue;
            }
            if self.reader.ask(Job::Tile(k)) {
                st.reading.insert(k);
            }
        }
    }

    /// The active tiles now (those in the maps).
    pub fn active(&self) -> Vec<TileKey> {
        self.lock().active.iter().copied().collect()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// The zone's tiles within `ring` of any of `keys`.
    fn ring_of<'a>(
        &self,
        keys: impl IntoIterator<Item = &'a TileKey>,
        ring: i32,
    ) -> BTreeSet<TileKey> {
        let mut out = BTreeSet::new();
        for k in keys {
            for dz in -ring..=ring {
                for dx in -ring..=ring {
                    let n = TileKey {
                        x: k.x + dx,
                        z: k.z + dz,
                    };
                    if self.index.contains_key(&n) {
                        out.insert(n);
                    }
                }
            }
        }
        out
    }

    /// The tiles of the places (any tile key, in the zone or not).
    fn tiles_of(&self, places: &[[f64; 2]]) -> BTreeSet<TileKey> {
        places
            .iter()
            .filter(|p| p[0].is_finite() && p[1].is_finite())
            .map(|p| TileKey::containing(*p, self.tile_size_m))
            .collect()
    }

    /// Brings the active tiles to `active`: the ring around them read,
    /// the other tiles dropped, the maps filled for exactly `active`.
    fn apply(&self, st: &mut State, active: BTreeSet<TileKey>) {
        if active == st.active {
            return;
        }
        // A rare change of active tiles can take much longer than a game
        // tick. Time it here, including when every file was prefetched.
        #[cfg(feature = "ocw-diagnostics")]
        let mut trace = ocw_diagnostics::attached().map(|rec| {
            let now = std::time::Instant::now();
            (rec, now, now, BTreeMap::new(), st.stats.clone())
        });
        #[cfg(feature = "ocw-diagnostics")]
        let mut mark = |name: &'static str| {
            if let Some((_, _, last, times, _)) = &mut trace {
                let now = std::time::Instant::now();
                times.insert(name, now.duration_since(*last).as_micros());
                *last = now;
            }
        };
        #[cfg(not(feature = "ocw-diagnostics"))]
        let mut mark = |_: &'static str| {};
        let need = self.ring_of(&active, 1);
        // Drop what is not needed any more.
        let gone: Vec<TileKey> = st
            .loaded
            .keys()
            .filter(|k| !need.contains(k))
            .copied()
            .collect();
        for k in gone {
            st.loaded.remove(&k);
            st.streamed.drop_tile_details(k);
            st.stats.drops += 1;
        }
        // Read what is missing (the files in parallel, decoded in turn:
        // the details join the shared base).
        let missing: Vec<TileKey> = need
            .iter()
            .filter(|k| !st.loaded.contains_key(k) && !st.failed.contains(k))
            .copied()
            .collect();
        if !missing.is_empty() {
            let t0 = std::time::Instant::now();
            // Read ahead by the reader thread where it was in time; the
            // rest now (the game loop waits: a stall).
            let mut reads = Vec::with_capacity(missing.len());
            let mut late = Vec::new();
            for k in missing {
                match st.read.remove(&k) {
                    Some(r) => reads.push((k, r)),
                    None => late.push(k),
                }
            }
            st.stats.stalls += late.len() as u64;
            mark("plan and evict");
            reads.extend(self.read_files(&late));
            mark("read missing files");
            for (key, read) in reads {
                match read.and_then(|bytes| self.decode(&mut st.streamed, key, &bytes)) {
                    Ok(tile) => {
                        st.loaded.insert(key, tile);
                        st.stats.loads += 1;
                    }
                    Err(e) => {
                        eprintln!("warning: lean world {}: tile {key:?}: {e}", self.name);
                        st.failed.insert(key);
                        st.stats.failed += 1;
                    }
                }
            }
            st.stats.load_ms += t0.elapsed().as_secs_f64() * 1000.0;
            mark("decode tiles");
        } else {
            mark("plan and evict");
        }
        st.active = active;
        st.stats.resident = st.loaded.len();
        st.stats.peak_resident = st.stats.peak_resident.max(st.loaded.len());
        st.stats.active = st.active.len();
        self.fill_maps(st, &mut mark);
        mark("release");
        #[cfg(feature = "ocw-diagnostics")]
        if let Some((rec, start, end, times, before)) = trace {
            rec.event(
                "tile_change",
                serde_json::json!({
                    "elapsed_us": end.duration_since(start).as_micros(),
                    "phase_us": times, "active": st.stats.active, "resident": st.stats.resident,
                    "loaded": st.stats.loads - before.loads, "dropped": st.stats.drops - before.drops,
                    "late": st.stats.stalls - before.stalls, "failed": st.stats.failed - before.failed,
                }),
            );
        }
    }

    /// Each missing tile's bytes: the stream part (record and details)
    /// when the tiles carry their details, else the whole file; checked.
    fn read_files(&self, keys: &[TileKey]) -> Vec<(TileKey, Result<Vec<u8>, String>)> {
        let threads = std::thread::available_parallelism()
            .map_or(4, |n| n.get())
            .clamp(1, 8);
        let chunk = keys.len().div_ceil(threads).max(1);
        std::thread::scope(|s| {
            let parts: Vec<_> = keys
                .chunks(chunk)
                .map(|part| {
                    s.spawn(move || {
                        part.iter()
                            .map(|k| (*k, self.read_file(*k)))
                            .collect::<Vec<_>>()
                    })
                })
                .collect();
            parts
                .into_iter()
                .flat_map(|h| h.join().unwrap_or_default())
                .collect()
        })
    }

    fn read_file(&self, key: TileKey) -> Result<Vec<u8>, String> {
        self.files.read_file(key)
    }

    /// The tile of checked `bytes`, as [`super::file::load_grid`] makes it.
    fn decode(
        &self,
        streamed: &mut StreamedPackage,
        key: TileKey,
        bytes: &[u8],
    ) -> Result<Tile, String> {
        if self.files.details {
            return streamed.arrive_tile(bytes);
        }
        let (_, one) = ocw_world::grid::files::read_tile(bytes)?;
        ocw_world::grid::files::same_grid(&one, streamed.head.samples)?;
        one.tiles
            .into_values()
            .next()
            .ok_or_else(|| format!("tile file without tile {key:?}"))
    }

    /// The maps of the riders' physics for the active tiles.
    fn fill_maps(&self, st: &State, mut mark: impl FnMut(&'static str)) {
        let active: Vec<TileKey> = st.active.iter().copied().collect();
        let tiles_of = |keys: &mut dyn Iterator<Item = &TileKey>| -> Vec<Tile> {
            keys.filter_map(|k| st.loaded.get(k).cloned()).collect()
        };
        // The active tiles with the per-tile parts of their ring: what a
        // tile's map entry reads, as in the whole zone.
        let pkg = st.streamed.package(tiles_of(&mut active.iter()));
        mark("assemble active tiles");
        let p = &self.parts;
        p.ground.retain(|k| pkg.tiles.contains_key(&k));
        p.ground.add_package_tiles(&pkg);
        p.road_feel.retain(|k| pkg.tiles.contains_key(&k));
        for t in pkg.tiles.values() {
            if !p.road_feel.has_tile(t.key) {
                p.road_feel.add_tile(t);
            }
        }
        mark("ground and road feel");
        p.obstacles.sync_streamed_details(&pkg);
        p.leaves.sync_streamed(&pkg);
        mark("obstacles and leaves");
        // The street lamps and the trees off the road look at the ring's
        // tiles too: the package of every tile in memory (asked only for
        // the active ones).
        let wide = Arc::new(st.streamed.package(tiles_of(&mut st.loaded.keys())));
        mark("assemble surrounding tiles");
        let none: &[u32] = &[];
        p.obstacles.sync_streamed_lamps(&active, |key| {
            let edges = ocw_world::lamps::ring_edges(key, |k| {
                st.tile_edges.get(&k).map_or(none, Vec::as_slice)
            });
            let space = ocw_world::lamps::LampSpace::new(&wide, key, &edges, st.junctions.as_ref());
            ocw_world::lamps::tile_lamps(&wide, key, &space)
        });
        mark("street lamps");
        if let Some(w) = &p.woods {
            w.set_package(wide.clone());
        }
        mark("woods");
    }
}

impl TileFeed for LeanGrid {
    fn around(&self, places: &[[f64; 2]]) {
        let mut st = self.lock();
        self.collect(&mut st);
        let mine = self.tiles_of(places);
        let want = self.ring_of(&mine, ACTIVE_RING);
        let hold = self.ring_of(&mine, ACTIVE_RING + 1);
        st.covered.clear();
        let active: BTreeSet<TileKey> = want
            .iter()
            .copied()
            .chain(st.active.iter().filter(|k| hold.contains(k)).copied())
            .collect();
        self.apply(&mut st, active);
        self.prefetch(&mut st, &mine);
    }

    fn set_room_bound(&self, bound: RoomBound) {
        self.set_bound(bound);
    }

    fn beyond_bound_m(&self, p: [f64; 2]) -> f64 {
        self.lock()
            .blocks
            .as_ref()
            .map_or(0.0, |b| b.feed.bound.beyond_m(p))
    }

    fn whole_order(&self) -> bool {
        // The wire's numbering is set when opened around a start.
        self.wire.is_none()
    }

    fn status_line(&self) -> Option<String> {
        Some(LeanGrid::status_line(self))
    }

    fn resident_blocks(&self) -> Vec<GridBlock> {
        self.blocks()
    }

    fn has_roads_at(&self, p: [f64; 2]) -> bool {
        let mut st = self.lock();
        let Some(b) = st.blocks.as_mut() else {
            return true;
        };
        let near = |g: &GridBlock| {
            let (lo, hi) = g.rect_in(&b.frame);
            let dx = (lo[0] - p[0]).max(p[0] - hi[0]).max(0.0);
            let dz = (lo[1] - p[1]).max(p[1] - hi[1]).max(0.0);
            dx.hypot(dz) <= ROADS_AT_M && b.feed.bound.allows_rect(lo, hi)
        };
        let missing: Vec<usize> = (0..b.names.len())
            .filter(|&i| b.names[i].is_some_and(|g| near(&g) && !b.part.has(&g)))
            .collect();
        if missing.iter().any(|i| !b.asked.contains(i)) {
            // Asked for at the next look, which is the next tick's.
            b.last_s = f64::NEG_INFINITY;
        }
        missing.is_empty()
    }

    fn regrow(
        &self,
        now_s: f64,
        places: &[[f64; 2]],
        in_use: &BTreeSet<usize>,
        net: &ocw_world::RoadNetwork,
    ) -> Option<ocw_world::RoadNetwork> {
        let mut st = self.lock();
        self.collect(&mut st);
        let st = &mut *st;
        let b = st.blocks.as_mut()?;
        let mut drop = Vec::new();
        if now_s - b.last_s >= BLOCK_CHECK_S {
            b.last_s = now_s;
            let pinned = b.part.blocks_of_edges(in_use.iter().copied());
            let zone: Vec<GridBlock> = b.names.iter().flatten().copied().collect();
            let mut held = b.part.blocks().clone();
            held.extend(
                b.asked
                    .iter()
                    .filter_map(|&i| b.names.get(i).copied().flatten()),
            );
            held.extend(b.arrived.iter().map(|p| p.block));
            let plan = b
                .feed
                .plan(now_s, &b.frame, &zone, &held, places, &[], &pinned);
            st.stats.out_of_bound = places.iter().filter(|p| !b.feed.bound.allows(**p)).count();
            for want in plan.want {
                if let Some(i) = b.names.iter().position(|n| *n == Some(want))
                    && self.reader.ask(Job::Block(i))
                {
                    b.asked.insert(i);
                }
            }
            drop = plan.drop.into_iter().filter(|g| b.part.has(g)).collect();
        }
        if drop.is_empty() && b.arrived.is_empty() {
            return None;
        }
        let t0 = std::time::Instant::now();
        let mut changed = false;
        if !drop.is_empty() {
            match ocw_world::grid::assemble::drop_part_blocks(&mut b.part, &mut st.streamed, &drop)
            {
                Ok((_, d)) => {
                    changed |= d;
                    st.stats.block_drops += drop.len() as u64;
                }
                Err(e) => eprintln!("warning: lean world {}: blocks not dropped: {e}", self.name),
            }
        }
        let arrived = std::mem::take(&mut b.arrived);
        let n = arrived.len() as u64;
        match ocw_world::grid::assemble::grow_part_into(&mut b.part, &mut st.streamed, arrived) {
            Ok((_, grew)) => {
                changed |= grew;
                st.stats.block_loads += n;
            }
            Err(e) => eprintln!("warning: lean world {}: blocks not joined: {e}", self.name),
        }
        st.stats.blocks = b.part.blocks().len();
        st.stats.peak_blocks = st.stats.peak_blocks.max(st.stats.blocks);
        if !changed {
            return None;
        }
        let numbering = Arc::new(b.part.numbering().clone());
        let base = st.streamed.base();
        let graph = base.graph.clone()?;
        st.tile_edges = ocw_world::junction::section::tile_edges(&graph, self.tile_size_m);
        st.junctions = Some(JunctionSet::with_index(
            &graph,
            base.junctions.as_ref().and_then(|j| j.index_for(&graph)),
        ));
        let next = net
            .regrown(graph, base)
            .with_wire_numbering(Some(numbering));
        st.stats.block_ms += t0.elapsed().as_secs_f64() * 1000.0;
        Some(next)
    }

    fn cover(&self, lo: [f64; 2], hi: [f64; 2]) {
        if !(lo[0].is_finite() && lo[1].is_finite() && hi[0].is_finite() && hi[1].is_finite()) {
            return;
        }
        let mut st = self.lock();
        let (a, b) = (
            TileKey::containing(lo, self.tile_size_m),
            TileKey::containing(hi, self.tile_size_m),
        );
        for z in a.z..=b.z {
            for x in a.x..=b.x {
                let k = TileKey { x, z };
                if self.index.contains_key(&k) {
                    st.covered.insert(k);
                }
            }
        }
        let active: BTreeSet<TileKey> = st.active.union(&st.covered).copied().collect();
        self.apply(&mut st, active);
    }

    fn resident(&self) -> Vec<TileKey> {
        self.lock().loaded.keys().copied().collect()
    }
}
