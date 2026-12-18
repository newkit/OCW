//! The streamed worlds a server offers (spec 3.2.1 *World menu*, 4.7.4):
//! what World → Change world lists in both apps, read from the server's
//! files site without downloading any world.
//!
//! **Where:** the world catalogue of the server the app uses
//! ([`list_url_for`]: the public server's is the files site's
//! `worlds/catalogue.json`, another server's `<origin>/worlds/
//! catalogue.json`). It lists the package worlds (each streamed from its
//! manifest) and the global grid's versions; the newest version's signed
//! `root.json` names the grid's regions (one per zone: "Black Forest
//! (north, Karlsruhe)", with its graph blocks and routes).
//!
//! **Without a catalogue** (a 404, or a site that does not answer it): the
//! grid's `grid/latest` beside it names the version, whose `root.json`
//! gives the regions – so a server that publishes only its grid is listed
//! too. Only when neither answers is the list *unreachable*.
//!
//! **Trust:** the list only names worlds and their URLs (all on the
//! catalogue's own site: its paths are relative); nothing of it is ridden
//! before the ride opens the world, and that checks the world's signature
//! as always (a world from the network is never ridden unsigned or
//! untrusted).
//!
//! Sans I/O ([`ListFetch`]: the URL to GET next, the answer fed back), so
//! the desktop runs it on a thread over HTTPS, the browser with `fetch()`
//! and the tests over a map of files. Pure and wasm-safe.

use ocw_world::geo::{UtmFrame, UtmZone};
use ocw_world::grid::root::{LATEST_FILE, ROOT_FILE, RootManifest};
use serde::Deserialize;

use crate::catalogue::{CATALOGUE_FILE, Catalogue, GRID_DIR, resolve};
use crate::stream::grid::ZONE_SEP;

/// The largest file read for the list (a catalogue is 1 MB at most, a
/// root about 50 kB).
pub const MAX_LIST_FILE_BYTES: usize = 4 << 20;

/// What a listed world is.
#[derive(Debug, Clone, PartialEq)]
pub enum ListedKind {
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
    /// Its routes (names; empty when none are listed).
    pub routes: Vec<String>,
    /// Where it is built (the globe of World → Change world draws it and
    /// picks start points in it); `None` when the list does not say.
    pub area: Option<ListedArea>,
    /// Its name index (spec 4.7.5 E4): the files of place and road names
    /// per 64 km square and level its root lists; empty for a package or
    /// a root without them.
    pub names: Vec<ListedNames>,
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

/// The listed world a point lies in (the first of `worlds` whose area
/// holds it) and where in its metres.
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

    /// The id the app's world cache and its known grids use: the package
    /// id, or `grid/<version>#ZONE`.
    pub fn key(&self) -> String {
        match &self.kind {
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
    pub worlds: Vec<ListedWorld>,
}

/// The answer to one GET.
#[derive(Debug, Clone, PartialEq)]
pub enum Answer {
    /// 200 and the body.
    Body(Vec<u8>),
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
            403 | 404 | 410 => Answer::Missing,
            s => Answer::Failed(format!("{url}: HTTP {s}")),
        }
    }
}

/// The catalogue URL of the server whose join info is `join_info`
/// (`None`: no server – the public one's): the public server's worlds are
/// on the files site ([`crate::catalogue`]'s default), every other
/// server's beside its join info (`https://host:port/worlds/
/// catalogue.json`).
pub fn list_url_for(join_info: Option<&str>, public_join_info: &str, files_site: &str) -> String {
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

/// Where the fetch is.
#[derive(Debug, Clone, PartialEq)]
enum Step {
    Catalogue,
    /// `grid/latest` (the catalogue had no grid, or no catalogue).
    Latest {
        catalogue_ok: bool,
    },
    /// A version's `root.json`.
    Root {
        url: String,
        catalogue_ok: bool,
    },
    Done,
}

/// The list's fetch, one GET at a time (see the module docs).
#[derive(Debug, Clone)]
pub struct ListFetch {
    url: String,
    step: Step,
    worlds: Vec<ListedWorld>,
    /// Why the catalogue failed (said when nothing answered).
    first_error: Option<String>,
    result: Option<Result<WorldList, String>>,
}

impl ListFetch {
    /// A fetch of the list at `catalogue_url`.
    pub fn new(catalogue_url: &str) -> Self {
        Self {
            url: catalogue_url.to_owned(),
            step: Step::Catalogue,
            worlds: Vec::new(),
            first_error: None,
            result: None,
        }
    }

    /// The URL to GET now; `None` when done.
    pub fn next_url(&self) -> Option<String> {
        match &self.step {
            Step::Catalogue => Some(self.url.clone()),
            Step::Latest { .. } => Some(resolve(&self.url, &format!("{GRID_DIR}/{LATEST_FILE}"))),
            Step::Root { url, .. } => Some(url.clone()),
            Step::Done => None,
        }
    }

    /// The list (or why there is none) once done.
    pub fn result(&self) -> Option<&Result<WorldList, String>> {
        self.result.as_ref()
    }

    fn finish(&mut self, ok: bool) {
        self.step = Step::Done;
        self.result = Some(if ok {
            Ok(WorldList {
                url: self.url.clone(),
                worlds: std::mem::take(&mut self.worlds),
            })
        } else {
            Err(self
                .first_error
                .clone()
                .unwrap_or_else(|| format!("{}: no answer", self.url)))
        });
    }

    /// Feeds the answer to [`Self::next_url`]'s GET.
    pub fn feed(&mut self, answer: Answer) {
        match self.step.clone() {
            Step::Catalogue => {
                let catalogue = match answer {
                    Answer::Body(b) => match read_catalogue(&b) {
                        Ok(c) => Some(c),
                        Err(e) => {
                            self.first_error = Some(e);
                            None
                        }
                    },
                    Answer::Missing => None,
                    Answer::Failed(e) => {
                        self.first_error = Some(e);
                        None
                    }
                };
                let ok = catalogue.is_some();
                let mut grid_root = None;
                if let Some(c) = catalogue {
                    self.worlds.extend(worlds_of_catalogue(&self.url, &c));
                    grid_root = c
                        .grid
                        .as_ref()
                        .and_then(|g| g.newest())
                        .map(|v| resolve(&self.url, &v.root.path));
                }
                self.step = match grid_root {
                    Some(url) => Step::Root {
                        url,
                        catalogue_ok: ok,
                    },
                    None => Step::Latest { catalogue_ok: ok },
                };
            }
            Step::Latest { catalogue_ok } => match answer {
                Answer::Body(b) => {
                    let version = std::str::from_utf8(&b)
                        .ok()
                        .and_then(|t| ocw_world::grid::root::read_latest(t).ok());
                    match version {
                        Some(v) => {
                            let url = resolve(&self.url, &format!("{GRID_DIR}/{v}/{ROOT_FILE}"));
                            self.step = Step::Root {
                                url,
                                catalogue_ok: true,
                            };
                        }
                        None => self.finish(true),
                    }
                }
                // The site answers, it has no grid.
                Answer::Missing => self.finish(true),
                Answer::Failed(e) => {
                    if self.first_error.is_none() {
                        self.first_error = Some(e);
                    }
                    self.finish(catalogue_ok);
                }
            },
            Step::Root { url, catalogue_ok } => {
                match answer {
                    Answer::Body(b) => match worlds_of_root(&url, &b) {
                        Ok(w) => self.worlds.extend(w),
                        Err(e) => {
                            if self.first_error.is_none() {
                                self.first_error = Some(e);
                            }
                            return self.finish(catalogue_ok);
                        }
                    },
                    Answer::Missing => {}
                    Answer::Failed(e) => {
                        if self.first_error.is_none() {
                            self.first_error = Some(e);
                        }
                        return self.finish(catalogue_ok);
                    }
                }
                self.finish(true);
            }
            Step::Done => {}
        }
    }

    /// Runs the fetch to its end with a blocking `get` (the desktop's
    /// thread, the tests).
    pub fn run(mut self, mut get: impl FnMut(&str) -> Answer) -> Result<WorldList, String> {
        // At most three GETs; the bound keeps a bad site from looping.
        for _ in 0..4 {
            let Some(url) = self.next_url() else { break };
            let a = get(&url);
            self.feed(a);
        }
        self.result
            .unwrap_or_else(|| Err(format!("{}: unfinished", self.url)))
    }
}

/// Fetches the list at `url` over HTTPS (the desktop's thread): only to
/// the pinned hosts of `hosts` (a host off the list fails with what to
/// add to `worlds.extra_hosts`), 10 s per answer.
#[cfg(not(target_arch = "wasm32"))]
pub fn fetch_blocking(url: &str, hosts: crate::http::HostList) -> Result<WorldList, String> {
    use std::io::Read;
    let config = crate::http::HttpConfig {
        hosts,
        ..Default::default()
    };
    let agent = crate::http::agent(&config);
    ListFetch::new(url).run(
        |u| match crate::http::request(&agent, &config, u, None, false, None) {
            Ok(a) => {
                let mut body = Vec::new();
                match a
                    .body
                    .take(MAX_LIST_FILE_BYTES as u64 + 1)
                    .read_to_end(&mut body)
                {
                    Ok(_) => Answer::of_status(u, a.status, body),
                    Err(e) => Answer::Failed(format!("{u}: {e}")),
                }
            }
            Err(e) => Answer::Failed(e.to_string()),
        },
    )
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
            routes: w.routes.iter().map(|r| r.name.clone()).collect(),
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
    Ok(root
        .zones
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
                routes: z.routes.iter().map(|r| r.name.clone()).collect(),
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
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    const SITE: &str = "https://files.invalid:44433/worlds/catalogue.json";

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
                {{"zone": "28R", "easting0": 0, "northing0": 0, "name": "Isla Ficticia",
                  "origin": [28.3, -16.5], "tile_size_m": 1000, "samples": 101,
                  "blocks": ["28R/320/3120/16"]}}],
              "manifests": [
                {{"square": "32N/0/5120/64", "path": "manifests/a.json", "size": 1,
                  "sha256": "{z}", "bytes": 2000000000}},
                {{"square": "28R/0/3072/64", "path": "manifests/b.json", "size": 1,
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
                    format!("https://files.invalid:44433/worlds/{k}"),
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
                "Andorra",
                "Black Forest (north, Karlsruhe)",
                "Isla Ficticia"
            ]
        );
        let andorra = &list.worlds[0];
        assert_eq!(
            andorra.spec,
            "https://files.invalid:44433/worlds/pkg/europe/andorra/27/manifest.json"
        );
        assert_eq!(andorra.key(), "europe/andorra@27");
        assert!(andorra.summary().contains("55 MB"), "{}", andorra.summary());
        let bf = &list.worlds[1];
        assert_eq!(
            bf.spec,
            "https://files.invalid:44433/worlds/grid/v2/root.json#32N"
        );
        assert_eq!(bf.area_km2, Some(512.0));
        assert_eq!(bf.summary(), "512 km2, 2.0 GB");
        assert_eq!(bf.routes, ["Kandel climb"]);
        assert_eq!(bf.key(), "grid/v2#32N");
        assert_eq!(list.worlds[2].summary(), "256 km2, 30 MB");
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
            "https://files.invalid:44433/worlds/grid/v1/root.json#32N"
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
        let public = "https://ocw.newk.it:44433/join.json";
        let files = "https://ocw-files.newk.it:44433/worlds/catalogue.json";
        assert_eq!(list_url_for(Some(public), public, files), files);
        assert_eq!(list_url_for(None, public, files), files);
        assert_eq!(
            list_url_for(
                Some("https://ocw-test.newk.it:44433/join.json"),
                public,
                files
            ),
            "https://ocw-test.newk.it:44433/worlds/catalogue.json"
        );
        assert_eq!(round_area(10752.0), "11000");
        assert_eq!(round_area(512.4), "512");
    }
}
