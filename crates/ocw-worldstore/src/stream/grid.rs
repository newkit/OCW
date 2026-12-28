//! A world ridden from its grid files (spec 4.7.4 S-3a, migration step 3):
//! a zone of a grid version streams like a package. Its graph blocks are
//! joined into the base ([`ocw_world::grid::assemble`]), and its tiles are
//! the chunks of a **virtual package file** – the tile records one after
//! the other, each served from its `.ocwtile` by a range read and checked
//! against the SHA-256 in the version index (since spec 4.7.4 Q11 (a) the
//! record with the tile's own details after it, the index's `stream`
//! part, when the zone's blocks hold none) – so the driver, the tile
//! residency, the prefetch rules and the chunk cache work on the grid's
//! tiles as they do on a package's (S-1, S-2). Pure: the files come
//! through any [`RangeFetch`] (local files on the desktop, HTTP later).

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use ocw_world::grid::files::{GridIndex, ZoneEntry};
use ocw_world::manifest::{Chunk, FileEntry, Hex, Manifest, sha256};
use ocw_world::package::TileKey;

use super::load::{HttpResponse, RangeFetch};

/// The suffix a spec gets to name one zone of a grid: `DIR#32N`.
pub const ZONE_SEP: char = '#';

/// A grid version and the zone to ride from a spec: `DIR`, `DIR/grid.json`,
/// either with `#ZONE` (default: the index's first zone). `None`: not a
/// grid spec (no `grid.json` there – the caller checks the file).
pub fn split_spec(spec: &str) -> (String, Option<String>) {
    let (path, zone) = match spec.rsplit_once(ZONE_SEP) {
        Some((p, z)) if ocw_world::geo::UtmZone::parse(z).is_some() => (p, Some(z.to_string())),
        _ => (spec, None),
    };
    let dir = path
        .strip_suffix(ocw_world::grid::files::INDEX_FILE)
        .map(|d| d.trim_end_matches(['/', '\\']))
        .unwrap_or(path)
        .to_string();
    (if dir.is_empty() { ".".into() } else { dir }, zone)
}

/// The zone of `index` a spec names (its label, else the first).
pub fn pick_zone<'a>(index: &'a GridIndex, zone: Option<&str>) -> Result<&'a ZoneEntry, String> {
    match zone {
        Some(z) => index.zone(z).ok_or_else(|| {
            format!(
                "the grid has no zone {z} (it has {})",
                index
                    .zones
                    .iter()
                    .map(|z| z.zone.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        }),
        None => index
            .zones
            .first()
            .ok_or_else(|| "the grid has no zones".into()),
    }
}

/// The virtual package file of a zone: its tile records one after the
/// other, by key.
#[derive(Debug, Clone)]
pub struct GridLayout {
    /// The file's entry: one `tile X,Z` chunk per tile, with the record's
    /// size and SHA-256 from the index; the file's hash is the index's.
    pub entry: FileEntry,
    /// Per chunk (by offset): the tile file and where its record lies.
    segments: Vec<(Range<u64>, String, u64)>,
    /// The orthophoto part of each tile: file, range, SHA-256.
    pub ortho: BTreeMap<TileKey, (String, Range<u64>, ocw_world::manifest::Sha256Hash)>,
}

impl GridLayout {
    /// `file_name`: the virtual file's name; `index_sha`: the SHA-256 of
    /// the version index (the file's identity); `details_in_tiles`: each
    /// chunk is the tile's record with its sections (the index's `stream`
    /// part, spec 4.7.4 Q11 (a)), else the record alone (blocks of S-3a's
    /// transition carry the details).
    pub fn new(
        zone: &ZoneEntry,
        file_name: &str,
        index_sha: ocw_world::manifest::Sha256Hash,
        details_in_tiles: bool,
    ) -> Result<Self, String> {
        let keys = zone.tile_keys()?;
        let mut chunks = Vec::with_capacity(keys.len());
        let mut segments = Vec::with_capacity(keys.len());
        let mut ortho = BTreeMap::new();
        let mut at = 0u64;
        for (k, t) in keys {
            let part = if details_in_tiles {
                t.stream
                    .ok_or_else(|| format!("tile {}: no stream part in the index", t.name))?
            } else {
                t.record
            };
            chunks.push(Chunk {
                name: format!("tile {},{}", k.x, k.z),
                offset: at,
                size: part.size,
                sha256: part.sha256,
            });
            segments.push((at..at + part.size, t.path.clone(), part.offset));
            if let Some(o) = t.ortho {
                ortho.insert(k, (t.path.clone(), o.range(), o.sha256));
            }
            at += part.size;
        }
        Ok(Self {
            entry: FileEntry {
                path: file_name.into(),
                size: at,
                sha256: index_sha,
                chunks,
            },
            segments,
            ortho,
        })
    }

    /// The tile-file reads that make `range` of the virtual file: (tile
    /// file, range in it), in order.
    pub fn reads(&self, range: Range<u64>) -> Result<Vec<(&str, Range<u64>)>, String> {
        if range.end > self.entry.size || range.start > range.end {
            return Err(format!(
                "range {}..{} beyond the grid's {} bytes",
                range.start, range.end, self.entry.size
            ));
        }
        let first = self
            .segments
            .partition_point(|(r, _, _)| r.end <= range.start);
        let mut out = Vec::new();
        for (r, path, off) in &self.segments[first..] {
            if r.start >= range.end {
                break;
            }
            let a = range.start.max(r.start);
            let b = range.end.min(r.end);
            out.push((path.as_str(), off + (a - r.start)..off + (b - r.start)));
        }
        Ok(out)
    }

    /// An unsigned manifest for the virtual file (the driver checks every
    /// chunk against it; the grid's own signatures come with S-3c).
    pub fn manifest(&self, zone: &ZoneEntry, version: &str) -> Result<Manifest, String> {
        let id = world_id_of(zone, version, Some(self.entry.sha256));
        let mut m = Manifest::new(
            &id,
            &format!("{} ({}, grid {version})", zone.name, zone.zone),
            0,
            0,
            "local",
            Vec::new(),
        )?;
        m.files = vec![self.entry.clone()];
        Ok(m)
    }
}

/// The world id of a zone of a grid version (spec 4.7.4 *The world id of
/// a grid*): [`ocw_world::grid::world_id`] of its zone, name, version and
/// root hash – what both apps name the world by (its package id, the route
/// library's `world`).
pub fn world_id_of(
    zone: &ZoneEntry,
    version: &str,
    root_sha256: Option<ocw_world::manifest::Sha256Hash>,
) -> String {
    let sha = root_sha256.map(|s| s.to_string());
    ocw_world::grid::world_id(&ocw_world::grid::GridWorldName {
        zone: &zone.zone,
        name: &zone.name,
        version,
        root_sha256: sha.as_deref(),
    })
}

/// The SHA-256 of a version index's bytes.
pub fn index_hash(bytes: &[u8]) -> ocw_world::manifest::Sha256Hash {
    sha256(bytes)
}

/// Serves a zone's virtual package file over `inner` (which serves the
/// grid's own files by their URL: `base` + their path in the version).
pub struct GridFetch<F> {
    pub inner: F,
    /// The version's folder or URL, ending in `/` (or empty).
    pub base: String,
    /// The virtual file's URL (what the driver asks for).
    pub file_url: String,
    /// The manifest's URL, and the manifest: its (unsigned) JSON is written
    /// when asked for (a driver with a known base never asks; 3 MB in the
    /// Black Forest).
    pub manifest_url: String,
    pub manifest: ocw_world::manifest::Manifest,
    pub layout: std::sync::Arc<GridLayout>,
}

impl<F: RangeFetch> RangeFetch for GridFetch<F> {
    async fn get(&self, url: &str, range: Option<Range<u64>>) -> Result<HttpResponse, String> {
        if url == self.manifest_url {
            return Ok(HttpResponse {
                status: 200,
                body: ocw_world::manifest::SignedManifest::unsigned(&self.manifest)
                    .to_json()
                    .into_bytes(),
            });
        }
        if url != self.file_url {
            return self.inner.get(url, range).await;
        }
        let Some(range) = range else {
            return Ok(HttpResponse {
                status: 416,
                body: Vec::new(),
            });
        };
        let mut body = Vec::with_capacity((range.end - range.start) as usize);
        for (path, r) in self.layout.reads(range)? {
            let want = r.end - r.start;
            let a = self
                .inner
                .get(&format!("{}{path}", self.base), Some(r))
                .await?;
            if a.status != 206 && a.status != 200 {
                return Ok(HttpResponse {
                    status: a.status,
                    body: Vec::new(),
                });
            }
            if a.body.len() as u64 != want {
                return Err(format!("{path}: {} bytes instead of {want}", a.body.len()));
            }
            body.extend(a.body);
        }
        Ok(HttpResponse { status: 206, body })
    }
    fn online(&self) -> bool {
        self.inner.online()
    }
    fn reachable(&self) -> bool {
        self.inner.reachable()
    }
    fn damaged(&self, url: &str) -> bool {
        self.inner.damaged(url)
    }
}

/// The orthophoto of tile `key` from its tile file's bytes, checked.
pub fn ortho_tile(
    bytes: &[u8],
    sha: &Hex<32>,
    key: TileKey,
) -> Result<ocw_world::ortho::OrthoTile, String> {
    if sha256(bytes) != *sha {
        return Err(format!(
            "orthophoto of tile {},{} does not match its SHA-256 in the grid index",
            key.x, key.z
        ));
    }
    let mut c = ocw_world::ortho::read_ortho(bytes)?;
    c.tiles
        .remove(&key)
        .or_else(|| c.tiles.into_values().next())
        .ok_or_else(|| "orthophoto part without its tile".into())
}

/// A spec names a grid version over HTTP or a path: it ends in
/// `root.json` (a signed version, S-3c), `grid.json` (S-3a's unsigned
/// index) or `grid/latest` (the newest version of a grid, pinned when the
/// ride starts), with an optional `#ZONE` (the browser's `?world=`).
pub fn is_grid_url(spec: &str) -> bool {
    source_of(spec).is_some()
}

/// Which file names a grid version.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IndexKind {
    /// `root.json`: the signed root manifest (spec 4.7.4 S-3c).
    Root,
    /// `grid.json`: S-3a's unsigned index (local test builds).
    Unsigned,
    /// `latest` beside the versions' folders: the version it names.
    Latest,
    /// `versions/<earth version>.json` of an earth folder: one signed
    /// earth root by its version (spec 4.7.5 *E4c – built*; the newest is
    /// the folder's `root.json`, read as [`IndexKind::Root`] and told
    /// apart by its content).
    EarthVersion,
}

/// A grid spec taken apart.
#[derive(Debug, Clone, PartialEq)]
pub struct GridSource {
    /// The folder of the named file, ending in `/` (or empty).
    pub dir: String,
    pub kind: IndexKind,
    pub zone: Option<String>,
    /// Where an earth ride starts (`#LAT,LON`, degrees; spec 4.7.5 *E4c –
    /// built*): the earth root lists no zones, the ride reads the squares
    /// around its start.
    pub start: Option<(f64, f64)>,
    /// The earth version an [`IndexKind::EarthVersion`] names.
    pub earth_version: Option<String>,
}

impl GridSource {
    /// The named file's URL or path.
    pub fn url(&self) -> String {
        let name = match self.kind {
            IndexKind::Root => ocw_world::grid::root::ROOT_FILE,
            IndexKind::Unsigned => ocw_world::grid::files::INDEX_FILE,
            IndexKind::Latest => ocw_world::grid::root::LATEST_FILE,
            IndexKind::EarthVersion => {
                return format!(
                    "{}{}.json",
                    self.dir,
                    self.earth_version.as_deref().unwrap_or_default()
                );
            }
        };
        format!("{}{name}", self.dir)
    }
}

/// A spec's suffix after `#`: a zone (`#32N`) or an earth ride's start
/// (`#47.14,9.52`, latitude and longitude in degrees). The path and what
/// the suffix named (neither for any other text after a `#`).
pub fn split_suffix(spec: &str) -> (&str, Option<String>, Option<(f64, f64)>) {
    match spec.rsplit_once(ZONE_SEP) {
        Some((p, z)) if ocw_world::geo::UtmZone::parse(z).is_some() => {
            (p, Some(z.to_string()), None)
        }
        Some((p, s)) => match parse_lat_lon(s) {
            Some(ll) => (p, None, Some(ll)),
            None => (spec, None, None),
        },
        None => (spec, None, None),
    }
}

/// `LAT,LON` in degrees (finite, on the globe).
pub fn parse_lat_lon(s: &str) -> Option<(f64, f64)> {
    let (a, b) = s.split_once(',')?;
    let (lat, lon): (f64, f64) = (a.trim().parse().ok()?, b.trim().parse().ok()?);
    ((-90.0..=90.0).contains(&lat) && (-180.0..=180.0).contains(&lon)).then_some((lat, lon))
}

/// The suffix of an earth ride's start (`#LAT,LON`, 6 decimals: about
/// 0.1 m).
pub fn start_suffix(lat: f64, lon: f64) -> String {
    format!("{ZONE_SEP}{lat:.6},{lon:.6}")
}

/// Grid `spec` opened from (`lat`, `lon`) instead of the start its suffix
/// names: an earth reads only the land around its start, so the place a
/// ride starts at has to be in the spec. A zone named stays.
pub fn spec_from(spec: &str, lat: f64, lon: f64) -> String {
    match split_suffix(spec) {
        (path, None, _) => format!("{path}{}", start_suffix(lat, lon)),
        _ => spec.to_string(),
    }
}

/// `…/root.json`, `…/grid.json` or `…/grid/latest`, each with an optional
/// `#ZONE`; `None` for anything else (a package).
pub fn source_of(spec: &str) -> Option<GridSource> {
    let (path, zone, start) = split_suffix(spec);
    let (dir, name) = match path.rfind(['/', '\\']) {
        Some(i) => (&path[..=i], &path[i + 1..]),
        None => ("", path),
    };
    let kind = match name {
        n if n == ocw_world::grid::root::ROOT_FILE => IndexKind::Root,
        n if n == ocw_world::grid::files::INDEX_FILE => IndexKind::Unsigned,
        n if n == ocw_world::grid::root::LATEST_FILE
            && dir.trim_end_matches(['/', '\\']).ends_with("grid") =>
        {
            IndexKind::Latest
        }
        n if dir
            .trim_end_matches(['/', '\\'])
            .ends_with(ocw_world::grid::earth::VERSIONS_DIR)
            && n.strip_suffix(".json")
                .and_then(ocw_world::grid::earth::EarthVersion::parse)
                .is_some() =>
        {
            IndexKind::EarthVersion
        }
        _ => return None,
    };
    let earth_version =
        (kind == IndexKind::EarthVersion).then(|| name.trim_end_matches(".json").to_string());
    Some(GridSource {
        dir: dir.to_string(),
        kind,
        zone,
        start,
        earth_version,
    })
}

/// The spec of the version `version` of the grid that `spec` names – the
/// same site and grid, that version's `root.json`, the zone kept (spec
/// 4.7.4 S-3e: a client joining a session on another version of the grid
/// rides the session's). `None` when `spec` is no hosted grid's version
/// (`…/grid/latest` or `…/grid/<version>/root.json`) or `version` is not
/// a version's name.
pub fn version_spec(spec: &str, version: &str) -> Option<String> {
    ocw_world::grid::root::check_version(version).ok()?;
    let src = source_of(spec)?;
    let grid_dir = match src.kind {
        IndexKind::Latest => src.dir.clone(),
        IndexKind::Root => {
            // `…/grid/<version>/` → `…/grid/`.
            let d = src.dir.trim_end_matches(['/', '\\']);
            let (parent, _) = d.rsplit_once(['/', '\\'])?;
            if !parent.ends_with("grid") {
                return None;
            }
            format!("{parent}/")
        }
        IndexKind::Unsigned | IndexKind::EarthVersion => return None,
    };
    let zone = src
        .zone
        .map(|z| format!("{ZONE_SEP}{z}"))
        .unwrap_or_default();
    Some(format!(
        "{grid_dir}{version}/{}{zone}",
        ocw_world::grid::root::ROOT_FILE
    ))
}

/// What a ride pinned when it started (spec 4.7.4 *One world version per
/// ride*): the version, its root manifest's hash and the checked indexes.
/// Everything the ride reads afterwards is checked against these – a
/// newer version found meanwhile (a moved `latest`) changes nothing until
/// the next ride opens it.
#[derive(Debug, Clone)]
pub struct GridVersion {
    pub version: String,
    /// The root manifest's SHA-256 (the version's identity; `None`: an
    /// unsigned `grid.json`).
    pub root_sha256: Option<ocw_world::manifest::Sha256Hash>,
    /// The identity of the index read: the root's hash, or the
    /// `grid.json`'s.
    pub index_sha256: ocw_world::manifest::Sha256Hash,
    pub trust: ocw_world::manifest::TrustStatus,
    /// The version's folder (ending in `/`).
    pub base_url: String,
    pub index: GridIndex,
    /// The far view's pyramid of the version (in the signed manifests).
    pub lod: Option<ocw_world::lod::index::LodIndex>,
    /// Opened from the device's kept copy (the site did not answer).
    pub offline: bool,
    /// An earth root's ride (spec 4.7.5 *E4c – built*): its pin, start and
    /// coverage; `None` for a per-region grid.
    pub earth: Option<earth::EarthRide>,
}

/// What the game server and the join info say about a grid world (spec
/// 4.7.4 S-3c, *The server's road graph*): the version, its root's hash,
/// the zone ridden and the graph blocks the session's graph is joined
/// from.
#[derive(Debug, Clone, PartialEq)]
pub struct GridWorldId {
    pub version: String,
    pub root_sha256: Option<ocw_world::manifest::Sha256Hash>,
    pub zone: String,
    /// Block name and the block file's SHA-256, in the order joined.
    pub blocks: Vec<(String, ocw_world::manifest::Sha256Hash)>,
    /// A version of the earth root (spec 4.7.5 *E4d – built*): `version`
    /// is the earth version, `root_sha256` its root file's.
    pub earth: bool,
    /// Where the earth was opened (degrees): which `blocks` the zone has
    /// follows from it.
    pub start: Option<(f64, f64)>,
}

impl GridWorldId {
    pub fn of(v: &GridVersion, zone: &ZoneEntry) -> Self {
        Self {
            version: v.version.clone(),
            root_sha256: v.root_sha256,
            zone: zone.zone.clone(),
            blocks: zone
                .blocks
                .iter()
                .map(|b| (b.name.clone(), b.sha256))
                .collect(),
            earth: v.earth.is_some(),
            start: v.earth.as_ref().map(|e| e.start),
        }
    }
}

/// How a root is checked.
#[derive(Debug, Clone)]
pub struct IndexParams {
    pub trust: ocw_world::manifest::TrustStore,
    pub now_unix_s: i64,
    /// Unsigned or untrusted roots and unsigned `grid.json`: refused, or
    /// loaded with a warning (local builds, the browser's unsigned switch).
    pub policy: ocw_world::manifest::UnsignedPolicy,
}

/// The kept copy's name of the pin of a root or `latest` URL: the root's
/// hash (and version) the last ride from it used, for an offline start.
pub fn pin_name(url: &str) -> String {
    format!("pin-{}", &sha256(url.as_bytes()).to_string()[..32])
}

async fn kept<S: super::ChunkStore>(
    keep: Option<&S>,
    sha: &ocw_world::manifest::Sha256Hash,
) -> Option<Vec<u8>> {
    let b = keep?.read(&sha.to_string()).await.ok()??;
    (sha256(&b) == *sha).then_some(b)
}

async fn put_kept<S: super::ChunkStore>(keep: Option<&S>, bytes: &[u8]) {
    if let Some(k) = keep {
        let _ = k.write(&sha256(bytes).to_string(), bytes).await;
    }
}

/// A version's root manifest as read (not yet checked).
struct RootRead {
    base_url: String,
    root_url: String,
    /// The `latest` URL read on the way (its pin is written with the
    /// root's).
    pins: Vec<String>,
    bytes: Vec<u8>,
    offline: bool,
}

/// Reads the root manifest `src` names: a `latest` first (the version it
/// names; offline the version the last ride pinned), then the version's
/// `root.json` (offline the kept copy of the last ride's).
async fn read_root<F: RangeFetch, S: super::ChunkStore>(
    fetch: &F,
    src: &GridSource,
    keep: Option<&S>,
) -> Result<RootRead, String> {
    use ocw_world::grid::root;
    // The root's URL (a `latest` names the version's folder).
    let mut offline = false;
    let (base_url, root_url, pins) = match src.kind {
        IndexKind::Latest => {
            let latest_url = src.url();
            match get_all(fetch, &latest_url).await {
                Ok(t) => {
                    let v = root::read_latest(&String::from_utf8_lossy(&t))?;
                    let base = format!("{}{v}/", src.dir);
                    let root_url = format!("{base}{}", root::ROOT_FILE);
                    (base, root_url, vec![latest_url])
                }
                Err(e) => {
                    // Offline: the version the last ride used.
                    let pin = match keep {
                        Some(k) => k.read(&pin_name(&latest_url)).await.ok().flatten(),
                        None => None,
                    };
                    let pin = pin.ok_or_else(|| format!("{e} (and no version kept here)"))?;
                    let text = String::from_utf8_lossy(&pin).to_string();
                    let v = text.split_whitespace().nth(1).unwrap_or_default();
                    root::check_version(v)?;
                    let base = format!("{}{v}/", src.dir);
                    let root_url = format!("{base}{}", root::ROOT_FILE);
                    (base, root_url, vec![latest_url])
                }
            }
        }
        _ => (src.dir.clone(), src.url(), Vec::new()),
    };
    let root_bytes = match get_all(fetch, &root_url).await {
        Ok(b) => b,
        Err(e) => {
            let pinned = match keep {
                Some(k) => k.read(&pin_name(&root_url)).await.ok().flatten(),
                None => None,
            };
            let sha = pinned
                .and_then(|p| {
                    let t = String::from_utf8_lossy(&p).to_string();
                    ocw_world::manifest::Hex::<32>::parse(t.split_whitespace().next()?).ok()
                })
                .ok_or_else(|| format!("{e} (and no root manifest kept here)"))?;
            offline = true;
            kept(keep, &sha)
                .await
                .ok_or_else(|| format!("{e} (the kept root manifest is gone or damaged)"))?
        }
    };
    Ok(RootRead {
        base_url,
        root_url,
        pins,
        bytes: root_bytes,
        offline,
    })
}

/// The route list of the zone a grid spec names, from its signed root
/// alone (spec 4.7.4 *The route list in the root*): no block manifest and
/// no graph block is fetched. The root is checked as [`open_index`] checks
/// it and kept in `keep` with its pin, so a ride opens it later offline.
#[derive(Debug, Clone, PartialEq)]
pub struct RootRoutes {
    pub version: String,
    pub root_sha256: ocw_world::manifest::Sha256Hash,
    /// The zone ("32N") and its world's name.
    pub zone: String,
    pub name: String,
    /// The world id ([`world_id_of`]).
    pub world_id: String,
    pub routes: Vec<ocw_world::grid::routes::ZoneRoute>,
}

/// Reads [`RootRoutes`] of `spec` (`…/root.json[#ZONE]`, `…/grid/latest`).
pub async fn root_routes<F: RangeFetch, S: super::ChunkStore>(
    fetch: &F,
    spec: &str,
    params: &IndexParams,
    keep: Option<&S>,
) -> Result<RootRoutes, String> {
    use ocw_world::grid::root;
    let src = source_of(spec).ok_or_else(|| format!("{spec}: not a grid version"))?;
    if src.kind == IndexKind::Unsigned {
        return Err(format!("{spec}: an unsigned grid has no root manifest"));
    }
    let read = read_root(fetch, &src, keep).await?;
    if src.kind == IndexKind::EarthVersion || earth::is_earth_root(&read.bytes) {
        let opened = ocw_world::grid::earth::open_earth(
            &read.bytes,
            &params.trust,
            params.now_unix_s,
            params.policy,
        )
        .map_err(|e| format!("{}: {e}", read.root_url))?;
        let r = earth::earth_root_routes(&opened, src.start)?;
        if let Some(k) = keep {
            put_kept(keep, &read.bytes).await;
            let pin = format!("{} {}", opened.sha256, opened.root.version);
            let _ = k.write(&pin_name(&read.root_url), pin.as_bytes()).await;
        }
        return Ok(r);
    }
    let opened = root::open_root(&read.bytes, &params.trust, params.now_unix_s, params.policy)
        .map_err(|e| format!("{}: {e}", read.root_url))?;
    let zones = &opened.root.zones;
    let z = match &src.zone {
        Some(want) => zones
            .iter()
            .find(|z| &z.zone == want)
            .ok_or_else(|| format!("the grid has no zone {want}"))?,
        None => zones.first().ok_or("the grid has no zones")?,
    };
    if let Some(k) = keep {
        put_kept(keep, &read.bytes).await;
        let pin = format!("{} {}", opened.sha256, opened.root.version);
        for url in read.pins.iter().chain(std::iter::once(&read.root_url)) {
            let _ = k.write(&pin_name(url), pin.as_bytes()).await;
        }
    }
    let world_id = ocw_world::grid::world_id(&ocw_world::grid::GridWorldName {
        zone: &z.zone,
        name: &z.name,
        version: &opened.root.version,
        root_sha256: Some(&opened.sha256.to_string()),
    });
    Ok(RootRoutes {
        version: opened.root.version.clone(),
        root_sha256: opened.sha256,
        zone: z.zone.clone(),
        name: z.name.clone(),
        world_id,
        routes: z.routes.clone(),
    })
}

/// Opens the index of the grid version `spec` names (spec 4.7.4 S-3c):
/// - `root.json`: the root manifest's signature checked against
///   `params.trust`, then each block manifest checked against its hash in
///   the root, then the grid's and the pyramid's indexes from them – every
///   file the ride reads later is checked against its hash there;
/// - `grid/latest`: the version it names, pinned for this ride;
/// - `grid.json`: S-3a's unsigned index (only under the unsigned switch).
///
/// `keep` (the device's chunk store) gets the root, the block manifests
/// and the pin, so the next ride starts offline from them (the signature
/// checked again); the content-addressed manifests are read from it before
/// the network.
pub async fn open_index<F: RangeFetch, S: super::ChunkStore>(
    fetch: &F,
    spec: &str,
    params: &IndexParams,
    keep: Option<&S>,
) -> Result<GridVersion, String> {
    open_index_expecting(fetch, spec, params, keep, None).await
}

/// [`open_index`] for a ride that must have the root manifest whose
/// SHA-256 is `expect` (the session's version, spec 4.7.4 S-3e): another
/// root is refused before its signature, manifests or files are used.
pub async fn open_index_expecting<F: RangeFetch, S: super::ChunkStore>(
    fetch: &F,
    spec: &str,
    params: &IndexParams,
    keep: Option<&S>,
    expect: Option<ocw_world::manifest::Sha256Hash>,
) -> Result<GridVersion, String> {
    use ocw_world::grid::root;
    let src = source_of(spec).ok_or_else(|| format!("{spec}: not a grid version"))?;
    if src.kind == IndexKind::Unsigned {
        let index_url = src.url();
        let text = get_all(fetch, &index_url).await?;
        let index = GridIndex::parse(&String::from_utf8_lossy(&text))?;
        let trust = ocw_world::manifest::apply_policy(
            Err(ocw_world::manifest::VerifyError::Unsigned),
            params.policy,
        )
        .map_err(|e| format!("{index_url}: {e}"))?;
        return Ok(GridVersion {
            version: index.version.clone(),
            root_sha256: None,
            index_sha256: index_hash(&text),
            trust,
            base_url: src.dir.clone(),
            index,
            lod: None,
            offline: false,
            earth: None,
        });
    }
    let RootRead {
        base_url,
        root_url,
        pins,
        bytes: root_bytes,
        offline,
    } = read_root(fetch, &src, keep).await?;
    if src.kind == IndexKind::EarthVersion || earth::is_earth_root(&root_bytes) {
        return earth::open_earth_index(
            fetch,
            &src,
            earth::RootRead {
                root_url,
                bytes: root_bytes,
                offline,
            },
            params,
            keep,
            expect,
        )
        .await;
    }
    if let Some(want) = expect
        && sha256(&root_bytes) != want
    {
        return Err(format!(
            "{root_url}: not the session's world version (its root is {}…, the session rides {}…)",
            &sha256(&root_bytes).to_string()[..12],
            &want.to_string()[..12]
        ));
    }
    let opened = root::open_root(&root_bytes, &params.trust, params.now_unix_s, params.policy)
        .map_err(|e| format!("{root_url}: {e}"))?;
    let mut manifests = Vec::with_capacity(opened.root.manifests.len());
    for r in &opened.root.manifests {
        let bytes = match kept(keep, &r.sha256).await {
            Some(b) => b,
            None => {
                let b = get_all(fetch, &format!("{base_url}{}", r.path)).await?;
                put_kept(keep, &b).await;
                b
            }
        };
        manifests.push(opened.manifest(r, &bytes)?);
    }
    let ix = opened.index(&manifests)?;
    if let Some(k) = keep {
        put_kept(keep, &root_bytes).await;
        let pin = format!("{} {}", opened.sha256, opened.root.version);
        for url in pins.iter().chain(std::iter::once(&root_url)) {
            let _ = k.write(&pin_name(url), pin.as_bytes()).await;
        }
    }
    let index = ix.grid.unwrap_or_else(|| GridIndex {
        format: ocw_world::grid::files::INDEX_FORMAT,
        version: opened.root.version.clone(),
        source: opened.root.source.clone(),
        zones: Vec::new(),
    });
    Ok(GridVersion {
        version: opened.root.version.clone(),
        root_sha256: Some(opened.sha256),
        index_sha256: opened.sha256,
        trust: opened.trust,
        base_url,
        index,
        lod: ix.lod,
        offline,
        earth: None,
    })
}

/// A grid zone opened over a [`RangeFetch`]: its base joined from the
/// blocks, ready for [`super::driver::StreamDriver::with_known_base`]
/// over [`GridOpened::fetch`].
pub struct GridOpened {
    pub base: super::driver::StreamBase,
    pub layout: std::sync::Arc<GridLayout>,
    /// The version's folder URL (ending in `/`).
    pub base_url: String,
    pub whole_graph: bool,
    pub zone: ZoneEntry,
    /// The version this ride pinned (its root, the checked indexes).
    pub version: GridVersion,
}

impl GridOpened {
    /// What the server and the join info say about this world.
    pub fn world_id(&self) -> GridWorldId {
        GridWorldId::of(&self.version, &self.zone)
    }

    /// The fetch the driver uses: the virtual package file over `inner`.
    pub fn fetch<F>(&self, inner: F) -> GridFetch<F> {
        GridFetch {
            inner,
            base: self.base_url.clone(),
            file_url: self.base.file_url.clone(),
            manifest_url: format!("{}{}", self.base_url, super::MANIFEST_FILE),
            manifest: self.base.manifest.clone(),
            layout: self.layout.clone(),
        }
    }
}

/// The refusal of a block over [`super::MAX_BLOCK_BYTES`].
fn block_too_large(path: &str, size: u64) -> String {
    format!(
        "{path}: block of {} MB is over the {} MB limit",
        size.div_ceil(1 << 20),
        super::MAX_BLOCK_BYTES >> 20
    )
}

/// Tries per part before the block fails (each try has the transport's own
/// back-off).
const PART_TRIES: u32 = 3;

/// One graph block of `size` bytes: over [`super::BLOCK_PARTS_OVER`] in
/// parts of [`super::BLOCK_PART_BYTES`] with range requests – each part
/// tried again on its own, so a broken connection resumes at the last
/// complete part – else, or when the server does not answer ranges with
/// 206, whole under the [`super::MAX_BLOCK_BYTES`] cap. The caller checks
/// the whole block against its SHA-256; nothing here is trusted.
pub async fn get_block<F: RangeFetch>(fetch: &F, url: &str, size: u64) -> Result<Vec<u8>, String> {
    if size <= super::BLOCK_PARTS_OVER {
        fetch.sized(url, size);
        return get_all(fetch, url).await;
    }
    let mut out = Vec::with_capacity(size as usize);
    while (out.len() as u64) < size {
        let from = out.len() as u64;
        let range = from..(from + super::BLOCK_PART_BYTES).min(size);
        let want = range.end - range.start;
        let mut last = String::new();
        let mut part = None;
        for _ in 0..PART_TRIES {
            match fetch.get(url, Some(range.clone())).await {
                Ok(r) if r.status == 206 && r.body.len() as u64 == want => {
                    part = Some(r.body);
                    break;
                }
                Ok(r) if r.status == 200 || r.status == 416 => {
                    // No ranges here: the whole block, under the cap.
                    if from == 0 {
                        return get_all(fetch, url).await;
                    }
                    last = format!("{url}: the server stopped answering ranges");
                }
                Ok(r) => {
                    last = format!(
                        "{url}: part {from}..{}: HTTP status {} with {} bytes",
                        range.end,
                        r.status,
                        r.body.len()
                    )
                }
                Err(e) => {
                    if from == 0 && e.contains("changed") {
                        // A transport that refuses a whole file for a range.
                        return get_all(fetch, url).await;
                    }
                    last = e;
                }
            }
        }
        match part {
            Some(b) => out.extend(b),
            None => return Err(last),
        }
    }
    Ok(out)
}

/// [`get_block`] checked against `sha`; a block that does not match (a
/// part damaged on the way) is fetched once more. `None`: that one does not
/// match either.
async fn get_block_checked<F: RangeFetch>(
    fetch: &F,
    url: &str,
    size: u64,
    sha: &ocw_world::manifest::Sha256Hash,
) -> Result<Option<Vec<u8>>, String> {
    for _ in 0..2 {
        let bytes = get_block(fetch, url, size).await?;
        if bytes.len() as u64 == size && sha256(&bytes) == *sha {
            return Ok(Some(bytes));
        }
    }
    Ok(None)
}

async fn get_all<F: RangeFetch>(fetch: &F, url: &str) -> Result<Vec<u8>, String> {
    let r = fetch.get(url, None).await?;
    if r.status != 200 {
        return Err(format!("{url}: HTTP status {}", r.status));
    }
    Ok(r.body)
}

/// Opens zone `spec`'s grid (`…/root.json`, `…/grid/latest` or the
/// unsigned `…/grid.json`, each with `[#ZONE]`) through `fetch`: the index
/// ([`open_index`]: the signed root and its block manifests checked), then
/// the zone's blocks – each checked against its SHA-256 there, read from
/// `keep` first and kept there – joined into the base.
pub async fn open_base<F: RangeFetch, S: super::ChunkStore>(
    fetch: &F,
    spec: &str,
    params: &IndexParams,
    keep: Option<&S>,
) -> Result<GridOpened, String> {
    open_base_expecting(fetch, spec, params, keep, None, &mut |_| {}).await
}

/// [`open_base`] pinned to the root manifest with the SHA-256 `expect`
/// ([`open_index_expecting`]).
pub async fn open_base_expecting<F: RangeFetch, S: super::ChunkStore>(
    fetch: &F,
    spec: &str,
    params: &IndexParams,
    keep: Option<&S>,
    expect: Option<ocw_world::manifest::Sha256Hash>,
    on_block: &mut dyn FnMut(&BlockProgress),
) -> Result<GridOpened, String> {
    open_base_with_part(fetch, spec, params, keep, expect, on_block, false)
        .await
        .map(|(o, _)| o)
}

/// [`open_base_expecting`], also giving back the zone's graph part for
/// `OCWBLK03` blocks when `keep_part` (spec 4.7.5 E2: the game server's
/// block feed drops blocks from it).
pub async fn open_base_with_part<F: RangeFetch, S: super::ChunkStore>(
    fetch: &F,
    spec: &str,
    params: &IndexParams,
    keep: Option<&S>,
    expect: Option<ocw_world::manifest::Sha256Hash>,
    on_block: &mut dyn FnMut(&BlockProgress),
    keep_part: bool,
) -> Result<(GridOpened, Option<ocw_world::grid::part::GraphPart>), String> {
    let src = source_of(spec).ok_or_else(|| format!("{spec}: not a grid version"))?;
    let version = open_index_expecting(fetch, spec, params, keep, expect).await?;
    let zone = pick_zone(&version.index, src.zone.as_deref())?.clone();
    open_whole(fetch, version, zone, keep, on_block, keep_part).await
}

/// Every graph block of `zone` joined (the opened `version`).
async fn open_whole<F: RangeFetch, S: super::ChunkStore>(
    fetch: &F,
    version: GridVersion,
    zone: ZoneEntry,
    keep: Option<&S>,
    on_block: &mut dyn FnMut(&BlockProgress),
    keep_part: bool,
) -> Result<(GridOpened, Option<ocw_world::grid::part::GraphPart>), String> {
    let base_url = version.base_url.clone();
    // `OCWBLK03` blocks are joined one at a time, each file dropped before
    // the next; the older formats need them all.
    let mut keyed: Option<ocw_world::grid::assemble::KeyedZone<'_>> = None;
    let mut blocks = Vec::new();
    let mut done = BlockProgress::of(&zone, (0..zone.blocks.len()).collect());
    on_block(&done);
    for b in &zone.blocks {
        let (bytes, cached) =
            fetch_block(fetch, &base_url, b, keep, version.root_sha256.is_some()).await?;
        done.count(bytes.len() as u64, cached);
        on_block(&done);
        if done.done == 1 && bytes.starts_with(ocw_world::grid::files::BLOCK_MAGIC) {
            keyed = Some(ocw_world::grid::assemble::KeyedZone::new(
                &zone,
                ROAD_TRAFFIC,
            )?);
        }
        match keyed.as_mut() {
            Some(z) => z.push(&bytes)?,
            None => blocks.push(bytes),
        }
    }
    let (a, part) = match keyed {
        Some(z) => {
            let (a, part) = z.finish()?;
            (a, keep_part.then_some(part))
        }
        None => ocw_world::grid::assemble::assemble_with_part(&zone, &blocks, keep_part)?,
    };
    drop(blocks);
    let file_name = format!("grid-{}.ocwgrid", zone.zone.to_ascii_lowercase());
    let layout = std::sync::Arc::new(GridLayout::new(
        &zone,
        &file_name,
        version.index_sha256,
        a.details_in_tiles,
    )?);
    let manifest = layout.manifest(&zone, &version.version)?;
    Ok((
        GridOpened {
            base: super::driver::StreamBase {
                package: a.package,
                manifest,
                trust: version.trust.clone(),
                file: layout.entry.clone(),
                file_url: format!("{base_url}{file_name}"),
            },
            layout,
            base_url,
            whole_graph: a.whole_graph,
            zone,
            version,
        },
        part,
    ))
}

/// How far the graph blocks of a grid load are (the loading screen, spec
/// 4.7.4 *The browser's lean grid ride*: the rider sees what the load
/// really does).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct BlockProgress {
    /// The zone's display name ("Black Forest (north)").
    pub name: String,
    /// The zone's blocks and tiles.
    pub zone_blocks: usize,
    pub zone_tiles: usize,
    /// The blocks this load fetches (their places in the zone's list) and
    /// their bytes.
    pub wanted: Vec<usize>,
    pub wanted_bytes: u64,
    /// Fetched (or read from the device) so far …
    pub done: usize,
    pub done_bytes: u64,
    /// … of them read from the device's store (OPFS, the disk cache).
    pub cached: usize,
    /// The zone's route list from the signed root (spec 4.7.4 *The route
    /// list in the root*): known with the first call, before any block is
    /// fetched.
    pub routes: std::sync::Arc<Vec<ocw_world::grid::routes::ZoneRoute>>,
}

impl BlockProgress {
    pub fn of(zone: &ZoneEntry, wanted: Vec<usize>) -> Self {
        Self {
            name: if zone.name.is_empty() {
                zone.zone.clone()
            } else {
                zone.name.clone()
            },
            zone_blocks: zone.blocks.len(),
            zone_tiles: zone.tiles.len(),
            wanted_bytes: wanted.iter().map(|&i| zone.blocks[i].size).sum(),
            wanted,
            done: 0,
            done_bytes: 0,
            cached: 0,
            routes: std::sync::Arc::new(zone.routes.clone()),
        }
    }

    fn count(&mut self, bytes: u64, cached: bool) {
        self.done += 1;
        self.done_bytes += bytes;
        self.cached += usize::from(cached);
    }

    /// The loading screen's line, in both apps: "Black Forest (north):
    /// map blocks 12 of 42, 180 of 760 MB (30 from cache)".
    pub fn line(&self) -> String {
        let total = self.wanted_bytes as f64 / 1e6;
        let done = self.done_bytes as f64 / 1e6;
        let bytes = if total >= 10.0 {
            format!("{done:.0} of {total:.0} MB")
        } else if total >= 1.0 {
            format!("{done:.1} of {total:.1} MB")
        } else {
            format!(
                "{} of {}",
                super::progress::mb(self.done_bytes),
                super::progress::mb(self.wanted_bytes)
            )
        };
        format!(
            "{}: map blocks {} of {}, {bytes} ({} from cache)",
            self.name,
            self.done,
            self.wanted.len(),
            self.cached
        )
    }
}

/// Graph block `b` of the version at `base_url`: from `keep` (by its
/// SHA-256; `true` with the bytes) or over `fetch` (in parts for a big
/// one), checked against its SHA-256 in the version's block manifest
/// (`signed`) or index, and kept.
pub async fn fetch_block<F: RangeFetch, S: super::ChunkStore>(
    fetch: &F,
    base_url: &str,
    b: &ocw_world::grid::files::BlockEntry,
    keep: Option<&S>,
    signed: bool,
) -> Result<(Vec<u8>, bool), String> {
    if let Some(k) = kept(keep, &b.sha256).await {
        return Ok((k, true));
    }
    if b.size > super::MAX_BLOCK_BYTES {
        return Err(block_too_large(&b.path, b.size));
    }
    let url = format!("{base_url}{}", b.path);
    // Hashed once: the browser hashes on the page's thread, and the first
    // blocks were hashed three times over (2026-12-26).
    let Some(bytes) = get_block_checked(fetch, &url, b.size, &b.sha256).await? else {
        return Err(format!(
            "{}: does not match its SHA-256 in the {}",
            b.path,
            if signed {
                "block manifest"
            } else {
                "grid index"
            }
        ));
    };
    if let Some(k) = keep {
        let _ = k.write(&b.sha256.to_string(), &bytes).await;
    }
    Ok((bytes, false))
}

/// The blocks a lean ride loads at its start: within this distance (m)
/// of its start place (spec 4.7.4 *The browser's lean grid ride*).
pub const LEAN_START_REACH_M: f64 = 1500.0;
/// While riding: the blocks within this distance of the rider are
/// fetched (a block is 8 km – 16 km on older grids: the rider is
/// minutes from its border).
pub const LEAN_GROW_REACH_M: f64 = 4000.0;

/// The blocks of `zone` whose square lies within `reach_m` of `at`
/// (package metres), nearest first; never none – the nearest block when
/// none is that close.
pub fn blocks_near(zone: &ZoneEntry, at: [f64; 2], reach_m: f64) -> Result<Vec<usize>, String> {
    let frame = zone.frame()?;
    let mut d: Vec<(f64, usize)> = zone
        .blocks
        .iter()
        .enumerate()
        .map(|(i, b)| {
            let g = ocw_world::grid::GridBlock::parse(&b.name)
                .ok_or_else(|| format!("{}: not a block", b.name))?;
            let (lo, hi) = g.rect_in(&frame);
            let dx = (lo[0] - at[0]).max(at[0] - hi[0]).max(0.0);
            let dz = (lo[1] - at[1]).max(at[1] - hi[1]).max(0.0);
            Ok((dx.hypot(dz), i))
        })
        .collect::<Result<_, String>>()?;
    d.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    let near: Vec<usize> = d
        .iter()
        .filter(|(m, _)| *m <= reach_m)
        .map(|(_, i)| *i)
        .collect();
    Ok(if near.is_empty() {
        d.first().map(|(_, i)| vec![*i]).unwrap_or_default()
    } else {
        near
    })
}

/// What a lean grid ride keeps of its zone to load the next blocks (spec
/// 4.7.4 *The browser's lean grid ride*).
#[derive(Debug, Clone)]
pub struct LeanZone {
    pub zone: ZoneEntry,
    /// The version's folder URL (ending in `/`).
    pub base_url: String,
    /// The version is signed (its blocks are checked against the block
    /// manifests).
    pub signed: bool,
}

/// Whether the graph blocks' road traffic data is read: the browser shows
/// no road traffic (spec 14 Phase 18 Q9 (b)) and spares the memory, as it
/// skips a package's `TRFC`.
const ROAD_TRAFFIC: bool = !cfg!(target_arch = "wasm32");

impl LeanZone {
    /// Without the zone's tiles and routes: the next blocks need its frame
    /// and its blocks only, and a zone lists thousands of tiles (each copy
    /// 2.5 MB in the Black Forest, spec 10G *Where a phone's memory goes*).
    pub fn blocks_only(mut self) -> Self {
        self.zone.tiles = Vec::new();
        self.zone.routes = Vec::new();
        self
    }

    /// The blocks within [`LEAN_GROW_REACH_M`] of `at` that `part` does
    /// not hold (places in the zone's list), nearest first.
    pub fn wanted(&self, part: &ocw_world::grid::part::GraphPart, at: [f64; 2]) -> Vec<usize> {
        blocks_near(&self.zone, at, LEAN_GROW_REACH_M)
            .unwrap_or_default()
            .into_iter()
            .filter(|&i| {
                ocw_world::grid::GridBlock::parse(&self.zone.blocks[i].name)
                    .is_some_and(|b| !part.has(&b))
            })
            .collect()
    }

    /// The zone's blocks, in the zone's list order (`None` for a name
    /// that is not a block).
    pub fn grid_blocks(&self) -> Vec<Option<ocw_world::grid::GridBlock>> {
        self.zone
            .blocks
            .iter()
            .map(|b| ocw_world::grid::GridBlock::parse(&b.name))
            .collect()
    }

    /// The blocks to fetch (places in the zone's list, nearest to a rider
    /// first) and to drop now (spec 4.7.5 E2, [`ocw_world::grid::feed`]):
    /// `asked` the places asked for and not come yet (held already for
    /// the rules), `riders` where the riders are, `ahead` the route
    /// corridor ahead, `pinned` the blocks the ride's paths are on.
    #[allow(clippy::too_many_arguments)]
    pub fn plan(
        &self,
        feed: &mut ocw_world::grid::feed::BlockFeed,
        now_s: f64,
        part: &ocw_world::grid::part::GraphPart,
        asked: &BTreeSet<usize>,
        riders: &[[f64; 2]],
        ahead: &[[f64; 2]],
        pinned: &BTreeSet<ocw_world::grid::GridBlock>,
    ) -> (Vec<usize>, Vec<ocw_world::grid::GridBlock>) {
        let Ok(frame) = self.zone.frame() else {
            return Default::default();
        };
        let names = self.grid_blocks();
        let zone: Vec<ocw_world::grid::GridBlock> = names.iter().flatten().copied().collect();
        let mut held = part.blocks().clone();
        held.extend(
            asked
                .iter()
                .filter_map(|&i| names.get(i).copied().flatten()),
        );
        let plan = feed.plan(now_s, &frame, &zone, &held, riders, ahead, pinned);
        let want = plan
            .want
            .iter()
            .filter_map(|b| names.iter().position(|n| n.as_ref() == Some(b)))
            .collect();
        // Only blocks the part holds are dropped (one asked for stays
        // asked for).
        let drop = plan.drop.into_iter().filter(|b| part.has(b)).collect();
        (want, drop)
    }

    /// Reads fetched blocks for [`ocw_world::grid::assemble::grow_part`].
    pub fn read(
        &self,
        blocks: &[Vec<u8>],
    ) -> Result<Vec<ocw_world::grid::assemble::PartBlock>, String> {
        blocks.iter().map(|b| self.read_one(b)).collect()
    }

    /// [`Self::read`] of one block.
    pub fn read_one(&self, block: &[u8]) -> Result<ocw_world::grid::assemble::PartBlock, String> {
        ocw_world::grid::assemble::read_part_block_with(&self.zone, block, ROAD_TRAFFIC)
    }
}

/// The middle of a zone's tiles (package metres): where a lean open
/// without a start place looks first (OCW Studio's camera, spec 14 Phase
/// 16 *Built (streamed grids)*).
pub fn zone_middle(zone: &ZoneEntry) -> Result<[f64; 2], String> {
    let keys = zone.tile_keys()?;
    let size = f64::from(zone.tile_size_m);
    let (mut lo, mut hi) = ([i32::MAX; 2], [i32::MIN; 2]);
    for k in keys.keys() {
        lo = [lo[0].min(k.x), lo[1].min(k.z)];
        hi = [hi[0].max(k.x), hi[1].max(k.z)];
    }
    if lo[0] > hi[0] {
        return Err(format!("zone {}: no tiles", zone.zone));
    }
    Ok([
        f64::from(lo[0] + hi[0] + 1) * 0.5 * size,
        f64::from(lo[1] + hi[1] + 1) * 0.5 * size,
    ])
}

/// A grid zone opened lean (spec 4.7.4 *The browser's lean grid ride*):
/// the signed root and block manifests as [`open_base`] checks them, then
/// only the graph blocks within [`LEAN_START_REACH_M`] of `near` (`None`:
/// the middle of the zone's tiles, [`zone_middle`]), joined
/// into a part of the zone's graph with the whole graph's numbering
/// ([`ocw_world::grid::part::GraphPart`]); the tiles stream as for
/// [`open_base`]. The ride loads the next blocks as the rider nears them
/// ([`LeanZone::wanted`], [`fetch_block`]).
#[allow(clippy::too_many_arguments)]
pub async fn open_lean<F: RangeFetch, S: super::ChunkStore>(
    fetch: &F,
    spec: &str,
    params: &IndexParams,
    keep: Option<&S>,
    expect: Option<ocw_world::manifest::Sha256Hash>,
    near: Option<[f64; 2]>,
    on_block: &mut dyn FnMut(&BlockProgress),
) -> Result<(GridOpened, LeanZone, ocw_world::grid::part::GraphPart), String> {
    let at = match near {
        Some(p) => LeanAt::Local(p),
        None => LeanAt::Middle,
    };
    open_lean_at(
        fetch,
        spec,
        params,
        keep,
        expect,
        at,
        LEAN_START_REACH_M,
        on_block,
    )
    .await
}

/// Where a lean open loads its first graph blocks (spec 4.7.5 E2 part 2:
/// the start place before the load).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum LeanAt {
    /// The middle of the zone's tiles ([`zone_middle`]).
    Middle,
    /// A place in the zone's metres (x, z): `--start X,Z`, a globe pick.
    Local([f64; 2]),
    /// A place by latitude and longitude (a room's `start`).
    LatLon(f64, f64),
}

impl LeanAt {
    /// The place in `zone`'s metres.
    pub fn in_zone(&self, zone: &ZoneEntry) -> Result<[f64; 2], String> {
        match *self {
            Self::Middle => zone_middle(zone),
            Self::Local(p) => Ok(p),
            Self::LatLon(lat, lon) => Ok(zone.frame()?.project(lat, lon)),
        }
    }
}

/// [`open_lean`] with the first blocks within `reach_m` of `at` (the
/// desktop and the game server load the blocks within the feed's keep
/// reach, 4 km, spec 4.7.5 E2 part 2).
#[allow(clippy::too_many_arguments)]
pub async fn open_lean_at<F: RangeFetch, S: super::ChunkStore>(
    fetch: &F,
    spec: &str,
    params: &IndexParams,
    keep: Option<&S>,
    expect: Option<ocw_world::manifest::Sha256Hash>,
    at: LeanAt,
    reach_m: f64,
    on_block: &mut dyn FnMut(&BlockProgress),
) -> Result<(GridOpened, LeanZone, ocw_world::grid::part::GraphPart), String> {
    open_lean_around(fetch, spec, params, keep, expect, &[at], reach_m, on_block).await
}

/// [`open_lean_at`] round several places (a shared ride's start and the
/// place the rider picked, spec 4.7.5 *A start picked in a room*).
#[allow(clippy::too_many_arguments)]
pub async fn open_lean_around<F: RangeFetch, S: super::ChunkStore>(
    fetch: &F,
    spec: &str,
    params: &IndexParams,
    keep: Option<&S>,
    expect: Option<ocw_world::manifest::Sha256Hash>,
    places: &[LeanAt],
    reach_m: f64,
    on_block: &mut dyn FnMut(&BlockProgress),
) -> Result<(GridOpened, LeanZone, ocw_world::grid::part::GraphPart), String> {
    let src = source_of(spec).ok_or_else(|| format!("{spec}: not a grid version"))?;
    let version = open_index_expecting(fetch, spec, params, keep, expect).await?;
    let zone = pick_zone(&version.index, src.zone.as_deref())?.clone();
    open_zone_around(fetch, version, zone, keep, places, reach_m, on_block).await
}

/// [`open_lean_around`] in `zone` of the version read.
async fn open_zone_around<F: RangeFetch, S: super::ChunkStore>(
    fetch: &F,
    version: GridVersion,
    zone: ZoneEntry,
    keep: Option<&S>,
    places: &[LeanAt],
    reach_m: f64,
    on_block: &mut dyn FnMut(&BlockProgress),
) -> Result<(GridOpened, LeanZone, ocw_world::grid::part::GraphPart), String> {
    let base_url = version.base_url.clone();
    // An earth ride without a place: its start (spec 4.7.5 *E4c – built*).
    let mut want = Vec::new();
    for at in places {
        let at = match (*at, &version.earth) {
            (LeanAt::Middle, Some(e)) => LeanAt::LatLon(e.start.0, e.start.1),
            (a, _) => a,
        };
        for i in blocks_near(&zone, at.in_zone(&zone)?, reach_m)? {
            if !want.contains(&i) {
                want.push(i);
            }
        }
    }
    let mut done = BlockProgress::of(&zone, want.clone());
    on_block(&done);
    let lean = LeanZone {
        zone: zone.clone(),
        base_url: base_url.clone(),
        signed: version.root_sha256.is_some(),
    };
    // Each block joined as it comes: its file goes before the next (spec
    // 10G *Where a phone's memory goes*).
    let mut roads = ocw_world::grid::assemble::LeanBase::new(&zone);
    for &i in &want {
        let (b, cached) = fetch_block(fetch, &base_url, &zone.blocks[i], keep, lean.signed).await?;
        done.count(b.len() as u64, cached);
        on_block(&done);
        roads.push(lean.read_one(&b)?)?;
    }
    lean_opened(version, lean, roads)
}

/// The opened lean ride on the blocks of `roads`.
fn lean_opened(
    version: GridVersion,
    lean: LeanZone,
    roads: ocw_world::grid::assemble::LeanBase<'_>,
) -> Result<(GridOpened, LeanZone, ocw_world::grid::part::GraphPart), String> {
    let (zone, base_url) = (lean.zone.clone(), lean.base_url.clone());
    let (package, part, _) = roads.finish()?;
    let file_name = format!("grid-{}.ocwgrid", zone.zone.to_ascii_lowercase());
    let layout = std::sync::Arc::new(GridLayout::new(
        &zone,
        &file_name,
        version.index_sha256,
        true,
    )?);
    let manifest = layout.manifest(&zone, &version.version)?;
    Ok((
        GridOpened {
            base: super::driver::StreamBase {
                package,
                manifest,
                trust: version.trust.clone(),
                file: layout.entry.clone(),
                file_url: format!("{base_url}{file_name}"),
            },
            layout,
            base_url,
            whole_graph: false,
            zone,
            version,
        },
        lean,
        part,
    ))
}

pub mod earth;
pub mod gpx;
pub mod route_line;
pub mod route_open;

#[cfg(test)]
mod signed_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use std::ops::Range;

    #[test]
    fn grid_urls() {
        assert!(is_grid_url("https://example.invalid/g/v1/grid.json"));
        assert!(is_grid_url("worlds/g/grid.json#31N"));
        assert!(!is_grid_url("worlds/g/manifest.json"));
        assert!(!is_grid_url("test/mini@3"));
        // A page's `world=…/grid.json#31N` is a URL, not a package id.
        assert_eq!(
            super::super::WorldRef::parse("worlds/g/grid.json#31N", "worlds/"),
            Ok(super::super::WorldRef::Manifest(
                "worlds/g/grid.json#31N".into()
            ))
        );
    }

    #[test]
    fn grid_specs() {
        assert_eq!(split_spec("/w/grid"), ("/w/grid".into(), None));
        assert_eq!(split_spec("/w/grid/grid.json"), ("/w/grid".into(), None));
        assert_eq!(
            split_spec("/w/grid/grid.json#31N"),
            ("/w/grid".into(), Some("31N".into()))
        );
        assert_eq!(
            split_spec("/w/grid#32N"),
            ("/w/grid".into(), Some("32N".into()))
        );
        assert_eq!(split_spec("grid.json"), (".".into(), None));
        // Not a zone: part of the path.
        assert_eq!(split_spec("/w/a#b"), ("/w/a#b".into(), None));
    }

    #[test]
    fn a_block_over_the_limit_is_refused_by_name() {
        let e = block_too_large("blocks/b.ocwblock", (64 << 20) + 1);
        assert!(
            e.contains("blocks/b.ocwblock") && e.contains("65 MB") && e.contains("64 MB limit"),
            "{e}"
        );
    }

    use super::super::cache::ready;
    use super::super::load::MemoryFetch;

    const URL: &str = "https://files.invalid/g/v1/blocks/b.ocwblock";

    fn block(mb: usize) -> Vec<u8> {
        (0..mb << 20).map(|i| (i * 31 % 251) as u8).collect()
    }

    fn served(data: &[u8]) -> MemoryFetch {
        MemoryFetch::with([(URL.to_string(), data.to_vec())])
    }

    #[test]
    fn a_big_block_comes_in_parts() {
        let data = block(30);
        let f = served(&data);
        let got = ready(get_block(&f, URL, data.len() as u64)).unwrap();
        assert!(got == data);
        let reqs = f.requests();
        assert_eq!(reqs.len(), 8, "30 MB in parts of 4 MB");
        assert!(
            reqs.iter()
                .all(|(_, r)| r.as_ref().is_some_and(|r| r.end - r.start <= 4 << 20))
        );
        // A small block is one whole request.
        let small = block(2);
        let f = served(&small);
        ready(get_block(&f, URL, small.len() as u64)).unwrap();
        assert_eq!(f.requests(), vec![(URL.to_string(), None)]);
    }

    /// Fails the n-th request once, answers the others from `inner`.
    struct Cut {
        inner: MemoryFetch,
        n: std::sync::atomic::AtomicU32,
        cut_at: u32,
    }
    impl RangeFetch for Cut {
        async fn get(&self, url: &str, range: Option<Range<u64>>) -> Result<HttpResponse, String> {
            let k = self.n.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            if k == self.cut_at {
                return Err("connection reset".into());
            }
            self.inner.get(url, range).await
        }
    }

    #[test]
    fn a_cut_connection_resumes_at_the_last_complete_part() {
        let data = block(30);
        let f = Cut {
            inner: served(&data),
            n: 0.into(),
            cut_at: 4,
        };
        let got = ready(get_block(&f, URL, data.len() as u64)).unwrap();
        assert!(got == data);
        // The cut request never reached the server; the earlier parts were not fetched again.
        let reqs = f.inner.requests();
        assert_eq!(reqs.len(), 8, "{reqs:?}");
        assert_eq!(f.n.load(std::sync::atomic::Ordering::Relaxed), 9);
    }

    #[test]
    fn a_part_that_never_arrives_fails_the_block() {
        let data = block(12);
        let f = Cut {
            inner: served(&data),
            n: 0.into(),
            cut_at: u32::MAX,
        };
        // A server that always fails the third part.
        struct Never(Cut);
        impl RangeFetch for Never {
            async fn get(&self, u: &str, r: Option<Range<u64>>) -> Result<HttpResponse, String> {
                if r.as_ref().is_some_and(|r| r.start >= 8 << 20) {
                    return Err("reset".into());
                }
                self.0.get(u, r).await
            }
        }
        let e = ready(get_block(&Never(f), URL, data.len() as u64)).unwrap_err();
        assert!(e.contains("reset"), "{e}");
    }

    #[test]
    fn a_damaged_part_fails_the_hash_and_is_fetched_again() {
        let data = block(20);
        let sha = sha256(&data);
        let f = served(&data);
        // Flip a byte in the third part, once.
        f.corrupt
            .lock()
            .unwrap()
            .insert((URL.to_string(), 9 << 20), 1);
        let got = ready(get_block_checked(&f, URL, data.len() as u64, &sha)).unwrap();
        assert!(got == Some(data.clone()));
        // Damaged for good: refused.
        let f = served(&data);
        f.corrupt
            .lock()
            .unwrap()
            .insert((URL.to_string(), 9 << 20), 9);
        let got = ready(get_block_checked(&f, URL, data.len() as u64, &sha)).unwrap();
        assert!(got.is_none());
    }

    #[test]
    fn a_server_without_ranges_gets_the_whole_block() {
        let data = block(20);
        let mut f = served(&data);
        f.ignore_ranges = true;
        let got = ready(get_block(&f, URL, data.len() as u64)).unwrap();
        assert!(got == data);
        let reqs = f.requests();
        assert_eq!(reqs.len(), 2, "one try of a part, then the whole file");
        assert_eq!(reqs[1].1, None);
    }
}
