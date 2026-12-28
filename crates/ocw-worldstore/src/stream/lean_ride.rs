//! The desktop's lean grid ride (spec 4.7.5 E2 part 2): the app holds only
//! the 8 km graph blocks around its riders, by the rules of
//! [`ocw_world::grid::feed::BlockFeed`] (the browser's and the game
//! server's), at most [`DESKTOP_MAX_BLOCKS`].
//!
//! - **Off the frame:** a worker thread owns the zone's
//!   [`GraphPart`]: every [`LeanRide::step`] (every [`CHECK_S`]) it gets
//!   where the riders are and the roads in use, plans, drops the blocks no
//!   rider needs, fetches the blocks a rider nears (from the files or the
//!   site the zone was opened from, each checked against its SHA-256),
//!   decodes them, joins them into the part and makes the part's graph and
//!   junction rules. The frame only takes the result
//!   ([`LeanRide::apply`]): the new blocks' small parts absorbed into the
//!   ride's base (or, for a block back after a drop, its places and
//!   tunnels put back), the dropped blocks' places and tunnels taken out,
//!   and the network rebuilt on the new graph with every index the paths
//!   hold ([`RoadNetwork::regrown`]).
//! - **The ride never waits for a block:** the blocks within 4 km of a
//!   rider are asked for while the rider is still in the block before
//!   (a block is 8 km); the frame never reads a file.
//! - **The app's own game server** rides on the same blocks: the network
//!   carries a [`RideFeed`] (its [`TileFeed`]), whose
//!   [`TileFeed::regrow`] – called by the server's thread every tick –
//!   hands the server each new network and tells the ride where the
//!   server's riders (bots too) are and which roads their paths are on, so
//!   their blocks stay.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, mpsc};

use ocw_world::RoadNetwork;
use ocw_world::geo::UtmFrame;
use ocw_world::graph::RoadGraph;
use ocw_world::grid::GridBlock;
use ocw_world::grid::feed::BlockFeed;
pub use ocw_world::grid::feed::DESKTOP_MAX_BLOCKS;
use ocw_world::grid::part::{GraphPart, PartStats, WireNumbering};
use ocw_world::junction::section::JunctionData;
use ocw_world::network::TileFeed;
use ocw_world::package::StreamedPackage;

use super::grid::LeanZone;

/// How often the ride looks at its riders (s, as the browser's and the
/// server's block feeds).
pub const CHECK_S: f64 = 3.0;
/// A block whose fetch failed is asked for again after this long (s): a
/// files site may be back.
pub const RETRY_S: f64 = 30.0;

/// Fetches graph block `i` of the zone (its place in the zone's list):
/// the checked bytes. Called on the worker thread.
pub type BlockSource = Box<dyn Fn(usize) -> Result<Vec<u8>, String> + Send>;

/// The [`BlockSource`] of a zone opened lean
/// ([`super::file::LeanOpened::blocks`]: the same files or files site).
pub fn source_of(blocks: super::file::LeanBlocks) -> BlockSource {
    Box::new(move |i| blocks.get(i).map(|(b, _)| b))
}

/// What the worker made of one look at the riders.
pub struct Change {
    /// Blocks joined: the block, its package (the small parts), and
    /// whether it was held before (dropped and back).
    pub added: Vec<(GridBlock, StreamedPackage, bool)>,
    pub dropped: Vec<GridBlock>,
    /// The blocks held after the change.
    pub held: Vec<GridBlock>,
    pub graph: Arc<RoadGraph>,
    /// The bare network on it with its indexes (made on the worker:
    /// [`RoadNetwork::prepared`]).
    pub fresh: RoadNetwork,
    pub fingerprint: u64,
    pub junctions: Option<JunctionData>,
    pub numbering: Arc<WireNumbering>,
    /// Time the worker spent reading and joining (ms).
    pub worker_ms: f64,
}

/// The worker's answer to a look.
struct Reply {
    change: Option<Change>,
    stats: PartStats,
    failed: u64,
}

enum Job {
    Look {
        now_s: f64,
        riders: Vec<[f64; 2]>,
        in_use: BTreeSet<usize>,
    },
    Rules {
        drop_after_s: f64,
        max_blocks: usize,
    },
}

/// What the ride counted (the log, the HUD, the tests).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RideStats {
    pub part: PartStats,
    /// Network changes taken by the ride, and the most blocks held.
    pub changes: u64,
    pub peak_blocks: usize,
    /// Block fetches that failed (asked again after [`RETRY_S`]).
    pub failed: u64,
    /// The frame's part of the changes (absorbing, the network; ms): the
    /// longest one.
    pub apply_ms_max: f64,
    /// Networks the app's own game server took.
    pub server_took: u64,
}

/// A lean grid ride (see the module).
pub struct LeanRide {
    zone_blocks: usize,
    frame: UtmFrame,
    jobs: Mutex<mpsc::Sender<Job>>,
    done: Mutex<mpsc::Receiver<Reply>>,
    feed: Arc<RideFeed>,
    /// Seconds between two looks (tests: shorter).
    pub check_s: f64,
    last_s: f64,
    /// A look sent, its answer not taken yet.
    busy: bool,
    stats: RideStats,
}

impl std::fmt::Debug for LeanRide {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LeanRide")
            .field("zone_blocks", &self.zone_blocks)
            .field("stats", &self.stats)
            .finish()
    }
}

impl LeanRide {
    /// The ride on `part` (the blocks opened around the start) of `zone`,
    /// fetching the next blocks with `source`; at most `max_blocks`.
    pub fn new(
        zone: &LeanZone,
        part: GraphPart,
        source: BlockSource,
        max_blocks: usize,
    ) -> Result<Self, String> {
        let frame = zone.zone.frame()?;
        let stats = RideStats {
            part: part.stats(),
            peak_blocks: part.blocks().len(),
            ..RideStats::default()
        };
        let feed = Arc::new(RideFeed::default());
        feed.lock().line = super::progress::blocks_line(&stats.part, zone.zone.blocks.len());
        let (jobs, rx) = mpsc::channel::<Job>();
        let (tx, done) = mpsc::channel::<Reply>();
        let mut worker = Worker {
            zone: zone.clone(),
            frame,
            names: zone.grid_blocks(),
            part,
            feed: BlockFeed::new(max_blocks),
            source,
            failed: BTreeMap::new(),
            failures: 0,
        };
        std::thread::Builder::new()
            .name("ocw-lean-ride".into())
            .spawn(move || {
                while let Ok(job) = rx.recv() {
                    let reply = match job {
                        Job::Rules {
                            drop_after_s,
                            max_blocks,
                        } => {
                            worker.feed.drop_after_s = drop_after_s;
                            worker.feed.max_blocks = max_blocks.max(1);
                            continue;
                        }
                        Job::Look {
                            now_s,
                            riders,
                            in_use,
                        } => worker.look(now_s, &riders, &in_use),
                    };
                    if tx.send(reply).is_err() {
                        break;
                    }
                }
            })
            .map_err(|e| format!("no worker thread for the lean ride: {e}"))?;
        Ok(Self {
            zone_blocks: zone.zone.blocks.len(),
            frame,
            jobs: Mutex::new(jobs),
            done: Mutex::new(done),
            feed,
            check_s: CHECK_S,
            last_s: f64::NEG_INFINITY,
            busy: false,
            stats,
        })
    }

    /// The feed to put on the ride's network ([`RoadNetwork::with_tile_feed`]):
    /// the app's own game server rides on with it.
    pub fn feed(&self) -> Arc<RideFeed> {
        self.feed.clone()
    }

    /// The block rules (tests: a shorter wait, fewer blocks).
    pub fn set_rules(&self, drop_after_s: f64, max_blocks: usize) {
        let _ = self.lock_jobs().send(Job::Rules {
            drop_after_s,
            max_blocks,
        });
    }

    fn lock_jobs(&self) -> std::sync::MutexGuard<'_, mpsc::Sender<Job>> {
        self.jobs.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Only gather the client's live edges on frames that need them.
    pub fn look_due(&self, now_s: f64) -> bool {
        !self.busy && now_s - self.last_s >= self.check_s
    }

    /// Asks the worker to look at the riders when it is time (`riders`
    /// the app's places, `in_use` the roads its paths are on; the app's
    /// own server's are added). Never waits.
    pub fn step(&mut self, now_s: f64, riders: &[[f64; 2]], in_use: &BTreeSet<usize>) {
        if !self.look_due(now_s) {
            return;
        }
        self.last_s = now_s;
        let (mut places, mut used) = {
            let f = self.feed.lock();
            (f.server_places.clone(), f.server_in_use.clone())
        };
        places.extend_from_slice(riders);
        used.extend(in_use.iter().copied());
        if self
            .lock_jobs()
            .send(Job::Look {
                now_s,
                riders: places,
                in_use: used,
            })
            .is_ok()
        {
            self.busy = true;
        }
    }

    /// Bounds the ride to `radius_m` around the first rider's place as the
    /// server last told it (tests and pictures of the "too far" notice; a
    /// ride of one's own has no bound). `None` before the server's first
    /// tick.
    pub fn bound_here(&self, radius_m: f64) -> Option<[f64; 2]> {
        let centre = *self.feed.lock().server_places.first()?;
        self.feed
            .set_room_bound(ocw_world::grid::feed::RoomBound::Radius { centre, radius_m });
        Some(centre)
    }

    /// Whether a look is under way (the worker reading or joining).
    pub fn busy(&self) -> bool {
        self.busy
    }

    /// Takes what the worker made and applies it to the ride's `base`: the
    /// network on the new graph (from `net`, every index the paths hold
    /// kept), or `None` when nothing changed. Never waits.
    pub fn apply(
        &mut self,
        base: &mut StreamedPackage,
        net: &RoadNetwork,
    ) -> Option<Arc<RoadNetwork>> {
        self.apply_with(|| base, net)
    }

    /// Like [`Self::apply`], but only ask for mutable access if the worker
    /// changed the graph. [`super::resident::ResidentTiles::streamed_mut`]
    /// invalidates the renderer's copy, even when used just to poll.
    pub fn apply_with<'a>(
        &mut self,
        base: impl FnOnce() -> &'a mut StreamedPackage,
        net: &RoadNetwork,
    ) -> Option<Arc<RoadNetwork>> {
        // There is at most one outstanding Look. Rules have no reply.
        if !self.busy {
            return None;
        }
        let reply = self
            .done
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .try_recv()
            .ok()?;
        self.busy = false;
        self.stats.part = reply.stats;
        self.stats.failed = reply.failed;
        let c = reply.change?;
        let t0 = std::time::Instant::now();
        let base = base();
        for (block, pkg, again) in &c.added {
            if *again {
                base.restore_block_extras(pkg, block.rect_in(&self.frame));
            }
        }
        for (_, pkg, again) in c.added {
            if !again && let Err(e) = base.absorb(pkg) {
                eprintln!("warning: lean ride: a block's parts not absorbed: {e}");
            }
        }
        if !c.dropped.is_empty() {
            let gone: Vec<_> = c.dropped.iter().map(|b| b.rect_in(&self.frame)).collect();
            let held: Vec<_> = c.held.iter().map(|b| b.rect_in(&self.frame)).collect();
            base.drop_block_extras(&gone, &held, &c.graph);
        }
        base.set_part_graph(c.graph, c.fingerprint, c.junctions);
        let next = Arc::new(
            net.regrown_on(c.fresh, base.base())
                .with_wire_numbering(Some(c.numbering)),
        );
        self.stats.changes += 1;
        self.stats.peak_blocks = self.stats.peak_blocks.max(self.stats.part.blocks);
        self.stats.apply_ms_max = self
            .stats
            .apply_ms_max
            .max(t0.elapsed().as_secs_f64() * 1000.0);
        let mut f = self.feed.lock();
        f.latest = Some(next.clone());
        f.generation += 1;
        f.line = super::progress::blocks_line(&self.stats.part, self.zone_blocks);
        self.stats.server_took = f.server_took;
        Some(next)
    }

    /// What the ride counted.
    pub fn stats(&self) -> RideStats {
        let mut s = self.stats.clone();
        s.server_took = self.feed.lock().server_took;
        s
    }

    /// The HUD's line: "road blocks 3 of 168 (5 dropped), 12 MB" (the
    /// browser's, [`super::progress::blocks_line`]).
    pub fn blocks_line(&self) -> String {
        super::progress::blocks_line(&self.stats.part, self.zone_blocks)
    }

    /// The zone's blocks.
    pub fn zone_blocks(&self) -> usize {
        self.zone_blocks
    }
}

/// The worker thread's side.
struct Worker {
    zone: LeanZone,
    frame: UtmFrame,
    names: Vec<Option<GridBlock>>,
    part: GraphPart,
    feed: BlockFeed,
    source: BlockSource,
    /// Blocks whose fetch failed, and when (s).
    failed: BTreeMap<GridBlock, f64>,
    failures: u64,
}

impl Worker {
    fn look(&mut self, now_s: f64, riders: &[[f64; 2]], in_use: &BTreeSet<usize>) -> Reply {
        let t0 = std::time::Instant::now();
        let pinned = self.part.blocks_of_edges(in_use.iter().copied());
        let zone: Vec<GridBlock> = self.names.iter().flatten().copied().collect();
        self.failed.retain(|_, at| now_s - *at < RETRY_S);
        // A block that failed lately counts as held (not asked again yet).
        let mut held = self.part.blocks().clone();
        held.extend(self.failed.keys().copied());
        let plan = self
            .feed
            .plan(now_s, &self.frame, &zone, &held, riders, &[], &pinned);
        let mut dropped = Vec::new();
        let drop: Vec<GridBlock> = plan
            .drop
            .iter()
            .filter(|b| self.part.has(b))
            .copied()
            .collect();
        for b in &drop {
            match self.part.drop_block(b) {
                Ok(true) => dropped.push(*b),
                Ok(false) => {}
                Err(e) => eprintln!("warning: lean ride: block {} not dropped: {e}", b.name()),
            }
        }
        let mut added = Vec::new();
        for b in &plan.want {
            let Some(i) = self.names.iter().position(|n| n.as_ref() == Some(b)) else {
                continue;
            };
            let got = (self.source)(i).and_then(|bytes| {
                ocw_world::grid::assemble::read_part_block(&self.zone.zone, &bytes)
            });
            let pb = match got {
                Ok(pb) if pb.details => Err(format!(
                    "block {}: carries its tiles' details (OCWBLK01): a lean ride needs newer blocks",
                    b.name()
                )),
                other => other,
            };
            let pb = match pb {
                Ok(pb) => pb,
                Err(e) => {
                    eprintln!("warning: lean ride: graph block {}: {e}", b.name());
                    self.failed.insert(*b, now_s);
                    self.failures += 1;
                    continue;
                }
            };
            let again = self.part.was_loaded(&pb.block);
            match self.part.add(pb.block, &pb.graph, pb.junctions) {
                Ok(true) => {
                    self.part.set_identity(self.zone.zone.road_identity());
                    added.push((pb.block, pb.package, again));
                }
                Ok(false) => {}
                Err(e) => {
                    eprintln!("warning: lean ride: graph block {}: {e}", b.name());
                    self.failed.insert(*b, now_s);
                    self.failures += 1;
                }
            }
        }
        let change = (!added.is_empty() || !dropped.is_empty()).then(|| {
            let g = self.part.graph();
            let fp = g.fingerprint();
            let junctions = self.part.junctions(&g, fp);
            Change {
                fresh: RoadNetwork::prepared(g.clone()),
                added,
                dropped,
                held: self.part.blocks().iter().copied().collect(),
                graph: g,
                fingerprint: fp,
                junctions,
                numbering: Arc::new(self.part.numbering().clone()),
                worker_ms: t0.elapsed().as_secs_f64() * 1000.0,
            }
        });
        Reply {
            change,
            stats: self.part.stats(),
            failed: self.failures,
        }
    }
}

/// The lean ride's [`TileFeed`] on the ride's network (see the module):
/// the app's own game server takes each new network from it and tells
/// the ride where its riders are.
#[derive(Debug, Default)]
pub struct RideFeed {
    state: Mutex<FeedState>,
}

#[derive(Debug, Default)]
struct FeedState {
    latest: Option<Arc<RoadNetwork>>,
    generation: u64,
    /// The generation the server has.
    served: u64,
    server_took: u64,
    server_places: Vec<[f64; 2]>,
    server_in_use: BTreeSet<usize>,
    line: String,
    /// The room's bound (tests and pictures: a ride of one's own has
    /// none; spec 4.7.5 E2 part 2 "too far").
    bound: ocw_world::grid::feed::RoomBound,
}

impl RideFeed {
    fn lock(&self) -> std::sync::MutexGuard<'_, FeedState> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }
}

impl TileFeed for RideFeed {
    fn whole_order(&self) -> bool {
        false
    }

    /// The tiles come with the app's own stream (the frame's residency).
    fn around(&self, _places: &[[f64; 2]]) {}

    fn cover(&self, _lo: [f64; 2], _hi: [f64; 2]) {}

    fn resident(&self) -> Vec<ocw_world::TileKey> {
        Vec::new()
    }

    fn regrow(
        &self,
        _now_s: f64,
        places: &[[f64; 2]],
        in_use: &BTreeSet<usize>,
        _net: &RoadNetwork,
    ) -> Option<RoadNetwork> {
        let mut f = self.lock();
        f.server_places = places.to_vec();
        f.server_in_use = in_use.clone();
        if f.generation > f.served {
            f.served = f.generation;
            let next = f.latest.as_deref().cloned();
            if next.is_some() {
                f.server_took += 1;
            }
            return next;
        }
        None
    }

    fn set_room_bound(&self, bound: ocw_world::grid::feed::RoomBound) {
        self.lock().bound = bound;
    }

    fn beyond_bound_m(&self, p: [f64; 2]) -> f64 {
        self.lock().bound.beyond_m(p)
    }

    fn status_line(&self) -> Option<String> {
        Some(format!("lean ride: {}", self.lock().line))
    }
}

#[cfg(test)]
mod tests;
