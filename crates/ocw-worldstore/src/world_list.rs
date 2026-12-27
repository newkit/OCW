//! The streamed worlds a server offers (spec 3.2.1 *World menu*, 4.7.4):
//! what World → Change world lists in both apps, read from the server's
//! files site without downloading any world.
//!
//! **Where:** beside the world catalogue of the server the app uses
//! ([`list_url_for`]: the public server's is the files site's
//! `worlds/catalogue.json`, another server's `<origin>/worlds/
//! catalogue.json`):
//!
//! - `earth/root.json`: the signed earth root (spec 4.7.5 E4), its
//!   super-squares and the square manifests with roads – the blocks built;
//! - every published grid version's signed `root.json` (one world per
//!   zone, with its graph blocks and routes), found through
//!   `grid/versions.json`, the catalogue's `grid.versions` and
//!   `grid/latest`;
//! - the catalogue's package worlds (each streamed from its manifest).
//!
//! **What wins** ([`arrange`], per place, not per zone): the earth, then
//! the newest signed grid version that covers it, then a package – which
//! only fills land no streamed grid covers.
//!
//! **Trust:** `versions.json`, `latest` and the catalogue only say where
//! roots are. A root is listed when its signature checks out
//! ([`ListTrust`], the check a ride opens it with); one that is missing or
//! refused is left out with a note ([`WorldList::notes`]) and hides no
//! other. All paths are relative to the site.
//!
//! **Cheap to ask again** ([`ListCache`]): the four files that change are
//! asked for with their ETag; a version's root whose hash `versions.json`
//! names, a super-square and a square manifest are never fetched twice.
//! The cache is what both apps keep for offline use ([`ListCache::list`]).
//!
//! Sans I/O ([`ListFetch`]: the URL to GET next, the answer fed back), so
//! the desktop runs it on a thread over HTTPS, the browser with `fetch()`
//! and the tests over a map of files. Pure and wasm-safe.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use ocw_world::aero::distance_km;
use ocw_world::geo::{UtmFrame, UtmZone};
use ocw_world::grid::earth::{
    EARTH_DIR, EARTH_ROOT_FILE, OpenedEarth, SuperRef, VERSIONS_DIR, object_path, open_earth,
};
use ocw_world::grid::root::{LATEST_FILE, ManifestRef, ROOT_FILE, RootManifest, Square, open_root};
use ocw_world::manifest::{Sha256Hash, TrustStore, UnsignedPolicy, sha256};
use serde::{Deserialize, Serialize};

use crate::catalogue::{CATALOGUE_FILE, Catalogue, GRID_DIR, resolve};
use crate::stream::grid::ZONE_SEP;

/// The list of the published grid versions, beside `grid/latest`
/// (unsigned: it only says where the signed roots are).
pub const VERSIONS_FILE: &str = "versions.json";
/// At most this many grid versions are read (the newest listed first).
pub const MAX_VERSIONS: usize = 64;
/// At most this many GETs for one list (the earth's square manifests are
/// the many; each is read once and kept).
const MAX_GETS: usize = 2000;

/// The largest file read for the list (a catalogue is 1 MB at most, a
/// root about 50 kB).
pub const MAX_LIST_FILE_BYTES: usize = 4 << 20;

/// What a listed world is.
#[derive(Debug, Clone, PartialEq)]
pub enum ListedKind {
    /// A zone of the earth root (spec 4.7.5 E4), ridden from a place by
    /// latitude and longitude ([`ListedWorld::spec_at`]).
    Earth { version: String, zone: String },
    /// A zone of the global grid (`version`, `zone` "32N").
    Grid { version: String, zone: String },
    /// A world package, streamed from its manifest (`id`, `version`).
    Package { id: String, version: u64 },
}

/// A streamed world the server offers: a region to ride.
#[derive(Debug, Clone, PartialEq)]
pub struct ListedWorld {
    /// Its name for people ("Black Forest (north, Karlsruhe)", "Andorra").
    pub title: String,
    pub kind: ListedKind,
    /// What `--world`, `ride.switch --world` and the browser's `?world=`
    /// take: a grid zone's pinned `…/grid/<version>/root.json#ZONE`, a
    /// package's manifest URL.
    pub spec: String,
    /// Bytes of its files (what streaming all of it would fetch; a grid
    /// zone: its block manifests' files).
    pub bytes: u64,
    /// The area it covers (km²): a grid zone's graph blocks, a package's
    /// bounds.
    pub area_km2: Option<f64>,
    /// Its routes (empty when none are listed).
    pub routes: Vec<ListedRoute>,
    /// Where it is built (the globe of World → Change world draws it and
    /// picks start points in it); `None` when the list does not say.
    pub area: Option<ListedArea>,
    /// Its name index (spec 4.7.5 E4): the files of place and road names
    /// per 64 km square and level its root lists; empty for a package or
    /// a root without them.
    pub names: Vec<ListedNames>,
}

/// A route of a listed world (spec 3.2.8 stage 6): what the signed map says
/// of it; a package's catalogue only names its routes.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ListedRoute {
    pub name: String,
    pub length_km: Option<f64>,
    pub climb_m: Option<f64>,
    /// Where it starts and ends: (latitude, longitude).
    pub start: Option<(f64, f64)>,
    pub end: Option<(f64, f64)>,
    /// The graph block that holds it ("32N/544/5216/16").
    pub start_block: String,
}

impl From<&ocw_world::grid::routes::ZoneRoute> for ListedRoute {
    fn from(r: &ocw_world::grid::routes::ZoneRoute) -> Self {
        Self {
            name: r.name.clone(),
            length_km: Some(r.length_km),
            climb_m: Some(r.climb_m),
            start: Some(r.start),
            end: Some(r.end),
            start_block: r.start_block.clone(),
        }
    }
}

/// A route found by its start ([`routes_near`]).
#[derive(Debug, Clone, PartialEq)]
pub struct RouteNear {
    pub route: ListedRoute,
    /// The world to open for it, as `ride.switch --world` takes it.
    pub spec: String,
    pub km: f64,
}

/// The routes of `worlds` that start within `reach_km` of (lat, lon),
/// nearest first; one that two worlds list, once.
pub fn routes_near(worlds: &[ListedWorld], lat: f64, lon: f64, reach_km: f64) -> Vec<RouteNear> {
    let mut out: Vec<RouteNear> = Vec::new();
    for w in worlds {
        for r in &w.routes {
            let Some(start) = r.start else { continue };
            let km = distance_km((lat, lon), start);
            let twice = out.iter().any(|o| {
                o.route.name == r.name && o.route.start.is_some_and(|s| distance_km(s, start) < 0.2)
            });
            if km <= reach_km && !twice {
                out.push(RouteNear {
                    spec: w.spec_at(start.0, start.1, None).0,
                    route: r.clone(),
                    km,
                });
            }
        }
    }
    out.sort_by(|a, b| {
        a.km.total_cmp(&b.km)
            .then_with(|| a.route.name.cmp(&b.route.name))
    });
    out
}

/// A name file of a grid zone (spec 4.7.5 E4): where to fetch it and
/// what it must be.
#[derive(Debug, Clone, PartialEq)]
pub struct ListedNames {
    pub square: ocw_world::grid::root::Square,
    pub level: ocw_world::grid::names::NameLevel,
    /// Absolute URL (beside the root).
    pub url: String,
    pub size: u64,
    pub sha256: ocw_world::manifest::Sha256Hash,
}

/// Where a listed world is built on the Earth.
#[derive(Debug, Clone, PartialEq)]
pub enum ListedArea {
    /// A grid zone: its frame (the metres of `--start X,Z` and the
    /// browser's `near=`) and its graph blocks as squares of the zone
    /// (`[e_km, n_km, size_km]`, from names like `32N/400/5360/16`).
    Blocks {
        frame: UtmFrame,
        blocks: Vec<[i32; 3]>,
    },
    /// A package: its region box (south, west, north, east); its metres
    /// are not known before it is opened.
    Bounds([f64; 4]),
}

impl ListedArea {
    /// Whether (lat, lon) lies in it, and where in the world's metres
    /// (local x, z; `None` for a package box).
    pub fn locate(&self, lat: f64, lon: f64) -> Option<Option<[f64; 2]>> {
        if !(lat.is_finite() && lon.is_finite()) {
            return None;
        }
        match self {
            ListedArea::Blocks { frame, blocks } => {
                // Far from the zone's meridian the projection means
                // nothing: never "inside" there.
                if (lon - frame.zone.central_meridian()).abs() > 9.0 {
                    return None;
                }
                let (e, n) = frame.zone.forward(lat, lon);
                let (e_km, n_km) = (e / 1000.0, n / 1000.0);
                blocks
                    .iter()
                    .any(|&[e0, n0, size]| {
                        let (e0, n0, s) = (f64::from(e0), f64::from(n0), f64::from(size));
                        e_km >= e0 && e_km < e0 + s && n_km >= n0 && n_km < n0 + s
                    })
                    .then(|| Some(frame.project(lat, lon)))
            }
            ListedArea::Bounds([s, w, n, e]) => {
                (lat >= *s && lat <= *n && lon >= *w && lon <= *e).then_some(None)
            }
        }
    }

    /// The outlines of what is built, as (lat, lon) rings: each block's
    /// square (corners and edge midpoints), or the box.
    pub fn rings(&self) -> Vec<Vec<[f64; 2]>> {
        match self {
            ListedArea::Blocks { frame, blocks } => blocks
                .iter()
                .map(|&[e0, n0, size]| {
                    let (e0, n0, s) = (
                        f64::from(e0) * 1000.0,
                        f64::from(n0) * 1000.0,
                        f64::from(size) * 1000.0,
                    );
                    let corners = [(e0, n0), (e0 + s, n0), (e0 + s, n0 + s), (e0, n0 + s)];
                    let mut ring = Vec::with_capacity(8);
                    for i in 0..4 {
                        let (a, b) = (corners[i], corners[(i + 1) % 4]);
                        for t in [0.0, 0.5] {
                            let (la, lo) = frame
                                .zone
                                .inverse(a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t);
                            ring.push([la, lo]);
                        }
                    }
                    ring
                })
                .collect(),
            ListedArea::Bounds([s, w, n, e]) => {
                vec![vec![[*s, *w], [*s, *e], [*n, *e], [*n, *w]]]
            }
        }
    }

    /// (lat, lon) of the area's middle (the camera's target when its row
    /// is chosen).
    pub fn centre(&self) -> Option<(f64, f64)> {
        let rings = self.rings();
        let n = rings.iter().map(Vec::len).sum::<usize>();
        if n == 0 {
            return None;
        }
        let (mut la, mut lo) = (0.0, 0.0);
        for p in rings.iter().flatten() {
            la += p[0];
            lo += p[1];
        }
        Some((la / n as f64, lo / n as f64))
    }
}

/// A block's square from its name (`32N/400/5360/16` → `[400, 5360, 16]`).
pub fn block_square(name: &str) -> Option<[i32; 3]> {
    let mut it = name.rsplit('/');
    let size: i32 = it.next()?.parse().ok()?;
    let n: i32 = it.next()?.parse().ok()?;
    let e: i32 = it.next()?.parse().ok()?;
    (size > 0).then_some([e, n, size])
}

/// Where a ride starts in a world.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum StartAt {
    /// The world's metres X, Z.
    Local([f64; 2]),
    /// Latitude and longitude (degrees): a world whose metres are not
    /// known before it is open (a package).
    LatLon(f64, f64),
}

/// A picked start is on a road at most this far away (m); farther, there
/// is no road to start on and the apps say so.
pub const START_REACH_M: f64 = 3000.0;

/// What the apps say when a picked start has no road near.
pub const NO_ROAD_NEAR: &str = "No road within 3 km of the start point";

/// The listed world a point lies in (the first of `worlds` whose area
/// holds it: [`arrange`] puts what wins first) and where in its metres.
pub fn locate(worlds: &[ListedWorld], lat: f64, lon: f64) -> Option<(usize, Option<[f64; 2]>)> {
    worlds
        .iter()
        .enumerate()
        .find_map(|(i, w)| Some((i, w.area.as_ref()?.locate(lat, lon)?)))
}

impl ListedWorld {
    /// "11000 km2, 2.0 GB" (what the menu row shows beside the
    /// title; the cached / riding state is added by the menu).
    pub fn summary(&self) -> String {
        let mut parts = Vec::new();
        if let Some(a) = self.area_km2.filter(|a| *a > 0.0) {
            parts.push(format!("{} km2", round_area(a)));
        }
        if self.bytes > 0 {
            parts.push(size_label(self.bytes));
        }
        parts.join(", ")
    }

    /// What to open for a ride from (lat, lon), found at `xz` of its
    /// metres ([`locate`]), and where it starts there: an earth names its
    /// start itself (`#LAT,LON`), a grid zone takes its metres, a package
    /// the place.
    pub fn spec_at(&self, lat: f64, lon: f64, xz: Option<[f64; 2]>) -> (String, Option<StartAt>) {
        match (&self.kind, xz) {
            (ListedKind::Earth { .. }, _) => (
                format!(
                    "{}{}",
                    self.spec,
                    crate::stream::grid::start_suffix(lat, lon)
                ),
                None,
            ),
            (_, Some(p)) => (self.spec.clone(), Some(StartAt::Local(p))),
            (_, None) => (self.spec.clone(), Some(StartAt::LatLon(lat, lon))),
        }
    }

    /// The id the app's world cache and its known grids use: the package
    /// id, or `grid/<version>#ZONE`.
    pub fn key(&self) -> String {
        match &self.kind {
            ListedKind::Earth { version, zone } => format!("{EARTH_DIR}/{version}{ZONE_SEP}{zone}"),
            ListedKind::Grid { version, zone } => format!("{GRID_DIR}/{version}{ZONE_SEP}{zone}"),
            ListedKind::Package { id, version } => format!("{id}@{version}"),
        }
    }
}

/// "11000" (two significant figures above 1000, else whole km²; no
/// thousands separator, so the menu never breaks the number).
fn round_area(a: f64) -> String {
    let v = if a >= 1000.0 {
        let mag = 10f64.powi(a.log10().floor() as i32 - 1);
        (a / mag).round() * mag
    } else {
        a.round()
    };
    format!("{v:.0}")
}

/// "540 MB", "2.0 GB".
pub fn size_label(bytes: u64) -> String {
    let mb = bytes as f64 / 1e6;
    if mb >= 1000.0 {
        format!("{:.1} GB", mb / 1000.0)
    } else if mb >= 10.0 {
        format!("{mb:.0} MB")
    } else {
        format!("{mb:.1} MB")
    }
}

/// The list read from a site.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct WorldList {
    /// The catalogue's URL (where the list was asked for).
    pub url: String,
    /// What the server has, what wins first ([`arrange`]).
    pub worlds: Vec<ListedWorld>,
    /// What was left out and why (a missing or refused root), for the log
    /// and `world.list`.
    pub notes: Vec<String>,
}

/// The answer to one GET.
#[derive(Debug, Clone, PartialEq)]
pub enum Answer {
    /// 200 and the body.
    Body(Vec<u8>),
    /// 200, the body and its ETag (asked with next time).
    Tagged(Vec<u8>, String),
    /// 304: what the cache holds is still right.
    NotModified,
    /// The site answered that it has no such file (404, 410, 403).
    Missing,
    /// No answer (offline, refused, timed out, 5xx, blocked by the
    /// browser): what happened.
    Failed(String),
}

impl Answer {
    /// An HTTP status and body as an answer.
    pub fn of_status(url: &str, status: u16, body: Vec<u8>) -> Self {
        match status {
            200 => Answer::Body(body),
            304 => Answer::NotModified,
            403 | 404 | 410 => Answer::Missing,
            s => Answer::Failed(format!("{url}: HTTP {s}")),
        }
    }

    /// With the answer's ETag, if it has one.
    pub fn with_etag(self, etag: Option<String>) -> Self {
        match (self, etag) {
            (Answer::Body(b), Some(t)) if !t.is_empty() => Answer::Tagged(b, t),
            (a, _) => a,
        }
    }
}

/// The catalogue URL of the server whose join info is `join_info`
/// (`None`: no server – the public one's): the public server's worlds are
/// on the files site ([`crate::catalogue`]'s default), every other
/// server's beside its join info (`https://host:port/worlds/
/// catalogue.json`).
pub fn list_url_for(join_info: Option<&str>, public_join_info: &str, files_site: &str) -> String {
    let join_info = join_info.map(crate::catalogue::drop_legacy_port);
    let join_info = join_info.as_deref();
    match join_info {
        None => files_site.to_owned(),
        Some(j) if j == public_join_info => files_site.to_owned(),
        Some(j) => match origin_of(j) {
            Some(o) => format!("{o}/worlds/{CATALOGUE_FILE}"),
            None => files_site.to_owned(),
        },
    }
}

/// `https://host:port` of a URL.
fn origin_of(url: &str) -> Option<&str> {
    let (scheme, rest) = url.split_once("://")?;
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    if end == 0 {
        return None;
    }
    Some(&url[..scheme.len() + 3 + end])
}

/// How a list's roots are checked: as the ride that opens them does.
#[derive(Debug, Clone)]
pub struct ListTrust {
    pub trust: TrustStore,
    pub now_unix_s: i64,
    pub policy: UnsignedPolicy,
}

impl Default for ListTrust {
    /// No trusted root, unsigned roots listed (tests, local sites); a bad
    /// signature is refused all the same.
    fn default() -> Self {
        Self {
            trust: TrustStore::default(),
            now_unix_s: i64::MAX / 2,
            policy: UnsignedPolicy::Warn,
        }
    }
}

/// A file of the list as last fetched.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct KeptFile {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    etag: Option<String>,
    body: String,
}

/// What a square manifest of the earth says to the list: its blocks and
/// name files (the manifest itself is not kept: it lists every tile).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
struct KeptSquare {
    blocks: Vec<[i32; 3]>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    names: Vec<(u8, u64, Sha256Hash)>,
}

/// The files of the last list, kept so that asking again is cheap and the
/// last list is there offline (the desktop keeps it in the world cache,
/// the browser in its storage: [`Self::to_json`], about 200 kB).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct ListCache {
    /// The catalogue URL it belongs to (another server's is not used).
    url: String,
    /// When the server last answered.
    #[serde(default)]
    pub fetched_unix_s: i64,
    #[serde(default)]
    files: BTreeMap<String, KeptFile>,
    /// The earth's square manifests by their SHA-256.
    #[serde(default)]
    squares: BTreeMap<String, KeptSquare>,
}

impl ListCache {
    /// A kept cache (an unreadable one is an empty one).
    pub fn from_json(text: &str) -> Self {
        serde_json::from_str(text).unwrap_or_default()
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string(self).expect("serialisable")
    }

    /// The last list of `catalogue_url` from what is kept, its signatures
    /// checked again; `None` when nothing is.
    pub fn list(&self, catalogue_url: &str, trust: &ListTrust) -> Option<WorldList> {
        if self.url != catalogue_url || self.files.is_empty() {
            return None;
        }
        ListFetch::with(catalogue_url, trust.clone(), self.clone())
            .run(|u| {
                if self.files.contains_key(u) {
                    Answer::NotModified
                } else {
                    Answer::Missing
                }
            })
            .ok()
    }
}

/// One file of the list to GET.
#[derive(Debug, Clone, PartialEq)]
enum Ask {
    Catalogue,
    Versions,
    Latest,
    Earth,
    /// A grid version's root, with its hash when `versions.json` names it.
    Root(Option<Sha256Hash>),
    Super(SuperRef),
    Square(ManifestRef),
}

/// An entry of `versions.json`.
#[derive(Deserialize)]
struct VersionEntry {
    path: String,
    #[serde(default)]
    root_sha256: Option<Sha256Hash>,
    #[serde(default)]
    created_unix_s: i64,
}

#[derive(Deserialize)]
struct VersionsDoc {
    #[serde(default)]
    versions: Vec<serde_json::Value>,
}

/// A grid version to read.
struct RootAsk {
    created_unix_s: i64,
    url: String,
    sha256: Option<Sha256Hash>,
}

/// The list's fetch, one GET at a time (see the module docs).
#[derive(Debug, Clone)]
pub struct ListFetch {
    url: String,
    trust: ListTrust,
    /// What was kept before, and what this fetch keeps.
    before: ListCache,
    after: ListCache,
    queue: VecDeque<(Ask, String)>,
    /// The files that change are read; the roots are asked for.
    roots_asked: bool,
    roots: BTreeMap<String, (i64, Option<Sha256Hash>)>,
    packages: Vec<ListedWorld>,
    /// Each grid version's worlds with its signed time and name.
    grids: Vec<(i64, String, Vec<ListedWorld>)>,
    earth: Option<OpenedEarth>,
    earth_squares: Vec<(Square, String)>,
    /// The site answered.
    reached: bool,
    first_error: Option<String>,
    notes: Vec<String>,
    result: Option<Result<WorldList, String>>,
}

impl ListFetch {
    /// A fetch of the list at `catalogue_url`: nothing kept, unsigned
    /// roots listed ([`ListTrust::default`]).
    pub fn new(catalogue_url: &str) -> Self {
        Self::with(catalogue_url, ListTrust::default(), ListCache::default())
    }

    /// A fetch of the list at `catalogue_url` that checks its roots
    /// against `trust` and asks only for what changed since `cache`.
    pub fn with(catalogue_url: &str, trust: ListTrust, cache: ListCache) -> Self {
        let grid = |f: &str| resolve(catalogue_url, &format!("{GRID_DIR}/{f}"));
        let before = if cache.url == catalogue_url {
            cache
        } else {
            ListCache::default()
        };
        Self {
            url: catalogue_url.to_owned(),
            trust,
            after: ListCache {
                url: catalogue_url.to_owned(),
                fetched_unix_s: before.fetched_unix_s,
                ..Default::default()
            },
            before,
            queue: VecDeque::from([
                (Ask::Catalogue, catalogue_url.to_owned()),
                (Ask::Versions, grid(VERSIONS_FILE)),
                (Ask::Latest, grid(LATEST_FILE)),
                (
                    Ask::Earth,
                    resolve(catalogue_url, &format!("{EARTH_DIR}/{EARTH_ROOT_FILE}")),
                ),
            ]),
            roots_asked: false,
            roots: BTreeMap::new(),
            packages: Vec::new(),
            grids: Vec::new(),
            earth: None,
            earth_squares: Vec::new(),
            reached: false,
            first_error: None,
            notes: Vec::new(),
            result: None,
        }
    }

    /// The URL to GET now; `None` when done.
    pub fn next_url(&self) -> Option<String> {
        self.queue.front().map(|(_, u)| u.clone())
    }

    /// The ETag to ask [`Self::next_url`] with (`If-None-Match`).
    pub fn etag(&self) -> Option<String> {
        let (_, u) = self.queue.front()?;
        self.before.files.get(u)?.etag.clone()
    }

    /// The list (or why there is none) once done.
    pub fn result(&self) -> Option<&Result<WorldList, String>> {
        self.result.as_ref()
    }

    /// What to keep after a fetch that worked (`now_unix_s`: when).
    pub fn cache(&self, now_unix_s: i64) -> Option<ListCache> {
        matches!(self.result, Some(Ok(_))).then(|| ListCache {
            fetched_unix_s: now_unix_s,
            ..self.after.clone()
        })
    }

    fn note(&mut self, e: String) {
        if self.first_error.is_none() {
            self.first_error = Some(e.clone());
        }
        self.notes.push(e);
    }

    /// Feeds the answer to [`Self::next_url`]'s GET.
    pub fn feed(&mut self, answer: Answer) {
        let Some((ask, url)) = self.queue.pop_front() else {
            return;
        };
        let index = matches!(
            ask,
            Ask::Catalogue | Ask::Versions | Ask::Latest | Ask::Earth
        );
        let kept = self.before.files.get(&url).cloned();
        let file = match answer {
            Answer::Body(b) => Some((b, None)),
            Answer::Tagged(b, t) => Some((b, Some(t))),
            Answer::NotModified => kept.map(|k| (k.body.into_bytes(), k.etag)),
            Answer::Missing => {
                // A site with neither a catalogue nor a grid still
                // answered; a missing catalogue alone says nothing.
                self.reached |= matches!(ask, Ask::Versions | Ask::Latest);
                if !index {
                    self.note(format!("{url}: missing"));
                }
                self.advance();
                return;
            }
            // Not now: what was kept of it serves.
            Answer::Failed(e) => {
                self.note(e);
                let f = kept.map(|k| (k.body.into_bytes(), k.etag));
                if let Some((b, etag)) = f {
                    self.take(ask, url, b, etag);
                }
                self.advance();
                return;
            }
        };
        self.reached = true;
        match file {
            Some((b, etag)) => self.take(ask, url, b, etag),
            None => self.note(format!("{url}: not modified, but not kept here")),
        }
        self.advance();
    }

    /// A file's bytes: kept, and read for the list.
    fn take(&mut self, ask: Ask, url: String, bytes: Vec<u8>, etag: Option<String>) {
        if bytes.len() > MAX_LIST_FILE_BYTES {
            return self.note(format!("{url}: too large"));
        }
        let read = match &ask {
            Ask::Catalogue => self.read_catalogue(&bytes),
            Ask::Versions => self.read_versions(&url, &bytes),
            Ask::Latest => self.read_latest(&bytes),
            Ask::Earth => self.read_earth(&url, &bytes),
            Ask::Root(_) => self.read_root(&url, &bytes),
            Ask::Super(r) => self.read_super(r, &bytes),
            Ask::Square(r) => self.read_square(r, &bytes),
        };
        match read {
            // The square manifests are kept as their blocks only.
            Ok(()) if matches!(ask, Ask::Square(_)) => {}
            Ok(()) => {
                if let Ok(body) = String::from_utf8(bytes) {
                    self.after.files.insert(url, KeptFile { etag, body });
                }
            }
            Err(e) => self.note(e),
        }
    }

    fn read_catalogue(&mut self, bytes: &[u8]) -> Result<(), String> {
        let c = read_catalogue(bytes)?;
        self.packages = worlds_of_catalogue(&self.url, &c);
        for v in c.grid.iter().flat_map(|g| &g.versions) {
            self.add_root(RootAsk {
                created_unix_s: v.created_unix_s,
                url: resolve(&self.url, &v.root.path),
                sha256: None,
            });
        }
        Ok(())
    }

    fn read_versions(&mut self, url: &str, bytes: &[u8]) -> Result<(), String> {
        let doc: VersionsDoc = serde_json::from_slice(bytes).map_err(|e| format!("{url}: {e}"))?;
        for v in doc.versions {
            match serde_json::from_value::<VersionEntry>(v) {
                Ok(v) if relative(&v.path) => self.add_root(RootAsk {
                    created_unix_s: v.created_unix_s,
                    url: resolve(url, &v.path),
                    sha256: v.root_sha256,
                }),
                Ok(v) => self.note(format!("{url}: {:?} is not a relative path", v.path)),
                Err(e) => self.note(format!("{url}: a version: {e}")),
            }
        }
        Ok(())
    }

    fn read_latest(&mut self, bytes: &[u8]) -> Result<(), String> {
        let text = std::str::from_utf8(bytes).map_err(|_| "grid/latest: not UTF-8")?;
        let v = ocw_world::grid::root::read_latest(text)?;
        self.add_root(RootAsk {
            // The newest, whatever `versions.json` still says.
            created_unix_s: i64::MAX,
            url: resolve(&self.url, &format!("{GRID_DIR}/{v}/{ROOT_FILE}")),
            sha256: None,
        });
        Ok(())
    }

    fn add_root(&mut self, r: RootAsk) {
        let e = self.roots.entry(r.url).or_insert((r.created_unix_s, None));
        e.0 = e.0.max(r.created_unix_s);
        if r.sha256.is_some() {
            e.1 = r.sha256;
        }
    }

    fn read_root(&mut self, url: &str, bytes: &[u8]) -> Result<(), String> {
        let t = &self.trust;
        let o = open_root(bytes, &t.trust, t.now_unix_s, t.policy)
            .map_err(|e| format!("{url}: {e}"))?;
        self.grids.push((
            o.root.created_unix_s,
            o.root.version.clone(),
            worlds_of(url, &o.root),
        ));
        Ok(())
    }

    fn read_earth(&mut self, url: &str, bytes: &[u8]) -> Result<(), String> {
        let t = &self.trust;
        let o = open_earth(bytes, &t.trust, t.now_unix_s, t.policy)
            .map_err(|e| format!("{url}: {e}"))?;
        for r in &o.root.supers {
            self.queue
                .push_back((Ask::Super(r.clone()), resolve(url, &r.path)));
        }
        self.earth = Some(o);
        Ok(())
    }

    fn earth_url(&self, path: &str) -> String {
        resolve(&self.url, &format!("{EARTH_DIR}/{path}"))
    }

    fn read_super(&mut self, r: &SuperRef, bytes: &[u8]) -> Result<(), String> {
        let earth = self.earth.as_ref().ok_or("no earth root")?;
        let s = earth.super_square(r, bytes)?;
        for m in s.squares {
            // Far view only: nothing to ride there.
            if m.blocks == 0 && m.tiles == 0 {
                continue;
            }
            let url = self.earth_url(&m.path);
            self.queue.push_back((Ask::Square(m), url));
        }
        Ok(())
    }

    fn read_square(&mut self, r: &ManifestRef, bytes: &[u8]) -> Result<(), String> {
        let earth = self.earth.as_ref().ok_or("no earth root")?;
        let m = earth.manifest(r, bytes)?;
        let kept = KeptSquare {
            blocks: m
                .blocks
                .iter()
                .filter_map(|b| block_square(&b.name))
                .collect(),
            names: m
                .names
                .iter()
                .map(|n| (n.level, n.size, n.sha256))
                .collect(),
        };
        self.keep_square(r, kept);
        Ok(())
    }

    fn keep_square(&mut self, r: &ManifestRef, kept: KeptSquare) {
        let sha = r.sha256.to_string();
        if let Some(sq) = Square::parse(&r.square) {
            self.earth_squares.push((sq, sha.clone()));
        }
        self.after.squares.insert(sha, kept);
    }

    /// Past what needs no GET (kept by its hash); the roots once the files
    /// that name them are read; the end.
    fn advance(&mut self) {
        loop {
            let Some((ask, url)) = self.queue.front() else {
                if self.roots_asked {
                    return self.finish();
                }
                self.roots_asked = true;
                let mut roots: Vec<_> = std::mem::take(&mut self.roots).into_iter().collect();
                roots.sort_by(|a, b| b.1.0.cmp(&a.1.0).then_with(|| b.0.cmp(&a.0)));
                roots.truncate(MAX_VERSIONS);
                self.queue.extend(
                    roots
                        .into_iter()
                        .map(|(url, (_, sha))| (Ask::Root(sha), url)),
                );
                continue;
            };
            let file = self.before.files.get(url);
            let by_hash =
                |want: &Sha256Hash| file.filter(|f| sha256(f.body.as_bytes()) == *want).cloned();
            match ask {
                Ask::Square(r) => {
                    let Some(k) = self.before.squares.get(&r.sha256.to_string()).cloned() else {
                        return;
                    };
                    let r = r.clone();
                    self.queue.pop_front();
                    self.keep_square(&r, k);
                }
                Ask::Root(Some(want)) if by_hash(want).is_some() => {
                    let f = by_hash(want).expect("just seen");
                    let (ask, url) = self.queue.pop_front().expect("the front");
                    self.take(ask, url, f.body.into_bytes(), f.etag);
                }
                Ask::Super(r) if by_hash(&r.sha256).is_some() => {
                    let f = by_hash(&r.sha256).expect("just seen");
                    let (ask, url) = self.queue.pop_front().expect("the front");
                    self.take(ask, url, f.body.into_bytes(), f.etag);
                }
                _ => return,
            }
        }
    }

    fn finish(&mut self) {
        self.result = Some(if self.reached {
            let mut grids = std::mem::take(&mut self.grids);
            grids.sort_by(|a, b| (b.0, &b.1).cmp(&(a.0, &a.1)));
            let earth = self.earth_worlds();
            Ok(WorldList {
                url: self.url.clone(),
                worlds: arrange(
                    earth
                        .into_iter()
                        .chain(grids.into_iter().flat_map(|g| g.2))
                        .chain(std::mem::take(&mut self.packages))
                        .collect(),
                ),
                notes: self.notes.clone(),
            })
        } else {
            Err(self
                .first_error
                .clone()
                .unwrap_or_else(|| format!("{}: no answer", self.url)))
        });
    }

    /// The earth's built zones, one world each; all open the same version.
    fn earth_worlds(&self) -> Vec<ListedWorld> {
        let Some(earth) = &self.earth else {
            return Vec::new();
        };
        let version = &earth.root.version;
        let mut zones: BTreeMap<String, ListedWorld> = BTreeMap::new();
        for (sq, sha) in &self.earth_squares {
            let Some(k) = self.after.squares.get(sha) else {
                continue;
            };
            let zone = sq.zone.label().to_string();
            let w = zones.entry(zone.clone()).or_insert_with(|| ListedWorld {
                title: "Earth".into(),
                kind: ListedKind::Earth {
                    version: version.clone(),
                    zone,
                },
                spec: self.earth_url(&format!("{VERSIONS_DIR}/{version}.json")),
                bytes: 0,
                area_km2: None,
                routes: Vec::new(),
                area: Some(ListedArea::Blocks {
                    // The metres of a place are only known once the earth
                    // is open there: it is ridden by latitude / longitude.
                    frame: UtmFrame {
                        zone: sq.zone,
                        easting0: f64::from(sq.e_km) * 1000.0,
                        northing0: f64::from(sq.n_km) * 1000.0,
                    },
                    blocks: Vec::new(),
                }),
                names: Vec::new(),
            });
            if let Some(ListedArea::Blocks { blocks, .. }) = &mut w.area {
                blocks.extend(&k.blocks);
            }
            w.names
                .extend(k.names.iter().filter_map(|(level, size, sha)| {
                    Some(ListedNames {
                        square: *sq,
                        level: ocw_world::grid::names::NameLevel::from_code(*level)?,
                        url: self.earth_url(&object_path(sha)),
                        size: *size,
                        sha256: *sha,
                    })
                }));
        }
        // Each region's routes, in the zone of the block they start in.
        for r in earth.root.regions.iter().flat_map(|r| &r.routes) {
            let zone = r.start_block.split('/').next().unwrap_or_default();
            if let Some(w) = zones.get_mut(zone) {
                w.routes.push(r.into());
            }
        }
        zones.into_values().collect()
    }

    /// Runs the fetch to its end with a blocking `get` (the desktop's
    /// thread, the tests).
    pub fn run(mut self, mut get: impl FnMut(&str) -> Answer) -> Result<WorldList, String> {
        self.run_tagged(|u, _| get(u));
        self.result
            .unwrap_or_else(|| Err(format!("{}: unfinished", self.url)))
    }

    /// [`Self::run`] with a `get` that sends the ETag; the fetch keeps its
    /// [`Self::result`] and [`Self::cache`].
    pub fn run_tagged(&mut self, mut get: impl FnMut(&str, Option<&str>) -> Answer) {
        // The bound keeps a bad site from looping.
        for _ in 0..MAX_GETS {
            let Some(url) = self.next_url() else { break };
            let a = get(&url, self.etag().as_deref());
            self.feed(a);
        }
    }
}

/// A path that stays below the folder it is relative to.
fn relative(p: &str) -> bool {
    !p.is_empty()
        && !p.starts_with('/')
        && !p.contains(['\\', '?', '#', ':'])
        && p.split('/').all(|s| !matches!(s, "" | "." | ".."))
}

/// What wins where, from `worlds` in their order (the earth, the grids
/// newest first, the packages): a grid's blocks a world before it covers
/// completely are dropped, a grid with none left too – so two versions of
/// the same land are one world, and two regions of one zone both stay –,
/// and a package is dropped when streamed blocks cover more than half of
/// its box (the box reaches over the sea and the neighbours). A point the
/// blocks leave free still finds what lies under them ([`locate`]).
pub fn arrange(worlds: Vec<ListedWorld>) -> Vec<ListedWorld> {
    let mut taken: BTreeSet<(UtmZone, i32, i32)> = BTreeSet::new();
    let mut out: Vec<ListedWorld> = Vec::new();
    for mut w in worlds {
        match &mut w.area {
            Some(ListedArea::Blocks { frame, blocks }) => {
                let zone = frame.zone;
                let km = |b: &[i32; 3]| {
                    let [e, n, s] = *b;
                    (0..s).flat_map(move |i| (0..s).map(move |j| (zone, e + i, n + j)))
                };
                let had = blocks.len();
                blocks.retain(|b| b[2] <= 64 && km(b).any(|c| !taken.contains(&c)));
                if had > 0 && blocks.is_empty() {
                    continue;
                }
                taken.extend(blocks.iter().flat_map(km));
                if blocks.len() < had {
                    w.area_km2 = Some(blocks.iter().map(|b| f64::from(b[2] * b[2])).sum());
                }
            }
            Some(ListedArea::Bounds(b)) if covered_share(&out, *b) > 0.5 => continue,
            Some(ListedArea::Bounds(_)) | None => {}
        }
        out.push(w);
    }
    out
}

/// The share of the box `b` (south, west, north, east) inside the grid
/// blocks of `worlds`, sampled.
fn covered_share(worlds: &[ListedWorld], [s, w, n, e]: [f64; 4]) -> f64 {
    const N: usize = 16;
    let at = |a: f64, b: f64, i: usize| a + (b - a) * (i as f64 + 0.5) / N as f64;
    let hit = (0..N * N)
        .filter(|k| {
            let (lat, lon) = (at(s, n, k / N), at(w, e, k % N));
            worlds.iter().any(|w| {
                matches!(&w.area, Some(a @ ListedArea::Blocks { .. }) if a.locate(lat, lon).is_some())
            })
        })
        .count();
    hit as f64 / (N * N) as f64
}

/// Fetches the list at `url` over HTTPS (the desktop's thread): only to
/// the pinned hosts of `hosts` (a host off the list fails with what to
/// add to `worlds.extra_hosts`), 10 s per answer, only what changed since
/// `cache`. With the list, what to keep of it.
#[cfg(not(target_arch = "wasm32"))]
pub fn fetch_blocking(
    url: &str,
    hosts: crate::http::HostList,
    trust: ListTrust,
    cache: ListCache,
) -> Result<(WorldList, ListCache), String> {
    use std::io::Read;
    let config = crate::http::HttpConfig {
        hosts,
        ..Default::default()
    };
    let agent = crate::http::agent(&config);
    let now = trust.now_unix_s;
    let mut f = ListFetch::with(url, trust, cache);
    f.run_tagged(
        |u, etag| match crate::http::request_if_changed(&agent, &config, u, etag) {
            Ok(a) => {
                let mut body = Vec::new();
                match a
                    .body
                    .take(MAX_LIST_FILE_BYTES as u64 + 1)
                    .read_to_end(&mut body)
                {
                    Ok(_) => Answer::of_status(u, a.status, body).with_etag(a.etag),
                    Err(e) => Answer::Failed(format!("{u}: {e}")),
                }
            }
            Err(e) => Answer::Failed(e.to_string()),
        },
    );
    let cache = f.cache(now).unwrap_or_default();
    match f.result() {
        Some(r) => r.clone().map(|l| (l, cache)),
        None => Err(format!("{url}: unfinished")),
    }
}

/// A catalogue file (signed or not; see the module docs on trust).
fn read_catalogue(bytes: &[u8]) -> Result<Catalogue, String> {
    if bytes.len() > MAX_LIST_FILE_BYTES {
        return Err("the world catalogue is too large".into());
    }
    crate::catalogue::read(bytes).map(|l| l.catalogue)
}

/// The package worlds of a catalogue (newest first by name).
pub fn worlds_of_catalogue(catalogue_url: &str, c: &Catalogue) -> Vec<ListedWorld> {
    let mut out: Vec<ListedWorld> = c
        .worlds
        .iter()
        .map(|w| ListedWorld {
            title: w.name.clone(),
            kind: ListedKind::Package {
                id: w.id.clone(),
                version: w.version,
            },
            spec: resolve(catalogue_url, &w.manifest.path),
            bytes: w.download_bytes(),
            area_km2: w.region.bounds.map(bounds_km2),
            routes: w
                .routes
                .iter()
                .map(|r| ListedRoute {
                    name: r.name.clone(),
                    ..ListedRoute::default()
                })
                .collect(),
            area: w.region.bounds.map(ListedArea::Bounds),
            names: Vec::new(),
        })
        .collect();
    out.sort_by(|a, b| a.title.cmp(&b.title));
    out
}

/// The area of a south, west, north, east box (km²).
fn bounds_km2(b: [f64; 4]) -> f64 {
    let [s, w, n, e] = b;
    let lat = ((s + n) / 2.0).to_radians();
    let km_per_deg = 111.32;
    ((n - s) * km_per_deg).abs() * ((e - w) * km_per_deg * lat.cos()).abs()
}

#[derive(Deserialize)]
struct Probe<'a> {
    #[serde(borrow)]
    signed: Option<&'a serde_json::value::RawValue>,
}

/// The regions of a grid version's `root.json` at `root_url`: one world
/// per zone, named by the zone's name, its spec the pinned root with
/// `#ZONE`.
pub fn worlds_of_root(root_url: &str, bytes: &[u8]) -> Result<Vec<ListedWorld>, String> {
    if bytes.len() > MAX_LIST_FILE_BYTES {
        return Err(format!("{root_url}: too large"));
    }
    let text = std::str::from_utf8(bytes).map_err(|_| format!("{root_url}: not UTF-8"))?;
    let probe: Probe<'_> = serde_json::from_str(text).map_err(|e| format!("{root_url}: {e}"))?;
    let root: RootManifest = match probe.signed {
        Some(raw) => serde_json::from_str(raw.get()),
        None => serde_json::from_str(text),
    }
    .map_err(|e| format!("{root_url}: {e}"))?;
    Ok(worlds_of(root_url, &root))
}

/// [`worlds_of_root`] of a root read (and checked) already.
fn worlds_of(root_url: &str, root: &RootManifest) -> Vec<ListedWorld> {
    let base = root_url.split(ZONE_SEP).next().unwrap_or(root_url);
    let names_of = |zone: &str| -> Vec<ListedNames> {
        root.names
            .iter()
            .filter_map(|n| {
                let square = ocw_world::grid::root::Square::parse(&n.square)?;
                let level = ocw_world::grid::names::NameLevel::from_code(n.level)?;
                (square.zone.label() == zone).then(|| ListedNames {
                    square,
                    level,
                    url: crate::catalogue::resolve(base, &n.path),
                    size: n.size,
                    sha256: n.sha256,
                })
            })
            .collect()
    };
    root.zones
        .iter()
        .map(|z| {
            let prefix = format!("{}/", z.zone);
            let bytes = root
                .manifests
                .iter()
                .filter(|m| m.square.starts_with(&prefix))
                .map(|m| m.bytes)
                .sum();
            // A block "32N/400/5360/16" is 16 km on a side.
            let area: f64 = z
                .blocks
                .iter()
                .filter_map(|b| b.rsplit('/').next()?.parse::<f64>().ok())
                .map(|km| km * km)
                .sum();
            ListedWorld {
                title: z.name.clone(),
                kind: ListedKind::Grid {
                    version: root.version.clone(),
                    zone: z.zone.clone(),
                },
                spec: format!("{base}{ZONE_SEP}{}", z.zone),
                bytes,
                area_km2: (area > 0.0).then_some(area),
                routes: z.routes.iter().map(ListedRoute::from).collect(),
                area: UtmZone::parse(&z.zone).map(|zone| ListedArea::Blocks {
                    frame: UtmFrame {
                        zone,
                        easting0: z.easting0,
                        northing0: z.northing0,
                    },
                    blocks: z.blocks.iter().filter_map(|b| block_square(b)).collect(),
                }),
                names: names_of(&z.zone),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use ocw_world::manifest::{RootKeyPair, SigningKeyPair};
    use std::collections::HashMap;

    const SITE: &str = "https://files.invalid/worlds/catalogue.json";

    /// A root with two zones (Black Forest north, a fictional island).
    fn root_json(version: &str) -> String {
        format!(
            r#"{{"signed": {{"format": 1, "version": "{version}", "created_unix_s": 5,
              "source": "test",
              "zones": [
                {{"zone": "32N", "easting0": 0, "northing0": 0, "name": "Black Forest (north, Karlsruhe)",
                  "origin": [48.8, 8.3], "tile_size_m": 1000, "samples": 101,
                  "blocks": ["32N/400/5360/16", "32N/416/5360/16"],
                  "routes": [{{"name": "Kandel climb", "slug": "kandel-climb", "length_km": 12.0,
                              "climb_m": 800, "start_block": "32N/400/5360/16",
                              "start": [48.8, 8.3], "end": [48.8, 8.3]}}]}},
                {{"zone": "28N", "easting0": 0, "northing0": 0, "name": "Isla Ficticia",
                  "origin": [28.3, -16.5], "tile_size_m": 1000, "samples": 101,
                  "blocks": ["28N/320/3120/16"]}}],
              "manifests": [
                {{"square": "32N/0/5120/64", "path": "manifests/a.json", "size": 1,
                  "sha256": "{z}", "bytes": 2000000000}},
                {{"square": "28N/0/3072/64", "path": "manifests/b.json", "size": 1,
                  "sha256": "{z}", "bytes": 30000000}}]}},
              "key": null}}"#,
            z = "0".repeat(64)
        )
    }

    fn catalogue_json(with_grid: bool) -> String {
        let grid = if with_grid {
            format!(
                r#", "grid": {{"latest": "grid/latest", "versions": [
                    {{"version": "v2", "created_unix_s": 2,
                      "root": {{"path": "grid/v2/root.json", "size": 1, "sha256": "{z}"}}}},
                    {{"version": "v1", "created_unix_s": 1,
                      "root": {{"path": "grid/v1/root.json", "size": 1, "sha256": "{z}"}}}}]}}"#,
                z = "0".repeat(64)
            )
        } else {
            String::new()
        };
        format!(
            r#"{{"signed": {{"format": 1, "generated_unix_s": 9, "worlds": [
                {{"id": "europe/andorra", "name": "Andorra", "version": 27,
                  "region": {{"bounds": [42.43, 1.41, 42.66, 1.79]}},
                  "package": {{"path": "pkg/europe/andorra/27/andorra.ocwpkg", "size": 54980169, "sha256": "{z}"}},
                  "manifest": {{"path": "pkg/europe/andorra/27/manifest.json", "size": 900, "sha256": "{z}"}},
                  "routes": [{{"name": "Port d'Envalira"}}]}}]{grid}}}}}"#,
            z = "0".repeat(64)
        )
    }

    fn site(files: &[(&str, String)]) -> impl FnMut(&str) -> Answer + use<> {
        let map: HashMap<String, Vec<u8>> = files
            .iter()
            .map(|(k, v)| {
                (
                    format!("https://files.invalid/worlds/{k}"),
                    v.clone().into_bytes(),
                )
            })
            .collect();
        move |url: &str| match map.get(url) {
            Some(b) => Answer::Body(b.clone()),
            None => Answer::Missing,
        }
    }

    /// The catalogue's package worlds and its grid's newest version's
    /// regions (one per zone), with sizes, areas and routes.
    #[test]
    fn a_catalogue_with_a_grid_lists_packages_and_regions() {
        let list = ListFetch::new(SITE)
            .run(site(&[
                ("catalogue.json", catalogue_json(true)),
                ("grid/v2/root.json", root_json("v2")),
            ]))
            .unwrap();
        let titles: Vec<_> = list.worlds.iter().map(|w| w.title.as_str()).collect();
        assert_eq!(
            titles,
            [
                "Black Forest (north, Karlsruhe)",
                "Isla Ficticia",
                "Andorra"
            ]
        );
        let andorra = &list.worlds[2];
        assert_eq!(
            andorra.spec,
            "https://files.invalid/worlds/pkg/europe/andorra/27/manifest.json"
        );
        assert_eq!(andorra.key(), "europe/andorra@27");
        assert!(andorra.summary().contains("55 MB"), "{}", andorra.summary());
        let bf = &list.worlds[0];
        assert_eq!(
            bf.spec,
            "https://files.invalid/worlds/grid/v2/root.json#32N"
        );
        assert_eq!(bf.area_km2, Some(512.0));
        assert_eq!(bf.summary(), "512 km2, 2.0 GB");
        let kandel = &bf.routes[0];
        assert_eq!((kandel.name.as_str(), bf.routes.len()), ("Kandel climb", 1));
        assert_eq!(
            (kandel.length_km, kandel.climb_m),
            (Some(12.0), Some(800.0))
        );
        assert_eq!(kandel.start, Some((48.8, 8.3)));
        // The list finds it by its start; the package's has none.
        assert_eq!(andorra.routes[0].name, "Port d'Envalira");
        let near = routes_near(&list.worlds, 48.7, 8.3, 25.0);
        assert_eq!(near.len(), 1);
        assert_eq!(near[0].spec, bf.spec);
        assert!((near[0].km - 11.1).abs() < 0.1, "{}", near[0].km);
        assert!(routes_near(&list.worlds, 48.5, 8.3, 25.0).is_empty());
        assert!(routes_near(&list.worlds, 42.5, 1.6, 25.0).is_empty());
        assert_eq!(bf.key(), "grid/v2#32N");
        assert_eq!(list.worlds[1].summary(), "256 km2, 30 MB");
    }

    /// No catalogue (the test server today): `grid/latest` names the
    /// version, its root the regions.
    #[test]
    fn without_a_catalogue_the_grid_latest_is_read() {
        let list = ListFetch::new(SITE)
            .run(site(&[
                ("grid/latest", "v1\n".into()),
                ("grid/v1/root.json", root_json("v1")),
            ]))
            .unwrap();
        assert_eq!(list.worlds.len(), 2);
        assert_eq!(
            list.worlds[0].spec,
            "https://files.invalid/worlds/grid/v1/root.json#32N"
        );
        // A catalogue without a grid still looks for one.
        let list = ListFetch::new(SITE)
            .run(site(&[
                ("catalogue.json", catalogue_json(false)),
                ("grid/latest", "v1\n".into()),
                ("grid/v1/root.json", root_json("v1")),
            ]))
            .unwrap();
        assert_eq!(list.worlds.len(), 3);
        // A site that answers but has nothing: an empty list, no error.
        let list = ListFetch::new(SITE).run(site(&[])).unwrap();
        assert!(list.worlds.is_empty());
    }

    /// Offline: neither the catalogue nor the grid answers → an error
    /// (the menu's retry row); the catalogue failing (a browser's blocked
    /// 404) while the grid answers still lists the grid.
    #[test]
    fn nothing_answers_is_an_error() {
        let down = |_: &str| Answer::Failed("connection refused".into());
        let e = ListFetch::new(SITE).run(down).unwrap_err();
        assert!(e.contains("connection refused"), "{e}");
        let mut grid_only = site(&[
            ("grid/latest", "v1\n".into()),
            ("grid/v1/root.json", root_json("v1")),
        ]);
        let list = ListFetch::new(SITE)
            .run(|u: &str| {
                if u.ends_with(CATALOGUE_FILE) {
                    Answer::Failed("blocked".into())
                } else {
                    grid_only(u)
                }
            })
            .unwrap();
        assert_eq!(list.worlds.len(), 2);
        assert_eq!(Answer::of_status("u", 404, vec![]), Answer::Missing);
        assert!(matches!(
            Answer::of_status("u", 503, vec![]),
            Answer::Failed(_)
        ));
    }

    /// A grid zone's blocks are where it is built (spec 3.2.1 *Start
    /// point on the globe*): a point inside one is located in the zone's
    /// metres (what `--start X,Z` and `near=` take), a point beside them
    /// is not built; a package's box holds its points without metres.
    #[test]
    fn listed_areas_locate_start_points() {
        let root = r#"{"signed": {"format": 1, "version": "v1", "created_unix_s": 1, "source": "t",
            "zones": [{"zone": "32N", "easting0": 454000, "northing0": 5414000,
              "name": "Black Forest (north, Karlsruhe)", "origin": [48.877, 8.373],
              "tile_size_m": 1000, "samples": 101, "blocks": ["32N/448/5408/16"]}],
            "manifests": []}}"#;
        let w = worlds_of_root(
            "https://h.invalid/worlds/grid/v1/root.json",
            root.as_bytes(),
        )
        .unwrap();
        let area = w[0].area.as_ref().expect("a grid zone has its blocks");
        let ListedArea::Blocks { frame, blocks } = area else {
            panic!("{area:?}")
        };
        assert_eq!(blocks, &[[448, 5408, 16]]);
        // The zone's origin is local (0, 0); a point 3 km east, 2 km north.
        let (lat0, lon0) = frame.origin();
        let xz = area.locate(lat0, lon0).expect("inside").expect("metres");
        assert!(xz[0].abs() < 0.01 && xz[1].abs() < 0.01, "{xz:?}");
        let (lat, lon) = frame.unproject([3000.0, -2000.0]);
        let xz = area.locate(lat, lon).unwrap().unwrap();
        assert!((xz[0] - 3000.0).abs() < 0.01 && (xz[1] + 2000.0).abs() < 0.01);
        assert_eq!(locate(&w, lat, lon).map(|(i, _)| i), Some(0));
        // 20 km west: outside the block, not built; Paris, the far side.
        let (lat, lon) = frame.unproject([-20_000.0, 0.0]);
        assert_eq!(area.locate(lat, lon), None);
        assert_eq!(locate(&w, 48.86, 2.35), None);
        assert_eq!(locate(&w, -33.9, 151.2), None);
        // The outline: one ring of eight points around the block.
        let rings = area.rings();
        assert_eq!(rings.len(), 1);
        assert_eq!(rings[0].len(), 8);
        let (clat, clon) = area.centre().unwrap();
        assert!(area.locate(clat, clon).is_some());
        // A package's box: inside without metres.
        let b = ListedArea::Bounds([42.43, 1.41, 42.66, 1.79]);
        assert_eq!(b.locate(42.5, 1.5), Some(None));
        assert_eq!(b.locate(43.0, 1.5), None);
        assert_eq!(block_square("32N/400/5360/16"), Some([400, 5360, 16]));
        assert_eq!(block_square("nonsense"), None);
    }

    /// The public server's worlds are on the files site, another
    /// server's beside its join info.
    #[test]
    fn the_list_url_follows_the_server() {
        let public = "https://ocw.newk.it/join.json";
        let files = "https://ocw-files.newk.it/worlds/catalogue.json";
        assert_eq!(list_url_for(Some(public), public, files), files);
        assert_eq!(list_url_for(None, public, files), files);
        assert_eq!(
            list_url_for(Some("https://ocw-test.newk.it/join.json"), public, files),
            "https://ocw-test.newk.it/worlds/catalogue.json"
        );
        assert_eq!(round_area(10752.0), "11000");
        assert_eq!(round_area(512.4), "512");
    }

    const NOW: i64 = 1_800_000_000;

    /// A made-up root and a signing key it certifies.
    fn keys(seed: u8) -> (TrustStore, SigningKeyPair) {
        let root = RootKeyPair::from_seed("Fictional root", [seed; 32]);
        let s = [seed.wrapping_add(1); 32];
        let cert = root.certify(
            "fictional signing",
            SigningKeyPair::public_key_of(s),
            NOW - 10_000,
            NOW + 10_000,
        );
        (
            TrustStore::new([root.public()]),
            SigningKeyPair::new(s, cert).unwrap(),
        )
    }

    /// The trust of an app: only signed roots.
    fn strict(trust: &TrustStore) -> ListTrust {
        ListTrust {
            trust: trust.clone(),
            now_unix_s: NOW,
            policy: UnsignedPolicy::Refuse,
        }
    }

    /// A signed grid root of one zone, `origin` its frame (km) and place.
    fn signed_root(
        key: &SigningKeyPair,
        version: &str,
        created: i64,
        name: &str,
        zone: &str,
        blocks: &[&str],
    ) -> String {
        let blocks: Vec<String> = blocks.iter().map(|b| format!("\"{zone}/{b}\"")).collect();
        let json = format!(
            r#"{{"format": 1, "version": "{version}", "created_unix_s": {created}, "source": "t",
               "zones": [{{"zone": "{zone}", "easting0": 0, "northing0": 0, "name": "{name}",
                 "origin": [42.5, 1.5], "tile_size_m": 1000, "samples": 101,
                 "blocks": [{}]}}], "manifests": []}}"#,
            blocks.join(", ")
        );
        ocw_world::grid::root::to_signed_json(&serde_json::from_str(&json).unwrap(), key)
    }

    fn versions_json(entries: &[(&str, i64, &str)]) -> String {
        let v: Vec<String> = entries
            .iter()
            .map(|(v, t, body)| {
                format!(
                    r#"{{"version": "{v}", "created_unix_s": {t}, "path": "{v}/root.json",
                        "root_sha256": "{}", "root_size": {}, "signed": true, "latest": false}}"#,
                    sha256(body.as_bytes()),
                    body.len()
                )
            })
            .collect();
        format!(r#"{{"format": 1, "versions": [{}]}}"#, v.join(", "))
    }

    /// Andorra's blocks as on the live server (8 km blocks of zone 31N
    /// around 42.5 N, 1.5 E).
    #[rustfmt::skip]
    const ANDORRA: [&str; 16] = [
        "368/4696/8", "376/4696/8", "384/4696/8", "392/4696/8",
        "368/4704/8", "376/4704/8", "384/4704/8", "392/4704/8",
        "368/4712/8", "376/4712/8", "384/4712/8", "392/4712/8",
        "368/4720/8", "376/4720/8", "384/4720/8", "392/4720/8",
    ];

    /// The live layout of 2026-12-21: a catalogue of old packages without
    /// a grid, `grid/latest` naming the Black Forest, `versions.json`
    /// naming every grid.
    fn live(key: &SigningKeyPair) -> Vec<(&'static str, String)> {
        let bf = signed_root(key, "bf", NOW - 30, "Black Forest", "32N", &["448/5408/16"]);
        let ad = signed_root(key, "ad", NOW - 40, "Andorra", "31N", &ANDORRA);
        vec![
            ("catalogue.json", catalogue_json(false)),
            ("grid/latest", "bf\n".into()),
            (
                "grid/versions.json",
                versions_json(&[("bf", NOW - 30, &bf), ("ad", NOW - 40, &ad)]),
            ),
            ("grid/bf/root.json", bf),
            ("grid/ad/root.json", ad),
        ]
    }

    /// The rider's report of 2026-12-21: Andorra had its grid on the map
    /// server, but only the old package was found there, so the point had
    /// no metres and the ride a random start. Every published grid is
    /// listed; a point in Andorra is the grid's, with its metres.
    #[test]
    fn every_published_grid_is_listed_and_wins_over_the_package() {
        let (trust, key) = keys(1);
        let list = ListFetch::with(SITE, strict(&trust), ListCache::default())
            .run(site(&live(&key)))
            .unwrap();
        assert!(list.notes.is_empty(), "{:?}", list.notes);
        let (i, xz) = locate(&list.worlds, 42.5078, 1.5218).expect("Andorra is built");
        let w = &list.worlds[i];
        assert_eq!(w.key(), "grid/ad#31N");
        let (spec, start) = w.spec_at(42.5078, 1.5218, xz);
        assert_eq!(spec, "https://files.invalid/worlds/grid/ad/root.json#31N");
        assert!(matches!(start, Some(StartAt::Local(_))), "{start:?}");
        // The package under the grid is no second Andorra.
        assert!(
            list.worlds
                .iter()
                .all(|w| !matches!(w.kind, ListedKind::Package { .. })),
            "{list:?}"
        );
    }

    /// Two versions over the same land: the newest signed one wins there,
    /// whatever the order of the list, and the older one keeps the places
    /// only it covers.
    #[test]
    fn the_newest_version_wins_place_by_place() {
        let (trust, key) = keys(1);
        let old = signed_root(
            &key,
            "old",
            NOW - 50,
            "Andorra",
            "31N",
            &["368/4696/8", "376/4696/8"],
        );
        let new = signed_root(&key, "new", NOW - 5, "Andorra", "31N", &["376/4696/8"]);
        for order in [
            [("old", NOW - 50, old.as_str()), ("new", NOW - 5, &new)],
            [("new", NOW - 5, new.as_str()), ("old", NOW - 50, &old)],
            // An unsigned index that lies about the times changes nothing.
            [("old", NOW, old.as_str()), ("new", NOW - 99, &new)],
        ] {
            let list = ListFetch::with(SITE, strict(&trust), ListCache::default())
                .run(site(&[
                    ("grid/versions.json", versions_json(&order)),
                    ("grid/old/root.json", old.clone()),
                    ("grid/new/root.json", new.clone()),
                ]))
                .unwrap();
            let frame = UtmFrame {
                zone: UtmZone::parse("31N").unwrap(),
                easting0: 0.0,
                northing0: 0.0,
            };
            let at = |e_km: f64, n_km: f64| {
                let (lat, lon) = frame.unproject([e_km * 1000.0, -n_km * 1000.0]);
                locate(&list.worlds, lat, lon).map(|(i, _)| list.worlds[i].key())
            };
            assert_eq!(at(380.0, 4700.0).as_deref(), Some("grid/new#31N"));
            assert_eq!(at(372.0, 4700.0).as_deref(), Some("grid/old#31N"));
        }
    }

    /// One bad or missing root hides no other: a root signed by a key
    /// nobody trusts, a changed one, a missing one are left out and noted.
    #[test]
    fn a_refused_root_hides_no_other() {
        let (trust, key) = keys(1);
        let (_, stranger) = keys(9);
        let mut files = live(&key);
        let foreign = signed_root(&stranger, "xx", NOW, "Andorra", "31N", &ANDORRA);
        let forged =
            signed_root(&key, "yy", NOW, "Andorra", "31N", &ANDORRA).replace("Andorra", "Atlantis");
        let versions = versions_json(&[
            ("xx", NOW, &foreign),
            ("yy", NOW, &forged),
            ("gone", NOW, "{}"),
            ("ad", NOW - 40, &files[4].1),
            ("bf", NOW - 30, &files[3].1),
        ]);
        files[2].1 = versions.replacen(
            "\"versions\": [",
            "\"versions\": [17, {\"path\": \"../../else/root.json\"}, ",
            1,
        );
        files.push(("grid/xx/root.json", foreign));
        files.push(("grid/yy/root.json", forged));
        let list = ListFetch::with(SITE, strict(&trust), ListCache::default())
            .run(site(&files))
            .unwrap();
        let keys: Vec<_> = list.worlds.iter().map(ListedWorld::key).collect();
        assert_eq!(keys, ["grid/bf#32N", "grid/ad#31N"]);
        assert_eq!(list.notes.len(), 5, "{:?}", list.notes);
    }

    /// Without `versions.json` the list is `grid/latest`'s, as before.
    #[test]
    fn without_versions_json_latest_is_read() {
        let (trust, key) = keys(1);
        let mut files = live(&key);
        files.remove(2);
        let list = ListFetch::with(SITE, strict(&trust), ListCache::default())
            .run(site(&files))
            .unwrap();
        let keys: Vec<_> = list.worlds.iter().map(ListedWorld::key).collect();
        assert_eq!(keys, ["grid/bf#32N", "europe/andorra@27"]);
    }

    /// Asking again costs three small conditional GETs when nothing
    /// changed; a region published meanwhile is read and listed.
    #[test]
    fn a_new_region_comes_with_the_next_fetch() {
        let (trust, key) = keys(1);
        let serve =
            |files: Vec<(&'static str, String)>, asked: &mut Vec<String>, f: &mut ListFetch| {
                let mut get = site(&files);
                f.run_tagged(|u, etag| {
                    asked.push(u.rsplit("worlds/").next().unwrap().to_owned());
                    match get(u) {
                        Answer::Body(b) => {
                            let tag = sha256(&b).to_string();
                            if etag == Some(tag.as_str()) {
                                Answer::NotModified
                            } else {
                                Answer::Body(b).with_etag(Some(tag))
                            }
                        }
                        a => a,
                    }
                });
            };
        let mut asked = Vec::new();
        let mut f = ListFetch::with(SITE, strict(&trust), ListCache::default());
        serve(live(&key), &mut asked, &mut f);
        let first = f.result().unwrap().clone().unwrap();
        let cache = f.cache(NOW).unwrap();
        assert_eq!(asked.len(), 6, "{asked:?}");
        // Nothing new: no root is read again.
        asked.clear();
        let mut f = ListFetch::with(SITE, strict(&trust), cache.clone());
        serve(live(&key), &mut asked, &mut f);
        assert_eq!(f.result().unwrap().as_ref().unwrap(), &first);
        assert_eq!(
            asked,
            [
                "catalogue.json",
                "grid/versions.json",
                "grid/latest",
                "earth/root.json"
            ]
        );
        // Published meanwhile: one more root.
        let mut files = live(&key);
        let isla = signed_root(&key, "isla", NOW, "Isla Ficticia", "28N", &["320/3120/16"]);
        files[2].1 = versions_json(&[
            ("isla", NOW, &isla),
            ("bf", NOW - 30, &files[3].1),
            ("ad", NOW - 40, &files[4].1),
        ]);
        files.push(("grid/isla/root.json", isla));
        asked.clear();
        let mut f = ListFetch::with(SITE, strict(&trust), cache.clone());
        serve(files, &mut asked, &mut f);
        let list = f.result().unwrap().clone().unwrap();
        assert!(list.worlds.iter().any(|w| w.title == "Isla Ficticia"));
        assert_eq!(
            asked.last().map(String::as_str),
            Some("grid/isla/root.json")
        );
        assert_eq!(asked.len(), 5, "{asked:?}");
        // The kept list, offline: the same worlds; a changed file on the
        // disk is refused like a download.
        let kept = ListCache::from_json(&cache.to_json());
        assert_eq!(kept, cache);
        assert_eq!(
            kept.list(SITE, &strict(&trust)).unwrap().worlds,
            first.worlds
        );
        assert_eq!(
            kept.list("https://other.invalid/c.json", &strict(&trust)),
            None
        );
        let bad = ListCache::from_json(&cache.to_json().replace("368/4704/8", "368/4712/8"));
        let left = bad.list(SITE, &strict(&trust)).unwrap();
        assert!(left.worlds.iter().all(|w| w.key() != "grid/ad#31N"));
    }

    /// The earth root wins where it covers a place; a ride there names its
    /// start in the earth's spec. Its squares are read once.
    #[test]
    fn the_earth_wins_where_it_covers() {
        use ocw_world::grid::earth::{RegionSquares, merge, to_signed_json};
        use ocw_world::grid::files::BlockEntry;
        use ocw_world::grid::root::BlockManifest;
        let (trust, key) = keys(1);
        let mut m = BlockManifest::empty(&Square::containing(
            UtmZone::parse("31N").unwrap(),
            376,
            4704,
        ));
        let name = "31N/376/4704/8";
        m.blocks.push(BlockEntry {
            name: name.into(),
            path: "blocks/31N/376_4704_8.ocwblock".into(),
            size: 100,
            sha256: sha256(name.as_bytes()),
            tiles: 64,
        });
        m.set_min_app();
        let bytes = m.to_bytes();
        let region = RegionSquares {
            name: "fictional".into(),
            title: "Fictional".into(),
            routes: vec![ocw_world::grid::routes::ZoneRoute {
                name: "Fictional climb".into(),
                slug: "fictional-climb".into(),
                length_km: 13.2,
                climb_m: 1000.0,
                start_block: name.into(),
                start: (42.5078, 1.5218),
                end: (42.52, 1.6),
                edges_sha256: None,
            }],
            version: "v1".into(),
            root_sha256: sha256(b"r"),
            source: "Fictional".into(),
            manifests: vec![(m, bytes)],
            names: Vec::new(),
            licences: Vec::new(),
            border: Vec::new(),
            built: None,
            enrich: false,
        };
        let mut none = |p: &str| Err(format!("{p}: missing"));
        let merged = merge(None, &mut none, &region, NOW - 60).unwrap();
        let mut files: Vec<(String, String)> = live(&key)
            .into_iter()
            .map(|(k, v)| (k.to_owned(), v))
            .collect();
        for (p, b) in &merged.files {
            files.push((format!("earth/{p}"), String::from_utf8(b.clone()).unwrap()));
        }
        files.push(("earth/root.json".into(), to_signed_json(&merged.root, &key)));
        let refs: Vec<(&str, String)> =
            files.iter().map(|(k, v)| (k.as_str(), v.clone())).collect();
        let mut f = ListFetch::with(SITE, strict(&trust), ListCache::default());
        f.run_tagged(|u, _| site(&refs)(u));
        let list = f.result().unwrap().clone().unwrap();
        assert!(list.notes.is_empty(), "{:?}", list.notes);
        let frame = UtmFrame {
            zone: UtmZone::parse("31N").unwrap(),
            easting0: 0.0,
            northing0: 0.0,
        };
        // In the earth's block, though the grid there is newer.
        let (lat, lon) = frame.unproject([380_000.0, -4_708_000.0]);
        let (i, xz) = locate(&list.worlds, lat, lon).unwrap();
        assert!(
            matches!(list.worlds[i].kind, ListedKind::Earth { .. }),
            "{:?}",
            list.worlds[i]
        );
        let (spec, start) = list.worlds[i].spec_at(lat, lon, xz);
        assert_eq!(start, None);
        let named = crate::stream::grid::source_of(&spec)
            .unwrap()
            .start
            .unwrap();
        assert!((named.0 - lat).abs() < 1e-5 && (named.1 - lon).abs() < 1e-5);
        // Beside it: the grid's.
        let (lat, lon) = frame.unproject([370_000.0, -4_700_000.0]);
        let (i, _) = locate(&list.worlds, lat, lon).unwrap();
        assert_eq!(list.worlds[i].key(), "grid/ad#31N");
        // The region's route opens the earth at its start.
        let near = routes_near(&list.worlds, 42.5, 1.52, 25.0);
        assert_eq!(near.len(), 1);
        assert_eq!(near[0].route.climb_m, Some(1000.0));
        let named = crate::stream::grid::source_of(&near[0].spec).unwrap();
        assert_eq!(named.start, Some((42.5078, 1.5218)));
        // Again with what was kept: no square manifest is asked for.
        let mut asked = 0;
        let mut again = ListFetch::with(SITE, strict(&trust), f.cache(NOW).unwrap());
        again.run_tagged(|u, _| {
            asked += 1;
            site(&refs)(u)
        });
        assert_eq!(asked, 4);
        assert_eq!(
            again.result().unwrap().as_ref().unwrap().worlds,
            list.worlds
        );
    }
}
