//! The road network a bot process rides on a streamed world (spec 4.7.4
//! *The browser's lean grid ride*, 4.7.5 E2): a grid zone opened lean –
//! only the graph blocks around the start – and grown and dropped around
//! the process's riders as they ride, like the browser's lean ride. One
//! world per process, shared by all its riders (an `Arc<RoadNetwork>`),
//! so a bot stays small: no tiles, no far level, no per-tile maps (the
//! riders' prediction rides the road graph; the server's corrections
//! cover what the tiles would add).
//!
//! The blocks are read off the riders' loop by a reader thread, from the
//! version's files on this computer or from the files site (checked
//! against the zone's index or the signed block manifests).

use std::collections::BTreeSet;
use std::sync::Arc;
use std::sync::mpsc;
use std::time::Instant;

use ocw_world::RoadNetwork;
use ocw_world::grid::feed::BlockFeed;
use ocw_world::grid::part::GraphPart;
use ocw_world::package::StreamedPackage;
use ocw_worldstore::stream::file::{LeanBlocks, LeanOpened, OpenParams};
use ocw_worldstore::stream::grid::LeanZone;

/// How often the world looks at the riders for blocks to read or drop (s).
pub const BLOCK_CHECK_S: f64 = 3.0;
/// Most graph blocks a bot process holds: more than a browser's six – a
/// process's riders spread over the roads – and far fewer than a server's.
pub const BOT_MAX_BLOCKS: usize = 16;

/// Where the world comes from.
#[derive(Debug, Clone)]
pub enum WorldSource {
    /// A grid version on this computer (`DIR[#ZONE]`, `…/root.json`,
    /// `…/grid.json`), unsigned allowed with `allow_unsigned`.
    Local { spec: String, allow_unsigned: bool },
    /// The earth on a files site (`https://…/worlds/earth/root.json#LAT,LON`),
    /// or the grid a server names (`https://…/<version>/root.json#ZONE`).
    Http {
        root_url: String,
        /// Extra hosts the blocks may come from (the join info's).
        extra_hosts: Vec<String>,
        /// The chunk and meta cache (a fresh folder per run is fine).
        cache_dir: std::path::PathBuf,
        trust_dev_root: bool,
    },
}

/// What the world did (the report).
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct WorldStats {
    pub name: String,
    pub open_ms: f64,
    /// Graph blocks held now, the most at once, read and dropped since the
    /// start, and the zone's.
    pub blocks: usize,
    pub peak_blocks: usize,
    pub block_loads: u64,
    pub block_drops: u64,
    pub block_failures: u64,
    pub zone_blocks: usize,
    /// The network's live edges now.
    pub edges: usize,
}

/// A lean streamed world (see the module).
pub struct BotWorld {
    zone: LeanZone,
    part: GraphPart,
    package: StreamedPackage,
    net: Arc<RoadNetwork>,
    feed: BlockFeed,
    asked: BTreeSet<usize>,
    last_check_s: f64,
    to_reader: mpsc::Sender<usize>,
    from_reader: mpsc::Receiver<(usize, Result<Vec<u8>, String>)>,
    stats: WorldStats,
}

impl BotWorld {
    /// Opens `source` lean around `near` (package metres; `None`: the
    /// middle of the zone).
    pub fn open(source: &WorldSource, near: Option<[f64; 2]>) -> Result<Self, String> {
        let started = Instant::now();
        let params = OpenParams {
            far_spacing_m: None,
            far_batch: 64,
        };
        let opened: LeanOpened = match source {
            WorldSource::Local {
                spec,
                allow_unsigned,
            } => {
                let g = ocw_worldstore::stream::file::grid_spec(spec)
                    .ok_or_else(|| format!("{spec}: not a grid version (DIR[#ZONE])"))?;
                let trust = trust_config(false).trust_store()?;
                let opts = ocw_worldstore::LoadOptions {
                    allow_unsigned: *allow_unsigned,
                    ..ocw_worldstore::LoadOptions::new(
                        trust,
                        ocw_worldstore::WorldCache::new(g.dir.join(".ocw-bot-cache")),
                    )
                };
                ocw_worldstore::stream::file::open_grid_lean(&g, &opts, params, near, &mut |_| {})
                    .map_err(|e| e.to_string())?
            }
            WorldSource::Http {
                root_url,
                extra_hosts,
                cache_dir,
                trust_dev_root,
            } => {
                use ocw_worldstore::http::{HostList, HttpConfig, HttpRangeFetch};
                let hosts = HostList::builtin().with_extra(&extra_hosts.join(","));
                let opts = ocw_worldstore::stream::file::HttpOpen {
                    trust: trust_config(*trust_dev_root).trust_store()?,
                    now_unix_s: ocw_worldstore::now_unix_s(),
                    cache_dir: cache_dir.clone(),
                    cache_budget: 256 << 20,
                    pinned: None,
                    http: HttpRangeFetch::new(HttpConfig {
                        hosts,
                        ..HttpConfig::default()
                    }),
                };
                ocw_worldstore::stream::file::open_grid_http_lean(
                    root_url,
                    opts,
                    params,
                    near,
                    &mut |_| {},
                )?
            }
        };
        Self::from_opened(opened, started)
    }

    fn from_opened(opened: LeanOpened, started: Instant) -> Result<Self, String> {
        let LeanOpened {
            opened,
            part,
            blocks,
        } = opened;
        let zone = blocks.zone.clone();
        // Only the base's package is kept: the tile stream, its driver and
        // the far level go (a bot draws nothing).
        let package = opened.base.package;
        let net = Arc::new(network_of(&package, &part)?);
        let (to_reader, from_reader) = reader(blocks);
        let held = part.blocks().len();
        let stats = WorldStats {
            name: package.base().name.clone(),
            open_ms: started.elapsed().as_secs_f64() * 1000.0,
            blocks: held,
            peak_blocks: held,
            zone_blocks: zone.zone.blocks.len(),
            edges: live_edges(&net),
            ..Default::default()
        };
        Ok(Self {
            zone,
            part,
            package,
            net,
            feed: BlockFeed::new(BOT_MAX_BLOCKS),
            asked: BTreeSet::new(),
            last_check_s: f64::NEG_INFINITY,
            to_reader,
            from_reader,
            stats,
        })
    }

    /// The network the riders ride now.
    pub fn network(&self) -> &Arc<RoadNetwork> {
        &self.net
    }

    pub fn stats(&self) -> WorldStats {
        self.stats.clone()
    }

    /// One look at the riders (`riders`: where they are, package metres;
    /// `in_use`: the edges their paths are on – their blocks stay): asks
    /// for the blocks near them, drops those nobody is near (every
    /// [`BLOCK_CHECK_S`]), joins the blocks that came. Returns the grown
    /// network when it changed (every index the riders' paths hold kept).
    pub fn update(
        &mut self,
        now_s: f64,
        riders: &[[f64; 2]],
        in_use: BTreeSet<usize>,
    ) -> Option<Arc<RoadNetwork>> {
        let mut gone = Vec::new();
        if now_s - self.last_check_s >= BLOCK_CHECK_S && !riders.is_empty() {
            self.last_check_s = now_s;
            let pinned = self.part.blocks_of_edges(in_use);
            let (want, drop) = self.zone.plan(
                &mut self.feed,
                now_s,
                &self.part,
                &self.asked,
                riders,
                &[],
                &pinned,
            );
            gone = drop;
            for i in want {
                if self.asked.insert(i) {
                    let _ = self.to_reader.send(i);
                }
            }
        }
        let mut bytes = Vec::new();
        while let Ok((i, got)) = self.from_reader.try_recv() {
            self.asked.remove(&i);
            match got {
                Ok(b) => bytes.push(b),
                Err(e) => {
                    self.stats.block_failures += 1;
                    tracing::warn!("graph block {}: {e}", self.zone.zone.blocks[i].name);
                }
            }
        }
        if bytes.is_empty() && gone.is_empty() {
            return None;
        }
        let mut changed = false;
        if !gone.is_empty() {
            match ocw_world::grid::assemble::drop_part_blocks(
                &mut self.part,
                &mut self.package,
                &gone,
            ) {
                Ok((_, d)) => {
                    changed |= d;
                    self.stats.block_drops += gone.len() as u64;
                }
                Err(e) => tracing::warn!("graph blocks not dropped: {e}"),
            }
        }
        if !bytes.is_empty() {
            match self.zone.read(&bytes) {
                Ok(blocks) => {
                    let n = blocks.len() as u64;
                    match ocw_world::grid::assemble::grow_part_into(
                        &mut self.part,
                        &mut self.package,
                        blocks,
                    ) {
                        Ok((_, grew)) => {
                            changed |= grew;
                            self.stats.block_loads += n;
                        }
                        Err(e) => tracing::warn!("graph blocks not joined: {e}"),
                    }
                }
                Err(e) => tracing::warn!("graph blocks not read: {e}"),
            }
        }
        if !changed {
            return None;
        }
        let graph = self.package.base().graph.clone()?;
        let net = Arc::new(
            self.net
                .regrown(graph, self.package.base())
                .with_wire_numbering(Some(Arc::new(self.part.numbering().clone()))),
        );
        self.net = net.clone();
        self.stats.blocks = self.part.blocks().len();
        self.stats.peak_blocks = self.stats.peak_blocks.max(self.stats.blocks);
        self.stats.edges = live_edges(&net);
        Some(net)
    }
}

/// The trust of a bot's world: the built-in roots (development roots in
/// debug builds or with `trust_dev_root`), no user keys (a bot runs with
/// a fresh configuration).
fn trust_config(trust_dev_root: bool) -> ocw_worldstore::trust::TrustConfig {
    ocw_worldstore::trust::TrustConfig {
        dev_roots: cfg!(debug_assertions) || trust_dev_root,
        roots_dir: None,
        user_keys_file: None,
        session_keys: false,
        ..ocw_worldstore::trust::TrustConfig::for_build()
    }
}

/// The road network of the lean base: the junction rules and traffic
/// rules of the base, the zone's wire numbering (what Hello and the turn
/// intents name).
fn network_of(package: &StreamedPackage, part: &GraphPart) -> Result<RoadNetwork, String> {
    let base = package.base();
    let graph = base
        .graph
        .clone()
        .ok_or("the streamed world has no road graph")?;
    Ok(RoadNetwork::new(graph)
        .with_package_name(base.name.clone())
        .with_package_junctions(base)
        .with_traffic_of(base)
        .with_wire_numbering(Some(Arc::new(part.numbering().clone()))))
}

fn live_edges(net: &RoadNetwork) -> usize {
    net.graph()
        .edges
        .iter()
        .filter(|e| !e.is_tombstone())
        .count()
}

type ReaderEnds = (
    mpsc::Sender<usize>,
    mpsc::Receiver<(usize, Result<Vec<u8>, String>)>,
);

/// The block reader thread: block places in, checked bytes out; it ends
/// when the world is dropped.
fn reader(blocks: LeanBlocks) -> ReaderEnds {
    let (to, jobs) = mpsc::channel::<usize>();
    let (done, from) = mpsc::channel();
    std::thread::Builder::new()
        .name("ocw-bot-blocks".into())
        .spawn(move || {
            for i in jobs {
                let got = blocks.get(i).map(|(b, _)| b);
                if done.send((i, got)).is_err() {
                    break;
                }
            }
        })
        .expect("block reader thread");
    (to, from)
}
