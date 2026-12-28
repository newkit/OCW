//! The streamed world on the desktop (spec 4.7.4 S-1, = 4.7.3 K1b): the
//! home package is not decoded whole any more. `ocw_worldstore::stream::
//! file` opens it – the base (road graph, routes, the package-wide
//! sections) decoded, every chunk verified, the coarse far level of every
//! tile built once – and a background thread serves the tiles; this is
//! the Bevy glue, the same model as the browser's (`apps/web/src/world.rs`,
//! Phase 10 B2):
//!
//! - **at the start** ([`start`], on the thread that prepares the ride)
//!   the fetch ring around the start (3 km) and the corridor of the first
//!   5 km of the road ahead are loaded before the ride begins (4.7.4 Q6);
//! - **while riding** ([`stream_world`], each frame, never waiting) the
//!   arrived tiles are decoded into the resident set, the residency is
//!   planned around the rider every [`PLAN_INTERVAL_S`] with the road
//!   ahead ([`ocw_worldstore::stream::schedule`]: a route's corridor, or
//!   every exit of the next junctions for 5 km or 10 minutes), tiles
//!   beyond the keep radius or over the [`TILE_BUDGET_BYTES`] are dropped,
//!   and the renderer, the ride's road feel, ground, trees and street
//!   lamps get the resident tiles near the rider ([`ocw_ui::world_stream`],
//!   shared with the browser);
//! - [`StreamStats`] counts the frames whose rider stood on a tile that
//!   was not there (the regression check of the principle "nothing ridden
//!   or drawn is waited for": it must stay 0).
//!
//! `--whole-world` decodes the whole package as before (comparisons).
//!
//! **From a files site (spec 4.7.4 S-2):** `--world https://…/manifest.json`
//! (or a local test server's `http://127.0.0.1:…`) streams the package by
//! range requests ([`open_url`]): the signed manifest checked first, the
//! chunks into the cache on disk (`<world cache>/stream`, at most
//! `world.cache_gb`, the oldest first; the downloaded regions pinned and
//! read first). The whole route's corridor is prefetched into that cache
//! behind the near tiles ([`ocw_worldstore::stream::schedule::prefetch_chunks`]).
//! When the site cannot be reached the ride goes on in what is cached:
//! the HUD says "Offline – the world is cached for 8.4 km ahead", the road
//! network offers no exit beyond the cached tiles and a route turns at
//! their edge ([`ocw_world::cached_area`]); back online, all of it is
//! lifted.

use std::collections::BTreeSet;
use std::sync::Arc;

use bevy::prelude::*;
use ocw_render::RideView;
use ocw_render::package::PackageWorld;
use ocw_world::package::TileKey;
use ocw_world::{RoadNetwork, WorldPackage};
use ocw_worldstore::stream::driver::is_offline_error;
use ocw_worldstore::stream::file::{OpenParams, OpenedPackage, TileService};
use ocw_worldstore::stream::lean_ride::LeanRide;
use ocw_worldstore::stream::resident::{Residency, ResidentTiles};
use ocw_worldstore::stream::schedule::{CORRIDOR_M, STEP_M, corridor_tiles, junction_fan};

use crate::ride::progress;

/// Seconds between residency plans while riding.
pub const PLAN_INTERVAL_S: f64 = 0.25;
/// Seconds between two updates of the renderer's package.
pub const PUBLISH_INTERVAL_S: f64 = 1.0;
/// Seconds between two computations of the road ahead.
pub const AHEAD_INTERVAL_S: f64 = 1.0;
/// Seconds between the streaming lines in the log.
pub const LOG_INTERVAL_S: f64 = 10.0;
/// The desktop's memory budget of decoded tiles (spec 4.7.4 S-1): about
/// 1,700 settled tiles – the 121 of the keep radius and the corridor of
/// the road ahead fit many times; with the base, the far level and the
/// renderer the desktop stays within the 2 GB of 15.
pub const TILE_BUDGET_BYTES: u64 = 256 << 20;
/// The ride starts when the corridor of this much road ahead is resident
/// (spec 4.7.4 Q6: the first 5 km; m).
pub const START_AHEAD_M: f64 = ocw_worldstore::stream::schedule::START_AHEAD_M;
/// The start waits at most this long for its tiles (s).
pub const START_TIMEOUT_S: f64 = 120.0;

/// The desktop's residency: 3 km around the rider (the fetch ring), 5 km
/// kept (spec 4.7.4 *Prefetch* 2, 4), [`TILE_BUDGET_BYTES`].
pub fn desktop_residency() -> Residency {
    Residency {
        fetch_radius: 3,
        keep_radius: 5,
        budget_bytes: TILE_BUDGET_BYTES,
    }
}

/// What the streaming counted (logs, tests).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StreamStats {
    /// Frames ridden.
    pub frames: u64,
    /// Frames when the drawn world lacked the rider's indexed tile.
    /// During flight the stream can leave the parked rider behind.
    pub frames_missing: u64,
    /// Packages handed to the renderer.
    pub published: u64,
}

/// The home package streamed from its file.
#[derive(Resource)]
pub struct DesktopStream {
    pub resident: Arc<ResidentTiles>,
    /// One immutable resident view being copied on the task pool. The
    /// tile service keeps receiving arrivals while this holds a reader.
    /// With how long it waited for the pool and how long the copy took.
    view_task: Option<bevy::tasks::Task<(WorldPackage, [std::time::Duration; 2])>>,
    service: TileService,
    net: Option<Arc<RoadNetwork>>,
    road_feel: Option<Arc<ocw_world::road_feel::RoadFeelMap>>,
    ground: Option<Arc<ocw_world::ground::GroundMap>>,
    obstacles: Option<Arc<ocw_world::obstacles::WorldObstacles>>,
    woods: Option<Arc<ocw_world::woods::Woods>>,
    lamp_pkg: Option<Arc<WorldPackage>>,
    /// Tiles that failed (not asked for again).
    pub failed: BTreeSet<TileKey>,
    ahead: Vec<TileKey>,
    /// A free ride's road ahead being walked on the task pool, and how
    /// many walks were started.
    ahead_task: Option<bevy::tasks::Task<Vec<TileKey>>>,
    ahead_walks: u32,
    last_plan_s: f64,
    last_publish_s: f64,
    last_ahead_s: f64,
    last_log_s: f64,
    /// [`PLAN_INTERVAL_S`], [`PUBLISH_INTERVAL_S`], [`AHEAD_INTERVAL_S`]
    /// (tests ride faster than real time).
    pub intervals_s: [f64; 3],
    pub stats: StreamStats,
    /// The neighbouring packages of the world set, streamed the same way
    /// when the rider comes near them (index: member; 0 is the home).
    neighbours: Vec<Neighbour>,
    neighbour_specs: Option<Arc<NeighbourSpecs>>,
    last_nb_publish_s: f64,
    /// Chunk index → tile (the offline area from the cached chunks).
    chunk_tiles: std::collections::BTreeMap<usize, TileKey>,
    /// Streamed from a files site (spec 4.7.4 S-2): what is prefetched
    /// into the disk cache, and the offline state.
    pub remote: Option<RemoteState>,
    /// A lean grid ride (spec 4.7.5 E2 part 2): the graph blocks around
    /// the riders, loaded and dropped off the frame.
    pub lean: Option<LeanRide>,
}

/// A world streamed from a files site (spec 4.7.4 S-2).
#[derive(Debug, Clone, Default)]
pub struct RemoteState {
    /// Chunks of the route's corridor queued for the disk cache.
    pub prefetch_chunks: usize,
    /// They wait for the ride's first frame.
    pub prefetch: Vec<usize>,
    /// The HUD's note while offline ("Offline – the world is cached for
    /// 8.4 km ahead").
    pub note: Option<String>,
    /// Since when (app s) the site cannot be reached.
    pub offline_since: Option<f64>,
    /// Tiles on the device when it went offline (cache and memory).
    pub cached_tiles: usize,
    /// When (app s) the note was last written to the log.
    pub note_logged_s: Option<f64>,
}

/// A neighbouring package (spec 2.2.2) streamed from its file.
enum Neighbour {
    /// Not near: only its skeleton is joined.
    Idle,
    /// Being opened on a thread (its base and far level).
    Opening(std::thread::JoinHandle<Result<OpenedPackage, String>>),
    Streaming(Box<MemberStream>),
}

/// A neighbour's resident tiles.
struct MemberStream {
    resident: ResidentTiles,
    service: TileService,
}

/// How to open the neighbours again (from the `Neighbourhood`).
pub struct NeighbourSpecs {
    pub specs: Vec<String>,
    pub identities: Vec<ocw_world::PackageIdentity>,
    pub opts: ocw_worldstore::LoadOptions,
}

/// The ride's parts that follow the streamed tiles.
pub struct RideParts {
    /// The whole route (home metres), prefetched from a files site.
    pub route_points: Vec<[f64; 2]>,
    pub net: Option<Arc<RoadNetwork>>,
    pub road_feel: Option<Arc<ocw_world::road_feel::RoadFeelMap>>,
    pub ground: Option<Arc<ocw_world::ground::GroundMap>>,
    pub obstacles: Option<Arc<ocw_world::obstacles::WorldObstacles>>,
    pub woods: Option<Arc<ocw_world::woods::Woods>>,
}

/// Whether `--world` names a package on a files site.
pub fn is_url(spec: &str) -> bool {
    spec.starts_with("https://") || spec.starts_with("http://")
}

/// The route list of a grid version from its signed root alone (spec
/// 4.7.4 *The route list in the root*): a files site's (the hosts this
/// app may fetch worlds from, the root kept in the stream cache) or a
/// path on this computer. Blocking: run it off the frame.
pub fn grid_root_routes(
    args: &crate::Args,
    spec: &str,
) -> Result<ocw_worldstore::stream::grid::RootRoutes, String> {
    use ocw_worldstore::http::{HttpConfig, HttpRangeFetch};
    use ocw_worldstore::stream::disk::{RegionChunks, STREAM_DIR, budget_of_gb};
    let opts = crate::worlds::load_options(args)?;
    let hosts = ocw_client::public::world_hosts(&args.world_extra_hosts);
    if is_url(spec) {
        hosts.check(spec)?;
    }
    let root = opts.cache.root().to_path_buf();
    ocw_worldstore::stream::file::grid_root_routes(
        spec,
        ocw_worldstore::stream::file::HttpOpen {
            trust: opts.trust.clone(),
            now_unix_s: opts.now_unix_s,
            cache_dir: root.join(STREAM_DIR),
            cache_budget: budget_of_gb(args.world_cache_gb as i64),
            pinned: Some(Arc::new(RegionChunks::in_cache(&root))),
            http: HttpRangeFetch::new(HttpConfig {
                hosts,
                ..HttpConfig::default()
            }),
        },
    )
}

/// The Change world globe's graph blocks (spec 3.2.1 *Start point on the
/// globe*): fetched on a thread each, from the hosts this app may fetch
/// worlds from, checked and kept in the stream cache like a ride's (a
/// ride from there finds them); a block no longer under the view when its
/// thread starts is skipped.
pub struct GlobeBlocksNative(Arc<ocw_worldstore::stream::file::GlobeBlocksHttp>);

impl GlobeBlocksNative {
    pub fn new(args: &crate::Args) -> Result<Self, String> {
        use ocw_worldstore::http::{HttpConfig, HttpRangeFetch};
        use ocw_worldstore::stream::disk::{RegionChunks, STREAM_DIR, budget_of_gb};
        let opts = crate::worlds::load_options(args)?;
        let hosts = ocw_client::public::world_hosts(&args.world_extra_hosts);
        let root = opts.cache.root().to_path_buf();
        Ok(Self(Arc::new(
            ocw_worldstore::stream::file::GlobeBlocksHttp::new(
                ocw_worldstore::stream::file::HttpOpen {
                    trust: opts.trust.clone(),
                    now_unix_s: opts.now_unix_s,
                    cache_dir: root.join(STREAM_DIR),
                    cache_budget: budget_of_gb(args.world_cache_gb as i64),
                    pinned: Some(Arc::new(RegionChunks::in_cache(&root))),
                    http: HttpRangeFetch::new(HttpConfig {
                        hosts,
                        ..HttpConfig::default()
                    }),
                },
                args.allow_unsigned,
            ),
        )))
    }
}

/// The world files kept on this device, as a ride reads them (spec 3.2.8
/// stage 6, *Offline*).
pub fn on_device(
    args: &crate::Args,
) -> Result<ocw_worldstore::stream::on_device::OnDevice, String> {
    use ocw_worldstore::stream::disk::{RegionChunks, STREAM_DIR};
    let opts = crate::worlds::load_options(args)?;
    let root = opts.cache.root().to_path_buf();
    Ok(ocw_worldstore::stream::on_device::OnDevice::new(
        opts.trust.clone(),
        opts.now_unix_s,
        root.join(STREAM_DIR),
        Some(Arc::new(RegionChunks::in_cache(&root))),
    ))
}

impl ocw_ui::globe_roads::BlockFetch for GlobeBlocksNative {
    fn request(
        &self,
        ask: ocw_worldstore::globe_blocks::BlockAsk,
        jobs: ocw_worldstore::globe_blocks::BlockJobs,
    ) {
        let src = self.0.clone();
        let spawned = std::thread::Builder::new()
            .name("ocw-globe-block".into())
            .spawn({
                let jobs = jobs.clone();
                let ask = ask.clone();
                move || {
                    if !jobs.wanted(&ask.key) {
                        return;
                    }
                    let got = src.lines(&ask);
                    jobs.put(ask.key, got);
                }
            });
        if let Err(e) = spawned {
            jobs.put(ask.key, Err(format!("cannot start: {e}")));
        }
    }

    fn route(&self, ask: ocw_ui::globe_roads::RouteAsk, to: ocw_ui::globe_roads::RouteInbox) {
        let put = |to: &ocw_ui::globe_roads::RouteInbox, got| {
            if let Ok(mut g) = to.lock() {
                *g = Some(got);
            }
        };
        let src = self.0.clone();
        let spawned = std::thread::Builder::new()
            .name("ocw-globe-route".into())
            .spawn({
                let to = to.clone();
                move || put(&to, src.route(&ask.spec, &ask.name, &ask.block))
            });
        if let Err(e) = spawned {
            put(&to, Err(format!("cannot start: {e}")));
        }
    }
}

/// Imports the GPX text `gpx_text` onto the grid worlds `specs` (spec 2.7
/// *GPX routes for hosted rides*: only the graph blocks the track crosses
/// are fetched, kept in the stream cache like a ride's): the first spec
/// that holds the track (the current grid first). Returns the import and
/// the spec of the grid it was matched on. Blocking (a few blocks from a
/// files site).
pub fn import_gpx_on_grids(
    args: &crate::Args,
    specs: &[String],
    gpx_text: &str,
    opts: &ocw_world::gpx_import::ImportOptions,
    on_block: &mut dyn FnMut(&ocw_worldstore::stream::grid::BlockProgress),
) -> Result<(ocw_worldstore::stream::grid::gpx::GridGpxImport, String), String> {
    use ocw_worldstore::http::{HttpConfig, HttpRangeFetch};
    use ocw_worldstore::stream::disk::{RegionChunks, STREAM_DIR, budget_of_gb};
    let opts_l = crate::worlds::load_options(args)?;
    let hosts = ocw_client::public::world_hosts(&args.world_extra_hosts);
    // A files site this app may not fetch worlds from is left out.
    let specs: Vec<String> = specs
        .iter()
        .filter(|s| !is_url(s) || hosts.check(s).is_ok())
        .cloned()
        .collect();
    let root = opts_l.cache.root().to_path_buf();
    let http = specs
        .iter()
        .any(|s| is_url(s))
        .then(|| ocw_worldstore::stream::file::HttpOpen {
            trust: opts_l.trust.clone(),
            now_unix_s: opts_l.now_unix_s,
            cache_dir: root.join(STREAM_DIR),
            cache_budget: budget_of_gb(args.world_cache_gb as i64),
            pinned: Some(Arc::new(RegionChunks::in_cache(&root))),
            http: HttpRangeFetch::new(HttpConfig {
                hosts,
                ..HttpConfig::default()
            }),
        });
    ocw_worldstore::stream::file::import_gpx_grid(&specs, &opts_l, http, gpx_text, opts, on_block)
}

/// Opens the package at `url` on a files site (spec 4.7.4 S-2).
pub fn open_url(args: &crate::Args, url: &str) -> Result<OpenedPackage, String> {
    use ocw_worldstore::http::{HttpConfig, HttpRangeFetch};
    use ocw_worldstore::stream::disk::{RegionChunks, STREAM_DIR, budget_of_gb};
    let opts = crate::worlds::load_options(args)?;
    let hosts = ocw_client::public::world_hosts(&args.world_extra_hosts);
    hosts.check(url)?;
    let root = opts.cache.root().to_path_buf();
    let http = ocw_worldstore::stream::file::HttpOpen {
        trust: opts.trust.clone(),
        now_unix_s: opts.now_unix_s,
        cache_dir: root.join(STREAM_DIR),
        cache_budget: budget_of_gb(args.world_cache_gb as i64),
        pinned: Some(Arc::new(RegionChunks::in_cache(&root))),
        http: HttpRangeFetch::new(HttpConfig {
            hosts,
            ..progress::http()
        }),
    };
    let params = OpenParams {
        far_spacing_m: crate::worlds::far_level_spacing(args, url),
        ..OpenParams::default()
    };
    progress::step("reading the map's index");
    // A grid version on the files site (spec 4.7.4 S-3e): `…/grid/latest`
    // (pinned for this ride) or `…/grid/<version>/root.json`.
    let o = if ocw_worldstore::stream::grid::is_grid_url(url) {
        {
            // The loading line both apps show (BlockProgress::line): on
            // the console and in the log, every few blocks and at the end.
            let mut shown = 0usize;
            let o =
                ocw_worldstore::stream::file::open_grid_http(url, http, params, None, &mut |b| {
                    progress::blocks(b);
                    if b.done == b.wanted.len() || b.done >= shown + 4 || b.done == 0 {
                        shown = b.done;
                        let line = b.line();
                        info!("{line}");
                        println!("{line}");
                    }
                })?;
            info!("Preparing the roads …");
            println!("Preparing the roads …");
            progress::go_on()?;
            o
        }
    } else {
        ocw_worldstore::stream::file::open_http(url, "", http, params)?
    };
    let line = ocw_worldstore::stream::file::describe(&o);
    info!("world package {line}");
    println!("world package {line}");
    Ok(o)
}

/// `spec` names a grid version (on a files site or this computer).
fn is_grid(spec: &str) -> bool {
    if is_url(spec) {
        ocw_worldstore::stream::grid::is_grid_url(spec)
    } else {
        ocw_worldstore::stream::file::grid_spec(spec).is_some()
    }
}

/// `--world` as a free ride from `--start-at` opens it: an earth reads only
/// the land around the place its spec names (else around its default
/// start), so the start goes into the spec (spec 3.2.1 *A place alone is a
/// free ride there*). `None`: as given.
pub fn spec_at_start(args: &crate::Args) -> Option<String> {
    let spec = args.world.as_deref()?;
    let (lat, lon) = args.start_at?;
    (args.free_ride
        && args.start.is_none()
        && !args.graph_route()
        && args.route_file.is_none()
        && args.server.is_none()
        && is_grid(spec))
    .then(|| ocw_worldstore::stream::grid::spec_from(spec, lat, lon))
}

/// Where a desktop ride on a grid zone opens lean (spec 4.7.5 E2 part 2:
/// only the graph blocks around its start, the next ones as the rider
/// nears them, at most 16): a free ride from a start place known before
/// the load (`--start X,Z`, a globe pick), on the app's own server.
/// `None`: the zone's whole graph, as before (a route, the seeded start, a
/// remote server, `--whole-world`, `OCW_DESKTOP_LEAN=0`).
pub fn lean_start(args: &crate::Args, spec: &str) -> Option<ocw_worldstore::stream::grid::LeanAt> {
    use ocw_worldstore::stream::grid::LeanAt;
    let off = std::env::var("OCW_DESKTOP_LEAN").is_ok_and(|v| v == "0");
    let grid = is_grid(spec);
    // An earth ride's start (`#LAT,LON`, spec 4.7.5 *E4c – built*) is a
    // start place too: the blocks around it.
    let earth_start =
        ocw_worldstore::stream::grid::source_of(spec).is_some_and(|s| s.start.is_some());
    let at = match args.start {
        Some((x, z)) => LeanAt::Local([x, z]),
        None if args.start_at.is_some() => {
            args.start_at.map(|(lat, lon)| LeanAt::LatLon(lat, lon))?
        }
        None if earth_start => LeanAt::Middle,
        None => return None,
    };
    (!off
        && grid
        && args.free_ride
        && !args.graph_route()
        && args.route_file.is_none()
        && args.server.is_none()
        && !args.whole_world)
        .then_some(at)
}

/// Opens grid zone `spec` lean around `at` (spec 4.7.5 E2 part 2): the
/// blocks within the feed's 4 km of the start now, the ride's
/// [`LeanRide`] for the rest.
pub fn open_lean(
    args: &crate::Args,
    spec: &str,
    at: ocw_worldstore::stream::grid::LeanAt,
) -> Result<(OpenedPackage, LeanRide), String> {
    use ocw_worldstore::stream::grid::LeanAt;
    use ocw_worldstore::stream::lean_ride::{DESKTOP_MAX_BLOCKS, source_of};
    let params = OpenParams {
        far_spacing_m: crate::worlds::far_level_spacing(args, spec),
        ..OpenParams::default()
    };
    let reach = ocw_world::grid::feed::KEEP_REACH_M;
    let mut shown = 0usize;
    progress::step("reading the map's index");
    let mut on_block = |b: &ocw_worldstore::stream::grid::BlockProgress| {
        progress::blocks(b);
        if b.done == b.wanted.len() || b.done >= shown + 4 || b.done == 0 {
            shown = b.done;
            let line = b.line();
            info!("{line}");
            println!("{line}");
        }
    };
    let lean = if is_url(spec) {
        use ocw_worldstore::http::{HttpConfig, HttpRangeFetch};
        use ocw_worldstore::stream::disk::{RegionChunks, STREAM_DIR, budget_of_gb};
        let opts = crate::worlds::load_options(args)?;
        let hosts = ocw_client::public::world_hosts(&args.world_extra_hosts);
        hosts.check(spec)?;
        let root = opts.cache.root().to_path_buf();
        let http = ocw_worldstore::stream::file::HttpOpen {
            trust: opts.trust.clone(),
            now_unix_s: opts.now_unix_s,
            cache_dir: root.join(STREAM_DIR),
            cache_budget: budget_of_gb(args.world_cache_gb as i64),
            pinned: Some(Arc::new(RegionChunks::in_cache(&root))),
            http: HttpRangeFetch::new(HttpConfig {
                hosts,
                ..progress::http()
            }),
        };
        ocw_worldstore::stream::file::open_grid_http_lean_at(
            spec,
            http,
            params,
            at,
            reach,
            &mut on_block,
        )?
    } else {
        let opts = crate::worlds::load_options(args)?;
        let g = ocw_worldstore::stream::file::grid_spec(spec)
            .ok_or_else(|| format!("{spec}: not a grid zone"))?;
        ocw_worldstore::stream::file::open_grid_lean_at(&g, &opts, params, at, reach, &mut on_block)
            .map_err(|e| e.to_string())?
    };
    progress::go_on()?;
    progress::step("preparing the roads");
    let ride = LeanRide::new(
        &lean.blocks.zone.clone(),
        lean.part,
        source_of(lean.blocks),
        DESKTOP_MAX_BLOCKS,
    )?;
    let line = format!(
        "world: a lean ride from {}: {} (blocks within {:.0} km of the riders, at most {DESKTOP_MAX_BLOCKS})",
        match at {
            LeanAt::Local([x, z]) => format!("{x:.0}, {z:.0}"),
            LeanAt::LatLon(lat, lon) => format!("{lat:.5}, {lon:.5}"),
            LeanAt::Middle => "the start place".into(),
        },
        ride.blocks_line(),
        reach / 1000.0
    );
    info!("{line}");
    println!("{line}");
    Ok((lean.opened, ride))
}

/// Opens `spec` for streaming, verified like `--world` always was.
pub fn open(args: &crate::Args, spec: &str) -> Result<OpenedPackage, String> {
    if is_url(spec) {
        return open_url(args, spec);
    }
    let opts = crate::worlds::load_options(args)?;
    progress::step("reading the map's index");
    let o = ocw_worldstore::stream::file::open_package_with(
        spec,
        &opts,
        OpenParams {
            far_spacing_m: crate::worlds::far_level_spacing(args, spec),
            ..OpenParams::default()
        },
        &mut progress::blocks,
    )
    .map_err(|e| {
        format!(
            "{e}\n(world packages: spec §4.7; local builds load with a warning, cached ones must be signed unless --allow-unsigned)"
        )
    })?;
    let line = ocw_worldstore::stream::file::describe(&o);
    if o.world.trust.is_trusted() {
        info!("world package {line}");
    } else {
        warn!("world package {line}");
        eprintln!("warning: world package {line}");
    }
    Ok(o)
}

/// The road ahead of a start for the first tiles: the route's first
/// [`START_AHEAD_M`], or every exit of the junctions ahead of a free
/// ride's start.
pub fn start_ahead(free: Option<&crate::connection::FreeRideSetup>) -> Vec<[f64; 2]> {
    let Some(f) = free else {
        return Vec::new();
    };
    match &f.plan {
        Some(plan) => {
            let pts = plan.points(&f.net, STEP_M);
            let mut out = Vec::new();
            let mut along = 0.0;
            for w in pts.windows(2) {
                if along > START_AHEAD_M {
                    break;
                }
                out.push(w[0]);
                along += (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1]);
            }
            out
        }
        None => junction_fan(
            &f.net,
            f.start.edge,
            f.start.offset_m,
            f.start.forward,
            START_AHEAD_M,
            STEP_M,
        ),
    }
}

/// The whole route of a ride (home metres; empty in a free ride without
/// a route): its corridor is prefetched from a files site.
pub fn route_points(
    free: Option<&crate::connection::FreeRideSetup>,
    route: &ocw_world::Route,
) -> Vec<[f64; 2]> {
    match free {
        Some(f) => f
            .plan
            .as_ref()
            .map(|plan| plan.points(&f.net, STEP_M))
            .unwrap_or_default(),
        None => {
            let len = route.length();
            let n = (len / STEP_M).ceil().max(1.0) as usize;
            (0..=n)
                .map(|i| {
                    let p = route.sample(len * i as f64 / n as f64).position;
                    [p[0], p[2]]
                })
                .collect()
        }
    }
}

/// The tiles round the start loaded before the press on *Ride* (rings; spec
/// 3.2.8 stage 10): the nine that are meshed.
const UNASKED_RING: i32 = 1;

/// Loads the tiles the ride needs first – the fetch ring around `start`
/// and the corridor of `ahead` – waiting for them (the ride is being
/// prepared; no frame waits), and returns the stream with the first
/// package of resident tiles.
pub fn start(
    opened: &mut OpenedPackage,
    start: [f64; 2],
    ahead: &[[f64; 2]],
    parts: RideParts,
) -> Result<(DesktopStream, Arc<WorldPackage>), String> {
    let service = opened.serve();
    let mut resident = ResidentTiles::new(
        opened.base.package.take(),
        &opened.base.file,
        desktop_residency(),
    );
    resident.set_ortho_head(opened.ortho.as_ref().map(|o| o.head.clone()));
    let size = f64::from(opened.base.package.head.tile_size_m);
    let ahead_tiles = corridor_tiles(ahead, CORRIDOR_M, size);
    let chunks = ocw_worldstore::stream::plan::tile_chunks(&opened.base.file);
    // From a files site: the whole route's corridor into the disk cache,
    // behind the tiles the ride asks for (spec 4.7.4 *Prefetch* 3), once
    // the ride is there ([`stream_world`]).
    let remote = opened.url.as_ref().map(|_| {
        let wanted = ocw_worldstore::stream::schedule::prefetch_chunks(
            &corridor_tiles(&parts.route_points, CORRIDOR_M, size),
            &chunks,
        );
        RemoteState {
            prefetch_chunks: wanted.len(),
            prefetch: wanted,
            ..RemoteState::default()
        }
    });
    let mut first = resident.update_ahead(start, &ahead_tiles);
    if progress::unasked() {
        // Before the press only what the first picture shows near by; the
        // ride's first frame asks for the rest, as it does on the road.
        let here = TileKey::containing(start, size);
        first.retain(|(k, _)| {
            let near = k.ring(here) <= UNASKED_RING;
            if !near {
                resident.failed(*k);
            }
            near
        });
    }
    let wanted = first.len();
    service.request(&first);
    let t0 = std::time::Instant::now();
    let mut failed = BTreeSet::new();
    wait_first(
        &service,
        &mut resident,
        &first,
        opened.ortho.as_deref(),
        &mut failed,
    )?;
    wait_ground(
        &service,
        &mut resident,
        start,
        opened.ortho.as_deref(),
        &mut failed,
    )?;
    // A start on a neighbour's road (a free ride in a world set) has no
    // home tiles near it: the neighbours are primed instead
    // ([`DesktopStream::prime_neighbours`]).
    if resident.is_empty() && wanted > 0 {
        return Err("none of the world's first tiles loaded".into());
    }
    let pkg = Arc::new(
        resident
            .take_package_within(start, resident.policy.keep_radius)
            .unwrap_or_else(|| opened.base.package.package(Vec::new())),
    );
    let line = format!(
        "world streaming: started with {} tiles ({} of the road ahead, {:.1} MB decoded) in {:.0} ms",
        resident.len(),
        ahead_tiles.len(),
        resident.resident_bytes() as f64 / 1e6,
        t0.elapsed().as_secs_f64() * 1000.0
    );
    info!("{line}");
    println!("{line}");
    ocw_ui::world_stream::feel_tiles(parts.road_feel.as_deref(), &pkg);
    ocw_ui::world_stream::detail_tiles(parts.net.as_deref(), &pkg);
    if let Some(g) = &parts.ground {
        g.add_package_tiles(&pkg);
    }
    if let Some(w) = &parts.woods {
        w.set_package(pkg.clone());
    }
    Ok((
        DesktopStream {
            resident: Arc::new(resident),
            view_task: None,
            service,
            net: parts.net,
            road_feel: parts.road_feel,
            ground: parts.ground,
            obstacles: parts.obstacles,
            woods: parts.woods,
            lamp_pkg: Some(pkg.clone()),
            failed,
            ahead: ahead_tiles,
            ahead_task: None,
            ahead_walks: 0,
            last_plan_s: f64::NEG_INFINITY,
            last_publish_s: f64::NEG_INFINITY,
            last_ahead_s: f64::NEG_INFINITY,
            last_log_s: 0.0,
            intervals_s: [PLAN_INTERVAL_S, PUBLISH_INTERVAL_S, AHEAD_INTERVAL_S],
            stats: StreamStats::default(),
            neighbours: Vec::new(),
            neighbour_specs: None,
            last_nb_publish_s: f64::NEG_INFINITY,
            chunk_tiles: chunks.iter().map(|(k, i)| (*i, *k)).collect(),
            remote,
            lean: None,
        },
        pkg,
    ))
}

/// Waits for the tiles `first` (and their orthophotos) of a stream that
/// is being prepared – no frame waits; at most [`START_TIMEOUT_S`].
fn wait_first(
    service: &TileService,
    resident: &mut ResidentTiles,
    first: &[(TileKey, usize)],
    ortho: Option<&ocw_worldstore::stream::file::OrthoFile>,
    failed: &mut BTreeSet<TileKey>,
) -> Result<(), String> {
    let mut t0 = std::time::Instant::now();
    let mut orthos_waiting = first
        .iter()
        .filter(|(k, _)| ortho.is_some_and(|o| o.has(*k)))
        .count();
    let mut left = first.len();
    while left > 0 || orthos_waiting > 0 {
        progress::tiles(first.len() - left, first.len());
        progress::go_on()?;
        let (tiles, orthos) = service.take();
        for (k, r) in tiles {
            left = left.saturating_sub(1);
            if let Err(e) = r.and_then(|b| resident.arrive(k, &b)) {
                warn!("world tile {},{}: {e}", k.x, k.z);
                resident.failed(k);
                if !is_offline_error(&e) {
                    failed.insert(k);
                }
            }
        }
        for (k, r) in orthos {
            orthos_waiting = orthos_waiting.saturating_sub(1);
            match r {
                Ok(t) => resident.arrive_ortho(k, t),
                Err(e) => warn!("orthophoto of tile {},{}: {e}", k.x, k.z),
            }
        }
        if progress::unasked() {
            // (It may wait for the press.)
            t0 = std::time::Instant::now();
        }
        if t0.elapsed().as_secs_f64() > START_TIMEOUT_S {
            return Err(format!(
                "the world's first tiles did not load in {START_TIMEOUT_S} s ({left} of {} tiles and {orthos_waiting} orthophotos missing, {} requests queued; {})",
                first.len(),
                service.queued(),
                service.state()
            ));
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    Ok(())
}

/// The ground at the start that did not come (the network, a server error)
/// is asked for again, up to `FIRST_GROUND_WAIT_S`; then the ride starts
/// without it (spec 4.7.4 *Loading*; the browser's rule). A broken tile
/// (`failed`) is not waited for.
fn wait_ground(
    service: &TileService,
    resident: &mut ResidentTiles,
    start: [f64; 2],
    ortho: Option<&ocw_worldstore::stream::file::OrthoFile>,
    failed: &mut BTreeSet<TileKey>,
) -> Result<(), String> {
    use ocw_worldstore::stream::schedule::{FIRST_GROUND_M, FIRST_GROUND_WAIT_S};
    let t0 = std::time::Instant::now();
    loop {
        let mut lost = resident.lacking_near(start, FIRST_GROUND_M);
        lost.retain(|k| !failed.contains(k));
        if lost.is_empty() {
            return Ok(());
        }
        if t0.elapsed().as_secs_f64() >= FIRST_GROUND_WAIT_S {
            warn!("the map at the start did not load: the ride begins without it");
            return Ok(());
        }
        progress::step("the map at the start did not load, trying again");
        for _ in 0..20 {
            progress::go_on()?;
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        let again = resident.ask(&lost);
        service.request(&again);
        wait_first(service, resident, &again, ortho, failed)?;
    }
}

impl DesktopStream {
    /// The neighbours within reach of the start (spec 2.2.2), opened and
    /// their fetch ring loaded before the ride, as the home package's: a
    /// free ride in a world set may start on a neighbour's road, where the
    /// home package has no tiles (4.7.4 Q6: nothing ridden is waited for).
    pub fn prime_neighbours(
        &mut self,
        set: &mut ocw_world::WorldSet,
        start: [f64; 2],
    ) -> Result<(), String> {
        let Some(specs) = self.neighbour_specs.clone() else {
            return Ok(());
        };
        for r in set.plan_residency(start, &BTreeSet::new()) {
            progress::go_on()?;
            let ocw_world::world_set::Residency::Load(i) = r else {
                continue;
            };
            if i >= self.neighbours.len() {
                continue;
            }
            let mut o = match ocw_worldstore::stream::file::open_package(
                &specs.specs[i],
                &specs.opts,
                OpenParams {
                    far_spacing_m: Some(ocw_render::far_terrain::FAR_SPACING_M),
                    ..OpenParams::default()
                },
            ) {
                Ok(o) if o.world.identity == specs.identities[i] => o,
                Ok(o) => {
                    warn!(
                        "world: {} changed ({} instead of {})",
                        specs.specs[i], o.world.identity, specs.identities[i]
                    );
                    continue;
                }
                Err(e) => {
                    warn!("world: {}: {e}", specs.specs[i]);
                    continue;
                }
            };
            let service = o.serve();
            let mut resident =
                ResidentTiles::new(o.base.package.take(), &o.base.file, desktop_residency());
            resident.set_ortho_head(o.ortho.as_ref().map(|x| x.head.clone()));
            let Some(member) = set.members().get(i) else {
                continue;
            };
            let q = member.frame.invert(start);
            let first = resident.update_ahead(q, &[]);
            service.request(&first);
            let mut failed = BTreeSet::new();
            wait_first(
                &service,
                &mut resident,
                &first,
                o.ortho.as_deref(),
                &mut failed,
            )?;
            info!(
                "world streaming: neighbour {} primed with {} tiles",
                o.world.identity,
                resident.len()
            );
            let pkg = resident
                .take_package_within(q, resident.policy.keep_radius)
                .map(Arc::new);
            set.set_far(i, o.far.take().map(Arc::new));
            set.set_streamed(i, pkg);
            self.neighbours[i] = Neighbour::Streaming(Box::new(MemberStream { resident, service }));
        }
        Ok(())
    }

    /// The neighbours of the world set: their tiles are streamed when the
    /// rider comes within 3 km of them (`WorldSet::plan_residency`, as the
    /// renderer's loader did with whole packages before).
    pub fn with_neighbours(mut self, n: NeighbourSpecs) -> Self {
        self.neighbours = (0..n.specs.len()).map(|_| Neighbour::Idle).collect();
        self.neighbour_specs = Some(Arc::new(n));
        self
    }

    /// Opens, streams and drops the neighbours by the rider's distance;
    /// `centre` in home metres.
    fn neighbours_step(&mut self, world: &mut World, centre: [f64; 2], reach: f64, publish: bool) {
        let Some(specs) = self.neighbour_specs.clone() else {
            return;
        };
        let Some(set) = world.get_resource::<PackageWorld>().map(|w| w.set.clone()) else {
            return;
        };
        let mut changed: Vec<(usize, Option<Arc<WorldPackage>>)> = Vec::new();
        let mut far: Vec<(usize, Option<Arc<WorldPackage>>)> = Vec::new();
        // Opened ones start streaming.
        for i in 1..self.neighbours.len() {
            let done = matches!(&self.neighbours[i], Neighbour::Opening(h) if h.is_finished());
            if !done {
                continue;
            }
            let Neighbour::Opening(h) = std::mem::replace(&mut self.neighbours[i], Neighbour::Idle)
            else {
                continue;
            };
            match h
                .join()
                .unwrap_or_else(|_| Err("the opening thread panicked".into()))
            {
                Ok(mut o) if o.world.identity == specs.identities[i] => {
                    info!("world streaming: neighbour {} opened", o.world.identity);
                    let service = o.serve();
                    let mut resident = ResidentTiles::new(
                        o.base.package.take(),
                        &o.base.file,
                        desktop_residency(),
                    );
                    resident.set_ortho_head(o.ortho.as_ref().map(|x| x.head.clone()));
                    far.push((i, o.far.take().map(Arc::new)));
                    self.neighbours[i] =
                        Neighbour::Streaming(Box::new(MemberStream { resident, service }));
                }
                Ok(o) => warn!(
                    "world: {} changed during the ride ({} instead of {})",
                    specs.specs[i], o.world.identity, specs.identities[i]
                ),
                Err(e) => warn!("world: {}: {e}", specs.specs[i]),
            }
        }
        // Which to open or drop.
        let loading: BTreeSet<usize> = (1..self.neighbours.len())
            .filter(|&i| {
                !matches!(self.neighbours[i], Neighbour::Idle)
                    && !set.members().get(i).is_some_and(|m| m.is_resident())
            })
            .collect();
        for r in set.plan_residency_reach(centre, reach, &loading) {
            match r {
                ocw_world::world_set::Residency::Load(i) if i < self.neighbours.len() => {
                    if !matches!(self.neighbours[i], Neighbour::Idle) {
                        continue;
                    }
                    info!("world streaming: opening neighbour {}", specs.specs[i]);
                    let (spec, opts) = (specs.specs[i].clone(), specs.opts.clone());
                    let h = std::thread::Builder::new()
                        .name("ocw-world-open".into())
                        .spawn(move || {
                            ocw_worldstore::stream::file::open_package(
                                &spec,
                                &opts,
                                OpenParams {
                                    far_spacing_m: Some(ocw_render::far_terrain::FAR_SPACING_M),
                                    ..OpenParams::default()
                                },
                            )
                            .map_err(|e| e.to_string())
                        })
                        .expect("a thread to open a world package");
                    self.neighbours[i] = Neighbour::Opening(h);
                }
                ocw_world::world_set::Residency::Unload(i) if i < self.neighbours.len() => {
                    info!("world streaming: dropping neighbour {}", specs.specs[i]);
                    self.neighbours[i] = Neighbour::Idle;
                    changed.push((i, None));
                    far.push((i, None));
                }
                _ => {}
            }
        }
        // The streaming ones: their tiles around the rider (in their own
        // metres).
        for (i, n) in self.neighbours.iter_mut().enumerate() {
            let Neighbour::Streaming(m) = n else {
                continue;
            };
            let (tiles, orthos) = m.service.take();
            for (key, r) in tiles {
                if let Err(e) = r.and_then(|b| m.resident.arrive(key, &b)) {
                    m.resident.failed(key);
                    warn!("world tile {},{} of {}: {e}", key.x, key.z, specs.specs[i]);
                }
            }
            for (key, r) in orthos {
                if let Ok(t) = r {
                    m.resident.arrive_ortho(key, t);
                }
            }
            let Some(member) = set.members().get(i) else {
                continue;
            };
            let q = member.frame.invert(centre);
            let wanted = m.resident.update_ahead(q, &[]);
            m.service.request(&wanted);
            if publish
                && let Some(pkg) = m
                    .resident
                    .take_package_within(q, m.resident.policy.keep_radius)
            {
                changed.push((i, Some(Arc::new(pkg))));
            }
        }
        if changed.is_empty() && far.is_empty() {
            return;
        }
        let Some(mut pw) = world.get_resource_mut::<PackageWorld>() else {
            return;
        };
        let set = Arc::make_mut(&mut pw.set);
        for (i, f) in far {
            set.set_far(i, f);
        }
        for (i, pkg) in changed {
            set.set_streamed(i, pkg);
        }
        let ground = pw.ground();
        let pavement = pw.pavement();
        world.insert_resource(ground);
        world.insert_resource(pavement);
    }

    /// The site's state each plan (spec 4.7.4 *When the network drops
    /// mid-ride*): offline, the road network keeps the riders in the tiles
    /// on the device and the HUD says how far that reaches; back online
    /// both are lifted.
    fn offline_step(&mut self, world: &World, now: f64) {
        let offline = self.service.offline();
        let size = f64::from(self.resident.streamed().head.tile_size_m);
        let Some(remote) = self.remote.as_mut() else {
            return;
        };
        let Some(cached) = offline else {
            if remote.offline_since.take().is_some() {
                info!("world streaming: the files site is back; streaming on");
                if let Some(net) = &self.net {
                    net.set_cached_area(None);
                }
            }
            remote.note = None;
            remote.note_logged_s = None;
            return;
        };
        // What is on the device: the cached chunks and the tiles in memory.
        let mut tiles: BTreeSet<(i32, i32)> = cached
            .iter()
            .filter_map(|i| self.chunk_tiles.get(i))
            .map(|k| (k.x, k.z))
            .collect();
        tiles.extend(self.resident.keys().map(|k| (k.x, k.z)));
        if remote.offline_since.is_none() {
            remote.offline_since = Some(now);
            warn!(
                "world streaming: the files site cannot be reached; riding on in the {} tiles on this device",
                tiles.len()
            );
        }
        remote.cached_tiles = tiles.len();
        // The riders' paths keep to it from now on.
        if let Some(net) = &self.net {
            net.set_cached_area(Some(ocw_world::cached_area::CachedArea::new(
                size,
                tiles.iter().copied(),
            )));
        }
        let has = |k: TileKey| tiles.contains(&(k.x, k.z));
        let plan = world
            .get_resource::<crate::connection::FreeRideSetup>()
            .and_then(|f| f.plan.clone());
        // How far that reaches: along the route (where the path turns),
        // along a fixed route's track, or around the rider in free ride.
        let note = world.get_resource::<RideView>().and_then(|view| {
            let local = view.local()?;
            let track = view.track(local.id);
            let d = local.state.distance;
            let sample = |s: f64| {
                let p = track.sample(s).position;
                [p[0], p[2]]
            };
            use ocw_worldstore::stream::schedule::{cached_ahead_m, cached_radius_m, offline_note};
            const MAX_M: f64 = 100_000.0;
            let on_plan = view
                .paths
                .get(&local.id)
                .and_then(|p| p.route_progress(d))
                .filter(|p| p.on_route && !p.finished);
            Some(match (&plan, on_plan, &self.net) {
                (Some(plan), Some(progress), Some(net)) => {
                    offline_note(Some(plan.cached_ahead_m(net, progress.done_m, MAX_M)), None)
                }
                _ if !view.free_ride => {
                    let length = (!view.route.is_loop()).then(|| view.route.length());
                    offline_note(
                        Some(cached_ahead_m(sample, d, MAX_M, length, size, has)),
                        None,
                    )
                }
                _ => offline_note(None, Some(cached_radius_m(sample(d), size, 50, has))),
            })
        });
        // Into the log when it changes, at most every 5 s.
        if note.is_some()
            && note != remote.note
            && remote.note_logged_s.is_none_or(|t| now - t >= 5.0)
        {
            remote.note_logged_s = Some(now);
            info!("world streaming: {}", note.as_deref().unwrap_or_default());
        }
        remote.note = note;
    }

    /// One line on the streaming state.
    pub fn status_line(&self) -> String {
        let r = &self.resident;
        format!(
            "world streaming: {} of {} tiles resident ({:.1} MB, peak {:.1} MB), {} loaded, {} dropped, {} pending, {} ahead; {} frames, {} without the rider's tile{}",
            r.len(),
            r.tile_count(),
            r.resident_bytes() as f64 / 1e6,
            r.peak_bytes() as f64 / 1e6,
            r.loaded_total,
            r.dropped_total,
            r.pending(),
            self.ahead.len(),
            self.stats.frames,
            self.stats.frames_missing,
            memory_line()
        ) + &self.remote_line()
            + &self
                .lean
                .as_ref()
                .map(|l| format!("; lean ride: {}", l.blocks_line()))
                .unwrap_or_default()
    }

    /// The HUD's resident-block counter of a lean grid ride (spec 4.7.5
    /// E2, the browser's line): "road blocks 3 of 168 (5 dropped), 12 MB".
    pub fn blocks_line(&self) -> Option<String> {
        self.lean.as_ref().map(LeanRide::blocks_line)
    }

    /// A lean grid ride's blocks (spec 4.7.5 E2 part 2): the worker asked
    /// to look at the riders when it is time (`riders`: the app's places),
    /// and what it made applied – the new blocks' parts into the resident
    /// base, the client's (and through the network's feed the app's own
    /// server's) network rebuilt with every index the paths hold. Never
    /// waits.
    fn lean_step(&mut self, world: &mut World, now: f64, riders: &[[f64; 2]]) {
        let Some(lean) = self.lean.as_mut() else {
            return;
        };
        if lean.look_due(now) {
            let in_use = world
                .get_resource::<crate::connection::ClientState>()
                .map(|c| c.0.edges_in_use())
                .unwrap_or_default();
            lean.step(now, riders, &in_use);
        }
        let Some(old) = self.net.as_deref() else {
            return;
        };
        let t0 = std::time::Instant::now();
        let Some(next) = lean.apply_with(|| Arc::make_mut(&mut self.resident).streamed_mut(), old)
        else {
            return;
        };
        let rode_on = world
            .get_resource_mut::<crate::connection::ClientState>()
            .is_some_and(|mut c| c.0.grow_network(next.clone()));
        if let Some(mut f) = world.get_resource_mut::<crate::connection::FreeRideSetup>() {
            f.net = next.clone();
        }
        self.net = Some(next);
        let st = lean.stats();
        info!(
            "world: the road network changed: {} ({} vertices, {} edges live) in {:.0} ms{}",
            lean.blocks_line(),
            st.part.live_vertices,
            st.part.live_edges,
            t0.elapsed().as_secs_f64() * 1000.0,
            if rode_on {
                ""
            } else {
                " – the ride did not take it"
            }
        );
    }

    /// The files site's part of the status line (spec 4.7.4 S-2).
    fn remote_line(&self) -> String {
        let Some(r) = &self.remote else {
            return String::new();
        };
        let (tiles, prefetch, pinned) = self.service.transfer();
        let mut out = format!(
            "; files site: {:.1} MB for tiles, {:.1} MB prefetched ({} chunks of the route queued), {} chunks from the cache, regions {:.1} MB",
            tiles.network_bytes as f64 / 1e6,
            prefetch.network_bytes as f64 / 1e6,
            r.prefetch_chunks,
            tiles.cache_chunks + prefetch.cache_chunks,
            pinned as f64 / 1e6
        );
        if let Some(n) = &r.note {
            out += &format!("; {n} ({} tiles on this device)", r.cached_tiles);
        }
        out
    }

    /// The home world's working set and cumulative transfers since tile
    /// service start. Keep URLs, rider locations and trust data out of traces.
    pub(super) fn diagnostic_sample(&self) -> serde_json::Value {
        let r = &self.resident;
        let mut sample = serde_json::json!({
            "tiles_resident": r.len(), "tiles_pending": r.pending(),
            "tiles_loaded": r.loaded_total, "tiles_evicted": r.dropped_total,
            "tiles_failed": self.failed.len(), "tiles_ahead": self.ahead.len(),
            "resident_bytes": r.resident_bytes(),
            "frames_missing_tile": self.stats.frames_missing,
        });
        if let Some(ride) = &self.lean {
            let st = ride.stats();
            sample["roads"] = serde_json::json!({
                "blocks": st.part.blocks, "blocks_loaded": st.part.added,
                "blocks_evicted": st.part.dropped, "block_errors": st.failed,
                "graph_changes": st.changes,
                "edges": st.part.live_edges, "road_bytes": st.part.live_bytes,
                "apply_ms_max": st.apply_ms_max,
            });
        }
        if self.remote.is_some()
            && let Some((tiles, prefetch, pinned)) = self.service.try_transfer()
        {
            sample["transfer"] = serde_json::json!({
                "tile_bytes": tiles.network_bytes, "prefetch_bytes": prefetch.network_bytes,
                "requests": tiles.requests + prefetch.requests,
                "cache_bytes": tiles.cache_bytes + prefetch.cache_bytes,
                "cache_chunks": tiles.cache_chunks + prefetch.cache_chunks,
                "pinned_bytes": pinned,
                "refetched": tiles.refetched + prefetch.refetched,
            });
        }
        sample
    }

    /// The tiles of the road ahead of the rider (home metres; the shared
    /// rules, [`ocw_ui::world_stream::road_ahead`]).
    /// The tiles of the road ahead now, or `None` when a free ride's walk
    /// over the junctions ahead was started on the task pool (it took
    /// 18 ms of the frame every second on the Black Forest north grid,
    /// 2026-12-15); its tiles come with a later plan.
    fn road_ahead(
        &mut self,
        world: &World,
        view: &RideView,
        centre: [f64; 2],
    ) -> Option<Vec<TileKey>> {
        use ocw_ui::world_stream::{AheadWork, road_ahead_work};
        let size = f64::from(self.resident.streamed().head.tile_size_m);
        let plan = world
            .get_resource::<crate::connection::FreeRideSetup>()
            .is_some_and(|f| f.plan.is_some());
        let to_home = world
            .get_resource::<ocw_render::drawn::DrawnFrame>()
            .map_or(ocw_world::world_set::Frame::IDENTITY, |d| d.to_session());
        let centre = to_home.apply(centre);
        match road_ahead_work(view, self.net.as_deref(), plan, centre, size, &to_home) {
            AheadWork::Done(t) => Some(t),
            AheadWork::Fan(f) => {
                if self.ahead_task.is_none()
                    && let Some(net) = self.net.clone()
                {
                    self.ahead_walks += 1;
                    self.ahead_task = Some(
                        bevy::tasks::AsyncComputeTaskPool::get_or_init(bevy::tasks::TaskPool::new)
                            .spawn(async move { f.run(&net) }),
                    );
                }
                None
            }
        }
    }
}

/// The resident memory of this process (Linux), for the log line.
pub fn memory_line() -> String {
    #[cfg(target_os = "linux")]
    if let Ok(s) = std::fs::read_to_string("/proc/self/status") {
        let field = |name: &str| {
            s.lines()
                .find(|l| l.starts_with(name))
                .and_then(|l| l.split_whitespace().nth(1))
                .and_then(|v| v.parse::<u64>().ok())
        };
        if let (Some(rss), Some(hwm)) = (field("VmRSS:"), field("VmHWM:")) {
            return format!(
                "; resident memory {:.0} MB (peak {:.0} MB)",
                rss as f64 / 1024.0,
                hwm as f64 / 1024.0
            );
        }
    }
    String::new()
}

/// The streaming each frame: arrived tiles, residency around the rider
/// and ahead, the renderer's package, the log line. Never waits.
pub fn stream_world(world: &mut World) {
    let now = world.resource::<Time>().elapsed_secs_f64();
    let Some(mut s) = world.remove_resource::<DesktopStream>() else {
        return;
    };
    if let Some(r) = s.remote.as_mut().filter(|r| !r.prefetch.is_empty()) {
        s.service.prefetch(std::mem::take(&mut r.prefetch));
    }
    // 1. What came. A tile the files site could not send (offline) is
    // asked for again later; only a broken one is given up.
    let trace = ocw_diagnostics::attached().map(|r| (r, std::time::Instant::now()));
    let elapsed = || trace.map_or(std::time::Duration::ZERO, |(_, start)| start.elapsed());
    // A worker preparing the next view borrows the entire resident set,
    // including the graph. Defer writes through the frame we publish it
    // so the ride and the renderer always see the same revision. Never
    // wait for the worker or trigger a copy of the resident set.
    let building = s.view_task.is_some();
    let (tiles, orthos) = if building {
        Default::default()
    } else {
        s.service.take()
    };
    for (key, r) in tiles {
        let resident = Arc::make_mut(&mut s.resident);
        if let Err(e) = r.and_then(|b| resident.arrive(key, &b)) {
            resident.failed(key);
            if is_offline_error(&e) {
                debug!("world tile {},{}: {e}", key.x, key.z);
            } else {
                s.failed.insert(key);
                warn!("world tile {},{}: {e}", key.x, key.z);
            }
        }
    }
    for (key, r) in orthos {
        match r {
            Ok(t) => Arc::make_mut(&mut s.resident).arrive_ortho(key, t),
            Err(e) => warn!("orthophoto of tile {},{}: {e}", key.x, key.z),
        }
    }
    let received = elapsed();
    // Where the rider (or the flying camera) is, and the road ahead when
    // it is due.
    let [plan_s, publish_s, ahead_s] = s.intervals_s;
    let plan_due = !building && now - s.last_plan_s >= plan_s;
    let ahead_due = plan_due && now - s.last_ahead_s >= ahead_s;
    let (centre, radius, rider, ahead) = match world.get_resource::<RideView>() {
        Some(view) => {
            let focus = ocw_render::flight_world::stream_focus(view);
            let centre = focus.as_ref().map(|f| f.centre);
            let rider = view.local().map(|l| {
                let p = view.track(l.id).sample(l.state.distance).position;
                [p[0], p[2]]
            });
            let ahead = match centre {
                Some(c) if ahead_due => s.road_ahead(world, view, c),
                _ => None,
            };
            (centre, focus.map(|f| f.radius), rider, ahead)
        }
        None => (None, None, None, None),
    };
    // The home package's tiles, its ground and lamps are in the session's
    // metres, the view and the world set's members in the drawn ones
    // (spec 4.7.5 E3 part 2: they differ after the ride frame's rebase).
    let to_home = world
        .get_resource::<ocw_render::drawn::DrawnFrame>()
        .map_or(ocw_world::world_set::Frame::IDENTITY, |d| d.to_session());
    let drawn_centre = centre;
    let centre = centre.map(|c| to_home.apply(c));
    let rider = rider.map(|r| to_home.apply(r));
    // 1b. A lean grid ride's graph blocks (spec 4.7.5 E2 part 2).
    if !building && s.lean.is_some() {
        s.lean_step(world, now, rider.or(centre).as_slice());
    }
    // 2. The plan around the rider, with the road ahead.
    if let Some(c) = centre
        && plan_due
    {
        s.last_plan_s = now;
        if ahead_due {
            s.last_ahead_s = now;
        }
        if let Some(a) = ahead {
            s.ahead = a;
        }
        // A free ride's road ahead from the task pool.
        if let Some(t) = s.ahead_task.as_mut()
            && let Some(a) = bevy::tasks::futures::check_ready(t)
        {
            s.ahead_task = None;
            s.ahead = a;
        }
        // The renderer's ring (wider while flying high) plus one.
        let ring = radius.map_or(3, |r| r + 1).max(3);
        let resident = Arc::make_mut(&mut s.resident);
        resident.policy = Residency {
            fetch_radius: ring,
            keep_radius: ring + 2,
            budget_bytes: TILE_BUDGET_BYTES,
        };
        let ahead = std::mem::take(&mut s.ahead);
        let wanted: Vec<(TileKey, usize)> = resident
            .update_ahead(c, &ahead)
            .into_iter()
            .filter(|(k, _)| !s.failed.contains(k))
            .collect();
        s.ahead = ahead;
        s.service.request(&wanted);
    }
    // 3. The resident tiles near the rider for the renderer and the ride.
    let planned = elapsed();
    let before = s.stats.published;
    let mut publication = None;
    if let Some(task) = s.view_task.as_mut() {
        if let Some((pkg, [queued, worker])) = bevy::tasks::futures::check_ready(task) {
            s.view_task = None;
            let built = elapsed();
            ocw_ui::world_stream::ground_tiles(s.ground.as_deref(), &pkg);
            let ground = elapsed();
            ocw_ui::world_stream::detail_tiles(s.net.as_deref(), &pkg);
            let details = elapsed();
            publication = Some((built, ground, details, pkg.tiles.len(), [queued, worker]));
            let pkg = Arc::new(pkg);
            s.lamp_pkg = Some(pkg.clone());
            ocw_ui::world_stream::publish(
                world,
                0,
                pkg,
                s.road_feel.as_deref(),
                s.woods.as_deref(),
            );
            s.stats.published += 1;
        }
    } else if let Some(c) = centre
        && now - s.last_publish_s >= publish_s
    {
        let keep = s.resident.policy.keep_radius;
        if let Some(build) = ResidentTiles::take_package_job(&mut s.resident, c, keep) {
            s.last_publish_s = now;
            let asked = std::time::Instant::now();
            s.view_task = Some(
                bevy::tasks::AsyncComputeTaskPool::get_or_init(bevy::tasks::TaskPool::new).spawn(
                    async move {
                        let start = std::time::Instant::now();
                        let pkg = build();
                        (pkg, [start - asked, start.elapsed()])
                    },
                ),
            );
        }
    }
    // The neighbours, near the rider (or the camera): in the set's metres.
    let published = elapsed();
    if let Some(c) = drawn_centre
        && plan_due
        && s.neighbour_specs.is_some()
    {
        let reach = world
            .get_resource::<RideView>()
            .map_or(0.0, ocw_render::flight_world::neighbour_reach_m);
        let publish = now - s.last_nb_publish_s >= publish_s;
        if publish {
            s.last_nb_publish_s = now;
        }
        s.neighbours_step(world, c, reach, publish);
    }
    // Poles only in wild mode (also off the road), as in the browser.
    let wild = world
        .get_resource::<crate::connection::ClientState>()
        .is_some_and(|c| c.0.wild());
    match (&s.lamp_pkg, centre) {
        (Some(pkg), Some(c)) if wild => {
            ocw_ui::world_stream::lamp_tiles(s.obstacles.as_deref(), pkg, Some(c))
        }
        _ => ocw_ui::world_stream::drop_lamp_tiles(s.obstacles.as_deref()),
    }
    // Offline (a files site): ride on in the cached tiles only.
    if plan_due && s.remote.is_some() {
        s.offline_step(world, now);
    }
    // 4. The check: the drawn world has the tile under the rider.
    let rider_drawn = rider.and_then(|p| drawn_tile(world, &s.resident, p));
    if rider.is_some() {
        s.stats.frames += 1;
        if rider_drawn == Some(false) {
            s.stats.frames_missing += 1;
        }
    }
    if now - s.last_log_s >= LOG_INTERVAL_S {
        s.last_log_s = now;
        info!("{}", s.status_line());
    }
    if let Some((rec, start)) = trace {
        // The stream follows the flying or guided camera. Only count a
        // missing tile where the home index actually lists one.
        let camera = world
            .get_resource::<RideView>()
            .is_some_and(|v| v.flight.is_some() || v.guided_camera.is_some());
        let focus_drawn = if centre == rider {
            rider_drawn
        } else {
            centre.and_then(|p| drawn_tile(world, &s.resident, p))
        };
        // Measure the stages only on a real publication. Keep the final
        // swap separate: it can also release the previous resident view.
        let phases = publication.map(|(built, ground, details, count, [queued, worker])| {
            serde_json::json!({
                "build_us": built.saturating_sub(planned).as_micros(),
                "queue_us": queued.as_micros(),
                "worker_us": worker.as_micros(),
                "ground_us": ground.saturating_sub(built).as_micros(),
                "details_us": details.saturating_sub(ground).as_micros(),
                "swap_us": published.saturating_sub(details).as_micros(),
                "tiles": count,
            })
        });
        rec.event(
            "world_update",
            serde_json::json!({
                "frame": world.get_resource::<bevy::diagnostic::FrameCount>().map(|n| n.0),
                "elapsed_us": start.elapsed().as_micros(),
                "receive_us": received.as_micros(),
                "plan_us": planned.saturating_sub(received).as_micros(),
                "publish_us": published.saturating_sub(planned).as_micros(),
                "published": s.stats.published != before,
                "publication": phases,
                "camera_focus": camera,
                "focus_tile_drawn": focus_drawn,
            }),
        );
    }
    world.insert_resource(s);
}

/// Whether the drawn home world has the indexed tile at this session
/// position. Outside the index there is no tile to check.
fn drawn_tile(world: &World, r: &ResidentTiles, p: [f64; 2]) -> Option<bool> {
    let key = r.tile_at(p);
    r.lists_tile(key).then(|| {
        world
            .get_resource::<PackageWorld>()
            .and_then(|w| w.set.home().package().cloned())
            .is_some_and(|pkg| pkg.tiles.contains_key(&key))
    })
}

/// `world.stream`: the streaming state in the console.
fn status(world: &mut World) -> Result<String, String> {
    world
        .get_resource::<DesktopStream>()
        .map(DesktopStream::status_line)
        .ok_or_else(|| "the world is not streamed (no world, or --whole-world)".into())
}

/// The offline note on the HUD (spec 4.7.4), unless a nearer message
/// (a U-turn, a junction) is shown.
fn offline_note(stream: Option<Res<DesktopStream>>, view: Option<ResMut<RideView>>) {
    let (Some(s), Some(mut view)) = (stream, view) else {
        return;
    };
    if let Some(note) = s.remote.as_ref().and_then(|r| r.note.clone())
        && view.notice.is_none()
    {
        view.notice = Some(note);
    }
}

pub struct WorldStreamPlugin;

impl Plugin for WorldStreamPlugin {
    fn build(&self, app: &mut App) {
        use ocw_render::console::{ConsoleAppExt, ConsoleCommand, Permission};
        app.add_systems(Update, stream_world)
            .add_systems(Update, offline_note.after(ocw_ui::ViewExtrasSet))
            .console_command(ConsoleCommand::new(
                Permission::User,
                clap::Command::new("world.stream").about(
                    "The streamed world: resident tiles, memory, the road ahead (spec 4.7.4 S-1)",
                ),
                |world, _| status(world),
            ))
            .console_command(ConsoleCommand::new(
                Permission::Dev,
                clap::Command::new("world.blocks")
                    .about("A lean grid ride's road blocks (spec 4.7.5 E2); with options the rules (tests, pictures)")
                    .arg(
                        clap::Arg::new("drop-after")
                            .long("drop-after")
                            .value_parser(clap::value_parser!(f64))
                            .help("Seconds with nobody within 10 km before a block goes (default 120)"),
                    )
                    .arg(
                        clap::Arg::new("max")
                            .long("max")
                            .value_parser(clap::value_parser!(usize))
                            .help("The most blocks held (default 16)"),
                    )
                    .arg(
                        clap::Arg::new("every")
                            .long("every")
                            .value_parser(clap::value_parser!(f64))
                            .help("Seconds between two looks at the riders (default 3)"),
                    )
                    .arg(
                        clap::Arg::new("bound")
                            .long("bound")
                            .value_parser(clap::value_parser!(f64))
                            .help("Bounds the ride to this many metres around the rider's place now, like a room (pictures of \"too far\")"),
                    ),
                |world, m| {
                    let Some(mut s) = world.get_resource_mut::<DesktopStream>() else {
                        return Err("the world is not streamed".into());
                    };
                    let Some(lean) = s.lean.as_mut() else {
                        return Err("not a lean grid ride (a free ride from --start on a grid zone)".into());
                    };
                    let drop = m.get_one::<f64>("drop-after").copied();
                    let max = m.get_one::<usize>("max").copied();
                    if drop.is_some() || max.is_some() {
                        lean.set_rules(
                            drop.unwrap_or(ocw_world::grid::feed::DROP_AFTER_S),
                            max.unwrap_or(ocw_worldstore::stream::lean_ride::DESKTOP_MAX_BLOCKS),
                        );
                    }
                    if let Some(e) = m.get_one::<f64>("every") {
                        lean.check_s = e.max(0.0);
                    }
                    if let Some(r) = m.get_one::<f64>("bound") {
                        let Some(c) = lean.bound_here(r.max(0.0)) else {
                            return Err("the server has not placed the rider yet".into());
                        };
                        return Ok(format!(
                            "bound: {r:.0} m around {:.0}, {:.0}; {}",
                            c[0],
                            c[1],
                            lean.blocks_line()
                        ));
                    }
                    Ok(lean.blocks_line())
                },
            ));
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use ocw_world::graph::{Edge, EdgeId, Oneway, RoadClass, RoadGraph, VertexId};
    use ocw_world::package::Tile;
    use std::collections::BTreeMap;

    /// "Streamtown": 16 × 5 tiles of 1 km, a road along z = 500 from x
    /// 100 to 15,900 m.
    pub(crate) fn package() -> WorldPackage {
        let samples = 11;
        let mut tiles = BTreeMap::new();
        for x in 0..16 {
            for z in -2..=2 {
                let key = TileKey { x, z };
                let heights = (0..samples * samples)
                    .map(|i| 300.0 + (x * 7 + z) as f32 + i as f32 * 0.01)
                    .collect();
                tiles.insert(
                    key,
                    Tile {
                        key,
                        heights,
                        roads: Vec::new(),
                    },
                );
            }
        }
        let edge = Edge {
            id: EdgeId(1),
            from: VertexId(0),
            to: VertexId(1),
            points: vec![[100.0, 500.0], [15_900.0, 500.0]],
            class: RoadClass::Secondary,
            name: Some("Long Road".into()),
            width_m: 6.0,
            bridge: false,
            tunnel: false,
            dead_end_m: None,
            boundary: false,
            oneway: Oneway::No,
            bike: Default::default(),
            osm_way: 1,
            profile: Vec::new(),
        };
        WorldPackage {
            name: "Streamtown".into(),
            origin: (47.0, 9.5),
            tile_size_m: 1000.0,
            samples: samples as u32,
            tiles,
            graph: Some(Arc::new(RoadGraph {
                vertices: vec![[100.0, 500.0], [15_900.0, 500.0]],
                edges: vec![edge],
                ..RoadGraph::default()
            })),
            routes: Vec::new(),
            region: None,
            time_zone: None,
            landuse: None,
            buildings: None,
            bridges: None,
            look: Default::default(),
            obstacles: None,
            places: None,
            junctions: None,
            traffic: None,
            aero: None,
            projection: None,
        }
    }

    /// A free ride in a world set may start on a neighbour's road, where
    /// the home package has no tiles: the start is no error (it was, "none
    /// of the world's first tiles loaded", on the Black Forest north with
    /// its neighbours, 2026-12-05); the neighbours are primed instead.
    #[test]
    fn a_start_outside_the_home_package_is_no_error() {
        let dir = std::env::temp_dir().join(format!("ocw-stream-outside-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("streamtown.ocwpkg");
        let full = package();
        std::fs::write(&path, full.to_bytes()).unwrap();
        let opts = ocw_worldstore::LoadOptions::new(
            Default::default(),
            ocw_worldstore::WorldCache::new(dir.join("cache")),
        );
        let mut opened = ocw_worldstore::stream::file::open_package(
            path.to_str().unwrap(),
            &opts,
            OpenParams::default(),
        )
        .unwrap();
        let parts = RideParts {
            route_points: Vec::new(),
            net: None,
            road_feel: None,
            ground: None,
            obstacles: None,
            woods: None,
        };
        let (stream, first) = start(&mut opened, [-50_000.0, 500.0], &[], parts).unwrap();
        assert!(stream.resident.is_empty());
        assert!(first.tiles.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Spec 4.7.4 Q11 (a), at the app layer: the desktop rides a grid zone
    /// whose graph blocks hold no tile details – the houses come with their
    /// tiles through `start` and the `stream_world` system into the ride's
    /// obstacles (the same solids as the whole package's) and go with them.
    #[test]
    fn a_grid_zones_houses_come_with_their_tiles() {
        use ocw_world::buildings::{Building, BuildingKind, Roof};
        use ocw_world::geo::{Projection, UtmFrame, UtmZone};
        use ocw_world::obstacles::{ObstacleKind, WorldObstacles};
        let dir = std::env::temp_dir().join(format!(
            "ocw-stream-grid-details-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos())
        ));
        let mut full = package();
        full.set_projection(Projection::Utm(UtmFrame {
            zone: UtmZone::new(32, false).unwrap(),
            easting0: 766_000.0,
            northing0: 5_232_000.0,
        }));
        // A house 200 m beside the road in every tile.
        let mut houses = BTreeMap::new();
        for k in full.tiles.keys() {
            let (x0, z0) = (k.x as f32 * 1000.0, k.z as f32 * 1000.0);
            houses.insert(
                *k,
                vec![Building {
                    kind: BuildingKind::House,
                    outline: vec![
                        [x0 + 400.0, z0 + 300.0],
                        [x0 + 412.0, z0 + 300.0],
                        [x0 + 412.0, z0 + 310.0],
                        [x0 + 400.0, z0 + 310.0],
                    ],
                    holes: vec![],
                    base_y: 290.0,
                    eave_y: 297.0,
                    roof: Roof::Flat,
                    tags: Default::default(),
                    parts: Default::default(),
                }],
            );
        }
        full.buildings = Some(houses);
        let full = WorldPackage::from_bytes(&full.to_bytes()).unwrap();
        let (zone, files) = ocw_world::grid::files::grid_files(&full).unwrap();
        let root = dir.join("grid");
        for (path, bytes) in &files {
            let p = root.join(path);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, bytes).unwrap();
        }
        let index = ocw_world::grid::files::GridIndex {
            format: ocw_world::grid::files::INDEX_FORMAT,
            version: "test".into(),
            source: full.name.clone(),
            zones: vec![zone],
        };
        std::fs::write(
            root.join(ocw_world::grid::files::INDEX_FILE),
            index.to_json(),
        )
        .unwrap();
        let opts = ocw_worldstore::LoadOptions::new(
            Default::default(),
            ocw_worldstore::WorldCache::new(dir.join("cache")),
        );
        let mut opened = ocw_worldstore::stream::file::open_package(
            root.to_str().unwrap(),
            &opts,
            OpenParams::default(),
        )
        .unwrap();
        assert!(opened.base.package.carries_tile_details());
        assert!(opened.base.package.base().buildings.is_none());
        let obstacles = crate::ride::setup::streamed_obstacles(&opened);
        let net = Arc::new(
            RoadNetwork::new(full.graph.clone().unwrap()).with_obstacles(Some(obstacles.clone())),
        );
        let parts = RideParts {
            route_points: Vec::new(),
            net: Some(net.clone()),
            road_feel: None,
            ground: None,
            obstacles: Some(obstacles.clone()),
            woods: None,
        };
        let whole = WorldObstacles::from_package(&full).unwrap();
        let houses_in = |o: &WorldObstacles, k: TileKey| {
            o.tile_index(k).map_or(0, |i| {
                i.solids()
                    .iter()
                    .filter(|s| s.kind == ObstacleKind::Building)
                    .count()
            })
        };
        let (stream, first) = start(&mut opened, [100.0, 500.0], &[], parts).unwrap();
        assert!(!first.tiles.is_empty());
        for k in first.tiles.keys() {
            assert!(houses_in(&obstacles, *k) > 0, "{k:?}");
            assert_eq!(houses_in(&obstacles, *k), houses_in(&whole, *k), "{k:?}");
        }
        let far = TileKey { x: 12, z: 0 };
        assert!(!first.tiles.contains_key(&far));
        assert_eq!(houses_in(&obstacles, far), 0, "not there yet");
        // Ride east to x = 12 km through the app's own system.
        let mut set = ocw_world::WorldSet::new("local/streamtown-grid", first);
        set.set_tile_keys(0, stream.resident.all_keys().collect::<Vec<_>>());
        let route = ocw_world::Route::from_points(
            "long-road",
            "Long Road",
            vec![[100.0, 300.0, 500.0], [15_900.0, 300.0, 500.0]],
            false,
            6.0,
        )
        .unwrap();
        let mut view = RideView::new(route);
        view.riders.push(ocw_render::RiderView {
            id: ocw_core::RiderId(1),
            name: "Bea Climber".into(),
            state: ocw_sim::RiderState {
                speed: 12.0,
                ..Default::default()
            },
            power_w: 230.0,
            cadence_rpm: None,
            heart_rate_bpm: None,
            is_local: true,
            bike: Default::default(),
            look: None,
            parts: Vec::new(),
            crash: None,
            wobble: 0.0,
            damage: None,
            cue: Default::default(),
            signs: Default::default(),
        });
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .insert_resource(view)
            .insert_resource(PackageWorld {
                set: Arc::new(set),
                loader: None,
            })
            .insert_resource(stream)
            .add_systems(Update, stream_world);
        app.world_mut().resource_mut::<DesktopStream>().intervals_s = [0.0, 0.0, 0.0];
        let mut d = 0.0;
        for i in 0..1600 {
            if d < 11_900.0 {
                d += 25.0;
            }
            app.world_mut().resource_mut::<RideView>().riders[0]
                .state
                .distance = d;
            app.update();
            std::thread::sleep(std::time::Duration::from_millis(2));
            let s = app.world().resource::<DesktopStream>();
            if d >= 11_900.0
                && i > 600
                && s.resident.is_resident(far)
                && houses_in(&obstacles, far) > 0
            {
                break;
            }
        }
        let s = app.world().resource::<DesktopStream>();
        assert!(s.failed.is_empty());
        assert!(s.resident.is_resident(far));
        assert_eq!(houses_in(&obstacles, far), houses_in(&whole, far));
        let start_tile = TileKey { x: 0, z: 0 };
        assert!(!s.resident.is_resident(start_tile));
        assert_eq!(
            houses_in(&obstacles, start_tile),
            0,
            "the houses went with their tile"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Spec 4.7.4 S-1, regression at the app layer (CLAUDE.md): the
    /// desktop rides a 15 km road through a streamed package on a slow
    /// disk, far faster than real time, through its own `stream_world`
    /// system and the renderer's `PackageWorld` – and the drawn world has
    /// the tile under the rider in every frame (nothing ridden or drawn
    /// is waited for), while the tiles behind are dropped.
    #[test]
    fn a_streamed_ride_never_reaches_a_tile_that_is_not_there() {
        ride_streamtown(false);
    }

    /// The same ride in free ride: the junctions ahead are walked on the
    /// task pool, never in the frame (it took 18 ms of a frame every
    /// second on the Black Forest north grid, 2026-12-15), and the ride
    /// still never reaches a tile that is not there.
    #[test]
    fn a_free_ride_walks_the_road_ahead_off_the_frame() {
        let walks = ride_streamtown(true);
        assert!(walks > 0, "the walks ran on the task pool");
    }

    /// Rides Streamtown's long road through the stream; the number of
    /// walks of the road ahead on the task pool.
    fn ride_streamtown(free_ride: bool) -> u32 {
        let dir = std::env::temp_dir().join(format!(
            "ocw-stream-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos())
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("streamtown.ocwpkg");
        let full = package();
        std::fs::write(&path, full.to_bytes()).unwrap();
        let opts = ocw_worldstore::LoadOptions::new(
            Default::default(),
            ocw_worldstore::WorldCache::new(dir.join("cache")),
        );
        let mut opened = ocw_worldstore::stream::file::open_package(
            path.to_str().unwrap(),
            &opts,
            OpenParams::default(),
        )
        .unwrap();
        assert_eq!(
            opened.far.as_ref().unwrap().tiles.len(),
            80,
            "the far level"
        );
        let net = Arc::new(RoadNetwork::new(full.graph.clone().unwrap()));
        // The ride's road feel and ground maps follow the resident tiles.
        let base_only = WorldPackage {
            tiles: Default::default(),
            ..full.clone()
        };
        let road_feel = Arc::new(ocw_world::road_feel::RoadFeelMap::from_package(&base_only));
        let ground = Arc::new(ocw_world::ground::GroundMap::from_package(&base_only));
        let parts = RideParts {
            route_points: Vec::new(),
            net: Some(net.clone()),
            road_feel: Some(road_feel.clone()),
            ground: Some(ground.clone()),
            obstacles: None,
            woods: None,
        };
        let start_at = [100.0, 500.0];
        let ahead = junction_fan(&net, 0, 0.0, true, START_AHEAD_M, STEP_M);
        let (mut stream, first) = start(&mut opened, start_at, &ahead, parts).unwrap();
        // Ready before the ride: the 3 km around the start and 5 km ahead.
        for x in 0..=5 {
            assert!(stream.resident.is_resident(TileKey { x, z: 0 }), "{x}");
        }
        assert!(first.tiles.contains_key(&TileKey { x: 0, z: 0 }));
        // A slow disk from now on: 3 ms per read.
        stream
            .service
            .fetch
            .file()
            .expect("a package file")
            .delay_us
            .store(3000, std::sync::atomic::Ordering::Relaxed);
        stream.intervals_s = [0.0, 0.0, 0.0];
        let mut set = ocw_world::WorldSet::new("local/streamtown", first);
        set.set_far(0, opened.far.take().map(Arc::new));
        set.set_tile_keys(0, stream.resident.all_keys().collect::<Vec<_>>());
        let route = ocw_world::Route::from_points(
            "long-road",
            "Long Road",
            vec![[100.0, 300.0, 500.0], [15_900.0, 300.0, 500.0]],
            false,
            6.0,
        )
        .unwrap();
        let mut view = RideView::new(route);
        view.free_ride = free_ride;
        view.riders.push(ocw_render::RiderView {
            id: ocw_core::RiderId(1),
            name: "Ada Rider".into(),
            state: ocw_sim::RiderState {
                speed: 15.0,
                ..Default::default()
            },
            power_w: 250.0,
            cadence_rpm: None,
            heart_rate_bpm: None,
            is_local: true,
            bike: Default::default(),
            look: None,
            parts: Vec::new(),
            crash: None,
            wobble: 0.0,
            damage: None,
            cue: Default::default(),
            signs: Default::default(),
        });
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .insert_resource(view)
            .insert_resource(PackageWorld {
                set: Arc::new(set),
                loader: None,
            })
            .insert_resource(stream)
            .add_systems(Update, stream_world);
        let mut slowest = 0.0f64;
        let mut d = 0.0;
        while d < 15_700.0 {
            let before = app.world().resource::<DesktopStream>();
            let building = before.view_task.is_some();
            let published = before.stats.published;
            let arrivals = before.resident.loaded_total;
            d += 10.0;
            app.world_mut().resource_mut::<RideView>().riders[0]
                .state
                .distance = d;
            let t = std::time::Instant::now();
            app.update();
            slowest = slowest.max(t.elapsed().as_secs_f64());
            let after = app.world().resource::<DesktopStream>();
            if building {
                assert_eq!(after.resident.loaded_total, arrivals);
            }
            if after.stats.published != published {
                assert!(building, "a view is picked up on a later frame");
                assert!(after.view_task.is_none());
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        let s = app.world().resource::<DesktopStream>();
        assert!(s.stats.frames > 1000, "{:?}", s.stats);
        // A package for the renderer only when the tiles near the rider
        // changed – not for every tile of the road far ahead (the desktop
        // made a new one and a new world set every second on the Black
        // Forest north grid, 2026-12-15): at most one per tile that came
        // or went.
        let came_went = s.resident.loaded_total + s.resident.dropped_total;
        assert!(s.stats.published > 0);
        assert!(
            s.stats.published <= came_went,
            "{} packages for {came_went} tiles that came or went",
            s.stats.published
        );
        assert!(s.stats.published < s.stats.frames / 10, "{:?}", s.stats);
        // The road feel and the ground keep only the tiles near the rider
        // (before, every tile the ride passed stayed).
        let near = s.lamp_pkg.as_ref().map_or(0, |p| p.tiles.len());
        assert!(near > 0);
        assert_eq!(road_feel.tile_count(), near, "road feel");
        assert_eq!(ground.tile_count(), near, "ground");
        assert_eq!(s.stats.frames_missing, 0, "{}", s.status_line());
        assert!(s.failed.is_empty());
        // The road behind is gone, the end of the road is there.
        assert!(!s.resident.is_resident(TileKey { x: 0, z: 0 }));
        assert!(s.resident.is_resident(TileKey { x: 15, z: 0 }));
        let check = |x| drawn_tile(app.world(), &s.resident, [x, 500.0]);
        assert_eq!(check(100.0), Some(false));
        assert_eq!(check(15_500.0), Some(true));
        assert_eq!(check(-50_000.0), None);
        assert!(s.resident.dropped_total > 0);
        let drawn = app
            .world()
            .resource::<PackageWorld>()
            .set
            .home()
            .package()
            .cloned()
            .unwrap();
        assert!(drawn.tiles.contains_key(&TileKey { x: 15, z: 0 }));
        assert!(
            !drawn.tiles.contains_key(&TileKey { x: 2, z: 0 }),
            "kept only near the rider"
        );
        // The frames never waited for the disk (a read takes 3 ms; a
        // frame that waited for a batch of tiles would take far longer).
        assert!(slowest < 0.25, "slowest frame {slowest:.3} s");
        let _ = std::fs::remove_dir_all(&dir);
        s.ahead_walks
    }

    /// Spec 4.7.5 E2 part 2 at the app layer: the desktop rides the made-up
    /// strip's grid (seven 8 km blocks) lean from `--start`, built by the
    /// app's own ride setup – only the start's blocks read –, with at most
    /// three blocks; the rider rides 48 km east through the `stream_world`
    /// system with the app's own game server and client on it. The blocks
    /// ahead come before the rider reaches their line (the road 3 km ahead
    /// is always there), those behind go, the frames never wait, the
    /// server and the client take every network, the rider never jumps at
    /// a change, and the HUD's status line shows the resident blocks.
    #[test]
    fn a_long_lean_ride_loads_and_drops_blocks_off_the_frame() {
        use crate::Args;
        use clap::Parser;
        use ocw_protocol::v1::server_message::Msg as S;
        use ocw_worldstore::stream::made_up;
        let dir = std::env::temp_dir().join(format!(
            "ocw-lean-desktop-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos())
        ));
        let (index, _) = made_up::write_grid(&dir, "2026.12.18", 2000.0, 700);
        let spec = format!("{}#32N", index.display());
        let z = made_up::ROAD_Z;
        let args = Args::parse_from([
            "ocw-desktop",
            "--world",
            &spec,
            "--free-ride",
            "--start",
            &format!("500,{z}"),
            "--world-cache",
            dir.join("cache").to_str().unwrap(),
        ]);
        assert!(lean_start(&args, &spec).is_some(), "a lean ride");
        let setup = crate::ride::setup::build(&args).unwrap();
        let world = setup.world.expect("a world");
        let mut stream = world.stream.expect("streamed");
        let free = setup.free.expect("a free ride");
        {
            let lean = stream.lean.as_mut().expect("the lean ride");
            assert!(
                lean.stats().part.blocks <= 2,
                "only the start's blocks: {}",
                lean.blocks_line()
            );
            lean.check_s = 0.0;
            lean.set_rules(0.0, 3);
        }
        stream.intervals_s = [0.0, 0.0, 0.0];
        // The app's own server and client on the ride's network.
        let mut server = ocw_server::GameServer::new(
            ocw_server::Course::FreeRide {
                net: free.net.clone(),
                start: free.start,
            },
            ocw_server::ServerConfig {
                bots: 0,
                voice: None,
                // Cars all the way (spec 4.7.5 *Road traffic on a lean
                // network*).
                road_traffic: ocw_core::traffic::RoadTraffic::Busy,
                // Wednesday 10 June 2026, 17:30 in Vaduz: how many cars
                // drive follows the place's time of day, and their seed the
                // session's start. On the computer's own clock the road
                // was empty in most runs at night.
                real_epoch_ms: Some(1_781_105_400_000),
                ..Default::default()
            },
        );
        let conn = server.connect();
        let mut client = crate::client::ClientCore::free_ride(
            free.net.clone(),
            "Ada Rider",
            ocw_core::RiderProfile::default(),
        );
        for r in server.handle(conn, &client.hello()) {
            client.on_server_message(&r, 0.0);
        }
        let own = client.rider_id().expect("welcomed");
        let route = ocw_world::Route::from_points(
            "strip",
            "Made-up Road",
            vec![[100.0, 400.0, z], [49_900.0, 400.0, z]],
            false,
            6.0,
        )
        .unwrap();
        let mut view = RideView::new(route);
        view.free_ride = true;
        view.riders.push(ocw_render::RiderView {
            id: own,
            name: "Ada Rider".into(),
            state: ocw_sim::RiderState {
                speed: 15.0,
                ..Default::default()
            },
            power_w: 250.0,
            cadence_rpm: None,
            heart_rate_bpm: None,
            is_local: true,
            bike: Default::default(),
            look: None,
            parts: Vec::new(),
            crash: None,
            wobble: 0.0,
            damage: None,
            cue: Default::default(),
            signs: Default::default(),
        });
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .insert_resource(view)
            .insert_resource(world.render)
            .insert_resource(stream)
            .insert_resource(crate::connection::ClientState(client))
            .insert_resource(free)
            .add_systems(Update, stream_world);
        let mut x = 500.0;
        let mut slowest = 0.0f64;
        let (mut server_changes, mut client_changes) = (0, 0);
        let mut last_server = server.session().network().unwrap().clone();
        let mut last_client = app
            .world()
            .resource::<crate::connection::ClientState>()
            .0
            .free_network()
            .unwrap()
            .clone();
        while x < 48_500.0 {
            x += 100.0;
            // The rider rides on: the server's rider and the drawn one.
            assert!(server.session_mut_for_tests().teleport_to(own, x, z));
            app.world_mut().resource_mut::<RideView>().riders[0]
                .state
                .distance = x - 100.0;
            for _ in 0..3 {
                let mut out = server.tick();
                out.extend(
                    server
                        .take_directed()
                        .into_iter()
                        .filter(|(c, _)| *c == conn)
                        .map(|(_, b)| b),
                );
                let mut c = app
                    .world_mut()
                    .resource_mut::<crate::connection::ClientState>();
                for b in &out {
                    if !matches!(ocw_protocol::decode_server(b), Ok(S::Snapshot(_))) {
                        c.0.on_server_message(b, 0.0);
                    }
                }
            }
            let t = std::time::Instant::now();
            app.update();
            slowest = slowest.max(t.elapsed().as_secs_f64());
            let snet = server.session().network().unwrap().clone();
            if !Arc::ptr_eq(&snet, &last_server) {
                server_changes += 1;
                // No jump: the rider stays where it was.
                let p = server.session().place_of(own).unwrap();
                assert!(
                    (p[0] - x).abs() < 1.0 && (p[1] - z).abs() < 5.0,
                    "the rider at {p:?}, not {x}"
                );
                last_server = snet;
            }
            let cnet = app
                .world()
                .resource::<crate::connection::ClientState>()
                .0
                .free_network()
                .unwrap()
                .clone();
            if !Arc::ptr_eq(&cnet, &last_client) {
                client_changes += 1;
                last_client = cnet.clone();
            }
            let s = app.world().resource::<DesktopStream>();
            let lean = s.lean.as_ref().unwrap();
            assert!(lean.stats().part.blocks <= 3, "{}", lean.blocks_line());
            // Let the workers answer (a frame never waits; the test does):
            // the road blocks and the tiles. This ride is hundreds of times
            // faster than a real one, so without the wait a busy machine's
            // tile worker falls behind and frames count as missing.
            let waiting = |app: &App| {
                let s = app.world().resource::<DesktopStream>();
                s.lean.as_ref().unwrap().busy() || s.resident.pending() > 0
            };
            let mut tries = 0;
            while waiting(&app) {
                std::thread::sleep(std::time::Duration::from_millis(1));
                let t = std::time::Instant::now();
                app.update();
                slowest = slowest.max(t.elapsed().as_secs_f64());
                tries += 1;
                assert!(tries < 20_000, "the worker never answered");
            }
            // The road 3 km ahead is there.
            let s = app.world().resource::<DesktopStream>();
            let net = s.net.as_ref().unwrap();
            let ahead = [(x + 3000.0).min(49_800.0), z];
            let (e, a) = net.nearest_open(ahead).unwrap();
            assert!(
                (net.geometry(e).point_at(a)[0] - ahead[0]).abs() < 30.0,
                "no road 3 km ahead of {x}: {}",
                s.status_line()
            );
        }
        let s = app.world().resource::<DesktopStream>();
        let st = s.lean.as_ref().unwrap().stats();
        assert!(st.part.dropped >= 4, "{st:?}");
        assert!(st.peak_blocks <= 3, "{st:?}");
        // The five blocks after the first two came, each in a change of its
        // own or with a drop; the server and the client took every one.
        assert!(st.part.added >= 7, "{st:?}");
        assert!(st.changes >= 5, "{st:?}");
        assert!(server_changes >= 5, "{server_changes} for {st:?}");
        assert!(client_changes >= 5, "{client_changes} for {st:?}");
        assert!(
            s.stats.published >= st.changes,
            "a graph change must reach the renderer"
        );
        assert_eq!(s.stats.frames_missing, 0, "{}", s.status_line());
        assert!(slowest < 0.25, "slowest frame {slowest:.3} s");
        // All replies have arrived. Poll the same ground with publication
        // due on every frame, without scheduling any more work.
        let published = s.stats.published;
        {
            let mut s = app.world_mut().resource_mut::<DesktopStream>();
            s.intervals_s[0] = f64::INFINITY;
            s.lean.as_mut().unwrap().check_s = f64::INFINITY;
        }
        for _ in 0..12 {
            app.update();
        }
        assert_eq!(
            app.world().resource::<DesktopStream>().stats.published,
            published
        );
        // The rider stops: this ride was a hundred times faster than any
        // car, now they come from both sides (a minute and a half).
        for _ in 0..4500 {
            let mut out = server.tick();
            out.extend(
                server
                    .take_directed()
                    .into_iter()
                    .filter(|(c, _)| *c == conn)
                    .map(|(_, b)| b),
            );
            let mut c = app
                .world_mut()
                .resource_mut::<crate::connection::ClientState>();
            for b in &out {
                if !matches!(ocw_protocol::decode_server(b), Ok(S::Snapshot(_))) {
                    c.0.on_server_message(b, 0.0);
                }
            }
        }
        let s = app.world().resource::<DesktopStream>();
        // The road traffic went on on every network, and the app has the
        // server's cars near the rider at the end of the ride, on roads
        // that came during it.
        let (grown, _) = server.traffic_grown();
        assert!(grown >= 5, "{grown} for {st:?}");
        let sim = server.traffic_sim().expect("road traffic");
        let snet = server.session().network().unwrap();
        let cars = app
            .world()
            .resource::<crate::connection::ClientState>()
            .0
            .vehicles()
            .positions_at(sim.tick());
        assert!(!cars.is_empty(), "no cars at the end of the ride");
        let theirs: std::collections::BTreeMap<u32, [f64; 2]> =
            sim.views(snet).iter().map(|v| (v.id, v.xz)).collect();
        for (id, p) in &cars {
            let q = theirs.get(id).expect("the server's car");
            assert!((p[0] - q[0]).hypot(p[1] - q[1]) < 2.0, "{id}: {p:?} {q:?}");
        }
        let line = s.blocks_line().unwrap();
        assert!(
            line.starts_with("road blocks ") && line.contains(" of 7 ("),
            "{line}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// [`package`] on a files site, opened over HTTP: the site, the opened
    /// package, the whole one and the cache's folder.
    fn town_on_a_site(
        name: &str,
    ) -> (
        ocw_worldstore::serve::RangeServer,
        OpenedPackage,
        WorldPackage,
        std::path::PathBuf,
    ) {
        use ocw_world::manifest::{
            Manifest, RootKeyPair, SignedManifest, SigningKeyPair, TrustStore,
        };
        use ocw_worldstore::http::{HostList, HttpConfig, HttpRangeFetch};
        let dir = std::env::temp_dir().join(format!(
            "ocw-stream-http-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos())
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        let root = RootKeyPair::from_seed("Fictional root", [7; 32]);
        let cert = root.certify(
            "s",
            SigningKeyPair::public_key_of([8; 32]),
            now - 10,
            now + 3600,
        );
        let key = SigningKeyPair::new([8; 32], cert).unwrap();
        let full = package();
        let bytes = full.to_bytes();
        let mut m =
            Manifest::new("test/streamtown", "Streamtown", 1, now - 5, "test", vec![]).unwrap();
        m.add_file("streamtown.ocwpkg", &bytes).unwrap();
        let site = ocw_worldstore::serve::RangeServer::memory([
            ("w/test/streamtown/latest".to_string(), b"1\n".to_vec()),
            (
                "w/test/streamtown/1/manifest.json".to_string(),
                SignedManifest::signed(&m, &key).to_json().into_bytes(),
            ),
            ("w/test/streamtown/1/streamtown.ocwpkg".to_string(), bytes),
        ]);
        let opened = ocw_worldstore::stream::file::open_http(
            "test/streamtown",
            &format!("{}/w/", site.url()),
            ocw_worldstore::stream::file::HttpOpen {
                trust: TrustStore::new([root.public()]),
                now_unix_s: now,
                cache_dir: dir.join(ocw_worldstore::stream::disk::STREAM_DIR),
                cache_budget: 1 << 30,
                pinned: None,
                http: HttpRangeFetch::new(HttpConfig::fast(HostList::local_only())),
            },
            OpenParams::default(),
        )
        .unwrap();
        assert!(opened.url.is_some(), "streamed from the site");
        (site, opened, full, dir)
    }

    /// Regression (the ride page's report of 2026-12-27, the desktop's
    /// side): the network is away while the first tiles are asked for.
    /// The ride does not begin on the coarse ground: the tile under the
    /// rider is asked for until it is there.
    #[test]
    fn a_start_waits_for_the_ground_that_did_not_come() {
        let (site, mut opened, full, dir) = town_on_a_site("ground");
        site.set_down(true);
        let parts = RideParts {
            route_points: Vec::new(),
            net: Some(Arc::new(RoadNetwork::new(full.graph.clone().unwrap()))),
            road_feel: None,
            ground: None,
            obstacles: None,
            woods: None,
        };
        let (_, first) = std::thread::scope(|s| {
            s.spawn(|| {
                std::thread::sleep(std::time::Duration::from_millis(1500));
                site.set_down(false);
            });
            start(&mut opened, [100.0, 500.0], &[], parts).unwrap()
        });
        assert!(first.tiles.contains_key(&TileKey { x: 0, z: 0 }));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Spec 4.7.4 S-2, at the app layer: the desktop streams Streamtown
    /// from a files site (a local HTTP server), the network goes mid-ride –
    /// the ride goes on in what is on the device (no tile is a failure, the
    /// drawn world always has the tile under the rider), the road network
    /// gets the cached area (the long road leaves it, so no path plans onto
    /// it) and the HUD says how far the cache reaches; back online all of
    /// it is lifted.
    #[test]
    fn the_network_goes_mid_ride_and_the_ride_stays_in_the_cached_area() {
        let (site, mut opened, full, dir) = town_on_a_site("ride");
        let net = Arc::new(RoadNetwork::new(full.graph.clone().unwrap()));
        let parts = RideParts {
            route_points: Vec::new(),
            net: Some(net.clone()),
            road_feel: None,
            ground: None,
            obstacles: None,
            woods: None,
        };
        let ahead = junction_fan(&net, 0, 0.0, true, START_AHEAD_M, STEP_M);
        let (mut stream, first) = start(&mut opened, [100.0, 500.0], &ahead, parts).unwrap();
        // The ride starts with its first 5 km on the device.
        for x in 0..=5 {
            assert!(stream.resident.is_resident(TileKey { x, z: 0 }), "{x}");
        }
        stream.intervals_s = [0.0, 0.0, 0.0];
        let mut set = ocw_world::WorldSet::new("test/streamtown", first);
        set.set_tile_keys(0, stream.resident.all_keys().collect::<Vec<_>>());
        let route = ocw_world::Route::from_points(
            "long-road",
            "Long Road",
            vec![[100.0, 300.0, 500.0], [15_900.0, 300.0, 500.0]],
            false,
            6.0,
        )
        .unwrap();
        let mut view = RideView::new(route);
        view.riders.push(ocw_render::RiderView {
            id: ocw_core::RiderId(1),
            name: "Bea Climber".into(),
            state: ocw_sim::RiderState {
                speed: 12.0,
                ..Default::default()
            },
            power_w: 220.0,
            cadence_rpm: None,
            heart_rate_bpm: None,
            is_local: true,
            bike: Default::default(),
            look: None,
            parts: Vec::new(),
            crash: None,
            wobble: 0.0,
            damage: None,
            cue: Default::default(),
            signs: Default::default(),
        });
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .insert_resource(view)
            .insert_resource(PackageWorld {
                set: Arc::new(set),
                loader: None,
            })
            .insert_resource(stream)
            .add_systems(Update, stream_world);
        let ride = |app: &mut App, from: f64, to: f64| {
            let mut d = from;
            let mut notes = Vec::new();
            let mut area = false;
            while d < to {
                d += 10.0;
                app.world_mut().resource_mut::<RideView>().riders[0]
                    .state
                    .distance = d;
                app.update();
                let s = app.world().resource::<DesktopStream>();
                if let Some(n) = s.remote.as_ref().and_then(|r| r.note.clone()) {
                    notes.push(n);
                }
                area |= net.cached_area().is_some();
                std::thread::sleep(std::time::Duration::from_millis(3));
            }
            (notes, area)
        };
        // Online: 2 km.
        let (notes, area) = ride(&mut app, 0.0, 2000.0);
        assert!(notes.is_empty() && !area, "online: {notes:?}");
        // The network goes: 1.5 km more, inside what came before.
        site.set_down(true);
        let (mut notes, mut area) = ride(&mut app, 2000.0, 3500.0);
        // Under load the background fetch may need longer to notice the
        // outage: wait on the condition, not on a fixed ride time.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while !(area
            && notes
                .iter()
                .any(|n| n.starts_with("Offline – the world is cached for")))
            && std::time::Instant::now() < deadline
        {
            let (n, a) = ride(&mut app, 3500.0 - 10.0, 3500.0);
            notes.extend(n);
            area |= a;
        }
        let s = app.world().resource::<DesktopStream>();
        assert!(area, "the cached area is on the network");
        assert!(
            notes
                .iter()
                .any(|n| n.starts_with("Offline – the world is cached for")),
            "{notes:?}"
        );
        assert_eq!(s.stats.frames_missing, 0, "{}", s.status_line());
        assert!(s.failed.is_empty(), "offline is no failure: {:?}", s.failed);
        if let Some(a) = net.cached_area() {
            // The long road runs through tiles that never came: no path
            // plans onto it.
            assert!(!a.has_polyline(&[[100.0, 500.0], [15_900.0, 500.0]]));
            assert!(a.has_point([2500.0, 500.0]));
        }
        // Back online: lifted, and the ride streams on to the end.
        site.set_down(false);
        app.world()
            .resource::<DesktopStream>()
            .service
            .fetch
            .http()
            .expect("over HTTP")
            .retry_now();
        let _ = ride(&mut app, 3500.0, 15_000.0);
        // The reconnect runs in the background: under load (and with coarse
        // sleeps on Windows) the ride may end before it is lifted, so wait
        // for the condition at the end of the road, with a generous deadline.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while (net.cached_area().is_some()
            || app
                .world()
                .resource::<DesktopStream>()
                .remote
                .as_ref()
                .is_some_and(|r| r.note.is_some())
            || !app
                .world()
                .resource::<DesktopStream>()
                .resident
                .is_resident(TileKey { x: 14, z: 0 }))
            && std::time::Instant::now() < deadline
        {
            let _ = ride(&mut app, 14_990.0, 15_000.0);
        }
        let s = app.world().resource::<DesktopStream>();
        assert!(net.cached_area().is_none(), "lifted back online");
        assert!(s.remote.as_ref().unwrap().note.is_none());
        assert_eq!(s.stats.frames_missing, 0, "{}", s.status_line());
        assert!(s.resident.is_resident(TileKey { x: 14, z: 0 }));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
