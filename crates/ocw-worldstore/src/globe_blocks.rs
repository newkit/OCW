//! The graph blocks under the Change world globe (spec 3.2.1 *Start point
//! on the globe*, the roads of every built world): when the camera comes
//! down below [`BLOCKS_BELOW_KM`] over a world not ridden now, the graph
//! blocks under the view are fetched through the stream cache – the same
//! blocks, checked the same way and kept in the same store as a ride's,
//! so nothing is wasted when the rider rides from there – and all their
//! roads are drawn, in place of the name index's lines there.
//!
//! - **Few at once:** at most [`MAX_WANTED`] blocks of the view (nearest
//!   first), [`IN_FLIGHT`] of them asked at a time, [`MAX_KEPT`] read
//!   blocks in memory (the least recently used go).
//! - **Cancelled when not wanted:** a block asked for and no longer under
//!   the view (the camera moved away or rose above the threshold) is
//!   dropped from the plan ([`BlockStep::cancel`]); a worker that has not
//!   started it skips it ([`BlockJobs::wanted`]), and an answer that comes
//!   anyway is ignored (the block stays in the device's store).
//! - **Never in the way:** the app fetches on its own threads (desktop)
//!   or futures (browser); nothing is shown for a block until its roads
//!   are read.
//!
//! The plan is pure ([`GlobeBlocks`]); [`BlockSource::lines`] is the fetch
//! over any [`RangeFetch`] and [`ChunkStore`].

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use ocw_world::geo::UtmFrame;
use ocw_world::grid::GridBlock;
use ocw_world::grid::files::ZoneEntry;

use crate::names::NameView;
use crate::stream::grid::route_line::{RouteLine, route_line};
use crate::stream::grid::{
    GridVersion, IndexParams, fetch_block, open_index, pick_zone, source_of, spec_from,
};
use crate::stream::{ChunkStore, RangeFetch};
use crate::world_list::{ListedArea, ListedWorld};

/// The blocks under the view are fetched below this camera altitude (km).
pub const BLOCKS_BELOW_KM: f64 = 5.0;
/// Blocks of the view at most (nearest first).
pub const MAX_WANTED: usize = 4;
/// Blocks asked for at once.
pub const IN_FLIGHT: usize = 2;
/// Read blocks kept in memory.
pub const MAX_KEPT: usize = 12;

/// A graph block of a listed world.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct BlockKey {
    /// The world's spec (its list entry's).
    pub spec: String,
    pub block: GridBlock,
}

/// A block to fetch, with the world's frame (its metres).
#[derive(Debug, Clone, PartialEq)]
pub struct BlockAsk {
    pub key: BlockKey,
    pub frame: UtmFrame,
}

/// A block's roads for the globe.
#[derive(Debug, Clone, PartialEq)]
pub struct BlockLines {
    pub key: BlockKey,
    pub frame: UtmFrame,
    /// Every edge as (lat, lon, height m) points; the height NaN where the
    /// edge has no profile.
    pub lines: Vec<Vec<[f64; 3]>>,
}

impl BlockLines {
    /// Whether (lat, lon) lies in the block's square (its roads replace
    /// the name index's lines there).
    pub fn covers(&self, lat: f64, lon: f64) -> bool {
        covers(&self.key.block, &self.frame, lat, lon)
    }
}

fn covers(b: &GridBlock, frame: &UtmFrame, lat: f64, lon: f64) -> bool {
    if (lon - frame.zone.central_meridian()).abs() > 9.0 {
        return false;
    }
    let (lo, hi) = b.rect_in(frame);
    let p = frame.project(lat, lon);
    p[0] >= lo[0] && p[0] < hi[0] && p[1] > lo[1] && p[1] <= hi[1]
}

/// Reads the roads of block `bytes` (checked against its SHA-256 by the
/// fetch) as globe lines.
pub fn block_lines(bytes: &[u8], key: &BlockKey, frame: &UtmFrame) -> Result<BlockLines, String> {
    let (block, graph) = ocw_world::grid::files::block_graph(bytes)?;
    if block != key.block {
        return Err(format!(
            "{}: the file is block {}",
            key.block.name(),
            block.name()
        ));
    }
    let lines = graph
        .edges
        .iter()
        .filter(|e| e.points.len() >= 2)
        .map(|e| {
            let mut along = 0.0;
            let mut last = e.points[0];
            e.points
                .iter()
                .map(|p| {
                    along += (p[0] - last[0]).hypot(p[1] - last[1]);
                    last = *p;
                    let (lat, lon) = frame.unproject(*p);
                    [lat, lon, e.height_at(along).unwrap_or(f64::NAN)]
                })
                .collect()
        })
        .collect();
    Ok(BlockLines {
        key: key.clone(),
        frame: *frame,
        lines,
    })
}

#[derive(Debug, Clone)]
enum Slot {
    Asked,
    Loaded { lines: Arc<BlockLines>, used: u64 },
    Failed(String),
}

/// What to do after a [`GlobeBlocks::plan`]: the blocks to fetch now and
/// those asked for before that are no longer wanted.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct BlockStep {
    pub fetch: Vec<BlockAsk>,
    pub cancel: Vec<BlockKey>,
}

/// The blocks asked for, read or refused (see the module docs).
#[derive(Debug, Clone, Default)]
pub struct GlobeBlocks {
    slots: HashMap<BlockKey, Slot>,
    tick: u64,
    revision: u64,
}

/// Distance (m) from `p` to the square `(lo, hi)` (0 inside).
fn to_rect(p: [f64; 2], lo: [f64; 2], hi: [f64; 2]) -> f64 {
    let dx = (lo[0] - p[0]).max(p[0] - hi[0]).max(0.0);
    let dz = (lo[1] - p[1]).max(p[1] - hi[1]).max(0.0);
    dx.hypot(dz)
}

impl GlobeBlocks {
    /// The blocks under `view` (nearest first, at most [`MAX_WANTED`]) of
    /// the worlds `skip` does not leave out (the world ridden now: it has
    /// its roads); none above [`BLOCKS_BELOW_KM`].
    pub fn wanted(
        worlds: &[ListedWorld],
        view: &NameView,
        skip: &dyn Fn(&ListedWorld) -> bool,
    ) -> Vec<BlockAsk> {
        if view.altitude_km > BLOCKS_BELOW_KM {
            return Vec::new();
        }
        let reach_m = view.radius_km * 1000.0;
        let mut near: Vec<(f64, BlockAsk)> = Vec::new();
        for w in worlds.iter().filter(|w| !skip(w)) {
            let Some(ListedArea::Blocks { frame, blocks }) = &w.area else {
                continue;
            };
            if (view.lon - frame.zone.central_meridian()).abs() > 9.0 {
                continue;
            }
            let p = frame.project(view.lat, view.lon);
            for &[e_km, n_km, size] in blocks {
                let block = GridBlock {
                    zone: frame.zone,
                    e_km,
                    n_km,
                    size,
                };
                let (lo, hi) = block.rect_in(frame);
                let d = to_rect(p, lo, hi);
                if d <= reach_m {
                    near.push((
                        d,
                        BlockAsk {
                            key: BlockKey {
                                spec: w.spec.clone(),
                                block,
                            },
                            frame: *frame,
                        },
                    ));
                }
            }
        }
        near.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.key.cmp(&b.1.key)));
        near.into_iter().take(MAX_WANTED).map(|(_, a)| a).collect()
    }

    /// The blocks to fetch now for `view` (marked asked; at most
    /// [`IN_FLIGHT`] in flight) and those to cancel; the read blocks in
    /// view are marked used. Above the threshold every asked block is
    /// cancelled and refused blocks may be tried again later.
    pub fn plan(
        &mut self,
        worlds: &[ListedWorld],
        view: &NameView,
        skip: &dyn Fn(&ListedWorld) -> bool,
    ) -> BlockStep {
        self.tick += 1;
        let wanted = Self::wanted(worlds, view, skip);
        let keys: HashSet<&BlockKey> = wanted.iter().map(|a| &a.key).collect();
        let mut step = BlockStep::default();
        // Asked and no longer under the view: cancelled.
        let mut cancel: Vec<BlockKey> = self
            .slots
            .iter()
            .filter(|(k, s)| matches!(s, Slot::Asked) && !keys.contains(k))
            .map(|(k, _)| k.clone())
            .collect();
        cancel.sort();
        for k in &cancel {
            self.slots.remove(k);
        }
        step.cancel = cancel;
        if wanted.is_empty() {
            self.slots.retain(|_, s| !matches!(s, Slot::Failed(_)));
        }
        let mut free = IN_FLIGHT.saturating_sub(self.in_flight());
        for a in wanted {
            match self.slots.get_mut(&a.key) {
                Some(Slot::Loaded { used, .. }) => *used = self.tick,
                Some(_) => {}
                None if free > 0 => {
                    free -= 1;
                    self.slots.insert(a.key.clone(), Slot::Asked);
                    step.fetch.push(a);
                }
                None => {}
            }
        }
        step
    }

    /// The answer for a block of [`Self::plan`]: kept when it was still
    /// asked for (`Ok(true)`), ignored when it was cancelled (`Ok(false)`);
    /// an error to log when the block was refused.
    pub fn feed(
        &mut self,
        key: &BlockKey,
        got: Result<BlockLines, String>,
    ) -> Result<bool, String> {
        if !matches!(self.slots.get(key), Some(Slot::Asked)) {
            return Ok(false);
        }
        self.revision += 1;
        match got {
            Ok(lines) => {
                self.slots.insert(
                    key.clone(),
                    Slot::Loaded {
                        lines: Arc::new(lines),
                        used: self.tick,
                    },
                );
                self.evict();
                Ok(true)
            }
            Err(e) => {
                self.slots.insert(key.clone(), Slot::Failed(e.clone()));
                Err(e)
            }
        }
    }

    fn evict(&mut self) {
        let mut loaded: Vec<(u64, BlockKey)> = self
            .slots
            .iter()
            .filter_map(|(k, s)| match s {
                Slot::Loaded { used, .. } => Some((*used, k.clone())),
                _ => None,
            })
            .collect();
        if loaded.len() <= MAX_KEPT {
            return;
        }
        loaded.sort();
        let n = loaded.len() - MAX_KEPT;
        for (_, k) in loaded.into_iter().take(n) {
            self.slots.remove(&k);
        }
    }

    /// The read blocks under `view` (drawn in place of the index's lines).
    pub fn shown(
        &self,
        worlds: &[ListedWorld],
        view: &NameView,
        skip: &dyn Fn(&ListedWorld) -> bool,
    ) -> Vec<Arc<BlockLines>> {
        Self::wanted(worlds, view, skip)
            .into_iter()
            .filter_map(|a| match self.slots.get(&a.key) {
                Some(Slot::Loaded { lines, .. }) => Some(lines.clone()),
                _ => None,
            })
            .collect()
    }

    /// The road nearest (lat, lon) of world `w` within `reach_m`, as far
    /// as its blocks are read: [`RoadHere::None`] only when every block
    /// that could hold one is.
    pub fn road_near(&self, w: &ListedWorld, lat: f64, lon: f64, reach_m: f64) -> RoadHere {
        let Some(ListedArea::Blocks { frame, blocks }) = &w.area else {
            return RoadHere::Unknown;
        };
        if (lon - frame.zone.central_meridian()).abs() > 9.0 {
            return RoadHere::Unknown;
        }
        let p = frame.project(lat, lon);
        let mut all = true;
        let mut best: Option<(f64, [f64; 2])> = None;
        for &[e_km, n_km, size] in blocks {
            let block = GridBlock {
                zone: frame.zone,
                e_km,
                n_km,
                size,
            };
            let (lo, hi) = block.rect_in(frame);
            if to_rect(p, lo, hi) > reach_m {
                continue;
            }
            let key = BlockKey {
                spec: w.spec.clone(),
                block,
            };
            let Some(Slot::Loaded { lines, .. }) = self.slots.get(&key) else {
                all = false;
                continue;
            };
            for l in &lines.lines {
                for s in l.windows(2) {
                    let a = frame.project(s[0][0], s[0][1]);
                    let b = frame.project(s[1][0], s[1][1]);
                    let (dx, dz) = (b[0] - a[0], b[1] - a[1]);
                    let len2 = dx * dx + dz * dz;
                    let t = if len2 > 0.0 {
                        (((p[0] - a[0]) * dx + (p[1] - a[1]) * dz) / len2).clamp(0.0, 1.0)
                    } else {
                        0.0
                    };
                    let q = [a[0] + dx * t, a[1] + dz * t];
                    let d = (q[0] - p[0]).hypot(q[1] - p[1]);
                    if d <= reach_m && best.is_none_or(|(m, _)| d < m) {
                        best = Some((d, q));
                    }
                }
            }
        }
        match (best, all) {
            (Some((d, q)), _) => {
                let (la, lo) = frame.unproject(q);
                RoadHere::At {
                    lat: la,
                    lon: lo,
                    distance_m: d,
                }
            }
            (None, true) => RoadHere::None,
            (None, false) => RoadHere::Unknown,
        }
    }

    /// Everything asked for is dropped (the globe closed); read blocks stay.
    pub fn cancel_all(&mut self) -> Vec<BlockKey> {
        let mut gone: Vec<BlockKey> = self
            .slots
            .iter()
            .filter(|(_, s)| matches!(s, Slot::Asked))
            .map(|(k, _)| k.clone())
            .collect();
        gone.sort();
        for k in &gone {
            self.slots.remove(k);
        }
        gone
    }

    /// Bumped whenever a block's roads arrive or a block is refused.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Blocks asked for and not answered.
    pub fn in_flight(&self) -> usize {
        self.slots
            .values()
            .filter(|s| matches!(s, Slot::Asked))
            .count()
    }

    /// Blocks read and kept.
    pub fn loaded(&self) -> usize {
        self.slots
            .values()
            .filter(|s| matches!(s, Slot::Loaded { .. }))
            .count()
    }

    /// The blocks refused, with why.
    pub fn failed(&self) -> Vec<(String, String)> {
        let mut v: Vec<(String, String)> = self
            .slots
            .iter()
            .filter_map(|(k, s)| match s {
                Slot::Failed(e) => Some((k.block.name(), e.clone())),
                _ => None,
            })
            .collect();
        v.sort();
        v
    }
}

/// What the read blocks say about the roads at a place
/// ([`GlobeBlocks::road_near`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum RoadHere {
    At {
        lat: f64,
        lon: f64,
        distance_m: f64,
    },
    /// Every block around is read: no road within reach.
    None,
    Unknown,
}

/// A worker's answer for a block.
pub type BlockAnswer = (BlockKey, Result<BlockLines, String>);

/// The exchange between the plan and the app's fetch workers: the blocks
/// still wanted (a worker skips one that is not) and the answers.
#[derive(Debug, Clone, Default)]
pub struct BlockJobs {
    wanted: Arc<Mutex<HashSet<BlockKey>>>,
    answers: Arc<Mutex<Vec<BlockAnswer>>>,
}

impl BlockJobs {
    /// Whether the block is still wanted (a worker asks before it starts).
    pub fn wanted(&self, key: &BlockKey) -> bool {
        self.wanted.lock().is_ok_and(|w| w.contains(key))
    }

    /// The plan's step: the asked blocks wanted, the cancelled ones not.
    pub fn apply(&self, step: &BlockStep) {
        if let Ok(mut w) = self.wanted.lock() {
            for k in &step.cancel {
                w.remove(k);
            }
            for a in &step.fetch {
                w.insert(a.key.clone());
            }
        }
    }

    /// Nothing is wanted any more.
    pub fn clear(&self) {
        if let Ok(mut w) = self.wanted.lock() {
            w.clear();
        }
    }

    /// A worker's answer.
    pub fn put(&self, key: BlockKey, got: Result<BlockLines, String>) {
        if let Ok(mut w) = self.wanted.lock() {
            w.remove(&key);
        }
        if let Ok(mut a) = self.answers.lock() {
            a.push((key, got));
        }
    }

    /// The answers so far.
    pub fn take(&self) -> Vec<BlockAnswer> {
        self.answers
            .lock()
            .map(|mut a| std::mem::take(&mut *a))
            .unwrap_or_default()
    }
}

/// The zone of `v` that holds `block`, else the one `spec` rides.
fn zone_of<'a>(v: &'a GridVersion, spec: &str, block: &str) -> Result<&'a ZoneEntry, String> {
    let holds = |z: &&ZoneEntry| z.blocks.iter().any(|b| b.name == block);
    match v.index.zones.iter().find(holds) {
        Some(z) => Ok(z),
        None => pick_zone(&v.index, source_of(spec).and_then(|s| s.zone).as_deref()),
    }
}

/// Whether a zone of `v` has the block.
fn holds(v: &GridVersion, block: &str) -> bool {
    (v.index.zones.iter()).any(|z| z.blocks.iter().any(|b| b.name == block))
}

/// Fetches blocks of the listed worlds: each world's version opened once
/// ([`open_index`]: its signed root and block manifests checked, kept in
/// the store), then the block as a ride fetches it ([`fetch_block`]: from
/// the store by its SHA-256, else over the network, checked and kept).
/// The earth is opened around a place, so once for each land that hangs
/// together.
#[derive(Debug, Default)]
pub struct BlockSource {
    versions: Mutex<HashMap<String, Vec<Arc<GridVersion>>>>,
}

impl BlockSource {
    /// The version of `spec` with `block`.
    async fn version<F: RangeFetch, S: ChunkStore>(
        &self,
        fetch: &F,
        spec: &str,
        block: &str,
        params: &IndexParams,
        keep: Option<&S>,
    ) -> Result<Arc<GridVersion>, String> {
        let known = self.versions.lock().ok().and_then(|m| {
            let vs = m.get(spec)?;
            vs.iter().find(|v| holds(v, block)).cloned()
        });
        if let Some(v) = known {
            return Ok(v);
        }
        // The earth's address names no place: opened there it would have
        // only the land of its first region.
        let at = GridBlock::parse(block).map(|b| {
            let half = f64::from(b.size) / 2.0;
            let mid = |km: i32| (f64::from(km) + half) * 1000.0;
            b.zone.inverse(mid(b.e_km), mid(b.n_km))
        });
        let there = at.map_or_else(|| spec.to_owned(), |(lat, lon)| spec_from(spec, lat, lon));
        let v = Arc::new(open_index(fetch, &there, params, keep).await?);
        if holds(&v, block)
            && let Ok(mut m) = self.versions.lock()
        {
            // Several neighbouring blocks may finish opening the same
            // region concurrently. Keep only the first copy of its index.
            let versions = m.entry(spec.to_owned()).or_default();
            if let Some(known) = versions.iter().find(|idx| holds(idx, block)) {
                return Ok(known.clone());
            }
            versions.push(v.clone());
        }
        Ok(v)
    }

    /// Where the route `name` of the world `spec` runs; it starts in graph
    /// block `start_block` ([`route_line`]).
    pub async fn route<F: RangeFetch, S: ChunkStore>(
        &self,
        fetch: &F,
        spec: &str,
        name: &str,
        start_block: &str,
        params: &IndexParams,
        keep: Option<&S>,
    ) -> Result<RouteLine, String> {
        let v = self.version(fetch, spec, start_block, params, keep).await?;
        let zone = zone_of(&v, spec, start_block)?;
        route_line(fetch, &v, zone, name, start_block, keep).await
    }

    /// The roads of `ask`'s block.
    pub async fn lines<F: RangeFetch, S: ChunkStore>(
        &self,
        fetch: &F,
        ask: &BlockAsk,
        params: &IndexParams,
        keep: Option<&S>,
    ) -> Result<BlockLines, String> {
        let spec = &ask.key.spec;
        let name = ask.key.block.name();
        let v = self.version(fetch, spec, &name, params, keep).await?;
        let zone = zone_of(&v, spec, &name)?;
        let b = zone
            .blocks
            .iter()
            .find(|b| b.name == name)
            .ok_or_else(|| format!("{spec}: no graph block {name}"))?;
        let (bytes, _) = fetch_block(fetch, &v.base_url, b, keep, v.root_sha256.is_some()).await?;
        // Its region's frame (a zone may hold several regions).
        let frame = match ocw_world::grid::earth::block_frame(&bytes) {
            Ok((_, f)) => f,
            Err(_) => zone.frame()?,
        };
        block_lines(&bytes, &ask.key, &frame)
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use crate::stream::cache::ready;
    use crate::stream::{MemoryFetch, MemoryStore, made_up};
    use ocw_world::grid::cut::BlockFormat;
    use ocw_world::grid::files::{GridIndex, INDEX_FORMAT, grid_files, grid_files_as};
    use ocw_world::grid::root;
    use ocw_world::manifest::{TrustStore, UnsignedPolicy};

    const BASE: &str = "https://files.invalid/worlds/grid/v1/";

    /// The made-up strip's grid as a files site: blocks, tiles, root and
    /// block manifests (unsigned).
    fn site() -> (MemoryFetch, String) {
        site_of(made_up::package(400.0, 1))
    }

    fn site_of(pkg: ocw_world::WorldPackage) -> (MemoryFetch, String) {
        site_as(pkg, BlockFormat::V3Keyed)
    }

    fn site_as(pkg: ocw_world::WorldPackage, blocks: BlockFormat) -> (MemoryFetch, String) {
        let (zone, files) = grid_files_as(&pkg, blocks).unwrap();
        let index = GridIndex {
            format: INDEX_FORMAT,
            version: "v1".into(),
            source: pkg.name.clone(),
            zones: vec![zone],
        };
        let built = root::build(Some(&index), None, "v1", 1).unwrap();
        let mut all: Vec<(String, Vec<u8>)> = files
            .into_iter()
            .chain(built.files.clone())
            .map(|(p, b)| (format!("{BASE}{p}"), b))
            .collect();
        all.push((
            format!("{BASE}{}", root::ROOT_FILE),
            root::to_unsigned_json(&built.root).into_bytes(),
        ));
        (MemoryFetch::with(all), format!("{BASE}root.json#32N"))
    }

    fn listed(spec: &str) -> ListedWorld {
        let pkg = made_up::package(400.0, 1);
        let (zone, _) = grid_files(&pkg).unwrap();
        let blocks = zone
            .blocks
            .iter()
            .map(|b| {
                let g = GridBlock::parse(&b.name).unwrap();
                [g.e_km, g.n_km, g.size]
            })
            .collect();
        ListedWorld {
            title: made_up::NAME.into(),
            kind: crate::world_list::ListedKind::Earth {
                version: "v1".into(),
                zone: "32N".into(),
            },
            spec: spec.into(),
            bytes: 0,
            area_km2: None,
            routes: Vec::new(),
            area: Some(ListedArea::Blocks {
                frame: made_up::frame(),
                blocks,
            }),
            names: Vec::new(),
        }
    }

    fn params() -> IndexParams {
        IndexParams {
            trust: TrustStore::default(),
            now_unix_s: 1,
            policy: UnsignedPolicy::Warn,
        }
    }

    /// A view over the strip's road, `x` m along it.
    fn view(x: f64, altitude_km: f64) -> NameView {
        let (lat, lon) = made_up::frame().unproject([x, made_up::ROAD_Z]);
        NameView {
            lat,
            lon,
            radius_km: altitude_km * 0.8,
            altitude_km,
        }
    }

    fn no_skip(_: &ListedWorld) -> bool {
        false
    }

    /// The blocks under the view by zoom: none from higher up, the nearest
    /// first close in, at most a few, two asked at a time; the world
    /// ridden now is left out.
    #[test]
    fn the_blocks_under_the_view_are_planned_by_zoom() {
        let worlds = vec![listed("w")];
        let mut g = GlobeBlocks::default();
        assert_eq!(
            g.plan(&worlds, &view(20_000.0, 8.0), &no_skip),
            BlockStep::default()
        );
        // 3 km up over x = 20 km (in the block from x = 18 km): it and
        // its neighbours within 2.4 km.
        let v = view(20_000.0, 3.0);
        let want = GlobeBlocks::wanted(&worlds, &v, &no_skip);
        assert!(!want.is_empty() && want.len() <= MAX_WANTED);
        assert!(covers(&want[0].key.block, &want[0].frame, v.lat, v.lon));
        let step = g.plan(&worlds, &v, &no_skip);
        assert_eq!(step.fetch.len(), want.len().min(IN_FLIGHT));
        assert_eq!(step.fetch[0], want[0]);
        assert!(
            g.plan(&worlds, &v, &no_skip).fetch.is_empty(),
            "two in flight"
        );
        // The world ridden now: none of its blocks.
        assert!(GlobeBlocks::wanted(&worlds, &v, &|w: &ListedWorld| w.spec == "w").is_empty());
        // Far from any block: none.
        assert!(GlobeBlocks::wanted(&worlds, &view(-30_000.0, 3.0), &no_skip).is_empty());
    }

    /// Zooming out cancels what was asked: the plan says so, the workers
    /// skip it, a late answer is ignored; a block read stays and is not
    /// fetched again when the camera comes back.
    #[test]
    fn zooming_out_cancels_and_read_blocks_are_reused() {
        let (fetch, spec) = site();
        let worlds = vec![listed(&spec)];
        let mut g = GlobeBlocks::default();
        let jobs = BlockJobs::default();
        let v = view(20_000.0, 3.0);
        let step = g.plan(&worlds, &v, &no_skip);
        jobs.apply(&step);
        assert!(jobs.wanted(&step.fetch[0].key));
        // Up again before any answer: all cancelled.
        let out = g.plan(&worlds, &view(20_000.0, 30.0), &no_skip);
        jobs.apply(&out);
        assert_eq!(out.cancel.len(), step.fetch.len());
        assert!(!jobs.wanted(&step.fetch[0].key), "a worker skips it");
        let src = BlockSource::default();
        let store = MemoryStore::default();
        let late = ready(src.lines(&fetch, &step.fetch[0], &params(), Some(&store)));
        assert_eq!(g.feed(&step.fetch[0].key, late), Ok(false), "ignored");
        assert_eq!(g.loaded(), 0);
        // Down again: asked again, read this time (the block from the
        // store: the late fetch kept it), shown.
        let step = g.plan(&worlds, &v, &no_skip);
        let asked_before = fetch.requests().len();
        for a in &step.fetch {
            let got = ready(src.lines(&fetch, a, &params(), Some(&store)));
            assert_eq!(g.feed(&a.key, got), Ok(true));
        }
        assert_eq!(
            fetch.requests().len(),
            asked_before + step.fetch.len() - 1,
            "the first block came from the store, the version was opened once"
        );
        let shown = g.shown(&worlds, &v, &no_skip);
        assert_eq!(shown.len(), step.fetch.len());
        assert!(shown.iter().any(|b| !b.lines.is_empty()));
        // Back up and down: read blocks are not fetched again.
        g.plan(&worlds, &view(20_000.0, 30.0), &no_skip);
        let again = g.plan(&worlds, &v, &no_skip);
        assert!(again.fetch.iter().all(|a| !step.fetch.contains(a)));
    }

    /// A route's line is read from the blocks it crosses and no others, in
    /// the direction it is ridden, from the root's list of routes too; of
    /// blocks of the older format as well, whose cut roads stand whole
    /// beside their pieces.
    #[test]
    fn a_route_reads_only_the_blocks_it_crosses() {
        use ocw_world::graph_route::{GraphRoute, RouteStep};
        let mut pkg = made_up::package(400.0, 1);
        // From x = 30 km west to x = 900 m, a U-turn, 500 m back.
        let edge = |i: u64, from_m: f64, to_m: f64| RouteStep::Edge {
            id: ocw_world::graph::EdgeId(1 + i),
            from_m,
            to_m,
        };
        let len = pkg.graph.as_ref().unwrap().edges[0].length_m();
        let mut steps = vec![edge(74, len * 0.75, 0.0)];
        steps.extend((3..74).rev().map(|i| edge(i, len, 0.0)));
        steps.extend([
            edge(2, len, 0.0),
            RouteStep::Turnaround,
            edge(2, 0.0, len),
            edge(3, 0.0, 100.0),
        ]);
        pkg.routes = vec![GraphRoute {
            name: "Made-up valley".into(),
            steps,
            is_loop: false,
            off_road: Default::default(),
        }];
        for (format, blocks) in [(BlockFormat::V3Keyed, 5), (BlockFormat::V2Whole, 0)] {
            reads_the_route(site_as(pkg.clone(), format), blocks);
        }
    }

    fn reads_the_route((fetch, spec): (MemoryFetch, String), blocks: usize) {
        let src = BlockSource::default();
        let store = MemoryStore::default();
        let route = |name: &str| ready(src.route(&fetch, &spec, name, "", &params(), Some(&store)));
        let line = route("Made-up valley").unwrap();
        let n = line.blocks.len();
        assert!(n == blocks || blocks == 0 && n <= 3, "{:?}", line.blocks);
        let x = |p: &[f64; 3]| made_up::frame().project(p[0], p[1])[0];
        let ends = (x(&line.points[0]), x(line.points.last().unwrap()));
        assert!((ends.0 - 30_000.0).abs() < 2.0, "{ends:?}");
        assert!((ends.1 - 1400.0).abs() < 2.0, "{ends:?}");
        let west = line.points.iter().map(x).fold(f64::MAX, f64::min);
        assert!((west - 900.0).abs() < 1.0, "{west}");
        assert!(line.points.iter().all(|p| (399.0..=701.0).contains(&p[2])));
        // The places to open its roads around: every 2 km and both ends.
        let every = line.every(2000.0);
        assert!((15..=17).contains(&every.len()), "{}", every.len());
        assert!(route("Another").unwrap_err().contains("Another"));
    }

    /// The road nearest a picked point, once every block that could hold
    /// one is read – and that there is none.
    #[test]
    fn the_road_nearest_a_point_comes_from_the_read_blocks() {
        let (fetch, spec) = site();
        let worlds = vec![listed(&spec)];
        let mut g = GlobeBlocks::default();
        let near = |g: &GlobeBlocks, z: f64, reach: f64| {
            let (lat, lon) = made_up::frame().unproject([20_000.0, made_up::ROAD_Z + z]);
            g.road_near(&worlds[0], lat, lon, reach)
        };
        assert_eq!(near(&g, 100.0, 500.0), RoadHere::Unknown, "not read yet");
        let src = BlockSource::default();
        for ask in GlobeBlocks::wanted(&worlds, &view(20_000.0, 3.0), &no_skip) {
            g.plan(&worlds, &view(20_000.0, 3.0), &no_skip);
            let got = ready(src.lines(&fetch, &ask, &params(), None::<&MemoryStore>));
            g.feed(&ask.key, got).unwrap();
        }
        let RoadHere::At {
            lat,
            lon,
            distance_m,
        } = near(&g, 100.0, 500.0)
        else {
            panic!("{:?}", near(&g, 100.0, 500.0))
        };
        assert!((distance_m - 100.0).abs() < 5.0, "{distance_m}");
        let p = made_up::frame().project(lat, lon);
        assert!((p[0] - 20_000.0).abs() < 20.0 && (p[1] - made_up::ROAD_Z).abs() < 4.0);
        assert_eq!(near(&g, 300.0, 100.0), RoadHere::None);
    }

    /// A block's roads become globe lines on the road's latitude and
    /// longitude, with the road's heights.
    #[test]
    fn a_blocks_roads_become_lines() {
        let (fetch, spec) = site();
        let worlds = vec![listed(&spec)];
        let v = view(20_000.0, 3.0);
        let ask = GlobeBlocks::wanted(&worlds, &v, &no_skip).remove(0);
        let b = ready(BlockSource::default().lines(&fetch, &ask, &params(), None::<&MemoryStore>))
            .unwrap();
        assert!(!b.lines.is_empty());
        let f = made_up::frame();
        let (lo, hi) = ask.key.block.rect_in(&f);
        for line in &b.lines {
            for p in line {
                let q = f.project(p[0], p[1]);
                assert!((q[1] - made_up::ROAD_Z).abs() < 4.0, "{q:?}");
                assert!(q[0] >= lo[0] - 1.0 && q[0] <= hi[0] + 1.0, "{q:?}");
                assert!(p[2] > 399.0 && p[2] < 1000.0, "{}", p[2]);
            }
        }
        // A wrong file for the block is refused.
        let other = BlockKey {
            spec: spec.clone(),
            block: GridBlock {
                e_km: ask.key.block.e_km + 8,
                ..ask.key.block
            },
        };
        let bytes = fetch
            .files
            .iter()
            .find(|(u, _)| u.ends_with(&ask.key.block.path()))
            .unwrap()
            .1
            .clone();
        assert!(block_lines(&bytes, &other, &f).is_err());
    }
}
