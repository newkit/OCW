//! The files site as a source of region downloads (spec 4.7.4 *Region
//! downloads*, R-2's `RegionSource` over HTTP; S-2): *Keep for offline*
//! fetches every chunk of a region's tiles from the package on the files
//! site – its manifest verified by the trust store first (never an
//! unsigned or untrusted one), then each chunk by a range request, checked
//! against the manifest's SHA-256 (the caller checks it again before
//! storing it) – through [`crate::http::HttpRangeFetch`]: pinned hosts,
//! `If-Range`, the back-off and the mirrors.
//!
//! The kept chunks land content-addressed in `<world cache>/regions/
//! chunks/` ([`crate::stream::disk::RegionChunks`]), where the streamed
//! world reads them first and never evicts them.

use std::collections::BTreeMap;

use ocw_world::manifest::{Chunk, FileEntry, TrustStore, UnsignedPolicy};

use crate::http::HttpRangeFetch;
use crate::stream::{MANIFEST_FILE, WorldRef};

/// A package of the files site as a region source offers it (R-2's
/// `SourcePackage`).
#[derive(Debug, Clone, PartialEq)]
pub struct SitePackage {
    pub id: String,
    pub version: u64,
    pub file: FileEntry,
    /// The package file's URL.
    pub url: String,
}

/// Packages on a files site (`base`: where `world-builder publish`
/// output is served; a world is `ID` → `<base>ID/latest`).
pub struct HttpRegionSource {
    pub http: HttpRangeFetch,
    pub base: String,
    pub trust: TrustStore,
    pub now_unix_s: i64,
    known: BTreeMap<String, SitePackage>,
}

impl HttpRegionSource {
    pub fn new(http: HttpRangeFetch, base: &str, trust: TrustStore, now_unix_s: i64) -> Self {
        Self {
            http,
            base: base.into(),
            trust,
            now_unix_s,
            known: BTreeMap::new(),
        }
    }

    fn text(&self, url: &str) -> Result<String, String> {
        let r = self.http.get_blocking(url, None)?;
        if r.status != 200 {
            return Err(format!("{url}: HTTP status {}", r.status));
        }
        String::from_utf8(r.body).map_err(|_| format!("{url}: not text"))
    }

    /// The newest package of `world`, its manifest verified (R-2's
    /// `RegionSource::package`).
    pub fn package(&mut self, world: &str) -> Result<SitePackage, String> {
        let manifest_url = match WorldRef::parse(world, &self.base)? {
            WorldRef::Manifest(u) => u,
            WorldRef::Latest { id, latest_url } => {
                let v = self.text(&latest_url)?;
                let v: u64 = v
                    .trim()
                    .parse()
                    .map_err(|_| format!("{latest_url}: not a version"))?;
                let base = if self.base.is_empty() || self.base.ends_with('/') {
                    self.base.clone()
                } else {
                    format!("{}/", self.base)
                };
                format!("{base}{id}/{v}/{MANIFEST_FILE}")
            }
        };
        let text = self.text(&manifest_url)?;
        let (signed, _) = crate::stream::accept_manifest(
            &text,
            &self.trust,
            UnsignedPolicy::Refuse,
            self.now_unix_s,
        )
        .map_err(|e| format!("{manifest_url}: {e}"))?;
        let m = &signed.manifest;
        let file = m
            .package_file()
            .ok_or_else(|| format!("{manifest_url}: names no world package"))?
            .clone();
        let dir = manifest_url
            .rsplit_once('/')
            .map_or(String::new(), |(d, _)| format!("{d}/"));
        let p = SitePackage {
            id: m.id.clone(),
            version: m.version,
            url: format!("{dir}{}", file.path),
            file,
        };
        self.known.insert(world.to_string(), p.clone());
        Ok(p)
    }

    /// The bytes of `chunk` of that package, checked against its hash
    /// (R-2's `RegionSource::chunk`): a damaged answer is fetched again
    /// (from the mirror, if one is set).
    pub fn chunk(&mut self, world: &str, version: u64, chunk: &Chunk) -> Result<Vec<u8>, String> {
        let p = match self.known.get(world) {
            Some(p) if p.version == version => p.clone(),
            _ => {
                let p = self.package(world)?;
                if p.version != version {
                    return Err(format!(
                        "{world}: the site has version {} now, not {version}",
                        p.version
                    ));
                }
                p
            }
        };
        let range = chunk.offset..chunk.offset + chunk.size;
        for attempt in 0..3 {
            let r = self.http.get_blocking(&p.url, Some(range.clone()))?;
            if r.status != 206 && r.status != 200 {
                return Err(format!("{}: HTTP status {}", p.url, r.status));
            }
            if ocw_world::manifest::sha256(&r.body) == chunk.sha256 {
                return Ok(r.body);
            }
            if attempt == 0 {
                use crate::stream::load::RangeFetch;
                // The mirror from now on, when there is one.
                let _ = self.http.damaged(&p.url);
            }
        }
        Err(format!(
            "{}: {} did not match its SHA-256 three times",
            p.url, chunk.name
        ))
    }
}

/// R-2's region downloads from the files site: the Regions page's and the
/// World menu's *Download* (spec 4.7.4 S-2, R-2).
impl crate::regions::RegionSource for HttpRegionSource {
    fn package(&mut self, world: &str) -> Result<crate::regions::SourcePackage, String> {
        let p = HttpRegionSource::package(self, world)?;
        Ok(crate::regions::SourcePackage {
            id: p.id,
            version: p.version,
            file: p.file,
        })
    }

    /// R-2's plan names a chunk by its name and SHA-256 (its offset may
    /// differ between versions and sources): the offset comes from the
    /// site's verified manifest.
    fn chunk(&mut self, world: &str, version: u64, chunk: &Chunk) -> Result<Vec<u8>, String> {
        let same = |c: &&Chunk| c.name == chunk.name && c.sha256 == chunk.sha256;
        let known = self
            .known
            .get(world)
            .filter(|p| p.version == version)
            .and_then(|p| p.file.chunks.iter().find(same).cloned());
        let c =
            match known {
                Some(c) => c,
                None => {
                    let p = HttpRegionSource::package(self, world)?;
                    if p.version != version {
                        return Err(format!(
                            "{world}: the site has version {} now, not {version}",
                            p.version
                        ));
                    }
                    p.file.chunks.iter().find(same).cloned().ok_or_else(|| {
                        format!("{world}: no chunk {} in its manifest", chunk.name)
                    })?
                }
            };
        HttpRegionSource::chunk(self, world, version, &c)
    }
}

/// Where a files site keeps its packages: `pkg/` beside its catalogue
/// (`https://…/worlds/catalogue.json` → `https://…/worlds/pkg/`), a world
/// `ID` at `pkg/ID/latest`.
pub fn packages_base(catalogue_url: &str) -> String {
    crate::stream::sibling_url(catalogue_url, "pkg/")
}

/// What [`keep_area`] did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct KeepStats {
    /// Chunks of the region (base and tiles) and those fetched now (the
    /// others were kept already).
    pub chunks: usize,
    pub fetched: usize,
    pub tiles: usize,
    /// Bytes fetched now and bytes of the region in all.
    pub fetched_bytes: u64,
    pub bytes: u64,
}

/// *Keep for offline* of a package-based region (spec 4.7.4 S-2): the
/// package's base (its package-wide sections, without the orthophotos the
/// streamed desktop leaves out) and every tile within `rings` of the tile
/// under `centre` (package metres), fetched from the files site and kept
/// in `regions` (pinned: never evicted, read first by the stream).
pub fn keep_area(
    source: &mut HttpRegionSource,
    world: &str,
    centre: [f64; 2],
    rings: i32,
    regions: &crate::stream::disk::RegionChunks,
    progress: &mut dyn FnMut(&KeepStats),
) -> Result<KeepStats, String> {
    use crate::stream::cache::PinnedChunks;
    use crate::stream::plan::{base_chunks, tile_chunks, tiles_around};
    let p = source.package(world)?;
    let tiles = tile_chunks(&p.file);
    let size = tile_size_of(&p.file, source, world, p.version)?;
    let around = tiles_around(
        &tiles,
        ocw_world::package::TileKey::containing(centre, size),
        rings,
    );
    let mut wanted: Vec<usize> = base_chunks(&p.file)
        .into_iter()
        .filter(|&i| !p.file.chunks[i].name.contains("ORTC"))
        .collect();
    wanted.extend(around.iter().filter_map(|k| tiles.get(k).copied()));
    let mut st = KeepStats {
        chunks: wanted.len(),
        tiles: around.len(),
        bytes: wanted.iter().map(|&i| p.file.chunks[i].size).sum(),
        ..KeepStats::default()
    };
    for &i in &wanted {
        let c = &p.file.chunks[i];
        if regions.has(c) {
            continue;
        }
        let b = source.chunk(world, p.version, c)?;
        regions.put(c, &b)?;
        st.fetched += 1;
        st.fetched_bytes += c.size;
        progress(&st);
    }
    Ok(st)
}

/// The package's tile size (m), from its header chunk.
fn tile_size_of(
    file: &FileEntry,
    source: &mut HttpRegionSource,
    world: &str,
    version: u64,
) -> Result<f64, String> {
    let head = file
        .chunks
        .iter()
        .find(|c| c.name == "header")
        .ok_or("the package has no header chunk")?
        .clone();
    let bytes = source.chunk(world, version, &head)?;
    let h = ocw_world::package::read_package_head(&bytes)?;
    Ok(f64::from(h.tile_size_m))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::{HostList, HttpConfig};

    /// Keep for offline over HTTP: the package of the files site is found,
    /// its manifest checked, every chunk fetched and checked; a corrupt
    /// answer is fetched again; an untrusted site's package is refused
    /// before any chunk.
    #[test]
    fn a_region_is_kept_from_the_files_site() {
        let site = crate::stream::file::tests::site();
        let source = |trust| {
            HttpRegionSource::new(
                HttpRangeFetch::new(HttpConfig::fast(HostList::local_only())),
                &format!("{}/w/", site.server.url()),
                trust,
                crate::load::tests::NOW,
            )
        };
        let mut s = source(site.trust());
        let p = s.package("test/mini").unwrap();
        assert_eq!((p.id.as_str(), p.version), ("test/mini", 3));
        let c = p
            .file
            .chunks
            .iter()
            .find(|c| c.name == "tile 0,0")
            .unwrap()
            .clone();
        site.server
            .corrupt("w/test/mini/3/mini.ocwpkg", c.offset + 1, 1);
        let b = s.chunk("test/mini", 3, &c).unwrap();
        assert_eq!(
            b,
            site.bytes[c.offset as usize..(c.offset + c.size) as usize]
        );
        for c in &p.file.chunks {
            s.chunk("test/mini", 3, c).unwrap();
        }
        // Keep for offline of the tiles around (100, 100): the base and
        // those tiles land in the regions' store, a second time nothing is
        // fetched.
        let dir = tempfile::tempdir().unwrap();
        let regions = crate::stream::disk::RegionChunks::in_cache(dir.path());
        let first = keep_area(
            &mut s,
            "test/mini",
            [100.0, 100.0],
            1,
            &regions,
            &mut |_| {},
        )
        .unwrap();
        assert!(
            first.tiles >= 1 && first.fetched == first.chunks,
            "{first:?}"
        );
        let again = keep_area(
            &mut s,
            "test/mini",
            [100.0, 100.0],
            1,
            &regions,
            &mut |_| {},
        )
        .unwrap();
        assert_eq!(again.fetched, 0);
        let mut stranger = source(TrustStore::default());
        let before = site.server.log().len();
        assert!(stranger.package("test/mini").is_err());
        assert!(
            site.server.log()[before..]
                .iter()
                .all(|l| !l.path.ends_with(".ocwpkg"))
        );
    }

    /// R-2's engine over the files site (the Regions page's and the World
    /// menu's Download, the package not on this computer): the region's
    /// base and tile land content-addressed, verified; the site's packages
    /// sit beside its catalogue.
    #[test]
    fn the_region_engine_downloads_from_the_files_site() {
        let site = crate::stream::file::tests::site();
        let source = HttpRegionSource::new(
            HttpRangeFetch::new(HttpConfig::fast(HostList::local_only())),
            &format!("{}/w/", site.server.url()),
            site.trust(),
            crate::load::tests::NOW,
        );
        use crate::regions::{
            Command, Engine, FirstOf, MemoryRegionStore, MemorySource, RegionRequest, State,
        };
        let mut e = Engine::open(
            FirstOf::new(MemorySource::default(), source),
            MemoryRegionStore::default(),
        );
        e.handle(Command::Download(RegionRequest {
            id: "ready:mini".into(),
            name: "Mini".into(),
            worlds: [("test/mini".to_string(), vec![(0, 0)])].into(),
            estimate: 1,
            far_points: Vec::new(),
        }));
        for _ in 0..1000 {
            if e.step(u64::MAX).is_none() {
                break;
            }
        }
        let st = e.status();
        let r = st.region("ready:mini").unwrap();
        assert_eq!(r.state, Some(State::Done), "{r:?}");
        assert!(r.done > 0 && r.done == r.total, "{r:?}");
        assert!(!e.store.chunks.is_empty());
        for (k, b) in &e.store.chunks {
            assert_eq!(&ocw_world::manifest::sha256(b).to_string(), k);
        }

        assert_eq!(
            packages_base("https://files.example.org/worlds/catalogue.json"),
            "https://files.example.org/worlds/pkg/"
        );
    }
}
