//! A streamed grid world in the studio (spec 4.7.4 *Streamed grid worlds*,
//! 14 Phase 16 *Built (streamed grids)*): File → Open, `studio open` and
//! `--world` take a grid version as the game does – a folder with
//! `root.json` (or `grid.json`), that file, a grid's `…/grid/latest`, each
//! with an optional `#ZONE`, or the same on a files site (`https://…`).
//!
//! It opens **lean**, like the browser's ride: the signed root and block
//! manifests are checked, then only the graph blocks near the camera's
//! start (the middle of the zone) are fetched and joined; the next ones
//! come as the camera flies near them ([`LEAN_GROW_REACH_M`]). The 1 km
//! tiles stream around the camera – the editor flies anywhere, so the
//! residency follows the flying camera and the point ahead of it, never a
//! road ahead – through the same tile service, residency and far level as
//! the desktop's streamed ride (`apps/desktop/src/world_stream.rs`).
//!
//! The 2D map draws the roads and routes of the blocks loaded so far,
//! grows with them and shades the blocks not loaded yet; the Routes
//! workspace routes on the loaded part of the graph (its indices stay
//! valid as it grows); the World panel's rows say version, zone, signer
//! and the counts of blocks and tiles. **World patches are not offered on
//! a grid** (spec 16H Q25 (c): no patches on grids): views, selection, map and routes
//! work, every patch edit is refused with [`READ_ONLY`].
//!
//! [`LEAN_GROW_REACH_M`]: ocw_worldstore::stream::grid::LEAN_GROW_REACH_M

use std::collections::BTreeSet;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};

use bevy::prelude::*;
use ocw_render::RideView;
use ocw_render::package::PackageWorld;
use ocw_world::WorldPackage;
use ocw_world::package::TileKey;
use ocw_worldstore::details::WorldDetails;
use ocw_worldstore::stream::driver::is_offline_error;
use ocw_worldstore::stream::file::{LeanBlocks, LeanOpened, OpenParams, TileService};
use ocw_worldstore::stream::resident::{Residency, ResidentTiles};
use ocw_worldstore::stream::schedule::corridor_tiles;

use crate::world::LoadSettings;

/// Why a grid's world cannot be patched in the studio (spec 16H Q25).
pub const READ_ONLY: &str = "a streamed grid takes no world patches: fix the map in OpenStreetMap and the next grid version brings it to everyone (spec 14 Phase 16, 16H Q25); views, the map, routes and the info work";

/// Seconds between the residency plans around the camera.
pub const PLAN_INTERVAL_S: f64 = 0.25;
/// Seconds between two packages for the renderer.
pub const PUBLISH_INTERVAL_S: f64 = 0.5;
/// Seconds between two looks for the graph blocks near the camera.
pub const BLOCK_CHECK_S: f64 = 1.0;
/// The studio's memory budget of decoded tiles (as the desktop's).
pub const TILE_BUDGET_BYTES: u64 = 256 << 20;
/// The open waits at most this long for the first tiles (s).
pub const START_TIMEOUT_S: f64 = 120.0;

/// `spec` names a grid version: on this computer (a folder with
/// `root.json`, `latest` or `grid.json`, or one of those files) or on a
/// files site (`https://…/root.json`, the earth's with `#LAT,LON`), with
/// `#ZONE`.
pub fn is_grid(spec: &str) -> bool {
    if is_url(spec) {
        return ocw_worldstore::stream::grid::is_grid_url(spec);
    }
    ocw_worldstore::stream::file::grid_spec(spec).is_some()
}

pub fn is_url(spec: &str) -> bool {
    spec.starts_with("https://") || spec.starts_with("http://")
}

/// A grid zone opened for the studio (not shown yet).
pub struct GridLoaded {
    pub spec: String,
    pub lean: LeanOpened,
    pub details: WorldDetails,
    pub map: crate::map::MapData,
    /// Where the camera starts: above the middle of the zone.
    pub start: [f64; 3],
}

/// Opens grid `spec` lean: the root checked, the graph blocks around the
/// middle of the zone joined, the coarse far level built (all tiles on
/// this computer; over HTTP the tiles already in the cache).
pub fn load(spec: &str, settings: &LoadSettings) -> Result<GridLoaded, String> {
    use ocw_worldstore::stream::file;
    if ocw_worldstore::retired::is_published_grid(spec) {
        return Err(ocw_worldstore::retired::GONE.into());
    }
    let opts = settings.options()?;
    let params = OpenParams {
        far_spacing_m: Some(ocw_render::far_terrain::FAR_SPACING_M),
        ..OpenParams::default()
    };
    let mut shown = 0usize;
    let mut on_block = |b: &ocw_worldstore::stream::grid::BlockProgress| {
        if b.done == b.wanted.len() || b.done >= shown + 4 || b.done == 0 {
            shown = b.done;
            info!("{}", b.line());
        }
    };
    let lean = if is_url(spec) {
        use ocw_worldstore::http::{HttpConfig, HttpRangeFetch};
        use ocw_worldstore::stream::disk::{RegionChunks, STREAM_DIR, budget_of_gb};
        let hosts = ocw_client::public::world_hosts(&settings.world_hosts);
        hosts.check(spec)?;
        let root = opts.cache.root().to_path_buf();
        let http = file::HttpOpen {
            trust: opts.trust.clone(),
            now_unix_s: opts.now_unix_s,
            cache_dir: root.join(STREAM_DIR),
            cache_budget: budget_of_gb(settings.cache_gb),
            pinned: Some(Arc::new(RegionChunks::in_cache(&root))),
            http: HttpRangeFetch::new(HttpConfig {
                hosts,
                ..HttpConfig::default()
            }),
        };
        file::open_grid_http_lean(spec, http, params, None, &mut on_block)?
    } else {
        let g = file::grid_spec(spec).ok_or_else(|| format!("{spec}: not a grid version"))?;
        file::open_grid_lean(&g, &opts, params, None, &mut on_block).map_err(|e| e.to_string())?
    };
    let w = &lean.opened.world;
    let details = WorldDetails::of(w, &[]);
    let mid = ocw_worldstore::stream::grid::zone_middle(&lean.blocks.zone.zone)?;
    let ground = lean
        .opened
        .far
        .as_ref()
        .and_then(|f| f.surface_height(mid[0], mid[1]))
        .unwrap_or(0.0);
    let start = [mid[0], ground + crate::flight::START_HEIGHT_M, mid[1]];
    let map = map_data(&lean.opened.world.package, lean.opened.far.as_ref(), None);
    info!(
        "grid {}: {} of {} graph blocks around the middle, {} tiles, opened in {:.0} ms",
        spec,
        lean.part.blocks().len(),
        lean.blocks.zone.zone.blocks.len(),
        lean.blocks.zone.zone.tiles.len(),
        lean.opened.open_ms
    );
    Ok(GridLoaded {
        spec: spec.into(),
        lean,
        details,
        map,
        start,
    })
}

/// The map of a grid zone: the roads and routes of `pkg` (the graph part
/// loaded), the zone's extent and land use from its far level; `land`:
/// the raster made before (the far level does not change as blocks come).
pub fn map_data(
    pkg: &WorldPackage,
    far: Option<&WorldPackage>,
    land: Option<ocw_map::LandRaster>,
) -> crate::map::MapData {
    let mut p = pkg.clone();
    if land.is_none()
        && let Some(f) = far
    {
        p.landuse = f.landuse.clone();
    }
    let mut m = crate::map::map_data(&p);
    if land.is_some() {
        m.land = land;
    }
    m
}

/// The blocks of the zone on the map: each block's square and whether it
/// is loaded (the map shades the others: where the loaded area ends).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LoadedArea {
    pub blocks: Vec<([f64; 2], [f64; 2], bool)>,
    pub loaded: usize,
}

impl LoadedArea {
    pub fn of(
        zone: &ocw_world::grid::files::ZoneEntry,
        part: &ocw_world::grid::part::GraphPart,
    ) -> Self {
        let Ok(frame) = zone.frame() else {
            return Self::default();
        };
        let blocks: Vec<_> = zone
            .blocks
            .iter()
            .filter_map(|b| ocw_world::grid::GridBlock::parse(&b.name))
            .map(|b| {
                let (lo, hi) = b.rect_in(&frame);
                (lo, hi, part.has(&b))
            })
            .collect();
        let loaded = blocks.iter().filter(|b| b.2).count();
        Self { blocks, loaded }
    }

    /// The sides of the loaded blocks that border no other loaded block:
    /// the loaded area's edge (segments, package metres).
    pub fn edge(&self) -> Vec<([f64; 2], [f64; 2])> {
        let loaded: Vec<_> = self.blocks.iter().filter(|b| b.2).collect();
        let near = |a: f64, b: f64| (a - b).abs() < 1.0;
        let has = |lo: [f64; 2], hi: [f64; 2]| {
            loaded.iter().any(|b| {
                near(b.0[0], lo[0])
                    && near(b.0[1], lo[1])
                    && near(b.1[0], hi[0])
                    && near(b.1[1], hi[1])
            })
        };
        let mut out = Vec::new();
        for (lo, hi, _) in &loaded {
            let (w, h) = (hi[0] - lo[0], hi[1] - lo[1]);
            let sides = [
                // west, east, north (small z), south
                ([lo[0], lo[1]], [lo[0], hi[1]], [-w, 0.0]),
                ([hi[0], lo[1]], [hi[0], hi[1]], [w, 0.0]),
                ([lo[0], lo[1]], [hi[0], lo[1]], [0.0, -h]),
                ([lo[0], hi[1]], [hi[0], hi[1]], [0.0, h]),
            ];
            for (a, b, d) in sides {
                if !has([lo[0] + d[0], lo[1] + d[1]], [hi[0] + d[0], hi[1] + d[1]]) {
                    out.push((a, b));
                }
            }
        }
        out
    }
}

/// The World panel's rows of a grid zone (spec 16A: what the studio shows
/// of the open world).
pub fn grid_rows(
    spec: &str,
    details: &WorldDetails,
    world: &ocw_worldstore::LoadedWorld,
    pkg: &WorldPackage,
    area: &LoadedArea,
    tiles: (usize, usize),
) -> Vec<(String, String)> {
    let mut rows: Vec<(String, String)> = Vec::new();
    let mut row = |label: &str, value: String| rows.push((label.into(), value));
    row("Region", details.region.clone());
    row("World", "a streamed grid (spec 4.7.4)".into());
    if let Some(g) = &world.grid {
        row("Grid version", g.version.clone());
        row("Zone", g.zone.clone());
        row(
            "Root",
            g.root_sha256.map_or_else(
                || "unsigned grid.json".into(),
                |h| short_hash(&h.to_string()),
            ),
        );
    }
    row("Signing", signer_text(&world.trust));
    row("Source", ocw_worldstore::shown::spec(spec));
    row(
        "Graph blocks",
        format!(
            "{} of {} loaded (more load as the camera flies near them)",
            area.loaded,
            area.blocks.len()
        ),
    );
    row(
        "Tiles",
        format!(
            "{} of {} resident around the camera, {:.0} m",
            tiles.0, tiles.1, pkg.tile_size_m
        ),
    );
    row("Projection", pkg.projection().describe());
    if let Some(a) = details.area_km2 {
        row("Area", format!("{a:.1} km2"));
    }
    if let Some((lo, hi)) = details.elevation_m {
        row("Elevation", format!("{lo:.0} - {hi:.0} m"));
    }
    row("Roads", crate::info::roads_text(pkg));
    row(
        "Routes",
        if pkg.routes.is_empty() {
            "none in the loaded blocks".into()
        } else {
            format!(
                "{} in the loaded blocks: {}",
                pkg.routes.len(),
                pkg.routes
                    .iter()
                    .map(|r| r.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        },
    );
    if let Some(tz) = &details.time_zone {
        row("Time zone", tz.clone());
    }
    row(
        "Editing",
        "read-only: map fixes go to OpenStreetMap (16H Q25)".into(),
    );
    let credits: Vec<String> = details
        .attributions
        .iter()
        .map(|a| format!("{} ({})", a.source, a.licence))
        .collect();
    if !credits.is_empty() {
        row("Credits", credits.join("; "));
    }
    rows
}

fn short_hash(h: &str) -> String {
    h.chars().take(16).collect::<String>() + "…"
}

/// "verified: Open Cycling World root", "unofficial: …", or why not.
pub fn signer_text(t: &ocw_world::manifest::TrustStatus) -> String {
    use ocw_world::manifest::TrustStatus;
    match t {
        TrustStatus::Trusted(s) if s.root_user => {
            format!("unofficial: signed by '{}' (unverified name)", s.root_name)
        }
        TrustStatus::Trusted(s) if s.root_dev_only => {
            format!("development root '{}'", s.root_name)
        }
        TrustStatus::Trusted(s) => format!("verified: {}", s.root_name),
        TrustStatus::Untrusted(why) => format!("not verified ({why})"),
    }
}

/// A graph block fetched on its thread: its place in the zone's list and
/// its checked bytes (or why not).
type BlockAnswer = (usize, Result<Vec<u8>, String>);

/// The streamed grid of the open world: its tiles around the camera and
/// its graph blocks as the camera nears them.
#[derive(Resource)]
pub struct GridStream {
    pub spec: String,
    pub resident: ResidentTiles,
    service: TileService,
    pub failed: BTreeSet<TileKey>,
    pub part: ocw_world::grid::part::GraphPart,
    pub blocks: LeanBlocks,
    /// Blocks asked for and not joined yet.
    pub asked: BTreeSet<usize>,
    block_tx: Sender<BlockAnswer>,
    block_rx: Mutex<Receiver<BlockAnswer>>,
    /// The light package (graph, routes, far tiles): the map's and the
    /// routes' world; grows with the blocks.
    pub world: ocw_worldstore::LoadedWorld,
    pub far: Option<Arc<WorldPackage>>,
    pub details: WorldDetails,
    pub area: LoadedArea,
    last_plan_s: f64,
    last_publish_s: f64,
    last_blocks_s: f64,
    /// Packages handed to the renderer, blocks joined (tests, the log).
    pub published: u64,
    pub grown: u64,
    /// The intervals (tests run faster than real time).
    pub intervals_s: [f64; 3],
}

impl GridStream {
    /// "tiles 42 resident (12.3 MB), 3 of 9 blocks, 0 failed".
    pub fn status_line(&self) -> String {
        format!(
            "grid {}: {} of {} tiles resident ({:.1} MB), {} pending; graph blocks {} of {} ({} asked); {} failed",
            self.spec,
            self.resident.len(),
            self.resident.tile_count(),
            self.resident.resident_bytes() as f64 / 1e6,
            self.resident.pending(),
            self.area.loaded,
            self.area.blocks.len(),
            self.asked.len(),
            self.failed.len()
        )
    }

    /// The World panel's rows now.
    pub fn rows(&self) -> Vec<(String, String)> {
        grid_rows(
            &self.spec,
            &self.details,
            &self.world,
            &self.world.package,
            &self.area,
            (self.resident.len(), self.resident.tile_count()),
        )
    }
}

/// The residency around a camera whose renderer ring is `ring`.
fn residency(ring: i32) -> Residency {
    Residency {
        fetch_radius: ring,
        keep_radius: ring + 2,
        budget_bytes: TILE_BUDGET_BYTES,
    }
}

/// Shows `loaded` in the studio: the first tiles around the start (waited
/// for, the open is still preparing), the renderer's world set, the
/// World document (read-only), the map and the stream.
pub fn show(
    world: &mut World,
    loaded: GridLoaded,
    now_s: f64,
    rebuild: bool,
) -> Result<(), String> {
    let GridLoaded {
        spec,
        mut lean,
        details,
        map,
        start,
    } = loaded;
    let o = &mut lean.opened;
    let service = o.serve();
    let mut resident = ResidentTiles::new(o.base.package.take(), &o.base.file, residency(3));
    resident.set_ortho_head(o.ortho.as_ref().map(|x| x.head.clone()));
    let at = [start[0], start[2]];
    let first = resident.update(at);
    service.request(&first);
    let t0 = std::time::Instant::now();
    let mut failed = BTreeSet::new();
    let mut left = first.len();
    while left > 0 {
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
            if let Ok(t) = r {
                resident.arrive_ortho(k, t);
            }
        }
        if t0.elapsed().as_secs_f64() > START_TIMEOUT_S {
            return Err(format!(
                "the grid's first tiles did not load in {START_TIMEOUT_S} s ({left} of {} missing; {})",
                first.len(),
                service.state()
            ));
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    let keep = resident.policy.keep_radius;
    let pkg = Arc::new(
        resident
            .take_package_within(at, keep)
            .unwrap_or_else(|| resident.streamed().package(Vec::new())),
    );
    info!(
        "grid {spec}: started with {} tiles ({:.1} MB) in {:.0} ms",
        resident.len(),
        resident.resident_bytes() as f64 / 1e6,
        t0.elapsed().as_secs_f64() * 1000.0
    );
    let far = o.far.take().map(Arc::new);
    let light = o.world.clone();
    let mut set =
        ocw_world::world_set::WorldSet::new(&light.identity.id, Arc::new(light.package.clone()));
    set.set_streamed(0, Some(pkg.clone()));
    set.set_far(0, far.clone());
    set.set_tile_keys(0, resident.all_keys().collect::<Vec<_>>());
    world.insert_resource(PackageWorld {
        set: Arc::new(set),
        loader: None,
    });
    ocw_ui::world_stream::publish(world, 0, pkg, None, None);
    if let Some(mut view) = world.get_resource_mut::<RideView>() {
        view.free_ride = true;
        view.riders.clear();
    }
    let model = world.resource::<crate::flight::StudioFlight>().flight.model;
    world.insert_resource(crate::flight::StudioFlight::at(start, 0.0, model));
    let start_view = world.resource::<crate::flight::StudioFlight>().view();
    world.resource_mut::<RideView>().flight = Some(start_view);
    if rebuild {
        ocw_render::rebuild_scene(world);
    }
    let area = LoadedArea::of(&lean.blocks.zone.zone, &lean.part);
    let package = studio_package(&light.package, &light.path, &lean.part);
    crate::edit::open_world_doc(world, &spec, &details, package, now_s);
    let (tx, rx) = channel();
    let stream = GridStream {
        spec: spec.clone(),
        resident,
        service,
        failed,
        part: lean.part,
        blocks: lean.blocks,
        asked: BTreeSet::new(),
        block_tx: tx,
        block_rx: Mutex::new(rx),
        world: light,
        far,
        details: details.clone(),
        area: area.clone(),
        last_plan_s: f64::NEG_INFINITY,
        last_publish_s: f64::NEG_INFINITY,
        last_blocks_s: f64::NEG_INFINITY,
        published: 1,
        grown: 0,
        intervals_s: [PLAN_INTERVAL_S, PUBLISH_INTERVAL_S, BLOCK_CHECK_S],
    };
    let rows = stream.rows();
    world.insert_resource(stream);
    world.insert_resource(crate::world::OpenWorld {
        spec,
        details,
        rows,
        map,
        land_texture: Default::default(),
        map_view: None,
        surround: Default::default(),
        aerial: None,
        fit_all: false,
        loaded: Some(area),
    });
    Ok(())
}

/// The studio's package of a grid: read-only ([`READ_ONLY`]), the index
/// file as its file (no patch next to it is looked for).
fn studio_package(
    pkg: &WorldPackage,
    index: &std::path::Path,
    part: &ocw_world::grid::part::GraphPart,
) -> crate::patch::StudioPackage {
    let mut p = crate::patch::StudioPackage::new(Arc::new(pkg.clone()), index.to_path_buf(), None);
    p.read_only = Some(READ_ONLY.into());
    p.numbering = Some(Arc::new(part.numbering().clone()));
    p
}

/// Each frame: the tiles that came, the residency around the camera, the
/// renderer's package, and the graph blocks near the camera.
pub fn stream_grid(world: &mut World) {
    let Some(mut s) = world.remove_resource::<GridStream>() else {
        return;
    };
    let now = world
        .get_resource::<Time<Real>>()
        .map_or(0.0, |t| t.elapsed_secs_f64());
    // 1. What came.
    let (tiles, orthos) = s.service.take();
    for (key, r) in tiles {
        if let Err(e) = r.and_then(|b| s.resident.arrive(key, &b)) {
            s.resident.failed(key);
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
            Ok(t) => s.resident.arrive_ortho(key, t),
            Err(e) => warn!("orthophoto of tile {},{}: {e}", key.x, key.z),
        }
    }
    let focus = world
        .get_resource::<RideView>()
        .and_then(ocw_render::flight_world::stream_focus);
    let [plan_s, publish_s, blocks_s] = s.intervals_s;
    if let Some(f) = &focus {
        let c = f.centre;
        // 2. The tiles around the camera and the point ahead of it.
        if now - s.last_plan_s >= plan_s {
            s.last_plan_s = now;
            s.resident.policy = residency(f.radius.max(2) + 1);
            let size = f64::from(s.world.package.tile_size_m);
            let ahead = f
                .ahead
                .map(|a| corridor_tiles(&[a], size, size))
                .unwrap_or_default();
            let wanted: Vec<(TileKey, usize)> = s
                .resident
                .update_ahead(c, &ahead)
                .into_iter()
                .filter(|(k, _)| !s.failed.contains(k))
                .collect();
            s.service.request(&wanted);
        }
        // 3. The graph blocks near the camera.
        if now - s.last_blocks_s >= blocks_s {
            s.last_blocks_s = now;
            ask_blocks(&mut s, c);
        }
    }
    let grew = join_blocks(&mut s);
    // 4. The resident tiles near the camera for the renderer.
    if let Some(f) = &focus
        && (now - s.last_publish_s >= publish_s || grew)
    {
        let keep = s.resident.policy.keep_radius;
        if let Some(pkg) = s.resident.take_package_within(f.centre, keep) {
            s.last_publish_s = now;
            ocw_ui::world_stream::publish(world, 0, Arc::new(pkg), None, None);
            s.published += 1;
            if let Some(mut w) = world.get_resource_mut::<crate::world::OpenWorld>() {
                w.rows = s.rows();
            }
        }
    }
    if grew {
        grown(world, &s);
    }
    world.insert_resource(s);
}

/// Asks for the blocks within reach of `at` the part lacks (on a thread
/// each: a block is fetched, or read from this computer, and checked).
fn ask_blocks(s: &mut GridStream, at: [f64; 2]) {
    let want: Vec<usize> = s
        .blocks
        .zone
        .wanted(&s.part, at)
        .into_iter()
        .filter(|i| !s.asked.contains(i))
        .collect();
    for i in want {
        s.asked.insert(i);
        info!(
            "grid {}: graph block {} asked for (the camera nears it)",
            s.spec, s.blocks.zone.zone.blocks[i].name
        );
        let (blocks, tx) = (s.blocks.clone(), s.block_tx.clone());
        std::thread::spawn(move || {
            let _ = tx.send((i, blocks.get(i).map(|(b, _)| b)));
        });
    }
}

/// Joins the blocks that came into the part and the streamed base:
/// whether the graph grew.
fn join_blocks(s: &mut GridStream) -> bool {
    let arrived: Vec<_> = match s.block_rx.lock() {
        Ok(rx) => rx.try_iter().collect(),
        Err(_) => Vec::new(),
    };
    let mut bytes = Vec::new();
    for (i, got) in arrived {
        match got {
            Ok(b) => bytes.push(b),
            Err(e) => {
                // Asked for again at the next look.
                s.asked.remove(&i);
                warn!(
                    "grid {}: graph block {}: {e}",
                    s.spec, s.blocks.zone.zone.blocks[i].name
                );
            }
        }
    }
    if bytes.is_empty() {
        return false;
    }
    let t0 = std::time::Instant::now();
    let blocks = match s.blocks.zone.read(&bytes) {
        Ok(b) => b,
        Err(e) => {
            warn!("grid {}: graph blocks not read: {e}", s.spec);
            return false;
        }
    };
    drop(bytes);
    match ocw_world::grid::assemble::grow_part_into(&mut s.part, s.resident.streamed_mut(), blocks)
    {
        Ok((_, true)) => {}
        Ok((_, false)) => return false,
        Err(e) => {
            warn!("grid {}: graph blocks not joined: {e}", s.spec);
            return false;
        }
    }
    s.asked.retain(|i| {
        ocw_world::grid::GridBlock::parse(&s.blocks.zone.zone.blocks[*i].name)
            .is_some_and(|b| !s.part.has(&b))
    });
    let base = s.resident.streamed().base();
    let pkg = &mut s.world.package;
    pkg.graph = base.graph.clone();
    pkg.routes = base.routes.clone();
    if base.places.is_some() {
        pkg.places = base.places.clone();
    }
    s.area = LoadedArea::of(&s.blocks.zone.zone, &s.part);
    s.grown += 1;
    let (v, e) = s.part.size();
    info!(
        "grid {}: the road graph grew to {} of {} graph blocks ({v} vertices, {e} edges) in {:.0} ms",
        s.spec,
        s.area.loaded,
        s.area.blocks.len(),
        t0.elapsed().as_secs_f64() * 1000.0
    );
    true
}

/// The map, the routes and the panel after the graph grew.
fn grown(world: &mut World, s: &GridStream) {
    if let Some(mut w) = world.get_resource_mut::<crate::world::OpenWorld>() {
        let land = w.map.land.take();
        w.map = map_data(&s.world.package, s.far.as_deref(), land);
        w.loaded = Some(s.area.clone());
        w.rows = s.rows();
    }
    if let Some(mut studio) = world.get_resource_mut::<crate::edit::Studio>() {
        let package = studio_package(&s.world.package, &s.world.path, &s.part);
        studio.grow_package(package);
    }
}

/// Loads every graph block of the zone the part lacks, now (a route of
/// the grid that runs through blocks the camera has not been near: its
/// edges are only known by id, not by place); how many were fetched.
pub fn load_all_blocks(world: &mut World) -> Result<usize, String> {
    let mut s = world
        .remove_resource::<GridStream>()
        .ok_or("no streamed grid is open")?;
    let missing: Vec<usize> = s
        .blocks
        .zone
        .zone
        .blocks
        .iter()
        .enumerate()
        .filter(|(_, b)| {
            ocw_world::grid::GridBlock::parse(&b.name).is_some_and(|g| !s.part.has(&g))
        })
        .map(|(i, _)| i)
        .collect();
    info!(
        "grid {}: loading the zone's other {} graph blocks",
        s.spec,
        missing.len()
    );
    for &i in &missing {
        s.asked.insert(i);
        let got = s.blocks.get(i).map(|(b, _)| b);
        let _ = s.block_tx.send((i, got));
    }
    if join_blocks(&mut s) {
        grown(world, &s);
    }
    let left = s.area.blocks.len() - s.area.loaded;
    world.insert_resource(s);
    if left > 0 {
        return Err(format!(
            "{left} graph blocks could not be loaded (see the log)"
        ));
    }
    Ok(missing.len())
}

/// `world.stream`: the grid's streaming state in the console.
fn status(world: &mut World) -> Result<String, String> {
    world
        .get_resource::<GridStream>()
        .map(GridStream::status_line)
        .ok_or_else(|| "no streamed grid is open".into())
}

pub struct GridPlugin;

impl Plugin for GridPlugin {
    fn build(&self, app: &mut App) {
        use ocw_render::console::{ConsoleAppExt, ConsoleCommand, Permission};
        app.add_systems(Update, stream_grid)
            .console_command(ConsoleCommand::new(
                Permission::User,
                clap::Command::new("world.stream")
                    .about("The streamed grid: resident tiles, graph blocks (spec 4.7.4)"),
                |world, _| status(world),
            ));
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::collections::BTreeMap;
    use std::path::{Path, PathBuf};

    use super::*;
    use ocw_render::console::ConsoleCorePlugin;
    use ocw_world::graph::{Edge, EdgeId, Oneway, RoadClass, RoadGraph, VertexId};
    use ocw_world::package::Tile;

    /// The made-up grid's version.
    pub const VERSION: &str = "2026.12.15";

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("ocw-studio-grid-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn edge(id: u64, from: u32, to: u32, a: [f64; 2], b: [f64; 2], name: &str) -> Edge {
        Edge {
            id: EdgeId(id),
            from: VertexId(from),
            to: VertexId(to),
            points: vec![a, b],
            class: RoadClass::Secondary,
            name: Some(name.into()),
            width_m: 6.0,
            bridge: false,
            tunnel: false,
            dead_end_m: None,
            boundary: false,
            oneway: Oneway::No,
            bike: Default::default(),
            osm_way: id as i64,
            profile: Vec::new(),
        }
    }

    /// "Gridtown" (made up): 20 × 2 tiles of 1 km in UTM 32N, across three
    /// 8 km graph blocks (block lines at x = 4 and 12 km), a road along z = 500
    /// from x 100 to 19,900 m in two edges, the route "Long Road Out" on
    /// the second.
    pub fn package() -> WorldPackage {
        use ocw_world::graph_route::{GraphRoute, RouteStep};
        let samples = 3u32;
        let mut tiles = BTreeMap::new();
        for x in 0..20 {
            for z in 0..2 {
                let key = TileKey { x, z };
                let heights = (0..samples * samples)
                    .map(|i| 300.0 + (x * 3 + z) as f32 + i as f32 * 0.1)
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
        let (a, m, b) = ([100.0, 500.0], [10_000.0, 500.0], [19_900.0, 500.0]);
        let c = [1500.0, 1500.0];
        let mut pkg = WorldPackage {
            name: "Gridtown".into(),
            origin: (47.2, 9.6),
            tile_size_m: 1000.0,
            samples,
            tiles,
            graph: Some(Arc::new(RoadGraph {
                vertices: vec![a, m, b, c],
                edges: vec![
                    edge(1, 0, 1, a, m, "West Road"),
                    edge(2, 1, 2, m, b, "East Road"),
                    edge(3, 0, 3, a, c, "Hill Lane"),
                ],
                ..RoadGraph::default()
            })),
            routes: vec![
                GraphRoute {
                    name: "Long Road Out".into(),
                    steps: vec![RouteStep::Edge {
                        id: EdgeId(2),
                        from_m: 0.0,
                        to_m: 1500.0,
                    }],
                    is_loop: false,
                    off_road: Default::default(),
                },
                GraphRoute {
                    // Starts in the middle block, ends in the west one.
                    name: "Two Blocks West".into(),
                    steps: vec![
                        RouteStep::Edge {
                            id: EdgeId(1),
                            from_m: 9800.0,
                            to_m: 0.0,
                        },
                        RouteStep::Edge {
                            id: EdgeId(3),
                            from_m: 0.0,
                            to_m: 1000.0,
                        },
                    ],
                    is_loop: false,
                    off_road: Default::default(),
                },
            ],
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
        };
        pkg.set_projection(ocw_world::geo::Projection::Utm(ocw_world::geo::UtmFrame {
            zone: ocw_world::geo::UtmZone::new(32, false).unwrap(),
            easting0: 764_000.0,
            northing0: 5_232_000.0,
        }));
        WorldPackage::from_bytes(&pkg.to_bytes()).unwrap()
    }

    /// Writes the made-up grid, signed by a made-up root, into
    /// `dir/grid/<VERSION>/` with `dir/grid/latest`: its root's spec
    /// (`…/root.json#32N`) and the root key's file to trust.
    pub fn write_grid(dir: &Path) -> (String, PathBuf) {
        use ocw_world::grid::{files, root};
        use ocw_world::manifest::{RootKeyPair, SigningKeyPair};
        let now = ocw_worldstore::now_unix_s();
        let root_key = RootKeyPair::from_seed("Studio grid test root", [71; 32]);
        let cert = root_key.certify(
            "studio grid test key",
            SigningKeyPair::public_key_of([72; 32]),
            now - 3600,
            now + 86_400,
        );
        let key = SigningKeyPair::new([72; 32], cert).unwrap();
        let root_file = dir.join("grid-root.pub.json");
        std::fs::write(&root_file, root_key.public().to_json()).unwrap();
        let pkg = package();
        let (zone, grid_files) = files::grid_files(&pkg).unwrap();
        assert_eq!(zone.blocks.len(), 3, "three graph blocks");
        let index = files::GridIndex {
            format: files::INDEX_FORMAT,
            version: VERSION.into(),
            source: pkg.name.clone(),
            zones: vec![zone],
        };
        let built = root::build(Some(&index), None, VERSION, now - 60).unwrap();
        let vd = dir.join("grid").join(VERSION);
        let write = |path: &str, bytes: &[u8]| {
            let p = vd.join(path);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, bytes).unwrap();
        };
        for (p, b) in grid_files.iter().chain(built.files.iter()) {
            write(p, b);
        }
        write(
            root::ROOT_FILE,
            root::to_signed_json(&built.root, &key).as_bytes(),
        );
        std::fs::write(
            dir.join("grid").join(root::LATEST_FILE),
            format!("{VERSION}\n"),
        )
        .unwrap();
        (
            format!("{}#32N", vd.join(root::ROOT_FILE).display()),
            root_file,
        )
    }

    /// The studio's world, stream and documents, headless (no renderer).
    fn app(dir: &Path, root_file: PathBuf) -> App {
        let settings = LoadSettings {
            no_neighbours: true,
            keys_file: Some(dir.join("trusted-keys.json")),
            trust_root: vec![root_file],
            ..Default::default()
        };
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, ConsoleCorePlugin))
            .insert_resource(RideView::new(ocw_world::Route::test_loop()))
            .insert_resource(settings)
            .insert_resource(crate::edit::Studio::new(None, None))
            .init_resource::<crate::flight::StudioFlight>()
            .add_plugins(GridPlugin);
        app.update();
        app
    }

    /// Opens `spec` as File → Open does (without drawing the scene).
    fn open(app: &mut App, spec: &str) -> String {
        let w = app.world_mut();
        match crate::world::prepare(w, spec).unwrap() {
            crate::world::Prepared::Loaded(l) => {
                let msg = l.message();
                l.show(w, 0.0, false).unwrap();
                // Tiles every frame; graph blocks only once a test lets
                // them stream: a block asked in reach (the east one, 2 km
                // from the middle's line) arrives on its own thread, and a
                // fast machine joined it in the same frame (CI, 10.97).
                // (`last_blocks_s` from −∞: −∞ would still pass an
                // infinite interval.)
                let mut s = w.resource_mut::<GridStream>();
                s.intervals_s = [0.0, 0.0, f64::INFINITY];
                s.last_blocks_s = 0.0;
                msg
            }
            crate::world::Prepared::Asked(m) => panic!("asked: {m}"),
        }
    }

    fn row(app: &App, label: &str) -> String {
        app.world()
            .resource::<crate::world::OpenWorld>()
            .rows
            .iter()
            .find(|(l, _)| l == label)
            .map(|(_, v)| v.clone())
            .unwrap_or_default()
    }

    fn drawn_has(app: &App, key: TileKey) -> bool {
        app.world()
            .resource::<PackageWorld>()
            .set
            .home()
            .package()
            .is_some_and(|p| p.tiles.contains_key(&key))
    }

    /// Spec 14 Phase 16 *Built (streamed grids)*, at the studio's layer:
    /// a signed grid opens lean – the graph block around the middle only,
    /// the tiles around the camera, its version, zone and signer in the
    /// World panel, read-only; flying the camera west brings the next
    /// block (the map's roads, the routes' network and the panel grow) and
    /// the tiles there; the route planner routes on the grid's graph.
    #[test]
    fn the_studio_opens_a_streamed_grid_and_streams_as_the_camera_flies() {
        let d = temp("open");
        let (spec, root_file) = write_grid(&d);
        assert!(is_grid(&spec));
        let mut app = app(&d, root_file);
        let msg = open(&mut app, &spec);
        assert!(msg.contains("opened the grid Gridtown"), "{msg}");
        assert!(msg.contains("1 of 3 graph blocks"), "{msg}");
        app.update();
        // Lean: the middle block, the tiles around the middle.
        {
            let s = app.world().resource::<GridStream>();
            assert_eq!(s.area.loaded, 1);
            assert!(s.resident.is_resident(TileKey { x: 10, z: 0 }));
            assert!(!s.resident.is_resident(TileKey { x: 0, z: 0 }));
            assert_eq!(s.resident.tile_count(), 40);
        }
        assert!(drawn_has(&app, TileKey { x: 10, z: 0 }));
        assert_eq!(row(&app, "Grid version"), VERSION);
        assert_eq!(row(&app, "Zone"), "32N");
        assert_eq!(row(&app, "Signing"), "verified: Studio grid test root");
        // No absolute home or temp path in any row (screenshots are
        // published): the source shows `~/…` or the last two parts.
        {
            let home = dirs::home_dir().map(|h| h.display().to_string());
            let w = app.world().resource::<crate::world::OpenWorld>();
            assert!(!w.rows.is_empty());
            for (label, value) in &w.rows {
                let shown = ocw_worldstore::shown::text(value);
                if let Some(h) = &home {
                    assert!(!shown.contains(h.as_str()), "{label}: {shown}");
                }
                assert!(!shown.contains("/home/"), "{label}: {shown}");
            }
            let src = row(&app, "Source");
            if let Some(h) = &home {
                assert!(!src.contains(h.as_str()), "{src}");
            }
            assert!(src.ends_with("#32N") && !src.starts_with('/'), "{src}");
        }
        assert!(row(&app, "Graph blocks").starts_with("1 of 3 loaded"));
        assert!(
            row(&app, "Tiles").contains(" of 40 resident"),
            "{}",
            row(&app, "Tiles")
        );
        let w = app.world().resource::<crate::world::OpenWorld>();
        let area = w.loaded.clone().unwrap();
        assert_eq!((area.loaded, area.blocks.len()), (1, 3));
        assert_eq!(area.edge().len(), 4, "one block: four sides");
        let roads_before = w.map.roads.len();
        // Read-only: no patch edits, the views stay.
        let studio = app.world().resource::<crate::edit::Studio>();
        assert!(studio.package.as_ref().unwrap().read_only.is_some());
        let e = crate::edit::apply(app.world_mut(), crate::edit::StudioCommand::RemoveRoad)
            .unwrap_err();
        assert!(e.contains("16H Q25"), "{e}");
        crate::edit::apply(
            app.world_mut(),
            crate::edit::StudioCommand::AddView(Some("Middle".into())),
        )
        .unwrap();
        // The planner routes on the grid's graph.
        let net_edges = |app: &App| {
            app.world()
                .resource::<crate::edit::Studio>()
                .routes
                .net
                .as_ref()
                .map_or(0, |n| n.graph().edges.len())
        };
        let before_edges = net_edges(&app);
        assert!(before_edges > 0);
        {
            use crate::routes::RouteCommand as R;
            let mut studio = app.world_mut().resource_mut::<crate::edit::Studio>();
            crate::routes::command(&mut studio, R::New(Some("Ada's grid ride".into())), 1.0)
                .unwrap();
            crate::routes::command(&mut studio, R::Click([9_000.0, 500.0], 20.0), 2.0).unwrap();
            crate::routes::command(&mut studio, R::Click([11_000.0, 500.0], 20.0), 3.0).unwrap();
            let net = studio.routes.net.clone().unwrap();
            let len = studio
                .route()
                .unwrap()
                .content()
                .plan(&net)
                .unwrap()
                .length_m();
            assert!((len - 2000.0).abs() < 5.0, "{len}");
        }
        // The graph blocks stream: at the middle the east block comes
        // with the middle's reach (4 km, 2 km from the 12 km line on 8 km
        // blocks).
        app.world_mut().resource_mut::<GridStream>().intervals_s[2] = 0.0;
        for _ in 0..2000 {
            app.update();
            if app.world().resource::<GridStream>().area.loaded == 2 {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(app.world().resource::<GridStream>().area.loaded, 2);
        // Fly west, low over tile 0.
        {
            let mut view = app.world_mut().resource_mut::<RideView>();
            let f = view.flight.as_mut().unwrap();
            f.pos = [500.0, 400.0, 500.0];
            f.height_m = 60.0;
        }
        let mut done = false;
        for _ in 0..2000 {
            app.update();
            let s = app.world().resource::<GridStream>();
            // The west block for the camera.
            if s.area.loaded == 3 && drawn_has(&app, TileKey { x: 0, z: 0 }) {
                done = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let status = app.world().resource::<GridStream>().status_line();
        assert!(done, "{status}");
        assert!(status.contains("graph blocks 3 of 3"), "{status}");
        assert!(row(&app, "Graph blocks").starts_with("3 of 3 loaded"));
        let w = app.world().resource::<crate::world::OpenWorld>();
        assert_eq!(w.loaded.as_ref().unwrap().loaded, 3);
        assert!(w.map.roads.len() >= roads_before);
        assert!(net_edges(&app) >= before_edges);
        // The route made before still plans on the grown graph, the view
        // is kept.
        let studio = app.world().resource::<crate::edit::Studio>();
        let net = studio.routes.net.clone().unwrap();
        assert!(studio.route().unwrap().content().plan(&net).is_ok());
        assert_eq!(studio.world().unwrap().content().views.len(), 1);
        assert!(
            studio
                .package
                .as_ref()
                .unwrap()
                .pkg
                .routes
                .iter()
                .any(|r| r.name == "Long Road Out"),
            "the grid's route"
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A grid's route that runs into a block the camera has not been near
    /// (its edges are known by id only): opening it loads the zone's other
    /// blocks first, then it opens on the grid's graph.
    #[test]
    fn a_route_into_blocks_not_loaded_loads_them_and_opens() {
        let d = temp("route");
        let (spec, root_file) = write_grid(&d);
        let mut app = app(&d, root_file);
        open(&mut app, &spec);
        app.update();
        assert_eq!(app.world().resource::<GridStream>().area.loaded, 1);
        let i = app
            .world()
            .resource::<crate::edit::Studio>()
            .package
            .as_ref()
            .unwrap()
            .pkg
            .routes
            .iter()
            .position(|r| r.name == "Two Blocks West")
            .expect("listed: it starts in the loaded block");
        let msg = crate::edit::apply(
            app.world_mut(),
            crate::edit::StudioCommand::Route(crate::routes::RouteCommand::PackageRoute(i)),
        )
        .unwrap();
        assert!(msg.contains("graph blocks loaded for it"), "{msg}");
        assert_eq!(app.world().resource::<GridStream>().area.loaded, 3);
        let studio = app.world().resource::<crate::edit::Studio>();
        let net = studio.routes.net.clone().unwrap();
        let len = studio
            .route()
            .unwrap()
            .content()
            .plan(&net)
            .unwrap()
            .length_m();
        assert!(len > 9000.0, "{len}");
        assert!(row(&app, "Graph blocks").starts_with("3 of 3 loaded"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn grid_specs_are_told_from_packages() {
        let d = temp("specs");
        let (spec, _) = write_grid(&d);
        let root = spec.trim_end_matches("#32N").to_string();
        assert!(is_grid(&root));
        assert!(is_grid(&format!(
            "{}",
            d.join("grid").join(VERSION).display()
        )));
        assert!(is_grid(&format!(
            "{}",
            d.join("grid").join("latest").display()
        )));
        assert!(is_grid("https://example.invalid/worlds/grid/latest"));
        assert!(is_grid(
            "https://example.invalid/worlds/grid/2026.12.15/root.json#32N"
        ));
        assert!(!is_grid(
            "https://example.invalid/worlds/liechtenstein/manifest.json"
        ));
        assert!(!is_grid("data/pilot/liechtenstein.ocwpkg"));
        assert!(!is_grid("test/mini@3"));
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A published per-region grid is gone (spec 4.7.5): said at once.
    #[test]
    fn a_published_grid_is_not_opened() {
        let e = load(
            "https://example.invalid/worlds/grid/latest#32N",
            &LoadSettings::default(),
        );
        assert_eq!(e.err().as_deref(), Some(ocw_worldstore::retired::GONE));
    }

    #[test]
    fn the_loaded_areas_edge_leaves_out_the_sides_between_loaded_blocks() {
        let a = LoadedArea {
            blocks: vec![
                ([0.0, 0.0], [16.0, 16.0], true),
                ([16.0, 0.0], [32.0, 16.0], true),
                ([32.0, 0.0], [48.0, 16.0], false),
            ],
            loaded: 2,
        };
        let e = a.edge();
        assert_eq!(e.len(), 6, "{e:?}");
        assert!(!e.contains(&([16.0, 0.0], [16.0, 16.0])), "the shared side");
    }
}
