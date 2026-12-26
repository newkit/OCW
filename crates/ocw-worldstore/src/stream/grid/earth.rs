//! A ride from the earth root (spec 4.7.5 *E4c – built*): both apps open
//! `earth/root.json` – or `earth/versions/<version>.json`, the version a
//! session pinned (W7) – check its signature, and pin its version and the
//! SHA-256 of its file for the whole ride. Then only the super-squares and
//! square manifests around the ride's start are read (each checked by its
//! size and SHA-256 in the level above), across zone seams and band edges
//! ([`squares_around`]), and turned into the zones of a [`GridVersion`]
//! whose files are named by content (`objects/AA/<sha256>`): every block
//! and tile streams through the existing driver, residency, prefetch and
//! caches, and a file unchanged between two earth versions is the same
//! object – never fetched again. Tiles the coverage bitmaps mark sea,
//! far-only or unknown are not listed as built tiles.
//!
//! Each zone's frame (the metres its blocks and tiles are in) is the
//! frame of the region's block at the start ([`block_frame`]): the earth
//! root lists no zones. Pure and wasm-safe: the files come through any
//! [`RangeFetch`] and [`super::super::ChunkStore`].

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use ocw_world::geo::UtmZone;
use ocw_world::grid::earth::{
    self, AROUND_REACH_M, CONNECTED_REACH_M, EarthCoverage, OpenedEarth, block_frame, object_path,
    open_earth, squares_around, squares_connected,
};
use ocw_world::grid::files::{BlockEntry, GridIndex, INDEX_FORMAT, TileEntry, ZoneEntry};
use ocw_world::grid::root::{BlockManifest, Square};
use ocw_world::grid::routes::ZoneRoute;
use ocw_world::grid::{GridBlock, GridTile};
use ocw_world::lod::index::{LOD_INDEX_FORMAT, LodEntry, LodIndex};
use ocw_world::manifest::{Sha256Hash, sha256};

use super::{
    GridSource, GridVersion, IndexKind, IndexParams, fetch_block, get_all, kept, pin_name, put_kept,
};
use crate::stream::load::RangeFetch;

/// How many earlier versions a ride walks back along the root's
/// `previous` chain to find the version a session names by its hash only.
pub const MAX_PREVIOUS_STEPS: usize = 64;

/// What an earth ride pinned and read (spec 4.7.5 *E4c – built*, W7).
#[derive(Debug, Clone)]
pub struct EarthRide {
    /// The earth version ("2026.12.21.3") and the SHA-256 of its root file:
    /// its identity, kept for the whole ride.
    pub version: String,
    pub sha256: Sha256Hash,
    /// The earth folder's URL (ending in `/`).
    pub earth_url: String,
    /// Where the ride starts (degrees).
    pub start: (f64, f64),
    /// The squares read, and the super-squares they came from.
    pub squares: Vec<String>,
    pub supers: Vec<String>,
    /// The regions merged into this version whose squares the ride read.
    pub regions: Vec<String>,
    /// The coverage of the squares read.
    pub coverage: Arc<EarthCoverage>,
    /// Tiles listed in the manifests but not built by their coverage
    /// (left out).
    pub not_built: usize,
}

/// The root file as read (not yet checked).
pub(super) struct RootRead {
    pub root_url: String,
    pub bytes: Vec<u8>,
    pub offline: bool,
}

/// Whether `bytes` are an earth root (`{"signed": {"supers": …}}`) rather
/// than a per-region root.
pub fn is_earth_root(bytes: &[u8]) -> bool {
    serde_json::from_slice::<serde_json::Value>(bytes)
        .ok()
        .is_some_and(|v| v.get("signed").and_then(|s| s.get("supers")).is_some())
}

/// The earth folder of a source: `…/earth/` for its `root.json`, the
/// parent of `versions/` for a version's file.
pub fn earth_dir(src: &GridSource) -> String {
    match src.kind {
        IndexKind::EarthVersion => {
            let d = src.dir.trim_end_matches(['/', '\\']);
            match d.rsplit_once(['/', '\\']) {
                Some((parent, _)) => format!("{parent}/"),
                None => String::new(),
            }
        }
        _ => src.dir.clone(),
    }
}

/// The URL of version `v`'s root in the earth folder `dir`.
pub fn version_url(dir: &str, v: &str) -> String {
    format!("{dir}{}/{v}.json", earth::VERSIONS_DIR)
}

fn open(bytes: &[u8], url: &str, params: &IndexParams) -> Result<OpenedEarth, String> {
    open_earth(bytes, &params.trust, params.now_unix_s, params.policy)
        .map_err(|e| format!("{url}: {e}"))
}

/// A file of the earth by its hash: from `keep`, else fetched, checked by
/// the caller (`check`), kept.
async fn by_hash<F: RangeFetch, S: crate::stream::ChunkStore>(
    fetch: &F,
    url: &str,
    sha: &Sha256Hash,
    keep: Option<&S>,
) -> Result<Vec<u8>, String> {
    if let Some(b) = kept(keep, sha).await {
        return Ok(b);
    }
    let b = get_all(fetch, url).await?;
    if sha256(&b) == *sha {
        put_kept(keep, &b).await;
    }
    Ok(b)
}

/// The version `expect` names, from the root read: itself, else walking
/// its `previous` chain back through `versions/` (each step's file checked
/// against the hash the later root names, each signature checked).
async fn pinned<F: RangeFetch, S: crate::stream::ChunkStore>(
    fetch: &F,
    dir: &str,
    read: RootRead,
    params: &IndexParams,
    keep: Option<&S>,
    expect: Option<Sha256Hash>,
) -> Result<(OpenedEarth, RootRead), String> {
    let first = open(&read.bytes, &read.root_url, params)?;
    let Some(want) = expect else {
        return Ok((first, read));
    };
    if first.sha256 == want {
        return Ok((first, read));
    }
    let mut at = first;
    for _ in 0..MAX_PREVIOUS_STEPS {
        let Some(prev) = at.root.previous.clone() else {
            break;
        };
        let url = version_url(dir, &prev.version);
        let bytes = by_hash(fetch, &url, &prev.sha256, keep).await?;
        if sha256(&bytes) != prev.sha256 {
            return Err(format!(
                "{url}: does not match the hash the next earth version names"
            ));
        }
        at = open(&bytes, &url, params)?;
        if at.sha256 == want {
            return Ok((
                at,
                RootRead {
                    root_url: url,
                    bytes,
                    offline: read.offline,
                },
            ));
        }
    }
    Err(format!(
        "{}: not the session's earth version (its root is {}…, the session rides {}…)",
        read.root_url,
        &sha256(&read.bytes).to_string()[..12],
        &want.to_string()[..12]
    ))
}

/// The middle of a square (degrees).
fn square_middle(sq: &Square) -> (f64, f64) {
    let half = f64::from(ocw_world::grid::root::SQUARE_KM) * 500.0;
    sq.zone.inverse(
        f64::from(sq.e_km) * 1000.0 + half,
        f64::from(sq.n_km) * 1000.0 + half,
    )
}

/// An earth ride's start without one named: where the first region with
/// routes starts its first one, else the middle of the first region's
/// first built square (else of the first super-square's first square, read
/// for it).
async fn default_start<F: RangeFetch, S: crate::stream::ChunkStore>(
    fetch: &F,
    dir: &str,
    opened: &OpenedEarth,
    keep: Option<&S>,
) -> Result<(f64, f64), String> {
    let regions = &opened.root.regions;
    if let Some(r) = regions.iter().find_map(|r| r.routes.first()) {
        return Ok(r.start);
    }
    if let Some(sq) = regions
        .iter()
        .flat_map(|r| r.built.iter().chain(&r.squares))
        .find_map(|s| Square::parse(s))
    {
        return Ok(square_middle(&sq));
    }
    let r = opened
        .root
        .supers
        .first()
        .ok_or("the earth root lists no super-squares (nothing is built)")?;
    let bytes = by_hash(fetch, &format!("{dir}{}", r.path), &r.sha256, keep).await?;
    let s = opened.super_square(r, &bytes)?;
    let sq = s
        .squares
        .first()
        .and_then(|m| Square::parse(&m.square))
        .ok_or("the earth's first super-square lists no squares")?;
    Ok(square_middle(&sq))
}

/// The square manifests of a ride from `start`, checked from the root
/// down: (manifests, the super-squares they came from). The squares around
/// the start and the built land that hangs together with them
/// ([`squares_connected`]): what is built is known from the super-squares'
/// lists, so only the manifests the ride can reach are read.
async fn manifests_around<F: RangeFetch, S: crate::stream::ChunkStore>(
    fetch: &F,
    dir: &str,
    opened: &OpenedEarth,
    start: (f64, f64),
    keep: Option<&S>,
) -> Result<(Vec<BlockManifest>, Vec<String>), String> {
    let keys: BTreeSet<&str> = squares_around(start.0, start.1, CONNECTED_REACH_M)
        .iter()
        .filter_map(|sq| opened.root.super_of(sq))
        .map(|r| r.key.as_str())
        .collect();
    let mut listed = BTreeMap::new();
    for r in opened
        .root
        .supers
        .iter()
        .filter(|s| keys.contains(s.key.as_str()))
    {
        let bytes = by_hash(fetch, &format!("{dir}{}", r.path), &r.sha256, keep).await?;
        for m in opened.super_square(r, &bytes)?.squares {
            let sq = Square::parse(&m.square).ok_or("not a square")?;
            listed.insert(sq, (r.key.clone(), m));
        }
    }
    let reach = squares_around(start.0, start.1, CONNECTED_REACH_M);
    let built: BTreeSet<Square> = listed
        .iter()
        .filter(|(sq, (_, m))| m.blocks > 0 && reach.contains(sq))
        .map(|(sq, _)| *sq)
        .collect();
    let mut out = Vec::new();
    let mut supers = BTreeSet::new();
    for sq in squares_connected(start.0, start.1, &built) {
        let Some((key, m)) = listed.get(&sq) else {
            continue;
        };
        let bytes = by_hash(fetch, &format!("{dir}{}", m.path), &m.sha256, keep).await?;
        out.push(opened.manifest(m, &bytes)?);
        supers.insert(key.clone());
    }
    Ok((out, supers.into_iter().collect()))
}

/// The routes of the earth's regions that start in one of `blocks` (a
/// zone's, by name), as a per-region root lists its zone's: each slug once.
fn zone_routes(opened: &OpenedEarth, blocks: &[BlockEntry]) -> Vec<ZoneRoute> {
    let names: BTreeSet<&str> = blocks.iter().map(|b| b.name.as_str()).collect();
    let mut out: Vec<ZoneRoute> = Vec::new();
    for r in opened.root.regions.iter().flat_map(|r| r.routes.iter()) {
        if !names.contains(r.start_block.as_str()) {
            continue;
        }
        let mut r = r.clone();
        let base = r.slug.clone();
        let mut n = 2;
        while out.iter().any(|o| o.slug == r.slug) {
            r.slug = format!("{base}-{n}");
            n += 1;
        }
        out.push(r);
    }
    out
}

/// The route list an earth spec names, from its signed root alone (as
/// [`super::root_routes`] of a per-region root): the region at the spec's
/// start (without one: the first region).
pub(super) fn earth_root_routes(
    opened: &OpenedEarth,
    start: Option<(f64, f64)>,
) -> Result<super::RootRoutes, String> {
    let r = match start {
        Some((lat, lon)) => opened.root.region_near(lat, lon),
        None => opened.root.regions.first(),
    }
    .ok_or("the earth has nothing built at this start")?;
    let zone = r
        .built
        .first()
        .and_then(|s| Square::parse(s))
        .map(|s| s.zone.label())
        .unwrap_or_default();
    let world_id = ocw_world::grid::world_id(&ocw_world::grid::GridWorldName {
        zone: &zone,
        name: r.label(),
        version: &opened.root.version,
        root_sha256: Some(&opened.sha256.to_string()),
    });
    Ok(super::RootRoutes {
        version: opened.root.version.clone(),
        root_sha256: opened.sha256,
        zone,
        name: r.label().to_string(),
        world_id,
        routes: r.routes.clone(),
    })
}

/// [`earth_root_routes`] of a root kept on this device (its signature was
/// checked when it was kept, its SHA-256 by the caller). Native only like its
/// caller, `stream::file` (the browser keeps no roots on a disk).
#[cfg(not(target_arch = "wasm32"))]
pub(in crate::stream) fn kept_earth_routes(
    bytes: &[u8],
    start: Option<(f64, f64)>,
) -> Option<Vec<ZoneRoute>> {
    let opened = open_earth(
        bytes,
        &ocw_world::manifest::TrustStore::default(),
        0,
        ocw_world::manifest::UnsignedPolicy::Warn,
    )
    .ok()?;
    earth_root_routes(&opened, start).ok().map(|r| r.routes)
}

/// Opens the earth root `read` (the file `src` names) as a grid version
/// around the ride's start (spec 4.7.5 *E4c – built*): the version
/// `expect` names (the session's, W7) or the one read; its signature, every
/// super-square and square manifest checked; the zones of the squares
/// around, with their files by content and only the built tiles; each
/// zone's frame from the block nearest the start. The root and the pin are
/// kept in `keep` for an offline start.
pub(super) async fn open_earth_index<F: RangeFetch, S: crate::stream::ChunkStore>(
    fetch: &F,
    src: &GridSource,
    read: RootRead,
    params: &IndexParams,
    keep: Option<&S>,
    expect: Option<Sha256Hash>,
) -> Result<GridVersion, String> {
    let dir = earth_dir(src);
    let (opened, read) = pinned(fetch, &dir, read, params, keep, expect).await?;
    let start = match src.start {
        Some(s) => s,
        None => default_start(fetch, &dir, &opened, keep).await?,
    };
    let (manifests, supers) = manifests_around(fetch, &dir, &opened, start, keep).await?;
    let mut coverage = EarthCoverage::new();
    for m in &manifests {
        coverage.add(m)?;
    }
    // The files of the squares read, by zone, named by content.
    let mut zones: BTreeMap<UtmZone, (Vec<BlockEntry>, Vec<TileEntry>)> = BTreeMap::new();
    let mut lod: Vec<LodEntry> = Vec::new();
    let mut not_built = 0usize;
    let mut seen = BTreeSet::new();
    for m in &manifests {
        for b in &m.blocks {
            let g = GridBlock::parse(&b.name).ok_or_else(|| format!("{}: not a block", b.name))?;
            if !seen.insert(b.name.clone()) {
                continue;
            }
            zones.entry(g.zone).or_default().0.push(BlockEntry {
                path: object_path(&b.sha256),
                ..b.clone()
            });
        }
        for t in &m.tiles {
            let g = GridTile::parse(&t.name).ok_or_else(|| format!("{}: not a tile", t.name))?;
            if !coverage.tile_built(&t.name) {
                not_built += 1;
                continue;
            }
            zones.entry(g.zone).or_default().1.push(TileEntry {
                path: object_path(&t.sha256),
                ..t.clone()
            });
        }
        lod.extend(m.lod.iter().map(|l| LodEntry {
            path: object_path(&l.sha256),
            ..l.clone()
        }));
    }
    let mut entries: Vec<(f64, ZoneEntry)> = Vec::new();
    for (zone, (mut blocks, tiles)) in zones {
        if blocks.is_empty() {
            continue;
        }
        blocks.sort_by(|a, b| a.name.cmp(&b.name));
        // The block nearest the start gives the zone's frame.
        let (e0, n0) = zone.forward(start.0, start.1);
        // Distance (m) from the start to a block's square, in this zone.
        let dist = |x: &BlockEntry| {
            GridBlock::parse(&x.name).map_or(f64::INFINITY, |g| {
                let s = f64::from(g.size) * 1000.0;
                let (lo_e, lo_n) = (f64::from(g.e_km) * 1000.0, f64::from(g.n_km) * 1000.0);
                let dx = (lo_e - e0).max(e0 - lo_e - s).max(0.0);
                let dy = (lo_n - n0).max(n0 - lo_n - s).max(0.0);
                dx.hypot(dy)
            })
        };
        let nearest = blocks
            .iter()
            .min_by(|a, b| dist(a).total_cmp(&dist(b)))
            .expect("not empty")
            .clone();
        let nearest_m = dist(&nearest);
        let (bytes, _) = fetch_block(fetch, &dir, &nearest, keep, true).await?;
        let (head, frame) = block_frame(&bytes)?;
        // The region the start's block belongs to names the zone; the
        // routes of every region that start in the blocks read.
        let name = GridBlock::parse(&nearest.name)
            .and_then(|g| opened.root.region_in(&Square::of_block(&g).name()))
            .map_or(head.name.clone(), |r| r.label().to_string());
        let routes = zone_routes(&opened, &blocks);
        let mut keyed: Vec<(ocw_world::package::TileKey, TileEntry)> = tiles
            .into_iter()
            .filter_map(|t| {
                let k = GridTile::parse(&t.name)?.key_in(&frame)?;
                Some((k, t))
            })
            .collect();
        keyed.sort_by_key(|(k, _)| *k);
        entries.push((
            nearest_m,
            ZoneEntry {
                zone: zone.label(),
                easting0: frame.easting0,
                northing0: frame.northing0,
                name,
                origin: head.origin,
                tile_size_m: head.tile_size_m,
                samples: head.samples,
                blocks,
                tiles: keyed.into_iter().map(|(_, t)| t).collect(),
                routes,
            },
        ));
    }
    // The zone of the block nearest the start first (the zone a spec
    // without `#ZONE` rides: a region may lie in its zone's overlap band,
    // past the seam).
    entries.sort_by(|a, b| a.0.total_cmp(&b.0));
    let entries: Vec<ZoneEntry> = entries.into_iter().map(|(_, z)| z).collect();
    if entries.is_empty() {
        return Err(format!(
            "{}: nothing built within {:.0} km of {:.4}, {:.4} (earth version {})",
            read.root_url,
            AROUND_REACH_M / 1000.0,
            start.0,
            start.1,
            opened.root.version
        ));
    }
    if let Some(k) = keep {
        put_kept(keep, &read.bytes).await;
        let pin = format!("{} {}", opened.sha256, opened.root.version);
        let _ = k.write(&pin_name(&read.root_url), pin.as_bytes()).await;
    }
    let squares: Vec<String> = coverage.squares().map(Square::name).collect();
    let regions = opened
        .root
        .regions
        .iter()
        .filter(|r| r.built.iter().any(|s| squares.contains(s)))
        .map(|r| r.name.clone())
        .collect();
    let lod = (!lod.is_empty()).then(|| {
        lod.sort_by(|a, b| a.name.cmp(&b.name));
        LodIndex {
            format: LOD_INDEX_FORMAT,
            version: opened.root.version.clone(),
            source: "earth".into(),
            licences: opened.root.licences.clone(),
            tiles: lod,
        }
    });
    Ok(GridVersion {
        version: opened.root.version.clone(),
        root_sha256: Some(opened.sha256),
        index_sha256: opened.sha256,
        trust: opened.trust.clone(),
        base_url: dir.clone(),
        index: GridIndex {
            format: INDEX_FORMAT,
            version: opened.root.version.clone(),
            source: "earth".into(),
            zones: entries,
        },
        lod,
        offline: read.offline,
        earth: Some(EarthRide {
            version: opened.root.version.clone(),
            sha256: opened.sha256,
            earth_url: dir,
            start,
            squares,
            supers,
            regions,
            coverage: Arc::new(coverage),
            not_built,
        }),
    })
}

#[cfg(test)]
mod tests;
