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
//! - the catalogue's package worlds (each streamed from its manifest).
//!
//! **What wins** ([`arrange`], per place, not per zone): the earth, then a
//! package – which only fills land the earth does not cover.
//!
//! Published per-region grids are neither looked for nor listed (spec
//! 4.7.5 *The earth is the only published map*, [`crate::retired`]).
//!
//! **Trust:** the catalogue only says where packages are. The earth is
//! listed when its signature checks out ([`ListTrust`], the check a ride
//! opens it with); one that is refused is left out with a note
//! ([`WorldList::notes`]). All paths are relative to the site.
//!
//! **Cheap to ask again** ([`ListCache`]): the two files that change are
//! asked for with their ETag; a super-square and a square manifest are
//! never fetched twice. The cache is what both apps keep for offline use
//! ([`ListCache::list`]).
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
use ocw_world::grid::root::{ManifestRef, Square};
use ocw_world::manifest::{Sha256Hash, TrustStore, UnsignedPolicy, sha256};
use serde::{Deserialize, Serialize};

use crate::catalogue::{CATALOGUE_FILE, Catalogue, resolve};
use crate::stream::grid::ZONE_SEP;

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
    /// A world package, streamed from its manifest (`id`, `version`).
    Package { id: String, version: u64 },
}

/// A streamed world the server offers: a region to ride.
#[derive(Debug, Clone, PartialEq)]
pub struct ListedWorld {
    /// Its name for people ("Earth", a package's "Andorra").
    pub title: String,
    pub kind: ListedKind,
    /// What `--world`, `ride.switch --world` and the browser's `?world=`
    /// take: the earth's pinned `…/earth/versions/<version>.json` (with
    /// the start of [`Self::spec_at`]), a package's manifest URL.
    pub spec: String,
    /// Bytes of its files (what streaming all of it would fetch); 0: the
    /// list does not say.
    pub bytes: u64,
    /// The area it covers (km²): a package's bounds.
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

/// A name file of a zone (spec 4.7.5 E4): where to fetch it and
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
    /// A zone's blocks: their frame (the metres of `--start X,Z` and the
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
    /// metres ([`locate`]), and where it starts there: the earth names its
    /// start itself (`#LAT,LON`), a package takes the place.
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

    /// The id the app's world cache uses: the package's id, or
    /// `earth/<version>#ZONE`.
    pub fn key(&self) -> String {
        match &self.kind {
            ListedKind::Earth { version, zone } => format!("{EARTH_DIR}/{version}{ZONE_SEP}{zone}"),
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
    Earth,
    Super(SuperRef),
    Square(ManifestRef),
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
    packages: Vec<ListedWorld>,
    earth: Option<OpenedEarth>,
    earth_squares: Vec<(Square, String)>,
    /// The site answered.
    reached: bool,
    /// The earth did not come and none was kept.
    no_earth: bool,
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
                (
                    Ask::Earth,
                    resolve(catalogue_url, &format!("{EARTH_DIR}/{EARTH_ROOT_FILE}")),
                ),
            ]),
            packages: Vec::new(),
            earth: None,
            earth_squares: Vec::new(),
            reached: false,
            no_earth: false,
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
        let index = matches!(ask, Ask::Catalogue | Ask::Earth);
        let kept = self.before.files.get(&url).cloned();
        let file = match answer {
            Answer::Body(b) => Some((b, None)),
            Answer::Tagged(b, t) => Some((b, Some(t))),
            Answer::NotModified => kept.map(|k| (k.body.into_bytes(), k.etag)),
            Answer::Missing => {
                // A site without an earth still answered; a missing
                // catalogue alone says nothing.
                self.reached |= matches!(ask, Ask::Earth);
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
                match f {
                    Some((b, etag)) => self.take(ask, url, b, etag),
                    None => self.no_earth |= matches!(ask, Ask::Earth),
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
            Ask::Earth => self.read_earth(&url, &bytes),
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

    /// Past what needs no GET (kept by its hash); the end.
    fn advance(&mut self) {
        loop {
            let Some((ask, url)) = self.queue.front() else {
                return self.finish();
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
        // A catalogue without a world beside an earth that did not come is
        // no answer: "no worlds" would be wrong, the menu asks again.
        let nothing = self.no_earth && self.packages.is_empty();
        self.result = Some(if self.reached && !nothing {
            let earth = self.earth_worlds();
            Ok(WorldList {
                url: self.url.clone(),
                worlds: arrange(
                    earth
                        .into_iter()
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

/// What wins where, from `worlds` in their order (the earth, the
/// packages): blocks a world before it covers completely are dropped, a
/// world with none left too, and a package is dropped when streamed blocks cover more than half of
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

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use crate::made_up_site::{CATALOGUE as SITE, Region, Site};
    use ocw_world::manifest::{RootKeyPair, SigningKeyPair};

    fn catalogue_json() -> String {
        format!(
            r#"{{"signed": {{"format": 1, "generated_unix_s": 9, "worlds": [
                {{"id": "europe/andorra", "name": "Andorra", "version": 27,
                  "region": {{"bounds": [42.43, 1.41, 42.66, 1.79]}},
                  "package": {{"path": "pkg/europe/andorra/27/andorra.ocwpkg", "size": 54980169, "sha256": "{z}"}},
                  "manifest": {{"path": "pkg/europe/andorra/27/manifest.json", "size": 900, "sha256": "{z}"}},
                  "routes": [{{"name": "Port d'Envalira"}}]}}],
                "grid": {{"latest": "grid/latest", "versions": [
                    {{"version": "v2", "created_unix_s": 2,
                      "root": {{"path": "grid/v2/root.json", "size": 1, "sha256": "{z}"}}}}]}}}}}}"#,
            z = "0".repeat(64)
        )
    }

    /// Andorra's blocks (8 km blocks of zone 31N around 42.5 N, 1.5 E).
    #[rustfmt::skip]
    const ANDORRA: [&str; 16] = [
        "31N/368/4696/8", "31N/376/4696/8", "31N/384/4696/8", "31N/392/4696/8",
        "31N/368/4704/8", "31N/376/4704/8", "31N/384/4704/8", "31N/392/4704/8",
        "31N/368/4712/8", "31N/376/4712/8", "31N/384/4712/8", "31N/392/4712/8",
        "31N/368/4720/8", "31N/376/4720/8", "31N/384/4720/8", "31N/392/4720/8",
    ];

    fn forest() -> Region {
        Region::new("Black Forest", &["32N/448/5408/16"]).with_route(
            "Kandel climb",
            (48.8, 8.3),
            (48.9, 8.4),
        )
    }

    fn andorra() -> Region {
        Region::new("Andorra", &ANDORRA).with_route(
            "Fictional climb",
            (42.5078, 1.5218),
            (42.52, 1.6),
        )
    }

    fn with_catalogue(mut s: Site) -> Site {
        s.files.push((SITE.into(), catalogue_json().into_bytes()));
        s
    }

    fn frame(zone: &str) -> UtmFrame {
        UtmFrame {
            zone: UtmZone::parse(zone).unwrap(),
            easting0: 0.0,
            northing0: 0.0,
        }
    }

    /// Spec 4.7.5 *The earth is the only published map*: a site with old
    /// grids beside its earth is asked for the catalogue and the earth
    /// only, also when the catalogue still names a grid; its packages are
    /// there with sizes and routes.
    #[test]
    fn published_grids_are_not_looked_for() {
        let s = with_catalogue(Site::earth(&[forest()]));
        let mut asked = Vec::new();
        let list = ListFetch::new(SITE)
            .run(|u| {
                asked.push(u.to_owned());
                s.get(u)
            })
            .unwrap();
        assert!(asked.iter().all(|u| !u.contains("/grid/")), "{asked:?}");
        assert!(list.notes.is_empty(), "{:?}", list.notes);
        let titles: Vec<_> = list.worlds.iter().map(|w| w.title.as_str()).collect();
        assert_eq!(titles, ["Earth", "Andorra"]);
        let andorra = &list.worlds[1];
        assert_eq!(
            andorra.spec,
            "https://files.invalid/worlds/pkg/europe/andorra/27/manifest.json"
        );
        assert_eq!(andorra.key(), "europe/andorra@27");
        assert!(andorra.summary().contains("55 MB"), "{}", andorra.summary());
        assert_eq!(andorra.routes[0].name, "Port d'Envalira");
        assert_eq!(list.worlds[0].spec, s.spec());
    }

    /// A site without an earth: what else it has, no error; with nothing
    /// at all an empty list (the menu says so), never a grid.
    #[test]
    fn a_site_without_an_earth_lists_what_it_has() {
        let grids_only = |u: &str| match u.rsplit("worlds/").next() {
            Some("grid/latest") => Answer::Body(b"v1\n".to_vec()),
            Some("grid/versions.json") => {
                Answer::Body(br#"{"versions": [{"path": "v1/root.json"}]}"#.to_vec())
            }
            _ => Answer::Missing,
        };
        let list = ListFetch::new(SITE).run(grids_only).unwrap();
        assert!(list.worlds.is_empty() && list.notes.is_empty(), "{list:?}");
        let s = with_catalogue(Site::default());
        let list = ListFetch::new(SITE).run(|u| s.get(u)).unwrap();
        assert_eq!(list.worlds.len(), 1);
    }

    /// Offline: nothing answers, an error (the menu's retry row); the
    /// catalogue failing (a browser's blocked 404) while the earth answers
    /// still lists the earth; the earth not answering beside an empty
    /// catalogue is an error, not "no worlds".
    #[test]
    fn nothing_answers_is_an_error() {
        let down = |_: &str| Answer::Failed("connection refused".into());
        let e = ListFetch::new(SITE).run(down).unwrap_err();
        assert!(e.contains("connection refused"), "{e}");
        let s = Site::earth(&[forest()]);
        let list = ListFetch::new(SITE)
            .run(|u| match u.ends_with(CATALOGUE_FILE) {
                true => Answer::Failed("blocked".into()),
                false => s.get(u),
            })
            .unwrap();
        assert_eq!(list.worlds.len(), 1);
        let half = |empty: bool| {
            let s = with_catalogue(Site::default());
            ListFetch::new(SITE).run(move |u| match u.ends_with(CATALOGUE_FILE) {
                true if empty => Answer::Body(
                    br#"{"signed": {"format": 1, "generated_unix_s": 9, "worlds": []}}"#.to_vec(),
                ),
                true => s.get(u),
                false => Answer::Failed("HTTP 503".into()),
            })
        };
        assert_eq!(half(true).unwrap_err(), "HTTP 503");
        assert_eq!(half(false).unwrap().worlds.len(), 1);
        assert_eq!(Answer::of_status("u", 404, vec![]), Answer::Missing);
        assert!(matches!(
            Answer::of_status("u", 503, vec![]),
            Answer::Failed(_)
        ));
    }

    /// A world's blocks are where it is built (spec 3.2.1 *Start point on
    /// the globe*): a point inside one is located in the zone's metres, a
    /// point beside them is not built; a package's box holds its points
    /// without metres.
    #[test]
    fn listed_areas_locate_start_points() {
        let w = Site::earth(&[forest()]).listed();
        let area = w[0].area.as_ref().expect("the earth has its blocks");
        let ListedArea::Blocks { frame, blocks } = area else {
            panic!("{area:?}")
        };
        assert_eq!(blocks, &[[448, 5408, 16]]);
        // A point 3 km east, 2 km north of the block's corner.
        let x = [451_000.0 - frame.easting0, -(5_410_000.0 - frame.northing0)];
        let (lat, lon) = frame.unproject(x);
        let xz = area.locate(lat, lon).expect("inside").expect("metres");
        assert!((xz[0] - x[0]).abs() < 0.01 && (xz[1] - x[1]).abs() < 0.01);
        assert_eq!(locate(&w, lat, lon).map(|(i, _)| i), Some(0));
        // 20 km west: outside the block, not built; Paris, the far side.
        let (lat, lon) = frame.unproject([x[0] - 20_000.0, x[1]]);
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
            0,
            i64::MAX / 2,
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

    /// The earth wins where it covers a place; the package under it is no
    /// second Andorra. A ride there names its start in the earth's spec;
    /// a region's route opens the earth at its start.
    #[test]
    fn the_earth_wins_where_it_covers() {
        let (trust, key) = keys(1);
        let s = with_catalogue(Site::signed(&[forest(), andorra()], Some(&key)));
        let list = ListFetch::with(SITE, strict(&trust), ListCache::default())
            .run(|u| s.get(u))
            .unwrap();
        assert!(list.notes.is_empty(), "{:?}", list.notes);
        assert_eq!(list.worlds.len(), 2, "two zones, no package: {list:?}");
        let (lat, lon) = frame("31N").unproject([380_000.0, -4_708_000.0]);
        let (i, xz) = locate(&list.worlds, lat, lon).unwrap();
        assert_eq!(list.worlds[i].key(), format!("earth/{}#31N", s.version));
        let (spec, start) = list.worlds[i].spec_at(lat, lon, xz);
        assert_eq!(start, None);
        let named = crate::stream::grid::source_of(&spec)
            .unwrap()
            .start
            .unwrap();
        assert!((named.0 - lat).abs() < 1e-5 && (named.1 - lon).abs() < 1e-5);
        let near = routes_near(&list.worlds, 42.5, 1.52, 25.0);
        assert_eq!(near.len(), 1);
        assert_eq!(near[0].route.climb_m, Some(800.0));
        assert_eq!(near[0].route.length_km, Some(12.0));
        let named = crate::stream::grid::source_of(&near[0].spec).unwrap();
        assert_eq!(named.start, Some((42.5078, 1.5218)));
        assert!(routes_near(&list.worlds, 47.0, 8.3, 25.0).is_empty());
    }

    /// An earth signed by a key nobody trusts, or changed on the way, is
    /// left out and said; it hides no package.
    #[test]
    fn a_refused_earth_hides_no_package() {
        let (trust, _) = keys(1);
        let (_, stranger) = keys(9);
        let (_, key) = keys(1);
        let foreign = Site::signed(&[forest()], Some(&stranger));
        let mut forged = Site::signed(&[forest()], Some(&key));
        for (u, b) in &mut forged.files {
            if u.ends_with("earth/root.json") {
                *b = String::from_utf8(b.clone())
                    .unwrap()
                    .replace("Black Forest", "Atlantis")
                    .into_bytes();
            }
        }
        for s in [foreign, forged] {
            let s = with_catalogue(s);
            let list = ListFetch::with(SITE, strict(&trust), ListCache::default())
                .run(|u| s.get(u))
                .unwrap();
            let keys: Vec<_> = list.worlds.iter().map(ListedWorld::key).collect();
            assert_eq!(keys, ["europe/andorra@27"]);
            assert_eq!(list.notes.len(), 1, "{:?}", list.notes);
        }
    }

    /// Asking again costs two small conditional GETs when nothing changed;
    /// a region merged meanwhile is read and listed. The kept list serves
    /// offline, checked like a download; one kept by an app of before
    /// (with grids in it) lists its earth and no grid.
    #[test]
    fn a_new_region_comes_with_the_next_fetch() {
        let (trust, key) = keys(1);
        let serve = |s: &Site, asked: &mut Vec<String>, f: &mut ListFetch| {
            f.run_tagged(|u, etag| {
                asked.push(u.rsplit("worlds/").next().unwrap().to_owned());
                match s.get(u) {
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
        let s = with_catalogue(Site::signed(&[forest()], Some(&key)));
        let mut asked = Vec::new();
        let mut f = ListFetch::with(SITE, strict(&trust), ListCache::default());
        serve(&s, &mut asked, &mut f);
        let first = f.result().unwrap().clone().unwrap();
        let cache = f.cache(NOW).unwrap();
        assert_eq!(asked.len(), 4, "{asked:?}");
        // Nothing new: no square is read again.
        asked.clear();
        let mut f = ListFetch::with(SITE, strict(&trust), cache.clone());
        serve(&s, &mut asked, &mut f);
        assert_eq!(f.result().unwrap().as_ref().unwrap(), &first);
        assert_eq!(asked, ["catalogue.json", "earth/root.json"]);
        // Merged meanwhile: one more super-square and its square.
        let more = with_catalogue(Site::signed(&[forest(), andorra()], Some(&key)));
        asked.clear();
        let mut f = ListFetch::with(SITE, strict(&trust), cache.clone());
        serve(&more, &mut asked, &mut f);
        let list = f.result().unwrap().clone().unwrap();
        assert!(list.worlds.iter().any(|w| w.key().ends_with("#31N")));
        // The kept list, offline.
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
        // Offline a fetch lists what is kept, too.
        let mut f = ListFetch::with(SITE, strict(&trust), cache.clone());
        f.run_tagged(|_, _| Answer::Failed("offline".into()));
        assert!(f.result().unwrap().is_err(), "says it did not answer");
        // A changed file on the disk is refused like a download.
        let bad = ListCache::from_json(&cache.to_json().replace("Black Forest", "Atlantis"));
        let left = bad.list(SITE, &strict(&trust)).unwrap();
        assert!(left.worlds.iter().all(|w| !w.key().starts_with("earth/")));
        // Kept by an app of before: its grids are not listed, and are gone
        // with the next fetch.
        let mut old = cache.clone();
        for p in ["grid/versions.json", "grid/latest", "grid/v1/root.json"] {
            old.files.insert(
                format!("https://files.invalid/worlds/{p}"),
                KeptFile {
                    etag: None,
                    body: "v1".into(),
                },
            );
        }
        assert_eq!(
            old.list(SITE, &strict(&trust)).unwrap().worlds,
            first.worlds
        );
        let mut f = ListFetch::with(SITE, strict(&trust), old);
        serve(&s, &mut Vec::new(), &mut f);
        assert_eq!(f.cache(NOW).unwrap().files, cache.files);
    }
}
