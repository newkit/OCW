//! A world ridden from its grid files (spec 4.7.4 S-3a, migration step 3):
//! a zone of a grid version streams like a package. Its graph blocks are
//! joined into the base ([`ocw_world::grid::assemble`]), and its tiles are
//! the chunks of a **virtual package file** – the tile records one after
//! the other, each served from its `.ocwtile` by a range read and checked
//! against the SHA-256 in the version index – so the driver, the tile
//! residency, the prefetch rules and the chunk cache work on the grid's
//! tiles as they do on a package's (S-1, S-2). Pure: the files come
//! through any [`RangeFetch`] (local files on the desktop, HTTP later).

use std::collections::BTreeMap;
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
    /// the version index (the file's identity).
    pub fn new(
        zone: &ZoneEntry,
        file_name: &str,
        index_sha: ocw_world::manifest::Sha256Hash,
    ) -> Result<Self, String> {
        let keys = zone.tile_keys()?;
        let mut chunks = Vec::with_capacity(keys.len());
        let mut segments = Vec::with_capacity(keys.len());
        let mut ortho = BTreeMap::new();
        let mut at = 0u64;
        for (k, t) in keys {
            chunks.push(Chunk {
                name: format!("tile {},{}", k.x, k.z),
                offset: at,
                size: t.record.size,
                sha256: t.record.sha256,
            });
            segments.push((at..at + t.record.size, t.path.clone(), t.record.offset));
            if let Some(o) = t.ortho {
                ortho.insert(k, (t.path.clone(), o.range(), o.sha256));
            }
            at += t.record.size;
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
        let id = format!("local/grid-{}", zone.zone.to_ascii_lowercase());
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
    /// The manifest's URL and its (unsigned) JSON.
    pub manifest_url: String,
    pub manifest: Vec<u8>,
    pub layout: std::sync::Arc<GridLayout>,
}

impl<F: RangeFetch> RangeFetch for GridFetch<F> {
    async fn get(&self, url: &str, range: Option<Range<u64>>) -> Result<HttpResponse, String> {
        if url == self.manifest_url {
            return Ok(HttpResponse {
                status: 200,
                body: self.manifest.clone(),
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
/// `grid.json`, with an optional `#ZONE` (the browser's `?world=`).
pub fn is_grid_url(spec: &str) -> bool {
    let path = match spec.rsplit_once(ZONE_SEP) {
        Some((p, z)) if ocw_world::geo::UtmZone::parse(z).is_some() => p,
        _ => spec,
    };
    path.ends_with(ocw_world::grid::files::INDEX_FILE)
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
}

impl GridOpened {
    /// The fetch the driver uses: the virtual package file over `inner`.
    pub fn fetch<F>(&self, inner: F) -> GridFetch<F> {
        GridFetch {
            inner,
            base: self.base_url.clone(),
            file_url: self.base.file_url.clone(),
            manifest_url: format!("{}{}", self.base_url, super::MANIFEST_FILE),
            manifest: ocw_world::manifest::SignedManifest::unsigned(&self.base.manifest)
                .to_json()
                .into_bytes(),
            layout: self.layout.clone(),
        }
    }
}

async fn get_all<F: RangeFetch>(fetch: &F, url: &str) -> Result<Vec<u8>, String> {
    let r = fetch.get(url, None).await?;
    if r.status != 200 {
        return Err(format!("{url}: HTTP status {}", r.status));
    }
    Ok(r.body)
}

/// Opens zone `spec`'s grid (`…/grid.json[#ZONE]`) through `fetch`: the
/// index, the zone's blocks (each checked against its SHA-256 in the
/// index) joined into the base. Unsigned (the grid's signatures come with
/// S-3c): refused unless `policy` lets unsigned worlds load with a
/// warning.
pub async fn open_base<F: RangeFetch>(
    fetch: &F,
    spec: &str,
    policy: ocw_world::manifest::UnsignedPolicy,
) -> Result<GridOpened, String> {
    let (dir, zone) = split_spec(spec);
    let base_url = if dir.ends_with('/') {
        dir
    } else {
        format!("{dir}/")
    };
    let index_url = format!("{base_url}{}", ocw_world::grid::files::INDEX_FILE);
    let text = get_all(fetch, &index_url).await?;
    let index = GridIndex::parse(&String::from_utf8_lossy(&text))?;
    let zone = pick_zone(&index, zone.as_deref())?.clone();
    let trust =
        ocw_world::manifest::apply_policy(Err(ocw_world::manifest::VerifyError::Unsigned), policy)
            .map_err(|e| format!("{index_url}: {e}"))?;
    let mut blocks = Vec::with_capacity(zone.blocks.len());
    for b in &zone.blocks {
        let bytes = get_all(fetch, &format!("{base_url}{}", b.path)).await?;
        if sha256(&bytes) != b.sha256 || bytes.len() as u64 != b.size {
            return Err(format!(
                "{}: does not match its SHA-256 in the grid index",
                b.path
            ));
        }
        blocks.push(bytes);
    }
    let a = ocw_world::grid::assemble::assemble(&zone, &blocks)?;
    let file_name = format!("grid-{}.ocwgrid", zone.zone.to_ascii_lowercase());
    let layout = std::sync::Arc::new(GridLayout::new(&zone, &file_name, index_hash(&text))?);
    let manifest = layout.manifest(&zone, &index.version)?;
    Ok(GridOpened {
        base: super::driver::StreamBase {
            package: a.package,
            manifest,
            trust,
            file: layout.entry.clone(),
            file_url: format!("{base_url}{file_name}"),
        },
        layout,
        base_url,
        whole_graph: a.whole_graph,
        zone,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
