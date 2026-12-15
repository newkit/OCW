//! The route library of the files site (spec 2.7 *The route library*,
//! 4.7.1 *Routes*): routes as GPX files, outside the world packages.
//!
//! - **Layout:** `files/routes/routes.json` (the signed index) and
//!   `files/routes/<id>/<version>/route.gpx` (a version's bytes never
//!   change; a changed route gets the next version).
//! - **`routes.json`** (JSON, `format: 1`, unknown fields ignored, fields
//!   only added): `generated_unix_s`, `min_reader`, `routes[]`, each `id`
//!   (path segments of `a-z 0-9 - _ .`, e.g. `liechtenstein/vaduz-malbun`),
//!   `version` (1, 2, …), `world` (the package id it is ridden on,
//!   `europe/liechtenstein`), `name`, `length_m`, `climb_m`, `sha256` (of
//!   the GPX file, hex), `size` (bytes) and `path` (relative to the index:
//!   `<id>/<version>/route.gpx`).
//! - **Signed** like the world catalogue ([`crate::catalogue`]): the
//!   signing key's certificate, the signed JSON as raw bytes and the
//!   signature under [`ROUTES_CONTEXT`]; the apps never use an unsigned
//!   index from the network and never replace a cached one by an older
//!   one ([`RouteIndex::newer_than`]).
//! - **The list** ([`for_world`]): the library's routes of the loaded
//!   world, the newest version of each id, without those that are already
//!   one of the package's own routes (the same name: shown once, the
//!   package's, which needs no download).
//! - **A chosen route** is downloaded once and checked by its SHA-256
//!   ([`check_route_bytes`]) before it is kept or ridden.
//!
//! The index, the list and the checks are pure and wasm-safe (the browser
//! reads the same file); the cache and the download ([`LibraryCache`],
//! [`fetch_index`], [`fetch_route`]) are native.

use ocw_world::manifest::{
    SignedDocument, SigningKeyClaims, SigningKeyPair, TrustStore, VerifyError,
};
use serde::{Deserialize, Serialize};

use crate::catalogue::check_path;

/// The context string of the index's signature.
pub const ROUTES_CONTEXT: &[u8] = b"OCW route library v1\0";
/// The format this reader writes.
pub const ROUTES_FORMAT: u32 = 1;
/// The newest index reader this build is (an index whose `min_reader` is
/// higher is refused with a message to update the app).
pub const READER_VERSION: u32 = 1;
/// Largest index accepted (a thousand routes are about 300 kB).
pub const MAX_INDEX_BYTES: u64 = 2 << 20;
/// Largest route file accepted (a 300 km GPX track at 10 m is about 3 MB).
pub const MAX_ROUTE_BYTES: u64 = 16 << 20;
/// The index's file name.
pub const ROUTES_FILE: &str = "routes.json";
/// A route version's file name.
pub const ROUTE_FILE: &str = "route.gpx";
/// The files site's route library (`OCW_ROUTE_LIBRARY` overrides it in the
/// desktop app; empty or `off`: none).
pub const DEFAULT_ROUTES_URL: &str = "https://ocw-files.newk.it:44433/routes/routes.json";

/// A route of the library.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LibraryRoute {
    pub id: String,
    pub version: u32,
    /// The package id of the world it is ridden on.
    pub world: String,
    pub name: String,
    pub length_m: f64,
    #[serde(default)]
    pub climb_m: f64,
    /// SHA-256 of the GPX file (hex).
    pub sha256: String,
    /// Bytes of the GPX file.
    #[serde(default)]
    pub size: u64,
    /// The GPX file, relative to the index: `<id>/<version>/route.gpx`.
    pub path: String,
}

impl LibraryRoute {
    /// The GPX file's URL (`index_url`: where `routes.json` came from).
    pub fn url(&self, index_url: &str) -> String {
        crate::catalogue::resolve(index_url, &self.path)
    }

    /// The path a route version has in the library (and in its cache).
    pub fn standard_path(id: &str, version: u32) -> String {
        format!("{id}/{version}/{ROUTE_FILE}")
    }
}

/// `routes.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RouteIndex {
    pub format: u32,
    pub generated_unix_s: i64,
    #[serde(default = "one")]
    pub min_reader: u32,
    #[serde(default)]
    pub routes: Vec<LibraryRoute>,
}

fn one() -> u32 {
    1
}

/// An id: path segments of lower-case letters, digits, `-`, `_` and `.`
/// (not `.` or `..` alone).
fn check_id(id: &str) -> Result<(), String> {
    check_path(id)?;
    if !id.split('/').all(|seg| {
        seg.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '-' | '_' | '.'))
    }) {
        return Err(format!(
            "{id:?}: a route id is made of a-z, 0-9, '-', '_', '.' and '/'"
        ));
    }
    Ok(())
}

fn is_hex64(s: &str) -> bool {
    s.len() == 64 && s.chars().all(|c| c.is_ascii_hexdigit())
}

impl RouteIndex {
    pub fn new(generated_unix_s: i64, routes: Vec<LibraryRoute>) -> Self {
        Self {
            format: ROUTES_FORMAT,
            generated_unix_s,
            min_reader: 1,
            routes,
        }
    }

    /// Checks the format, the names and the paths (see the module docs).
    pub fn check(&self) -> Result<(), String> {
        if self.format == 0 {
            return Err("routes.json: format 0".into());
        }
        if self.min_reader > READER_VERSION {
            return Err(format!(
                "the route library needs a newer app (reader {} or later; this app reads {READER_VERSION})",
                self.min_reader
            ));
        }
        let mut seen: Vec<&str> = Vec::new();
        for r in &self.routes {
            check_id(&r.id).map_err(|e| format!("routes.json: {e}"))?;
            if seen.contains(&r.id.as_str()) {
                return Err(format!("routes.json: route {:?} listed twice", r.id));
            }
            seen.push(&r.id);
            if r.version == 0 {
                return Err(format!("routes.json: {}: version 0", r.id));
            }
            check_path(&r.world).map_err(|e| format!("routes.json: {}: world {e}", r.id))?;
            if r.name.trim().is_empty() || r.name.chars().count() > 120 {
                return Err(format!("routes.json: {}: name empty or too long", r.id));
            }
            if !(r.length_m.is_finite() && r.length_m >= 0.0)
                || !(r.climb_m.is_finite() && r.climb_m >= 0.0)
            {
                return Err(format!("routes.json: {}: bad length or climb", r.id));
            }
            if !is_hex64(&r.sha256) {
                return Err(format!(
                    "routes.json: {}: sha256 is not 64 hex digits",
                    r.id
                ));
            }
            if r.size > MAX_ROUTE_BYTES {
                return Err(format!("routes.json: {}: larger than 16 MB", r.id));
            }
            check_path(&r.path).map_err(|e| format!("routes.json: {}: {e}", r.id))?;
            if !r.path.to_ascii_lowercase().ends_with(".gpx") {
                return Err(format!(
                    "routes.json: {}: {:?} is no GPX file",
                    r.id, r.path
                ));
            }
        }
        Ok(())
    }

    /// Whether this index may replace `cached` (never an older one).
    pub fn newer_than(&self, cached: &RouteIndex) -> bool {
        self.generated_unix_s >= cached.generated_unix_s
    }

    pub fn route(&self, id: &str) -> Option<&LibraryRoute> {
        self.routes.iter().find(|r| r.id == id)
    }

    /// The file without a signature (tests, local libraries).
    pub fn to_unsigned_json(&self) -> String {
        let raw = serde_json::to_string_pretty(self).expect("serializable");
        format!("{{\"signed\":{raw}}}\n")
    }

    /// The file signed by `key` under [`ROUTES_CONTEXT`].
    pub fn to_signed_json(&self, key: &SigningKeyPair) -> String {
        let doc = key.sign_document(ROUTES_CONTEXT, self);
        serde_json::to_string(&doc).expect("serializable") + "\n"
    }
}

/// A read index: its content and, if signed, the signature.
#[derive(Debug, Clone)]
pub struct LoadedIndex {
    pub index: RouteIndex,
    signed: Option<SignedDocument>,
}

impl LoadedIndex {
    pub fn is_signed(&self) -> bool {
        self.signed.is_some()
    }

    /// Checks the signature chain against `trust` at `now_unix_s` (an
    /// unsigned index is refused).
    pub fn verify(
        &self,
        trust: &TrustStore,
        now_unix_s: i64,
    ) -> Result<SigningKeyClaims, VerifyError> {
        let doc = self.signed.as_ref().ok_or(VerifyError::Unsigned)?;
        doc.verify(
            trust,
            ROUTES_CONTEXT,
            self.index.generated_unix_s,
            now_unix_s,
        )
    }
}

#[derive(Deserialize)]
struct Probe<'a> {
    #[serde(borrow)]
    signed: &'a serde_json::value::RawValue,
    #[serde(default)]
    key: Option<serde_json::Value>,
}

/// Reads a `routes.json` (signed or not) and checks it; the signature is
/// checked with [`LoadedIndex::verify`].
pub fn read(bytes: &[u8]) -> Result<LoadedIndex, String> {
    if bytes.len() as u64 > MAX_INDEX_BYTES {
        return Err(format!(
            "routes.json is larger than {} MB",
            MAX_INDEX_BYTES >> 20
        ));
    }
    let text = std::str::from_utf8(bytes).map_err(|_| "routes.json is not UTF-8")?;
    let probe: Probe<'_> = serde_json::from_str(text).map_err(|e| format!("routes.json: {e}"))?;
    let index: RouteIndex =
        serde_json::from_str(probe.signed.get()).map_err(|e| format!("routes.json: {e}"))?;
    index.check()?;
    let signed = if probe.key.is_some() {
        Some(
            serde_json::from_str::<SignedDocument>(text)
                .map_err(|e| format!("routes.json: {e}"))?,
        )
    } else {
        None
    };
    Ok(LoadedIndex { index, signed })
}

/// Reads and verifies a `routes.json` (the only way the apps take one).
pub fn read_verified(
    bytes: &[u8],
    trust: &TrustStore,
    now_unix_s: i64,
) -> Result<RouteIndex, String> {
    let loaded = read(bytes)?;
    loaded
        .verify(trust, now_unix_s)
        .map_err(|e| format!("routes.json: {e}"))?;
    Ok(loaded.index)
}

/// A route's GPX bytes against its entry: the size (when the index names
/// one) and the SHA-256.
pub fn check_route_bytes(route: &LibraryRoute, bytes: &[u8]) -> Result<(), String> {
    if bytes.len() as u64 > MAX_ROUTE_BYTES || (route.size > 0 && bytes.len() as u64 != route.size)
    {
        return Err(format!(
            "route {:?}: {} bytes, the library says {}",
            route.name,
            bytes.len(),
            route.size
        ));
    }
    let got = ocw_world::manifest::sha256(bytes).to_string();
    if !got.eq_ignore_ascii_case(&route.sha256) {
        return Err(format!(
            "route {:?}: the file's SHA-256 is {got}, the library says {}",
            route.name, route.sha256
        ));
    }
    Ok(())
}

/// A name for comparing: lower case, letters and digits, every other run
/// one `-` (`Vaduz – Malbun` = `vaduz-malbun` = `Vaduz - Malbun`).
pub fn name_key(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars().flat_map(char::to_lowercase) {
        if c.is_alphanumeric() {
            out.push(c);
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    out
}

/// The library's routes the route list shows for the world `world_id`
/// beside its package's routes (`package_names`): the newest version of
/// each id, none that is already a package route (the same name), sorted
/// by name. (An index lists one version per id; a cached older index may
/// meet a newer route file, so the newest is taken anyway.)
pub fn for_world<'a>(
    index: &'a RouteIndex,
    world_id: &str,
    package_names: &[&str],
) -> Vec<&'a LibraryRoute> {
    let package: Vec<String> = package_names.iter().map(|n| name_key(n)).collect();
    let mut out: Vec<&LibraryRoute> = Vec::new();
    for r in index
        .routes
        .iter()
        .filter(|r| ocw_world::grid::same_world(&r.world, world_id))
    {
        if package.contains(&name_key(&r.name)) {
            continue;
        }
        match out.iter_mut().find(|o| o.id == r.id) {
            Some(o) if o.version < r.version => *o = r,
            Some(_) => {}
            None => out.push(r),
        }
    }
    out.sort_by(|a, b| a.name.cmp(&b.name).then(a.id.cmp(&b.id)));
    out
}

/// The route library in the browser app (spec 2.7 Q1 (a)): the index and
/// the chosen routes fetched with the page's `fetch()`
/// ([`crate::stream::RangeFetch`]) and kept in the page's storage (OPFS,
/// [`crate::stream::ChunkStore`]); wasm-safe and async, the same checks as
/// the desktop's [`LibraryCache`] (natively the tests drive it with the
/// in-memory fetch and store).
pub mod page {
    use ocw_world::manifest::TrustStore;

    use super::{
        LibraryRoute, MAX_INDEX_BYTES, MAX_ROUTE_BYTES, ROUTES_FILE, RouteIndex, check_route_bytes,
        read_verified,
    };
    use crate::stream::{ChunkStore, RangeFetch};

    /// The store's name of a kept route version: one flat file name (OPFS
    /// folders are not needed), `route-<id with / as ~>-v<version>.gpx`.
    pub fn store_name(route: &LibraryRoute) -> String {
        format!(
            "route-{}-v{}.gpx",
            route.id.replace('/', "~"),
            route.version
        )
    }

    async fn get<F: RangeFetch>(fetch: &F, url: &str, max: u64) -> Result<Vec<u8>, String> {
        let r = fetch.get(url, None).await?;
        if r.status != 200 {
            return Err(format!("{url}: HTTP {}", r.status));
        }
        if r.body.len() as u64 > max {
            return Err(format!("{url}: larger than {} MB", max >> 20));
        }
        Ok(r.body)
    }

    /// The kept index, verified again (`None`: none, or it no longer
    /// verifies).
    pub async fn kept_index<S: ChunkStore>(
        store: &S,
        trust: &TrustStore,
        now_unix_s: i64,
    ) -> Option<RouteIndex> {
        let bytes = store.read(ROUTES_FILE).await.ok()??;
        read_verified(&bytes, trust, now_unix_s).ok()
    }

    /// The index the page lists: `routes.json` fetched from `url` (when
    /// `fetch` is given), verified and kept in `store` unless the kept one
    /// is newer; without the network (or when the fetched one does not
    /// verify) the kept one. `Err`: neither (the reason of the fetch).
    pub async fn index<F: RangeFetch, S: ChunkStore>(
        fetch: Option<&F>,
        store: &S,
        url: &str,
        trust: &TrustStore,
        now_unix_s: i64,
    ) -> Result<RouteIndex, String> {
        let kept = kept_index(store, trust, now_unix_s).await;
        let fetched = match fetch {
            Some(f) => get(f, url, MAX_INDEX_BYTES)
                .await
                .and_then(|b| read_verified(&b, trust, now_unix_s).map(|i| (i, b))),
            None => Err("offline".to_string()),
        };
        match (fetched, kept) {
            (Ok((new, bytes)), old) if old.as_ref().is_none_or(|o| new.newer_than(o)) => {
                store.write(ROUTES_FILE, &bytes).await?;
                Ok(new)
            }
            (Ok(_), Some(old)) => Ok(old),
            (Err(_), Some(old)) => Ok(old),
            (Err(e), None) => Err(e),
            (Ok(_), None) => unreachable!("handled by the first arm"),
        }
    }

    /// The kept GPX file of `route` if it is there and still matches its
    /// SHA-256.
    pub async fn kept_route<S: ChunkStore>(store: &S, route: &LibraryRoute) -> Option<Vec<u8>> {
        let bytes = store.read(&store_name(route)).await.ok()??;
        check_route_bytes(route, &bytes).ok().map(|()| bytes)
    }

    /// The GPX file of `route`: the kept one (also offline), else fetched
    /// from the library (`index_url`: where its `routes.json` is), checked
    /// by its size and SHA-256 and kept. A file that does not match is
    /// refused and not kept.
    pub async fn route<F: RangeFetch, S: ChunkStore>(
        fetch: Option<&F>,
        store: &S,
        index_url: &str,
        route: &LibraryRoute,
    ) -> Result<Vec<u8>, String> {
        if let Some(b) = kept_route(store, route).await {
            return Ok(b);
        }
        let fetch = fetch.ok_or_else(|| {
            format!(
                "route {:?} is not kept on this page and there is no network",
                route.name
            )
        })?;
        let bytes = get(fetch, &route.url(index_url), MAX_ROUTE_BYTES).await?;
        check_route_bytes(route, &bytes)?;
        store.write(&store_name(route), &bytes).await?;
        Ok(bytes)
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub use native::*;

#[cfg(not(target_arch = "wasm32"))]
mod native {
    use std::io::Read;
    use std::path::{Path, PathBuf};

    use ocw_world::manifest::TrustStore;

    use super::{
        LibraryRoute, MAX_INDEX_BYTES, MAX_ROUTE_BYTES, ROUTE_FILE, ROUTES_FILE, RouteIndex,
        check_route_bytes, read_verified,
    };
    use crate::http::{HttpConfig, NetError, agent, request};

    /// The route library's cache: `<dir>/routes.json` (the last verified
    /// index) and `<dir>/<id>/<version>/route.gpx` (the routes chosen
    /// once). Offline the list comes from here; a cached route rides
    /// without the network.
    #[derive(Debug, Clone)]
    pub struct LibraryCache {
        dir: PathBuf,
    }

    impl LibraryCache {
        pub fn new(dir: impl Into<PathBuf>) -> Self {
            Self { dir: dir.into() }
        }

        pub fn dir(&self) -> &Path {
            &self.dir
        }

        /// The cached index, verified again (`None`: none, or it no longer
        /// verifies – e.g. its key was revoked; then it is not used).
        pub fn index(&self, trust: &TrustStore, now_unix_s: i64) -> Option<RouteIndex> {
            let bytes = std::fs::read(self.dir.join(ROUTES_FILE)).ok()?;
            read_verified(&bytes, trust, now_unix_s)
                .map_err(|e| eprintln!("route library cache: {e}"))
                .ok()
        }

        /// Keeps a fetched index if it verifies and is not older than the
        /// cached one; `Ok(false)`: the cached one stays (newer).
        pub fn store_index(
            &self,
            bytes: &[u8],
            trust: &TrustStore,
            now_unix_s: i64,
        ) -> Result<bool, String> {
            let index = read_verified(bytes, trust, now_unix_s)?;
            if let Some(old) = self.index(trust, now_unix_s)
                && !index.newer_than(&old)
            {
                return Ok(false);
            }
            write_atomic(&self.dir.join(ROUTES_FILE), bytes)?;
            Ok(true)
        }

        /// Where a route version is kept.
        pub fn route_path(&self, route: &LibraryRoute) -> PathBuf {
            let mut p = self.dir.clone();
            for seg in route.id.split('/') {
                p.push(seg);
            }
            p.join(route.version.to_string()).join(ROUTE_FILE)
        }

        /// The kept file of `route` if it is there and still matches its
        /// SHA-256.
        pub fn cached(&self, route: &LibraryRoute) -> Option<PathBuf> {
            let p = self.route_path(route);
            let bytes = std::fs::read(&p).ok()?;
            check_route_bytes(route, &bytes).ok().map(|()| p)
        }

        /// Keeps a downloaded route after checking its SHA-256.
        pub fn store_route(&self, route: &LibraryRoute, bytes: &[u8]) -> Result<PathBuf, String> {
            check_route_bytes(route, bytes)?;
            let p = self.route_path(route);
            write_atomic(&p, bytes)?;
            Ok(p)
        }
    }

    fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
        let dir = path.parent().ok_or("no folder")?;
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let tmp = path.with_extension("partial");
        std::fs::write(&tmp, bytes).map_err(|e| format!("{}: {e}", tmp.display()))?;
        std::fs::rename(&tmp, path).map_err(|e| format!("{}: {e}", path.display()))
    }

    fn get(config: &HttpConfig, url: &str, max: u64) -> Result<Vec<u8>, String> {
        let a = request(&agent(config), config, url, None, false, None)
            .map_err(|e: NetError| e.to_string())?;
        if a.status != 200 {
            return Err(format!("{url}: HTTP {}", a.status));
        }
        let mut bytes = Vec::new();
        a.body
            .take(max + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| format!("{url}: {e}"))?;
        if bytes.len() as u64 > max {
            return Err(format!("{url}: larger than {} MB", max >> 20));
        }
        Ok(bytes)
    }

    /// Fetches `routes.json` from `url`, verifies it and keeps it in
    /// `cache` (see [`LibraryCache::store_index`]); the index now cached.
    pub fn fetch_index(
        config: &HttpConfig,
        url: &str,
        cache: &LibraryCache,
        trust: &TrustStore,
        now_unix_s: i64,
    ) -> Result<RouteIndex, String> {
        let bytes = get(config, url, MAX_INDEX_BYTES)?;
        cache.store_index(&bytes, trust, now_unix_s)?;
        cache
            .index(trust, now_unix_s)
            .ok_or_else(|| "routes.json: not kept".to_string())
    }

    /// The GPX file of `route`: the cached one, else downloaded from the
    /// library (`index_url`: where its `routes.json` is), checked by its
    /// SHA-256 and kept.
    pub fn fetch_route(
        config: &HttpConfig,
        index_url: &str,
        route: &LibraryRoute,
        cache: &LibraryCache,
    ) -> Result<PathBuf, String> {
        if let Some(p) = cache.cached(route) {
            return Ok(p);
        }
        let bytes = get(config, &route.url(index_url), MAX_ROUTE_BYTES)?;
        cache.store_route(route, &bytes)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use ocw_world::manifest::RootKeyPair;

    pub(crate) const T: i64 = 1_800_000_000;

    pub(crate) fn keys() -> (RootKeyPair, SigningKeyPair) {
        let root = RootKeyPair::from_seed("Route library test root", [41; 32]);
        let cert = root.certify(
            "routes",
            SigningKeyPair::public_key_of([42; 32]),
            T - 3600,
            T + 86_400,
        );
        (root, SigningKeyPair::new([42; 32], cert).unwrap())
    }

    pub(crate) fn gpx(name: &str) -> String {
        ocw_world::gpx::Gpx::to_text(
            name,
            &[
                ocw_world::gpx::GpxPoint {
                    lat: 47.1,
                    lon: 9.5,
                    ele: None,
                },
                ocw_world::gpx::GpxPoint {
                    lat: 47.11,
                    lon: 9.51,
                    ele: None,
                },
            ],
        )
    }

    pub(crate) fn entry(id: &str, version: u32, world: &str, name: &str) -> LibraryRoute {
        let bytes = gpx(name);
        LibraryRoute {
            id: id.into(),
            version,
            world: world.into(),
            name: name.into(),
            length_m: 12_300.0,
            climb_m: 640.0,
            sha256: ocw_world::manifest::sha256(bytes.as_bytes()).to_string(),
            size: bytes.len() as u64,
            path: LibraryRoute::standard_path(id, version),
        }
    }

    fn index() -> RouteIndex {
        RouteIndex::new(
            T - 60,
            vec![
                entry("valley/ada-climb", 2, "fiction/valley", "Ada's climb"),
                entry("valley/valley-loop", 1, "fiction/valley", "Valley loop"),
                entry("hills/bea-ridge", 1, "fiction/hills", "Bea's ridge"),
            ],
        )
    }

    #[test]
    fn routes_json_round_trips_and_its_fields_are_read() {
        let (_, key) = keys();
        let i = index();
        let text = i.to_signed_json(&key);
        let loaded = read(text.as_bytes()).unwrap();
        assert!(loaded.is_signed());
        assert_eq!(loaded.index, i);
        // The format as written by hand (unknown fields are ignored,
        // climb, size and min_reader may be missing).
        let hand = r#"{"signed": {"format": 1, "generated_unix_s": 5, "future": true,
            "routes": [{"id": "valley/cy-sprint", "version": 3, "world": "fiction/valley",
            "name": "Cy's sprint", "length_m": 2500.5,
            "sha256": "ABABABABABABABABABABABABABABABABABABABABABABABABABABABABABABABAB",
            "path": "valley/cy-sprint/3/route.gpx", "note": "x"}]}}"#;
        let l = read(hand.as_bytes()).unwrap();
        assert!(!l.is_signed());
        let r = &l.index.routes[0];
        assert_eq!(
            (r.id.as_str(), r.version, r.climb_m, r.size),
            ("valley/cy-sprint", 3, 0.0, 0)
        );
        assert_eq!(l.index.min_reader, 1);
        assert_eq!(
            r.url("https://h.invalid:44433/routes/routes.json"),
            "https://h.invalid:44433/routes/valley/cy-sprint/3/route.gpx"
        );
    }

    #[test]
    fn bad_names_paths_and_newer_formats_are_refused() {
        let bad = |f: &dyn Fn(&mut RouteIndex)| {
            let mut i = index();
            f(&mut i);
            assert!(read(i.to_unsigned_json().as_bytes()).is_err(), "{i:?}");
        };
        bad(&|i| i.routes[0].id = "../x".into());
        bad(&|i| i.routes[0].id = "Valley/Ada".into());
        bad(&|i| i.routes[0].path = "/etc/passwd.gpx".into());
        bad(&|i| i.routes[0].path = "valley/a/1/route.exe".into());
        bad(&|i| i.routes[0].path = "https://elsewhere.invalid/x.gpx".into());
        bad(&|i| i.routes[0].sha256 = "00".into());
        bad(&|i| i.routes[0].version = 0);
        bad(&|i| i.routes[0].length_m = f64::NAN);
        bad(&|i| i.routes[0].name = " ".into());
        bad(&|i| i.routes[1].id = i.routes[0].id.clone());
        bad(&|i| i.min_reader = READER_VERSION + 1);
        assert!(read(b"not json").is_err());
        assert!(read(&vec![b' '; (MAX_INDEX_BYTES + 1) as usize]).is_err());
    }

    #[test]
    fn the_signature_is_checked_against_the_trusted_roots() {
        let (root, key) = keys();
        let trust = TrustStore::new([root.public()]);
        let signed = index().to_signed_json(&key);
        assert!(read_verified(signed.as_bytes(), &trust, T).is_ok());
        // Unsigned: refused.
        let unsigned = index().to_unsigned_json();
        assert!(read_verified(unsigned.as_bytes(), &trust, T).is_err());
        // Another root: refused.
        let other = TrustStore::new([RootKeyPair::from_seed("Other", [43; 32]).public()]);
        assert!(read_verified(signed.as_bytes(), &other, T).is_err());
        // A changed entry under the old signature: refused.
        let tampered = signed.replace("Ada's climb", "Eve's climb");
        assert_ne!(tampered, signed);
        assert!(read_verified(tampered.as_bytes(), &trust, T).is_err());
        // The catalogue's context is not the library's: a catalogue
        // signature does not pass for an index.
        let doc = key.sign_document(crate::catalogue::CATALOGUE_CONTEXT, &index());
        let wrong = serde_json::to_string(&doc).unwrap();
        assert!(read_verified(wrong.as_bytes(), &trust, T).is_err());
    }

    #[test]
    fn the_list_takes_the_worlds_routes_once_beside_the_package_routes() {
        let mut i = index();
        // An older version of the same id (a cached index and a newer
        // file): the newest is listed.
        i.routes.push(entry(
            "valley/ada-climb-old",
            1,
            "fiction/valley",
            "Ada's climb old",
        ));
        i.routes.push(LibraryRoute {
            id: "valley/ada-climb-v3".into(),
            ..entry("valley/ada-climb-v3", 3, "fiction/valley", "Ada's climb v3")
        });
        // "Valley loop" is also a package route (another spelling): once.
        let shown = for_world(&i, "fiction/valley", &["Valley – Loop"]);
        let names: Vec<&str> = shown.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, ["Ada's climb", "Ada's climb old", "Ada's climb v3"]);
        // Another world's routes are not listed.
        assert!(shown.iter().all(|r| r.world == "fiction/valley"));
        assert_eq!(for_world(&i, "fiction/hills", &[]).len(), 1);
        assert!(for_world(&i, "fiction/none", &[]).is_empty());
        // Same id twice (an index may not, but the list copes): newest.
        let mut twice = index();
        twice.routes.push(entry(
            "valley/ada-climb",
            5,
            "fiction/valley",
            "Ada's climb",
        ));
        let s = for_world(&twice, "fiction/valley", &[]);
        assert_eq!(
            s.iter()
                .find(|r| r.id == "valley/ada-climb")
                .unwrap()
                .version,
            5
        );
        assert_eq!(name_key("Vaduz – Malbun"), name_key("vaduz-malbun"));
        assert_eq!(name_key("  Bühl - Bühlerhöhe "), "bühl-bühlerhöhe");
    }

    #[test]
    fn a_route_file_is_checked_by_size_and_sha256() {
        let r = entry("valley/ada-climb", 2, "fiction/valley", "Ada's climb");
        let good = gpx("Ada's climb");
        assert!(check_route_bytes(&r, good.as_bytes()).is_ok());
        let changed = good.replace("47.1", "47.2");
        assert_eq!(changed.len(), good.len());
        assert!(
            check_route_bytes(&r, changed.as_bytes())
                .unwrap_err()
                .contains("SHA-256")
        );
        assert!(check_route_bytes(&r, b"short").is_err());
        let any_size = LibraryRoute {
            size: 0,
            ..r.clone()
        };
        assert!(check_route_bytes(&any_size, good.as_bytes()).is_ok());
    }

    #[test]
    fn the_cache_keeps_verified_indexes_and_checked_routes_offline() {
        let (root, key) = keys();
        let trust = TrustStore::new([root.public()]);
        let dir = tempfile::tempdir().unwrap();
        let cache = LibraryCache::new(dir.path().join("routes"));
        assert!(cache.index(&trust, T).is_none());
        // An unsigned index is never kept.
        assert!(
            cache
                .store_index(index().to_unsigned_json().as_bytes(), &trust, T)
                .is_err()
        );
        assert!(cache.index(&trust, T).is_none());
        assert!(
            cache
                .store_index(index().to_signed_json(&key).as_bytes(), &trust, T)
                .unwrap()
        );
        assert_eq!(cache.index(&trust, T).unwrap(), index());
        // An older index does not replace it.
        let older = RouteIndex::new(T - 600, vec![]);
        assert!(
            !cache
                .store_index(older.to_signed_json(&key).as_bytes(), &trust, T)
                .unwrap()
        );
        assert_eq!(cache.index(&trust, T).unwrap().routes.len(), 3);
        // A route: only the right bytes are kept, at <id>/<version>/.
        let r = index().routes[0].clone();
        assert!(cache.cached(&r).is_none());
        assert!(cache.store_route(&r, b"<gpx/>").is_err());
        assert!(!cache.route_path(&r).exists());
        let p = cache
            .store_route(&r, gpx("Ada's climb").as_bytes())
            .unwrap();
        assert!(
            p.ends_with("valley/ada-climb/2/route.gpx"),
            "{}",
            p.display()
        );
        assert_eq!(cache.cached(&r), Some(p.clone()));
        // A damaged cached file is not used.
        std::fs::write(&p, "damaged").unwrap();
        assert!(cache.cached(&r).is_none());
    }

    #[test]
    fn a_chosen_route_is_downloaded_once_and_checked() {
        let (root, key) = keys();
        let trust = TrustStore::new([root.public()]);
        let i = index();
        let good = gpx("Ada's climb");
        let site = crate::serve::RangeServer::memory([
            (
                "routes/routes.json".to_string(),
                i.to_signed_json(&key).into_bytes(),
            ),
            (
                "routes/valley/ada-climb/2/route.gpx".to_string(),
                good.clone().into_bytes(),
            ),
            // A file that is not what the index says.
            (
                "routes/valley/valley-loop/1/route.gpx".to_string(),
                b"<gpx>other</gpx>".to_vec(),
            ),
        ]);
        let url = format!("{}/routes/routes.json", site.url());
        let dir = tempfile::tempdir().unwrap();
        let cache = LibraryCache::new(dir.path().join("routes"));
        let config = crate::http::HttpConfig {
            hosts: crate::http::HostList::local_only(),
            ..crate::http::HttpConfig::default()
        };
        let got = fetch_index(&config, &url, &cache, &trust, T).unwrap();
        assert_eq!(got, i);
        let p = fetch_route(&config, &url, &got.routes[0], &cache).unwrap();
        assert_eq!(std::fs::read_to_string(&p).unwrap(), good);
        let gpx_requests = || {
            site.log()
                .iter()
                .filter(|l| l.path.ends_with(".gpx"))
                .count()
        };
        assert_eq!(gpx_requests(), 1);
        // The second time from the cache.
        fetch_route(&config, &url, &got.routes[0], &cache).unwrap();
        assert_eq!(gpx_requests(), 1);
        // A wrong file is refused and not kept.
        let e = fetch_route(&config, &url, &got.routes[1], &cache).unwrap_err();
        assert!(e.contains("library says"), "{e}");
        assert!(cache.cached(&got.routes[1]).is_none());
        // Missing on the site: an error, nothing kept.
        assert!(fetch_route(&config, &url, &got.routes[2], &cache).is_err());
    }

    /// The browser's library (spec 2.7 Q1 (a)): the index fetched with
    /// the page's fetch and kept in its storage, a chosen route checked by
    /// SHA-256 before it is kept (a file that does not match is refused and
    /// not kept), and the kept index and route used again offline.
    #[test]
    fn the_page_library_fetches_checks_keeps_and_rides_offline() {
        use crate::stream::cache::ready;
        use crate::stream::{MemoryFetch, MemoryStore};
        let (root, key) = keys();
        let trust = TrustStore::new([root.public()]);
        let url = "https://files.example.org/routes/routes.json";
        let idx = index();
        // The site serves a different file for the second route.
        let good = gpx("Ada's climb");
        let fetch = MemoryFetch::with([
            (url.to_string(), idx.to_signed_json(&key).into_bytes()),
            (
                "https://files.example.org/routes/valley/ada-climb/2/route.gpx".to_string(),
                good.clone().into_bytes(),
            ),
            // Same size, other bytes: only the SHA-256 tells.
            (
                "https://files.example.org/routes/valley/valley-loop/1/route.gpx".to_string(),
                gpx("Valley pool").into_bytes(),
            ),
        ]);
        let store = MemoryStore::default();
        let got = ready(page::index(Some(&fetch), &store, url, &trust, T)).unwrap();
        assert_eq!(got, idx);
        assert!(store.names().contains(&ROUTES_FILE.to_string()));
        // An unsigned index from the network is not taken: the kept stays.
        let unsigned = MemoryFetch::with([(url.to_string(), idx.to_unsigned_json().into_bytes())]);
        assert_eq!(
            ready(page::index(Some(&unsigned), &store, url, &trust, T)).unwrap(),
            idx
        );
        // An older index does not replace the kept one.
        let mut older = idx.clone();
        older.generated_unix_s -= 100;
        older.routes.truncate(1);
        let old_fetch =
            MemoryFetch::with([(url.to_string(), older.to_signed_json(&key).into_bytes())]);
        assert_eq!(
            ready(page::index(Some(&old_fetch), &store, url, &trust, T)).unwrap(),
            idx
        );
        // Chosen: fetched, checked, kept.
        let ada = idx.routes[0].clone();
        let bytes = ready(page::route(Some(&fetch), &store, url, &ada)).unwrap();
        assert_eq!(bytes, good.as_bytes());
        assert!(store.names().contains(&page::store_name(&ada)));
        // The site's file does not match the signed SHA-256: refused, not kept.
        let bent = idx.routes[1].clone();
        let e = ready(page::route(Some(&fetch), &store, url, &bent)).unwrap_err();
        assert!(e.contains("SHA-256"), "{e}");
        assert!(!store.names().contains(&page::store_name(&bent)));
        // Offline: the kept index lists, the kept route rides, the other
        // one says why.
        let none: Option<&MemoryFetch> = None;
        assert_eq!(
            ready(page::index(none, &store, url, &trust, T)).unwrap(),
            idx
        );
        assert_eq!(
            ready(page::route(none, &store, url, &ada)).unwrap(),
            good.as_bytes()
        );
        let e = ready(page::route(none, &store, url, &bent)).unwrap_err();
        assert!(e.contains("no network"), "{e}");
        // A kept file that was changed is not used.
        store
            .files
            .lock()
            .unwrap()
            .insert(page::store_name(&ada), b"<gpx/>".to_vec());
        assert!(ready(page::kept_route(&store, &ada)).is_none());
        // Nothing kept and no network: an error.
        let empty = MemoryStore::default();
        assert!(ready(page::index(none, &empty, url, &trust, T)).is_err());
    }

    /// A grid world's library routes (spec 4.7.4 *The world id of a
    /// grid*): those of its id, and those saved under the zone's former
    /// ids; never another area's of the same zone.
    #[test]
    fn grid_routes_are_listed_by_the_shared_id_and_the_former_ones() {
        let i = RouteIndex::new(
            1,
            vec![
                entry(
                    "black-forest-north/kandel",
                    1,
                    "grid/32n/black-forest-north",
                    "Kandel",
                ),
                entry(
                    "liechtenstein/malbun",
                    1,
                    "grid/32n/liechtenstein",
                    "Malbun",
                ),
                entry("old/feldberg", 1, "grid/32n", "Feldberg"),
                entry("old/belchen", 1, "local/grid-32n", "Belchen"),
                entry("old/teide", 1, "grid/28n", "Teide"),
            ],
        );
        let names = |w: &str| -> Vec<String> {
            for_world(&i, w, &[])
                .iter()
                .map(|r| r.name.clone())
                .collect()
        };
        assert_eq!(
            names("grid/32n/black-forest-north"),
            ["Belchen", "Feldberg", "Kandel"]
        );
        assert_eq!(
            names("grid/32n/liechtenstein"),
            ["Belchen", "Feldberg", "Malbun"]
        );
        assert_eq!(names("grid/28n/tenerife"), ["Teide"]);
    }
}
