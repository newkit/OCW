//! The world catalogue (spec 4.7.1 *The catalogue*): the files site's
//! `worlds/catalogue.json`, the list of worlds the apps can download or
//! stream – each with its version, package and manifest (path, size,
//! SHA-256), signer, routes, neighbours, older versions and mirrors.
//!
//! - **Signed** like a manifest (the signing key's certificate, the signed
//!   JSON as raw bytes, the signature under [`CATALOGUE_CONTEXT`]) by the
//!   key that signs the worlds; the beta's is the preview root's (4.7.1 Q5
//!   (c)). Every package is protected by its own manifest anyway; the
//!   catalogue's signature keeps a third party from offering old versions
//!   or hiding new ones, and a client refuses a catalogue older than the
//!   one it has ([`Catalogue::newer_than`]).
//! - **Relative paths:** every `path` is relative to the catalogue's URL
//!   ([`resolve`]), so the port and a later move change nothing.
//! - **Safe names:** paths are relative segments (no `..`, no `\`, no
//!   drive letters, no leading `/`), ids are package ids, file names
//!   single segments; at most [`MAX_CATALOGUE_BYTES`].
//!
//! Pure and wasm-safe: the browser reads the same file (4.7.1 W3).

use std::collections::BTreeMap;

use ocw_world::manifest::{
    SignedDocument, SigningKeyClaims, SigningKeyPair, TrustStore, VerifyError,
};
use serde::{Deserialize, Serialize};

/// The context string of the catalogue's signature.
pub const CATALOGUE_CONTEXT: &[u8] = b"OCW world catalogue v1\0";
/// The format this reader writes.
pub const CATALOGUE_FORMAT: u32 = 1;
/// The newest catalogue reader this build is (a catalogue whose
/// `min_reader` is higher is refused with a message to update the app).
pub const READER_VERSION: u32 = 1;
/// Largest catalogue accepted (six worlds are about 10 kB).
pub const MAX_CATALOGUE_BYTES: u64 = 1 << 20;
/// Its file name in `worlds/`.
pub const CATALOGUE_FILE: &str = "catalogue.json";
/// The folder of the packages under `worlds/` (`pkg/<id>/<version>/`).
pub const PACKAGES_DIR: &str = "pkg";

/// A file the catalogue points at.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileRef {
    /// Relative to the catalogue's URL.
    pub path: String,
    pub size: u64,
    /// Hex.
    pub sha256: String,
}

/// A route of a world.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RouteRef {
    pub name: String,
    #[serde(default)]
    pub slug: String,
    #[serde(default)]
    pub km: f64,
    #[serde(default)]
    pub climb_m: f64,
    /// The route file (`.route`), if one is published.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<FileRef>,
    /// The same route in the files site's route library (spec 2.7 *The
    /// route library*): `routes/<id>/<version>/route.gpx`, listed in its
    /// signed `routes.json` ([`crate::route_library`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub library: Option<LibraryRef>,
}

/// A route of the route library, by id and version.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LibraryRef {
    pub id: String,
    pub version: u32,
}

/// Where a world lies.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct RegionInfo {
    #[serde(default)]
    pub country: String,
    #[serde(default)]
    pub area: String,
    /// South, west, north, east (degrees), from the manifest.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bounds: Option<[f64; 4]>,
}

/// Who signed a world.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SignerInfo {
    /// The signing key's id (hex).
    #[serde(default)]
    pub key_id: String,
    /// `production`, `preview` or `user`.
    #[serde(default)]
    pub root: String,
}

/// An older version still on the site.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Previous {
    pub version: u64,
    pub sha256: String,
    /// The manifest's path.
    pub path: String,
}

/// The same files elsewhere (spec 4.7.1 *Mirrors*).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mirror {
    /// `github`: release assets of `repo` at `tag`; `url`: the same file
    /// names under `base`.
    pub kind: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub repo: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub tag: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub base: String,
    /// The world's file names (`manifest.json`, `<id>.ocwpkg`) → the
    /// mirror's flat asset names (GitHub has no folders).
    #[serde(default)]
    pub assets: BTreeMap<String, String>,
}

impl Mirror {
    /// The mirror's URL of the world's file `name`, if it has it.
    pub fn url_of(&self, name: &str) -> Option<String> {
        match self.kind.as_str() {
            "github" => {
                let asset = self.assets.get(name)?;
                Some(format!(
                    "https://github.com/{}/releases/download/{}/{asset}",
                    self.repo, self.tag
                ))
            }
            "url" => {
                let asset = self.assets.get(name).map_or(name, String::as_str);
                let base = self.base.trim_end_matches('/');
                Some(format!("{base}/{asset}"))
            }
            _ => None,
        }
    }
}

/// A world of the catalogue.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CatalogueWorld {
    /// The package id (`europe/andorra`).
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub region: RegionInfo,
    pub version: u64,
    #[serde(default)]
    pub created_unix_s: i64,
    #[serde(default)]
    pub package_format: String,
    /// The oldest app that reads the package.
    #[serde(default)]
    pub min_app: String,
    pub package: FileRef,
    pub manifest: FileRef,
    #[serde(default)]
    pub signer: SignerInfo,
    #[serde(default)]
    pub routes: Vec<RouteRef>,
    /// Ids of the packages that join it as parts (2.2.2).
    #[serde(default)]
    pub neighbours: Vec<String>,
    /// The world with parts it belongs to.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub group: String,
    #[serde(default)]
    pub previous: Vec<Previous>,
    #[serde(default)]
    pub mirrors: Vec<Mirror>,
    #[serde(default)]
    pub attribution: String,
}

impl CatalogueWorld {
    /// Package and route bytes (what a download fetches; the manifest is
    /// small).
    pub fn download_bytes(&self) -> u64 {
        self.package.size
            + self
                .routes
                .iter()
                .filter_map(|r| r.file.as_ref())
                .map(|f| f.size)
                .sum::<u64>()
    }

    /// The mirror URLs of a file of this world, by its file name.
    pub fn mirror_urls(&self, name: &str) -> Vec<String> {
        self.mirrors.iter().filter_map(|m| m.url_of(name)).collect()
    }
}

/// The global grid's folder under `worlds/` (spec 4.7.4 S-3e).
pub const GRID_DIR: &str = "grid";

/// A version of the global grid on the files site (spec 4.7.4 S-3e): its
/// signed root (`grid/<version>/root.json`) by size and SHA-256.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GridVersionRef {
    pub version: String,
    pub root: FileRef,
    #[serde(default)]
    pub created_unix_s: i64,
    /// The UTM zones it covers ("32N").
    #[serde(default)]
    pub zones: Vec<String>,
    /// Bytes of the files its block manifests list.
    #[serde(default)]
    pub bytes: u64,
}

/// The global grid on the files site (spec 4.7.4 S-3e): where the apps
/// find it – `latest` (the newest version's name, moved last when a
/// version is published) and the versions there, newest first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogueGrid {
    /// `grid/latest`, relative to the catalogue.
    pub latest: String,
    pub versions: Vec<GridVersionRef>,
}

impl CatalogueGrid {
    /// The newest version listed.
    pub fn newest(&self) -> Option<&GridVersionRef> {
        self.versions
            .iter()
            .max_by(|a, b| (a.created_unix_s, &a.version).cmp(&(b.created_unix_s, &b.version)))
    }

    /// The version named `version`.
    pub fn version(&self, version: &str) -> Option<&GridVersionRef> {
        self.versions.iter().find(|v| v.version == version)
    }
}

/// The catalogue.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Catalogue {
    pub format: u32,
    pub generated_unix_s: i64,
    #[serde(default = "one")]
    pub min_reader: u32,
    pub worlds: Vec<CatalogueWorld>,
    /// The global grid (spec 4.7.4 S-3e); older apps ignore it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grid: Option<CatalogueGrid>,
}

fn one() -> u32 {
    1
}

/// A relative path of the catalogue: segments without `..`, `\`, drive
/// letters, empty parts or a leading `/`.
pub fn check_path(path: &str) -> Result<(), String> {
    if path.is_empty()
        || path.starts_with('/')
        || path.contains('\\')
        || path.contains("://")
        || path.contains(['?', '#'])
    {
        return Err(format!("{path:?}: not a relative path"));
    }
    for seg in path.split('/') {
        if seg.is_empty() || seg == "." || seg == ".." || seg.contains(':') {
            return Err(format!("{path:?}: bad path segment {seg:?}"));
        }
    }
    Ok(())
}

/// The last segment of a path (a file name).
pub fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// `path` against the catalogue's URL (`https://h/worlds/catalogue.json`
/// + `pkg/a/1/manifest.json` → `https://h/worlds/pkg/a/1/manifest.json`).
pub fn resolve(catalogue_url: &str, path: &str) -> String {
    crate::stream::sibling_url(catalogue_url, path)
}

/// The port the public hosts' HTTPS was on until 2026-12-17 (spec 11.6).
const LEGACY_HTTPS_PORT: &str = ":44433";

/// A URL of the project's own hosts (`*.newk.it`) without the old
/// external port 44433: `https://ocw.newk.it:44433/join.json` →
/// `https://ocw.newk.it/join.json` (also `wss://`). Everything saved or
/// served before 2026-12-17 (a setting, a join info, a deep link, a
/// catalogue entry) still names that port; the hosts answer on the
/// standard port 443 now. Other hosts and ports are returned unchanged.
pub fn drop_legacy_port(url: &str) -> String {
    let Some((scheme, rest)) = url.split_once("://") else {
        return url.to_owned();
    };
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, tail) = rest.split_at(end);
    let host = authority.strip_suffix(LEGACY_HTTPS_PORT);
    match host {
        Some(h)
            if h.eq_ignore_ascii_case("newk.it")
                || h.to_ascii_lowercase().ends_with(".newk.it") =>
        {
            format!("{scheme}://{h}{tail}")
        }
        _ => url.to_owned(),
    }
}

/// The inverse of [`drop_legacy_port`] for an `https://HOST/…` URL: the
/// port 44433 put back after the host.
pub fn with_legacy_port(url: &str) -> String {
    let Some((scheme, rest)) = url.split_once("://") else {
        return url.to_owned();
    };
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    format!(
        "{scheme}://{}{LEGACY_HTTPS_PORT}{}",
        &rest[..end],
        &rest[end..]
    )
}

impl Catalogue {
    pub fn new(generated_unix_s: i64, worlds: Vec<CatalogueWorld>) -> Self {
        Self {
            format: CATALOGUE_FORMAT,
            generated_unix_s,
            min_reader: 1,
            worlds,
            grid: None,
        }
    }

    /// The URL a ride on the grid opens (spec 4.7.4 S-3e): `version`'s
    /// signed root, or the grid's `latest` (pinned when the ride starts);
    /// `None` when the catalogue lists no grid or not that version.
    pub fn grid_url(&self, catalogue_url: &str, version: Option<&str>) -> Option<String> {
        let g = self.grid.as_ref()?;
        let path = match version {
            Some(v) => g.version(v)?.root.path.clone(),
            None => g.latest.clone(),
        };
        Some(resolve(catalogue_url, &path))
    }

    /// Checks ids, paths and names (spec 4.7.1 *Names*).
    pub fn check(&self) -> Result<(), String> {
        if self.min_reader > READER_VERSION {
            return Err(format!(
                "the world catalogue needs a newer app (reader {} > {READER_VERSION}): update the app",
                self.min_reader
            ));
        }
        for w in &self.worlds {
            ocw_world::manifest::validate_id(&w.id).map_err(|e| format!("catalogue: {e}"))?;
            check_path(&w.package.path)?;
            check_path(&w.manifest.path)?;
            for r in &w.routes {
                if let Some(f) = &r.file {
                    check_path(&f.path)?;
                }
                if let Some(l) = &r.library {
                    check_path(&l.id)?;
                }
            }
            for p in &w.previous {
                check_path(&p.path)?;
            }
            for n in &w.neighbours {
                ocw_world::manifest::validate_id(n).map_err(|e| format!("catalogue: {e}"))?;
            }
            for m in &w.mirrors {
                for a in m.assets.keys().chain(m.assets.values()) {
                    if a.is_empty() || a.contains(['/', '\\']) || a == ".." {
                        return Err(format!("catalogue: {a:?} is not a file name"));
                    }
                }
            }
        }
        if let Some(g) = &self.grid {
            check_path(&g.latest)?;
            for v in &g.versions {
                ocw_world::grid::root::check_version(&v.version)
                    .map_err(|e| format!("catalogue: {e}"))?;
                check_path(&v.root.path)?;
            }
        }
        Ok(())
    }

    /// The world `id` (its newest entry).
    pub fn world(&self, id: &str) -> Option<&CatalogueWorld> {
        self.worlds
            .iter()
            .filter(|w| w.id == id)
            .max_by_key(|w| w.version)
    }

    /// The world whose package (or an older version of it) has this
    /// SHA-256 (a server's join info, spec 4.7.1).
    pub fn by_sha256(&self, sha256: &str) -> Option<(&CatalogueWorld, Option<&Previous>)> {
        let sha = sha256.to_ascii_lowercase();
        for w in &self.worlds {
            if w.package.sha256.eq_ignore_ascii_case(&sha) {
                return Some((w, None));
            }
            if let Some(p) = w
                .previous
                .iter()
                .find(|p| p.sha256.eq_ignore_ascii_case(&sha))
            {
                return Some((w, Some(p)));
            }
        }
        None
    }

    /// Whether this catalogue may replace `cached` (never an older one;
    /// spec 4.7.1 *Signed*).
    pub fn newer_than(&self, cached: &Catalogue) -> bool {
        self.generated_unix_s >= cached.generated_unix_s
    }

    /// The file without a signature (tests, local catalogues).
    pub fn to_unsigned_json(&self) -> String {
        let raw = serde_json::to_string_pretty(self).expect("serializable");
        format!("{{\"signed\":{raw}}}\n")
    }

    /// The file signed by `key` under [`CATALOGUE_CONTEXT`].
    pub fn to_signed_json(&self, key: &SigningKeyPair) -> String {
        let doc = key.sign_document(CATALOGUE_CONTEXT, self);
        serde_json::to_string(&doc).expect("serializable") + "\n"
    }
}

/// The catalogue entry of a published world (`world-builder catalogue`):
/// its manifest's text at `manifest_path` (relative to the catalogue),
/// the package beside it; `root`: which root signed it (`preview`,
/// `production`).
pub fn world_of_manifest(
    manifest_path: &str,
    manifest_text: &str,
    root: &str,
) -> Result<CatalogueWorld, String> {
    check_path(manifest_path)?;
    let signed =
        ocw_world::manifest::SignedManifest::parse(manifest_text).map_err(|e| e.to_string())?;
    let m = &signed.manifest;
    let pkg = m
        .package_file()
        .ok_or_else(|| format!("{manifest_path}: the manifest names no world package"))?;
    let dir = manifest_path.rsplit_once('/').map_or("", |(d, _)| d);
    let beside = |name: &str| {
        if dir.is_empty() {
            name.to_string()
        } else {
            format!("{dir}/{name}")
        }
    };
    let file_ref = |f: &ocw_world::manifest::FileEntry| FileRef {
        path: beside(&f.path),
        size: f.size,
        sha256: f.sha256.to_string(),
    };
    Ok(CatalogueWorld {
        id: m.id.clone(),
        name: m.name.clone(),
        region: RegionInfo {
            bounds: m.bounds.map(|b| [b.south, b.west, b.north, b.east]),
            ..RegionInfo::default()
        },
        version: m.version,
        created_unix_s: m.created_unix_s,
        package_format: m.package_format.clone(),
        min_app: String::new(),
        package: file_ref(pkg),
        manifest: FileRef {
            path: manifest_path.to_string(),
            size: manifest_text.len() as u64,
            sha256: ocw_world::manifest::sha256(manifest_text.as_bytes()).to_string(),
        },
        signer: SignerInfo {
            key_id: signed
                .signing_key()
                .map(|k| k.key_id.to_string())
                .unwrap_or_default(),
            root: if signed.is_signed() {
                root.to_string()
            } else {
                String::new()
            },
        },
        routes: Vec::new(),
        neighbours: Vec::new(),
        group: String::new(),
        previous: Vec::new(),
        mirrors: Vec::new(),
        attribution: m
            .attribution
            .iter()
            .map(|a| a.notice.clone())
            .collect::<Vec<_>>()
            .join("; "),
    })
}

/// The catalogue of a set of published worlds (newest version per id;
/// the older ones as [`Previous`]), sorted by id.
pub fn catalogue_of(generated_unix_s: i64, mut worlds: Vec<CatalogueWorld>) -> Catalogue {
    worlds.sort_by(|a, b| a.id.cmp(&b.id).then(b.version.cmp(&a.version)));
    let mut out: Vec<CatalogueWorld> = Vec::new();
    for w in worlds {
        match out.last_mut() {
            Some(newest) if newest.id == w.id => newest.previous.push(Previous {
                version: w.version,
                sha256: w.package.sha256.clone(),
                path: w.manifest.path.clone(),
            }),
            _ => out.push(w),
        }
    }
    Catalogue::new(generated_unix_s, out)
}

/// A read catalogue: its content and, if signed, the signature.
#[derive(Debug, Clone)]
pub struct LoadedCatalogue {
    pub catalogue: Catalogue,
    signed: Option<SignedDocument>,
}

impl LoadedCatalogue {
    pub fn is_signed(&self) -> bool {
        self.signed.is_some()
    }

    /// Checks the signature chain against `trust` at `now_unix_s` (an
    /// unsigned catalogue is refused: the apps never use one from the
    /// network).
    pub fn verify(
        &self,
        trust: &TrustStore,
        now_unix_s: i64,
    ) -> Result<SigningKeyClaims, VerifyError> {
        let doc = self.signed.as_ref().ok_or(VerifyError::Unsigned)?;
        doc.verify(
            trust,
            CATALOGUE_CONTEXT,
            self.catalogue.generated_unix_s,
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

/// Reads a catalogue file (signed or not) and checks its names; the
/// signature is checked with [`LoadedCatalogue::verify`].
pub fn read(bytes: &[u8]) -> Result<LoadedCatalogue, String> {
    if bytes.len() as u64 > MAX_CATALOGUE_BYTES {
        return Err(format!(
            "the world catalogue is larger than {} MB",
            MAX_CATALOGUE_BYTES >> 20
        ));
    }
    let text = std::str::from_utf8(bytes).map_err(|_| "the world catalogue is not UTF-8")?;
    let probe: Probe<'_> = serde_json::from_str(text).map_err(|e| format!("catalogue: {e}"))?;
    let catalogue: Catalogue =
        serde_json::from_str(probe.signed.get()).map_err(|e| format!("catalogue: {e}"))?;
    catalogue.check()?;
    let signed = if probe.key.is_some() {
        Some(serde_json::from_str::<SignedDocument>(text).map_err(|e| format!("catalogue: {e}"))?)
    } else {
        None
    };
    Ok(LoadedCatalogue { catalogue, signed })
}

/// The catalogue entry of a grid version (`world-builder catalogue`, spec
/// 4.7.4 S-3e): its `root.json` at `path` (relative to the catalogue,
/// `grid/<version>/root.json`). The root must be signed (the apps refuse
/// an unsigned grid from the network) and its version must be its
/// folder's name (what `latest` names). The signature itself is checked
/// by the apps when they open the root.
pub fn grid_version_of_root(path: &str, bytes: &[u8]) -> Result<GridVersionRef, String> {
    check_path(path)?;
    let text = std::str::from_utf8(bytes).map_err(|_| format!("{path}: not UTF-8"))?;
    let probe: Probe<'_> = serde_json::from_str(text).map_err(|e| format!("{path}: {e}"))?;
    if probe.key.is_none() {
        return Err(format!(
            "{path}: not signed (world-builder grid-root DIR --key KEY)"
        ));
    }
    let root: ocw_world::grid::root::RootManifest =
        serde_json::from_str(probe.signed.get()).map_err(|e| format!("{path}: {e}"))?;
    let folder = path
        .strip_suffix(&format!("/{}", ocw_world::grid::root::ROOT_FILE))
        .and_then(|d| d.rsplit('/').next())
        .unwrap_or_default();
    if folder != root.version {
        return Err(format!(
            "{path}: its version {:?} is not its folder's name",
            root.version
        ));
    }
    Ok(GridVersionRef {
        version: root.version.clone(),
        root: FileRef {
            path: path.into(),
            size: bytes.len() as u64,
            sha256: ocw_world::manifest::sha256(bytes).to_string(),
        },
        created_unix_s: root.created_unix_s,
        zones: root.zones.iter().map(|z| z.zone.clone()).collect(),
        bytes: root.manifests.iter().map(|m| m.bytes).sum(),
    })
}

#[cfg(test)]
mod tests {
    /// Saved settings and old join infos name the old external port.
    #[test]
    fn the_old_port_44433_of_our_hosts_is_dropped() {
        for (old, new) in [
            (
                "https://ocw.newk.it:44433/join.json",
                "https://ocw.newk.it/join.json",
            ),
            ("wss://ocw.newk.it:44433", "wss://ocw.newk.it"),
            (
                "https://OCW-files.newk.it:44433/worlds/catalogue.json?x=1",
                "https://OCW-files.newk.it/worlds/catalogue.json?x=1",
            ),
            (
                "https://ocw.newk.it/join.json",
                "https://ocw.newk.it/join.json",
            ),
            (
                "https://example.org:44433/join.json",
                "https://example.org:44433/join.json",
            ),
            ("https://ocw.newk.it:8443/x", "https://ocw.newk.it:8443/x"),
            (
                "https://ocw.newk.it.evil.example:44433/",
                "https://ocw.newk.it.evil.example:44433/",
            ),
            ("no url", "no url"),
        ] {
            assert_eq!(drop_legacy_port(old), new, "{old}");
        }
    }

    /// Spec 4.7.4 S-3e: the catalogue lists the grid's versions (signed
    /// roots by size and SHA-256, newest found), the apps find a version's
    /// root or `latest` from it; an unsigned root, a root in another
    /// version's folder and bad names are refused; a catalogue with a grid
    /// round-trips signed, and one without stays as before.
    #[test]
    fn the_catalogue_lists_the_grid_versions() {
        let (_, key) = crate::load::tests::keys();
        let mut versions = Vec::new();
        for (v, t) in [("2026.12.05", 100), ("2026.12.06", 200)] {
            let built = ocw_world::grid::root::build(None, None, v, t).unwrap();
            let signed = ocw_world::grid::root::to_signed_json(&built.root, &key);
            let path = format!("{GRID_DIR}/{v}/root.json");
            let r = grid_version_of_root(&path, signed.as_bytes()).unwrap();
            assert_eq!(r.version, v);
            assert_eq!(
                r.root.sha256,
                ocw_world::manifest::sha256(signed.as_bytes()).to_string()
            );
            assert_eq!(r.created_unix_s, t);
            versions.push(r);
            let unsigned = ocw_world::grid::root::to_unsigned_json(&built.root);
            assert!(grid_version_of_root(&path, unsigned.as_bytes()).is_err());
            assert!(grid_version_of_root("grid/other/root.json", signed.as_bytes()).is_err());
        }
        let mut c = Catalogue::new(300, vec![world("test/valley", 4)]);
        c.grid = Some(CatalogueGrid {
            latest: format!("{GRID_DIR}/latest"),
            versions,
        });
        c.check().unwrap();
        let g = c.grid.as_ref().unwrap();
        assert_eq!(g.newest().unwrap().version, "2026.12.06");
        let url = "https://h.invalid/worlds/catalogue.json";
        assert_eq!(
            c.grid_url(url, None).as_deref(),
            Some("https://h.invalid/worlds/grid/latest")
        );
        assert_eq!(
            c.grid_url(url, Some("2026.12.05")).as_deref(),
            Some("https://h.invalid/worlds/grid/2026.12.05/root.json")
        );
        assert!(c.grid_url(url, Some("2026.12.01")).is_none());
        let loaded = read(c.to_signed_json(&key).as_bytes()).unwrap();
        assert_eq!(loaded.catalogue, c);
        // Without a grid: no field written, none read.
        let plain = Catalogue::new(1, vec![world("test/a", 2)]);
        assert!(!plain.to_unsigned_json().contains("\"grid\""));
        assert!(plain.grid_url(url, None).is_none());
        // Bad names refused.
        let mut bad = c.clone();
        bad.grid.as_mut().unwrap().versions[0].root.path = "../grid/x/root.json".into();
        assert!(bad.check().is_err());
        let mut bad = c.clone();
        bad.grid.as_mut().unwrap().versions[0].version = "a/b".into();
        assert!(bad.check().is_err());
    }

    #[test]
    fn a_published_tree_becomes_a_catalogue_with_the_older_versions() {
        let (_, key) = crate::load::tests::keys();
        let mut entries = Vec::new();
        for v in [3u64, 4] {
            let mut m = ocw_world::manifest::Manifest::new(
                "test/valley",
                "Fictional Valley",
                v,
                100,
                "test",
                vec![],
            )
            .unwrap();
            m.add_file("valley.ocwpkg", format!("bytes {v}").as_bytes())
                .unwrap();
            let text = ocw_world::manifest::SignedManifest::signed(&m, &key).to_json();
            let path = format!("pkg/test/valley/{v}/manifest.json");
            entries.push(world_of_manifest(&path, &text, "preview").unwrap());
        }
        let c = catalogue_of(200, entries);
        c.check().unwrap();
        assert_eq!(c.worlds.len(), 1);
        let w = &c.worlds[0];
        assert_eq!(w.version, 4);
        assert_eq!(w.package.path, "pkg/test/valley/4/valley.ocwpkg");
        assert_eq!(w.signer.root, "preview");
        assert_eq!(w.previous.len(), 1);
        assert_eq!(w.previous[0].version, 3);
        assert!(c.by_sha256(&w.previous[0].sha256).unwrap().1.is_some());
        assert!(world_of_manifest("../x/manifest.json", "{}", "preview").is_err());
    }

    use super::*;
    use ocw_world::manifest::RootKeyPair;

    pub(crate) fn world(id: &str, version: u64) -> CatalogueWorld {
        let base = format!("{PACKAGES_DIR}/{id}/{version}");
        let file = id.rsplit('/').next().unwrap();
        CatalogueWorld {
            id: id.into(),
            name: "Fictional Valley".into(),
            region: RegionInfo {
                country: "Fictionia".into(),
                area: "Valley".into(),
                bounds: Some([47.0, 9.4, 47.3, 9.7]),
            },
            version,
            created_unix_s: 1_000,
            package_format: "OCWPKG02".into(),
            min_app: "0.2.7".into(),
            package: FileRef {
                path: format!("{base}/{file}.ocwpkg"),
                size: 300_000_000,
                sha256: "ab".repeat(32),
            },
            manifest: FileRef {
                path: format!("{base}/manifest.json"),
                size: 9_000,
                sha256: "cd".repeat(32),
            },
            signer: SignerInfo {
                key_id: "0e304f1125d98d87".into(),
                root: "preview".into(),
            },
            routes: vec![RouteRef {
                name: "Valley loop".into(),
                slug: "valley-loop".into(),
                km: 30.0,
                climb_m: 400.0,
                file: Some(FileRef {
                    path: format!("{base}/valley-loop.route"),
                    size: 20_000,
                    sha256: "ef".repeat(32),
                }),
                library: Some(LibraryRef {
                    id: "valley/valley-loop".into(),
                    version: 2,
                }),
            }],
            neighbours: vec![],
            group: String::new(),
            previous: vec![Previous {
                version: version - 1,
                sha256: "12".repeat(32),
                path: format!("{PACKAGES_DIR}/{id}/{}/manifest.json", version - 1),
            }],
            mirrors: vec![Mirror {
                kind: "github".into(),
                repo: "newkit/OCW".into(),
                tag: "web-preview-worlds".into(),
                base: String::new(),
                assets: [(format!("{file}.ocwpkg"), format!("{file}-{version}.ocwpkg"))].into(),
            }],
            attribution: "© OpenStreetMap contributors".into(),
        }
    }

    fn key(root: &RootKeyPair, seed: u8) -> SigningKeyPair {
        let cert = root.certify(
            "catalogue signer",
            SigningKeyPair::public_key_of([seed; 32]),
            0,
            10_000_000,
        );
        SigningKeyPair::new([seed; 32], cert).unwrap()
    }

    #[test]
    fn a_signed_catalogue_round_trips_and_is_checked() {
        let root = RootKeyPair::from_seed("preview root", [3; 32]);
        let cat = Catalogue::new(5_000, vec![world("test/fictional-valley", 4)]);
        let text = cat.to_signed_json(&key(&root, 4));
        let loaded = read(text.as_bytes()).unwrap();
        assert!(loaded.is_signed());
        assert_eq!(loaded.catalogue, cat);
        // The route's library entry (spec 2.7 *The route library*) is read
        // back; a route without one writes no field; a bad id is refused.
        assert_eq!(
            loaded.catalogue.worlds[0].routes[0].library,
            Some(LibraryRef {
                id: "valley/valley-loop".into(),
                version: 2
            })
        );
        let mut plain = cat.clone();
        plain.worlds[0].routes[0].library = None;
        assert!(!plain.to_unsigned_json().contains("\"library\""));
        let mut bad = cat.clone();
        bad.worlds[0].routes[0].library.as_mut().unwrap().id = "../x".into();
        assert!(bad.check().is_err());
        let trust = TrustStore::new([root.public()]);
        loaded.verify(&trust, 6_000).unwrap();
        // Another root: refused.
        let other = TrustStore::new([RootKeyPair::from_seed("x", [9; 32]).public()]);
        assert!(loaded.verify(&other, 6_000).is_err());
        // A changed byte in the signed part: refused.
        let tampered = text.replace("Fictional Valley", "Fictional Va1ley");
        assert!(
            read(tampered.as_bytes())
                .unwrap()
                .verify(&trust, 6_000)
                .is_err()
        );
        // Unsigned: read, but never trusted.
        let unsigned = read(cat.to_unsigned_json().as_bytes()).unwrap();
        assert!(matches!(
            unsigned.verify(&trust, 6_000),
            Err(VerifyError::Unsigned)
        ));
        // A revoked signing key: refused.
        let mut revoked = trust.clone();
        revoked.revoked.push(key(&root, 4).claims().key_id);
        assert!(loaded.verify(&revoked, 6_000).is_err());
    }

    #[test]
    fn unknown_fields_are_ignored_and_bad_names_refused() {
        let mut v: serde_json::Value =
            serde_json::from_str(&Catalogue::new(1, vec![world("test/a", 2)]).to_unsigned_json())
                .unwrap();
        v["signed"]["future_field"] = serde_json::json!({"x": 1});
        v["signed"]["worlds"][0]["also_new"] = serde_json::json!(true);
        assert!(read(v.to_string().as_bytes()).is_ok());
        // Missing optional fields: defaults.
        let minimal = r#"{"signed":{"format":1,"generated_unix_s":1,"worlds":[{"id":"test/a","name":"A","version":1,"package":{"path":"pkg/test/a/1/a.ocwpkg","size":1,"sha256":"00"},"manifest":{"path":"pkg/test/a/1/manifest.json","size":1,"sha256":"00"}}]}}"#;
        let c = read(minimal.as_bytes()).unwrap().catalogue;
        assert_eq!(c.min_reader, 1);
        assert!(c.worlds[0].routes.is_empty());
        for bad in [
            "../etc/passwd",
            "/abs/x",
            "pkg/../../x",
            "C:/x",
            "a\\b",
            "pkg//x",
            "https://h/x",
        ] {
            let mut w = world("test/a", 2);
            w.package.path = bad.into();
            let t = Catalogue::new(1, vec![w]).to_unsigned_json();
            assert!(read(t.as_bytes()).is_err(), "{bad}");
        }
        let mut w = world("test/a", 2);
        w.id = "Bad Id".into();
        assert!(read(Catalogue::new(1, vec![w]).to_unsigned_json().as_bytes()).is_err());
        let mut w = world("test/a", 2);
        w.mirrors[0].assets.insert("a.ocwpkg".into(), "../x".into());
        assert!(read(Catalogue::new(1, vec![w]).to_unsigned_json().as_bytes()).is_err());
        // Too large.
        let big = vec![b' '; (MAX_CATALOGUE_BYTES + 1) as usize];
        assert!(read(&big).unwrap_err().contains("larger"));
        // A newer reader needed.
        let mut c = Catalogue::new(1, vec![]);
        c.min_reader = READER_VERSION + 1;
        assert!(
            read(c.to_unsigned_json().as_bytes())
                .unwrap_err()
                .contains("newer app")
        );
    }

    #[test]
    fn paths_resolve_against_a_url_with_a_port() {
        let url = "https://ocw-files.newk.it/worlds/catalogue.json";
        assert_eq!(
            resolve(url, "pkg/europe/andorra/27/manifest.json"),
            "https://ocw-files.newk.it/worlds/pkg/europe/andorra/27/manifest.json"
        );
        let w = world("europe/andorra", 27);
        assert_eq!(
            w.mirror_urls("andorra.ocwpkg"),
            vec![
                "https://github.com/newkit/OCW/releases/download/web-preview-worlds/andorra-27.ocwpkg"
            ]
        );
        assert!(w.mirror_urls("manifest.json").is_empty());
        let m = Mirror {
            kind: "url".into(),
            repo: String::new(),
            tag: String::new(),
            base: "http://127.0.0.1:9/m/".into(),
            assets: BTreeMap::new(),
        };
        assert_eq!(
            m.url_of("a.ocwpkg").unwrap(),
            "http://127.0.0.1:9/m/a.ocwpkg"
        );
        assert_eq!(file_name("pkg/a/1/a.ocwpkg"), "a.ocwpkg");
    }

    #[test]
    fn older_catalogues_are_refused_and_worlds_found_by_hash() {
        let old = Catalogue::new(100, vec![world("test/a", 2)]);
        let new = Catalogue::new(200, vec![world("test/a", 3)]);
        assert!(new.newer_than(&old));
        assert!(!old.newer_than(&new));
        assert_eq!(new.world("test/a").unwrap().version, 3);
        let (w, prev) = new.by_sha256(&"AB".repeat(32)).unwrap();
        assert_eq!((w.version, prev.is_none()), (3, true));
        let (_, prev) = new.by_sha256(&"12".repeat(32)).unwrap();
        assert_eq!(prev.unwrap().version, 2);
        assert!(new.by_sha256("ff").is_none());
        assert_eq!(world("test/a", 2).download_bytes(), 300_020_000);
    }
}
