//! Worlds over HTTP in the browser app (spec §14 Phase 10, B2): the page's
//! `?world=` is streamed with [`ocw_worldstore::stream`] – manifest and
//! signature chain first, then the base (road graph, routes, land use,
//! buildings …) and the tiles around the start with range requests, each
//! chunk verified against the manifest, cached in the browser's Origin
//! Private File System – while the loading screen shows the progress. The
//! ride starts when the first tiles are there; while riding, tiles within
//! the fetch radius come on demand and tiles beyond the keep radius (or
//! over the memory budget) are dropped ([`ResidentTiles`]).
//!
//! This module is the Bevy glue and runs natively in the tests, with the
//! driver stepped in each frame over an in-memory server; in the browser
//! the driver runs in its own `spawn_local` task over `fetch()` and OPFS
//! (`crate::browser`).

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};

use bevy::prelude::*;
use ocw_client::client::ClientCore;
use ocw_core::{RiderLook, RiderProfile};
use ocw_render::RideView;
use ocw_render::console::ConsoleState;
use ocw_render::package::PackageWorld;
use ocw_server::Course;
use ocw_world::manifest::{Hex, RootKey, TrustStore, UnsignedPolicy, key_id};
use ocw_world::package::TileKey;
use ocw_world::{RoadNetwork, WorldPackage, WorldSet};
use ocw_worldstore::stream::driver::{StreamBase, StreamConfig, StreamShared};
use ocw_worldstore::stream::plan::RangeParams;
use ocw_worldstore::stream::progress::{Stage, mb};
use ocw_worldstore::stream::resident::{Residency, ResidentTiles};
use ocw_worldstore::stream::{WorldRef, cache::DEFAULT_BUDGET};

use crate::plugin::{Place, Session};
use crate::session::{SessionConfig, WebSession};

/// Where the dev server (`make web-serve`) serves `world-builder publish`
/// output, relative to the page.
pub const WORLDS_BASE: &str = "worlds/";
/// Seconds between residency updates while riding.
pub const PLAN_INTERVAL_S: f64 = 0.25;
/// Seconds between two updates of the renderer's package (each rebuilds
/// the far terrain).
pub const PUBLISH_INTERVAL_S: f64 = 1.0;
/// Seconds between two computations of the road ahead (as the desktop).
pub const AHEAD_INTERVAL_S: f64 = 1.0;

/// The base sections the browser neither fetches nor decodes: the road
/// traffic's rules, signals, bus lines and car parks (`TRFC`; Tenerife 3
/// MB encoded, many more decoded): the browser shows no road traffic (spec
/// 14 Phase 18 Q9 (b)), and its local server runs none (10G, the iPhone
/// that closed the page while Andorra's and Tenerife's bases were decoded,
/// 2026-11-27).
pub const BROWSER_SKIPPED_SECTIONS: [[u8; 4]; 1] = [*ocw_world::traffic::TRAFFIC_TAG];

/// The stage lines of the world loads so far (the last
/// [`STAGES_KEPT`]; the tests read them).
static STAGES: Mutex<Vec<String>> = Mutex::new(Vec::new());
/// Stage lines kept.
pub const STAGES_KEPT: usize = 200;

/// One stage of a world's load in the page log, with the memory (spec 14
/// Phase 10, 10G *Bisecting a phone's crash*): "world load: base: section
/// LUSE (2.10 MB) decoded – wasm 212 MB, heap 160 MB (peak 171 MB)". The
/// page log (`ocw-log.js`) stores every "world load:" line at once, so a
/// phone that closes the page leaves its last stage in the next load's
/// log.
pub fn stage(what: &str) {
    let wasm = crate::wasm_memory_bytes().map_or(String::new(), |b| {
        format!("wasm {:.0} MB, ", b as f64 / 1048576.0)
    });
    let line = format!(
        "world load: {what} – {wasm}heap {:.0} MB (peak {:.0} MB)",
        crate::heap::live() as f64 / 1048576.0,
        crate::heap::peak() as f64 / 1048576.0
    );
    info!("{line}");
    if let Ok(mut s) = STAGES.lock() {
        if s.len() >= STAGES_KEPT {
            s.remove(0);
        }
        s.push(line);
    }
}

/// For how long after the start the ride's memory steps are logged as
/// stages (s) and by how much it must grow for a line (bytes).
pub const RIDE_STAGES_S: f64 = 30.0;
pub const STAGE_STEP: u64 = 8 << 20;

use ocw_worldstore::world_list::{NO_ROAD_NEAR, START_REACH_M};

/// The memory the stage lines watch: the wasm memory (never shrinks),
/// natively the heap's peak.
fn memory_mark() -> u64 {
    crate::wasm_memory_bytes().unwrap_or_else(crate::heap::peak)
}

/// The stage lines so far.
pub fn stages() -> Vec<String> {
    STAGES.lock().map(|s| s.clone()).unwrap_or_default()
}

/// A phone's big land-use chunk comes in range requests of this size
/// (`StreamConfig::slice_bytes`, 10G).
pub const SLICE_BYTES: u64 = 4 << 20;

/// The page's world options (`?world=…&route=…`, see `crate::parse_query`).
#[derive(Debug, Clone, PartialEq)]
pub struct WorldOptions {
    /// `?world=`: a manifest URL, `ID@VERSION` or `ID`.
    pub spec: String,
    /// The place's name as the page knows it before the map is read
    /// (`window.ocwPlace`, from the join info's region): the loading
    /// screen's title.
    pub place: Option<String>,
    /// `?route=`: a route of the package. Without one: a free ride at the
    /// place the page names ([`WorldOptions::names_a_place`]), else the
    /// package's first route, else a free ride.
    pub route: Option<String>,
    /// `?route-from-server=1` (the join info's `route_from_server`): the
    /// server holds the route (a hosted ride's uploaded GPX, a library
    /// route) and sends it in its Welcome; `route` is only its name and
    /// never looked up here (the whole zone's graph is still loaded, so
    /// the server's route fits it).
    pub route_from_server: bool,
    /// A ride with a server (`?server=`, `together=1`): the server decides
    /// the course, so a route this page cannot find is not an error – the
    /// ride starts as a free ride at `near` and follows the server's
    /// course from its Welcome.
    pub shared: bool,
    /// `?free=1`: a free ride on the road graph.
    pub free_ride: bool,
    pub residency: Residency,
    /// The OPFS chunk cache's budget (bytes).
    pub cache_budget: u64,
    /// `?cache=0`: no OPFS cache.
    pub use_cache: bool,
    /// Dev pages only: accept unsigned packages (their chunks are still
    /// checked against the manifest's SHA-256s), trust the development
    /// roots, trust extra root public keys (hex).
    pub allow_unsigned: bool,
    pub trust_dev: bool,
    pub trust_roots: Vec<[u8; 32]>,
    /// The preview build (feature `preview`, spec §14 Phase 10 B8a): the
    /// web preview's root instead of the production roots.
    pub preview: bool,
    /// Where worlds by id are found (the page configuration's `worlds`).
    pub base: String,
    /// A phone keeps the base's per-tile parts only within this many
    /// rings of its course (`None`: the whole world; `memory::MemoryMode::
    /// course_rings`; spec 14 Phase 10 B7, v5.42).
    pub course_rings: Option<i32>,
    /// The base sections left out ([`BROWSER_SKIPPED_SECTIONS`]; the
    /// bisect switch `?base=all` loads them all, 10G).
    pub skip_sections: Vec<[u8; 4]>,
    /// `?reach=M` / `?reach=off`: how far from the rider the neighbour
    /// tiles are meshed, instead of the memory mode's
    /// (`memory::MemoryMode::near_reach_m`; `Some(None)`: the whole ring;
    /// 10G *The first tiles' GPU memory*).
    pub near_reach: Option<Option<f64>>,
    /// `?farview=URL|off`: the far view's `lod.json` (spec 4.7.4 S-3b);
    /// `None`: the one beside a `grid.json` world.
    pub far_view: Option<String>,
    /// The route library's `routes.json` (spec 2.7 Q1 (a); `?routes=`,
    /// see `crate::routes::library_url`); `None`: none.
    pub library: Option<String>,
    /// `?near=X,Z`: where the ride starts (package metres; the join info's
    /// `world_start`, spec 4.7.4 *The browser's lean grid ride*).
    pub near: Option<[f64; 2]>,
    /// `?at=LAT,LON`: where the ride starts, in degrees (a place picked in
    /// a world whose metres are not known before it is open).
    pub at: Option<(f64, f64)>,
    /// `?pick=LAT,LON`: the place picked for a ride in a server's room
    /// (spec 4.7.5 *A start picked in a room*): its graph blocks are
    /// loaded beside the ride's start's, the hello names it.
    pub pick: Option<(f64, f64)>,
    /// The tile centre for *Where I am* (spec 3.2.9). Only the local road
    /// picker gets the more precise position, as the map is opened.
    pub own: Option<crate::here::OwnPlace>,
    /// A grid zone's free ride loads only the graph blocks around the
    /// rider (`?lean=0`: the whole zone, as before).
    pub lean: bool,
}

/// `X,Z` in package metres (finite, within 10 000 km).
pub fn parse_near(v: &str) -> Option<[f64; 2]> {
    let (x, z) = v.split_once(',')?;
    let p = [x.trim().parse::<f64>().ok()?, z.trim().parse::<f64>().ok()?];
    p.iter()
        .all(|c| c.is_finite() && c.abs() < 1e7)
        .then_some(p)
}

impl WorldOptions {
    pub fn new(spec: &str) -> Self {
        Self {
            spec: spec.into(),
            place: None,
            route: None,
            route_from_server: false,
            shared: false,
            free_ride: false,
            residency: Residency::default(),
            cache_budget: DEFAULT_BUDGET,
            use_cache: true,
            allow_unsigned: false,
            trust_dev: false,
            trust_roots: Vec::new(),
            preview: cfg!(feature = "preview"),
            base: WORLDS_BASE.into(),
            course_rings: None,
            skip_sections: BROWSER_SKIPPED_SECTIONS.to_vec(),
            near_reach: None,
            far_view: None,
            library: None,
            near: None,
            at: None,
            pick: None,
            own: None,
            lean: true,
        }
    }

    /// The page names where the ride starts: `near=`, `at=`, `pick=` or an
    /// earth's `#LAT,LON`.
    pub fn names_a_place(&self) -> bool {
        self.near.is_some()
            || self.at.is_some()
            || self.pick.is_some()
            || self.own.is_some()
            || ocw_worldstore::stream::grid::source_of(&self.spec)
                .is_some_and(|s| s.start.is_some())
    }

    /// The page asks for a free ride: `free=1`, or a place and no route
    /// (spec 3.2.1 *A place alone is a free ride there*). What is ridden
    /// ([`Self::own_route_name`]) and which roads are read for it
    /// ([`Self::roads_to_open`]) both follow this one answer.
    pub fn rides_free(&self) -> bool {
        self.free_ride || (self.route.is_none() && self.names_a_place())
    }

    /// The place in degrees the page's own free ride starts at, named by an
    /// option (`pick=`, or `at=` without `near=`: the order of
    /// [`Self::start_place`]). `None` on a server: its ride's start rules.
    fn own_place(&self, remote: bool) -> Option<(f64, f64)> {
        let at = self.at.filter(|_| self.near.is_none());
        (self.own.map(|o| (o.0, o.1)).or(self.pick).or(at)).filter(|_| !remote && self.rides_free())
    }

    /// An earth is opened around the place its address names, else around
    /// its default start: the page's own place goes into the address, or
    /// its land would not be read (spec 3.2.1 *A place alone is a free ride
    /// there*).
    pub fn open_at_own_place(&mut self) {
        use ocw_worldstore::stream::grid;
        // A device fix is never a page option. Its map already names the
        // middle of the block, including when a ride starts in this page.
        if self.own.is_none()
            && let Some((lat, lon)) = self.own_place(self.shared)
            && grid::is_grid_url(&self.spec)
        {
            self.spec = grid::spec_from(&self.spec, lat, lon);
        }
    }

    /// The route this page looks up in the package (or the route
    /// library) by name: `?route=`, else the package's first; `None` for a
    /// free ride ([`Self::rides_free`]) and for a route the server holds
    /// ([`Self::route_from_server`]: it comes with the Welcome).
    pub fn own_route_name(&self, pkg: &WorldPackage) -> Option<String> {
        if self.rides_free() || self.route_from_server {
            return None;
        }
        match &self.route {
            Some(r) => Some(r.clone()),
            None => pkg.routes.first().map(|r| r.name.clone()),
        }
    }

    /// Which grid roots the world list takes: those this page would ride.
    pub fn list_trust(&self) -> ocw_worldstore::world_list::ListTrust {
        use ocw_world::manifest::UnsignedPolicy;
        ocw_worldstore::world_list::ListTrust {
            trust: self.trust_store(),
            now_unix_s: 0,
            policy: if self.allow_unsigned {
                UnsignedPolicy::Warn
            } else {
                UnsignedPolicy::Refuse
            },
        }
    }

    /// Where a free ride starts in the metres of `pkg`: `?near=`, `?at=`,
    /// or the place an earth's spec names (`#LAT,LON`).
    pub fn start_place(&self, pkg: &WorldPackage) -> Option<[f64; 2]> {
        if let Some((lat, lon)) = self.own.map(|o| (o.0, o.1)).or(self.pick) {
            return Some(pkg.projection().project(lat, lon));
        }
        self.near.or_else(|| {
            let named = || ocw_worldstore::stream::grid::source_of(&self.spec)?.start;
            let (lat, lon) = self.at.or_else(named)?;
            Some(pkg.projection().project(lat, lon))
        })
    }

    /// Where a lean grid ride loads its first graph blocks (spec 4.7.4
    /// *The browser's lean grid ride*), `None`: the whole zone. A free
    /// ride only (a route may cross the zone): around `?near=`, or – on
    /// the page's own server – around the zone's origin (the ride starts
    /// on the roads loaded). A shared session that names no start (an
    /// older server) loads the whole zone: its start may be anywhere.
    pub fn lean_focus(&self, remote: bool) -> Option<[f64; 2]> {
        if !self.lean || !self.rides_free() {
            return None;
        }
        match (self.near, remote) {
            (Some(p), _) => Some(p),
            (None, false) => Some([0.0, 0.0]),
            (None, true) => None,
        }
    }

    /// [`Self::lean_focus`] as the opener takes it: `Some(None)` – an earth
    /// ride from the start its spec names (`#LAT,LON`, spec 4.7.5 *E4c –
    /// built*): the graph blocks around that start, unless `near=` names
    /// another place.
    pub fn lean_open(&self, remote: bool) -> Option<Option<[f64; 2]>> {
        let earth_start =
            ocw_worldstore::stream::grid::source_of(&self.spec).is_some_and(|s| s.start.is_some());
        if self.lean && self.rides_free() && self.near.is_none() && earth_start {
            return Some(None);
        }
        self.lean_focus(remote).map(Some)
    }

    /// The graph blocks the ride opens with.
    pub fn roads_to_open(&self, remote: bool) -> RoadsToOpen {
        if let Some(at) = self.lean_places(remote) {
            if self.own.is_some() && !remote {
                return RoadsToOpen::Location(at);
            }
            return RoadsToOpen::Around(at);
        }
        match &self.route {
            Some(r) if self.lean && !self.free_ride && !self.route_from_server => {
                RoadsToOpen::Along(r.clone())
            }
            // The page's own ride of the map alone: its first route.
            None if self.lean && !remote && !self.route_from_server => RoadsToOpen::AlongFirst,
            _ => RoadsToOpen::Whole,
        }
    }

    /// The places whose graph blocks a lean ride opens with
    /// ([`Self::lean_open`], and the place picked for a room).
    pub fn lean_places(&self, remote: bool) -> Option<Vec<ocw_worldstore::stream::grid::LeanAt>> {
        use ocw_worldstore::stream::grid::LeanAt;
        let first = self.lean_open(remote)?;
        // The place [`Self::start_place`] takes, before the address's own.
        if let Some((lat, lon)) = self.own_place(remote) {
            return Some(vec![LeanAt::LatLon(lat, lon)]);
        }
        let mut at = vec![match first {
            Some(p) => LeanAt::Local(p),
            None => LeanAt::Middle,
        }];
        at.extend(self.pick.map(|(lat, lon)| LeanAt::LatLon(lat, lon)));
        Some(at)
    }

    /// The far view's `lod.json` URL (spec 4.7.4 S-3b): `?farview=`, else
    /// beside a grid world's `grid.json`.
    pub fn far_view_index(&self) -> Option<String> {
        match self.far_view.as_deref() {
            Some("off") => None,
            Some(u) => Some(u.to_string()),
            // Beside a grid world: its signed root (S-3c), else the
            // unsigned `lod.json` beside its `grid.json`.
            None => ocw_worldstore::stream::grid::is_grid_url(&self.spec)
                .then(|| ocw_ui::far_view::index_beside(&self.spec)),
        }
    }

    /// The roots this page trusts: the production roots (none yet) – in
    /// the preview build only the web preview's root instead (B8a) –, and
    /// on dev pages the development roots and the page's extra roots.
    pub fn trust_store(&self) -> TrustStore {
        self.trust_store_with(ocw_worldstore::trust::preview_roots())
    }

    /// [`Self::trust_store`] with `preview_roots` as the preview's roots.
    pub fn trust_store_with(&self, preview_roots: Vec<RootKey>) -> TrustStore {
        let mut trust = ocw_worldstore::trust::TrustConfig {
            dev_roots: self.trust_dev,
            root_files: Vec::new(),
            roots_dir: None,
            ..Default::default()
        }
        .trust_store()
        .unwrap_or_default();
        if self.preview {
            let production: Vec<_> = ocw_worldstore::trust::PRODUCTION_ROOTS
                .iter()
                .filter_map(|j| RootKey::parse(j).ok().map(|k| k.key_id))
                .collect();
            trust.roots.retain(|r| !production.contains(&r.key_id));
            trust.roots.splice(0..0, preview_roots);
        }
        for pk in &self.trust_roots {
            trust.roots.push(RootKey {
                kind: "ocw-root-public-key".into(),
                name: "a root of the page options (development)".into(),
                key_id: key_id(pk),
                public_key: Hex(*pk),
                dev_only: true,
                user: false,
            });
        }
        trust
    }

    /// The driver's configuration.
    pub fn stream_config(&self, now_unix_s: i64) -> Result<StreamConfig, String> {
        self.stream_config_with(now_unix_s, &[])
    }

    /// The driver's configuration, trusting also the user keys `user`
    /// (the browser's trusted world keys, spec §4.7 *User keys*; they
    /// never replace a built-in root).
    pub fn stream_config_with(
        &self,
        now_unix_s: i64,
        user: &[RootKey],
    ) -> Result<StreamConfig, String> {
        let mut keys = user.to_vec();
        keys.extend(ocw_worldstore::userkeys::once_roots());
        Ok(StreamConfig {
            world: self.spec.clone(),
            source: WorldRef::parse(&self.spec, &self.base)?,
            trust: ocw_worldstore::userkeys::with_user_keys(self.trust_store(), &keys),
            policy: if self.allow_unsigned {
                UnsignedPolicy::Warn
            } else {
                UnsignedPolicy::Refuse
            },
            now_unix_s,
            ranges: RangeParams::default(),
            cache_budget: self.cache_budget,
            batch_tiles: 16,
            // A phone: the base's per-tile parts along the course only, cut
            // while the base is decoded (v5.42).
            keep: self.course_rings.map(|rings| {
                // The driver can live for the whole ride. Its coarse block
                // centre is enough for the eight rings of a phone's base.
                let mut opts = self.clone();
                opts.own = None;
                ocw_worldstore::stream::driver::KeepTiles(Arc::new(move |p: &WorldPackage| {
                    let keep = course_tiles(p, &opts, rings)?;
                    info!(
                        "world memory: the base's per-tile parts kept for the {} tiles along the course",
                        keep.len()
                    );
                    Some(keep)
                }))
            }),
            skip_sections: self.skip_sections.clone(),
            log: Some(ocw_worldstore::stream::driver::StageLog(Arc::new(stage))),
            // A phone: the land use's big chunk in slices, never held whole
            // (10G; Tenerife's is 75 MB).
            slice_bytes: self.course_rings.map(|_| SLICE_BYTES),
        })
    }
}

/// A ride on the streamed package, ready to start.
pub struct WorldRide {
    pub course: Course,
    pub client: ClientCore,
    /// Where the rider starts (package metres, x / z).
    pub start: [f64; 2],
    /// One line for the log.
    pub description: String,
}

/// [`world_ride_with`] without a library route.
pub fn world_ride(
    pkg: &WorldPackage,
    landuse: Option<&ocw_world::landuse::LandUseIndex>,
    opts: &WorldOptions,
    name: &str,
) -> Result<WorldRide, String> {
    world_ride_with(pkg, landuse, opts, name, None)
}

/// A library route's plan on the package's roads (spec 2.7 Q1 (a)): its
/// GPX file (checked by SHA-256 when it was fetched or read) matched onto
/// the road graph, as the desktop matches it.
pub fn library_plan(
    net: &RoadNetwork,
    pkg: &WorldPackage,
    lib: &crate::routes::LibraryRide,
) -> Result<ocw_world::RoutePlan, String> {
    let text = std::str::from_utf8(&lib.gpx)
        .map_err(|_| format!("library route {}: the file is not UTF-8", lib.route.id))?;
    let gpx = ocw_world::gpx::Gpx::parse(text)
        .map_err(|e| format!("library route {}: {e}", lib.route.id))?;
    let report = ocw_world::matching::match_gpx(
        net,
        &gpx,
        pkg.projection(),
        &lib.route.name,
        &ocw_world::matching::MatchParams::default(),
    )
    .map_err(|e| {
        format!(
            "library route {:?} does not fit {}: {e}",
            lib.route.name, pkg.name
        )
    })?;
    Ok(report.plan)
}

/// The ride the options ask for on `pkg` (its base: graph and routes): a
/// route of the package (`?route=`, default its first), the route
/// library's route `library` when `?route=` names it (spec 2.7 Q1 (a)),
/// else a free ride.
/// `landuse`: a streamed package's encoded land use, for the leaves on the
/// roads (spec 4.6.2 Q6; `None`: `pkg`'s own).
pub fn world_ride_with(
    pkg: &WorldPackage,
    landuse: Option<&ocw_world::landuse::LandUseIndex>,
    opts: &WorldOptions,
    name: &str,
    library: Option<&crate::routes::LibraryRide>,
) -> Result<WorldRide, String> {
    world_ride_on(
        pkg,
        landuse,
        opts,
        name,
        library.map_or(RideStart::None, RideStart::Library),
        None,
    )
}

/// A route of the ride's start that is not the package's: the route
/// library's (spec 2.7 Q1 (a)) or one imported in this browser (2.7
/// stage 3).
#[derive(Debug, Clone, Copy, Default)]
pub enum RideStart<'a> {
    #[default]
    None,
    Library(&'a crate::routes::LibraryRide),
    Imported(&'a crate::gpx::ImportedRide),
}

/// An imported route's plan on the world's roads: its stored route text
/// (matched on this graph: the same fingerprint) resolved.
pub fn imported_plan(
    net: &RoadNetwork,
    imp: &crate::gpx::ImportedRide,
) -> Result<ocw_world::RoutePlan, String> {
    let (route, package) = ocw_world::GraphRoute::parse(&imp.route_text)
        .map_err(|e| format!("imported route {}: {e}", imp.name))?;
    if let Some((_, fp)) = package
        && fp != net.fingerprint()
    {
        return Err(format!(
            "imported route {} was matched on another version of this world's roads (it is matched again when the page reaches the world's index)",
            imp.name
        ));
    }
    route
        .resolve(net)
        .map_err(|e| format!("imported route {} does not fit the roads: {e}", imp.name))
}

/// [`world_ride_with`] on a part of a grid zone's graph whose numbering
/// is `numbering` (a lean grid ride, spec 4.7.4 *The browser's lean grid
/// ride*): the network speaks the whole graph's vertex numbers and
/// fingerprint to the server.
pub fn world_ride_on(
    pkg: &WorldPackage,
    landuse: Option<&ocw_world::landuse::LandUseIndex>,
    opts: &WorldOptions,
    name: &str,
    start: RideStart<'_>,
    numbering: Option<Arc<ocw_world::grid::part::WireNumbering>>,
) -> Result<WorldRide, String> {
    let library = match start {
        RideStart::Library(l) => Some(l),
        _ => None,
    };
    let graph = pkg.graph.clone().ok_or_else(|| {
        format!(
            "{}: no road graph in this world package (format OCWPKG02 needed)",
            pkg.name
        )
    })?;
    // Static obstacles from the base (spec §14 Phase 12 K3: OBST, the
    // buildings, railings and tunnel walls; no tiles needed). The street
    // lamps' poles come with the tiles as they stream in (`lamp_tiles`).
    let obstacles = Some(Arc::new(
        ocw_world::obstacles::WorldObstacles::from_streamed_base(pkg),
    ));
    stage("ride: obstacles placed");
    // The damaged roads under the wheels (spec Phase 8 Q12): the base has
    // no tiles; they are added as they are streamed in.
    let road_feel = Some(Arc::new(ocw_world::road_feel::RoadFeelMap::from_package(
        pkg,
    )));
    stage("ride: road feel");
    // Where leaves lie on the roads (spec 4.6.2 Q6: wet leaves in the
    // ride): the tiles' land use decoded one at a time.
    let leaves = match landuse {
        Some(index) => ocw_world::leaves::LeafMap::from_streamed(pkg, Some(index)),
        None => ocw_world::leaves::LeafMap::from_package(pkg),
    };
    stage("ride: leaves on the roads");
    // The ground away from the roads (spec §14 Phase 13A): the base has
    // no tiles; they are added as they are streamed in (like the road feel).
    let ground = Arc::new(ocw_world::ground::GroundMap::from_package(pkg));
    stage("ride: ground map");
    // Off the road every drawn tree is an obstacle (spec 14 Phase 13 Q10
    // (a)): the trunks come from the renderer's package of resident tiles
    // (the same `Arc`, set as the tiles arrive; no copy).
    let woods = Arc::new(ocw_world::woods::Woods::empty(pkg.tile_size_m));
    let net = RoadNetwork::new(graph)
        .with_package_name(pkg.name.clone())
        // The stored junction surfaces (spec 4.8.10 W2), as drawn.
        .with_package_junctions(pkg)
        .with_obstacles(obstacles)
        .with_road_feel(road_feel)
        .with_leaves(Some(Arc::new(leaves)))
        .with_ground(Some(ground))
        .with_woods(Some(woods))
        // The world's driving side (spec 5.2.1 *Riding line*): the
        // same line as the server's, without `TRFC`.
        .with_driving_side_of(pkg);
    // A lean part's numbering; else the one the package's junctions
    // carry (a keyed grid's road identity, spec 4.7.5 E1) stays.
    let net = Arc::new(match numbering {
        Some(n) => net.with_wire_numbering(Some(n)),
        None => net,
    });
    stage("ride: road network");
    let profile = RiderProfile::new_rider();
    let route_name = opts.own_route_name(pkg);
    // A route imported in this browser (spec 2.7 stage 3): its kept route
    // text on the roads it was matched on.
    if let RideStart::Imported(imp) = start
        && route_name.as_deref() == Some(crate::gpx::route_param(&imp.key).as_str())
    {
        let plan = Arc::new(imported_plan(&net, imp)?);
        let p = plan.start_point(&net);
        let description = format!(
            "imported route {} of {}: {:.1} km",
            imp.name,
            pkg.name,
            plan.length_m() / 1000.0
        );
        let client = ClientCore::free_ride(net.clone(), name, profile)
            .with_look(RiderLook::anonymous())
            .with_projection(pkg.projection())
            .with_route_plan(plan.clone());
        return Ok(WorldRide {
            course: Course::RouteRide { net, plan },
            client,
            start: [p[0], p[2]],
            description,
        });
    }
    // A library route (spec 2.7 Q1 (a)): its kept GPX file matched onto
    // the package's roads.
    let library = library.filter(|l| {
        route_name.as_deref() == Some(l.route.id.as_str())
            && !pkg.routes.iter().any(|r| {
                r.name.eq_ignore_ascii_case(&l.route.id) || slug(&r.name) == slug(&l.route.id)
            })
    });
    if let Some(lib) = library {
        let plan = Arc::new(library_plan(&net, pkg, lib)?);
        let (edge, offset, _) = plan.start();
        let p = net.geometry(edge).point_at(offset);
        let description = format!(
            "library route {} ({}) of {}: {:.1} km",
            plan.name,
            lib.route.id,
            pkg.name,
            plan.length_m() / 1000.0
        );
        let client = ClientCore::free_ride(net.clone(), name, profile)
            .with_look(RiderLook::anonymous())
            .with_projection(pkg.projection())
            .with_route_plan(plan.clone());
        return Ok(WorldRide {
            course: Course::RouteRide { net, plan },
            client,
            start: [p[0], p[2]],
            description,
        });
    }
    let found = route_name.as_deref().and_then(|route_name| {
        pkg.routes
            .iter()
            .find(|r| r.name.eq_ignore_ascii_case(route_name) || slug(&r.name) == slug(route_name))
    });
    // A ride with a server: the server's course comes with its Welcome
    // (its route text or edges); a name this page does not know is the
    // server's own route (a hosted ride's uploaded GPX), never a failure.
    let route_name = match (route_name, found) {
        (Some(n), None) if opts.shared => {
            warn!(
                "world: the server's route {n:?} is not a route of {}: riding the server's course from its Welcome",
                pkg.name
            );
            None
        }
        // A ride with a server that names no route: the page's own pick
        // (the first route of the land read) is only a guess – a lean ride
        // has read the roads around the start, not the whole route (an
        // earth room, spec 4.7.5 *E4e – built*). When it does not fit, the
        // ride starts at `near` and follows the server's course.
        (Some(n), Some(r)) if opts.shared && opts.route.is_none() && r.resolve(&net).is_err() => {
            warn!(
                "world: the first route {n:?} of {} does not fit the roads read: riding the server's course from its Welcome",
                pkg.name
            );
            None
        }
        (n, _) => n,
    };
    if let Some(route_name) = route_name {
        let route = found.ok_or_else(|| {
            let names: Vec<&str> = pkg.routes.iter().map(|r| r.name.as_str()).collect();
            format!(
                "no route {route_name:?} in {} (it has: {})",
                pkg.name,
                if names.is_empty() {
                    "none".into()
                } else {
                    names.join(", ")
                }
            )
        })?;
        let plan = Arc::new(
            route
                .resolve(&net)
                .map_err(|e| format!("route {:?} does not fit the road graph: {e}", route.name))?,
        );
        // On the terrain for a route that starts off the road (2.7 Q1 (b)).
        let p = plan.start_point(&net);
        let description = format!(
            "route {} of {}: {:.1} km",
            route.name,
            pkg.name,
            plan.length_m() / 1000.0
        );
        let client = ClientCore::free_ride(net.clone(), name, profile)
            .with_look(RiderLook::anonymous())
            .with_projection(pkg.projection())
            .with_route_plan(plan.clone());
        return Ok(WorldRide {
            course: Course::RouteRide { net, plan },
            client,
            start: [p[0], p[2]],
            description,
        });
    }
    // `?near=` (the session's start, or a lean ride's place): the road
    // nearest to it.
    let place = opts.start_place(pkg);
    // A place the rider picked is where the ride starts, or it says why
    // not: never a road far away (a shared ride's place is the server's).
    if let Some(p) = place.filter(|_| !opts.shared)
        && net.nearest_within(p, START_REACH_M).is_none()
    {
        return Err(NO_ROAD_NEAR.into());
    }
    let own = opts.own.is_some();
    let (edge, offset_m, forward) = place
        .and_then(|p| {
            if own {
                ocw_client::here::run_up(&net, p)
            } else {
                net.start_near(p)
            }
        })
        .or_else(|| net.random_start(1))
        .ok_or("the road graph is empty")?;
    let p = net.geometry(edge).point_at(offset_m);
    let client = ClientCore::free_ride(net.clone(), name, profile)
        .with_look(RiderLook::anonymous())
        .with_projection(pkg.projection());
    Ok(WorldRide {
        course: Course::FreeRide {
            net,
            start: ocw_sim::FreeRideStart {
                edge,
                offset_m,
                forward,
            },
        },
        client,
        start: [p[0], p[2]],
        description: format!("free ride in {}", pkg.name),
    })
}

/// Which graph blocks of a grid zone a ride opens with (the next ones come
/// as the rider nears them, [`grow_lean`]).
#[derive(Debug, Clone, PartialEq)]
pub enum RoadsToOpen {
    /// Every block (a shared ride whose start or route the page does not
    /// know before the Welcome).
    Whole,
    /// Those around these places (the start, and a place picked for a room).
    Around(Vec<ocw_worldstore::stream::grid::LeanAt>),
    /// Around the location's tile centre, including the full search radius.
    Location(Vec<ocw_worldstore::stream::grid::LeanAt>),
    /// Those along the zone's route of this name and around its start; the
    /// whole zone for a route its list does not have (a library route, an
    /// import).
    Along(String),
    /// Those along the zone's first route; without a route those around
    /// where the map starts.
    AlongFirst,
}

/// A lean grid ride's zone, its graph part and – for a route ride – that
/// it holds the route's blocks.
pub type LeanOpened = (
    ocw_worldstore::stream::grid::LeanZone,
    ocw_world::grid::part::GraphPart,
    bool,
);

/// Opens grid world `spec` with the graph blocks of `roads`.
pub async fn open_grid<F, S>(
    fetch: &F,
    spec: &str,
    params: &ocw_worldstore::stream::grid::IndexParams,
    store: Option<&S>,
    roads: &RoadsToOpen,
    on_block: &mut dyn FnMut(&ocw_worldstore::stream::grid::BlockProgress),
) -> Result<(ocw_worldstore::stream::grid::GridOpened, Option<LeanOpened>), String>
where
    F: ocw_worldstore::stream::RangeFetch,
    S: ocw_worldstore::stream::ChunkStore,
{
    use ocw_worldstore::stream::grid;
    match roads {
        RoadsToOpen::Around(at) | RoadsToOpen::Location(at) => grid::open_lean_around(
            fetch,
            spec,
            params,
            store,
            None,
            at,
            if matches!(roads, RoadsToOpen::Location(_)) {
                // A road within 3 km of the device can be farther from the
                // tile centre used by the loader (by at most 707 metres).
                START_REACH_M + 1000.0
            } else {
                grid::LEAN_START_REACH_M
            },
            on_block,
        )
        .await
        .map(|(g, zone, part)| (g, Some((zone, part, false)))),
        RoadsToOpen::Along(_) | RoadsToOpen::AlongFirst => grid::route_open::open_route(
            fetch,
            spec,
            params,
            store,
            None,
            match roads {
                RoadsToOpen::Along(route) => Some(route),
                _ => None,
            },
            grid::LEAN_GROW_REACH_M,
            on_block,
        )
        .await
        .map(|o| {
            let lean = (o.lean).map(|(zone, part, route)| (zone, part, route.is_some()));
            (o.grid, lean)
        }),
        RoadsToOpen::Whole => grid::open_base_expecting(fetch, spec, params, store, None, on_block)
            .await
            .map(|g| (g, None)),
    }
}

/// Hands an opened grid to the page (the base, the version, a lean ride's
/// part) and gives the driver that serves its tiles. The opened grid ends
/// here: held beside the driver for the whole ride, its first package and
/// road graph stayed under every graph that followed, with three copies of
/// the zone's tile list (25 MB in the Black Forest, spec 10G *Where a
/// phone's memory goes*).
pub fn grid_driver<F, S>(
    shared: &Mutex<StreamShared>,
    opened: ocw_worldstore::stream::grid::GridOpened,
    lean: Option<LeanOpened>,
    fetch: F,
    store: Option<S>,
    config: ocw_worldstore::stream::driver::StreamConfig,
    clock: Box<dyn Fn() -> f64 + Send + Sync>,
) -> ocw_worldstore::stream::driver::StreamDriver<ocw_worldstore::stream::grid::GridFetch<F>, S>
where
    F: ocw_worldstore::stream::RangeFetch,
    S: ocw_worldstore::stream::ChunkStore,
{
    let tiles = opened.fetch(fetch);
    let world = opened.world_id();
    let base = opened.base;
    let driver = ocw_worldstore::stream::driver::StreamDriver::new(tiles, store, config, clock)
        .with_known_base(
            base.manifest.clone(),
            base.trust.clone(),
            base.file.clone(),
            base.file_url.clone(),
        );
    let lean = lean.map(|(zone, part, routed)| (zone.blocks_only(), part, routed));
    let mut s = shared.lock().expect("not poisoned");
    s.progress.stage = Stage::FirstTiles;
    s.base = Some(base);
    s.grid = Some(world);
    s.lean_zone = lean.as_ref().map(|(z, _, _)| Arc::new(z.clone()));
    s.lean = lean;
    drop(s);
    driver
}

/// A free ride's course on a phone: the rings around its start (the
/// base's per-tile parts are kept there; beyond, houses, trees and
/// obstacles are left out – the terrain and the roads come with the
/// tiles).
pub const FREE_RIDE_RINGS: i32 = 8;

/// The route the options ask for (`None`: a free ride).
fn wanted_route<'a>(
    pkg: &'a WorldPackage,
    opts: &WorldOptions,
) -> Option<&'a ocw_world::GraphRoute> {
    let name = opts.own_route_name(pkg)?;
    pkg.routes
        .iter()
        .find(|r| r.name.eq_ignore_ascii_case(&name) || slug(&r.name) == slug(&name))
}

/// The library route the ride waits for.
enum LibraryWait {
    /// No library route, or its file is here.
    Go(Option<crate::routes::LibraryRide>),
    /// The imported route, checked against the world's version.
    Imported(crate::gpx::ImportedRide),
    /// Being fetched.
    Hold,
    Fail(String),
}

fn library_wait(world: &World, opts: &WorldOptions) -> LibraryWait {
    // A route imported in this browser (spec 2.7 stage 3): matched again
    // first when the world has a new version (G6).
    if let Some(r) = opts
        .route
        .as_deref()
        .filter(|r| !opts.free_ride && crate::gpx::is_imported(r))
    {
        let Some(gpx) = world.get_resource::<crate::gpx::WebGpx>() else {
            return LibraryWait::Fail(format!("?route={r}: no GPX import on this page"));
        };
        return match gpx.start() {
            crate::gpx::StartImported::Ready(i) => LibraryWait::Imported(i),
            crate::gpx::StartImported::Waiting(_) => LibraryWait::Hold,
            crate::gpx::StartImported::Failed(e) => LibraryWait::Fail(e),
            crate::gpx::StartImported::None => {
                LibraryWait::Fail(format!("?route={r}: the imported route did not start"))
            }
        };
    }
    let Some(id) = opts
        .route
        .as_deref()
        .filter(|r| !opts.free_ride && !opts.route_from_server && crate::routes::is_library_id(r))
    else {
        return LibraryWait::Go(None);
    };
    let Some(lib) = world.get_resource::<crate::routes::WebRouteLibrary>() else {
        return LibraryWait::Fail(format!(
            "?route={id} names a library route, but this page has no route library (?routes=off)"
        ));
    };
    match lib.start() {
        crate::routes::StartRoute::Ready(r) => LibraryWait::Go(Some(r)),
        crate::routes::StartRoute::Waiting(_) => LibraryWait::Hold,
        crate::routes::StartRoute::Failed(e) => LibraryWait::Fail(e),
        crate::routes::StartRoute::None => LibraryWait::Fail(format!(
            "library route {id}: the route library did not start it"
        )),
    }
}

/// A stored route's length (m): its edge steps' metres and its off-road
/// parts' points.
fn graph_route_length_m(r: &ocw_world::GraphRoute) -> f64 {
    r.steps
        .iter()
        .map(|s| match s {
            ocw_world::RouteStep::Edge { from_m, to_m, .. } => (to_m - from_m).abs(),
            ocw_world::RouteStep::Turnaround => 0.0,
            ocw_world::RouteStep::Track(t) => t.length_m(),
        })
        .sum()
}

/// The tiles within `rings` of the ride's course: along the route (a
/// point every 200 m), or [`FREE_RIDE_RINGS`] around a free ride's start
/// (the same start [`world_ride`] takes). `None` without a road graph or
/// when the route does not fit it ([`world_ride`] says why).
pub fn course_tiles(
    pkg: &WorldPackage,
    opts: &WorldOptions,
    rings: i32,
) -> Option<BTreeSet<TileKey>> {
    // From the graph alone: a `RoadNetwork` (its junctions, adjacency)
    // took Tenerife's heap 100 – 170 MB higher for a moment while the
    // base was decoded (10G, v7.00); the ride builds its own afterwards.
    let graph = pkg.graph.as_deref()?;
    let (points, r) = match wanted_route(pkg, opts) {
        Some(route) => (route_points(graph, route, 200.0)?, rings),
        None if opts.route.is_some() && !opts.free_ride => return None,
        None => {
            let p = match opts.start_place(pkg) {
                Some(p) => p,
                None => {
                    let (edge, offset, _) = RoadNetwork::random_start_in(graph, 1)?;
                    let p =
                        ocw_world::network::EdgeGeometry::new(&graph.edges[edge]).point_at(offset);
                    [p[0], p[2]]
                }
            };
            (vec![p], rings.max(FREE_RIDE_RINGS))
        }
    };
    let size = f64::from(pkg.tile_size_m);
    let mut keep = BTreeSet::new();
    for p in points {
        let c = TileKey::containing(p, size);
        for dz in -r..=r {
            for dx in -r..=r {
                keep.insert(TileKey {
                    x: c.x + dx,
                    z: c.z + dz,
                });
            }
        }
    }
    Some(keep)
}

/// Points every `step_m` along `route` on `graph` (x, z), as
/// `RoutePlan::points` gives them, without a network (`None`: an edge of
/// the route is not in the graph).
fn route_points(
    graph: &ocw_world::graph::RoadGraph,
    route: &ocw_world::GraphRoute,
    step_m: f64,
) -> Option<Vec<[f64; 2]>> {
    let by_id: std::collections::HashMap<_, usize> = graph
        .edges
        .iter()
        .enumerate()
        .map(|(i, e)| (e.id, i))
        .collect();
    let mut out: Vec<[f64; 2]> = Vec::new();
    for s in &route.steps {
        let (id, from_m, to_m) = match s {
            ocw_world::RouteStep::Edge { id, from_m, to_m } => (*id, *from_m, *to_m),
            // An off-road part (spec 2.7): its stored points.
            ocw_world::RouteStep::Track(t) => {
                out.extend(t.points.iter().map(|p| [p.x, p.z]));
                continue;
            }
            ocw_world::RouteStep::Turnaround => continue,
        };
        let g = ocw_world::network::EdgeGeometry::new(&graph.edges[*by_id.get(&id)?]);
        let (from_m, to_m) = (from_m.clamp(0.0, g.length()), to_m.clamp(0.0, g.length()));
        let len = (to_m - from_m).abs();
        let n = (len / step_m.max(0.5)).ceil().max(1.0) as usize;
        for k in 0..=n {
            let t = k as f64 / n as f64;
            let p = g.point_at(from_m + (to_m - from_m) * t);
            out.push([p[0], p[2]]);
        }
    }
    Some(out)
}

/// `Vaduz–Malbun` → `vaduz-malbun` (route names in page links).
pub fn slug(name: &str) -> String {
    let s: String = name
        .to_lowercase()
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { '-' })
        .collect();
    s.split('-')
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join("-")
}

/// The app side of a streamed world.
#[derive(Resource)]
pub struct WorldStream {
    pub shared: Arc<Mutex<StreamShared>>,
    pub options: WorldOptions,
    /// The rider's name and the session's bots and power, for the start.
    pub session: SessionConfig,
    pub resident: Option<ResidentTiles>,
    /// The package id and version (`liechtenstein@21`).
    pub identity: Option<String>,
    pending: Option<WorldRide>,
    pub started: bool,
    /// Tiles that failed (not asked for again).
    pub failed: BTreeSet<TileKey>,
    last_plan_s: f64,
    last_publish_s: f64,
    /// The loading screen's lines (shown by the page while loading).
    pub screen: Vec<String>,
    /// The trust dialog was opened for the driver's question.
    asked: bool,
    /// The damaged roads the ride feels (spec Phase 8 Q12): the streamed
    /// tiles are added as they arrive.
    road_feel: Option<Arc<ocw_world::road_feel::RoadFeelMap>>,
    /// The ground off the roads (spec §14 Phase 13A): the streamed tiles
    /// are added as they arrive, like the road feel.
    ground: Option<Arc<ocw_world::ground::GroundMap>>,
    /// The ride's static obstacles (spec 14 Phase 12 K3): the street
    /// lamps' poles of the resident tiles are placed as they arrive and
    /// dropped with them.
    obstacles: Option<Arc<ocw_world::obstacles::WorldObstacles>>,
    /// The renderer's current package (shared with it), for the poles
    /// near the rider as the rider moves.
    lamp_pkg: Option<Arc<WorldPackage>>,
    /// Where the rider was at the last streaming step (package metres;
    /// the status line: a test starts a second ride there).
    last_centre: Option<[f64; 2]>,
    /// The trees off the road (spec 14 Phase 13 Q10): the resident tiles'
    /// package is shared with it.
    woods: Option<Arc<ocw_world::woods::Woods>>,
    /// When the ride started (s) and the memory last logged as a stage
    /// since (the world-wide builds of the first frames, 10G).
    started_s: f64,
    stage_mark: u64,
    /// The ride follows a route (its corridor ahead is streamed), and the
    /// tiles of the road ahead (spec 4.7.4 *Prefetch*, the desktop's rules).
    routed: bool,
    ahead: Vec<TileKey>,
    last_ahead_s: f64,
    /// The ride's road network (the junctions ahead in free ride).
    net: Option<Arc<RoadNetwork>>,
    /// The package's id (`europe/liechtenstein`) and its routes, for Navi
    /// → Routes (spec 2.7 Q1 (a)).
    pub world_id: Option<String>,
    pub routes: Vec<ocw_client::menu::routes::PackageRoute>,
    /// A lean grid ride's zone and graph part (spec 4.7.4 *The browser's
    /// lean grid ride*).
    lean: Option<LeanRide>,
    /// "Preparing the roads …" was put on the screen (the base is taken
    /// the frame after).
    roads_shown: bool,
    /// The ground at the start did not come: since when it is asked for
    /// again (s), how often, and when next.
    ground_wait: Option<(f64, u32, f64)>,
    /// Since when (s) the ride is on a tile that is not here, and the line
    /// that says so.
    off_ground: Option<(f64, &'static str)>,
    /// The ride started at the rider's own place (spec 3.2.9): the log
    /// does not say where it is.
    quiet: bool,
}

/// The HUD's line while the map tile under the rider is missing in a ride
/// (only the coarse far view is there; spec 4.7.4 *Loading*).
pub const NO_GROUND_NOTE: &str = "The map here has not loaded yet – trying again";
/// … where the tile is broken or not on the server: nothing to try again.
pub const NO_GROUND_AT_ALL_NOTE: &str = "The map here could not be loaded";
/// … after this long (s): the next tile is usually there at once.
const NO_GROUND_AFTER_S: f64 = 2.0;

/// A lean grid ride: the part of the zone's graph the ride has, and the
/// blocks asked for.
struct LeanRide {
    zone: ocw_worldstore::stream::grid::LeanZone,
    part: ocw_world::grid::part::GraphPart,
    asked: BTreeSet<usize>,
    last_s: f64,
    /// Which blocks to hold (spec 4.7.5 E2: the blocks behind the rider
    /// are dropped, at most `BROWSER_MAX_BLOCKS`).
    feed: ocw_world::grid::feed::BlockFeed,
    /// Where the rider was at the last look, and when (its speed).
    last_at: Option<([f64; 2], f64)>,
    /// A route ride: the blocks of its route are held for good.
    routed: bool,
    /// Another place the ride goes to (home metres): its blocks are held,
    /// too ([`WorldStream::roads_ready`]).
    place: Option<[f64; 2]>,
}

/// How many graph blocks beside its route's a route ride holds: those
/// within reach of the rider (four at a corner of the blocks).
const ROUTE_SPARE_BLOCKS: usize = 4;

/// How often a lean ride looks for the graph blocks near the rider (s).
const LEAN_CHECK_S: f64 = 3.0;

impl WorldStream {
    pub fn new(options: WorldOptions, mut session: SessionConfig) -> Self {
        let mut progress = ocw_worldstore::stream::progress::LoadProgress::new(&options.spec);
        progress.place = options.place.clone();
        // The title is there from the first frame.
        let screen = progress.lines();
        let quiet = options.own.is_some();
        // Only the road picker needs a device fix, never the session.
        if let Some(w) = &mut session.world {
            w.own = None;
        }
        let shared = StreamShared {
            progress,
            ..StreamShared::default()
        };
        Self {
            shared: Arc::new(Mutex::new(shared)),
            options,
            session,
            resident: None,
            identity: None,
            pending: None,
            started: false,
            failed: BTreeSet::new(),
            last_plan_s: f64::NEG_INFINITY,
            last_publish_s: f64::NEG_INFINITY,
            screen,
            asked: false,
            road_feel: None,
            ground: None,
            obstacles: None,
            lamp_pkg: None,
            last_centre: None,
            woods: None,
            started_s: 0.0,
            stage_mark: 0,
            routed: false,
            ahead: Vec::new(),
            last_ahead_s: f64::NEG_INFINITY,
            net: None,
            world_id: None,
            routes: Vec::new(),
            lean: None,
            roads_shown: false,
            ground_wait: None,
            off_ground: None,
            quiet,
        }
    }

    /// The log says no more where the rider is (spec 3.2.9).
    pub fn keep_quiet(&mut self) {
        self.quiet = true;
        self.last_centre = None;
        *RIDER_AT.lock().expect("not poisoned") = None;
    }

    /// The ride is over: its driver ends, what it holds goes.
    pub fn end(self) {
        *RIDER_AT.lock().expect("not poisoned") = None;
        let mut s = self.shared.lock().expect("not poisoned");
        *s = StreamShared {
            ended: true,
            ..StreamShared::default()
        };
        s.progress.stage = Stage::Failed;
    }

    /// Whether the ride may start: nothing is on its way any more and the
    /// ground at its start is here. A tile of it that did not come (the
    /// network, a server error) is asked for again, up to
    /// `FIRST_GROUND_WAIT_S`; one that is broken or not there is not
    /// waited for (`failed`; the loading screen has said so).
    fn ground_ready(&mut self, now: f64, console: Option<&mut ConsoleState>) -> bool {
        use ocw_worldstore::stream::schedule::{FIRST_GROUND_M, FIRST_GROUND_WAIT_S};
        let (Some(r), Some(ride)) = (self.resident.as_mut(), self.pending.as_ref()) else {
            return false;
        };
        let start = ride.start;
        let lost = |r: &ResidentTiles| {
            let mut near = r.lacking_near(start, FIRST_GROUND_M);
            near.retain(|k| !self.failed.contains(k));
            near
        };
        let over = |since: f64| now - since >= FIRST_GROUND_WAIT_S && !r.is_empty();
        let done = match self.ground_wait {
            // A request that never answers holds the start no longer.
            Some((since, ..)) if over(since) => {
                let line = "The map at the start did not load: the ride begins without it, it is asked for again on the way";
                warn!("world: {line}");
                if let Some(c) = console {
                    c.print(line);
                }
                true
            }
            _ if r.pending() > 0 => return false,
            _ => !r.is_empty() && lost(r).is_empty(),
        };
        if done {
            if self.ground_wait.take().is_some() {
                self.shared.lock().expect("not poisoned").progress.step = None;
            }
            return true;
        }
        let pause = |n| ocw_worldstore::retry::pause(n).as_secs_f64().min(4.0);
        let Some((since, asked, at)) = self.ground_wait else {
            self.ground_wait = Some((now, 1, now + pause(1)));
            warn!("world: the ground at the start did not come, asked for again");
            self.shared.lock().expect("not poisoned").progress.step =
                Some("The map at the start did not load, trying again …".into());
            return false;
        };
        if now >= at {
            self.ground_wait = Some((since, asked + 1, now + pause(asked + 1)));
            // (Nothing at all came: the whole ring.)
            let again = match r.is_empty() {
                true => r.update_ahead(start, &[]),
                false => {
                    let lost = lost(r);
                    r.ask(&lost)
                }
            };
            self.request(again);
        }
        false
    }

    /// Notes whether the tile under `p` is here (each streaming step).
    fn watch_ground(&mut self, now: f64, p: Option<[f64; 2]>) {
        let note = p.zip(self.resident.as_ref()).and_then(|(p, r)| {
            let k = r.tile_at(p);
            (!r.is_resident(k) && r.has_tile(k)).then(|| match self.failed.contains(&k) {
                true => NO_GROUND_AT_ALL_NOTE,
                false => NO_GROUND_NOTE,
            })
        });
        let since = self.off_ground.map_or(now, |(s, _)| s);
        self.off_ground = note.map(|n| (since, n));
    }

    /// [`NO_GROUND_NOTE`] or [`NO_GROUND_AT_ALL_NOTE`], when it is due.
    pub fn ground_note(&self, now: f64) -> Option<&'static str> {
        self.off_ground
            .filter(|(since, _)| self.started && now - since >= NO_GROUND_AFTER_S)
            .map(|(_, note)| note)
    }

    /// The loading failed (the screen says why).
    pub fn failed_to_load(&self) -> Option<String> {
        let s = self.shared.lock().expect("not poisoned");
        (s.progress.stage == Stage::Failed && !self.started)
            .then(|| s.progress.error.clone().unwrap_or_default())
    }

    /// One line on the streaming state.
    /// Whether the ride holds the roads round `p` (home metres); from the
    /// first ask on their blocks are loaded and held beside the rider's.
    pub fn roads_ready(&mut self, p: [f64; 2]) -> bool {
        use ocw_worldstore::stream::grid::{LEAN_START_REACH_M, blocks_near};
        let Some(lean) = self.lean.as_mut() else {
            return true;
        };
        if lean.place != Some(p) {
            lean.place = Some(p);
            lean.last_s = f64::NEG_INFINITY;
        }
        let names = lean.zone.grid_blocks();
        blocks_near(&lean.zone.zone, p, LEAN_START_REACH_M).is_ok_and(|v| {
            v.into_iter()
                .filter_map(|i| names.get(i).copied().flatten())
                .all(|b| lean.part.has(&b))
        })
    }

    pub fn status_line(&self, wasm_memory: Option<u64>) -> String {
        let Some(r) = &self.resident else {
            return "world streaming: loading".into();
        };
        let s = self.shared.lock().expect("not poisoned");
        let t = &s.tile_stats;
        format!(
            "world streaming: {} of {} tiles resident ({}, peak {}), {} loaded, {} dropped, {} pending; {} drawn, {} ahead; the ride's details: obstacles {}, ground {}, leaves {}; tiles from network {}, from cache {}{}{}",
            r.len(),
            r.tile_count(),
            mb(r.resident_bytes()),
            mb(r.peak_bytes()),
            r.loaded_total,
            r.dropped_total,
            r.pending(),
            self.lamp_pkg.as_ref().map_or(0, |p| p.tiles.len()),
            self.ahead.len(),
            mb(self
                .obstacles
                .as_ref()
                .map_or(0, |o| o.approx_bytes() as u64)),
            mb(self.ground.as_ref().map_or(0, |g| g.approx_bytes() as u64)),
            mb(self
                .net
                .as_ref()
                .and_then(|n| n.leaves())
                .map_or(0, |l| l.approx_bytes() as u64)),
            mb(t.network_bytes),
            mb(t.cache_bytes),
            wasm_memory.map_or(String::new(), |m| format!(
                ", wasm memory {}, {}, {}",
                mb(m),
                crate::heap::summary(),
                crate::gpu_memory::GpuMemory::now().summary()
            )),
            self.last_centre
                .filter(|_| !self.quiet)
                .map_or(String::new(), |c| format!(
                    "; rider at {:.0},{:.0}",
                    c[0], c[1]
                )),
        )
    }

    /// The routes Navi → Routes lists: on a grid the zone's route list from
    /// its signed root (spec 4.7.4 *The route list in the root*) – known
    /// as soon as the root is read, before any graph block is fetched,
    /// and every route of the zone even on a lean ride –, else (a package,
    /// a root without a list) the routes of the base.
    pub fn route_list(&self) -> Vec<ocw_client::menu::routes::PackageRoute> {
        let s = self.shared.lock().expect("not poisoned");
        match s.progress.blocks.as_ref().map(|b| b.routes.clone()) {
            Some(list) if !list.is_empty() => list
                .iter()
                .map(|r| ocw_client::menu::routes::PackageRoute {
                    name: r.name.clone(),
                    length_m: r.length_km * 1000.0,
                    climb_m: Some(r.climb_m),
                })
                .collect(),
            _ => self.routes.clone(),
        }
    }

    /// A lean grid ride's graph blocks: (loaded, the zone's).
    pub fn lean_blocks(&self) -> Option<(usize, usize)> {
        self.lean
            .as_ref()
            .map(|l| (l.part.blocks().len(), l.zone.zone.blocks.len()))
    }

    /// A lean grid ride's road blocks for the HUD (spec 4.7.5 E2: the
    /// resident-block counter): "road blocks 3 of 168 (5 dropped), 12 MB".
    pub fn blocks_line(&self) -> Option<String> {
        let l = self.lean.as_ref()?;
        Some(blocks_line(&l.part.stats(), l.zone.zone.blocks.len()))
    }

    /// The ride's road network (free ride and route rides).
    pub fn road_network(&self) -> Option<&Arc<RoadNetwork>> {
        self.net.as_ref()
    }

    fn request(&mut self, wanted: Vec<(TileKey, usize)>) -> usize {
        let wanted: Vec<(TileKey, usize)> = wanted
            .into_iter()
            .filter(|(k, _)| !self.failed.contains(k))
            .collect();
        let n = wanted.len();
        self.shared
            .lock()
            .expect("not poisoned")
            .requests
            .extend(wanted);
        n
    }
}

/// The base arrived: the ride is prepared and the first tiles requested.
fn on_base(stream: &mut WorldStream, base: StreamBase, start: RideStart<'_>) -> Result<(), String> {
    let library = match start {
        RideStart::Library(l) => Some(l),
        _ => None,
    };
    // (A phone's base came cut to its course: `StreamConfig::keep`.)
    let m = &base.manifest;
    stream.identity = Some(format!("{}@{}", m.id, m.version));
    stream.world_id = Some(m.id.clone());
    stream.routes = base
        .package
        .base()
        .routes
        .iter()
        .map(|r| ocw_client::menu::routes::PackageRoute {
            name: r.name.clone(),
            length_m: graph_route_length_m(r),
            climb_m: None,
        })
        .collect();
    if let Some(l) = library
        && !ocw_world::grid::same_world(&l.route.world, &m.id)
    {
        return Err(format!(
            "library route {} is a route of {}, not of {}",
            l.route.id, l.route.world, m.id
        ));
    }
    if let RideStart::Imported(i) = start
        && !ocw_world::grid::same_world(&i.world, &m.id)
    {
        return Err(format!(
            "imported route {} is a route of {}, not of {}",
            i.name, i.world, m.id
        ));
    }
    info!(
        "world {}@{}: {} ({}), {} tiles, trust: {}",
        m.id,
        m.version,
        m.name,
        mb(base.file.size),
        base.package.head.tile_count,
        base.trust
    );
    // A lean grid ride (spec 4.7.4 *The browser's lean grid ride*): the
    // part of the zone's graph the base holds, and the zone for the next
    // blocks.
    let lean = stream.shared.lock().expect("not poisoned").lean.take();
    let numbering = lean
        .as_ref()
        .map(|(_, part, _)| Arc::new(part.numbering().clone()));
    let mut ride = world_ride_on(
        base.package.base(),
        base.package.land_use(),
        &stream.options,
        &stream.session.name,
        start,
        numbering,
    )?;
    stream.lean = lean.map(|(zone, part, routed)| {
        let (v, e) = part.size();
        info!(
            "world: a lean ride on {} of the zone's {} graph blocks ({v} vertices, {e} edges of {} / {})",
            part.blocks().len(),
            zone.zone.blocks.len(),
            part.numbering().vertex_count,
            part.numbering().edge_count
        );
        LeanRide {
            asked: BTreeSet::new(),
            last_s: f64::NEG_INFINITY,
            // The route's blocks stay for the next lap; beside them the
            // blocks around the rider.
            last_at: None,
            feed: ocw_world::grid::feed::BlockFeed::browser(if routed {
                part.blocks().len().max(2) + ROUTE_SPARE_BLOCKS
            } else {
                ocw_world::grid::feed::BROWSER_MAX_BLOCKS
            }),
            routed,
            zone,
            part,
            place: None,
        }
    });
    // A grid zone whose tiles carry their details (spec 4.7.4 Q11 (a)):
    // the obstacles and leaves come with the tiles (`detail_tiles`).
    if let Course::FreeRide { net, .. } | Course::RouteRide { net, .. } = &ride.course {
        stream_tile_details(Some(net), base.package.carries_tile_details());
    }
    // The grid world's version the ride pinned (spec 4.7.4 S-3c): compared
    // with a shared session server's.
    let grid = stream.shared.lock().expect("not poisoned").grid.clone();
    if let Some(g) = &grid {
        info!(
            "world version {} ({})",
            g.version,
            g.root_sha256
                .map_or_else(|| "unsigned".to_string(), |s| s.to_string())
        );
    }
    ride.client
        .set_world_grid(grid.as_ref().map(ocw_client::world_trust::grid_id));
    info!("world ride: {}", ride.description);
    stage(&format!("ride prepared: {}", ride.description));
    let mut resident = ResidentTiles::new(base.package, &base.file, stream.options.residency);
    // The ride starts with the ring around the start and the corridor of
    // the first 5 km of a route (spec 4.7.4 Q6 (b)); the route's whole
    // corridor is prefetched into the chunk cache behind them (*Prefetch*
    // 3) – the desktop's rules (`ocw_worldstore::stream::schedule`).
    use ocw_worldstore::stream::schedule as sched;
    let size = f64::from(resident.streamed().head.tile_size_m);
    let route: Vec<[f64; 2]> = match &ride.course {
        ocw_server::Course::RouteRide { net, plan } => plan.points(net, sched::STEP_M),
        _ => Vec::new(),
    };
    let first_ahead = sched::corridor_tiles(
        &sched::first_m(&route, sched::START_AHEAD_M),
        sched::CORRIDOR_M,
        size,
    );
    let first = resident.update_ahead(ride.start, &first_ahead);
    stream.routed = !route.is_empty();
    stream.shared.lock().expect("not poisoned").prefetch = sched::prefetch_chunks(
        &sched::corridor_tiles(&route, sched::CORRIDOR_M, size),
        &ocw_worldstore::stream::plan::tile_chunks(&base.file),
    );
    stage(&format!("{} first tiles asked for", first.len()));
    let n = stream.request(first);
    stream
        .shared
        .lock()
        .expect("not poisoned")
        .progress
        .tiles_wanted = n as u32;
    stream.resident = Some(resident);
    stream.pending = Some(ride);
    Ok(())
}

/// Moves the arrived tiles into the resident set.
fn take_arrived(stream: &mut WorldStream, console: Option<&mut ConsoleState>) {
    let arrived = std::mem::take(&mut stream.shared.lock().expect("not poisoned").arrived);
    let Some(resident) = stream.resident.as_mut() else {
        return;
    };
    let mut console = console;
    for (key, result) in arrived {
        let r = result.and_then(|bytes| resident.arrive(key, &bytes));
        if let Err(e) = r {
            resident.failed(key);
            // Offline: asked for again later (spec 4.7.4).
            if ocw_worldstore::stream::driver::is_offline_error(&e) {
                continue;
            }
            stream.failed.insert(key);
            warn!("world tile {},{}: {e}", key.x, key.z);
            if let Some(c) = console.as_deref_mut() {
                c.print(format!("world tile {},{} not loaded: {e}", key.x, key.z));
            }
        }
    }
}

/// [`WorldStream::ground_note`] on the HUD, unless a nearer message is
/// shown (as the desktop's offline note).
fn ground_note(time: Res<Time>, stream: Option<Res<WorldStream>>, view: Option<ResMut<RideView>>) {
    let (Some(s), Some(mut view)) = (stream, view) else {
        return;
    };
    if let Some(note) = s.ground_note(time.elapsed_secs_f64())
        && view.notice.is_none()
    {
        view.notice = Some(note.into());
    }
}

/// The tile streaming for the renderer's ring of near tiles `ring` (the
/// render distance, 10G): fetch one ring more, keep three more – the
/// page's own policy (`?…` options) as the most (ring 2: the default 3 /
/// 5; ring 1: 2 / 4).
pub fn residency_for(page: Residency, ring: i32) -> Residency {
    Residency {
        fetch_radius: page.fetch_radius.min(ring + 1),
        keep_radius: page.keep_radius.min(ring + 3),
        budget_bytes: page.budget_bytes,
    }
}

/// The streaming each frame: base → ride, arrived tiles, residency
/// around the rider, the renderer's package, the log line.
pub fn stream_world(world: &mut World) {
    let now = world.resource::<Time>().elapsed_secs_f64();
    let Some(mut stream) = world.remove_resource::<WorldStream>() else {
        return;
    };
    // A world signed by a user key nobody here trusts (spec §4.7 *User
    // keys*): the trust dialog; its answer goes back to the driver.
    let question = match &stream.shared.lock().expect("not poisoned").consent {
        ocw_worldstore::stream::driver::Consent::Asking(r) if !stream.asked => Some((**r).clone()),
        _ => None,
    };
    if let Some(request) = question {
        stream.asked = true;
        let msg = ocw_ui::trust::ask(
            world,
            request,
            Some("world continue".into()),
            Some("world stop".into()),
            false,
        );
        info!("{msg}");
    }
    // `?route=` names a library route (spec 2.7 Q1 (a)): the base waits
    // until its GPX file is here (fetched, or kept on this page).
    let wait = match library_wait(world, &stream.options) {
        // A ride with a server: its course comes with the Welcome, a
        // library route this page cannot start is no reason to fail.
        LibraryWait::Fail(e) if stream.options.shared => {
            warn!("world: {e}: riding the server's course from its Welcome");
            LibraryWait::Go(None)
        }
        w => w,
    };
    let base = match wait {
        LibraryWait::Hold => None,
        _ => {
            let mut s = stream.shared.lock().expect("not poisoned");
            if s.base.is_some() && !stream.roads_shown {
                // The road network's build is the load's longest step on
                // the page's thread: its name is on the screen a frame
                // before it starts, and the first tiles' count is known
                // (the ring around the start; never "0 of 0").
                stream.roads_shown = true;
                s.progress.step = Some("Preparing the roads …".into());
                if s.progress.tiles_wanted == 0 {
                    let r = stream.options.residency.fetch_radius.max(0) as u32;
                    s.progress.tiles_wanted = (2 * r + 1).pow(2);
                }
                None
            } else {
                s.base.take()
            }
        }
    };
    // Loaders know the tile centre only. Read the marker directly for
    // local road selection, then discard it even if opening the map fails.
    // If the rider already switched off, the tile centre still works.
    if base.is_some()
        && let Some(tile) = stream.options.own
        && let Some(fix) = world
            .get_resource::<ocw_ui::here::HereIcon>()
            .and_then(|i| i.here.marker())
        && ocw_client::menu::places::distance_km((tile.0, tile.1), (fix.lat, fix.lon)) < 1.0
    {
        stream.options.own = Some(crate::here::OwnPlace(fix.lat, fix.lon));
    }
    let ride = base.map(|base| match wait {
        LibraryWait::Fail(e) => Err(e),
        LibraryWait::Go(lib) => on_base(
            &mut stream,
            base,
            lib.as_ref().map_or(RideStart::None, RideStart::Library),
        ),
        LibraryWait::Imported(i) => on_base(&mut stream, base, RideStart::Imported(&i)),
        LibraryWait::Hold => unreachable!("no base taken while held"),
    });
    if ride.is_some() {
        // The start is a point on a road now. Discard the device fix on
        // either outcome, including a failure to prepare the road.
        stream.options.own = None;
        stream.shared.lock().expect("not poisoned").progress.step = None;
    } else if stream.options.own.is_some()
        && stream.shared.lock().expect("not poisoned").progress.stage == Stage::Failed
    {
        stream.options.own = None;
    }
    if let Some(Err(e)) = ride {
        error!("world: {e}");
        let mut s = stream.shared.lock().expect("not poisoned");
        s.progress.stage = Stage::Failed;
        s.progress.error = Some(e);
    }
    {
        let mut console = world.get_resource_mut::<ConsoleState>();
        crate::heap::probe("stream: tiles arrived", || {
            take_arrived(&mut stream, console.as_deref_mut())
        });
    }
    if !stream.started {
        let ready = {
            let mut console = world.get_resource_mut::<ConsoleState>();
            stream.ground_ready(now, console.as_deref_mut())
        };
        if ready && let Some(ride) = stream.pending.take() {
            start_ride(world, &mut stream, ride, now);
        }
    } else if now - stream.last_plan_s >= PLAN_INTERVAL_S {
        stream.last_plan_s = now;
        let view = world.get_resource::<RideView>();
        // The rider might already have been near enough, or opted to
        // stay in a shared ride. In both cases the camera can be at the
        // exact fix without a ride change having silenced diagnostics.
        if !stream.quiet && view.is_some_and(|v| v.here.is_some() || v.look_around.is_some()) {
            stream.keep_quiet();
        }
        let focus = view.and_then(ocw_render::flight_world::stream_focus);
        // The render distance's tile ring (spec §14 Phase 10, 10G): a short
        // distance fetches and keeps fewer tiles.
        let ring = world
            .get_resource::<ocw_render::package::StreamRadius>()
            .map_or(ocw_render::package::STREAM_RADIUS, |r| r.0);
        let policy = residency_for(stream.options.residency, ring);
        let centre = focus.as_ref().map(|f| f.centre);
        stream.watch_ground(now, centre);
        if !stream.quiet && centre.is_some() {
            stream.last_centre = centre;
            *RIDER_AT.lock().expect("not poisoned") = centre;
        }
        let ahead_cap = world
            .get_resource::<crate::memory::AheadCap>()
            .and_then(|c| c.0);
        if let (Some(focus), Some(r)) = (focus, stream.resident.as_mut()) {
            r.policy = policy;
            // The road ahead (the shared rules), every AHEAD_INTERVAL_S.
            if now - stream.last_ahead_s >= AHEAD_INTERVAL_S
                && let Some(view) = world.get_resource::<RideView>()
            {
                stream.last_ahead_s = now;
                let size = f64::from(r.streamed().head.tile_size_m);
                stream.ahead = ocw_ui::world_stream::road_ahead(
                    view,
                    stream.net.as_deref(),
                    stream.routed,
                    focus.centre,
                    size,
                );
                // A phone streams only the nearest tiles ahead (nearest
                // along the road first; `memory::AheadCap`).
                if let Some(cap) = ahead_cap {
                    stream.ahead.truncate(cap);
                }
            }
            let (gone, wanted) = crate::heap::probe("stream: plan", || {
                (
                    r.forget_left_behind(focus.centre, &stream.ahead),
                    r.update_ahead(focus.centre, &stream.ahead),
                )
            });
            if !gone.is_empty() {
                let gone: BTreeSet<TileKey> = gone.into_iter().collect();
                stream
                    .shared
                    .lock()
                    .expect("not poisoned")
                    .requests
                    .retain(|(k, _)| !gone.contains(k));
            }
            stream.request(wanted);
        }
        // Only the resident tiles within the keep radius go to the
        // renderer and the ride, as on the desktop (`take_package_within`):
        // before, every resident tile – the corridor ahead included, 110 →
        // 220 tiles on the iPhone of 2026-12-18 – was copied into each new
        // package with its details (buildings, land use, obstacles,
        // leaves), and the renderer, the ground map and the obstacles kept
        // them all.
        let keep = stream.resident.as_ref().map_or(0, |r| r.policy.keep_radius);
        if now - stream.last_publish_s >= PUBLISH_INTERVAL_S
            && let Some(c) = centre
            && let Some(pkg) = stream
                .resident
                .as_mut()
                .and_then(|r| r.take_package_within(c, keep))
        {
            stream.last_publish_s = now;
            crate::heap::probe("stream: ground map", || {
                ocw_ui::world_stream::ground_tiles(stream.ground.as_deref(), &pkg)
            });
            crate::heap::probe("stream: details", || {
                detail_tiles(stream.net.as_deref(), &pkg)
            });
            let pkg = Arc::new(pkg);
            stream.lamp_pkg = Some(pkg.clone());
            crate::heap::probe("stream: publish", || {
                publish(
                    world,
                    pkg,
                    stream.road_feel.as_deref(),
                    stream.woods.as_deref(),
                )
            });
        }
        // Poles are only hit in wild mode (also off the road): placed
        // while the own rider is wild, dropped when it is back on the road
        // (bots never leave it), so an ordinary ride pays nothing.
        let wild = world
            .get_resource::<crate::plugin::Session>()
            .is_some_and(|s| s.0.client.wild());
        match (&stream.lamp_pkg, centre) {
            (Some(pkg), Some(c)) if wild => lamp_tiles(stream.obstacles.as_deref(), pkg, Some(c)),
            _ => drop_lamp_tiles(stream.obstacles.as_deref()),
        }
    }
    if stream.started {
        crate::heap::probe("stream: graph blocks", || {
            grow_lean(world, &mut stream, now)
        });
    }
    {
        let s = stream.shared.lock().expect("not poisoned");
        stream.screen = s.progress.lines();
    }
    // The first seconds of the ride (the renderer's world-wide builds –
    // far terrain, colour maps, the first tiles' meshes – come in these
    // frames): a stage line each time the memory grew by STAGE_STEP.
    if stream.started && now - stream.started_s < RIDE_STAGES_S {
        let used = memory_mark();
        if used >= stream.stage_mark + STAGE_STEP {
            stream.stage_mark = used;
            stage(&format!("riding {:.1} s", now - stream.started_s));
        }
    }
    if stream.started {
        report(world, &stream, now);
    }
    world.insert_resource(stream);
}

/// The streaming's lines in the page's log, when they are due
/// (`crate::reports`: seldom, every 2 s when somebody asked).
fn report(world: &mut World, stream: &WorldStream, now: f64) {
    let Some(r) = stream.resident.as_ref() else {
        return;
    };
    let g = crate::gpu_memory::GpuMemory::now();
    let state = crate::reports::state(
        r.loaded_total,
        r.dropped_total,
        crate::heap::live(),
        g.slab_bytes.max(g.mesh_bytes) + g.image_bytes,
    );
    let mut reports = world.get_resource_or_init::<crate::reports::Reports>();
    let Some(due) = reports.stream(now, state) else {
        return;
    };
    let (kinds, groups) = (reports.groups(24), reports.groups(16));
    info!("{}", stream.status_line(crate::wasm_memory_bytes()));
    if due == crate::reports::Due::Line {
        return;
    }
    info!("{}", ecs_line(world));
    info!(
        "{}",
        crate::gpu_memory::kinds_line(&crate::gpu_memory::kinds())
    );
    let draws = ocw_render::mesh_kind::draw_sums(world);
    info!("{}", ocw_render::mesh_kind::draws_line(&draws, kinds));
    info!("{}", ocw_render::mesh_kind::entities_line(world, groups));
}

/// The rider's place as the streaming saw it last (home metres;
/// `window.ocw.heap().rider`: the browser test finds the tile crossings
/// with it, spec 14 Phase 10 B7).
static RIDER_AT: std::sync::Mutex<Option<[f64; 2]>> = std::sync::Mutex::new(None);

/// [`RIDER_AT`].
pub fn rider_at() -> Option<[f64; 2]> {
    RIDER_AT.lock().ok().and_then(|r| *r)
}

/// What the main world holds (entities, meshes, materials, images): the
/// log's line next to the streaming state, so a count that grows with the
/// distance ridden shows.
fn ecs_line(world: &World) -> String {
    let n = |len: Option<usize>| len.map_or("-".to_string(), |l| l.to_string());
    format!(
        "world ecs: {} entities ({} slots), {} archetypes, {} meshes, {} materials, {} images",
        // Spawned ones: `len()` is the entity table's slots, which grow
        // to the vector's capacity (4346 → 8692 at once in the iPhone's
        // log of 2026-12-19 – no entity was kept twice).
        world.entities().count_spawned(),
        world.entities().len(),
        world.archetypes().len(),
        n(world.get_resource::<Assets<Mesh>>().map(|a| a.len())),
        n(world
            .get_resource::<Assets<StandardMaterial>>()
            .map(|a| a.len())),
        n(world.get_resource::<Assets<Image>>().map(|a| a.len())),
    )
}

/// The resident-block counter (spec 4.7.5 E2), as the HUD and the log
/// show it – the same line as the desktop's.
pub use ocw_worldstore::stream::progress::blocks_line;

/// A lean grid ride's graph blocks (spec 4.7.4 *The browser's lean grid
/// ride*, 4.7.5 E2): every [`LEAN_CHECK_S`] the blocks within
/// `KEEP_REACH_M` of the rider that the ride does not have are asked for
/// (the page's block task fetches and checks them) and the blocks behind
/// that no path is on are dropped (`BlockFeed`: nobody within 5 km for 2
/// minutes, at most `BROWSER_MAX_BLOCKS`); those that came are joined
/// into the graph part, the resident package gets the new graph, and the
/// client and the local server ride on (their paths rebased: every index
/// they hold stays, a dropped road's slot is a tombstone).
fn grow_lean(world: &mut World, stream: &mut WorldStream, now: f64) {
    let Some(lean) = stream.lean.as_mut() else {
        return;
    };
    // One block a frame: read together, the blocks that came at once all lay
    // in the memory twice, as fetched and as read.
    let arrived = {
        let mut s = stream.shared.lock().expect("not poisoned");
        (!s.blocks_arrived.is_empty()).then(|| s.blocks_arrived.remove(0))
    };
    let mut gone_blocks = Vec::new();
    if now - lean.last_s >= LEAN_CHECK_S {
        lean.last_s = now;
        let focus = world
            .get_resource::<RideView>()
            .and_then(ocw_render::flight_world::travel_focus);
        if let Some(f) = focus {
            let mut round = vec![f.centre];
            round.extend(lean.place);
            // The blocks the paths are on stay.
            let mut in_use = BTreeSet::new();
            let mut waits = false;
            if let Some(session) = world.get_resource::<crate::plugin::Session>() {
                let s = &session.0;
                in_use.extend(s.client.edges_in_use());
                if lean.routed {
                    in_use.extend(s.client.stored_route_edges());
                    waits = s.client.waits_for_roads();
                }
                if let crate::session::ServerLink::Local(server) = &s.server {
                    in_use.extend(server.server().session().edges_in_use());
                }
            }
            let pinned = lean.part.blocks_of_edges(in_use);
            if let Some((p, t)) = lean.last_at.replace((f.centre, now))
                && now > t
            {
                let d = (f.centre[0] - p[0]).hypot(f.centre[1] - p[1]);
                lean.feed.keep_ahead(d / (now - t));
            }
            let (want, gone) = lean.zone.plan(
                &mut lean.feed,
                now,
                &lean.part,
                &lean.asked,
                &round,
                &[],
                &pinned,
            );
            let want = if waits {
                // The server rides another route than the page was opened
                // for: the next blocks from the rider outwards until its
                // roads are here.
                let next = ocw_worldstore::stream::grid::blocks_near(
                    &lean.zone.zone,
                    f.centre,
                    f64::INFINITY,
                );
                next.unwrap_or_default()
                    .into_iter()
                    .filter(|i| !lean.asked.contains(i))
                    .filter(|&i| {
                        ocw_world::grid::GridBlock::parse(&lean.zone.zone.blocks[i].name)
                            .is_some_and(|b| !lean.part.has(&b))
                    })
                    .take(ROUTE_SPARE_BLOCKS)
                    .collect()
            } else {
                gone_blocks = gone;
                want
            };
            let want: Vec<usize> = want.into_iter().filter(|i| lean.asked.insert(*i)).collect();
            if !want.is_empty() {
                info!(
                    "world: graph blocks {} asked for (the rider nears them)",
                    want.iter()
                        .map(|&i| lean.zone.zone.blocks[i].name.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                );
                let mut s = stream.shared.lock().expect("not poisoned");
                s.block_requests.extend(want);
            }
        }
    }
    let bytes = arrived.and_then(|(i, got)| {
        got.inspect_err(|e| {
            // Asked for again at the next look (offline, a failed fetch).
            lean.asked.remove(&i);
            warn!("world: graph block {}: {e}", lean.zone.zone.blocks[i].name);
        })
        .ok()
    });
    if bytes.is_none() && gone_blocks.is_empty() {
        return;
    }
    let (Some(resident), Some(old)) = (stream.resident.as_mut(), stream.net.clone()) else {
        return;
    };
    let started = bevy::platform::time::Instant::now();
    let block = match bytes.map(|b| lean.zone.read_one(&b)).transpose() {
        Ok(b) => b,
        Err(e) => {
            warn!("world: graph blocks not read: {e}");
            return;
        }
    };
    let mut changed = false;
    if !gone_blocks.is_empty() {
        match ocw_world::grid::assemble::drop_part_blocks(
            &mut lean.part,
            resident.streamed_mut(),
            &gone_blocks,
        ) {
            Ok((_, d)) => changed |= d,
            Err(e) => warn!("world: graph blocks not dropped: {e}"),
        }
        info!(
            "world: graph blocks {} dropped (no rider near)",
            gone_blocks
                .iter()
                .map(|b| b.name())
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
    if let Some(b) = &block
        && let Some(i) = lean
            .zone
            .zone
            .blocks
            .iter()
            .position(|z| z.name == b.block.name())
    {
        lean.asked.remove(&i);
    }
    match ocw_world::grid::assemble::grow_part_into(
        &mut lean.part,
        resident.streamed_mut(),
        block.into_iter().collect(),
    ) {
        Ok((_, grew)) => changed |= grew,
        Err(e) => warn!("world: graph blocks not joined: {e}"),
    }
    if !changed {
        return;
    }
    let pkg = resident.streamed().base();
    let Some(graph) = pkg.graph.clone() else {
        return;
    };
    let net = Arc::new(
        old.regrown(graph, pkg)
            .with_wire_numbering(Some(Arc::new(lean.part.numbering().clone()))),
    );
    let mut rode_on = false;
    if let Some(mut session) = world.get_resource_mut::<crate::plugin::Session>() {
        let s = &mut session.0;
        rode_on = s.client.grow_network(net.clone());
        if let crate::session::ServerLink::Local(server) = &mut s.server {
            rode_on &= server.server_mut().grow_network(net.clone());
        }
    }
    stream.net = Some(net);
    info!(
        "world: the road network changed: {} ({} vertices, {} edges live) in {:.0} ms{}",
        blocks_line(&lean.part.stats(), lean.zone.zone.blocks.len()),
        lean.part.stats().live_vertices,
        lean.part.stats().live_edges,
        started.elapsed().as_secs_f64() * 1000.0,
        if rode_on {
            ""
        } else {
            " – the ride did not take it"
        }
    );
}

/// New resident tiles for the renderer (no re-mesh of the tiles already
/// there; the far terrain is rebuilt from them): shared with the desktop's
/// streaming (`ocw_ui::world_stream`, spec 4.7.4 S-1).
fn publish(
    world: &mut World,
    pkg: Arc<WorldPackage>,
    feel: Option<&ocw_world::road_feel::RoadFeelMap>,
    woods: Option<&ocw_world::woods::Woods>,
) {
    ocw_ui::world_stream::publish(world, 0, pkg, feel, woods);
}

pub use ocw_ui::world_stream::{
    LAMP_RING, detail_tiles, drop_lamp_tiles, feel_tiles, lamp_tiles, stream_tile_details,
};

/// Starts the ride: the session on the package's road graph, the world
/// for the renderer, the scene rebuilt.
fn start_ride(world: &mut World, stream: &mut WorldStream, ride: WorldRide, now: f64) {
    let Some(pkg) = stream
        .resident
        .as_mut()
        .and_then(ResidentTiles::take_package)
    else {
        return;
    };
    stream.started = true;
    stream.started_s = now;
    stream.stage_mark = memory_mark();
    stream.last_publish_s = now;
    stream.road_feel = match &ride.course {
        Course::FreeRide { net, .. } | Course::RouteRide { net, .. } => {
            net.road_feel_map().cloned()
        }
        Course::Route(_) => None,
    };
    feel_tiles(stream.road_feel.as_deref(), &pkg);
    stream.ground = match &ride.course {
        Course::FreeRide { net, .. } | Course::RouteRide { net, .. } => net.ground().cloned(),
        Course::Route(_) => None,
    };
    if let Some(g) = &stream.ground {
        g.add_package_tiles(&pkg);
    }
    stream.net = match &ride.course {
        Course::FreeRide { net, .. } | Course::RouteRide { net, .. } => Some(net.clone()),
        Course::Route(_) => None,
    };
    stream.obstacles = match &ride.course {
        Course::FreeRide { net, .. } | Course::RouteRide { net, .. } => net.obstacles().cloned(),
        Course::Route(_) => None,
    };
    detail_tiles(stream.net.as_deref(), &pkg);
    stream.woods = match &ride.course {
        Course::FreeRide { net, .. } | Course::RouteRide { net, .. } => net.woods().cloned(),
        Course::Route(_) => None,
    };
    let id = stream.identity.clone().unwrap_or_default();
    let (zone, _) = ocw_client::sky::place_zone(pkg.time_zone.as_deref(), Some(pkg.origin));
    let pkg = Arc::new(pkg);
    stream.lamp_pkg = Some(pkg.clone());
    if let Some(w) = &stream.woods {
        w.set_package(pkg.clone());
    }
    stage(&format!("first tiles here ({} tiles)", pkg.tiles.len()));
    world.insert_resource(PackageWorld {
        set: Arc::new(WorldSet::new(&id, pkg)),
        loader: None,
    });
    stage("world set made");
    // The local server, or a remote one (B3) on the same package.
    let transport = crate::plugin::MakeTransport::for_config(world, &stream.session);
    let config = SessionConfig {
        start_m: 0.0,
        // As set now: it may have changed while the world loaded.
        roundabout_exit: ocw_ui::roundabout::exit_at_start(world),
        ..stream.session.clone()
    };
    let session = WebSession::start(ride.course, ride.client, &config, transport);
    stage("session started");
    world.insert_resource(Session(session));
    world.insert_resource(Place(zone));
    crate::here::carry_over(world);
    if let Some(mut view) = world.get_resource_mut::<RideView>() {
        view.free_ride = true;
        view.riders.clear();
    }
    ocw_render::rebuild_scene(world);
    stage("scene rebuilt: riding");
    let summary = {
        let mut s = stream.shared.lock().expect("not poisoned");
        if s.progress.stage == Stage::FirstTiles {
            s.progress.stage = Stage::Riding;
        }
        s.progress.summary()
    };
    info!("{summary}");
    info!("{}", stream.status_line(crate::wasm_memory_bytes()));
}

/// The trust dialog's answer for the streamed world (`world continue |
/// stop`): the keys trusted now (the user's and those of *Load once*) go
/// to the driver, which checks the manifest again – an untrusted key asks
/// once more.
pub fn answer_trust(world: &mut World, agree: bool) -> Result<String, String> {
    use ocw_worldstore::stream::driver::Consent;
    let keys = world
        .get_resource::<ocw_ui::trust::TrustedKeys>()
        .map(|k| k.roots())
        .unwrap_or_default();
    let mut stream = world
        .get_resource_mut::<WorldStream>()
        .ok_or("no world is being loaded")?;
    stream.asked = false;
    let mut s = stream.shared.lock().expect("not poisoned");
    if agree {
        let mut all = keys;
        all.extend(ocw_worldstore::userkeys::once_roots());
        s.consent = Consent::Granted(all);
        Ok("loading the world".into())
    } else {
        s.consent = Consent::Declined;
        Ok("the world is not loaded".into())
    }
}

/// The world plugin: the stream resource and its system (the driver is
/// started by the platform: `crate::browser` in the browser, the tests'
/// [`NativeDriver`] natively).
pub struct WebWorldPlugin {
    pub options: WorldOptions,
    pub session: SessionConfig,
}

/// The far view's loader for the world of `options`.
pub fn far_view_loader(options: &WorldOptions) -> Option<ocw_ui::far_view::FarViewLoader> {
    let index = options.far_view_index()?;
    #[cfg(target_arch = "wasm32")]
    let fetch: Box<dyn ocw_ui::far_view::LodFetch> = Box::new(crate::browser::FarViewFetch);
    #[cfg(not(target_arch = "wasm32"))]
    let fetch: Box<dyn ocw_ui::far_view::LodFetch> =
        Box::new(ocw_ui::far_view::NativeFetch::default());
    // The page's trust: a signed root checked by it; an unsigned
    // `lod.json` or untrusted root only with the unsigned switch
    // (spec 4.7.4 S-3c).
    let params = ocw_worldstore::stream::grid::IndexParams {
        trust: options.trust_store(),
        now_unix_s: ocw_server::unix_now_ms() / 1000,
        policy: if options.allow_unsigned {
            ocw_world::manifest::UnsignedPolicy::Warn
        } else {
            ocw_world::manifest::UnsignedPolicy::Refuse
        },
    };
    Some(ocw_ui::far_view::FarViewLoader::new(index, fetch).with_params(params))
}

/// The streaming's systems (they rest without a [`WorldStream`]).
pub fn add_systems(app: &mut App) {
    app.add_systems(PreUpdate, stream_world)
        .add_systems(Update, ground_note.after(ocw_ui::ViewExtrasSet));
}

impl Plugin for WebWorldPlugin {
    fn build(&self, app: &mut App) {
        app.insert_resource(WorldStream::new(self.options.clone(), self.session.clone()));
        add_systems(app);
        // The route library of the page's world (spec 2.7 Q1 (a)).
        if let Some(url) = &self.options.library {
            app.insert_resource(crate::routes::WebRouteLibrary::new(
                url.clone(),
                self.options.trust_store(),
                self.options
                    .route
                    .as_deref()
                    .filter(|_| !self.options.free_ride),
            ));
        }
        if !app.is_plugin_added::<crate::routes::WebRoutesPlugin>() {
            app.add_plugins(crate::routes::WebRoutesPlugin);
        }
        // The browser's GPX import and its kept routes (spec 2.7 stage 3).
        if !app.is_plugin_added::<crate::gpx::WebGpxPlugin>() {
            app.add_plugins(crate::gpx::WebGpxPlugin {
                options: self.options.clone(),
            });
        }
        // The far view from the grid's pyramid (spec 4.7.4 S-3b).
        if let Some(far) = far_view_loader(&self.options) {
            app.insert_resource(far);
        }
        #[cfg(not(target_arch = "wasm32"))]
        app.add_systems(
            PreUpdate,
            (drive_native, drive_native_grid).before(stream_world),
        );
    }
}

/// Natively (tests): a driver over an in-memory server, stepped until idle
/// each frame.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Resource)]
pub struct NativeDriver(
    pub  Mutex<
        ocw_worldstore::stream::driver::StreamDriver<
            ocw_worldstore::stream::MemoryFetch,
            Arc<ocw_worldstore::stream::MemoryStore>,
        >,
    >,
);

#[cfg(not(target_arch = "wasm32"))]
fn drive_native(driver: Option<Res<NativeDriver>>, stream: Option<Res<WorldStream>>) {
    let (Some(driver), Some(stream)) = (driver, stream) else {
        return;
    };
    let mut d = driver.0.lock().expect("not poisoned");
    for _ in 0..64 {
        if !bevy::tasks::block_on(d.step(&stream.shared)) {
            break;
        }
    }
}

/// Natively (tests): a grid zone opened as the page opens it
/// (`crate::browser::drive`: lean around the start, or whole), its driver
/// over the grid's virtual package file, and the page's block task (the
/// next graph blocks asked for, fetched and checked each frame).
#[cfg(not(target_arch = "wasm32"))]
#[derive(Resource)]
pub struct NativeGridDriver {
    driver: Mutex<
        ocw_worldstore::stream::driver::StreamDriver<
            ocw_worldstore::stream::grid::GridFetch<ocw_worldstore::stream::MemoryFetch>,
            Arc<ocw_worldstore::stream::MemoryStore>,
        >,
    >,
    blocks: ocw_worldstore::stream::MemoryFetch,
    store: Arc<ocw_worldstore::stream::MemoryStore>,
}

#[cfg(not(target_arch = "wasm32"))]
impl NativeGridDriver {
    /// Opens `opts.spec` from `site()` (a fresh fetch for the tiles and
    /// one for the blocks) into `shared`, as the page does.
    pub fn open(
        site: impl Fn() -> ocw_worldstore::stream::MemoryFetch,
        store: Arc<ocw_worldstore::stream::MemoryStore>,
        opts: &WorldOptions,
        remote: bool,
        shared: &Mutex<StreamShared>,
    ) -> Result<Self, String> {
        use ocw_worldstore::stream::grid;
        let config = opts.stream_config(0)?;
        let params = grid::IndexParams {
            trust: config.trust.clone(),
            now_unix_s: ocw_server::unix_now_ms() / 1000,
            policy: config.policy,
        };
        let fetch = site();
        let mut seen = |b: &grid::BlockProgress| {
            shared.lock().expect("not poisoned").progress.set_blocks(b);
        };
        let (g, lean) = bevy::tasks::block_on(open_grid(
            &fetch,
            &opts.spec,
            &params,
            Some(&store),
            &opts.roads_to_open(remote),
            &mut seen,
        ))?;
        let t = std::sync::atomic::AtomicU64::new(0);
        let d = grid_driver(
            shared,
            g,
            lean,
            site(),
            Some(store.clone()),
            config,
            Box::new(move || (t.fetch_add(5, std::sync::atomic::Ordering::Relaxed) + 5) as f64),
        );
        Ok(Self {
            driver: Mutex::new(d),
            blocks: fetch,
            store,
        })
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn drive_native_grid(driver: Option<Res<NativeGridDriver>>, stream: Option<Res<WorldStream>>) {
    let (Some(driver), Some(stream)) = (driver, stream) else {
        return;
    };
    {
        let mut d = driver.driver.lock().expect("not poisoned");
        for _ in 0..64 {
            if !bevy::tasks::block_on(d.step(&stream.shared)) {
                break;
            }
        }
    }
    let (zone, asked) = {
        let mut s = stream.shared.lock().expect("not poisoned");
        (s.lean_zone.clone(), std::mem::take(&mut s.block_requests))
    };
    let Some(zone) = zone else {
        return;
    };
    for i in asked {
        let got = bevy::tasks::block_on(ocw_worldstore::stream::grid::fetch_block(
            &driver.blocks,
            &zone.base_url,
            &zone.zone.blocks[i],
            Some(&driver.store),
            zone.signed,
        ))
        .map(|(b, _)| b);
        stream
            .shared
            .lock()
            .expect("not poisoned")
            .blocks_arrived
            .push((i, got));
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use ocw_world::graph::{Edge, EdgeId, Oneway, RoadClass, RoadGraph, VertexId};
    use ocw_world::manifest::{Manifest, SignedManifest};
    use ocw_world::package::{RoadStrip, Tile};
    use ocw_world::{GraphRoute, RoadDress, RoadSurface, RouteStep};
    use ocw_worldstore::stream::{MemoryFetch, MemoryStore};

    /// The render distance's ring (10G) narrows the streaming, never past
    /// the page's own policy.
    #[test]
    fn the_render_distance_narrows_the_streaming() {
        let page = Residency::default();
        assert_eq!(
            residency_for(page, ocw_render::package::STREAM_RADIUS),
            page
        );
        let near = residency_for(page, 1);
        assert_eq!((near.fetch_radius, near.keep_radius), (2, 4));
        assert_eq!(near.budget_bytes, page.budget_bytes);
        let small = Residency {
            fetch_radius: 1,
            keep_radius: 2,
            ..page
        };
        assert_eq!(residency_for(small, 2), small);
    }

    /// A 5 × 2 tile package with a straight road along z = 500 from x 100
    /// to 4900 and a route on it.
    pub(crate) fn package() -> WorldPackage {
        let mut tiles = std::collections::BTreeMap::new();
        for x in 0..5 {
            for z in 0..2 {
                let key = TileKey { x, z };
                let class = RoadClass::Secondary;
                tiles.insert(
                    key,
                    Tile {
                        key,
                        heights: vec![450.0; 9],
                        roads: vec![RoadStrip {
                            class,
                            width_m: 6.0,
                            points: vec![[0.0, 450.0, 500.0], [1000.0, 450.0, 500.0]],
                            surface: RoadSurface::of_class(class),
                            dress: RoadDress::of_class(class, 6.0),
                            lit: ocw_world::RoadLit::Unknown,
                            condition: Default::default(),
                        }],
                    },
                );
            }
        }
        let graph = RoadGraph {
            vertices: vec![[100.0, 500.0], [4900.0, 500.0]],
            edges: vec![Edge {
                id: EdgeId(7),
                from: VertexId(0),
                to: VertexId(1),
                points: vec![[100.0, 500.0], [4900.0, 500.0]],
                class: RoadClass::Secondary,
                name: Some("Landstrasse".into()),
                width_m: 6.0,
                bridge: false,
                tunnel: false,
                dead_end_m: None,
                boundary: false,
                oneway: Oneway::No,
                bike: Default::default(),
                osm_way: 1,
                profile: Vec::new(),
            }],
            boundary_vertices: Default::default(),
        };
        WorldPackage {
            name: "Strip".into(),
            origin: (47.14, 9.52),
            tile_size_m: 1000.0,
            samples: 3,
            tiles,
            graph: Some(graph.into()),
            landuse: None,
            buildings: None,
            bridges: None,
            routes: vec![GraphRoute {
                name: "Vaduz–Malbun".into(),
                is_loop: false,
                off_road: Default::default(),
                steps: vec![RouteStep::Edge {
                    id: EdgeId(7),
                    from_m: 0.0,
                    to_m: 4800.0,
                }],
            }],
            region: None,
            time_zone: Some("Europe/Vaduz".into()),
            look: Default::default(),
            obstacles: None,
            places: None,
            junctions: None,
            traffic: None,
            aero: None,
            projection: None,
        }
    }

    /// [`package`] with its road lit (`lit=yes`) and each tile's strip
    /// where the graph's edge runs (x from the tile's west edge, the
    /// row z = 0): a row of street lamps along it in every tile.
    fn lit_package() -> WorldPackage {
        let mut pkg = package();
        for (key, t) in pkg.tiles.iter_mut() {
            if key.z != 0 {
                t.roads.clear();
            }
            let x0 = key.x as f32 * 1000.0;
            for r in &mut t.roads {
                r.lit = ocw_world::RoadLit::Yes;
                r.points = vec![[x0, 450.0, 500.0], [x0 + 1000.0, 450.0, 500.0]];
            }
        }
        pkg
    }

    /// `pkg` with only the tiles of `keys` (the streamed versions hold
    /// the resident tiles).
    fn with_tiles(pkg: &WorldPackage, keys: &[TileKey]) -> WorldPackage {
        let mut p = pkg.clone();
        p.tiles.retain(|k, _| keys.contains(k));
        p
    }

    fn net_obstacles(ride: &WorldRide) -> Arc<ocw_world::obstacles::WorldObstacles> {
        match &ride.course {
            Course::FreeRide { net, .. } | Course::RouteRide { net, .. } => {
                net.obstacles().cloned().expect("the ride has obstacles")
            }
            Course::Route(_) => panic!("a package ride"),
        }
    }

    /// The browser's obstacles have the street lamps' poles of the tiles it
    /// holds – exactly the desktop's for the same tiles (index by index,
    /// with the model files' collision proxies) – placed as the tiles come
    /// and dropped with them (spec 14 Phase 12 K3).
    #[test]
    fn the_streamed_tiles_bring_their_lamp_poles() {
        use ocw_sim::collide::props_shapes;
        use ocw_world::obstacles::WorldObstacles;
        let full = lit_package();
        let base = with_tiles(&full, &[]);
        let ride = world_ride(&base, None, &options(), "Ada").unwrap();
        let obst = net_obstacles(&ride);
        assert_eq!(obst.lamp_count(), 0, "a streamed base has no lamps");
        let same = |keys: &[TileKey]| {
            let desktop = WorldObstacles::from_package(&with_tiles(&full, keys)).unwrap();
            assert!(desktop.lamp_count() > 0);
            assert_eq!(obst.lamp_count(), desktop.lamp_count(), "{keys:?}");
            let mut tiles: Vec<TileKey> = desktop.tiles().chain(obst.tiles()).collect();
            tiles.dedup();
            for k in tiles {
                assert_eq!(obst.tile_lamp_feet(k), desktop.tile_lamp_feet(k), "{k:?}");
                assert_eq!(
                    obst.tile_index_with(k, props_shapes()),
                    desktop.tile_index_with(k, props_shapes()),
                    "{k:?}"
                );
            }
        };
        let k = |x, z| TileKey { x, z };
        let first = [k(0, 0), k(1, 0), k(0, 1), k(1, 1)];
        lamp_tiles(Some(&obst), &Arc::new(with_tiles(&full, &first)), None);
        same(&first);
        // The rider moved east: tiles 0 went, 2 came.
        let later = [k(1, 0), k(2, 0), k(1, 1), k(2, 1)];
        lamp_tiles(Some(&obst), &Arc::new(with_tiles(&full, &later)), None);
        same(&later);
        assert_eq!(obst.tile_lamp_feet(k(0, 0)), Vec::new());
        let mut held = obst.streamed_lamp_tiles();
        held.sort();
        let mut want = later.to_vec();
        want.sort();
        assert_eq!(held, want);
        // All tiles: the desktop's whole package.
        let all: Vec<TileKey> = full.tiles.keys().copied().collect();
        lamp_tiles(Some(&obst), &Arc::new(full.clone()), None);
        same(&all);
        assert_eq!(
            obst.lamp_count(),
            WorldObstacles::from_package(&full).unwrap().lamp_count()
        );
        // Near a rider in tile (3, 0): only the tiles of its ring (LAMP_RING).
        lamp_tiles(Some(&obst), &Arc::new(full.clone()), Some([3500.0, 500.0]));
        let mut held = obst.streamed_lamp_tiles();
        held.sort();
        let mut near: Vec<TileKey> = all
            .iter()
            .copied()
            .filter(|t| t.ring(k(3, 0)) <= LAMP_RING)
            .collect();
        near.sort();
        assert_eq!(held, near);
        same(&near);
    }

    /// Spec 4.7.4 Q11 (a): in the browser a grid zone's houses and
    /// obstacles come with its tiles – exactly the desktop's for the same
    /// tiles – and go with them; the collision cache sees them.
    #[test]
    fn the_streamed_tiles_bring_their_houses() {
        use ocw_sim::collide::{ObstacleKind, WorldCache};
        use ocw_world::obstacles::WorldObstacles;
        let mut full = package();
        let mut houses = std::collections::BTreeMap::new();
        for k in full.tiles.keys() {
            let (x0, z0) = (k.x as f32 * 1000.0, k.z as f32 * 1000.0);
            houses.insert(
                *k,
                vec![ocw_world::buildings::Building {
                    kind: ocw_world::buildings::BuildingKind::House,
                    outline: vec![
                        [x0 + 400.0, z0 + 300.0],
                        [x0 + 412.0, z0 + 300.0],
                        [x0 + 412.0, z0 + 310.0],
                        [x0 + 400.0, z0 + 310.0],
                    ],
                    holes: vec![],
                    base_y: 445.0,
                    eave_y: 452.0,
                    roof: ocw_world::buildings::Roof::Flat,
                    tags: Default::default(),
                    parts: Default::default(),
                }],
            );
        }
        full.buildings = Some(houses);
        // The grid zone's base: no details (they are in the tiles).
        let mut base = with_tiles(&full, &[]);
        base.buildings = None;
        let ride = world_ride(&base, None, &options(), "Ada").unwrap();
        let obst = net_obstacles(&ride);
        let net = match &ride.course {
            Course::FreeRide { net, .. } | Course::RouteRide { net, .. } => net.clone(),
            Course::Route(_) => unreachable!(),
        };
        let k = |x, z| TileKey { x, z };
        // Off (a package's base has them all): nothing taken from tiles.
        detail_tiles(Some(&net), &with_tiles(&full, &[k(0, 0)]));
        assert!(obst.tile_index(k(0, 0)).is_none());
        stream_tile_details(Some(&net), true);
        let mut cache = WorldCache::new(Some(obst.clone()));
        let houses = |cache: &mut WorldCache, tick| {
            let mut out = Vec::new();
            cache.solids_near([0.0, 0.0], [999.0, 999.0], tick, &mut out);
            out.iter()
                .filter(|s| s.kind == ObstacleKind::Building)
                .count()
        };
        assert_eq!(houses(&mut cache, 1), 0);
        let same = |keys: &[TileKey]| {
            let desktop = WorldObstacles::from_package(&with_tiles(&full, keys)).unwrap();
            for key in keys {
                assert_eq!(
                    format!("{:?}", obst.tile_index(*key).map(|i| i.solids().len())),
                    format!("{:?}", desktop.tile_index(*key).map(|i| i.solids().len())),
                    "{key:?}"
                );
            }
        };
        let first = [k(0, 0), k(1, 0)];
        detail_tiles(Some(&net), &with_tiles(&full, &first));
        same(&first);
        assert!(houses(&mut cache, 2) > 0);
        let later = [k(2, 0), k(3, 0)];
        detail_tiles(Some(&net), &with_tiles(&full, &later));
        same(&later);
        assert!(obst.tile_index(k(0, 0)).is_none(), "gone with its tile");
        assert_eq!(houses(&mut cache, 3), 0);
    }

    /// A cached index of a tile is built again when its streamed poles
    /// come or go (the server and the prediction keep tiles for 30 s).
    #[test]
    fn the_collision_cache_sees_poles_that_came_later() {
        use ocw_sim::collide::{ObstacleKind, WorldCache};
        let full = lit_package();
        let base = with_tiles(&full, &[]);
        let ride = world_ride(&base, None, &options(), "Ada").unwrap();
        let obst = net_obstacles(&ride);
        let mut cache = WorldCache::new(Some(obst.clone()));
        let poles = |cache: &mut WorldCache, tick| {
            let mut out = Vec::new();
            cache.solids_near([0.0, 0.0], [999.0, 999.0], tick, &mut out);
            out.iter()
                .filter(|s| s.kind == ObstacleKind::StreetLamp)
                .count()
        };
        assert_eq!(poles(&mut cache, 1), 0);
        let key = TileKey { x: 0, z: 0 };
        lamp_tiles(Some(&obst), &Arc::new(with_tiles(&full, &[key])), None);
        let n = poles(&mut cache, 2);
        assert!(n > 0 && n == obst.tile_lamp_feet(key).len(), "{n}");
        lamp_tiles(Some(&obst), &Arc::new(with_tiles(&full, &[])), None);
        assert_eq!(poles(&mut cache, 3), 0);
        // Back on the road: every pole dropped.
        lamp_tiles(Some(&obst), &Arc::new(full.clone()), None);
        assert!(poles(&mut cache, 4) > 0);
        drop_lamp_tiles(Some(&obst));
        assert_eq!(obst.lamp_count(), 0);
        assert_eq!(poles(&mut cache, 5), 0);
    }

    /// In the browser's local server a rider in wild mode bumps into a
    /// streamed tile's lamp pole (`dev.lamp`: put before the nearest pole
    /// beside the road, riding slowly at it): stopped at the pole, the
    /// server counts the bump, the prediction stops there too.
    #[test]
    fn a_browser_rider_bumps_into_a_streamed_lamp_pole() {
        use crate::session::{ServerLink, WebSession};
        let full = lit_package();
        let base = with_tiles(&full, &[]);
        let ride = world_ride(&base, None, &options(), "Ada").unwrap();
        let obst = net_obstacles(&ride);
        lamp_tiles(Some(&obst), &Arc::new(full.clone()), None);
        let mut s = WebSession::ride(ride.course, ride.client, 0, 0.0, 150.0);
        let dt = 1.0 / 60.0;
        let mut now = 0.0;
        let mut fixed = 0.0;
        let mut run = |s: &mut WebSession, seconds: f64| {
            for _ in 0..(seconds / dt).round() as u32 {
                now += dt;
                fixed += dt;
                while fixed >= ocw_core::SIM_DT {
                    fixed -= ocw_core::SIM_DT;
                    s.client.predict_step();
                }
                // The steering intent (wild mode), as the app's frame sends it.
                if let Some(msg) = s.client.steer_message(now) {
                    s.send(&msg);
                }
                s.frame(dt, now);
            }
        };
        run(&mut s, 3.0);
        s.send(&ClientCore::rules_message(Some(true), None));
        s.client.set_wild(true);
        run(&mut s, 1.0);
        s.send(&ClientCore::stage_lamp_message());
        run(&mut s, 6.0);
        let ServerLink::Local(server) = &s.server else {
            panic!("the local server");
        };
        let session = server.server().session();
        let id = s.client.rider_id().unwrap();
        let st = session.rider_state(id).unwrap();
        assert!(
            session.collision_stats().bumps >= 1,
            "{:?} {st:?}",
            session.collision_stats()
        );
        assert!(session.crash(id).is_none(), "a bump, no crash");
        assert!(st.speed < 0.5, "stopped at the pole: {st:?}");
        // The prediction stops where the server does.
        let me = s.client.state();
        assert!((me.distance - st.distance).abs() < 0.5, "{me:?} {st:?}");
    }

    /// The package published at `worlds/test/strip/2/` (unsigned), with
    /// a road traffic section (the browser leaves it out, 10G).
    pub(crate) fn server() -> MemoryFetch {
        let bytes = WorldPackage {
            traffic: Some(Arc::new(ocw_world::traffic::TrafficData::default())),
            ..package()
        }
        .to_bytes();
        let mut m = Manifest::new("test/strip", "Strip", 2, 0, "test", vec![]).unwrap();
        m.add_file("strip.ocwpkg", &bytes).unwrap();
        MemoryFetch::with([
            ("worlds/test/strip/latest".to_string(), b"2\n".to_vec()),
            (
                "worlds/test/strip/2/manifest.json".to_string(),
                SignedManifest::unsigned(&m).to_json().into_bytes(),
            ),
            ("worlds/test/strip/2/strip.ocwpkg".to_string(), bytes),
        ])
    }

    pub(crate) fn options() -> WorldOptions {
        WorldOptions {
            allow_unsigned: true,
            route: Some("vaduz-malbun".into()),
            residency: Residency {
                fetch_radius: 1,
                keep_radius: 2,
                budget_bytes: u64::MAX,
            },
            ..WorldOptions::new("test/strip")
        }
    }

    /// The driver of the native tests over `fetch` and `store`.
    pub(crate) fn driver(
        fetch: MemoryFetch,
        store: Arc<MemoryStore>,
        opts: &WorldOptions,
    ) -> NativeDriver {
        let t = std::sync::atomic::AtomicU64::new(0);
        NativeDriver(Mutex::new(
            ocw_worldstore::stream::driver::StreamDriver::new(
                fetch,
                Some(store),
                opts.stream_config(0).unwrap(),
                Box::new(move || (t.fetch_add(5, std::sync::atomic::Ordering::Relaxed) + 5) as f64),
            ),
        ))
    }

    /// The browser neither fetches nor decodes the road traffic's section
    /// (spec 14 Phase 18 Q9 (b): it shows no road traffic; 10G, the
    /// iPhone's memory); `?base=all` (bisecting) loads it.
    #[test]
    fn the_browser_skips_the_traffic_section() {
        let config = options().stream_config(0).unwrap();
        assert_eq!(config.skip_sections, vec![*ocw_world::traffic::TRAFFIC_TAG]);
        // The junctions built beforehand come with the base and are drawn
        // as built (the user, 2026-12-05; spec 4.7.4 S-1).
        use ocw_world::junction::section::{JUNCTIONS_TAG, MINI_ROUNDABOUTS_TAG, STRIP_EDGES_TAG};
        for tag in [JUNCTIONS_TAG, STRIP_EDGES_TAG, MINI_ROUNDABOUTS_TAG] {
            assert!(!config.skip_sections.contains(tag));
            assert!(!ocw_world::package::STREAM_SKIPPED_SECTIONS.contains(&tag));
        }
        assert!(config.log.is_some(), "the stages go to the page log");
        let all = WorldOptions {
            skip_sections: Vec::new(),
            ..options()
        };
        assert!(all.stream_config(0).unwrap().skip_sections.is_empty());
        // Over the in-memory server: the base comes without it.
        let d = driver(server(), Arc::new(MemoryStore::default()), &options());
        let shared = Mutex::new(StreamShared::default());
        let mut drv = d.0.lock().unwrap();
        for _ in 0..64 {
            if !bevy::tasks::block_on(drv.step(&shared)) {
                break;
            }
        }
        let s = shared.lock().unwrap();
        let base = s.base.as_ref().expect("the base");
        assert!(base.package.base().traffic.is_none());
        assert!(base.package.base().graph.is_some());
        // With `base=all` it is there.
        let d = driver(server(), Arc::new(MemoryStore::default()), &all);
        let shared = Mutex::new(StreamShared::default());
        let mut drv = d.0.lock().unwrap();
        for _ in 0..64 {
            if !bevy::tasks::block_on(drv.step(&shared)) {
                break;
            }
        }
        let s = shared.lock().unwrap();
        assert!(
            s.base
                .as_ref()
                .expect("the base")
                .package
                .base()
                .traffic
                .is_some()
        );
    }

    /// A phone's course tiles come from the graph alone (no network built
    /// while the base is decoded, 10G) and are those of the resolved route
    /// / the free ride's start on a network.
    #[test]
    fn course_tiles_without_a_network_match_the_network() {
        let pkg = package();
        let via_net = |opts: &WorldOptions, rings: i32| {
            let net = RoadNetwork::new(pkg.graph.clone().unwrap());
            let (points, r) = match wanted_route(&pkg, opts) {
                Some(route) => (route.resolve(&net).unwrap().points(&net, 200.0), rings),
                None => {
                    let (e, o, _) = net.random_start(1).unwrap();
                    let p = net.geometry(e).point_at(o);
                    (vec![[p[0], p[2]]], rings.max(FREE_RIDE_RINGS))
                }
            };
            let mut keep = BTreeSet::new();
            for p in points {
                let c = TileKey::containing(p, 1000.0);
                for dz in -r..=r {
                    for dx in -r..=r {
                        keep.insert(TileKey {
                            x: c.x + dx,
                            z: c.z + dz,
                        });
                    }
                }
            }
            keep
        };
        for rings in [0, 2, 3] {
            let route = options();
            assert_eq!(
                course_tiles(&pkg, &route, rings).unwrap(),
                via_net(&route, rings)
            );
            let free = WorldOptions {
                free_ride: true,
                ..options()
            };
            assert_eq!(
                course_tiles(&pkg, &free, rings).unwrap(),
                via_net(&free, rings)
            );
        }
        let moon = WorldOptions {
            route: Some("moon".into()),
            ..options()
        };
        assert!(course_tiles(&pkg, &moon, 2).is_none());
    }

    /// A picked start in the page's address (`at=LAT,LON`, `near=X,Z`): the
    /// ride starts on the road there, never somewhere else (2026-12-21:
    /// "when I select a starting point, it should be directly there").
    #[test]
    fn a_picked_start_is_where_the_ride_starts() {
        let pkg = package();
        let picked = |near, at| {
            world_ride(
                &pkg,
                None,
                &WorldOptions {
                    route: None,
                    free_ride: true,
                    near,
                    at,
                    ..options()
                },
                "Ada",
            )
        };
        let p = [2600.0, 540.0];
        for ride in [
            picked(Some(p), None),
            picked(None, Some(pkg.projection().unproject(p))),
        ] {
            let s = ride.unwrap().start;
            assert!((s[0] - p[0]).hypot(s[1] - p[1]) < 60.0, "{s:?}");
        }
        // No road there: said, not a random start.
        let far = pkg.projection().unproject([2600.0, 9000.0]);
        let e = picked(None, Some(far)).err().unwrap();
        assert!(e.contains("No road within 3 km"), "{e}");
    }

    /// An earth room's page (spec 4.7.5 *E4e – built*): a shared ride
    /// that names no route picks the first route of the land read; when
    /// that route runs beyond the roads read (a lean ride's blocks around
    /// the start) the ride starts anyway and follows the server's course –
    /// it failed with "route … does not fit the road graph" at Vaduz.
    #[test]
    fn a_shared_ride_without_a_route_rides_on_when_the_first_route_does_not_fit() {
        let mut pkg = package();
        pkg.routes[0].steps.push(RouteStep::Edge {
            id: EdgeId(99),
            from_m: 0.0,
            to_m: 100.0,
        });
        let shared = WorldOptions {
            route: None,
            shared: true,
            ..options()
        };
        let ride = world_ride(&pkg, None, &shared, "Ada").unwrap();
        assert!(matches!(ride.course, Course::FreeRide { .. }));
        // Alone, or with the route named, it is still an error.
        let alone = WorldOptions {
            route: None,
            ..options()
        };
        assert!(world_ride(&pkg, None, &alone, "Ada").is_err());
        let named = WorldOptions {
            shared: true,
            ..options()
        };
        assert!(world_ride(&pkg, None, &named, "Ada").is_err());
        // A route that fits is still ridden in a shared ride.
        let fits = world_ride(&package(), None, &shared, "Ada").unwrap();
        assert!(matches!(fits.course, Course::RouteRide { .. }));
    }

    #[test]
    fn route_names_and_rides() {
        assert_eq!(slug("Vaduz–Malbun"), "vaduz-malbun");
        assert_eq!(slug("  Rund um  Vaduz "), "rund-um-vaduz");
        let pkg = package();
        let ride = world_ride(&pkg, None, &options(), "Ada").unwrap();
        assert!(matches!(ride.course, Course::RouteRide { .. }));
        assert_eq!(ride.start, [100.0, 500.0]);
        assert!(ride.description.contains("4.8 km"), "{}", ride.description);
        // No such route: the error lists the package's routes.
        let e = world_ride(
            &pkg,
            None,
            &WorldOptions {
                route: Some("moon".into()),
                ..options()
            },
            "Ada",
        )
        .err()
        .unwrap();
        assert!(e.contains("Vaduz–Malbun"), "{e}");
        // A free ride starts somewhere on the graph.
        let free = world_ride(
            &pkg,
            None,
            &WorldOptions {
                free_ride: true,
                ..options()
            },
            "Ada",
        )
        .unwrap();
        assert!(matches!(free.course, Course::FreeRide { .. }));
        // No graph: an error.
        let mut no_graph = pkg;
        no_graph.graph = None;
        assert!(world_ride(&no_graph, None, &options(), "Ada").is_err());
    }

    /// The hosted ride of 2026-12-16 (spec 11.4.3: at the layer the rider
    /// saw it): a together-ride whose route is the host's uploaded GPX,
    /// which the world does not have. The page's `route=` names it; the
    /// load must not fail ("no route … in Black Forest (it has: none)"),
    /// and the ride follows the route the server sends in its Welcome –
    /// with the server's marker (`route-from-server=1`, never looked up),
    /// and from an older server without it (looked up, not found, not an
    /// error). A solo ride with an unknown name still says what is wrong.
    #[test]
    fn a_hosted_ride_rides_the_servers_uploaded_route() {
        let pkg = package();
        let gpx = "Karlsruhe - Buhlbach - Lahr - 137.8 km, elev. gain 1,454 m";
        // The room: the uploaded route matched onto the world (a room's
        // `route_text`), sent in every Welcome.
        let server_net = Arc::new(
            RoadNetwork::new(pkg.graph.clone().unwrap()).with_package_name(pkg.name.clone()),
        );
        let plan = ocw_world::RoutePlan::new(
            &server_net,
            gpx,
            vec![ocw_world::Segment::Edge {
                edge: 0,
                from_m: 1000.0,
                to_m: 3000.0,
            }],
            false,
        )
        .unwrap();
        for marker in [true, false] {
            let opts = WorldOptions {
                route: Some(gpx.into()),
                route_from_server: marker,
                shared: true,
                near: Some([1200.0, 500.0]),
                ..options()
            };
            let mut ride = world_ride(&pkg, None, &opts, "Ada")
                .unwrap_or_else(|e| panic!("marker {marker}: the load failed: {e}"));
            assert!(matches!(ride.course, Course::FreeRide { .. }));
            let mut server = ocw_server::GameServer::new(
                Course::RouteRide {
                    net: server_net.clone(),
                    plan: Arc::new(plan.clone()),
                },
                ocw_server::ServerConfig::default(),
            );
            server.set_send_route_text(true);
            let conn = server.connect();
            let replies = server.handle(conn, &ride.client.hello());
            for r in &replies {
                ride.client.on_server_message(r, 0.0);
            }
            let got = ride.client.route_plan().expect("the server's route");
            assert_eq!(got.name, gpx);
            assert!((got.length_m() - 2000.0).abs() < 1.0, "{}", got.length_m());
            assert_eq!(ride.client.course_name(), gpx);
        }
        // A solo ride: the unknown name is still an error.
        let solo = WorldOptions {
            route: Some(gpx.into()),
            ..options()
        };
        let e = world_ride(&pkg, None, &solo, "Ada").err().unwrap();
        assert!(e.contains("no route"), "{e}");
        // A shared ride on a package route keeps riding it.
        let shared = WorldOptions {
            shared: true,
            ..options()
        };
        let ride = world_ride(&pkg, None, &shared, "Ada").unwrap();
        assert!(matches!(ride.course, Course::RouteRide { .. }));
    }

    #[test]
    fn page_roots_and_policy() {
        let mut o = WorldOptions::new("x");
        assert!(o.trust_store().roots.is_empty());
        o.trust_dev = true;
        let dev = o.trust_store().roots.len();
        assert!(dev >= 1);
        o.trust_roots.push([3; 32]);
        assert_eq!(o.trust_store().roots.len(), dev + 1);
        assert_eq!(o.stream_config(0).unwrap().policy, UnsignedPolicy::Refuse);
        o.allow_unsigned = true;
        assert_eq!(o.stream_config(0).unwrap().policy, UnsignedPolicy::Warn);
        o.spec = "Not An Id".into();
        assert!(o.stream_config(0).is_err());
    }

    /// The preview build (B8a) on a public page: only the web preview's
    /// root; the page's trust options (`trust=dev`, `trust-root`,
    /// `allow-unsigned`) are ignored there, so packages signed by the
    /// development roots or any other root, and unsigned ones, are refused.
    /// On localhost the dev options still add their roots.
    #[test]
    fn the_preview_trusts_only_its_root_on_public_pages() {
        use ocw_world::manifest::{RootKeyPair, SigningKeyPair, VerifyError};
        use ocw_worldstore::stream::accept_manifest;
        use ocw_worldstore::trust::{dev_roots, preview_roots};

        let other = RootKeyPair::from_seed("someone else", [9; 32]);
        let q = format!(
            "world=liechtenstein&trust=dev&allow-unsigned=1&trust-root={}",
            other.public().public_key
        );
        let (c, w) = crate::parse_query(&q, false);
        assert_eq!(w.len(), 3, "{w:?}");
        let mut o = c.world.unwrap();
        o.preview = true;
        // The built-in store: exactly the preview root.
        let built_in = o.trust_store();
        assert_eq!(built_in.roots, preview_roots());
        assert!(built_in.roots.iter().all(|r| !r.dev_only));
        for d in dev_roots() {
            assert!(built_in.roots.iter().all(|r| r.key_id != d.key_id));
        }
        let config = o.stream_config(1000).unwrap();
        assert_eq!(config.policy, UnsignedPolicy::Refuse);
        assert_eq!(config.trust.roots, preview_roots());

        // With a stand-in for the preview root (its secret key is not
        // here): its packages are accepted, every other root's refused.
        let preview = RootKeyPair::from_seed("preview stand-in", [5; 32]);
        let signed_by = |root: &RootKeyPair, seed: u8| {
            let cert = root.certify(
                "signer",
                SigningKeyPair::public_key_of([seed; 32]),
                0,
                1 << 40,
            );
            let key = SigningKeyPair::new([seed; 32], cert).unwrap();
            let mut m =
                Manifest::new("liechtenstein", "Liechtenstein", 3, 500, "t", vec![]).unwrap();
            m.add_file("liechtenstein.ocwpkg", b"bytes").unwrap();
            SignedManifest::signed(&m, &key).to_json()
        };
        let trust = o.trust_store_with(vec![preview.public()]);
        let ok = accept_manifest(&signed_by(&preview, 6), &trust, config.policy, 1000).unwrap();
        assert!(ok.1.is_trusted());
        assert!(matches!(
            accept_manifest(&signed_by(&other, 7), &trust, config.policy, 1000),
            Err(VerifyError::UnknownRoot(_))
        ));
        let unsigned = SignedManifest::unsigned(&ok.0.manifest).to_json();
        assert!(matches!(
            accept_manifest(&unsigned, &trust, config.policy, 1000),
            Err(VerifyError::Unsigned)
        ));

        // A dev page (localhost) of the preview build: the dev options
        // add their roots and the policy, as in the dev build.
        let (c, w) = crate::parse_query(&q, true);
        assert!(w.is_empty(), "{w:?}");
        let mut o = c.world.unwrap();
        o.preview = true;
        let trust = o.trust_store_with(vec![preview.public()]);
        assert_eq!(trust.roots.len(), 1 + dev_roots().len() + 1);
        assert!(
            accept_manifest(&signed_by(&other, 7), &trust, UnsignedPolicy::Refuse, 1000)
                .unwrap()
                .1
                .is_trusted()
        );
        assert_eq!(o.stream_config(0).unwrap().policy, UnsignedPolicy::Warn);
        // Without the feature (the dev build) the preview root is not trusted.
        o.preview = false;
        assert!(
            o.trust_store()
                .roots
                .iter()
                .all(|r| !preview_roots().contains(r))
        );
    }
}
