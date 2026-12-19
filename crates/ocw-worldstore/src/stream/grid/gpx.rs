//! GPX import on a streamed grid world (spec 2.7 *GPX routes for hosted
//! rides*, stage 1): a GPX is matched onto only the graph blocks its
//! corridor crosses – no whole zone, no world package. Wasm-safe: the
//! blocks come over any [`RangeFetch`] (HTTP, the browser's fetch, local
//! files) and are kept in any [`ChunkStore`], checked against the
//! version's block manifests as for a ride ([`super::fetch_block`]).
//!
//! 1. The world: the zone of the version(s) that holds the track's points
//!    ([`choose_zone`], the zones' tiles); a GPX entirely outside every
//!    known world is refused, naming the nearest.
//! 2. The cut at the edge of the built world (spec 4.7.5 E5,
//!    [`ocw_world::gpx_import::coverage_cut`] with the zone's coverage,
//!    [`zone_inside`]); the blocks around a gap's sides come too, so the
//!    route rides on after it where built roads join them.
//! 3. The blocks within [`ocw_world::gpx_import::CORRIDOR_M`] of the kept
//!    track ([`corridor_blocks`]), fetched and joined into a part of the
//!    zone's graph numbered as the whole graph
//!    ([`ocw_world::grid::part::GraphPart`]): the route text names the
//!    whole graph's fingerprint and stable edge ids, so it rides on a
//!    whole load, a lean load and the server's.
//! 4. [`ocw_world::gpx_import::import_on_network`]: trimmed near home,
//!    matched with its off-road parts, reported.
//!
//! [`rematch_on_grid`] matches a saved route again from its kept GPX when
//! the grid has a new version (G6).

use std::collections::BTreeSet;
use std::sync::Arc;

use ocw_world::coverage::{Coverage, RootCoverage};
use ocw_world::geo::{Projection, UtmFrame};
use ocw_world::gpx::GpxPoint;
use ocw_world::gpx_import::{
    CORRIDOR_M, GpxImport, ImportOptions, Prepared, RouteOrigin, WorldView, coverage_cut,
    import_on_network, prepare,
};
use ocw_world::grid::GridBlock;
use ocw_world::grid::files::ZoneEntry;
use ocw_world::package::TileKey;

use super::super::{ChunkStore, RangeFetch};
use super::{BlockProgress, GridVersion, IndexParams, fetch_block, open_index, source_of};

/// How far around a gap's two sides its joining blocks are fetched (m).
const GAP_REACH_MAX_M: f64 = 8000.0;

/// A GPX imported onto a grid zone.
#[derive(Debug, Clone)]
pub struct GridGpxImport {
    /// The import: report, route text, kept GPX, preview.
    pub import: GpxImport,
    /// The world's id ([`super::world_id_of`]: `grid/32n/liechtenstein`).
    pub world_id: String,
    /// The zone's world name (the route text's package line).
    pub world_name: String,
    pub zone: String,
    pub version: String,
    pub root_sha256: Option<ocw_world::manifest::Sha256Hash>,
    /// The whole graph's fingerprint (the route text's package line).
    pub fingerprint: u64,
    /// The graph blocks fetched for it (names), of the zone's.
    pub blocks: Vec<String>,
    pub zone_blocks: usize,
}

impl GridGpxImport {
    /// The report ([`GpxImport::summary`]) with the world and the blocks.
    pub fn summary(&self) -> String {
        format!(
            "{}\n  on {} ({}, version {}): {} of {} map blocks fetched",
            self.import.summary(),
            self.world_name,
            self.world_id,
            self.version,
            self.blocks.len(),
            self.zone_blocks
        )
    }

    /// Where it came from (G6), with the kept GPX's file name.
    pub fn origin(&self, gpx_file: &str, trim_near_home: bool) -> RouteOrigin {
        RouteOrigin {
            gpx_file: gpx_file.to_string(),
            world: self.world_id.clone(),
            version: self.version.clone(),
            fingerprint: self.fingerprint,
            trim_near_home,
            gap: self.import.gap,
        }
    }

    /// The route file's text: the route with its origin lines (G6).
    pub fn route_file_text(&self, gpx_file: &str, trim_near_home: bool) -> String {
        self.origin(gpx_file, trim_near_home)
            .put_into(&self.import.route_text)
    }
}

/// The zone's frame and its tiles' keys.
fn zone_tiles(zone: &ZoneEntry) -> Result<(UtmFrame, BTreeSet<TileKey>), String> {
    Ok((zone.frame()?, zone.tile_keys()?.into_keys().collect()))
}

/// Whether (latitude, longitude) lies in the built world of `zone`: on a
/// tile its square manifests list (spec 4.7.5 E5, through the
/// [`Coverage`] interface – today [`RootCoverage`], later E4's coverage
/// bitmaps).
pub fn zone_inside(zone: &ZoneEntry) -> Result<impl Fn(f64, f64) -> bool + use<>, String> {
    zone.frame()?;
    let coverage = RootCoverage::of_zones([zone]);
    Ok(move |lat: f64, lon: f64| coverage.built_at(lat, lon))
}

/// How far `points` come to `zone`'s tiles (m, by their bounding box in
/// the zone's frame; a sample of the points).
fn distance_to_zone(zone: &ZoneEntry, points: &[GpxPoint]) -> Option<f64> {
    let (frame, tiles) = zone_tiles(zone).ok()?;
    let size = f64::from(zone.tile_size_m);
    let lo = tiles
        .iter()
        .fold([i32::MAX; 2], |a, k| [a[0].min(k.x), a[1].min(k.z)]);
    let hi = tiles
        .iter()
        .fold([i32::MIN; 2], |a, k| [a[0].max(k.x), a[1].max(k.z)]);
    if lo[0] > hi[0] {
        return None;
    }
    let (lo, hi) = (
        [f64::from(lo[0]) * size, f64::from(lo[1]) * size],
        [f64::from(hi[0] + 1) * size, f64::from(hi[1] + 1) * size],
    );
    let step = (points.len() / 200).max(1);
    points
        .iter()
        .step_by(step)
        .chain(points.last())
        .map(|p| {
            let at = frame.project(p.lat, p.lon);
            let dx = (lo[0] - at[0]).max(at[0] - hi[0]).max(0.0);
            let dz = (lo[1] - at[1]).max(at[1] - hi[1]).max(0.0);
            dx.hypot(dz)
        })
        .min_by(f64::total_cmp)
}

/// The zone of `versions` a track is imported onto: the one that holds
/// most of its points – `prefer` (the spec's `#ZONE`) on a tie – as
/// (version, zone) indices; a track on no zone's tiles is refused, naming
/// the nearest world and how far it is.
pub fn choose_zone(
    versions: &[GridVersion],
    prefer: Option<&str>,
    points: &[GpxPoint],
) -> Result<(usize, usize), String> {
    let step = (points.len() / 2000).max(1);
    let mut best: Option<(usize, bool, usize, usize)> = None;
    for (vi, v) in versions.iter().enumerate() {
        for (zi, z) in v.index.zones.iter().enumerate() {
            let Ok(inside) = zone_inside(z) else {
                continue;
            };
            let n = points
                .iter()
                .step_by(step)
                .filter(|p| inside(p.lat, p.lon))
                .count();
            let pref = prefer.is_some_and(|p| p == z.zone);
            if n > 0 && best.is_none_or(|b| (n, pref) > (b.0, b.1)) {
                best = Some((n, pref, vi, zi));
            }
        }
    }
    if let Some((_, _, vi, zi)) = best {
        return Ok((vi, zi));
    }
    let nearest = versions
        .iter()
        .flat_map(|v| v.index.zones.iter())
        .filter_map(|z| distance_to_zone(z, points).map(|d| (d, z)))
        .min_by(|a, b| a.0.total_cmp(&b.0));
    Err(match nearest {
        Some((d, z)) => format!(
            "this GPX lies entirely outside every known world: the nearest is {} ({}), {:.0} km away",
            if z.name.is_empty() { &z.zone } else { &z.name },
            z.zone,
            (d / 1000.0).max(1.0)
        ),
        None => "this GPX lies entirely outside every known world (none is known)".into(),
    })
}

/// The graph blocks of `zone` within `reach_m` of the track `points`
/// (places in the zone's list, in the zone's order): the corridor the
/// matcher reads.
pub fn corridor_blocks(
    zone: &ZoneEntry,
    points: &[GpxPoint],
    reach_m: f64,
) -> Result<Vec<usize>, String> {
    let frame = zone.frame()?;
    let xy: Vec<[f64; 2]> = points.iter().map(|p| frame.project(p.lat, p.lon)).collect();
    let mut names = BTreeSet::new();
    // The zone's block size: 8 km (`OCWBLK03`) or 16 km (older grids).
    let size = zone.block_km();
    let mut add = |p: [f64; 2]| {
        for dx in [-reach_m, 0.0, reach_m] {
            for dz in [-reach_m, 0.0, reach_m] {
                names.insert(GridBlock::at_size(&frame, [p[0] + dx, p[1] + dz], size).name());
            }
        }
    };
    // Every ~ reach along the track (blocks are 8 or 16 km: nothing slips by).
    for w in xy.windows(2) {
        let len = (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1]);
        let k = (len / reach_m).ceil().max(1.0) as usize;
        for i in 0..k {
            let t = i as f64 / k as f64;
            add([
                w[0][0] + (w[1][0] - w[0][0]) * t,
                w[0][1] + (w[1][1] - w[0][1]) * t,
            ]);
        }
    }
    if let Some(p) = xy.last() {
        add(*p);
    }
    Ok(zone
        .blocks
        .iter()
        .enumerate()
        .filter(|(_, b)| names.contains(&b.name))
        .map(|(i, _)| i)
        .collect())
}

/// Imports the prepared GPX `prep` onto `zone` of `version`: the cut at the
/// zone's edge, the corridor's blocks fetched (from `keep` first, checked,
/// kept), joined, matched (see the module). `on_block`: the blocks'
/// progress ([`BlockProgress::line`]).
#[allow(clippy::too_many_arguments)]
pub async fn import_on_zone<F: RangeFetch, S: ChunkStore>(
    fetch: &F,
    version: &GridVersion,
    zone: &ZoneEntry,
    prep: &Prepared,
    opts: &ImportOptions,
    keep: Option<&S>,
    on_block: &mut dyn FnMut(&BlockProgress),
) -> Result<GridGpxImport, String> {
    let inside = zone_inside(zone)?;
    let (runs, cut) = coverage_cut(&prep.gpx.points, &inside)
        .ok_or_else(|| format!("the GPX lies entirely outside {}", zone.name))?;
    let mut want = BTreeSet::new();
    for r in runs {
        want.extend(corridor_blocks(zone, &prep.gpx.points[r], CORRIDOR_M)?);
    }
    // Around each gap the blocks its two sides may join through on built
    // roads (spec 4.7.5 E5).
    for g in &cut.gaps {
        let ends = [g.leaves, g.enters].map(|(lat, lon)| GpxPoint {
            lat,
            lon,
            ele: None,
        });
        let straight = ocw_world::gpx::haversine_m(g.leaves.0, g.leaves.1, g.enters.0, g.enters.1);
        let reach = (0.5 * straight + 1000.0).min(GAP_REACH_MAX_M);
        want.extend(corridor_blocks(zone, &ends, reach)?);
    }
    let want: Vec<usize> = want.into_iter().collect();
    if want.is_empty() {
        return Err(format!(
            "{}: no map block along the GPX (the zone has no roads there)",
            zone.name
        ));
    }
    let signed = version.root_sha256.is_some();
    let mut done = BlockProgress::of(zone, want.clone());
    on_block(&done);
    let mut bytes = Vec::with_capacity(want.len());
    for &i in &want {
        let (b, cached) =
            fetch_block(fetch, &version.base_url, &zone.blocks[i], keep, signed).await?;
        done.count(b.len() as u64, cached);
        on_block(&done);
        bytes.push(b);
    }
    let blocks = bytes
        .iter()
        .map(|b| ocw_world::grid::assemble::read_part_block(zone, b))
        .collect::<Result<Vec<_>, _>>()?;
    drop(bytes);
    let mut part = ocw_world::grid::part::GraphPart::new();
    let (package, _) = ocw_world::grid::assemble::grow_part(zone, &mut part, None, blocks)?;
    let base = package.base();
    let graph = base
        .graph
        .clone()
        .ok_or_else(|| format!("{}: the blocks have no road graph", zone.name))?;
    let net = ocw_world::RoadNetwork::new(graph)
        .with_wire_numbering(Some(Arc::new(part.numbering().clone())));
    let fingerprint = net.fingerprint();
    let places = base
        .places
        .as_ref()
        .map(|p| p.places.as_slice())
        .unwrap_or(&[]);
    let view = WorldView {
        net: &net,
        projection: Projection::Utm(zone.frame()?),
        package: Some((&zone.name, fingerprint)),
        inside: &inside,
        places,
        residential_area: None,
    };
    let import = import_on_network(prep, &view, opts)?;
    Ok(GridGpxImport {
        import,
        world_id: super::world_id_of(zone, &version.version, version.root_sha256),
        world_name: zone.name.clone(),
        zone: zone.zone.clone(),
        version: version.version.clone(),
        root_sha256: version.root_sha256,
        fingerprint,
        blocks: want.iter().map(|&i| zone.blocks[i].name.clone()).collect(),
        zone_blocks: zone.blocks.len(),
    })
}

/// Imports the GPX text `gpx_text` onto the grid worlds `specs` (each
/// `…/root.json[#ZONE]`, `…/grid/latest`, `…/grid.json[#ZONE]`; the first
/// is preferred, its `#ZONE` on a tie): every index opened ([`open_index`],
/// checked with `params`), the zone holding the track chosen
/// ([`choose_zone`]), then [`import_on_zone`]. An index that cannot be
/// opened is left out when another one can.
#[allow(clippy::too_many_arguments)]
pub async fn import_gpx<F: RangeFetch, S: ChunkStore>(
    fetch: &F,
    specs: &[String],
    params: &IndexParams,
    keep: Option<&S>,
    gpx_text: &str,
    opts: &ImportOptions,
    on_block: &mut dyn FnMut(&BlockProgress),
) -> Result<GridGpxImport, String> {
    let prep = prepare(gpx_text, opts)?;
    let mut versions = Vec::new();
    let mut errors = Vec::new();
    for s in specs {
        match open_index(fetch, s, params, keep).await {
            Ok(v) => versions.push(v),
            Err(e) => errors.push(e),
        }
    }
    if versions.is_empty() {
        return Err(if errors.is_empty() {
            "no grid world to import the GPX onto".into()
        } else {
            errors.join("; ")
        });
    }
    let prefer = specs
        .first()
        .and_then(|s| source_of(s))
        .and_then(|s| s.zone);
    let (vi, zi) = choose_zone(&versions, prefer.as_deref(), &prep.gpx.points)?;
    let v = &versions[vi];
    import_on_zone(fetch, v, &v.index.zones[zi], &prep, opts, keep, on_block).await
}

/// G6: a saved route (`route_text`, with its [`RouteOrigin`]) matched again
/// from its kept GPX `kept_gpx` when the grid `spec` now has another
/// version than the one it was matched on; `None` when it is up to date
/// (or has no origin). Returns the new route file's text and the import.
pub async fn rematch_on_grid<F: RangeFetch, S: ChunkStore>(
    fetch: &F,
    spec: &str,
    params: &IndexParams,
    keep: Option<&S>,
    route_text: &str,
    kept_gpx: &str,
) -> Result<Option<(String, GridGpxImport)>, String> {
    let Some(origin) = RouteOrigin::read(route_text) else {
        return Ok(None);
    };
    let v = open_index(fetch, spec, params, keep).await?;
    if v.version == origin.version {
        return Ok(None);
    }
    let rule = ocw_world::GraphRoute::parse(route_text)
        .map(|(r, _)| r.off_road)
        .unwrap_or_default();
    let opts = ImportOptions {
        name: ocw_world::GraphRoute::parse(route_text)
            .ok()
            .map(|(r, _)| r.name)
            .filter(|n| !n.is_empty()),
        rule,
        trim_near_home: origin.trim_near_home,
        gap: origin.gap,
    };
    let prep = prepare(kept_gpx, &opts)?;
    let prefer = source_of(spec).and_then(|s| s.zone);
    let versions = [v];
    let (_, zi) = choose_zone(&versions, prefer.as_deref(), &prep.gpx.points)?;
    let [v] = versions;
    let imp = import_on_zone(
        fetch,
        &v,
        &v.index.zones[zi],
        &prep,
        &opts,
        keep,
        &mut |_| {},
    )
    .await?;
    let text = imp.route_file_text(&origin.gpx_file, origin.trim_near_home);
    Ok(Some((text, imp)))
}

#[cfg(test)]
mod tests;
