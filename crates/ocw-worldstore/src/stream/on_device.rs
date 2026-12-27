//! What this device can open without a network (spec 3.2.8 stage 6,
//! *Offline*): the start room asks before it offers a place offline. The
//! same open as a ride's runs over the stream cache alone – the pinned
//! root, the square manifests, the graph blocks round the start, and the
//! tiles the start stands on –, so a place that is said to be here rides.
//!
//! It reads and hashes the blocks round the start: off the main thread.

use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;

use ocw_world::manifest::{TrustStore, UnsignedPolicy};
use ocw_world::network::RoadNetwork;

use super::cache::PinnedChunks;
use super::disk::DiskStore;
use super::file::{kept_meta, now};
use super::grid::{
    GridLayout, GridVersion, IndexParams, LeanAt, open_index, open_lean_at, pick_zone, source_of,
};
use super::load::{HttpResponse, RangeFetch};
use crate::world_list::START_REACH_M;

/// The tiles within this distance of the start are asked for (m).
const TILES_M: f64 = 500.0;

/// The files site without the network: its small files as kept.
struct KeptOnly(PathBuf);

impl RangeFetch for KeptOnly {
    async fn get(&self, url: &str, range: Option<Range<u64>>) -> Result<HttpResponse, String> {
        let small = range.is_none() && (url.ends_with("/latest") || url.ends_with(".json"));
        let body = small.then(|| kept_meta(&self.0, url)).flatten();
        body.map(|body| HttpResponse { status: 200, body })
            .ok_or_else(|| format!("{url}: not on this device"))
    }
    fn online(&self) -> bool {
        false
    }
}

/// The world files kept on this device.
pub struct OnDevice {
    params: IndexParams,
    keep: DiskStore,
    pinned: Option<Arc<dyn PinnedChunks>>,
    fetch: KeptOnly,
}

impl OnDevice {
    /// `cache_dir`: the stream cache's folder, as a ride's
    /// ([`super::file::HttpOpen::cache_dir`]).
    pub fn new(
        trust: TrustStore,
        now_unix_s: i64,
        cache_dir: PathBuf,
        pinned: Option<Arc<dyn PinnedChunks>>,
    ) -> Self {
        Self {
            params: IndexParams {
                trust,
                now_unix_s,
                policy: UnsignedPolicy::Refuse,
            },
            keep: DiskStore::new(&cache_dir),
            pinned,
            fetch: KeptOnly(cache_dir.join("meta")),
        }
    }

    /// Whether a free ride from (lat, lon) of the world `spec` can start
    /// here; else what is missing.
    pub fn free_ride(&self, spec: &str, lat: f64, lon: f64) -> Result<(), String> {
        let (opened, _, _) = now(open_lean_at(
            &self.fetch,
            spec,
            &self.params,
            Some(&self.keep),
            None,
            LeanAt::LatLon(lat, lon),
            ocw_world::grid::feed::KEEP_REACH_M,
            &mut |_| {},
        ))?;
        let at = opened.zone.frame()?.project(lat, lon);
        let graph = opened.base.package.base().graph.clone().ok_or("no roads")?;
        let net = RoadNetwork::new(graph);
        let (edge, s, ..) = net
            .nearest_within(at, START_REACH_M)
            .ok_or("no road near the start")?;
        let p = net.geometry(edge).point_at(s);
        self.tiles(&opened.version, &opened.zone, [p[0], p[2]])
    }

    /// Whether a route of the world `spec` that starts at (lat, lon) can be
    /// ridden here: it loads all roads of its zone.
    pub fn route(&self, spec: &str, lat: f64, lon: f64) -> Result<(), String> {
        let src = source_of(spec).ok_or_else(|| format!("{spec}: not a grid version"))?;
        let v = now(open_index(
            &self.fetch,
            spec,
            &self.params,
            Some(&self.keep),
        ))?;
        let zone = pick_zone(&v.index, src.zone.as_deref())?;
        if let Some(b) = zone
            .blocks
            .iter()
            .find(|b| !self.keep.has(&b.sha256.to_string(), b.size))
        {
            return Err(format!("block {}: not on this device", b.name));
        }
        self.tiles(&v, zone, zone.frame()?.project(lat, lon))
    }

    /// Whether the tiles round `at` (the zone's metres) are here.
    fn tiles(
        &self,
        v: &GridVersion,
        zone: &ocw_world::grid::files::ZoneEntry,
        at: [f64; 2],
    ) -> Result<(), String> {
        let layout = GridLayout::new(zone, "here", v.index_sha256, true)?;
        let size = f64::from(zone.tile_size_m);
        let mut any = false;
        for (k, c) in zone.tile_keys()?.keys().zip(&layout.entry.chunks) {
            let lo = [f64::from(k.x) * size, f64::from(k.z) * size];
            let d = |i: usize| (lo[i] - at[i]).max(at[i] - lo[i] - size).max(0.0);
            if d(0).hypot(d(1)) > TILES_M {
                continue;
            }
            any = true;
            let here = self.keep.has(&c.sha256.to_string(), c.size)
                || self.pinned.as_ref().is_some_and(|p| p.has(c));
            if !here {
                return Err(format!("{}: not on this device", c.name));
            }
        }
        any.then_some(()).ok_or_else(|| "no tiles there".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::{HttpConfig, HttpRangeFetch};
    use crate::serve::RangeServer;
    use crate::stream::file::{HttpOpen, OpenParams, open_grid_http_lean_at};
    use crate::stream::made_up::{ROAD_X, earth};

    /// The roads alone - the globe reads them too - are no ride: the tiles
    /// under the start have to be here, whole.
    #[test]
    fn a_ride_needs_its_roads_and_its_tiles() {
        let dir = std::env::temp_dir().join(format!("ocw-on-device-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let pkg = earth::vaduz();
        let t = crate::now_unix_s() - 60;
        earth::merge(&dir.join("site/worlds/earth"), "vaduz", &pkg, t);
        let site = RangeServer::dir(&dir.join("site"), "127.0.0.1:0").unwrap();
        let (lat, lon) = earth::on_road(&pkg, ROAD_X.0 + 5_000.0);
        let spec = format!("{}/worlds/earth/root.json#{lat:.5},{lon:.5}", site.url());
        let cache = dir.join("stream");
        let here = OnDevice::new(earth::trust(), crate::now_unix_s(), cache.clone(), None);
        let e = here.free_ride(&spec, lat, lon).unwrap_err();
        assert!(e.contains("not on this device"), "{e}");
        let opened = open_grid_http_lean_at(
            &spec,
            HttpOpen {
                trust: earth::trust(),
                now_unix_s: crate::now_unix_s(),
                cache_dir: cache.clone(),
                cache_budget: 1 << 30,
                pinned: None,
                http: HttpRangeFetch::new(HttpConfig::default()),
            },
            OpenParams::default(),
            LeanAt::LatLon(lat, lon),
            ocw_world::grid::feed::KEEP_REACH_M,
            &mut |_| {},
        )
        .unwrap();
        drop((opened, site));
        let e = here.free_ride(&spec, lat, lon).unwrap_err();
        assert!(e.starts_with("tile "), "{e}");
        // Its tiles come: each asked for until none is missing.
        let v = now(open_index(
            &here.fetch,
            &spec,
            &here.params,
            Some(&here.keep),
        ))
        .unwrap();
        let zone = pick_zone(&v.index, None).unwrap();
        let layout = GridLayout::new(zone, "here", v.index_sha256, true).unwrap();
        let mut came = 0;
        while let Err(e) = here.free_ride(&spec, lat, lon) {
            let name = e.split(':').next().unwrap();
            let c = layout.entry.chunks.iter().find(|c| c.name == name).unwrap();
            let sha = c.sha256.to_string();
            let p = cache.join(&sha[..2]).join(&sha);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            // Half a file is none.
            std::fs::write(&p, vec![0; c.size as usize / 2]).unwrap();
            assert_eq!(here.free_ride(&spec, lat, lon).unwrap_err(), e);
            std::fs::write(&p, vec![0; c.size as usize]).unwrap();
            came += 1;
        }
        assert!((2..=6).contains(&came), "{came} tiles");
        // A route of the map needs all of its roads.
        let e = here.route(&spec, lat, lon).unwrap_err();
        assert!(e.starts_with("block "), "{e}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
