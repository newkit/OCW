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
//! checked against the version's signed root when it was opened). Reading
//! is synchronous: [`TileFeed::around`] returns when the tiles are in the
//! maps; a rider crossing into a new tile waits for one ring of tiles
//! (a few ms each from a local disk).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use ocw_world::grid::files::TileEntry;
use ocw_world::junction::JunctionSet;
use ocw_world::network::TileFeed;
use ocw_world::package::{StreamedPackage, Tile, TileKey};
use ocw_world::{WorldPackage, ground, leaves, obstacles, road_feel, woods};

use super::file::GridSpec;
use crate::{LoadError, LoadOptions, LoadedWorld};

/// The tiles within this many rings of a rider's tile are active (their
/// maps filled): 1 – everything a rider reads lies within metres of them.
pub const ACTIVE_RING: i32 = 1;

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
}

/// A grid zone loaded lean (see the module).
pub struct LeanGrid {
    name: String,
    tile_size_m: f64,
    base_url: String,
    index: BTreeMap<TileKey, TileEntry>,
    details: bool,
    parts: LeanParts,
    /// Each tile's graph edges and the junction surfaces, made once: the
    /// street lamps of a tile are placed with them.
    tile_edges: HashMap<TileKey, Vec<u32>>,
    junctions: Option<JunctionSet>,
    state: Mutex<State>,
}

struct State {
    streamed: StreamedPackage,
    loaded: BTreeMap<TileKey, Tile>,
    active: BTreeSet<TileKey>,
    /// Tiles a [`TileFeed::cover`] asked for since the last `around`.
    covered: BTreeSet<TileKey>,
    failed: BTreeSet<TileKey>,
    stats: LeanStats,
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
    let (world, opened) = super::file::grid_base(g, opts)?;
    let err = |e: String| LoadError::Package(g.index.clone(), e);
    let index: BTreeMap<TileKey, TileEntry> = opened
        .zone
        .tile_keys()
        .map_err(err)?
        .into_iter()
        .map(|(k, t)| (k, t.clone()))
        .collect();
    let streamed = opened.base.package;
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
    let lean = LeanGrid {
        name: g.spec(),
        tile_size_m: size,
        base_url: opened.base_url.clone(),
        index,
        details,
        parts: LeanParts {
            obstacles,
            road_feel,
            leaves,
            ground,
            woods,
        },
        tile_edges,
        junctions,
        state: Mutex::new(State {
            streamed,
            loaded: BTreeMap::new(),
            active: BTreeSet::new(),
            covered: BTreeSet::new(),
            failed: BTreeSet::new(),
            stats: LeanStats::default(),
        }),
    };
    Ok((world, Arc::new(lean)))
}

impl LeanGrid {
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
            for (key, read) in self.read_files(&missing) {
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
        }
        st.active = active;
        st.stats.resident = st.loaded.len();
        st.stats.peak_resident = st.stats.peak_resident.max(st.loaded.len());
        st.stats.active = st.active.len();
        self.fill_maps(st);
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

    /// The tile of checked `bytes`, as [`super::file::load_grid`] makes it.
    fn decode(
        &self,
        streamed: &mut StreamedPackage,
        key: TileKey,
        bytes: &[u8],
    ) -> Result<Tile, String> {
        if self.details {
            return streamed.arrive_tile(bytes);
        }
        let (_, one) = ocw_world::grid::files::read_tile(bytes)?;
        one.tiles
            .into_values()
            .next()
            .ok_or_else(|| format!("tile file without tile {key:?}"))
    }

    /// The maps of the riders' physics for the active tiles.
    fn fill_maps(&self, st: &State) {
        let active: Vec<TileKey> = st.active.iter().copied().collect();
        let tiles_of = |keys: &mut dyn Iterator<Item = &TileKey>| -> Vec<Tile> {
            keys.filter_map(|k| st.loaded.get(k).cloned()).collect()
        };
        // The active tiles with the per-tile parts of their ring: what a
        // tile's map entry reads, as in the whole zone.
        let pkg = st.streamed.package(tiles_of(&mut active.iter()));
        let p = &self.parts;
        p.ground.retain(|k| pkg.tiles.contains_key(&k));
        p.ground.add_package_tiles(&pkg);
        p.road_feel.retain(|k| pkg.tiles.contains_key(&k));
        for t in pkg.tiles.values() {
            if !p.road_feel.has_tile(t.key) {
                p.road_feel.add_tile(t);
            }
        }
        p.obstacles.sync_streamed_details(&pkg);
        p.leaves.sync_streamed(&pkg);
        // The street lamps and the trees off the road look at the ring's
        // tiles too: the package of every tile in memory (asked only for
        // the active ones).
        let wide = Arc::new(st.streamed.package(tiles_of(&mut st.loaded.keys())));
        let none: &[u32] = &[];
        p.obstacles.sync_streamed_lamps(&active, |key| {
            let edges = ocw_world::lamps::ring_edges(key, |k| {
                self.tile_edges.get(&k).map_or(none, Vec::as_slice)
            });
            let space =
                ocw_world::lamps::LampSpace::new(&wide, key, &edges, self.junctions.as_ref());
            ocw_world::lamps::tile_lamps(&wide, key, &space)
        });
        if let Some(w) = &p.woods {
            w.set_package(wide.clone());
        }
    }
}

impl TileFeed for LeanGrid {
    fn around(&self, places: &[[f64; 2]]) {
        let mut st = self.lock();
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
